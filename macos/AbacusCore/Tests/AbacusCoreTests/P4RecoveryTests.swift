import Foundation
import Testing

@testable import AbacusCore

/// A tiny pure "commit simulator" for the Core recovery tests. It replays a
/// sequence of provenance operations through the same `ProvenanceBuilder` the
/// production planner uses and keeps the resulting lots/movements/postings, so a
/// test can build a committed snapshot and then plan the next command against it.
private struct CoreLedgerSim {
    var revision = LedgerRevision.initial
    var pools: [Pool] = []
    var budgets: [Budget] = []
    var transactions: [Transaction] = []
    var links: [ExpenseBudgetLink] = []
    var postings: [Posting] = []
    var lots: [FundLot] = []
    var movements: [LotMovement] = []
    private var sequence = 0

    var snapshot: LedgerSnapshot {
        LedgerSnapshot(
            revision: revision,
            pools: pools,
            budgets: budgets,
            transactions: transactions,
            expenseBudgetLinks: links,
            postings: postings,
            lots: lots,
            movements: movements
        )
    }

    private mutating func nextOperation() -> String {
        sequence += 1
        return "op-\(sequence)"
    }

    private mutating func run(
        _ operationID: String,
        _ body: (inout ProvenanceBuilder) throws -> Void
    ) throws {
        var builder = try ProvenanceBuilder(
            snapshot: snapshot,
            idPrefix: "\(operationID)-",
            currentOperationID: operationID,
            planning: false
        )
        try body(&builder)
        let result = try builder.toFinal()
        lots = result.lots
        movements = result.movements
    }

    mutating func addBudget(id: String, poolID: String, name: String) throws {
        pools.append(try P1.budgetPool(id: poolID, budgetID: id))
        budgets.append(
            try P1.budget(
                id: id,
                name: name,
                poolID: poolID,
                start: P1.date(2026, 1, 1),
                end: P1.date(2026, 12, 31)
            )
        )
    }

    mutating func addSavings(poolID: String = "pool-savings") throws {
        pools.append(try P1.savingsPool(id: poolID))
    }

    mutating func addUnallocated(poolID: String = "pool-unallocated") throws {
        pools.append(try P1.unallocatedPool(id: poolID))
    }

    mutating func issue(poolID: String, cents: Int64, date: LocalDate) throws {
        let op = nextOperation()
        try run(op) { try $0.credit(poolID: poolID, amount: Money(cents: cents), effectiveDate: date) }
        postings.append(try P1.posting(id: "p-\(op)", operationID: op, poolID: poolID, delta: Money(cents: cents), date: date))
        revision = revision.next()
    }

    mutating func transfer(from: String, to: String, cents: Int64, date: LocalDate) throws {
        let op = nextOperation()
        try run(op) {
            try $0.transfer(sourcePoolID: from, destinationPoolID: to, amount: Money(cents: cents), effectiveDate: date)
        }
        postings.append(try P1.posting(id: "p-\(op)-out", operationID: op, poolID: from, delta: Money(cents: -cents), date: date))
        postings.append(try P1.posting(id: "p-\(op)-in", operationID: op, poolID: to, delta: Money(cents: cents), date: date))
        revision = revision.next()
    }

    mutating func expense(id: String, poolID: String, budgetID: String, cents: Int64, date: LocalDate) throws {
        let op = nextOperation()
        try run(op) {
            try $0.debit(poolID: poolID, amount: Money(cents: cents), effectiveDate: date, consumedExpenseID: id)
        }
        transactions.append(try P1.expense(id: id, Money(cents: cents), on: date))
        links.append(
            try ExpenseBudgetLink(expenseID: id, budgetID: budgetID, deductedAmount: Money(cents: cents))
        )
        postings.append(try P1.posting(id: "p-\(op)", operationID: op, poolID: poolID, delta: Money(cents: -cents), date: date))
        revision = revision.next()
    }
}

/// P4 explicit recovery rule-layer coverage: per-gap binding, same-source vs
/// alternative selection, unrelated-pool rejection, multi-gap repair, multi-hop
/// unwinding along the lot DAG, and typed rejection of malicious provenance.
@Suite("P4 显式追回与替代来源")
struct P4RecoveryTests {
    // MARK: - Helpers

    private func recoveryCommand(
        expense: String,
        option: RecoveryOptions,
        lotID: String,
        amount: Int64,
        isAlternative: Bool,
        poolID: String? = nil,
        id: String = "recover-1"
    ) -> LedgerCommand {
        .recover(
            RecoveryCommand(
                id: id,
                originalExpenseID: expense,
                targetPoolID: option.targetPoolID,
                deficitID: option.deficitID,
                invalidSourceLotIDs: option.invalidSourceLotIDs,
                selections: [
                    RecoverySelection(
                        poolID: poolID
                            ?? option.candidates.first(where: { $0.lotID == lotID })?.poolID
                            ?? option.alternativeSources.first(where: { $0.lotID == lotID })?.poolID
                            ?? option.targetPoolID,
                        lotID: lotID,
                        amount: Money(cents: amount),
                        isAlternative: isAlternative
                    )
                ],
                occurredAt: P1.instant(on: P1.date(2026, 6, 2)),
                recordedAt: P1.instant(on: P1.date(2026, 6, 2))
            )
        )
    }

    /// Manually resolved recovery options for a gap, mirroring the query layer.
    private func options(sim: CoreLedgerSim, expense: String, gap: UnresolvedGap) throws -> RecoveryOptions {
        let invalid = try ProvenanceResolver.invalidSourceLotIDs(
            snapshot: sim.snapshot,
            originalExpenseID: expense,
            targetPoolID: gap.poolID,
            deficitID: gap.deficitID
        )
        let candidates = try ProvenanceResolver.sameSourceCandidates(
            snapshot: sim.snapshot,
            originalExpenseID: expense,
            targetPoolID: gap.poolID,
            deficitID: gap.deficitID
        )
        let alternatives = try ProvenanceResolver.relatedAlternativeSources(
            snapshot: sim.snapshot,
            invalidSourceLotIDs: invalid,
            targetPoolID: gap.poolID,
            excludingLotIDs: candidates.map(\.lotID)
        )
        return RecoveryOptions(
            originalExpenseID: expense,
            expenseAmount: Money(cents: 1),
            expenseDate: P1.date(2026, 6, 1),
            targetPoolID: gap.poolID,
            targetPoolName: gap.poolID,
            deficitID: gap.deficitID,
            invalidSourceLotIDs: invalid,
            unresolvedGap: gap.unresolved,
            candidates: candidates,
            alternativeSources: alternatives
        )
    }

    // MARK: - Same-source vs alternative

    @Test("同源已耗用不可追回；随后存款不算同源候选")
    func consumedSameSourceIsNotOffered() throws {
        // e1 overdraws the 100 budget by 50, consuming the only root lot; a later
        // unrelated deposit into the same pool must not become a same-source offer.
        let pool = try P1.budgetPool(id: "p", budgetID: "b")
        let root = try FundLot(
            id: "root", poolID: "p", originalAmount: Money(cents: 10_000),
            originOperationID: "op-1", issuedOn: P1.date(2026, 1, 1)
        )
        let issue = try LotMovement(
            id: "mv-issue", lotID: "root", poolID: "p", operationID: "op-1",
            kind: .issue, amount: Money(cents: 10_000), effectiveDate: P1.date(2026, 1, 1)
        )
        let consume = try LotMovement(
            id: "mv-consume", lotID: "root", poolID: "p", operationID: "op-2",
            kind: .consume, amount: Money(cents: -10_000), effectiveDate: P1.date(2026, 2, 1),
            consumedExpenseID: "e1"
        )
        let gap = try LotMovement(
            id: "gap-1", lotID: nil, poolID: "p", operationID: "op-3",
            kind: .deficit, amount: Money(cents: 5_000), effectiveDate: P1.date(2026, 2, 1),
            consumedExpenseID: "e1", deficitID: "gap-1"
        )
        let later = try FundLot(
            id: "later", poolID: "p", originalAmount: Money(cents: 20_000),
            originOperationID: "op-4", issuedOn: P1.date(2026, 3, 1)
        )
        let laterIssue = try LotMovement(
            id: "mv-later", lotID: "later", poolID: "p", operationID: "op-4",
            kind: .issue, amount: Money(cents: 20_000), effectiveDate: P1.date(2026, 3, 1)
        )
        let snapshot = LedgerSnapshot(
            revision: LedgerRevision(4),
            pools: [pool],
            lots: [root, later],
            movements: [issue, consume, gap, laterIssue]
        )

        let candidateIDs = try ProvenanceResolver.sameSourceCandidates(
            snapshot: snapshot, originalExpenseID: "e1", targetPoolID: "p", deficitID: "gap-1"
        ).map(\.lotID)
        #expect(candidateIDs.isEmpty)
        #expect(
            try ProvenanceResolver.descendantLotIDs(snapshot: snapshot, from: ["root"]) == ["root"]
        )
    }

    @Test("显式替代来源偿还成功，替代 lot 与 deficit 同 operation 绑定")
    func explicitAlternativeSucceeds() throws {
        var sim = CoreLedgerSim()
        try sim.addBudget(id: "b1", poolID: "p1", name: "预算一")
        try sim.addSavings()
        try sim.issue(poolID: "p1", cents: 10_000, date: P1.date(2026, 1, 1))
        try sim.issue(poolID: "pool-savings", cents: 50_000, date: P1.date(2026, 1, 2))
        try sim.expense(id: "e1", poolID: "p1", budgetID: "b1", cents: 15_000, date: P1.date(2026, 2, 1))

        let gaps = try ProvenanceResolver.unresolvedGaps(snapshot: sim.snapshot, originalExpenseID: "e1")
        #expect(gaps.count == 1)
        let gap = try #require(gaps.first)
        #expect(gap.unresolved == Money(cents: 5_000))
        let option = try options(sim: sim, expense: "e1", gap: gap)
        // The only positive lot left is savings, offered explicitly as an alternative.
        #expect(option.candidates.isEmpty)
        let savingsLot = try #require(option.alternativeSources.first { $0.poolID == "pool-savings" })

        let plan = try ImpactPlanner.prepare(
            command: recoveryCommand(
                expense: "e1", option: option, lotID: savingsLot.lotID, amount: 5_000, isAlternative: true
            ),
            snapshot: sim.snapshot
        )

        #expect(plan.command.kind == .recover)
        #expect(plan.transactions.isEmpty)
        #expect(try Money.sum(plan.postings.filter { $0.poolID == "pool-savings" }.map(\.delta)) == Money(cents: -5_000))
        #expect(try Money.sum(plan.postings.filter { $0.poolID == "p1" }.map(\.delta)) == Money(cents: 5_000))
        #expect(plan.recoveryAllocations.count == 1)
        let allocation = try #require(plan.recoveryAllocations.first)
        #expect(allocation.deficitID == gap.deficitID)
        #expect(allocation.invalidSourceLotIDs == option.invalidSourceLotIDs)
        #expect(allocation.legs == [RecoveryAllocation.Leg(
            sourcePoolID: "pool-savings",
            sourceLotID: savingsLot.lotID,
            amount: Money(cents: 5_000),
            isAlternative: true,
            originPoolID: "pool-savings",
            originLotID: savingsLot.lotID,
            hops: []
        )])
    }

    @Test("无关预算的来源被拒绝")
    func unrelatedBudgetSourceRejected() throws {
        var sim = CoreLedgerSim()
        try sim.addBudget(id: "b1", poolID: "p1", name: "预算一")
        try sim.addBudget(id: "b2", poolID: "p2", name: "无关预算")
        try sim.addSavings()
        try sim.issue(poolID: "p1", cents: 10_000, date: P1.date(2026, 1, 1))
        try sim.issue(poolID: "pool-savings", cents: 50_000, date: P1.date(2026, 1, 2))
        // b2 is funded but never received anything from p1's chain.
        try sim.issue(poolID: "p2", cents: 30_000, date: P1.date(2026, 1, 3))
        try sim.expense(id: "e1", poolID: "p1", budgetID: "b1", cents: 15_000, date: P1.date(2026, 2, 1))

        let gap = try #require(try ProvenanceResolver.unresolvedGaps(snapshot: sim.snapshot, originalExpenseID: "e1").first)
        let option = try options(sim: sim, expense: "e1", gap: gap)
        #expect(!option.alternativeSources.contains { $0.poolID == "p2" })

        let unrelatedLot = try #require(sim.lots.first { $0.poolID == "p2" }?.id)
        #expect(throws: LedgerInvariantViolation.recoverySourceNotAllowed(lotID: unrelatedLot, poolID: "p2")) {
            _ = try ImpactPlanner.prepare(
                command: recoveryCommand(
                    expense: "e1", option: option, lotID: unrelatedLot, amount: 5_000,
                    isAlternative: true, poolID: "p2"
                ),
                snapshot: sim.snapshot
            )
        }
    }

    @Test("不足与超额选择都拒绝，且绑定 invalidSource 不匹配也拒绝")
    func insufficientOverAndStaleSourceRejected() throws {
        var sim = CoreLedgerSim()
        try sim.addBudget(id: "b1", poolID: "p1", name: "预算一")
        try sim.addSavings()
        try sim.issue(poolID: "p1", cents: 10_000, date: P1.date(2026, 1, 1))
        try sim.issue(poolID: "pool-savings", cents: 50_000, date: P1.date(2026, 1, 2))
        try sim.expense(id: "e1", poolID: "p1", budgetID: "b1", cents: 15_000, date: P1.date(2026, 2, 1))

        let gap = try #require(try ProvenanceResolver.unresolvedGaps(snapshot: sim.snapshot, originalExpenseID: "e1").first)
        let option = try options(sim: sim, expense: "e1", gap: gap)
        let savingsLot = try #require(option.alternativeSources.first { $0.poolID == "pool-savings" })

        #expect(throws: LedgerInvariantViolation.recoveryGapMismatch(
            expenseID: "e1", unresolved: Money(cents: 5_000), selected: Money(cents: 3_000)
        )) {
            _ = try ImpactPlanner.prepare(
                command: recoveryCommand(expense: "e1", option: option, lotID: savingsLot.lotID, amount: 3_000, isAlternative: true),
                snapshot: sim.snapshot
            )
        }
        #expect(throws: LedgerInvariantViolation.recoveryGapMismatch(
            expenseID: "e1", unresolved: Money(cents: 5_000), selected: Money(cents: 8_000)
        )) {
            _ = try ImpactPlanner.prepare(
                command: recoveryCommand(expense: "e1", option: option, lotID: savingsLot.lotID, amount: 8_000, isAlternative: true),
                snapshot: sim.snapshot
            )
        }

        // A stale/fabricated invalid source is rejected before anything is built.
        let stale = RecoveryCommand(
            id: "recover-stale",
            originalExpenseID: "e1",
            targetPoolID: option.targetPoolID,
            deficitID: option.deficitID,
            invalidSourceLotIDs: ["fabricated-root"],
            selections: [RecoverySelection(poolID: "pool-savings", lotID: savingsLot.lotID, amount: Money(cents: 5_000), isAlternative: true)],
            occurredAt: P1.instant(on: P1.date(2026, 6, 2)),
            recordedAt: P1.instant(on: P1.date(2026, 6, 2))
        )
        #expect(throws: LedgerInvariantViolation.recoveryInvalidSourceMismatch(
            expenseID: "e1", expected: option.invalidSourceLotIDs, provided: ["fabricated-root"]
        )) {
            _ = try ImpactPlanner.prepare(command: .recover(stale), snapshot: sim.snapshot)
        }
    }

    @Test("多个预算缺口分别独立修复")
    func multipleBudgetGapsRepairSeparately() throws {
        var sim = CoreLedgerSim()
        try sim.addBudget(id: "b1", poolID: "p1", name: "预算一")
        try sim.addBudget(id: "b2", poolID: "p2", name: "预算二")
        try sim.addSavings()
        try sim.issue(poolID: "p1", cents: 6_000, date: P1.date(2026, 1, 1))
        // p2 has no funding at all.
        try sim.issue(poolID: "pool-savings", cents: 50_000, date: P1.date(2026, 1, 2))
        // A 100 expense linked to both budgets deducts the full amount from each.
        let opExpense = "op-e1"
        var builder = try ProvenanceBuilder(
            snapshot: sim.snapshot, idPrefix: "\(opExpense)-", currentOperationID: opExpense, planning: false
        )
        try builder.debit(poolID: "p1", amount: Money(cents: 10_000), effectiveDate: P1.date(2026, 2, 1), consumedExpenseID: "e1")
        try builder.debit(poolID: "p2", amount: Money(cents: 10_000), effectiveDate: P1.date(2026, 2, 1), consumedExpenseID: "e1")
        let result = try builder.toFinal()
        sim.lots = result.lots
        sim.movements = result.movements
        sim.transactions.append(try P1.expense(id: "e1", Money(cents: 10_000), on: P1.date(2026, 2, 1)))
        sim.links.append(try ExpenseBudgetLink(expenseID: "e1", budgetID: "b1", deductedAmount: Money(cents: 10_000)))
        sim.links.append(try ExpenseBudgetLink(expenseID: "e1", budgetID: "b2", deductedAmount: Money(cents: 10_000)))
        sim.postings.append(try P1.posting(id: "pd1", operationID: opExpense, poolID: "p1", delta: Money(cents: -10_000), date: P1.date(2026, 2, 1)))
        sim.postings.append(try P1.posting(id: "pd2", operationID: opExpense, poolID: "p2", delta: Money(cents: -10_000), date: P1.date(2026, 2, 1)))

        let gaps = try ProvenanceResolver.unresolvedGaps(snapshot: sim.snapshot, originalExpenseID: "e1")
        #expect(gaps.count == 2)
        #expect(Set(gaps.map(\.poolID)) == Set(["p1", "p2"]))
        #expect(gaps.first(where: { $0.poolID == "p1" })?.unresolved == Money(cents: 4_000))
        #expect(gaps.first(where: { $0.poolID == "p2" })?.unresolved == Money(cents: 10_000))

        // Repair each gap with its own operation against the savings alternative.
        for gap in gaps {
            let option = try options(sim: sim, expense: "e1", gap: gap)
            let savingsLot = try #require(option.alternativeSources.first { $0.poolID == "pool-savings" })
            let plan = try ImpactPlanner.prepare(
                command: recoveryCommand(
                    expense: "e1", option: option,
                    lotID: savingsLot.lotID, amount: gap.unresolved.cents,
                    isAlternative: true, id: "recover-\(gap.poolID)"
                ),
                snapshot: sim.snapshot
            )
            #expect(plan.recoveryAllocations.first?.deficitID == gap.deficitID)
            #expect(plan.recoveryAllocations.first?.targetPoolID == gap.poolID)
        }
    }

    // MARK: - Multi-hop

    @Test("同源未耗用片段（A→储蓄 后 A 补记支出）可直接追回")
    func sameSourceUnconsumedFragmentRecovers() throws {
        var sim = CoreLedgerSim()
        try sim.addBudget(id: "a", poolID: "pool-a", name: "A")
        try sim.addSavings()
        try sim.issue(poolID: "pool-a", cents: 150_000, date: P1.date(2026, 1, 1))
        try sim.transfer(from: "pool-a", to: "pool-savings", cents: 150_000, date: P1.date(2026, 1, 2))
        try sim.expense(id: "e-a", poolID: "pool-a", budgetID: "a", cents: 30_000, date: P1.date(2026, 1, 3))

        let gap = try #require(try ProvenanceResolver.unresolvedGaps(snapshot: sim.snapshot, originalExpenseID: "e-a").first)
        let option = try options(sim: sim, expense: "e-a", gap: gap)
        let candidate = try #require(option.candidates.first)
        #expect(option.alternativeSources.isEmpty)

        let plan = try ImpactPlanner.prepare(
            command: recoveryCommand(expense: "e-a", option: option, lotID: candidate.lotID, amount: 30_000, isAlternative: false),
            snapshot: sim.snapshot
        )
        #expect(try Money.sum(plan.postings.filter { $0.poolID == "pool-savings" }.map(\.delta)) == Money(cents: -30_000))
        #expect(plan.postings.filter { $0.poolID == "pool-savings" }.map(\.delta) == [Money(cents: -30_000)])
        #expect(try Money.sum(plan.postings.filter { $0.poolID == "pool-a" }.map(\.delta)) == Money(cents: 30_000))
        // The plan is balance-consistent (makePlan ran validateBalances).
        let leg = try #require(plan.recoveryAllocations.first?.legs.first)
        #expect(leg.isAlternative == false)
        #expect(leg.hops.count == 1)
        #expect(leg.originPoolID == "pool-a")
        #expect(option.invalidSourceLotIDs.contains(leg.originLotID))
    }

    @Test("多跳 A→储蓄→B→储蓄：最终持有只扣一次，中间预算显式净 0")
    func multiHopRecoveryUnwindsTransferChain() throws {
        var sim = CoreLedgerSim()
        try sim.addBudget(id: "a", poolID: "pool-a", name: "A")
        try sim.addBudget(id: "b", poolID: "pool-b", name: "B")
        try sim.addSavings()
        try sim.issue(poolID: "pool-a", cents: 150_000, date: P1.date(2026, 1, 1))
        try sim.transfer(from: "pool-a", to: "pool-savings", cents: 150_000, date: P1.date(2026, 1, 2))
        try sim.transfer(from: "pool-savings", to: "pool-b", cents: 100_000, date: P1.date(2026, 1, 3))
        try sim.transfer(from: "pool-b", to: "pool-savings", cents: 100_000, date: P1.date(2026, 1, 4))
        // Backdated A expense of 300 creates a real gap in A's pool.
        try sim.expense(id: "e-a", poolID: "pool-a", budgetID: "a", cents: 30_000, date: P1.date(2026, 1, 5))

        let balance = { (poolID: String) in
            try LedgerCalculator.poolBalance(poolID: poolID, postings: sim.postings)
        }
        #expect(try balance("pool-savings") == Money(cents: 150_000))
        #expect(try balance("pool-b") == .zero)
        #expect(try balance("pool-a") == Money(cents: -30_000))

        let gap = try #require(try ProvenanceResolver.unresolvedGaps(snapshot: sim.snapshot, originalExpenseID: "e-a").first)
        #expect(gap.unresolved == Money(cents: 30_000))
        let option = try options(sim: sim, expense: "e-a", gap: gap)
        // The final savings child (descended from B) is the same-source fragment.
        #expect(!option.candidates.isEmpty)
        let finalLot = try #require(
            option.candidates.first { candidate in
                sim.lots.first { $0.id == candidate.lotID }?.parentLotID.flatMap { parent in
                    sim.lots.first { $0.id == parent }?.poolID
                } == "pool-b"
            }
        )

        let plan = try ImpactPlanner.prepare(
            command: recoveryCommand(expense: "e-a", option: option, lotID: finalLot.lotID, amount: 30_000, isAlternative: false),
            snapshot: sim.snapshot
        )

        // Every real leg has an authoritative posting of the same operation: the
        // final holder loses, every intermediate pool (B) shows its true +/− pair,
        // and the target gains — no two-entry net shortcut.
        #expect(try Money.sum(plan.postings.filter { $0.poolID == "pool-savings" }.map(\.delta)) == Money(cents: -30_000))
        #expect(plan.postings.filter { $0.poolID == "pool-savings" }.map(\.delta)
            == [Money(cents: -30_000), Money(cents: 30_000), Money(cents: -30_000)])
        #expect(plan.postings.filter { $0.poolID == "pool-b" }.map(\.delta)
            == [Money(cents: 30_000), Money(cents: -30_000)])
        #expect(try Money.sum(plan.postings.filter { $0.poolID == "pool-a" }.map(\.delta)) == Money(cents: 30_000))

        // A single operation carries both compensation legs for B, netting to zero.
        let compensationMagnitudes = plan.movements
            .filter { $0.kind == .compensate }
            .map(\.amount)
        #expect(compensationMagnitudes == [
            Money(cents: -30_000), Money(cents: 30_000),
            Money(cents: -30_000), Money(cents: 30_000),
            Money(cents: -30_000), Money(cents: 30_000),
        ])

        // The persisted allocation records the complete final-holder → bound-root
        // path, each hop referencing the exact committed transfer pair.
        let leg = try #require(plan.recoveryAllocations.first?.legs.first)
        #expect(!leg.isAlternative)
        #expect(leg.hops.count == 3)
        #expect(leg.hops.map(\.childPoolID) == ["pool-savings", "pool-b", "pool-savings"])
        #expect(leg.hops.map(\.parentPoolID) == ["pool-b", "pool-savings", "pool-a"])
        let movementIDs = Set(sim.movements.map(\.id))
        for hop in leg.hops {
            #expect(hop.amount == Money(cents: 30_000))
            #expect(movementIDs.contains(hop.transferInMovementID))
            #expect(movementIDs.contains(hop.transferOutMovementID))
        }
        #expect(leg.originPoolID == "pool-a")
        #expect(option.invalidSourceLotIDs.contains(leg.originLotID))
    }

    // MARK: - Malicious provenance

    private func minimalPool(_ id: String = "p") throws -> Pool {
        try P1.budgetPool(id: id, budgetID: "b-\(id)")
    }

    @Test("恶意 movement 循环（反向引用前向）被类型化拒绝")
    func maliciousMovementCycleRejected() throws {
        let lot = try FundLot(
            id: "lot", poolID: "p", originalAmount: Money(cents: 10_000),
            originOperationID: "op", issuedOn: P1.date(2026, 1, 1)
        )
        let issue = try LotMovement(
            id: "mv-issue", lotID: "lot", poolID: "p", operationID: "op",
            kind: .issue, amount: Money(cents: 10_000), effectiveDate: P1.date(2026, 1, 1)
        )
        let a = try LotMovement(
            id: "mv-a", lotID: "lot", poolID: "p", operationID: "op",
            kind: .compensate, amount: Money(cents: -1_000), effectiveDate: P1.date(2026, 2, 1),
            reversesMovementID: "mv-b"
        )
        let b = try LotMovement(
            id: "mv-b", lotID: "lot", poolID: "p", operationID: "op",
            kind: .compensate, amount: Money(cents: 1_000), effectiveDate: P1.date(2026, 2, 2),
            reversesMovementID: "mv-a"
        )
        #expect(throws: LedgerInvariantViolation.movementReferenceNotEarlier(movementID: "mv-a", referenceID: "mv-b")) {
            _ = try ProvenanceBuilder(
                snapshot: LedgerSnapshot(revision: LedgerRevision(1), pools: [try self.minimalPool()], lots: [lot], movements: [issue, a, b]),
                idPrefix: "t-", currentOperationID: "t", planning: false
            )
        }
    }

    @Test("movement 与其 lot 的池不一致被拒绝")
    func movementPoolMismatchRejected() throws {
        let lot = try FundLot(
            id: "lot", poolID: "p", originalAmount: Money(cents: 10_000),
            originOperationID: "op", issuedOn: P1.date(2026, 1, 1)
        )
        let issue = try LotMovement(
            id: "mv", lotID: "lot", poolID: "q", operationID: "op",
            kind: .issue, amount: Money(cents: 10_000), effectiveDate: P1.date(2026, 1, 1)
        )
        #expect(throws: LedgerInvariantViolation.movementPoolMismatch(movementID: "mv", poolID: "q", lotPoolID: "p")) {
            _ = try ProvenanceBuilder(
                snapshot: LedgerSnapshot(revision: LedgerRevision(1), pools: [try self.minimalPool()], lots: [lot], movements: [issue]),
                idPrefix: "t-", currentOperationID: "t", planning: false
            )
        }
    }

    @Test("release 必须引用真实 consume 且同 lot/pool/expense")
    func releaseMustReferenceConsume() throws {
        let lot = try FundLot(
            id: "lot", poolID: "p", originalAmount: Money(cents: 10_000),
            originOperationID: "op", issuedOn: P1.date(2026, 1, 1)
        )
        let issue = try LotMovement(
            id: "mv-issue", lotID: "lot", poolID: "p", operationID: "op",
            kind: .issue, amount: Money(cents: 10_000), effectiveDate: P1.date(2026, 1, 1)
        )
        let out = try LotMovement(
            id: "mv-out", lotID: "lot", poolID: "p", operationID: "op",
            kind: .transferOut, amount: Money(cents: -5_000), effectiveDate: P1.date(2026, 2, 1)
        )
        let release = try LotMovement(
            id: "mv-release", lotID: "lot", poolID: "p", operationID: "op",
            kind: .release, amount: Money(cents: 5_000), effectiveDate: P1.date(2026, 3, 1),
            sourceMovementID: "mv-out", consumedExpenseID: "e1"
        )
        #expect(throws: LedgerInvariantViolation.releaseSourceNotConsume(movementID: "mv-release", sourceID: "mv-out")) {
            _ = try ProvenanceBuilder(
                snapshot: LedgerSnapshot(revision: LedgerRevision(1), pools: [try self.minimalPool()], lots: [lot], movements: [issue, out, release]),
                idPrefix: "t-", currentOperationID: "t", planning: false
            )
        }
    }

    @Test("transferIn 与 transferOut 份额不匹配被拒绝")
    func transferPairMismatchRejected() throws {
        let parent = try FundLot(
            id: "parent", poolID: "p", originalAmount: Money(cents: 10_000),
            originOperationID: "op", issuedOn: P1.date(2026, 1, 1)
        )
        let child = try FundLot(
            id: "child", poolID: "q", originalAmount: Money(cents: 5_000),
            originOperationID: "op", parentLotID: "parent", issuedOn: P1.date(2026, 2, 1)
        )
        let issue = try LotMovement(
            id: "mv-issue", lotID: "parent", poolID: "p", operationID: "op",
            kind: .issue, amount: Money(cents: 10_000), effectiveDate: P1.date(2026, 1, 1)
        )
        let out = try LotMovement(
            id: "mv-out", lotID: "parent", poolID: "p", operationID: "op",
            kind: .transferOut, amount: Money(cents: -2_000), effectiveDate: P1.date(2026, 2, 1)
        )
        let incoming = try LotMovement(
            id: "mv-in", lotID: "child", poolID: "q", operationID: "op",
            kind: .transferIn, amount: Money(cents: 5_000), effectiveDate: P1.date(2026, 2, 1),
            sourceMovementID: "mv-out"
        )
        #expect(throws: LedgerInvariantViolation.transferPairMismatch(movementID: "mv-in", sourceID: "mv-out")) {
            _ = try ProvenanceBuilder(
                snapshot: LedgerSnapshot(
                    revision: LedgerRevision(1),
                    pools: [try self.minimalPool("p"), try self.minimalPool("q")],
                    lots: [parent, child],
                    movements: [issue, out, incoming]
                ),
                idPrefix: "t-", currentOperationID: "t", planning: false
            )
        }
    }

    @Test("子片段份额不得凭空超过父片段")
    func childShareCannotExceedParent() throws {
        let parent = try FundLot(
            id: "parent", poolID: "p", originalAmount: Money(cents: 10_000),
            originOperationID: "op", issuedOn: P1.date(2026, 1, 1)
        )
        // Same origin, but a larger share than the parent ever held.
        let child = try FundLot(
            id: "child", poolID: "q", originalAmount: Money(cents: 15_000),
            originOperationID: "op", parentLotID: "parent", issuedOn: P1.date(2026, 2, 1)
        )
        let issue = try LotMovement(
            id: "mv-issue", lotID: "parent", poolID: "p", operationID: "op",
            kind: .issue, amount: Money(cents: 10_000), effectiveDate: P1.date(2026, 1, 1)
        )
        // A valid transfer pair (so the exact source reference is satisfied) whose
        // child nevertheless claims a larger share than the parent ever held.
        let out = try LotMovement(
            id: "mv-out", lotID: "parent", poolID: "p", operationID: "op",
            kind: .transferOut, amount: Money(cents: -15_000), effectiveDate: P1.date(2026, 2, 1)
        )
        let incoming = try LotMovement(
            id: "mv-in", lotID: "child", poolID: "q", operationID: "op",
            kind: .transferIn, amount: Money(cents: 15_000), effectiveDate: P1.date(2026, 2, 1),
            sourceMovementID: "mv-out"
        )
        #expect(throws: LedgerInvariantViolation.childShareExceedsParent(
            lotID: "child", parentID: "parent", share: Money(cents: 15_000), parentShare: Money(cents: 10_000)
        )) {
            _ = try ProvenanceBuilder(
                snapshot: LedgerSnapshot(
                    revision: LedgerRevision(1),
                    pools: [try self.minimalPool("p"), try self.minimalPool("q")],
                    lots: [parent, child],
                    movements: [issue, out, incoming]
                ),
                idPrefix: "t-", currentOperationID: "t", planning: false
            )
        }
    }

    @Test("transferIn 缺失 sourceMovementID 被类型化拒绝，不再按 lot 猜测")
    func transferInWithoutSourceIsRejected() throws {
        let parent = try FundLot(
            id: "parent", poolID: "p", originalAmount: Money(cents: 10_000),
            originOperationID: "op", issuedOn: P1.date(2026, 1, 1)
        )
        let child = try FundLot(
            id: "child", poolID: "q", originalAmount: Money(cents: 5_000),
            originOperationID: "op", parentLotID: "parent", issuedOn: P1.date(2026, 2, 1)
        )
        let issue = try LotMovement(
            id: "mv-issue", lotID: "parent", poolID: "p", operationID: "op",
            kind: .issue, amount: Money(cents: 10_000), effectiveDate: P1.date(2026, 1, 1)
        )
        let broken = try LotMovement(
            id: "mv-in", lotID: "child", poolID: "q", operationID: "op",
            kind: .transferIn, amount: Money(cents: 5_000), effectiveDate: P1.date(2026, 2, 1)
        )
        #expect(throws: LedgerInvariantViolation.transferInMissingSource(movementID: "mv-in")) {
            _ = try ProvenanceBuilder(
                snapshot: LedgerSnapshot(
                    revision: LedgerRevision(1),
                    pools: [try self.minimalPool("p"), try self.minimalPool("q")],
                    lots: [parent, child],
                    movements: [issue, broken]
                ),
                idPrefix: "t-", currentOperationID: "t", planning: false
            )
        }
    }

    @Test("同一 deficitID 跨池身份冲突被拒绝")
    func deficitIDAcrossPoolsRejected() throws {
        let g1 = try LotMovement(
            id: "g1", lotID: nil, poolID: "p", operationID: "op",
            kind: .deficit, amount: Money(cents: 1_000), effectiveDate: P1.date(2026, 1, 1),
            consumedExpenseID: "e1", deficitID: "shared"
        )
        let g2 = try LotMovement(
            id: "g2", lotID: nil, poolID: "q", operationID: "op",
            kind: .deficit, amount: Money(cents: 2_000), effectiveDate: P1.date(2026, 1, 1),
            consumedExpenseID: "e1", deficitID: "shared"
        )
        #expect(throws: LedgerInvariantViolation.deficitPoolMismatch(
            deficitID: "shared", expectedPoolID: "p", movementPoolID: "q"
        )) {
            _ = try ProvenanceBuilder(
                snapshot: LedgerSnapshot(
                    revision: LedgerRevision(1),
                    pools: [try self.minimalPool("p"), try self.minimalPool("q")],
                    movements: [g1, g2]
                ),
                idPrefix: "t-", currentOperationID: "t", planning: false
            )
        }
    }

    @Test("转移不产生交易，统计保持 0")
    func transferKeepsStatisticsZero() throws {
        var sim = CoreLedgerSim()
        try sim.addBudget(id: "b1", poolID: "p1", name: "预算一")
        try sim.addSavings()
        try sim.issue(poolID: "p1", cents: 10_000, date: P1.date(2026, 1, 1))
        try sim.transfer(from: "p1", to: "pool-savings", cents: 4_000, date: P1.date(2026, 1, 2))

        let range = try P1.range(P1.date(2026, 1, 1), P1.date(2026, 1, 31))
        let stats = try LedgerCalculator.statistics(in: range, transactions: sim.transactions)
        #expect(stats.income == .zero)
        #expect(stats.expense == .zero)
        #expect(stats.net == .zero)
        #expect(sim.transactions.isEmpty)
    }

    // MARK: - Complete same-source path

    @Test("同源 5 跳且储蓄重复出现：沿单 parent DAG 逐腿补偿，中间池净 0")
    func longSameSourceChainWithRepeatedPoolRecoversFully() throws {
        var sim = CoreLedgerSim()
        try sim.addBudget(id: "a", poolID: "pool-a", name: "A")
        try sim.addBudget(id: "b", poolID: "pool-b", name: "B")
        try sim.addBudget(id: "c", poolID: "pool-c", name: "C")
        try sim.addSavings()
        try sim.issue(poolID: "pool-a", cents: 150_000, date: P1.date(2026, 1, 1))
        try sim.transfer(from: "pool-a", to: "pool-savings", cents: 150_000, date: P1.date(2026, 1, 2))
        try sim.transfer(from: "pool-savings", to: "pool-b", cents: 100_000, date: P1.date(2026, 1, 3))
        try sim.transfer(from: "pool-b", to: "pool-savings", cents: 100_000, date: P1.date(2026, 1, 4))
        try sim.transfer(from: "pool-savings", to: "pool-c", cents: 80_000, date: P1.date(2026, 1, 5))
        try sim.transfer(from: "pool-c", to: "pool-savings", cents: 80_000, date: P1.date(2026, 1, 6))
        try sim.expense(id: "e-a", poolID: "pool-a", budgetID: "a", cents: 30_000, date: P1.date(2026, 1, 7))

        let gap = try #require(try ProvenanceResolver.unresolvedGaps(snapshot: sim.snapshot, originalExpenseID: "e-a").first)
        #expect(gap.unresolved == Money(cents: 30_000))
        let option = try options(sim: sim, expense: "e-a", gap: gap)
        // The final 300 fragment arrived C → savings last, so its chain is
        // savings → C → savings → B → savings → A (five transfer hops, three of
        // which are in the same savings pool — a repeated account is legal).
        let finalLot = try #require(option.candidates.first { candidate in
            guard let lot = sim.lots.first(where: { $0.id == candidate.lotID }),
                  let parent = sim.lots.first(where: { $0.id == lot.parentLotID }) else { return false }
            return parent.poolID == "pool-c" && lot.originalAmount == Money(cents: 30_000)
        })

        let plan = try ImpactPlanner.prepare(
            command: recoveryCommand(expense: "e-a", option: option, lotID: finalLot.lotID, amount: 30_000, isAlternative: false),
            snapshot: sim.snapshot
        )

        let leg = try #require(plan.recoveryAllocations.first?.legs.first)
        #expect(leg.hops.count == 5)
        #expect(leg.hops.map(\.childPoolID)
            == ["pool-savings", "pool-c", "pool-savings", "pool-b", "pool-savings"])
        #expect(leg.hops.map(\.parentPoolID)
            == ["pool-c", "pool-savings", "pool-b", "pool-savings", "pool-a"])
        let committedMovementIDs = Set(sim.movements.map(\.id))
        for hop in leg.hops {
            #expect(hop.amount == Money(cents: 30_000))
            #expect(committedMovementIDs.contains(hop.transferInMovementID))
            #expect(committedMovementIDs.contains(hop.transferOutMovementID))
        }
        #expect(leg.originPoolID == "pool-a")
        #expect(option.invalidSourceLotIDs.contains(leg.originLotID))

        // Per-pool posting sums exactly match live lots − outstanding deficit, and
        // each intermediate pool records its real +/− pair.
        #expect(try Money.sum(plan.postings.filter { $0.poolID == "pool-savings" }.map(\.delta)) == Money(cents: -30_000))
        #expect(plan.postings.filter { $0.poolID == "pool-c" }.map(\.delta) == [Money(cents: 30_000), Money(cents: -30_000)])
        #expect(plan.postings.filter { $0.poolID == "pool-b" }.map(\.delta) == [Money(cents: 30_000), Money(cents: -30_000)])
        #expect(try Money.sum(plan.postings.filter { $0.poolID == "pool-a" }.map(\.delta)) == Money(cents: 30_000))
    }

    @Test("共享祖先路径上限：两个片段分别追回，同一原 movement 累计不超原额")
    func sharedAncestorPathCapAppliesAcrossSelections() throws {
        var sim = CoreLedgerSim()
        try sim.addBudget(id: "a", poolID: "pool-a", name: "A")
        try sim.addBudget(id: "b", poolID: "pool-b", name: "B")
        try sim.addSavings()
        try sim.issue(poolID: "pool-a", cents: 150_000, date: P1.date(2026, 1, 1))
        try sim.transfer(from: "pool-a", to: "pool-savings", cents: 150_000, date: P1.date(2026, 1, 2))
        try sim.transfer(from: "pool-savings", to: "pool-b", cents: 100_000, date: P1.date(2026, 1, 3))
        // Split the 100 B fragment into two savings children sharing the B→savings
        // and savings→B ancestor transfers.
        try sim.transfer(from: "pool-b", to: "pool-savings", cents: 60_000, date: P1.date(2026, 1, 4))
        try sim.transfer(from: "pool-b", to: "pool-savings", cents: 40_000, date: P1.date(2026, 1, 5))
        try sim.expense(id: "e-a", poolID: "pool-a", budgetID: "a", cents: 100_000, date: P1.date(2026, 1, 6))

        let gap = try #require(try ProvenanceResolver.unresolvedGaps(snapshot: sim.snapshot, originalExpenseID: "e-a").first)
        #expect(gap.unresolved == Money(cents: 100_000))
        let option = try options(sim: sim, expense: "e-a", gap: gap)
        let savingsChildren = option.candidates
            .filter { candidate in
                sim.lots.first { $0.id == candidate.lotID }?.parentLotID.flatMap { parent in
                    sim.lots.first { $0.id == parent }?.poolID
                } == "pool-b"
            }
            .sorted { $0.recoverable > $1.recoverable }
        let big = try #require(savingsChildren.first)
        let small = try #require(savingsChildren.last)
        #expect(big.recoverable == Money(cents: 60_000))
        #expect(small.recoverable == Money(cents: 40_000))

        let command = LedgerCommand.recover(
            RecoveryCommand(
                id: "recover-shared",
                originalExpenseID: "e-a",
                targetPoolID: option.targetPoolID,
                deficitID: option.deficitID,
                invalidSourceLotIDs: option.invalidSourceLotIDs,
                selections: [
                    RecoverySelection(poolID: big.poolID, lotID: big.lotID, amount: Money(cents: 60_000), isAlternative: false),
                    RecoverySelection(poolID: small.poolID, lotID: small.lotID, amount: Money(cents: 40_000), isAlternative: false),
                ],
                occurredAt: P1.instant(on: P1.date(2026, 6, 2)),
                recordedAt: P1.instant(on: P1.date(2026, 6, 2))
            )
        )
        let plan = try ImpactPlanner.prepare(command: command, snapshot: sim.snapshot)

        // Sum each original movement's compensation along the whole path; none may
        // exceed the original it reverses. The shared B→savings transferOut bears
        // the full 100 exactly (not 160).
        let allocations = try #require(plan.recoveryAllocations.first)
        var compensatedByMovement: [String: Money] = [:]
        for leg in allocations.legs {
            for hop in leg.hops {
                let out = compensatedByMovement[hop.transferOutMovementID, default: .zero]
                compensatedByMovement[hop.transferOutMovementID] = try out.adding(hop.amount)
                let incoming = compensatedByMovement[hop.transferInMovementID, default: .zero]
                compensatedByMovement[hop.transferInMovementID] = try incoming.adding(try hop.amount.negated())
            }
        }
        for (movementID, compensated) in compensatedByMovement {
            let original = try #require(sim.movements.first { $0.id == movementID })
            let originalMagnitude = original.amount.isNegative ? try original.amount.negated() : original.amount
            let magnitude = compensated.isNegative ? try compensated.negated() : compensated
            #expect(magnitude <= originalMagnitude)
        }
        let sharedOut = try #require(
            sim.movements.first { movement in
                movement.kind == .transferOut
                    && movement.poolID == "pool-savings"
                    && movement.amount == Money(cents: -100_000)
            }?.id
        )
        #expect(compensatedByMovement[sharedOut] == Money(cents: 100_000))

        #expect(try Money.sum(plan.postings.filter { $0.poolID == "pool-b" }.map(\.delta)) == .zero)
        #expect(try Money.sum(plan.postings.filter { $0.poolID == "pool-a" }.map(\.delta)) == Money(cents: 100_000))
        #expect(try Money.sum(plan.postings.filter { $0.poolID == "pool-savings" }.map(\.delta)) == Money(cents: -100_000))
    }

    @Test("同源路径部分追回可累计，承担者只扣一次，缺口清空后再追被拒")
    func partialRecoveryAlongSamePathCapsAndDoesNotDoubleDebit() throws {
        var sim = CoreLedgerSim()
        try sim.addBudget(id: "a", poolID: "pool-a", name: "A")
        try sim.addBudget(id: "b", poolID: "pool-b", name: "B")
        try sim.addSavings()
        try sim.issue(poolID: "pool-a", cents: 150_000, date: P1.date(2026, 1, 1))
        try sim.transfer(from: "pool-a", to: "pool-savings", cents: 150_000, date: P1.date(2026, 1, 2))
        try sim.transfer(from: "pool-savings", to: "pool-b", cents: 100_000, date: P1.date(2026, 1, 3))
        try sim.transfer(from: "pool-b", to: "pool-savings", cents: 100_000, date: P1.date(2026, 1, 4))
        try sim.expense(id: "e-a", poolID: "pool-a", budgetID: "a", cents: 30_000, date: P1.date(2026, 1, 5))

        let gap = try #require(try ProvenanceResolver.unresolvedGaps(snapshot: sim.snapshot, originalExpenseID: "e-a").first)
        let option = try options(sim: sim, expense: "e-a", gap: gap)
        let finalLot = try #require(option.candidates.first { candidate in
            sim.lots.first { $0.id == candidate.lotID }?.parentLotID.flatMap { parent in
                sim.lots.first { $0.id == parent }?.poolID
            } == "pool-b"
        })
        let originLotID = try #require(option.invalidSourceLotIDs.first)
        var builder = try ProvenanceBuilder(
            snapshot: sim.snapshot,
            idPrefix: "recover-",
            currentOperationID: "recover-op",
            planning: false
        )

        func recover(_ cents: Int64) throws -> ProvenanceBuilder.RecoveryPlanResult {
            try builder.recover(
                sourceLotID: finalLot.lotID,
                amount: Money(cents: cents),
                targetPoolID: option.targetPoolID,
                expenseID: "e-a",
                deficitID: gap.deficitID,
                invalidSourceLotIDs: option.invalidSourceLotIDs,
                isAlternative: false,
                effectiveDate: P1.date(2026, 6, 2)
            )
        }

        let first = try recover(20_000)
        let second = try recover(10_000)
        #expect(first.allocationLeg.hops.count == 3)
        #expect(second.allocationLeg.hops.count == 3)

        // Every original is compensated by exactly the two partial amounts, never
        // by the full selection twice; the cumulative never exceeds the original.
        let reversedIDs = Set(
            (first.allocationLeg.hops + second.allocationLeg.hops).map(\.transferInMovementID)
        )
        #expect(reversedIDs.count == 3)
        for movementID in reversedIDs {
            let original = try #require(builder.movements.first { $0.id == movementID })
            let originalMagnitude = original.amount.isNegative ? try original.amount.negated() : original.amount
            let compensated = try Money.sum(
                builder.movements.filter { $0.reversesMovementID == movementID }.map(\.amount)
            )
            let magnitude = compensated.isNegative ? try compensated.negated() : compensated
            #expect(magnitude <= originalMagnitude)
        }
        let finalTransferIn = try #require(first.allocationLeg.hops.first?.transferInMovementID)
        let totalCompensated = try Money.sum(
            builder.movements.filter { $0.reversesMovementID == finalTransferIn }.map(\.amount)
        )
        #expect(totalCompensated == Money(cents: -30_000))

        // The final holder is debited exactly the total 300 once (100 − 30 = 70),
        // and the bound target source is restored then forwarded (net 0).
        #expect(try builder.lotRemaining(lotID: finalLot.lotID) == Money(cents: 70_000))
        #expect(try builder.lotRemaining(lotID: originLotID) == .zero)
        #expect(builder.deficits.first(where: { $0.id == gap.deficitID })?.outstanding == .zero)

        // Nothing left in the gap; a further recovery is refused and mutates nothing.
        let movementCount = builder.movements.count
        #expect(throws: LedgerInvariantViolation.self) {
            _ = try recover(10_000)
        }
        #expect(builder.movements.count == movementCount)
    }
}
