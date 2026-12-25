pub mod budget;
pub mod change_plan;
pub mod date;
pub mod funds;
pub mod impact;
pub mod invariants;
pub mod lifecycle;
pub mod money;
pub mod provenance;
pub mod recurring;
pub mod settlement;
pub mod transaction;
pub mod trash;

pub use budget::{
    budgets_overlap, derive_budget_status, find_overlapping_budgets, Budget, BudgetChange,
    BudgetOverdraftWarning, BudgetStatus,
};
pub use change_plan::{ChangePlan, LedgerSnapshot, PlanWarning};
pub use date::{
    days_in_month, is_leap_year, DateRange, LedgerDate, TransactionTimestamps,
    SHANGHAI_OFFSET_SECONDS,
};
pub use funds::{
    compute_all_lot_remainings, compute_compensated_by_deficit, compute_lot_remaining,
    compute_pool_balance, compute_pool_deficit, compute_released_by_consume,
    fifo_sorted_available_lots, BudgetId, CategoryId, FundLot, LotId, LotMovement, LotMovementKind,
    MovementId, OperationId, Pool, PoolId, PoolKind, Posting, TransactionId,
};
pub use impact::{
    CreateBudgetInput, CreateCategoryInput, DeleteCategoryInput, ImpactPlanner,
    IncomeAllocationInput, RecordExpenseInput, RecordIncomeInput, RecordRefundInput,
    RecoverFundsInput, RenameCategoryInput, TransferFundsInput, UpdateBudgetInput,
};
pub use invariants::{InvariantViolation, LedgerInvariants};
pub use lifecycle::{
    ArchiveBudgetInput, AttachExpensesToBudgetInput, ExtendBudgetInput, ImpactPreview,
    PurgeTrashGroupInput, RestoreTrashGroupInput, RetroactiveExpenseInput, SoftDeleteBudgetInput,
    SoftDeleteTransactionInput, UpdateTransactionInput, UpdateTransactionPayload,
};
pub use money::Money;
pub use provenance::{
    validate_provenance_dag, ProvenanceResolver, ProvenanceTraceNode, ReceivingPoolShortfall,
    RecoveryAnalysis, RecoveryRequest, RecoveryScope, ReplacementCandidateLot,
    ReplacementSelection, SameOriginRecoveryLeg,
};
pub use recurring::{
    due_dates_in_range, monthly_due_date, next_due_date_on_or_after, validate_recurring_rule,
    RecurringCadence, RecurringExecutionMode, RecurringOccurrence, RecurringOccurrenceStatus,
    RecurringRule, RecurringRuleTemplate, MAX_RECURRING_CATCHUP_DAYS, MAX_RECURRING_NOTE_CHARS,
    MAX_RECURRING_OCCURRENCES_PER_RUN,
};
pub use settlement::{
    compute_settlement_delta, BudgetSettlement, SettlementDelta, SettlementDirection,
    SettlementOperationLink,
};
pub use transaction::{
    compute_period_summary, refunded_total_for_expense, resolve_category_snapshot,
    validate_refund_amount, Category, CategoryExpenseSummary, ExpenseBudgetLink, IncomeAllocation,
    PeriodSummary, Transaction, TransactionKind, UNCATEGORIZED_LABEL,
};
pub use trash::{
    TrashGroup, TrashMemberKind, TrashMemberRef, DEFAULT_TRASH_RETENTION_SECONDS,
    PURGED_BUDGET_PLACEHOLDER, PURGED_CATEGORY_PLACEHOLDER,
};
