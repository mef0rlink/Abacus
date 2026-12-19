import Foundation
import Testing

@testable import AbacusCore

@Suite("P1 池 / posting / lot 基础不变量")
struct P1FundsTests {
    @Test("预算池必须绑定 budgetID，储蓄/未分配不得绑定")
    func poolKindRules() throws {
        let budgetPool = try P1.budgetPool(id: "pool-b", budgetID: "b1")
        #expect(budgetPool.kind == .budget)
        #expect(budgetPool.budgetID == "b1")

        #expect(throws: LedgerInputViolation.budgetPoolRequiresBudgetID(poolID: "pool-b")) {
            _ = try Pool(id: "pool-b", kind: .budget)
        }
        #expect(throws: LedgerInputViolation.nonBudgetPoolHasBudgetID(poolID: "pool-s", budgetID: "b1")) {
            _ = try Pool(id: "pool-s", kind: .savings, budgetID: "b1")
        }
        #expect(throws: LedgerInputViolation.nonBudgetPoolHasBudgetID(poolID: "pool-u", budgetID: "b1")) {
            _ = try Pool(id: "pool-u", kind: .unallocated, budgetID: "b1")
        }
    }

    @Test("pool id 唯一且 savings/unallocated 各只能有一个")
    func poolUniqueness() throws {
        let budgetPool = try P1.budgetPool(id: "pool-b", budgetID: "b1")
        let savings = try P1.savingsPool(id: "pool-s")
        let unallocated = try P1.unallocatedPool(id: "pool-u")
        try LedgerInvariants.validatePools([budgetPool, savings, unallocated])

        #expect(throws: LedgerInvariantViolation.duplicatePool(poolID: "pool-b")) {
            try LedgerInvariants.validatePools([budgetPool, budgetPool])
        }
        #expect(throws: LedgerInvariantViolation.duplicateSingletonPool(kind: .savings)) {
            try LedgerInvariants.validatePools([try P1.savingsPool(id: "s1"), try P1.savingsPool(id: "s2")])
        }
        #expect(throws: LedgerInvariantViolation.duplicateSingletonPool(kind: .unallocated)) {
            try LedgerInvariants.validatePools([try P1.unallocatedPool(id: "u1"), try P1.unallocatedPool(id: "u2")])
        }
    }

    @Test("posting delta 允许为 0 或负数")
    func postingDeltaMayBeZeroOrNegative() throws {
        let zero = try P1.posting(id: "p0", poolID: "pool-b", delta: .zero, date: P1.date(2026, 9, 1))
        let negative = try P1.posting(id: "p1", poolID: "pool-b", delta: Money(cents: -500), date: P1.date(2026, 9, 2))
        #expect(zero.delta == .zero)
        #expect(negative.delta.isNegative)
        #expect(try LedgerCalculator.poolBalance(poolID: "pool-b", postings: [zero, negative]) == Money(cents: -500))
    }

    @Test("lot originalAmount 必须为正")
    func lotOriginalAmountMustBePositive() {
        #expect(throws: LedgerInvariantViolation.lotOriginalAmountNotPositive(lotID: "lot-1", amount: .zero)) {
            _ = try FundLot(
                id: "lot-1",
                poolID: "pool-b",
                originalAmount: .zero,
                originOperationID: "op-1",
                issuedOn: P1.date(2026, 9, 1)
            )
        }
    }

    @Test("普通 movement 必须有 lot，deficit 必须没有 lot 且金额非零")
    func lotMovementShape() throws {
        #expect(throws: LedgerInvariantViolation.lotMovementWithoutLot(movementID: "m1", kind: .consume)) {
            _ = try LotMovement(
                id: "m1",
                lotID: nil,
                poolID: "pool-b",
                operationID: "op-1",
                kind: .consume,
                amount: Money(cents: -100),
                effectiveDate: P1.date(2026, 9, 1)
            )
        }
        #expect(throws: LedgerInvariantViolation.deficitMovementHasLot(movementID: "m2", lotID: "lot-1")) {
            _ = try LotMovement(
                id: "m2",
                lotID: "lot-1",
                poolID: "pool-b",
                operationID: "op-1",
                kind: .deficit,
                amount: Money(cents: 100),
                effectiveDate: P1.date(2026, 9, 1)
            )
        }
        #expect(throws: LedgerInvariantViolation.zeroAmountMovement(movementID: "m3", kind: .issue)) {
            _ = try LotMovement(
                id: "m3",
                lotID: "lot-1",
                poolID: "pool-b",
                operationID: "op-1",
                kind: .issue,
                amount: .zero,
                effectiveDate: P1.date(2026, 9, 1)
            )
        }
        // A deficit movement without a lot and with a non-zero amount is valid.
        let deficit = try LotMovement(
            id: "m4",
            lotID: nil,
            poolID: "pool-b",
            operationID: "op-1",
            kind: .deficit,
            amount: Money(cents: 500),
            effectiveDate: P1.date(2026, 9, 1)
        )
        #expect(deficit.lotID == nil)
        #expect(deficit.kind.isDeficit)
    }

    @Test("派生的负数余额被抓出：lot remaining 与 savings/unallocated")
    func derivedNegativeBalancesDetected() throws {
        let budgetPool = try P1.budgetPool(id: "pool-b", budgetID: "b1")
        let savings = try P1.savingsPool(id: "pool-s")
        let lots = [
            try FundLot(
                id: "lot-1",
                poolID: "pool-b",
                originalAmount: Money(cents: 1_000),
                originOperationID: "op-1",
                issuedOn: P1.date(2026, 9, 1)
            ),
        ]
        let overspent = [
            try LotMovement(
                id: "m0",
                lotID: "lot-1",
                poolID: "pool-b",
                operationID: "op-1",
                kind: .issue,
                amount: Money(cents: 1_000),
                effectiveDate: P1.date(2026, 9, 1)
            ),
            try LotMovement(
                id: "m1",
                lotID: "lot-1",
                poolID: "pool-b",
                operationID: "op-1",
                kind: .consume,
                amount: Money(cents: -1_500),
                effectiveDate: P1.date(2026, 9, 2)
            ),
        ]
        #expect(throws: LedgerInvariantViolation.lotRemainingNegative(
            lotID: "lot-1",
            remaining: Money(cents: -500)
        )) {
            try LedgerInvariants.validateDerivedBalances(
                pools: [budgetPool],
                postings: [],
                lots: lots,
                movements: overspent
            )
        }

        let savingsNegative = [
            try P1.posting(id: "p1", poolID: "pool-s", delta: Money(cents: -100), date: P1.date(2026, 9, 2)),
        ]
        #expect(throws: LedgerInvariantViolation.savingsPoolNegative(
            poolID: "pool-s",
            balance: Money(cents: -100)
        )) {
            try LedgerInvariants.validateDerivedBalances(
                pools: [savings],
                postings: savingsNegative,
                lots: [],
                movements: []
            )
        }
    }

    @Test("预算池允许负余额（已确认超支）")
    func budgetPoolMayGoNegative() throws {
        let budgetPool = try P1.budgetPool(id: "pool-b", budgetID: "b1")
        let postings = [
            try P1.posting(id: "p1", poolID: "pool-b", delta: Money(cents: -3_000), date: P1.date(2026, 9, 2)),
        ]
        try LedgerInvariants.validateDerivedBalances(
            pools: [budgetPool],
            postings: postings,
            lots: [],
            movements: []
        )
    }

    @Test("来源守恒：pool balance = lot balance − outstanding deficit")
    func poolLotConsistency() throws {
        let budgetPool = try P1.budgetPool(id: "pool-b", budgetID: "b1")
        let lot = try FundLot(
            id: "lot-1",
            poolID: "pool-b",
            originalAmount: Money(cents: 1_000),
            originOperationID: "op-1",
            issuedOn: P1.date(2026, 9, 1)
        )
        let issue = try LotMovement(
            id: "m1",
            lotID: "lot-1",
            poolID: "pool-b",
            operationID: "op-1",
            kind: .issue,
            amount: Money(cents: 1_000),
            effectiveDate: P1.date(2026, 9, 1)
        )
        let deficit = try LotMovement(
            id: "m2",
            lotID: nil,
            poolID: "pool-b",
            operationID: "op-2",
            kind: .deficit,
            amount: Money(cents: 400),
            effectiveDate: P1.date(2026, 9, 2)
        )
        // Consistent: posting balance 600 = lot 1000 − deficit 400.
        let consistentPostings = [
            try P1.posting(id: "p1", poolID: "pool-b", delta: Money(cents: 600), date: P1.date(2026, 9, 1)),
        ]
        try LedgerInvariants.validatePoolLotConsistency(
            pools: [budgetPool],
            postings: consistentPostings,
            lots: [lot],
            movements: [issue, deficit]
        )

        // Inconsistent: posting balance says 1000 but provenance says 600.
        let inconsistentPostings = [
            try P1.posting(id: "p1", poolID: "pool-b", delta: Money(cents: 1_000), date: P1.date(2026, 9, 1)),
        ]
        #expect(throws: LedgerInvariantViolation.poolLotMismatch(
            poolID: "pool-b",
            postingBalance: Money(cents: 1_000),
            lotBalance: Money(cents: 1_000),
            deficit: Money(cents: 400)
        )) {
            try LedgerInvariants.validatePoolLotConsistency(
                pools: [budgetPool],
                postings: inconsistentPostings,
                lots: [lot],
                movements: [issue, deficit]
            )
        }
    }

    @Test("转移不得把来源池扣成负数")
    func transferSourceMustStayNonNegative() throws {
        let savings = try P1.savingsPool(id: "pool-s")
        try LedgerInvariants.validateTransferSource(
            source: savings,
            currentBalance: Money(cents: 1_000),
            amount: Money(cents: 1_000)
        )
        #expect(throws: LedgerInputViolation.insufficientPoolBalance(
            poolID: "pool-s",
            balance: Money(cents: 1_000),
            requested: Money(cents: 1_001)
        )) {
            try LedgerInvariants.validateTransferSource(
                source: savings,
                currentBalance: Money(cents: 1_000),
                amount: Money(cents: 1_001)
            )
        }
    }
}
