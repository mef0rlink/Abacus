import AbacusCore
import AppKit
import Foundation

@MainActor
public final class AppLifecycleMonitor {
    private var foregroundObservers: [NSObjectProtocol] = []
    private var workspaceObservers: [NSObjectProtocol] = []
    private var screenObserver: NSObjectProtocol?
    private var countdown: Task<Void, Never>?
    private var interval: AutoLockInterval = .fiveMinutes
    private var isForeground = true
    private var unlocked = false
    private let onLock: @MainActor () -> Void

    public init(onLock: @escaping @MainActor () -> Void) { self.onLock = onLock }

    public func start() {
        guard foregroundObservers.isEmpty else { return }
        isForeground = NSApp.isActive
        foregroundObservers.append(NotificationCenter.default.addObserver(forName: NSApplication.didResignActiveNotification,
            object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in self?.setForeground(false) }
            })
        foregroundObservers.append(NotificationCenter.default.addObserver(forName: NSApplication.didBecomeActiveNotification,
            object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in self?.setForeground(true) }
            })
        foregroundObservers.append(NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification,
            object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.onLock() }
            })
        for name in [NSWorkspace.willSleepNotification, NSWorkspace.sessionDidResignActiveNotification] {
            workspaceObservers.append(NSWorkspace.shared.notificationCenter.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in self?.onLock() }
            })
        }
        screenObserver = DistributedNotificationCenter.default().addObserver(forName: Notification.Name("com.apple.screenIsLocked"),
            object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in self?.onLock() }
            }
    }

    public func update(unlocked: Bool, interval: AutoLockInterval) {
        self.unlocked = unlocked
        self.interval = interval
        schedule()
    }

    public func stop() {
        countdown?.cancel(); countdown = nil
        for observer in foregroundObservers { NotificationCenter.default.removeObserver(observer) }
        for observer in workspaceObservers { NSWorkspace.shared.notificationCenter.removeObserver(observer) }
        if let screenObserver { DistributedNotificationCenter.default().removeObserver(screenObserver) }
        foregroundObservers.removeAll(); workspaceObservers.removeAll(); screenObserver = nil
    }

    public func setForeground(_ value: Bool) {
        isForeground = value
        schedule()
    }

    private func schedule() {
        countdown?.cancel()
        countdown = nil
        guard unlocked, !isForeground, let seconds = interval.seconds else { return }
        if seconds == 0 { onLock(); return }
        countdown = Task { @MainActor [weak self] in
            do { try await Task.sleep(for: .seconds(seconds)) } catch { return }
            guard let self, self.unlocked, !self.isForeground else { return }
            self.onLock()
        }
    }
}
