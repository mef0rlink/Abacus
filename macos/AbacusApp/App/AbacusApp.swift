import AbacusCore
import SwiftUI
import AppKit

#if DEBUG
import os
#endif

/// Abacus application entry point.
///
/// Hosts the encrypted ledger, main window and persistent menu bar.
///
/// In DEBUG fixture launches the delegate presents exactly one AppKit window for
/// the same `AppRootView`/`AppModel`; this workaround does not validate the
/// stock Release `WindowGroup` launch.
@main
struct AbacusApp: App {
    @State private var model = AppModel()

    @NSApplicationDelegateAdaptor(AbacusLifecycleDelegate.self)
    private var lifecycleDelegate

    var body: some Scene {
        let _ = lifecycleDelegate.prepare(model: model)
        WindowGroup("Abacus", id: "main") {
            AppRootView(model: model)
        }
        .defaultSize(width: CGFloat(model.windowWidth), height: CGFloat(model.windowHeight))
        #if DEBUG
        // Fixture launches suppress SwiftUI's own automatic main window so the
        // single explicit AppKit window cannot be duplicated. A normal DEBUG
        // launch is `.automatic`; Release does not compile these modifiers.
        .restorationBehavior(model.isFixtureLaunch ? .disabled : .automatic)
        .defaultLaunchBehavior(model.isFixtureLaunch ? .suppressed : .automatic)
        #endif
        .commands {
            CommandGroup(replacing: .newItem) {
                Button("快速记账") { model.openQuickEntry() }.keyboardShortcut("n", modifiers: .command)
                Button("锁定账本") { model.lock() }.keyboardShortcut("l", modifiers: [.command, .shift])
            }
        }
        MenuBarExtra("Abacus", systemImage: "plus.forwardslash.minus") {
            AbacusMenuBarContent(model: model)
        }.menuBarExtraStyle(.menu)
    }
}

private struct AbacusMenuBarContent: View {
    @Environment(\.openWindow) private var openWindow
    let model: AppModel
    var body: some View {
        Button("快速记账") { model.openQuickEntry() }
        Button("打开主窗口") {
            model.prepareUnlockForPresentation()
            openWindow(id: "main"); NSApp.activate(ignoringOtherApps: true)
        }
        Button("锁定账本") { model.lock() }.disabled(model.phase != .ready)
        if let message = model.systemNotice { Text(message) }
        Divider()
        Button("退出 Abacus") { NSApp.terminate(nil) }
    }
}

#if DEBUG

/// Fixed, secret-free event names for the DEBUG fixture launch.
enum P4FixtureEvent: String, Sendable {
    case didFinishLaunching = "did_finish_launching"
    case fixtureWillPresent = "fixture_will_present"
    case fixturePresented = "fixture_presented"
    case fixtureSkippedExistingWindow = "fixture_skipped_existing_window"
}

/// DEBUG-only fixture-launch logging.
///
/// Emits through `OSLog` (subsystem `com.abacus.app`, category
/// `P4FixtureLaunch`) at `notice` level. The event name comes from the fixed
/// `P4FixtureEvent` whitelist and the only interpolated value is the current
/// `NSApp.windows` count: no paths, titles, ledger contents or credentials.
enum P4FixtureLaunchDiagnostics {
    static let subsystem = "com.abacus.app"
    static let category = "P4FixtureLaunch"

    private static let logger = Logger(subsystem: subsystem, category: category)

    /// Emits one line when the process is a fixture launch; silent otherwise.
    @MainActor
    static func log(event: P4FixtureEvent) {
        guard AppLaunchOptions.current().useFixture else { return }
        let windowCount = NSApp?.windows.count ?? 0
        logger.notice("p4.event=\(event.rawValue, privacy: .public) windows=\(windowCount, privacy: .public)")
    }
}

/// DEBUG-only, single-path fixture window presentation.
///
/// Holds the scene's `AppModel` only for a fixture launch and creates at most
/// one public AppKit window hosting the real `AppRootView`. There is no
/// `OpenWindowAction` and no timed race: one main-actor hop, one attempt, only
/// when no window exists yet.
@MainActor
final class P4FixtureWindowPresenter {
    /// The exact `AppModel` the SwiftUI scene uses. Set only for a fixture.
    private var model: AppModel?

    /// One-shot guards for the single presentation.
    private var didAttemptPresentation = false

    /// Retains the presented window; with `isReleasedWhenClosed = false` this
    /// keeps it alive for the process lifetime.
    private var window: NSWindow?

    /// Registers the scene's model. Inert unless a fixture launch is active, so
    /// a normal DEBUG launch never retains the model here.
    func prepare(model: AppModel) {
        guard AppLaunchOptions.current().useFixture else { return }
        self.model = model
    }

    /// Creates and shows the single fixture window if nothing is on screen.
    func presentIfNeeded() {
        guard AppLaunchOptions.current().useFixture else { return }
        guard !didAttemptPresentation else { return }
        guard let model else { return }
        guard !hasExistingWindow else {
            P4FixtureLaunchDiagnostics.log(event: .fixtureSkippedExistingWindow)
            return
        }
        didAttemptPresentation = true
        P4FixtureLaunchDiagnostics.log(event: .fixtureWillPresent)

        let hosting = NSHostingController(rootView: AppRootView(model: model))
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: CGFloat(model.windowWidth), height: CGFloat(model.windowHeight)),
            // `.fullSizeContentView` is public since macOS 10.10 (NSWindow.h);
            // with a titlebar present the content view consumes the full window
            // frame, matching how SwiftUI hosts its own window and the rect the
            // fixture frame targets.
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = "Abacus"
        window.contentViewController = hosting
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        self.window = window

        P4FixtureLaunchDiagnostics.log(event: .fixturePresented)
    }

    /// A visible window means SwiftUI already presented one; back off instead
    /// of adding a duplicate.
    private var hasExistingWindow: Bool {
        guard let app = NSApp else { return false }
        return app.windows.contains { $0.isVisible && $0.styleMask.contains(.titled) }
    }
}

#endif

/// The menu bar owns the process lifetime; closing a window never exits.
@MainActor
final class AbacusLifecycleDelegate: NSObject, NSApplicationDelegate {
    private weak var model: AppModel?
    private var appearanceObservation: NSKeyValueObservation?
    private var hasFinishedLaunching = false
    #if DEBUG
    let presenter = P4FixtureWindowPresenter()
    #endif

    func prepare(model: AppModel) {
        let firstPreparation = self.model == nil
        self.model = model
        // SwiftUI may prepare the scene after the launch notification. Both
        // orderings must restore the cached theme before the ledger is opened.
        if hasFinishedLaunching, firstPreparation { ApplicationIcon.apply(model.theme.theme) }
        #if DEBUG
        presenter.prepare(model: model)
        #endif
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }

    func applicationDidFinishLaunching(_ notification: Notification) {
        hasFinishedLaunching = true
        if let model { ApplicationIcon.apply(model.theme.theme) }
        appearanceObservation = NSApp.observe(\.effectiveAppearance, options: [.new]) { [weak self] _, _ in
            Task { @MainActor in
                guard let model = self?.model, model.theme.theme == .systemNative else { return }
                ApplicationIcon.apply(.systemNative)
            }
        }
        #if DEBUG
        P4FixtureLaunchDiagnostics.log(event: .didFinishLaunching)
        Task { @MainActor in presenter.presentIfNeeded() }
        #endif
    }

    func applicationDidBecomeActive(_ notification: Notification) {
        model?.prepareUnlockForPresentation()
        model?.ledgerDidChange()
    }
    func applicationWillTerminate(_ notification: Notification) {
        appearanceObservation?.invalidate()
        model?.lock()
    }
}
