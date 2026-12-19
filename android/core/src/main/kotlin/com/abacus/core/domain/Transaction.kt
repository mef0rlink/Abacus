package com.abacus.core.domain

import java.time.Instant

/**
 * Statistical fact kinds. Refunds are distinct from expenses and incomes so statistics can attribute
 * them back to the original expense date while keeping an arrival record on the refund date.
 */
enum class TransactionType(val wireName: String) {
    EXPENSE("expense"),
    INCOME("income"),
    REFUND("refund"),
}

/**
 * Immutable statistical fact: expense, income, or refund.
 *
 * Amounts are strictly positive; direction is represented by [type] and by [Posting.delta] signs.
 */
data class Transaction(
    val id: String,
    val type: TransactionType,
    val amount: Money,
    val occurredAt: Instant,
    val accountingDate: LedgerDate,
    val recordedAt: Instant,
    val category: CategorySnapshot = CategorySnapshot.UNCATEGORIZED,
    val originalExpenseId: String? = null,
    val note: String? = null,
    val revision: Long = 1L,
    val deletedAt: Instant? = null,
) {
    init {
        validateHeader(id = id, type = type, amount = amount, originalExpenseId = originalExpenseId)
        val expectedDate = LedgerDate.fromInstant(occurredAt)
        require(accountingDate == expectedDate) {
            "accountingDate ${accountingDate.iso8601} does not match occurredAt projection ${expectedDate.iso8601}"
        }
    }

    val isLive: Boolean
        get() = deletedAt == null

    companion object {
        fun create(
            id: String,
            type: TransactionType,
            amount: Money,
            occurredAt: Instant,
            recordedAt: Instant,
            category: CategorySnapshot = CategorySnapshot.UNCATEGORIZED,
            originalExpenseId: String? = null,
            note: String? = null,
            revision: Long = 1L,
            deletedAt: Instant? = null,
        ): Transaction {
            validateHeader(id = id, type = type, amount = amount, originalExpenseId = originalExpenseId)
            val accountingDate = LedgerDate.fromInstant(occurredAt)
            return Transaction(
                id = id,
                type = type,
                amount = amount,
                occurredAt = occurredAt,
                accountingDate = accountingDate,
                recordedAt = recordedAt,
                category = category,
                originalExpenseId = originalExpenseId,
                note = note,
                revision = revision,
                deletedAt = deletedAt,
            )
        }

        private fun validateHeader(
            id: String,
            type: TransactionType,
            amount: Money,
            originalExpenseId: String?,
        ) {
            if (id.isEmpty()) {
                throw LedgerInputViolation.EmptyIdentifier("transaction.id")
            }
            if (!amount.isPositive) {
                throw LedgerInputViolation.AmountNotPositive(field = "transaction.amount", value = amount)
            }
            when (type) {
                TransactionType.REFUND -> {
                    if (originalExpenseId.isNullOrEmpty()) {
                        throw LedgerInputViolation.RefundRequiresOriginalExpense
                    }
                }
                TransactionType.EXPENSE, TransactionType.INCOME -> {
                    if (originalExpenseId != null) {
                        throw LedgerInputViolation.NonRefundHasOriginalExpense(type)
                    }
                }
            }
        }
    }
}
