import Foundation
import Testing

@testable import AbacusCore

/// The P1 rule-layer counterparts of requirements §15 scenarios A–C, F and G.
/// Every assertion is pure Core: no database, UI or Keychain is involved.
@Suite("P1 场景 A-C / F / G 规则层")
struct P1ScenarioTests {
    // MARK: - Scenario A

    @Test("场景 A：38 元支出关联两个预算，两个预算各全额扣 38 元")
    func scenarioAQuickExpense() throws {
        let pools = [
            try P1.budgetPool(id: "pool-long", budgetID: "b-long"),
            try P1.budgetPool(id: "pool-food", budgetID: "b-food"),
        ]
        let budgets = [
            try P1.budget(
                id: "b-long",
                name: "日常预算",
                poolID: "pool-long",
                start: P1.date(2026, 8, 27),
                end: P1.date(2027, 1, 8)
            ),
            try P1.budget(
                id: "b-food",
                name: "餐饮预算",
                poolID: "pool-food",
                start: P1.date(2026, 9, 1),
                end: P1.date(2026, 9, 30)
            ),
        ]
        let postings = [
            try P1.posting(id: "seed-long", poolID: "pool-long", delta: Money(cents: 800_000), date: P1.date(2026, 8, 27)),
            try P1.posting(id: "seed-food", poolID: "pool-food", delta: Money(cents: 300_000), date: P1.date(2026, 9, 1)),
        ]
        let snapshot = try P1.provenanced(
            LedgerSnapshot(
                revision: LedgerRevision(12),
                pools: pools,
                budgets: budgets,
                categories: [try CategoryDefinition(id: "cat-food", name: "餐饮")],
                postings: postings
            )
        )
        let today = P1.date(2026, 9, 22)
        let command = ExpenseCommand(
            id: "e1",
            amount: Money(cents: 3_800),
            occurredAt: P1.instant(on: today),
            recordedAt: P1.instant(on: today),
            category: CategorySnapshot(categoryID: "cat-food", name: "餐饮"),
            budgetIDs: ["b-long", "b-food"]
        )
        let plan = try ImpactPlanner.prepare(command: .recordExpense(command), snapshot: snapshot)

        #expect(plan.expectedRevision == LedgerRevision(12))
        #expect(plan.expenseBudgetLinks.count == 2)
        #expect(plan.expenseBudgetLinks.allSatisfy { $0.deductedAmount == Money(cents: 3_800) })
        #expect(plan.postings.count == 2)
        #expect(plan.postings.allSatisfy { $0.delta == Money(cents: -3_800) })
        #expect(plan.overdraftWarnings.isEmpty)
        #expect(!plan.requiresUserConfirmation)
        #expect(plan.affectedBudgetIDs == ["b-long", "b-food"])
        #expect(plan.affectedStatisticsRange == (try P1.dayRange(today)))

        // Today's expense increases by 38 元 (from the planned statistical fact).
        let stats = try LedgerCalculator.statistics(
            in: try P1.dayRange(today),
            transactions: plan.transactions
        )
        #expect(stats.expense == Money(cents: 3_800))
        #expect(stats.net == Money(cents: -3_800))

        // Both budgets each lose the full 38 元.
        let longAfter = try LedgerCalculator.remainingAfterDeduction(
            currentBalance: Money(cents: 800_000),
            expenseAmount: Money(cents: 3_800)
        )
        let foodAfter = try LedgerCalculator.remainingAfterDeduction(
            currentBalance: Money(cents: 300_000),
            expenseAmount: Money(cents: 3_800)
        )
        #expect(longAfter == Money(cents: 796_200))
        #expect(foodAfter == Money(cents: 296_200))
        // The personal expense itself is only counted once.
        #expect(plan.transactions.first?.amount == Money(cents: 3_800))
    }

    // MARK: - Scenario B

    @Test("场景 B：任意周期与重叠预算各自独立计算剩余")
    func scenarioBOverlappingBudgets() throws {
        let long = try P1.budget(
            id: "b-long",
            name: "长期日常预算",
            poolID: "pool-long",
            start: P1.date(2026, 8, 27),
            end: P1.date(2027, 1, 8)
        )
        let food = try P1.budget(
            id: "b-food",
            name: "餐饮预算",
            poolID: "pool-food",
            start: P1.date(2026, 9, 1),
            end: P1.date(2026, 9, 30)
        )
        #expect(long.overlaps(food))

        let pools = [
            try P1.budgetPool(id: "pool-long", budgetID: "b-long"),
            try P1.budgetPool(id: "pool-food", budgetID: "b-food"),
        ]
        let postings = [
            try P1.posting(id: "seed-long", poolID: "pool-long", delta: Money(cents: 800_000), date: P1.date(2026, 8, 27)),
            try P1.posting(id: "seed-food", poolID: "pool-food", delta: Money(cents: 300_000), date: P1.date(2026, 9, 1)),
        ]
        let snapshot = try P1.provenanced(
            LedgerSnapshot(
                revision: LedgerRevision(4),
                pools: pools,
                budgets: [long, food],
                postings: postings
            )
        )
        let day = P1.date(2026, 9, 15)
        let command = ExpenseCommand(
            id: "e2",
            amount: Money(cents: 10_000),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            budgetIDs: ["b-long", "b-food"]
        )
        let plan = try ImpactPlanner.prepare(command: .recordExpense(command), snapshot: snapshot)
        #expect(plan.postings.allSatisfy { $0.delta == Money(cents: -10_000) })

        let longRemaining = try LedgerCalculator.poolBalance(
            poolID: "pool-long",
            postings: postings + plan.postings.map {
                try P1.posting(id: "planned-\($0.poolID)", poolID: $0.poolID, delta: $0.delta, date: $0.effectiveDate)
            }
        )
        let foodRemaining = try LedgerCalculator.poolBalance(
            poolID: "pool-food",
            postings: postings + plan.postings.map {
                try P1.posting(id: "planned-\($0.poolID)", poolID: $0.poolID, delta: $0.delta, date: $0.effectiveDate)
            }
        )
        #expect(longRemaining == Money(cents: 790_000))
        #expect(foodRemaining == Money(cents: 290_000))
        #expect(longRemaining != foodRemaining)
    }

    // MARK: - Scenario C

    @Test("场景 C：仅剩 20 元时记录 50 元支出，提示超支 30 元但仍可保存")
    func scenarioCOverBudget() throws {
        let budget = try P1.budget(
            id: "b-small",
            name: "小额预算",
            poolID: "pool-small",
            start: P1.date(2026, 9, 1),
            end: P1.date(2026, 9, 30)
        )
        let pools = [try P1.budgetPool(id: "pool-small", budgetID: "b-small")]
        let postings = [
            try P1.posting(id: "seed", poolID: "pool-small", delta: Money(cents: 2_000), date: P1.date(2026, 9, 1)),
        ]
        let snapshot = try P1.provenanced(
            LedgerSnapshot(
                revision: LedgerRevision(1),
                pools: pools,
                budgets: [budget],
                postings: postings
            )
        )
        let day = P1.date(2026, 9, 20)
        let command = ExpenseCommand(
            id: "e3",
            amount: Money(cents: 5_000),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            budgetIDs: ["b-small"]
        )
        let plan = try ImpactPlanner.prepare(command: .recordExpense(command), snapshot: snapshot)

        #expect(plan.requiresUserConfirmation)
        #expect(plan.overdraftWarnings.count == 1)
        let warning = try #require(plan.overdraftWarnings.first)
        #expect(warning.budgetID == "b-small")
        #expect(warning.remainingBefore == Money(cents: 2_000))
        #expect(warning.remainingAfter == Money(cents: -3_000))
        #expect(warning.overdraft == Money(cents: 3_000))
        // Confirmation only warns: the plan is still produced (save allowed).
        #expect(plan.postings.first?.delta == Money(cents: -5_000))
    }

    // MARK: - Scenario F

    @Test("场景 F：10000 元拆分为 3000/2000/5000，转移不重复计收入")
    func scenarioFSplitIncome() throws {
        let pools = [
            try P1.budgetPool(id: "pool-daily", budgetID: "b-daily"),
            try P1.savingsPool(),
            try P1.unallocatedPool(),
        ]
        let snapshot = LedgerSnapshot(revision: LedgerRevision(20), pools: pools)
        let day = P1.date(2026, 9, 1)
        let command = IncomeCommand(
            id: "i1",
            amount: Money(cents: 1_000_000),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            allocations: [
                IncomeAllocationTarget(poolID: "pool-daily", amount: Money(cents: 300_000)),
                IncomeAllocationTarget(poolID: "pool-savings", amount: Money(cents: 200_000)),
                IncomeAllocationTarget(poolID: "pool-unallocated", amount: Money(cents: 500_000)),
            ]
        )
        let plan = try ImpactPlanner.prepare(command: .recordIncome(command), snapshot: snapshot)
        #expect(plan.postings.map(\.delta) == [
            Money(cents: 300_000),
            Money(cents: 200_000),
            Money(cents: 500_000),
        ])
        #expect(try Money.sum(plan.postings.map(\.delta)) == Money(cents: 1_000_000))
        #expect(plan.transactions.count == 1)
        #expect(plan.transactions.first?.type == .income)

        let range = try P1.range(P1.date(2026, 9, 1), P1.date(2026, 9, 30))
        #expect(try LedgerCalculator.statistics(in: range, transactions: plan.transactions).income == Money(cents: 1_000_000))

        // Step 6: a later transfer is not income again.
        let postings = plan.postings.map {
            try! P1.posting(id: "p-\($0.poolID)", poolID: $0.poolID, delta: $0.delta, date: $0.effectiveDate)
        }
        let afterIncome = try P1.provenanced(
            LedgerSnapshot(revision: LedgerRevision(21), pools: pools, postings: postings)
        )
        let transfer = TransferCommand(
            id: "t1",
            amount: Money(cents: 100_000),
            occurredAt: P1.instant(on: P1.date(2026, 9, 20)),
            recordedAt: P1.instant(on: P1.date(2026, 9, 20)),
            sourcePoolID: "pool-savings",
            destinationPoolID: "pool-unallocated"
        )
        let transferPlan = try ImpactPlanner.prepare(command: .transfer(transfer), snapshot: afterIncome)
        #expect(transferPlan.transactions.isEmpty)
        #expect(transferPlan.affectedStatisticsRange == nil)
        #expect(transferPlan.postings.map(\.delta) == [Money(cents: -100_000), Money(cents: 100_000)])
        let combined = plan.transactions + transferPlan.transactions
        #expect(try LedgerCalculator.statistics(in: range, transactions: combined).income == Money(cents: 1_000_000))
    }

    // MARK: - Scenario G

    @Test("场景 G：8 月支出 300，9 月退款 100，8 月修正为 200 且预算恢复 100")
    func scenarioGCrossMonthRefund() throws {
        let budget = try P1.budget(
            id: "b-cloth",
            name: "服装预算",
            poolID: "pool-cloth",
            start: P1.date(2026, 8, 1),
            end: P1.date(2026, 8, 31)
        )
        let original = try P1.expense(
            id: "e-aug",
            Money(cents: 30_000),
            on: P1.date(2026, 8, 20),
            category: CategorySnapshot(categoryID: "cat-cloth", name: "服装")
        )
        let link = try ExpenseBudgetLink(
            expenseID: "e-aug",
            budgetID: "b-cloth",
            deductedAmount: Money(cents: 30_000)
        )
        let pools = [try P1.budgetPool(id: "pool-cloth", budgetID: "b-cloth")]
        let postings = [
            try P1.posting(id: "seed", poolID: "pool-cloth", delta: Money(cents: 30_000), date: P1.date(2026, 8, 1)),
            try P1.posting(id: "spend", poolID: "pool-cloth", delta: Money(cents: -30_000), date: P1.date(2026, 8, 20)),
        ]
        let provenance = try P1.issuedAndConsumedProvenance(
            poolID: "pool-cloth",
            expenseID: "e-aug",
            amount: Money(cents: 30_000),
            issuedOn: P1.date(2026, 8, 1),
            consumedOn: P1.date(2026, 8, 20)
        )
        let snapshot = LedgerSnapshot(
            revision: LedgerRevision(30),
            pools: pools,
            budgets: [budget],
            transactions: [original],
            expenseBudgetLinks: [link],
            postings: postings,
            lots: provenance.lots,
            movements: provenance.movements
        )
        let refundCommand = RefundCommand(
            id: "r-sep",
            amount: Money(cents: 10_000),
            occurredAt: P1.instant(on: P1.date(2026, 9, 10)),
            recordedAt: P1.instant(on: P1.date(2026, 9, 10)),
            originalExpenseID: original.id
        )
        let plan = try ImpactPlanner.prepare(command: .recordRefund(refundCommand), snapshot: snapshot)
        #expect(plan.transactions.count == 1)
        #expect(plan.transactions.first?.type == .refund)
        #expect(plan.transactions.first?.originalExpenseID == "e-aug")
        // Statistics change on the original expense date **and** on the refund
        // arrival date, so the affected range spans both (Aug 20 … Sep 10).
        #expect(plan.affectedStatisticsRange == (try P1.range(P1.date(2026, 8, 20), P1.date(2026, 9, 10))))
        #expect(plan.affectedBudgetIDs == ["b-cloth"])
        #expect(plan.postings == [
            PlannedPosting(poolID: "pool-cloth", delta: Money(cents: 10_000), effectiveDate: P1.date(2026, 8, 20)),
        ])
        // The budget restores exactly 100 元 because the original expense linked it.
        let restored = try LedgerCalculator.restoredForBudget(
            budgetID: "b-cloth",
            expenseID: "e-aug",
            links: [link],
            transactions: [original, try #require(plan.transactions.first)]
        )
        #expect(restored == Money(cents: 10_000))

        // Statistics: August revised to 200 元; September keeps only the arrival.
        let liveFacts = [original] + plan.transactions
        let august = try LedgerCalculator.statistics(
            in: try P1.range(P1.date(2026, 8, 1), P1.date(2026, 8, 31)),
            transactions: liveFacts
        )
        #expect(august.expense == Money(cents: 20_000))
        let september = try LedgerCalculator.statistics(
            in: try P1.range(P1.date(2026, 9, 1), P1.date(2026, 9, 30)),
            transactions: liveFacts
        )
        #expect(september.expense == .zero)
        #expect(september.income == .zero)
        #expect(september.refundReceived == Money(cents: 10_000))

        // A second refund that would take the cumulative above 300 元 is rejected.
        let second = RefundCommand(
            id: "r2",
            amount: Money(cents: 250_000),
            occurredAt: P1.instant(on: P1.date(2026, 9, 11)),
            recordedAt: P1.instant(on: P1.date(2026, 9, 11)),
            originalExpenseID: original.id
        )
        let snapshotWithRefund = LedgerSnapshot(
            revision: LedgerRevision(31),
            pools: pools,
            budgets: [budget],
            transactions: [original] + plan.transactions,
            expenseBudgetLinks: [link],
            postings: postings
        )
        #expect(throws: LedgerInvariantViolation.refundExceedsOriginal(
            refunded: Money(cents: 260_000),
            original: Money(cents: 30_000)
        )) {
            try ImpactPlanner.prepare(command: .recordRefund(second), snapshot: snapshotWithRefund)
        }
    }
}
