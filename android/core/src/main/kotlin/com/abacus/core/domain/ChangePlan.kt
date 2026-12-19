package com.abacus.core.domain

import java.time.Instant
import kotlinx.serialization.Serializable

enum class LedgerCommandKind(val wireName: String) {
    RECORD_EXPENSE("recordExpense"),
    RECORD_INCOME("recordIncome"),
    RECORD_REFUND("recordRefund"),
    TRANSFER("transfer"),
    RECOVER("recover"),
    CREATE_BUDGET("createBudget"),
    ADJUST_BUDGET("adjustBudget"),
    ARCHIVE_BUDGET("archiveBudget"),
    EXTEND_BUDGET("extendBudget"),
    LINK_EXPENSE_BUDGET("linkExpenseBudget"),
    CREATE_CATEGORY("createCategory"),
    RENAME_CATEGORY("renameCategory"),
    DELETE_CATEGORY("deleteCategory"),
    RESTORE_CATEGORY("restoreCategory"),
    PURGE_TRASH("purgeTrash"),
    DELETE_EXPENSE("deleteExpense"),
    RESTORE_EXPENSE("restoreExpense"),
    DELETE_TRANSACTION("deleteTransaction"),
    RESTORE_TRANSACTION("restoreTransaction"),
    EDIT_TRANSACTION("editTransaction"),
    EDIT_EXPENSE("editExpense"),
    DELETE_BUDGET("deleteBudget"),
    RESTORE_BUDGET("restoreBudget"),
    ;

    val isWritable: Boolean
        get() = true

    companion object {
        fun fromWireName(value: String): LedgerCommandKind? = entries.firstOrNull { it.wireName == value }
    }
}

/**
 * User intent compiled by [ImpactPlanner] into a side-effect-free [ChangePlan].
 */
sealed interface LedgerCommand {
    val kind: LedgerCommandKind
    val commandId: String
    val recordedAt: Instant

    data class RecordExpense(val command: ExpenseCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.RECORD_EXPENSE
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class RecordIncome(val command: IncomeCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.RECORD_INCOME
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class RecordRefund(val command: RefundCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.RECORD_REFUND
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class Transfer(val command: TransferCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.TRANSFER
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class Recover(val command: RecoveryCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.RECOVER
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class CreateBudget(val command: CreateBudgetCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.CREATE_BUDGET
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class AdjustBudget(val command: AdjustBudgetCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.ADJUST_BUDGET
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class ArchiveBudget(val command: ArchiveBudgetCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.ARCHIVE_BUDGET
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class ExtendBudget(val command: ExtendBudgetCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.EXTEND_BUDGET
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class LinkExpenseBudget(val command: LinkExpenseBudgetCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.LINK_EXPENSE_BUDGET
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class CreateCategory(val command: CreateCategoryCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.CREATE_CATEGORY
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class RenameCategory(val command: RenameCategoryCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.RENAME_CATEGORY
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class DeleteCategory(val command: DeleteCategoryCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.DELETE_CATEGORY
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class RestoreCategory(val command: RestoreCategoryCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.RESTORE_CATEGORY
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class PurgeTrash(val command: PurgeTrashCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.PURGE_TRASH
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class DeleteExpense(val command: DeleteExpenseCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.DELETE_EXPENSE
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class RestoreExpense(val command: RestoreExpenseCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.RESTORE_EXPENSE
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class DeleteTransaction(val command: DeleteTransactionCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.DELETE_TRANSACTION
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class RestoreTransaction(val command: RestoreTransactionCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.RESTORE_TRANSACTION
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class EditTransaction(val command: EditTransactionCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.EDIT_TRANSACTION
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class EditExpense(val command: EditExpenseCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.EDIT_EXPENSE
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class DeleteBudget(val command: DeleteBudgetCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.DELETE_BUDGET
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }

    data class RestoreBudget(val command: RestoreBudgetCommand) : LedgerCommand {
        override val kind: LedgerCommandKind get() = LedgerCommandKind.RESTORE_BUDGET
        override val commandId: String get() = command.id
        override val recordedAt: Instant get() = command.recordedAt
    }
}

data class ExpenseCommand(
    val id: String,
    val amount: Money,
    val occurredAt: Instant,
    val recordedAt: Instant,
    val category: CategorySnapshot = CategorySnapshot.UNCATEGORIZED,
    val budgetIds: List<String> = emptyList(),
    val note: String? = null,
    val settlementRecoverySelections: List<SettlementRecoverySelection> = emptyList(),
)

data class IncomeAllocationTarget(
    val poolId: String,
    val amount: Money,
)

data class IncomeCommand(
    val id: String,
    val amount: Money,
    val occurredAt: Instant,
    val recordedAt: Instant,
    val category: CategorySnapshot = CategorySnapshot.UNCATEGORIZED,
    val allocations: List<IncomeAllocationTarget>,
    val note: String? = null,
)

data class RefundCommand(
    val id: String,
    val amount: Money,
    val occurredAt: Instant,
    val recordedAt: Instant,
    val originalExpenseId: String,
    val category: CategorySnapshot = CategorySnapshot.UNCATEGORIZED,
    val note: String? = null,
)

data class TransferCommand(
    val id: String,
    val amount: Money,
    val occurredAt: Instant,
    val recordedAt: Instant,
    val sourcePoolId: String,
    val destinationPoolId: String,
    val note: String? = null,
)

data class RecoverySelection(
    val poolId: String,
    val lotId: String,
    val amount: Money,
    val isAlternative: Boolean = false,
)

data class RecoveryCommand(
    val id: String,
    val originalExpenseId: String,
    val targetPoolId: String,
    val deficitId: String,
    val invalidSourceLotIds: List<String>,
    val selections: List<RecoverySelection>,
    val occurredAt: Instant,
    val recordedAt: Instant,
    val note: String? = null,
)

@Serializable
data class RecoveryAllocation(
    val originalExpenseId: String,
    val targetPoolId: String,
    val deficitId: String,
    val invalidSourceLotIds: List<String>,
    val legs: List<Leg>,
) {
    @Serializable
    data class TransferHop(
        val childPoolId: String,
        val childLotId: String,
        val parentPoolId: String,
        val parentLotId: String,
        val transferInMovementId: String,
        val transferOutMovementId: String,
        val amount: Money,
    )

    @Serializable
    data class Leg(
        val sourcePoolId: String,
        val sourceLotId: String,
        val amount: Money,
        val isAlternative: Boolean,
        val originPoolId: String,
        val originLotId: String,
        val hops: List<TransferHop>,
    )
}

data class CreateBudgetCommand(
    val id: String,
    val name: String,
    val amount: Money,
    val startDate: LedgerDate,
    val endDate: LedgerDate,
    val occurredAt: Instant,
    val recordedAt: Instant,
)

data class AdjustBudgetCommand(
    val id: String,
    val budgetId: String,
    val newName: String? = null,
    val newEndDate: LedgerDate? = null,
    val amountDelta: Money = Money.ZERO,
    val occurredAt: Instant,
    val recordedAt: Instant,
    val note: String? = null,
    val settlementRecoverySelections: List<SettlementRecoverySelection> = emptyList(),
)

data class CreateCategoryCommand(
    val id: String,
    val name: String,
    val icon: String? = null,
    val occurredAt: Instant,
    val recordedAt: Instant,
)

data class RenameCategoryCommand(
    val id: String,
    val categoryId: String,
    val newName: String,
    val occurredAt: Instant,
    val recordedAt: Instant,
)

data class DeleteCategoryCommand(
    val id: String,
    val categoryId: String,
    val occurredAt: Instant,
    val recordedAt: Instant,
)

data class PlannedPosting(
    val poolId: String,
    val delta: Money,
    val effectiveDate: LedgerDate,
    val settlementId: String? = null,
)

data class PlannedBudgetCreation(
    val budget: Budget,
    val pool: Pool,
    val initialAmount: Money,
    val effectiveDate: LedgerDate,
)

data class PlannedBudgetAdjustment(
    val budgetId: String,
    val poolId: String,
    val previousName: String,
    val newName: String,
    val previousEndDate: LedgerDate,
    val newEndDate: LedgerDate,
    val amountDelta: Money,
    val effectiveDate: LedgerDate,
    val note: String?,
)

data class PlannedSettlementCreation(
    val id: String,
    val budgetId: String,
    val lifecycleGeneration: Int,
    val targetAmount: Money,
    val carriedAmount: Money,
    val sourceSettlementId: String? = null,
    val reversesSettlementId: String? = null,
    val effectiveDate: LedgerDate,
)

data class PlannedSettlementUpdate(
    val id: String,
    val targetAmount: Money,
    val carriedAmount: Money,
)

data class PlannedBudgetLifecycle(
    val budgetId: String,
    val previousName: String,
    val newName: String,
    val previousEndDate: LedgerDate,
    val newEndDate: LedgerDate,
    val status: BudgetStatus,
    val lifecycleGeneration: Int,
    val note: String? = null,
)

data class OverdraftWarning(
    val budgetId: String,
    val budgetName: String,
    val remainingBefore: Money,
    val remainingAfter: Money,
    val overdraft: Money,
)

data class RecoverableCandidate(
    val poolId: String,
    val lotId: String,
    val recoverable: Money,
)

data class AlternativeSource(
    val poolId: String,
    val lotId: String,
    val available: Money,
)

/**
 * Read-only committed ledger snapshot passed into [ImpactPlanner.prepare].
 */
data class LedgerSnapshot(
    val revision: LedgerRevision,
    val pools: List<Pool> = emptyList(),
    val budgets: List<Budget> = emptyList(),
    val categories: List<CategoryDefinition> = emptyList(),
    val transactions: List<Transaction> = emptyList(),
    val expenseBudgetLinks: List<ExpenseBudgetLink> = emptyList(),
    val postings: List<Posting> = emptyList(),
    val lots: List<FundLot> = emptyList(),
    val movements: List<LotMovement> = emptyList(),
    val settlements: List<BudgetSettlement> = emptyList(),
    val trashGroups: List<TrashGroup> = emptyList(),
    val incomeAllocations: List<IncomeAllocation> = emptyList(),
    val operationKinds: Map<String, LedgerCommandKind> = emptyMap(),
    val incomeOperationIds: Map<String, List<String>> = emptyMap(),
    val incomeRetractions: Map<String, Money> = emptyMap(),
    val transactionOperationIds: Map<String, String> = emptyMap(),
)

/**
 * Pure side-effect-free result of [ImpactPlanner.prepare].
 */
data class ChangePlan(
    val planId: String,
    val command: LedgerCommand,
    val commandFingerprint: String,
    val expectedRevision: LedgerRevision,
    val transactions: List<Transaction>,
    val transactionStates: List<PlannedTransactionState> = emptyList(),
    val transactionEdits: List<Transaction> = emptyList(),
    val incomeAllocationReplacements: List<PlannedIncomeAllocationsReplacement> = emptyList(),
    val expenseLinksReplacements: List<PlannedExpenseLinksReplacement> = emptyList(),
    val expenseBudgetLinks: List<ExpenseBudgetLink>,
    val incomeAllocations: List<IncomeAllocation> = emptyList(),
    val postings: List<PlannedPosting>,
    val budgetCreations: List<PlannedBudgetCreation> = emptyList(),
    val budgetAdjustments: List<PlannedBudgetAdjustment> = emptyList(),
    val budgetLifecycles: List<PlannedBudgetLifecycle> = emptyList(),
    val settlementCreations: List<PlannedSettlementCreation> = emptyList(),
    val settlementUpdates: List<PlannedSettlementUpdate> = emptyList(),
    val lotCreations: List<PlannedLot> = emptyList(),
    val movements: List<PlannedMovement> = emptyList(),
    val categoryCreations: List<CategoryDefinition> = emptyList(),
    val categoryUpdates: List<CategoryDefinition> = emptyList(),
    val trashGroupCreations: List<TrashGroup> = emptyList(),
    val purgedMembers: List<TrashMember> = emptyList(),
    val trashGroupDeletions: List<String> = emptyList(),
    val affectedStatisticsRange: LedgerDateRange?,
    val affectedBudgetIds: List<String>,
    val overdraftWarnings: List<OverdraftWarning>,
    val requiresUserConfirmation: Boolean,
    val recoverableCandidates: List<RecoverableCandidate> = emptyList(),
    val alternativeSources: List<AlternativeSource> = emptyList(),
    val recoveryAllocations: List<RecoveryAllocation> = emptyList(),
    val incomeRecoveries: List<IncomeRecoveryAudit> = emptyList(),
    val settlementRecoveries: List<SettlementRecoveryAudit> = emptyList(),
)
