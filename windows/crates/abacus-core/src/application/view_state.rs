use serde::{Deserialize, Serialize};

use crate::application::reminder::ReminderKind;
use crate::domain::budget::BudgetStatus;
use crate::domain::date::LedgerDate;
use crate::domain::recurring::{
    RecurringCadence, RecurringExecutionMode, RecurringOccurrenceStatus,
};
use crate::domain::transaction::TransactionKind;
use crate::errors::{codes, CoreError};

/// UI color theme mode persisted in `settings` (`ui.theme`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Warm,
    Dark,
}

impl ThemeMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Warm => "warm",
            Self::Dark => "dark",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        match raw.trim() {
            "system" => Ok(Self::System),
            "warm" => Ok(Self::Warm),
            "dark" => Ok(Self::Dark),
            other => Err(CoreError::invariant(
                codes::INVARIANT_VIOLATION,
                format!("unknown theme mode '{other}'"),
            )),
        }
    }
}

/// Period accounting totals in exact integer CNY cents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeriodTotalsDto {
    pub gross_expense_cents: i64,
    pub retroactive_refunds_cents: i64,
    pub net_expense_cents: i64,
    pub total_income_cents: i64,
    pub net_cashflow_cents: i64,
    /// Refunds arriving in the period (never counted in `total_income_cents`).
    pub period_refund_arrivals_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyExpensePointDto {
    pub date: String,
    pub label: String,
    pub gross_expense_cents: i64,
    pub retroactive_refund_cents: i64,
    pub net_expense_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedBudgetTagDto {
    pub budget_id: String,
    pub budget_name: String,
    pub deducted_amount_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomeAllocationViewDto {
    pub target_pool_id: String,
    pub target_name: String,
    pub target_kind: String,
    pub amount_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransactionItemDto {
    pub id: String,
    pub kind: TransactionKind,
    pub amount_cents: i64,
    pub occurred_at: i64,
    pub accounting_date: LedgerDate,
    pub recorded_at: i64,
    pub category_id: Option<String>,
    pub category_name_snapshot: String,
    pub original_expense_id: Option<String>,
    pub note: String,
    pub linked_budgets: Vec<LinkedBudgetTagDto>,
    pub income_allocations: Vec<IncomeAllocationViewDto>,
    pub refunded_cents: i64,
    pub refundable_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetChangeDto {
    pub id: String,
    pub old_name: String,
    pub new_name: String,
    pub old_amount_cents: i64,
    pub new_amount_cents: i64,
    pub old_start_date: LedgerDate,
    pub old_end_date: LedgerDate,
    pub new_start_date: LedgerDate,
    pub new_end_date: LedgerDate,
    pub changed_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetSummaryDto {
    pub id: String,
    pub pool_id: String,
    pub name: String,
    pub amount_cents: i64,
    pub total_funded_cents: i64,
    pub balance_cents: i64,
    pub spent_cents: i64,
    pub start_date: LedgerDate,
    pub end_date: LedgerDate,
    pub status: BudgetStatus,
    pub is_overdraft: bool,
    #[serde(default)]
    pub lifecycle_generation: u32,
    #[serde(default)]
    pub settled_carried_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetDetailDto {
    #[serde(flatten)]
    pub summary: BudgetSummaryDto,
    pub change_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetChangesPageView {
    pub revision: u64,
    pub budget_id: String,
    pub total_count: u64,
    pub limit: u32,
    pub offset: u32,
    pub has_more: bool,
    pub items: Vec<BudgetChangeDto>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerFilter {
    #[serde(default)]
    pub kind: Option<TransactionKind>,
    #[serde(default)]
    pub start_date: Option<LedgerDate>,
    #[serde(default)]
    pub end_date: Option<LedgerDate>,
    #[serde(default)]
    pub category_id: Option<String>,
    #[serde(default)]
    pub budget_id: Option<String>,
    #[serde(default)]
    pub keyword: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewView {
    pub revision: u64,
    pub today: LedgerDate,
    pub month_start: LedgerDate,
    pub month_end: LedgerDate,
    pub month_totals: PeriodTotalsDto,
    pub savings_balance_cents: i64,
    pub unallocated_balance_cents: i64,
    pub last_7_days: Vec<DailyExpensePointDto>,
    pub active_budgets: Vec<BudgetSummaryDto>,
    pub recent_transactions: Vec<TransactionItemDto>,
    pub is_empty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerListView {
    pub revision: u64,
    pub total_count: u64,
    pub limit: u32,
    pub offset: u32,
    pub has_more: bool,
    pub kind_filter: Option<TransactionKind>,
    pub applied_filter: LedgerFilter,
    pub totals: PeriodTotalsDto,
    pub items: Vec<TransactionItemDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetsView {
    pub revision: u64,
    pub today: LedgerDate,
    pub savings_pool_id: String,
    pub unallocated_pool_id: String,
    pub budgets: Vec<BudgetDetailDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryItemDto {
    pub id: String,
    pub name: String,
    pub is_preset: bool,
    pub tx_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoriesView {
    pub revision: u64,
    pub categories: Vec<CategoryItemDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefundableExpenseOptionDto {
    pub id: String,
    pub accounting_date: LedgerDate,
    pub category_name_snapshot: String,
    pub amount_cents: i64,
    pub refunded_cents: i64,
    pub refundable_cents: i64,
    pub note: String,
    pub linked_budget_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickEntryMetaView {
    pub revision: u64,
    pub today: LedgerDate,
    pub savings_pool_id: String,
    pub unallocated_pool_id: String,
    pub categories: Vec<CategoryItemDto>,
    pub budgets: Vec<BudgetSummaryDto>,
    pub refundable_expenses: Vec<RefundableExpenseOptionDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverdraftWarningDto {
    pub budget_id: String,
    pub budget_name: String,
    pub balance_before_cents: i64,
    pub deducted_amount_cents: i64,
    pub balance_after_cents: i64,
    pub overdraft_amount_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedMutationDto {
    pub plan_token: String,
    pub expected_revision: u64,
    pub command_kind: String,
    pub requires_confirmation: bool,
    pub warnings: Vec<OverdraftWarningDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolSummaryDto {
    pub id: String,
    pub kind: String,
    pub budget_id: Option<String>,
    pub name: String,
    pub balance_cents: i64,
    pub deficit_cents: i64,
    pub available_lot_cents: i64,
    pub active_lot_count: u64,
    #[serde(default)]
    pub is_archived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FundLotViewDto {
    pub id: String,
    pub pool_id: String,
    pub pool_name: String,
    pub origin_operation_id: String,
    pub parent_lot_id: Option<String>,
    pub initial_amount_cents: i64,
    pub remaining_cents: i64,
    pub created_order: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferHistoryItemDto {
    pub operation_id: String,
    pub command_kind: String,
    pub from_pool_ids: Vec<String>,
    pub from_pool_names: Vec<String>,
    pub to_pool_id: String,
    pub to_pool_name: String,
    pub amount_cents: i64,
    pub created_at: i64,
    pub can_recover: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FundsView {
    pub revision: u64,
    pub today: LedgerDate,
    pub savings_pool_id: String,
    pub unallocated_pool_id: String,
    pub savings_balance_cents: i64,
    pub unallocated_balance_cents: i64,
    pub pools: Vec<PoolSummaryDto>,
    pub active_lots: Vec<FundLotViewDto>,
    pub recent_transfers: Vec<TransferHistoryItemDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SameOriginLegDto {
    pub lot_id: String,
    pub pool_id: String,
    pub pool_name: String,
    pub hop_depth: u32,
    pub available_amount_cents: i64,
    pub planned_amount_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceivingShortfallDto {
    pub pool_id: String,
    pub pool_name: String,
    pub consumed_amount_cents: i64,
    pub deficit_absorbed_amount_cents: i64,
    pub total_shortfall_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplacementCandidateDto {
    pub lot_id: String,
    pub pool_id: String,
    pub pool_name: String,
    pub origin_operation_id: String,
    pub created_order: i64,
    pub created_at: i64,
    pub available_amount_cents: i64,
    pub is_from_shortfall_pool: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvenanceTraceNodeDto {
    pub lot_id: String,
    pub parent_lot_id: Option<String>,
    pub pool_id: String,
    pub pool_name: String,
    pub hop_depth: u32,
    pub initial_amount_cents: i64,
    pub remaining_amount_cents: i64,
    pub net_consumed_amount_cents: i64,
    pub transferred_out_amount_cents: i64,
    pub returned_to_target: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryPreviewDto {
    pub revision: u64,
    pub target_pool_id: String,
    pub target_pool_name: String,
    pub original_outflow_cents: i64,
    pub already_returned_to_target_cents: i64,
    pub outstanding_outflow_cents: i64,
    pub requested_amount_cents: i64,
    pub same_origin_available_total_cents: i64,
    pub same_origin_planned_total_cents: i64,
    pub shortfall_amount_cents: i64,
    pub max_replacement_available_cents: i64,
    pub max_recoverable_amount_cents: i64,
    pub is_feasible: bool,
    pub requires_replacement_selection: bool,
    pub same_origin_legs: Vec<SameOriginLegDto>,
    pub receiving_shortfalls: Vec<ReceivingShortfallDto>,
    pub replacement_candidates: Vec<ReplacementCandidateDto>,
    pub trace_nodes: Vec<ProvenanceTraceNodeDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StatisticsGranularity {
    Day,
    Week,
    Month,
    Year,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StatisticsTrendBucket {
    Day,
    Month,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrendPointDto {
    pub key: String,
    pub label: String,
    pub gross_expense_cents: i64,
    pub retroactive_refund_cents: i64,
    pub net_expense_cents: i64,
    pub income_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryBreakdownItemDto {
    pub category_id: Option<String>,
    pub category_name: String,
    pub gross_expense_cents: i64,
    pub retroactive_refunds_cents: i64,
    pub net_expense_cents: i64,
    /// Basis points (0..=10000) computed with integer arithmetic.
    pub share_bps: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonthlySavingsPointDto {
    pub month: String,
    pub label: String,
    pub opening_balance_cents: i64,
    pub inflow_cents: i64,
    pub outflow_cents: i64,
    pub net_change_cents: i64,
    pub closing_balance_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatisticsView {
    pub revision: u64,
    pub granularity: StatisticsGranularity,
    pub trend_bucket: StatisticsTrendBucket,
    pub start_date: LedgerDate,
    pub end_date: LedgerDate,
    pub totals: PeriodTotalsDto,
    pub trend: Vec<TrendPointDto>,
    pub category_breakdown: Vec<CategoryBreakdownItemDto>,
    pub monthly_savings: Vec<MonthlySavingsPointDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissedExpenseOptionDto {
    pub id: String,
    pub accounting_date: LedgerDate,
    pub category_name_snapshot: String,
    pub amount_cents: i64,
    pub refunded_cents: i64,
    pub net_expense_cents: i64,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissedExpensesView {
    pub revision: u64,
    pub budget_id: String,
    pub budget_name: String,
    pub start_date: LedgerDate,
    pub end_date: LedgerDate,
    pub items: Vec<MissedExpenseOptionDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashMemberSummaryDto {
    pub kind: String,
    pub id: String,
    pub title: String,
    pub tx_kind: Option<TransactionKind>,
    pub amount_cents: i64,
    pub accounting_date: Option<LedgerDate>,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashGroupItemDto {
    pub group_id: String,
    pub primary_kind: String,
    pub deleted_at: i64,
    pub purge_after: i64,
    pub remaining_days: u32,
    pub members: Vec<TrashMemberSummaryDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashView {
    pub revision: u64,
    pub now: i64,
    pub groups: Vec<TrashGroupItemDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MutationImpactPreviewDto {
    pub revision: u64,
    pub bundled_refunds: Vec<TrashMemberSummaryDto>,
    pub recovery_previews: Vec<RecoveryPreviewDto>,
    pub overdraft_warnings: Vec<OverdraftWarningDto>,
    pub requires_replacement_selection: bool,
    pub is_feasible: bool,
    pub blocking_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceReportDto {
    pub archived_budget_ids: Vec<String>,
    pub purged_trash_group_ids: Vec<String>,
    #[serde(default)]
    pub recurring_recorded_count: u32,
    #[serde(default)]
    pub recurring_pending_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecurringRuleDto {
    pub id: String,
    pub name: String,
    pub amount_cents: i64,
    pub cadence: RecurringCadence,
    pub execution_mode: RecurringExecutionMode,
    pub start_date: LedgerDate,
    pub next_due_date: Option<LedgerDate>,
    pub category_id: Option<String>,
    pub category_name: String,
    pub budget_ids: Vec<String>,
    pub budget_names: Vec<String>,
    pub note: String,
    pub is_enabled: bool,
    pub pending_count: u64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecurringOccurrenceDto {
    pub id: String,
    pub rule_id: String,
    pub rule_name: String,
    pub amount_cents: i64,
    pub due_date: LedgerDate,
    pub status: RecurringOccurrenceStatus,
    pub transaction_id: Option<String>,
    pub category_id: Option<String>,
    pub category_name: String,
    pub budget_ids: Vec<String>,
    pub budget_names: Vec<String>,
    pub note: String,
    pub attention_reason: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecurringView {
    pub revision: u64,
    pub today: LedgerDate,
    pub rules: Vec<RecurringRuleDto>,
    pub pending_occurrences: Vec<RecurringOccurrenceDto>,
    pub recent_occurrences: Vec<RecurringOccurrenceDto>,
    pub categories: Vec<CategoryItemDto>,
    pub budgets: Vec<BudgetSummaryDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReminderScheduleStatusDto {
    pub daily_reminder_enabled: bool,
    pub empty_day_reminder_enabled: bool,
    pub reminder_hour: u8,
    pub reminder_minute: u8,
    pub has_record_today: bool,
    pub next_fire_at_unix: Option<i64>,
    pub next_fire_kind: Option<ReminderKind>,
    pub next_fire_preview_body: Option<String>,
}
