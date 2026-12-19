import Foundation
import Testing

@testable import AbacusCore

@Suite("P1 LedgerCalculator 基础")
struct P1LedgerCalculatorTests {
    @Test("pool balance = SUM(postings.delta)")
    func poolBalanceIsPostingSum() throws {
        let postings = [
            try P1.posting(id: "p1", poolID: "pool-b", delta: Money(cents: 8_000), date: P1.date(2026, 9, 1)),
            try P1.posting(id: "p2", poolID: "pool-b", delta: Money(cents: -3_800), date: P1.date(2026, 9, 2)),
            try P1.posting(id: "p3", poolID: "pool-other", delta: Money(cents: 999), date: P1.date(2026, 9, 2)),
        ]
        #expect(try LedgerCalculator.poolBalance(poolID: "pool-b", postings: postings) == Money(cents: 4_200))
        #expect(try LedgerCalculator.budgetRemaining(poolID: "pool-b", postings: postings) == Money(cents: 4_200))
        #expect(try LedgerCalculator.poolBalance(poolID: "pool-missing", postings: postings) == .zero)
    }

    @Test("lot remaining = SUM(movements.amount) 且余额来自 lots − deficit")
    func lotDerivedBalances() throws {
        let lots = [
            try FundLot(
                id: "lot-1",
                poolID: "pool-b",
                originalAmount: Money(cents: 10_000),
                originOperationID: "op-1",
                issuedOn: P1.date(2026, 9, 1)
            ),
            try FundLot(
                id: "lot-2",
                poolID: "pool-b",
                originalAmount: Money(cents: 2_000),
                originOperationID: "op-2",
                issuedOn: P1.date(2026, 9, 2)
            ),
        ]
        let movements = [
            try LotMovement(
                id: "m1",
                lotID: "lot-1",
                poolID: "pool-b",
                operationID: "op-1",
                kind: .issue,
                amount: Money(cents: 10_000),
                effectiveDate: P1.date(2026, 9, 1)
            ),
            try LotMovement(
                id: "m2",
                lotID: "lot-1",
                poolID: "pool-b",
                operationID: "op-3",
                kind: .consume,
                amount: Money(cents: -4_000),
                effectiveDate: P1.date(2026, 9, 3)
            ),
            try LotMovement(
                id: "m3",
                lotID: "lot-2",
                poolID: "pool-b",
                operationID: "op-2",
                kind: .issue,
                amount: Money(cents: 2_000),
                effectiveDate: P1.date(2026, 9, 2)
            ),
            try LotMovement(
                id: "m4",
                lotID: nil,
                poolID: "pool-b",
                operationID: "op-4",
                kind: .deficit,
                amount: Money(cents: 500),
                effectiveDate: P1.date(2026, 9, 4)
            ),
        ]
        #expect(try LedgerCalculator.lotRemaining(lotID: "lot-1", movements: movements) == Money(cents: 6_000))
        #expect(try LedgerCalculator.lotBalance(poolID: "pool-b", lots: lots, movements: movements) == Money(cents: 8_000))
        #expect(try LedgerCalculator.outstandingDeficit(poolID: "pool-b", movements: movements) == Money(cents: 500))
    }

    @Test("统计按归属日：收入、支出、退款到账")
    func statisticsAttribution() throws {
        let expense = try P1.expense(id: "e1", Money(cents: 30_000), on: P1.date(2026, 8, 20))
        let refund = try P1.refund(id: "r1", Money(cents: 10_000), on: P1.date(2026, 9, 10), original: expense)
        let income = try P1.income(id: "i1", Money(cents: 50_000), on: P1.date(2026, 9, 5))

        let august = try P1.range(P1.date(2026, 8, 1), P1.date(2026, 8, 31))
        let augustStats = try LedgerCalculator.statistics(in: august, transactions: [expense, refund, income])
        #expect(augustStats.expense == Money(cents: 20_000)) // 300 − 100 attributed back
        #expect(augustStats.refundReceived == .zero)
        #expect(augustStats.income == .zero)

        let september = try P1.range(P1.date(2026, 9, 1), P1.date(2026, 9, 30))
        let septemberStats = try LedgerCalculator.statistics(in: september, transactions: [expense, refund, income])
        // September shows the arrival record but does not treat it as income or
        // as a negative expense.
        #expect(septemberStats.expense == .zero)
        #expect(septemberStats.income == Money(cents: 50_000))
        #expect(septemberStats.refundReceived == Money(cents: 10_000))
        #expect(septemberStats.net == Money(cents: 50_000))
    }

    @Test("软删除交易不参与任何统计")
    func deletedFactsAreExcluded() throws {
        let at = P1.instant(on: P1.date(2026, 9, 5))
        let deletedIncome = try Transaction(
            id: "i1",
            type: .income,
            amount: Money(cents: 50_000),
            occurredAt: at,
            recordedAt: at,
            deletedAt: at
        )
        let range = try P1.range(P1.date(2026, 9, 1), P1.date(2026, 9, 30))
        let stats = try LedgerCalculator.statistics(in: range, transactions: [deletedIncome])
        #expect(stats.income == .zero)
        #expect(stats.net == .zero)
    }

    @Test("累计退款越界时统计抛出而不会算出负支出")
    func statisticsRejectsOverRefundedData() throws {
        let expense = try P1.expense(id: "e1", Money(cents: 10_000), on: P1.date(2026, 8, 20))
        let refund = try Transaction(
            id: "r1",
            type: .refund,
            amount: Money(cents: 10_001),
            occurredAt: P1.instant(on: P1.date(2026, 9, 10)),
            recordedAt: P1.instant(on: P1.date(2026, 9, 10)),
            originalExpenseID: expense.id
        )
        let range = try P1.range(P1.date(2026, 8, 1), P1.date(2026, 8, 31))
        #expect(throws: LedgerInvariantViolation.refundExceedsOriginal(
            refunded: Money(cents: 10_001),
            original: Money(cents: 10_000)
        )) {
            _ = try LedgerCalculator.statistics(in: range, transactions: [expense, refund])
        }
    }
}
