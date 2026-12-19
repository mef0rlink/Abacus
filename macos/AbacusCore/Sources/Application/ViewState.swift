import Foundation

/// A UI-safe error: a stable transport code plus a short, non-sensitive message.
///
/// Adapters and the domain keep their own error types; this is the only error
/// shape a view model exposes, so the UI never has to pattern-match domain cases
/// and never renders internal details (architecture §15).
public struct LedgerUserError: Error, Equatable, Sendable, Identifiable {
    /// The stable code when the failure maps to one (``LedgerErrorCode``).
    public let code: LedgerErrorCode?
    /// A short zh-Hans message safe to show in the UI.
    public let message: String

    public var id: String { code?.rawValue ?? message }

    public init(code: LedgerErrorCode?, message: String) {
        self.code = code
        self.message = message
    }

    /// Maps any thrown error to a displayable error without leaking sensitive
    /// ledger content.
    public init(_ error: any Error) {
        if let coordinator = error as? LedgerCoordinatorError {
            self.code = coordinator.errorCode
            self.message = Self.message(for: coordinator)
        } else if let ledger = error as? LedgerError {
            self.code = ledger.errorCode
            self.message = Self.message(for: ledger)
        } else if let invariant = error as? LedgerInvariantViolation {
            self.code = invariant.errorCode
            self.message = Self.message(for: invariant)
        } else if let input = error as? LedgerInputViolation {
            self.code = nil
            self.message = Self.message(for: input)
        } else if let money = error as? MoneyError {
            self.code = nil
            self.message = Self.message(for: money)
        } else if let localDate = error as? LocalDateError {
            self.code = nil
            self.message = Self.message(for: localDate)
        } else {
            self.code = nil
            self.message = "操作未完成，请重试"
        }
    }

    // MARK: - Message mapping

    private static func message(for error: LedgerCoordinatorError) -> String {
        switch error {
        case .databaseLocked:
            return "账本已锁定，请先解锁"
        case .writeBarrierActive:
            return "账本暂时不可写入，请稍后重试"
        case .sessionExpired:
            return "登录会话已过期，请重新解锁后再试"
        case .unsupportedCommand:
            return "该操作将在后续版本提供"
        case .idempotencyConflict:
            return "这笔操作已用不同内容提交过，请重新开始"
        case .stalePlan:
            return "账本已在别处更新，请重新预览后再保存"
        case .confirmationRequired:
            return "该操作会使预算超支，需要你确认"
        case .planImpactChanged:
            return "账本内容已变化，请重新预览后再保存"
        case .operationCorrupted:
            return "操作记录损坏，无法重放"
        }
    }

    private static func message(for error: LedgerError) -> String {
        switch error {
        case .invariant(let violation):
            return message(for: violation)
        case .input(let violation):
            return message(for: violation)
        }
    }

    private static func message(for violation: LedgerInvariantViolation) -> String {
        switch violation {
        case .refundExceedsOriginal:
            return "累计退款不能超过原支出金额"
        case .budgetShorteningConflictsWithLinkedExpenses:
            return "缩短预算日期会使其已关联的支出落到范围外，请先处理这些关联"
        case .transactionAmountNotPositive, .budgetIssuanceNotPositive, .allocationAmountNotPositive:
            return "金额必须大于 0"
        case .incomeWithoutAllocations:
            return "请为收入至少添加一项分配"
        case .allocationTotalMismatch:
            return "收入各分配金额之和必须等于收入总额"
        case .invalidDateRange:
            return "结束日期不能早于开始日期"
        case .settlementRecoveryInsufficient:
            return "可追回额度不足，请明确选择同源或替代来源；也可以先增加可用额度后重试"
        case .expenseOutsideBudgetRange:
            return "支出日期不在所选预算的周期内"
        default:
            return "操作与账本规则冲突，未保存"
        }
    }

    private static func message(for violation: LedgerInputViolation) -> String {
        switch violation {
        case .emptyIdentifier, .emptyName:
            return "名称或标识不能为空"
        case .amountNotPositive:
            return "金额必须大于 0"
        case .refundRequiresOriginalExpense:
            return "退款必须选择一笔原支出"
        case .unknownCategory:
            return "所选分类不存在或已删除"
        case .deletedCategory:
            return "所选分类已删除"
        case .unknownBudget:
            return "所选预算不存在"
        case .deletedBudget:
            return "所选预算已删除"
        case .duplicateCategory:
            return "同名分类已存在"
        case .duplicateBudget:
            return "预算标识重复"
        case .insufficientPoolBalance:
            return "可用余额不足"
        case .insufficientRecoverableFunds:
            return "资金已转移或耗用，请填写追回来源；来源不足时整项不会保存"
        case .trashExpired:
            return "恢复期限已满 30 天，无法恢复"
        case .unknownTrashGroup:
            return "该删除记录已清理或不属于独立恢复组"
        case .deletedExpense:
            return "原支出已删除，无法独立恢复退款"
        case .unusedSettlementRecoverySelection:
            return "该预算无需追回，请清除来源金额后重新预览"
        default:
            return "输入内容不完整，请检查后重试"
        }
    }

    private static func message(for error: MoneyError) -> String {
        switch error {
        case .invalidAmountText:
            return "金额格式不正确，最多两位小数"
        case .notPositive:
            return "金额必须大于 0"
        case .overflow:
            return "金额超出可表示范围"
        }
    }

    private static func message(for error: LocalDateError) -> String {
        _ = error
        return "日期超出支持范围"
    }
}

/// The single, exhaustive UI state for a screen.
///
/// A view model never mutates a balance optimistically: content only ever holds a
/// committed query result, and a lock replaces it with ``locked`` so a late async
/// result can be dropped (architecture §14).
public enum ViewState<Content: Sendable>: Sendable {
    case locked
    case loading
    case empty
    case content(Content)
    case error(LedgerUserError)

    public var content: Content? {
        if case .content(let value) = self { return value }
        return nil
    }

    public var error: LedgerUserError? {
        if case .error(let value) = self { return value }
        return nil
    }

    public var isLocked: Bool {
        if case .locked = self { return true }
        return false
    }

    public var isLoading: Bool {
        if case .loading = self { return true }
        return false
    }

    public var isEmpty: Bool {
        if case .empty = self { return true }
        return false
    }
}

extension ViewState: Equatable where Content: Equatable {}
