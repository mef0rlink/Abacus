import Foundation
import Testing

@testable import AbacusCore

@Suite("P1 ChangePlan / ImpactPlanner 骨架")
struct P1ImpactPlannerTests {
    private func snapshot(revision: Int64 = 5) throws -> LedgerSnapshot {
        let budget = try P1.budget(
            id: "b1",
            name: "预算",
            poolID: "pool-b",
            start: P1.date(2026, 9, 1),
            end: P1.date(2026, 9, 30)
        )
        let pools = [
            try P1.budgetPool(id: "pool-b", budgetID: "b1"),
            try P1.savingsPool(),
            try P1.unallocatedPool(),
        ]
        let postings = [
            try P1.posting(id: "seed", poolID: "pool-b", delta: Money(cents: 50_000), date: P1.date(2026, 9, 1)),
            try P1.posting(id: "seed-s", poolID: "pool-savings", delta: Money(cents: 20_000), date: P1.date(2026, 9, 1)),
        ]
        return try P1.provenanced(
            LedgerSnapshot(
                revision: LedgerRevision(revision),
                pools: pools,
                budgets: [budget],
                // The planner now freezes the *current* category facts, so the
                // snapshot must carry the definition the commands reference.
                categories: [try CategoryDefinition(id: "c", name: "x")],
                postings: postings
            )
        )
    }

    @Test("同一命令指纹稳定，金额或日期变化会产生不同指纹")
    func fingerprintsAreStable() {
        let day = P1.date(2026, 9, 22)
        let a = ExpenseCommand(id: "e1", amount: Money(cents: 3_800), occurredAt: P1.instant(on: day), recordedAt: P1.instant(on: day))
        let b = ExpenseCommand(id: "e1", amount: Money(cents: 3_800), occurredAt: P1.instant(on: day), recordedAt: P1.instant(on: day))
        let c = ExpenseCommand(id: "e1", amount: Money(cents: 3_801), occurredAt: P1.instant(on: day), recordedAt: P1.instant(on: day))
        #expect(ImpactPlanner.commandFingerprint(.recordExpense(a)) == ImpactPlanner.commandFingerprint(.recordExpense(b)))
        #expect(ImpactPlanner.commandFingerprint(.recordExpense(a)) != ImpactPlanner.commandFingerprint(.recordExpense(c)))
    }

    @Test("字段值含分隔符不会与其它命令碰撞（长度前缀编码）")
    func fingerprintResistsSeparatorCollisions() {
        let day = P1.date(2026, 9, 22)
        // A naive `|` join maps both commands to the same string:
        //   category.name "x"   + note "y|z"
        //   category.name "x|y" + note "z"
        let pipedName = ExpenseCommand(
            id: "e1",
            amount: Money(cents: 3_800),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            category: CategorySnapshot(categoryID: "c", name: "x"),
            note: "y|z"
        )
        let pipedCategory = ExpenseCommand(
            id: "e1",
            amount: Money(cents: 3_800),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            category: CategorySnapshot(categoryID: "c", name: "x|y"),
            note: "z"
        )
        #expect(
            ImpactPlanner.commandFingerprint(.recordExpense(pipedName))
                != ImpactPlanner.commandFingerprint(.recordExpense(pipedCategory))
        )

        // A comma inside one budget id must not look like two budget ids.
        let oneBudget = ExpenseCommand(
            id: "e1",
            amount: Money(cents: 3_800),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            budgetIDs: ["a,b"]
        )
        let twoBudgets = ExpenseCommand(
            id: "e1",
            amount: Money(cents: 3_800),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            budgetIDs: ["a", "b"]
        )
        #expect(
            ImpactPlanner.commandFingerprint(.recordExpense(oneBudget))
                != ImpactPlanner.commandFingerprint(.recordExpense(twoBudgets))
        )
    }

    @Test("planID 使用完整指纹，不同命令不会因截断撞 ID")
    func planIDKeepsFullFingerprint() throws {
        let day = P1.date(2026, 9, 22)
        let a = ExpenseCommand(
            id: "e1",
            amount: Money(cents: 3_800),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            category: CategorySnapshot(categoryID: "c", name: "x"),
            note: "y|z"
        )
        let b = ExpenseCommand(
            id: "e1",
            amount: Money(cents: 3_800),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            category: CategorySnapshot(categoryID: "c", name: "x|y"),
            note: "z"
        )
        let planA = try ImpactPlanner.prepare(command: .recordExpense(a), snapshot: try snapshot())
        let planB = try ImpactPlanner.prepare(command: .recordExpense(b), snapshot: try snapshot())
        #expect(planA.planID != planB.planID)
        #expect(planA.planID.hasSuffix(planA.commandFingerprint))
        #expect(planB.planID.hasSuffix(planB.commandFingerprint))

        // Same command + same revision is deterministic and idempotent.
        let planA2 = try ImpactPlanner.prepare(command: .recordExpense(a), snapshot: try snapshot())
        #expect(planA.planID == planA2.planID)
    }

    @Test("退款影响范围覆盖原支出日与到账日（含跨月）")
    func refundAffectedRangeCoversBothDates() throws {
        let budget = try P1.budget(
            id: "b1",
            name: "预算",
            poolID: "pool-b",
            start: P1.date(2026, 8, 1),
            end: P1.date(2026, 9, 30)
        )
        let pool = try P1.budgetPool(id: "pool-b", budgetID: "b1")
        let original = try P1.expense(id: "e-aug", Money(cents: 30_000), on: P1.date(2026, 8, 20))
        let link = try ExpenseBudgetLink(
            expenseID: "e-aug",
            budgetID: "b1",
            deductedAmount: Money(cents: 30_000)
        )
        let provenance = try P1.issuedAndConsumedProvenance(
            poolID: "pool-b",
            expenseID: "e-aug",
            amount: Money(cents: 30_000),
            issuedOn: P1.date(2026, 8, 1),
            consumedOn: P1.date(2026, 8, 20)
        )
        let snapshot = LedgerSnapshot(
            revision: LedgerRevision(1),
            pools: [pool],
            budgets: [budget],
            transactions: [original],
            expenseBudgetLinks: [link],
            postings: provenance.postings,
            lots: provenance.lots,
            movements: provenance.movements
        )

        // Cross-month arrival: August expense, September refund.
        let crossMonth = RefundCommand(
            id: "r-sep",
            amount: Money(cents: 10_000),
            occurredAt: P1.instant(on: P1.date(2026, 9, 10)),
            recordedAt: P1.instant(on: P1.date(2026, 9, 10)),
            originalExpenseID: "e-aug"
        )
        let crossPlan = try ImpactPlanner.prepare(command: .recordRefund(crossMonth), snapshot: snapshot)
        #expect(crossPlan.affectedStatisticsRange == (try P1.range(P1.date(2026, 8, 20), P1.date(2026, 9, 10))))
        let range = try #require(crossPlan.affectedStatisticsRange)
        #expect(range.contains(P1.date(2026, 8, 20)))
        #expect(range.contains(P1.date(2026, 9, 10)))

        // A later same-month arrival still spans both dates.
        let sameMonth = RefundCommand(
            id: "r-aug",
            amount: Money(cents: 5_000),
            occurredAt: P1.instant(on: P1.date(2026, 8, 25)),
            recordedAt: P1.instant(on: P1.date(2026, 8, 25)),
            originalExpenseID: "e-aug"
        )
        let sameMonthPlan = try ImpactPlanner.prepare(command: .recordRefund(sameMonth), snapshot: snapshot)
        #expect(sameMonthPlan.affectedStatisticsRange == (try P1.range(P1.date(2026, 8, 20), P1.date(2026, 8, 25))))

        // Same-day arrival collapses to that day.
        let sameDay = RefundCommand(
            id: "r-same",
            amount: Money(cents: 5_000),
            occurredAt: P1.instant(on: P1.date(2026, 8, 20)),
            recordedAt: P1.instant(on: P1.date(2026, 8, 20)),
            originalExpenseID: "e-aug"
        )
        let sameDayPlan = try ImpactPlanner.prepare(command: .recordRefund(sameDay), snapshot: snapshot)
        #expect(sameDayPlan.affectedStatisticsRange == (try P1.dayRange(P1.date(2026, 8, 20))))
    }

    @Test("planID 与 expectedRevision 来自快照，计划不改写版本")
    func planCarriesExpectedRevision() throws {
        let day = P1.date(2026, 9, 22)
        let command = ExpenseCommand(
            id: "e1",
            amount: Money(cents: 3_800),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            budgetIDs: ["b1"]
        )
        let plan = try ImpactPlanner.prepare(command: .recordExpense(command), snapshot: try snapshot(revision: 9))
        #expect(plan.expectedRevision == LedgerRevision(9))
        #expect(plan.planID.hasPrefix("plan-9-"))
        #expect(plan.planID == plan.planID) // deterministic value
    }

    @Test("重复关联、未知预算、未知原支出都抛出类型化错误")
    func plannerRejectsBadLinks() throws {
        let day = P1.date(2026, 9, 22)
        let duplicate = ExpenseCommand(
            id: "e1",
            amount: Money(cents: 3_800),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            budgetIDs: ["b1", "b1"]
        )
        #expect(throws: LedgerInvariantViolation.duplicateBudgetLink(expenseID: "e1", budgetID: "b1")) {
            try ImpactPlanner.prepare(command: .recordExpense(duplicate), snapshot: try snapshot())
        }

        let unknownBudget = ExpenseCommand(
            id: "e1",
            amount: Money(cents: 3_800),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            budgetIDs: ["nope"]
        )
        #expect(throws: LedgerInputViolation.unknownBudget(budgetID: "nope")) {
            try ImpactPlanner.prepare(command: .recordExpense(unknownBudget), snapshot: try snapshot())
        }

        let refund = RefundCommand(
            id: "r1",
            amount: Money(cents: 100),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            originalExpenseID: "missing"
        )
        #expect(throws: LedgerInputViolation.unknownExpense(expenseID: "missing")) {
            try ImpactPlanner.prepare(command: .recordRefund(refund), snapshot: try snapshot())
        }
    }

    @Test("支出日期在预算范围外时拒绝关联")
    func plannerRejectsOutOfRangeBudget() throws {
        let day = P1.date(2026, 10, 5)
        let command = ExpenseCommand(
            id: "e1",
            amount: Money(cents: 3_800),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            budgetIDs: ["b1"]
        )
        #expect(throws: LedgerInvariantViolation.expenseOutsideBudgetRange(
            expenseID: "e1",
            budgetID: "b1",
            date: day,
            start: P1.date(2026, 9, 1),
            end: P1.date(2026, 9, 30)
        )) {
            try ImpactPlanner.prepare(command: .recordExpense(command), snapshot: try snapshot())
        }
    }

    @Test("收入拆分不匹配与转移透支都在 prepare 阶段失败")
    func plannerRejectsBadIncomeAndTransfer() throws {
        let day = P1.date(2026, 9, 22)
        let badIncome = IncomeCommand(
            id: "i1",
            amount: Money(cents: 10_000),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            allocations: [IncomeAllocationTarget(poolID: "pool-savings", amount: Money(cents: 9_000))]
        )
        #expect(throws: LedgerInvariantViolation.allocationTotalMismatch(
            income: Money(cents: 10_000),
            allocated: Money(cents: 9_000)
        )) {
            try ImpactPlanner.prepare(command: .recordIncome(badIncome), snapshot: try snapshot())
        }

        let overdraftingTransfer = TransferCommand(
            id: "t1",
            amount: Money(cents: 999_999),
            occurredAt: P1.instant(on: day),
            recordedAt: P1.instant(on: day),
            sourcePoolID: "pool-savings",
            destinationPoolID: "pool-b"
        )
        #expect(throws: LedgerInputViolation.insufficientPoolBalance(
            poolID: "pool-savings",
            balance: Money(cents: 20_000),
            requested: Money(cents: 999_999)
        )) {
            try ImpactPlanner.prepare(command: .transfer(overdraftingTransfer), snapshot: try snapshot())
        }
    }

    @Test("LedgerError 映射到稳定错误码")
    func ledgerErrorCodes() {
        let error = LedgerError.invariant(.refundExceedsOriginal(
            refunded: Money(cents: 101),
            original: Money(cents: 100)
        ))
        #expect(error.errorCode == .refundExceedsExpense)
        #expect(LedgerError.input(.unknownPool(poolID: "x")).errorCode == nil)
        #expect(!error.description.isEmpty)
    }

    @Test("转移 occurredAt 越界时抛类型化日期错误而非 trap")
    func plannerRejectsOutOfRangeTransferDate() throws {
        var beyond = DateComponents()
        beyond.year = 10_000
        beyond.month = 1
        beyond.day = 1
        let bad = try #require(LedgerTimeZone.calendar.date(from: beyond))

        let command = TransferCommand(
            id: "t1",
            amount: Money(cents: 1_000),
            occurredAt: bad,
            recordedAt: P1.instant(on: P1.date(2026, 9, 22)),
            sourcePoolID: "pool-savings",
            destinationPoolID: "pool-b"
        )
        #expect(throws: LocalDateError.outOfSupportedRange(year: 10_000, month: 1, day: 1)) {
            try ImpactPlanner.prepare(command: .transfer(command), snapshot: try snapshot())
        }
    }
}
