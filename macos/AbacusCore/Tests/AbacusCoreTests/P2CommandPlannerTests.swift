import Foundation
import Testing

@testable import AbacusCore

/// P2 rule-layer coverage for the new budget/category commands. The integration
/// suites prove they persist correctly; these prove the pure planner semantics.
@Suite("P2 预算/分类命令规则层")
struct P2CommandPlannerTests {
    private func date(_ year: Int, _ month: Int, _ day: Int) -> LocalDate {
        P1.date(year, month, day)
    }

    private func budgetSnapshot() throws -> LedgerSnapshot {
        let budget = try P1.budget(
            id: "b1",
            name: "预算",
            poolID: "pool-budget-b1",
            start: date(2026, 9, 1),
            end: date(2026, 9, 30)
        )
        let pools = [
            try P1.budgetPool(id: "pool-budget-b1", budgetID: "b1"),
            try P1.savingsPool(),
            try P1.unallocatedPool(),
        ]
        let postings = [
            try P1.posting(
                id: "seed",
                poolID: "pool-budget-b1",
                delta: Money(cents: 100_000),
                date: date(2026, 9, 1)
            ),
        ]
        return try P1.provenanced(
            LedgerSnapshot(
                revision: LedgerRevision(3),
                pools: pools,
                budgets: [budget],
                categories: [try CategoryDefinition(id: "c1", name: "餐饮")],
                postings: postings
            )
        )
    }

    @Test("创建预算：虚拟发行产生一条 +posting，状态按发生日解析，不计统计")
    func createBudgetIssuesVirtualFunds() throws {
        let snapshot = LedgerSnapshot(
            revision: LedgerRevision(3),
            pools: [try P1.savingsPool(), try P1.unallocatedPool()]
        )
        let day = date(2026, 9, 15)
        let command = CreateBudgetCommand(
            id: "b1",
            name: "日常预算",
            amount: Money(cents: 100_000),
            startDate: date(2026, 9, 1),
            endDate: date(2026, 9, 30),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day)
        )
        let plan = try ImpactPlanner.prepare(command: .createBudget(command), snapshot: snapshot)

        #expect(plan.budgetCreations.count == 1)
        let creation = try #require(plan.budgetCreations.first)
        #expect(creation.budget.status == .active)
        #expect(creation.pool.id == "pool-budget-b1")
        #expect(creation.pool.budgetID == "b1")
        #expect(plan.postings == [
            PlannedPosting(poolID: "pool-budget-b1", delta: Money(cents: 100_000), effectiveDate: date(2026, 9, 1)),
        ])
        #expect(plan.affectedStatisticsRange == nil, "预算发行不是统计收入")
        #expect(!plan.requiresUserConfirmation)
    }

    @Test("创建预算：重复 id 与非正金额被拒绝")
    func createBudgetRejectsBadInput() throws {
        let snapshot = try budgetSnapshot()
        let day = date(2026, 9, 15)
        let duplicate = CreateBudgetCommand(
            id: "b1",
            name: "重复",
            amount: Money(cents: 100),
            startDate: date(2026, 9, 1),
            endDate: date(2026, 9, 30),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day)
        )
        #expect(throws: LedgerInputViolation.duplicateBudget(budgetID: "b1")) {
            try ImpactPlanner.prepare(command: .createBudget(duplicate), snapshot: snapshot)
        }
        let zero = CreateBudgetCommand(
            id: "b2",
            name: "零",
            amount: .zero,
            startDate: date(2026, 9, 1),
            endDate: date(2026, 9, 30),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day)
        )
        #expect(throws: LedgerInvariantViolation.budgetIssuanceNotPositive(.zero)) {
            try ImpactPlanner.prepare(command: .createBudget(zero), snapshot: snapshot)
        }
    }

    @Test("调整预算：金额差、改名、延期都进入计划，负调整触发超支确认")
    func adjustBudgetPlansDeltaAndMetadata() throws {
        let snapshot = try budgetSnapshot()
        let day = date(2026, 9, 20)
        let increase = AdjustBudgetCommand(
            id: "a1",
            budgetID: "b1",
            newName: "新预算",
            newEndDate: date(2026, 10, 31),
            amountDelta: Money(cents: 5_000),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day)
        )
        let plan = try ImpactPlanner.prepare(command: .adjustBudget(increase), snapshot: snapshot)
        let adjustment = try #require(plan.budgetAdjustments.first)
        #expect(adjustment.previousName == "预算")
        #expect(adjustment.newName == "新预算")
        #expect(adjustment.newEndDate == date(2026, 10, 31))
        #expect(plan.postings == [
            PlannedPosting(poolID: "pool-budget-b1", delta: Money(cents: 5_000), effectiveDate: day),
        ])
        #expect(plan.affectedStatisticsRange == nil)

        let decrease = AdjustBudgetCommand(
            id: "a2",
            budgetID: "b1",
            amountDelta: Money(cents: -105_000),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day)
        )
        let decreasePlan = try ImpactPlanner.prepare(command: .adjustBudget(decrease), snapshot: snapshot)
        #expect(decreasePlan.requiresUserConfirmation)
        #expect(decreasePlan.overdraftWarnings.first?.overdraft == Money(cents: 5_000))
    }

    @Test("分类：创建/改名/软删的纯计划；未知与重复报错，快照名独立于定义")
    func categoryCommands() throws {
        let snapshot = try budgetSnapshot()
        let day = date(2026, 9, 20)
        let rename = RenameCategoryCommand(
            id: "r1",
            categoryID: "c1",
            newName: "美食",
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day)
        )
        let renamePlan = try ImpactPlanner.prepare(command: .renameCategory(rename), snapshot: snapshot)
        #expect(renamePlan.categoryUpdates == [try CategoryDefinition(id: "c1", name: "美食")])
        #expect(renamePlan.transactions.isEmpty)

        let delete = DeleteCategoryCommand(
            id: "d1",
            categoryID: "c1",
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day)
        )
        let deletePlan = try ImpactPlanner.prepare(command: .deleteCategory(delete), snapshot: snapshot)
        #expect(deletePlan.categoryUpdates.first?.deletedAt == P1.instant(on: day))

        let unknown = RenameCategoryCommand(
            id: "r2",
            categoryID: "missing",
            newName: "x",
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day)
        )
        #expect(throws: LedgerInputViolation.unknownCategory(categoryID: "missing")) {
            try ImpactPlanner.prepare(command: .renameCategory(unknown), snapshot: snapshot)
        }

        let duplicate = CreateCategoryCommand(
            id: "c1",
            name: "重复",
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day)
        )
        #expect(throws: LedgerInputViolation.duplicateCategory(categoryID: "c1")) {
            try ImpactPlanner.prepare(command: .createCategory(duplicate), snapshot: snapshot)
        }

        // A transaction snapshot is a frozen value, not a live view of the definition.
        let defined = try CategoryDefinition(id: "c1", name: "餐饮")
        let renamed = try CategoryDefinition(id: "c1", name: "美食")
        #expect(defined.snapshot().name == "餐饮")
        #expect(renamed.snapshot().name == "美食")
    }

    @Test("新命令指纹稳定且互不碰撞")
    func newCommandFingerprints() {
        let day = date(2026, 9, 20)
        let a = CreateBudgetCommand(
            id: "b1", name: "预算", amount: Money(cents: 100),
            startDate: date(2026, 9, 1), endDate: date(2026, 9, 30),
            occurredAt: P1.instant(on: day), recordedAt: P1.instant(on: day)
        )
        let b = CreateBudgetCommand(
            id: "b1", name: "预算", amount: Money(cents: 100),
            startDate: date(2026, 9, 1), endDate: date(2026, 9, 30),
            occurredAt: P1.instant(on: day), recordedAt: P1.instant(on: day)
        )
        let c = CreateBudgetCommand(
            id: "b1", name: "预算", amount: Money(cents: 101),
            startDate: date(2026, 9, 1), endDate: date(2026, 9, 30),
            occurredAt: P1.instant(on: day), recordedAt: P1.instant(on: day)
        )
        #expect(ImpactPlanner.commandFingerprint(.createBudget(a)) == ImpactPlanner.commandFingerprint(.createBudget(b)))
        #expect(ImpactPlanner.commandFingerprint(.createBudget(a)) != ImpactPlanner.commandFingerprint(.createBudget(c)))
        #expect(LedgerCommandKind.createBudget.isWritable)
        #expect(LedgerCommandKind.transfer.isWritable)
        #expect(LedgerCommandKind.recover.isWritable)
    }

    @Test("调整预算：缩短 endDate 越过已关联支出时拒绝，未越界时允许")
    func adjustBudgetRejectsShrinkingPastLinkedExpense() throws {
        let base = try budgetSnapshot()
        let expenseDay = date(2026, 9, 20)
        let expense = try P1.expense(id: "e1", Money(cents: 1_000), on: expenseDay)
        let link = try ExpenseBudgetLink(
            expenseID: "e1",
            budgetID: "b1",
            deductedAmount: Money(cents: 1_000)
        )
        let snapshot = LedgerSnapshot(
            revision: base.revision,
            pools: base.pools,
            budgets: base.budgets,
            categories: base.categories,
            transactions: [expense],
            expenseBudgetLinks: [link],
            postings: base.postings,
            lots: base.lots,
            movements: base.movements
        )
        let blocked = AdjustBudgetCommand(
            id: "a-blocked",
            budgetID: "b1",
            newEndDate: date(2026, 9, 10),
            occurredAt: P1.instant(on: expenseDay),
            recordedAt: P1.instant(on: expenseDay)
        )
        #expect(
            throws: LedgerInvariantViolation.budgetShorteningConflictsWithLinkedExpenses(
                budgetID: "b1",
                newEndDate: date(2026, 9, 10),
                linkedExpenseIDs: ["e1"]
            )
        ) {
            try ImpactPlanner.prepare(command: .adjustBudget(blocked), snapshot: snapshot)
        }
        #expect(LedgerError.invariant(.budgetShorteningConflictsWithLinkedExpenses(
                budgetID: "b1",
                newEndDate: date(2026, 9, 10),
                linkedExpenseIDs: ["e1"]
            )).errorCode == .budgetShorteningUnresolved
        )

        // A shrink that still contains every linked expense is allowed.
        let allowed = AdjustBudgetCommand(
            id: "a-allowed",
            budgetID: "b1",
            newEndDate: date(2026, 9, 25),
            occurredAt: P1.instant(on: expenseDay),
            recordedAt: P1.instant(on: expenseDay)
        )
        let plan = try ImpactPlanner.prepare(command: .adjustBudget(allowed), snapshot: snapshot)
        #expect(plan.budgetAdjustments.first?.newEndDate == date(2026, 9, 25))
    }

    @Test("记账分类：以当前 categories 事实固化名称，未知/已删除拒绝，退款沿原支出")
    func categorySnapshotFollowsCurrentDefinition() throws {
        let base = try budgetSnapshot()
        let day = date(2026, 9, 20)
        // The caller's stale name must not win over the current definition.
        let stale = ExpenseCommand(
            id: "e1",
            amount: Money(cents: 1_000),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            category: CategorySnapshot(categoryID: "c1", name: "旧名")
        )
        let plan = try ImpactPlanner.prepare(command: .recordExpense(stale), snapshot: base)
        #expect(plan.transactions.first?.category == CategorySnapshot(categoryID: "c1", name: "餐饮"))

        let unknown = ExpenseCommand(
            id: "e2",
            amount: Money(cents: 1_000),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            category: CategorySnapshot(categoryID: "missing", name: "不存在")
        )
        #expect(throws: LedgerInputViolation.unknownCategory(categoryID: "missing")) {
            try ImpactPlanner.prepare(command: .recordExpense(unknown), snapshot: base)
        }

        let deleted = LedgerSnapshot(
            revision: base.revision,
            pools: base.pools,
            budgets: base.budgets,
            categories: [
                try CategoryDefinition(id: "c1", name: "餐饮", deletedAt: P1.instant(on: day)),
            ],
            postings: base.postings,
            lots: base.lots,
            movements: base.movements
        )
        #expect(throws: LedgerInputViolation.deletedCategory(categoryID: "c1")) {
            try ImpactPlanner.prepare(command: .recordExpense(stale), snapshot: deleted)
        }

        // A refund freezes the original expense's category, ignoring the command's.
        let original = try P1.expense(
            id: "e-original",
            Money(cents: 5_000),
            on: day,
            category: CategorySnapshot(categoryID: "c1", name: "餐饮")
        )
        let originalLink = try ExpenseBudgetLink(
            expenseID: "e-original",
            budgetID: "b1",
            deductedAmount: Money(cents: 5_000)
        )
        let refundSnapshot = try P1.addingCommittedExpense(
            to: LedgerSnapshot(
                revision: base.revision,
                pools: base.pools,
                budgets: base.budgets,
                categories: base.categories,
                transactions: [original],
                expenseBudgetLinks: [originalLink],
                postings: base.postings,
                lots: base.lots,
                movements: base.movements
            ),
            poolID: "pool-budget-b1",
            expenseID: "e-original",
            amount: Money(cents: 5_000),
            on: day
        )
        let refund = RefundCommand(
            id: "r1",
            amount: Money(cents: 1_000),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            originalExpenseID: original.id,
            category: CategorySnapshot(categoryID: "other", name: "其它")
        )
        let refundPlan = try ImpactPlanner.prepare(command: .recordRefund(refund), snapshot: refundSnapshot)
        #expect(refundPlan.transactions.first?.category == original.category)
    }
}
