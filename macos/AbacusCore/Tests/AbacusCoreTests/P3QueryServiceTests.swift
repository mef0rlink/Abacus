import Foundation
import Testing

@testable import AbacusCore

/// P3 query-layer pre-aggregation tests (pure Swift, no database).
///
/// They freeze the shape the Overview/QuickEntry view models consume: today /
/// calendar-month / trailing-7-day expense, savings balance, active budget
/// progress and recent transactions are all derived from one committed snapshot.
@Suite("P3 查询层预聚合")
struct P3QueryServiceTests {
    // MARK: - Builders

    private func date(_ year: Int, _ month: Int, _ day: Int) -> LocalDate {
        LocalDate(year: year, month: month, day: day)!
    }

    private func instant(_ year: Int, _ month: Int, _ day: Int, _ hour: Int = 12) -> Date {
        var components = DateComponents()
        components.year = year
        components.month = month
        components.day = day
        components.hour = hour
        return LedgerTimeZone.calendar.date(from: components)!
    }

    private func snapshot() throws -> LedgerSnapshot {
        let pBudget = try Pool(id: "pool-b1", kind: .budget, budgetID: "b1")
        let pSavings = try Pool(id: LedgerPoolIDs.savings, kind: .savings)
        let pUnallocated = try Pool(id: LedgerPoolIDs.unallocated, kind: .unallocated)

        let b1 = try Budget(
            id: "b1", name: "日常预算", poolID: "pool-b1",
            startDate: date(2026, 9, 1), endDate: date(2026, 9, 30),
            status: .active, lifecycleGeneration: 1
        )
        let b2 = try Budget(
            id: "b2", name: "下月预算", poolID: "pool-b2",
            startDate: date(2026, 10, 1), endDate: date(2026, 10, 31),
            status: .future, lifecycleGeneration: 1
        )

        let e1 = try Transaction(
            id: "e1", type: .expense, amount: Money(cents: 3_800),
            occurredAt: instant(2026, 9, 22, 12), recordedAt: instant(2026, 9, 22, 12),
            category: CategorySnapshot(categoryID: "cat-food", name: "餐饮"),
            note: "工作日午餐"
        )
        let e2 = try Transaction(
            id: "e2", type: .expense, amount: Money(cents: 1_000),
            occurredAt: instant(2026, 9, 20, 9), recordedAt: instant(2026, 9, 20, 9),
            category: .uncategorized
        )
        let i1 = try Transaction(
            id: "i1", type: .income, amount: Money(cents: 50_000),
            occurredAt: instant(2026, 9, 1, 10), recordedAt: instant(2026, 9, 1, 10)
        )

        let link = try ExpenseBudgetLink(expenseID: "e1", budgetID: "b1", deductedAmount: Money(cents: 3_800))

        let postings = [
            try Posting(id: "p-issue", operationID: "op1", poolID: "pool-b1", delta: Money(cents: 100_000), effectiveDate: date(2026, 9, 1)),
            try Posting(id: "p-e1", operationID: "op2", poolID: "pool-b1", delta: Money(cents: -3_800), effectiveDate: date(2026, 9, 22)),
            try Posting(id: "p-savings", operationID: "op3", poolID: LedgerPoolIDs.savings, delta: Money(cents: 50_000), effectiveDate: date(2026, 9, 1)),
        ]

        return LedgerSnapshot(
            revision: LedgerRevision(7),
            pools: [pBudget, pSavings, pUnallocated],
            budgets: [b1, b2],
            categories: [],
            transactions: [e1, e2, i1],
            expenseBudgetLinks: [link],
            postings: postings
        )
    }

    // MARK: - Tests

    @Test("总览一次读取预聚合：今日/自然月/近 7 日/储蓄/进行中预算/最近账目")
    func overviewAggregatesFromOneSnapshot() async throws {
        let reader = P3FakeReader(snapshot: try snapshot())
        let service = LedgerQueryService(
            reader: reader,
            clock: FixedLedgerClock(fixedNow: instant(2026, 9, 22, 12))
        )

        let overview = try await service.overview()

        #expect(overview.revision == LedgerRevision(7))
        #expect(overview.today == date(2026, 9, 22))
        #expect(overview.todayExpense == Money(cents: 3_800))
        #expect(overview.todayExpenseCount == 1)
        #expect(overview.monthExpense == Money(cents: 4_800))
        #expect(overview.savingsBalance == Money(cents: 50_000))

        #expect(overview.last7Days.count == 7)
        #expect(overview.last7Days.map(\.date) == [
            date(2026, 9, 16), date(2026, 9, 17), date(2026, 9, 18),
            date(2026, 9, 19), date(2026, 9, 20), date(2026, 9, 21), date(2026, 9, 22),
        ])
        #expect(overview.last7Days.map(\.amount) == [
            .zero, .zero, .zero, .zero,
            Money(cents: 1_000), .zero, Money(cents: 3_800),
        ])

        #expect(overview.activeBudgets.map(\.budgetID) == ["b1"])
        #expect(overview.activeBudgets.first?.remaining == Money(cents: 96_200))
        #expect(overview.activeBudgets.first?.isOverBudget == false)

        #expect(overview.recentTransactions.map(\.id) == ["e1", "e2", "i1"])
        #expect(overview.recentTransactions.first?.categoryName == "餐饮")
        #expect(overview.recentTransactions.first?.budgetNames == ["日常预算"])
        #expect(overview.isEmpty == false)
    }

    @Test("空账本总览为空状态")
    func emptyOverview() async throws {
        let empty = LedgerSnapshot(revision: .initial)
        let service = LedgerQueryService(
            reader: P3FakeReader(snapshot: empty),
            clock: FixedLedgerClock(fixedNow: instant(2026, 9, 22, 12))
        )
        let overview = try await service.overview()
        #expect(overview.isEmpty)
        #expect(overview.todayExpense == .zero)
        #expect(overview.savingsBalance == .zero)
    }

    @Test("快速记账选项：分类、预算余额、可退原支出")
    func quickEntryOptions() async throws {
        let reader = P3FakeReader(snapshot: try snapshot())
        let service = LedgerQueryService(
            reader: reader,
            clock: FixedLedgerClock(fixedNow: instant(2026, 9, 22, 12))
        )
        let options = try await service.quickEntryOptions()
        #expect(options.budgets.contains { $0.id == "b1" && $0.remaining == Money(cents: 96_200) })
        #expect(options.refundableExpenses.contains { $0.id == "e1" && $0.refundable == Money(cents: 3_800) })
        #expect(options.refundableExpenses.contains { $0.id == "e2" && $0.refundable == Money(cents: 1_000) })
    }

    // MARK: - Refund semantics / dirty data

    /// A budget + expense + optional live refunds, all on one budget pool.
    private func refundSnapshot(refunds: [Transaction], expenseAmount: Money) throws -> LedgerSnapshot {
        let pBudget = try Pool(id: "pool-b1", kind: .budget, budgetID: "b1")
        let pSavings = try Pool(id: LedgerPoolIDs.savings, kind: .savings)
        let pUnallocated = try Pool(id: LedgerPoolIDs.unallocated, kind: .unallocated)
        let b1 = try Budget(
            id: "b1", name: "日常预算", poolID: "pool-b1",
            startDate: date(2026, 9, 1), endDate: date(2026, 9, 30),
            status: .active, lifecycleGeneration: 1
        )
        let expense = try Transaction(
            id: "e1", type: .expense, amount: expenseAmount,
            occurredAt: instant(2026, 9, 10, 10), recordedAt: instant(2026, 9, 10, 10),
            category: .uncategorized
        )
        let link = try ExpenseBudgetLink(
            expenseID: "e1", budgetID: "b1", deductedAmount: expenseAmount
        )

        var postings: [Posting] = [
            try Posting(
                id: "p-issue", operationID: "op1", poolID: "pool-b1",
                delta: Money(cents: 100_000), effectiveDate: date(2026, 9, 1)
            ),
            try Posting(
                id: "p-expense", operationID: "op2", poolID: "pool-b1",
                delta: try expenseAmount.negated(), effectiveDate: date(2026, 9, 10)
            ),
        ]
        for (index, refund) in refunds.enumerated() {
            postings.append(
                try Posting(
                    id: "p-refund-\(index)", operationID: "op-refund-\(index)", poolID: "pool-b1",
                    delta: refund.amount, effectiveDate: refund.accountingDate
                )
            )
        }

        return LedgerSnapshot(
            revision: LedgerRevision(3),
            pools: [pBudget, pSavings, pUnallocated],
            budgets: [b1],
            categories: [],
            transactions: [expense] + refunds,
            expenseBudgetLinks: [link],
            postings: postings
        )
    }

    private func refund(_ id: String, cents: Int64) throws -> Transaction {
        try Transaction(
            id: id, type: .refund, amount: Money(cents: cents),
            occurredAt: instant(2026, 9, 15, 14), recordedAt: instant(2026, 9, 15, 14),
            category: .uncategorized, originalExpenseID: "e1"
        )
    }

    @Test("退款正向 posting 不计入 issued 发放额；remaining 与可退额仍按资金语义")
    func refundDoesNotInflateIssued() async throws {
        let snapshot = try refundSnapshot(refunds: [try refund("r1", cents: 1_000)], expenseAmount: Money(cents: 3_800))
        let service = LedgerQueryService(
            reader: P3FakeReader(snapshot: snapshot),
            clock: FixedLedgerClock(fixedNow: instant(2026, 9, 22, 12))
        )

        let budgets = try await service.budgetSummaries()
        let b1 = try #require(budgets.first { $0.budgetID == "b1" })
        #expect(b1.remaining == Money(cents: 97_200))
        #expect(b1.issued == Money(cents: 100_000), "退款不得被算作新的预算发放/收入")

        let rows = try await service.ledgerEntries()
        let expenseRow = try #require(rows.first { $0.id == "e1" })
        #expect(expenseRow.refundedAmount == Money(cents: 1_000))
        #expect(expenseRow.refundableAmount == Money(cents: 2_800))

        let options = try await service.quickEntryOptions()
        #expect(options.refundableExpenses.first { $0.id == "e1" }?.refundable == Money(cents: 2_800))
    }

    @Test("脏数据：累计退款超过原支出时抛错给 ViewState，不静默归零")
    func dirtyRefundSurfacesError() async throws {
        let snapshot = try refundSnapshot(refunds: [try refund("r1", cents: 5_000)], expenseAmount: Money(cents: 3_800))
        let service = LedgerQueryService(
            reader: P3FakeReader(snapshot: snapshot),
            clock: FixedLedgerClock(fixedNow: instant(2026, 9, 22, 12))
        )

        await #expect(throws: LedgerInvariantViolation.refundExceedsOriginal(
            refunded: Money(cents: 5_000),
            original: Money(cents: 3_800)
        )) {
            _ = try await service.ledgerEntries()
        }
        await #expect(throws: LedgerInvariantViolation.refundExceedsOriginal(
            refunded: Money(cents: 5_000),
            original: Money(cents: 3_800)
        )) {
            _ = try await service.quickEntryOptions()
        }
    }

    @Test("脏数据：累计退款金额溢出 Int64 分时抛错，不静默保留旧值")
    func cumulativeRefundOverflowSurfacesError() async throws {
        let huge = try refund("r1", cents: Int64.max)
        let huge2 = try refund("r2", cents: Int64.max)
        let snapshot = try refundSnapshot(refunds: [huge, huge2], expenseAmount: Money(cents: 1))
        let service = LedgerQueryService(
            reader: P3FakeReader(snapshot: snapshot),
            clock: FixedLedgerClock(fixedNow: instant(2026, 9, 22, 12))
        )

        await #expect(throws: MoneyError.overflow(.addition)) {
            _ = try await service.ledgerEntries()
        }
        await #expect(throws: MoneyError.overflow(.addition)) {
            _ = try await service.quickEntryOptions()
        }
    }
}

/// Minimal in-memory ``LedgerReading`` for pure query tests.
struct P3FakeReader: LedgerReading {
    let snapshot: LedgerSnapshot

    func currentRevision() async throws -> LedgerRevision { snapshot.revision }
    func ledgerSnapshot() async throws -> LedgerSnapshot { snapshot }
    func categories(includeDeleted: Bool) async throws -> [CategoryDefinition] {
        includeDeleted ? snapshot.categories : snapshot.categories.filter { !$0.isDeleted }
    }
    func budgets() async throws -> [Budget] { snapshot.budgets.filter { $0.status != .deleted } }
    func transactions() async throws -> [Transaction] { snapshot.transactions }
    func poolBalances() async throws -> [PoolBalance] {
        try snapshot.pools.map {
            PoolBalance(poolID: $0.id, kind: $0.kind, balance: try LedgerCalculator.poolBalance(poolID: $0.id, postings: snapshot.postings))
        }
    }
    func budgetBalances() async throws -> [BudgetBalance] {
        try snapshot.budgets.map {
            BudgetBalance(
                budgetID: $0.id, name: $0.name, poolID: $0.poolID,
                remaining: try LedgerCalculator.poolBalance(poolID: $0.poolID, postings: snapshot.postings)
            )
        }
    }
    func statistics(in range: LedgerDateRange) async throws -> LedgerStatistics {
        try LedgerCalculator.statistics(in: range, transactions: snapshot.transactions)
    }
}
