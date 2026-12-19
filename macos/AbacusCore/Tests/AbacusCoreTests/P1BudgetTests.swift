import Foundation
import Testing

@testable import AbacusCore

@Suite("P1 预算重叠、全额扣减与超支")
struct P1BudgetTests {
    @Test("重叠预算各自独立，不自动关联")
    func overlappingBudgetsStayIndependent() throws {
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
        #expect(food.overlaps(long))
        #expect(long.contains(P1.date(2026, 8, 27)))
        #expect(long.contains(P1.date(2027, 1, 8)))
        #expect(!long.contains(P1.date(2027, 1, 9)))
        #expect(!long.contains(P1.date(2026, 8, 26)))
    }

    @Test("预算状态按今天派生：future / active / archived")
    func budgetStatusResolution() {
        let start = P1.date(2026, 9, 1)
        let end = P1.date(2026, 9, 30)
        #expect(BudgetStatus.resolve(today: P1.date(2026, 8, 31), start: start, end: end) == .future)
        #expect(BudgetStatus.resolve(today: start, start: start, end: end) == .active)
        #expect(BudgetStatus.resolve(today: end, start: start, end: end) == .active)
        #expect(BudgetStatus.resolve(today: P1.date(2026, 10, 1), start: start, end: end) == .archived)
    }

    @Test("预算起止倒置抛出 invalidDateRange")
    func budgetRejectsInvalidRange() {
        #expect(throws: LedgerError.invariant(.invalidDateRange(
            start: P1.date(2026, 9, 2),
            end: P1.date(2026, 9, 1)
        ))) {
            _ = try P1.budget(
                id: "b1",
                name: "预算",
                poolID: "pool-1",
                start: P1.date(2026, 9, 2),
                end: P1.date(2026, 9, 1)
            )
        }
    }

    @Test("每个关联预算全额扣减，不在预算间分摊")
    func fullDeductionPerBudget() throws {
        let expense = try P1.expense(id: "e1", Money(cents: 3_800), on: P1.date(2026, 9, 22))
        let linkA = try ExpenseBudgetLink(expenseID: "e1", budgetID: "b-a", deductedAmount: Money(cents: 3_800))
        let linkB = try ExpenseBudgetLink(expenseID: "e1", budgetID: "b-b", deductedAmount: Money(cents: 3_800))
        try LedgerInvariants.validateBudgetLinks(expense: expense, links: [linkA, linkB])
        // Both budgets deduct the whole amount, so the two deductions sum to 2×.
        #expect(try Money.sum([linkA.deductedAmount, linkB.deductedAmount]) == Money(cents: 7_600))
    }

    @Test("重复关联同一预算报错")
    func duplicateBudgetLinkRejected() throws {
        let expense = try P1.expense(id: "e1", Money(cents: 3_800), on: P1.date(2026, 9, 22))
        let linkA = try ExpenseBudgetLink(expenseID: "e1", budgetID: "b-a", deductedAmount: Money(cents: 3_800))
        #expect(throws: LedgerInvariantViolation.duplicateBudgetLink(expenseID: "e1", budgetID: "b-a")) {
            try LedgerInvariants.validateBudgetLinks(expense: expense, links: [linkA, linkA])
        }
    }

    @Test("关联金额必须等于完整支出额")
    func linkAmountMustBeFullAmount() throws {
        let expense = try P1.expense(id: "e1", Money(cents: 3_800), on: P1.date(2026, 9, 22))
        let partial = try ExpenseBudgetLink(expenseID: "e1", budgetID: "b-a", deductedAmount: Money(cents: 1_900))
        #expect(throws: LedgerInvariantViolation.budgetLinkAmountMismatch(
            expenseID: "e1",
            budgetID: "b-a",
            expected: Money(cents: 3_800),
            actual: Money(cents: 1_900)
        )) {
            try LedgerInvariants.validateBudgetLinks(expense: expense, links: [partial])
        }
    }

    @Test("支出日期必须落在预算范围内")
    func expenseMustFallInsideBudgetRange() throws {
        let budget = try P1.budget(
            id: "b-food",
            name: "餐饮预算",
            poolID: "pool-food",
            start: P1.date(2026, 9, 1),
            end: P1.date(2026, 9, 30)
        )
        try LedgerInvariants.validateBudgetContains(budget, date: P1.date(2026, 9, 30), expenseID: "e1")
        #expect(throws: LedgerInvariantViolation.expenseOutsideBudgetRange(
            expenseID: "e1",
            budgetID: "b-food",
            date: P1.date(2026, 10, 1),
            start: P1.date(2026, 9, 1),
            end: P1.date(2026, 9, 30)
        )) {
            try LedgerInvariants.validateBudgetContains(budget, date: P1.date(2026, 10, 1), expenseID: "e1")
        }
    }

    @Test("超支判定：余额为负即超支，金额为零或正不超支")
    func overdraftDetection() throws {
        #expect(!LedgerCalculator.isOverBudget(balance: Money(cents: 2_000)))
        #expect(!LedgerCalculator.isOverBudget(balance: .zero))
        #expect(LedgerCalculator.isOverBudget(balance: Money(cents: -3_000)))
        #expect(try LedgerCalculator.overdraftAmount(balance: Money(cents: -3_000)) == Money(cents: 3_000))
        #expect(try LedgerCalculator.overdraftAmount(balance: Money(cents: 2_000)) == .zero)
    }

    @Test("Int64.min 透支不静默饱和，而是溢出报错")
    func overdraftDoesNotSaturateAtInt64Min() throws {
        // The largest representable overdraft still works exactly.
        #expect(
            try LedgerCalculator.overdraftAmount(balance: Money(cents: Int64.min + 1)) == Money.max
        )
        // `-Int64.min` is not representable: fail instead of returning Int64.max.
        #expect(throws: MoneyError.overflow(.negation)) {
            _ = try LedgerCalculator.overdraftAmount(balance: Money.min)
        }
    }
}
