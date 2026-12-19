import Foundation
import Testing

#if canImport(Abacus)
@testable import Abacus
#else
import AbacusInfrastructure
import AbacusUI
#endif
import AbacusCore

/// P4 savings view-model coverage: explicit same-source vs alternative selection
/// against a real SQLCipher ledger, failed/stale commits that keep the committed
/// balance and the draft, lock cleanup, late-result rejection and explicit
/// overflow/format failure (never a `try?` that treats a bad sum as valid).
@Suite("P4 储蓄视图模型与真实写入")
@MainActor
struct P4SavingsViewModelTests {
    // MARK: - Real DB end-to-end

    @Test("从储蓄页显式选择替代来源追回，DB 双池余额与统计同步更新")
    func explicitAlternativeEndToEnd() async throws {
        let harness = try P2Harness.make(name: "p4-savings-vm-e2e")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(id: "b1", name: "日常", cents: 10_000, start: P2.date(2026, 1, 1), end: P2.date(2026, 12, 31), on: P2.date(2026, 1, 1))
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.income(id: "i1", cents: 20_000, on: P2.date(2026, 1, 2), allocations: [(poolID: LedgerSchema.savingsPoolID, cents: 20_000)])
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e1", cents: 15_000, on: P2.date(2026, 2, 1), budgetIDs: ["b1"])
            ),
            confirmation: .confirmed
        )

        let queries = LedgerQueryService(reader: harness.coordinator)
        let session = LedgerSession()
        session.markUnlocked()
        let model = SavingsViewModel(queries: queries, writer: harness.coordinator, session: session)
        await model.load()

        let option = try #require(model.selectedRecovery)
        // Amounts default to empty (= 0); nothing is auto-selected.
        #expect(model.recoveryAmounts.isEmpty)
        #expect(!model.canSubmitRecovery)
        let savingsLot = try #require(option.alternativeSources.first { $0.poolID == LedgerSchema.savingsPoolID })
        model.recoveryAmounts[savingsLot.lotID] = "50.00"
        #expect(model.canSubmitRecovery)

        await model.recover()
        #expect(model.errorMessage == nil)
        #expect(model.successMessage != nil)

        let snapshot = try await harness.store.readSnapshot()
        #expect(try LedgerCalculator.poolBalance(poolID: LedgerSchema.savingsPoolID, postings: snapshot.postings) == Money(cents: 15_000))
        #expect(try LedgerCalculator.poolBalance(poolID: "pool-budget-b1", postings: snapshot.postings) == .zero)
        #expect(try ProvenanceResolver.unresolvedGaps(snapshot: snapshot, originalExpenseID: "e1").isEmpty)

        // Statistics still show only the original 150 expense.
        let stats = try await harness.coordinator.statistics(in: P2.range(P2.date(2026, 1, 1), P2.date(2026, 12, 31)))
        #expect(stats.grossExpense == Money(cents: 15_000))
        #expect(stats.income == Money(cents: 20_000))
    }

    // MARK: - Failure keeps balance and draft

    @Test("失败提交不改已提交余额、保留草稿")
    func failedCommitKeepsBalanceAndDraft() async throws {
        let option = Self.makeOption(gapCents: 5_000)
        let overview = Self.makeOverview(recoveryOptions: [option])
        let session = LedgerSession()
        session.markUnlocked()
        let writer = P4FailingWriter(error: LedgerCoordinatorError.stalePlan(
            expected: LedgerRevision(3), actual: LedgerRevision(4)
        ))
        let model = SavingsViewModel(queries: P4StaticQuery(overview: overview), writer: writer, session: session)
        await model.load()
        #expect(model.state.content?.revision == overview.revision)

        let lotID = try #require(option.alternativeSources.first?.lotID)
        model.recoveryAmounts[lotID] = "50.00"
        await model.recover()

        #expect(model.errorMessage != nil)
        #expect(model.successMessage == nil)
        // The committed content is untouched (no optimistic mutation).
        #expect(model.state.content?.revision == overview.revision)
        #expect(model.state.content?.savings.balance == overview.savings.balance)
        // The draft survives the failure.
        #expect(model.recoveryAmounts[lotID] == "50.00")
        #expect(model.recoveryKey == option.key)
        #expect(await writer.prepareAttempts == 1)
    }

    // MARK: - Lock cleanup / late result

    @Test("resetForLock 清空全部转移/追回表单并丢弃内容")
    func resetForLockClearsForms() async throws {
        let overview = Self.makeOverview(recoveryOptions: [Self.makeOption(gapCents: 5_000)])
        let session = LedgerSession()
        session.markUnlocked()
        let model = SavingsViewModel(
            queries: P4StaticQuery(overview: overview),
            writer: P4FailingWriter(error: LedgerCoordinatorError.databaseLocked),
            session: session
        )
        await model.load()
        model.transferSourceID = "pool-savings"
        model.transferDestinationID = "pool-unallocated"
        model.transferAmountText = "12.34"
        model.recoveryAmounts["lot-1"] = "5.00"

        model.resetForLock()

        #expect(model.transferSourceID.isEmpty)
        #expect(model.transferDestinationID.isEmpty)
        #expect(model.transferAmountText.isEmpty)
        #expect(model.recoveryKey.isEmpty)
        #expect(model.recoveryAmounts.isEmpty)
        #expect(model.state == .locked)
    }

    @Test("锁后异步迟到结果不回写敏感数据")
    func lateResultAfterLockIsDropped() async throws {
        let session = LedgerSession()
        session.markUnlocked()
        let query = P4GatedQuery(overview: Self.makeOverview(recoveryOptions: []))
        let model = SavingsViewModel(
            queries: query,
            writer: P4FailingWriter(error: LedgerCoordinatorError.databaseLocked),
            session: session
        )
        let task = Task { await model.load() }
        await query.waitUntilEntered()
        session.lock()
        model.resetForLock()
        await query.release()
        _ = await task.value

        #expect(model.state == .locked)
        #expect(model.state.content == nil)
        #expect(model.recoveryAmounts.isEmpty)
    }

    // MARK: - Explicit overflow / format failure

    @Test("格式非法与累计溢出都明确失败，不当作合法总和")
    func invalidAndOverflowFailExplicitly() async throws {
        let option = Self.makeOption(gapCents: 5_000, candidateAvailableCents: Int64.max)
        let overview = Self.makeOverview(recoveryOptions: [option])
        let session = LedgerSession()
        session.markUnlocked()
        let writer = P4FailingWriter(error: LedgerCoordinatorError.databaseLocked)
        let model = SavingsViewModel(queries: P4StaticQuery(overview: overview), writer: writer, session: session)
        await model.load()

        let candidateID = try #require(option.candidates.first?.lotID)
        model.recoveryAmounts[candidateID] = "not-a-number"
        #expect(model.recoveryTotalState == .invalidFormat(lotID: candidateID))
        #expect(!model.canSubmitRecovery)
        await model.recover()
        #expect(model.errorMessage != nil)
        #expect(await writer.prepareAttempts == 0)

        // Two Int64.max amounts overflow rather than silently wrapping/saturating.
        let option2 = Self.makeOption(
            gapCents: 5_000,
            candidates: [
                (lotID: "lot-a", availableCents: Int64.max),
                (lotID: "lot-b", availableCents: Int64.max),
            ]
        )
        let model2 = SavingsViewModel(
            queries: P4StaticQuery(overview: Self.makeOverview(recoveryOptions: [option2])),
            writer: writer,
            session: session
        )
        await model2.load()
        model2.recoveryAmounts["lot-a"] = "92233720368547758.07"
        model2.recoveryAmounts["lot-b"] = "92233720368547758.07"
        #expect(model2.recoveryTotalState == .overflow)
        #expect(!model2.canSubmitRecovery)
        await model2.recover()
        #expect(model2.errorMessage != nil)
    }

    // MARK: - Fixtures

    private static func makeOption(
        gapCents: Int64,
        candidateAvailableCents: Int64 = 0,
        candidates: [(lotID: String, availableCents: Int64)]? = nil
    ) -> RecoveryOptions {
        let candidateList: [RecoverableCandidate]
        if let candidates {
            candidateList = candidates.map {
                RecoverableCandidate(poolID: "pool-budget-b1", lotID: $0.lotID, recoverable: Money(cents: $0.availableCents))
            }
        } else if candidateAvailableCents > 0 {
            candidateList = [RecoverableCandidate(poolID: "pool-budget-b1", lotID: "candidate-1", recoverable: Money(cents: candidateAvailableCents))]
        } else {
            candidateList = []
        }
        return RecoveryOptions(
            originalExpenseID: "e1",
            expenseAmount: Money(cents: 15_000),
            expenseDate: P2.date(2026, 2, 1),
            targetPoolID: "pool-budget-b1",
            targetPoolName: "日常",
            deficitID: "deficit-1",
            invalidSourceLotIDs: ["root-1"],
            unresolvedGap: Money(cents: gapCents),
            candidates: candidateList,
            alternativeSources: [AlternativeSource(poolID: LedgerSchema.savingsPoolID, lotID: "savings-lot-1", available: Money(cents: 20_000))]
        )
    }

    private static func makeOverview(recoveryOptions: [RecoveryOptions]) -> SavingsOverview {
        SavingsOverview(
            revision: LedgerRevision(3),
            savings: FundPoolOption(id: LedgerSchema.savingsPoolID, kind: .savings, name: "储蓄", balance: Money(cents: 20_000)),
            unallocated: FundPoolOption(id: LedgerSchema.unallocatedPoolID, kind: .unallocated, name: "未分配资金", balance: .zero),
            transferSources: [
                FundPoolOption(id: LedgerSchema.savingsPoolID, kind: .savings, name: "储蓄", balance: Money(cents: 20_000)),
            ],
            transferDestinations: [
                FundPoolOption(id: LedgerSchema.savingsPoolID, kind: .savings, name: "储蓄", balance: Money(cents: 20_000)),
                FundPoolOption(id: LedgerSchema.unallocatedPoolID, kind: .unallocated, name: "未分配资金", balance: .zero),
                FundPoolOption(id: "pool-budget-b1", kind: .budget, name: "日常", balance: Money(cents: -5_000)),
            ],
            poolNames: [
                LedgerSchema.savingsPoolID: "储蓄",
                LedgerSchema.unallocatedPoolID: "未分配资金",
                "pool-budget-b1": "日常",
            ],
            recoveryOptions: recoveryOptions
        )
    }
}

// MARK: - Fakes

/// A static query port returning one fixed overview.
private actor P4StaticQuery: LedgerQuerying {
    private let overviewValue: SavingsOverview

    init(overview: SavingsOverview) {
        self.overviewValue = overview
    }

    func overview() async throws -> OverviewSnapshot {
        throw LedgerCoordinatorError.databaseLocked
    }
    func ledgerEntries() async throws -> [LedgerEntryRow] { [] }
    func budgetSummaries() async throws -> [BudgetProgress] { [] }
    func categoryRows() async throws -> [CategoryRow] { [] }
    func quickEntryOptions() async throws -> QuickEntryOptions {
        QuickEntryOptions(categories: [], budgets: [], refundableExpenses: [])
    }
    func savingsOverview() async throws -> SavingsOverview { overviewValue }
}

/// A query whose `savingsOverview` blocks until released, to deterministically
/// land a late result after a lock.
private actor P4GatedQuery: LedgerQuerying {
    private let overviewValue: SavingsOverview
    private var gate: CheckedContinuation<Void, Never>?
    private var entered: [CheckedContinuation<Void, Never>] = []
    private var released = false

    init(overview: SavingsOverview) {
        self.overviewValue = overview
    }

    func waitUntilEntered() async {
        if gate != nil || released { return }
        await withCheckedContinuation { entered.append($0) }
    }

    func release() {
        released = true
        gate?.resume()
        gate = nil
    }

    func overview() async throws -> OverviewSnapshot {
        throw LedgerCoordinatorError.databaseLocked
    }
    func ledgerEntries() async throws -> [LedgerEntryRow] { [] }
    func budgetSummaries() async throws -> [BudgetProgress] { [] }
    func categoryRows() async throws -> [CategoryRow] { [] }
    func quickEntryOptions() async throws -> QuickEntryOptions {
        QuickEntryOptions(categories: [], budgets: [], refundableExpenses: [])
    }
    func savingsOverview() async throws -> SavingsOverview {
        await withCheckedContinuation { continuation in
            if released {
                continuation.resume()
            } else {
                gate = continuation
                let waiters = entered
                entered.removeAll()
                for waiter in waiters { waiter.resume() }
            }
        }
        return overviewValue
    }
}

/// A write port that always fails and counts prepare attempts.
private actor P4FailingWriter: LedgerWriting {
    private let failure: any Error
    private(set) var prepareAttempts = 0

    init(error: any Error) {
        self.failure = error
    }

    func prepare(command: LedgerCommand, idempotencyKey: String?) async throws -> PreparedChange {
        prepareAttempts += 1
        throw failure
    }

    func commit(_ prepared: PreparedChange, confirmation: UserConfirmation) async throws -> CommitResult {
        throw failure
    }
}
