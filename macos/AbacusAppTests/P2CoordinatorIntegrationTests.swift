import Foundation
import Testing

#if canImport(Abacus)
import Abacus
#else
import AbacusInfrastructure
#endif
import AbacusCore

@Suite("P2 统一写入：幂等 / 版本 / 解锁 / 零写入")
struct P2CoordinatorIntegrationTests {
    // MARK: - Idempotency

    @Test("同 key 同指纹返回原结果，且不重复写入")
    func sameKeySameFingerprintReplays() async throws {
        let harness = try P2Harness.make(name: "coord-idempotent-same")
        let prepared = try await harness.coordinator.prepare(
            command: P2.expense(id: "e1", cents: 3_800, on: P2.date(2026, 9, 22), note: "午餐")
        )

        let first = try await harness.coordinator.commit(prepared)
        #expect(!first.idempotentReplay)
        #expect(first.revision == LedgerRevision(1))
        #expect(first.createdTransactionIDs == ["e1"])

        // Replaying the same prepared change returns the original result, even
        // though its expectedRevision is now behind (幂等性优先于版本冲突).
        let second = try await harness.coordinator.commit(prepared)
        #expect(second.idempotentReplay)
        #expect(second.operationID == first.operationID)
        #expect(second.revision == first.revision)
        #expect(second.createdTransactionIDs == first.createdTransactionIDs)

        // Re-preparing after the write produces a *new* expectedRevision but the
        // same fingerprint + key, so it still replays instead of conflict.
        let reprepared = try await harness.coordinator.prepare(
            command: P2.expense(id: "e1", cents: 3_800, on: P2.date(2026, 9, 22), note: "午餐")
        )
        let third = try await harness.coordinator.commit(reprepared)
        #expect(third.idempotentReplay)
        #expect(third.operationID == first.operationID)

        let counts = try await harness.store.businessTableCounts()
        #expect(counts["transactions"] == 1)
        #expect(counts["operations"] == 1)
        #expect(try await harness.coordinator.currentRevision() == LedgerRevision(1))
    }

    @Test("同 key 不同命令报 IDEMPOTENCY_CONFLICT，且零新增写入")
    func sameKeyDifferentCommandConflicts() async throws {
        let harness = try P2Harness.make(name: "coord-idempotent-conflict")
        let first = try await harness.coordinator.prepare(
            command: P2.expense(id: "e1", cents: 100, on: P2.date(2026, 9, 1)),
            idempotencyKey: "shared-key"
        )
        _ = try await harness.coordinator.commit(first)

        let second = try await harness.coordinator.prepare(
            command: P2.expense(id: "e2", cents: 200, on: P2.date(2026, 9, 1)),
            idempotencyKey: "shared-key"
        )
        let error = await p2Catch { try await harness.coordinator.commit(second) }
        let coordinatorError = try #require(error as? LedgerCoordinatorError)
        #expect(coordinatorError == .idempotencyConflict(idempotencyKey: "shared-key"))
        #expect(coordinatorError.errorCode == .idempotencyConflict)

        let counts = try await harness.store.businessTableCounts()
        #expect(counts["transactions"] == 1)
        #expect(counts["operations"] == 1)
        #expect(try await harness.coordinator.currentRevision() == LedgerRevision(1))
    }

    // MARK: - Concurrency / stale plan

    @Test("两入口 stale plan：expectedRevision 检出 STALE_PLAN 且失败零写入")
    func sequentialStalePlan() async throws {
        let harness = try P2Harness.make(name: "coord-stale-sequential")
        let planA = try await harness.coordinator.prepare(command: P2.expense(id: "e-a", cents: 100, on: P2.date(2026, 9, 1)))
        let planB = try await harness.coordinator.prepare(command: P2.expense(id: "e-b", cents: 200, on: P2.date(2026, 9, 1)))
        #expect(planA.plan.expectedRevision == LedgerRevision(0))
        #expect(planB.plan.expectedRevision == LedgerRevision(0))

        _ = try await harness.coordinator.commit(planA)
        let error = await p2Catch { try await harness.coordinator.commit(planB) }
        let coordinatorError = try #require(error as? LedgerCoordinatorError)
        #expect(coordinatorError == .stalePlan(expected: LedgerRevision(0), actual: LedgerRevision(1)))
        #expect(coordinatorError.errorCode == .stalePlan)

        let counts = try await harness.store.businessTableCounts()
        #expect(counts["transactions"] == 1)
        #expect(counts["operations"] == 1)
    }

    @Test("两入口并发提交：一个成功，另一个 STALE_PLAN")
    func concurrentStalePlan() async throws {
        let harness = try P2Harness.make(name: "coord-stale-concurrent")
        let planA = try await harness.coordinator.prepare(command: P2.expense(id: "e-a", cents: 100, on: P2.date(2026, 9, 1)))
        let planB = try await harness.coordinator.prepare(command: P2.expense(id: "e-b", cents: 200, on: P2.date(2026, 9, 1)))

        async let errorA = p2Catch { try await harness.coordinator.commit(planA) }
        async let errorB = p2Catch { try await harness.coordinator.commit(planB) }
        let errors = await [errorA, errorB].compactMap { $0 }
        #expect(errors.count == 1, "并发两入口必须恰好一个因版本失效失败")
        if let coordinatorError = errors.first as? LedgerCoordinatorError {
            #expect(coordinatorError == .stalePlan(expected: LedgerRevision(0), actual: LedgerRevision(1)))
        } else {
            Issue.record("expected a LedgerCoordinatorError.stalePlan, got \(errors)")
        }

        let counts = try await harness.store.businessTableCounts()
        #expect(counts["transactions"] == 1)
        #expect(counts["operations"] == 1)
        #expect(try await harness.coordinator.currentRevision() == LedgerRevision(1))
    }

    // MARK: - Locked / write barrier

    @Test("未解锁拒绝 prepare/commit；写屏障拒绝写入；重新解锁使旧 plan 会话失效")
    func lockedAndWriteBarrierRefuse() async throws {
        let harness = try P2Harness.make(name: "coord-locked", locked: true)
        let command = P2.expense(id: "e1", cents: 100, on: P2.date(2026, 9, 1))

        let lockedPrepare = await p2Catch { try await harness.coordinator.prepare(command: command) }
        #expect(lockedPrepare as? LedgerCoordinatorError == .databaseLocked)

        harness.access.unlock()
        let prepared = try await harness.coordinator.prepare(command: command)

        harness.access.engageWriteBarrier()
        // The barrier blocks both the read-only prepare and the commit.
        let prepareBarrier = await p2Catch { try await harness.coordinator.prepare(command: command) }
        #expect(prepareBarrier as? LedgerCoordinatorError == .writeBarrierActive)
        let barrier = await p2Catch { try await harness.coordinator.commit(prepared) }
        #expect(barrier as? LedgerCoordinatorError == .writeBarrierActive)
        #expect((barrier as? LedgerCoordinatorError)?.errorCode == .writeBarrierActive)
        harness.access.disengageWriteBarrier()

        harness.access.lock()
        let lockedCommit = await p2Catch { try await harness.coordinator.commit(prepared) }
        #expect(lockedCommit as? LedgerCoordinatorError == .databaseLocked)

        // A new unlock mints a new session, invalidating the old plan.
        harness.access.unlock()
        let staleSession = await p2Catch { try await harness.coordinator.commit(prepared) }
        let sessionError = try #require(staleSession as? LedgerCoordinatorError)
        if case .sessionExpired = sessionError {
            #expect(sessionError.errorCode == .sessionExpired)
        } else {
            Issue.record("expected sessionExpired, got \(sessionError)")
        }

        let counts = try await harness.store.businessTableCounts()
        #expect(counts["transactions"] == 0)
        #expect(counts["operations"] == 0)
        #expect(counts["postings"] == 0)
        #expect(try await harness.coordinator.currentRevision() == LedgerRevision.initial)
    }

    // MARK: - Overdraft confirmation

    @Test("无确认超支拒绝且零写入，确认后同事务写入负数余额")
    func overdraftRequiresConfirmation() async throws {
        let harness = try P2Harness.make(name: "coord-overdraft")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(
                    id: "b-small",
                    name: "小额预算",
                    cents: 2_000,
                    start: P2.date(2026, 9, 1),
                    end: P2.date(2026, 9, 30),
                    on: P2.date(2026, 9, 15)
                )
            )
        )

        let plan = try await harness.coordinator.prepare(
            command: P2.expense(id: "e-over", cents: 5_000, on: P2.date(2026, 9, 20), budgetIDs: ["b-small"])
        )
        #expect(plan.plan.requiresUserConfirmation)
        #expect(plan.plan.overdraftWarnings.first?.overdraft == Money(cents: 3_000))

        let before = try await harness.store.businessTableCounts()
        let rejected = await p2Catch { try await harness.coordinator.commit(plan, confirmation: .notConfirmed) }
        let confirmationError = try #require(rejected as? LedgerCoordinatorError)
        #expect(confirmationError == .confirmationRequired(overdraftTotal: Money(cents: 3_000)))
        #expect(confirmationError.errorCode == .overdraftNotConfirmed)

        let afterRejection = try await harness.store.businessTableCounts()
        #expect(afterRejection == before, "未确认超支必须在写入前失败，业务表计数不变")

        let result = try await harness.coordinator.commit(plan, confirmation: .confirmed)
        #expect(result.revision == LedgerRevision(2))
        let balances = try await harness.coordinator.budgetBalances()
        let small = try #require(balances.first { $0.budgetID == "b-small" })
        #expect(small.remaining == Money(cents: -3_000))
    }

    // MARK: - Failure leaves zero business writes

    @Test("事务中途失败回滚：业务表计数、posting 校验和与 revision 均不变")
    func midTransactionFailureRollsBack() async throws {
        let harness = try P2Harness.make(name: "coord-zero-write")
        // A valid expense claims transaction id "dup".
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(command: P2.expense(id: "dup", cents: 100, on: P2.date(2026, 9, 1)))
        )

        // A different command (different fingerprint) reuses the same transaction
        // id, so the operation insert succeeds and the transaction insert violates
        // the primary key → the whole transaction must roll back.
        let clashing = try await harness.coordinator.prepare(
            command: P2.expense(id: "dup", cents: 200, on: P2.date(2026, 9, 1), note: "clash"),
            idempotencyKey: "dup-second"
        )
        let before = try await harness.store.businessTableCounts()
        let checksumBefore = try await harness.store.postingDeltaSum()
        let revisionBefore = try await harness.coordinator.currentRevision()

        let error = await p2Catch { try await harness.coordinator.commit(clashing) }
        #expect(error != nil, "重复 transaction id 必须使提交失败")

        let after = try await harness.store.businessTableCounts()
        #expect(after == before, "失败事务必须零业务写入（含 operations 行）")
        #expect(try await harness.store.postingDeltaSum() == checksumBefore)
        #expect(try await harness.coordinator.currentRevision() == revisionBefore)
        let facts = try await harness.coordinator.transactions()
        #expect(facts.count == 1)
        #expect(facts.first?.id == "dup")
    }

    // MARK: - Revision monotonicity

    @Test("revision 每次成功提交单调 +1")
    func revisionMonotonic() async throws {
        let harness = try P2Harness.make(name: "coord-revision")
        #expect(try await harness.coordinator.currentRevision() == LedgerRevision.initial)
        for index in 1...5 {
            _ = try await harness.coordinator.commit(
                try await harness.coordinator.prepare(
                    command: P2.expense(id: "e\(index)", cents: Int64(index) * 100, on: P2.date(2026, 9, 1))
                )
            )
            #expect(try await harness.coordinator.currentRevision() == LedgerRevision(Int64(index)))
        }
        let counts = try await harness.store.businessTableCounts()
        #expect(counts["operations"] == 5)
        #expect(counts["transactions"] == 5)
    }

    // MARK: - P4 write paths

    @Test("P4 转移写入路径开放：池间等额转移、不计收支、provenance 落库")
    func transferIsWritableAndConserved() async throws {
        let harness = try P2Harness.make(name: "coord-transfer-open")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.income(
                    id: "i-seed",
                    cents: 100_000,
                    on: P2.date(2026, 9, 1),
                    allocations: [(poolID: "pool-savings", cents: 100_000)]
                )
            )
        )
        let before = try await harness.coordinator.statistics(in: try P2.range(P2.date(2026, 9, 1), P2.date(2026, 9, 30)))

        let command = P2.transfer(
            id: "t1",
            cents: 40_000,
            on: P2.date(2026, 9, 2),
            from: "pool-savings",
            to: "pool-unallocated"
        )
        let prepared = try await harness.coordinator.prepare(command: command)
        // Equal-and-opposite legs inside the one operation, and no statistics fact.
        #expect(prepared.plan.postings.map(\.delta) == [Money(cents: -40_000), Money(cents: 40_000)])
        #expect(prepared.plan.transactions.isEmpty)
        #expect(prepared.plan.affectedStatisticsRange == nil)
        _ = try await harness.coordinator.commit(prepared)

        let balances = try await harness.coordinator.poolBalances()
        #expect(balances.first { $0.poolID == "pool-savings" }?.balance == Money(cents: 60_000))
        #expect(balances.first { $0.poolID == "pool-unallocated" }?.balance == Money(cents: 40_000))
        let after = try await harness.coordinator.statistics(in: try P2.range(P2.date(2026, 9, 1), P2.date(2026, 9, 30)))
        #expect(after == before)

        let counts = try await harness.store.businessTableCounts()
        #expect(counts["transactions"] == 1) // only the seeding income
        #expect((counts["fund_lots"] ?? 0) > 0)
        #expect((counts["lot_movements"] ?? 0) > 0)
        #expect(counts["budget_settlements"] == 0)
    }
}
