import Foundation
import GRDB
import Testing

#if canImport(Abacus)
import Abacus
#else
import AbacusInfrastructure
#endif
import AbacusCore

/// P4 explicit recovery against **real file SQLCipher**: alternative repayment
/// after the same-source fragment was consumed, unrelated-pool rejection,
/// insufficient/over zero-write, multi-gap repair, the A→savings→B→savings
/// multi-hop economy with per-leg assertions, idempotent duplicate repayment,
/// atomically rejected stale sources, account cycles and transfer statistics.
@Suite("P4 真实 SQLCipher 显式追回与多跳")
struct P4RecoveryIntegrationTests {
    private func queries(_ harness: P2Harness) -> LedgerQueryService {
        LedgerQueryService(reader: harness.coordinator)
    }

    private func recoveryOptions(
        _ harness: P2Harness,
        expenseID: String
    ) async throws -> [RecoveryOptions] {
        try await queries(harness).savingsOverview().recoveryOptions
            .filter { $0.originalExpenseID == expenseID }
    }

    private func recoveryCommand(
        option: RecoveryOptions,
        lotID: String,
        poolID: String,
        cents: Int64,
        isAlternative: Bool,
        id: String
    ) -> LedgerCommand {
        .recover(
            RecoveryCommand(
                id: id,
                originalExpenseID: option.originalExpenseID,
                targetPoolID: option.targetPoolID,
                deficitID: option.deficitID,
                invalidSourceLotIDs: option.invalidSourceLotIDs,
                selections: [
                    RecoverySelection(
                        poolID: poolID,
                        lotID: lotID,
                        amount: Money(cents: cents),
                        isAlternative: isAlternative
                    )
                ],
                occurredAt: P2.instant(on: P2.date(2026, 6, 2)),
                recordedAt: P2.instant(on: P2.date(2026, 6, 2))
            )
        )
    }

    private func balance(_ harness: P2Harness, _ poolID: String) async throws -> Money {
        let snapshot = try await harness.store.readSnapshot()
        return try LedgerCalculator.poolBalance(poolID: poolID, postings: snapshot.postings)
    }

    private struct AuditMirror: Codable {
        let recoveryAllocations: [RecoveryAllocation]
    }

    /// The authoritative postings of one committed operation, grouped by pool in
    /// real row order (the planner emits one row per real leg).
    private func postingDeltasByPool(
        _ harness: P2Harness,
        operationID: String
    ) async throws -> [String: [Money]] {
        let rows = try await harness.database.dbQueue.read { db in
            try Row.fetchAll(
                db,
                sql: """
                    SELECT pool_id, delta_cents FROM postings
                    WHERE operation_id = ? ORDER BY rowid
                    """,
                arguments: [operationID]
            ).map { row -> (poolID: String, delta: Money) in
                let poolID: String = row["pool_id"]
                let cents: Int64 = row["delta_cents"]
                return (poolID, Money(cents: cents))
            }
        }
        var result: [String: [Money]] = [:]
        for row in rows { result[row.poolID, default: []].append(row.delta) }
        return result
    }

    /// The persisted recovery allocation of one committed operation.
    private func recoveryAudit(
        _ harness: P2Harness,
        operationID: String
    ) async throws -> RecoveryAllocation {
        let text = try await harness.database.dbQueue.read { db in
            try String.fetchOne(
                db,
                sql: "SELECT audit_summary FROM operations WHERE id = ?",
                arguments: [operationID]
            )
        }
        let data = Data(try #require(text).utf8)
        let audit = try JSONDecoder().decode(AuditMirror.self, from: data)
        return try #require(audit.recoveryAllocations.first)
    }

    // MARK: - Same-source consumed → explicit alternative

    @Test("同源已耗用后，显式选择储蓄替代来源偿还成功并落库审计")
    func explicitAlternativeAfterConsumedSameSource() async throws {
        let harness = try P2Harness.make(name: "p4-recover-alternative")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(
                    id: "b1", name: "日常", cents: 10_000,
                    start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1)
                )
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.income(
                    id: "i1", cents: 20_000, on: P2.date(2026, 1, 2),
                    allocations: [(poolID: LedgerSchema.savingsPoolID, cents: 20_000)]
                )
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e1", cents: 15_000, on: P2.date(2026, 2, 1), budgetIDs: ["b1"])
            ),
            confirmation: .confirmed
        )

        let option = try #require(try await recoveryOptions(harness, expenseID: "e1").first)
        #expect(option.unresolvedGap == Money(cents: 5_000))
        // The same-source root was fully consumed, so only the explicit savings
        // alternative remains.
        #expect(option.candidates.isEmpty)
        let savingsLot = try #require(option.alternativeSources.first { $0.poolID == LedgerSchema.savingsPoolID })

        let result = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: recoveryCommand(
                    option: option, lotID: savingsLot.lotID, poolID: LedgerSchema.savingsPoolID,
                    cents: 5_000, isAlternative: true, id: "recover-1"
                )
            )
        )
        #expect(!result.idempotentReplay)

        #expect(try await balance(harness, LedgerSchema.savingsPoolID) == Money(cents: 15_000))
        #expect(try await balance(harness, "pool-budget-b1") == .zero)

        let snapshot = try await harness.store.readSnapshot()
        try ProvenanceBackfill.validateExisting(snapshot)
        #expect(try ProvenanceResolver.unresolvedGaps(snapshot: snapshot, originalExpenseID: "e1").isEmpty)

        // The invalid source / deficit / replacement leg are persisted with the
        // operation, not reconstructed only in memory.
        let auditText = try await harness.database.dbQueue.read { db in
            try String.fetchOne(
                db,
                sql: "SELECT audit_summary FROM operations WHERE command_kind = 'recover' ORDER BY rowid DESC LIMIT 1"
            )
        }
        let audit = try JSONDecoder().decode(AuditMirror.self, from: Data(try #require(auditText).utf8))
        let allocation = try #require(audit.recoveryAllocations.first)
        #expect(allocation.originalExpenseID == "e1")
        #expect(allocation.targetPoolID == "pool-budget-b1")
        #expect(allocation.deficitID == option.deficitID)
        #expect(allocation.invalidSourceLotIDs == option.invalidSourceLotIDs)
        #expect(allocation.legs.first?.sourceLotID == savingsLot.lotID)
        #expect(allocation.legs.first?.amount == Money(cents: 5_000))
        #expect(allocation.legs.first?.isAlternative == true)
    }

    @Test("无关预算的来源被拒绝，且不发生写入")
    func unrelatedBudgetRejected() async throws {
        let harness = try P2Harness.make(name: "p4-recover-unrelated")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(id: "b1", name: "一", cents: 10_000, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(id: "b2", name: "无关", cents: 30_000, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e1", cents: 15_000, on: P2.date(2026, 2, 1), budgetIDs: ["b1"])
            ),
            confirmation: .confirmed
        )
        let option = try #require(try await recoveryOptions(harness, expenseID: "e1").first)
        #expect(!option.alternativeSources.contains { $0.poolID == "pool-budget-b2" })

        let revisionBefore = try await harness.store.currentRevision()
        let unrelatedLot = try await harness.store.readSnapshot().lots.first { $0.poolID == "pool-budget-b2" }
        let error = await p2Catch {
            try await harness.coordinator.prepare(
                command: recoveryCommand(
                    option: option, lotID: try #require(unrelatedLot?.id), poolID: "pool-budget-b2",
                    cents: 5_000, isAlternative: true, id: "recover-unrelated"
                )
            )
        }
        #expect(error is LedgerInvariantViolation)
        #expect(try await harness.store.currentRevision() == revisionBefore)
        #expect(try harness.scalarInt("SELECT COUNT(*) FROM operations WHERE command_kind = 'recover'") == 0)
    }

    @Test("不足与超额选择都拒绝，取消/失败零业务写入")
    func insufficientZeroWrites() async throws {
        let harness = try P2Harness.make(name: "p4-recover-insufficient")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(id: "b1", name: "一", cents: 10_000, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.income(id: "i1", cents: 20_000, on: P2.date(2026, 1, 2), allocations: [(poolID: LedgerSchema.savingsPoolID, cents: 20_000)])
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e1", cents: 15_000, on: P2.date(2026, 2, 1), budgetIDs: ["b1"])
            ),
            confirmation: .confirmed
        )
        let option = try #require(try await recoveryOptions(harness, expenseID: "e1").first)
        let savingsLot = try #require(option.alternativeSources.first { $0.poolID == LedgerSchema.savingsPoolID })

        let revisionBefore = try await harness.store.currentRevision()
        let snapshotBefore = try await harness.store.readSnapshot()
        for cents in [Int64(3_000), Int64(8_000)] {
            let error = await p2Catch {
                try await harness.coordinator.prepare(
                    command: recoveryCommand(
                        option: option, lotID: savingsLot.lotID, poolID: LedgerSchema.savingsPoolID,
                        cents: cents, isAlternative: true, id: "recover-\(cents)"
                    )
                )
            }
            #expect(error is LedgerInvariantViolation)
        }
        #expect(try await harness.store.currentRevision() == revisionBefore)
        #expect(try harness.scalarInt("SELECT COUNT(*) FROM operations WHERE command_kind = 'recover'") == 0)
        #expect(try harness.scalarInt("SELECT COUNT(*) FROM postings") == snapshotBefore.postings.count)
        #expect(try harness.scalarInt("SELECT COUNT(*) FROM fund_lots") == snapshotBefore.lots.count)
        #expect(try harness.scalarInt("SELECT COUNT(*) FROM lot_movements") == snapshotBefore.movements.count)
    }

    @Test("多个预算缺口分别独立修复")
    func multipleBudgetGapsRepairSeparately() async throws {
        let harness = try P2Harness.make(name: "p4-recover-multigap")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(id: "b1", name: "一", cents: 6_000, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(id: "b2", name: "二", cents: 4_000, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.income(id: "i1", cents: 50_000, on: P2.date(2026, 1, 2), allocations: [(poolID: LedgerSchema.savingsPoolID, cents: 50_000)])
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e1", cents: 10_000, on: P2.date(2026, 2, 1), budgetIDs: ["b1", "b2"])
            ),
            confirmation: .confirmed
        )

        let options = try await recoveryOptions(harness, expenseID: "e1")
        #expect(options.count == 2)
        #expect(Set(options.map(\.targetPoolID)) == Set(["pool-budget-b1", "pool-budget-b2"]))
        for option in options {
            let savingsLot = try #require(option.alternativeSources.first { $0.poolID == LedgerSchema.savingsPoolID })
            _ = try await harness.coordinator.commit(
                try await harness.coordinator.prepare(
                    command: recoveryCommand(
                        option: option, lotID: savingsLot.lotID, poolID: LedgerSchema.savingsPoolID,
                        cents: option.unresolvedGap.cents, isAlternative: true, id: "recover-\(option.targetPoolID)"
                    )
                )
            )
        }
        #expect(try await balance(harness, "pool-budget-b1") == .zero)
        #expect(try await balance(harness, "pool-budget-b2") == .zero)
        #expect(try await balance(harness, LedgerSchema.savingsPoolID) == Money(cents: 40_000))
        let snapshot = try await harness.store.readSnapshot()
        #expect(try ProvenanceResolver.unresolvedGaps(snapshot: snapshot, originalExpenseID: "e1").isEmpty)
    }

    // MARK: - Multi-hop

    @Test("A→储蓄→B→储蓄 多跳 300 追回：每腿余额与统计逐项断言")
    func multiHop300RecoveryPerLeg() async throws {
        let harness = try P2Harness.make(name: "p4-recover-multihop")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(id: "a", name: "A", cents: 150_000, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(id: "b", name: "B", cents: 10_000, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "t1", cents: 150_000, on: P2.date(2026, 1, 2), from: "pool-budget-a", to: LedgerSchema.savingsPoolID)
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "t2", cents: 100_000, on: P2.date(2026, 1, 3), from: LedgerSchema.savingsPoolID, to: "pool-budget-b")
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "t3", cents: 100_000, on: P2.date(2026, 1, 4), from: "pool-budget-b", to: LedgerSchema.savingsPoolID)
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e-a", cents: 30_000, on: P2.date(2026, 1, 5), budgetIDs: ["a"])
            ),
            confirmation: .confirmed
        )

        #expect(try await balance(harness, LedgerSchema.savingsPoolID) == Money(cents: 150_000))
        #expect(try await balance(harness, "pool-budget-b") == Money(cents: 10_000))
        #expect(try await balance(harness, "pool-budget-a") == Money(cents: -30_000))

        let option = try #require(try await recoveryOptions(harness, expenseID: "e-a").first)
        let snapshotBefore = try await harness.store.readSnapshot()
        let bPoolID = "pool-budget-b"
        let bLotIDs = Set(snapshotBefore.lots.filter { $0.poolID == bPoolID }.map(\.id))
        let finalLot = try #require(
            option.candidates.first { candidate in
                guard let lot = snapshotBefore.lots.first(where: { $0.id == candidate.lotID }),
                      let parent = lot.parentLotID else { return false }
                return bLotIDs.contains(parent)
            }
        )

        // Prepare once, then commit and replay the exact prepared change: a replay
        // must return the same operation without re-deriving a now-resolved gap.
        let prepared = try await harness.coordinator.prepare(
            command: recoveryCommand(
                option: option, lotID: finalLot.lotID, poolID: LedgerSchema.savingsPoolID,
                cents: 30_000, isAlternative: false, id: "recover-multihop"
            )
        )
        let recoveryResult = try await harness.coordinator.commit(prepared)

        // Final holder only: savings −300, A +300 (gap filled → net 0 with the
        // expense), B unchanged at its own 100.
        #expect(try await balance(harness, LedgerSchema.savingsPoolID) == Money(cents: 120_000))
        #expect(try await balance(harness, "pool-budget-b") == Money(cents: 10_000))
        #expect(try await balance(harness, "pool-budget-a") == .zero)

        let snapshot = try await harness.store.readSnapshot()
        try ProvenanceBackfill.validateExisting(snapshot)
        #expect(try ProvenanceResolver.unresolvedGaps(snapshot: snapshot, originalExpenseID: "e-a").isEmpty)

        // B carries a full +300 / −300 compensation pair inside the recovery
        // operation (its upstream transferOut restored, its own transferIn
        // compensated), netting to zero; its own funding history is untouched.
        let bMovements = snapshot.movements.filter { $0.poolID == bPoolID }
        let bRecoveryMovements = bMovements.filter { $0.operationID == recoveryResult.operationID }
        let bCompensations = bRecoveryMovements.filter { $0.kind == .compensate }.map(\.amount)
        #expect(bCompensations == [Money(cents: 30_000), Money(cents: -30_000)])
        #expect(bRecoveryMovements.filter { $0.kind == .transferOut }.isEmpty)
        #expect(try Money.sum(bRecoveryMovements.map(\.amount)) == .zero)

        // The authoritative postings of the same operation record every leg, not a
        // two-entry net shortcut: B must physically carry +300 and −300, savings
        // must accumulate to −300 and A to +300.
        let postingsByPool = try await postingDeltasByPool(harness, operationID: recoveryResult.operationID)
        #expect(postingsByPool[bPoolID] == [Money(cents: 30_000), Money(cents: -30_000)])
        #expect(postingsByPool[LedgerSchema.savingsPoolID]
            == [Money(cents: -30_000), Money(cents: 30_000), Money(cents: -30_000)])
        #expect(try Money.sum(postingsByPool[LedgerSchema.savingsPoolID] ?? []) == Money(cents: -30_000))
        #expect(try Money.sum(postingsByPool["pool-budget-a"] ?? []) == Money(cents: 30_000))
        // `ProvenanceBackfill.validateExisting(snapshot)` above already proved
        // `postings == live lots − outstanding deficit` for every pool, including
        // the intermediate B, after the multi-leg postings landed.

        // The persisted allocation binds the complete final-holder → bound-root
        // path with exact committed movement references (no "last transfer" guess).
        let allocation = try await recoveryAudit(harness, operationID: recoveryResult.operationID)
        let leg = try #require(allocation.legs.first)
        #expect(!leg.isAlternative)
        #expect(leg.hops.count == 3)
        #expect(leg.hops.map(\.childPoolID)
            == [LedgerSchema.savingsPoolID, bPoolID, LedgerSchema.savingsPoolID])
        #expect(leg.hops.map(\.parentPoolID)
            == [bPoolID, LedgerSchema.savingsPoolID, "pool-budget-a"])
        #expect(allocation.invalidSourceLotIDs.contains(leg.originLotID))
        let committedMovementIDs = Set(snapshot.movements.map(\.id))
        for hop in leg.hops {
            #expect(hop.amount == Money(cents: 30_000))
            #expect(committedMovementIDs.contains(hop.transferInMovementID))
            #expect(committedMovementIDs.contains(hop.transferOutMovementID))
        }

        // Idempotent replay of the exact same prepared recovery writes nothing and
        // never compensates the path twice (actual bearer debited once).
        let beforeReplay = try await harness.store.readSnapshot()
        let replay = try await harness.coordinator.commit(prepared)
        #expect(replay.idempotentReplay)
        #expect(replay.operationID == recoveryResult.operationID)
        let afterReplay = try await harness.store.readSnapshot()
        #expect(afterReplay.postings.count == beforeReplay.postings.count)
        #expect(afterReplay.lots.count == beforeReplay.lots.count)
        #expect(afterReplay.movements.count == beforeReplay.movements.count)
        #expect(try await balance(harness, LedgerSchema.savingsPoolID) == Money(cents: 120_000))

        // Statistics: only the 300 personal expense; the recovery legs never enter.
        let range = try P2.range(P2.date(2026, 1, 1), P2.date(2026, 1, 31))
        let stats = try await harness.coordinator.statistics(in: range)
        #expect(stats.grossExpense == Money(cents: 30_000))
        #expect(stats.expense == Money(cents: 30_000))
        #expect(stats.income == .zero)
    }

    @Test("同源 5 跳且储蓄重复出现：DB postings 与审计记录完整路径")
    func longFiveHopRecoveryPersistsEveryLeg() async throws {
        let harness = try P2Harness.make(name: "p4-recover-five-hop")
        for (id, name, cents) in [("a", "A", Int64(150_000)), ("b", "B", Int64(10_000)), ("c", "C", Int64(10_000))] {
            _ = try await harness.coordinator.commit(
                try await harness.coordinator.prepare(
                    command: P2.createBudget(id: id, name: name, cents: cents, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
                )
            )
        }
        // Move B/C's own issued roots out of the way so the A chain is not split by
        // unrelated roots; this keeps a single 300 fragment with a 5-hop chain.
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "prep-b", cents: 10_000, on: P2.date(2026, 1, 1), from: "pool-budget-b", to: LedgerSchema.unallocatedPoolID)
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "prep-c", cents: 10_000, on: P2.date(2026, 1, 1), from: "pool-budget-c", to: LedgerSchema.unallocatedPoolID)
            )
        )
        let transfers: [(String, Int64, LocalDate, String, String)] = [
            ("t1", 150_000, P2.date(2026, 1, 2), "pool-budget-a", LedgerSchema.savingsPoolID),
            ("t2", 100_000, P2.date(2026, 1, 3), LedgerSchema.savingsPoolID, "pool-budget-b"),
            ("t3", 100_000, P2.date(2026, 1, 4), "pool-budget-b", LedgerSchema.savingsPoolID),
            ("t4", 80_000, P2.date(2026, 1, 5), LedgerSchema.savingsPoolID, "pool-budget-c"),
            ("t5", 80_000, P2.date(2026, 1, 6), "pool-budget-c", LedgerSchema.savingsPoolID),
        ]
        for (id, cents, date, from, to) in transfers {
            _ = try await harness.coordinator.commit(
                try await harness.coordinator.prepare(
                    command: P2.transfer(id: id, cents: cents, on: date, from: from, to: to)
                )
            )
        }
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e-a", cents: 30_000, on: P2.date(2026, 1, 7), budgetIDs: ["a"])
            ),
            confirmation: .confirmed
        )

        let option = try #require(try await recoveryOptions(harness, expenseID: "e-a").first)
        let snapshotBefore = try await harness.store.readSnapshot()
        let finalLot = try #require(option.candidates.first { candidate in
            guard let lot = snapshotBefore.lots.first(where: { $0.id == candidate.lotID }),
                  let parent = snapshotBefore.lots.first(where: { $0.id == lot.parentLotID }) else { return false }
            return parent.poolID == "pool-budget-c" && lot.originalAmount == Money(cents: 30_000)
        })

        let result = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: recoveryCommand(
                    option: option, lotID: finalLot.lotID, poolID: LedgerSchema.savingsPoolID,
                    cents: 30_000, isAlternative: false, id: "recover-five-hop"
                )
            )
        )

        #expect(try await balance(harness, LedgerSchema.savingsPoolID) == Money(cents: 120_000))
        #expect(try await balance(harness, "pool-budget-a") == .zero)
        #expect(try await balance(harness, "pool-budget-b") == .zero)
        #expect(try await balance(harness, "pool-budget-c") == .zero)

        let snapshot = try await harness.store.readSnapshot()
        try ProvenanceBackfill.validateExisting(snapshot)
        #expect(try ProvenanceResolver.unresolvedGaps(snapshot: snapshot, originalExpenseID: "e-a").isEmpty)

        let postingsByPool = try await postingDeltasByPool(harness, operationID: result.operationID)
        #expect(postingsByPool["pool-budget-b"] == [Money(cents: 30_000), Money(cents: -30_000)])
        #expect(postingsByPool["pool-budget-c"] == [Money(cents: 30_000), Money(cents: -30_000)])
        #expect(postingsByPool[LedgerSchema.savingsPoolID]
            == [Money(cents: -30_000), Money(cents: 30_000), Money(cents: -30_000), Money(cents: 30_000), Money(cents: -30_000)])
        #expect(try Money.sum(postingsByPool["pool-budget-a"] ?? []) == Money(cents: 30_000))

        let allocation = try await recoveryAudit(harness, operationID: result.operationID)
        let leg = try #require(allocation.legs.first)
        #expect(leg.hops.count == 5)
        #expect(leg.hops.map(\.childPoolID)
            == [LedgerSchema.savingsPoolID, "pool-budget-c", LedgerSchema.savingsPoolID, "pool-budget-b", LedgerSchema.savingsPoolID])
        #expect(leg.hops.map(\.parentPoolID)
            == ["pool-budget-c", LedgerSchema.savingsPoolID, "pool-budget-b", LedgerSchema.savingsPoolID, "pool-budget-a"])
        let committedMovementIDs = Set(snapshot.movements.map(\.id))
        for hop in leg.hops {
            #expect(committedMovementIDs.contains(hop.transferInMovementID))
            #expect(committedMovementIDs.contains(hop.transferOutMovementID))
        }
        #expect(allocation.invalidSourceLotIDs.contains(leg.originLotID))

        let range = try P2.range(P2.date(2026, 1, 1), P2.date(2026, 1, 31))
        let stats = try await harness.coordinator.statistics(in: range)
        #expect(stats.grossExpense == Money(cents: 30_000))
        #expect(stats.income == .zero)
    }

    @Test("共享祖先的整条路径上限：两个片段累计补偿不超各自原 movement")
    func sharedAncestorRecoveryRespectsWholePathCap() async throws {
        let harness = try P2Harness.make(name: "p4-recover-shared-ancestor")
        for (id, name, cents) in [("a", "A", Int64(150_000)), ("b", "B", Int64(10_000))] {
            _ = try await harness.coordinator.commit(
                try await harness.coordinator.prepare(
                    command: P2.createBudget(id: id, name: name, cents: cents, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
                )
            )
        }
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "prep-b", cents: 10_000, on: P2.date(2026, 1, 1), from: "pool-budget-b", to: LedgerSchema.unallocatedPoolID)
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "t1", cents: 150_000, on: P2.date(2026, 1, 2), from: "pool-budget-a", to: LedgerSchema.savingsPoolID)
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "t2", cents: 100_000, on: P2.date(2026, 1, 3), from: LedgerSchema.savingsPoolID, to: "pool-budget-b")
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "t3", cents: 60_000, on: P2.date(2026, 1, 4), from: "pool-budget-b", to: LedgerSchema.savingsPoolID)
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "t4", cents: 40_000, on: P2.date(2026, 1, 5), from: "pool-budget-b", to: LedgerSchema.savingsPoolID)
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e-a", cents: 100_000, on: P2.date(2026, 1, 6), budgetIDs: ["a"])
            ),
            confirmation: .confirmed
        )

        let option = try #require(try await recoveryOptions(harness, expenseID: "e-a").first)
        #expect(option.unresolvedGap == Money(cents: 100_000))
        let snapshotBefore = try await harness.store.readSnapshot()
        let savingsLotsByID = Dictionary(uniqueKeysWithValues: snapshotBefore.lots.map { ($0.id, $0) })
        let bChildren = option.candidates
            .filter { candidate in
                savingsLotsByID[candidate.lotID]?.parentLotID.flatMap { savingsLotsByID[$0]?.poolID } == "pool-budget-b"
            }
            .sorted { $0.recoverable > $1.recoverable }
        let big = try #require(bChildren.first)
        let small = try #require(bChildren.last)
        #expect(big.recoverable == Money(cents: 60_000))
        #expect(small.recoverable == Money(cents: 40_000))

        let command = LedgerCommand.recover(
            RecoveryCommand(
                id: "recover-shared-ancestor",
                originalExpenseID: "e-a",
                targetPoolID: option.targetPoolID,
                deficitID: option.deficitID,
                invalidSourceLotIDs: option.invalidSourceLotIDs,
                selections: [
                    RecoverySelection(poolID: big.poolID, lotID: big.lotID, amount: Money(cents: 60_000), isAlternative: false),
                    RecoverySelection(poolID: small.poolID, lotID: small.lotID, amount: Money(cents: 40_000), isAlternative: false),
                ],
                occurredAt: P2.instant(on: P2.date(2026, 6, 2)),
                recordedAt: P2.instant(on: P2.date(2026, 6, 2))
            )
        )
        let result = try await harness.coordinator.commit(try await harness.coordinator.prepare(command: command))

        #expect(try await balance(harness, LedgerSchema.savingsPoolID) == Money(cents: 50_000))
        #expect(try await balance(harness, "pool-budget-a") == .zero)
        #expect(try await balance(harness, "pool-budget-b") == .zero)
        let snapshot = try await harness.store.readSnapshot()
        try ProvenanceBackfill.validateExisting(snapshot)
        #expect(try ProvenanceResolver.unresolvedGaps(snapshot: snapshot, originalExpenseID: "e-a").isEmpty)

        // Cumulative compensation per original movement, computed from the
        // persisted whole-path allocation, never exceeds the original it reverses.
        let allocation = try await recoveryAudit(harness, operationID: result.operationID)
        #expect(allocation.legs.count == 2)
        #expect(allocation.legs.map(\.hops.count) == [3, 3])
        let originalsByID = Dictionary(uniqueKeysWithValues: snapshot.movements.map { ($0.id, $0) })
        var compensatedByMovement: [String: Money] = [:]
        for leg in allocation.legs {
            for hop in leg.hops {
                compensatedByMovement[hop.transferOutMovementID, default: .zero] =
                    try compensatedByMovement[hop.transferOutMovementID, default: .zero].adding(hop.amount)
                compensatedByMovement[hop.transferInMovementID, default: .zero] =
                    try compensatedByMovement[hop.transferInMovementID, default: .zero].adding(try hop.amount.negated())
            }
        }
        for (movementID, compensated) in compensatedByMovement {
            let original = try #require(originalsByID[movementID])
            let originalMagnitude = original.amount.isNegative ? try original.amount.negated() : original.amount
            let magnitude = compensated.isNegative ? try compensated.negated() : compensated
            #expect(magnitude <= originalMagnitude)
        }
        // The shared savings→B transferOut bears exactly the 100 it carried.
        let sharedOut = try #require(
            snapshot.movements.first { $0.kind == .transferOut && $0.poolID == LedgerSchema.savingsPoolID && $0.amount == Money(cents: -100_000) }?.id
        )
        #expect(compensatedByMovement[sharedOut] == Money(cents: 100_000))

        let postingsByPool = try await postingDeltasByPool(harness, operationID: result.operationID)
        #expect(try Money.sum(postingsByPool["pool-budget-a"] ?? []) == Money(cents: 100_000))
        #expect(try Money.sum(postingsByPool[LedgerSchema.savingsPoolID] ?? []) == Money(cents: -100_000))
        #expect(try Money.sum(postingsByPool["pool-budget-b"] ?? []) == .zero)

        // "Actual bearer once": a fresh recovery for the now-filled gap is refused
        // and leaves the ledger untouched.
        let revisionBefore = try await harness.store.currentRevision()
        let reused = option
        let error = await p2Catch {
            try await harness.coordinator.prepare(
                command: recoveryCommand(
                    option: reused, lotID: big.lotID, poolID: LedgerSchema.savingsPoolID,
                    cents: 60_000, isAlternative: false, id: "recover-shared-again"
                )
            )
        }
        #expect(error is LedgerInvariantViolation)
        #expect(try await harness.store.currentRevision() == revisionBefore)
        #expect(try harness.scalarInt("SELECT COUNT(*) FROM operations WHERE command_kind = 'recover'") == 1)
    }

    @Test("来源引用缺失/伪造被类型化拒绝，零业务写入")
    func missingOrForgedTransferSourceRejected() async throws {
        let harness = try P2Harness.make(name: "p4-recover-broken-source")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(id: "a", name: "A", cents: 10_000, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "t1", cents: 10_000, on: P2.date(2026, 1, 2), from: "pool-budget-a", to: LedgerSchema.savingsPoolID)
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e-a", cents: 5_000, on: P2.date(2026, 1, 3), budgetIDs: ["a"])
            ),
            confirmation: .confirmed
        )

        let option = try #require(try await recoveryOptions(harness, expenseID: "e-a").first)
        let transferIn = try #require(option.candidates.first)
        let transferInMovementID = try #require(
            try await harness.database.dbQueue.read { db in
                try String.fetchOne(
                    db,
                    sql: "SELECT id FROM lot_movements WHERE kind = 'transferIn' AND lot_id = ? ORDER BY rowid LIMIT 1",
                    arguments: [transferIn.lotID]
                )
            }
        )
        let revisionBefore = try await harness.store.currentRevision()
        let countsBefore = try await harness.store.businessTableCounts()

        // Missing source reference: no guessing by "last transfer of the lot".
        try await harness.database.dbQueue.write { db in
            try db.execute(
                sql: "UPDATE lot_movements SET source_movement_id = NULL WHERE id = ?",
                arguments: [transferInMovementID]
            )
        }
        let missing = await p2Catch {
            try await harness.coordinator.prepare(
                command: recoveryCommand(
                    option: option, lotID: transferIn.lotID, poolID: LedgerSchema.savingsPoolID,
                    cents: 5_000, isAlternative: false, id: "recover-missing-source"
                )
            )
        }
        #expect(missing is LedgerInvariantViolation)
        #expect(try await harness.store.currentRevision() == revisionBefore)
        #expect(try await harness.store.businessTableCounts() == countsBefore)
        #expect(try harness.scalarInt("SELECT COUNT(*) FROM operations WHERE command_kind = 'recover'") == 0)

        // Forged source reference: points at a real but wrong movement (an issue).
        let issueMovementID = try #require(
            try await harness.database.dbQueue.read { db in
                try String.fetchOne(db, sql: "SELECT id FROM lot_movements WHERE kind = 'issue' ORDER BY rowid LIMIT 1")
            }
        )
        try await harness.database.dbQueue.write { db in
            try db.execute(
                sql: "UPDATE lot_movements SET source_movement_id = ? WHERE id = ?",
                arguments: [issueMovementID, transferInMovementID]
            )
        }
        let forged = await p2Catch {
            try await harness.coordinator.prepare(
                command: recoveryCommand(
                    option: option, lotID: transferIn.lotID, poolID: LedgerSchema.savingsPoolID,
                    cents: 5_000, isAlternative: false, id: "recover-forged-source"
                )
            )
        }
        #expect(forged is LedgerInvariantViolation)
        #expect(try await harness.store.currentRevision() == revisionBefore)
        #expect(try await harness.store.businessTableCounts() == countsBefore)
        #expect(try harness.scalarInt("SELECT COUNT(*) FROM operations WHERE command_kind = 'recover'") == 0)
    }

    // MARK: - Idempotency / stale / cycle

    @Test("重复偿还幂等：同 key 重放不翻倍、不新增事实")
    func duplicateRepaymentIsIdempotent() async throws {
        let harness = try P2Harness.make(name: "p4-recover-idempotent")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(id: "b1", name: "一", cents: 10_000, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.income(id: "i1", cents: 20_000, on: P2.date(2026, 1, 2), allocations: [(poolID: LedgerSchema.savingsPoolID, cents: 20_000)])
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e1", cents: 15_000, on: P2.date(2026, 2, 1), budgetIDs: ["b1"])
            ),
            confirmation: .confirmed
        )
        let option = try #require(try await recoveryOptions(harness, expenseID: "e1").first)
        let savingsLot = try #require(option.alternativeSources.first { $0.poolID == LedgerSchema.savingsPoolID })
        let command = recoveryCommand(
            option: option, lotID: savingsLot.lotID, poolID: LedgerSchema.savingsPoolID,
            cents: 5_000, isAlternative: true, id: "recover-once"
        )
        let prepared = try await harness.coordinator.prepare(command: command)
        let first = try await harness.coordinator.commit(prepared)
        #expect(!first.idempotentReplay)

        let snapshotAfterFirst = try await harness.store.readSnapshot()
        let second = try await harness.coordinator.commit(prepared)
        #expect(second.idempotentReplay)
        #expect(second.operationID == first.operationID)
        let snapshotAfterSecond = try await harness.store.readSnapshot()
        #expect(snapshotAfterSecond.postings.count == snapshotAfterFirst.postings.count)
        #expect(snapshotAfterSecond.movements.count == snapshotAfterFirst.movements.count)
        #expect(try await balance(harness, LedgerSchema.savingsPoolID) == Money(cents: 15_000))
        #expect(try await balance(harness, "pool-budget-b1") == .zero)
    }

    @Test("陈旧来源提交被原子拒绝：零写入且余额不变")
    func staleRecoveryRejectedAtomically() async throws {
        let harness = try P2Harness.make(name: "p4-recover-stale")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(id: "b1", name: "一", cents: 10_000, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.income(id: "i1", cents: 20_000, on: P2.date(2026, 1, 2), allocations: [(poolID: LedgerSchema.savingsPoolID, cents: 20_000)])
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e1", cents: 15_000, on: P2.date(2026, 2, 1), budgetIDs: ["b1"])
            ),
            confirmation: .confirmed
        )
        let option = try #require(try await recoveryOptions(harness, expenseID: "e1").first)
        let savingsLot = try #require(option.alternativeSources.first { $0.poolID == LedgerSchema.savingsPoolID })
        let prepared = try await harness.coordinator.prepare(
            command: recoveryCommand(
                option: option, lotID: savingsLot.lotID, poolID: LedgerSchema.savingsPoolID,
                cents: 5_000, isAlternative: true, id: "recover-stale"
            )
        )
        // Advance the revision with an unrelated operation before committing.
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.income(id: "i2", cents: 1_000, on: P2.date(2026, 2, 2), allocations: [(poolID: LedgerSchema.unallocatedPoolID, cents: 1_000)])
            )
        )
        let revisionBefore = try await harness.store.currentRevision()
        let snapshotBefore = try await harness.store.readSnapshot()

        let error = await p2Catch { try await harness.coordinator.commit(prepared) }
        guard let coordinatorError = error as? LedgerCoordinatorError,
              case .stalePlan = coordinatorError else {
            Issue.record("expected stalePlan, got \(String(describing: error))")
            return
        }
        #expect(try await harness.store.currentRevision() == revisionBefore)
        let snapshotAfter = try await harness.store.readSnapshot()
        #expect(snapshotAfter.postings.count == snapshotBefore.postings.count)
        #expect(snapshotAfter.movements.count == snapshotBefore.movements.count)
        #expect(try harness.scalarInt("SELECT COUNT(*) FROM operations WHERE command_kind = 'recover'") == 0)
    }

    @Test("账户图可循环，lot DAG 保持无环")
    func accountCycleIsAllowed() async throws {
        let harness = try P2Harness.make(name: "p4-account-cycle")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(id: "b1", name: "一", cents: 10_000, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(id: "b2", name: "二", cents: 10_000, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "c1", cents: 3_000, on: P2.date(2026, 1, 2), from: "pool-budget-b1", to: "pool-budget-b2")
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "c2", cents: 3_000, on: P2.date(2026, 1, 3), from: "pool-budget-b2", to: "pool-budget-b1")
            )
        )
        let snapshot = try await harness.store.readSnapshot()
        try ProvenanceBackfill.validateExisting(snapshot)
        #expect(try await balance(harness, "pool-budget-b1") == Money(cents: 10_000))
        #expect(try await balance(harness, "pool-budget-b2") == Money(cents: 10_000))

        let range = try P2.range(P2.date(2026, 1, 1), P2.date(2026, 1, 31))
        let stats = try await harness.coordinator.statistics(in: range)
        #expect(stats.income == .zero)
        #expect(stats.expense == .zero)
        #expect(stats.net == .zero)
    }

    @Test("非法但已存在的 provenance（前向 reverses 环）被类型化拒绝")
    func maliciousExistingProvenanceRejected() throws {
        let directory = try P2.makeArtifactsDirectory("p4-malicious-movement")
        let path = directory.appendingPathComponent("legacy.db").path
        let passphrase = "p4-malicious"
        let database = try SQLCipherDatabase.open(path: path, passphrase: passphrase)
        try database.dbQueue.write { db in
            for statement in LedgerSchema.coreSchemaStatements {
                try db.execute(sql: statement)
            }
            try db.execute(sql: "UPDATE ledger_meta SET schema_version = 2 WHERE id = 1")
            try db.execute(sql: "PRAGMA user_version = 2")
            try db.execute(sql: "CREATE TABLE IF NOT EXISTS grdb_migrations (identifier TEXT NOT NULL PRIMARY KEY)")
            try db.execute(sql: "INSERT INTO grdb_migrations (identifier) VALUES ('v2_core_ledger')")
            try db.execute(
                sql: "INSERT INTO pools (id, kind, budget_id) VALUES ('pool-budget-b1', 'budget', 'b1')"
            )
            try db.execute(
                sql: """
                    INSERT INTO budgets (id, name, pool_id, start_date, end_date, status, lifecycle_generation, deleted_at, created_at, updated_at)
                    VALUES ('b1', '预算', 'pool-budget-b1', '2026-01-01', '2026-12-31', 'active', 1, NULL, 0, 0)
                    """
            )
            for operationID in ["op1", "op2", "op3"] {
                try db.execute(
                    sql: """
                        INSERT INTO operations (
                            id, command_fingerprint, idempotency_key, command_kind,
                            audit_summary, before_summary, after_summary,
                            recorded_at, result_revision, result_summary
                        ) VALUES (?, ?, ?, 'recordExpense', '{}', '{}', '{}', 0, 0, '{}')
                        """,
                    arguments: [operationID, "fp-\(operationID)", "key-\(operationID)"]
                )
            }
            try db.execute(
                sql: """
                    INSERT INTO fund_lots (id, pool_id, original_amount_cents, origin_operation_id, parent_lot_id, settlement_id, issued_on)
                    VALUES ('lot-1', 'pool-budget-b1', 10000, 'op1', NULL, NULL, '2026-01-01')
                    """
            )
            // A movement that reverses a *later* movement: a reversal cycle that
            // must be rejected with a typed error, never crash or be trusted. The
            // forward reference is installed with an UPDATE so the FK stays valid.
            try db.execute(
                sql: """
                    INSERT INTO lot_movements (id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date, posting_id, source_movement_id, reverses_movement_id, consumed_expense_id, deficit_id)
                    VALUES ('mv-1', 'lot-1', 'pool-budget-b1', 'op1', 'issue', 10000, '2026-01-01', NULL, NULL, NULL, NULL, NULL)
                    """
            )
            try db.execute(
                sql: """
                    INSERT INTO lot_movements (id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date, posting_id, source_movement_id, reverses_movement_id, consumed_expense_id, deficit_id)
                    VALUES ('mv-3', 'lot-1', 'pool-budget-b1', 'op3', 'compensate', 100, '2026-03-01', NULL, NULL, NULL, NULL, NULL)
                    """
            )
            try db.execute(
                sql: """
                    INSERT INTO lot_movements (id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date, posting_id, source_movement_id, reverses_movement_id, consumed_expense_id, deficit_id)
                    VALUES ('mv-2', 'lot-1', 'pool-budget-b1', 'op2', 'compensate', -100, '2026-02-01', NULL, NULL, 'mv-3', NULL, NULL)
                    """
            )
            try db.execute(sql: "UPDATE lot_movements SET reverses_movement_id = 'mv-2' WHERE id = 'mv-3'")
        }

        let error = p2CatchSync { _ = try GRDBLedgerStore(database: database) }
        #expect(error is LedgerInvariantViolation)
        #expect(try database.userVersion() == LedgerSchema.coreVersion)
        #expect(try database.dbQueue.read { db in
            try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM grdb_migrations WHERE identifier = 'v3_provenance_backfill'") ?? 0
        } == 0)
    }
}

/// Synchronous catch helper for the migration-time tests.
func p2CatchSync<T>(_ body: () throws -> T) -> (any Error)? {
    do {
        _ = try body()
        return nil
    } catch {
        return error
    }
}
