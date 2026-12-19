package com.abacus.core.application

import com.abacus.core.domain.CategorySnapshot
import com.abacus.core.domain.ExpenseCommand
import com.abacus.core.domain.IncomeAllocationTarget
import com.abacus.core.domain.IncomeCommand
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.Money
import com.abacus.core.domain.RefundCommand
import com.abacus.core.domain.SettlementRecoverySelection
import java.time.Instant
import java.util.UUID

enum class QuickEntryKind(
    val wireName: String,
    val displayName: String,
) {
    EXPENSE("expense", "支出"),
    INCOME("income", "收入"),
    REFUND("refund", "退款"),
}

enum class IncomeSplitKind(
    val wireName: String,
    val displayName: String,
) {
    BUDGET("budget", "预算"),
    SAVINGS("savings", "储蓄"),
    UNALLOCATED("unallocated", "未分配"),
}

data class IncomeSplitDraft(
    val id: String = UUID.randomUUID().toString(),
    val kind: IncomeSplitKind,
    val budgetId: String? = null,
    val amountText: String = "",
) {
    val parsedAmount: Money?
        get() = Money.parseDecimalOrNull(amountText)

    fun resolvedPoolId(): String =
        when (kind) {
            IncomeSplitKind.BUDGET -> {
                val id = budgetId?.trim()
                if (id.isNullOrEmpty()) {
                    throw DraftValidationError.IncomeSplitMissingBudget
                }
                LedgerPoolIds.budgetPool(id)
            }
            IncomeSplitKind.SAVINGS -> LedgerPoolIds.SAVINGS
            IncomeSplitKind.UNALLOCATED -> LedgerPoolIds.UNALLOCATED
        }
}

sealed class DraftValidationError(val userMessage: String) : RuntimeException(userMessage) {
    data class InvalidAmount(val text: String) :
        DraftValidationError("金额格式不正确，最多两位小数")

    data object AmountNotPositive :
        DraftValidationError("金额必须大于 0")

    data object IncomeSplitEmpty :
        DraftValidationError("请为收入至少添加一项分配")

    data object IncomeSplitMissingBudget :
        DraftValidationError("分配到预算时请选择一个具体预算")

    data class IncomeSplitInvalidAmount(val text: String) :
        DraftValidationError("分配金额格式不正确")

    data class IncomeSplitSumMismatch(
        val total: Money,
        val splits: Money,
    ) : DraftValidationError(
        "各分配之和 ¥${splits.decimalString} 必须等于收入总额 ¥${total.decimalString}",
    )

    data object MissingOriginalExpense :
        DraftValidationError("退款必须选择一笔原支出")
}

/**
 * Pure value edited by the quick-entry form.
 * Compiles itself into a [LedgerCommand] without writing or computing optimistic balances.
 */
data class QuickEntryDraft(
    val kind: QuickEntryKind = QuickEntryKind.EXPENSE,
    val amountText: String = "",
    val occurredAt: Instant,
    val categoryId: String? = null,
    val categoryName: String? = null,
    val budgetIds: List<String> = emptyList(),
    val note: String = "",
    val incomeSplits: List<IncomeSplitDraft> = emptyList(),
    val originalExpenseId: String? = null,
    val settlementRecoverySelections: List<SettlementRecoverySelection> = emptyList(),
) {
    val parsedAmount: Money?
        get() = Money.parseDecimalOrNull(amountText)

    val parsedSplitTotal: Money?
        get() {
            var total = Money.ZERO
            for (split in incomeSplits) {
                val amount = split.parsedAmount ?: return null
                if (!amount.isPositive) return null
                total = try {
                    total.plusExact(amount)
                } catch (_: Throwable) {
                    return null
                }
            }
            return total
        }

    val isSavable: Boolean
        get() = try {
            buildCommand(id = "validation-probe", recordedAt = occurredAt)
            true
        } catch (_: DraftValidationError) {
            false
        } catch (_: Throwable) {
            false
        }

    fun buildCommand(
        id: String,
        recordedAt: Instant,
    ): LedgerCommand {
        val amount = parsePositiveAmount()
        val category = categorySnapshot()
        val trimmedNote = note.trim().takeIf { it.isNotEmpty() }

        return when (kind) {
            QuickEntryKind.EXPENSE -> LedgerCommand.RecordExpense(
                ExpenseCommand(
                    id = id,
                    amount = amount,
                    occurredAt = occurredAt,
                    recordedAt = recordedAt,
                    category = category,
                    budgetIds = budgetIds,
                    note = trimmedNote,
                    settlementRecoverySelections = settlementRecoverySelections,
                ),
            )
            QuickEntryKind.INCOME -> {
                if (incomeSplits.isEmpty()) {
                    throw DraftValidationError.IncomeSplitEmpty
                }
                val allocations = ArrayList<IncomeAllocationTarget>(incomeSplits.size)
                var total = Money.ZERO
                for (split in incomeSplits) {
                    val splitAmount = split.parsedAmount
                    if (splitAmount == null || !splitAmount.isPositive) {
                        throw DraftValidationError.IncomeSplitInvalidAmount(split.amountText)
                    }
                    allocations.add(
                        IncomeAllocationTarget(
                            poolId = split.resolvedPoolId(),
                            amount = splitAmount,
                        ),
                    )
                    total = try {
                        total.plusExact(splitAmount)
                    } catch (_: Throwable) {
                        throw DraftValidationError.IncomeSplitInvalidAmount(split.amountText)
                    }
                }
                if (total != amount) {
                    throw DraftValidationError.IncomeSplitSumMismatch(total = amount, splits = total)
                }
                LedgerCommand.RecordIncome(
                    IncomeCommand(
                        id = id,
                        amount = amount,
                        occurredAt = occurredAt,
                        recordedAt = recordedAt,
                        category = category,
                        allocations = allocations,
                        note = trimmedNote,
                    ),
                )
            }
            QuickEntryKind.REFUND -> {
                val originalId = originalExpenseId?.trim()
                if (originalId.isNullOrEmpty()) {
                    throw DraftValidationError.MissingOriginalExpense
                }
                LedgerCommand.RecordRefund(
                    RefundCommand(
                        id = id,
                        amount = amount,
                        occurredAt = occurredAt,
                        recordedAt = recordedAt,
                        originalExpenseId = originalId,
                        category = category,
                        note = trimmedNote,
                    ),
                )
            }
        }
    }

    fun cleared(occurredAt: Instant): QuickEntryDraft =
        QuickEntryDraft(
            kind = kind,
            occurredAt = occurredAt,
        )

    private fun parsePositiveAmount(): Money {
        val money = Money.parseDecimalOrNull(amountText)
            ?: throw DraftValidationError.InvalidAmount(amountText)
        if (!money.isPositive) {
            throw DraftValidationError.AmountNotPositive
        }
        return money
    }

    private fun categorySnapshot(): CategorySnapshot =
        if (categoryId == null) {
            CategorySnapshot.UNCATEGORIZED
        } else {
            CategorySnapshot(categoryId = categoryId, name = categoryName)
        }
}
