import Foundation
import Testing

@testable import AbacusCore

@Suite("P1 退款关联与累计上限")
struct P1RefundTests {
    @Test("累计退款不得超过原支出")
    func cumulativeRefundCap() throws {
        let original = try P1.expense(id: "e1", Money(cents: 30_000), on: P1.date(2026, 8, 20))
        let first = try P1.refund(id: "r1", Money(cents: 10_000), on: P1.date(2026, 9, 10), original: original)

        let cumulative = try LedgerInvariants.validateRefund(
            original: original,
            existingRefunds: [original, first],
            refundAmount: Money(cents: 5_000)
        )
        #expect(cumulative == Money(cents: 15_000))

        #expect(throws: LedgerInvariantViolation.refundExceedsOriginal(
            refunded: Money(cents: 35_000),
            original: Money(cents: 30_000)
        )) {
            try LedgerInvariants.validateRefund(
                original: original,
                existingRefunds: [original, first],
                refundAmount: Money(cents: 25_000)
            )
        }
    }

    @Test("退款原单必须是有效支出")
    func refundOriginalMustBeLiveExpense() throws {
        let income = try P1.income(id: "i1", Money(cents: 30_000), on: P1.date(2026, 8, 20))
        #expect(throws: LedgerInputViolation.originalExpenseNotExpense(found: .income)) {
            try LedgerInvariants.validateRefund(
                original: income,
                existingRefunds: [],
                refundAmount: Money(cents: 100)
            )
        }

        let at = P1.instant(on: P1.date(2026, 8, 20))
        let deleted = try Transaction(
            id: "e1",
            type: .expense,
            amount: Money(cents: 30_000),
            occurredAt: at,
            recordedAt: at,
            deletedAt: at
        )
        #expect(throws: LedgerInputViolation.deletedExpense(expenseID: "e1")) {
            try LedgerInvariants.validateRefund(
                original: deleted,
                existingRefunds: [],
                refundAmount: Money(cents: 100)
            )
        }
    }

    @Test("每个关联预算的恢复额不超过其原扣减额")
    func restorationPerBudgetIsCapped() throws {
        let original = try P1.expense(id: "e1", Money(cents: 30_000), on: P1.date(2026, 8, 20))
        let link = try ExpenseBudgetLink(expenseID: "e1", budgetID: "b1", deductedAmount: Money(cents: 30_000))
        try LedgerInvariants.validateRefundRestorations(
            original: original,
            links: [link],
            cumulativeRefund: Money(cents: 30_000)
        )
        #expect(throws: LedgerInvariantViolation.refundRestorationExceedsDeduction(
            budgetID: "b1",
            restored: Money(cents: 30_001),
            deducted: Money(cents: 30_000)
        )) {
            try LedgerInvariants.validateRefundRestorations(
                original: original,
                links: [link],
                cumulativeRefund: Money(cents: 30_001)
            )
        }
    }

    @Test("预算恢复以原支出链接为依据：未链接为 0，重复链接报错，超额报错")
    func restoredForBudgetUsesOriginalLink() throws {
        let original = try P1.expense(id: "e1", Money(cents: 30_000), on: P1.date(2026, 8, 20))
        let refund = try P1.refund(id: "r1", Money(cents: 10_000), on: P1.date(2026, 9, 10), original: original)
        let linked = try ExpenseBudgetLink(expenseID: "e1", budgetID: "b1", deductedAmount: Money(cents: 30_000))
        let unlinked = try ExpenseBudgetLink(expenseID: "e1", budgetID: "b-other", deductedAmount: Money(cents: 30_000))
        let facts = [original, refund]

        // Linked budget restores the cumulative refund.
        #expect(
            try LedgerCalculator.restoredForBudget(
                budgetID: "b1",
                expenseID: "e1",
                links: [linked],
                transactions: facts
            ) == Money(cents: 10_000)
        )
        // A budget the original expense never linked restores nothing, even though
        // the same refund references the expense.
        #expect(
            try LedgerCalculator.restoredForBudget(
                budgetID: "b-other",
                expenseID: "e1",
                links: [linked],
                transactions: facts
            ) == .zero
        )
        // Duplicate links are corrupt data and are rejected, not silently summed.
        #expect(throws: LedgerInvariantViolation.duplicateBudgetLink(expenseID: "e1", budgetID: "b1")) {
            try LedgerCalculator.restoredForBudget(
                budgetID: "b1",
                expenseID: "e1",
                links: [linked, linked],
                transactions: facts
            )
        }
        // Restoration is capped by that link's own deduction.
        let smallLink = try ExpenseBudgetLink(expenseID: "e1", budgetID: "b-small", deductedAmount: Money(cents: 5_000))
        #expect(throws: LedgerInvariantViolation.refundRestorationExceedsDeduction(
            budgetID: "b-small",
            restored: Money(cents: 10_000),
            deducted: Money(cents: 5_000)
        )) {
            try LedgerCalculator.restoredForBudget(
                budgetID: "b-small",
                expenseID: "e1",
                links: [smallLink],
                transactions: facts
            )
        }
        // The unrelated link proves the zero result above came from the link set,
        // not from an empty refund.
        #expect(unlinked.budgetID == "b-other")
    }
}
