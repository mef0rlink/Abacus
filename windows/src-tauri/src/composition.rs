use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::view_state::{
    BudgetChangesPageView, BudgetDeletePreviewDto, BudgetOptionsPageView, BudgetsView,
    CategoriesView, CategoryOptionsPageView, FundsView, InteractiveSaveOutcomeDto, LedgerFilter,
    LedgerListView, MaintenanceReportDto, MissedExpensesView, MutationImpactPreviewDto,
    OverdraftWarningDto, OverviewView, PoolOptionsPageView, PreparedMutationDto,
    PurgeTrashGroupPreviewDto, QuickEntryMetaView, RecoveryPreviewDto, RecurringOccurrenceDto,
    RecurringRuleDto, RecurringView, ReminderScheduleStatusDto, StatisticsGranularity,
    StatisticsView, ThemeMode, TrashView, UpdateBudgetPreviewDto, UpdateRecurringRulePreviewDto,
};
use abacus_core::application::{
    BackupSummary, BiometricAvailability, BiometricOutcome, CommitResult, ExecuteOrPrepareResult,
    LedgerCommand, LedgerCoordinator, LedgerStore, PreparedPlan, SecuritySettings, UnlockFlowState,
    UnlockMethod,
};
use abacus_core::domain::{
    catchup_due_dates_before_lookback, due_dates_in_range, evaluate_recurring_rule_transition,
    recurring_rule_create_fingerprint_preimage, recurring_rule_state_fingerprint,
    validate_recurring_rule, ArchiveBudgetInput, AttachExpensesToBudgetInput, CreateBudgetInput,
    CreateCategoryInput, DateRange, DeleteCategoryInput, ExtendBudgetInput, IncomeAllocationInput,
    LedgerDate, Money, PlanWarning, PurgeTrashGroupInput, RecordExpenseInput, RecordIncomeInput,
    RecordRefundInput, RecoverFundsInput, RecoveryRequest, RecoveryScope, RecurringCadence,
    RecurringDatedOccurrence, RecurringExecutionMode, RecurringOccurrence,
    RecurringOccurrencePlanAction, RecurringOccurrenceStatus, RecurringRule, RecurringRuleDraft,
    RecurringRuleTemplate, RecurringTransitionPlan, RenameCategoryInput, ReplacementSelection,
    RestoreTrashGroupInput, RetroactiveExpenseInput, SoftDeleteBudgetInput,
    SoftDeleteTransactionInput, TransactionKind, TransactionTimestamps, TransferFundsInput,
    UpdateBudgetInput, UpdateTransactionInput, UpdateTransactionPayload,
    MAX_RECURRING_CATCHUP_DAYS, MAX_RECURRING_OCCURRENCES_PER_RUN,
};
use abacus_core::{codes, CoreError};
use abacus_data::{
    calibrate_pbkdf2_iterations, clear_auto_unlock_dek, clear_windows_hello_dek,
    create_default_platform, generate_id, generate_uuid_v4, has_auto_unlock_dek,
    has_backup_password, hash_command_fingerprint, load_auto_unlock_dek, load_backup_password,
    store_auto_unlock_dek, store_backup_password, store_windows_hello_dek,
    unlock_windows_hello_dek, validate_windows_database, BackupFileEntry, BackupRetention,
    CsvExportService, Dek, EncryptedBackupService, ExternalSafetyBackup, GenerationFaultPoint,
    GenerationRestoreService, GenerationStatus, GenerationStore, RecoveryKey,
    RecurringAutoBatchItem, SecureLedgerOpener, SecurityEnvelope, SecurityPlatformPort,
    SecuritySettingsStore, SqlCipherLedgerStore, MINIMUM_PASSWORD_LENGTH, PBKDF2_MIN_ITERATIONS,
};
use serde::{Deserialize, Serialize};

use crate::reminder_scheduler::{DefaultToastNotifier, ReminderScheduler, ToastNotifier};
use crate::windows_hooks::{
    should_minimize_to_tray_on_close, DesktopHooksHandle, DesktopHooksStatus,
};

/// Local passphrase used only by `AppComposition::open_unlocked` compatibility helper in P3–P5 tests.
const DEV_TEST_PASSPHRASE: &str = "abacus-p3-local-dev-envelope";
const MAX_PENDING_PLANS: usize = 16;
const SECONDS_PER_DAY: i64 = 86_400;
const SHANGHAI_NOON_UTC_OFFSET: i64 = 4 * 3600;

pub type ClockFn = Arc<dyn Fn() -> i64 + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcError {
    pub code: String,
    pub message: String,
}

impl From<CoreError> for IpcError {
    fn from(err: CoreError) -> Self {
        Self {
            code: err.code().to_owned(),
            message: err.to_string(),
        }
    }
}

impl From<abacus_data::DataError> for IpcError {
    fn from(err: abacus_data::DataError) -> Self {
        match err {
            abacus_data::DataError::Core(core_err) => Self::from(core_err),
            other => Self {
                code: codes::STORAGE_ERROR.to_owned(),
                message: other.to_string(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BootstrapState {
    pub app: &'static str,
    pub version: &'static str,
    pub stage: &'static str,
    pub currency: &'static str,
    pub initialized: bool,
    pub unlocked: bool,
    pub recovery_needed: bool,
    pub recovery_message: Option<String>,
    pub theme: ThemeMode,
    pub today: Option<LedgerDate>,
    pub unlock_flow: UnlockFlowState,
    pub auto_lock_minutes: i32,
    pub biometric_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CompleteOnboardingRequest {
    pub password: String,
    pub recovery_key: String,
    pub enable_windows_hello: bool,
    pub theme: ThemeMode,
    pub daily_reminder_enabled: bool,
    pub empty_day_reminder_enabled: bool,
    pub reminder_hour: u8,
    pub reminder_minute: u8,
    pub first_budget: Option<CreateBudgetRequest>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AutoBackupRuntimeStatus {
    pub last_attempt_at: Option<i64>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub pending_retry: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SecuritySettingsView {
    pub settings: SecuritySettings,
    pub has_backup_password: bool,
    pub biometric_available: bool,
    pub auto_backup_last_error: Option<String>,
    pub auto_backup_pending_retry: bool,
    pub desktop_hooks: DesktopHooksStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnlockAttemptResult {
    pub bootstrap: BootstrapState,
    pub unlocked: bool,
    pub error: Option<IpcError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupPreviewDto {
    #[serde(flatten)]
    pub summary: BackupSummary,
    pub canonical_path: String,
    pub file_sha256: String,
    #[serde(default)]
    pub import_warnings: Vec<String>,
}

/// Stage hook emitted during `restore_from_backup_with_options_and_hook` for deterministic
/// normal-locking concurrency regression tests (H4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreStageHook {
    AfterPrepare,
    AfterSafetyBackup,
    BeforeInstallSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestoreResultDto {
    pub bootstrap: BootstrapState,
    pub summary: BackupSummary,
    pub new_recovery_key: String,
    pub safety_backup_path: Option<String>,
    pub preserved_generation_path: Option<String>,
    pub safety_backup_used_import_password: bool,
    #[serde(default)]
    pub import_warnings: Vec<String>,
    #[serde(default)]
    pub launch_auth_reset_to_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExpenseRequest {
    pub amount_yuan: String,
    pub accounting_date: String,
    pub category_id: Option<String>,
    pub budget_ids: Vec<String>,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct IncomeAllocationRequest {
    pub target_pool_id: String,
    pub amount_yuan: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct IncomeRequest {
    pub amount_yuan: String,
    pub accounting_date: String,
    pub category_id: Option<String>,
    pub allocations: Vec<IncomeAllocationRequest>,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RefundRequest {
    pub original_expense_id: String,
    pub amount_yuan: String,
    pub accounting_date: String,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CreateBudgetRequest {
    pub name: String,
    pub amount_yuan: String,
    pub start_date: String,
    pub end_date: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PreviewUpdateBudgetRequest {
    pub budget_id: String,
    pub start_date: String,
    pub end_date: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UpdateBudgetRequest {
    pub budget_id: String,
    pub name: String,
    pub amount_yuan: String,
    pub start_date: String,
    pub end_date: String,
    #[serde(default)]
    pub unlink_out_of_range_expense_ids: Vec<String>,
    #[serde(default)]
    pub confirm_keep_out_of_range_expenses: bool,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CreateCategoryRequest {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RenameCategoryRequest {
    pub category_id: String,
    pub new_name: String,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DeleteCategoryRequest {
    pub category_id: String,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TransferFundsRequest {
    pub from_pool_id: String,
    pub to_pool_id: String,
    pub amount_yuan: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PreviewRecoveryRequest {
    pub target_pool_id: String,
    pub transfer_operation_id: String,
    pub requested_amount_yuan: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReplacementSelectionRequest {
    pub lot_id: String,
    pub amount_yuan: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RecoverFundsRequest {
    pub target_pool_id: String,
    pub transfer_operation_id: String,
    pub requested_amount_yuan: Option<String>,
    pub replacement_selections: Vec<ReplacementSelectionRequest>,
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct PoolReplacementsRequest {
    pub pool_id: String,
    pub selections: Vec<ReplacementSelectionRequest>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct LedgerFilterRequest {
    pub kind: Option<String>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub category_id: Option<String>,
    pub budget_id: Option<String>,
    pub keyword: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StatisticsRequest {
    pub granularity: StatisticsGranularity,
    pub anchor_date: String,
    pub custom_start: Option<String>,
    pub custom_end: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ArchiveBudgetRequest {
    pub budget_id: String,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PreviewExtendBudgetRequest {
    pub budget_id: String,
    pub new_end_date: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExtendBudgetRequest {
    pub budget_id: String,
    pub new_end_date: String,
    pub replacement_selections: Vec<ReplacementSelectionRequest>,
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AttachExpensesRequest {
    pub budget_id: String,
    pub expense_ids: Vec<String>,
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RetroactiveExpenseRequest {
    pub expense: ExpenseRequest,
    pub replacement_selections: Vec<PoolReplacementsRequest>,
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum UpdateTransactionPayloadRequest {
    Expense {
        amount_yuan: String,
        accounting_date: String,
        category_id: Option<String>,
        budget_ids: Vec<String>,
        note: String,
    },
    Income {
        amount_yuan: String,
        accounting_date: String,
        category_id: Option<String>,
        allocations: Vec<IncomeAllocationRequest>,
        note: String,
    },
    Refund {
        amount_yuan: String,
        accounting_date: String,
        note: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UpdateTransactionRequest {
    pub transaction_id: String,
    pub payload: UpdateTransactionPayloadRequest,
    pub replacement_selections: Vec<PoolReplacementsRequest>,
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PreviewUpdateTransactionRequest {
    pub transaction_id: String,
    pub payload: UpdateTransactionPayloadRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SoftDeleteTransactionRequest {
    pub transaction_id: String,
    pub replacement_selections: Vec<PoolReplacementsRequest>,
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SoftDeleteBudgetRequest {
    pub budget_id: String,
    #[serde(default)]
    pub expected_revision: Option<u64>,
    #[serde(default)]
    pub evacuate_to_pool_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RecurringRuleRequest {
    pub name: String,
    pub amount_yuan: String,
    pub cadence: RecurringCadence,
    pub execution_mode: RecurringExecutionMode,
    pub start_date: String,
    pub category_id: Option<String>,
    pub budget_ids: Vec<String>,
    pub note: String,
    #[serde(default = "default_true_flag")]
    pub is_enabled: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

fn extract_plan_token_fingerprint_hash(plan_token: &str) -> Option<&str> {
    let (_, suffix) = plan_token.rsplit_once('.')?;
    if suffix.len() == 64 && suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(suffix)
    } else {
        None
    }
}

fn default_true_flag() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PreviewUpdateRecurringRuleRequest {
    pub rule_id: String,
    pub name: String,
    pub amount_yuan: String,
    pub cadence: RecurringCadence,
    pub execution_mode: RecurringExecutionMode,
    pub start_date: String,
    pub category_id: Option<String>,
    pub budget_ids: Vec<String>,
    pub note: String,
    pub is_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UpdateRecurringRuleRequest {
    pub rule_id: String,
    pub name: String,
    pub amount_yuan: String,
    pub cadence: RecurringCadence,
    pub execution_mode: RecurringExecutionMode,
    pub start_date: String,
    pub category_id: Option<String>,
    pub budget_ids: Vec<String>,
    pub note: String,
    pub is_enabled: bool,
    #[serde(default)]
    pub backfill_past_due: bool,
    #[serde(default)]
    pub confirmed_preview_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ConfirmRecurringOccurrenceRequest {
    pub occurrence_id: String,
    pub budget_ids_override: Option<Vec<String>>,
    #[serde(default)]
    pub expected_revision: Option<u64>,
    #[serde(default)]
    pub expected_rule_fingerprint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RestoreTrashGroupRequest {
    pub group_id: String,
    pub replacement_selections: Vec<PoolReplacementsRequest>,
    pub expected_revision: Option<u64>,
    #[serde(default)]
    pub unlink_deleted_budgets: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PurgeTrashGroupRequest {
    pub group_id: String,
    #[serde(default)]
    pub evacuate_to_pool_id: Option<String>,
}

struct EvaluatedRecurringRuleUpdate {
    existing: RecurringRule,
    preview: UpdateRecurringRulePreviewDto,
    transition: RecurringTransitionPlan,
}

#[derive(Clone)]
struct PendingPlanEntry {
    prepared: PreparedPlan,
}

#[derive(Default)]
struct PendingPlanCache {
    order: VecDeque<String>,
    entries: HashMap<String, PendingPlanEntry>,
}

impl PendingPlanCache {
    fn insert(&mut self, token: String, entry: PendingPlanEntry) {
        if !self.entries.contains_key(&token) {
            if self.order.len() >= MAX_PENDING_PLANS {
                if let Some(evicted) = self.order.pop_front() {
                    self.entries.remove(&evicted);
                }
            }
            self.order.push_back(token.clone());
        }
        self.entries.insert(token, entry);
    }

    fn get(&self, token: &str) -> Option<PendingPlanEntry> {
        self.entries.get(token).cloned()
    }

    fn clear(&mut self) {
        self.order.clear();
        self.entries.clear();
    }

    fn invalidate_recurring_rule(&mut self, rule_id: &str) {
        let stale_tokens: Vec<String> = self
            .entries
            .iter()
            .filter_map(
                |(tok, entry)| match &entry.prepared.plan().recurring_occurrence_action {
                    Some(RecurringOccurrencePlanAction::ConfirmPending {
                        expected_rule_id: Some(ref rid),
                        ..
                    }) if rid == rule_id => Some(tok.clone()),
                    _ => None,
                },
            )
            .collect();
        for tok in stale_tokens {
            self.entries.remove(&tok);
        }
        self.order.retain(|tok| self.entries.contains_key(tok));
    }
}

pub struct AppComposition {
    gen_store: GenerationStore,
    platform: Box<dyn SecurityPlatformPort>,
    coordinator: LedgerCoordinator<SqlCipherLedgerStore>,
    pending_plans: Mutex<PendingPlanCache>,
    cached_theme: Mutex<ThemeMode>,
    cached_settings: Mutex<SecuritySettings>,
    /// R30: True only after encrypted settings have been loaded in this session.
    settings_synced: AtomicBool,
    auto_backup_status: Mutex<AutoBackupRuntimeStatus>,
    unlock_flow: Mutex<UnlockFlowState>,
    last_maintenance_day: Mutex<Option<LedgerDate>>,
    active_dek: Mutex<Option<Dek>>,
    /// W25: Monotonic epoch bumped on every lock so late async unlocks cannot overwrite a lock.
    lock_epoch: AtomicU64,
    /// R03: Ensures cold-start auto-unlock runs at most once per app launch and never undoes a lock.
    cold_start_auto_unlock_consumed: AtomicBool,
    session_mu: Mutex<()>,
    /// H7: Serializes daily maintenance so concurrent cross-day reads execute catch-up once.
    maintenance_mu: Mutex<()>,
    kdf_iterations: Mutex<Option<u32>>,
    reminder_scheduler: Arc<ReminderScheduler>,
    desktop_hooks: Mutex<Option<DesktopHooksHandle>>,
    clock: ClockFn,
}

impl AppComposition {
    pub fn default_data_dir() -> PathBuf {
        if let Some(custom) = std::env::var_os("ABACUS_DATA_DIR") {
            if !custom.is_empty() {
                return PathBuf::from(custom);
            }
        }
        #[cfg(target_os = "windows")]
        {
            if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
                return PathBuf::from(local_app_data).join("Abacus").join("ledger");
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Some(home) = std::env::var_os("HOME") {
                return PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("Abacus")
                    .join("ledger");
            }
        }
        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        {
            if let Some(home) = std::env::var_os("HOME") {
                return PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("abacus")
                    .join("ledger");
            }
        }
        PathBuf::from(".abacus-ledger")
    }

    /// W08: Panic-free constructor performing zero disk I/O before the window opens.
    /// Any missing/corrupt/locked database condition is surfaced via `bootstrap()` to the UI.
    pub fn new_default() -> Self {
        let dir = Self::default_data_dir();
        let platform = create_default_platform(&dir);
        let clock: ClockFn = Arc::new(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64)
        });
        let notifier: Arc<dyn ToastNotifier> = Arc::new(DefaultToastNotifier);
        Self::new_with_platform_kdf_and_notifier(dir, clock, platform, None, notifier)
    }

    pub fn new_with_platform(
        data_dir: PathBuf,
        clock: ClockFn,
        platform: Box<dyn SecurityPlatformPort>,
        kdf_iterations: u32,
    ) -> Self {
        let notifier: Arc<dyn ToastNotifier> = Arc::new(DefaultToastNotifier);
        Self::new_with_platform_kdf_and_notifier(
            data_dir,
            clock,
            platform,
            Some(kdf_iterations.max(PBKDF2_MIN_ITERATIONS)),
            notifier,
        )
    }

    pub fn new_with_platform_and_notifier(
        data_dir: PathBuf,
        clock: ClockFn,
        platform: Box<dyn SecurityPlatformPort>,
        kdf_iterations: u32,
        notifier: Arc<dyn ToastNotifier>,
    ) -> Self {
        Self::new_with_platform_kdf_and_notifier(
            data_dir,
            clock,
            platform,
            Some(kdf_iterations.max(PBKDF2_MIN_ITERATIONS)),
            notifier,
        )
    }

    fn new_with_platform_kdf_and_notifier(
        data_dir: PathBuf,
        clock: ClockFn,
        platform: Box<dyn SecurityPlatformPort>,
        kdf_iterations: Option<u32>,
        notifier: Arc<dyn ToastNotifier>,
    ) -> Self {
        let bio_avail = matches!(
            platform.biometric_availability(),
            BiometricAvailability::Available
        );
        let reminder_scheduler = Arc::new(ReminderScheduler::new(notifier, Arc::clone(&clock)));
        Self {
            gen_store: GenerationStore::new(data_dir),
            platform,
            coordinator: LedgerCoordinator::new_locked(),
            pending_plans: Mutex::new(PendingPlanCache::default()),
            cached_theme: Mutex::new(ThemeMode::System),
            cached_settings: Mutex::new(SecuritySettings::default()),
            settings_synced: AtomicBool::new(false),
            auto_backup_status: Mutex::new(AutoBackupRuntimeStatus::default()),
            unlock_flow: Mutex::new(UnlockFlowState::new(false, bio_avail)),
            last_maintenance_day: Mutex::new(None),
            active_dek: Mutex::new(None),
            lock_epoch: AtomicU64::new(0),
            cold_start_auto_unlock_consumed: AtomicBool::new(false),
            session_mu: Mutex::new(()),
            maintenance_mu: Mutex::new(()),
            kdf_iterations: Mutex::new(kdf_iterations),
            reminder_scheduler,
            desktop_hooks: Mutex::new(None),
            clock,
        }
    }

    pub fn data_dir(&self) -> &Path {
        self.gen_store.root_dir()
    }

    pub fn cached_theme(&self) -> ThemeMode {
        self.cached_theme
            .lock()
            .map(|g| *g)
            .unwrap_or(ThemeMode::System)
    }

    pub fn cached_settings(&self) -> SecuritySettings {
        self.cached_settings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn is_unlocked(&self) -> bool {
        self.coordinator.is_unlocked().unwrap_or(false)
    }

    pub fn set_desktop_hooks(&self, handle: DesktopHooksHandle) {
        if let Ok(mut g) = self.desktop_hooks.lock() {
            *g = Some(handle);
        }
    }

    pub fn notify_tray_theme(&self, theme: ThemeMode) {
        if let Ok(g) = self.desktop_hooks.lock() {
            if let Some(ref h) = *g {
                h.set_tray_theme(theme);
            }
        }
    }

    pub fn notify_hotkey_enabled(&self, enabled: bool) {
        if let Ok(g) = self.desktop_hooks.lock() {
            if let Some(ref h) = *g {
                h.set_hotkey_enabled(enabled);
            }
        }
    }

    /// R30: Defers global hotkey registration until settings are synced from the unlocked ledger.
    pub fn effective_hotkey_enabled(&self) -> bool {
        if !self.settings_synced.load(Ordering::Acquire) {
            return false;
        }
        self.cached_settings().global_hotkey_enabled
    }

    /// R29: Returns current registration state of native Windows desktop hooks.
    pub fn desktop_hooks_status(&self) -> DesktopHooksStatus {
        self.desktop_hooks
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(DesktopHooksHandle::status))
            .unwrap_or_default()
    }

    /// R29: Only hide main window on close when both setting and tray registration are active.
    pub fn should_minimize_to_tray_on_close(&self) -> bool {
        should_minimize_to_tray_on_close(
            self.cached_settings().minimize_to_tray_on_close,
            &self.desktop_hooks_status(),
        )
    }

    pub fn shutdown_desktop_services(&self) {
        self.reminder_scheduler.stop();
        if let Ok(mut g) = self.desktop_hooks.lock() {
            if let Some(h) = g.take() {
                h.shutdown();
            }
        }
    }

    pub fn start_reminder_worker(&self) {
        self.reminder_scheduler.start_background_worker();
    }

    pub fn reminder_scheduler(&self) -> &Arc<ReminderScheduler> {
        &self.reminder_scheduler
    }

    /// Refreshes the in-memory reminder snapshot from the unlocked ledger.
    /// Never accesses the database when locked.
    pub fn refresh_reminder_scheduler(&self) {
        if !self.is_unlocked() {
            return;
        }
        let Ok(today) = self.today() else {
            return;
        };
        let state = self.coordinator.with_store(|s| {
            let settings =
                SecuritySettingsStore::load(s).map_err(|e| CoreError::Storage(e.to_string()))?;
            let has_today = s.has_active_transaction_on_date(today)?;
            Ok((settings, has_today))
        });
        if let Ok((settings, has_today)) = state {
            self.reminder_scheduler
                .sync_from_ledger(settings, has_today);
        }
    }

    fn resolve_kdf_iterations(&self) -> u32 {
        if let Ok(mut guard) = self.kdf_iterations.lock() {
            if let Some(cached) = *guard {
                return cached;
            }
            let calibrated = calibrate_pbkdf2_iterations();
            *guard = Some(calibrated);
            calibrated
        } else {
            PBKDF2_MIN_ITERATIONS
        }
    }

    /// Compatibility constructor for P3–P5 IPC tests: initializes a real `GenerationStore` +
    /// `SecurityEnvelope` v2 and unlocks immediately.
    pub fn open_unlocked(data_dir: PathBuf, clock: ClockFn) -> Result<Self, IpcError> {
        let platform = create_default_platform(&data_dir);
        let comp = Self::new_with_platform(data_dir, clock, platform, PBKDF2_MIN_ITERATIONS);
        match comp.gen_store.inspect() {
            GenerationStatus::Uninitialized => {
                let rec = RecoveryKey::generate().formatted();
                comp.complete_onboarding(CompleteOnboardingRequest {
                    password: DEV_TEST_PASSPHRASE.to_owned(),
                    recovery_key: rec,
                    enable_windows_hello: false,
                    theme: ThemeMode::System,
                    daily_reminder_enabled: false,
                    empty_day_reminder_enabled: false,
                    reminder_hour: 21,
                    reminder_minute: 0,
                    first_budget: None,
                })?;
            }
            GenerationStatus::Active(_) => {
                let res = comp.unlock_with_password(DEV_TEST_PASSPHRASE)?;
                if !res.unlocked {
                    return Err(res.error.unwrap_or_else(|| IpcError {
                        code: codes::INVALID_CREDENTIALS.to_owned(),
                        message: "failed to unlock test ledger".to_owned(),
                    }));
                }
            }
            other => {
                return Err(IpcError {
                    code: codes::MISSING_DATABASE.to_owned(),
                    message: format!("cannot open ledger in state: {other:?}"),
                });
            }
        }
        Ok(comp)
    }

    pub fn lock_epoch(&self) -> u64 {
        self.lock_epoch.load(Ordering::Acquire)
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    fn today(&self) -> Result<LedgerDate, IpcError> {
        LedgerDate::from_unix_timestamp_shanghai(self.now()).map_err(IpcError::from)
    }

    fn timestamps_for_date(
        &self,
        accounting_date: LedgerDate,
    ) -> Result<TransactionTimestamps, IpcError> {
        let now = self.now();
        let today = LedgerDate::from_unix_timestamp_shanghai(now)?;
        if accounting_date > today {
            return Err(IpcError {
                code: codes::INVALID_DATE.to_owned(),
                message: format!(
                    "accounting_date {accounting_date} cannot be later than today {today}"
                ),
            });
        }
        let occurred_at = if accounting_date == today {
            now
        } else {
            accounting_date
                .to_epoch_days()
                .checked_mul(SECONDS_PER_DAY)
                .and_then(|base| base.checked_add(SHANGHAI_NOON_UTC_OFFSET))
                .ok_or_else(|| IpcError {
                    code: codes::INVALID_DATE.to_owned(),
                    message: format!("timestamp overflow for date {accounting_date}"),
                })?
        };
        Ok(TransactionTimestamps::new(
            occurred_at,
            accounting_date,
            now,
        ))
    }

    fn biometric_is_available(&self) -> bool {
        matches!(
            self.platform.biometric_availability(),
            BiometricAvailability::Available
        )
    }

    fn install_unlocked_store(
        &self,
        epoch_at_start: u64,
        store: SqlCipherLedgerStore,
        dek: Dek,
        envelope: &SecurityEnvelope,
    ) -> Result<(), IpcError> {
        let _session_guard = self.session_mu.lock().map_err(|_| IpcError {
            code: codes::STORAGE_ERROR.to_owned(),
            message: "session lock poisoned".to_owned(),
        })?;
        // W25: If a lock happened while PBKDF2/Windows Hello was running, discard and keep locked.
        if self.lock_epoch.load(Ordering::Acquire) != epoch_at_start {
            drop(store);
            drop(dek);
            return Err(IpcError {
                code: codes::DATABASE_LOCKED.to_owned(),
                message: "锁定操作已生效，迟到的解锁请求已被拒绝".to_owned(),
            });
        }

        let theme = store.read_theme_setting().unwrap_or(ThemeMode::System);
        let settings = SecuritySettingsStore::load(&store).unwrap_or_else(|_| SecuritySettings {
            appearance_theme: theme,
            ..SecuritySettings::default()
        });
        let bio_avail = self.biometric_is_available();
        let bio_enabled =
            envelope.windows_hello_credential_id.is_some() && settings.windows_hello_enabled;

        self.coordinator.unlock(store)?;
        self.cold_start_auto_unlock_consumed
            .store(true, Ordering::Release);
        if let Ok(mut d) = self.active_dek.lock() {
            *d = Some(dek);
        }
        if let Ok(mut t) = self.cached_theme.lock() {
            *t = settings.appearance_theme;
        }
        if let Ok(mut s) = self.cached_settings.lock() {
            *s = settings;
        }
        self.settings_synced.store(true, Ordering::Release);
        if let Ok(mut f) = self.unlock_flow.lock() {
            f.reset_for_relock(bio_enabled, bio_avail);
        }
        drop(_session_guard);
        self.refresh_reminder_scheduler();
        Ok(())
    }

    pub fn bootstrap(&self) -> Result<BootstrapState, IpcError> {
        let mut unlocked = self.coordinator.is_unlocked()?;
        let status = self.gen_store.inspect();
        let mut initialized = false;
        let mut recovery_needed = false;
        let mut recovery_message = None;

        match status {
            GenerationStatus::Uninitialized => {}
            GenerationStatus::Active(ref ptr) => {
                initialized = true;
                if !unlocked {
                    // R03: Auto-unlock only ONCE on cold start before any lock/unlock action.
                    let can_auto_unlock = self.lock_epoch.load(Ordering::Acquire) == 0
                        && self
                            .cold_start_auto_unlock_consumed
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok();
                    if can_auto_unlock {
                        let epoch = self.lock_epoch.load(Ordering::Acquire);
                        if let Ok(Some(dek)) =
                            load_auto_unlock_dek(self.platform.as_ref(), &ptr.generation_id)
                        {
                            match SecureLedgerOpener::open_generation(
                                &self.gen_store,
                                &dek,
                                self.now(),
                                |_| Ok(()),
                            ) {
                                Ok(opened) => {
                                    let settings = SecuritySettingsStore::load(&opened.store)
                                        .unwrap_or_default();
                                    if !settings.require_authentication_at_launch
                                        && self
                                            .install_unlocked_store(
                                                epoch,
                                                opened.store,
                                                dek,
                                                &opened.envelope,
                                            )
                                            .is_ok()
                                    {
                                        unlocked = true;
                                        let _ = self.run_maintenance();
                                    }
                                }
                                Err(abacus_data::DataError::Core(ref c))
                                    if c.code() == codes::CORRUPT_DATABASE
                                        || c.code() == codes::SCHEMA_MIGRATION_FAILED =>
                                {
                                    recovery_needed = true;
                                    recovery_message = Some(c.to_string());
                                }
                                Err(_) => {}
                            }
                        }
                    }
                    if !unlocked {
                        if let Ok((_, env)) = self.gen_store.read_active_envelope() {
                            let bio_enabled = env.windows_hello_credential_id.is_some();
                            let bio_avail = self.biometric_is_available();
                            if let Ok(mut f) = self.unlock_flow.lock() {
                                if f.active_attempt_token == 0 && !f.biometric_attempt_in_flight {
                                    f.reset_for_relock(bio_enabled, bio_avail);
                                }
                            }
                        }
                    }
                }
            }
            GenerationStatus::MissingDatabase { generation_id } => {
                initialized = true;
                recovery_needed = true;
                recovery_message = Some(format!(
                    "代次 {generation_id} 的主数据库文件缺失，请从加密备份恢复。"
                ));
            }
            GenerationStatus::CorruptDatabase {
                generation_id,
                reason,
            } => {
                initialized = true;
                recovery_needed = true;
                recovery_message = Some(format!(
                    "代次 {generation_id} 的主数据库文件异常（{reason}）。已拒绝自动新建空账，原代次目录与指针已完整保留，请从加密备份恢复。"
                ));
            }
            GenerationStatus::OrphanedGenerations { generation_ids } => {
                initialized = true;
                recovery_needed = true;
                recovery_message = Some(format!(
                    "检测到账本指针文件缺失，但发现 {} 个遗留代次目录（{}）。已拒绝自动新建或覆盖，原目录已完整保留，请从加密备份恢复。",
                    generation_ids.len(),
                    generation_ids.join("、")
                ));
            }
            GenerationStatus::LegacyOrphan => {
                initialized = true;
                recovery_needed = true;
                recovery_message = Some(
                    "检测到未受管的遗留账本或信封文件，已拒绝自动新建或覆盖，请从加密备份恢复或检查数据目录。"
                        .to_owned(),
                );
            }
            GenerationStatus::CorruptPointer(msg) => {
                initialized = true;
                recovery_needed = true;
                recovery_message = Some(format!("账本指针文件损坏：{msg}"));
            }
        }

        let theme = self
            .cached_theme
            .lock()
            .map(|g| *g)
            .unwrap_or(ThemeMode::System);
        let today = if unlocked || !initialized {
            Some(self.today()?)
        } else {
            None
        };
        let unlock_flow = self
            .unlock_flow
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let auto_lock_minutes = self
            .cached_settings
            .lock()
            .map(|g| g.auto_lock.minutes())
            .unwrap_or(5);
        let biometric_available = self.biometric_is_available();

        Ok(BootstrapState {
            app: "Abacus",
            version: env!("CARGO_PKG_VERSION"),
            stage: "P7",
            currency: abacus_core::fixture::EXPECTED_CURRENCY,
            initialized,
            unlocked,
            recovery_needed,
            recovery_message,
            theme,
            today,
            unlock_flow,
            auto_lock_minutes,
            biometric_available,
        })
    }

    pub fn generate_onboarding_recovery_key(&self) -> String {
        RecoveryKey::generate().formatted()
    }

    pub fn complete_onboarding(
        &self,
        req: CompleteOnboardingRequest,
    ) -> Result<BootstrapState, IpcError> {
        if req.password.chars().count() < MINIMUM_PASSWORD_LENGTH {
            return Err(IpcError {
                code: codes::PASSWORD_TOO_SHORT.to_owned(),
                message: format!("主密码长度至少需要 {MINIMUM_PASSWORD_LENGTH} 个字符"),
            });
        }
        let recovery = RecoveryKey::parse(&req.recovery_key)?;
        let now = self.now();
        let today = self.today()?;

        // R07: Validate settings and optional first budget BEFORE creating generation/credentials.
        let settings = SecuritySettings {
            require_authentication_at_launch: true,
            windows_hello_enabled: false,
            appearance_theme: req.theme,
            daily_reminder_enabled: req.daily_reminder_enabled,
            empty_day_reminder_enabled: req.empty_day_reminder_enabled,
            reminder_hour: req.reminder_hour,
            reminder_minute: req.reminder_minute,
            ..SecuritySettings::default()
        };
        settings.validate()?;

        let validated_first_budget = match req.first_budget {
            Some(fb) => {
                let trimmed_name = fb.name.trim().to_owned();
                if trimmed_name.is_empty() {
                    return Err(IpcError {
                        code: codes::EMPTY_NAME.to_owned(),
                        message: "首个预算名称不能为空".to_owned(),
                    });
                }
                let amount = Money::from_yuan_str(&fb.amount_yuan)?;
                amount.require_business_positive()?;
                let start = LedgerDate::parse(&fb.start_date)?;
                let end = LedgerDate::parse(&fb.end_date)?;
                let range = DateRange::new(start, end)?;
                Some((trimmed_name, amount, range))
            }
            None => None,
        };

        let dek = Dek::generate();
        let gen_id = generate_uuid_v4();
        let bio_avail = self.biometric_is_available();
        let hello_cred_id = if req.enable_windows_hello && bio_avail {
            Some(store_windows_hello_dek(
                self.platform.as_ref(),
                &gen_id,
                &dek,
            )?)
        } else {
            None
        };
        let env = SecurityEnvelope::create(
            &dek,
            &req.password,
            &recovery,
            &gen_id,
            self.resolve_kdf_iterations(),
            now,
            hello_cred_id.clone(),
        )?;

        let epoch = self.lock_epoch.load(Ordering::Acquire);
        let opened = match SecureLedgerOpener::create_generation(&self.gen_store, &dek, &env, now) {
            Ok(o) => o,
            Err(e) => {
                if hello_cred_id.is_some() {
                    let _ = clear_windows_hello_dek(self.platform.as_ref(), &gen_id);
                }
                return Err(IpcError::from(e));
            }
        };

        let final_settings = SecuritySettings {
            windows_hello_enabled: hello_cred_id.is_some(),
            ..settings
        };

        // R07: Save settings and commit optional first budget in a staging coordinator so any
        // failure cleanly rolls back the brand-new generation, pointer, and DPAPI credential.
        let stage_coord = LedgerCoordinator::new_unlocked(opened.store);
        let init_res = (|| -> Result<(), IpcError> {
            stage_coord.with_store(|s| {
                SecuritySettingsStore::save(s, &final_settings, now)
                    .map_err(|e| CoreError::Storage(e.to_string()))
            })?;
            if let Some((name, amount, range)) = validated_first_budget {
                let cmd = LedgerCommand::CreateBudget {
                    input: CreateBudgetInput {
                        operation_id: generate_id("op"),
                        budget_id: generate_id("bdg"),
                        pool_id: generate_id("pool"),
                        name,
                        amount,
                        range,
                        recorded_at: now,
                    },
                    today,
                };
                stage_coord.execute(&cmd, "onboarding-first-budget", false)?;
            }
            Ok(())
        })();

        let store_opt = stage_coord.into_inner()?;
        if let Err(err) = init_res {
            drop(store_opt);
            if self
                .gen_store
                .read_active_pointer()
                .ok()
                .is_some_and(|ptr| ptr.generation_id == gen_id)
            {
                let _ = std::fs::remove_file(self.gen_store.pointer_path());
            }
            let _ = std::fs::remove_dir_all(self.gen_store.generation_dir(&gen_id));
            if hello_cred_id.is_some() {
                let _ = clear_windows_hello_dek(self.platform.as_ref(), &gen_id);
            }
            return Err(err);
        }

        let Some(final_store) = store_opt else {
            return Err(IpcError {
                code: codes::STORAGE_ERROR.to_owned(),
                message: "onboarding staging store missing".to_owned(),
            });
        };
        self.install_unlocked_store(epoch, final_store, dek, &opened.envelope)?;
        let _ = self.settle_expired_budgets_now();
        self.bootstrap()
    }

    pub fn unlock_session(&self) -> Result<BootstrapState, IpcError> {
        let res = self.unlock_with_password(DEV_TEST_PASSPHRASE)?;
        if res.unlocked {
            Ok(res.bootstrap)
        } else {
            Err(res.error.unwrap_or_else(|| IpcError {
                code: codes::INVALID_CREDENTIALS.to_owned(),
                message: "请输入主密码解锁账本".to_owned(),
            }))
        }
    }

    pub fn unlock_with_password(&self, password: &str) -> Result<UnlockAttemptResult, IpcError> {
        let epoch = self.lock_epoch.load(Ordering::Acquire);
        let (_, env) = self.gen_store.read_active_envelope()?;
        let dek = match env.unwrap_with_password(password) {
            Ok(d) => d,
            Err(e) => {
                return Ok(UnlockAttemptResult {
                    bootstrap: self.bootstrap()?,
                    unlocked: false,
                    error: Some(IpcError::from(e)),
                });
            }
        };
        let opened =
            SecureLedgerOpener::open_generation(&self.gen_store, &dek, self.now(), |_| Ok(()))?;
        self.install_unlocked_store(epoch, opened.store, dek, &opened.envelope)?;
        let _ = self.run_maintenance();
        Ok(UnlockAttemptResult {
            bootstrap: self.bootstrap()?,
            unlocked: true,
            error: None,
        })
    }

    pub fn unlock_with_recovery_key(
        &self,
        recovery_key: &str,
    ) -> Result<UnlockAttemptResult, IpcError> {
        let epoch = self.lock_epoch.load(Ordering::Acquire);
        let (_, env) = self.gen_store.read_active_envelope()?;
        let parsed = match RecoveryKey::parse(recovery_key) {
            Ok(k) => k,
            Err(e) => {
                return Ok(UnlockAttemptResult {
                    bootstrap: self.bootstrap()?,
                    unlocked: false,
                    error: Some(IpcError::from(e)),
                });
            }
        };
        let dek = match env.unwrap_with_recovery(&parsed) {
            Ok(d) => d,
            Err(e) => {
                return Ok(UnlockAttemptResult {
                    bootstrap: self.bootstrap()?,
                    unlocked: false,
                    error: Some(IpcError::from(e)),
                });
            }
        };
        let opened =
            SecureLedgerOpener::open_generation(&self.gen_store, &dek, self.now(), |_| Ok(()))?;
        self.install_unlocked_store(epoch, opened.store, dek, &opened.envelope)?;
        let _ = self.run_maintenance();
        Ok(UnlockAttemptResult {
            bootstrap: self.bootstrap()?,
            unlocked: true,
            error: None,
        })
    }

    pub fn begin_windows_hello_unlock(&self) -> Result<UnlockAttemptResult, IpcError> {
        let epoch = self.lock_epoch.load(Ordering::Acquire);
        let (ptr, env) = self.gen_store.read_active_envelope()?;
        let bio_avail = self.biometric_is_available();
        let bio_enabled = env.windows_hello_credential_id.is_some();

        let token = {
            let mut flow = self.unlock_flow.lock().map_err(|_| IpcError {
                code: codes::STORAGE_ERROR.to_owned(),
                message: "unlock flow lock poisoned".to_owned(),
            })?;
            flow.biometric_available = bio_avail;
            flow.biometric_enabled = bio_enabled;
            let Some(tok) = flow.begin_biometric_attempt() else {
                return Ok(UnlockAttemptResult {
                    bootstrap: self.bootstrap_without_lock_reset()?,
                    unlocked: false,
                    error: None,
                });
            };
            tok
        };

        let unlock_res = unlock_windows_hello_dek(self.platform.as_ref(), &ptr.generation_id);
        let outcome = match &unlock_res {
            Ok(_) => BiometricOutcome::Verified,
            Err(e) => match e {
                abacus_data::DataError::Core(c) => match c.code() {
                    codes::BIOMETRIC_CANCELLED => BiometricOutcome::Cancelled,
                    codes::BIOMETRIC_UNAVAILABLE => BiometricOutcome::Unavailable,
                    codes::BIOMETRIC_LOCKED_OUT => BiometricOutcome::LockedOut,
                    _ => BiometricOutcome::Failed,
                },
                _ => BiometricOutcome::Failed,
            },
        };

        let accepted = {
            let mut flow = self.unlock_flow.lock().map_err(|_| IpcError {
                code: codes::STORAGE_ERROR.to_owned(),
                message: "unlock flow lock poisoned".to_owned(),
            })?;
            if self.lock_epoch.load(Ordering::Acquire) != epoch {
                flow.invalidate_in_flight();
                false
            } else {
                flow.handle_biometric_outcome(token, outcome)
            }
        };

        if !accepted {
            return Ok(UnlockAttemptResult {
                bootstrap: self.bootstrap_without_lock_reset()?,
                unlocked: false,
                error: None,
            });
        }

        match unlock_res {
            Ok(dek) => {
                let opened =
                    SecureLedgerOpener::open_generation(&self.gen_store, &dek, self.now(), |_| {
                        Ok(())
                    })?;
                self.install_unlocked_store(epoch, opened.store, dek, &opened.envelope)?;
                let _ = self.run_maintenance();
                Ok(UnlockAttemptResult {
                    bootstrap: self.bootstrap()?,
                    unlocked: true,
                    error: None,
                })
            }
            Err(err) => Ok(UnlockAttemptResult {
                bootstrap: self.bootstrap_without_lock_reset()?,
                unlocked: false,
                error: Some(IpcError::from(err)),
            }),
        }
    }

    fn bootstrap_without_lock_reset(&self) -> Result<BootstrapState, IpcError> {
        let unlocked = self.coordinator.is_unlocked()?;
        let theme = self
            .cached_theme
            .lock()
            .map(|g| *g)
            .unwrap_or(ThemeMode::System);
        let today = if unlocked { Some(self.today()?) } else { None };
        let unlock_flow = self
            .unlock_flow
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let auto_lock_minutes = self
            .cached_settings
            .lock()
            .map(|g| g.auto_lock.minutes())
            .unwrap_or(5);
        Ok(BootstrapState {
            app: "Abacus",
            version: env!("CARGO_PKG_VERSION"),
            stage: "P7",
            currency: abacus_core::fixture::EXPECTED_CURRENCY,
            initialized: true,
            unlocked,
            recovery_needed: false,
            recovery_message: None,
            theme,
            today,
            unlock_flow,
            auto_lock_minutes,
            biometric_available: self.biometric_is_available(),
        })
    }

    pub fn switch_unlock_method(&self, method: UnlockMethod) -> Result<UnlockFlowState, IpcError> {
        let mut flow = self.unlock_flow.lock().map_err(|_| IpcError {
            code: codes::STORAGE_ERROR.to_owned(),
            message: "unlock flow lock poisoned".to_owned(),
        })?;
        flow.switch_method(method);
        Ok(flow.clone())
    }

    pub fn handle_system_session_lock(&self) -> Result<(), IpcError> {
        self.lock_session()
    }

    pub fn lock_session(&self) -> Result<(), IpcError> {
        // W25: Bump epoch BEFORE acquiring session_mu so any concurrent unlock sees it immediately.
        self.lock_epoch.fetch_add(1, Ordering::AcqRel);
        // R03: Any explicit/system lock permanently prevents cold-start auto-unlock in this session.
        self.cold_start_auto_unlock_consumed
            .store(true, Ordering::Release);
        let _session_guard = self.session_mu.lock().map_err(|_| IpcError {
            code: codes::STORAGE_ERROR.to_owned(),
            message: "session lock poisoned".to_owned(),
        })?;
        self.coordinator.lock()?;
        if let Ok(mut d) = self.active_dek.lock() {
            *d = None; // Zeroizing<[u8; 32]> wipes DEK bytes on drop.
        }
        if let Ok(mut cache) = self.pending_plans.lock() {
            cache.clear();
        }
        if let Ok(mut day_guard) = self.last_maintenance_day.lock() {
            *day_guard = None;
        }
        if let Ok(mut backup_guard) = self.auto_backup_status.lock() {
            *backup_guard = AutoBackupRuntimeStatus::default();
        }
        let bio_enabled = self
            .gen_store
            .read_active_envelope()
            .ok()
            .is_some_and(|(_, env)| env.windows_hello_credential_id.is_some())
            && self
                .cached_settings
                .lock()
                .map(|s| s.windows_hello_enabled)
                .unwrap_or(false);
        let bio_avail = self.biometric_is_available();
        if let Ok(mut f) = self.unlock_flow.lock() {
            f.reset_for_relock(bio_enabled, bio_avail);
        }
        drop(_session_guard);
        self.refresh_reminder_scheduler();
        Ok(())
    }

    fn ensure_daily_maintenance(&self) -> Result<(), IpcError> {
        let today = self.today()?;
        let needs_run = self
            .last_maintenance_day
            .lock()
            .map(|g| *g != Some(today))
            .unwrap_or(false);
        if needs_run {
            let _maint_guard = self.maintenance_mu.lock().map_err(|_| IpcError {
                code: codes::STORAGE_ERROR.to_owned(),
                message: "maintenance lock poisoned".to_owned(),
            })?;
            let still_needs_run = self
                .last_maintenance_day
                .lock()
                .map(|g| *g != Some(today))
                .unwrap_or(false);
            if still_needs_run {
                let _ = self.run_maintenance_locked()?;
                return Ok(());
            }
        }
        // R17: Due automatic backup retries are decoupled from `last_maintenance_day`
        // so restoring the backup directory in the same unlock session retries automatically.
        let _ = self.maybe_run_due_backup();
        Ok(())
    }

    /// R19: Idempotently settles all expired unsettled budgets into savings.
    fn settle_expired_budgets_now(&self) -> Result<Vec<String>, IpcError> {
        let today = self.today()?;
        let now = self.now();
        let (expired_budgets, _) = self
            .coordinator
            .with_store(|s| s.query_maintenance_candidates(today, now))?;
        let mut archived_budget_ids = Vec::new();
        for (budget_id, generation) in expired_budgets {
            let cmd = LedgerCommand::ArchiveBudget(ArchiveBudgetInput {
                operation_id: format!("op-auto-arch-{budget_id}-g{generation}"),
                budget_id: budget_id.clone(),
                today,
                recorded_at: now,
            });
            let key = format!("auto-archive:{budget_id}:g:{generation}");
            match self.coordinator.execute(&cmd, &key, false) {
                Ok(res) => {
                    if !res.idempotent_replay {
                        archived_budget_ids.push(budget_id);
                    }
                }
                Err(err) if err.code() == codes::SETTLEMENT_CONFLICT => {}
                Err(err) => return Err(IpcError::from(err)),
            }
        }
        Ok(archived_budget_ids)
    }

    /// Idempotent foreground maintenance: archives expired unsettled budgets and purges
    /// trash groups past their 30-day retention window.
    pub fn run_maintenance(&self) -> Result<MaintenanceReportDto, IpcError> {
        let _maint_guard = self.maintenance_mu.lock().map_err(|_| IpcError {
            code: codes::STORAGE_ERROR.to_owned(),
            message: "maintenance lock poisoned".to_owned(),
        })?;
        self.run_maintenance_locked()
    }

    fn run_maintenance_locked(&self) -> Result<MaintenanceReportDto, IpcError> {
        let start_epoch = self.lock_epoch.load(Ordering::Acquire);
        let today = self.today()?;
        let now = self.now();
        let archived_budget_ids = self.settle_expired_budgets_now()?;
        let (_, expired_trash) = self
            .coordinator
            .with_store(|s| s.query_maintenance_candidates(today, now))?;

        let mut purged_trash_group_ids = Vec::new();
        for group_id in expired_trash {
            let cmd = LedgerCommand::PurgeTrashGroup(PurgeTrashGroupInput {
                operation_id: format!("op-auto-purge-{group_id}"),
                group_id: group_id.clone(),
                evacuate_to_pool_id: None,
                purged_at: now,
            });
            let key = format!("auto-purge:{group_id}");
            match self.coordinator.execute(&cmd, &key, false) {
                Ok(res) => {
                    if !res.idempotent_replay {
                        purged_trash_group_ids.push(group_id);
                    }
                }
                Err(err)
                    if err.code() == codes::TRASH_GROUP_NOT_FOUND
                        || err.code() == codes::BUDGET_HAS_POSITIVE_BALANCE => {}
                Err(err) => return Err(IpcError::from(err)),
            }
        }

        let (recurring_recorded_count, recurring_pending_count) =
            self.run_recurring_catchup(today, now)?;

        if self.lock_epoch.load(Ordering::Acquire) == start_epoch
            && self.coordinator.is_unlocked().unwrap_or(false)
        {
            if let Ok(mut day_guard) = self.last_maintenance_day.lock() {
                *day_guard = Some(today);
            }
        }

        let _ = self.maybe_run_due_backup();
        self.refresh_reminder_scheduler();

        Ok(MaintenanceReportDto {
            archived_budget_ids,
            purged_trash_group_ids,
            recurring_recorded_count,
            recurring_pending_count,
        })
    }

    /// R32 + F02: Idempotent batch catch-up for recurring occurrences carrying per-date snapshots.
    /// Confirmation items insert in one transaction; automatic items execute via
    /// `execute_recurring_auto_batch` (one transaction, one snapshot load, one final validation).
    fn process_rule_dated_occurrences(
        &self,
        rule: &RecurringRule,
        items: Vec<RecurringDatedOccurrence>,
        now: i64,
    ) -> Result<(u32, u32), IpcError> {
        if items.is_empty() {
            return Ok((0, 0));
        }
        let existing_keys = self
            .coordinator
            .with_store(|s| s.list_occurrence_keys_for_rule(&rule.id))?;
        let new_items: Vec<RecurringDatedOccurrence> = items
            .into_iter()
            .filter(|item| !existing_keys.contains(&item.due_date.to_iso_string()))
            .collect();
        if new_items.is_empty() {
            return Ok((0, 0));
        }

        let mut confirmation_occs = Vec::new();
        let mut auto_items = Vec::new();
        for item in new_items {
            if item.snapshot.execution_mode == RecurringExecutionMode::Confirmation {
                confirmation_occs.push(RecurringOccurrence {
                    id: generate_id("rocc"),
                    rule_id: rule.id.clone(),
                    occurrence_key: item.due_date.to_iso_string(),
                    due_date: item.due_date,
                    status: RecurringOccurrenceStatus::Pending,
                    transaction_id: None,
                    created_at: now,
                });
            } else {
                auto_items.push(item);
            }
        }

        let mut pending_total: u32 = 0;
        if !confirmation_occs.is_empty() {
            pending_total =
                pending_total
                    .saturating_add(self.coordinator.with_store(|s| {
                        s.insert_recurring_occurrences_batch(&confirmation_occs)
                    })?);
        }

        let mut recorded_total: u32 = 0;
        for chunk in auto_items.chunks(MAX_RECURRING_OCCURRENCES_PER_RUN) {
            let mut batch = Vec::with_capacity(chunk.len());
            for item in chunk {
                let due_date = item.due_date;
                let occ_key = due_date.to_iso_string();
                let occ_id = generate_id("rocc");
                let timestamps = self.timestamps_for_date(due_date)?;
                let tx_id = format!("tx-rec-{}-{}", rule.id, occ_key);
                let op_id = format!("op-rec-{}-{}", rule.id, occ_key);
                let idempotency_key = format!("recurring:{}:{occ_key}", rule.id);
                let command = LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: op_id,
                    transaction_id: tx_id.clone(),
                    amount: Money::from_cents(item.snapshot.amount_cents),
                    timestamps,
                    category_id: item.snapshot.category_id.clone(),
                    budget_ids: item.snapshot.budget_ids.clone(),
                    note: item.snapshot.note.clone(),
                });
                let occurrence = RecurringOccurrence {
                    id: occ_id,
                    rule_id: rule.id.clone(),
                    occurrence_key: occ_key,
                    due_date,
                    status: RecurringOccurrenceStatus::Recorded,
                    transaction_id: Some(tx_id),
                    created_at: now,
                };
                batch.push(RecurringAutoBatchItem {
                    command,
                    idempotency_key,
                    occurrence,
                });
            }
            let (rec_c, pend_c) = self
                .coordinator
                .with_store(|s| s.execute_recurring_auto_batch(&batch))?;
            recorded_total = recorded_total.saturating_add(rec_c);
            pending_total = pending_total.saturating_add(pend_c);
        }
        Ok((recorded_total, pending_total))
    }

    fn process_rule_due_dates(
        &self,
        rule: &RecurringRule,
        due_dates: Vec<LedgerDate>,
        now: i64,
    ) -> Result<(u32, u32), IpcError> {
        let items = due_dates
            .into_iter()
            .map(|due_date| RecurringDatedOccurrence {
                due_date,
                snapshot: rule.template.resolve_occurrence_snapshot(due_date),
            })
            .collect();
        self.process_rule_dated_occurrences(rule, items, now)
    }

    fn run_recurring_catchup(&self, today: LedgerDate, now: i64) -> Result<(u32, u32), IpcError> {
        let rules = self.coordinator.with_store(|s| s.list_recurring_rules())?;
        let mut recorded_count: u32 = 0;
        let mut pending_count: u32 = 0;
        for rule in rules {
            if !rule.is_enabled {
                continue;
            }
            let due_dates =
                due_dates_in_range(&rule.template, rule.template.effective_start_date(), today)?;
            let (rec_c, pend_c) = self.process_rule_due_dates(&rule, due_dates, now)?;
            recorded_count = recorded_count.saturating_add(rec_c);
            pending_count = pending_count.saturating_add(pend_c);
        }
        Ok((recorded_count, pending_count))
    }

    /// R22 + F02: Explicitly catches up one batch (up to `MAX_RECURRING_OCCURRENCES_PER_RUN`) of
    /// uncreated recurring due dates earlier than the default 366-day lookback window across
    /// both archived history segments and the current segment.
    pub fn catchup_recurring_rule_history(
        &self,
        rule_id: &str,
    ) -> Result<MaintenanceReportDto, IpcError> {
        let today = self.today()?;
        let now = self.now();
        let rule = self
            .coordinator
            .with_store(|s| s.find_recurring_rule(rule_id))?;
        if !rule.is_enabled {
            return Ok(MaintenanceReportDto {
                archived_budget_ids: Vec::new(),
                purged_trash_group_ids: Vec::new(),
                recurring_recorded_count: 0,
                recurring_pending_count: 0,
            });
        }
        let lookback_floor = today.add_days(-MAX_RECURRING_CATCHUP_DAYS)?;
        if rule.template.earliest_active_start_date() >= lookback_floor {
            return Ok(MaintenanceReportDto {
                archived_budget_ids: Vec::new(),
                purged_trash_group_ids: Vec::new(),
                recurring_recorded_count: 0,
                recurring_pending_count: 0,
            });
        }
        let existing_keys = self
            .coordinator
            .with_store(|s| s.list_occurrence_keys_for_rule(&rule.id))?;
        let uncreated_batch = catchup_due_dates_before_lookback(
            &rule.template,
            today,
            &existing_keys,
            MAX_RECURRING_OCCURRENCES_PER_RUN,
        )?;
        let (recurring_recorded_count, recurring_pending_count) =
            self.process_rule_dated_occurrences(&rule, uncreated_batch, now)?;
        self.refresh_reminder_scheduler();
        Ok(MaintenanceReportDto {
            archived_budget_ids: Vec::new(),
            purged_trash_group_ids: Vec::new(),
            recurring_recorded_count,
            recurring_pending_count,
        })
    }

    pub fn set_theme(&self, theme: ThemeMode) -> Result<ThemeMode, IpcError> {
        if self.coordinator.is_unlocked()? {
            let now = self.now();
            self.coordinator.with_store(|s| {
                s.write_theme_setting(theme, now)?;
                let mut settings = SecuritySettingsStore::load(s)
                    .map_err(|e| CoreError::Storage(e.to_string()))?;
                settings.appearance_theme = theme;
                SecuritySettingsStore::save(s, &settings, now)
                    .map_err(|e| CoreError::Storage(e.to_string()))?;
                if let Ok(mut gs) = self.cached_settings.lock() {
                    *gs = settings;
                }
                Ok(())
            })?;
        }
        if let Ok(mut guard) = self.cached_theme.lock() {
            *guard = theme;
        }
        Ok(theme)
    }

    pub fn get_overview(&self) -> Result<OverviewView, IpcError> {
        self.ensure_daily_maintenance()?;
        let today = self.today()?;
        self.coordinator
            .with_store(|s| s.query_overview(today))
            .map_err(IpcError::from)
    }

    pub fn get_ledger_page(
        &self,
        kind_filter: Option<String>,
        filter: Option<LedgerFilterRequest>,
        limit: u32,
        offset: u32,
    ) -> Result<LedgerListView, IpcError> {
        self.ensure_daily_maintenance()?;
        let ledger_filter = match filter {
            Some(req) => parse_ledger_filter_request(req)?,
            None => LedgerFilter {
                kind: parse_optional_tx_kind(kind_filter.as_deref())?,
                ..LedgerFilter::default()
            },
        };
        self.coordinator
            .with_store(|s| s.query_ledger_filtered(&ledger_filter, limit, offset))
            .map_err(IpcError::from)
    }

    pub fn get_budgets_view(&self) -> Result<BudgetsView, IpcError> {
        self.get_budgets_view_paged(None, None, None)
    }

    pub fn get_budgets_view_paged(
        &self,
        keyword: Option<String>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<BudgetsView, IpcError> {
        self.ensure_daily_maintenance()?;
        let today = self.today()?;
        let page_limit = limit.unwrap_or(abacus_data::storage::OPTION_PAGE_DEFAULT_LIMIT);
        let page_offset = offset.unwrap_or(0);
        self.coordinator
            .with_store(|s| {
                s.query_budgets_view_paged(today, keyword.as_deref(), page_limit, page_offset)
            })
            .map_err(IpcError::from)
    }

    pub fn get_budget_changes(
        &self,
        budget_id: String,
        limit: u32,
        offset: u32,
    ) -> Result<BudgetChangesPageView, IpcError> {
        self.ensure_daily_maintenance()?;
        self.coordinator
            .with_store(|s| s.query_budget_changes(&budget_id, limit, offset))
            .map_err(IpcError::from)
    }

    pub fn get_statistics_view(&self, req: StatisticsRequest) -> Result<StatisticsView, IpcError> {
        self.ensure_daily_maintenance()?;
        let anchor_date = LedgerDate::parse(&req.anchor_date)?;
        let custom_start = parse_optional_date(req.custom_start.as_deref())?;
        let custom_end = parse_optional_date(req.custom_end.as_deref())?;
        self.coordinator
            .with_store(|s| {
                s.query_statistics(req.granularity, anchor_date, custom_start, custom_end)
            })
            .map_err(IpcError::from)
    }

    pub fn get_missed_expenses_for_budget(
        &self,
        budget_id: String,
        window_start: Option<String>,
        window_end: Option<String>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<MissedExpensesView, IpcError> {
        self.ensure_daily_maintenance()?;
        let ws = parse_optional_date(window_start.as_deref())?;
        let we = parse_optional_date(window_end.as_deref())?;
        let page_limit = limit.unwrap_or(30);
        let page_offset = offset.unwrap_or(0);
        self.coordinator
            .with_store(|s| {
                s.query_missed_expenses_for_budget(&budget_id, ws, we, page_limit, page_offset)
            })
            .map_err(IpcError::from)
    }

    pub fn preview_update_budget(
        &self,
        req: PreviewUpdateBudgetRequest,
    ) -> Result<UpdateBudgetPreviewDto, IpcError> {
        let new_start = LedgerDate::parse(&req.start_date)?;
        let new_end = LedgerDate::parse(&req.end_date)?;
        self.coordinator
            .with_store(|s| s.preview_update_budget(&req.budget_id, new_start, new_end))
            .map_err(IpcError::from)
    }

    pub fn get_trash_view(&self) -> Result<TrashView, IpcError> {
        self.get_trash_view_paged(None, None)
    }

    pub fn get_trash_view_paged(
        &self,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<TrashView, IpcError> {
        self.ensure_daily_maintenance()?;
        let now = self.now();
        let page_limit = limit.unwrap_or(abacus_data::storage::TRASH_PAGE_DEFAULT_LIMIT);
        let page_offset = offset.unwrap_or(0);
        self.coordinator
            .with_store(|s| s.query_trash_view_paged(now, page_limit, page_offset))
            .map_err(IpcError::from)
    }

    pub fn get_categories_view(&self) -> Result<CategoriesView, IpcError> {
        self.get_categories_view_paged(None, None, None)
    }

    pub fn get_categories_view_paged(
        &self,
        keyword: Option<String>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<CategoriesView, IpcError> {
        self.ensure_daily_maintenance()?;
        let page_limit = limit.unwrap_or(abacus_data::storage::OPTION_PAGE_DEFAULT_LIMIT);
        let page_offset = offset.unwrap_or(0);
        self.coordinator
            .with_store(|s| {
                s.query_categories_view_paged(keyword.as_deref(), page_limit, page_offset)
            })
            .map_err(IpcError::from)
    }

    pub fn get_category_options(
        &self,
        keyword: Option<String>,
        limit: Option<u32>,
        offset: Option<u32>,
        selected_ids: Option<Vec<String>>,
    ) -> Result<CategoryOptionsPageView, IpcError> {
        self.ensure_daily_maintenance()?;
        let page_limit = limit.unwrap_or(abacus_data::storage::OPTION_PAGE_DEFAULT_LIMIT);
        let page_offset = offset.unwrap_or(0);
        let sel = selected_ids.unwrap_or_default();
        self.coordinator
            .with_store(|s| {
                s.query_category_options(keyword.as_deref(), page_limit, page_offset, &sel)
            })
            .map_err(IpcError::from)
    }

    pub fn get_budget_options(
        &self,
        keyword: Option<String>,
        include_archived: Option<bool>,
        limit: Option<u32>,
        offset: Option<u32>,
        selected_budget_ids: Option<Vec<String>>,
        selected_pool_ids: Option<Vec<String>>,
    ) -> Result<BudgetOptionsPageView, IpcError> {
        self.ensure_daily_maintenance()?;
        let today = self.today()?;
        let page_limit = limit.unwrap_or(abacus_data::storage::OPTION_PAGE_DEFAULT_LIMIT);
        let page_offset = offset.unwrap_or(0);
        let include_arch = include_archived.unwrap_or(true);
        let sel_bids = selected_budget_ids.unwrap_or_default();
        let sel_pids = selected_pool_ids.unwrap_or_default();
        self.coordinator
            .with_store(|s| {
                s.query_budget_options(
                    today,
                    keyword.as_deref(),
                    include_arch,
                    page_limit,
                    page_offset,
                    &sel_bids,
                    &sel_pids,
                )
            })
            .map_err(IpcError::from)
    }

    pub fn get_quick_entry_meta(
        &self,
        selected_expense_id: Option<String>,
    ) -> Result<QuickEntryMetaView, IpcError> {
        self.get_quick_entry_meta_with_selected(selected_expense_id, None, Vec::new(), Vec::new())
    }

    pub fn get_quick_entry_meta_with_selected(
        &self,
        selected_expense_id: Option<String>,
        selected_category_id: Option<String>,
        selected_budget_ids: Vec<String>,
        selected_pool_ids: Vec<String>,
    ) -> Result<QuickEntryMetaView, IpcError> {
        self.ensure_daily_maintenance()?;
        let today = self.today()?;
        self.coordinator
            .with_store(|s| {
                s.query_quick_entry_meta_with_selected(
                    today,
                    selected_expense_id.as_deref(),
                    selected_category_id.as_deref(),
                    &selected_budget_ids,
                    &selected_pool_ids,
                )
            })
            .map_err(IpcError::from)
    }

    pub fn get_funds_view(&self) -> Result<FundsView, IpcError> {
        self.get_funds_view_paged(None, None, None)
    }

    pub fn get_funds_view_paged(
        &self,
        keyword: Option<String>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<FundsView, IpcError> {
        self.ensure_daily_maintenance()?;
        let today = self.today()?;
        let page_limit = limit.unwrap_or(abacus_data::storage::OPTION_PAGE_DEFAULT_LIMIT);
        let page_offset = offset.unwrap_or(0);
        self.coordinator
            .with_store(|s| {
                s.query_funds_view_paged(today, keyword.as_deref(), page_limit, page_offset)
            })
            .map_err(IpcError::from)
    }

    pub fn get_pool_options(
        &self,
        keyword: Option<String>,
        include_archived: Option<bool>,
        limit: Option<u32>,
        offset: Option<u32>,
        selected_pool_ids: Option<Vec<String>>,
    ) -> Result<PoolOptionsPageView, IpcError> {
        self.ensure_daily_maintenance()?;
        let today = self.today()?;
        let page_limit = limit.unwrap_or(abacus_data::storage::OPTION_PAGE_DEFAULT_LIMIT);
        let page_offset = offset.unwrap_or(0);
        let include_arch = include_archived.unwrap_or(true);
        let sel_pids = selected_pool_ids.unwrap_or_default();
        self.coordinator
            .with_store(|s| {
                s.query_pool_options(
                    today,
                    keyword.as_deref(),
                    include_arch,
                    page_limit,
                    page_offset,
                    &sel_pids,
                )
            })
            .map_err(IpcError::from)
    }

    pub fn preview_fund_recovery(
        &self,
        req: PreviewRecoveryRequest,
    ) -> Result<RecoveryPreviewDto, IpcError> {
        let requested_amount = parse_optional_positive_yuan(req.requested_amount_yuan)?;
        let request = RecoveryRequest {
            target_pool_id: req.target_pool_id,
            scope: RecoveryScope::TransferOperation {
                operation_id: req.transfer_operation_id,
            },
            requested_amount,
        };
        self.coordinator
            .with_store(|s| s.preview_fund_recovery(&request))
            .map_err(IpcError::from)
    }

    fn cache_prepared_plan(&self, prepared: PreparedPlan) -> Result<PreparedMutationDto, IpcError> {
        // R15: Embed command fingerprint SHA-256 suffix so even after LRU eviction from
        // `pending_plans`, retrying a lost receipt still resolves idempotently via `operations`.
        let fp_hash = hash_command_fingerprint(&prepared.plan().command_fingerprint);
        let token = format!("{}.{fp_hash}", generate_id("plan"));
        let warnings = prepared
            .warnings()
            .iter()
            .map(|w| match w {
                PlanWarning::BudgetOverdraft(o) => OverdraftWarningDto {
                    budget_id: o.budget_id.clone(),
                    budget_name: o.budget_name.clone(),
                    balance_before_cents: o.balance_before.cents(),
                    deducted_amount_cents: o.deducted_amount.cents(),
                    balance_after_cents: o.balance_after.cents(),
                    overdraft_amount_cents: o.overdraft_amount.cents(),
                },
            })
            .collect();
        let dto = PreparedMutationDto {
            plan_token: token.clone(),
            expected_revision: prepared.expected_revision(),
            command_kind: prepared.command_kind().to_owned(),
            requires_confirmation: prepared.requires_confirmation(),
            warnings,
        };
        let mut cache = self.pending_plans.lock().map_err(|_| IpcError {
            code: codes::STORAGE_ERROR.to_owned(),
            message: "pending plan cache lock poisoned".to_owned(),
        })?;
        cache.insert(token, PendingPlanEntry { prepared });
        Ok(dto)
    }

    fn prepare_and_cache(&self, cmd: &LedgerCommand) -> Result<PreparedMutationDto, IpcError> {
        let prepared = self.coordinator.prepare(cmd)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn snapshot_load_count(&self) -> Result<u64, IpcError> {
        self.coordinator
            .with_store(|s| Ok(s.snapshot_load_count()))
            .map_err(IpcError::from)
    }

    /// Deterministic ID scoped to `(prefix, idempotency_key)` so single-step retries produce
    /// identical command fingerprints for idempotent replay while differing payloads conflict.
    fn deterministic_id(prefix: &str, idempotency_key: &str) -> String {
        let digest = hash_command_fingerprint(&format!("{prefix}:{}", idempotency_key.trim()));
        format!("{prefix}-{}", &digest[..32])
    }

    fn execute_or_prepare_interactive(
        &self,
        cmd: &LedgerCommand,
        idempotency_key: &str,
        expected_revision: Option<u64>,
    ) -> Result<InteractiveSaveOutcomeDto, IpcError> {
        match self
            .coordinator
            .execute_or_prepare_at_revision(cmd, idempotency_key, expected_revision)
            .map_err(IpcError::from)?
        {
            ExecuteOrPrepareResult::Committed(result) => {
                if !result.idempotent_replay
                    && matches!(
                        cmd.command_kind(),
                        "create_budget" | "update_budget" | "restore_trash_group"
                    )
                {
                    let _ = self.settle_expired_budgets_now();
                }
                self.refresh_reminder_scheduler();
                Ok(InteractiveSaveOutcomeDto::Committed { result })
            }
            ExecuteOrPrepareResult::NeedsConfirmation(prepared) => {
                let dto = self.cache_prepared_plan(*prepared)?;
                Ok(InteractiveSaveOutcomeDto::NeedsConfirmation { prepared: dto })
            }
        }
    }

    pub fn save_expense(
        &self,
        req: ExpenseRequest,
        idempotency_key: &str,
    ) -> Result<InteractiveSaveOutcomeDto, IpcError> {
        let input = self.build_expense_input_with_ids(
            req,
            Self::deterministic_id("op", idempotency_key),
            Self::deterministic_id("tx", idempotency_key),
        )?;
        let cmd = LedgerCommand::RecordExpense(input);
        self.execute_or_prepare_interactive(&cmd, idempotency_key, None)
    }

    pub fn save_expense_retroactive(
        &self,
        req: RetroactiveExpenseRequest,
        idempotency_key: &str,
    ) -> Result<InteractiveSaveOutcomeDto, IpcError> {
        let expense = self.build_expense_input_with_ids(
            req.expense,
            Self::deterministic_id("op", idempotency_key),
            Self::deterministic_id("tx", idempotency_key),
        )?;
        let replacement_selections = parse_replacements_map(req.replacement_selections)?;
        let cmd = LedgerCommand::RecordExpenseRetroactive(RetroactiveExpenseInput {
            expense,
            replacement_selections,
        });
        self.execute_or_prepare_interactive(&cmd, idempotency_key, req.expected_revision)
    }

    pub fn save_income(
        &self,
        req: IncomeRequest,
        idempotency_key: &str,
    ) -> Result<InteractiveSaveOutcomeDto, IpcError> {
        let cmd = self.build_income_command(
            req,
            Self::deterministic_id("op", idempotency_key),
            Self::deterministic_id("tx", idempotency_key),
        )?;
        self.execute_or_prepare_interactive(&cmd, idempotency_key, None)
    }

    pub fn save_refund(
        &self,
        req: RefundRequest,
        idempotency_key: &str,
    ) -> Result<InteractiveSaveOutcomeDto, IpcError> {
        let cmd = self.build_refund_command(
            req,
            Self::deterministic_id("op", idempotency_key),
            Self::deterministic_id("tx", idempotency_key),
        )?;
        self.execute_or_prepare_interactive(&cmd, idempotency_key, None)
    }

    pub fn save_create_budget(
        &self,
        req: CreateBudgetRequest,
        idempotency_key: &str,
    ) -> Result<InteractiveSaveOutcomeDto, IpcError> {
        let cmd = self.build_create_budget_command(
            req,
            Self::deterministic_id("op", idempotency_key),
            Self::deterministic_id("bdg", idempotency_key),
            Self::deterministic_id("pool", idempotency_key),
        )?;
        self.execute_or_prepare_interactive(&cmd, idempotency_key, None)
    }

    pub fn save_update_budget(
        &self,
        req: UpdateBudgetRequest,
        idempotency_key: &str,
    ) -> Result<InteractiveSaveOutcomeDto, IpcError> {
        let expected_revision = req.expected_revision;
        let cmd =
            self.build_update_budget_command(req, Self::deterministic_id("op", idempotency_key))?;
        self.execute_or_prepare_interactive(&cmd, idempotency_key, expected_revision)
    }

    pub fn save_transfer_funds(
        &self,
        req: TransferFundsRequest,
        idempotency_key: &str,
    ) -> Result<InteractiveSaveOutcomeDto, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let cmd = LedgerCommand::TransferFunds(TransferFundsInput {
            operation_id: Self::deterministic_id("op", idempotency_key),
            from_pool_id: req.from_pool_id,
            to_pool_id: req.to_pool_id,
            amount,
            recorded_at: self.now(),
        });
        self.execute_or_prepare_interactive(&cmd, idempotency_key, None)
    }

    pub fn save_create_category(
        &self,
        req: CreateCategoryRequest,
        idempotency_key: &str,
    ) -> Result<InteractiveSaveOutcomeDto, IpcError> {
        let cmd = LedgerCommand::CreateCategory(CreateCategoryInput {
            operation_id: Self::deterministic_id("op", idempotency_key),
            category_id: Self::deterministic_id("cat", idempotency_key),
            name: req.name,
            recorded_at: self.now(),
        });
        self.execute_or_prepare_interactive(&cmd, idempotency_key, None)
    }

    pub fn save_rename_category(
        &self,
        req: RenameCategoryRequest,
        idempotency_key: &str,
    ) -> Result<InteractiveSaveOutcomeDto, IpcError> {
        let cmd = LedgerCommand::RenameCategory(RenameCategoryInput {
            operation_id: Self::deterministic_id("op", idempotency_key),
            category_id: req.category_id,
            new_name: req.new_name,
            recorded_at: self.now(),
        });
        self.execute_or_prepare_interactive(&cmd, idempotency_key, req.expected_revision)
    }

    pub fn save_delete_category(
        &self,
        req: DeleteCategoryRequest,
        idempotency_key: &str,
    ) -> Result<InteractiveSaveOutcomeDto, IpcError> {
        let cmd = LedgerCommand::DeleteCategory(DeleteCategoryInput {
            operation_id: Self::deterministic_id("op", idempotency_key),
            category_id: req.category_id,
            deleted_at: self.now(),
        });
        self.execute_or_prepare_interactive(&cmd, idempotency_key, req.expected_revision)
    }

    fn build_income_command(
        &self,
        req: IncomeRequest,
        operation_id: String,
        transaction_id: String,
    ) -> Result<LedgerCommand, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let date = LedgerDate::parse(&req.accounting_date)?;
        let timestamps = self.timestamps_for_date(date)?;
        let mut allocations = Vec::with_capacity(req.allocations.len());
        for row in req.allocations {
            allocations.push(IncomeAllocationInput {
                target_pool_id: row.target_pool_id,
                amount: Money::from_yuan_str(&row.amount_yuan)?,
            });
        }
        Ok(LedgerCommand::RecordIncome(RecordIncomeInput {
            operation_id,
            transaction_id,
            amount,
            timestamps,
            category_id: normalize_opt_id(req.category_id),
            allocations,
            note: req.note.trim().to_owned(),
        }))
    }

    fn build_refund_command(
        &self,
        req: RefundRequest,
        operation_id: String,
        transaction_id: String,
    ) -> Result<LedgerCommand, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let date = LedgerDate::parse(&req.accounting_date)?;
        let timestamps = self.timestamps_for_date(date)?;
        Ok(LedgerCommand::RecordRefund(RecordRefundInput {
            operation_id,
            transaction_id,
            original_expense_id: req.original_expense_id,
            amount,
            timestamps,
            note: req.note.trim().to_owned(),
        }))
    }

    fn build_create_budget_command(
        &self,
        req: CreateBudgetRequest,
        operation_id: String,
        budget_id: String,
        pool_id: String,
    ) -> Result<LedgerCommand, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let start = LedgerDate::parse(&req.start_date)?;
        let end = LedgerDate::parse(&req.end_date)?;
        let range = DateRange::new(start, end)?;
        let today = self.today()?;
        Ok(LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id,
                budget_id,
                pool_id,
                name: req.name,
                amount,
                range,
                recorded_at: self.now(),
            },
            today,
        })
    }

    fn build_update_budget_command(
        &self,
        req: UpdateBudgetRequest,
        operation_id: String,
    ) -> Result<LedgerCommand, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let start = LedgerDate::parse(&req.start_date)?;
        let end = LedgerDate::parse(&req.end_date)?;
        let range = DateRange::new(start, end)?;
        let today = self.today()?;
        Ok(LedgerCommand::UpdateBudget {
            input: UpdateBudgetInput {
                operation_id,
                budget_id: req.budget_id,
                name: req.name,
                amount,
                range,
                unlink_out_of_range_expense_ids: req.unlink_out_of_range_expense_ids,
                confirm_keep_out_of_range_expenses: req.confirm_keep_out_of_range_expenses,
                recorded_at: self.now(),
            },
            today,
        })
    }

    pub fn prepare_expense(&self, req: ExpenseRequest) -> Result<PreparedMutationDto, IpcError> {
        let cmd = LedgerCommand::RecordExpense(self.build_expense_input(req)?);
        self.prepare_and_cache(&cmd)
    }

    pub fn prepare_income(&self, req: IncomeRequest) -> Result<PreparedMutationDto, IpcError> {
        let cmd = self.build_income_command(req, generate_id("op"), generate_id("tx"))?;
        self.prepare_and_cache(&cmd)
    }

    pub fn prepare_refund(&self, req: RefundRequest) -> Result<PreparedMutationDto, IpcError> {
        let cmd = self.build_refund_command(req, generate_id("op"), generate_id("tx"))?;
        self.prepare_and_cache(&cmd)
    }

    pub fn prepare_create_budget(
        &self,
        req: CreateBudgetRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let cmd = self.build_create_budget_command(
            req,
            generate_id("op"),
            generate_id("bdg"),
            generate_id("pool"),
        )?;
        self.prepare_and_cache(&cmd)
    }

    pub fn prepare_update_budget(
        &self,
        req: UpdateBudgetRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let expected_revision = req.expected_revision;
        let cmd = self.build_update_budget_command(req, generate_id("op"))?;
        // W04: Enforce optimistic revision check so stale editors cannot overwrite concurrent edits.
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, expected_revision)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn prepare_create_category(
        &self,
        req: CreateCategoryRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let cmd = LedgerCommand::CreateCategory(CreateCategoryInput {
            operation_id: generate_id("op"),
            category_id: generate_id("cat"),
            name: req.name,
            recorded_at: self.now(),
        });
        self.prepare_and_cache(&cmd)
    }

    pub fn prepare_rename_category(
        &self,
        req: RenameCategoryRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let cmd = LedgerCommand::RenameCategory(RenameCategoryInput {
            operation_id: generate_id("op"),
            category_id: req.category_id,
            new_name: req.new_name,
            recorded_at: self.now(),
        });
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn prepare_delete_category(
        &self,
        req: DeleteCategoryRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let cmd = LedgerCommand::DeleteCategory(DeleteCategoryInput {
            operation_id: generate_id("op"),
            category_id: req.category_id,
            deleted_at: self.now(),
        });
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn prepare_transfer_funds(
        &self,
        req: TransferFundsRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let cmd = LedgerCommand::TransferFunds(TransferFundsInput {
            operation_id: generate_id("op"),
            from_pool_id: req.from_pool_id,
            to_pool_id: req.to_pool_id,
            amount,
            recorded_at: self.now(),
        });
        self.prepare_and_cache(&cmd)
    }

    pub fn prepare_recover_funds(
        &self,
        req: RecoverFundsRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let requested_amount = parse_optional_positive_yuan(req.requested_amount_yuan)?;
        let mut replacement_selections = Vec::with_capacity(req.replacement_selections.len());
        for sel in req.replacement_selections {
            replacement_selections.push(ReplacementSelection {
                lot_id: sel.lot_id,
                amount: Money::from_yuan_str(&sel.amount_yuan)?,
            });
        }
        let cmd = LedgerCommand::RecoverFunds(RecoverFundsInput {
            operation_id: generate_id("op"),
            request: RecoveryRequest {
                target_pool_id: req.target_pool_id,
                scope: RecoveryScope::TransferOperation {
                    operation_id: req.transfer_operation_id,
                },
                requested_amount,
            },
            replacement_selections,
            recorded_at: self.now(),
        });
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn preview_extend_budget(
        &self,
        req: PreviewExtendBudgetRequest,
    ) -> Result<MutationImpactPreviewDto, IpcError> {
        let new_end_date = LedgerDate::parse(&req.new_end_date)?;
        let today = self.today()?;
        self.coordinator
            .with_store(|s| s.preview_extend_budget(&req.budget_id, new_end_date, today))
            .map_err(IpcError::from)
    }

    pub fn prepare_extend_budget(
        &self,
        req: ExtendBudgetRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let new_end_date = LedgerDate::parse(&req.new_end_date)?;
        let today = self.today()?;
        let replacement_selections = parse_replacements_list(req.replacement_selections)?;
        let cmd = LedgerCommand::ExtendBudget(ExtendBudgetInput {
            operation_id: generate_id("op"),
            budget_id: req.budget_id,
            new_end_date,
            today,
            replacement_selections,
            recorded_at: self.now(),
        });
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn prepare_attach_expenses_to_budget(
        &self,
        req: AttachExpensesRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let today = self.today()?;
        let cmd = LedgerCommand::AttachExpensesToBudget(AttachExpensesToBudgetInput {
            operation_id: generate_id("op"),
            budget_id: req.budget_id,
            expense_ids: req.expense_ids,
            today,
            recorded_at: self.now(),
        });
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn prepare_archive_budget(
        &self,
        req: ArchiveBudgetRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let today = self.today()?;
        let cmd = LedgerCommand::ArchiveBudget(ArchiveBudgetInput {
            operation_id: generate_id("op"),
            budget_id: req.budget_id,
            today,
            recorded_at: self.now(),
        });
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn preview_expense_retroactive(
        &self,
        req: ExpenseRequest,
    ) -> Result<MutationImpactPreviewDto, IpcError> {
        let input = self.build_expense_input(req)?;
        self.coordinator
            .with_store(|s| s.preview_expense_retroactive(&input))
            .map_err(IpcError::from)
    }

    pub fn prepare_expense_retroactive(
        &self,
        req: RetroactiveExpenseRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let expense = self.build_expense_input(req.expense)?;
        let replacement_selections = parse_replacements_map(req.replacement_selections)?;
        let cmd = LedgerCommand::RecordExpenseRetroactive(RetroactiveExpenseInput {
            expense,
            replacement_selections,
        });
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn preview_update_transaction(
        &self,
        req: PreviewUpdateTransactionRequest,
    ) -> Result<MutationImpactPreviewDto, IpcError> {
        let payload = self.parse_update_tx_payload(req.payload)?;
        let now = self.now();
        self.coordinator
            .with_store(|s| s.preview_update_transaction(&req.transaction_id, &payload, now))
            .map_err(IpcError::from)
    }

    pub fn prepare_update_transaction(
        &self,
        req: UpdateTransactionRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let payload = self.parse_update_tx_payload(req.payload)?;
        let replacement_selections = parse_replacements_map(req.replacement_selections)?;
        let cmd = LedgerCommand::UpdateTransaction(UpdateTransactionInput {
            operation_id: generate_id("op"),
            transaction_id: req.transaction_id,
            payload,
            replacement_selections,
            recorded_at: self.now(),
        });
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn preview_soft_delete_transaction(
        &self,
        transaction_id: String,
    ) -> Result<MutationImpactPreviewDto, IpcError> {
        self.coordinator
            .with_store(|s| s.preview_soft_delete_transaction(&transaction_id))
            .map_err(IpcError::from)
    }

    pub fn prepare_soft_delete_transaction(
        &self,
        req: SoftDeleteTransactionRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let replacement_selections = parse_replacements_map(req.replacement_selections)?;
        let cmd = LedgerCommand::SoftDeleteTransaction(SoftDeleteTransactionInput {
            operation_id: generate_id("op"),
            group_id: generate_id("tgrp"),
            transaction_id: req.transaction_id,
            replacement_selections,
            deleted_at: self.now(),
        });
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn preview_soft_delete_budget(
        &self,
        budget_id: &str,
    ) -> Result<BudgetDeletePreviewDto, IpcError> {
        self.coordinator
            .with_store(|s| s.preview_soft_delete_budget(budget_id))
            .map_err(IpcError::from)
    }

    pub fn prepare_soft_delete_budget(
        &self,
        req: SoftDeleteBudgetRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let cmd = LedgerCommand::SoftDeleteBudget(SoftDeleteBudgetInput {
            operation_id: generate_id("op"),
            group_id: generate_id("tgrp"),
            budget_id: req.budget_id,
            evacuate_to_pool_id: normalize_opt_id(req.evacuate_to_pool_id),
            deleted_at: self.now(),
        });
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn preview_restore_trash_group(
        &self,
        group_id: String,
    ) -> Result<MutationImpactPreviewDto, IpcError> {
        self.coordinator
            .with_store(|s| s.preview_restore_trash_group(&group_id))
            .map_err(IpcError::from)
    }

    pub fn prepare_restore_trash_group(
        &self,
        req: RestoreTrashGroupRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let today = self.today()?;
        let replacement_selections = parse_replacements_map(req.replacement_selections)?;
        let cmd = LedgerCommand::RestoreTrashGroup(RestoreTrashGroupInput {
            operation_id: generate_id("op"),
            group_id: req.group_id,
            today,
            replacement_selections,
            unlink_deleted_budgets: req.unlink_deleted_budgets,
            recorded_at: self.now(),
        });
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn preview_purge_trash_group(
        &self,
        group_id: &str,
    ) -> Result<PurgeTrashGroupPreviewDto, IpcError> {
        self.coordinator
            .with_store(|s| s.preview_purge_trash_group(group_id))
            .map_err(IpcError::from)
    }

    pub fn prepare_purge_trash_group(
        &self,
        req: PurgeTrashGroupRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let cmd = LedgerCommand::PurgeTrashGroup(PurgeTrashGroupInput {
            operation_id: generate_id("op"),
            group_id: req.group_id,
            evacuate_to_pool_id: normalize_opt_id(req.evacuate_to_pool_id),
            purged_at: self.now(),
        });
        self.prepare_and_cache(&cmd)
    }

    fn build_expense_input_with_ids(
        &self,
        req: ExpenseRequest,
        operation_id: String,
        transaction_id: String,
    ) -> Result<RecordExpenseInput, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let date = LedgerDate::parse(&req.accounting_date)?;
        let timestamps = self.timestamps_for_date(date)?;
        Ok(RecordExpenseInput {
            operation_id,
            transaction_id,
            amount,
            timestamps,
            category_id: normalize_opt_id(req.category_id),
            budget_ids: req.budget_ids,
            note: req.note.trim().to_owned(),
        })
    }

    fn build_expense_input(&self, req: ExpenseRequest) -> Result<RecordExpenseInput, IpcError> {
        self.build_expense_input_with_ids(req, generate_id("op"), generate_id("tx"))
    }

    fn parse_update_tx_payload(
        &self,
        req: UpdateTransactionPayloadRequest,
    ) -> Result<UpdateTransactionPayload, IpcError> {
        match req {
            UpdateTransactionPayloadRequest::Expense {
                amount_yuan,
                accounting_date,
                category_id,
                budget_ids,
                note,
            } => Ok(UpdateTransactionPayload::Expense {
                amount: Money::from_yuan_str(&amount_yuan)?,
                timestamps: self.timestamps_for_date(LedgerDate::parse(&accounting_date)?)?,
                category_id: normalize_opt_id(category_id),
                budget_ids,
                note: note.trim().to_owned(),
            }),
            UpdateTransactionPayloadRequest::Income {
                amount_yuan,
                accounting_date,
                category_id,
                allocations,
                note,
            } => {
                let mut parsed = Vec::with_capacity(allocations.len());
                for a in allocations {
                    parsed.push(IncomeAllocationInput {
                        target_pool_id: a.target_pool_id,
                        amount: Money::from_yuan_str(&a.amount_yuan)?,
                    });
                }
                Ok(UpdateTransactionPayload::Income {
                    amount: Money::from_yuan_str(&amount_yuan)?,
                    timestamps: self.timestamps_for_date(LedgerDate::parse(&accounting_date)?)?,
                    category_id: normalize_opt_id(category_id),
                    allocations: parsed,
                    note: note.trim().to_owned(),
                })
            }
            UpdateTransactionPayloadRequest::Refund {
                amount_yuan,
                accounting_date,
                note,
            } => Ok(UpdateTransactionPayload::Refund {
                amount: Money::from_yuan_str(&amount_yuan)?,
                timestamps: self.timestamps_for_date(LedgerDate::parse(&accounting_date)?)?,
                note: note.trim().to_owned(),
            }),
        }
    }

    pub fn commit_plan(
        &self,
        plan_token: &str,
        idempotency_key: &str,
        confirmed: bool,
    ) -> Result<CommitResult, IpcError> {
        // Locked-state rejection always runs before cache lookup.
        if !self.coordinator.is_unlocked()? {
            return Err(IpcError {
                code: codes::DATABASE_LOCKED.to_owned(),
                message: "database is locked".to_owned(),
            });
        }
        let trimmed_key = idempotency_key.trim();
        if trimmed_key.is_empty() {
            return Err(IpcError {
                code: codes::EMPTY_IDEMPOTENCY_KEY.to_owned(),
                message: "idempotency key must not be empty".to_owned(),
            });
        }
        let cached_entry = {
            let cache = self.pending_plans.lock().map_err(|_| IpcError {
                code: codes::STORAGE_ERROR.to_owned(),
                message: "pending plan cache lock poisoned".to_owned(),
            })?;
            cache.get(plan_token)
        };
        let Some(entry) = cached_entry else {
            // R15: Plan token evicted from memory cache -> check persisted `operations` table
            // before returning `STALE_PLAN` so lost receipts replay idempotently.
            let fp_hash = extract_plan_token_fingerprint_hash(plan_token);
            if let Some(replay) = self
                .coordinator
                .with_store(|s| s.check_idempotency_by_hash(trimmed_key, fp_hash))
                .map_err(IpcError::from)?
            {
                return Ok(replay);
            }
            return Err(IpcError {
                code: codes::STALE_PLAN.to_owned(),
                message: "prepared plan expired or not found".to_owned(),
            });
        };
        let result = self
            .coordinator
            .commit(&entry.prepared, trimmed_key, confirmed)
            .map_err(IpcError::from)?;
        // R19: Immediately settle any budget that became expired due to create/update/restore
        // even if daily maintenance has already executed today.
        if matches!(
            entry.prepared.command_kind(),
            "create_budget" | "update_budget" | "restore_trash_group"
        ) {
            let _ = self.settle_expired_budgets_now();
        }
        self.refresh_reminder_scheduler();
        Ok(result)
    }

    // ---------- P7 Recurring Expenses & Reminders ----------

    pub fn get_recurring_view(
        &self,
        pending_limit: Option<u32>,
        pending_offset: Option<u32>,
    ) -> Result<RecurringView, IpcError> {
        self.get_recurring_view_paged(pending_limit, pending_offset, None, None, None)
    }

    pub fn get_recurring_view_paged(
        &self,
        pending_limit: Option<u32>,
        pending_offset: Option<u32>,
        rules_keyword: Option<String>,
        rules_limit: Option<u32>,
        rules_offset: Option<u32>,
    ) -> Result<RecurringView, IpcError> {
        self.ensure_daily_maintenance()?;
        let today = self.today()?;
        let p_limit = pending_limit.unwrap_or(30);
        let p_offset = pending_offset.unwrap_or(0);
        let r_limit = rules_limit.unwrap_or(abacus_data::storage::OPTION_PAGE_DEFAULT_LIMIT);
        let r_offset = rules_offset.unwrap_or(0);
        self.coordinator
            .with_store(|s| {
                s.query_recurring_view_paged(
                    today,
                    p_limit,
                    p_offset,
                    rules_keyword.as_deref(),
                    r_limit,
                    r_offset,
                )
            })
            .map_err(IpcError::from)
    }

    fn invalidate_pending_plans_for_recurring_rule(&self, rule_id: &str) {
        if let Ok(mut cache) = self.pending_plans.lock() {
            cache.invalidate_recurring_rule(rule_id);
        }
    }

    /// R12 & R21: Shared post-save hook for create, update, and toggle of recurring rules.
    fn after_recurring_rule_saved(
        &self,
        is_enabled: bool,
        today: LedgerDate,
        now: i64,
    ) -> Result<(), IpcError> {
        if is_enabled {
            let _ = self.run_recurring_catchup(today, now)?;
        }
        self.refresh_reminder_scheduler();
        Ok(())
    }

    fn recurring_rule_create_fingerprint(
        name: &str,
        template: &RecurringRuleTemplate,
        is_enabled: bool,
    ) -> String {
        hash_command_fingerprint(&recurring_rule_create_fingerprint_preimage(
            name, template, is_enabled,
        ))
    }

    pub fn create_recurring_rule(
        &self,
        req: RecurringRuleRequest,
    ) -> Result<RecurringRuleDto, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let start_date = LedgerDate::parse(&req.start_date)?;
        let now = self.now();
        let today = self.today()?;
        let mut template = RecurringRuleTemplate {
            amount_cents: amount.cents(),
            cadence: req.cadence,
            execution_mode: req.execution_mode,
            start_date,
            category_id: normalize_opt_id(req.category_id),
            budget_ids: req.budget_ids,
            note: req.note.trim().to_owned(),
            paused_intervals: Vec::new(),
            schedule_effective_from: None,
            history_segments: Vec::new(),
            pending_snapshots: BTreeMap::new(),
        };
        if !req.is_enabled {
            template.record_disabled_on(start_date.min(today));
        }
        validate_recurring_rule(&req.name, &template)?;

        let (rule_id, run_enabled) = if let Some(raw_key) = req.idempotency_key.as_deref() {
            let trimmed_key = raw_key.trim();
            if trimmed_key.is_empty() {
                return Err(IpcError {
                    code: codes::EMPTY_IDEMPOTENCY_KEY.to_owned(),
                    message: "idempotency_key must not be empty".to_owned(),
                });
            }
            let rule_id = Self::deterministic_id("rec", trimmed_key);
            let op_id = Self::deterministic_id("op", trimmed_key);
            let fp_hash =
                Self::recurring_rule_create_fingerprint(&req.name, &template, req.is_enabled);
            let rule = RecurringRule {
                id: rule_id,
                name: req.name.trim().to_owned(),
                template,
                is_enabled: req.is_enabled,
                created_at: now,
                updated_at: now,
            };
            let outcome = self.coordinator.with_store(|s| {
                s.create_recurring_rule_idempotent(&rule, &op_id, trimmed_key, &fp_hash, now)
            })?;
            let is_enabled = if outcome.idempotent_replay {
                self.coordinator
                    .with_store(|s| s.find_recurring_rule(&outcome.rule_id))?
                    .is_enabled
            } else {
                rule.is_enabled
            };
            (outcome.rule_id, is_enabled)
        } else {
            let rule = RecurringRule {
                id: generate_id("rec"),
                name: req.name.trim().to_owned(),
                template,
                is_enabled: req.is_enabled,
                created_at: now,
                updated_at: now,
            };
            let is_enabled = rule.is_enabled;
            let rule_id = rule.id.clone();
            self.coordinator
                .with_store(|s| s.create_recurring_rule(&rule))?;
            (rule_id, is_enabled)
        };

        self.after_recurring_rule_saved(run_enabled, today, now)?;
        self.coordinator
            .with_store(|s| s.query_recurring_rule_dto(today, &rule_id))
            .map_err(IpcError::from)
    }

    fn evaluate_recurring_rule_update(
        &self,
        req: &PreviewUpdateRecurringRuleRequest,
    ) -> Result<EvaluatedRecurringRuleUpdate, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let start_date = LedgerDate::parse(&req.start_date)?;
        let today = self.today()?;
        let (existing, existing_keys, today_is_processed) = self.coordinator.with_store(|s| {
            let rule = s.find_recurring_rule(&req.rule_id)?;
            let keys = s.list_occurrence_keys_for_rule(&req.rule_id)?;
            let processed = s.is_rule_processed_on_date(&req.rule_id, today)?;
            Ok((rule, keys, processed))
        })?;
        let draft = RecurringRuleDraft {
            name: req.name.trim().to_owned(),
            amount_cents: amount.cents(),
            cadence: req.cadence,
            execution_mode: req.execution_mode,
            start_date,
            category_id: normalize_opt_id(req.category_id.clone()),
            budget_ids: req.budget_ids.clone(),
            note: req.note.trim().to_owned(),
            is_enabled: req.is_enabled,
        };
        let transition = evaluate_recurring_rule_transition(
            &existing,
            &draft,
            today,
            &existing_keys,
            today_is_processed,
        )?;

        let backfill_candidates = &transition.backfill_candidates;
        let backfill_candidate_count = u64::try_from(backfill_candidates.len()).unwrap_or(0);
        let backfill_total_amount_cents = i64::try_from(backfill_candidates.len())
            .ok()
            .and_then(|cnt| cnt.checked_mul(amount.cents()))
            .ok_or_else(|| IpcError {
                code: codes::AMOUNT_OVERFLOW.to_owned(),
                message: "backfill total amount overflow".to_owned(),
            })?;
        let backfill_first_date = backfill_candidates.first().copied();
        let backfill_last_date = backfill_candidates.last().copied();
        let backfill_sample_dates = if backfill_candidates.len() <= 12 {
            backfill_candidates.clone()
        } else {
            let mut sample = Vec::with_capacity(12);
            sample.extend_from_slice(&backfill_candidates[..10]);
            sample.extend_from_slice(&backfill_candidates[backfill_candidates.len() - 2..]);
            sample
        };

        let existing_fp = recurring_rule_state_fingerprint(&existing);
        let proposed_rule = RecurringRule {
            id: existing.id.clone(),
            name: draft.name,
            template: transition.default_template.clone(),
            is_enabled: draft.is_enabled,
            created_at: existing.created_at,
            updated_at: existing.updated_at,
        };
        let proposed_fp = recurring_rule_state_fingerprint(&proposed_rule);
        let backfill_dates_csv = backfill_candidates
            .iter()
            .map(|d| d.to_iso_string())
            .collect::<Vec<_>>()
            .join(",");
        let digest_input = format!(
            "existing={existing_fp}|proposed={proposed_fp}|today={}|dates={backfill_dates_csv}|trunc={}",
            today.to_iso_string(),
            transition.backfill_truncated_before_window_count,
        );
        let preview_digest = hash_command_fingerprint(&digest_input);

        let preview = UpdateRecurringRulePreviewDto {
            rule_id: existing.id.clone(),
            today,
            default_effective_from: transition.default_effective_from,
            next_due_date_future_only: transition.next_due_date_future_only,
            old_amount_cents: existing.template.amount_cents,
            new_amount_cents: amount.cents(),
            old_cadence: existing.template.cadence,
            new_cadence: req.cadence,
            old_execution_mode: existing.template.execution_mode,
            new_execution_mode: req.execution_mode,
            old_start_date: existing.template.start_date,
            new_start_date: start_date,
            old_is_enabled: existing.is_enabled,
            new_is_enabled: req.is_enabled,
            template_changed: transition.template_changed,
            backfill_candidate_count,
            backfill_total_amount_cents,
            backfill_first_date,
            backfill_last_date,
            backfill_sample_dates,
            backfill_truncated_before_window_count: transition
                .backfill_truncated_before_window_count,
            preview_digest,
        };

        Ok(EvaluatedRecurringRuleUpdate {
            existing,
            preview,
            transition,
        })
    }

    /// N3: Read-only preview of a recurring rule edit showing future-only effective date
    /// and any optional historical backfill candidates without modifying the ledger.
    pub fn preview_update_recurring_rule(
        &self,
        req: PreviewUpdateRecurringRuleRequest,
    ) -> Result<UpdateRecurringRulePreviewDto, IpcError> {
        Ok(self.evaluate_recurring_rule_update(&req)?.preview)
    }

    pub fn update_recurring_rule(
        &self,
        req: UpdateRecurringRuleRequest,
    ) -> Result<RecurringRuleDto, IpcError> {
        let preview_req = PreviewUpdateRecurringRuleRequest {
            rule_id: req.rule_id.clone(),
            name: req.name.clone(),
            amount_yuan: req.amount_yuan.clone(),
            cadence: req.cadence,
            execution_mode: req.execution_mode,
            start_date: req.start_date.clone(),
            category_id: req.category_id.clone(),
            budget_ids: req.budget_ids.clone(),
            note: req.note.clone(),
            is_enabled: req.is_enabled,
        };
        let evaluated = self.evaluate_recurring_rule_update(&preview_req)?;
        let existing = evaluated.existing;
        let preview = evaluated.preview;
        let transition = evaluated.transition;
        let now = self.now();
        let today = preview.today;

        // Validate backfill preconditions strictly before any side effects (pre-settlement).
        if req.backfill_past_due {
            if !req.is_enabled {
                return Err(IpcError {
                    code: codes::INVALID_RECURRING_RULE.to_owned(),
                    message: "已停用的规则不能执行历史补记".to_owned(),
                });
            }
            let Some(ref confirmed_digest) = req.confirmed_preview_digest else {
                return Err(IpcError {
                    code: codes::CONFIRMATION_REQUIRED.to_owned(),
                    message: "启用历史补记前必须先预览并确认补记明细".to_owned(),
                });
            };
            if confirmed_digest != &preview.preview_digest {
                return Err(IpcError {
                    code: codes::STALE_PLAN.to_owned(),
                    message: "周期规则或日期已变化，补记预览已失效，请重新预览并确认".to_owned(),
                });
            }
        } else if let Some(settle_through) = transition.pre_settle_old_through {
            // F02 & X1: Settle due occurrences belonging to the previous active schedule first.
            let old_due_dates = due_dates_in_range(
                &existing.template,
                existing.template.effective_start_date(),
                settle_through,
            )?;
            let _ = self.process_rule_due_dates(&existing, old_due_dates, now)?;
        }

        let (mut target_template, should_catchup_rule) = if req.backfill_past_due {
            (transition.backfill_template, true)
        } else {
            (
                transition.default_template,
                transition.default_catchup_new_rule,
            )
        };

        let updated_id = existing.id.clone();
        let pending_keys = self
            .coordinator
            .with_store(|s| s.list_pending_occurrence_keys_for_rule(&updated_id))?;
        target_template.prune_and_freeze_pending_snapshots(&existing.template, &pending_keys);

        let updated = RecurringRule {
            id: existing.id,
            name: req.name.trim().to_owned(),
            template: target_template,
            is_enabled: req.is_enabled,
            created_at: existing.created_at,
            updated_at: now,
        };
        self.coordinator
            .with_store(|s| s.update_recurring_rule(&updated))?;
        // N4: Evict cached uncommitted confirmation plans for this rule immediately.
        self.invalidate_pending_plans_for_recurring_rule(&updated_id);
        if should_catchup_rule {
            let due_dates = due_dates_in_range(
                &updated.template,
                updated.template.effective_start_date(),
                today,
            )?;
            let _ = self.process_rule_due_dates(&updated, due_dates, now)?;
        }
        self.refresh_reminder_scheduler();
        self.coordinator
            .with_store(|s| s.query_recurring_rule_dto(today, &updated.id))
            .map_err(IpcError::from)
    }

    pub fn toggle_recurring_rule(
        &self,
        rule_id: &str,
        is_enabled: bool,
    ) -> Result<RecurringRuleDto, IpcError> {
        let now = self.now();
        let today = self.today()?;
        let (existing, existing_keys, today_is_processed) = self.coordinator.with_store(|s| {
            let rule = s.find_recurring_rule(rule_id)?;
            let keys = s.list_occurrence_keys_for_rule(rule_id)?;
            let processed = s.is_rule_processed_on_date(rule_id, today)?;
            Ok((rule, keys, processed))
        })?;
        let draft = RecurringRuleDraft {
            name: existing.name.clone(),
            amount_cents: existing.template.amount_cents,
            cadence: existing.template.cadence,
            execution_mode: existing.template.execution_mode,
            start_date: existing.template.start_date,
            category_id: existing.template.category_id.clone(),
            budget_ids: existing.template.budget_ids.clone(),
            note: existing.template.note.clone(),
            is_enabled,
        };
        let transition = evaluate_recurring_rule_transition(
            &existing,
            &draft,
            today,
            &existing_keys,
            today_is_processed,
        )?;

        if let Some(settle_through) = transition.pre_settle_old_through {
            // X1: Settle active due dates strictly before `today` prior to pausing.
            let old_due_dates = due_dates_in_range(
                &existing.template,
                existing.template.effective_start_date(),
                settle_through,
            )?;
            let _ = self.process_rule_due_dates(&existing, old_due_dates, now)?;
        }

        let mut target_template = transition.default_template;
        let pending_keys = self
            .coordinator
            .with_store(|s| s.list_pending_occurrence_keys_for_rule(rule_id))?;
        target_template.prune_and_freeze_pending_snapshots(&existing.template, &pending_keys);

        let updated = RecurringRule {
            id: existing.id,
            name: existing.name,
            template: target_template,
            is_enabled,
            created_at: existing.created_at,
            updated_at: now,
        };
        self.coordinator
            .with_store(|s| s.update_recurring_rule(&updated))?;
        // N4: Evict cached uncommitted confirmation plans for this rule immediately.
        self.invalidate_pending_plans_for_recurring_rule(rule_id);
        if transition.default_catchup_new_rule {
            self.after_recurring_rule_saved(true, today, now)?;
        } else {
            self.refresh_reminder_scheduler();
        }
        self.coordinator
            .with_store(|s| s.query_recurring_rule_dto(today, rule_id))
            .map_err(IpcError::from)
    }

    pub fn delete_recurring_rule(&self, rule_id: &str) -> Result<(), IpcError> {
        self.coordinator
            .with_store(|s| s.delete_recurring_rule(rule_id))
            .map_err(IpcError::from)?;
        self.invalidate_pending_plans_for_recurring_rule(rule_id);
        Ok(())
    }

    pub fn prepare_confirm_recurring_occurrence(
        &self,
        req: ConfirmRecurringOccurrenceRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let occ = self
            .coordinator
            .with_store(|s| s.find_recurring_occurrence(&req.occurrence_id))?;
        if occ.status != RecurringOccurrenceStatus::Pending {
            return Err(IpcError {
                code: codes::RECURRING_OCCURRENCE_ALREADY_PROCESSED.to_owned(),
                message: "该周期支出实例已处理".to_owned(),
            });
        }
        let rule = self
            .coordinator
            .with_store(|s| s.find_recurring_rule(&occ.rule_id))?;
        let current_rule_fp = recurring_rule_state_fingerprint(&rule);
        if req
            .expected_rule_fingerprint
            .as_deref()
            .is_some_and(|exp| exp != current_rule_fp)
        {
            return Err(IpcError {
                code: codes::STALE_PLAN.to_owned(),
                message: "周期支出规则已变更，请刷新后重新确认".to_owned(),
            });
        }
        // F03 Option A: Confirm pending occurrence using its frozen template snapshot.
        let snap = rule.template.resolve_occurrence_snapshot(occ.due_date);
        let timestamps = self.timestamps_for_date(occ.due_date)?;
        let tx_id = format!("tx-rec-{}-{}", rule.id, occ.occurrence_key);
        let op_id = format!("op-rec-{}-{}", rule.id, occ.occurrence_key);
        let budget_ids = req.budget_ids_override.unwrap_or(snap.budget_ids);
        let category_id = self.coordinator.with_store(|s| {
            let Some(cid) = snap.category_id.as_deref() else {
                return Ok(None);
            };
            let snap_ledger = s.load_snapshot()?;
            if snap_ledger
                .categories
                .iter()
                .any(|c| c.id == cid && c.deleted_at.is_none())
            {
                Ok(Some(cid.to_owned()))
            } else {
                Ok(None)
            }
        })?;
        let cmd = LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: op_id,
            transaction_id: tx_id.clone(),
            amount: Money::from_cents(snap.amount_cents),
            timestamps,
            category_id,
            budget_ids,
            note: snap.note,
        });
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?
            .with_recurring_occurrence_action(RecurringOccurrencePlanAction::ConfirmPending {
                occurrence_id: occ.id,
                transaction_id: tx_id,
                expected_rule_id: Some(rule.id),
                expected_rule_fingerprint: Some(current_rule_fp),
            });
        self.cache_prepared_plan(prepared)
    }

    pub fn skip_recurring_occurrence(&self, occurrence_id: &str) -> Result<(), IpcError> {
        self.coordinator
            .with_store(|s| s.skip_recurring_occurrence_if_pending(occurrence_id))
            .map_err(IpcError::from)
    }

    pub fn get_reminder_status(&self) -> Result<ReminderScheduleStatusDto, IpcError> {
        self.refresh_reminder_scheduler();
        Ok(self.reminder_scheduler.status())
    }

    pub fn send_test_reminder(&self) -> Result<(), IpcError> {
        self.reminder_scheduler
            .send_test_reminder()
            .map_err(|msg| IpcError {
                code: codes::STORAGE_ERROR.to_owned(),
                message: msg,
            })
    }

    #[allow(dead_code)]
    fn _unused_recurring_dto(_: &RecurringOccurrenceDto) {}

    // ---------- P6 Security, Backup, Restore & CSV Export ----------

    pub fn get_security_settings(&self) -> Result<SecuritySettingsView, IpcError> {
        let _ = self.maybe_run_due_backup();
        let mut settings = self.coordinator.with_store(|s| {
            SecuritySettingsStore::load(s).map_err(|e| CoreError::Storage(e.to_string()))
        })?;
        // N6: Ensure displayed startup-auth switch matches actual device auto-unlock state
        // (read-only check; never creates or modifies credentials).
        if !settings.require_authentication_at_launch {
            let auto_unlock_ready = self
                .gen_store
                .read_active_pointer()
                .ok()
                .and_then(|ptr| {
                    has_auto_unlock_dek(self.platform.as_ref(), &ptr.generation_id).ok()
                })
                .unwrap_or(false);
            if !auto_unlock_ready {
                settings.require_authentication_at_launch = true;
                if let Ok(mut g) = self.cached_settings.lock() {
                    g.require_authentication_at_launch = true;
                }
            }
        }
        let has_bpw = has_backup_password(self.platform.as_ref()).unwrap_or(false);
        let (auto_backup_last_error, auto_backup_pending_retry) = self
            .auto_backup_status
            .lock()
            .map(|g| (g.last_error.clone(), g.pending_retry))
            .unwrap_or((None, false));
        Ok(SecuritySettingsView {
            settings,
            has_backup_password: has_bpw,
            biometric_available: self.biometric_is_available(),
            auto_backup_last_error,
            auto_backup_pending_retry,
            desktop_hooks: self.desktop_hooks_status(),
        })
    }

    pub fn update_security_settings(
        &self,
        mut settings: SecuritySettings,
    ) -> Result<SecuritySettingsView, IpcError> {
        if !self.coordinator.is_unlocked()? {
            return Err(IpcError {
                code: codes::DATABASE_LOCKED.to_owned(),
                message: "账本已锁定，无法修改安全设置".to_owned(),
            });
        }
        settings.validate()?;
        let now = self.now();
        let (ptr, env) = self.gen_store.read_active_envelope()?;
        let mut next_env = env.clone();

        // Sync auto-unlock DPAPI blob with `require_authentication_at_launch`
        if settings.require_authentication_at_launch {
            clear_auto_unlock_dek(self.platform.as_ref(), &ptr.generation_id)?;
        } else if let Ok(guard) = self.active_dek.lock() {
            if let Some(ref dek) = *guard {
                store_auto_unlock_dek(self.platform.as_ref(), &ptr.generation_id, dek)?;
            }
        }

        // Sync Windows Hello DPAPI blob with `windows_hello_enabled`
        if settings.windows_hello_enabled {
            if !self.biometric_is_available() {
                return Err(IpcError {
                    code: codes::BIOMETRIC_UNAVAILABLE.to_owned(),
                    message: "当前设备不支持或未配置 Windows Hello".to_owned(),
                });
            }
            if next_env.windows_hello_credential_id.is_none() {
                let guard = self.active_dek.lock().map_err(|_| IpcError {
                    code: codes::STORAGE_ERROR.to_owned(),
                    message: "dek lock poisoned".to_owned(),
                })?;
                if let Some(ref dek) = *guard {
                    let cred_id =
                        store_windows_hello_dek(self.platform.as_ref(), &ptr.generation_id, dek)?;
                    next_env.windows_hello_credential_id = Some(cred_id);
                    if let Err(err) = self.gen_store.update_active_envelope(&next_env, now) {
                        let _ = clear_windows_hello_dek(self.platform.as_ref(), &ptr.generation_id);
                        return Err(IpcError::from(err));
                    }
                }
            }
        } else if next_env.windows_hello_credential_id.is_some() {
            // R02: Update the versioned envelope first so a failed write keeps Hello consistent.
            next_env.windows_hello_credential_id = None;
            self.gen_store.update_active_envelope(&next_env, now)?;
            let _ = clear_windows_hello_dek(self.platform.as_ref(), &ptr.generation_id);
        }

        // Track when automatic backup was enabled so due check does not fire prematurely.
        if settings.automatic_backup && settings.automatic_backup_enabled_at.is_none() {
            settings.automatic_backup_enabled_at = Some(now);
        } else if !settings.automatic_backup {
            settings.automatic_backup_enabled_at = None;
        }

        self.coordinator.with_store(|s| {
            SecuritySettingsStore::save(s, &settings, now)
                .map_err(|e| CoreError::Storage(e.to_string()))
        })?;
        if let Ok(mut g) = self.cached_settings.lock() {
            *g = settings.clone();
        }
        self.settings_synced.store(true, Ordering::Release);
        if let Ok(mut t) = self.cached_theme.lock() {
            *t = settings.appearance_theme;
        }
        self.get_security_settings()
    }

    pub fn change_master_password(
        &self,
        current_password: &str,
        new_password: &str,
    ) -> Result<(), IpcError> {
        if !self.coordinator.is_unlocked()? {
            return Err(IpcError {
                code: codes::DATABASE_LOCKED.to_owned(),
                message: "账本已锁定，无法修改主密码".to_owned(),
            });
        }
        let (_, env) = self.gen_store.read_active_envelope()?;
        let dek = env.unwrap_with_password(current_password)?;
        let next_env = env.rekey_password(
            &dek,
            new_password,
            self.resolve_kdf_iterations(),
            self.now(),
        )?;
        self.gen_store
            .update_active_envelope(&next_env, self.now())?;
        Ok(())
    }

    pub fn rotate_recovery_key(&self, current_password: &str) -> Result<String, IpcError> {
        if !self.coordinator.is_unlocked()? {
            return Err(IpcError {
                code: codes::DATABASE_LOCKED.to_owned(),
                message: "账本已锁定，无法刷新恢复密钥".to_owned(),
            });
        }
        let (_, env) = self.gen_store.read_active_envelope()?;
        let dek = env.unwrap_with_password(current_password)?;
        let fresh = RecoveryKey::generate();
        let next_env = env.rotate_recovery(&dek, &fresh)?;
        self.gen_store
            .update_active_envelope(&next_env, self.now())?;
        Ok(fresh.formatted())
    }

    pub fn configure_backup_password(&self, password: &str) -> Result<(), IpcError> {
        if !self.coordinator.is_unlocked()? {
            return Err(IpcError {
                code: codes::DATABASE_LOCKED.to_owned(),
                message: "账本已锁定，无法设置备份密码".to_owned(),
            });
        }
        if password.chars().count() < MINIMUM_PASSWORD_LENGTH {
            return Err(IpcError {
                code: codes::PASSWORD_TOO_SHORT.to_owned(),
                message: format!("备份密码长度至少需要 {MINIMUM_PASSWORD_LENGTH} 个字符"),
            });
        }
        store_backup_password(self.platform.as_ref(), password)?;
        Ok(())
    }

    pub fn create_manual_backup(
        &self,
        destination_path: &str,
        backup_password: Option<String>,
    ) -> Result<BackupSummary, IpcError> {
        if !self.coordinator.is_unlocked()? {
            return Err(IpcError {
                code: codes::DATABASE_LOCKED.to_owned(),
                message: "账本已锁定，无法创建备份".to_owned(),
            });
        }
        let pw = match backup_password.filter(|s| !s.is_empty()) {
            Some(p) => p,
            None => load_backup_password(self.platform.as_ref())?
                .ok_or_else(|| IpcError {
                    code: codes::INVALID_BACKUP.to_owned(),
                    message: "请先设置专用备份密码".to_owned(),
                })?
                .to_string(),
        };
        let now = self.now();
        let dest = PathBuf::from(destination_path);
        let temp_root = self.gen_store.temp_dir();
        let iters = self.resolve_kdf_iterations();
        let summary = self.coordinator.with_store(|s| {
            EncryptedBackupService::create(
                s.database(),
                pw.as_str(),
                &dest,
                &temp_root,
                now,
                iters,
                |_| Ok(()),
            )
            .map_err(|e| match e {
                abacus_data::DataError::Core(c) => c,
                other => CoreError::Storage(other.to_string()),
            })
        })?;
        self.record_last_backup_at(now)?;
        Ok(summary)
    }

    pub fn run_auto_backup_now(&self) -> Result<Option<BackupSummary>, IpcError> {
        if !self.coordinator.is_unlocked()? {
            return Ok(None);
        }
        let settings = self.coordinator.with_store(|s| {
            SecuritySettingsStore::load(s).map_err(|e| CoreError::Storage(e.to_string()))
        })?;
        let Some(ref dir_s) = settings.backup_directory else {
            return Ok(None);
        };
        let dir = Path::new(dir_s);
        if !dir.exists() {
            return Ok(None);
        }
        let Some(pw) = load_backup_password(self.platform.as_ref())? else {
            return Ok(None);
        };
        let now = self.now();
        let file_name = BackupRetention::auto_file_name(now, &generate_uuid_v4());
        let dest = dir.join(file_name);
        let temp_root = self.gen_store.temp_dir();
        let iters = self.resolve_kdf_iterations();
        let summary = self.coordinator.with_store(|s| {
            EncryptedBackupService::create(
                s.database(),
                pw.as_str(),
                &dest,
                &temp_root,
                now,
                iters,
                |_| Ok(()),
            )
            .map_err(|e| match e {
                abacus_data::DataError::Core(c) => c,
                other => CoreError::Storage(other.to_string()),
            })
        })?;
        BackupRetention::prune_auto_backups(dir);
        self.record_last_backup_at(now)?;
        if let Ok(mut g) = self.auto_backup_status.lock() {
            g.last_attempt_at = Some(now);
            g.last_success_at = Some(now);
            g.last_error = None;
            g.pending_retry = false;
        }
        Ok(Some(summary))
    }

    fn record_last_backup_at(&self, now: i64) -> Result<(), IpcError> {
        self.coordinator.with_store(|s| {
            let mut settings =
                SecuritySettingsStore::load(s).map_err(|e| CoreError::Storage(e.to_string()))?;
            settings.last_backup_at = Some(now);
            SecuritySettingsStore::save(s, &settings, now)
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            if let Ok(mut g) = self.cached_settings.lock() {
                *g = settings;
            }
            Ok(())
        })?;
        Ok(())
    }

    pub fn list_directory_backups(&self, dir_path: &str) -> Result<Vec<BackupFileEntry>, IpcError> {
        let dir = Path::new(dir_path);
        if !dir.is_dir() {
            return Err(IpcError {
                code: codes::BACKUP_DIRECTORY_UNAVAILABLE.to_owned(),
                message: "备份目录不存在或不可访问".to_owned(),
            });
        }
        Ok(BackupRetention::list_backups(dir))
    }

    pub fn preview_backup(
        &self,
        backup_path: &str,
        backup_password: &str,
    ) -> Result<BackupPreviewDto, IpcError> {
        let path = Path::new(backup_path);
        if !path.is_file() {
            return Err(IpcError {
                code: codes::INVALID_BACKUP.to_owned(),
                message: "备份文件不存在或不可访问".to_owned(),
            });
        }
        let canonical = std::fs::canonicalize(path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| backup_path.to_owned());
        let sha_before = abacus_data::file_sha256_hex(path)?;
        let prepared =
            EncryptedBackupService::prepare(path, backup_password, &self.gen_store.temp_dir())?;
        let sha_after = abacus_data::file_sha256_hex(path)?;
        if !sha_before.eq_ignore_ascii_case(&sha_after) {
            return Err(IpcError {
                code: codes::BACKUP_FILE_CHANGED.to_owned(),
                message: "预览期间备份文件发生变化，请重新验证并预览".to_owned(),
            });
        }
        Ok(BackupPreviewDto {
            summary: prepared.summary.clone(),
            canonical_path: canonical,
            file_sha256: sha_before,
            import_warnings: prepared.import_warnings.clone(),
        })
    }

    pub fn restore_from_backup(
        &self,
        backup_path: &str,
        backup_password: &str,
        new_application_password: &str,
        enable_windows_hello: bool,
    ) -> Result<RestoreResultDto, IpcError> {
        self.restore_from_backup_with_options(
            backup_path,
            backup_password,
            new_application_password,
            enable_windows_hello,
            None,
            false,
        )
    }

    pub fn restore_from_backup_with_options(
        &self,
        backup_path: &str,
        backup_password: &str,
        new_application_password: &str,
        enable_windows_hello: bool,
        expected_file_sha256: Option<&str>,
        replace_default_backup_password: bool,
    ) -> Result<RestoreResultDto, IpcError> {
        self.restore_from_backup_with_options_and_hook(
            backup_path,
            backup_password,
            new_application_password,
            enable_windows_hello,
            expected_file_sha256,
            replace_default_backup_password,
            |_| {},
        )
    }

    fn close_store_for_restore(&self) -> Result<Option<Dek>, IpcError> {
        let _session_guard = self.session_mu.lock().map_err(|_| IpcError {
            code: codes::STORAGE_ERROR.to_owned(),
            message: "session lock poisoned".to_owned(),
        })?;
        self.coordinator.lock()?;
        let old_dek = self.active_dek.lock().ok().and_then(|mut d| d.take());
        if let Ok(mut cache) = self.pending_plans.lock() {
            cache.clear();
        }
        if let Ok(mut day_guard) = self.last_maintenance_day.lock() {
            *day_guard = None;
        }
        if let Ok(mut backup_guard) = self.auto_backup_status.lock() {
            *backup_guard = AutoBackupRuntimeStatus::default();
        }
        Ok(old_dek)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn restore_from_backup_with_options_and_hook<F>(
        &self,
        backup_path: &str,
        backup_password: &str,
        new_application_password: &str,
        enable_windows_hello: bool,
        expected_file_sha256: Option<&str>,
        replace_default_backup_password: bool,
        mut on_stage: F,
    ) -> Result<RestoreResultDto, IpcError>
    where
        F: FnMut(RestoreStageHook),
    {
        // H4: Capture lock epoch at the VERY START of restore so any later external lock
        // arriving during prepare, safety backup, generation switch, or finalization is respected.
        let epoch_at_start = self.lock_epoch.load(Ordering::Acquire);

        let src_path = Path::new(backup_path);
        if !src_path.is_file() {
            return Err(IpcError {
                code: codes::INVALID_BACKUP.to_owned(),
                message: "备份文件不存在或不可访问".to_owned(),
            });
        }
        // R05: Verify backup file matches the previewed SHA-256 digest when provided.
        let sha_before = abacus_data::file_sha256_hex(src_path)?;
        if let Some(expected) = expected_file_sha256
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !sha_before.eq_ignore_ascii_case(expected) {
                return Err(IpcError {
                    code: codes::BACKUP_FILE_CHANGED.to_owned(),
                    message: "备份文件已变更，与已预览内容不一致，请重新验证并预览后再恢复"
                        .to_owned(),
                });
            }
        }

        let prepared =
            EncryptedBackupService::prepare(src_path, backup_password, &self.gen_store.temp_dir())?;
        let sha_after = abacus_data::file_sha256_hex(src_path)?;
        if !sha_before.eq_ignore_ascii_case(&sha_after) {
            return Err(IpcError {
                code: codes::BACKUP_FILE_CHANGED.to_owned(),
                message: "恢复校验期间备份文件发生变化，请重新验证并预览".to_owned(),
            });
        }
        on_stage(RestoreStageHook::AfterPrepare);

        let summary = prepared.summary.clone();
        let new_recovery = RecoveryKey::generate();
        let now = self.now();
        let iters = self.resolve_kdf_iterations();

        let old_gen_id = self
            .gen_store
            .read_active_pointer()
            .ok()
            .map(|p| p.generation_id);
        let mut candidate_safety: Option<(PathBuf, String, String, BackupSummary, String)> = None;
        let mut safety_backup_used_import_password = false;
        let mut old_dek: Option<Dek> = None;

        // R08: Prefer existing local default backup password for the safety backup; never overwrite it silently.
        let existing_local_bpw = load_backup_password(self.platform.as_ref())?;

        // 1. If currently unlocked, create a verified safety backup BEFORE releasing the old SQLCipher handle.
        if self.coordinator.is_unlocked()? {
            if let Some(ref backed_up_gen_id) = old_gen_id {
                let safety_pw = if let Some(ref local_pw) = existing_local_bpw {
                    local_pw.as_str()
                } else {
                    safety_backup_used_import_password = true;
                    backup_password
                };
                let safety_name = BackupRetention::safety_file_name(now, &generate_uuid_v4());
                let safety_dest = self.gen_store.safety_backups_dir().join(safety_name);
                let temp_root = self.gen_store.temp_dir();
                let live_summary = self.coordinator.with_store(|s| {
                    let live =
                        validate_windows_database(s.database(), now).map_err(|e| match e {
                            abacus_data::DataError::Core(c) => c,
                            other => CoreError::Storage(other.to_string()),
                        })?;
                    let created = EncryptedBackupService::create(
                        s.database(),
                        safety_pw,
                        &safety_dest,
                        &temp_root,
                        now,
                        iters,
                        |_| Ok(()),
                    )
                    .map_err(|e| match e {
                        abacus_data::DataError::Core(c) => c,
                        other => CoreError::Storage(other.to_string()),
                    })?;
                    if created.schema_version != live.schema_version
                        || created.transaction_count != live.transaction_count
                        || created.budget_count != live.budget_count
                        || created.category_count != live.category_count
                        || created.revision != live.revision
                    {
                        return Err(CoreError::validation(
                            codes::INVALID_BACKUP,
                            "恢复前安全副本摘要与当前账本不一致",
                        ));
                    }
                    Ok(live)
                })?;
                let safety_sha256 = abacus_data::file_sha256_hex(&safety_dest)?;
                candidate_safety = Some((
                    safety_dest,
                    safety_pw.to_owned(),
                    safety_sha256,
                    live_summary,
                    backed_up_gen_id.clone(),
                ));
                on_stage(RestoreStageHook::AfterSafetyBackup);

                // 2. Close the old SQLCipher connection without bumping lock_epoch (H4).
                old_dek = self.close_store_for_restore()?;
            }
        }

        // 3. Build, validate, prune (excluding this restore's safety backup), stage preservation,
        // and atomically switch to the new generation (N1 + H8).
        let ext_safety = candidate_safety
            .as_ref()
            .map(
                |(path, pw, sha, live_summary, gen_id)| ExternalSafetyBackup {
                    path: path.as_path(),
                    password: pw.as_str(),
                    expected_sha256: sha.as_str(),
                    expected_summary: live_summary,
                    backed_up_generation_id: gen_id.as_str(),
                },
            );
        let restored = match GenerationRestoreService::restore_with_external_safety(
            &prepared,
            None,
            &self.gen_store,
            None,
            new_application_password,
            &new_recovery,
            now,
            iters,
            ext_safety,
            |_| Ok(()),
        ) {
            Ok(r) => {
                // Drop and zeroize old DEK immediately once switch succeeded.
                drop(old_dek.take());
                r
            }
            Err(err) => {
                // H8: If restore rolled back and active pointer still references the old generation,
                // reopen the old store ONLY when no external lock request arrived meanwhile.
                if let (Some(dek), Some(ref old_id)) = (old_dek.take(), &old_gen_id) {
                    let still_old = self
                        .gen_store
                        .read_active_pointer()
                        .ok()
                        .is_some_and(|p| p.generation_id == *old_id);
                    if still_old && self.lock_epoch.load(Ordering::Acquire) == epoch_at_start {
                        if let Ok(opened_old) = SecureLedgerOpener::open_generation(
                            &self.gen_store,
                            &dek,
                            self.now(),
                            |_| Ok(()),
                        ) {
                            let _ = self.install_unlocked_store(
                                epoch_at_start,
                                opened_old.store,
                                dek,
                                &opened_old.envelope,
                            );
                        }
                    }
                }
                return Err(IpcError::from(err));
            }
        };
        let verified_safety_backup_path = restored.safety_backup_path.clone();
        let preserved_generation_path = restored.preserved_generation_path.clone();
        let import_warnings = restored.import_warnings;
        drop(prepared);

        // 4. R01/N1: Only remove old generation DPAPI credentials when a verified safety backup
        // survived pruning AND the old generation was NOT preserved.
        if verified_safety_backup_path.is_some() && preserved_generation_path.is_none() {
            if let Some(old_id) = old_gen_id {
                if old_id != restored.pointer.generation_id {
                    let _ = clear_windows_hello_dek(self.platform.as_ref(), &old_id);
                    let _ = clear_auto_unlock_dek(self.platform.as_ref(), &old_id);
                }
            }
        }

        let mut env = restored.envelope;
        if enable_windows_hello && self.biometric_is_available() {
            let cred_id = store_windows_hello_dek(
                self.platform.as_ref(),
                &restored.pointer.generation_id,
                &restored.dek,
            )?;
            env.windows_hello_credential_id = Some(cred_id);
            self.gen_store.update_active_envelope(&env, now)?;
        }

        let opened =
            SecureLedgerOpener::open_generation(&self.gen_store, &restored.dek, now, |_| Ok(()))?;
        // R25: Align imported `windows_hello_enabled` strictly with local device capability
        // and the envelope credential created during this restore.
        let effective_hello_enabled = env.windows_hello_credential_id.is_some();
        let mut restored_settings = SecuritySettingsStore::load(&opened.store).unwrap_or_default();
        let mut settings_changed = false;
        if restored_settings.windows_hello_enabled != effective_hello_enabled {
            restored_settings.windows_hello_enabled = effective_hello_enabled;
            settings_changed = true;
        }
        // N6: Align `require_authentication_at_launch` with the new generation's actual local
        // device state (no auto-unlock credential exists after restore). Never mint an
        // auto-unlock credential automatically during restore.
        let launch_auth_reset_to_required = !restored_settings.require_authentication_at_launch;
        if launch_auth_reset_to_required {
            restored_settings.require_authentication_at_launch = true;
            settings_changed = true;
        }
        if settings_changed {
            SecuritySettingsStore::save(&opened.store, &restored_settings, now)?;
        }
        // R08: Preserve existing local default backup password unless user explicitly opts to replace it.
        if replace_default_backup_password {
            store_backup_password(self.platform.as_ref(), backup_password)?;
        }

        on_stage(RestoreStageHook::BeforeInstallSession);

        // H4: Decouple data switch completion from session activation.
        // If a later external lock arrived during restore, keep the session locked while still
        // returning the new recovery key and backup/preservation paths.
        match self.install_unlocked_store(
            epoch_at_start,
            opened.store,
            restored.dek,
            &opened.envelope,
        ) {
            Ok(()) => {}
            Err(err) if err.code == codes::DATABASE_LOCKED => {
                self.cold_start_auto_unlock_consumed
                    .store(true, Ordering::Release);
                let bio_avail = self.biometric_is_available();
                if let Ok(mut f) = self.unlock_flow.lock() {
                    f.reset_for_relock(effective_hello_enabled, bio_avail);
                }
            }
            Err(err) => return Err(err),
        }

        let bootstrap = self.bootstrap()?;
        Ok(RestoreResultDto {
            bootstrap,
            summary,
            new_recovery_key: new_recovery.formatted(),
            safety_backup_path: verified_safety_backup_path,
            preserved_generation_path,
            safety_backup_used_import_password,
            import_warnings,
            launch_auth_reset_to_required,
        })
    }

    pub fn export_csv(&self, destination_path: &str) -> Result<u64, IpcError> {
        self.ensure_daily_maintenance()?;
        let dest = PathBuf::from(destination_path);
        let count = self.coordinator.with_store(|s| {
            CsvExportService::export_to_file(s, &dest).map_err(|e| match e {
                abacus_data::DataError::Core(c) => c,
                other => CoreError::Storage(other.to_string()),
            })
        })?;
        Ok(count)
    }

    pub fn maybe_run_due_backup(&self) -> Result<(), IpcError> {
        if !self.coordinator.is_unlocked().unwrap_or(false) {
            return Ok(());
        }
        let now = self.now();
        // Fast in-memory check avoids unnecessary DB reads on every view load.
        let cached_due = self.cached_settings().backup_is_due(now).unwrap_or(false);
        if !cached_due {
            if let Ok(mut g) = self.auto_backup_status.lock() {
                if g.pending_retry {
                    g.pending_retry = false;
                    g.last_error = None;
                }
            }
            return Ok(());
        }

        let settings = self.coordinator.with_store(|s| {
            SecuritySettingsStore::load(s).map_err(|e| CoreError::Storage(e.to_string()))
        })?;
        if !settings.backup_is_due(now)? {
            if let Ok(mut g) = self.auto_backup_status.lock() {
                g.pending_retry = false;
                g.last_error = None;
            }
            return Ok(());
        }

        let Some(ref dir_s) = settings.backup_directory else {
            return Ok(());
        };
        if !Path::new(dir_s).is_dir() {
            if let Ok(mut g) = self.auto_backup_status.lock() {
                g.last_attempt_at = Some(now);
                g.pending_retry = true;
                g.last_error = Some("自动备份目录不可用，目录恢复后将自动补做备份".to_owned());
            }
            return Ok(());
        }
        if load_backup_password(self.platform.as_ref())?.is_none() {
            if let Ok(mut g) = self.auto_backup_status.lock() {
                g.last_attempt_at = Some(now);
                g.pending_retry = true;
                g.last_error = Some("未设置专用备份密码，无法执行自动备份".to_owned());
            }
            return Ok(());
        }

        match self.run_auto_backup_now() {
            Ok(Some(_)) => {}
            Ok(None) => {
                if let Ok(mut g) = self.auto_backup_status.lock() {
                    g.last_attempt_at = Some(now);
                    g.pending_retry = true;
                    g.last_error = Some("自动备份未能执行，请检查备份目录与密码".to_owned());
                }
            }
            Err(err) => {
                if let Ok(mut g) = self.auto_backup_status.lock() {
                    g.last_attempt_at = Some(now);
                    g.pending_retry = true;
                    g.last_error = Some(format!("自动备份失败：{}", err.message));
                }
            }
        }
        Ok(())
    }

    #[allow(dead_code)]
    fn _unused_fault_point(_: GenerationFaultPoint) {}
}

fn parse_optional_tx_kind(raw: Option<&str>) -> Result<Option<TransactionKind>, IpcError> {
    match raw.map(str::trim) {
        None | Some("") | Some("all") => Ok(None),
        Some(other) => TransactionKind::parse(other)
            .map(Some)
            .map_err(IpcError::from),
    }
}

fn parse_optional_date(raw: Option<&str>) -> Result<Option<LedgerDate>, IpcError> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(s) => LedgerDate::parse(s).map(Some).map_err(IpcError::from),
    }
}

fn parse_ledger_filter_request(req: LedgerFilterRequest) -> Result<LedgerFilter, IpcError> {
    Ok(LedgerFilter {
        kind: parse_optional_tx_kind(req.kind.as_deref())?,
        start_date: parse_optional_date(req.start_date.as_deref())?,
        end_date: parse_optional_date(req.end_date.as_deref())?,
        category_id: normalize_opt_id(req.category_id),
        budget_id: normalize_opt_id(req.budget_id),
        keyword: normalize_opt_id(req.keyword),
    })
}

fn parse_replacements_list(
    raw: Vec<ReplacementSelectionRequest>,
) -> Result<Vec<ReplacementSelection>, IpcError> {
    let mut out = Vec::with_capacity(raw.len());
    for sel in raw {
        out.push(ReplacementSelection {
            lot_id: sel.lot_id,
            amount: Money::from_yuan_str(&sel.amount_yuan)?,
        });
    }
    Ok(out)
}

fn parse_replacements_map(
    raw: Vec<PoolReplacementsRequest>,
) -> Result<BTreeMap<String, Vec<ReplacementSelection>>, IpcError> {
    let mut map = BTreeMap::new();
    for entry in raw {
        if !entry.selections.is_empty() {
            map.insert(entry.pool_id, parse_replacements_list(entry.selections)?);
        }
    }
    Ok(map)
}

fn parse_optional_positive_yuan(raw: Option<String>) -> Result<Option<Money>, IpcError> {
    match raw {
        None => Ok(None),
        Some(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(Money::from_yuan_str(trimmed)?))
            }
        }
    }
}

fn normalize_opt_id(raw: Option<String>) -> Option<String> {
    raw.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    })
}
