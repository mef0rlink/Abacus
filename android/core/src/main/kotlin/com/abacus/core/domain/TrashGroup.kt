package com.abacus.core.domain

import java.time.Instant
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
data class TrashMember(
    val kind: Kind,
    val id: String,
) {
    @Serializable
    enum class Kind(val wireName: String) {
        @SerialName("transaction")
        TRANSACTION("transaction"),

        @SerialName("budget")
        BUDGET("budget"),

        @SerialName("category")
        CATEGORY("category"),
    }
}

/**
 * Atomic soft-deletion group so dependent records (e.g. an expense and its live refunds)
 * are restored together. Purging revokes restoration while preserving minimal economic facts.
 */
data class TrashGroup(
    val id: String,
    val members: List<TrashMember>,
    val deletedAt: Instant,
    val purgeAfter: Instant,
) {
    fun isRestorable(at: Instant): Boolean = at.isBefore(purgeAfter)
}

data class RestoreCategoryCommand(
    val id: String,
    val categoryId: String,
    val recordedAt: Instant,
)

data class PurgeTrashCommand(
    val id: String,
    val groupIds: List<String>,
    val recordedAt: Instant,
)

data class DeleteExpenseCommand(
    val id: String,
    val expenseId: String,
    val recordedAt: Instant,
)

data class RestoreExpenseCommand(
    val id: String,
    val expenseId: String,
    val recordedAt: Instant,
    val settlementRecoverySelections: List<SettlementRecoverySelection> = emptyList(),
)

data class PlannedTransactionState(
    val id: String,
    val deletedAt: Instant?,
)

data class DeleteBudgetCommand(
    val id: String,
    val budgetId: String,
    val recordedAt: Instant,
)

data class RestoreBudgetCommand(
    val id: String,
    val budgetId: String,
    val recordedAt: Instant,
    val recoverySelections: List<SettlementRecoverySelection> = emptyList(),
)
