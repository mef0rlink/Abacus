export type ThemeMode = "system" | "warm" | "dark";
/** Exact signed 64-bit integer cents transmitted losslessly as decimal strings (R35). */
export type ExactCents = string | number;
export type TransactionKind = "expense" | "income" | "refund";
export type BudgetStatus = "future" | "active" | "archived" | "deleted";
export type RouteId =
  | "overview"
  | "ledger"
  | "budgets"
  | "funds"
  | "statistics"
  | "categories"
  | "recurring"
  | "trash"
  | "settings";
export type RecurringExecutionMode = "automatic" | "confirmation";
export type RecurringOccurrenceStatus = "pending" | "recorded" | "skipped" | "failed";
export type RecurringCadence =
  | { kind: "daily" }
  | { kind: "weekly"; weekday_iso: number }
  | { kind: "monthly"; day_of_month: number };
export type ReminderKind = "daily_fixed" | "empty_day_only";
export type StatisticsGranularity = "day" | "week" | "month" | "year" | "custom";
export type StatisticsTrendBucket = "day" | "month";
export type UnlockMethod = "password" | "recovery_key";
export type AutoLockInterval =
  | "immediate"
  | "one_minute"
  | "five_minutes"
  | "fifteen_minutes"
  | "thirty_minutes"
  | "never";
export type BackupFrequency = "daily" | "weekly";

export interface IpcError {
  code: string;
  message: string;
}

export interface UnlockFlowState {
  biometric_available: boolean;
  biometric_enabled: boolean;
  biometric_attempt_in_flight: boolean;
  active_attempt_token: number;
  consecutive_biometric_failures: number;
  biometric_fallback_active: boolean;
  active_method: UnlockMethod;
  focus_password_input: boolean;
  should_auto_prompt_biometric: boolean;
  last_notice: string | null;
}

export interface BootstrapState {
  app: string;
  version: string;
  stage: string;
  currency: string;
  initialized: boolean;
  unlocked: boolean;
  recovery_needed: boolean;
  recovery_message: string | null;
  theme: ThemeMode;
  today: string | null;
  unlock_flow: UnlockFlowState;
  auto_lock_minutes: number;
  biometric_available: boolean;
}

export interface CompleteOnboardingRequest {
  password: string;
  recovery_key: string;
  enable_windows_hello: boolean;
  theme: ThemeMode;
  daily_reminder_enabled: boolean;
  empty_day_reminder_enabled: boolean;
  reminder_hour: number;
  reminder_minute: number;
  first_budget: CreateBudgetRequest | null;
}

export interface SecuritySettings {
  require_authentication_at_launch: boolean;
  auto_lock: AutoLockInterval;
  windows_hello_enabled: boolean;
  automatic_backup: boolean;
  backup_frequency: BackupFrequency;
  backup_hour: number;
  backup_minute: number;
  backup_directory: string | null;
  last_backup_at: number | null;
  automatic_backup_enabled_at: number | null;
  appearance_theme: ThemeMode;
  daily_reminder_enabled: boolean;
  empty_day_reminder_enabled: boolean;
  reminder_hour: number;
  reminder_minute: number;
  global_hotkey_enabled?: boolean;
  minimize_to_tray_on_close?: boolean;
}

export interface DesktopHooksStatus {
  supported: boolean;
  tray_active: boolean;
  hotkey_active: boolean;
  session_lock_listener_active: boolean;
  tray_error: string | null;
  hotkey_error: string | null;
  session_lock_error: string | null;
}

export interface SecuritySettingsView {
  settings: SecuritySettings;
  has_backup_password: boolean;
  biometric_available: boolean;
  auto_backup_last_error?: string | null;
  auto_backup_pending_retry?: boolean;
  desktop_hooks?: DesktopHooksStatus;
}

export interface BackupSummary {
  created_at: number;
  schema_version: number;
  transaction_count: number;
  budget_count: number;
  category_count: number;
  revision: number;
}

export interface BackupFileEntry {
  file_name: string;
  path: string;
  size_bytes: number;
  is_safety: boolean;
  created_at: number;
}

export interface BackupPreviewDto extends BackupSummary {
  canonical_path: string;
  file_sha256: string;
  import_warnings?: string[];
}

export interface UnlockAttemptResult {
  bootstrap: BootstrapState;
  unlocked: boolean;
  error: IpcError | null;
}

export interface RestoreResultDto {
  bootstrap: BootstrapState;
  summary: BackupSummary;
  new_recovery_key: string;
  safety_backup_path: string | null;
  preserved_generation_path: string | null;
  safety_backup_used_import_password: boolean;
  import_warnings?: string[];
  launch_auth_reset_to_required?: boolean;
}

export interface PeriodTotalsDto {
  gross_expense_cents: ExactCents;
  retroactive_refunds_cents: ExactCents;
  net_expense_cents: ExactCents;
  total_income_cents: ExactCents;
  net_cashflow_cents: ExactCents;
  period_refund_arrivals_cents: ExactCents;
}

export interface DailyExpensePointDto {
  date: string;
  label: string;
  gross_expense_cents: ExactCents;
  retroactive_refund_cents: ExactCents;
  net_expense_cents: ExactCents;
}

export interface LinkedBudgetTagDto {
  budget_id: string;
  budget_name: string;
  deducted_amount_cents: number;
  is_deleted?: boolean;
}

export interface InvalidLinkedBudgetDto {
  budget_id: string;
  budget_name: string;
}

export interface BudgetDeletePreviewDto {
  revision: number;
  budget_id: string;
  budget_name: string;
  remaining_balance_cents: ExactCents;
  external_funded_remaining_cents: ExactCents;
  active_linked_expense_count: number;
  trashed_linked_expense_group_count: number;
  requires_evacuation: boolean;
  savings_pool_id: string;
  unallocated_pool_id: string;
}

export interface BudgetOutOfRangeExpenseDto {
  expense_id: string;
  accounting_date: string;
  category_name_snapshot: string;
  amount_cents: number;
  refunded_cents: number;
  net_expense_cents: number;
  note: string;
}

export interface UpdateBudgetPreviewDto {
  revision: number;
  budget_id: string;
  budget_name: string;
  old_start_date: string;
  old_end_date: string;
  new_start_date: string;
  new_end_date: string;
  out_of_range_expenses: BudgetOutOfRangeExpenseDto[];
}

export interface PurgeTrashGroupPreviewDto {
  revision: number;
  group_id: string;
  has_budget_member: boolean;
  budget_id: string | null;
  budget_name: string | null;
  remaining_balance_cents: ExactCents;
  external_funded_remaining_cents: ExactCents;
  active_linked_expense_count: number;
  trashed_linked_expense_group_count: number;
  trashed_allocated_income_group_count: number;
  requires_evacuation: boolean;
  savings_pool_id: string;
  unallocated_pool_id: string;
}

export interface IncomeAllocationViewDto {
  target_pool_id: string;
  target_name: string;
  target_kind: string;
  amount_cents: number;
}

export interface TransactionItemDto {
  id: string;
  kind: TransactionKind;
  amount_cents: number;
  occurred_at: number;
  accounting_date: string;
  recorded_at: number;
  category_id: string | null;
  category_name_snapshot: string;
  original_expense_id: string | null;
  note: string;
  linked_budgets: LinkedBudgetTagDto[];
  income_allocations: IncomeAllocationViewDto[];
  refunded_cents: number;
  refundable_cents: number;
}

export interface BudgetChangeDto {
  id: string;
  old_name: string;
  new_name: string;
  old_amount_cents: number;
  new_amount_cents: number;
  old_start_date: string;
  old_end_date: string;
  new_start_date: string;
  new_end_date: string;
  changed_at: number;
}

export interface BudgetSummaryDto {
  id: string;
  pool_id: string;
  name: string;
  amount_cents: number;
  total_funded_cents: ExactCents;
  balance_cents: ExactCents;
  spent_cents: ExactCents;
  start_date: string;
  end_date: string;
  status: BudgetStatus;
  is_overdraft: boolean;
  lifecycle_generation: number;
  settled_carried_cents: ExactCents;
}

export interface BudgetDetailDto extends BudgetSummaryDto {
  change_count: number;
}

export interface BudgetChangesPageView {
  revision: number;
  budget_id: string;
  total_count: number;
  limit: number;
  offset: number;
  has_more: boolean;
  items: BudgetChangeDto[];
}

export interface LedgerFilter {
  kind: TransactionKind | null;
  start_date: string | null;
  end_date: string | null;
  category_id: string | null;
  budget_id: string | null;
  keyword: string | null;
}

export interface OverviewView {
  revision: number;
  today: string;
  month_start: string;
  month_end: string;
  month_totals: PeriodTotalsDto;
  savings_balance_cents: ExactCents;
  unallocated_balance_cents: ExactCents;
  last_7_days: DailyExpensePointDto[];
  active_budgets: BudgetSummaryDto[];
  active_budgets_total_count?: number;
  recent_transactions: TransactionItemDto[];
  is_empty: boolean;
}

export interface LedgerListView {
  revision: number;
  total_count: number;
  limit: number;
  offset: number;
  has_more: boolean;
  kind_filter: TransactionKind | null;
  applied_filter: LedgerFilter;
  totals: PeriodTotalsDto;
  items: TransactionItemDto[];
}

export interface BudgetsView {
  revision: number;
  today: string;
  savings_pool_id: string;
  unallocated_pool_id: string;
  total_count?: number;
  limit?: number;
  offset?: number;
  has_more?: boolean;
  budgets: BudgetDetailDto[];
}

export interface CategoryItemDto {
  id: string;
  name: string;
  is_preset: boolean;
  tx_count: number;
}

export interface CategoriesView {
  revision: number;
  total_count?: number;
  limit?: number;
  offset?: number;
  has_more?: boolean;
  categories: CategoryItemDto[];
}

export interface CategoryOptionsPageView {
  revision: number;
  total_count: number;
  limit: number;
  offset: number;
  has_more: boolean;
  items: CategoryItemDto[];
  selected_items?: CategoryItemDto[];
}

export interface BudgetOptionsPageView {
  revision: number;
  today: string;
  total_count: number;
  limit: number;
  offset: number;
  has_more: boolean;
  items: BudgetSummaryDto[];
  selected_items?: BudgetSummaryDto[];
}

export interface RefundableExpenseOptionDto {
  id: string;
  accounting_date: string;
  category_name_snapshot: string;
  amount_cents: number;
  refunded_cents: number;
  refundable_cents: number;
  note: string;
  linked_budget_names: string[];
}

export interface QuickEntryMetaView {
  revision: number;
  today: string;
  savings_pool_id: string;
  unallocated_pool_id: string;
  categories: CategoryItemDto[];
  categories_total_count?: number;
  categories_has_more?: boolean;
  budgets: BudgetSummaryDto[];
  budgets_total_count?: number;
  budgets_has_more?: boolean;
  refundable_expenses: RefundableExpenseOptionDto[];
  missing_selected_category_ids?: string[];
  missing_selected_budget_ids?: string[];
  missing_selected_pool_ids?: string[];
  selected_ids_truncated?: boolean;
}

export interface OverdraftWarningDto {
  budget_id: string;
  budget_name: string;
  balance_before_cents: ExactCents;
  deducted_amount_cents: ExactCents;
  balance_after_cents: ExactCents;
  overdraft_amount_cents: ExactCents;
}

export interface PreparedMutationDto {
  plan_token: string;
  expected_revision: number;
  command_kind: string;
  requires_confirmation: boolean;
  warnings: OverdraftWarningDto[];
}

export type InteractiveSaveOutcomeDto =
  | {
      status: "committed";
      result: CommitResult;
    }
  | {
      status: "needs_confirmation";
      prepared: PreparedMutationDto;
    };

export interface CommitResult {
  operation_id: string;
  revision: number;
  idempotent_replay: boolean;
}

export interface ExpenseRequest {
  amount_yuan: string;
  accounting_date: string;
  category_id: string | null;
  budget_ids: string[];
  note: string;
}

export interface IncomeAllocationRequest {
  target_pool_id: string;
  amount_yuan: string;
}

export interface IncomeRequest {
  amount_yuan: string;
  accounting_date: string;
  category_id: string | null;
  allocations: IncomeAllocationRequest[];
  note: string;
}

export interface RefundRequest {
  original_expense_id: string;
  amount_yuan: string;
  accounting_date: string;
  note: string;
}

export interface CreateBudgetRequest {
  name: string;
  amount_yuan: string;
  start_date: string;
  end_date: string;
}

export interface UpdateBudgetRequest {
  budget_id: string;
  name: string;
  amount_yuan: string;
  start_date: string;
  end_date: string;
  unlink_out_of_range_expense_ids?: string[];
  confirm_keep_out_of_range_expenses?: boolean;
  expected_revision?: number | null;
}

export interface PoolSummaryDto {
  id: string;
  kind: string;
  budget_id: string | null;
  name: string;
  balance_cents: ExactCents;
  deficit_cents: ExactCents;
  available_lot_cents: ExactCents;
  active_lot_count: number;
  is_archived: boolean;
}

export interface FundLotViewDto {
  id: string;
  pool_id: string;
  pool_name: string;
  origin_operation_id: string;
  parent_lot_id: string | null;
  initial_amount_cents: number;
  remaining_cents: number;
  created_order: number;
  created_at: number;
}

export interface TransferHistoryItemDto {
  operation_id: string;
  command_kind: string;
  from_pool_ids: string[];
  from_pool_names: string[];
  to_pool_id: string;
  to_pool_name: string;
  amount_cents: number;
  created_at: number;
  can_recover: boolean;
}

export interface PoolOptionsPageView {
  revision: number;
  today: string;
  total_count: number;
  limit: number;
  offset: number;
  has_more: boolean;
  items: PoolSummaryDto[];
  selected_items?: PoolSummaryDto[];
}

export interface FundsView {
  revision: number;
  today: string;
  savings_pool_id: string;
  unallocated_pool_id: string;
  savings_balance_cents: ExactCents;
  unallocated_balance_cents: ExactCents;
  singleton_pools?: PoolSummaryDto[];
  pools_total_count?: number;
  pools_limit?: number;
  pools_offset?: number;
  pools_has_more?: boolean;
  pools: PoolSummaryDto[];
  active_lots: FundLotViewDto[];
  recent_transfers: TransferHistoryItemDto[];
}

export interface SameOriginLegDto {
  lot_id: string;
  pool_id: string;
  pool_name: string;
  hop_depth: number;
  available_amount_cents: number;
  planned_amount_cents: number;
}

export interface ReceivingShortfallDto {
  pool_id: string;
  pool_name: string;
  consumed_amount_cents: ExactCents;
  deficit_absorbed_amount_cents: ExactCents;
  total_shortfall_cents: ExactCents;
}

export interface ReplacementCandidateDto {
  lot_id: string;
  pool_id: string;
  pool_name: string;
  origin_operation_id: string;
  created_order: number;
  created_at: number;
  available_amount_cents: number;
  is_from_shortfall_pool: boolean;
}

export interface ProvenanceTraceNodeDto {
  lot_id: string;
  parent_lot_id: string | null;
  pool_id: string;
  pool_name: string;
  hop_depth: number;
  initial_amount_cents: number;
  remaining_amount_cents: number;
  net_consumed_amount_cents: number;
  transferred_out_amount_cents: number;
  returned_to_target: boolean;
}

export interface RecoveryPreviewDto {
  revision: number;
  target_pool_id: string;
  target_pool_name: string;
  original_outflow_cents: ExactCents;
  already_returned_to_target_cents: ExactCents;
  outstanding_outflow_cents: ExactCents;
  requested_amount_cents: ExactCents;
  same_origin_available_total_cents: ExactCents;
  same_origin_planned_total_cents: ExactCents;
  shortfall_amount_cents: ExactCents;
  max_replacement_available_cents: ExactCents;
  max_recoverable_amount_cents: ExactCents;
  is_feasible: boolean;
  requires_replacement_selection: boolean;
  same_origin_legs: SameOriginLegDto[];
  receiving_shortfalls: ReceivingShortfallDto[];
  replacement_candidates: ReplacementCandidateDto[];
  trace_nodes: ProvenanceTraceNodeDto[];
}

export interface TransferFundsRequest {
  from_pool_id: string;
  to_pool_id: string;
  amount_yuan: string;
}

export interface PreviewRecoveryRequest {
  target_pool_id: string;
  transfer_operation_id: string;
  requested_amount_yuan: string | null;
}

export interface ReplacementSelectionRequest {
  lot_id: string;
  amount_yuan: string;
}

export interface PoolReplacementsRequest {
  pool_id: string;
  selections: ReplacementSelectionRequest[];
}

export interface RecoverFundsRequest {
  target_pool_id: string;
  transfer_operation_id: string;
  requested_amount_yuan: string | null;
  replacement_selections: ReplacementSelectionRequest[];
  expected_revision: number | null;
}

export interface TrendPointDto {
  key: string;
  label: string;
  gross_expense_cents: ExactCents;
  retroactive_refund_cents: ExactCents;
  net_expense_cents: ExactCents;
  income_cents: ExactCents;
}

export interface CategoryBreakdownItemDto {
  category_id: string | null;
  category_name: string;
  gross_expense_cents: ExactCents;
  retroactive_refunds_cents: ExactCents;
  net_expense_cents: ExactCents;
  share_bps: number;
}

export interface MonthlySavingsPointDto {
  month: string;
  label: string;
  opening_balance_cents: ExactCents;
  inflow_cents: ExactCents;
  outflow_cents: ExactCents;
  net_change_cents: ExactCents;
  closing_balance_cents: ExactCents;
}

export interface StatisticsView {
  revision: number;
  granularity: StatisticsGranularity;
  trend_bucket: StatisticsTrendBucket;
  start_date: string;
  end_date: string;
  totals: PeriodTotalsDto;
  trend: TrendPointDto[];
  category_breakdown: CategoryBreakdownItemDto[];
  monthly_savings: MonthlySavingsPointDto[];
}

export interface StatisticsRequest {
  granularity: StatisticsGranularity;
  anchor_date: string;
  custom_start: string | null;
  custom_end: string | null;
}

export interface MissedExpenseOptionDto {
  id: string;
  accounting_date: string;
  category_name_snapshot: string;
  amount_cents: number;
  refunded_cents: number;
  net_expense_cents: number;
  note: string;
}

export interface MissedExpensesView {
  revision: number;
  budget_id: string;
  budget_name: string;
  start_date: string;
  end_date: string;
  total_count: number;
  limit: number;
  offset: number;
  has_more: boolean;
  items: MissedExpenseOptionDto[];
}

export interface TrashMemberSummaryDto {
  kind: string;
  id: string;
  title: string;
  tx_kind: TransactionKind | null;
  amount_cents: number;
  accounting_date: string | null;
  note: string;
}

export interface TrashGroupItemDto {
  group_id: string;
  primary_kind: string;
  deleted_at: number;
  purge_after: number;
  remaining_days: number;
  members: TrashMemberSummaryDto[];
}

export interface TrashView {
  revision: number;
  now: number;
  total_count?: number;
  limit?: number;
  offset?: number;
  has_more?: boolean;
  groups: TrashGroupItemDto[];
}

export interface MutationImpactPreviewDto {
  revision: number;
  bundled_refunds: TrashMemberSummaryDto[];
  recovery_previews: RecoveryPreviewDto[];
  overdraft_warnings: OverdraftWarningDto[];
  invalid_linked_budgets?: InvalidLinkedBudgetDto[];
  requires_replacement_selection: boolean;
  is_feasible: boolean;
  blocking_reason: string | null;
}

export type UpdateTransactionPayloadRequest =
  | {
      kind: "expense";
      amount_yuan: string;
      accounting_date: string;
      category_id: string | null;
      budget_ids: string[];
      note: string;
    }
  | {
      kind: "income";
      amount_yuan: string;
      accounting_date: string;
      category_id: string | null;
      allocations: IncomeAllocationRequest[];
      note: string;
    }
  | {
      kind: "refund";
      amount_yuan: string;
      accounting_date: string;
      note: string;
    };

export interface ExtendBudgetRequest {
  budget_id: string;
  new_end_date: string;
  replacement_selections: ReplacementSelectionRequest[];
  expected_revision: number | null;
}

export interface RetroactiveExpenseRequest {
  expense: ExpenseRequest;
  replacement_selections: PoolReplacementsRequest[];
  expected_revision: number | null;
}

export interface UpdateTransactionRequest {
  transaction_id: string;
  payload: UpdateTransactionPayloadRequest;
  replacement_selections: PoolReplacementsRequest[];
  expected_revision: number | null;
}

export interface SoftDeleteTransactionRequest {
  transaction_id: string;
  replacement_selections: PoolReplacementsRequest[];
  expected_revision: number | null;
}

export interface RestoreTrashGroupRequest {
  group_id: string;
  replacement_selections: PoolReplacementsRequest[];
  expected_revision: number | null;
  unlink_deleted_budgets?: boolean;
}

export interface MaintenanceReportDto {
  archived_budget_ids: string[];
  purged_trash_group_ids: string[];
  recurring_recorded_count?: number;
  recurring_pending_count?: number;
}

export interface RecurringRuleDto {
  id: string;
  name: string;
  amount_cents: number;
  cadence: RecurringCadence;
  execution_mode: RecurringExecutionMode;
  start_date: string;
  schedule_effective_from?: string | null;
  next_due_date: string | null;
  category_id: string | null;
  category_name: string;
  budget_ids: string[];
  budget_names: string[];
  note: string;
  is_enabled: boolean;
  pending_count: number;
  skipped_before_window_start?: string | null;
  skipped_before_window_end?: string | null;
  skipped_before_window_count?: number;
  rule_fingerprint?: string;
  created_at: number;
  updated_at: number;
}

export interface UpdateRecurringRulePreviewDto {
  rule_id: string;
  today: string;
  default_effective_from: string | null;
  next_due_date_future_only: string | null;
  old_amount_cents: number;
  new_amount_cents: number;
  old_cadence: RecurringCadence;
  new_cadence: RecurringCadence;
  old_execution_mode: RecurringExecutionMode;
  new_execution_mode: RecurringExecutionMode;
  old_start_date: string;
  new_start_date: string;
  old_is_enabled: boolean;
  new_is_enabled: boolean;
  template_changed: boolean;
  backfill_candidate_count: number;
  backfill_total_amount_cents: ExactCents;
  backfill_first_date: string | null;
  backfill_last_date: string | null;
  backfill_sample_dates: string[];
  backfill_truncated_before_window_count: number;
  preview_digest: string;
}

export interface RecurringOccurrenceDto {
  id: string;
  rule_id: string;
  rule_name: string;
  amount_cents: number;
  due_date: string;
  status: RecurringOccurrenceStatus;
  transaction_id: string | null;
  category_id: string | null;
  category_name: string;
  budget_ids: string[];
  budget_names: string[];
  note: string;
  attention_reason: string | null;
  rule_fingerprint?: string;
  created_at: number;
}

export interface RecurringView {
  revision: number;
  today: string;
  rules: RecurringRuleDto[];
  rules_total_count?: number;
  enabled_rules_count?: number;
  rules_limit?: number;
  rules_offset?: number;
  rules_has_more?: boolean;
  pending_occurrences: RecurringOccurrenceDto[];
  pending_total_count: number;
  pending_limit: number;
  pending_offset: number;
  pending_has_more: boolean;
  recent_occurrences: RecurringOccurrenceDto[];
  categories: CategoryItemDto[];
  categories_total_count?: number;
  categories_has_more?: boolean;
  budgets: BudgetSummaryDto[];
  budgets_total_count?: number;
  budgets_has_more?: boolean;
}

export interface RecurringRuleRequest {
  name: string;
  amount_yuan: string;
  cadence: RecurringCadence;
  execution_mode: RecurringExecutionMode;
  start_date: string;
  category_id: string | null;
  budget_ids: string[];
  note: string;
  is_enabled: boolean;
  idempotency_key?: string | null;
}

export interface PreviewUpdateRecurringRuleRequest
  extends Omit<RecurringRuleRequest, "idempotency_key"> {
  rule_id: string;
}

export interface UpdateRecurringRuleRequest
  extends Omit<RecurringRuleRequest, "idempotency_key"> {
  rule_id: string;
  backfill_past_due?: boolean;
  confirmed_preview_digest?: string | null;
}

export interface ReminderScheduleStatusDto {
  daily_reminder_enabled: boolean;
  empty_day_reminder_enabled: boolean;
  reminder_hour: number;
  reminder_minute: number;
  has_record_today: boolean;
  next_fire_at_unix: number | null;
  next_fire_kind: ReminderKind | null;
  next_fire_preview_body: string | null;
}
