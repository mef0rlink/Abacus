import Foundation
import Testing

@testable import AbacusCore

@Suite("P1 交易与分类快照")
struct P1TransactionTests {
    @Test("分类快照冻结当时名称，未分类回退到 未分类")
    func categorySnapshotFreezesName() throws {
        let definition = try CategoryDefinition(id: "cat-food", name: "餐饮")
        let snapshot = definition.snapshot()
        #expect(snapshot.categoryID == "cat-food")
        #expect(snapshot.name == "餐饮")
        #expect(snapshot.displayName == "餐饮")
        #expect(CategorySnapshot.uncategorized.displayName == "未分类")
        #expect(CategorySnapshot.uncategorized.categoryID == nil)
    }

    @Test("分类改名不改变已固化快照（值语义）")
    func renamingCategoryDoesNotRewriteSnapshot() throws {
        var definition = try CategoryDefinition(id: "cat-food", name: "餐饮")
        let frozen = definition.snapshot()
        definition.name = "外出就餐"
        #expect(frozen.name == "餐饮")
        #expect(definition.snapshot().name == "外出就餐")
    }

    @Test("分类定义拒绝空名与空 ID")
    func categoryDefinitionValidation() {
        #expect(throws: LedgerInputViolation.emptyIdentifier(field: "category.id")) {
            _ = try CategoryDefinition(id: "", name: "餐饮")
        }
        #expect(throws: LedgerInputViolation.emptyName(field: "category.name")) {
            _ = try CategoryDefinition(id: "cat-food", name: "   ")
        }
    }

    @Test("交易金额必须为正、ID 不能为空")
    func transactionValidation() {
        let at = P1.instant(on: P1.date(2026, 9, 22))
        #expect(throws: LedgerInputViolation.amountNotPositive(field: "transaction.amount", value: .zero)) {
            _ = try Transaction(id: "t1", type: .expense, amount: .zero, occurredAt: at, recordedAt: at)
        }
        #expect(throws: LedgerInputViolation.emptyIdentifier(field: "transaction.id")) {
            _ = try Transaction(id: "", type: .expense, amount: Money(cents: 1), occurredAt: at, recordedAt: at)
        }
    }

    @Test("退款必须引用原支出，非退款不得引用")
    func refundLinkRules() throws {
        let at = P1.instant(on: P1.date(2026, 9, 22))
        #expect(throws: LedgerInputViolation.refundRequiresOriginalExpense) {
            _ = try Transaction(id: "r1", type: .refund, amount: Money(cents: 100), occurredAt: at, recordedAt: at)
        }
        #expect(throws: LedgerInputViolation.nonRefundHasOriginalExpense(type: .expense)) {
            _ = try Transaction(
                id: "e1",
                type: .expense,
                amount: Money(cents: 100),
                occurredAt: at,
                recordedAt: at,
                originalExpenseID: "e0"
            )
        }
        let refund = try Transaction(
            id: "r1",
            type: .refund,
            amount: Money(cents: 100),
            occurredAt: at,
            recordedAt: at,
            originalExpenseID: "e1"
        )
        #expect(refund.originalExpenseID == "e1")
        #expect(refund.isLive)
    }

    @Test("软删除交易不再参与统计")
    func deletedTransactionIsNotLive() throws {
        let at = P1.instant(on: P1.date(2026, 9, 22))
        let deleted = try Transaction(
            id: "e1",
            type: .expense,
            amount: Money(cents: 100),
            occurredAt: at,
            recordedAt: at,
            deletedAt: at
        )
        #expect(!deleted.isLive)
        #expect(TransactionType.allCases == [.expense, .income, .refund])
    }

    @Test("交易 accountingDate 固定 Asia/Shanghai，越界 occurredAt 抛类型化错误")
    func accountingDateIsFixedToLedgerTimeZone() throws {
        var utc = Calendar(identifier: .gregorian)
        utc.timeZone = TimeZone(identifier: "UTC")!
        // 2026-08-31 16:30 UTC is 2026-09-01 00:30 in Asia/Shanghai.
        let occurred = utc.date(from: DateComponents(year: 2026, month: 8, day: 31, hour: 16, minute: 30))!
        let transaction = try Transaction(
            id: "t1",
            type: .expense,
            amount: Money(cents: 100),
            occurredAt: occurred,
            recordedAt: occurred
        )
        #expect(transaction.accountingDate == P1.date(2026, 9, 1))

        var beyond = DateComponents()
        beyond.year = 10_000
        beyond.month = 1
        beyond.day = 1
        let bad = try #require(LedgerTimeZone.calendar.date(from: beyond))
        #expect(throws: LocalDateError.outOfSupportedRange(year: 10_000, month: 1, day: 1)) {
            _ = try Transaction(
                id: "t2",
                type: .expense,
                amount: Money(cents: 100),
                occurredAt: bad,
                recordedAt: bad
            )
        }
    }
}
