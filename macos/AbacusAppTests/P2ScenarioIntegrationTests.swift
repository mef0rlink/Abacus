import Foundation
import Testing

#if canImport(Abacus)
import Abacus
#else
import AbacusInfrastructure
#endif
import AbacusCore

/// The P2 integration-layer counterparts of requirements §15 scenarios A–C, F and
/// G, plus category management, snapshots and budget lifecycle basics.
@Suite("P2 场景 A-C / F / G 与基础用例（真实 SQLCipher）")
struct P2ScenarioIntegrationTests {
    // MARK: - Scenario A (and B: overlapping budgets)

    @Test("场景 A/B：重叠预算各自独立，38 元支出对每个关联预算全额扣减")
    func scenarioAAndOverlappingBudgets() async throws {
        let harness = try P2Harness.make(name: "scenario-a")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createCategory(id: "cat-food", name: "餐饮", on: P2.date(2026, 9, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(
                    id: "b-long", name: "长期日常预算", cents: 800_000,
                    start: P2.date(2026, 8, 27), end: P2.date(2027, 1, 8), on: P2.date(2026, 8, 27)
                )
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(
                    id: "b-food", name: "餐饮预算", cents: 300_000,
                    start: P2.date(2026, 9, 1), end: P2.date(2026, 9, 30), on: P2.date(2026, 9, 1)
                )
            )
        )
        let created = try await harness.coordinator.budgets()
        #expect(created.first { $0.id == "b-long" }!.overlaps(created.first { $0.id == "b-food" }!))

        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(
                    id: "e1", cents: 3_800, on: P2.date(2026, 9, 15),
                    budgetIDs: ["b-long", "b-food"], category: CategorySnapshot(categoryID: "cat-food", name: "餐饮")
                )
            )
        )

        let counts = try await harness.store.businessTableCounts()
        #expect(counts["transactions"] == 1)
        #expect(counts["expense_budget_links"] == 2, "一笔支出关联两个预算必须写两条 link")
        #expect(counts["postings"] == 4, "2 条预算发行 + 2 条全额扣减")

        let balances = try await harness.coordinator.budgetBalances()
        #expect(balances.first { $0.budgetID == "b-long" }?.remaining == Money(cents: 796_200))
        #expect(balances.first { $0.budgetID == "b-food" }?.remaining == Money(cents: 296_200))

        let statistics = try await harness.coordinator.statistics(in: try P2.dayRange(P2.date(2026, 9, 15)))
        #expect(statistics.grossExpense == Money(cents: 3_800))
        #expect(statistics.expense == Money(cents: 3_800))

        // Scenario B: a date outside b-food is rejected before any write.
        let outside = await p2Catch {
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e-outside", cents: 1_000, on: P2.date(2026, 10, 5), budgetIDs: ["b-food"])
            )
        }
        #expect(outside is LedgerInvariantViolation)

        // Only b-long contains 2026-10-05, so that expense legitimately links one budget.
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e-late", cents: 5_000, on: P2.date(2026, 10, 5), budgetIDs: ["b-long"])
            )
        )
        let balancesAfter = try await harness.coordinator.budgetBalances()
        #expect(balancesAfter.first { $0.budgetID == "b-long" }?.remaining == Money(cents: 791_200))
        #expect(balancesAfter.first { $0.budgetID == "b-food" }?.remaining == Money(cents: 296_200))
    }

    // MARK: - Scenario C

    @Test("场景 C：仅剩 20 元时记录 50 元支出，确认后超支 30 元仍保存")
    func scenarioCOverBudget() async throws {
        let harness = try P2Harness.make(name: "scenario-c")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(
                    id: "b-small", name: "小额预算", cents: 2_000,
                    start: P2.date(2026, 9, 1), end: P2.date(2026, 9, 30), on: P2.date(2026, 9, 1)
                )
            )
        )
        let plan = try await harness.coordinator.prepare(
            command: P2.expense(id: "e-c", cents: 5_000, on: P2.date(2026, 9, 20), budgetIDs: ["b-small"])
        )
        #expect(plan.plan.requiresUserConfirmation)
        #expect(plan.plan.overdraftWarnings.count == 1)
        let warning = try #require(plan.plan.overdraftWarnings.first)
        #expect(warning.remainingBefore == Money(cents: 2_000))
        #expect(warning.remainingAfter == Money(cents: -3_000))
        #expect(warning.overdraft == Money(cents: 3_000))

        _ = try await harness.coordinator.commit(plan, confirmation: .confirmed)
        let balance = try #require(
            try await harness.coordinator.budgetBalances().first { $0.budgetID == "b-small" }
        )
        #expect(balance.remaining == Money(cents: -3_000))
    }

    // MARK: - Scenario F

    @Test("场景 F：10000 元拆分到 3 个池，收入只计一次；P4 转移等额且不计收入")
    func scenarioFSplitIncome() async throws {
        let harness = try P2Harness.make(name: "scenario-f")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(
                    id: "b-daily", name: "日常预算", cents: 100_000,
                    start: P2.date(2026, 9, 1), end: P2.date(2026, 9, 30), on: P2.date(2026, 9, 1)
                )
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.income(
                    id: "i1", cents: 1_000_000, on: P2.date(2026, 9, 5),
                    allocations: [
                        (poolID: "pool-budget-b-daily", cents: 300_000),
                        (poolID: "pool-savings", cents: 200_000),
                        (poolID: "pool-unallocated", cents: 500_000),
                    ]
                )
            )
        )

        let counts = try await harness.store.businessTableCounts()
        #expect(counts["transactions"] == 1)
        #expect(counts["income_allocations"] == 3)

        let balances = try await harness.coordinator.poolBalances()
        #expect(balances.first { $0.poolID == "pool-budget-b-daily" }?.balance == Money(cents: 400_000))
        #expect(balances.first { $0.poolID == "pool-savings" }?.balance == Money(cents: 200_000))
        #expect(balances.first { $0.poolID == "pool-unallocated" }?.balance == Money(cents: 500_000))

        let september = try await harness.coordinator.statistics(in: try P2.range(P2.date(2026, 9, 1), P2.date(2026, 9, 30)))
        #expect(september.income == Money(cents: 1_000_000))

        // Transfer is a real P4 write path: the same operation carries an
        // equal-and-opposite pair, so it is never counted as income.
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "t1", cents: 100_000, on: P2.date(2026, 9, 20), from: "pool-savings", to: "pool-unallocated")
            )
        )

        let balancesAfter = try await harness.coordinator.poolBalances()
        #expect(balancesAfter.first { $0.poolID == "pool-savings" }?.balance == Money(cents: 100_000))
        #expect(balancesAfter.first { $0.poolID == "pool-unallocated" }?.balance == Money(cents: 600_000))
        #expect(try await harness.coordinator.statistics(in: try P2.range(P2.date(2026, 9, 1), P2.date(2026, 9, 30))).income == Money(cents: 1_000_000))
    }

    // MARK: - Scenario G

    @Test("场景 G：8 月支出 300、9 月退款 100，预算恢复 100 且 8 月修正为 200")
    func scenarioGCrossMonthRefund() async throws {
        let harness = try P2Harness.make(name: "scenario-g")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createCategory(id: "cat-cloth", name: "服装", on: P2.date(2026, 8, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(
                    id: "b-cloth", name: "服装预算", cents: 30_000,
                    start: P2.date(2026, 8, 1), end: P2.date(2026, 8, 31), on: P2.date(2026, 8, 1)
                )
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(
                    id: "e-aug", cents: 30_000, on: P2.date(2026, 8, 20),
                    budgetIDs: ["b-cloth"], category: CategorySnapshot(categoryID: "cat-cloth", name: "服装")
                )
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.refund(id: "r-sep", cents: 10_000, on: P2.date(2026, 9, 10), originalExpenseID: "e-aug")
            )
        )

        let balance = try #require(
            try await harness.coordinator.budgetBalances().first { $0.budgetID == "b-cloth" }
        )
        #expect(balance.remaining == Money(cents: 10_000))

        let august = try await harness.coordinator.statistics(in: try P2.range(P2.date(2026, 8, 1), P2.date(2026, 8, 31)))
        #expect(august.grossExpense == Money(cents: 30_000))
        #expect(august.expense == Money(cents: 20_000))

        let september = try await harness.coordinator.statistics(in: try P2.range(P2.date(2026, 9, 1), P2.date(2026, 9, 30)))
        #expect(september.expense == .zero)
        #expect(september.income == .zero)
        #expect(september.refundReceived == Money(cents: 10_000))

        // A second refund above the original is refused with REFUND_EXCEEDS_EXPENSE.
        let countsBefore = try await harness.store.businessTableCounts()
        let revisionBefore = try await harness.coordinator.currentRevision()
        let error = await p2Catch {
            try await harness.coordinator.prepare(
                command: P2.refund(id: "r-too-much", cents: 25_000, on: P2.date(2026, 9, 11), originalExpenseID: "e-aug")
            )
        }
        let invariant = try #require(error as? LedgerInvariantViolation)
        #expect(invariant == .refundExceedsOriginal(refunded: Money(cents: 35_000), original: Money(cents: 30_000)))
        #expect(invariant.errorCode == .refundExceedsExpense)
        #expect(try await harness.store.businessTableCounts() == countsBefore)
        #expect(try await harness.coordinator.currentRevision() == revisionBefore)
    }

    // MARK: - Categories / snapshots

    @Test("分类管理与快照：改名/删除不覆盖历史交易快照")
    func categoryManagementKeepsSnapshots() async throws {
        let harness = try P2Harness.make(name: "category-management")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createCategory(id: "cat-food", name: "餐饮", icon: "fork.knife", on: P2.date(2026, 9, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(
                    id: "e1", cents: 3_800, on: P2.date(2026, 9, 2),
                    category: CategorySnapshot(categoryID: "cat-food", name: "餐饮")
                )
            )
        )

        // Rename the definition; history must keep the frozen name.
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.renameCategory(id: "cat-rename", categoryID: "cat-food", newName: "美食", on: P2.date(2026, 9, 3))
            )
        )
        let renamed = try #require(try await harness.coordinator.categories().first { $0.id == "cat-food" })
        #expect(renamed.name == "美食")
        let facts = try await harness.coordinator.transactions()
        #expect(facts.first?.category.name == "餐饮", "历史交易快照不得被改名批量覆盖")

        // Soft delete hides the definition but keeps the transaction readable.
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.deleteCategory(id: "cat-delete", categoryID: "cat-food", on: P2.date(2026, 9, 4))
            )
        )
        #expect(try await harness.coordinator.categories().isEmpty)
        let all = try await harness.coordinator.categories(includeDeleted: true)
        #expect(all.first { $0.id == "cat-food" }?.isDeleted == true)
        #expect(try await harness.coordinator.transactions().first?.category.name == "餐饮")
    }

    // MARK: - Budget create / adjust / manual link

    @Test("预算创建/调整/手动关联：余额始终由 postings 推导，变更留历史")
    func budgetCreateAdjustAndManualLink() async throws {
        let harness = try P2Harness.make(name: "budget-management")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(
                    id: "b1", name: "预算", cents: 10_000,
                    start: P2.date(2026, 9, 1), end: P2.date(2026, 9, 30), on: P2.date(2026, 9, 1)
                )
            )
        )
        #expect(try await harness.coordinator.budgetBalances().first?.remaining == Money(cents: 10_000))

        // Increase, then decrease.
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.adjustBudget(id: "a1", budgetID: "b1", on: P2.date(2026, 9, 2), amountDelta: 5_000)
            )
        )
        #expect(try await harness.coordinator.budgetBalances().first?.remaining == Money(cents: 15_000))
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.adjustBudget(id: "a2", budgetID: "b1", on: P2.date(2026, 9, 3), amountDelta: -2_000)
            )
        )
        #expect(try await harness.coordinator.budgetBalances().first?.remaining == Money(cents: 13_000))

        // Rename + extend the end date.
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.adjustBudget(
                    id: "a3", budgetID: "b1", on: P2.date(2026, 9, 4),
                    newName: "新预算名", newEndDate: P2.date(2026, 10, 31)
                )
            )
        )
        let budget = try #require(try await harness.coordinator.budgets().first { $0.id == "b1" })
        #expect(budget.name == "新预算名")
        #expect(budget.endDate == P2.date(2026, 10, 31))

        // Manual association: an expense links the budget and deducts it fully.
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e1", cents: 1_000, on: P2.date(2026, 9, 10), budgetIDs: ["b1"])
            )
        )
        #expect(try await harness.coordinator.budgetBalances().first?.remaining == Money(cents: 12_000))

        let counts = try await harness.store.businessTableCounts()
        #expect(counts["budget_changes"] == 4, "1 次创建 + 3 次调整各留一条历史")
        #expect(counts["expense_budget_links"] == 1)
    }

    @Test("预算负调整超支需显式确认，未确认零写入，确认后余额为负")
    func budgetNegativeAdjustmentRequiresConfirmation() async throws {
        let harness = try P2Harness.make(name: "budget-negative-adjust")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(
                    id: "b1", name: "预算", cents: 10_000,
                    start: P2.date(2026, 9, 1), end: P2.date(2026, 9, 30), on: P2.date(2026, 9, 1)
                )
            )
        )
        let plan = try await harness.coordinator.prepare(
            command: P2.adjustBudget(id: "a1", budgetID: "b1", on: P2.date(2026, 9, 2), amountDelta: -30_000)
        )
        #expect(plan.plan.requiresUserConfirmation)

        let before = try await harness.store.businessTableCounts()
        let rejected = await p2Catch { try await harness.coordinator.commit(plan, confirmation: .notConfirmed) }
        #expect(rejected as? LedgerCoordinatorError == .confirmationRequired(overdraftTotal: Money(cents: 20_000)))
        #expect(try await harness.store.businessTableCounts() == before)

        _ = try await harness.coordinator.commit(plan, confirmation: .confirmed)
        #expect(try await harness.coordinator.budgetBalances().first?.remaining == Money(cents: -20_000))
    }

    // MARK: - Budget end-date shrink conflict (architecture §6)

    @Test("预算缩短冲突：prepare 拒绝、零写入，关联不被静默解绑；未越界可缩短")
    func budgetShrinkConflictIsRejectedWithoutWrites() async throws {
        let harness = try P2Harness.make(name: "budget-shrink-conflict")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(
                    id: "b1", name: "预算", cents: 10_000,
                    start: P2.date(2026, 9, 1), end: P2.date(2026, 9, 30), on: P2.date(2026, 9, 1)
                )
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e1", cents: 3_000, on: P2.date(2026, 9, 20), budgetIDs: ["b1"])
            )
        )
        let countsBefore = try await harness.store.businessTableCounts()
        let revisionBefore = try await harness.coordinator.currentRevision()

        let error = await p2Catch {
            try await harness.coordinator.prepare(
                command: P2.adjustBudget(
                    id: "a-shrink", budgetID: "b1", on: P2.date(2026, 9, 21), newEndDate: P2.date(2026, 9, 10)
                )
            )
        }
        let violation = try #require(error as? LedgerInvariantViolation)
        #expect(
            violation == .budgetShorteningConflictsWithLinkedExpenses(
                budgetID: "b1",
                newEndDate: P2.date(2026, 9, 10),
                linkedExpenseIDs: ["e1"]
            )
        )
        #expect(violation.errorCode == .budgetShorteningUnresolved)

        // The rejected read-only prepare leaves the ledger byte-for-byte unchanged.
        #expect(try await harness.store.businessTableCounts() == countsBefore)
        #expect(try await harness.coordinator.currentRevision() == revisionBefore)
        // The link is preserved: no silent unbinding.
        #expect(try harness.scalarInt("SELECT COUNT(*) FROM expense_budget_links WHERE budget_id = 'b1'") == 1)
        #expect(try await harness.coordinator.budgets().first { $0.id == "b1" }?.endDate == P2.date(2026, 9, 30))

        // A shrink that still contains the linked expense is allowed.
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.adjustBudget(
                    id: "a-ok", budgetID: "b1", on: P2.date(2026, 9, 21), newEndDate: P2.date(2026, 9, 25)
                )
            )
        )
        #expect(try await harness.coordinator.budgets().first { $0.id == "b1" }?.endDate == P2.date(2026, 9, 25))
    }

    // MARK: - Category snapshot is the current fact (architecture §6)

    @Test("分类快照以当前事实为准：改名后新交易用新名、旧交易保留旧名；未知/已删除被拒且零写入")
    func categorySnapshotFreezesCurrentDefinition() async throws {
        let harness = try P2Harness.make(name: "category-snapshot-current")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createCategory(id: "cat-food", name: "餐饮", on: P2.date(2026, 9, 1))
            )
        )
        // The caller's stale name must not be persisted.
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(
                    id: "e-old", cents: 3_800, on: P2.date(2026, 9, 2),
                    category: CategorySnapshot(categoryID: "cat-food", name: "旧名")
                )
            )
        )
        #expect(
            try await harness.coordinator.transactions().first { $0.id == "e-old" }?.category.name == "餐饮",
            "必须以当前分类定义名为准"
        )

        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.renameCategory(id: "cat-rename", categoryID: "cat-food", newName: "美食", on: P2.date(2026, 9, 3))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(
                    id: "e-new", cents: 1_000, on: P2.date(2026, 9, 4),
                    category: CategorySnapshot(categoryID: "cat-food", name: "餐饮")
                )
            )
        )
        let facts = try await harness.coordinator.transactions()
        #expect(facts.first { $0.id == "e-old" }?.category.name == "餐饮", "旧交易快照不得被改名覆盖")
        #expect(facts.first { $0.id == "e-new" }?.category.name == "美食", "改名后的新交易使用新名")

        // Unknown category: refused with zero writes.
        let countsBefore = try await harness.store.businessTableCounts()
        let revisionBefore = try await harness.coordinator.currentRevision()
        let unknown = await p2Catch {
            try await harness.coordinator.prepare(
                command: P2.expense(
                    id: "e-unknown", cents: 100, on: P2.date(2026, 9, 5),
                    category: CategorySnapshot(categoryID: "missing", name: "x")
                )
            )
        }
        #expect(unknown as? LedgerInputViolation == .unknownCategory(categoryID: "missing"))
        #expect(try await harness.store.businessTableCounts() == countsBefore)
        #expect(try await harness.coordinator.currentRevision() == revisionBefore)

        // Deleted category: refused too.
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.deleteCategory(id: "cat-delete", categoryID: "cat-food", on: P2.date(2026, 9, 6))
            )
        )
        let countsAfterDelete = try await harness.store.businessTableCounts()
        let deleted = await p2Catch {
            try await harness.coordinator.prepare(
                command: P2.expense(
                    id: "e-deleted", cents: 100, on: P2.date(2026, 9, 7),
                    category: CategorySnapshot(categoryID: "cat-food", name: "美食")
                )
            )
        }
        #expect(deleted as? LedgerInputViolation == .deletedCategory(categoryID: "cat-food"))
        #expect(try await harness.store.businessTableCounts() == countsAfterDelete)
    }

    @Test("退款分类沿原支出属性，忽略调用方传入的分类")
    func refundCategoryFollowsOriginalExpense() async throws {
        let harness = try P2Harness.make(name: "refund-category-inherit")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createCategory(id: "cat-cloth", name: "服装", on: P2.date(2026, 8, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(
                    id: "b-cloth", name: "服装预算", cents: 30_000,
                    start: P2.date(2026, 8, 1), end: P2.date(2026, 8, 31), on: P2.date(2026, 8, 1)
                )
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(
                    id: "e-aug", cents: 30_000, on: P2.date(2026, 8, 20),
                    budgetIDs: ["b-cloth"], category: CategorySnapshot(categoryID: "cat-cloth", name: "服装")
                )
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.refund(
                    id: "r-sep", cents: 10_000, on: P2.date(2026, 9, 10), originalExpenseID: "e-aug",
                    category: CategorySnapshot(categoryID: "cat-other", name: "其它")
                )
            )
        )
        let refund = try #require(try await harness.coordinator.transactions().first { $0.id == "r-sep" })
        #expect(refund.category == CategorySnapshot(categoryID: "cat-cloth", name: "服装"))
    }
}
