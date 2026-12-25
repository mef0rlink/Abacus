use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::view_state::{
    BudgetChangesPageView, BudgetsView, CategoriesView, FundsView, LedgerFilter, LedgerListView,
    MaintenanceReportDto, MissedExpensesView, MutationImpactPreviewDto, OverdraftWarningDto,
    OverviewView, PreparedMutationDto, QuickEntryMetaView, RecoveryPreviewDto,
    RecurringOccurrenceDto, RecurringRuleDto, RecurringView, ReminderScheduleStatusDto,
    StatisticsGranularity, StatisticsView, ThemeMode, TrashView,
};
use abacus_core::application::{
    BackupSummary, BiometricAvailability, BiometricOutcome, CommitResult, LedgerCommand,
    LedgerCoordinator, LedgerStore, PreparedPlan, SecuritySettings, UnlockFlowState, UnlockMethod,
};
use abacus_core::domain::{
    due_dates_in_range, validate_recurring_rule, ArchiveBudgetInput, AttachExpensesToBudgetInput,
    CreateBudgetInput, CreateCategoryInput, DateRange, DeleteCategoryInput, ExtendBudgetInput,
    IncomeAllocationInput, LedgerDate, Money, PlanWarning, PurgeTrashGroupInput,
    RecordExpenseInput, RecordIncomeInput, RecordRefundInput, RecoverFundsInput, RecoveryRequest,
    RecoveryScope, RecurringCadence, RecurringExecutionMode, RecurringOccurrence,
    RecurringOccurrenceStatus, RecurringRule, RecurringRuleTemplate, RenameCategoryInput,
    ReplacementSelection, RestoreTrashGroupInput, RetroactiveExpenseInput, SoftDeleteBudgetInput,
    SoftDeleteTransactionInput, TransactionKind, TransactionTimestamps, TransferFundsInput,
    UpdateBudgetInput, UpdateTransactionInput, UpdateTransactionPayload,
};
use abacus_core::{codes, CoreError};
use abacus_data::{
    calibrate_pbkdf2_iterations, clear_auto_unlock_dek, clear_windows_hello_dek,
    create_default_platform, generate_id, generate_uuid_v4, has_backup_password,
    load_auto_unlock_dek, load_backup_password, store_auto_unlock_dek, store_backup_password,
    store_windows_hello_dek, unlock_windows_hello_dek, BackupFileEntry, BackupRetention,
    CsvExportService, Dek, EncryptedBackupService, GenerationFaultPoint, GenerationRestoreService,
    GenerationStatus, GenerationStore, RecoveryKey, SecureLedgerOpener, SecurityEnvelope,
    SecurityPlatformPort, SecuritySettingsStore, SqlCipherLedgerStore, DEFAULT_SAFETY_BACKUP_KEEP,
    MINIMUM_PASSWORD_LENGTH, PBKDF2_MIN_ITERATIONS,
};
use serde::{Deserialize, Serialize};

use crate::reminder_scheduler::{DefaultToastNotifier, ReminderScheduler, ToastNotifier};
use crate::windows_hooks::DesktopHooksHandle;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SecuritySettingsView {
    pub settings: SecuritySettings,
    pub has_backup_password: bool,
    pub biometric_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnlockAttemptResult {
    pub bootstrap: BootstrapState,
    pub unlocked: bool,
    pub error: Option<IpcError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestoreResultDto {
    pub bootstrap: BootstrapState,
    pub summary: BackupSummary,
    pub new_recovery_key: String,
    pub safety_backup_path: Option<String>,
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
pub struct UpdateBudgetRequest {
    pub budget_id: String,
    pub name: String,
    pub amount_yuan: String,
    pub start_date: String,
    pub end_date: String,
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
}

fn default_true_flag() -> bool {
    true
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
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ConfirmRecurringOccurrenceRequest {
    pub occurrence_id: String,
    pub budget_ids_override: Option<Vec<String>>,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RestoreTrashGroupRequest {
    pub group_id: String,
    pub replacement_selections: Vec<PoolReplacementsRequest>,
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PurgeTrashGroupRequest {
    pub group_id: String,
}

#[derive(Clone)]
struct PendingPlanEntry {
    prepared: PreparedPlan,
    recurring_occurrence_id: Option<String>,
    recurring_tx_id: Option<String>,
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
}

pub struct AppComposition {
    gen_store: GenerationStore,
    platform: Box<dyn SecurityPlatformPort>,
    coordinator: LedgerCoordinator<SqlCipherLedgerStore>,
    pending_plans: Mutex<PendingPlanCache>,
    cached_theme: Mutex<ThemeMode>,
    cached_settings: Mutex<SecuritySettings>,
    unlock_flow: Mutex<UnlockFlowState>,
    last_maintenance_day: Mutex<Option<LedgerDate>>,
    active_dek: Mutex<Option<Dek>>,
    /// W25: Monotonic epoch bumped on every lock so late async unlocks cannot overwrite a lock.
    lock_epoch: AtomicU64,
    session_mu: Mutex<()>,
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
            unlock_flow: Mutex::new(UnlockFlowState::new(false, bio_avail)),
            last_maintenance_day: Mutex::new(None),
            active_dek: Mutex::new(None),
            lock_epoch: AtomicU64::new(0),
            session_mu: Mutex::new(()),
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
        if let Ok(mut d) = self.active_dek.lock() {
            *d = Some(dek);
        }
        if let Ok(mut t) = self.cached_theme.lock() {
            *t = settings.appearance_theme;
        }
        if let Ok(mut s) = self.cached_settings.lock() {
            *s = settings;
        }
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
                    // Auto-unlock only when user explicitly disabled launch authentication.
                    let epoch = self.lock_epoch.load(Ordering::Acquire);
                    if let Ok(Some(dek)) =
                        load_auto_unlock_dek(self.platform.as_ref(), &ptr.generation_id)
                    {
                        if let Ok(opened) = SecureLedgerOpener::open_generation(
                            &self.gen_store,
                            &dek,
                            self.now(),
                            |_| Ok(()),
                        ) {
                            let settings =
                                SecuritySettingsStore::load(&opened.store).unwrap_or_default();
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

        let settings = SecuritySettings {
            require_authentication_at_launch: true,
            windows_hello_enabled: hello_cred_id.is_some(),
            appearance_theme: req.theme,
            daily_reminder_enabled: req.daily_reminder_enabled,
            empty_day_reminder_enabled: req.empty_day_reminder_enabled,
            reminder_hour: req.reminder_hour,
            reminder_minute: req.reminder_minute,
            ..SecuritySettings::default()
        };
        let _ = SecuritySettingsStore::save(&opened.store, &settings, now);
        self.install_unlocked_store(epoch, opened.store, dek, &opened.envelope)?;

        if let Some(first_budget) = req.first_budget {
            let prepared = self.prepare_create_budget(first_budget)?;
            let _ = self.commit_plan(&prepared.plan_token, "onboarding-first-budget", false)?;
        }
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
            let _ = self.run_maintenance()?;
        }
        Ok(())
    }

    /// Idempotent foreground maintenance: archives expired unsettled budgets and purges
    /// trash groups past their 30-day retention window.
    pub fn run_maintenance(&self) -> Result<MaintenanceReportDto, IpcError> {
        let today = self.today()?;
        let now = self.now();
        let (expired_budgets, expired_trash) = self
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

        let mut purged_trash_group_ids = Vec::new();
        for group_id in expired_trash {
            let cmd = LedgerCommand::PurgeTrashGroup(PurgeTrashGroupInput {
                operation_id: format!("op-auto-purge-{group_id}"),
                group_id: group_id.clone(),
                purged_at: now,
            });
            let key = format!("auto-purge:{group_id}");
            match self.coordinator.execute(&cmd, &key, false) {
                Ok(res) => {
                    if !res.idempotent_replay {
                        purged_trash_group_ids.push(group_id);
                    }
                }
                Err(err) if err.code() == codes::TRASH_GROUP_NOT_FOUND => {}
                Err(err) => return Err(IpcError::from(err)),
            }
        }

        let (recurring_recorded_count, recurring_pending_count) =
            self.run_recurring_catchup(today, now)?;

        if let Ok(mut day_guard) = self.last_maintenance_day.lock() {
            *day_guard = Some(today);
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

    /// Idempotent catch-up for enabled recurring rules (`IMP-001`).
    /// All automatic postings go strictly through `LedgerCoordinator` (`prepare -> commit`).
    fn run_recurring_catchup(&self, today: LedgerDate, now: i64) -> Result<(u32, u32), IpcError> {
        let rules = self.coordinator.with_store(|s| s.list_recurring_rules())?;
        let mut recorded_count: u32 = 0;
        let mut pending_count: u32 = 0;

        for rule in rules {
            if !rule.is_enabled {
                continue;
            }
            let due_dates = due_dates_in_range(&rule.template, rule.template.start_date, today)?;
            if due_dates.is_empty() {
                continue;
            }
            let existing_keys = self
                .coordinator
                .with_store(|s| s.list_occurrence_keys_for_rule(&rule.id))?;
            for due_date in due_dates {
                let occ_key = due_date.to_iso_string();
                if existing_keys.contains(&occ_key) {
                    continue;
                }
                let occ_id = generate_id("rocc");
                if rule.template.execution_mode == RecurringExecutionMode::Confirmation {
                    let occ = RecurringOccurrence {
                        id: occ_id,
                        rule_id: rule.id.clone(),
                        occurrence_key: occ_key,
                        due_date,
                        status: RecurringOccurrenceStatus::Pending,
                        transaction_id: None,
                        created_at: now,
                    };
                    let inserted = self
                        .coordinator
                        .with_store(|s| s.insert_recurring_occurrence_if_absent(&occ))?;
                    if inserted {
                        pending_count = pending_count.saturating_add(1);
                    }
                    continue;
                }

                // Automatic mode: strictly route through LedgerCoordinator.
                let timestamps = self.timestamps_for_date(due_date)?;
                let tx_id = format!("tx-rec-{}-{}", rule.id, occ_key);
                let op_id = format!("op-rec-{}-{}", rule.id, occ_key);
                let idemp_key = format!("recurring:{}:{occ_key}", rule.id);
                let cmd = LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: op_id,
                    transaction_id: tx_id.clone(),
                    amount: Money::from_cents(rule.template.amount_cents),
                    timestamps,
                    category_id: rule.template.category_id.clone(),
                    budget_ids: rule.template.budget_ids.clone(),
                    note: rule.template.note.clone(),
                });

                match self.coordinator.prepare(&cmd) {
                    Ok(prepared) if !prepared.requires_confirmation() => {
                        match self.coordinator.commit(&prepared, &idemp_key, false) {
                            Ok(_commit_res) => {
                                let occ = RecurringOccurrence {
                                    id: occ_id,
                                    rule_id: rule.id.clone(),
                                    occurrence_key: occ_key.clone(),
                                    due_date,
                                    status: RecurringOccurrenceStatus::Recorded,
                                    transaction_id: Some(tx_id.clone()),
                                    created_at: now,
                                };
                                let inserted = self.coordinator.with_store(|s| {
                                    s.insert_recurring_occurrence_if_absent(&occ)
                                })?;
                                if inserted {
                                    recorded_count = recorded_count.saturating_add(1);
                                }
                            }
                            Err(_) => {
                                let occ = RecurringOccurrence {
                                    id: occ_id,
                                    rule_id: rule.id.clone(),
                                    occurrence_key: occ_key,
                                    due_date,
                                    status: RecurringOccurrenceStatus::Pending,
                                    transaction_id: None,
                                    created_at: now,
                                };
                                let inserted = self.coordinator.with_store(|s| {
                                    s.insert_recurring_occurrence_if_absent(&occ)
                                })?;
                                if inserted {
                                    pending_count = pending_count.saturating_add(1);
                                }
                            }
                        }
                    }
                    Ok(_) | Err(_) => {
                        // Overdraft or invalid/archived budget/deleted category -> surface as pending.
                        let occ = RecurringOccurrence {
                            id: occ_id,
                            rule_id: rule.id.clone(),
                            occurrence_key: occ_key,
                            due_date,
                            status: RecurringOccurrenceStatus::Pending,
                            transaction_id: None,
                            created_at: now,
                        };
                        let inserted = self
                            .coordinator
                            .with_store(|s| s.insert_recurring_occurrence_if_absent(&occ))?;
                        if inserted {
                            pending_count = pending_count.saturating_add(1);
                        }
                    }
                }
            }
        }
        Ok((recorded_count, pending_count))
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
        self.ensure_daily_maintenance()?;
        let today = self.today()?;
        self.coordinator
            .with_store(|s| s.query_budgets_view(today))
            .map_err(IpcError::from)
    }

    pub fn get_budget_changes(
        &self,
        budget_id: String,
        limit: u32,
        offset: u32,
    ) -> Result<BudgetChangesPageView, IpcError> {
        self.coordinator
            .with_store(|s| s.query_budget_changes(&budget_id, limit, offset))
            .map_err(IpcError::from)
    }

    pub fn get_statistics_view(&self, req: StatisticsRequest) -> Result<StatisticsView, IpcError> {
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
    ) -> Result<MissedExpensesView, IpcError> {
        let ws = parse_optional_date(window_start.as_deref())?;
        let we = parse_optional_date(window_end.as_deref())?;
        self.coordinator
            .with_store(|s| s.query_missed_expenses_for_budget(&budget_id, ws, we))
            .map_err(IpcError::from)
    }

    pub fn get_trash_view(&self) -> Result<TrashView, IpcError> {
        self.ensure_daily_maintenance()?;
        let now = self.now();
        self.coordinator
            .with_store(|s| s.query_trash_view(now))
            .map_err(IpcError::from)
    }

    pub fn get_categories_view(&self) -> Result<CategoriesView, IpcError> {
        self.coordinator
            .with_store(|s| s.query_categories_view())
            .map_err(IpcError::from)
    }

    pub fn get_quick_entry_meta(
        &self,
        selected_expense_id: Option<String>,
    ) -> Result<QuickEntryMetaView, IpcError> {
        let today = self.today()?;
        self.coordinator
            .with_store(|s| s.query_quick_entry_meta(today, selected_expense_id.as_deref()))
            .map_err(IpcError::from)
    }

    pub fn get_funds_view(&self) -> Result<FundsView, IpcError> {
        let today = self.today()?;
        self.coordinator
            .with_store(|s| s.query_funds_view(today))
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

    fn cache_prepared_plan_with_recurring(
        &self,
        prepared: PreparedPlan,
        recurring_occurrence_id: Option<String>,
        recurring_tx_id: Option<String>,
    ) -> Result<PreparedMutationDto, IpcError> {
        let token = generate_id("plan");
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
        cache.insert(
            token,
            PendingPlanEntry {
                prepared,
                recurring_occurrence_id,
                recurring_tx_id,
            },
        );
        Ok(dto)
    }

    fn cache_prepared_plan(&self, prepared: PreparedPlan) -> Result<PreparedMutationDto, IpcError> {
        self.cache_prepared_plan_with_recurring(prepared, None, None)
    }

    fn prepare_and_cache(&self, cmd: &LedgerCommand) -> Result<PreparedMutationDto, IpcError> {
        let prepared = self.coordinator.prepare(cmd)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn prepare_expense(&self, req: ExpenseRequest) -> Result<PreparedMutationDto, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let date = LedgerDate::parse(&req.accounting_date)?;
        let timestamps = self.timestamps_for_date(date)?;
        let cmd = LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: generate_id("op"),
            transaction_id: generate_id("tx"),
            amount,
            timestamps,
            category_id: normalize_opt_id(req.category_id),
            budget_ids: req.budget_ids,
            note: req.note.trim().to_owned(),
        });
        self.prepare_and_cache(&cmd)
    }

    pub fn prepare_income(&self, req: IncomeRequest) -> Result<PreparedMutationDto, IpcError> {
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
        let cmd = LedgerCommand::RecordIncome(RecordIncomeInput {
            operation_id: generate_id("op"),
            transaction_id: generate_id("tx"),
            amount,
            timestamps,
            category_id: normalize_opt_id(req.category_id),
            allocations,
            note: req.note.trim().to_owned(),
        });
        self.prepare_and_cache(&cmd)
    }

    pub fn prepare_refund(&self, req: RefundRequest) -> Result<PreparedMutationDto, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let date = LedgerDate::parse(&req.accounting_date)?;
        let timestamps = self.timestamps_for_date(date)?;
        let cmd = LedgerCommand::RecordRefund(RecordRefundInput {
            operation_id: generate_id("op"),
            transaction_id: generate_id("tx"),
            original_expense_id: req.original_expense_id,
            amount,
            timestamps,
            note: req.note.trim().to_owned(),
        });
        self.prepare_and_cache(&cmd)
    }

    pub fn prepare_create_budget(
        &self,
        req: CreateBudgetRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let start = LedgerDate::parse(&req.start_date)?;
        let end = LedgerDate::parse(&req.end_date)?;
        let range = DateRange::new(start, end)?;
        let today = self.today()?;
        let cmd = LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: generate_id("op"),
                budget_id: generate_id("bdg"),
                pool_id: generate_id("pool"),
                name: req.name,
                amount,
                range,
                recorded_at: self.now(),
            },
            today,
        };
        self.prepare_and_cache(&cmd)
    }

    pub fn prepare_update_budget(
        &self,
        req: UpdateBudgetRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let start = LedgerDate::parse(&req.start_date)?;
        let end = LedgerDate::parse(&req.end_date)?;
        let range = DateRange::new(start, end)?;
        let today = self.today()?;
        let cmd = LedgerCommand::UpdateBudget {
            input: UpdateBudgetInput {
                operation_id: generate_id("op"),
                budget_id: req.budget_id,
                name: req.name,
                amount,
                range,
                recorded_at: self.now(),
            },
            today,
        };
        // W04: Enforce optimistic revision check so stale editors cannot overwrite concurrent edits.
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?;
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

    pub fn prepare_soft_delete_budget(
        &self,
        req: SoftDeleteBudgetRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let cmd = LedgerCommand::SoftDeleteBudget(SoftDeleteBudgetInput {
            operation_id: generate_id("op"),
            group_id: generate_id("tgrp"),
            budget_id: req.budget_id,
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
            recorded_at: self.now(),
        });
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?;
        self.cache_prepared_plan(prepared)
    }

    pub fn prepare_purge_trash_group(
        &self,
        req: PurgeTrashGroupRequest,
    ) -> Result<PreparedMutationDto, IpcError> {
        let cmd = LedgerCommand::PurgeTrashGroup(PurgeTrashGroupInput {
            operation_id: generate_id("op"),
            group_id: req.group_id,
            purged_at: self.now(),
        });
        self.prepare_and_cache(&cmd)
    }

    fn build_expense_input(&self, req: ExpenseRequest) -> Result<RecordExpenseInput, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let date = LedgerDate::parse(&req.accounting_date)?;
        let timestamps = self.timestamps_for_date(date)?;
        Ok(RecordExpenseInput {
            operation_id: generate_id("op"),
            transaction_id: generate_id("tx"),
            amount,
            timestamps,
            category_id: normalize_opt_id(req.category_id),
            budget_ids: req.budget_ids,
            note: req.note.trim().to_owned(),
        })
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
        let entry = {
            let cache = self.pending_plans.lock().map_err(|_| IpcError {
                code: codes::STORAGE_ERROR.to_owned(),
                message: "pending plan cache lock poisoned".to_owned(),
            })?;
            cache.get(plan_token).ok_or_else(|| IpcError {
                code: codes::STALE_PLAN.to_owned(),
                message: "prepared plan expired or not found".to_owned(),
            })?
        };
        let result = self
            .coordinator
            .commit(&entry.prepared, idempotency_key, confirmed)
            .map_err(IpcError::from)?;
        if let Some(occ_id) = entry.recurring_occurrence_id {
            let tx_id = entry.recurring_tx_id;
            let _ = self.coordinator.with_store(|s| {
                s.update_recurring_occurrence_status(
                    &occ_id,
                    RecurringOccurrenceStatus::Recorded,
                    tx_id.as_deref(),
                )
            });
        }
        self.refresh_reminder_scheduler();
        Ok(result)
    }

    // ---------- P7 Recurring Expenses & Reminders ----------

    pub fn get_recurring_view(&self) -> Result<RecurringView, IpcError> {
        self.ensure_daily_maintenance()?;
        let today = self.today()?;
        self.coordinator
            .with_store(|s| s.query_recurring_view(today))
            .map_err(IpcError::from)
    }

    pub fn create_recurring_rule(
        &self,
        req: RecurringRuleRequest,
    ) -> Result<RecurringRuleDto, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let start_date = LedgerDate::parse(&req.start_date)?;
        let template = RecurringRuleTemplate {
            amount_cents: amount.cents(),
            cadence: req.cadence,
            execution_mode: req.execution_mode,
            start_date,
            category_id: normalize_opt_id(req.category_id),
            budget_ids: req.budget_ids,
            note: req.note.trim().to_owned(),
        };
        validate_recurring_rule(&req.name, &template)?;
        let now = self.now();
        let rule = RecurringRule {
            id: generate_id("rec"),
            name: req.name.trim().to_owned(),
            template,
            is_enabled: req.is_enabled,
            created_at: now,
            updated_at: now,
        };
        self.coordinator
            .with_store(|s| s.create_recurring_rule(&rule))?;
        let today = self.today()?;
        let _ = self.run_recurring_catchup(today, now)?;
        self.refresh_reminder_scheduler();
        let view = self
            .coordinator
            .with_store(|s| s.query_recurring_view(today))?;
        view.rules
            .into_iter()
            .find(|r| r.id == rule.id)
            .ok_or_else(|| IpcError {
                code: codes::RECURRING_RULE_NOT_FOUND.to_owned(),
                message: "created recurring rule not found".to_owned(),
            })
    }

    pub fn update_recurring_rule(
        &self,
        req: UpdateRecurringRuleRequest,
    ) -> Result<RecurringRuleDto, IpcError> {
        let amount = Money::from_yuan_str(&req.amount_yuan)?;
        let start_date = LedgerDate::parse(&req.start_date)?;
        let existing = self
            .coordinator
            .with_store(|s| s.find_recurring_rule(&req.rule_id))?;
        let template = RecurringRuleTemplate {
            amount_cents: amount.cents(),
            cadence: req.cadence,
            execution_mode: req.execution_mode,
            start_date,
            category_id: normalize_opt_id(req.category_id),
            budget_ids: req.budget_ids,
            note: req.note.trim().to_owned(),
        };
        validate_recurring_rule(&req.name, &template)?;
        let now = self.now();
        let updated = RecurringRule {
            id: existing.id,
            name: req.name.trim().to_owned(),
            template,
            is_enabled: req.is_enabled,
            created_at: existing.created_at,
            updated_at: now,
        };
        self.coordinator
            .with_store(|s| s.update_recurring_rule(&updated))?;
        let today = self.today()?;
        let view = self
            .coordinator
            .with_store(|s| s.query_recurring_view(today))?;
        view.rules
            .into_iter()
            .find(|r| r.id == updated.id)
            .ok_or_else(|| IpcError {
                code: codes::RECURRING_RULE_NOT_FOUND.to_owned(),
                message: "updated recurring rule not found".to_owned(),
            })
    }

    pub fn toggle_recurring_rule(
        &self,
        rule_id: &str,
        is_enabled: bool,
    ) -> Result<RecurringRuleDto, IpcError> {
        let now = self.now();
        self.coordinator
            .with_store(|s| s.set_recurring_rule_enabled(rule_id, is_enabled, now))?;
        let today = self.today()?;
        if is_enabled {
            let _ = self.run_recurring_catchup(today, now)?;
        }
        let view = self
            .coordinator
            .with_store(|s| s.query_recurring_view(today))?;
        view.rules
            .into_iter()
            .find(|r| r.id == rule_id)
            .ok_or_else(|| IpcError {
                code: codes::RECURRING_RULE_NOT_FOUND.to_owned(),
                message: "recurring rule not found".to_owned(),
            })
    }

    pub fn delete_recurring_rule(&self, rule_id: &str) -> Result<(), IpcError> {
        self.coordinator
            .with_store(|s| s.delete_recurring_rule(rule_id))
            .map_err(IpcError::from)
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
        let timestamps = self.timestamps_for_date(occ.due_date)?;
        let tx_id = format!("tx-rec-{}-{}", rule.id, occ.occurrence_key);
        let op_id = format!("op-rec-{}-{}", rule.id, occ.occurrence_key);
        let budget_ids = req
            .budget_ids_override
            .unwrap_or_else(|| rule.template.budget_ids.clone());
        let category_id = self.coordinator.with_store(|s| {
            let Some(cid) = rule.template.category_id.as_deref() else {
                return Ok(None);
            };
            let snap = s.load_snapshot()?;
            if snap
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
            amount: Money::from_cents(rule.template.amount_cents),
            timestamps,
            category_id,
            budget_ids,
            note: rule.template.note.clone(),
        });
        let prepared = self
            .coordinator
            .prepare_at_revision(&cmd, req.expected_revision)?;
        self.cache_prepared_plan_with_recurring(prepared, Some(occ.id), Some(tx_id))
    }

    pub fn skip_recurring_occurrence(&self, occurrence_id: &str) -> Result<(), IpcError> {
        let occ = self
            .coordinator
            .with_store(|s| s.find_recurring_occurrence(occurrence_id))?;
        if occ.status != RecurringOccurrenceStatus::Pending {
            return Err(IpcError {
                code: codes::RECURRING_OCCURRENCE_ALREADY_PROCESSED.to_owned(),
                message: "该周期支出实例已处理".to_owned(),
            });
        }
        self.coordinator.with_store(|s| {
            s.update_recurring_occurrence_status(
                occurrence_id,
                RecurringOccurrenceStatus::Skipped,
                None,
            )
        })?;
        Ok(())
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
        let settings = self.coordinator.with_store(|s| {
            SecuritySettingsStore::load(s).map_err(|e| CoreError::Storage(e.to_string()))
        })?;
        let has_bpw = has_backup_password(self.platform.as_ref()).unwrap_or(false);
        Ok(SecuritySettingsView {
            settings,
            has_backup_password: has_bpw,
            biometric_available: self.biometric_is_available(),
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
                    self.gen_store.update_active_envelope(&next_env, now)?;
                }
            }
        } else if next_env.windows_hello_credential_id.is_some() {
            clear_windows_hello_dek(self.platform.as_ref(), &ptr.generation_id)?;
            next_env.windows_hello_credential_id = None;
            self.gen_store.update_active_envelope(&next_env, now)?;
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
    ) -> Result<BackupSummary, IpcError> {
        let prepared = EncryptedBackupService::prepare(
            Path::new(backup_path),
            backup_password,
            &self.gen_store.temp_dir(),
        )?;
        Ok(prepared.summary.clone())
    }

    pub fn restore_from_backup(
        &self,
        backup_path: &str,
        backup_password: &str,
        new_application_password: &str,
        enable_windows_hello: bool,
    ) -> Result<RestoreResultDto, IpcError> {
        let prepared = EncryptedBackupService::prepare(
            Path::new(backup_path),
            backup_password,
            &self.gen_store.temp_dir(),
        )?;
        let summary = prepared.summary.clone();
        let new_recovery = RecoveryKey::generate();
        let now = self.now();
        let iters = self.resolve_kdf_iterations();

        let old_gen_id = self
            .gen_store
            .read_active_pointer()
            .ok()
            .map(|p| p.generation_id);
        let mut safety_backup_path: Option<String> = None;

        // 1. If currently unlocked, create a safety backup BEFORE releasing the old SQLCipher handle.
        if self.coordinator.is_unlocked()? {
            let safety_name = BackupRetention::safety_file_name(now, &generate_uuid_v4());
            let safety_dest = self.gen_store.safety_backups_dir().join(safety_name);
            let temp_root = self.gen_store.temp_dir();
            self.coordinator.with_store(|s| {
                EncryptedBackupService::create(
                    s.database(),
                    backup_password,
                    &safety_dest,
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
            BackupRetention::prune_safety_backups(
                &self.gen_store.safety_backups_dir(),
                DEFAULT_SAFETY_BACKUP_KEEP,
            );
            safety_backup_path = Some(safety_dest.to_string_lossy().into_owned());

            // 2. Close the old SQLCipher connection before cleanup_stale_generations deletes its file
            // (required on Windows to avoid file-sharing violations).
            self.lock_session()?;
        }

        // Capture epoch AFTER our own close/lock so we only reject external concurrent locks.
        let epoch = self.lock_epoch.load(Ordering::Acquire);

        // 3. Build, validate, and atomically switch to the new generation.
        let restored = GenerationRestoreService::restore(
            &prepared,
            None,
            &self.gen_store,
            None,
            new_application_password,
            &new_recovery,
            now,
            iters,
            |_| Ok(()),
        )?;
        drop(prepared);

        // 4. Remove old generation DPAPI credentials after successful switch.
        if let Some(old_id) = old_gen_id {
            if old_id != restored.pointer.generation_id {
                let _ = clear_windows_hello_dek(self.platform.as_ref(), &old_id);
                let _ = clear_auto_unlock_dek(self.platform.as_ref(), &old_id);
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
        self.install_unlocked_store(epoch, opened.store, restored.dek, &opened.envelope)?;
        let _ = store_backup_password(self.platform.as_ref(), backup_password);
        let bootstrap = self.bootstrap()?;
        Ok(RestoreResultDto {
            bootstrap,
            summary,
            new_recovery_key: new_recovery.formatted(),
            safety_backup_path,
        })
    }

    pub fn export_csv(&self, destination_path: &str) -> Result<u64, IpcError> {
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
        let due = self.coordinator.with_store(|s| {
            let settings =
                SecuritySettingsStore::load(s).map_err(|e| CoreError::Storage(e.to_string()))?;
            settings.backup_is_due(self.now())
        })?;
        if due {
            let _ = self.run_auto_backup_now();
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
