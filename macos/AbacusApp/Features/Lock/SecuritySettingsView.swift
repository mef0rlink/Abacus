import AbacusCore
import SwiftUI

public struct SecurityRestorePreview: Identifiable {
    public let id = UUID()
    public let summary: BackupSummary
    public let recoveryKey: String
    public init(summary: BackupSummary, recoveryKey: String) { self.summary = summary; self.recoveryKey = recoveryKey }
}

@MainActor
public struct SecuritySettingsActions {
    public var load: () -> SecuritySettings
    public var directoryName: () -> String?
    public var save: (SecuritySettings) async throws -> Void
    public var enableBiometric: () async throws -> Void
    public var configureBackup: (String, Bool) async throws -> Void
    public var backup: (String) async throws -> Void
    public var prepareRestore: (String) async throws -> SecurityRestorePreview?
    public var restore: (String, String, String) async throws -> Void
    public var discardRestore: () -> Void
    public var csv: () async throws -> Void
    public var generateRecovery: () throws -> String
    public var resetCredentials: (String, String) async throws -> Void
    public var notice: () -> String?

    public init(load: @escaping () -> SecuritySettings, directoryName: @escaping () -> String?,
                save: @escaping (SecuritySettings) async throws -> Void, enableBiometric: @escaping () async throws -> Void,
                configureBackup: @escaping (String, Bool) async throws -> Void,
                backup: @escaping (String) async throws -> Void,
                prepareRestore: @escaping (String) async throws -> SecurityRestorePreview?,
                restore: @escaping (String, String, String) async throws -> Void,
                discardRestore: @escaping () -> Void, csv: @escaping () async throws -> Void,
                generateRecovery: @escaping () throws -> String,
                resetCredentials: @escaping (String, String) async throws -> Void,
                notice: @escaping () -> String?) {
        self.load = load; self.directoryName = directoryName; self.save = save
        self.enableBiometric = enableBiometric; self.configureBackup = configureBackup; self.backup = backup
        self.prepareRestore = prepareRestore; self.restore = restore; self.discardRestore = discardRestore
        self.csv = csv; self.generateRecovery = generateRecovery; self.resetCredentials = resetCredentials; self.notice = notice
    }
}

public struct SecuritySettingsView: View {
    @Environment(\.abacusTheme) private var theme
    private let actions: SecuritySettingsActions
    private let biometricAvailable: Bool
    @State private var settings = SecuritySettings()
    @State private var backupPassword = ""
    @State private var backupConfirmation = ""
    @State private var rememberPassword = true
    @State private var directoryName: String?
    @State private var restorePassword = ""
    @State private var preview: SecurityRestorePreview?
    @State private var credentialKey: String?
    @State private var busy = false
    @State private var message: String?

    public init(actions: SecuritySettingsActions, biometricAvailable: Bool) {
        self.actions = actions; self.biometricAvailable = biometricAvailable
    }

    public var body: some View {
        Form {
            Section("系统集成") {
                Toggle("登录 Mac 后自动启动", isOn: $settings.launchAtLogin)
                    .accessibilityIdentifier("settings.launchAtLogin")
                Picker("全局快速记账快捷键", selection: $settings.hotkeyChoice) {
                    ForEach(HotkeyChoice.allCases) { Text($0.title).tag($0) }
                }.accessibilityIdentifier("settings.hotkey")
                Text("关闭主窗口后，Abacus 会继续在菜单栏运行。使用菜单中的“退出 Abacus”结束应用。")
                    .foregroundStyle(.secondary)
                Button("保存系统设置") { run { try await actions.save(settings) } }
                    .accessibilityIdentifier("settings.saveSystem")
            }
            Section("本地提醒") {
                Toggle("每天固定提醒", isOn: $settings.dailyReminderEnabled)
                    .accessibilityIdentifier("settings.dailyReminder")
                Toggle("仅当天没有记账记录时提醒", isOn: $settings.emptyDayReminderEnabled)
                    .accessibilityIdentifier("settings.emptyDayReminder")
                HStack {
                    Stepper("\(settings.reminderHour) 时", value: $settings.reminderHour, in: 0...23)
                    Stepper("\(settings.reminderMinute) 分", value: $settings.reminderMinute, in: 0...59)
                }
                Text("默认 21:00。两个提醒可独立开启；应用运行或解锁时补排未来 30 天的本地通知。通知显示通用文字。")
                    .foregroundStyle(.secondary)
                Button("保存提醒设置") { run { try await actions.save(settings) } }
                    .accessibilityIdentifier("settings.saveReminders")
            }
            Section("应用锁") {
                Toggle("启动时要求认证", isOn: $settings.requireAuthenticationAtLaunch)
                    .accessibilityIdentifier("settings.launchAuthentication")
                Picker("离开应用后锁定", selection: $settings.autoLock) {
                    ForEach(AutoLockInterval.allCases) { Text($0.title).tag($0) }
                }.accessibilityIdentifier("settings.autoLock")
                Button { run { try await actions.save(settings) } } label: { Label("保存锁定设置", systemImage: "checkmark") }
                    .accessibilityIdentifier("settings.saveLock")
                if biometricAvailable {
                    Button { run { try await actions.enableBiometric() } } label: { Label("重新授权 Touch ID", systemImage: "touchid") }
                }
                Button {
                    do { credentialKey = try actions.generateRecovery() } catch { message = error.localizedDescription }
                } label: { Label("重设密码与恢复密钥", systemImage: "key") }
                if !settings.requireAuthenticationAtLaunch {
                    Text("启动时将使用本机钥匙串授权。手动锁定或系统锁屏后仍需解锁。").foregroundStyle(.secondary)
                }
            }
            Section("加密备份") {
                SecureField("专用备份密码（至少 8 个字符）", text: $backupPassword)
                    .accessibilityIdentifier("settings.backupPassword")
                SecureField("确认备份密码", text: $backupConfirmation)
                Toggle("在本机钥匙串保存备份密码", isOn: $rememberPassword)
                LabeledContent("备份目录", value: directoryName ?? "未选择")
                Button {
                    run {
                        try await actions.configureBackup(backupPassword, rememberPassword)
                        directoryName = actions.directoryName()
                        backupPassword = ""; backupConfirmation = ""
                    }
                } label: { Label("设置密码并选择目录", systemImage: "folder") }
                    .disabled(backupPassword.count < 8 || backupPassword != backupConfirmation)
                    .accessibilityIdentifier("settings.configureBackup")
                Toggle("自动备份", isOn: $settings.automaticBackup)
                Picker("频率", selection: $settings.backupFrequency) {
                    ForEach(BackupFrequency.allCases) { Text($0.title).tag($0) }
                }.disabled(!settings.automaticBackup)
                HStack {
                    Stepper("\(settings.backupHour) 时", value: $settings.backupHour, in: 0...23)
                    Stepper("\(settings.backupMinute) 分", value: $settings.backupMinute, in: 0...59)
                }.disabled(!settings.automaticBackup)
                Button { run { try await actions.save(settings) } } label: { Label("保存备份计划", systemImage: "calendar.badge.clock") }
                if let date = settings.lastBackupAt { LabeledContent("最近自动备份", value: date.formatted(date: .abbreviated, time: .shortened)) }
                Button {
                    run { try await actions.backup(backupPassword); backupPassword = ""; backupConfirmation = "" }
                } label: { Label("创建完整备份", systemImage: "externaldrive.badge.plus") }
                    .accessibilityIdentifier("settings.createBackup")
                Text("保留最近 7 个每日备份和 4 个每周备份。目录离线或账本锁定时，下次解锁后补执行。").foregroundStyle(.secondary)
            }
            Section("恢复") {
                SecureField("所选备份的密码", text: $restorePassword)
                    .accessibilityIdentifier("settings.restorePassword")
                Button {
                    run { preview = try await actions.prepareRestore(restorePassword) }
                } label: { Label("选择备份并查看摘要", systemImage: "arrow.counterclockwise") }
                    .disabled(restorePassword.isEmpty).accessibilityIdentifier("settings.prepareRestore")
                Text("恢复将替换当前数据，并先创建安全备份。恢复后使用新设置的应用密码和恢复密钥，Touch ID 重新授权。").foregroundStyle(.secondary)
            }
            Section("CSV") {
                Button { run { try await actions.csv() } } label: { Label("导出账目 CSV", systemImage: "square.and.arrow.up") }
                    .accessibilityIdentifier("settings.exportCSV")
                Text("CSV 是明文文件，仅供查看账目，不能用于恢复。").foregroundStyle(.secondary)
            }
            #if DEBUG
            Section("开发诊断") { DeveloperDiagnosticsToggle() }
            #endif
            if busy { ProgressView().controlSize(.small) }
            if let message { Text(message).accessibilityIdentifier("settings.status") }
            if let notice = actions.notice(), notice != message {
                Text(notice).accessibilityIdentifier("settings.notice")
            }
        }
        .formStyle(.grouped).disabled(busy)
        .scrollContentBackground(.hidden).background(theme.background)
        .foregroundStyle(theme.primaryText).tint(theme.accent)
        .task { settings = actions.load(); directoryName = actions.directoryName() }
        .sheet(item: $preview, onDismiss: { actions.discardRestore(); restorePassword = "" }) { value in
            CredentialConfirmationSheet(recoveryKey: value.recoveryKey, summary: value.summary) { password, recovery in
                try await actions.restore(restorePassword, password, recovery)
                preview = nil
            }
        }
        .sheet(isPresented: Binding(get: { credentialKey != nil }, set: { if !$0 { credentialKey = nil } })) {
            if let credentialKey {
                CredentialConfirmationSheet(recoveryKey: credentialKey, summary: nil) { password, recovery in
                    try await actions.resetCredentials(password, recovery)
                    self.credentialKey = nil
                }
            }
        }
        .onDisappear {
            backupPassword = ""; backupConfirmation = ""; restorePassword = ""; credentialKey = nil; preview = nil
            actions.discardRestore()
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("settings.root")
    }

    private func run(_ work: @escaping @MainActor () async throws -> Void) {
        guard !busy else { return }
        busy = true; message = nil
        Task { @MainActor in
            do { try await work(); settings = actions.load(); message = "已完成" }
            catch { message = error.localizedDescription }
            busy = false
        }
    }
}

#if DEBUG
private struct DeveloperDiagnosticsToggle: View {
    @AppStorage("abacus.developerDiagnostics") private var enabled = false
    var body: some View {
        Toggle("显示布局与动效状态", isOn: $enabled).accessibilityIdentifier("settings.diagnostics")
    }
}
#endif

private struct CredentialConfirmationSheet: View {
    @Environment(\.dismiss) private var dismiss
    let recoveryKey: String
    let summary: BackupSummary?
    let onConfirm: (String, String) async throws -> Void
    @State private var password = ""
    @State private var confirmation = ""
    @State private var confirmed = false
    @State private var busy = false
    @State private var errorMessage: String?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Text(summary == nil ? "重设解锁凭证" : "恢复备份").font(.title2)
                if let summary {
                    LabeledContent("备份时间", value: summary.createdAt.formatted(date: .abbreviated, time: .shortened))
                    LabeledContent("账目", value: "\(summary.transactionCount) 笔")
                    LabeledContent("预算", value: "\(summary.budgetCount) 个")
                    Text("当前数据将被替换；执行前会保留加密安全备份。").foregroundStyle(.secondary)
                }
                SecureField("新的应用密码（至少 8 个字符）", text: $password)
                SecureField("确认密码", text: $confirmation)
                RecoveryKeyConfirmation(key: recoveryKey, confirmed: $confirmed)
                if let errorMessage { Text(errorMessage).foregroundStyle(.red) }
                HStack {
                    Button("取消") { dismiss() }.disabled(busy)
                    Spacer()
                    Button {
                        busy = true
                        let entered = password
                        Task {
                            do { try await onConfirm(entered, recoveryKey); dismiss() }
                            catch { errorMessage = error.localizedDescription }
                            password = ""; confirmation = ""; busy = false
                        }
                    } label: {
                        if busy { ProgressView().controlSize(.small) }
                        else { Label(summary == nil ? "保存新凭证" : "恢复并替换", systemImage: summary == nil ? "key" : "arrow.counterclockwise") }
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(password.count < 8 || password != confirmation || !confirmed || busy)
                    .accessibilityIdentifier("security.confirmCredentials")
                }
            }.padding(24).textFieldStyle(.roundedBorder)
        }.frame(width: 500, height: 600)
            .interactiveDismissDisabled(busy)
            .onDisappear { password = ""; confirmation = ""; confirmed = false }
    }
}
