import Foundation
import Testing

#if canImport(Abacus)
@testable import Abacus
#else
import AbacusInfrastructure
import AbacusUI
#endif
import AbacusCore

/// P3 view-model tests: no optimistic balances, lock clears drafts and drops late
/// results, rapid routing keeps the last route, and STALE_PLAN re-previews instead
/// of auto-accepting risk.
@Suite("P3 ViewModel 与导航")
struct P3ViewModelTests {
    private let fixedNow = P3.instant(2026, 9, 22, 12)

    private func sampleOverview(todayExpense: Int64 = 3_800) -> OverviewSnapshot {
        OverviewSnapshot(
            revision: LedgerRevision(3),
            today: P3.date(2026, 9, 22),
            todayExpense: Money(cents: todayExpense),
            todayExpenseCount: 1,
            monthExpense: Money(cents: 48_800),
            savingsBalance: Money(cents: 200_000),
            last7Days: [DailyExpense(date: P3.date(2026, 9, 22), amount: Money(cents: todayExpense))],
            activeBudgets: [],
            recentTransactions: [
                RecentTransaction(
                    id: "e1", type: .expense, amount: Money(cents: todayExpense),
                    accountingDate: P3.date(2026, 9, 22), categoryName: "餐饮",
                    budgetNames: [], note: "午餐"
                ),
            ]
        )
    }

    private func sampleOptions() -> QuickEntryOptions {
        QuickEntryOptions(
            categories: [CategoryOption(id: "cat-food", name: "餐饮", icon: "fork.knife")],
            budgets: [
                BudgetOption(
                    id: "b1", name: "日常预算", remaining: Money(cents: 100_000),
                    issued: Money(cents: 100_000),
                    startDate: P3.date(2026, 9, 1), endDate: P3.date(2026, 9, 30), isActive: true
                ),
            ],
            refundableExpenses: []
        )
    }

    /// A ledger with one active budget funded with `cents` (default 20 元). A
    /// negative adjustment (or an expense) larger than the balance forces the
    /// overdraft preview both `/budgets` and quick entry gate behind an alert.
    private func budgetSnapshot(
        budgetID: String = "b1",
        cents: Int64 = 2_000
    ) throws -> LedgerSnapshot {
        let pool = try Pool(
            id: LedgerPoolIDs.budgetPool(budgetID),
            kind: .budget,
            budgetID: budgetID
        )
        let budget = try Budget(
            id: budgetID,
            name: "小额预算",
            poolID: pool.id,
            startDate: P3.date(2026, 9, 1),
            endDate: P3.date(2026, 9, 30),
            status: .active
        )
        let funding = try Posting(
            id: "posting-\(budgetID)-funding",
            operationID: "op-\(budgetID)-funding",
            poolID: pool.id,
            delta: Money(cents: cents),
            effectiveDate: P3.date(2026, 9, 1)
        )
        // P4: a committed snapshot always carries provenance, so the funding gets
        // its real root fragment. A later negative adjustment then consumes it and
        // records a deficit for the uncovered remainder.
        let lot = try FundLot(
            id: "seed-lot-\(budgetID)",
            poolID: pool.id,
            originalAmount: Money(cents: cents),
            originOperationID: "op-\(budgetID)-funding",
            issuedOn: P3.date(2026, 9, 1)
        )
        let issue = try LotMovement(
            id: "seed-mv-\(budgetID)",
            lotID: lot.id,
            poolID: pool.id,
            operationID: "op-\(budgetID)-funding",
            kind: .issue,
            amount: Money(cents: cents),
            effectiveDate: P3.date(2026, 9, 1)
        )
        return LedgerSnapshot(
            revision: LedgerRevision(3),
            pools: [pool],
            budgets: [budget],
            postings: [funding],
            lots: [lot],
            movements: [issue]
        )
    }

    // MARK: - No optimistic balance

    @Test("提交失败不更新任何余额：Overview 仍是上一次已提交快照")
    @MainActor
    func failedCommitLeavesCommittedStateUntouched() async {
        let session = LedgerSession()
        let query = P3FakeQuery(overview: sampleOverview(), options: sampleOptions())
        let writer = P3FakeWriter(failure: LedgerCoordinatorError.planImpactChanged)
        let overview = OverviewViewModel(queries: query, session: session, now: { fixedNow })
        await overview.load()
        let committed = overview.state.content
        #expect(committed != nil)

        let model = QuickEntryViewModel(
            queries: query, writer: writer, session: session, now: { fixedNow }
        )
        model.draft = QuickEntryDraft(kind: .expense, amountText: "38", occurredAt: fixedNow)
        await model.save()

        #expect(model.errorMessage != nil)
        #expect(model.lastCommit == nil)
        #expect(overview.state.content == committed, "失败不得乐观更新余额")
        #expect(await writer.commitCallCount == 1)
    }

    // MARK: - Duplicate taps

    @Test("快速连点保存只提交一次")
    @MainActor
    func doubleTapSavesOnce() async {
        let session = LedgerSession()
        let query = P3FakeQuery(overview: sampleOverview(), options: sampleOptions())
        let writer = P3FakeWriter()
        await writer.enableCommitGate()

        let model = QuickEntryViewModel(
            queries: query, writer: writer, session: session, now: { fixedNow }
        )
        model.draft = QuickEntryDraft(kind: .expense, amountText: "38", occurredAt: fixedNow)

        let first = Task { await model.save() }
        await writer.waitUntilCommitEntered()
        let second = Task { await model.save() }
        await Task.yield()
        await writer.releaseCommitGate()
        await first.value
        await second.value

        #expect(await writer.commitCallCount == 1)
        #expect(model.lastCommit != nil)
    }

    // MARK: - STALE_PLAN

    @Test("STALE_PLAN 重新预览而不自动接受风险")
    @MainActor
    func stalePlanRepreviews() async {
        let session = LedgerSession()
        let query = P3FakeQuery(overview: sampleOverview(), options: sampleOptions())
        let writer = P3FakeWriter(staleCount: 1)
        let model = QuickEntryViewModel(
            queries: query, writer: writer, session: session, now: { fixedNow }
        )
        model.draft = QuickEntryDraft(kind: .expense, amountText: "38", occurredAt: fixedNow)
        await model.save()

        #expect(model.lastCommit != nil)
        #expect(await writer.prepareCallCount == 2, "stale 后必须重新 prepare")
        #expect(await writer.commitCallCount == 2)
    }

    // MARK: - Lock

    @Test("锁定清空快速记账草稿与待确认计划")
    @MainActor
    func lockClearsDraftAndPreparedPlan() async {
        let session = LedgerSession()
        let query = P3FakeQuery(overview: sampleOverview(), options: sampleOptions())
        let writer = P3FakeWriter()
        let model = QuickEntryViewModel(
            queries: query, writer: writer, session: session, now: { fixedNow }
        )
        model.draft = QuickEntryDraft(kind: .expense, amountText: "38", occurredAt: fixedNow, note: "秘密")

        session.lock()
        model.resetForLock()

        #expect(model.draft.amountText.isEmpty)
        #expect(model.draft.note.isEmpty)
        #expect(model.pendingConfirmation == nil)
        #expect(model.state.isLocked)
    }

    @Test("锁定后晚到的查询结果不覆盖 locked 状态")
    @MainActor
    func lateQueryCannotLeakAfterLock() async {
        let session = LedgerSession()
        let query = P3FakeQuery(overview: sampleOverview(), options: sampleOptions())
        await query.enableOverviewGate()
        let model = OverviewViewModel(queries: query, session: session, now: { fixedNow })

        let load = Task { await model.load() }
        await query.waitUntilOverviewEntered()

        session.lock()
        model.resetForLock()
        await query.releaseOverviewGate()
        await load.value

        #expect(model.state.isLocked)
        #expect(model.state.content == nil)
    }

    @Test("锁定账本后查询抛 DATABASE_LOCKED 并映射为 locked")
    @MainActor
    func lockedQueryMapsToLockedState() async {
        let session = LedgerSession()
        let query = P3FakeQuery(
            overview: sampleOverview(),
            options: sampleOptions(),
            overviewError: LedgerCoordinatorError.databaseLocked
        )
        let model = OverviewViewModel(queries: query, session: session, now: { fixedNow })
        await model.load()
        #expect(model.state.isLocked)
    }

    // MARK: - In-flight writes vs. lock (real concurrency)

    @Test("保存挂起期间锁定：晚到的 prepare 结果不复活草稿/待确认/onSaved")
    @MainActor
    func lockDuringPrepareDiscardsLatePlan() async {
        let session = LedgerSession()
        let query = P3FakeQuery(overview: sampleOverview(), options: sampleOptions())
        let writer = P3FakeWriter()
        await writer.enablePrepareGate()
        let model = QuickEntryViewModel(queries: query, writer: writer, session: session, now: { fixedNow })
        model.draft = QuickEntryDraft(kind: .expense, amountText: "38", occurredAt: fixedNow, note: "秘密")
        var savedCount = 0
        model.onSaved = { savedCount += 1 }

        let save = Task { await model.save() }
        await writer.waitUntilPrepareEntered()

        session.lock()
        model.resetForLock()
        await writer.releasePrepareGate()
        await save.value

        #expect(model.state.isLocked)
        #expect(model.draft.amountText.isEmpty)
        #expect(model.draft.note.isEmpty)
        #expect(model.pendingConfirmation == nil)
        #expect(model.lastCommit == nil)
        #expect(model.errorMessage == nil, "锁定后不得再把旧会话的错误写回 UI")
        #expect(savedCount == 0, "锁定后不得回调 onSaved 让总览复活")
        #expect(await writer.commitCallCount == 0, "锁定后不得继续提交旧计划")
        #expect(!model.isSaving)
    }

    @Test("提交挂起期间锁定：已提交事务不回滚，但 UI 丢弃结果且不触发 onSaved")
    @MainActor
    func lockDuringCommitDiscardsLateResult() async {
        let session = LedgerSession()
        let query = P3FakeQuery(overview: sampleOverview(), options: sampleOptions())
        let writer = P3FakeWriter()
        await writer.enableCommitGate()
        let model = QuickEntryViewModel(queries: query, writer: writer, session: session, now: { fixedNow })
        model.draft = QuickEntryDraft(kind: .expense, amountText: "38", occurredAt: fixedNow, note: "秘密")
        var savedCount = 0
        model.onSaved = { savedCount += 1 }

        let save = Task { await model.save() }
        await writer.waitUntilCommitEntered()

        session.lock()
        model.resetForLock()
        await writer.releaseCommitGate()
        await save.value

        #expect(await writer.commitCallCount == 1, "底层提交已经发生，不能也不应因 UI 锁定而回滚")
        #expect(model.lastCommit == nil, "UI 必须丢弃锁定后的旧会话提交结果")
        #expect(model.state.isLocked)
        #expect(model.draft.amountText.isEmpty)
        #expect(model.errorMessage == nil)
        #expect(savedCount == 0)
        #expect(!model.isSaving)
    }

    @Test("预算创建在 prepare 挂起时锁定：不提交、不进入待确认、状态锁定")
    @MainActor
    func lockDuringBudgetPrepareIsDiscarded() async {
        let session = LedgerSession()
        let query = P3FakeQuery(overview: sampleOverview(), options: sampleOptions())
        let writer = P3FakeWriter()
        await writer.enablePrepareGate()
        let model = BudgetsViewModel(queries: query, writer: writer, session: session, now: { fixedNow })
        model.newName = "小额预算"
        model.newAmountText = "20"

        let create = Task { await model.createBudget() }
        await writer.waitUntilPrepareEntered()

        session.lock()
        model.resetForLock()
        await writer.releasePrepareGate()
        await create.value

        #expect(model.state.isLocked)
        #expect(model.pendingConfirmation == nil)
        #expect(model.errorMessage == nil)
        #expect(!model.isSaving)
        #expect(await writer.commitCallCount == 0)
    }

    @Test("分类新增在 prepare 挂起时锁定：不提交、不清空输入、状态锁定")
    @MainActor
    func lockDuringCategoryPrepareIsDiscarded() async {
        let session = LedgerSession()
        let query = P3FakeQuery(overview: sampleOverview(), options: sampleOptions())
        let writer = P3FakeWriter()
        await writer.enablePrepareGate()
        let model = CategoriesViewModel(queries: query, writer: writer, session: session, now: { fixedNow })
        model.newCategoryName = "宠物"

        let add = Task { await model.addCategory() }
        await writer.waitUntilPrepareEntered()

        session.lock()
        model.resetForLock()
        await writer.releasePrepareGate()
        await add.value

        #expect(model.state.isLocked)
        #expect(model.errorMessage == nil)
        #expect(!model.isSaving)
        #expect(await writer.commitCallCount == 0)
        #expect(model.newCategoryName == "宠物", "锁定只丢弃旧会话结果，不得清空用户输入")
    }

    // MARK: - Alert dismissal vs. explicit confirmation (ordering regression)

    @Test("预算超支：dismissal setter 先于确认动作仍提交一次")
    @MainActor
    func budgetConfirmCommitsWhenDismissalRunsBeforeAction() async throws {
        let session = LedgerSession()
        let query = P3FakeQuery(overview: sampleOverview(), options: sampleOptions())
        let writer = P3FakeWriter(snapshot: try budgetSnapshot())
        let model = BudgetsViewModel(queries: query, writer: writer, session: session, now: { fixedNow })

        await model.adjust(budgetID: "b1", newName: nil, newEndDate: nil, amountDeltaText: "-50")
        #expect(model.pendingConfirmation != nil)
        #expect(await writer.commitCallCount == 0, "预览阶段不得写入")

        // SwiftUI first writes `false` through the isPresented binding (its
        // setter only drops the presentation); the confirm button's Task body
        // then runs. The synchronous capture must still find the prepared plan.
        model.dismissConfirmation()
        model.beginConfirmation()
        await model.confirmPending()

        #expect(await writer.commitCallCount == 1)
        #expect(await writer.lastConfirmation == .confirmed)
        #expect(model.pendingConfirmation == nil)
        #expect(model.errorMessage == nil)
    }

    @Test("预算超支：确认动作先捕获、dismissal 后到仍提交一次")
    @MainActor
    func budgetConfirmCommitsWhenDismissalRunsAfterAction() async throws {
        let session = LedgerSession()
        let query = P3FakeQuery(overview: sampleOverview(), options: sampleOptions())
        let writer = P3FakeWriter(snapshot: try budgetSnapshot())
        let model = BudgetsViewModel(queries: query, writer: writer, session: session, now: { fixedNow })

        await model.adjust(budgetID: "b1", newName: nil, newEndDate: nil, amountDeltaText: "-50")
        #expect(model.pendingConfirmation != nil)

        model.beginConfirmation()
        model.dismissConfirmation()
        await model.confirmPending()

        #expect(await writer.commitCallCount == 1)
        #expect(await writer.lastConfirmation == .confirmed)
        #expect(model.pendingConfirmation == nil)
    }

    @Test("预算超支：显式取消零写入，随后误触发确认也不提交")
    @MainActor
    func budgetCancelWritesNothing() async throws {
        let session = LedgerSession()
        let query = P3FakeQuery(overview: sampleOverview(), options: sampleOptions())
        let writer = P3FakeWriter(snapshot: try budgetSnapshot())
        let model = BudgetsViewModel(queries: query, writer: writer, session: session, now: { fixedNow })

        await model.adjust(budgetID: "b1", newName: nil, newEndDate: nil, amountDeltaText: "-50")
        #expect(model.pendingConfirmation != nil)

        model.cancelPending()
        // The binding's dismissal write arrives after the explicit cancel.
        model.dismissConfirmation()
        await model.confirmPending()

        #expect(await writer.commitCallCount == 0)
        #expect(model.pendingConfirmation == nil)
        #expect(model.errorMessage == nil)
    }

    @Test("快速记账超支：dismissal setter 先于确认动作仍提交一次")
    @MainActor
    func quickEntryConfirmCommitsWhenDismissalRunsBeforeAction() async throws {
        let session = LedgerSession()
        let query = P3FakeQuery(overview: sampleOverview(), options: sampleOptions())
        let writer = P3FakeWriter(snapshot: try budgetSnapshot())
        let model = QuickEntryViewModel(queries: query, writer: writer, session: session, now: { fixedNow })
        model.draft = QuickEntryDraft(
            kind: .expense,
            amountText: "50",
            occurredAt: fixedNow,
            budgetIDs: ["b1"]
        )

        await model.save()
        #expect(model.pendingConfirmation != nil)
        #expect(await writer.commitCallCount == 0, "预览阶段不得写入")

        model.dismissConfirmation()
        model.beginConfirmation()
        await model.confirmPending()

        #expect(await writer.commitCallCount == 1)
        #expect(await writer.lastConfirmation == .confirmed)
        #expect(model.lastCommit != nil)
    }

    @Test("快速记账超支：显式取消零写入")
    @MainActor
    func quickEntryCancelWritesNothing() async throws {
        let session = LedgerSession()
        let query = P3FakeQuery(overview: sampleOverview(), options: sampleOptions())
        let writer = P3FakeWriter(snapshot: try budgetSnapshot())
        let model = QuickEntryViewModel(queries: query, writer: writer, session: session, now: { fixedNow })
        model.draft = QuickEntryDraft(
            kind: .expense,
            amountText: "50",
            occurredAt: fixedNow,
            budgetIDs: ["b1"]
        )

        await model.save()
        #expect(model.pendingConfirmation != nil)

        model.cancelPending()
        await model.confirmPending()

        #expect(await writer.commitCallCount == 0)
        #expect(model.lastCommit == nil)
        #expect(model.pendingConfirmation == nil)
    }

    // MARK: - Routing

    @Test("快速连续切页最终路由正确且不失步")
    @MainActor
    func rapidRoutingEndsOnLastRoute() {
        let coordinator = NavigationCoordinator()
        coordinator.select(.ledger)
        coordinator.select(.budgets)
        coordinator.select(.categories)
        coordinator.select(.overview)
        coordinator.select(.budgets)
        #expect(coordinator.route == .budgets)
        #expect(coordinator.transitionCount == 5)
    }
}

// MARK: - Fakes

/// A configurable in-memory query port with an optional suspend/resume gate so a
/// test can deterministically land a late result after a lock.
actor P3FakeQuery: LedgerQuerying {
    private let overviewValue: OverviewSnapshot
    private let optionsValue: QuickEntryOptions
    private let overviewError: (any Error)?
    private var overviewGateEnabled = false
    private var overviewGate: CheckedContinuation<Void, Never>?
    private var enteredWaiters: [CheckedContinuation<Void, Never>] = []

    init(
        overview: OverviewSnapshot,
        options: QuickEntryOptions,
        overviewError: (any Error)? = nil
    ) {
        self.overviewValue = overview
        self.optionsValue = options
        self.overviewError = overviewError
    }

    func enableOverviewGate() { overviewGateEnabled = true }

    func waitUntilOverviewEntered() async {
        if overviewGate != nil { return }
        await withCheckedContinuation { enteredWaiters.append($0) }
    }

    func releaseOverviewGate() {
        overviewGate?.resume()
        overviewGate = nil
    }

    func overview() async throws -> OverviewSnapshot {
        if let overviewError { throw overviewError }
        if overviewGateEnabled {
            await withCheckedContinuation { continuation in
                overviewGate = continuation
                let waiters = enteredWaiters
                enteredWaiters.removeAll()
                for waiter in waiters { waiter.resume() }
            }
        }
        return overviewValue
    }

    func ledgerEntries() async throws -> [LedgerEntryRow] { [] }
    func budgetSummaries() async throws -> [BudgetProgress] { [] }
    func categoryRows() async throws -> [CategoryRow] { [] }
    func quickEntryOptions() async throws -> QuickEntryOptions { optionsValue }
    func savingsOverview() async throws -> SavingsOverview {
        SavingsOverview(
            revision: overviewValue.revision,
            savings: FundPoolOption(id: "pool-savings", kind: .savings, name: "储蓄", balance: .zero),
            unallocated: FundPoolOption(id: "pool-unallocated", kind: .unallocated, name: "未分配资金", balance: .zero),
            transferSources: [],
            transferDestinations: [],
            poolNames: [:],
            recoveryOptions: []
        )
    }
}

/// A configurable write port that never touches a database.
actor P3FakeWriter: LedgerWriting {
    private var staleRemaining: Int
    private let failure: (any Error)?
    /// The ledger facts `prepare` sees. Defaults to an empty ledger, which keeps
    /// every pre-existing test unchanged; confirmation tests seed a budget here.
    private let snapshot: LedgerSnapshot
    private var commitGateEnabled = false
    private var commitGate: CheckedContinuation<Void, Never>?
    private var enteredWaiters: [CheckedContinuation<Void, Never>] = []
    private var prepareGateEnabled = false
    private var prepareGate: CheckedContinuation<Void, Never>?
    private var prepareEnteredWaiters: [CheckedContinuation<Void, Never>] = []

    private(set) var prepareCallCount = 0
    private(set) var commitCallCount = 0
    /// The confirmation supplied to the most recent ``commit(_:confirmation:)``.
    private(set) var lastConfirmation: UserConfirmation?

    init(
        staleCount: Int = 0,
        failure: (any Error)? = nil,
        snapshot: LedgerSnapshot = LedgerSnapshot(revision: LedgerRevision(0))
    ) {
        self.staleRemaining = staleCount
        self.failure = failure
        self.snapshot = snapshot
    }

    func enableCommitGate() { commitGateEnabled = true }

    func waitUntilCommitEntered() async {
        if commitGate != nil { return }
        await withCheckedContinuation { enteredWaiters.append($0) }
    }

    func releaseCommitGate() {
        commitGate?.resume()
        commitGate = nil
    }

    func enablePrepareGate() { prepareGateEnabled = true }

    func waitUntilPrepareEntered() async {
        if prepareGate != nil { return }
        await withCheckedContinuation { prepareEnteredWaiters.append($0) }
    }

    func releasePrepareGate() {
        prepareGate?.resume()
        prepareGate = nil
    }

    func prepare(command: LedgerCommand, idempotencyKey: String?) async throws -> PreparedChange {
        prepareCallCount += 1
        if prepareGateEnabled {
            await withCheckedContinuation { continuation in
                prepareGate = continuation
                let waiters = prepareEnteredWaiters
                prepareEnteredWaiters.removeAll()
                for waiter in waiters { waiter.resume() }
            }
        }
        let snapshot = self.snapshot
        let plan = try ImpactPlanner.prepare(command: command, snapshot: snapshot)
        return PreparedChange(
            plan: plan,
            session: LedgerSessionID(value: "fake-session"),
            idempotencyKey: idempotencyKey ?? command.commandID
        )
    }

    func commit(_ prepared: PreparedChange, confirmation: UserConfirmation) async throws -> CommitResult {
        commitCallCount += 1
        lastConfirmation = confirmation
        if commitGateEnabled {
            await withCheckedContinuation { continuation in
                commitGate = continuation
                let waiters = enteredWaiters
                enteredWaiters.removeAll()
                for waiter in waiters { waiter.resume() }
            }
        }
        if staleRemaining > 0 {
            staleRemaining -= 1
            throw LedgerCoordinatorError.stalePlan(expected: LedgerRevision(0), actual: LedgerRevision(1))
        }
        if let failure { throw failure }
        return CommitResult(
            operationID: "op-fake",
            revision: LedgerRevision(1),
            commandFingerprint: prepared.plan.commandFingerprint,
            createdTransactionIDs: prepared.plan.transactions.map(\.id),
            idempotentReplay: false
        )
    }
}
