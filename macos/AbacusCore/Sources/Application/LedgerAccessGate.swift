import Foundation

public final class LedgerMaintenancePermit: @unchecked Sendable {
    private let gate: LedgerAccessGate
    private let releaseLock = NSLock()
    private var released = false
    public let session: LedgerSessionID

    fileprivate init(gate: LedgerAccessGate, session: LedgerSessionID) {
        self.gate = gate
        self.session = session
    }

    public func release(lockLedger: Bool = false) {
        releaseLock.lock()
        let shouldRelease = !released
        released = true
        releaseLock.unlock()
        if shouldRelease { gate.endMaintenance(lockLedger: lockLedger) }
    }
}

/// Identifier of one unlocked ledger session.
///
/// A new session id is minted on every unlock, so a ``PreparedChange`` prepared
/// under an earlier session can never be committed after a re-lock/re-unlock
/// (architecture §8: "plan 的会话仍有效").
public struct LedgerSessionID: Sendable, Hashable, Codable {
    public let value: String

    public init(value: String) {
        self.value = value
    }

    public static func new() -> LedgerSessionID {
        LedgerSessionID(value: UUID().uuidString)
    }
}

/// One reserved write slot on ``LedgerAccessGate``.
///
/// A permit is minted by ``LedgerAccessGate/beginExclusiveWrite()`` **before**
/// `LedgerStorePort.performWrite` is entered and must be released only after that
/// asynchronous call has returned — i.e. after the adapter has run SQL `COMMIT`
/// or rolled the transaction back. GRDB's `DatabaseWriter.write` returns the body
/// result and only then commits the transaction, so holding the gate for the
/// synchronous body alone would let a lock request slip in before the commit is
/// durable.
///
/// While at least one permit is held, ``LedgerAccessGate/lock()``,
/// ``LedgerAccessGate/unlock()`` and ``LedgerAccessGate/engageWriteBarrier()``
/// wait instead of crossing into the write (architecture §8: 事务提交前，锁定请求
/// 不得跨越写屏障).
///
/// The permit is idempotent: a second ``release()`` is ignored, so an accidental
/// double release cannot unbalance the in-flight counter.
final class LedgerWritePermit: @unchecked Sendable {
    /// The session the gate held when the permit was minted.
    let session: LedgerSessionID

    private let gate: LedgerAccessGate
    private let releaseLock = NSLock()
    private var released = false

    init(gate: LedgerAccessGate, session: LedgerSessionID) {
        self.gate = gate
        self.session = session
    }

    /// Releases the write barrier exactly once.
    func release() {
        releaseLock.lock()
        let shouldRelease = !released
        released = true
        releaseLock.unlock()
        guard shouldRelease else { return }
        gate.endExclusiveWrite()
    }
}

/// The unlocked-session and lock-screen write lock around the ledger.
///
/// It is read **synchronously** so the coordinator can re-check it inside a
/// database transaction without awaiting (architecture §8: 事务内不 `await`).
/// The synchronous state changes — ``lock()``, ``unlock()`` and
/// ``engageWriteBarrier()`` — wait for every in-flight write permit before they
/// take effect, so a lock request can never cross into the middle of a commit,
/// including the `COMMIT` that happens after the transaction body returns.
///
/// The gate never holds its lock across an `await`. The asynchronous side is the
/// write permit: ``beginExclusiveWrite()`` suspends on a continuation (holding no
/// thread lock) while a barrier request is pending, and a barrier request
/// announces itself through `pendingBarrierRequests` so a new writer cannot jump
/// ahead of it.
public final class LedgerAccessGate: @unchecked Sendable {
    private let stateLock = NSLock()

    // Gate state, all guarded by `stateLock`.
    private var unlocked: Bool
    private var writeBarrier: Bool
    private var sessionValue: String

    /// Number of write permits currently held. Each spans one async store write.
    private var activeWriters = 0
    /// Barrier-changing requests (`lock` / `unlock` / `engageWriteBarrier`) that
    /// have been announced but not yet applied. While this is non-zero, new
    /// writers wait so they cannot jump ahead of a pending barrier request.
    private var pendingBarrierRequests = 0
    /// Writers parked until the pending barrier request settles, resumed under
    /// `stateLock` so no wake-up can be lost.
    private var writerWaiters: [CheckedContinuation<Void, Never>] = []
    /// Barrier requests parked until `activeWriters` reaches zero. Each is
    /// signalled, then applies its mutation under `stateLock`.
    private var barrierWaiters: [DispatchSemaphore] = []

    /// Creates a gate. `locked: true` (the default) is the safe initial state.
    public init(locked: Bool = true) {
        self.unlocked = !locked
        self.writeBarrier = false
        self.sessionValue = locked ? "" : UUID().uuidString
    }

    // MARK: - Synchronous state transitions

    /// Unlocks the ledger and mints a new session id.
    ///
    /// Waits for any in-flight write permit, so the session can never change while
    /// a commit is still in progress.
    @discardableResult
    public func unlock() -> LedgerSessionID {
        withBarrierRequest {
            unlocked = true
            writeBarrier = false
            sessionValue = UUID().uuidString
            return LedgerSessionID(value: sessionValue)
        }
    }

    /// Locks the ledger and invalidates the current session.
    ///
    /// Waits for every in-flight write permit: the lock only takes effect once the
    /// in-flight commit — including its SQL `COMMIT` — has returned.
    public func lock() {
        withBarrierRequest {
            unlocked = false
            writeBarrier = false
            sessionValue = ""
        }
    }

    /// Engages the write barrier (e.g. system lock screen). Reads stay allowed.
    ///
    /// Waits for every in-flight write permit, exactly like ``lock()``.
    public func engageWriteBarrier() {
        withBarrierRequest {
            writeBarrier = true
        }
    }

    /// Disengages the write barrier. Reopening the gate does not need to wait for
    /// in-flight writes, so it is applied immediately.
    public func disengageWriteBarrier() {
        stateLock.lock()
        writeBarrier = false
        stateLock.unlock()
    }

    // MARK: - Synchronous reads

    public var isUnlocked: Bool {
        stateLock.lock()
        defer { stateLock.unlock() }
        return unlocked
    }

    public var isWriteBarrierActive: Bool {
        stateLock.lock()
        defer { stateLock.unlock() }
        return writeBarrier
    }

    /// The current session id, or `nil` while locked.
    public var currentSession: LedgerSessionID? {
        stateLock.lock()
        defer { stateLock.unlock() }
        guard unlocked else { return nil }
        return LedgerSessionID(value: sessionValue)
    }

    /// Requires an unlocked session for a read and returns it.
    public func authorizeRead() throws -> LedgerSessionID {
        stateLock.lock()
        defer { stateLock.unlock() }
        guard unlocked else { throw LedgerCoordinatorError.databaseLocked }
        return LedgerSessionID(value: sessionValue)
    }

    public func validateSession(_ expected: LedgerSessionID) throws {
        let current = try authorizeRead()
        guard current == expected else {
            throw LedgerCoordinatorError.sessionExpired(expected: expected, actual: current)
        }
    }

    /// Blocks new writes and pins the unlocked session through export or restore.
    /// The operation runs off the main actor and releases only after file I/O ends.
    public func beginMaintenance() throws -> LedgerMaintenancePermit {
        try withBarrierRequest {
            guard unlocked else { throw LedgerCoordinatorError.databaseLocked }
            guard !writeBarrier else { throw LedgerCoordinatorError.writeBarrierActive }
            writeBarrier = true
            activeWriters += 1
            return LedgerMaintenancePermit(gate: self, session: LedgerSessionID(value: sessionValue))
        }
    }

    fileprivate func endMaintenance(lockLedger: Bool) {
        stateLock.lock()
        if lockLedger { unlocked = false; sessionValue = "" }
        writeBarrier = false
        activeWriters -= 1
        let barriers = activeWriters == 0 ? barrierWaiters : []
        if activeWriters == 0 { barrierWaiters.removeAll() }
        stateLock.unlock()
        for barrier in barriers { barrier.signal() }
    }

    /// Requires an unlocked session **and** an open write barrier for a read-only
    /// plan preparation (architecture §8 step 1).
    ///
    /// Ordinary reads may continue while the barrier is engaged, but a plan that
    /// is meant to become a write must be refused: entering `prepare` through the
    /// barrier keeps a locked screen from preparing work it must not commit.
    func authorizePrepare() throws -> LedgerSessionID {
        stateLock.lock()
        defer { stateLock.unlock() }
        guard unlocked else { throw LedgerCoordinatorError.databaseLocked }
        guard !writeBarrier else { throw LedgerCoordinatorError.writeBarrierActive }
        return LedgerSessionID(value: sessionValue)
    }

    /// Requires an unlocked session **and** an open write barrier, then returns the
    /// session id. Locked or barriers both refuse before any SQL runs.
    public func authorizeWrite() throws -> LedgerSessionID {
        stateLock.lock()
        defer { stateLock.unlock() }
        guard unlocked else { throw LedgerCoordinatorError.databaseLocked }
        guard !writeBarrier else { throw LedgerCoordinatorError.writeBarrierActive }
        return LedgerSessionID(value: sessionValue)
    }

    // MARK: - Asynchronous write permit

    /// Reserves the write barrier for one whole asynchronous store write.
    ///
    /// The caller **must** release the returned permit after the store write has
    /// returned, on every path — success, failure or cancellation. While a permit
    /// is held, ``lock()``, ``unlock()`` and ``engageWriteBarrier()`` wait; while a
    /// barrier request is pending, this method waits so a new writer cannot jump
    /// ahead of it.
    func beginExclusiveWrite() async throws -> LedgerWritePermit {
        while true {
            switch admitWriter() {
            case .admit(let session):
                return LedgerWritePermit(gate: self, session: LedgerSessionID(value: session))
            case .refuse(let error):
                throw error
            case .wait:
                await waitForBarrierRequestToSettle()
            }
        }
    }

    /// One synchronous admission attempt for ``beginExclusiveWrite()``.
    ///
    /// Kept synchronous — and the only place the async side touches `stateLock` —
    /// so the gate never holds its lock across an `await`.
    private func admitWriter() -> WriterAdmission {
        stateLock.lock()
        defer { stateLock.unlock() }
        if pendingBarrierRequests > 0 {
            // A lock / unlock / barrier is waiting for the gate: do not admit a
            // new writer ahead of it.
            return .wait
        } else if !unlocked {
            return .refuse(.databaseLocked)
        } else if writeBarrier {
            return .refuse(.writeBarrierActive)
        } else {
            activeWriters += 1
            return .admit(sessionValue)
        }
    }

    /// Releases a permit; called by ``LedgerWritePermit/release()``.
    func endExclusiveWrite() {
        stateLock.lock()
        if activeWriters > 0 {
            activeWriters -= 1
        }
        var waitersToSignal: [DispatchSemaphore] = []
        if activeWriters == 0 {
            // The last in-flight write is done: wake every parked barrier request.
            waitersToSignal = barrierWaiters
            barrierWaiters.removeAll()
        }
        stateLock.unlock()
        for waiter in waitersToSignal {
            waiter.signal()
        }
    }

    // MARK: - Internals

    /// Which admission outcome ``beginExclusiveWrite()`` got on one attempt.
    private enum WriterAdmission {
        case admit(String)
        case wait
        case refuse(LedgerCoordinatorError)
    }

    /// Parks the current writer until the announced barrier request has applied.
    ///
    /// The continuation is registered under `stateLock`, so a barrier that settles
    /// between the failed attempt and the registration cannot be missed. The
    /// `stateLock` itself is not held while suspended.
    private func waitForBarrierRequestToSettle() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            stateLock.lock()
            if pendingBarrierRequests > 0 {
                writerWaiters.append(continuation)
                stateLock.unlock()
            } else {
                stateLock.unlock()
                continuation.resume()
            }
        }
    }

    /// Announces one barrier-changing request, waits for in-flight writers to
    /// drain, applies the mutation under `stateLock`, then wakes every parked
    /// writer.
    ///
    /// Announcing first (incrementing `pendingBarrierRequests`) is what stops a new
    /// writer from jumping ahead of this request; waiting happens without holding
    /// `stateLock`, so the gate never holds a thread lock across the waiter.
    private func withBarrierRequest<T>(_ mutate: () throws -> T) rethrows -> T {
        stateLock.lock()
        pendingBarrierRequests += 1
        while activeWriters > 0 {
            let waiter = DispatchSemaphore(value: 0)
            barrierWaiters.append(waiter)
            stateLock.unlock()
            waiter.wait()
            stateLock.lock()
        }
        defer {
            pendingBarrierRequests -= 1
            let writersToWake = pendingBarrierRequests == 0 ? writerWaiters : []
            if pendingBarrierRequests == 0 { writerWaiters.removeAll() }
            stateLock.unlock()
            for continuation in writersToWake { continuation.resume() }
        }
        return try mutate()
    }
}
