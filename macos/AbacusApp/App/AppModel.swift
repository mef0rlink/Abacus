import AbacusCore
import AppKit
import UniformTypeIdentifiers
import Foundation
import Observation
import SwiftUI

/// The app-level composition and lifecycle model.
///
/// It owns the `AppComposition`, the `LedgerSession` generation and the theme
/// store, and drives the minimal create/unlock/lock flow. No production password
/// or DEK is hard-coded.
@MainActor
@Observable
final class AppModel {
    enum Phase: Equatable {
        case starting
        case failed(String)
        case needsSetup
        case needsSecurityUpgrade
        case locked
        case ready
        case restoring
    }

    private(set) var phase: Phase = .starting
    private(set) var services: LedgerServices?
    private(set) var authError: String?
    private(set) var securitySettings = SecuritySettings()
    private(set) var securityNotice: String?
    private(set) var systemNotice: String?
    private(set) var systemEntry: QuickEntryViewModel?
    private(set) var recurringService: RecurringService?
    let unlockFlow = UnlockFlow()
    #if DEBUG
    private(set) var systemProbeStatus = ""
    var systemProbeEnabled: Bool {
        options.useFixture && ProcessInfo.processInfo.environment["ABACUS_P7_SYSTEM_PROBE"] == "1"
    }
    #endif

    let session = LedgerSession()
    let theme = ThemeStore(onSelection: ApplicationIcon.apply)

    private let options: AppLaunchOptions
    private let composition: AppComposition
    @ObservationIgnored private var lifecycle: AppLifecycleMonitor?
    @ObservationIgnored private var backupTask: Task<Void, Never>?
    @ObservationIgnored private var bootstrapped = false
    @ObservationIgnored private var authenticationAttempt = 0
    @ObservationIgnored private var maintenanceBusy = false
    @ObservationIgnored private let hotkey = GlobalHotkey()
    @ObservationIgnored private var reminderScheduler: ReminderScheduler?
    @ObservationIgnored private var reminderTask: Task<Void, Never>?
    @ObservationIgnored private var quickEntryWindow: NSWindow?
    @ObservationIgnored private var quickEntryWindowDelegate: QuickEntryWindowDelegate?
    @ObservationIgnored private var requestedOccurrence: (ruleID: String, date: LocalDate)?
    @ObservationIgnored private var systemEntryEpoch = 0

    init(options: AppLaunchOptions = .current()) {
        self.options = options
        var paths: LedgerPaths = options.useFixture ? .isolatedFixture() : .production()
        #if DEBUG
        if options.useFixture, options.fixtureMode == .p6Security,
           let value = ProcessInfo.processInfo.environment["ABACUS_P6_FIXTURE_ROOT"],
           value.hasPrefix("/tmp/abacus-p6-ui-"), !value.contains("..") {
            paths = LedgerPaths(root: URL(fileURLWithPath: value))
        }
        #endif
        let clock: any LedgerClock = options.useFixture
            ? FixedLedgerClock(fixedNow: FixtureContract.fixedNow ?? Date())
            : SystemLedgerClock()
        let fixtureMode: AppLaunchOptions.FixtureMode? = options.useFixture ? options.fixtureMode : nil
        self.composition = AppComposition(paths: paths, clock: clock, fixtureMode: fixtureMode)

        if options.resetDefaults {
            UserDefaults.standard.removeObject(forKey: ThemeStore.storageKey)
            theme.select(.systemNative)
            UserDefaults.standard.removeObject(forKey: "abacus.developerDiagnostics")
        }
        #if DEBUG
        if options.useFixture, ProcessInfo.processInfo.environment["ABACUS_P7_DIAGNOSTICS"] == "1" {
            UserDefaults.standard.set(true, forKey: "abacus.developerDiagnostics")
        }
        #endif
    }

    var windowWidth: Double {
        options.windowWidth ?? 1440
    }

    var windowHeight: Double {
        options.windowHeight ?? 900
    }

    #if DEBUG
    /// Whether this launch is the DEBUG UI-test fixture. Read-only; the app
    /// entry point uses it to present the fixture window deterministically
    /// instead of letting macOS window-state restoration decide.
    var isFixtureLaunch: Bool {
        options.useFixture
    }

    /// The exact window *frame* requested through `ABACUS_WINDOW_SIZE`, or `nil`
    /// when no fixture is active. Fixture UI tests assert this frame before
    /// capturing a screenshot, so it is applied to the real `NSWindow`.
    var fixtureWindowSize: CGSize? {
        guard options.useFixture,
              let width = options.windowWidth,
              let height = options.windowHeight
        else { return nil }
        return CGSize(width: width, height: height)
    }
    #endif

    /// A `now` closure backed by the resolved clock (fixed for the fixture).
    var clockNow: @MainActor () -> Date {
        let clock = composition.clock
        return { clock.now }
    }

    func bootstrap() async {
        guard !bootstrapped else { return }
        bootstrapped = true
        hotkey.onPress = { [weak self] in self?.openQuickEntry() }
        systemNotice = hotkey.configure(.optionCommandK)
        var enableScheduler = !options.useFixture
        #if DEBUG
        enableScheduler = enableScheduler || systemProbeEnabled
        #endif
        if enableScheduler {
            let scheduler = ReminderScheduler()
            scheduler.delegate.onOpen = { [weak self] ruleID, date in
                self?.openQuickEntry(ruleID: ruleID, date: date.flatMap(LocalDate.init(iso8601:)))
            }
            reminderScheduler = scheduler
        }
        #if DEBUG
        if options.useFixture, options.fixtureMode != .p6Security {
            do {
                try await composition.createLedger(passphrase: "")
                services = composition.services
                recurringService = services.map { RecurringService(database: $0.database, access: composition.access, writer: $0.coordinator) }
                session.markUnlocked()
                phase = .ready
            } catch {
                phase = .failed(LedgerUserError(error).message)
            }
            return
        }
        #endif
        lifecycle = AppLifecycleMonitor { [weak self] in self?.lock(automaticUnlock: true) }
        lifecycle?.start()
        if !composition.hasExistingLedger { phase = .needsSetup; return }
        if composition.requiresSecurityUpgrade { phase = .needsSecurityUpgrade; return }
        do {
            if try await composition.unlockAtLaunchIfAuthorized() { authenticationCompleted(); return }
        } catch { authError = "本机授权不可用，请使用密码或恢复密钥" }
        phase = .locked
    }

    var biometricAvailable: Bool { composition.biometricAvailable }
    var biometricUnlockAvailable: Bool { composition.biometricUnlockAvailable }

    func makeRecoveryKey() throws -> String { try RecoveryKey().formatted }

    func createLedger(password: String, recovery: String, legacyPassword: String?, initialSettings: SecuritySettings) async {
        authError = nil
        authenticationAttempt += 1
        let attempt = authenticationAttempt
        do {
            try await composition.createLedger(password: password, recovery: RecoveryKey(formatted: recovery),
                                                legacyPassword: legacyPassword, initialSettings: initialSettings)
            guard attempt == authenticationAttempt else { return }
            authenticationCompleted()
        } catch {
            guard attempt == authenticationAttempt else { return }
            authError = (error as? SecurityServiceError)?.errorDescription ?? LedgerUserError(error).message
            if composition.hasExistingLedger { phase = composition.requiresSecurityUpgrade ? .needsSecurityUpgrade : .locked }
        }
    }

    func unlock(passphrase: String) async {
        usePasswordUnlock()
        await authenticate { try await self.composition.unlock(passphrase: passphrase) }
    }

    func unlock(recovery: String) async {
        usePasswordUnlock()
        await authenticate { try await self.composition.unlock(recovery: recovery) }
    }

    func unlockWithBiometrics() async -> BiometricUnlockResult {
        authError = nil
        authenticationAttempt += 1
        let attempt = authenticationAttempt
        do {
            try await composition.unlockWithBiometrics()
            guard attempt == authenticationAttempt else { return .usePassword }
            authenticationCompleted()
            return .unlocked
        } catch {
            guard attempt == authenticationAttempt else { return .usePassword }
            authError = (error as? SecurityServiceError)?.errorDescription ?? "请使用应用密码解锁"
            phase = .locked
            if let error = error as? SecurityServiceError, case .biometricAuthenticationFailed = error {
                return .authenticationFailed
            }
            return .usePassword
        }
    }

    private func authenticate(_ work: () async throws -> Void) async {
        authError = nil
        authenticationAttempt += 1
        let attempt = authenticationAttempt
        do {
            try await work()
            guard attempt == authenticationAttempt else { return }
            authenticationCompleted()
        } catch {
            guard attempt == authenticationAttempt else { return }
            authError = (error as? SecurityServiceError)?.errorDescription ?? "凭证不正确或账本无法打开"
            phase = .locked
        }
    }

    private func authenticationCompleted() {
        services = composition.services
        recurringService = services.map { RecurringService(database: $0.database, access: composition.access, writer: $0.coordinator) }
        securitySettings = composition.settings
        if !options.useFixture { securitySettings.launchAtLogin = LoginItemService.isRegistered }
        securityNotice = composition.authorizationNotice
        if let storedTheme = ThemeID(rawValue: securitySettings.appearanceTheme) { theme.select(storedTheme) }
        session.markUnlocked()
        phase = .ready
        lifecycle?.update(unlocked: true, interval: securitySettings.autoLock)
        startBackupLoop()
        systemNotice = hotkey.configure(securitySettings.hotkeyChoice) ?? LoginItemService.notice
        ledgerDidChange()
    }

    func usePasswordUnlock() {
        guard phase == .locked else { return }
        authenticationAttempt += 1
        composition.lock()
        authError = nil
        unlockFlow.usePassword()
    }

    func prepareUnlockForPresentation() {
        guard phase == .locked else { return }
        unlockFlow.prepareForUserPresentation()
    }

    func lock(automaticUnlock: Bool = false) {
        authenticationAttempt += 1
        // Lifecycle locks arm Touch ID for the next foreground lock window.
        // A manual lock waits until the user presents a window again.
        unlockFlow.reset(automatic: automaticUnlock)
        backupTask?.cancel()
        backupTask = nil
        reminderTask?.cancel()
        reminderScheduler?.invalidateRefresh()
        systemEntry?.resetForLock()
        systemEntry = nil
        lifecycle?.update(unlocked: false, interval: securitySettings.autoLock)
        session.lock()
        composition.lock()
        services = nil
        recurringService = nil
        authError = nil
        securitySettings = SecuritySettings()
        securityNotice = nil
        phase = composition.hasExistingLedger ? (composition.requiresSecurityUpgrade ? .needsSecurityUpgrade : .locked) : .needsSetup
    }

    func persistAppearance() async {
        guard phase == .ready, !maintenanceBusy else { return }
        var updated = securitySettings
        updated.appearanceTheme = theme.theme.rawValue
        do { try await saveSettings(updated) } catch { securityNotice = error.localizedDescription }
    }

    var securityActions: SecuritySettingsActions {
        SecuritySettingsActions(
            load: { self.securitySettings }, directoryName: { self.composition.backupDirectoryName },
            save: { settings in try await self.performMaintenance { try await self.saveSettings(settings) } },
            enableBiometric: { try await self.composition.enableBiometrics() },
            configureBackup: { password, remember in
                try await self.performMaintenance {
                    let panel = NSOpenPanel()
                    panel.canChooseDirectories = true; panel.canChooseFiles = false; panel.allowsMultipleSelection = false
                    panel.prompt = "选择备份目录"
                    guard await self.present(panel) == .OK, let directory = panel.url else { return }
                    try self.composition.configureBackup(password: password, rememberPassword: remember, directory: directory)
                    if !remember, self.securitySettings.automaticBackup {
                        var updated = self.securitySettings; updated.automaticBackup = false
                        try await self.saveSettings(updated)
                    }
                }
            },
            backup: { password in
                try await self.performMaintenance {
                    let panel = NSSavePanel()
                    panel.nameFieldStringValue = "Abacus-\(try LocalDate(date: self.composition.clock.now).iso8601).abacusbackup"
                    panel.allowedContentTypes = [UTType(filenameExtension: "abacusbackup") ?? .data]
                    panel.message = "使用专用备份密码加密，备份文件可在其他 Mac 上恢复。"
                    guard await self.present(panel) == .OK, let url = panel.url else { return }
                    let scoped = url.startAccessingSecurityScopedResource()
                    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                    try await self.saveSettings(self.securitySettings)
                    _ = try await self.composition.createBackup(password: password, destination: url)
                }
            },
            prepareRestore: { password in
                try await self.performMaintenance {
                    let panel = NSOpenPanel()
                    panel.canChooseDirectories = false; panel.allowsMultipleSelection = false
                    panel.allowedContentTypes = [UTType(filenameExtension: "abacusbackup") ?? .data]
                    panel.prompt = "查看备份摘要"
                    guard await self.present(panel) == .OK, let url = panel.url else { return nil }
                    let scoped = url.startAccessingSecurityScopedResource()
                    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                    let summary = try await self.composition.prepareRestore(file: url, password: password)
                    return SecurityRestorePreview(summary: summary, recoveryKey: try self.makeRecoveryKey())
                }
            },
            restore: { backupPassword, appPassword, recovery in
                try await self.performMaintenance {
                    self.session.lock()
                    self.services = nil
                    self.phase = .restoring
                    do {
                        try await self.composition.restore(backupPassword: backupPassword, applicationPassword: appPassword,
                                                           recovery: RecoveryKey(formatted: recovery))
                        self.authenticationCompleted()
                    } catch { self.lock(); throw error }
                }
            },
            discardRestore: { self.composition.discardRestorePreview() },
            csv: {
                try await self.performMaintenance {
                    let panel = NSSavePanel()
                    panel.nameFieldStringValue = "Abacus.csv"
                    panel.allowedContentTypes = [.commaSeparatedText]
                    panel.message = "CSV 是明文账目文件，不能用于恢复。请确认保存位置。"
                    guard await self.present(panel) == .OK, let url = panel.url else { return }
                    let scoped = url.startAccessingSecurityScopedResource()
                    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                    try await self.composition.exportCSV(to: url)
                }
            },
            generateRecovery: { try self.makeRecoveryKey() },
            resetCredentials: { password, recovery in
                try await self.performMaintenance {
                    try await self.composition.resetCredentials(password: password, recovery: RecoveryKey(formatted: recovery))
                }
            }, notice: {
                let message = [self.securityNotice, self.systemNotice].compactMap { $0 }.joined(separator: "\n")
                return message.isEmpty ? nil : message
            }
        )
    }

    private func saveSettings(_ settings: SecuritySettings) async throws {
        var updated = settings
        updated.appearanceTheme = theme.theme.rawValue
        if !options.useFixture, updated.launchAtLogin != securitySettings.launchAtLogin {
            try LoginItemService.setEnabled(updated.launchAtLogin)
        }
        do { try await composition.saveSettings(updated) }
        catch {
            if !options.useFixture, updated.launchAtLogin != securitySettings.launchAtLogin {
                try? LoginItemService.setEnabled(securitySettings.launchAtLogin)
            }
            throw error
        }
        securitySettings = composition.settings
        lifecycle?.update(unlocked: composition.access.isUnlocked, interval: securitySettings.autoLock)
        systemNotice = hotkey.configure(updated.hotkeyChoice) ?? LoginItemService.notice
        ledgerDidChange()
    }

    #if DEBUG
    /// Explicit isolated acceptance harness. Absent from Release; no transaction
    /// is written here, and the login registration is restored immediately.
    func runSystemProbe() async {
        guard systemProbeEnabled, phase == .ready, let recurring = recurringService,
              let reminderScheduler else { return }
        do {
            let originalLogin = LoginItemService.isRegistered
            do {
                try LoginItemService.setEnabled(true)
                let registered = LoginItemService.isRegistered
                try LoginItemService.setEnabled(originalLogin)
                systemProbeStatus = "loginRegistered=\(registered) loginRestored=\(LoginItemService.isRegistered == originalLogin)"
            } catch {
                try? LoginItemService.setEnabled(originalLogin)
                systemProbeStatus = "loginError=\(error.localizedDescription)"
            }
            let date = try LocalDate(date: composition.clock.now)
            let rule = RecurringTemplate(id: "p7-notification-probe", name: "通知验收", amount: Money(cents: 100),
                                         cadence: .monthly, startDate: date)
            try await recurring.save(rule)
            try await reminderScheduler.refresh([LocalReminderRequest(id: LocalReminderPlanner.prefix + "notification-probe",
                kind: .recurring, fireAt: Date().addingTimeInterval(10), ruleID: rule.id, dueDate: date)])
            systemProbeStatus += " notificationScheduled=true"
        } catch { systemProbeStatus += " notificationError=\(error.localizedDescription)" }
    }
    #endif

    /// Metadata and queries are read only while unlocked. Generic, already
    /// scheduled system notifications may remain visible after lock.
    func ledgerDidChange() {
        guard phase == .ready, !maintenanceBusy else { return }
        reminderTask?.cancel()
        let generation = session.generation
        reminderTask = Task { [weak self] in
            guard let self, self.phase == .ready, let services = self.services,
                  let recurring = self.recurringService else { return }
            do {
                let processed = try await recurring.processDue(now: self.composition.clock.now)
                guard !Task.isCancelled, generation == self.session.generation, self.phase == .ready else { return }
                if !processed.transactionIDs.isEmpty {
                    NotificationCenter.default.post(name: .abacusLedgerCommitted, object: nil)
                }
                let rules = try await recurring.rules()
                let confirmed = try await recurring.confirmedOccurrenceIDs()
                let entries = try await services.query.ledgerEntries()
                guard !Task.isCancelled, generation == self.session.generation, self.phase == .ready else { return }
                let requests = try LocalReminderPlanner.requests(settings: self.securitySettings,
                    recordedDates: Set(entries.map(\.accountingDate)), rules: rules, confirmedIDs: confirmed,
                    now: self.composition.clock.now)
                try await self.reminderScheduler?.refresh(requests)
            } catch is CancellationError { }
            catch {
                if generation == self.session.generation, self.phase == .ready { self.systemNotice = error.localizedDescription }
            }
        }
    }

    func openQuickEntry(ruleID: String? = nil, date: LocalDate? = nil) {
        prepareUnlockForPresentation()
        if let window = quickEntryWindow, window.isVisible {
            window.makeKeyAndOrderFront(nil); NSApp.activate(ignoringOtherApps: true)
            return
        }
        if let ruleID, let date { requestedOccurrence = (ruleID, date) }
        else { requestedOccurrence = nil }
        systemEntry = nil
        let host = NSHostingController(rootView: SystemQuickEntryHost(model: self))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 520, height: 620),
                              styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: false)
        window.title = "Abacus 快速记账"
        window.identifier = NSUserInterfaceItemIdentifier("abacus.quickEntryWindow")
        window.contentViewController = host
        window.isReleasedWhenClosed = false; window.isRestorable = false
        window.minSize = NSSize(width: 480, height: 520)
        let delegate = QuickEntryWindowDelegate { [weak self] in self?.clearSystemEntry() }
        quickEntryWindowDelegate = delegate; window.delegate = delegate
        quickEntryWindow = window
        window.center(); window.makeKeyAndOrderFront(nil); NSApp.activate(ignoringOtherApps: true)
    }

    func closeQuickEntry() { quickEntryWindow?.close(); clearSystemEntry() }

    private func clearSystemEntry() {
        systemEntryEpoch += 1
        systemEntry?.resetForLock(); systemEntry = nil
        requestedOccurrence = nil
        quickEntryWindow?.contentViewController = nil
        quickEntryWindow = nil; quickEntryWindowDelegate = nil
    }

    func loadSystemEntry() async {
        guard phase == .ready, systemEntry == nil,
              let services, let recurring = recurringService else { return }
        let entryEpoch = systemEntryEpoch
        let generation = session.generation
        let occurrence = requestedOccurrence
        let entry = QuickEntryViewModel(queries: services.query, writer: services.coordinator, session: session, now: clockNow)
        if let occurrence {
            do {
                let draft = try await recurring.draft(ruleID: occurrence.ruleID, on: occurrence.date)
                guard !Task.isCancelled, entryEpoch == systemEntryEpoch,
                      generation == session.generation, phase == .ready, quickEntryWindow != nil else { return }
                guard let draft else {
                    systemNotice = "这项周期账目已入账或规则已移除"; closeQuickEntry(); return
                }
                entry.startRecurring(draft, occurrenceID: "recurring-\(occurrence.ruleID)-\(occurrence.date.iso8601)")
            } catch {
                if entryEpoch == systemEntryEpoch { systemNotice = error.localizedDescription; closeQuickEntry() }
                return
            }
        }
        entry.onSaved = { [weak self, weak entry] in
            let transactionID = entry?.lastCommit?.createdTransactionIDs.first
            Task {
                if let occurrence, let transactionID {
                    try? await recurring.confirm(ruleID: occurrence.ruleID, on: occurrence.date, transactionID: transactionID)
                }
                self?.ledgerDidChange()
                NotificationCenter.default.post(name: .abacusLedgerCommitted, object: nil)
            }
        }
        session.registerLockCleanup { [weak entry] in entry?.resetForLock() }
        systemEntry = entry
    }

    private func performMaintenance<T>(_ work: () async throws -> T) async throws -> T {
        guard !maintenanceBusy, composition.access.isUnlocked else { throw SecurityServiceError.operationCancelled }
        maintenanceBusy = true
        defer { maintenanceBusy = false; ledgerDidChange() }
        return try await work()
    }

    private func present(_ panel: NSSavePanel) async -> NSApplication.ModalResponse {
        await withCheckedContinuation { continuation in panel.begin { continuation.resume(returning: $0) } }
    }

    private func startBackupLoop() {
        backupTask?.cancel()
        backupTask = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                guard let self, self.phase == .ready else { return }
                if !self.maintenanceBusy {
                    do {
                        try await self.performMaintenance { try await self.composition.runAutomaticBackupIfDue() }
                        self.securitySettings = self.composition.settings
                    } catch {
                        if self.phase == .ready { self.securityNotice = error.localizedDescription }
                    }
                }
                do { try await Task.sleep(for: .seconds(60)) } catch { return }
            }
        }
    }
}

@MainActor
private final class QuickEntryWindowDelegate: NSObject, NSWindowDelegate {
    let onClose: () -> Void
    init(onClose: @escaping () -> Void) { self.onClose = onClose }
    func windowWillClose(_ notification: Notification) { onClose() }
}
