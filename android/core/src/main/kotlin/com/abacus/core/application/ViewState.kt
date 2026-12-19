package com.abacus.core.application

import com.abacus.core.domain.LedgerError
import com.abacus.core.domain.LedgerInputViolation
import com.abacus.core.domain.LedgerInvariantViolation
import com.abacus.core.domain.LocalDateException
import com.abacus.core.domain.MoneyException

/**
 * UI-safe error carrying a stable transport code and a short zh-Hans message
 * without leaking amounts, notes, SQL, or secrets.
 */
data class LedgerUserError(
    val code: LedgerErrorCode?,
    val message: String,
) {
    val id: String
        get() = code?.wireCode ?: message

    companion object {
        fun from(error: Throwable): LedgerUserError =
            when (error) {
                is LedgerCoordinatorError -> LedgerUserError(
                    code = error.errorCode,
                    message = messageFor(error),
                )
                is LedgerError -> LedgerUserError(
                    code = error.errorCode,
                    message = when (error) {
                        is LedgerError.Invariant -> messageFor(error.violation)
                        is LedgerError.Input -> messageFor(error.violation)
                    },
                )
                is LedgerInvariantViolation -> LedgerUserError(
                    code = error.errorCode,
                    message = messageFor(error),
                )
                is LedgerInputViolation -> LedgerUserError(
                    code = error.errorCode,
                    message = messageFor(error),
                )
                is MoneyException -> LedgerUserError(
                    code = null,
                    message = messageFor(error),
                )
                is LocalDateException -> LedgerUserError(
                    code = null,
                    message = "日期超出支持范围",
                )
                is DraftValidationError -> LedgerUserError(
                    code = null,
                    message = error.userMessage,
                )
                is SecurityServiceException -> LedgerUserError(
                    code = error.errorCode,
                    message = error.reason.userMessage,
                )
                else -> LedgerUserError(
                    code = null,
                    message = "操作未完成，请重试",
                )
            }

        private fun messageFor(error: LedgerCoordinatorError): String =
            when (error) {
                LedgerCoordinatorError.DatabaseLocked -> "账本已锁定，请先解锁"
                LedgerCoordinatorError.WriteBarrierActive -> "账本暂时不可写入，请稍后重试"
                is LedgerCoordinatorError.SessionExpired -> "登录会话已过期，请重新解锁后再试"
                is LedgerCoordinatorError.UnsupportedCommand -> "该操作将在后续版本提供"
                is LedgerCoordinatorError.IdempotencyConflict -> "这笔操作已用不同内容提交过，请重新开始"
                is LedgerCoordinatorError.StalePlan -> "账本已在别处更新，请重新预览后再保存"
                is LedgerCoordinatorError.ConfirmationRequired -> "该操作会使预算超支，需要你确认"
                LedgerCoordinatorError.PlanImpactChanged -> "账本内容已变化，请重新预览后再保存"
                is LedgerCoordinatorError.OperationCorrupted -> "操作记录损坏，无法重放"
            }

        private fun messageFor(violation: LedgerInvariantViolation): String =
            when (violation) {
                is LedgerInvariantViolation.RefundExceedsOriginal -> "累计退款不能超过原支出金额"
                is LedgerInvariantViolation.BudgetShorteningConflictsWithLinkedExpenses ->
                    "缩短预算日期会使其已关联的支出落到范围外，请先处理这些关联"
                is LedgerInvariantViolation.TransactionAmountNotPositive,
                is LedgerInvariantViolation.BudgetIssuanceNotPositive,
                is LedgerInvariantViolation.AllocationAmountNotPositive -> "金额必须大于 0"
                is LedgerInvariantViolation.IncomeWithoutAllocations -> "请为收入至少添加一项分配"
                is LedgerInvariantViolation.AllocationTotalMismatch -> "收入各分配金额之和必须等于收入总额"
                is LedgerInvariantViolation.InvalidDateRange -> "结束日期不能早于开始日期"
                is LedgerInvariantViolation.ExpenseOutsideBudgetRange -> "支出日期不在所选预算的周期内"
                is LedgerInvariantViolation.RecoveryGapAlreadyResolved -> "该缺口已完成偿还"
                is LedgerInvariantViolation.RecoveryTargetNotGap,
                is LedgerInvariantViolation.RecoveryInvalidSourceMismatch -> "资金来源状态已变化，请刷新后再试"
                is LedgerInvariantViolation.RecoverySourceNotAllowed -> "所选资金来源不符合追回条件"
                is LedgerInvariantViolation.RecoverySelectionExceedsAvailable -> "所选来源可用金额不足"
                is LedgerInvariantViolation.RecoveryGapMismatch -> "偿还合计必须正好等于未解决缺口"
                is LedgerInvariantViolation.DuplicateRecoveryLot -> "同一来源片段不能重复选择"
                is LedgerInvariantViolation.ReleaseSourceUnavailable -> "可释放的原支出资金片段不足"
                is LedgerInvariantViolation.BudgetNotArchivable -> "预算周期尚未结束，暂不能归档"
                is LedgerInvariantViolation.SettlementRecoveryInsufficient -> "原预算已结转资金不足或已流转，请手动选择追回来源"
                is LedgerInvariantViolation.DuplicateSettlementSelection -> "同一结转来源片段不能重复选择"
                is LedgerInvariantViolation.SettlementSelectionNotAllowed -> "所选结转来源不符合追回条件"
                is LedgerInvariantViolation.SettlementSelectionExceedsAvailable -> "所选结转来源可用金额不足"
                else -> "操作与账本规则冲突，未保存"
            }

        private fun messageFor(violation: LedgerInputViolation): String =
            when (violation) {
                is LedgerInputViolation.EmptyIdentifier,
                is LedgerInputViolation.EmptyName -> "名称或标识不能为空"
                is LedgerInputViolation.AmountNotPositive -> "金额必须大于 0"
                LedgerInputViolation.RefundRequiresOriginalExpense -> "退款必须选择一笔原支出"
                is LedgerInputViolation.UnknownCategory -> "所选分类不存在或已删除"
                is LedgerInputViolation.DeletedCategory -> "所选分类已删除"
                is LedgerInputViolation.UnknownBudget -> "所选预算不存在"
                is LedgerInputViolation.DeletedBudget -> "所选预算已删除"
                is LedgerInputViolation.DuplicateCategory -> "同名分类已存在"
                is LedgerInputViolation.DuplicateBudget -> "预算标识重复"
                is LedgerInputViolation.InsufficientPoolBalance -> "可用余额不足"
                is LedgerInputViolation.InsufficientRecoverableFunds -> "可追回或替代资金不足"
                is LedgerInputViolation.UnknownLot,
                is LedgerInputViolation.UnknownMovement -> "资金来源记录已变化，请刷新后再试"
                is LedgerInputViolation.DeletedExpense -> "原支出已删除，无法操作"
                is LedgerInputViolation.ArchivedBudgetRequiresExtension -> "已归档预算需通过延期修改结束日期"
                is LedgerInputViolation.UnknownSettlement -> "未找到对应的预算结转记录"
                is LedgerInputViolation.UnusedSettlementRecoverySelection -> "当前操作不需要手动指定结转追回来源"
                is LedgerInputViolation.ExpenseAlreadyLinked -> "该支出已关联至此预算"
                is LedgerInputViolation.BudgetNotDeleted -> "该预算未处于已删除状态"
                is LedgerInputViolation.CategoryNotDeleted -> "该分类未处于已删除状态"
                is LedgerInputViolation.ExpenseNotDeleted -> "该账目未处于已删除状态"
                is LedgerInputViolation.UnknownTrashGroup -> "最近删除分组不存在或已清理"
                is LedgerInputViolation.TrashExpired -> "已超过 30 天保留期，无法恢复"
                else -> "输入内容不完整，请检查后重试"
            }

        private fun messageFor(error: MoneyException): String =
            when (error) {
                is MoneyException.InvalidAmountText -> "金额格式不正确，最多两位小数"
                is MoneyException.NotPositive -> "金额必须大于 0"
                is MoneyException.Overflow -> "金额超出可表示范围"
            }
    }
}

/**
 * Exhaustive unidirectional UI state for a screen.
 * Content only ever holds committed query results; locking replaces it with [Locked].
 */
sealed interface ViewState<out T> {
    data object Locked : ViewState<Nothing>
    data object Loading : ViewState<Nothing>
    data object Empty : ViewState<Nothing>
    data class Content<T>(val data: T) : ViewState<T>
    data class Error(val error: LedgerUserError) : ViewState<Nothing>

    val contentOrNull: T?
        get() = (this as? Content<T>)?.data

    val errorOrNull: LedgerUserError?
        get() = (this as? Error)?.error

    val isLocked: Boolean
        get() = this is Locked

    val isLoading: Boolean
        get() = this is Loading

    val isEmpty: Boolean
        get() = this is Empty
}
