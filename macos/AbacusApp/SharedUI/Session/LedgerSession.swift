import Observation

/// The unlocked-session generation shared by the shell and every screen model.
///
/// A lock bumps ``generation``; a screen model captures the generation when it
/// starts an async read and drops the result if the generation moved. That is how
/// a late query can never repaint locked data (architecture §14).
@MainActor
@Observable
public final class LedgerSession {
    public private(set) var generation = 0
    public private(set) var isLocked = false
    private var lockCleanups: [@MainActor () -> Void] = []

    public init() {}

    public func registerLockCleanup(_ cleanup: @escaping @MainActor () -> Void) { lockCleanups.append(cleanup) }

    public func markUnlocked() {
        isLocked = false
        generation += 1
    }

    public func lock() {
        isLocked = true
        generation += 1
        let cleanups = lockCleanups
        lockCleanups.removeAll()
        for cleanup in cleanups { cleanup() }
    }
}
