import Foundation
import Testing

@testable import AbacusCore

@Suite("P0 基础不变量")
struct LedgerInvariantTests {
    @Test("交易金额必须为正，0 与负数报错")
    func transactionAmountMustBePositive() throws {
        try LedgerInvariants.validateTransactionAmount(Money(cents: 1))
        #expect(throws: LedgerInvariantViolation.transactionAmountNotPositive(Money.zero)) {
            try LedgerInvariants.validateTransactionAmount(Money.zero)
        }
        #expect(throws: LedgerInvariantViolation.transactionAmountNotPositive(Money(cents: -1))) {
            try LedgerInvariants.validateTransactionAmount(Money(cents: -1))
        }
    }

    @Test("收入拆分总和必须等于收入额")
    func incomeAllocationTotalMustMatch() throws {
        try LedgerInvariants.validateIncomeAllocations(
            income: Money(cents: 1_000_000),
            allocations: [Money(cents: 300_000), Money(cents: 200_000), Money(cents: 500_000)]
        )

        #expect(throws: LedgerInvariantViolation.allocationTotalMismatch(
            income: Money(cents: 1_000_000),
            allocated: Money(cents: 900_000)
        )) {
            try LedgerInvariants.validateIncomeAllocations(
                income: Money(cents: 1_000_000),
                allocations: [Money(cents: 300_000), Money(cents: 200_000), Money(cents: 400_000)]
            )
        }
    }

    @Test("收入必须有分配且每份为正")
    func incomeAllocationSlices() {
        #expect(throws: LedgerInvariantViolation.incomeWithoutAllocations(income: Money(cents: 100))) {
            try LedgerInvariants.validateIncomeAllocations(income: Money(cents: 100), allocations: [])
        }
        #expect(throws: LedgerInvariantViolation.allocationAmountNotPositive(Money.zero)) {
            try LedgerInvariants.validateIncomeAllocations(
                income: Money(cents: 100),
                allocations: [Money(cents: 100), Money.zero]
            )
        }
    }

    @Test("累计退款不得超过原支出")
    func refundMustNotExceedOriginal() throws {
        try LedgerInvariants.validateCumulativeRefund(
            refunded: Money(cents: 100),
            original: Money(cents: 300)
        )
        try LedgerInvariants.validateCumulativeRefund(
            refunded: Money(cents: 300),
            original: Money(cents: 300)
        )
        #expect(throws: LedgerInvariantViolation.refundExceedsOriginal(
            refunded: Money(cents: 301),
            original: Money(cents: 300)
        )) {
            try LedgerInvariants.validateCumulativeRefund(
                refunded: Money(cents: 301),
                original: Money(cents: 300)
            )
        }
    }

    @Test("余额与 delta 允许为 0 或负数")
    func balanceMayBeZeroOrNegative() {
        #expect(LedgerInvariants.allowsZeroOrNegativeBalance(Money.zero))
        #expect(LedgerInvariants.allowsZeroOrNegativeBalance(Money(cents: -3_000)))
    }
}
