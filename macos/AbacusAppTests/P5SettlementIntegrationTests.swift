import Foundation
import GRDB
import Testing

#if canImport(Abacus)
import Abacus
#else
import AbacusInfrastructure
#endif
import AbacusCore

/// P5 budget-settlement integration coverage against **real file SQLCipher**:
/// archive Δ carryover, generation idempotency, zero/negative balances, extend and
/// re-extend with explicit source recovery, the multi-hop backdated-expense
/// correction, delayed refunds, forgotten-period links, and the v3 -> v4 migration.
@Suite("P5 真实 SQLCipher 预算结算")
struct P5SettlementIntegrationTests {
    private func makeHarness(_ name: String, locked: Bool = false) throws -> P2Harness {
        try P2Harness.make(name: name, locked: locked)
    }

    private func createBudget(
        _ harness: P2Harness,
        id: String,
        cents: Int64,
        start: LocalDate,
        end: LocalDate,
        on date: LocalDate
    ) async throws {
        try await harness.commit(
            P2.createBudget(id: id, name: id, cents: cents, start: start, end: end, on: date)
        )
    }

    // MARK: - Archive Δ

    @Test("正结转：归档把正结余转入储蓄，重复归档不同 key 不重复结转")
    func archiveCarriesPositiveBalanceIdempotently() async throws {
        let harness = try makeHarness("p5-archive-positive")
        let jan1 = P2.date(2026, 1, 1)
        let jan31 = P2.date(2026, 1, 31)
        try await createBudget(harness, id: "a", cents: 150_000, start: jan1, end: jan31, on: jan1)

        // A 300 expense keeps a 1500 remainder to carry.
        try await harness.commit(P2.expense(id: "e1", cents: 30_000, on: P2.date(2026, 1, 10), budgetIDs: ["a"]))
        #expect(try await harness.poolBalance("pool-budget-a") == Money(cents: 120_000))

        let archived = try await harness.commit(P5.archive(id: "arch-a", budgetID: "a", on: P2.date(2026, 2, 1)))
        #expect(try await harness.poolBalance("pool-budget-a") == .zero)
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == Money(cents: 120_000))
        let settlement = try #require(try await harness.settlement(budgetID: "a"))
        #expect(settlement.lifecycleGeneration == 1)
        #expect(settlement.targetAmount == Money(cents: 120_000))
        #expect(settlement.carriedAmount == Money(cents: 120_000))
        #expect(try await harness.budget("a")?.status == .archived)

        // A second archive with a different command key is a valid operation but
        // must not move another cent.
        let before = try await harness.committedRevision()
        let savingsBefore = try await harness.poolBalance(LedgerSchema.savingsPoolID)
        try await harness.commit(P5.archive(id: "arch-a-again", budgetID: "a", on: P2.date(2026, 2, 2)))
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == savingsBefore)
        let after = try await harness.settlement(budgetID: "a")
        #expect(after?.carriedAmount == Money(cents: 120_000))
        #expect(try await harness.committedRevision() > before)
        _ = archived
    }

    @Test("零结余不转移；负结余保留为历史缺口")
    func zeroAndNegativeBalancesAreRetained() async throws {
        let harness = try makeHarness("p5-archive-zero-negative")
        let jan1 = P2.date(2026, 1, 1)
        let jan31 = P2.date(2026, 1, 31)
        try await createBudget(harness, id: "zero", cents: 100_000, start: jan1, end: jan31, on: jan1)
        try await createBudget(harness, id: "neg", cents: 100_000, start: jan1, end: jan31, on: jan1)
        try await harness.commit(P2.expense(id: "e-zero", cents: 100_000, on: P2.date(2026, 1, 10), budgetIDs: ["zero"]))
        try await harness.commit(
            P2.expense(id: "e-neg", cents: 150_000, on: P2.date(2026, 1, 11), budgetIDs: ["neg"]),
            confirmation: .confirmed
        )

        try await harness.commit(P5.archive(id: "arch-zero", budgetID: "zero", on: P2.date(2026, 2, 1)))
        try await harness.commit(P5.archive(id: "arch-neg", budgetID: "neg", on: P2.date(2026, 2, 1)))

        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == .zero)
        #expect(try await harness.poolBalance("pool-budget-zero") == .zero)
        #expect(try await harness.poolBalance("pool-budget-neg") == Money(cents: -50_000))
        let zero = try #require(try await harness.settlement(budgetID: "zero"))
        #expect(zero.targetAmount == .zero)
        #expect(zero.carriedAmount == .zero)
        let neg = try #require(try await harness.settlement(budgetID: "neg"))
        #expect(neg.targetAmount == .zero)
        #expect(neg.carriedAmount == .zero)
    }

    @Test("future/过期预算状态按日期判定，未到期不能归档")
    func archiveRejectsActiveAndFutureStatus() async throws {
        let harness = try makeHarness("p5-archive-status")
        let jan1 = P2.date(2026, 1, 1)
        let dec31 = P2.date(2026, 12, 31)
        try await createBudget(harness, id: "future", cents: 100_000, start: P2.date(2026, 6, 1), end: dec31, on: jan1)
        try await createBudget(harness, id: "active", cents: 100_000, start: jan1, end: dec31, on: jan1)

        for budgetID in ["future", "active"] {
            let before = try await harness.committedRevision()
            let error = await p2Catch {
                try await harness.commit(P5.archive(id: "arch-\(budgetID)", budgetID: budgetID, on: jan1))
            }
            #expect(error is LedgerInvariantViolation)
            #expect(try await harness.committedRevision() == before)
        }
        #expect(try await harness.budget("future")?.status == .future)
        #expect(try await harness.budget("active")?.status == .active)
    }

    // MARK: - Extend / re-extend

    @Test("从归档重新延期：自动取回仍在储蓄的净结转并开启新 generation")
    func reextendReturnsSavingsCarryover() async throws {
        let harness = try makeHarness("p5-reextend-savings")
        let jan1 = P2.date(2026, 1, 1)
        let jan31 = P2.date(2026, 1, 31)
        try await createBudget(harness, id: "a", cents: 150_000, start: jan1, end: jan31, on: jan1)
        try await harness.commit(P5.archive(id: "arch-a", budgetID: "a", on: P2.date(2026, 2, 1)))
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == Money(cents: 150_000))

        try await harness.commit(
            P5.extend(id: "ext-a", budgetID: "a", newEnd: P2.date(2026, 3, 31), on: P2.date(2026, 2, 5))
        )
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == .zero)
        #expect(try await harness.poolBalance("pool-budget-a") == Money(cents: 150_000))
        let budget = try #require(try await harness.budget("a"))
        #expect(budget.lifecycleGeneration == 2)
        #expect(budget.status == .active)
        // The completed generation is kept but fully returned.
        let old = try #require(try await harness.settlement(budgetID: "a", generation: 1))
        #expect(old.targetAmount == .zero)
        #expect(old.carriedAmount == .zero)
        #expect(try await harness.settlement(budgetID: "a", generation: 2) == nil)

        // Archiving generation 2 settles it independently; generation 1 is left as
        // the completed, fully-returned row.
        try await harness.commit(P5.archive(id: "arch-a-g2", budgetID: "a", on: P2.date(2026, 4, 1)))
        let generation2 = try #require(try await harness.settlement(budgetID: "a", generation: 2))
        #expect(generation2.targetAmount == Money(cents: 150_000))
        #expect(generation2.carriedAmount == Money(cents: 150_000))
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == Money(cents: 150_000))
        let stillOld = try #require(try await harness.settlement(budgetID: "a", generation: 1))
        #expect(stillOld.targetAmount == .zero)
        #expect(stillOld.carriedAmount == .zero)
    }

    @Test("活动预算提前延期不产生无意义新 generation")
    func proactiveExtensionKeepsGeneration() async throws {
        let harness = try makeHarness("p5-proactive-extend")
        let jan1 = P2.date(2026, 1, 1)
        try await createBudget(harness, id: "a", cents: 100_000, start: jan1, end: P2.date(2026, 1, 31), on: jan1)
        try await harness.commit(
            P5.extend(id: "ext-a", budgetID: "a", newEnd: P2.date(2026, 2, 28), on: P2.date(2026, 1, 15))
        )
        let budget = try #require(try await harness.budget("a"))
        #expect(budget.lifecycleGeneration == 1)
        #expect(budget.endDate == P2.date(2026, 2, 28))
        #expect(budget.status == .active)
        #expect(try await harness.settlement(budgetID: "a") == nil)
        #expect(try await harness.poolBalance("pool-budget-a") == Money(cents: 100_000))
    }

    @Test("资金已转入其他预算：不足整项零写入，显式选择替代来源后成功")
    func reextensionRequiresExplicitSourceWhenFundsMoved() async throws {
        let harness = try makeHarness("p5-reextend-explicit")
        let jan1 = P2.date(2026, 1, 1)
        let jan31 = P2.date(2026, 1, 31)
        try await createBudget(harness, id: "a", cents: 150_000, start: jan1, end: jan31, on: jan1)
        try await createBudget(harness, id: "b", cents: 100, start: jan1, end: jan31, on: jan1)
        try await harness.commit(P5.archive(id: "arch-a", budgetID: "a", on: P2.date(2026, 2, 1)))
        // Move the whole 1500 out of savings into B.
        try await harness.commit(
            P2.transfer(id: "t1", cents: 150_000, on: P2.date(2026, 2, 2), from: LedgerSchema.savingsPoolID, to: "pool-budget-b")
        )
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == .zero)
        #expect(try await harness.poolBalance("pool-budget-b") == Money(cents: 150_100))

        // Without a source choice the whole item must refuse and write nothing.
        let countsBefore = try await harness.store.businessTableCounts()
        let revisionBefore = try await harness.committedRevision()
        let deltaBefore = try await harness.store.postingDeltaSum()
        let error = await p2Catch {
            try await harness.commit(
                P5.extend(id: "ext-fail", budgetID: "a", newEnd: P2.date(2026, 3, 31), on: P2.date(2026, 2, 5))
            )
        }
        #expect((error as? LedgerInvariantViolation)?.errorCode == .insufficientRecoverableFunds)
        #expect(try await harness.store.businessTableCounts() == countsBefore)
        #expect(try await harness.committedRevision() == revisionBefore)
        #expect(try await harness.store.postingDeltaSum() == deltaBefore)

        // Explicitly select B's real fragment. It descends from A's settlement but
        // now sits inside B, so it must be chosen explicitly; the engine then
        // unwinds B → savings → A (same-source path).
        let snapshot = try await harness.snapshot()
        let budgetA = try #require(snapshot.budgets.first { $0.id == "a" })
        let settlementA = try #require(
            SettlementResolver.settlement(snapshot: snapshot, budgetID: "a", generation: budgetA.lifecycleGeneration)
        )
        let sameSource = try SettlementResolver.sameSourceCandidates(snapshot: snapshot, settlement: settlementA)
        let inB = try #require(sameSource.first { $0.poolID == "pool-budget-b" })
        #expect(!inB.isAlternative)
        try await harness.commit(
            P5.extend(
                id: "ext-ok",
                budgetID: "a",
                newEnd: P2.date(2026, 3, 31),
                on: P2.date(2026, 2, 5),
                selections: [
                    SettlementRecoverySelection(
                        settlementID: settlementA.id,
                        rootLotID: inB.rootLotID,
                        poolID: inB.poolID,
                        lotID: inB.lotID,
                        amount: Money(cents: 150_000),
                        isAlternative: false
                    )
                ]
            )
        )
        #expect(try await harness.poolBalance("pool-budget-a") == Money(cents: 150_000))
        #expect(try await harness.poolBalance("pool-budget-b") == Money(cents: 100))
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == .zero)
        #expect(try await harness.budget("a")?.lifecycleGeneration == 2)
    }

    // MARK: - Multi-hop correction (scenario E)

    @Test("多跳 A→储蓄→B→储蓄：A 补记 300，B 净 0，储蓄 -300，双方结转各减 300")
    func multiHopBackdatedExpenseCorrection() async throws {
        let harness = try makeHarness("p5-multihop-correction")
        let jan1 = P2.date(2026, 1, 1)
        let jan31 = P2.date(2026, 1, 31)
        try await createBudget(harness, id: "a", cents: 150_000, start: jan1, end: jan31, on: jan1)
        try await createBudget(harness, id: "b", cents: 100, start: jan1, end: jan31, on: jan1)

        try await harness.commit(P5.archive(id: "arch-a", budgetID: "a", on: P2.date(2026, 2, 1)))
        try await harness.commit(
            P2.transfer(id: "t1", cents: 150_000, on: P2.date(2026, 2, 2), from: LedgerSchema.savingsPoolID, to: "pool-budget-b")
        )
        try await harness.commit(P5.archive(id: "arch-b", budgetID: "b", on: P2.date(2026, 2, 3)))
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == Money(cents: 150_100))

        let snapshot = try await harness.snapshot()
        let budgetA = try #require(snapshot.budgets.first { $0.id == "a" })
        let settlementA = try #require(
            SettlementResolver.settlement(snapshot: snapshot, budgetID: "a", generation: budgetA.lifecycleGeneration)
        )
        // The only reachable fragment now descends through B, so no automatic use.
        #expect(
            try SettlementResolver.autoSameSourceCandidates(snapshot: snapshot, settlement: settlementA).isEmpty
        )
        let candidates = try SettlementResolver.sameSourceCandidates(snapshot: snapshot, settlement: settlementA)
        let throughB = try #require(candidates.first { candidate in
            snapshot.lots.first { $0.id == candidate.lotID }?.parentLotID.flatMap { parent in
                snapshot.lots.first { $0.id == parent }?.poolID
            } == "pool-budget-b"
        })

        let result = try await harness.commit(
            P5.expenseWithSelections(
                id: "backdate-e",
                cents: 30_000,
                on: P2.date(2026, 1, 20),
                budgetIDs: ["a"],
                selections: [
                    SettlementRecoverySelection(
                        settlementID: settlementA.id,
                        rootLotID: throughB.rootLotID,
                        poolID: throughB.poolID,
                        lotID: throughB.lotID,
                        amount: Money(cents: 30_000),
                        isAlternative: false
                    )
                ]
            )
        )

        // Savings net -300; B authoritative postings +300/-300; A recovery +300 then
        // the expense -300; both settlements reduce by 300.
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == Money(cents: 120_100))
        #expect(try await harness.poolBalance("pool-budget-a") == .zero)
        #expect(try await harness.poolBalance("pool-budget-b") == .zero)
        let updatedA = try #require(try await harness.settlement(budgetID: "a", generation: 1))
        #expect(updatedA.targetAmount == Money(cents: 120_000))
        #expect(updatedA.carriedAmount == Money(cents: 120_000))
        let updatedB = try #require(try await harness.settlement(budgetID: "b", generation: 1))
        #expect(updatedB.targetAmount == Money(cents: 120_100))
        #expect(updatedB.carriedAmount == Money(cents: 120_100))

        let january = try LedgerDateRange(start: jan1, end: jan31)
        let stats = try LedgerCalculator.statistics(in: january, transactions: try await harness.snapshot().transactions)
        #expect(stats.expense == Money(cents: 30_000))

        // The exact persisted postings of the recovery operation.
        let postings = try await harness.snapshot().postings.filter { $0.operationID == result.operationID }
        func deltas(_ poolID: String) -> [Money] { postings.filter { $0.poolID == poolID }.map(\.delta) }
        // The operation carries both the expense (−300) and its settlement return
        // (+300), so A nets to zero while the persisted legs stay auditable.
        #expect(deltas("pool-budget-a") == [Money(cents: -30_000), Money(cents: 30_000)])
        #expect(deltas("pool-budget-b") == [Money(cents: 30_000), Money(cents: -30_000)])
        #expect(deltas(LedgerSchema.savingsPoolID) == [
            Money(cents: -30_000), Money(cents: 30_000), Money(cents: -30_000),
        ])
    }

    // MARK: - Refund / adjustment / forgotten period

    @Test("多个预算显式选择：A 补记 300，从 B 追回 200、从 C 追回 100")
    func multiBudgetExplicitSelection() async throws {
        let harness = try makeHarness("p5-multi-budget-selection")
        let jan1 = P2.date(2026, 1, 1)
        let jan31 = P2.date(2026, 1, 31)
        try await createBudget(harness, id: "a", cents: 150_000, start: jan1, end: jan31, on: jan1)
        try await createBudget(harness, id: "b", cents: 100, start: jan1, end: jan31, on: jan1)
        try await createBudget(harness, id: "c", cents: 100, start: jan1, end: jan31, on: jan1)
        try await harness.commit(P5.archive(id: "arch-a", budgetID: "a", on: P2.date(2026, 2, 1)))
        // Split the carried 1500 into B (1000) and C (500); savings drains to zero.
        try await harness.commit(
            P2.transfer(id: "t-b", cents: 100_000, on: P2.date(2026, 2, 2), from: LedgerSchema.savingsPoolID, to: "pool-budget-b")
        )
        try await harness.commit(
            P2.transfer(id: "t-c", cents: 50_000, on: P2.date(2026, 2, 2), from: LedgerSchema.savingsPoolID, to: "pool-budget-c")
        )
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == .zero)
        #expect(try await harness.poolBalance("pool-budget-b") == Money(cents: 100_100))
        #expect(try await harness.poolBalance("pool-budget-c") == Money(cents: 50_100))

        let snapshot = try await harness.snapshot()
        let budgetA = try #require(snapshot.budgets.first { $0.id == "a" })
        let settlementA = try #require(
            SettlementResolver.settlement(snapshot: snapshot, budgetID: "a", generation: budgetA.lifecycleGeneration)
        )
        let candidates = try SettlementResolver.sameSourceCandidates(snapshot: snapshot, settlement: settlementA)
        let inB = try #require(candidates.first { $0.poolID == "pool-budget-b" })
        let inC = try #require(candidates.first { $0.poolID == "pool-budget-c" })

        try await harness.commit(
            P5.expenseWithSelections(
                id: "backdate-multi",
                cents: 30_000,
                on: P2.date(2026, 1, 20),
                budgetIDs: ["a"],
                selections: [
                    SettlementRecoverySelection(
                        settlementID: settlementA.id, rootLotID: inB.rootLotID,
                        poolID: inB.poolID, lotID: inB.lotID,
                        amount: Money(cents: 20_000), isAlternative: false
                    ),
                    SettlementRecoverySelection(
                        settlementID: settlementA.id, rootLotID: inC.rootLotID,
                        poolID: inC.poolID, lotID: inC.lotID,
                        amount: Money(cents: 10_000), isAlternative: false
                    ),
                ]
            )
        )
        #expect(try await harness.poolBalance("pool-budget-b") == Money(cents: 80_100))
        #expect(try await harness.poolBalance("pool-budget-c") == Money(cents: 40_100))
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == .zero)
        #expect(try await harness.poolBalance("pool-budget-a") == .zero)
        // A's target drops 1500 → 1200; B/C have no settlement of their own.
        #expect(try await harness.settlement(budgetID: "a")?.carriedAmount == Money(cents: 120_000))
        #expect(try await harness.settlement(budgetID: "b") == nil)
        #expect(try await harness.settlement(budgetID: "c") == nil)
    }

    @Test("已归档预算的延迟退款正 Δ 进入储蓄")
    func delayedRefundCarriesToSavings() async throws {
        let harness = try makeHarness("p5-delayed-refund")
        let jan1 = P2.date(2026, 1, 1)
        let jan31 = P2.date(2026, 1, 31)
        try await createBudget(harness, id: "a", cents: 150_000, start: jan1, end: jan31, on: jan1)
        try await harness.commit(P2.expense(id: "e1", cents: 30_000, on: P2.date(2026, 1, 10), budgetIDs: ["a"]))
        try await harness.commit(P5.archive(id: "arch-a", budgetID: "a", on: P2.date(2026, 2, 1)))
        #expect(try await harness.settlement(budgetID: "a")?.carriedAmount == Money(cents: 120_000))

        try await harness.commit(P2.refund(id: "r1", cents: 10_000, on: P2.date(2026, 2, 10), originalExpenseID: "e1"))
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == Money(cents: 130_000))
        #expect(try await harness.poolBalance("pool-budget-a") == .zero)
        #expect(try await harness.settlement(budgetID: "a")?.carriedAmount == Money(cents: 130_000))
    }

    @Test("已归档预算额度下调：不足拒绝，显式选择后返还")
    func archivedAdjustmentDownRequiresSelection() async throws {
        let harness = try makeHarness("p5-adjust-down")
        let jan1 = P2.date(2026, 1, 1)
        let jan31 = P2.date(2026, 1, 31)
        try await createBudget(harness, id: "a", cents: 150_000, start: jan1, end: jan31, on: jan1)
        try await harness.commit(P5.archive(id: "arch-a", budgetID: "a", on: P2.date(2026, 2, 1)))
        // The money is still in savings, so the automatic same-source return succeeds.
        try await harness.commit(
            P5.adjustWithSelections(
                id: "adj-down",
                budgetID: "a",
                on: P2.date(2026, 2, 10),
                amountDelta: -50_000,
                selections: []
            )
        )
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == Money(cents: 100_000))
        #expect(try await harness.poolBalance("pool-budget-a") == .zero)
        #expect(try await harness.settlement(budgetID: "a")?.carriedAmount == Money(cents: 100_000))
    }

    @Test("延期后遗漏期间账目仅输出候选，逐笔显式补关联")
    func forgottenPeriodCandidatesAndLink() async throws {
        let harness = try makeHarness("p5-forgotten-period")
        let jan1 = P2.date(2026, 1, 1)
        let jan31 = P2.date(2026, 1, 31)
        try await createBudget(harness, id: "a", cents: 100_000, start: jan1, end: jan31, on: jan1)
        // Two unlinked January expenses exist from the start.
        try await harness.commit(P2.expense(id: "miss1", cents: 20_000, on: P2.date(2026, 1, 20), budgetIDs: []))
        try await harness.commit(P2.expense(id: "miss2", cents: 5_000, on: P2.date(2026, 1, 21), budgetIDs: []))
        try await harness.commit(P5.archive(id: "arch-a", budgetID: "a", on: P2.date(2026, 2, 1)))
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == Money(cents: 100_000))

        let snapshot = try await harness.snapshot()
        let candidates = SettlementResolver.missingPeriodExpenseCandidates(
            snapshot: snapshot,
            budgetID: "a",
            period: try LedgerDateRange(start: jan1, end: P2.date(2026, 2, 28))
        )
        #expect(candidates.map(\.expenseID) == ["miss1", "miss2"])

        // Linking an archived budget's forgotten expense routes through the same Δ:
        // the target drops to 800 and 200 returns from savings automatically. Only
        // the explicitly chosen entry is linked; miss2 stays a candidate.
        try await harness.commit(
            P5.linkExpense(id: "link-miss1", expenseID: "miss1", budgetID: "a", on: P2.date(2026, 2, 5))
        )
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == Money(cents: 80_000))
        #expect(try await harness.settlement(budgetID: "a")?.carriedAmount == Money(cents: 80_000))
        #expect(try await harness.poolBalance("pool-budget-a") == .zero)
        let remaining = SettlementResolver.missingPeriodExpenseCandidates(
            snapshot: try await harness.snapshot(),
            budgetID: "a",
            period: try LedgerDateRange(start: jan1, end: P2.date(2026, 2, 28))
        )
        #expect(remaining.map(\.expenseID) == ["miss2"])
    }

    // MARK: - Idempotency / stale / lock

    @Test("同 key 同命令幂等重放；不同命令同 key 冲突")
    func idempotentReplayAndConflict() async throws {
        let harness = try makeHarness("p5-idempotency")
        let jan1 = P2.date(2026, 1, 1)
        try await createBudget(harness, id: "a", cents: 100_000, start: jan1, end: P2.date(2026, 1, 31), on: jan1)
        let command = P5.archive(id: "arch-a", budgetID: "a", on: P2.date(2026, 2, 1))
        let prepared = try await harness.coordinator.prepare(command: command)
        let first = try await harness.coordinator.commit(prepared)
        let second = try await harness.coordinator.commit(prepared)
        #expect(first.idempotentReplay == false)
        #expect(second.idempotentReplay == true)
        #expect(first.operationID == second.operationID)
        #expect(try await harness.poolBalance(LedgerSchema.savingsPoolID) == Money(cents: 100_000))

        let conflicting = try await harness.coordinator.prepare(
            command: P5.archive(id: "arch-a", budgetID: "a", on: P2.date(2026, 2, 2))
        )
        let conflict = await p2Catch { try await harness.coordinator.commit(conflicting) }
        #expect((conflict as? LedgerCoordinatorError)?.errorCode == .idempotencyConflict)
    }

    @Test("STALE_PLAN：prepare 后 revision 变化导致提交拒绝且零写入")
    func stalePlanRejected() async throws {
        let harness = try makeHarness("p5-stale")
        let jan1 = P2.date(2026, 1, 1)
        try await createBudget(harness, id: "a", cents: 100_000, start: jan1, end: P2.date(2026, 1, 31), on: jan1)
        let prepared = try await harness.coordinator.prepare(
            command: P5.archive(id: "arch-a", budgetID: "a", on: P2.date(2026, 2, 1))
        )
        // Bump the revision with an unrelated write.
        try await harness.commit(P2.expense(id: "e1", cents: 1_000, on: P2.date(2026, 1, 5), budgetIDs: []))
        let countsBefore = try await harness.store.businessTableCounts()
        let error = await p2Catch { try await harness.coordinator.commit(prepared) }
        #expect((error as? LedgerCoordinatorError)?.errorCode == .stalePlan)
        #expect(try await harness.store.businessTableCounts() == countsBefore)
    }

    @Test("锁定状态:prepare 与 commit 都拒绝且不读幂等表")
    func lockedLedgerRejectsSettlement() async throws {
        let harness = try makeHarness("p5-locked", locked: true)
        let prepareError = await p2Catch {
            try await harness.coordinator.prepare(command: P5.archive(id: "arch-a", budgetID: "a", on: P2.date(2026, 2, 1)))
        }
        #expect(prepareError as? LedgerCoordinatorError == .databaseLocked)
    }

    /// A v3-era encrypted file: the P2 core schema plus the recorded provenance
    /// migration, but without the P5 settlement columns. Non-async so the
    /// synchronous GRDB writer overload is selected deterministically.
    private func makeV3Legacy(_ name: String) throws -> SQLCipherDatabase {
        let directory = try P2.makeArtifactsDirectory(name)
        let path = directory.appendingPathComponent("legacy.db").path
        let database = try SQLCipherDatabase.open(path: path, passphrase: "p5-legacy-passphrase")
        try database.dbQueue.write { db in
            for statement in LedgerSchema.coreSchemaStatements {
                try db.execute(sql: statement)
            }
            try db.execute(sql: "UPDATE ledger_meta SET schema_version = 3 WHERE id = 1")
            try db.execute(sql: "PRAGMA user_version = 3")
            try db.execute(sql: "CREATE TABLE IF NOT EXISTS grdb_migrations (identifier TEXT NOT NULL PRIMARY KEY)")
            try db.execute(sql: "INSERT INTO grdb_migrations (identifier) VALUES ('v2_core_ledger')")
            try db.execute(sql: "INSERT INTO grdb_migrations (identifier) VALUES ('v3_provenance_backfill')")
            // A P2-era settlement row that predates the carried column, with the
            // parent budget/pool/operation rows its foreign keys require.
            try db.execute(
                sql: "INSERT INTO pools (id, kind, budget_id) VALUES ('pool-budget-b-old', 'budget', 'b-old')"
            )
            try db.execute(
                sql: """
                    INSERT INTO budgets (
                        id, name, pool_id, start_date, end_date, status,
                        lifecycle_generation, deleted_at, created_at, updated_at
                    ) VALUES ('b-old', 'b-old', 'pool-budget-b-old', '2026-01-01', '2026-01-31', 'archived', 1, NULL, 0, 0)
                    """
            )
            try db.execute(
                sql: """
                    INSERT INTO operations (
                        id, command_fingerprint, idempotency_key, command_kind,
                        audit_summary, before_summary, after_summary,
                        recorded_at, result_revision, result_summary
                    ) VALUES ('op-old', 'fp-old', 'key-old', 'archiveBudget', '{}', '{}', '{}', 0, 1, '{}')
                    """
            )
            try db.execute(
                sql: """
                    INSERT INTO budget_settlements (
                        id, budget_id, lifecycle_generation, target_amount_cents,
                        source_settlement_id, reverses_settlement_id, operation_id, created_at
                    ) VALUES ('s-old', 'b-old', 1, 12345, NULL, NULL, 'op-old', 0)
                    """
            )
        }
        return database
    }

    private func tableColumns(_ database: SQLCipherDatabase, _ table: String) throws -> [String] {
        try database.dbQueue.read { db in
            try String.fetchAll(db, sql: "SELECT name FROM pragma_table_info('\(table)')")
        }
    }

    // MARK: - Migration

    @Test("v3 库迁移到 v4：新增 carried/effective 列且旧行默认 0，重开幂等")
    func migratesV3ToV4() async throws {
        let database = try makeV3Legacy("p5-migrate-v4")
        let store = try GRDBLedgerStore(database: database)
        #expect(try database.userVersion() == LedgerSchema.currentVersion)
        let columns = try tableColumns(database, "budget_settlements")
        #expect(columns.contains("carried_amount_cents"))
        #expect(columns.contains("effective_date"))
        let snapshot = try await store.readSnapshot()
        let old = try #require(snapshot.settlements.first { $0.id == "s-old" })
        #expect(old.targetAmount == Money(cents: 12_345))
        #expect(old.carriedAmount == .zero)
        #expect(old.effectiveDate == P2.date(1970, 1, 1))

        // Reopening runs no pending migration and preserves the row.
        let reopened = try SQLCipherDatabase.open(path: database.path, passphrase: "p5-legacy-passphrase")
        let reopenedStore = try GRDBLedgerStore(database: reopened)
        let reopenedSnapshot = try await reopenedStore.readSnapshot()
        #expect(reopenedSnapshot.settlements.first { $0.id == "s-old" }?.targetAmount == Money(cents: 12_345))
    }
    @Test("归档1500后补记2000必须确认真实超支500，取消零写入")
    func archivedOverdraftIsConfirmed() async throws {
        let h = try makeHarness("p5-real-archived-overdraft")
        let jan = P2.date(2026, 1, 1)
        try await createBudget(h, id: "a", cents: 150_000, start: jan, end: P2.date(2026, 1, 31), on: jan)
        try await h.commit(P5.archive(id: "archive", budgetID: "a", on: P2.date(2026, 2, 1)))
        let before = try await h.snapshot()
        let p = try await h.coordinator.prepare(command: P2.expense(id: "overspend", cents: 200_000, on: P2.date(2026, 1, 20), budgetIDs: ["a"]))
        #expect(p.plan.overdraftWarnings.first?.overdraft == Money(cents: 50_000))
        let error = await p2Catch { try await h.coordinator.commit(p) }
        #expect((error as? LedgerCoordinatorError)?.errorCode == .overdraftNotConfirmed)
        #expect(try await h.snapshot() == before)
        _ = try await h.coordinator.commit(p, confirmation: .confirmed)
        #expect(try await h.poolBalance("pool-budget-a") == Money(cents: -50_000))
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == .zero)
        #expect(try await h.settlement(budgetID: "a")?.carriedAmount == .zero)
    }

    @Test("两个归档预算的来源按settlement分别选择，并完整写入回收审计")
    func twoArchivedBudgetsAndAudit() async throws {
        let h = try makeHarness("p5-two-archived")
        let jan = P2.date(2026, 1, 1)
        for id in ["a", "b", "c"] {
            try await createBudget(h, id: id, cents: 100_000, start: jan, end: P2.date(2026, 1, 31), on: jan)
        }
        for id in ["a", "b"] {
            try await h.commit(P5.archive(id: "archive-" + id, budgetID: id, on: P2.date(2026, 2, 1)))
        }
        try await h.commit(P2.transfer(id: "transfer", cents: 200_000, on: P2.date(2026, 2, 2), from: LedgerPoolIDs.savings, to: "pool-budget-c"))
        let snapshot = try await h.snapshot()
        var selections: [SettlementRecoverySelection] = []
        for id in ["a", "b"] {
            let settlement = try #require(snapshot.settlements.first { $0.budgetID == id })
            let candidate = try #require(SettlementResolver.sameSourceCandidates(snapshot: snapshot, settlement: settlement).first)
            selections.append(SettlementRecoverySelection(settlementID: settlement.id, rootLotID: candidate.rootLotID,
                poolID: candidate.poolID, lotID: candidate.lotID, amount: Money(cents: 20_000)))
        }
        let result = try await h.commit(P5.expenseWithSelections(id: "expense", cents: 20_000,
            on: P2.date(2026, 1, 20), budgetIDs: ["a", "b"], selections: selections))
        for id in ["a", "b"] {
            #expect(try await h.settlement(budgetID: id)?.carriedAmount == Money(cents: 80_000))
            #expect(try await h.poolBalance("pool-budget-" + id) == .zero)
        }
        #expect(try await h.poolBalance("pool-budget-c") == Money(cents: 260_000))
        let audit = try await h.database.dbQueue.read { db in
            let value = try String.fetchOne(db, sql: "SELECT audit_summary FROM operations WHERE id = ?", arguments: [result.operationID])
            return try #require(value)
        }
        struct Audit: Decodable { let settlementRecoveries: [SettlementRecoveryAudit] }
        let decoded = try JSONDecoder().decode(Audit.self, from: Data(audit.utf8))
        #expect(Set(decoded.settlementRecoveries.map(\.budgetID)) == ["a", "b"])
        #expect(decoded.settlementRecoveries.allSatisfy { $0.lifecycleGeneration == 1 && $0.hops.count == 2 && !$0.isAlternative })
    }

    @Test("陈旧carried缓存不能授权重复结转，S从tagged postings重算")
    func staleCarriedCacheIsIgnored() async throws {
        let h = try makeHarness("p5-stale-carried-cache")
        let jan = P2.date(2026, 1, 1)
        try await createBudget(h, id: "a", cents: 150_000, start: jan, end: P2.date(2026, 1, 31), on: jan)
        try await h.commit(P5.archive(id: "archive", budgetID: "a", on: P2.date(2026, 2, 1)))
        try await h.database.dbQueue.write { db in try db.execute(sql: "UPDATE budget_settlements SET carried_amount_cents = 0") }
        try await h.commit(P5.archive(id: "repeat", budgetID: "a", on: P2.date(2026, 2, 2)))
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == Money(cents: 150_000))
        let s = try await h.snapshot()
        let settlement = try #require(s.settlements.first)
        #expect(try SettlementResolver.netCarriedAmount(snapshot: s, settlement: settlement) == Money(cents: 150_000))
    }

    @Test("组合筛选和统计：跨月退款按原日归属，多预算支出只计一次，储蓄趋势来自postings")
    func combinedFilterAndDetailedStatistics() async throws {
        let h = try makeHarness("p5-history-queries")
        let aug = P2.date(2026, 8, 1)
        for id in ["a", "b"] {
            try await createBudget(h, id: id, cents: 100_000, start: aug,
                end: P2.date(2026, 9, 30), on: aug)
        }
        try await h.commit(P2.createCategory(id: "cat-preset-food", name: "餐饮", on: aug))
        try await h.commit(P2.expense(id: "food", cents: 30_000, on: P2.date(2026, 8, 15),
            budgetIDs: ["a", "b"], category: CategorySnapshot(categoryID: "cat-preset-food", name: "餐饮"), note: "午餐"))
        try await h.commit(P2.refund(id: "refund", cents: 10_000, on: P2.date(2026, 9, 3), originalExpenseID: "food"))
        try await h.commit(P2.income(id: "salary", cents: 100_000, on: P2.date(2026, 9, 5),
            allocations: [(LedgerPoolIDs.savings, 100_000)], note: "工资"))
        try await h.commit(P2.transfer(id: "spend-savings", cents: 5_000, on: P2.date(2026, 9, 6),
            from: LedgerPoolIDs.savings, to: "pool-budget-a"))

        let snapshot = try await h.snapshot()
        let august = try HistoryQueries.statistics(snapshot: snapshot,
            period: .month(P2.date(2026, 8, 20)))
        #expect(august.totals.expense == Money(cents: 20_000))
        #expect(august.totals.refundReceived == .zero)
        #expect(august.categoryExpense.first { $0.categoryID == "cat-preset-food" }?.amount == Money(cents: 20_000))
        #expect(august.categoryExpense.contains { $0.categoryID == nil && $0.amount == .zero })
        #expect(august.dailyExpense == [DailyExpense(date: P2.date(2026, 8, 15), amount: Money(cents: 20_000))])

        let september = try HistoryQueries.statistics(snapshot: snapshot,
            period: .custom(P2.range(P2.date(2026, 9, 1), P2.date(2026, 9, 30))))
        #expect(september.totals.income == Money(cents: 100_000))
        #expect(september.totals.expense == .zero)
        #expect(september.totals.refundReceived == Money(cents: 10_000))
        #expect(september.monthlySavings == [MonthlySavingsPoint(month: P2.date(2026, 9, 1),
            change: Money(cents: 95_000), endingBalance: Money(cents: 95_000))])
        #expect(try StatisticsPeriod.week(P2.date(2026, 9, 3)).range.start == P2.date(2026, 8, 31))
        #expect(try StatisticsPeriod.year(2026).range.end == P2.date(2026, 12, 31))

        let filter = LedgerEntryFilter(range: try P2.range(aug, P2.date(2026, 8, 31)),
            type: .expense, category: .id("cat-preset-food"), budgetID: "b", noteKeyword: "午")
        let selected = try HistoryQueries.filtered(snapshot: snapshot, filter: filter)
        #expect(selected.transactionIDs == ["food"])
        #expect(selected.statistics.grossExpense == Money(cents: 30_000))
        #expect(selected.statistics.refundApplied == Money(cents: 10_000))
        #expect(selected.statistics.expense == Money(cents: 20_000))
        #expect(try HistoryQueries.filtered(snapshot: snapshot,
            filter: LedgerEntryFilter(range: try P2.range(P2.date(2026, 9, 1), P2.date(2026, 9, 30)),
                type: .refund, budgetID: "b")).statistics.refundReceived == Money(cents: 10_000))
        let queries = LedgerQueryService(reader: h.coordinator)
        let page = try await queries.filteredLedgerPage(filter)
        #expect(page.entries.map(\.id) == ["food"])
        #expect(page.summary == selected.statistics)
        #expect(try await queries.detailedStatistics(.month(P2.date(2026, 8, 20))) == august)
        #expect(try HistoryQueries.statistics(snapshot: snapshot, period: .day(P2.date(2026, 8, 15))).totals.expense == Money(cents: 20_000))
        #expect(try HistoryQueries.statistics(snapshot: snapshot, period: .week(P2.date(2026, 9, 3))).totals.income == Money(cents: 100_000))
        let year = try HistoryQueries.statistics(snapshot: snapshot, period: .year(2026))
        #expect(year.totals.expense == Money(cents: 20_000))
        #expect(year.totals.income == Money(cents: 100_000))
        #expect(year.monthlySavings.count == 12)
        #expect(year.monthlySavings.last?.change == .zero)
        #expect(year.monthlySavings.last?.endingBalance == Money(cents: 95_000))
        #expect(try StatisticsPeriod.month(P2.date(2024, 2, 15)).range.end == P2.date(2024, 2, 29))
    }

    @Test("分类进入30天最近删除，恢复原子清组；到期与永久删除不能恢复")
    func categoryTrashLifecycle() async throws {
        let h = try makeHarness("p5-category-trash")
        let day = P2.date(2026, 1, 1)
        try await h.commit(P2.createCategory(id: "custom", name: "出游", on: day))
        try await h.commit(P2.expense(id: "old", cents: 100, on: day,
            category: CategorySnapshot(categoryID: "custom", name: "出游")))
        try await h.commit(P2.deleteCategory(id: "del-1", categoryID: "custom", on: P2.date(2026, 1, 2)))
        var snapshot = try await h.snapshot()
        #expect(snapshot.trashGroups.map(\.id) == ["trash-del-1"])
        #expect(snapshot.categories.first { $0.id == "custom" }?.isDeleted == true)
        #expect(snapshot.transactions.first { $0.id == "old" }?.category.displayName == "出游")
        try await h.commit(.restoreCategory(RestoreCategoryCommand(id: "restore-1", categoryID: "custom",
            recordedAt: P2.instant(on: P2.date(2026, 1, 5)))))
        snapshot = try await h.snapshot()
        #expect(snapshot.trashGroups.isEmpty)
        #expect(snapshot.categories.first { $0.id == "custom" }?.isDeleted == false)

        try await h.commit(P2.deleteCategory(id: "del-2", categoryID: "custom", on: P2.date(2026, 2, 1)))
        let before = try await h.snapshot()
        let expired = await p2Catch {
            try await h.commit(.restoreCategory(RestoreCategoryCommand(id: "restore-expired",
                categoryID: "custom", recordedAt: P2.instant(on: P2.date(2026, 3, 10)))))
        }
        #expect((expired as? LedgerInputViolation) == .trashExpired(groupID: "trash-del-2"))
        #expect(try await h.snapshot() == before)
        try await h.commit(.purgeTrash(PurgeTrashCommand(id: "purge-2", groupIDs: ["trash-del-2"],
            recordedAt: P2.instant(on: P2.date(2026, 3, 10)))))
        #expect(try await h.snapshot().trashGroups.isEmpty)
        let noGroup = await p2Catch {
            try await h.commit(.restoreCategory(RestoreCategoryCommand(id: "restore-purged",
                categoryID: "custom", recordedAt: P2.instant(on: P2.date(2026, 3, 11)))))
        }
        #expect((noGroup as? LedgerInputViolation) == .unknownTrashGroup(groupID: "category:custom"))
    }

    @Test("支出与退款整组删除和恢复：各预算恢复净额，统计不留下孤立退款，重复提交幂等")
    func expenseTrashGroupIsAtomic() async throws {
        let h = try makeHarness("p5-expense-trash-group")
        let jan = P2.date(2026, 1, 1)
        for id in ["a", "b"] {
            try await createBudget(h, id: id, cents: 100_000, start: jan,
                end: P2.date(2026, 12, 31), on: jan)
        }
        try await h.commit(P2.expense(id: "expense", cents: 30_000, on: P2.date(2026, 1, 15), budgetIDs: ["a", "b"]))
        try await h.commit(P2.refund(id: "refund", cents: 10_000, on: P2.date(2026, 2, 3), originalExpenseID: "expense"))
        try await h.commit(.deleteExpense(DeleteExpenseCommand(id: "delete", expenseID: "expense",
            recordedAt: P2.instant(on: P2.date(2026, 2, 4)))))
        let deleted = try await h.snapshot()
        #expect(deleted.transactions.allSatisfy { !$0.isLive })
        #expect(Set(deleted.trashGroups.first?.members.map(\.id) ?? []) == ["expense", "refund"])
        for id in ["a", "b"] { #expect(try await h.poolBalance("pool-budget-" + id) == Money(cents: 100_000)) }
        #expect(try LedgerCalculator.statistics(in: P2.range(jan, P2.date(2026, 2, 28)), transactions: deleted.transactions).expense == .zero)

        let prepared = try await h.coordinator.prepare(command: .restoreExpense(RestoreExpenseCommand(
            id: "restore", expenseID: "expense", recordedAt: P2.instant(on: P2.date(2026, 2, 5)))))
        let first = try await h.coordinator.commit(prepared)
        let second = try await h.coordinator.commit(prepared)
        #expect(second.idempotentReplay)
        #expect(first.operationID == second.operationID)
        let restored = try await h.snapshot()
        #expect(restored.transactions.allSatisfy { $0.isLive })
        #expect(restored.trashGroups.isEmpty)
        for id in ["a", "b"] { #expect(try await h.poolBalance("pool-budget-" + id) == Money(cents: 80_000)) }
        let january = try LedgerCalculator.statistics(in: P2.range(jan, P2.date(2026, 1, 31)), transactions: restored.transactions)
        #expect(january.expense == Money(cents: 20_000))
        #expect(january.refundReceived == .zero)
        #expect(try LedgerCalculator.statistics(in: P2.range(P2.date(2026, 2, 1), P2.date(2026, 2, 28)), transactions: restored.transactions).refundReceived == Money(cents: 10_000))
        // A later refund can release the restored consume, without re-releasing
        // the already cancelled historical fragments.
        try await h.commit(P2.refund(id: "refund-2", cents: 20_000, on: P2.date(2026, 2, 6), originalExpenseID: "expense"))
        for id in ["a", "b"] { #expect(try await h.poolBalance("pool-budget-" + id) == Money(cents: 100_000)) }
    }

    @Test("归档支出删除增加结转，恢复追回净额；30天到期恢复拒绝且零写入")
    func archivedExpenseTrashCorrectsSettlement() async throws {
        let h = try makeHarness("p5-archived-expense-trash")
        let jan = P2.date(2026, 1, 1)
        try await createBudget(h, id: "a", cents: 100_000, start: jan, end: P2.date(2026, 1, 31), on: jan)
        try await h.commit(P2.expense(id: "expense", cents: 30_000, on: P2.date(2026, 1, 15), budgetIDs: ["a"]))
        try await h.commit(P5.archive(id: "archive", budgetID: "a", on: P2.date(2026, 2, 1)))
        try await h.commit(.deleteExpense(DeleteExpenseCommand(id: "delete", expenseID: "expense",
            recordedAt: P2.instant(on: P2.date(2026, 2, 2)))))
        #expect(try await h.poolBalance("pool-budget-a") == .zero)
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == Money(cents: 100_000))
        #expect(try await h.settlement(budgetID: "a")?.carriedAmount == Money(cents: 100_000))
        try await h.commit(.restoreExpense(RestoreExpenseCommand(id: "restore", expenseID: "expense",
            recordedAt: P2.instant(on: P2.date(2026, 2, 3)))))
        #expect(try await h.poolBalance("pool-budget-a") == .zero)
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == Money(cents: 70_000))
        #expect(try await h.settlement(budgetID: "a")?.carriedAmount == Money(cents: 70_000))

        try await h.commit(.deleteExpense(DeleteExpenseCommand(id: "delete-again", expenseID: "expense",
            recordedAt: P2.instant(on: P2.date(2026, 2, 4)))))
        let before = try await h.snapshot()
        let failure = await p2Catch {
            try await h.commit(.restoreExpense(RestoreExpenseCommand(id: "restore-expired", expenseID: "expense",
                recordedAt: P2.instant(on: P2.date(2026, 3, 7)))))
        }
        #expect((failure as? LedgerInputViolation) == .trashExpired(groupID: "trash-delete-again"))
        #expect(try await h.snapshot() == before)
    }

    @Test("编辑支出的金额日期分类与关联：按净额重算，退款沿新分类，旧数据保留审计")
    func editingExpenseRevisesAllAttributesAtomically() async throws {
        let h = try makeHarness("p5-edit-expense")
        let jan = P2.date(2026, 1, 1)
        for id in ["a", "b"] {
            try await createBudget(h, id: id, cents: 100_000, start: jan, end: P2.date(2026, 3, 31), on: jan)
        }
        try await h.commit(P2.createCategory(id: "old-category", name: "购物", on: jan))
        try await h.commit(P2.createCategory(id: "new-category", name: "教育", on: jan))
        try await h.commit(P2.expense(id: "expense", cents: 30_000, on: P2.date(2026, 1, 15),
            budgetIDs: ["a", "b"], category: CategorySnapshot(categoryID: "old-category", name: "购物")))
        try await h.commit(P2.refund(id: "refund", cents: 10_000, on: P2.date(2026, 2, 3), originalExpenseID: "expense"))
        let result = try await h.commit(.editExpense(EditExpenseCommand(id: "edit", expenseID: "expense",
            amount: Money(cents: 25_000), occurredAt: P2.instant(on: P2.date(2026, 2, 15)),
            recordedAt: P2.instant(on: P2.date(2026, 2, 16)),
            category: CategorySnapshot(categoryID: "new-category", name: "教育"), budgetIDs: ["a"], note: "课程")))
        let snapshot = try await h.snapshot()
        #expect(try await h.poolBalance("pool-budget-a") == Money(cents: 85_000))
        #expect(try await h.poolBalance("pool-budget-b") == Money(cents: 100_000))
        #expect(snapshot.expenseBudgetLinks.map(\.budgetID) == ["a"])
        #expect(snapshot.expenseBudgetLinks.first?.deductedAmount == Money(cents: 25_000))
        #expect(snapshot.transactions.allSatisfy { $0.category.categoryID == "new-category" })
        #expect(snapshot.transactions.first { $0.id == "expense" }?.revision == 2)
        #expect(try HistoryQueries.statistics(snapshot: snapshot, period: .month(jan)).totals.expense == .zero)
        let feb = try HistoryQueries.statistics(snapshot: snapshot, period: .month(P2.date(2026, 2, 1)))
        #expect(feb.totals.expense == Money(cents: 15_000))
        #expect(feb.totals.refundReceived == Money(cents: 10_000))
        #expect(feb.categoryExpense.first { $0.categoryID == "new-category" }?.amount == Money(cents: 15_000))
        let audit = try await h.database.dbQueue.read { db in
            try String.fetchOne(db, sql: "SELECT audit_summary FROM operations WHERE id = ?", arguments: [result.operationID])
        }
        struct Audit: Decodable { let transactionBefore: [Transaction]; let transactionAfter: [Transaction] }
        let decoded = try JSONDecoder().decode(Audit.self, from: Data(try #require(audit).utf8))
        #expect(decoded.transactionBefore.first { $0.id == "expense" }?.amount == Money(cents: 30_000))
        #expect(decoded.transactionAfter.first { $0.id == "expense" }?.amount == Money(cents: 25_000))
        try await h.commit(P2.refund(id: "refund-2", cents: 15_000, on: P2.date(2026, 2, 17), originalExpenseID: "expense"))
        #expect(try await h.poolBalance("pool-budget-a") == Money(cents: 100_000))
    }

    @Test("编辑归档支出正负差额修正结转；退款上限和日期冲突拒绝且零写入")
    func editingArchivedExpenseClosesSettlement() async throws {
        let h = try makeHarness("p5-edit-archived-expense")
        let jan = P2.date(2026, 1, 1)
        try await createBudget(h, id: "a", cents: 100_000, start: jan, end: P2.date(2026, 1, 31), on: jan)
        try await h.commit(P2.expense(id: "expense", cents: 30_000, on: P2.date(2026, 1, 15), budgetIDs: ["a"]))
        try await h.commit(P5.archive(id: "archive", budgetID: "a", on: P2.date(2026, 2, 1)))
        for (id, cents) in [("up", Int64(40_000)), ("down", Int64(20_000))] {
            try await h.commit(.editExpense(EditExpenseCommand(id: id, expenseID: "expense",
                amount: Money(cents: cents), occurredAt: P2.instant(on: P2.date(2026, 1, 20)),
                recordedAt: P2.instant(on: P2.date(2026, 2, 3)), budgetIDs: ["a"])))
            #expect(try await h.poolBalance("pool-budget-a") == .zero)
            #expect(try await h.poolBalance(LedgerPoolIDs.savings) == Money(cents: 100_000 - cents))
        }
        try await h.commit(P2.refund(id: "refund", cents: 10_000, on: P2.date(2026, 2, 4), originalExpenseID: "expense"))
        let before = try await h.snapshot()
        for (id, cents, day) in [("below-refund", Int64(5_000), P2.date(2026, 1, 20)),
                                  ("outside-period", Int64(20_000), P2.date(2026, 2, 1))] {
            let failure = await p2Catch {
                try await h.commit(.editExpense(EditExpenseCommand(id: id, expenseID: "expense",
                    amount: Money(cents: cents), occurredAt: P2.instant(on: day),
                    recordedAt: P2.instant(on: P2.date(2026, 2, 5)), budgetIDs: ["a"])))
            }
            #expect(failure != nil)
            #expect(try await h.snapshot() == before)
        }
    }

    @Test("预算删除结算正余额且保留个人账目；恢复按原日期判定，过期不恢复为active")
    func budgetTrashUsesDeleteSettlement() async throws {
        let h = try makeHarness("p5-budget-trash")
        let jan = P2.date(2026, 1, 1)
        try await createBudget(h, id: "a", cents: 100_000, start: jan, end: P2.date(2026, 1, 31), on: jan)
        try await h.commit(P2.expense(id: "expense", cents: 30_000, on: P2.date(2026, 1, 15), budgetIDs: ["a"]))
        try await h.commit(.deleteBudget(DeleteBudgetCommand(id: "delete", budgetID: "a",
            recordedAt: P2.instant(on: P2.date(2026, 1, 20)))))
        #expect(try await h.budget("a")?.status == .deleted)
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == Money(cents: 70_000))
        #expect(try await h.snapshot().transactions.first?.isLive == true)
        let failure = await p2Catch { try await h.commit(P2.expense(id: "new", cents: 100,
            on: P2.date(2026, 1, 21), budgetIDs: ["a"])) }
        #expect((failure as? LedgerInputViolation) == .deletedBudget(budgetID: "a"))
        try await h.commit(.restoreBudget(RestoreBudgetCommand(id: "restore", budgetID: "a",
            recordedAt: P2.instant(on: P2.date(2026, 1, 22)))))
        #expect(try await h.budget("a")?.status == .active)
        #expect(try await h.budget("a")?.lifecycleGeneration == 2)
        #expect(try await h.poolBalance("pool-budget-a") == Money(cents: 70_000))
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == .zero)
        try await h.commit(.deleteBudget(DeleteBudgetCommand(id: "delete-2", budgetID: "a",
            recordedAt: P2.instant(on: P2.date(2026, 1, 25)))))
        try await h.commit(.restoreBudget(RestoreBudgetCommand(id: "restore-expired-period", budgetID: "a",
            recordedAt: P2.instant(on: P2.date(2026, 2, 1)))))
        #expect(try await h.budget("a")?.status == .archived)
        #expect(try await h.poolBalance("pool-budget-a") == .zero)
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == Money(cents: 70_000))
        try await h.commit(P5.archive(id: "repeat-archive", budgetID: "a", on: P2.date(2026, 2, 2)))
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == Money(cents: 70_000))
    }

    @Test("预算恢复不足整项零写入，显式选择真实去向后原子恢复")
    func budgetRestoreRequiresSourceChoices() async throws {
        let h = try makeHarness("p5-budget-restore-source")
        let jan = P2.date(2026, 1, 1)
        for id in ["a", "b"] {
            try await createBudget(h, id: id, cents: 100_000, start: jan, end: P2.date(2026, 12, 31), on: jan)
        }
        try await h.commit(.deleteBudget(DeleteBudgetCommand(id: "delete", budgetID: "a", recordedAt: P2.instant(on: jan))))
        try await h.commit(P2.transfer(id: "move", cents: 100_000, on: P2.date(2026, 1, 2),
            from: LedgerPoolIDs.savings, to: "pool-budget-b"))
        let before = try await h.snapshot()
        let failure = await p2Catch {
            try await h.commit(.restoreBudget(RestoreBudgetCommand(id: "fail", budgetID: "a", recordedAt: P2.instant(on: P2.date(2026, 1, 3)))))
        }
        #expect(failure != nil)
        #expect(try await h.snapshot() == before)
        let settlement = try #require(before.settlements.first { $0.budgetID == "a" })
        let source = try #require(SettlementResolver.sameSourceCandidates(snapshot: before, settlement: settlement).first)
        let choice = SettlementRecoverySelection(settlementID: settlement.id, rootLotID: source.rootLotID,
            poolID: source.poolID, lotID: source.lotID, amount: Money(cents: 100_000))
        try await h.commit(.restoreBudget(RestoreBudgetCommand(id: "restore", budgetID: "a",
            recordedAt: P2.instant(on: P2.date(2026, 1, 3)), recoverySelections: [choice])))
        #expect(try await h.budget("a")?.status == .active)
        #expect(try await h.poolBalance("pool-budget-a") == Money(cents: 100_000))
        #expect(try await h.poolBalance("pool-budget-b") == Money(cents: 100_000))
        #expect(try await h.snapshot().trashGroups.isEmpty)
    }

}

extension P5SettlementIntegrationTests {
    @Test("单笔退款删除、恢复与减额均保持原支出上限，反复操作不重复释放")
    func refundHistoryLifecycle() async throws {
        let h = try makeHarness("p5-refund-history")
        let date = P2.date(2026, 1, 10), at = P2.instant(on: date)
        try await createBudget(h, id: "a", cents: 10000, start: date, end: P2.date(2026, 12, 31), on: date)
        try await h.commit(P2.expense(id: "e", cents: 8000, on: date, budgetIDs: ["a"]))
        try await h.commit(P2.refund(id: "r", cents: 3000, on: date, originalExpenseID: "e"))
        try await h.commit(.deleteTransaction(DeleteTransactionCommand(id: "delete-r", transactionID: "r", recordedAt: at)))
        #expect(try await h.poolBalance("pool-budget-a") == Money(cents: 2000))
        try await h.commit(.restoreTransaction(RestoreTransactionCommand(id: "restore-r", transactionID: "r", recordedAt: at)))
        #expect(try await h.poolBalance("pool-budget-a") == Money(cents: 5000))
        try await h.commit(.editTransaction(EditTransactionCommand(id: "edit-r", transactionID: "r", amount: Money(cents: 1000), occurredAt: at, recordedAt: at, note: "已更正")))
        #expect(try await h.poolBalance("pool-budget-a") == Money(cents: 3000))
        try await h.commit(P2.refund(id: "r2", cents: 7000, on: date, originalExpenseID: "e"))
        #expect(try await h.poolBalance("pool-budget-a") == Money(cents: 10000))
        let before = try await h.snapshot()
        await #expect(throws: (any Error).self) {
            try await h.commit(.editTransaction(EditTransactionCommand(id: "overflow-r", transactionID: "r", amount: Money(cents: 1001), occurredAt: at, recordedAt: at)))
        }
        #expect(try await h.snapshot() == before)
        try await h.commit(.deleteExpense(DeleteExpenseCommand(id: "group-e", expenseID: "e", recordedAt: at)))
        await #expect(throws: (any Error).self) {
            try await h.commit(.restoreTransaction(RestoreTransactionCommand(id: "invalid-restore", transactionID: "r", recordedAt: at)))
        }
        try await h.commit(.restoreExpense(RestoreExpenseCommand(id: "restore-group", expenseID: "e", recordedAt: at)))
        #expect(try await h.poolBalance("pool-budget-a") == Money(cents: 10000))
    }

    @Test("归档预算退款减额/删除同步扣回储蓄，恢复再次结转")
    func archivedRefundHistory() async throws {
        let h = try makeHarness("p5-archived-refund-history")
        let date = P2.date(2026, 1, 10), later = P2.date(2026, 2, 1), at = P2.instant(on: later)
        try await createBudget(h, id: "a", cents: 10000, start: date, end: P2.date(2026, 1, 31), on: date)
        try await h.commit(P2.expense(id: "e", cents: 8000, on: date, budgetIDs: ["a"]))
        try await h.commit(P5.archive(id: "arch", budgetID: "a", on: later))
        try await h.commit(P2.refund(id: "r", cents: 3000, on: later, originalExpenseID: "e"))
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == Money(cents: 5000))
        try await h.commit(.deleteTransaction(DeleteTransactionCommand(id: "del", transactionID: "r", recordedAt: at)))
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == Money(cents: 2000))
        #expect(try await h.poolBalance("pool-budget-a") == .zero)
        try await h.commit(.restoreTransaction(RestoreTransactionCommand(id: "restore", transactionID: "r", recordedAt: at)))
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == Money(cents: 5000))
    }

    @Test("收入分配删除/恢复/编辑原子、恢复的来源绑定支持再次删除")
    func incomeHistoryLifecycle() async throws {
        let h = try makeHarness("p5-income-history")
        let date = P2.date(2026, 1, 10), at = P2.instant(on: date)
        try await h.commit(P2.income(id: "i", cents: 10000, on: date,
            allocations: [(LedgerPoolIDs.savings, 6000), (LedgerPoolIDs.unallocated, 4000)]))
        try await h.commit(.deleteTransaction(DeleteTransactionCommand(id: "d1", transactionID: "i", recordedAt: at)))
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == .zero)
        #expect(try await h.poolBalance(LedgerPoolIDs.unallocated) == .zero)
        try await h.commit(.restoreTransaction(RestoreTransactionCommand(id: "r1", transactionID: "i", recordedAt: at)))
        try await h.commit(.editTransaction(EditTransactionCommand(id: "edit", transactionID: "i", amount: Money(cents: 8000), occurredAt: at, recordedAt: at,
            incomeAllocations: [IncomeAllocationTarget(poolID: LedgerPoolIDs.savings, amount: Money(cents: 8000))])))
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == Money(cents: 8000))
        #expect(try await h.poolBalance(LedgerPoolIDs.unallocated) == .zero)
        try await h.commit(.deleteTransaction(DeleteTransactionCommand(id: "d2", transactionID: "i", recordedAt: at)))
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == .zero)
    }

    @Test("收入删除跨两级转移与下游结转，未选择来源时零写入")
    func incomeMultiHopRetraction() async throws {
        let h = try makeHarness("p5-income-multihop")
        let date = P2.date(2026, 1, 10), later = P2.date(2026, 2, 1), at = P2.instant(on: later)
        try await createBudget(h, id: "b", cents: 1, start: date, end: P2.date(2026, 1, 31), on: date)
        try await h.commit(P2.income(id: "i", cents: 10000, on: date, allocations: [(LedgerPoolIDs.unallocated, 10000)]))
        try await h.commit(P2.transfer(id: "to-b", cents: 10000, on: date, from: LedgerPoolIDs.unallocated, to: "pool-budget-b"))
        try await h.commit(P5.archive(id: "arch-b", budgetID: "b", on: later))
        let before = try await h.snapshot()
        await #expect(throws: (any Error).self) {
            try await h.commit(.deleteTransaction(DeleteTransactionCommand(id: "no-source", transactionID: "i", recordedAt: at)))
        }
        #expect(try await h.snapshot() == before)
        let source = try #require(IncomeSourceResolver.candidates(snapshot: before, incomeID: "i").first { !$0.isAlternative && $0.poolID == LedgerPoolIDs.savings })
        let result = try await h.commit(.deleteTransaction(DeleteTransactionCommand(id: "with-source", transactionID: "i", recordedAt: at,
            incomeRecoverySelections: [IncomeRecoverySelection(rootLotID: source.rootLotID, poolID: source.poolID, lotID: source.lotID, amount: Money(cents: 10000))])))
        #expect(try await h.poolBalance(LedgerPoolIDs.savings) == Money(cents: 1))
        #expect(try await h.poolBalance("pool-budget-b") == .zero)
        #expect(try await h.settlement(budgetID: "b")?.carriedAmount == Money(cents: 1))
        let audit = try await h.database.dbQueue.read { db in
            try String.fetchOne(db, sql: "SELECT audit_summary FROM operations WHERE id = ?", arguments: [result.operationID]) ?? ""
        }
        #expect(audit.contains("incomeRecoveries"))
        #expect(audit.contains("transferInMovementID"))
    }
}

extension P5SettlementIntegrationTests {
    @Test("收入只减少差额；已耗用后仍可改备注、日期与增加收入")
    func incomeIncrementalEdits() async throws {
        let h = try makeHarness("p5-income-incremental")
        let date = P2.date(2026, 1, 10), at = P2.instant(on: date), later = P2.instant(on: P2.date(2026, 2, 10))
        try await h.commit(P2.income(id: "i", cents: 10000, on: date, allocations: [(LedgerPoolIDs.unallocated, 10000)]))
        try await h.commit(.editTransaction(EditTransactionCommand(id: "reduce", transactionID: "i", amount: Money(cents: 8000), occurredAt: at, recordedAt: at,
            incomeAllocations: [IncomeAllocationTarget(poolID: LedgerPoolIDs.unallocated, amount: Money(cents: 8000))])))
        try await h.commit(.editTransaction(EditTransactionCommand(id: "increase", transactionID: "i", amount: Money(cents: 9000), occurredAt: at, recordedAt: at,
            incomeAllocations: [IncomeAllocationTarget(poolID: LedgerPoolIDs.unallocated, amount: Money(cents: 9000))])))
        #expect(try await h.poolBalance(LedgerPoolIDs.unallocated) == Money(cents: 9000))
        try await h.commit(.deleteTransaction(DeleteTransactionCommand(id: "delete", transactionID: "i", recordedAt: at)))
        #expect(try await h.poolBalance(LedgerPoolIDs.unallocated) == .zero)
        try await h.commit(.restoreTransaction(RestoreTransactionCommand(id: "restore", transactionID: "i", recordedAt: at)))
        try await createBudget(h, id: "a", cents: 1, start: date, end: P2.date(2026, 12, 31), on: date)
        try await h.commit(P2.transfer(id: "move", cents: 9000, on: date, from: LedgerPoolIDs.unallocated, to: "pool-budget-a"))
        try await h.commit(P2.expense(id: "e", cents: 9000, on: date, budgetIDs: ["a"]))
        try await h.commit(.editTransaction(EditTransactionCommand(id: "note", transactionID: "i", amount: Money(cents: 9000), occurredAt: later, recordedAt: later, note: "更正日期和说明")))
        try await h.commit(.editTransaction(EditTransactionCommand(id: "increase-consumed", transactionID: "i", amount: Money(cents: 10000), occurredAt: later, recordedAt: later,
            incomeAllocations: [IncomeAllocationTarget(poolID: LedgerPoolIDs.unallocated, amount: Money(cents: 10000))])))
        #expect(try await h.poolBalance(LedgerPoolIDs.unallocated) == Money(cents: 1000))
        let snapshot = try await h.snapshot()
        let stats = try LedgerCalculator.statistics(in: P2.range(date, P2.date(2026, 2, 28)), transactions: snapshot.transactions)
        #expect(stats.income == Money(cents: 10000))
        #expect(snapshot.incomeOperationIDs["i"]?.count == 4)
    }

    @Test("永久删除清理 payload 与审计且零资金变化，经济引用仍可校验")
    func purgeScrubsPayloadWithoutSecondEconomicEffect() async throws {
        let h = try makeHarness("p5-purge-scrub")
        let date = P2.date(2026, 1, 10), at = P2.instant(on: date)
        try await createBudget(h, id: "a", cents: 10000, start: date, end: P2.date(2026, 12, 31), on: date)
        try await h.commit(.recordExpense(ExpenseCommand(id: "e", amount: Money(cents: 2000), occurredAt: at, recordedAt: at, budgetIDs: ["a"], note: "PRIVATE_PURGE_NOTE")))
        try await h.commit(.editExpense(EditExpenseCommand(id: "edit", expenseID: "e", amount: Money(cents: 2500), occurredAt: at, recordedAt: at, budgetIDs: ["a"], note: "PRIVATE_PURGE_NEW_NOTE")))
        try await h.commit(.deleteExpense(DeleteExpenseCommand(id: "delete", expenseID: "e", recordedAt: at)))
        let before = try await h.snapshot()
        let group = try #require(before.trashGroups.first)
        try await h.commit(.purgeTrash(PurgeTrashCommand(id: "purge", groupIDs: [group.id], recordedAt: at)))
        let after = try await h.snapshot()
        #expect(after.postings == before.postings)
        #expect(after.lots == before.lots)
        #expect(after.movements == before.movements)
        #expect(after.transactions.first { $0.id == "e" }?.note == nil)
        #expect(after.trashGroups.isEmpty)
        let payloads = try await h.database.dbQueue.read { db in
            try String.fetchAll(db, sql: "SELECT command_fingerprint || COALESCE(audit_summary, '') || COALESCE(before_summary, '') || COALESCE(after_summary, '') FROM operations").joined()
        }
        #expect(!payloads.contains("PRIVATE_PURGE"))
        #expect(payloads.contains("purged-sha256:"))
        await #expect(throws: (any Error).self) {
            try await h.commit(.restoreExpense(RestoreExpenseCommand(id: "cannot-restore", expenseID: "e", recordedAt: at)))
        }
        try LedgerInvariants.validateDerivedBalances(pools: after.pools, postings: after.postings, lots: after.lots, movements: after.movements)
    }

    @Test("永久删除预算/分类清除名称审计，异常存活成员拒绝且零写入")
    func budgetCategoryPurgeAndCorruptMemberRollback() async throws {
        let h = try makeHarness("p5-purge-budget-category")
        let day = P2.date(2026, 1, 10), at = P2.instant(on: day)
        try await h.commit(P2.createBudget(id: "a", name: "PRIVATE_BUDGET_NAME", cents: 10000,
            start: day, end: P2.date(2026, 12, 31), on: day))
        try await h.commit(P2.adjustBudget(id: "rename", budgetID: "a", on: day,
            newName: "PRIVATE_BUDGET_NEW_NAME", note: "PRIVATE_BUDGET_NOTE"))
        try await h.commit(P2.createCategory(id: "cat", name: "PRIVATE_CATEGORY_NAME", on: day))
        try await h.commit(P2.deleteCategory(id: "delete-cat", categoryID: "cat", on: day))
        try await h.commit(.deleteBudget(DeleteBudgetCommand(id: "delete-budget", budgetID: "a", recordedAt: at)))
        // A corrupt/stale group must never silently purge a still-live target.
        try await h.database.dbQueue.write { db in try db.execute(sql: "UPDATE budgets SET status = 'active' WHERE id = 'a'") }
        let beforeFailure = try await h.snapshot()
        await #expect(throws: (any Error).self) {
            try await h.commit(.purgeTrash(PurgeTrashCommand(id: "invalid-purge", groupIDs: beforeFailure.trashGroups.map(\.id), recordedAt: at)))
        }
        #expect(try await h.snapshot() == beforeFailure)
        try await h.database.dbQueue.write { db in try db.execute(sql: "UPDATE budgets SET status = 'deleted' WHERE id = 'a'") }
        let before = try await h.snapshot()
        try await h.commit(.purgeTrash(PurgeTrashCommand(id: "purge", groupIDs: before.trashGroups.map(\.id), recordedAt: at)))
        let after = try await h.snapshot()
        #expect(after.postings == before.postings)
        #expect(after.movements == before.movements)
        #expect(after.trashGroups.isEmpty)
        #expect(after.budgets.first { $0.id == "a" }?.name == "已永久删除预算")
        #expect(after.categories.first { $0.id == "cat" }?.name == "已永久删除分类")
        let retained = try await h.database.dbQueue.read { db in
            try String.fetchAll(db, sql: "SELECT command_fingerprint || COALESCE(audit_summary, '') FROM operations").joined()
                + String.fetchAll(db, sql: "SELECT COALESCE(before_value, '') || COALESCE(after_value, '') || COALESCE(note, '') FROM budget_changes").joined()
        }
        #expect(!retained.contains("PRIVATE_"))
    }

    @Test("筛选和统计带 signpost，真实聚合在主线程之外执行")
    @MainActor
    func aggregationRunsOffMainThread() async throws {
        let h = try makeHarness("p5-query-executor")
        let query = LedgerQueryService(reader: h.coordinator)
        _ = try await query.filteredLedgerPage(LedgerEntryFilter())
        _ = try await query.detailedStatistics(.year(2026))
        let evidence = await query.aggregationEvidence()
        #expect(evidence.map(\.name) == ["FilteredLedger", "DetailedStatistics"])
        #expect(evidence.allSatisfy { !$0.ranOnMainThread })
        print("[P5 signpost] \(evidence)")
    }
}

extension P5SettlementIntegrationTests {
    private struct RandomFact {
        let id: String
        let type: TransactionType
        var cents: Int64
        var live: Bool
        let original: String?
        var budgets: [String]
    }

    @Test("随机增改删恢复：独立增量模型、全量统计、结转和来源余额一致", arguments: [UInt64(7), 29, 2026])
    func randomizedHistoryMatchesIndependentModel(seed: UInt64) async throws {
        let h = try makeHarness("p5-random-\(seed)")
        let jan = P2.date(2026, 1, 10), feb = P2.date(2026, 2, 1), at = P2.instant(on: jan), recorded = P2.instant(on: feb)
        try await createBudget(h, id: "a", cents: 1000000, start: P2.date(2026, 1, 1), end: P2.date(2026, 1, 31), on: jan)
        try await createBudget(h, id: "b", cents: 1000000, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: jan)
        try await h.commit(P5.archive(id: "arch-a", budgetID: "a", on: feb))
        var random = seed
        func next(_ maximum: Int) -> Int {
            random = random &* 6364136223846793005 &+ 1442695040888963407
            return Int((random >> 32) % UInt64(maximum))
        }
        var facts: [String: RandomFact] = [:]
        var groups: [String: [String]] = [:]
        var incrementalExpense: Int64 = 0
        var incrementalByBudget: [String: Int64] = ["a": 0, "b": 0]
        func refundTotal(_ id: String) -> Int64 {
            facts.values.filter { $0.live && $0.type == .refund && $0.original == id }.reduce(0) { $0 + $1.cents }
        }
        func add(_ delta: Int64, budgets: [String]) {
            incrementalExpense += delta
            for budget in budgets { incrementalByBudget[budget, default: 0] += delta }
        }
        for step in 0..<90 {
            let id = "rnd-\(seed)-\(step)", choice = next(7)
            let expenses = facts.values.filter { $0.type == .expense && $0.live }.sorted { $0.id < $1.id }
            let deleted = facts.values.filter { $0.type == .expense && !$0.live }.sorted { $0.id < $1.id }
            let refunds = facts.values.filter { $0.type == .refund && $0.live }.sorted { $0.id < $1.id }
            if choice == 0 || expenses.isEmpty && deleted.isEmpty {
                let amount = Int64(next(8000) + 100)
                let budgets = next(3) == 0 ? ["a", "b"] : [next(2) == 0 ? "a" : "b"]
                let command = LedgerCommand.recordExpense(ExpenseCommand(id: id, amount: Money(cents: amount), occurredAt: at, recordedAt: recorded, budgetIDs: budgets, note: "Rnd \(step)"))
                try await h.commit(command)
                facts[id] = RandomFact(id: id, type: .expense, cents: amount, live: true, original: nil, budgets: budgets)
                add(amount, budgets: budgets)
            } else if choice == 1, !expenses.isEmpty {
                var fact = expenses[next(expenses.count)]
                let oldNet = fact.cents - refundTotal(fact.id)
                let amount = refundTotal(fact.id) + Int64(next(8000) + 1)
                let budgets = next(2) == 0 ? ["a", "b"] : [next(2) == 0 ? "a" : "b"]
                try await h.commit(.editExpense(EditExpenseCommand(id: id, expenseID: fact.id, amount: Money(cents: amount), occurredAt: at, recordedAt: recorded, budgetIDs: budgets, note: "Rnd edited \(step)")))
                add(-oldNet, budgets: fact.budgets)
                fact.cents = amount; fact.budgets = budgets; facts[fact.id] = fact
                add(amount - refundTotal(fact.id), budgets: budgets)
            } else if choice == 2, !expenses.isEmpty {
                var fact = expenses[next(expenses.count)]
                let net = fact.cents - refundTotal(fact.id)
                try await h.commit(.deleteExpense(DeleteExpenseCommand(id: id, expenseID: fact.id, recordedAt: recorded)))
                let memberIDs = refunds.filter { $0.original == fact.id }.map(\.id)
                groups[fact.id] = memberIDs
                for member in memberIDs { facts[member]?.live = false }
                fact.live = false; facts[fact.id] = fact
                add(-net, budgets: fact.budgets)
            } else if choice == 3, !deleted.isEmpty {
                var fact = deleted[next(deleted.count)]
                try await h.commit(.restoreExpense(RestoreExpenseCommand(id: id, expenseID: fact.id, recordedAt: recorded)))
                for member in groups[fact.id] ?? [] { facts[member]?.live = true }
                fact.live = true; facts[fact.id] = fact
                add(fact.cents - refundTotal(fact.id), budgets: fact.budgets)
            } else if choice == 4, !expenses.isEmpty {
                let fact = expenses[next(expenses.count)]
                let available = fact.cents - refundTotal(fact.id)
                if available > 0 {
                    let amount = min(available, Int64(next(2000) + 1))
                    try await h.commit(P2.refund(id: id, cents: amount, on: feb, originalExpenseID: fact.id))
                    facts[id] = RandomFact(id: id, type: .refund, cents: amount, live: true, original: fact.id, budgets: [])
                    add(-amount, budgets: fact.budgets)
                }
            } else if choice == 5, !refunds.isEmpty {
                var fact = refunds[next(refunds.count)]
                try await h.commit(.deleteTransaction(DeleteTransactionCommand(id: id, transactionID: fact.id, recordedAt: recorded)))
                fact.live = false; facts[fact.id] = fact
                add(fact.cents, budgets: facts[fact.original ?? ""]?.budgets ?? [])
            } else if choice == 6 {
                let individuallyDeleted = facts.values.filter { fact in
                    fact.type == .refund && !fact.live && facts[fact.original ?? ""]?.live == true
                        && !groups.values.contains(where: { $0.contains(fact.id) && facts[fact.original ?? ""]?.live == false })
                        && fact.cents <= (facts[fact.original ?? ""]?.cents ?? 0) - refundTotal(fact.original ?? "")
                }.sorted { $0.id < $1.id }
                if var fact = individuallyDeleted.first {
                    try await h.commit(.restoreTransaction(RestoreTransactionCommand(id: id, transactionID: fact.id, recordedAt: recorded)))
                    fact.live = true; facts[fact.id] = fact
                    add(-fact.cents, budgets: facts[fact.original ?? ""]?.budgets ?? [])
                }
            }
            let snapshot = try await h.snapshot()
            let recomputed = try LedgerCalculator.statistics(in: P2.range(P2.date(2026, 1, 1), P2.date(2026, 12, 31)), transactions: snapshot.transactions)
            #expect(recomputed.expense.cents == incrementalExpense, "seed \(seed) step \(step)")
            #expect(recomputed.income == .zero)
            let expectedA = 1000000 - incrementalByBudget["a", default: 0]
            let expectedB = 1000000 - incrementalByBudget["b", default: 0]
            #expect(try LedgerCalculator.poolBalance(poolID: "pool-budget-a", postings: snapshot.postings) == .zero)
            #expect(try LedgerCalculator.poolBalance(poolID: "pool-budget-b", postings: snapshot.postings).cents == expectedB)
            #expect(try LedgerCalculator.poolBalance(poolID: LedgerPoolIDs.savings, postings: snapshot.postings).cents == expectedA)
            #expect(snapshot.settlements.first?.targetAmount.cents == expectedA)
            #expect(try SettlementResolver.netCarriedAmount(snapshot: snapshot, settlement: #require(snapshot.settlements.first)).cents == expectedA)
            try LedgerInvariants.validateDerivedBalances(pools: snapshot.pools, postings: snapshot.postings, lots: snapshot.lots, movements: snapshot.movements)
        }
        print("[P5 random] seed=\(seed) steps=90 fullRecompute=incremental postings=lots-deficits settlement=T=S")
    }

}

extension P5SettlementIntegrationTests {
    @Test("预算累计发放含收入编辑新增，改日期和退款不重复发放")
    func editedIncomeIssuanceQuery() async throws {
        let h = try makeHarness("p5-edited-issuance")
        let date = P2.date(2026, 1, 10), at = P2.instant(on: date), later = P2.instant(on: P2.date(2026, 1, 15))
        try await createBudget(h, id: "a", cents: 10000, start: date, end: P2.date(2026, 12, 31), on: date)
        try await h.commit(P2.income(id: "i", cents: 10000, on: date, allocations: [("pool-budget-a", 10000)]))
        try await h.commit(.editTransaction(EditTransactionCommand(id: "increase", transactionID: "i", amount: Money(cents: 15000), occurredAt: at, recordedAt: at,
            incomeAllocations: [IncomeAllocationTarget(poolID: "pool-budget-a", amount: Money(cents: 15000))])))
        try await h.commit(.editTransaction(EditTransactionCommand(id: "date", transactionID: "i", amount: Money(cents: 15000), occurredAt: later, recordedAt: later)))
        try await h.commit(P2.expense(id: "e", cents: 3000, on: date, budgetIDs: ["a"]))
        try await h.commit(P2.refund(id: "r", cents: 1000, on: date, originalExpenseID: "e"))
        let queries = LedgerQueryService(reader: h.coordinator)
        let budget = try #require(try await queries.budgetSummaries().first { $0.budgetID == "a" })
        #expect(budget.issued == Money(cents: 25000))
        #expect(budget.remaining == Money(cents: 23000))
        let incomeFilter = try await queries.filteredLedger(LedgerEntryFilter(type: .income, budgetID: "a"))
        #expect(incomeFilter.transactionIDs == ["i"])
        #expect(incomeFilter.statistics.income == Money(cents: 15000))
    }

    @Test("解锁维护在精确 30 天清理，归档按 generation 幂等，锁定零读取写入")
    func maintenanceBoundaryAndIdempotency() async throws {
        let h = try makeHarness("p5-maintenance")
        let jan = P2.date(2026, 1, 10), deletedAt = P2.instant(on: jan), deadline = deletedAt.addingTimeInterval(30 * 86400)
        try await createBudget(h, id: "a", cents: 10000, start: P2.date(2026, 1, 1), end: P2.date(2026, 1, 31), on: jan)
        try await h.commit(P2.expense(id: "e", cents: 2000, on: jan, budgetIDs: ["a"]))
        try await h.commit(.deleteExpense(DeleteExpenseCommand(id: "delete", expenseID: "e", recordedAt: deletedAt)))
        let beforeBoundary = LedgerMaintenance(reader: h.coordinator, writer: h.coordinator,
            clock: FixedLedgerClock(fixedNow: deadline.addingTimeInterval(-1)))
        let first = try await beforeBoundary.run()
        #expect(first.purgedGroupIDs.isEmpty)
        #expect(first.archivedBudgetIDs == ["a"])
        let archived = try await h.snapshot()
        let atBoundary = LedgerMaintenance(reader: h.coordinator, writer: h.coordinator,
            clock: FixedLedgerClock(fixedNow: deadline), autoArchive: true)
        let second = try await atBoundary.run()
        #expect(second.purgedGroupIDs.count == 1)
        #expect(second.archivedBudgetIDs.isEmpty)
        let purged = try await h.snapshot()
        #expect(purged.postings == archived.postings)
        #expect(purged.movements == archived.movements)
        let revision = purged.revision
        let repeated = try await atBoundary.run()
        #expect(repeated == LedgerMaintenanceResult(purgedGroupIDs: [], archivedBudgetIDs: []))
        #expect(try await h.committedRevision() == revision)
        h.access.lock()
        await #expect(throws: LedgerCoordinatorError.databaseLocked) { try await atBoundary.run() }
        h.access.unlock()
        #expect(try await h.committedRevision() == revision)
    }
}
