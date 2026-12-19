import Foundation
import Testing

@testable import AbacusCore

/// Proves the write-barrier ordering the architecture requires: a plan cannot be
/// prepared while the barrier is engaged, and `lock()` / `engageWriteBarrier()`
/// cannot cross into the middle of an in-flight write transaction.
///
/// These are pure-Core tests: a probe store lets a transaction pause inside its
/// synchronous body (where the gate is held exclusively) without any database.
@Suite("P2 写屏障与写事务互斥")
struct P2WriteBarrierConcurrencyTests {
    // MARK: - Helpers

    private static func expenseCommand(id: String) -> ExpenseCommand {
        let day = LocalDate(year: 2026, month: 9, day: 1)!
        let at = P1.instant(on: day)
        return ExpenseCommand(
            id: id,
            amount: Money(cents: 100),
            occurredAt: at,
            recordedAt: at
        )
    }

    private func makeSnapshot() throws -> LedgerSnapshot {
        LedgerSnapshot(
            revision: LedgerRevision(0),
            pools: [try P1.savingsPool(), try P1.unallocatedPool()]
        )
    }

    private func catchError(_ body: () async throws -> Void) async -> (any Error)? {
        do {
            try await body()
            return nil
        } catch {
            return error
        }
    }

    /// Synchronous `DispatchSemaphore.wait` wrapper: `wait` is marked `noasync`
    /// and cannot be called directly from an async test body.
    private func wait(_ semaphore: DispatchSemaphore, seconds: Double) -> DispatchTimeoutResult {
        semaphore.wait(timeout: .now() + seconds)
    }

    // MARK: - prepare and the barrier

    @Test("prepare 在写屏障激活时拒绝（只读也不得穿过屏障）")
    func prepareRefusesWhileBarrierActive() async throws {
        let access = LedgerAccessGate(locked: false)
        let coordinator = LedgerCoordinator(
            store: P2ProbeStore(snapshot: try makeSnapshot()),
            access: access,
            idGenerator: { "probe" }
        )
        access.engageWriteBarrier()

        let error = await catchError {
            _ = try await coordinator.prepare(command: .recordExpense(Self.expenseCommand(id: "e1")))
        }
        #expect(error as? LedgerCoordinatorError == .writeBarrierActive)
        #expect((error as? LedgerCoordinatorError)?.errorCode == .writeBarrierActive)
    }

    // MARK: - lock() cannot cross an in-flight transaction

    @Test("P6 多个写许可必须逐个释放，锁定不能越过剩余事务")
    func lockWaitsForEveryWritePermit() async throws {
        let access = LedgerAccessGate(locked: false)
        let first = try await access.beginExclusiveWrite()
        let second = try await access.beginExclusiveWrite()
        let returned = DispatchSemaphore(value: 0)
        DispatchQueue.global().async {
            access.lock()
            returned.signal()
        }
        #expect(wait(returned, seconds: 0.1) == .timedOut)
        first.release()
        let early = wait(returned, seconds: 0.1)
        #expect(early == .timedOut)
        #expect(access.isUnlocked)
        second.release()
        if early == .timedOut { #expect(wait(returned, seconds: 2) == .success) }
        #expect(!access.isUnlocked)
    }

    @Test("写事务进行中 lock() 不能穿越，事务结束后才生效")
    func lockCannotCrossInFlightWriteTransaction() async throws {
        let store = P2ProbeStore(snapshot: try makeSnapshot(), blocksWriteTransaction: true)
        let access = LedgerAccessGate(locked: false)
        let coordinator = LedgerCoordinator(store: store, access: access, idGenerator: { "probe" })
        let prepared = try await coordinator.prepare(command: .recordExpense(Self.expenseCommand(id: "e1")))

        async let commitResult = coordinator.commit(prepared)
        // The transaction is now inside its synchronous body, holding the gate.
        store.waitForTransactionEntry()

        let lockReturned = DispatchSemaphore(value: 0)
        DispatchQueue.global().async {
            access.lock()
            lockReturned.signal()
        }
        // The lock request must block for the whole transaction: no return yet.
        #expect(wait(lockReturned, seconds: 0.2) == .timedOut)
        #expect(store.insertedTransactionCount == 0, "事务尚未完成，不能有业务写入残留")

        store.release()
        let result = try await commitResult
        #expect(result.revision == LedgerRevision(1))
        #expect(wait(lockReturned, seconds: 2) == .success)
        #expect(!access.isUnlocked)
        #expect(store.insertedTransactionCount == 1)
    }

    // MARK: - engageWriteBarrier() cannot cross an in-flight transaction

    @Test("写事务进行中 engageWriteBarrier() 不能穿越，结束后屏障生效并拒绝新写入")
    func barrierCannotCrossInFlightWriteTransaction() async throws {
        let store = P2ProbeStore(snapshot: try makeSnapshot(), blocksWriteTransaction: true)
        let access = LedgerAccessGate(locked: false)
        let coordinator = LedgerCoordinator(store: store, access: access, idGenerator: { "probe" })
        let first = try await coordinator.prepare(command: .recordExpense(Self.expenseCommand(id: "e1")))
        // A second plan prepared before the barrier; its commit must be refused once
        // the barrier lands (not merely stale).
        let second = try await coordinator.prepare(command: .recordExpense(Self.expenseCommand(id: "e2")))

        async let commitResult = coordinator.commit(first)
        store.waitForTransactionEntry()

        let barrierDone = DispatchSemaphore(value: 0)
        DispatchQueue.global().async {
            access.engageWriteBarrier()
            barrierDone.signal()
        }
        #expect(wait(barrierDone, seconds: 0.2) == .timedOut)

        store.release()
        _ = try await commitResult
        #expect(wait(barrierDone, seconds: 2) == .success)
        #expect(access.isWriteBarrierActive)

        // Barrier now active: both prepare and a previously prepared commit refuse,
        // and the refused commit leaves zero new business rows.
        let refusedPrepare = await catchError {
            _ = try await coordinator.prepare(command: .recordExpense(Self.expenseCommand(id: "e3")))
        }
        #expect(refusedPrepare as? LedgerCoordinatorError == .writeBarrierActive)

        let refusedCommit = await catchError {
            _ = try await coordinator.commit(second)
        }
        #expect(refusedCommit as? LedgerCoordinatorError == .writeBarrierActive)
        #expect(store.insertedTransactionCount == 1, "被拒绝的写入不得留下任何事实")
    }

    // MARK: - The COMMIT gap: body returned, the whole write has not

    @Test("事务体返回后、整体 write 返回前，lock() 仍不能穿越（COMMIT 尚未完成）")
    func lockCannotCrossWriteCompletionGap() async throws {
        let store = P2ProbeStore(snapshot: try makeSnapshot(), blocksWriteCompletion: true)
        let access = LedgerAccessGate(locked: false)
        let coordinator = LedgerCoordinator(store: store, access: access, idGenerator: { "probe" })
        let prepared = try await coordinator.prepare(command: .recordExpense(Self.expenseCommand(id: "e1")))

        async let commitResult = coordinator.commit(prepared)
        // The synchronous transaction body has already returned and inserted its
        // facts, but `performWrite` (and therefore GRDB's COMMIT) has not returned.
        store.waitForWriteBodyReturned()
        #expect(store.insertedTransactionCount == 1, "事务体已返回，但整体 write 尚未返回")

        let lockReturned = DispatchSemaphore(value: 0)
        DispatchQueue.global().async {
            access.lock()
            lockReturned.signal()
        }
        // The permit must cover the whole write, not just the body, so this blocks.
        #expect(wait(lockReturned, seconds: 0.2) == .timedOut, "整体 write 未返回前 lock() 不得完成")

        store.releaseWriteCompletion()
        let result = try await commitResult
        #expect(result.revision == LedgerRevision(1))
        #expect(wait(lockReturned, seconds: 2) == .success, "整体 write 返回后 lock() 才生效")
        #expect(!access.isUnlocked)
    }

    @Test("事务体返回后、整体 write 返回前，engageWriteBarrier() 也不能穿越")
    func barrierCannotCrossWriteCompletionGap() async throws {
        let store = P2ProbeStore(snapshot: try makeSnapshot(), blocksWriteCompletion: true)
        let access = LedgerAccessGate(locked: false)
        let coordinator = LedgerCoordinator(store: store, access: access, idGenerator: { "probe" })
        let first = try await coordinator.prepare(command: .recordExpense(Self.expenseCommand(id: "e1")))
        let second = try await coordinator.prepare(command: .recordExpense(Self.expenseCommand(id: "e2")))

        async let commitResult = coordinator.commit(first)
        store.waitForWriteBodyReturned()

        let barrierDone = DispatchSemaphore(value: 0)
        DispatchQueue.global().async {
            access.engageWriteBarrier()
            barrierDone.signal()
        }
        #expect(wait(barrierDone, seconds: 0.2) == .timedOut, "整体 write 未返回前屏障不得生效")

        store.releaseWriteCompletion()
        _ = try await commitResult
        #expect(wait(barrierDone, seconds: 2) == .success, "整体 write 返回后屏障才生效")
        #expect(access.isWriteBarrierActive)

        // The barrier is now authoritative: a second, already-prepared plan refuses.
        let refusedCommit = await catchError {
            _ = try await coordinator.commit(second)
        }
        #expect(refusedCommit as? LedgerCoordinatorError == .writeBarrierActive)
        #expect(store.insertedTransactionCount == 1)
    }
}

// MARK: - Probe store

/// A minimal ``LedgerStorePort`` double. When `blocksWriteTransaction` is set, the
/// in-transaction `snapshot()` call parks until ``release()`` is called, which
/// keeps the coordinator's exclusive permit held so the test can observe ordering.
/// When `blocksWriteCompletion` is set, `performWrite` parks **after** the
/// synchronous body returns but before the async `performWrite` returns, which
/// models GRDB running `COMMIT` after `updates(db)` returns.
private final class P2ProbeStore: LedgerStorePort, @unchecked Sendable {
    let snapshotValue: LedgerSnapshot
    let blocksWriteTransaction: Bool
    let blocksWriteCompletion: Bool

    private let countLock = NSLock()
    private var insertedTransactions = 0

    private let transactionEntered = DispatchSemaphore(value: 0)
    private let releaseTransaction = DispatchSemaphore(value: 0)
    private let writeBodyReturned = DispatchSemaphore(value: 0)
    private let releaseWriteCompletionSignal = DispatchSemaphore(value: 0)

    init(
        snapshot: LedgerSnapshot,
        blocksWriteTransaction: Bool = false,
        blocksWriteCompletion: Bool = false
    ) {
        self.snapshotValue = snapshot
        self.blocksWriteTransaction = blocksWriteTransaction
        self.blocksWriteCompletion = blocksWriteCompletion
    }

    var insertedTransactionCount: Int {
        countLock.lock()
        defer { countLock.unlock() }
        return insertedTransactions
    }

    func recordInsertedTransaction() {
        countLock.lock()
        defer { countLock.unlock() }
        insertedTransactions += 1
    }

    func waitForTransactionEntry() { transactionEntered.wait() }
    func signalTransactionEntry() { transactionEntered.signal() }
    func waitForRelease() { releaseTransaction.wait() }
    func release() { releaseTransaction.signal() }

    func waitForWriteBodyReturned() { writeBodyReturned.wait() }
    func releaseWriteCompletion() { releaseWriteCompletionSignal.signal() }

    /// Synchronous helper so the async `performWrite` can park without calling the
    /// `noasync` `DispatchSemaphore.wait` directly (the body itself never awaits).
    private func blockUntilWriteCompletionReleased() {
        releaseWriteCompletionSignal.wait()
    }

    func currentRevision() async throws -> LedgerRevision { snapshotValue.revision }
    func readSnapshot() async throws -> LedgerSnapshot { snapshotValue }
    func readCategories(includeDeleted: Bool) async throws -> [CategoryDefinition] { [] }
    func readBudgets(includeDeleted: Bool) async throws -> [Budget] { [] }
    func readTransactions() async throws -> [Transaction] { [] }
    func poolBalances() async throws -> [PoolBalance] { [] }
    func businessTableCounts() async throws -> [String: Int] { [:] }
    func postingDeltaSum() async throws -> Money { .zero }

    func performWrite<T: Sendable>(
        authorizedBy authorization: LedgerWriteAuthorization,
        _ body: @Sendable (any LedgerWriteTransaction) throws -> T
    ) async throws -> T {
        _ = authorization
        let result = try body(P2ProbeWriteTransaction(store: self, snapshot: snapshotValue))
        // Mirror GRDB `DatabaseWriter.write`: the transaction body has returned, but
        // the surrounding async write (which runs COMMIT) has not returned yet.
        if blocksWriteCompletion {
            writeBodyReturned.signal()
            blockUntilWriteCompletionReleased()
        }
        return result
    }
}

private final class P2ProbeWriteTransaction: LedgerWriteTransaction, @unchecked Sendable {
    private let store: P2ProbeStore
    private let snapshotValue: LedgerSnapshot

    init(store: P2ProbeStore, snapshot: LedgerSnapshot) {
        self.store = store
        self.snapshotValue = snapshot
    }

    func currentRevision() throws -> LedgerRevision { snapshotValue.revision }

    func snapshot() throws -> LedgerSnapshot {
        if store.blocksWriteTransaction {
            store.signalTransactionEntry()
            store.waitForRelease()
        }
        return snapshotValue
    }

    func matchesFingerprint(_ stored: String, proposed: String) -> Bool { stored == proposed }
    func operation(idempotencyKey: String) throws -> OperationRecord? { nil }
    func insertOperation(_ operation: OperationRecord) throws {}
    func updateOperationResult(operationID: String, revision: LedgerRevision, summary: String) throws {}
    func setRevision(_ revision: LedgerRevision) throws {}
    func insertTransaction(_ transaction: Transaction) throws { store.recordInsertedTransaction() }
    func updateTransactionStates(_ states: [PlannedTransactionState]) throws {}
    func updateTransactions(_ transactions: [Transaction]) throws {}
    func replaceExpenseBudgetLinks(_ replacements: [PlannedExpenseLinksReplacement], operationID: String) throws {}
    func insertExpenseBudgetLinks(_ links: [ExpenseBudgetLink], operationID: String) throws {}
    func replaceIncomeAllocations(_ replacements: [PlannedIncomeAllocationsReplacement]) throws {}
    func insertIncomeAllocations(_ allocations: [IncomeAllocation]) throws {}
    func insertPostings(_ postings: [PlannedPosting], operationID: String, recordedAt: Date) throws {}
    func insertProvenance(
        lots: [PlannedLot],
        movements: [PlannedMovement],
        operationID: String,
        recordedAt: Date
    ) throws {}
    func createBudget(_ creation: PlannedBudgetCreation, operationID: String, recordedAt: Date) throws {}
    func adjustBudget(_ adjustment: PlannedBudgetAdjustment, operationID: String, recordedAt: Date) throws {}
    func updateBudgetLifecycle(
        _ lifecycle: PlannedBudgetLifecycle,
        operationID: String,
        recordedAt: Date
    ) throws {}
    func insertSettlements(
        _ creations: [PlannedSettlementCreation],
        operationID: String,
        recordedAt: Date
    ) throws {}
    func updateSettlements(_ updates: [PlannedSettlementUpdate]) throws {}
    func insertCategory(_ category: CategoryDefinition, recordedAt: Date) throws {}
    func updateCategory(_ category: CategoryDefinition, recordedAt: Date) throws {}
    func insertTrashGroups(_ groups: [TrashGroup]) throws {}
    func purgeMembers(_ members: [TrashMember]) throws {}
    func deleteTrashGroups(_ ids: [String]) throws {}
}
