import Foundation
import Testing

@testable import AbacusCore

/// P5 pure-domain coverage: settlement value validation, resolver classification
/// (automatic same-source vs explicit descendant), the multi-hop
/// `recoverSettlement` unwind with intermediate-settlement calibration, planner
/// archive/extend Δ paths, fingerprints, and forgotten-period candidates.
@Suite("P5 预算结算纯规则")
struct P5SettlementTests {
    // MARK: - Value type

    @Test("BudgetSettlement 拒绝负目标/负结转/结转超过目标")
    func settlementValueValidation() throws {
        #expect(throws: LedgerInvariantViolation.settlementTargetNegative(Money(cents: -1))) {
            _ = try BudgetSettlement(
                id: "s", budgetID: "b", lifecycleGeneration: 1,
                targetAmount: Money(cents: -1), carriedAmount: .zero,
                operationID: "op", effectiveDate: P1.date(2026, 1, 1)
            )
        }
        #expect(throws: LedgerInvariantViolation.settlementCarriedNegative(Money(cents: -1))) {
            _ = try BudgetSettlement(
                id: "s", budgetID: "b", lifecycleGeneration: 1,
                targetAmount: Money(cents: 10), carriedAmount: Money(cents: -1),
                operationID: "op", effectiveDate: P1.date(2026, 1, 1)
            )
        }
        #expect(throws: LedgerInvariantViolation.settlementCarriedExceedsTarget(
            carried: Money(cents: 11), target: Money(cents: 10)
        )) {
            _ = try BudgetSettlement(
                id: "s", budgetID: "b", lifecycleGeneration: 1,
                targetAmount: Money(cents: 10), carriedAmount: Money(cents: 11),
                operationID: "op", effectiveDate: P1.date(2026, 1, 1)
            )
        }
        #expect(throws: LedgerInvariantViolation.settlementGenerationNotPositive(0)) {
            _ = try BudgetSettlement(
                id: "s", budgetID: "b", lifecycleGeneration: 0,
                targetAmount: .zero, carriedAmount: .zero,
                operationID: "op", effectiveDate: P1.date(2026, 1, 1)
            )
        }
    }

    // MARK: - Multi-hop fixture

    /// A committed A→savings→B→savings archive chain:
    /// RA —transfer→ S1 —transfer→ B1 —archive→ S2a, plus B's own root → S2b.
    private func multiHopSnapshot() throws -> LedgerSnapshot {
        let poolA = try P1.budgetPool(id: "pool-a", budgetID: "a")
        let poolB = try P1.budgetPool(id: "pool-b", budgetID: "b")
        let savings = try P1.savingsPool(id: "pool-savings")
        let budgetA = try P1.budget(
            id: "a", name: "A", poolID: "pool-a",
            start: P1.date(2026, 1, 1), end: P1.date(2026, 1, 31),
            status: .archived
        )
        let budgetB = try P1.budget(
            id: "b", name: "B", poolID: "pool-b",
            start: P1.date(2026, 1, 1), end: P1.date(2026, 1, 31),
            status: .archived
        )

        let lots = [
            try FundLot(id: "RA", poolID: "pool-a", originalAmount: Money(cents: 150_000), originOperationID: "op-a", issuedOn: P1.date(2026, 1, 1)),
            try FundLot(id: "S1", poolID: "pool-savings", originalAmount: Money(cents: 150_000), originOperationID: "op-a", parentLotID: "RA", settlementID: "settlement-a-g1", issuedOn: P1.date(2026, 2, 1)),
            try FundLot(id: "B-root", poolID: "pool-b", originalAmount: Money(cents: 100), originOperationID: "op-b", issuedOn: P1.date(2026, 1, 1)),
            try FundLot(id: "B1", poolID: "pool-b", originalAmount: Money(cents: 150_000), originOperationID: "op-a", parentLotID: "S1", issuedOn: P1.date(2026, 2, 2)),
            try FundLot(id: "S2a", poolID: "pool-savings", originalAmount: Money(cents: 150_000), originOperationID: "op-a", parentLotID: "B1", settlementID: "settlement-b-g1", issuedOn: P1.date(2026, 2, 3)),
            try FundLot(id: "S2b", poolID: "pool-savings", originalAmount: Money(cents: 100), originOperationID: "op-b", parentLotID: "B-root", settlementID: "settlement-b-g1", issuedOn: P1.date(2026, 2, 3)),
        ]
        let movements = [
            try LotMovement(id: "mv-a-issue", lotID: "RA", poolID: "pool-a", operationID: "op-a", kind: .issue, amount: Money(cents: 150_000), effectiveDate: P1.date(2026, 1, 1)),
            try LotMovement(id: "mv-a-out", lotID: "RA", poolID: "pool-a", operationID: "op-a", kind: .transferOut, amount: Money(cents: -150_000), effectiveDate: P1.date(2026, 2, 1)),
            try LotMovement(id: "mv-s1-in", lotID: "S1", poolID: "pool-savings", operationID: "op-a", kind: .transferIn, amount: Money(cents: 150_000), effectiveDate: P1.date(2026, 2, 1), sourceMovementID: "mv-a-out"),
            try LotMovement(id: "mv-broot-issue", lotID: "B-root", poolID: "pool-b", operationID: "op-b", kind: .issue, amount: Money(cents: 100), effectiveDate: P1.date(2026, 1, 1)),
            try LotMovement(id: "mv-s1-out", lotID: "S1", poolID: "pool-savings", operationID: "op-t1", kind: .transferOut, amount: Money(cents: -150_000), effectiveDate: P1.date(2026, 2, 2)),
            try LotMovement(id: "mv-b1-in", lotID: "B1", poolID: "pool-b", operationID: "op-t1", kind: .transferIn, amount: Money(cents: 150_000), effectiveDate: P1.date(2026, 2, 2), sourceMovementID: "mv-s1-out"),
            try LotMovement(id: "mv-b1-out", lotID: "B1", poolID: "pool-b", operationID: "op-b-archive", kind: .transferOut, amount: Money(cents: -150_000), effectiveDate: P1.date(2026, 2, 3)),
            try LotMovement(id: "mv-broot-out", lotID: "B-root", poolID: "pool-b", operationID: "op-b-archive", kind: .transferOut, amount: Money(cents: -100), effectiveDate: P1.date(2026, 2, 3)),
            try LotMovement(id: "mv-s2a-in", lotID: "S2a", poolID: "pool-savings", operationID: "op-b-archive", kind: .transferIn, amount: Money(cents: 150_000), effectiveDate: P1.date(2026, 2, 3), sourceMovementID: "mv-b1-out"),
            try LotMovement(id: "mv-s2b-in", lotID: "S2b", poolID: "pool-savings", operationID: "op-b-archive", kind: .transferIn, amount: Money(cents: 100), effectiveDate: P1.date(2026, 2, 3), sourceMovementID: "mv-broot-out"),
        ]
        let postings = [
            try P1.posting(id: "p-a", operationID: "op-a", poolID: "pool-a", delta: Money(cents: 150_000), date: P1.date(2026, 1, 1)),
            try P1.posting(id: "p-b-root", operationID: "op-b", poolID: "pool-b", delta: Money(cents: 100), date: P1.date(2026, 1, 1)),
            try P1.posting(id: "p-a-archive", operationID: "op-a", poolID: "pool-a", delta: Money(cents: -150_000), date: P1.date(2026, 2, 1), settlementID: "settlement-a-g1"),
            try P1.posting(id: "p-a-savings", operationID: "op-a", poolID: "pool-savings", delta: Money(cents: 150_000), date: P1.date(2026, 2, 1), settlementID: "settlement-a-g1"),
            try P1.posting(id: "p-t1-out", operationID: "op-t1", poolID: "pool-savings", delta: Money(cents: -150_000), date: P1.date(2026, 2, 2)),
            try P1.posting(id: "p-t1-in", operationID: "op-t1", poolID: "pool-b", delta: Money(cents: 150_000), date: P1.date(2026, 2, 2)),
            try P1.posting(id: "p-b-out", operationID: "op-b-archive", poolID: "pool-b", delta: Money(cents: -150_100), date: P1.date(2026, 2, 3), settlementID: "settlement-b-g1"),
            try P1.posting(id: "p-b-in", operationID: "op-b-archive", poolID: "pool-savings", delta: Money(cents: 150_100), date: P1.date(2026, 2, 3), settlementID: "settlement-b-g1"),
        ]
        let settlements = [
            try BudgetSettlement(id: "settlement-a-g1", budgetID: "a", lifecycleGeneration: 1, targetAmount: Money(cents: 150_000), carriedAmount: Money(cents: 150_000), operationID: "op-a", effectiveDate: P1.date(2026, 2, 1)),
            try BudgetSettlement(id: "settlement-b-g1", budgetID: "b", lifecycleGeneration: 1, targetAmount: Money(cents: 150_100), carriedAmount: Money(cents: 150_100), operationID: "op-b-archive", effectiveDate: P1.date(2026, 2, 3)),
        ]
        return LedgerSnapshot(
            revision: LedgerRevision(6),
            pools: [poolA, poolB, savings],
            budgets: [budgetA, budgetB],
            postings: postings,
            lots: lots,
            movements: movements,
            settlements: settlements
        )
    }

    // MARK: - Resolver

    @Test("同源分类：自动候选排除穿越预算的片段，显式候选包含全部后代")
    func resolverClassifiesDescendants() throws {
        let snapshot = try multiHopSnapshot()
        let settlement = try #require(
            SettlementResolver.settlement(snapshot: snapshot, budgetID: "a", generation: 1)
        )
        let auto = try SettlementResolver.autoSameSourceCandidates(snapshot: snapshot, settlement: settlement)
        #expect(auto.isEmpty)

        let all = try SettlementResolver.sameSourceCandidates(snapshot: snapshot, settlement: settlement)
        #expect(all.map(\.lotID) == ["S2a"])
        #expect(all.first?.rootLotID == "RA")

        let alternatives = try SettlementResolver.relatedAlternativeSources(
            snapshot: snapshot,
            settlement: settlement,
            excludingLotIDs: all.map(\.lotID)
        )
        // S2b (B's own value) is a real related savings fragment; S2a is excluded.
        #expect(alternatives.map(\.lotID) == ["S2b"])
        #expect(alternatives.first?.isAlternative == true)
    }

    // MARK: - recoverSettlement

    @Test("recoverSettlement 沿 DAG 逐腿补偿并同步下调中间结算")
    func recoverSettlementUnwindsAndAdjustsBothSettlements() throws {
        let snapshot = try multiHopSnapshot()
        var builder = try ProvenanceBuilder(
            snapshot: snapshot,
            idPrefix: "recover-",
            currentOperationID: "op-recover",
            planning: true
        )
        let result = try builder.recoverSettlement(
            sourceLotID: "S2a",
            amount: Money(cents: 30_000),
            targetPoolID: "pool-a",
            targetSettlementID: "settlement-a-g1",
            isAlternative: false,
            effectiveDate: P1.date(2026, 6, 2)
        )

        #expect(result.leg.hops.map(\.childLotID) == ["S2a", "B1", "S1"])
        #expect(result.leg.hops.map(\.parentPoolID) == ["pool-b", "pool-savings", "pool-a"])
        #expect(result.settlementAdjustments == [
            ProvenanceBuilder.SettlementAdjustment(settlementID: "settlement-a-g1", amount: Money(cents: 30_000)),
            ProvenanceBuilder.SettlementAdjustment(settlementID: "settlement-b-g1", amount: Money(cents: 30_000)),
        ])

        // Posting legs: savings −300, B +300/−300 net 0, savings +300/−300, A +300.
        let byPool = Dictionary(grouping: result.postingLegs, by: \.poolID).mapValues { legs in
            legs.map(\.delta)
        }
        #expect(byPool["pool-b"] == [Money(cents: 30_000), Money(cents: -30_000)])
        #expect(byPool["pool-savings"] == [
            Money(cents: -30_000), Money(cents: 30_000), Money(cents: -30_000),
        ])
        #expect(byPool["pool-a"] == [Money(cents: 30_000)])
        #expect(try builder.lotRemaining(lotID: "S2a") == Money(cents: 120_000))
    }

    @Test("替代来源直接从选定片段出账，不认领原失效来源")
    func alternativeRecoveryDrawsOnlySelectedLot() throws {
        let snapshot = try multiHopSnapshot()
        var builder = try ProvenanceBuilder(
            snapshot: snapshot,
            idPrefix: "recover-",
            currentOperationID: "op-recover",
            planning: true
        )
        let result = try builder.recoverSettlement(
            sourceLotID: "S2b",
            amount: Money(cents: 100),
            targetPoolID: "pool-a",
            targetSettlementID: "settlement-a-g1",
            isAlternative: true,
            effectiveDate: P1.date(2026, 6, 2)
        )
        #expect(result.leg.hops.isEmpty)
        #expect(result.settlementAdjustments == [
            ProvenanceBuilder.SettlementAdjustment(settlementID: "settlement-a-g1", amount: Money(cents: 100)),
        ])
        #expect(result.postingLegs.map(\.poolID) == ["pool-savings", "pool-a"])
        #expect(try builder.lotRemaining(lotID: "S2b") == .zero)
    }

    // MARK: - Planner

    @Test("归档计划：正结转生成储蓄 posting，settlement 创建并归档生命周期")
    func archivePlanCarriesPositive() throws {
        let pool = try P1.budgetPool(id: "pool-a", budgetID: "a")
        let savings = try P1.savingsPool()
        let budget = try P1.budget(
            id: "a", name: "A", poolID: "pool-a",
            start: P1.date(2026, 1, 1), end: P1.date(2026, 1, 31),
            status: .active
        )
        let lot = try FundLot(id: "RA", poolID: "pool-a", originalAmount: Money(cents: 150_000), originOperationID: "op-1", issuedOn: P1.date(2026, 1, 1))
        let issue = try LotMovement(id: "mv", lotID: "RA", poolID: "pool-a", operationID: "op-1", kind: .issue, amount: Money(cents: 150_000), effectiveDate: P1.date(2026, 1, 1))
        let snapshot = LedgerSnapshot(
            revision: LedgerRevision(1),
            pools: [pool, savings],
            budgets: [budget],
            postings: [try P1.posting(id: "p", poolID: "pool-a", delta: Money(cents: 150_000), date: P1.date(2026, 1, 1))],
            lots: [lot],
            movements: [issue]
        )
        let plan = try ImpactPlanner.prepare(
            command: P5Core.archive(id: "arch", budgetID: "a", on: P1.date(2026, 2, 1)),
            snapshot: snapshot
        )
        #expect(plan.settlementCreations.count == 1)
        #expect(plan.settlementCreations.first?.carriedAmount == Money(cents: 150_000))
        #expect(plan.settlementCreations.first?.lifecycleGeneration == 1)
        #expect(plan.budgetLifecycles.first?.status == .archived)
        #expect(plan.postings.filter { $0.poolID == "pool-a" }.map(\.delta) == [Money(cents: -150_000)])
        #expect(plan.postings.filter { $0.poolID == "pool-savings" }.map(\.delta) == [Money(cents: 150_000)])
        #expect(plan.postings.allSatisfy { $0.settlementID == plan.settlementCreations.first?.id })
    }

    @Test("归档计划：R≤0 不产生任何结转 posting")
    func archivePlanZeroAndNegative() throws {
        let pool = try P1.budgetPool(id: "pool-a", budgetID: "a")
        let savings = try P1.savingsPool()
        let budget = try P1.budget(
            id: "a", name: "A", poolID: "pool-a",
            start: P1.date(2026, 1, 1), end: P1.date(2026, 1, 31),
            status: .active
        )
        // A negative residual is a real deficit-backed pool.
        let gap = try LotMovement(id: "gap", lotID: nil, poolID: "pool-a", operationID: "op-1", kind: .deficit, amount: Money(cents: 50_000), effectiveDate: P1.date(2026, 1, 10), consumedExpenseID: "e1", deficitID: "gap")
        let snapshot = LedgerSnapshot(
            revision: LedgerRevision(1),
            pools: [pool, savings],
            budgets: [budget],
            postings: [try P1.posting(id: "p", poolID: "pool-a", delta: Money(cents: -50_000), date: P1.date(2026, 1, 10))],
            movements: [gap]
        )
        let plan = try ImpactPlanner.prepare(
            command: P5Core.archive(id: "arch", budgetID: "a", on: P1.date(2026, 2, 1)),
            snapshot: snapshot
        )
        #expect(plan.postings.isEmpty)
        #expect(plan.settlementCreations.first?.targetAmount == .zero)
        #expect(plan.settlementCreations.first?.carriedAmount == .zero)
    }

    @Test("多跳计划：补记 300 的 settlement updates 与 posting legs 完整")
    func multiHopCorrectionPlan() throws {
        let snapshot = try multiHopSnapshot()
        let plan = try ImpactPlanner.prepare(
            command: P5Core.expenseWithSelection(
                id: "backdate",
                cents: 30_000,
                on: P1.date(2026, 1, 20),
                budgetIDs: ["a"],
                selection: SettlementRecoverySelection(
                    settlementID: "settlement-a-g1",
                    rootLotID: "RA",
                    poolID: "pool-savings",
                    lotID: "S2a",
                    amount: Money(cents: 30_000),
                    isAlternative: false
                )
            ),
            snapshot: snapshot
        )
        let updates = Dictionary(uniqueKeysWithValues: plan.settlementUpdates.map { ($0.id, $0) })
        #expect(updates["settlement-a-g1"]?.targetAmount == Money(cents: 120_000))
        #expect(updates["settlement-b-g1"]?.targetAmount == Money(cents: 120_100))
        #expect(updates["settlement-b-g1"]?.carriedAmount == Money(cents: 120_100))
        #expect(plan.postings.filter { $0.poolID == "pool-a" }.map(\.delta)
            == [Money(cents: -30_000), Money(cents: 30_000)])
        #expect(plan.postings.filter { $0.poolID == "pool-b" }.map(\.delta)
            == [Money(cents: 30_000), Money(cents: -30_000)])
    }

    @Test("指纹区分不同的结算来源选择")
    func fingerprintDistinguishesSelections() {
        let base = P5Core.expenseWithSelection(
            id: "e", cents: 1_000, on: P1.date(2026, 1, 10), budgetIDs: ["a"],
            selection: SettlementRecoverySelection(
                settlementID: "s-a", rootLotID: "r", poolID: "p", lotID: "l1",
                amount: Money(cents: 1_000), isAlternative: false
            )
        )
        let other = P5Core.expenseWithSelection(
            id: "e", cents: 1_000, on: P1.date(2026, 1, 10), budgetIDs: ["a"],
            selection: SettlementRecoverySelection(
                settlementID: "s-a", rootLotID: "r", poolID: "p", lotID: "l2",
                amount: Money(cents: 1_000), isAlternative: false
            )
        )
        let alternative = P5Core.expenseWithSelection(
            id: "e", cents: 1_000, on: P1.date(2026, 1, 10), budgetIDs: ["a"],
            selection: SettlementRecoverySelection(
                settlementID: "s-a", rootLotID: "r", poolID: "p", lotID: "l1",
                amount: Money(cents: 1_000), isAlternative: true
            )
        )
        #expect(ImpactPlanner.commandFingerprint(base) != ImpactPlanner.commandFingerprint(other))
        #expect(ImpactPlanner.commandFingerprint(base) != ImpactPlanner.commandFingerprint(alternative))
        #expect(ImpactPlanner.commandFingerprint(base) == ImpactPlanner.commandFingerprint(base))
    }

    @Test("遗漏期间候选只列出未关联该预算的存活支出")
    func missingPeriodCandidates() throws {
        let expense = try P1.expense(id: "e1", Money(cents: 1_000), on: P1.date(2026, 2, 10))
        let linked = try ExpenseBudgetLink(expenseID: "e1", budgetID: "b", deductedAmount: Money(cents: 1_000))
        let snapshot = LedgerSnapshot(
            revision: LedgerRevision(1),
            transactions: [expense],
            expenseBudgetLinks: [linked]
        )
        let period = try LedgerDateRange(start: P1.date(2026, 2, 1), end: P1.date(2026, 2, 28))
        #expect(SettlementResolver.missingPeriodExpenseCandidates(snapshot: snapshot, budgetID: "a", period: period).map(\.expenseID) == ["e1"])
        #expect(SettlementResolver.missingPeriodExpenseCandidates(snapshot: snapshot, budgetID: "b", period: period).isEmpty)
    }
}

/// Command builders shared by the P5 Core tests.
private enum P5Core {
    static func archive(id: String, budgetID: String, on date: LocalDate) -> LedgerCommand {
        let at = P1.instant(on: date)
        return .archiveBudget(
            ArchiveBudgetCommand(id: id, budgetID: budgetID, occurredAt: at, recordedAt: at)
        )
    }

    static func expenseWithSelection(
        id: String,
        cents: Int64,
        on date: LocalDate,
        budgetIDs: [String],
        selection: SettlementRecoverySelection
    ) -> LedgerCommand {
        let at = P1.instant(on: date)
        return .recordExpense(
            ExpenseCommand(
                id: id,
                amount: Money(cents: cents),
                occurredAt: at,
                recordedAt: at,
                budgetIDs: budgetIDs,
                settlementRecoverySelections: [selection]
            )
        )
    }
}
