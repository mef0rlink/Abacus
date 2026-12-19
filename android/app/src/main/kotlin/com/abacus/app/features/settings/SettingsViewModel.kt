package com.abacus.app.features.settings

import android.net.Uri
import com.abacus.app.composition.AppComposition
import com.abacus.app.composition.AppPhase
import com.abacus.app.composition.LedgerSession
import com.abacus.core.application.AutoLockInterval
import com.abacus.core.application.BackupFrequency
import com.abacus.core.application.BackupSummary
import com.abacus.core.application.LedgerUserError
import com.abacus.core.application.SecurityServiceException
import com.abacus.core.application.SecuritySettings
import com.abacus.core.domain.LedgerDate
import java.io.File
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class RestorePreviewState(
    val summary: BackupSummary,
    val generatedRecoveryKey: String,
    val backupPassword: String,
)

data class SettingsUiState(
    val settings: SecuritySettings = SecuritySettings(),
    val backupDirectoryName: String? = null,
    val hasBackupCredentials: Boolean = false,
    val biometricAvailable: Boolean = false,
    val biometricEnrolled: Boolean = false,
    val busy: Boolean = false,
    val statusMessage: String? = null,
    val errorMessage: String? = null,
    val restorePreview: RestorePreviewState? = null,
    val resetRecoveryKey: String? = null,
)

class SettingsViewModel(
    private val composition: AppComposition,
    private val session: LedgerSession,
) {
    private val _state = MutableStateFlow(SettingsUiState())
    val state: StateFlow<SettingsUiState> = _state.asStateFlow()

    init {
        session.registerLockCleanup {
            composition.discardRestorePreview()
            composition.setSensitiveDialogVisible(false)
            _state.value = SettingsUiState()
        }
    }

    fun load() {
        if (session.isLocked.value || composition.phase.value != AppPhase.READY) {
            _state.value = SettingsUiState()
            return
        }
        _state.value = _state.value.copy(
            settings = composition.securitySettings.value,
            backupDirectoryName = composition.backupDirectoryDisplayName,
            hasBackupCredentials = composition.hasBackupCredentials,
            biometricAvailable = composition.biometricAvailable,
            biometricEnrolled = composition.biometricUnlockAvailable,
        )
    }

    fun updateDraftSettings(transform: (SecuritySettings) -> SecuritySettings) {
        _state.value = _state.value.copy(settings = transform(_state.value.settings))
    }

    suspend fun saveLockSettings(
        requireAuthenticationAtLaunch: Boolean,
        autoLock: AutoLockInterval,
    ) {
        runAction("锁定设置已保存") {
            val updated = composition.securitySettings.value.copy(
                requireAuthenticationAtLaunch = requireAuthenticationAtLaunch,
                autoLock = autoLock,
            )
            composition.saveSecuritySettings(updated)
        }
    }

    suspend fun saveBackupSchedule(
        automaticBackup: Boolean,
        frequency: BackupFrequency,
        hour: Int,
        minute: Int,
    ) {
        runAction("备份计划已保存") {
            val updated = composition.securitySettings.value.copy(
                automaticBackup = automaticBackup,
                backupFrequency = frequency,
                backupHour = hour,
                backupMinute = minute,
            )
            composition.saveSecuritySettings(updated)
        }
    }

    suspend fun saveReminderSettings(
        dailyReminderEnabled: Boolean,
        emptyDayReminderEnabled: Boolean,
        reminderHour: Int,
        reminderMinute: Int,
        permissionGranted: Boolean = true,
    ) {
        val message = if ((dailyReminderEnabled || emptyDayReminderEnabled) && !permissionGranted) {
            "提醒时间已保存；请在系统设置中开启通知权限以接收提醒"
        } else {
            "提醒设置已保存"
        }
        runAction(message) {
            val updated = composition.securitySettings.value.copy(
                dailyReminderEnabled = dailyReminderEnabled,
                emptyDayReminderEnabled = emptyDayReminderEnabled,
                reminderHour = reminderHour,
                reminderMinute = reminderMinute,
            )
            composition.saveSecuritySettings(updated)
        }
    }

    fun showQuickEntryShortcutNotice(pinned: Boolean) {
        _state.value = _state.value.copy(
            statusMessage = if (pinned) {
                "已请求添加「记一笔」桌面快捷方式"
            } else {
                "长按桌面 Abacus 图标也可直接拖出「记一笔」快捷方式"
            },
            errorMessage = null,
        )
    }

    suspend fun enableBiometrics() {
        runAction("生物识别已启用") {
            composition.enableBiometrics()
        }
    }

    fun openResetCredentialsDialog() {
        if (session.isLocked.value) return
        val recoveryKey = composition.generateRecoveryKeyFormatted()
        composition.setSensitiveDialogVisible(true)
        _state.value = _state.value.copy(resetRecoveryKey = recoveryKey, errorMessage = null)
    }

    fun dismissResetCredentialsDialog() {
        composition.setSensitiveDialogVisible(false)
        _state.value = _state.value.copy(resetRecoveryKey = null)
    }

    suspend fun commitResetCredentials(newPassword: String, recoveryKey: String) {
        runAction("密码与恢复密钥已更新") {
            composition.resetCredentials(newPassword = newPassword, newRecoveryFormatted = recoveryKey)
            composition.setSensitiveDialogVisible(false)
            _state.value = _state.value.copy(resetRecoveryKey = null)
        }
    }

    suspend fun configureBackupDirectory(
        backupPassword: String,
        rememberPassword: Boolean,
        directoryUri: Uri? = null,
        localDirectory: File? = null,
    ) {
        runAction("备份目录与密码已设置") {
            composition.configureBackup(
                backupPassword = backupPassword,
                rememberPassword = rememberPassword,
                directoryUri = directoryUri,
                localDirectory = localDirectory,
            )
        }
    }

    suspend fun createManualBackup(
        providedPassword: String?,
        destinationUri: Uri? = null,
        destinationFile: File? = null,
    ) {
        runAction("加密备份已创建并校验") {
            composition.createManualBackup(
                providedPassword = providedPassword,
                destinationUri = destinationUri,
                destinationFile = destinationFile,
            )
        }
    }

    suspend fun prepareRestore(
        backupPassword: String,
        sourceUri: Uri? = null,
        sourceFile: File? = null,
    ) {
        runAction("已验证备份摘要") {
            val summary = composition.prepareRestore(
                backupPassword = backupPassword,
                sourceUri = sourceUri,
                sourceFile = sourceFile,
            )
            val recoveryKey = composition.generateRecoveryKeyFormatted()
            composition.setSensitiveDialogVisible(true)
            _state.value = _state.value.copy(
                restorePreview = RestorePreviewState(
                    summary = summary,
                    generatedRecoveryKey = recoveryKey,
                    backupPassword = backupPassword,
                ),
            )
        }
    }

    fun dismissRestorePreview() {
        composition.discardRestorePreview()
        composition.setSensitiveDialogVisible(false)
        _state.value = _state.value.copy(restorePreview = null)
    }

    suspend fun commitRestore(
        newApplicationPassword: String,
        recoveryKey: String,
    ) {
        val preview = _state.value.restorePreview ?: return
        runAction("恢复完成") {
            composition.commitRestore(
                backupPassword = preview.backupPassword,
                newApplicationPassword = newApplicationPassword,
                newRecoveryFormatted = recoveryKey,
            )
            composition.setSensitiveDialogVisible(false)
            _state.value = _state.value.copy(restorePreview = null)
        }
    }

    suspend fun exportCsv(
        destinationUri: Uri? = null,
        destinationFile: File? = null,
    ) {
        runAction("CSV 明文账目已导出") {
            composition.exportCsv(
                destinationUri = destinationUri,
                destinationFile = destinationFile,
            )
        }
    }

    fun defaultBackupFileName(): String {
        val today = LedgerDate.fromInstant(composition.clock.now()).iso8601
        return "Abacus-$today.abacusbackup"
    }

    fun lockNow() {
        composition.lock(automaticUnlock = false)
    }

    private suspend fun runAction(
        successMessage: String,
        block: suspend () -> Unit,
    ) {
        if (_state.value.busy) return
        _state.value = _state.value.copy(busy = true, statusMessage = null, errorMessage = null)
        try {
            block()
            if (!session.isLocked.value) {
                _state.value = _state.value.copy(
                    busy = false,
                    settings = composition.securitySettings.value,
                    backupDirectoryName = composition.backupDirectoryDisplayName,
                    hasBackupCredentials = composition.hasBackupCredentials,
                    biometricAvailable = composition.biometricAvailable,
                    biometricEnrolled = composition.biometricUnlockAvailable,
                    statusMessage = successMessage,
                    errorMessage = null,
                )
            }
        } catch (e: SecurityServiceException) {
            if (!session.isLocked.value) {
                _state.value = _state.value.copy(busy = false, errorMessage = e.reason.userMessage)
            }
        } catch (t: Throwable) {
            if (!session.isLocked.value) {
                _state.value = _state.value.copy(
                    busy = false,
                    errorMessage = LedgerUserError.from(t).message,
                )
            }
        }
    }
}
