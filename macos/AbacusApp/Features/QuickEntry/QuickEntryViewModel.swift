import AbacusCore
import Foundation
import Observation

/// A pending explicit confirmation for a risky plan (currently an overdraft).
public struct QuickEntryConfirmation: Sendable, Equatable {
    public let overdraftTotal: Money
    public let warnings: [OverdraftWarning]

    public init(overdraftTotal: Money, warnings: [OverdraftWarning]) {
        self.overdraftTotal = overdraftTotal
        self.warnings = warnings
    }
}

/// Quick-entry screen model (requirements §4.4/§5).
///
/// Every save runs the single prepare → (explicit confirm) → commit pipeline and
/// then asks the overview to re-query. A failed commit leaves the last committed
/// state untouched — there is no optimistic balance anywhere in this model.
@MainActor
@Observable
public final class QuickEntryViewModel {
    public private(set) var state: ViewState<QuickEntryOptions> = .loading
    public private(set) var isSaving = false
    public private(set) var pendingConfirmation: QuickEntryConfirmation?
    public private(set) var errorMessage: String?
    public private(set) var lastCommit: CommitResult?
    public private(set) var recurringOccurrenceID: String?
    public var draft: QuickEntryDraft
    /// Called after a successful commit so the overview can re-query.
    public var onSaved: (@MainActor () -> Void)?

    private let queries: any LedgerQuerying
    private let writer: any LedgerWriting
    private let session: LedgerSession
    private let now: @MainActor () -> Date

    private var prepared: PreparedChange?
    private var commandID: String?
    /// The plan captured by the user's explicit confirmation.
    ///
    /// SwiftUI performs the `.alert` dismissal by writing `false` through the
    /// `isPresented` binding, whose setter calls `dismissConfirmation()` and only
    /// drops the presentation. Holding the confirmed plan separately lets the
    /// async commit run even after that dismissal, without depending on `Task`
    /// scheduling order.
    private var confirmedPlan: PreparedChange?
    private var loadToken = 0
    private var staleRetryCount = 0

    public init(
        queries: any LedgerQuerying,
        writer: any LedgerWriting,
        session: LedgerSession,
        now: @escaping @MainActor () -> Date = { Date() }
    ) {
        self.queries = queries
        self.writer = writer
        self.session = session
        self.now = now
        self.draft = QuickEntryDraft(occurredAt: now())
    }

    public private(set) var settlementPreviews: [SettlementRecoveryPreview] = []
    public private(set) var recoveryPoolNames: [String: String] = [:]
    public var recoveryAmounts: [String: String] = [:]

    public static func recoveryKey(_ source: SettlementSourceCandidate) -> String {
        "\(source.settlementID)#\(source.lotID)#\(source.isAlternative)"
    }

    public func loadRecoverySources() async {
        guard let querying = queries as? any LedgerSettlementQuerying else { return }
        let generation = session.generation
        let ids = draft.budgetIDs
        do {
            var previews: [SettlementRecoveryPreview] = []
            for id in ids {
                do { previews.append(try await querying.settlementRecoveryPreview(budgetID: id)) }
                catch LedgerInputViolation.unknownSettlement { }
            }
            let savings = try await queries.savingsOverview()
            guard isCurrent(generation), ids == draft.budgetIDs else { return }
            settlementPreviews = previews
            recoveryPoolNames = savings.poolNames
            recoveryAmounts = [:]
        } catch {
            guard isCurrent(generation) else { return }
            handle(error)
        }
    }

    private func selectedRecoveries() throws -> [SettlementRecoverySelection] {
        try settlementPreviews.filter { draft.budgetIDs.contains($0.budgetID) }.flatMap { preview in
            try (preview.sameSourceCandidates + preview.alternativeSources).compactMap { source in
                let text = (recoveryAmounts[Self.recoveryKey(source)] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                guard !text.isEmpty else { return nil }
                guard let amount = Money(decimalString: text), amount.isPositive, amount <= source.available else {
                    throw DraftValidationError.invalidAmount(text)
                }
                return SettlementRecoverySelection(settlementID: source.settlementID, rootLotID: source.rootLotID,
                    poolID: source.poolID, lotID: source.lotID, amount: amount, isAlternative: source.isAlternative)
            }
        }
    }

    // MARK: - Options

    public func load() async {
        loadToken += 1
        let token = loadToken
        let generation = session.generation
        if state.content == nil {
            state = .loading
        }
        do {
            let options = try await queries.quickEntryOptions()
            guard token == loadToken, generation == session.generation, !session.isLocked else { return }
            state = .content(options)
        } catch {
            guard token == loadToken, generation == session.generation, !session.isLocked else { return }
            if let coordinatorError = error as? LedgerCoordinatorError, coordinatorError == .databaseLocked {
                state = .locked
            } else {
                state = .error(LedgerUserError(error))
            }
        }
    }

    // MARK: - Starting a draft

    public func startExpense(budgetID: String? = nil) {
        recurringOccurrenceID = nil
        draft = QuickEntryDraft(kind: .expense, occurredAt: now())
        if let budgetID {
            draft.budgetIDs = [budgetID]
        }
        resetFlowState()
    }

    public func startIncome() {
        recurringOccurrenceID = nil
        draft = QuickEntryDraft(kind: .income, occurredAt: now(), incomeSplits: [
            IncomeSplitDraft(kind: .unallocated, amountText: ""),
        ])
        resetFlowState()
    }

    public func startRefund(expenseID: String) {
        recurringOccurrenceID = nil
        draft = QuickEntryDraft(kind: .refund, occurredAt: now(), originalExpenseID: expenseID)
        resetFlowState()
    }

    /// Every confirmation of the same recurring occurrence uses the same
    /// operation key. Repeated notification clicks cannot create a second entry,
    /// including after a crash between ledger commit and occurrence bookkeeping.
    public func startRecurring(_ draft: QuickEntryDraft, occurrenceID: String) {
        self.draft = draft
        resetFlowState()
        commandID = occurrenceID
        recurringOccurrenceID = occurrenceID
    }

    /// Resets per-attempt state without discarding the draft content.
    private func resetFlowState() {
        prepared = nil
        commandID = nil
        recurringOccurrenceID = nil
        pendingConfirmation = nil
        confirmedPlan = nil
        errorMessage = nil
        lastCommit = nil
        staleRetryCount = 0
        settlementPreviews = []
        recoveryAmounts = [:]
        recoveryPoolNames = [:]
    }

    // MARK: - Save

    public func save() async {
        guard !isSaving else { return }
        errorMessage = nil
        // A new save supersedes any explicit confirmation that was captured but
        // whose commit has not started yet.
        confirmedPlan = nil
        guard draft.isSavable else {
            errorMessage = validationMessage()
            return
        }
        // Capture the unlocked-session generation before the first await. A lock
        // bumps it, so every post-await assignment below is dropped when it moved;
        // an in-flight save must never revive locked UI state.
        let generation = session.generation
        isSaving = true
        defer { if generation == session.generation { isSaving = false } }
        do {
            let plan = try await preparePlan()
            guard isCurrent(generation) else { return }
            prepared = plan
            if plan.plan.requiresUserConfirmation {
                pendingConfirmation = Self.confirmation(for: plan)
                return
            }
            try await commit(plan, confirmation: .notConfirmed, generation: generation)
        } catch is CancellationError {
            // The user navigated away/locked; drop the result.
        } catch {
            guard isCurrent(generation) else { return }
            handle(error)
        }
    }

    /// Captures the user's explicit confirmation synchronously.
    ///
    /// The confirm button calls this *before* awaiting the commit. Without the
    /// synchronous capture, SwiftUI's alert-dismissal write (`isPresented` set
    /// to `false`) can clear the preview before the confirmation `Task` is
    /// scheduled, so the commit would silently do nothing. This records the
    /// exact plan; `confirmPending()` then submits it exactly once.
    ///
    /// It deliberately does not require `pendingConfirmation` to still be set:
    /// if the dismissal setter ran first it only drops the *presentation* (see
    /// `dismissConfirmation()`), so the plan is still here to capture.
    public func beginConfirmation() {
        guard !isSaving, confirmedPlan == nil, let prepared else { return }
        confirmedPlan = prepared
        // Close the preview now: the explicit intent lives in `confirmedPlan`.
        pendingConfirmation = nil
    }

    /// Handles the alert binding's dismissal write.
    ///
    /// This must not clear `prepared`: the write can arrive just before the
    /// confirm button's action, and the synchronous capture in
    /// `beginConfirmation()` still needs the plan. An explicit cancel goes
    /// through `cancelPending()`, which does clear it.
    public func dismissConfirmation() {
        pendingConfirmation = nil
    }

    /// Commits a plan the user explicitly confirmed after an overdraft preview.
    public func confirmPending() async {
        guard !isSaving else { return }
        // Prefer the plan captured synchronously by `beginConfirmation()`. The
        // live preview is the fallback for direct programmatic callers (tests).
        let plan: PreparedChange
        if let confirmedPlan {
            plan = confirmedPlan
        } else if let prepared, pendingConfirmation != nil {
            plan = prepared
        } else {
            return
        }
        let generation = session.generation
        isSaving = true
        defer { if generation == session.generation { isSaving = false } }
        confirmedPlan = nil
        pendingConfirmation = nil
        do {
            try await commit(plan, confirmation: .confirmed, generation: generation)
        } catch is CancellationError {
            // ignore
        } catch {
            guard isCurrent(generation) else { return }
            handle(error)
        }
    }

    /// Cancels the overdraft preview. Nothing is written and the draft survives.
    ///
    /// This is the explicit cancel path (the "返回修改" button); it clears the
    /// captured confirmation too. The alert binding's dismissal write uses
    /// `dismissConfirmation()` instead, so it cannot race the confirm button.
    public func cancelPending() {
        pendingConfirmation = nil
        prepared = nil
        confirmedPlan = nil
        errorMessage = nil
    }

    /// Clears every sensitive value when the ledger locks.
    public func resetForLock() {
        loadToken += 1
        prepared = nil
        pendingConfirmation = nil
        confirmedPlan = nil
        errorMessage = nil
        lastCommit = nil
        isSaving = false
        commandID = nil
        recurringOccurrenceID = nil
        staleRetryCount = 0
        draft.clear()
        settlementPreviews = []
        recoveryAmounts = [:]
        recoveryPoolNames = [:]
        state = .locked
    }

    // MARK: - Internals

    private func preparePlan() async throws -> PreparedChange {
        let id = commandID ?? UUID().uuidString
        commandID = id
        let command = try draft.buildCommand(id: id, recordedAt: now(), settlementRecoverySelections: selectedRecoveries())
        return try await writer.prepare(command: command, idempotencyKey: id)
    }

    private func commit(
        _ plan: PreparedChange,
        confirmation: UserConfirmation,
        generation: Int
    ) async throws {
        do {
            let result = try await writer.commit(plan, confirmation: confirmation)
            // The database transaction may already be committed; a lock cannot
            // (and must not) roll it back. The UI only discards the stale result.
            guard isCurrent(generation) else { return }
            lastCommit = result
            prepared = nil
            pendingConfirmation = nil
            errorMessage = nil
            commandID = nil
            staleRetryCount = 0
            draft.clear()
            onSaved?()
        } catch let error as LedgerCoordinatorError {
            guard isCurrent(generation) else { return }
            guard case .stalePlan = error else { throw error }
            // Never auto-accept a risk: re-preview from the new revision.
            prepared = nil
            pendingConfirmation = nil
            guard staleRetryCount < 1 else {
                errorMessage = "账本持续变化，请重新打开快速记账后再试"
                return
            }
            staleRetryCount += 1
            let freshPlan = try await preparePlan()
            guard isCurrent(generation) else { return }
            prepared = freshPlan
            if freshPlan.plan.requiresUserConfirmation {
                pendingConfirmation = Self.confirmation(for: freshPlan)
                errorMessage = "账本已在别处更新，已重新预览"
                return
            }
            try await commit(freshPlan, confirmation: .notConfirmed, generation: generation)
        }
    }

    /// `true` while `generation` is still the current unlocked session.
    private func isCurrent(_ generation: Int) -> Bool {
        generation == session.generation && !session.isLocked
    }

    private func handle(_ error: any Error) {
        if let coordinatorError = error as? LedgerCoordinatorError, coordinatorError == .databaseLocked {
            resetForLock()
            return
        }
        errorMessage = LedgerUserError(error).message
    }

    private func validationMessage() -> String {
        do {
            _ = try draft.buildCommand(id: "validation-probe", recordedAt: now())
            return "请检查输入"
        } catch let error as DraftValidationError {
            return error.message
        } catch {
            return "请检查输入"
        }
    }

    private static func confirmation(for plan: PreparedChange) -> QuickEntryConfirmation {
        let total = (try? Money.sum(plan.plan.overdraftWarnings.map(\.overdraft))) ?? .zero
        return QuickEntryConfirmation(overdraftTotal: total, warnings: plan.plan.overdraftWarnings)
    }
}
