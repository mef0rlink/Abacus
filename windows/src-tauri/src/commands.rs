use abacus_core::application::view_state::{
    BudgetChangesPageView, BudgetDeletePreviewDto, BudgetOptionsPageView, BudgetsView,
    CategoriesView, CategoryOptionsPageView, FundsView, InteractiveSaveOutcomeDto, LedgerListView,
    MaintenanceReportDto, MissedExpensesView, MutationImpactPreviewDto, OverviewView,
    PoolOptionsPageView, PreparedMutationDto, PurgeTrashGroupPreviewDto, QuickEntryMetaView,
    RecoveryPreviewDto, RecurringRuleDto, RecurringView, ReminderScheduleStatusDto, StatisticsView,
    ThemeMode, TrashView, UpdateBudgetPreviewDto, UpdateRecurringRulePreviewDto,
};
use abacus_core::application::{
    BackupSummary, CommitResult, SecuritySettings, UnlockFlowState, UnlockMethod,
};
use abacus_data::BackupFileEntry;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

use crate::composition::{
    AppComposition, ArchiveBudgetRequest, AttachExpensesRequest, BackupPreviewDto, BootstrapState,
    CompleteOnboardingRequest, ConfirmRecurringOccurrenceRequest, CreateBudgetRequest,
    CreateCategoryRequest, DeleteCategoryRequest, ExpenseRequest, ExtendBudgetRequest,
    IncomeRequest, IpcError, LedgerFilterRequest, PreviewExtendBudgetRequest,
    PreviewRecoveryRequest, PreviewUpdateBudgetRequest, PreviewUpdateRecurringRuleRequest,
    PreviewUpdateTransactionRequest, PurgeTrashGroupRequest, RecoverFundsRequest,
    RecurringRuleRequest, RefundRequest, RenameCategoryRequest, RestoreResultDto,
    RestoreTrashGroupRequest, RetroactiveExpenseRequest, SecuritySettingsView,
    SoftDeleteBudgetRequest, SoftDeleteTransactionRequest, StatisticsRequest, TransferFundsRequest,
    UnlockAttemptResult, UpdateBudgetRequest, UpdateRecurringRuleRequest, UpdateTransactionRequest,
};
use crate::{quick_entry_window, theme_icons, windows_hooks};

#[derive(Debug, Serialize)]
pub struct P0Status {
    app: &'static str,
    version: &'static str,
    stage: &'static str,
    currency: &'static str,
    min_kdf_iterations: u32,
}

#[tauri::command]
pub fn p0_status() -> P0Status {
    P0Status {
        app: "Abacus",
        version: env!("CARGO_PKG_VERSION"),
        stage: "P7",
        currency: abacus_core::fixture::EXPECTED_CURRENCY,
        min_kdf_iterations: abacus_data::PBKDF2_MIN_ITERATIONS,
    }
}

fn sync_desktop_shell(app: &AppHandle, state: &AppComposition, theme: ThemeMode) {
    theme_icons::apply_theme_icons(app, theme);
    state.notify_tray_theme(theme);
    state.notify_hotkey_enabled(state.effective_hotkey_enabled());
}

#[tauri::command]
pub fn bootstrap(
    app: AppHandle,
    state: State<'_, AppComposition>,
) -> Result<BootstrapState, IpcError> {
    let boot = state.bootstrap()?;
    if boot.unlocked {
        sync_desktop_shell(&app, &state, boot.theme);
    }
    Ok(boot)
}

/// R04: Shared lock execution helper ensuring both main and quick-entry windows re-enable
/// capture protection and receive `abacus://session-locked` across manual, idle, tray, and Win+L locks.
pub fn execute_lock_with_effects<P, E>(
    state: &AppComposition,
    is_system_lock: bool,
    mut protect_window: P,
    mut emit_locked: E,
) -> Result<(), IpcError>
where
    P: FnMut(&str, bool),
    E: FnMut(&str),
{
    for label in ["main", quick_entry_window::QUICK_ENTRY_WINDOW_LABEL] {
        protect_window(label, true);
    }
    let res = if is_system_lock {
        state.handle_system_session_lock()
    } else {
        state.lock_session()
    };
    if res.is_ok() {
        emit_locked("abacus://session-locked");
    }
    res
}

pub(crate) fn lock_session_and_broadcast(
    app: &AppHandle,
    state: &AppComposition,
    is_system_lock: bool,
) -> Result<(), IpcError> {
    execute_lock_with_effects(
        state,
        is_system_lock,
        |label, protected| {
            if let Some(win) = app.get_webview_window(label) {
                windows_hooks::apply_content_protection(&win, protected);
            }
        },
        |event| {
            let _ = app.emit(event, ());
        },
    )
}

#[tauri::command]
pub fn lock_session(app: AppHandle, state: State<'_, AppComposition>) -> Result<(), IpcError> {
    lock_session_and_broadcast(&app, &state, false)
}

#[tauri::command]
pub fn run_maintenance(state: State<'_, AppComposition>) -> Result<MaintenanceReportDto, IpcError> {
    state.run_maintenance()
}

#[tauri::command]
pub fn set_theme(
    app: AppHandle,
    state: State<'_, AppComposition>,
    theme: ThemeMode,
) -> Result<ThemeMode, IpcError> {
    let saved = state.set_theme(theme)?;
    theme_icons::apply_theme_icons(&app, saved);
    state.notify_tray_theme(saved);
    let _ = app.emit("abacus://theme-changed", saved);
    Ok(saved)
}

#[tauri::command]
pub fn get_overview(state: State<'_, AppComposition>) -> Result<OverviewView, IpcError> {
    state.get_overview()
}

#[tauri::command]
pub fn get_ledger_page(
    state: State<'_, AppComposition>,
    kind_filter: Option<String>,
    filter: Option<LedgerFilterRequest>,
    limit: u32,
    offset: u32,
) -> Result<LedgerListView, IpcError> {
    state.get_ledger_page(kind_filter, filter, limit, offset)
}

#[tauri::command]
pub fn get_budgets_view(
    state: State<'_, AppComposition>,
    keyword: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<BudgetsView, IpcError> {
    state.get_budgets_view_paged(keyword, limit, offset)
}

#[tauri::command]
pub fn get_budget_changes(
    state: State<'_, AppComposition>,
    budget_id: String,
    limit: u32,
    offset: u32,
) -> Result<BudgetChangesPageView, IpcError> {
    state.get_budget_changes(budget_id, limit, offset)
}

#[tauri::command]
pub fn get_statistics_view(
    state: State<'_, AppComposition>,
    req: StatisticsRequest,
) -> Result<StatisticsView, IpcError> {
    state.get_statistics_view(req)
}

#[tauri::command]
pub fn get_missed_expenses_for_budget(
    state: State<'_, AppComposition>,
    budget_id: String,
    window_start: Option<String>,
    window_end: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<MissedExpensesView, IpcError> {
    state.get_missed_expenses_for_budget(budget_id, window_start, window_end, limit, offset)
}

#[tauri::command]
pub fn preview_update_budget(
    state: State<'_, AppComposition>,
    req: PreviewUpdateBudgetRequest,
) -> Result<UpdateBudgetPreviewDto, IpcError> {
    state.preview_update_budget(req)
}

#[tauri::command]
pub fn get_trash_view(
    state: State<'_, AppComposition>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<TrashView, IpcError> {
    state.get_trash_view_paged(limit, offset)
}

#[tauri::command]
pub fn get_categories_view(
    state: State<'_, AppComposition>,
    keyword: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<CategoriesView, IpcError> {
    state.get_categories_view_paged(keyword, limit, offset)
}

#[tauri::command]
pub fn get_category_options(
    state: State<'_, AppComposition>,
    keyword: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
    selected_ids: Option<Vec<String>>,
) -> Result<CategoryOptionsPageView, IpcError> {
    state.get_category_options(keyword, limit, offset, selected_ids)
}

#[tauri::command]
pub fn get_budget_options(
    state: State<'_, AppComposition>,
    keyword: Option<String>,
    include_archived: Option<bool>,
    limit: Option<u32>,
    offset: Option<u32>,
    selected_budget_ids: Option<Vec<String>>,
    selected_pool_ids: Option<Vec<String>>,
) -> Result<BudgetOptionsPageView, IpcError> {
    state.get_budget_options(
        keyword,
        include_archived,
        limit,
        offset,
        selected_budget_ids,
        selected_pool_ids,
    )
}

#[tauri::command]
pub fn get_quick_entry_meta(
    state: State<'_, AppComposition>,
    selected_expense_id: Option<String>,
    selected_category_id: Option<String>,
    selected_budget_ids: Option<Vec<String>>,
    selected_pool_ids: Option<Vec<String>>,
) -> Result<QuickEntryMetaView, IpcError> {
    state.get_quick_entry_meta_with_selected(
        selected_expense_id,
        selected_category_id,
        selected_budget_ids.unwrap_or_default(),
        selected_pool_ids.unwrap_or_default(),
    )
}

#[tauri::command]
pub fn get_funds_view(
    state: State<'_, AppComposition>,
    keyword: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<FundsView, IpcError> {
    state.get_funds_view_paged(keyword, limit, offset)
}

#[tauri::command]
pub fn get_pool_options(
    state: State<'_, AppComposition>,
    keyword: Option<String>,
    include_archived: Option<bool>,
    limit: Option<u32>,
    offset: Option<u32>,
    selected_pool_ids: Option<Vec<String>>,
) -> Result<PoolOptionsPageView, IpcError> {
    state.get_pool_options(keyword, include_archived, limit, offset, selected_pool_ids)
}

#[tauri::command]
pub fn preview_fund_recovery(
    state: State<'_, AppComposition>,
    req: PreviewRecoveryRequest,
) -> Result<RecoveryPreviewDto, IpcError> {
    state.preview_fund_recovery(req)
}

#[tauri::command]
pub fn preview_extend_budget(
    state: State<'_, AppComposition>,
    req: PreviewExtendBudgetRequest,
) -> Result<MutationImpactPreviewDto, IpcError> {
    state.preview_extend_budget(req)
}

#[tauri::command]
pub fn preview_expense_retroactive(
    state: State<'_, AppComposition>,
    req: ExpenseRequest,
) -> Result<MutationImpactPreviewDto, IpcError> {
    state.preview_expense_retroactive(req)
}

#[tauri::command]
pub fn preview_update_transaction(
    state: State<'_, AppComposition>,
    req: PreviewUpdateTransactionRequest,
) -> Result<MutationImpactPreviewDto, IpcError> {
    state.preview_update_transaction(req)
}

#[tauri::command]
pub fn preview_soft_delete_transaction(
    state: State<'_, AppComposition>,
    transaction_id: String,
) -> Result<MutationImpactPreviewDto, IpcError> {
    state.preview_soft_delete_transaction(transaction_id)
}

#[tauri::command]
pub fn preview_restore_trash_group(
    state: State<'_, AppComposition>,
    group_id: String,
) -> Result<MutationImpactPreviewDto, IpcError> {
    state.preview_restore_trash_group(group_id)
}

#[tauri::command]
pub fn prepare_expense(
    state: State<'_, AppComposition>,
    req: ExpenseRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_expense(req)
}

#[tauri::command]
pub fn prepare_expense_retroactive(
    state: State<'_, AppComposition>,
    req: RetroactiveExpenseRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_expense_retroactive(req)
}

#[tauri::command]
pub fn prepare_income(
    state: State<'_, AppComposition>,
    req: IncomeRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_income(req)
}

#[tauri::command]
pub fn prepare_refund(
    state: State<'_, AppComposition>,
    req: RefundRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_refund(req)
}

#[tauri::command]
pub fn prepare_update_transaction(
    state: State<'_, AppComposition>,
    req: UpdateTransactionRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_update_transaction(req)
}

#[tauri::command]
pub fn prepare_soft_delete_transaction(
    state: State<'_, AppComposition>,
    req: SoftDeleteTransactionRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_soft_delete_transaction(req)
}

#[tauri::command]
pub fn prepare_create_budget(
    state: State<'_, AppComposition>,
    req: CreateBudgetRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_create_budget(req)
}

#[tauri::command]
pub fn prepare_update_budget(
    state: State<'_, AppComposition>,
    req: UpdateBudgetRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_update_budget(req)
}

#[tauri::command]
pub fn prepare_archive_budget(
    state: State<'_, AppComposition>,
    req: ArchiveBudgetRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_archive_budget(req)
}

#[tauri::command]
pub fn prepare_extend_budget(
    state: State<'_, AppComposition>,
    req: ExtendBudgetRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_extend_budget(req)
}

#[tauri::command]
pub fn prepare_attach_expenses_to_budget(
    state: State<'_, AppComposition>,
    req: AttachExpensesRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_attach_expenses_to_budget(req)
}

#[tauri::command]
pub fn preview_soft_delete_budget(
    state: State<'_, AppComposition>,
    budget_id: String,
) -> Result<BudgetDeletePreviewDto, IpcError> {
    state.preview_soft_delete_budget(&budget_id)
}

#[tauri::command]
pub fn prepare_soft_delete_budget(
    state: State<'_, AppComposition>,
    req: SoftDeleteBudgetRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_soft_delete_budget(req)
}

#[tauri::command]
pub fn prepare_restore_trash_group(
    state: State<'_, AppComposition>,
    req: RestoreTrashGroupRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_restore_trash_group(req)
}

#[tauri::command]
pub fn preview_purge_trash_group(
    state: State<'_, AppComposition>,
    group_id: String,
) -> Result<PurgeTrashGroupPreviewDto, IpcError> {
    state.preview_purge_trash_group(&group_id)
}

#[tauri::command]
pub fn prepare_purge_trash_group(
    state: State<'_, AppComposition>,
    req: PurgeTrashGroupRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_purge_trash_group(req)
}

#[tauri::command]
pub fn prepare_create_category(
    state: State<'_, AppComposition>,
    req: CreateCategoryRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_create_category(req)
}

#[tauri::command]
pub fn prepare_rename_category(
    state: State<'_, AppComposition>,
    req: RenameCategoryRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_rename_category(req)
}

#[tauri::command]
pub fn prepare_delete_category(
    state: State<'_, AppComposition>,
    req: DeleteCategoryRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_delete_category(req)
}

#[tauri::command]
pub fn prepare_transfer_funds(
    state: State<'_, AppComposition>,
    req: TransferFundsRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_transfer_funds(req)
}

#[tauri::command]
pub fn prepare_recover_funds(
    state: State<'_, AppComposition>,
    req: RecoverFundsRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_recover_funds(req)
}

#[tauri::command]
pub fn commit_plan(
    app: AppHandle,
    state: State<'_, AppComposition>,
    plan_token: String,
    idempotency_key: String,
    confirmed: bool,
) -> Result<CommitResult, IpcError> {
    let res = state.commit_plan(&plan_token, &idempotency_key, confirmed)?;
    let _ = app.emit("abacus://ledger-changed", ());
    Ok(res)
}

fn emit_if_committed(
    app: &AppHandle,
    outcome: InteractiveSaveOutcomeDto,
) -> Result<InteractiveSaveOutcomeDto, IpcError> {
    if matches!(outcome, InteractiveSaveOutcomeDto::Committed { .. }) {
        let _ = app.emit("abacus://ledger-changed", ());
    }
    Ok(outcome)
}

#[tauri::command]
pub fn save_expense(
    app: AppHandle,
    state: State<'_, AppComposition>,
    req: ExpenseRequest,
    idempotency_key: String,
) -> Result<InteractiveSaveOutcomeDto, IpcError> {
    emit_if_committed(&app, state.save_expense(req, &idempotency_key)?)
}

#[tauri::command]
pub fn save_expense_retroactive(
    app: AppHandle,
    state: State<'_, AppComposition>,
    req: RetroactiveExpenseRequest,
    idempotency_key: String,
) -> Result<InteractiveSaveOutcomeDto, IpcError> {
    emit_if_committed(&app, state.save_expense_retroactive(req, &idempotency_key)?)
}

#[tauri::command]
pub fn save_income(
    app: AppHandle,
    state: State<'_, AppComposition>,
    req: IncomeRequest,
    idempotency_key: String,
) -> Result<InteractiveSaveOutcomeDto, IpcError> {
    emit_if_committed(&app, state.save_income(req, &idempotency_key)?)
}

#[tauri::command]
pub fn save_refund(
    app: AppHandle,
    state: State<'_, AppComposition>,
    req: RefundRequest,
    idempotency_key: String,
) -> Result<InteractiveSaveOutcomeDto, IpcError> {
    emit_if_committed(&app, state.save_refund(req, &idempotency_key)?)
}

#[tauri::command]
pub fn save_create_budget(
    app: AppHandle,
    state: State<'_, AppComposition>,
    req: CreateBudgetRequest,
    idempotency_key: String,
) -> Result<InteractiveSaveOutcomeDto, IpcError> {
    emit_if_committed(&app, state.save_create_budget(req, &idempotency_key)?)
}

#[tauri::command]
pub fn save_update_budget(
    app: AppHandle,
    state: State<'_, AppComposition>,
    req: UpdateBudgetRequest,
    idempotency_key: String,
) -> Result<InteractiveSaveOutcomeDto, IpcError> {
    emit_if_committed(&app, state.save_update_budget(req, &idempotency_key)?)
}

#[tauri::command]
pub fn save_transfer_funds(
    app: AppHandle,
    state: State<'_, AppComposition>,
    req: TransferFundsRequest,
    idempotency_key: String,
) -> Result<InteractiveSaveOutcomeDto, IpcError> {
    emit_if_committed(&app, state.save_transfer_funds(req, &idempotency_key)?)
}

#[tauri::command]
pub fn save_create_category(
    app: AppHandle,
    state: State<'_, AppComposition>,
    req: CreateCategoryRequest,
    idempotency_key: String,
) -> Result<InteractiveSaveOutcomeDto, IpcError> {
    emit_if_committed(&app, state.save_create_category(req, &idempotency_key)?)
}

#[tauri::command]
pub fn save_rename_category(
    app: AppHandle,
    state: State<'_, AppComposition>,
    req: RenameCategoryRequest,
    idempotency_key: String,
) -> Result<InteractiveSaveOutcomeDto, IpcError> {
    emit_if_committed(&app, state.save_rename_category(req, &idempotency_key)?)
}

#[tauri::command]
pub fn save_delete_category(
    app: AppHandle,
    state: State<'_, AppComposition>,
    req: DeleteCategoryRequest,
    idempotency_key: String,
) -> Result<InteractiveSaveOutcomeDto, IpcError> {
    emit_if_committed(&app, state.save_delete_category(req, &idempotency_key)?)
}

// ---------- P6 Security, Backup, Restore & CSV Export Commands ----------

#[tauri::command]
pub fn generate_onboarding_recovery_key(state: State<'_, AppComposition>) -> String {
    state.generate_onboarding_recovery_key()
}

#[tauri::command]
pub fn complete_onboarding(
    app: AppHandle,
    state: State<'_, AppComposition>,
    req: CompleteOnboardingRequest,
) -> Result<BootstrapState, IpcError> {
    let boot = state.complete_onboarding(req)?;
    sync_desktop_shell(&app, &state, boot.theme);
    Ok(boot)
}

#[tauri::command]
pub fn unlock_with_password(
    app: AppHandle,
    state: State<'_, AppComposition>,
    password: String,
) -> Result<UnlockAttemptResult, IpcError> {
    let res = state.unlock_with_password(&password)?;
    if res.unlocked {
        sync_desktop_shell(&app, &state, res.bootstrap.theme);
    }
    Ok(res)
}

#[tauri::command]
pub fn unlock_with_recovery_key(
    app: AppHandle,
    state: State<'_, AppComposition>,
    recovery_key: String,
) -> Result<UnlockAttemptResult, IpcError> {
    let res = state.unlock_with_recovery_key(&recovery_key)?;
    if res.unlocked {
        sync_desktop_shell(&app, &state, res.bootstrap.theme);
    }
    Ok(res)
}

#[tauri::command]
pub fn begin_windows_hello_unlock(
    app: AppHandle,
    state: State<'_, AppComposition>,
) -> Result<UnlockAttemptResult, IpcError> {
    let res = state.begin_windows_hello_unlock()?;
    if res.unlocked {
        sync_desktop_shell(&app, &state, res.bootstrap.theme);
    }
    Ok(res)
}

#[tauri::command]
pub fn switch_unlock_method(
    state: State<'_, AppComposition>,
    method: UnlockMethod,
) -> Result<UnlockFlowState, IpcError> {
    state.switch_unlock_method(method)
}

#[tauri::command]
pub fn set_content_protected(window: WebviewWindow, protected: bool) {
    windows_hooks::apply_content_protection(&window, protected);
}

#[tauri::command]
pub fn get_security_settings(
    state: State<'_, AppComposition>,
) -> Result<SecuritySettingsView, IpcError> {
    state.get_security_settings()
}

#[tauri::command]
pub fn update_security_settings(
    app: AppHandle,
    state: State<'_, AppComposition>,
    settings: SecuritySettings,
) -> Result<SecuritySettingsView, IpcError> {
    let res = state.update_security_settings(settings)?;
    theme_icons::apply_theme_icons(&app, res.settings.appearance_theme);
    state.notify_tray_theme(res.settings.appearance_theme);
    state.notify_hotkey_enabled(res.settings.global_hotkey_enabled);
    state.refresh_reminder_scheduler();
    let _ = app.emit("abacus://theme-changed", res.settings.appearance_theme);
    Ok(res)
}

#[tauri::command]
pub fn change_master_password(
    state: State<'_, AppComposition>,
    current_password: String,
    new_password: String,
) -> Result<(), IpcError> {
    state.change_master_password(&current_password, &new_password)
}

#[tauri::command]
pub fn rotate_recovery_key(
    state: State<'_, AppComposition>,
    current_password: String,
) -> Result<String, IpcError> {
    state.rotate_recovery_key(&current_password)
}

#[tauri::command]
pub fn configure_backup_password(
    state: State<'_, AppComposition>,
    password: String,
) -> Result<(), IpcError> {
    state.configure_backup_password(&password)
}

#[tauri::command]
pub fn create_manual_backup(
    state: State<'_, AppComposition>,
    destination_path: String,
    backup_password: Option<String>,
) -> Result<BackupSummary, IpcError> {
    state.create_manual_backup(&destination_path, backup_password)
}

#[tauri::command]
pub fn run_auto_backup_now(
    state: State<'_, AppComposition>,
) -> Result<Option<BackupSummary>, IpcError> {
    state.run_auto_backup_now()
}

#[tauri::command]
pub fn list_directory_backups(
    state: State<'_, AppComposition>,
    dir_path: String,
) -> Result<Vec<BackupFileEntry>, IpcError> {
    state.list_directory_backups(&dir_path)
}

#[tauri::command]
pub fn preview_backup(
    state: State<'_, AppComposition>,
    backup_path: String,
    backup_password: String,
) -> Result<BackupPreviewDto, IpcError> {
    state.preview_backup(&backup_path, &backup_password)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn restore_from_backup(
    app: AppHandle,
    state: State<'_, AppComposition>,
    backup_path: String,
    backup_password: String,
    new_application_password: String,
    enable_windows_hello: bool,
    expected_file_sha256: Option<String>,
    replace_default_backup_password: Option<bool>,
) -> Result<RestoreResultDto, IpcError> {
    let res = state.restore_from_backup_with_options(
        &backup_path,
        &backup_password,
        &new_application_password,
        enable_windows_hello,
        expected_file_sha256.as_deref(),
        replace_default_backup_password.unwrap_or(false),
    )?;
    if res.bootstrap.unlocked {
        sync_desktop_shell(&app, &state, res.bootstrap.theme);
        let _ = app.emit("abacus://theme-changed", res.bootstrap.theme);
        let _ = app.emit("abacus://ledger-changed", ());
    }
    Ok(res)
}

#[tauri::command]
pub fn export_csv(
    state: State<'_, AppComposition>,
    destination_path: String,
) -> Result<u64, IpcError> {
    state.export_csv(&destination_path)
}

#[tauri::command]
pub fn pick_directory() -> Option<String> {
    windows_hooks::pick_directory("选择 Abacus 加密备份目录")
}

#[tauri::command]
pub fn pick_backup_file() -> Option<String> {
    windows_hooks::pick_backup_file("选择 Abacus 加密备份文件")
}

#[tauri::command]
pub fn pick_save_backup_file(default_name: String) -> Option<String> {
    windows_hooks::pick_save_file("保存 Abacus 加密备份", &default_name)
}

#[tauri::command]
pub fn pick_save_csv_file(default_name: String) -> Option<String> {
    windows_hooks::pick_save_file("导出 CSV 账目", &default_name)
}

// ---------- P7 Recurring Expenses, Reminders & Desktop Window Commands ----------

#[tauri::command]
pub fn get_recurring_view(
    state: State<'_, AppComposition>,
    pending_limit: Option<u32>,
    pending_offset: Option<u32>,
    rules_keyword: Option<String>,
    rules_limit: Option<u32>,
    rules_offset: Option<u32>,
) -> Result<RecurringView, IpcError> {
    state.get_recurring_view_paged(
        pending_limit,
        pending_offset,
        rules_keyword,
        rules_limit,
        rules_offset,
    )
}

#[tauri::command]
pub fn catchup_recurring_rule_history(
    app: AppHandle,
    state: State<'_, AppComposition>,
    rule_id: String,
) -> Result<MaintenanceReportDto, IpcError> {
    let report = state.catchup_recurring_rule_history(&rule_id)?;
    let _ = app.emit("abacus://ledger-changed", ());
    Ok(report)
}

#[tauri::command]
pub fn create_recurring_rule(
    app: AppHandle,
    state: State<'_, AppComposition>,
    req: RecurringRuleRequest,
) -> Result<RecurringRuleDto, IpcError> {
    let dto = state.create_recurring_rule(req)?;
    let _ = app.emit("abacus://ledger-changed", ());
    Ok(dto)
}

#[tauri::command]
pub fn preview_update_recurring_rule(
    state: State<'_, AppComposition>,
    req: PreviewUpdateRecurringRuleRequest,
) -> Result<UpdateRecurringRulePreviewDto, IpcError> {
    state.preview_update_recurring_rule(req)
}

#[tauri::command]
pub fn update_recurring_rule(
    app: AppHandle,
    state: State<'_, AppComposition>,
    req: UpdateRecurringRuleRequest,
) -> Result<RecurringRuleDto, IpcError> {
    let dto = state.update_recurring_rule(req)?;
    let _ = app.emit("abacus://ledger-changed", ());
    Ok(dto)
}

#[tauri::command]
pub fn toggle_recurring_rule(
    app: AppHandle,
    state: State<'_, AppComposition>,
    rule_id: String,
    is_enabled: bool,
) -> Result<RecurringRuleDto, IpcError> {
    let dto = state.toggle_recurring_rule(&rule_id, is_enabled)?;
    let _ = app.emit("abacus://ledger-changed", ());
    Ok(dto)
}

#[tauri::command]
pub fn delete_recurring_rule(
    state: State<'_, AppComposition>,
    rule_id: String,
) -> Result<(), IpcError> {
    state.delete_recurring_rule(&rule_id)
}

#[tauri::command]
pub fn prepare_confirm_recurring_occurrence(
    state: State<'_, AppComposition>,
    req: ConfirmRecurringOccurrenceRequest,
) -> Result<PreparedMutationDto, IpcError> {
    state.prepare_confirm_recurring_occurrence(req)
}

#[tauri::command]
pub fn skip_recurring_occurrence(
    state: State<'_, AppComposition>,
    occurrence_id: String,
) -> Result<(), IpcError> {
    state.skip_recurring_occurrence(&occurrence_id)
}

#[tauri::command]
pub fn get_reminder_status(
    state: State<'_, AppComposition>,
) -> Result<ReminderScheduleStatusDto, IpcError> {
    state.get_reminder_status()
}

#[tauri::command]
pub fn send_test_reminder(state: State<'_, AppComposition>) -> Result<(), IpcError> {
    state.send_test_reminder()
}

#[tauri::command]
pub fn open_quick_entry_window(
    app: AppHandle,
    state: State<'_, AppComposition>,
) -> Result<(), IpcError> {
    quick_entry_window::open_or_focus_quick_entry_window(
        &app,
        state.cached_theme(),
        !state.is_unlocked(),
    )
}

#[tauri::command]
pub fn close_quick_entry_window(app: AppHandle) {
    quick_entry_window::destroy_quick_entry_window(&app);
}
