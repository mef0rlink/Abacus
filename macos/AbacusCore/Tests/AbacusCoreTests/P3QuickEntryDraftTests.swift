import Foundation
import Testing

@testable import AbacusCore

/// P3 quick-entry draft tests: integer-cent parsing, income split summing and
/// refund-original validation all happen in pure Swift before any command exists.
@Suite("P3 快速记账草稿")
struct P3QuickEntryDraftTests {
    private func instant(_ year: Int, _ month: Int, _ day: Int, _ hour: Int = 12, _ minute: Int = 0) -> Date {
        var components = DateComponents()
        components.year = year
        components.month = month
        components.day = day
        components.hour = hour
        components.minute = minute
        return LedgerTimeZone.calendar.date(from: components)!
    }

    @Test("支出草稿用整数分解析，绝不经过 Double")
    func expenseDraftParsesExactCents() throws {
        var draft = QuickEntryDraft(kind: .expense, amountText: "38.50")
        draft.occurredAt = instant(2026, 9, 22, 12, 30)
        draft.categoryID = "cat-food"
        draft.categoryName = "餐饮"
        draft.budgetIDs = ["b-long", "b-food"]
        draft.note = "工作日午餐"

        let command = try draft.buildCommand(id: "e1", recordedAt: instant(2026, 9, 22, 12, 30))
        guard case .recordExpense(let expense) = command else {
            Issue.record("expected an expense command")
            return
        }
        #expect(expense.amount == Money(cents: 3_850))
        #expect(expense.budgetIDs == ["b-long", "b-food"])
        #expect(expense.category == CategorySnapshot(categoryID: "cat-food", name: "餐饮"))
        #expect(expense.note == "工作日午餐")
        #expect(try expense.occurredAt == instant(2026, 9, 22, 12, 30))
    }

    @Test("非法、非正金额被拒绝")
    func invalidAmountsAreRejected() {
        for text in ["", "abc", "1.234", "-5", "0"] {
            #expect(throws: DraftValidationError.self) {
                _ = try QuickEntryDraft(kind: .expense, amountText: text)
                    .buildCommand(id: "bad", recordedAt: instant(2026, 9, 22))
            }
        }
    }

    @Test("收入拆分映射到预算/储蓄/未分配且总和必须等于收入额")
    func incomeSplitMapsPools() throws {
        var draft = QuickEntryDraft(kind: .income, amountText: "10000")
        draft.occurredAt = instant(2026, 9, 5, 10)
        draft.incomeSplits = [
            IncomeSplitDraft(kind: .budget, budgetID: "b-daily", amountText: "3000"),
            IncomeSplitDraft(kind: .savings, amountText: "2000"),
            IncomeSplitDraft(kind: .unallocated, amountText: "5000"),
        ]

        let command = try draft.buildCommand(id: "i1", recordedAt: instant(2026, 9, 5, 10))
        guard case .recordIncome(let income) = command else {
            Issue.record("expected an income command")
            return
        }
        #expect(income.amount == Money(cents: 1_000_000))
        #expect(income.allocations.map(\.poolID) == [
            LedgerPoolIDs.budgetPool("b-daily"), LedgerPoolIDs.savings, LedgerPoolIDs.unallocated,
        ])
        #expect(income.allocations.map(\.amount) == [
            Money(cents: 300_000), Money(cents: 200_000), Money(cents: 500_000),
        ])
    }

    @Test("收入拆分总和不等时抛 mismatch 且错误信息含两个金额")
    func incomeSplitMismatchIsRejected() throws {
        var draft = QuickEntryDraft(kind: .income, amountText: "10000")
        draft.incomeSplits = [
            IncomeSplitDraft(kind: .savings, amountText: "2000"),
            IncomeSplitDraft(kind: .unallocated, amountText: "5000"),
        ]
        let error = Self.catchDraftError {
            _ = try draft.buildCommand(id: "i-bad", recordedAt: instant(2026, 9, 5))
        }
        guard case .incomeSplitSumMismatch(let total, let splits)? = error else {
            Issue.record("expected incomeSplitSumMismatch, got \(String(describing: error))")
            return
        }
        #expect(total == Money(cents: 1_000_000))
        #expect(splits == Money(cents: 700_000))
    }

    private static func catchDraftError(_ body: () throws -> Void) -> DraftValidationError? {
        do {
            try body()
            return nil
        } catch let error as DraftValidationError {
            return error
        } catch {
            return nil
        }
    }

    @Test("收入拆分缺少预算池时被拒绝")
    func incomeSplitBudgetWithoutBudgetIsRejected() {
        var draft = QuickEntryDraft(kind: .income, amountText: "100")
        draft.incomeSplits = [IncomeSplitDraft(kind: .budget, amountText: "100")]
        #expect(throws: DraftValidationError.self) {
            _ = try draft.buildCommand(id: "i-no-budget", recordedAt: instant(2026, 9, 5))
        }
    }

    @Test("退款必须选择合法原支出")
    func refundRequiresOriginalExpense() throws {
        var draft = QuickEntryDraft(kind: .refund, amountText: "100")
        #expect(throws: DraftValidationError.self) {
            _ = try draft.buildCommand(id: "r-none", recordedAt: instant(2026, 9, 10))
        }

        draft.originalExpenseID = "e-aug"
        let command = try draft.buildCommand(id: "r1", recordedAt: instant(2026, 9, 10))
        guard case .recordRefund(let refund) = command else {
            Issue.record("expected a refund command")
            return
        }
        #expect(refund.originalExpenseID == "e-aug")
        #expect(refund.amount == Money(cents: 10_000))
    }

    @Test("可保存判定与金额解析一致")
    func savabilityMatchesParsing() {
        var draft = QuickEntryDraft(kind: .expense, amountText: "38")
        #expect(draft.isSavable)
        draft.amountText = "0"
        #expect(!draft.isSavable)
        draft.amountText = "1.2.3"
        #expect(!draft.isSavable)
        draft.amountText = "0.01"
        #expect(draft.isSavable)
    }
}
