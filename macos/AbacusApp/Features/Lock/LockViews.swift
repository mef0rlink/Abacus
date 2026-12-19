import AbacusCore
import AppKit
import SwiftUI
import Observation

public enum BiometricUnlockResult: Sendable {
    case unlocked, authenticationFailed, usePassword
}

/// One flow shared by the main and quick-entry windows. macOS owns the scans
/// within a request; only completed authentication failures are counted here.
@MainActor @Observable
public final class UnlockFlow {
    public private(set) var showsPassword = false
    public private(set) var isAuthenticating = false
    public private(set) var failedRequests = 0
    private var automaticRequestPending = true
    private var waitsForUserPresentation = false
    private var epoch = 0
    public var requestID: Int { epoch }

    public init() {}

    public func reset(automatic: Bool) {
        epoch += 1
        automaticRequestPending = automatic
        waitsForUserPresentation = !automatic
        showsPassword = !automatic
        isAuthenticating = false
        failedRequests = 0
    }

    public func usePassword() {
        epoch += 1
        automaticRequestPending = false
        waitsForUserPresentation = false
        showsPassword = true
        isAuthenticating = false
    }

    public func prepareForUserPresentation() {
        guard waitsForUserPresentation else { return }
        reset(automatic: true)
    }

    public func startAutomatically(available: Bool, isPresented: Bool = true,
                                   authenticate: () async -> BiometricUnlockResult) async {
        guard isPresented, automaticRequestPending else { return }
        automaticRequestPending = false
        await requestBiometrics(available: available, authenticate: authenticate)
    }

    public func requestBiometrics(available: Bool, authenticate: () async -> BiometricUnlockResult) async {
        guard !isAuthenticating else { return }
        automaticRequestPending = false
        waitsForUserPresentation = false
        guard available else { showsPassword = true; return }
        let token = epoch
        showsPassword = false
        isAuthenticating = true
        failedRequests = 0
        defer {
            if token == epoch {
                isAuthenticating = false
                if Task.isCancelled { showsPassword = true }
            }
        }
        for _ in 0..<3 {
            guard token == epoch, !Task.isCancelled else { return }
            let result = await authenticate()
            guard token == epoch, !Task.isCancelled else { return }
            switch result {
            case .unlocked: return
            case .usePassword: showsPassword = true; return
            case .authenticationFailed: failedRequests += 1
            }
        }
        showsPassword = true
    }
}

public struct RecoveryKeyConfirmation: View {
    public let key: String
    @Binding public var confirmed: Bool

    public init(key: String, confirmed: Binding<Bool>) { self.key = key; _confirmed = confirmed }

    public var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("恢复密钥").font(.headline)
            Text(key).font(.system(.body, design: .monospaced))
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("security.recoveryKey")
            Text("请保存在安全的位置。忘记密码或 Touch ID 失效时，可用它解锁；此密钥仅由你保管。")
                .foregroundStyle(.secondary)
            Toggle("我已保存恢复密钥", isOn: $confirmed)
                .accessibilityIdentifier("security.recoveryConfirmed")
        }
    }
}

public struct SetupView: View {
    @Environment(\.abacusTheme) private var theme
    @Environment(\.abacusMotion) private var motion
    private let errorMessage: String?
    private let isUpgrade: Bool
    private let biometricAvailable: Bool
    private let makeRecoveryKey: () throws -> String
    private let onCreate: (String, String, String?, SecuritySettings) async -> Void
    private let onThemeSelected: (ThemeID) -> Void
    private enum Step: Int, CaseIterable { case welcome, password, touchID, recovery, preferences, budget, finish }
    @State private var step: Step = .welcome
    @State private var password = ""
    @State private var confirmation = ""
    @State private var currentPassword = ""
    @State private var recoveryKey = ""
    @State private var confirmed = false
    @State private var isWorking = false
    @State private var localError: String?
    @State private var selectedTheme: ThemeID = .systemNative
    @State private var reminderEnabled = false
    @State private var reminderHour = 21
    @State private var createFirstBudget = false
    @State private var budgetName = ""
    @State private var budgetAmount = ""
    @State private var budgetStart = Date()
    @State private var budgetEnd = Date()

    public init(errorMessage: String?, isUpgrade: Bool = false, biometricAvailable: Bool = false,
                makeRecoveryKey: @escaping () throws -> String,
                onThemeSelected: @escaping (ThemeID) -> Void = { _ in },
                onCreate: @escaping (String, String, String?, SecuritySettings) async -> Void) {
        self.errorMessage = errorMessage
        self.isUpgrade = isUpgrade
        self.makeRecoveryKey = makeRecoveryKey
        self.onCreate = onCreate
        self.biometricAvailable = biometricAvailable
        self.onThemeSelected = onThemeSelected
    }

    private var budget: FirstBudgetSetup? {
        guard createFirstBudget, let amount = Money(decimalString: budgetAmount), amount.isPositive,
              !budgetName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let start = try? LocalDate(date: budgetStart), let end = try? LocalDate(date: budgetEnd), start <= end else { return nil }
        return FirstBudgetSetup(name: budgetName.trimmingCharacters(in: .whitespacesAndNewlines), amount: amount, start: start, end: end)
    }

    private var validPassword: Bool { password.count >= 8 && password == confirmation && (!isUpgrade || !currentPassword.isEmpty) }
    private var canAdvance: Bool {
        switch step {
        case .password: validPassword
        case .recovery: confirmed && !recoveryKey.isEmpty
        case .budget: !createFirstBudget || budget != nil
        case .finish: validPassword && confirmed && !recoveryKey.isEmpty && (!createFirstBudget || budget != nil)
        default: true
        }
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                Label("Abacus", systemImage: "lock.shield").font(theme.typography.pageTitle)
                Text("\(step.rawValue + 1) / \(Step.allCases.count)").font(.caption).foregroundStyle(.secondary)
                switch step {
                case .welcome:
                    Text(isUpgrade ? "完善账本保护" : "欢迎使用 Abacus").font(.title2)
                    Text("账本保存在这台 Mac 上，无需联网。")
                case .password:
                    Text("设置应用密码").font(.title2)
                    if isUpgrade {
                        SecureField("现有账本密码", text: $currentPassword).accessibilityIdentifier("setup.currentPassword")
                    }
                    VStack(alignment: .leading, spacing: 12) {
                        SecureField(isUpgrade ? "新密码（至少 8 个字符）" : "密码（至少 8 个字符）", text: $password)
                            .accessibilityIdentifier("setup.password")
                        SecureField("确认密码", text: $confirmation).accessibilityIdentifier("setup.confirm")
                        if !confirmation.isEmpty, confirmation != password {
                            Text("两次输入的密码不一致").foregroundStyle(theme.expense)
                        }
                    }
                case .touchID:
                    Label("Touch ID", systemImage: "touchid").font(.title2)
                    Text(biometricAvailable ? "完成设置时将请求指纹授权。应用密码和恢复密钥仍可独立解锁。" : "此设备当前无法使用 Touch ID，可使用应用密码和恢复密钥解锁。")
                case .recovery:
                    RecoveryKeyConfirmation(key: recoveryKey, confirmed: $confirmed)
                case .preferences:
                    Text("外观与提醒偏好").font(.title2)
                    Picker("主题", selection: $selectedTheme) {
                        ForEach(ThemeID.allCases) { Text($0.displayName).tag($0) }
                    }
                    .accessibilityIdentifier("setup.theme")
                    Toggle("每日记账提醒", isOn: $reminderEnabled)
                    if reminderEnabled {
                        Stepper("每天 \(reminderHour):00", value: $reminderHour, in: 0...23)
                        Text("完成设置后请求系统通知权限。").foregroundStyle(.secondary)
                    }
                case .budget:
                    Text("第一个预算").font(.title2)
                    Toggle("创建预算", isOn: $createFirstBudget)
                    if createFirstBudget {
                        TextField("预算名称", text: $budgetName)
                        TextField("金额（元）", text: $budgetAmount)
                        DatePicker("开始日期", selection: $budgetStart, displayedComponents: .date)
                        DatePicker("结束日期", selection: $budgetEnd, displayedComponents: .date)
                    }
                case .finish:
                    Text("准备打开账本").font(.title2)
                    LabeledContent("主题", value: selectedTheme.displayName)
                    LabeledContent("恢复密钥", value: confirmed ? "已确认保存" : "尚未确认")
                    if let budget { LabeledContent("第一个预算", value: budget.name) }
                }
                if let error = localError ?? errorMessage {
                    Text(error).foregroundStyle(theme.expense).accessibilityIdentifier("setup.error")
                }
                HStack {
                    Button {
                        step = Step(rawValue: step.rawValue - 1) ?? .welcome
                    } label: { Image(systemName: "arrow.left") }
                    .help("上一步").disabled(step == .welcome || isWorking)
                    .accessibilityLabel("上一步").accessibilityIdentifier("setup.back")
                    Spacer()
                    if step == .finish {
                        Button(action: submit) {
                            if isWorking { ProgressView().controlSize(.small) }
                            else { Label(isUpgrade ? "保存并打开账本" : "创建账本", systemImage: "checkmark.shield") }
                        }
                        .buttonStyle(.borderedProminent).disabled(!canAdvance || isWorking)
                        .accessibilityIdentifier("setup.create")
                        .keyboardShortcut(.defaultAction)
                    } else {
                        Button {
                            step = isUpgrade && step == .preferences ? .finish : (Step(rawValue: step.rawValue + 1) ?? .finish)
                        } label: { Label("继续", systemImage: "arrow.right") }
                        .buttonStyle(.borderedProminent).disabled(!canAdvance || isWorking)
                        .accessibilityIdentifier("setup.next")
                        .keyboardShortcut(.defaultAction)
                    }
                }
            }
            .textFieldStyle(.roundedBorder)
            .frame(maxWidth: 480, alignment: .leading)
            .padding(32)
            .frame(maxWidth: .infinity)
        }
        .background(theme.background)
        .foregroundStyle(theme.primaryText)
        .tint(theme.accent)
        .animation(motion.pageAnimation, value: step)
        .onChange(of: selectedTheme) { _, value in onThemeSelected(value) }
        .environment(\.timeZone, LedgerTimeZone.timeZone)
        .task {
            if recoveryKey.isEmpty {
                do { recoveryKey = try makeRecoveryKey() } catch { localError = error.localizedDescription }
            }
        }
        .onDisappear {
            password = ""; confirmation = ""; currentPassword = ""; recoveryKey = ""; confirmed = false
            budgetName = ""; budgetAmount = ""
        }
        .accessibilityIdentifier("setup.root")
    }

    private func submit() {
        guard canAdvance, !isWorking else { return }
        isWorking = true
        var settings = SecuritySettings()
        settings.appearanceTheme = selectedTheme.rawValue
        settings.onboardingReminderEnabled = reminderEnabled
        settings.onboardingReminderHour = reminderHour
        settings.dailyReminderEnabled = reminderEnabled
        settings.reminderHour = reminderHour
        settings.pendingFirstBudget = budget
        let entered = password, recovery = recoveryKey, legacy = isUpgrade ? currentPassword : nil
        Task {
            await onCreate(entered, recovery, legacy, settings)
            password = ""; confirmation = ""; currentPassword = ""
            step = .password
            isWorking = false
        }
    }
}

public struct UnlockView: View {
    @Environment(\.abacusTheme) private var theme
    private let errorMessage: String?
    private let biometricAvailable: Bool
    private let onUnlock: (String) async -> Void
    private let onRecovery: (String) async -> Void
    private let onBiometric: () async -> BiometricUnlockResult
    private let onUsePassword: () -> Void
    private let flow: UnlockFlow
    @State private var useRecovery = false
    @State private var credential = ""
    @State private var isWorking = false
    @FocusState private var credentialFocused: Bool

    public init(errorMessage: String?, biometricAvailable: Bool = false,
                onRecovery: @escaping (String) async -> Void = { _ in },
                flow: UnlockFlow,
                onUsePassword: @escaping () -> Void,
                onBiometric: @escaping () async -> BiometricUnlockResult = { .usePassword }, onUnlock: @escaping (String) async -> Void) {
        self.errorMessage = errorMessage
        self.biometricAvailable = biometricAvailable
        self.onRecovery = onRecovery
        self.onBiometric = onBiometric
        self.onUsePassword = onUsePassword
        self.onUnlock = onUnlock
        self.flow = flow
    }

    public var body: some View {
        VStack(spacing: 20) {
            Image(systemName: "lock.fill").font(.system(size: 40)).foregroundStyle(theme.accent)
            Text("Abacus 已锁定").font(theme.typography.pageTitle)
            VStack(spacing: 12) {
                if flow.isAuthenticating || !flow.showsPassword {
                    ProgressView()
                    Text("请使用 Touch ID 解锁").foregroundStyle(theme.secondaryText)
                        .accessibilityIdentifier("unlock.authenticating")
                    Button("使用密码或恢复密钥", action: onUsePassword)
                        .accessibilityIdentifier("unlock.usePassword")
                }
                if biometricAvailable, flow.showsPassword {
                    Button {
                        isWorking = true
                        Task {
                            await flow.requestBiometrics(available: biometricAvailable, authenticate: onBiometric)
                            isWorking = false
                        }
                    } label: { Label("Touch ID 解锁", systemImage: "touchid") }
                        .disabled(isWorking).accessibilityIdentifier("unlock.biometric")
                }
                if flow.showsPassword {
                    Picker("解锁方式", selection: $useRecovery) {
                        Text("密码").tag(false)
                        Text("恢复密钥").tag(true)
                    }.pickerStyle(.segmented).disabled(isWorking)
                    SecureField(useRecovery ? "恢复密钥" : "密码", text: $credential)
                        .focused($credentialFocused)
                        .textFieldStyle(.roundedBorder).onSubmit { submit() }
                        .accessibilityIdentifier(useRecovery ? "unlock.recovery" : "unlock.password")
                    if let errorMessage {
                        Text(errorMessage).foregroundStyle(theme.expense).accessibilityIdentifier("unlock.error")
                    }
                    Button(action: submit) {
                        if isWorking { ProgressView().controlSize(.small) }
                        else { Label("解锁", systemImage: "lock.open") }
                    }
                    .buttonStyle(.borderedProminent).disabled(credential.isEmpty || isWorking)
                    .accessibilityIdentifier("unlock.submit")
                }
            }.frame(maxWidth: 360)
        }
        .padding(32).frame(maxWidth: .infinity, maxHeight: .infinity).background(theme.background)
        .onChange(of: useRecovery) { _, _ in credential = "" }
        .onDisappear { credential = "" }
        .background(UnlockWindowPresentation(requestID: flow.requestID) {
            await flow.startAutomatically(available: biometricAvailable, authenticate: onBiometric)
        })
        .onChange(of: flow.showsPassword, initial: true) { _, visible in
            if visible { useRecovery = false; credentialFocused = true }
            else { credential = ""; credentialFocused = false }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("unlock.root")
    }

    private func submit() {
        guard !credential.isEmpty, !isWorking else { return }
        let value = credential, recovery = useRecovery
        credential = ""
        isWorking = true
        Task { if recovery { await onRecovery(value) } else { await onUnlock(value) }; isWorking = false }
    }
}

/// A locked view can be mounted while the app is in the background. Only its
/// foreground key window may consume the shared automatic authentication request.
private struct UnlockWindowPresentation: NSViewRepresentable {
    let requestID: Int
    let onPresented: @MainActor () async -> Void

    func makeNSView(context: Context) -> UnlockPresentationView {
        let view = UnlockPresentationView()
        view.onPresented = onPresented
        return view
    }

    func updateNSView(_ view: UnlockPresentationView, context: Context) {
        view.onPresented = onPresented
        view.requestIfPresented()
    }

    static func dismantleNSView(_ view: UnlockPresentationView, coordinator: ()) {
        view.stop()
    }
}

private final class UnlockPresentationView: NSView {
    var onPresented: (@MainActor () async -> Void)?
    private var observers: [NSObjectProtocol] = []

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        stop()
        guard let window else { return }
        for (name, object) in [
            (NSApplication.didBecomeActiveNotification, nil),
            (NSWindow.didBecomeKeyNotification, window),
            (NSWindow.didDeminiaturizeNotification, window)
        ] as [(Notification.Name, AnyObject?)] {
            observers.append(NotificationCenter.default.addObserver(forName: name, object: object, queue: .main) { [weak self] _ in
                Task { @MainActor in self?.requestIfPresented() }
            })
        }
        requestIfPresented()
    }

    func requestIfPresented() {
        // Defer state changes until SwiftUI has finished updating the view.
        Task { @MainActor [weak self] in
            guard let self, let window = self.window,
                  NSApp.isActive, window.isVisible, window.isKeyWindow, !window.isMiniaturized,
                  let onPresented = self.onPresented else { return }
            await onPresented()
        }
    }

    func stop() {
        for observer in observers { NotificationCenter.default.removeObserver(observer) }
        observers.removeAll()
    }
}
