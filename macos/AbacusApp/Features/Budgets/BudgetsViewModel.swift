import AbacusCore
import Foundation
import Observation

/// A pending confirmation for a budget change that would overdraw the budget.
public struct BudgetConfirmation: Sendable, Equatable {
    public let overdraftTotal: Money
    public let warnings: [OverdraftWarning]

    public init(overdraftTotal: Money, warnings: [OverdraftWarning]) {
        self.overdraftTotal = overdraftTotal
        self.warnings = warnings
    }
}

/// Budgets screen model: create arbitrary inclusive periods, adjust amounts and
/// surface negative (overdrawn) balances.
@MainActor
@Observable
public final class BudgetsViewModel {
    public private(set) var state: ViewState<[BudgetProgress]> = .loading
    public private(set) var isSaving = false
    public private(set) var errorMessage: String?
    public private(set) var pendingConfirmation: BudgetConfirmation?

    public var newName = ""
    public var newAmountText = ""
    public var newStartDate: Date
    public var newEndDate: Date
    public private(set) var settlementPreview: SettlementRecoveryPreview?
    public private(set) var recoveryPoolNames: [String: String] = [:]
    public var settlementSourceAmounts: [String: String] = [:]
    public private(set) var missingExpenses: [MissingPeriodExpenseCandidate] = []
    public var selectedMissingExpenseIDs = Set<String>()

    private let queries: any LedgerQuerying
    private let writer: any LedgerWriting
    private let session: LedgerSession
    private let now: @MainActor () -> Date
    private var prepared: PreparedChange?
    /// The plan captured by the user's explicit confirmation.
    ///
    /// SwiftUI dismisses the `.alert` by writing `false` through the
    /// `isPresented` binding, whose setter calls `dismissConfirmation()`. When
    /// that dismissal lands before the confirm button's `Task` body runs, a
    /// commit that read `prepared` directly would find it cleared and silently
    /// write nothing. Holding the confirmed plan separately lets the action
    /// capture the exact plan synchronously and commit it exactly once,
    /// independent of `Task` scheduling order.
    private var confirmedPlan: PreparedChange?
    private var loadToken = 0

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
        self.newStartDate = now()
        self.newEndDate = now()
    }

    public func load() async {
        loadToken += 1
        let token = loadToken
        let generation = session.generation
        if state.content == nil {
            state = .loading
        }
        do {
            let budgets = try await queries.budgetSummaries()
            guard token == loadToken, generation == session.generation, !session.isLocked else { return }
            state = budgets.isEmpty ? .empty : .content(budgets)
        } catch {
            guard token == loadToken, generation == session.generation, !session.isLocked else { return }
            if let coordinatorError = error as? LedgerCoordinatorError, coordinatorError == .databaseLocked {
                state = .locked
            } else {
                state = .error(LedgerUserError(error))
            }
        }
    }

    // MARK: - Create

    public func createBudget() async {
        guard !isSaving else { return }
        errorMessage = nil
        let name = newName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else {
            errorMessage = "请填写预算名称"
            return
        }
        guard let amount = Money(decimalString: newAmountText), amount.isPositive else {
            errorMessage = "预算金额格式不正确，需大于 0 且最多两位小数"
            return
        }
        guard let start = try? LocalDate(date: newStartDate),
              let end = try? LocalDate(date: newEndDate),
              start <= end
        else {
            errorMessage = "结束日期不能早于开始日期"
            return
        }
        let id = "budget-\(UUID().uuidString)"
        let command = LedgerCommand.createBudget(
            CreateBudgetCommand(
                id: id,
                name: name,
                amount: amount,
                startDate: start,
                endDate: end,
                occurredAt: now(),
                recordedAt: now()
            )
        )
        let generation = session.generation
        await run(command, generation: generation)
        // A lock during the write must not let the late continuation clear form
        // fields or repaint the screen with the old session's facts.
        guard generation == session.generation, !session.isLocked else { return }
        if errorMessage == nil, pendingConfirmation == nil {
            newName = ""
            newAmountText = ""
            await load()
        }
    }

    // MARK: - Adjust

    public func adjust(
        budgetID: String,
        newName: String?,
        newEndDate: Date?,
        amountDeltaText: String
    ) async {
        guard !isSaving else { return }
        errorMessage = nil

        let trimmed = amountDeltaText.trimmingCharacters(in: .whitespacesAndNewlines)
        let delta: Money
        if trimmed.isEmpty {
            delta = .zero
        } else if let money = Money(decimalString: trimmed) {
            delta = money
        } else {
            errorMessage = "调整金额格式不正确"
            return
        }

        var endDate: LocalDate?
        if let newEndDate {
            guard let converted = try? LocalDate(date: newEndDate) else {
                errorMessage = "结束日期无效"
                return
            }
            endDate = converted
        }

        let trimmedName = newName?.trimmingCharacters(in: .whitespacesAndNewlines)
        let command = LedgerCommand.adjustBudget(
            AdjustBudgetCommand(
                id: "adjust-\(UUID().uuidString)",
                budgetID: budgetID,
                newName: (trimmedName?.isEmpty ?? true) ? nil : trimmedName,
                newEndDate: endDate,
                amountDelta: delta,
                occurredAt: now(),
                recordedAt: now()
            )
        )
        let generation = session.generation
        await run(command, generation: generation)
        guard generation == session.generation, !session.isLocked else { return }
        if errorMessage == nil, pendingConfirmation == nil {
            await load()
        }
    }

    // MARK: - Confirmation

    public func loadExtensionSources(budgetID: String) async {
        settlementPreview = nil
        settlementSourceAmounts = [:]
        missingExpenses = []
        selectedMissingExpenseIDs = []
        errorMessage = nil
        guard let settlements = queries as? any LedgerSettlementQuerying else { return }
        let generation = session.generation
        do {
            let preview = try await settlements.settlementRecoveryPreview(budgetID: budgetID)
            let savings = try await queries.savingsOverview()
            guard generation == session.generation, !session.isLocked else { return }
            settlementPreview = preview
            recoveryPoolNames = savings.poolNames
        } catch LedgerInputViolation.unknownSettlement {
            // An active budget with no completed settlement needs only a date
            // extension, and presents no recovery choices.
        } catch {
            guard generation == session.generation, !session.isLocked else { return }
            handle(error)
        }
    }

    public func archive(budgetID: String) async {
        guard !isSaving else { return }
        errorMessage = nil
        let instant = now()
        let generation = session.generation
        _ = await run(.archiveBudget(ArchiveBudgetCommand(id: "archive-\(UUID().uuidString)",
            budgetID: budgetID, occurredAt: instant, recordedAt: instant)), generation: generation)
        guard generation == session.generation, !session.isLocked else { return }
        await load()
    }

    @discardableResult
    public func extend(_ budget: BudgetProgress, to date: Date) async -> Bool {
        guard !isSaving, let newEnd = try? LocalDate(date: date), newEnd > budget.endDate else {
            errorMessage = "新的结束日期必须晚于原结束日期"
            return false
        }
        errorMessage = nil
        let choices: [SettlementRecoverySelection]
        do { choices = try extensionSelections() }
        catch { errorMessage = "来源金额格式不正确，需为正数且不超过可用金额"; return false }
        let instant = now()
        let generation = session.generation
        let saved = await run(.extendBudget(ExtendBudgetCommand(id: "extend-\(UUID().uuidString)",
            budgetID: budget.budgetID, newEndDate: newEnd, occurredAt: instant,
            recordedAt: instant, recoverySelections: choices)), generation: generation)
        guard saved, generation == session.generation, !session.isLocked else { return false }
        await load()
        if let today = try? LocalDate(date: instant), today > budget.endDate,
           let start = try? budget.endDate.nextDay, start <= min(today, newEnd),
           let period = try? LedgerDateRange(start: start, end: min(today, newEnd)),
           let settlements = queries as? any LedgerSettlementQuerying {
            do { missingExpenses = try await settlements.missingPeriodExpenseCandidates(budgetID: budget.budgetID, period: period) }
            catch { handle(error) }
        }
        return true
    }

    public func linkSelectedMissingExpenses(budgetID: String) async {
        guard !isSaving else { return }
        let generation = session.generation
        for expense in missingExpenses where selectedMissingExpenseIDs.contains(expense.id) {
            let instant = now()
            let saved = await run(.linkExpenseBudget(LinkExpenseBudgetCommand(id: "backfill-\(UUID().uuidString)",
                expenseID: expense.id, budgetID: budgetID, occurredAt: instant, recordedAt: instant)), generation: generation)
            guard generation == session.generation, !session.isLocked else { return }
            guard saved else { return }
            selectedMissingExpenseIDs.remove(expense.id)
            missingExpenses.removeAll { $0.id == expense.id }
        }
        await load()
    }

    public static func sourceKey(_ source: SettlementSourceCandidate) -> String {
        "\(source.lotID)#\(source.isAlternative)"
    }

    private func extensionSelections() throws -> [SettlementRecoverySelection] {
        guard let preview = settlementPreview else { return [] }
        return try (preview.sameSourceCandidates + preview.alternativeSources).compactMap { source in
            let text = (settlementSourceAmounts[Self.sourceKey(source)] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else { return nil }
            guard let amount = Money(decimalString: text), amount.isPositive, amount <= source.available else {
                throw LedgerInputViolation.amountNotPositive(field: "source.amount", value: .zero)
            }
            return SettlementRecoverySelection(settlementID: source.settlementID, rootLotID: source.rootLotID,
                poolID: source.poolID, lotID: source.lotID, amount: amount, isAlternative: source.isAlternative)
        }
    }

    /// Captures the user's explicit confirmation synchronously.
    ///
    /// The confirm button calls this *before* awaiting the commit. Without the
    /// synchronous capture, SwiftUI's alert-dismissal write (`isPresented` set
    /// to `false`) could clear the prepared plan before the confirmation `Task`
    /// was scheduled, so the commit would silently do nothing. This records the
    /// exact plan; `confirmPending()` then submits it exactly once.
    ///
    /// It deliberately does not require `pendingConfirmation` to still be set:
    /// if the dismissal setter ran first it only drops the *presentation* (see
    /// `dismissConfirmation()`), leaving `prepared` here to capture.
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
        self.confirmedPlan = nil
        pendingConfirmation = nil
        do {
            _ = try await writer.commit(plan, confirmation: .confirmed)
            guard generation == session.generation, !session.isLocked else { return }
            prepared = nil
            if case .linkExpenseBudget(let link) = plan.plan.command {
                selectedMissingExpenseIDs.remove(link.expenseID)
                missingExpenses.removeAll { $0.id == link.expenseID }
            }
            await load()
        } catch {
            guard generation == session.generation else { return }
            handle(error)
        }
    }

    /// Cancels the overdraft preview. Nothing is written.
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

    public func resetForLock() {
        loadToken += 1
        prepared = nil
        confirmedPlan = nil
        pendingConfirmation = nil
        errorMessage = nil
        isSaving = false
        state = .locked
        settlementPreview = nil
        recoveryPoolNames = [:]
        settlementSourceAmounts = [:]
        missingExpenses = []
        selectedMissingExpenseIDs = []
    }

    // MARK: - Internals

    @discardableResult
    private func run(_ command: LedgerCommand, generation: Int) async -> Bool {
        // A fresh prepare supersedes any confirmation captured for an older
        // preview that has not committed yet.
        confirmedPlan = nil
        isSaving = true
        defer { if generation == session.generation { isSaving = false } }
        do {
            let plan = try await writer.prepare(command: command, idempotencyKey: command.commandID)
            guard generation == session.generation, !session.isLocked else { return false }
            prepared = plan
            if plan.plan.requiresUserConfirmation {
                let total = (try? Money.sum(plan.plan.overdraftWarnings.map(\.overdraft))) ?? .zero
                pendingConfirmation = BudgetConfirmation(overdraftTotal: total, warnings: plan.plan.overdraftWarnings)
                return false
            }
            _ = try await writer.commit(plan, confirmation: .notConfirmed)
            guard generation == session.generation, !session.isLocked else { return false }
            prepared = nil
            return true
        } catch {
            guard generation == session.generation else { return false }
            handle(error)
            return false
        }
    }

    private func handle(_ error: any Error) {
        if let coordinatorError = error as? LedgerCoordinatorError, coordinatorError == .databaseLocked {
            resetForLock()
            return
        }
        errorMessage = LedgerUserError(error).message
    }
}
