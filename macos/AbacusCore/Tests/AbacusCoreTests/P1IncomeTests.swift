import Foundation
import Testing

@testable import AbacusCore

@Suite("P1 收入拆分与分配")
struct P1IncomeTests {
    @Test("每份分配必须为正")
    func allocationSliceMustBePositive() {
        #expect(throws: LedgerError.invariant(.allocationAmountNotPositive(.zero))) {
            _ = try IncomeAllocation(incomeID: "i1", poolID: "pool-s", amount: .zero)
        }
        #expect(throws: LedgerError.invariant(.allocationAmountNotPositive(Money(cents: -1)))) {
            _ = try IncomeAllocation(incomeID: "i1", poolID: "pool-s", amount: Money(cents: -1))
        }
    }

    @Test("各份之和必须等于收入额")
    func slicesMustSumToIncome() throws {
        let pools = [try P1.budgetPool(id: "pool-b", budgetID: "b1"), try P1.savingsPool(), try P1.unallocatedPool()]
        let allocations = [
            try IncomeAllocation(incomeID: "i1", poolID: "pool-b", amount: Money(cents: 300_000)),
            try IncomeAllocation(incomeID: "i1", poolID: "pool-savings", amount: Money(cents: 200_000)),
            try IncomeAllocation(incomeID: "i1", poolID: "pool-unallocated", amount: Money(cents: 500_000)),
        ]
        try LedgerInvariants.validateAllocations(
            income: Money(cents: 1_000_000),
            allocations: allocations,
            pools: pools
        )

        #expect(throws: LedgerInvariantViolation.allocationTotalMismatch(
            income: Money(cents: 1_000_000),
            allocated: Money(cents: 900_000)
        )) {
            let short = [
                try IncomeAllocation(incomeID: "i1", poolID: "pool-b", amount: Money(cents: 300_000)),
                try IncomeAllocation(incomeID: "i1", poolID: "pool-savings", amount: Money(cents: 200_000)),
                try IncomeAllocation(incomeID: "i1", poolID: "pool-unallocated", amount: Money(cents: 400_000)),
            ]
            try LedgerInvariants.validateAllocations(
                income: Money(cents: 1_000_000),
                allocations: short,
                pools: pools
            )
        }
    }

    @Test("收入必须有分配且目标池必须存在")
    func allocationsNeedSlicesAndKnownPools() throws {
        let pools = [try P1.savingsPool()]
        #expect(throws: LedgerInvariantViolation.incomeWithoutAllocations(income: Money(cents: 100))) {
            try LedgerInvariants.validateAllocations(
                income: Money(cents: 100),
                allocations: [],
                pools: pools
            )
        }
        let unknown = [try IncomeAllocation(incomeID: "i1", poolID: "pool-missing", amount: Money(cents: 100))]
        #expect(throws: LedgerInputViolation.unknownPool(poolID: "pool-missing")) {
            try LedgerInvariants.validateAllocations(
                income: Money(cents: 100),
                allocations: unknown,
                pools: pools
            )
        }
    }

    @Test("收入本身不自动增加任何预算")
    func incomeIsNotAutomaticallyBudgeted() throws {
        let pools = [try P1.budgetPool(id: "pool-b", budgetID: "b1"), try P1.unallocatedPool()]
        let snapshot = LedgerSnapshot(revision: LedgerRevision(7), pools: pools)
        let command = IncomeCommand(
            id: "i1",
            amount: Money(cents: 1_000_000),
            occurredAt: P1.instant(on: P1.date(2026, 9, 1)),
            recordedAt: P1.instant(on: P1.date(2026, 9, 1)),
            allocations: [
                IncomeAllocationTarget(poolID: "pool-b", amount: Money(cents: 1_000_000)),
            ]
        )
        let plan = try ImpactPlanner.prepare(command: .recordIncome(command), snapshot: snapshot)
        #expect(plan.expectedRevision == LedgerRevision(7))
        #expect(plan.postings == [
            PlannedPosting(poolID: "pool-b", delta: Money(cents: 1_000_000), effectiveDate: P1.date(2026, 9, 1)),
        ])
        #expect(plan.transactions.count == 1)
        #expect(plan.transactions.first?.type == .income)
        #expect(plan.requiresUserConfirmation == false)
        #expect(plan.recoverableCandidates.isEmpty)
        #expect(plan.alternativeSources.isEmpty)
    }

    @Test("资金转移不计收支，也不产生统计事实")
    func transferIsNotIncome() throws {
        let pools = [try P1.savingsPool(), try P1.unallocatedPool()]
        let postings = [
            try P1.posting(id: "p1", poolID: "pool-savings", delta: Money(cents: 500_000), date: P1.date(2026, 9, 1)),
        ]
        let snapshot = try P1.provenanced(
            LedgerSnapshot(revision: LedgerRevision(3), pools: pools, postings: postings)
        )
        let command = TransferCommand(
            id: "t1",
            amount: Money(cents: 100_000),
            occurredAt: P1.instant(on: P1.date(2026, 9, 20)),
            recordedAt: P1.instant(on: P1.date(2026, 9, 20)),
            sourcePoolID: "pool-savings",
            destinationPoolID: "pool-unallocated"
        )
        let plan = try ImpactPlanner.prepare(command: .transfer(command), snapshot: snapshot)
        #expect(plan.transactions.isEmpty)
        #expect(plan.affectedStatisticsRange == nil)
        #expect(plan.expenseBudgetLinks.isEmpty)
        #expect(plan.postings == [
            PlannedPosting(poolID: "pool-savings", delta: Money(cents: -100_000), effectiveDate: P1.date(2026, 9, 20)),
            PlannedPosting(poolID: "pool-unallocated", delta: Money(cents: 100_000), effectiveDate: P1.date(2026, 9, 20)),
        ])
        // P1 stops at the statistics boundary: FIFO lots/movements, deficits,
        // multi-hop protection and alternative sources are P4 and stay empty.
        #expect(plan.recoverableCandidates.isEmpty)
        #expect(plan.alternativeSources.isEmpty)
        #expect(!plan.requiresUserConfirmation)
        // A ledger that only ever received this transfer reports no income.
        let stats = try LedgerCalculator.statistics(
            in: try P1.range(P1.date(2026, 9, 1), P1.date(2026, 9, 30)),
            transactions: plan.transactions
        )
        #expect(stats.income == .zero)
        #expect(stats.net == .zero)
    }
}
