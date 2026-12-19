import AbacusCore
import SwiftUI
#if DEBUG
import AppKit
#endif

/// Root content for the app window. It switches on the `AppModel` phase and
/// injects the active theme + motion tokens for the whole tree.
struct AppRootView: View {
    @Environment(\.accessibilityReduceMotion) private var systemReduceMotion
    let model: AppModel

    var body: some View {
        Group {
            switch model.phase {
            case .starting:
                LoadingStateView()
                    .task { await model.bootstrap() }
            case .failed(let message):
                EmptyStateView(
                    title: "无法打开账本",
                    message: message,
                    systemImage: "exclamationmark.triangle"
                )
            case .needsSetup:
                SetupView(errorMessage: model.authError, biometricAvailable: model.biometricAvailable,
                          makeRecoveryKey: model.makeRecoveryKey, onThemeSelected: model.theme.select) { password, recovery, _, settings in
                    await model.createLedger(password: password, recovery: recovery, legacyPassword: nil, initialSettings: settings)
                }
                .id(model.session.generation)
            case .needsSecurityUpgrade:
                SetupView(errorMessage: model.authError, isUpgrade: true, biometricAvailable: model.biometricAvailable,
                          makeRecoveryKey: model.makeRecoveryKey, onThemeSelected: model.theme.select) { password, recovery, legacy, settings in
                    await model.createLedger(password: password, recovery: recovery, legacyPassword: legacy, initialSettings: settings)
                }
                .id(model.session.generation)
            case .locked:
                UnlockView(errorMessage: model.authError, biometricAvailable: model.biometricUnlockAvailable,
                           onRecovery: { await model.unlock(recovery: $0) },
                           flow: model.unlockFlow,
                           onUsePassword: model.usePasswordUnlock,
                           onBiometric: { await model.unlockWithBiometrics() }) { password in
                    await model.unlock(passphrase: password)
                }
            case .restoring:
                LoadingStateView()
            case .ready:
                if let services = model.services {
                    MainShell(
                        queries: services.query,
                        writer: services.coordinator,
                        session: model.session,
                        themeStore: model.theme,
                        onLock: { model.lock() },
                        securityActions: model.securityActions,
                        biometricAvailable: model.biometricAvailable,
                        recurring: model.recurringService,
                        onRecurringDraft: { model.openQuickEntry(ruleID: $0.ruleID, date: $0.dueDate) },
                        onLedgerChanged: { model.ledgerDidChange() },
                        now: model.clockNow
                    )
                    .id(model.session.generation)
                } else {
                    LoadingStateView()
                }
            }
        }
        // Pin the window appearance to the theme so native AppKit controls
        // (sidebar list, pickers, the lock button) resolve readable label colors
        // against the palette instead of the system appearance. `systemNative`
        // returns `nil` and therefore keeps following the system setting.
        .abacusAppearance(scheme: model.theme.palette.preferredColorScheme)
        .environment(\.abacusTheme, model.theme.palette)
        .environment(\.abacusMotion, .resolved(systemReduceMotion: systemReduceMotion))
        .onChange(of: model.theme.theme) { _, _ in Task { await model.persistAppearance() } }
        .frame(minWidth: 720, minHeight: 480)
        #if DEBUG
        // DEBUG-only fixture sizing (see `FixtureWindowSizer` below). In a
        // release build this modifier is not compiled at all.
        .background(FixtureWindowSizer(size: model.fixtureWindowSize))
        .overlay(alignment: .topTrailing) {
            if model.systemProbeEnabled, model.phase == .ready {
                VStack {
                    Button("发送系统验收提醒") { Task { await model.runSystemProbe() } }
                        .accessibilityIdentifier("p7.systemProbe")
                    Text(model.systemProbeStatus).accessibilityIdentifier("p7.systemProbeStatus")
                }.padding(8).background(.regularMaterial)
            }
        }
        #endif
    }
}

/// The menu-bar/hotkey window shares the application session and authentication.
/// Locked launches show authentication before any template or draft is queried.
struct SystemQuickEntryHost: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let model: AppModel

    var body: some View {
        Group {
            switch model.phase {
            case .ready:
                if let entry = model.systemEntry {
                    QuickEntryView(model: entry, onClose: model.closeQuickEntry)
                } else { ProgressView().task { await model.loadSystemEntry() } }
            case .locked:
                UnlockView(errorMessage: model.authError, biometricAvailable: model.biometricUnlockAvailable,
                           onRecovery: { await model.unlock(recovery: $0) },
                           flow: model.unlockFlow,
                           onUsePassword: model.usePasswordUnlock,
                           onBiometric: { await model.unlockWithBiometrics() },
                           onUnlock: { await model.unlock(passphrase: $0) })
            default:
                VStack(spacing: 20) {
                    Image(systemName: "lock.shield").font(.largeTitle)
                    Text("请在 Abacus 主窗口完成账本设置")
                    Button("关闭") { model.closeQuickEntry() }
                }.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .abacusAppearance(scheme: model.theme.palette.preferredColorScheme)
        .environment(\.abacusTheme, model.theme.palette)
        .environment(\.abacusMotion, .resolved(systemReduceMotion: reduceMotion))
    }
}

#if DEBUG
/// DEBUG-only: pins the fixture window to the frame requested through
/// `ABACUS_WINDOW_SIZE`.
///
/// `.defaultSize` only seeds the window once and loses to macOS window-state
/// restoration, which is why the P3 screenshot pass produced three copies of the
/// same restored 1440x875 pt window. This helper drives the real `NSWindow` after
/// the SwiftUI content is installed. It is compiled only into DEBUG and only
/// acts when a fixture size was requested, so production window behavior is
/// untouched.
private struct FixtureWindowSizer: NSViewRepresentable {
    let size: CGSize?

    func makeNSView(context: Context) -> NSView {
        let view = FixtureWindowSizingView()
        view.targetSize = size
        return view
    }

    func updateNSView(_ nsView: NSView, context: Context) {
        guard let view = nsView as? FixtureWindowSizingView else { return }
        view.targetSize = size
        view.apply()
    }
}

private final class FixtureWindowSizingView: NSView {
    var targetSize: CGSize?
    private var scheduledReapply = false

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        apply()
        guard !scheduledReapply else { return }
        scheduledReapply = true
        // SwiftUI can still apply `defaultSize`/restoration during the first
        // layout pass; re-assert the frozen size once the run loop settles.
        Task { @MainActor [weak self] in
            self?.apply()
        }
    }

    func apply() {
        guard let window,
              let targetSize,
              targetSize.width > 0,
              targetSize.height > 0
        else { return }
        // Keep fixture windows out of saved-state restoration so the requested
        // size is not overwritten by a frame saved during an earlier run.
        window.isRestorable = false
        _ = window.setFrameAutosaveName("")
        var frame = window.frame
        if let screen = window.screen ?? NSScreen.main {
            // Anchor bottom-left to the screen so a 1440x900 request is placed
            // as high as the display allows instead of drifting off-screen.
            frame.origin = screen.frame.origin
        }
        frame.size = targetSize
        if abs(window.frame.width - targetSize.width) > 0.5
            || abs(window.frame.height - targetSize.height) > 0.5 {
            window.setFrame(frame, display: true, animate: false)
        }
    }
}
#endif
