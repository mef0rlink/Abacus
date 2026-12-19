import Foundation
import Testing

#if canImport(Abacus)
@testable import Abacus
#else
import AbacusInfrastructure
import AbacusUI
#endif
import AbacusCore

/// P3 vertical-slice integration: the real UI view model drives the real
/// prepare → commit pipeline against a real file-backed SQLCipher ledger, then the
/// query service pre-aggregates the committed facts (requirements §15 A–C, F, G).
@Suite("P3 纵向切片 A-C / F / G（真实 SQLCipher）")
struct P3VerticalSliceIntegrationTests {
    private var fixedNow: Date { P3.instant(2026, 9, 22, 12) }

    @MainActor
    private func makeViewModel(
        runtime: P3Runtime,
        draft: QuickEntryDraft,
        session: LedgerSession
    ) -> QuickEntryViewModel {
        let model = QuickEntryViewModel(
            queries: runtime.query,
            writer: runtime.coordinator,
            session: session,
            now: { fixedNow }
        )
        model.draft = draft
        return model
    }

    // MARK: - Scenario A / B

    @Test("场景 A/B：38 元手动关联两个重叠预算，端到端保存后各自全额扣减")
    @MainActor
    func scenarioAAndOverlapThroughViewModel() async throws {
        let runtime = try await P3Runtime.make(name: "vertical-a", fixedNow: fixedNow)
        try await runtime.commit(
            .createCategory(
                CreateCategoryCommand(
                    id: "cat-preset-food", name: "餐饮", icon: "fork.knife",
                    occurredAt: fixedNow, recordedAt: fixedNow
                )
            )
        )
        try await runtime.commit(
            P3.createBudget(
                id: "b-long", name: "长期日常预算", cents: 800_000,
                start: P3.date(2026, 8, 27), end: P3.date(2027, 1, 8), on: P3.date(2026, 8, 27)
            )
        )
        try await runtime.commit(
            P3.createBudget(
                id: "b-food", name: "餐饮预算", cents: 300_000,
                start: P3.date(2026, 9, 1), end: P3.date(2026, 9, 30), on: P3.date(2026, 9, 1)
            )
        )

        let session = LedgerSession()
        let draft = QuickEntryDraft(
            kind: .expense,
            amountText: "38",
            occurredAt: P3.instant(2026, 9, 22, 12, 30),
            categoryID: "cat-preset-food",
            categoryName: "餐饮",
            budgetIDs: ["b-long", "b-food"],
            note: "工作日午餐"
        )
        let model = makeViewModel(runtime: runtime, draft: draft, session: session)
        await model.save()

        #expect(model.errorMessage == nil)
        #expect(model.lastCommit?.idempotentReplay == false)

        let overview = try await runtime.query.overview()
        #expect(overview.todayExpense == Money(cents: 3_800))
        #expect(overview.todayExpenseCount == 1)
        #expect(overview.recentTransactions.first?.budgetNames == ["长期日常预算", "餐饮预算"].sorted())

        let balances = try await runtime.coordinator.budgetBalances()
        #expect(balances.first { $0.budgetID == "b-long" }?.remaining == Money(cents: 796_200))
        #expect(balances.first { $0.budgetID == "b-food" }?.remaining == Money(cents: 296_200))
    }

    // MARK: - Scenario C

    @Test("场景 C：仅剩 20 元记 50 元，先取消零写入，再确认后余额 -30")
    @MainActor
    func scenarioCOverdraftCancelThenConfirm() async throws {
        let runtime = try await P3Runtime.make(name: "vertical-c", fixedNow: fixedNow)
        try await runtime.commit(
            P3.createBudget(
                id: "b-small", name: "小额预算", cents: 2_000,
                start: P3.date(2026, 9, 1), end: P3.date(2026, 9, 30), on: P3.date(2026, 9, 1)
            )
        )
        let revisionBefore = try await runtime.coordinator.currentRevision()
        let countsBefore = try await runtime.services.store.businessTableCounts()

        let session = LedgerSession()
        let draft = QuickEntryDraft(
            kind: .expense,
            amountText: "50",
            occurredAt: P3.instant(2026, 9, 20),
            budgetIDs: ["b-small"]
        )
        let model = makeViewModel(runtime: runtime, draft: draft, session: session)

        await model.save()
        #expect(model.pendingConfirmation != nil)
        #expect(model.lastCommit == nil)
        #expect(try await runtime.coordinator.currentRevision() == revisionBefore)
        #expect(try await runtime.services.store.businessTableCounts() == countsBefore)

        model.cancelPending()
        #expect(model.pendingConfirmation == nil)
        #expect(try await runtime.coordinator.currentRevision() == revisionBefore)
        #expect(try await runtime.services.store.businessTableCounts() == countsBefore)

        await model.save()
        #expect(model.pendingConfirmation != nil)
        await model.confirmPending()
        #expect(model.lastCommit != nil)

        let balance = try #require(
            try await runtime.query.budgetSummaries().first { $0.budgetID == "b-small" }
        )
        #expect(balance.remaining == Money(cents: -3_000))
        #expect(balance.isOverBudget)
        #expect(balance.overdraft == Money(cents: 3_000))
    }

    // MARK: - Scenario F

    @Test("场景 F：10000 元拆分到预算/储蓄/未分配；错误总和零写入")
    @MainActor
    func scenarioFSplitIncome() async throws {
        let runtime = try await P3Runtime.make(name: "vertical-f", fixedNow: fixedNow)
        try await runtime.commit(
            P3.createBudget(
                id: "b-daily", name: "日常预算", cents: 100_000,
                start: P3.date(2026, 9, 1), end: P3.date(2026, 9, 30), on: P3.date(2026, 9, 1)
            )
        )
        let revisionBefore = try await runtime.coordinator.currentRevision()
        let session = LedgerSession()

        // Wrong sum: 2000 + 5000 != 10000 -> no write.
        var badDraft = QuickEntryDraft(kind: .income, amountText: "10000", occurredAt: P3.instant(2026, 9, 5, 10))
        badDraft.incomeSplits = [
            IncomeSplitDraft(kind: .savings, amountText: "2000"),
            IncomeSplitDraft(kind: .unallocated, amountText: "5000"),
        ]
        let badModel = makeViewModel(runtime: runtime, draft: badDraft, session: session)
        await badModel.save()
        #expect(badModel.errorMessage != nil)
        #expect(badModel.lastCommit == nil)
        #expect(try await runtime.coordinator.currentRevision() == revisionBefore)

        // Correct sum: 3000 + 2000 + 5000 = 10000.
        var draft = QuickEntryDraft(kind: .income, amountText: "10000", occurredAt: P3.instant(2026, 9, 5, 10))
        draft.incomeSplits = [
            IncomeSplitDraft(kind: .budget, budgetID: "b-daily", amountText: "3000"),
            IncomeSplitDraft(kind: .savings, amountText: "2000"),
            IncomeSplitDraft(kind: .unallocated, amountText: "5000"),
        ]
        let model = makeViewModel(runtime: runtime, draft: draft, session: session)
        await model.save()
        #expect(model.errorMessage == nil)
        #expect(model.lastCommit != nil)

        let balances = try await runtime.coordinator.poolBalances()
        #expect(balances.first { $0.poolID == LedgerPoolIDs.budgetPool("b-daily") }?.balance == Money(cents: 400_000))
        #expect(balances.first { $0.poolID == LedgerPoolIDs.savings }?.balance == Money(cents: 200_000))
        #expect(balances.first { $0.poolID == LedgerPoolIDs.unallocated }?.balance == Money(cents: 500_000))
        #expect(try await runtime.coordinator.statistics(in: try P3.range(P3.date(2026, 9, 1), P3.date(2026, 9, 30))).income == Money(cents: 1_000_000))
    }

    // MARK: - Scenario G

    @Test("场景 G：8 月支出 300、9 月退款 100，8 月修正 200、9 月退款非收入、预算恢复 100")
    @MainActor
    func scenarioGCrossMonthRefund() async throws {
        let runtime = try await P3Runtime.make(name: "vertical-g", fixedNow: fixedNow)
        try await runtime.commit(
            .createCategory(
                CreateCategoryCommand(
                    id: "cat-preset-shopping", name: "购物", icon: "bag.fill",
                    occurredAt: fixedNow, recordedAt: fixedNow
                )
            )
        )
        try await runtime.commit(
            P3.createBudget(
                id: "b-cloth", name: "服装预算", cents: 30_000,
                start: P3.date(2026, 8, 1), end: P3.date(2026, 8, 31), on: P3.date(2026, 8, 1)
            )
        )
        let session = LedgerSession()

        let expenseDraft = QuickEntryDraft(
            kind: .expense,
            amountText: "300",
            occurredAt: P3.instant(2026, 8, 20),
            categoryID: "cat-preset-shopping",
            categoryName: "购物",
            budgetIDs: ["b-cloth"]
        )
        let expenseModel = makeViewModel(runtime: runtime, draft: expenseDraft, session: session)
        await expenseModel.save()
        #expect(expenseModel.lastCommit != nil)
        let expenseID = try #require(expenseModel.lastCommit?.createdTransactionIDs.first)

        let refundDraft = QuickEntryDraft(
            kind: .refund,
            amountText: "100",
            occurredAt: P3.instant(2026, 9, 10),
            originalExpenseID: expenseID
        )
        let refundModel = makeViewModel(runtime: runtime, draft: refundDraft, session: session)
        await refundModel.save()
        #expect(refundModel.errorMessage == nil)
        #expect(refundModel.lastCommit != nil)

        let august = try await runtime.coordinator.statistics(in: try P3.range(P3.date(2026, 8, 1), P3.date(2026, 8, 31)))
        #expect(august.grossExpense == Money(cents: 30_000))
        #expect(august.expense == Money(cents: 20_000))

        let september = try await runtime.coordinator.statistics(in: try P3.range(P3.date(2026, 9, 1), P3.date(2026, 9, 30)))
        #expect(september.expense == .zero)
        #expect(september.income == .zero)
        #expect(september.refundReceived == Money(cents: 10_000))

        let balance = try #require(
            try await runtime.coordinator.budgetBalances().first { $0.budgetID == "b-cloth" }
        )
        #expect(balance.remaining == Money(cents: 10_000))

        let overview = try await runtime.query.overview()
        #expect(overview.activeBudgets.isEmpty, "8 月预算在 9 月不是进行中")
    }

    // MARK: - Idempotency

    @Test("同一命令重复提交走幂等重放，不重复写入")
    func repeatedCommandReplays() async throws {
        let runtime = try await P3Runtime.make(name: "vertical-idem", fixedNow: fixedNow)
        let at = P3.instant(2026, 9, 22, 15)
        let command = LedgerCommand.recordExpense(
            ExpenseCommand(id: "e-idem", amount: Money(cents: 1_200), occurredAt: at, recordedAt: at)
        )
        try await runtime.commit(command)
        try await runtime.commit(command)

        let counts = try await runtime.services.store.businessTableCounts()
        #expect(counts["transactions"] == 1)
        #expect(counts["operations"] == 1)
    }
}

extension P3Runtime {
    /// Commits one command through the real unified write path.
    func commit(_ command: LedgerCommand) async throws {
        let prepared = try await coordinator.prepare(command: command, idempotencyKey: command.commandID)
        _ = try await coordinator.commit(
            prepared,
            confirmation: prepared.plan.requiresUserConfirmation ? .confirmed : .notConfirmed
        )
    }
}
