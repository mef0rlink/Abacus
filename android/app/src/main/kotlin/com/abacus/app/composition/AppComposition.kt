package com.abacus.app.composition

import android.net.Uri
import android.os.Looper
import com.abacus.app.features.budgets.BudgetsViewModel
import com.abacus.app.features.categories.CategoriesViewModel
import com.abacus.app.features.ledger.LedgerViewModel
import com.abacus.app.features.overview.OverviewViewModel
import com.abacus.app.features.quickentry.QuickEntryViewModel
import com.abacus.app.features.recurring.RecurringViewModel
import com.abacus.app.features.savings.SavingsViewModel
import com.abacus.app.features.settings.SettingsViewModel
import com.abacus.app.features.statistics.StatisticsViewModel
import com.abacus.app.features.trash.TrashViewModel
import com.abacus.app.navigation.NavigationCoordinator
import com.abacus.app.theme.ThemeId
import com.abacus.core.application.BackupSummary
import com.abacus.core.application.BiometricUnlockResult
import com.abacus.core.application.LedgerAccessGate
import com.abacus.core.application.LedgerClock
import com.abacus.core.application.LedgerCoordinator
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerMaintenance
import com.abacus.core.application.LedgerPresetCategories
import com.abacus.core.application.LedgerQueryService
import com.abacus.core.application.LedgerStorePort
import com.abacus.core.application.LedgerUserError
import com.abacus.core.application.LedgerWriteAuthorization
import com.abacus.core.application.LedgerWriteTransaction
import com.abacus.core.application.LocalReminderPlanner
import com.abacus.core.application.PoolBalance
import com.abacus.core.application.RecurringManaging
import com.abacus.core.application.ReminderSchedulerPort
import com.abacus.core.application.SecurityServiceException
import com.abacus.core.application.SecuritySettings
import com.abacus.core.application.SystemLedgerClock
import com.abacus.core.application.UnlockFlow
import com.abacus.core.domain.Budget
import com.abacus.core.domain.CategoryDefinition
import com.abacus.core.domain.CreateBudgetCommand
import com.abacus.core.domain.CreateCategoryCommand
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerRevision
import com.abacus.core.domain.LedgerSnapshot
import com.abacus.core.domain.Money
import com.abacus.core.domain.Transaction
import com.abacus.data.crypto.KeyEnvelope
import com.abacus.data.crypto.LocalCredentialStore
import com.abacus.data.crypto.Pbkdf2Parameters
import com.abacus.data.crypto.RecoveryKey
import com.abacus.data.crypto.SecurityEnvelope
import com.abacus.data.crypto.wipe
import com.abacus.data.platform.AppIconSwitcher
import com.abacus.data.platform.SafDirectoryStore
import com.abacus.data.storage.BackupRetention
import com.abacus.data.storage.CsvExportService
import com.abacus.data.storage.DurableFile
import com.abacus.data.storage.EncryptedBackupService
import com.abacus.data.storage.GenerationRestoreService
import com.abacus.data.storage.GenerationStore
import com.abacus.data.storage.LedgerGeneration
import com.abacus.data.storage.PreparedBackup
import com.abacus.data.storage.SecureLedgerOpenResult
import com.abacus.data.storage.SecureLedgerOpener
import com.abacus.data.storage.SecuritySettingsStore
import com.abacus.data.storage.SqlCipherLedgerStore
import com.abacus.data.storage.SqlCipherRecurringService
import java.io.Closeable
import java.io.File
import java.security.SecureRandom
import java.util.Base64
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

enum class AppPhase {
    STARTING,
    NEEDS_SETUP,
    NEEDS_SECURITY_UPGRADE,
    LOCKED,
    READY,
    RESTORING,
    FAILED,
}

data class PendingQuickEntryRequest(
    val ruleId: String? = null,
    val dueDate: LedgerDate? = null,
)

/**
 * Manual dependency assembly for Abacus P3-P7.
 * Coordinates SQLCipher generation store, three-path security envelope, biometric keystore,
 * lifecycle auto-lock, SAF encrypted backups, atomic generation restore, recurring rules,
 * local reminders, theme-linked icon switching, and ViewModels.
 */
class AppComposition(
    private val ledgerDir: File,
    val clock: LedgerClock = SystemLedgerClock,
    private val themePreferenceStore: ThemePreferenceStore,
    private val seedPresetCategories: Boolean = true,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val computeDispatcher: CoroutineDispatcher = Dispatchers.Default,
    private val idGenerator: () -> String = { UUID.randomUUID().toString() },
    private val credentialStore: LocalCredentialStore? = null,
    private val safDirectoryStore: SafDirectoryStore? = null,
    private val lifecycleMonitor: AppLifecycleMonitor? = null,
    private val pbkdf2IterationsOverride: Int? = null,
    private val reminderScheduler: ReminderSchedulerPort? = null,
    private val appIconSwitcher: AppIconSwitcher? = null,
) : Closeable {
    private val storeHolder = DelegatingLedgerStorePort()
    val accessGate: LedgerAccessGate = LedgerAccessGate(locked = true)
    val session: LedgerSession = LedgerSession(initiallyLocked = true)
    val unlockFlow: UnlockFlow = UnlockFlow()

    val coordinator: LedgerCoordinator = LedgerCoordinator(
        store = storeHolder,
        access = accessGate,
        clock = clock,
        idGenerator = idGenerator,
    )
    val queryService: LedgerQueryService = LedgerQueryService(
        reader = coordinator,
        clock = clock,
        computeDispatcher = computeDispatcher,
        isMainThread = { Looper.getMainLooper().isCurrentThread },
    )
    val maintenance: LedgerMaintenance = LedgerMaintenance(
        reader = coordinator,
        writer = coordinator,
        clock = clock,
        idGenerator = idGenerator,
    )
    val navigationCoordinator: NavigationCoordinator = NavigationCoordinator()

    private val _themeId = MutableStateFlow(themePreferenceStore.loadTheme())
    val themeId: StateFlow<ThemeId> = _themeId.asStateFlow()

    private val _phase = MutableStateFlow(AppPhase.STARTING)
    val phase: StateFlow<AppPhase> = _phase.asStateFlow()

    private val _startupError = MutableStateFlow<String?>(null)
    val startupError: StateFlow<String?> = _startupError.asStateFlow()

    private val _authError = MutableStateFlow<String?>(null)
    val authError: StateFlow<String?> = _authError.asStateFlow()

    private val _securitySettings = MutableStateFlow(SecuritySettings())
    val securitySettings: StateFlow<SecuritySettings> = _securitySettings.asStateFlow()

    private val _securityNotice = MutableStateFlow<String?>(null)
    val securityNotice: StateFlow<String?> = _securityNotice.asStateFlow()

    private val _showingSensitiveDialog = MutableStateFlow(false)
    val showingSensitiveDialog: StateFlow<Boolean> = _showingSensitiveDialog.asStateFlow()

    private val _pendingQuickEntryRequest = MutableStateFlow<PendingQuickEntryRequest?>(null)
    val pendingQuickEntryRequest: StateFlow<PendingQuickEntryRequest?> = _pendingQuickEntryRequest.asStateFlow()

    private val generationStore = GenerationStore(ledgerDir)
    private val lifecycleMutex = Mutex()
    private val backgroundScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private var activeDek: ByteArray? = null
    private var activeGeneration: LedgerGeneration? = null
    private var preparedBackup: PreparedBackup? = null
    private var localTestBackupDirectory: File? = null
    private var localTestBackupPassword: String? = null
    private var testAutoUnlockSecret: ByteArray? = null

    @Volatile
    private var recurringServiceHolder: SqlCipherRecurringService? = null

    @Volatile
    private var lastRecurringFailures: Map<String, String> = emptyMap()

    val recurringService: RecurringManaging?
        get() = recurringServiceHolder

    @Volatile
    private var authEpoch: Int = 0

    @Volatile
    private var maintenanceBusy: Boolean = false

    @Volatile
    private var restoreInProgress: Boolean = false
    private var backupLoopJob: Job? = null
    private var fixtureRandomPassphrase: String? = null

    val overviewViewModel: OverviewViewModel = OverviewViewModel(
        queries = queryService,
        session = session,
        clock = clock,
    )
    val ledgerViewModel: LedgerViewModel = LedgerViewModel(
        queries = queryService,
        historyQueries = queryService,
        writer = coordinator,
        session = session,
        clock = clock,
        onSaved = { refreshAll() },
        idGenerator = idGenerator,
    )
    val budgetsViewModel: BudgetsViewModel = BudgetsViewModel(
        queries = queryService,
        settlementQueries = queryService,
        writer = coordinator,
        session = session,
        clock = clock,
        onSaved = { refreshAll() },
        idGenerator = idGenerator,
    )
    val categoriesViewModel: CategoriesViewModel = CategoriesViewModel(
        queries = queryService,
        writer = coordinator,
        session = session,
        clock = clock,
        onSaved = { refreshAll() },
        idGenerator = idGenerator,
    )
    val quickEntryViewModel: QuickEntryViewModel = QuickEntryViewModel(
        queries = queryService,
        settlementQueries = queryService,
        writer = coordinator,
        session = session,
        clock = clock,
        onSaved = { refreshAll() },
        onRecurringConfirmed = { ruleId, dueDate, transactionId ->
            recurringServiceHolder?.confirm(ruleId = ruleId, on = dueDate, transactionId = transactionId)
        },
        idGenerator = idGenerator,
    )
    val recurringViewModel: RecurringViewModel = RecurringViewModel(
        serviceProvider = { recurringServiceHolder },
        queries = queryService,
        session = session,
        clock = clock,
        onSaved = { refreshAll() },
        initialFailuresProvider = { lastRecurringFailures },
        idGenerator = idGenerator,
    )
    val savingsViewModel: SavingsViewModel = SavingsViewModel(
        queries = queryService,
        writer = coordinator,
        session = session,
        clock = clock,
        onSaved = { refreshAll() },
        idGenerator = idGenerator,
    )
    val statisticsViewModel: StatisticsViewModel = StatisticsViewModel(
        historyQueries = queryService,
        session = session,
        clock = clock,
    )
    val trashViewModel: TrashViewModel = TrashViewModel(
        historyQueries = queryService,
        writer = coordinator,
        session = session,
        clock = clock,
        onSaved = { refreshAll() },
        idGenerator = idGenerator,
    )
    val settingsViewModel: SettingsViewModel = SettingsViewModel(
        composition = this,
        session = session,
    )

    val biometricAvailable: Boolean
        get() = credentialStore?.biometricAvailable == true

    val biometricUnlockAvailable: Boolean
        get() {
            val store = credentialStore ?: return false
            if (!store.biometricAvailable) return false
            val gen = runCatching { generationStore.current() }.getOrNull() ?: return false
            return store.isBiometricEnrolled(gen.id)
        }

    val backupDirectoryDisplayName: String?
        get() = localTestBackupDirectory?.name ?: safDirectoryStore?.directoryDisplayName()

    val hasBackupCredentials: Boolean
        get() = backupDirectoryDisplayName != null && loadRememberedBackupPassword() != null

    fun setSensitiveDialogVisible(visible: Boolean) {
        _showingSensitiveDialog.value = visible
    }

    fun requestQuickEntry(ruleId: String? = null, dueDate: LedgerDate? = null) {
        _pendingQuickEntryRequest.value = PendingQuickEntryRequest(ruleId = ruleId, dueDate = dueDate)
    }

    fun consumeQuickEntryRequest() {
        _pendingQuickEntryRequest.value = null
    }

    fun generateRecoveryKeyFormatted(): String {
        val key = RecoveryKey.generate()
        return try {
            key.formatted
        } finally {
            key.wipe()
        }
    }

    fun setTheme(newTheme: ThemeId) {
        if (_themeId.value == newTheme) return
        _themeId.value = newTheme
        themePreferenceStore.saveTheme(newTheme)
        appIconSwitcher?.setDesiredTheme(newTheme.wireName)
        if (_phase.value == AppPhase.READY && !maintenanceBusy) {
            backgroundScope.launch {
                runCatching {
                    val updated = _securitySettings.value.copy(appearanceTheme = newTheme.wireName)
                    saveSecuritySettings(updated)
                }
            }
        }
    }

    /**
     * Production cold-start bootstrap: routes to Onboarding, SecurityUpgrade, Lock, or auto-unlock.
     */
    suspend fun bootstrap() {
        lifecycleMutex.withLock {
            _startupError.value = null
            _authError.value = null
            if (_phase.value == AppPhase.READY && storeHolder.currentOrNull() != null && !session.isLocked.value) {
                return
            }
            if (!generationStore.hasExistingLedger) {
                unlockFlow.reset(automatic = false)
                _phase.value = AppPhase.NEEDS_SETUP
                return
            }
            if (generationStore.requiresSecurityUpgrade) {
                unlockFlow.reset(automatic = false)
                _phase.value = AppPhase.NEEDS_SECURITY_UPGRADE
                return
            }
            try {
                if (unlockAtLaunchIfAuthorizedLocked()) {
                    return
                }
            } catch (t: Throwable) {
                _authError.value = userMessage(t, "本机授权不可用，请使用密码或恢复密钥")
            }
            unlockFlow.reset(automatic = true)
            _phase.value = AppPhase.LOCKED
        }
    }

    suspend fun createSecureLedger(
        password: String,
        recoveryFormatted: String,
        legacyPassword: String? = null,
        initialSettings: SecuritySettings = SecuritySettings(),
    ) = withContext(NonCancellable) {
        lifecycleMutex.withLock {
            _authError.value = null
            authEpoch += 1
            val token = authEpoch
            val recovery = RecoveryKey.parse(recoveryFormatted)
            try {
                val opened = withContext(ioDispatcher) {
                    SecureLedgerOpener.createSecureLedger(
                        rootDir = ledgerDir,
                        password = password,
                        recovery = recovery,
                        clock = clock,
                        legacyPassword = legacyPassword,
                        initialSettings = initialSettings,
                        iterations = pbkdf2IterationsOverride,
                        ioDispatcher = ioDispatcher,
                    )
                }
                if (token != authEpoch) {
                    opened.dek.wipe()
                    opened.store.close()
                    throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
                }
                installOpenedLedger(opened = opened, token = token)
                bindLocalAuthorization(token = token)
            } catch (t: Throwable) {
                if (token == authEpoch) {
                    _authError.value = userMessage(t, "创建账本失败")
                    _phase.value = when {
                        !generationStore.hasExistingLedger -> AppPhase.NEEDS_SETUP
                        generationStore.requiresSecurityUpgrade -> AppPhase.NEEDS_SECURITY_UPGRADE
                        else -> AppPhase.LOCKED
                    }
                }
                throw t
            } finally {
                recovery.wipe()
            }
        }
    }

    suspend fun unlockWithPassword(password: String) {
        usePasswordUnlock()
        authenticateWithCredential {
            val generation = generationStore.current()
                ?: throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION)
            val envelope = generationStore.loadEnvelope(generation)
            val dek = envelope.unwrapWithPassword(password)
            try {
                SecureLedgerOpener.openSecureLedger(
                    rootDir = ledgerDir,
                    dek = dek,
                    clock = clock,
                    ioDispatcher = ioDispatcher,
                )
            } finally {
                dek.wipe()
            }
        }
    }

    suspend fun unlockWithRecoveryKey(recoveryFormatted: String) {
        usePasswordUnlock()
        authenticateWithCredential {
            val generation = generationStore.current()
                ?: throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION)
            val envelope = generationStore.loadEnvelope(generation)
            val recovery = RecoveryKey.parse(recoveryFormatted)
            val dek = try {
                envelope.unwrapWithRecovery(recovery)
            } finally {
                recovery.wipe()
            }
            try {
                SecureLedgerOpener.openSecureLedger(
                    rootDir = ledgerDir,
                    dek = dek,
                    clock = clock,
                    ioDispatcher = ioDispatcher,
                )
            } finally {
                dek.wipe()
            }
        }
    }

    suspend fun unlockWithBiometrics(): BiometricUnlockResult {
        val store = credentialStore ?: return BiometricUnlockResult.USE_PASSWORD
        val token: Int
        val generation: LedgerGeneration
        lifecycleMutex.withLock {
            _authError.value = null
            authEpoch += 1
            token = authEpoch
            generation = generationStore.current()
                ?: return BiometricUnlockResult.USE_PASSWORD
        }
        return try {
            val dek = store.unlockBiometric(generation.id)
            try {
                withContext(NonCancellable) {
                    lifecycleMutex.withLock {
                        if (token != authEpoch) {
                            throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
                        }
                        val opened = withContext(ioDispatcher) {
                            SecureLedgerOpener.openSecureLedger(
                                rootDir = ledgerDir,
                                dek = dek,
                                clock = clock,
                                ioDispatcher = ioDispatcher,
                            )
                        }
                        installOpenedLedger(opened = opened, token = token)
                        bindLocalAuthorization(token = token)
                    }
                }
                BiometricUnlockResult.UNLOCKED
            } finally {
                dek.wipe()
            }
        } catch (c: CancellationException) {
            throw c
        } catch (e: SecurityServiceException) {
            if (token == authEpoch) {
                _authError.value = e.reason.userMessage
                _phase.value = AppPhase.LOCKED
            }
            if (e.reason == SecurityServiceException.Reason.BIOMETRIC_AUTHENTICATION_FAILED) {
                BiometricUnlockResult.AUTHENTICATION_FAILED
            } else {
                BiometricUnlockResult.USE_PASSWORD
            }
        } catch (t: Throwable) {
            if (token == authEpoch) {
                _authError.value = userMessage(t, "请使用应用密码解锁")
                _phase.value = AppPhase.LOCKED
            }
            BiometricUnlockResult.USE_PASSWORD
        }
    }

    fun usePasswordUnlock() {
        if (_phase.value != AppPhase.LOCKED) return
        authEpoch += 1
        credentialStore?.invalidate()
        _authError.value = null
        unlockFlow.usePassword()
    }

    fun prepareUnlockForPresentation() {
        if (_phase.value != AppPhase.LOCKED) return
        unlockFlow.prepareForUserPresentation()
    }

    fun lock(automaticUnlock: Boolean = false) {
        authEpoch += 1
        backupLoopJob?.cancel()
        backupLoopJob = null
        credentialStore?.invalidate()
        unlockFlow.reset(automatic = automaticUnlock)
        lifecycleMonitor?.update(unlocked = false, interval = _securitySettings.value.autoLock)
        _showingSensitiveDialog.value = false
        _pendingQuickEntryRequest.value = null
        preparedBackup?.discard()
        preparedBackup = null
        recurringServiceHolder = null
        lastRecurringFailures = emptyMap()
        session.lock()
        accessGate.lock()
        storeHolder.detachAndClose()
        activeDek?.wipe()
        activeDek = null
        activeGeneration = null
        _authError.value = null
        _securityNotice.value = null
        _securitySettings.value = SecuritySettings()
        _phase.value = when {
            !generationStore.hasExistingLedger -> AppPhase.NEEDS_SETUP
            generationStore.requiresSecurityUpgrade -> AppPhase.NEEDS_SECURITY_UPGRADE
            else -> AppPhase.LOCKED
        }
    }

    suspend fun saveSecuritySettings(newSettings: SecuritySettings) {
        runMaintenance {
            val store = storeHolder.currentOrNull()
                ?: throw LedgerCoordinatorError.DatabaseLocked
            val generation = activeGeneration
                ?: throw LedgerCoordinatorError.DatabaseLocked
            val dek = activeDek
                ?: throw LedgerCoordinatorError.DatabaseLocked
            val token = authEpoch

            val finalSettings = if (newSettings.automaticBackup && !_securitySettings.value.automaticBackup) {
                newSettings.copy(automaticBackupEnabledAt = clock.now())
            } else {
                newSettings
            }
            if (finalSettings.automaticBackup && !hasBackupCredentials) {
                throw SecurityServiceException(SecurityServiceException.Reason.BACKUP_CREDENTIALS_REQUIRED)
            }

            if (finalSettings.requireAuthenticationAtLaunch) {
                credentialStore?.storeProtectedSecret("automatic-${generation.id}", null)
                testAutoUnlockSecret?.wipe()
                testAutoUnlockSecret = null
            } else {
                credentialStore?.storeProtectedSecret("automatic-${generation.id}", dek)
                testAutoUnlockSecret?.wipe()
                testAutoUnlockSecret = dek.copyOf()
            }

            withContext(ioDispatcher) {
                SecuritySettingsStore.save(
                    settings = finalSettings,
                    database = store.database,
                    access = accessGate,
                    now = clock.now(),
                )
            }
            if (token != authEpoch) {
                throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
            }
            _securitySettings.value = finalSettings
            lifecycleMonitor?.update(unlocked = true, interval = finalSettings.autoLock)
        }
        refreshReminders()
    }

    suspend fun enableBiometrics() {
        accessGate.authorizeRead()
        val generation = activeGeneration ?: throw LedgerCoordinatorError.DatabaseLocked
        val dek = activeDek ?: throw LedgerCoordinatorError.DatabaseLocked
        val store = credentialStore
            ?: throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE)
        val token = authEpoch
        store.bindBiometric(dek = dek, generationId = generation.id)
        if (token != authEpoch || !accessGate.isUnlocked) {
            throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
        }
        _securityNotice.value = "生物识别已启用"
    }

    suspend fun resetCredentials(newPassword: String, newRecoveryFormatted: String) {
        runMaintenance {
            val generation = activeGeneration ?: throw LedgerCoordinatorError.DatabaseLocked
            val dek = activeDek ?: throw LedgerCoordinatorError.DatabaseLocked
            val token = authEpoch
            val recovery = RecoveryKey.parse(newRecoveryFormatted)
            try {
                withContext(ioDispatcher) {
                    val permit = accessGate.beginMaintenance()
                    try {
                        val envelope = SecurityEnvelope.create(
                            dek = dek,
                            password = newPassword,
                            recovery = recovery,
                            generationId = generation.id,
                            iterations = pbkdf2IterationsOverride,
                            nowEpochSeconds = clock.now().epochSecond,
                        )
                        generationStore.saveEnvelope(envelope)
                    } finally {
                        permit.release()
                    }
                }
            } finally {
                recovery.wipe()
            }
            if (token != authEpoch) {
                throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
            }
        }
    }

    suspend fun configureBackup(
        backupPassword: String,
        rememberPassword: Boolean,
        directoryUri: Uri? = null,
        localDirectory: File? = null,
    ) {
        runMaintenance {
            accessGate.authorizeRead()
            if (backupPassword.length < SecurityEnvelope.MINIMUM_PASSWORD_LENGTH) {
                throw SecurityServiceException(SecurityServiceException.Reason.PASSWORD_TOO_SHORT)
            }
            if (localDirectory != null) {
                validateExternalDestination(localDirectory)
                DurableFile.privateDirectory(localDirectory)
                localTestBackupDirectory = localDirectory
            } else if (directoryUri != null) {
                val saf = safDirectoryStore
                    ?: throw SecurityServiceException(SecurityServiceException.Reason.DIRECTORY_UNAVAILABLE)
                saf.persistTreeUri(directoryUri)
            } else {
                throw SecurityServiceException(SecurityServiceException.Reason.DIRECTORY_UNAVAILABLE)
            }

            if (rememberPassword) {
                val pwBytes = backupPassword.toByteArray(Charsets.UTF_8)
                try {
                    credentialStore?.storeProtectedSecret("backup-password", pwBytes)
                    localTestBackupPassword = backupPassword
                } finally {
                    pwBytes.wipe()
                }
            } else {
                credentialStore?.storeProtectedSecret("backup-password", null)
                localTestBackupPassword = null
                if (_securitySettings.value.automaticBackup) {
                    val updated = _securitySettings.value.copy(automaticBackup = false)
                    val store = storeHolder.currentOrNull() ?: throw LedgerCoordinatorError.DatabaseLocked
                    withContext(ioDispatcher) {
                        SecuritySettingsStore.save(
                            settings = updated,
                            database = store.database,
                            access = accessGate,
                            now = clock.now(),
                        )
                    }
                    _securitySettings.value = updated
                }
            }
        }
    }

    suspend fun createManualBackup(
        providedPassword: String?,
        destinationUri: Uri? = null,
        destinationFile: File? = null,
    ): BackupSummary = runMaintenance {
        val store = storeHolder.currentOrNull() ?: throw LedgerCoordinatorError.DatabaseLocked
        val password = resolveBackupPassword(providedPassword)
        val token = authEpoch
        val summary = withContext(ioDispatcher) {
            if (destinationFile != null) {
                validateExternalDestination(destinationFile)
                EncryptedBackupService.create(
                    source = store.database,
                    access = accessGate,
                    password = password,
                    destination = destinationFile,
                    temporaryRoot = generationStore.temporaryRoot,
                    now = clock.now(),
                    iterations = pbkdf2IterationsOverride,
                )
            } else if (destinationUri != null) {
                val saf = safDirectoryStore
                    ?: throw SecurityServiceException(SecurityServiceException.Reason.DIRECTORY_UNAVAILABLE)
                DurableFile.privateDirectory(generationStore.temporaryRoot)
                val tempOut = File(generationStore.temporaryRoot, "manual-${UUID.randomUUID()}.abacusbackup")
                try {
                    val created = EncryptedBackupService.create(
                        source = store.database,
                        access = accessGate,
                        password = password,
                        destination = tempOut,
                        temporaryRoot = generationStore.temporaryRoot,
                        now = clock.now(),
                        iterations = pbkdf2IterationsOverride,
                    )
                    saf.copyFileToUri(source = tempOut, destinationUri = destinationUri)
                    created
                } finally {
                    tempOut.delete()
                }
            } else {
                throw SecurityServiceException(SecurityServiceException.Reason.DIRECTORY_UNAVAILABLE)
            }
        }
        if (token != authEpoch) {
            throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
        }
        summary
    }

    suspend fun runAutomaticBackupIfDue() {
        runMaintenance {
            val store = storeHolder.currentOrNull() ?: return@runMaintenance
            val current = _securitySettings.value
            val now = clock.now()
            if (!accessGate.isUnlocked || !current.backupIsDue(now)) return@runMaintenance
            val password = resolveBackupPassword(null)
            val fileName = BackupRetention.fileName(at = now)

            val localDir = localTestBackupDirectory
            if (localDir != null) {
                if (!localDir.exists() || !localDir.isDirectory) {
                    throw SecurityServiceException(SecurityServiceException.Reason.DIRECTORY_UNAVAILABLE)
                }
                withContext(ioDispatcher) {
                    EncryptedBackupService.create(
                        source = store.database,
                        access = accessGate,
                        password = password,
                        destination = File(localDir, fileName),
                        temporaryRoot = generationStore.temporaryRoot,
                        now = now,
                        iterations = pbkdf2IterationsOverride,
                    )
                    BackupRetention.prune(localDir)
                }
            } else {
                val saf = safDirectoryStore
                    ?: throw SecurityServiceException(SecurityServiceException.Reason.BACKUP_CREDENTIALS_REQUIRED)
                if (saf.authorizedTreeUri() == null) {
                    throw SecurityServiceException(SecurityServiceException.Reason.DIRECTORY_UNAVAILABLE)
                }
                withContext(ioDispatcher) {
                    DurableFile.privateDirectory(generationStore.temporaryRoot)
                    val staged = File(generationStore.temporaryRoot, "auto-${UUID.randomUUID()}.abacusbackup")
                    try {
                        EncryptedBackupService.create(
                            source = store.database,
                            access = accessGate,
                            password = password,
                            destination = staged,
                            temporaryRoot = generationStore.temporaryRoot,
                            now = now,
                            iterations = pbkdf2IterationsOverride,
                        )
                        saf.writeBackupFile(fileName = fileName, sourceFile = staged)
                        saf.pruneAutoBackups()
                    } finally {
                        staged.delete()
                    }
                }
            }

            val updated = current.copy(lastBackupAt = now)
            withContext(ioDispatcher) {
                SecuritySettingsStore.save(
                    settings = updated,
                    database = store.database,
                    access = accessGate,
                    now = now,
                )
            }
            _securitySettings.value = updated
        }
    }

    suspend fun prepareRestore(
        backupPassword: String,
        sourceUri: Uri? = null,
        sourceFile: File? = null,
    ): BackupSummary = runMaintenance {
        accessGate.authorizeRead()
        discardRestorePreview()
        val token = authEpoch
        val backup = withContext(ioDispatcher) {
            if (sourceFile != null) {
                EncryptedBackupService.prepare(
                    file = sourceFile,
                    password = backupPassword,
                    temporaryRoot = generationStore.temporaryRoot,
                )
            } else if (sourceUri != null) {
                val saf = safDirectoryStore
                    ?: throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
                DurableFile.privateDirectory(generationStore.temporaryRoot)
                val tempIn = File(generationStore.temporaryRoot, "import-${UUID.randomUUID()}.abacusbackup")
                try {
                    saf.copyUriToTempFile(sourceUri = sourceUri, destinationFile = tempIn)
                    EncryptedBackupService.prepare(
                        file = tempIn,
                        password = backupPassword,
                        temporaryRoot = generationStore.temporaryRoot,
                    )
                } finally {
                    tempIn.delete()
                }
            } else {
                throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
            }
        }
        if (token != authEpoch || !accessGate.isUnlocked) {
            backup.discard()
            throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
        }
        preparedBackup = backup
        backup.summary
    }

    fun discardRestorePreview() {
        if (restoreInProgress || _phase.value == AppPhase.RESTORING) return
        preparedBackup?.discard()
        preparedBackup = null
    }

    suspend fun commitRestore(
        backupPassword: String,
        newApplicationPassword: String,
        newRecoveryFormatted: String,
    ) {
        val backup = preparedBackup
            ?: throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
        val currentStore = storeHolder.currentOrNull()
            ?: throw LedgerCoordinatorError.DatabaseLocked

        runMaintenance {
            authEpoch += 1
            val token = authEpoch
            val recovery = RecoveryKey.parse(newRecoveryFormatted)
            val now = clock.now()
            val safetyFile = File(
                generationStore.safetyBackupsDir,
                BackupRetention.fileName(at = now, safety = true),
            )
            restoreInProgress = true
            _phase.value = AppPhase.RESTORING
            session.lock()
            try {
                DurableFile.privateDirectory(generationStore.safetyBackupsDir)
                val restored = withContext(ioDispatcher) {
                    GenerationRestoreService.restore(
                        backup = backup,
                        current = currentStore.database,
                        access = accessGate,
                        rootDir = ledgerDir,
                        backupPassword = backupPassword,
                        safetyBackupFile = safetyFile,
                        applicationPassword = newApplicationPassword,
                        recovery = recovery,
                        now = now,
                        iterations = pbkdf2IterationsOverride,
                    )
                }
                if (token != authEpoch) {
                    restored.dek.wipe()
                    throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
                }
                storeHolder.detachWithoutClosing()
                recurringServiceHolder = null
                lastRecurringFailures = emptyMap()
                activeDek?.wipe()
                activeDek = null
                activeGeneration = null
                credentialStore?.invalidate()
                preparedBackup?.discard()
                preparedBackup = null

                val reopened = withContext(ioDispatcher) {
                    SecureLedgerOpener.openSecureLedger(
                        rootDir = ledgerDir,
                        dek = restored.dek,
                        clock = clock,
                        ioDispatcher = ioDispatcher,
                    )
                }
                restored.dek.wipe()
                installOpenedLedger(opened = reopened, token = token)
                bindLocalAuthorization(token = token)
            } catch (t: Throwable) {
                if (token == authEpoch) {
                    lock(automaticUnlock = false)
                }
                throw t
            } finally {
                restoreInProgress = false
                recovery.wipe()
            }
        }
    }

    suspend fun exportCsv(
        destinationUri: Uri? = null,
        destinationFile: File? = null,
    ) {
        runMaintenance {
            val store = storeHolder.currentOrNull() ?: throw LedgerCoordinatorError.DatabaseLocked
            withContext(ioDispatcher) {
                if (destinationFile != null) {
                    validateExternalDestination(destinationFile)
                    CsvExportService.export(
                        database = store.database,
                        access = accessGate,
                        destination = destinationFile,
                    )
                } else if (destinationUri != null) {
                    val saf = safDirectoryStore
                        ?: throw SecurityServiceException(SecurityServiceException.Reason.IO_FAILURE)
                    val bytes = CsvExportService.exportToBytes(
                        database = store.database,
                        access = accessGate,
                    )
                    saf.copyBytesToUri(bytes = bytes, destinationUri = destinationUri)
                } else {
                    throw SecurityServiceException(SecurityServiceException.Reason.IO_FAILURE)
                }
            }
        }
    }

    /**
     * Test-only convenience bootstrapper used by P3-P5 UI tests that mount directly into an unlocked ledger.
     */
    suspend fun bootstrapAndUnlock() {
        lifecycleMutex.withLock {
            _startupError.value = null
            if (storeHolder.currentOrNull() != null && !session.isLocked.value) {
                return
            }
            try {
                if (!generationStore.hasExistingLedger) {
                    val generatedPass = fixtureRandomPassphrase ?: run {
                        val bytes = ByteArray(24).also(SecureRandom()::nextBytes)
                        Base64.getUrlEncoder().withoutPadding().encodeToString(bytes).also { bytes.wipe() }
                    }
                    fixtureRandomPassphrase = generatedPass
                    val recovery = RecoveryKey.generate()
                    try {
                        val opened = withContext(ioDispatcher) {
                            SecureLedgerOpener.createSecureLedger(
                                rootDir = ledgerDir,
                                password = generatedPass,
                                recovery = recovery,
                                clock = clock,
                                initialSettings = SecuritySettings(appearanceTheme = _themeId.value.wireName),
                                iterations = Pbkdf2Parameters.MINIMUM_ITERATIONS,
                                ioDispatcher = ioDispatcher,
                            )
                        }
                        installOpenedLedger(opened = opened, token = authEpoch)
                    } finally {
                        recovery.wipe()
                    }
                } else {
                    val pass = fixtureRandomPassphrase
                        ?: throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
                    val generation = generationStore.current()
                        ?: throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION)
                    val dek = generationStore.loadEnvelope(generation).unwrapWithPassword(pass)
                    try {
                        val opened = withContext(ioDispatcher) {
                            SecureLedgerOpener.openSecureLedger(
                                rootDir = ledgerDir,
                                dek = dek,
                                clock = clock,
                                ioDispatcher = ioDispatcher,
                            )
                        }
                        installOpenedLedger(opened = opened, token = authEpoch)
                    } finally {
                        dek.wipe()
                    }
                }
            } catch (t: Throwable) {
                lock(automaticUnlock = false)
                _startupError.value = "账本打开失败，请重试"
                throw t
            }
        }
    }

    suspend fun refreshAll() {
        if (session.isLocked.value) return
        coroutineScope {
            launch { overviewViewModel.load() }
            launch { ledgerViewModel.load() }
            launch { budgetsViewModel.load() }
            launch { categoriesViewModel.load() }
            launch { quickEntryViewModel.loadOptions() }
            launch { savingsViewModel.load() }
            launch { statisticsViewModel.load() }
            launch { trashViewModel.load() }
            launch { recurringViewModel.load(processDueNow = false) }
            launch { settingsViewModel.load() }
        }
        refreshReminders()
    }

    suspend fun refreshReminders() {
        val scheduler = reminderScheduler ?: return
        val service = recurringServiceHolder ?: return
        if (session.isLocked.value || !accessGate.isUnlocked) return
        runCatching {
            val snapshot = coordinator.ledgerSnapshot()
            val recordedDates = snapshot.transactions
                .asSequence()
                .filter { it.isLive }
                .map { it.accountingDate }
                .toSet()
            val rules = service.rules()
            val confirmed = service.confirmedOccurrenceIds()
            val requests = LocalReminderPlanner.requests(
                settings = _securitySettings.value,
                recordedDates = recordedDates,
                rules = rules,
                confirmedIds = confirmed,
                now = clock.now(),
            )
            scheduler.refresh(requests)
        }
    }

    override fun close() {
        lock(automaticUnlock = false)
        testAutoUnlockSecret?.wipe()
        testAutoUnlockSecret = null
    }

    internal fun activeStoreForTest(): SqlCipherLedgerStore? = storeHolder.currentOrNull()

    private suspend fun authenticateWithCredential(
        opener: suspend () -> SecureLedgerOpenResult,
    ) = withContext(NonCancellable) {
        lifecycleMutex.withLock {
            _authError.value = null
            authEpoch += 1
            val token = authEpoch
            try {
                val opened = withContext(ioDispatcher) { opener() }
                if (token != authEpoch) {
                    opened.dek.wipe()
                    opened.store.close()
                    throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
                }
                installOpenedLedger(opened = opened, token = token)
                bindLocalAuthorization(token = token)
            } catch (t: Throwable) {
                if (token == authEpoch) {
                    _authError.value = userMessage(t, "凭证不正确或账本无法打开")
                    _phase.value = AppPhase.LOCKED
                }
                throw t
            }
        }
    }

    private suspend fun unlockAtLaunchIfAuthorizedLocked(): Boolean {
        val generation = generationStore.current() ?: return false
        val rawSecret = credentialStore?.loadProtectedSecret("automatic-${generation.id}")
            ?: testAutoUnlockSecret?.copyOf()
            ?: return false
        try {
            if (rawSecret.size != KeyEnvelope.DEK_BYTE_COUNT) return false
            authEpoch += 1
            val token = authEpoch
            val opened = withContext(ioDispatcher) {
                SecureLedgerOpener.openSecureLedger(
                    rootDir = ledgerDir,
                    dek = rawSecret,
                    clock = clock,
                    ioDispatcher = ioDispatcher,
                )
            }
            if (token != authEpoch) {
                opened.dek.wipe()
                opened.store.close()
                return false
            }
            val loadedSettings = withContext(ioDispatcher) {
                SecuritySettingsStore.load(opened.store.database)
            }
            if (loadedSettings.requireAuthenticationAtLaunch) {
                opened.dek.wipe()
                opened.store.close()
                credentialStore?.storeProtectedSecret("automatic-${generation.id}", null)
                testAutoUnlockSecret?.wipe()
                testAutoUnlockSecret = null
                return false
            }
            installOpenedLedger(opened = opened, token = token)
            if (opened.generation.id != generation.id) {
                activeDek?.let { currentDek ->
                    credentialStore?.storeProtectedSecret("automatic-${opened.generation.id}", currentDek)
                    testAutoUnlockSecret?.wipe()
                    testAutoUnlockSecret = currentDek.copyOf()
                }
                credentialStore?.storeProtectedSecret("automatic-${generation.id}", null)
            }
            return true
        } finally {
            rawSecret.wipe()
        }
    }

    private suspend fun installOpenedLedger(
        opened: SecureLedgerOpenResult,
        token: Int,
    ) {
        if (token != authEpoch) {
            opened.dek.wipe()
            opened.store.close()
            throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
        }
        storeHolder.attach(opened.store)
        accessGate.unlock()
        recurringServiceHolder = SqlCipherRecurringService(
            database = opened.store.database,
            access = accessGate,
            writer = coordinator,
            ioDispatcher = ioDispatcher,
        )
        activeDek?.wipe()
        activeDek = opened.dek
        activeGeneration = opened.generation

        try {
            var loadedSettings = withContext(ioDispatcher) {
                SecuritySettingsStore.load(opened.store.database)
            }
            if (seedPresetCategories && loadedSettings.needsPresetCategories) {
                seedPresetsAndFirstBudget(loadedSettings)
                loadedSettings = loadedSettings.copy(
                    needsPresetCategories = false,
                    pendingFirstBudget = null,
                )
                withContext(ioDispatcher) {
                    SecuritySettingsStore.saveAuthorized(
                        settings = loadedSettings,
                        database = opened.store.database,
                        now = clock.now(),
                    )
                }
            } else if (seedPresetCategories) {
                seedPresetsIfEmpty(opened.store)
            }

            if (token != authEpoch) {
                throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
            }
            ThemeId.fromWireName(loadedSettings.appearanceTheme).let { storedTheme ->
                _themeId.value = storedTheme
                themePreferenceStore.saveTheme(storedTheme)
                appIconSwitcher?.setDesiredTheme(storedTheme.wireName)
            }
            _securitySettings.value = loadedSettings
            session.markUnlocked()
            maintenance.run()
            val recurringResult = runCatching { recurringServiceHolder?.processDue(clock.now()) }
                .onFailure { if (it is CancellationException) throw it }
                .getOrNull()
            lastRecurringFailures = recurringResult?.failures.orEmpty()
            if (token != authEpoch) {
                throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
            }
            _phase.value = AppPhase.READY
            lifecycleMonitor?.update(unlocked = true, interval = loadedSettings.autoLock)
            refreshAll()
            startBackupLoop()
        } catch (t: Throwable) {
            if (token == authEpoch) {
                lock(automaticUnlock = false)
            }
            throw t
        }
    }

    private suspend fun seedPresetsAndFirstBudget(settings: SecuritySettings) {
        val store = storeHolder.currentOrNull() ?: return
        val existingIds = store.readCategories(includeDeleted = true).map { it.id }.toSet()
        val now = clock.now()
        for (preset in LedgerPresetCategories.all) {
            if (preset.id in existingIds) continue
            val command = LedgerCommand.CreateCategory(
                CreateCategoryCommand(
                    id = preset.id,
                    name = preset.name,
                    icon = preset.icon,
                    occurredAt = now,
                    recordedAt = now,
                ),
            )
            val prepared = coordinator.prepare(
                command = command,
                idempotencyKey = "onboarding-${preset.id}",
            )
            coordinator.commit(prepared)
        }
        val firstBudget = settings.pendingFirstBudget
        if (firstBudget != null) {
            val existingBudgets = store.readBudgets(includeDeleted = true).map { it.id }.toSet()
            if ("budget-onboarding" !in existingBudgets) {
                val cmd = LedgerCommand.CreateBudget(
                    CreateBudgetCommand(
                        id = "budget-onboarding",
                        name = firstBudget.name,
                        amount = firstBudget.amount,
                        startDate = firstBudget.start,
                        endDate = firstBudget.end,
                        occurredAt = now,
                        recordedAt = now,
                    ),
                )
                val prepared = coordinator.prepare(
                    command = cmd,
                    idempotencyKey = "onboarding-first-budget",
                )
                coordinator.commit(prepared)
            }
        }
    }

    private suspend fun seedPresetsIfEmpty(store: SqlCipherLedgerStore) {
        val existing = store.readCategories(includeDeleted = true)
        if (existing.isNotEmpty()) return
        val now = clock.now()
        for (preset in LedgerPresetCategories.all) {
            val command = LedgerCommand.CreateCategory(
                CreateCategoryCommand(
                    id = preset.id,
                    name = preset.name,
                    icon = preset.icon,
                    occurredAt = now,
                    recordedAt = now,
                ),
            )
            val prepared = coordinator.prepare(
                command = command,
                idempotencyKey = "p3-seed-preset-${preset.id}",
            )
            coordinator.commit(prepared)
        }
    }

    private suspend fun bindLocalAuthorization(token: Int) {
        val store = credentialStore ?: return
        val generation = activeGeneration ?: return
        val dek = activeDek ?: return
        try {
            if (store.biometricAvailable && !store.isBiometricEnrolled(generation.id)) {
                store.bindBiometric(dek = dek, generationId = generation.id)
                if (token != authEpoch || !accessGate.isUnlocked) {
                    throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
                }
            }
            if (!_securitySettings.value.requireAuthenticationAtLaunch) {
                store.storeProtectedSecret("automatic-${generation.id}", dek)
            }
        } catch (c: CancellationException) {
            throw c
        } catch (t: Throwable) {
            if (token != authEpoch || !accessGate.isUnlocked) return
            _securityNotice.value = userMessage(t, "未能绑定生物识别，仍可使用密码和恢复密钥")
        }
    }

    private fun startBackupLoop() {
        backupLoopJob?.cancel()
        backupLoopJob = backgroundScope.launch {
            while (isActive) {
                if (_phase.value == AppPhase.READY && !maintenanceBusy) {
                    try {
                        runAutomaticBackupIfDue()
                    } catch (c: CancellationException) {
                        throw c
                    } catch (t: Throwable) {
                        if (_phase.value == AppPhase.READY) {
                            _securityNotice.value = userMessage(t, "自动备份未能完成")
                        }
                    }
                }
                delay(60_000L)
            }
        }
    }

    private suspend fun <T> runMaintenance(block: suspend () -> T): T {
        if (maintenanceBusy || !accessGate.isUnlocked) {
            throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
        }
        maintenanceBusy = true
        return try {
            block()
        } finally {
            maintenanceBusy = false
        }
    }

    private fun loadRememberedBackupPassword(): String? {
        localTestBackupPassword?.let { return it }
        val bytes = credentialStore?.loadProtectedSecret("backup-password") ?: return null
        return try {
            bytes.toString(Charsets.UTF_8).takeIf { it.isNotEmpty() }
        } finally {
            bytes.wipe()
        }
    }

    private fun resolveBackupPassword(provided: String?): String {
        if (!provided.isNullOrEmpty()) return provided
        return loadRememberedBackupPassword()
            ?: throw SecurityServiceException(SecurityServiceException.Reason.BACKUP_CREDENTIALS_REQUIRED)
    }

    private fun validateExternalDestination(target: File) {
        val managedPath = runCatching { ledgerDir.canonicalPath }.getOrElse { ledgerDir.absolutePath }
        val targetPath = runCatching { target.canonicalPath }.getOrElse { target.absolutePath }
        if (targetPath == managedPath || targetPath.startsWith("$managedPath${File.separator}")) {
            throw SecurityServiceException(SecurityServiceException.Reason.DIRECTORY_UNAVAILABLE)
        }
    }

    private fun userMessage(error: Throwable, fallback: String): String =
        when (error) {
            is SecurityServiceException -> error.reason.userMessage
            else -> LedgerUserError.from(error).message.ifBlank { fallback }
        }

    private class DelegatingLedgerStorePort : LedgerStorePort {
        @Volatile
        private var delegate: SqlCipherLedgerStore? = null

        fun currentOrNull(): SqlCipherLedgerStore? = delegate

        fun attach(store: SqlCipherLedgerStore) {
            val previous = delegate
            delegate = store
            if (previous != null && previous !== store) {
                runCatching { previous.close() }
            }
        }

        fun detachWithoutClosing() {
            delegate = null
        }

        fun detachAndClose() {
            val current = delegate
            delegate = null
            if (current != null) {
                runCatching { current.close() }
            }
        }

        private fun requireStore(): SqlCipherLedgerStore =
            delegate ?: throw LedgerCoordinatorError.DatabaseLocked

        override suspend fun currentRevision(): LedgerRevision =
            requireStore().currentRevision()

        override suspend fun readSnapshot(): LedgerSnapshot =
            requireStore().readSnapshot()

        override suspend fun readCategories(includeDeleted: Boolean): List<CategoryDefinition> =
            requireStore().readCategories(includeDeleted)

        override suspend fun readBudgets(includeDeleted: Boolean): List<Budget> =
            requireStore().readBudgets(includeDeleted)

        override suspend fun readTransactions(): List<Transaction> =
            requireStore().readTransactions()

        override suspend fun poolBalances(): List<PoolBalance> =
            requireStore().poolBalances()

        override suspend fun <T> performWrite(
            authorizedBy: LedgerWriteAuthorization,
            body: (LedgerWriteTransaction) -> T,
        ): T = requireStore().performWrite(authorizedBy, body)

        override suspend fun businessTableCounts(): Map<String, Int> =
            requireStore().businessTableCounts()

        override suspend fun postingDeltaSum(): Money =
            requireStore().postingDeltaSum()
    }
}
