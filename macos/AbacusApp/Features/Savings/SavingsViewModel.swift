import AbacusCore
import Foundation
import Observation

/// The parse state of the recovery amount inputs. It never silently swallows a
/// malformed or overflowing entry: a bad number is an explicit failure, not a
/// partial sum treated as valid.
public enum RecoveryTotalState: Sendable, Equatable {
    case empty
    case invalidFormat(lotID: String)
    case overflow
    case valid(Money)
}

/// Savings / unallocated funds screen model.
///
/// It only ever publishes committed balances (one snapshot from the query
/// service); a failed or locked write never repaints a balance. Transfers go
/// through the single `prepare -> commit` pipeline, and recovery first offers
/// same-source unconsumed fragments and only then explicit replacements from
/// related receiving pools / savings / unallocated. Nothing is auto-selected and
/// every amount defaults to empty (= 0).
@MainActor
@Observable
public final class SavingsViewModel {
    public private(set) var state: ViewState<SavingsOverview> = .loading
    public private(set) var isSaving = false
    public private(set) var errorMessage: String?
    public private(set) var successMessage: String?

    // Transfer form.
    public var transferSourceID = ""
    public var transferDestinationID = ""
    public var transferAmountText = ""

    // Recovery form: one concrete gap key plus per-lot amount text (same-source and
    // alternative fragments share the amount map; the category is derived from the
    // selected option so the caller cannot relabel a fragment).
    public var recoveryKey = ""
    public var recoveryAmounts: [String: String] = [:]

    private let queries: any LedgerQuerying
    private let writer: any LedgerWriting
    private let session: LedgerSession
    private let now: @MainActor () -> Date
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
    }

    // MARK: - Load

    public func load() async {
        loadToken += 1
        let token = loadToken
        let generation = session.generation
        if state.content == nil {
            state = .loading
        }
        do {
            let overview = try await queries.savingsOverview()
            guard token == loadToken, generation == session.generation, !session.isLocked else { return }
            state = .content(overview)
            reconcileRecoverySelection(with: overview)
        } catch {
            guard token == loadToken, generation == session.generation, !session.isLocked else { return }
            if let coordinatorError = error as? LedgerCoordinatorError, coordinatorError == .databaseLocked {
                state = .locked
            } else {
                state = .error(LedgerUserError(error))
            }
        }
    }

    /// Lock cleanup: clear **every** transfer and recovery form field so no
    /// sensitive draft survives, and drop the committed content.
    public func resetForLock() {
        loadToken += 1
        errorMessage = nil
        successMessage = nil
        isSaving = false
        state = .locked
        clearForms()
    }

    private func clearForms() {
        transferSourceID = ""
        transferDestinationID = ""
        transferAmountText = ""
        recoveryKey = ""
        recoveryAmounts = [:]
    }

    // MARK: - Transfer

    /// Destinations offered by the current committed snapshot: every legal
    /// non-deleted budget (including 0 / overdrawn) plus savings and unallocated.
    public var transferDestinations: [FundPoolOption] {
        state.content?.transferDestinations ?? []
    }

    public func transfer() async {
        guard !isSaving else { return }
        errorMessage = nil
        successMessage = nil
        guard !transferSourceID.isEmpty else {
            errorMessage = "请选择转出资金池"
            return
        }
        guard !transferDestinationID.isEmpty else {
            errorMessage = "请选择转入资金池"
            return
        }
        guard transferSourceID != transferDestinationID else {
            errorMessage = "转出与转入不能是同一个资金池"
            return
        }
        guard let amount = Money(decimalString: transferAmountText.trimmingCharacters(in: .whitespaces)),
              amount.isPositive else {
            errorMessage = "转账金额格式不正确，需大于 0 且最多两位小数"
            return
        }
        let command = LedgerCommand.transfer(
            TransferCommand(
                id: "transfer-\(UUID().uuidString)",
                amount: amount,
                occurredAt: now(),
                recordedAt: now(),
                sourcePoolID: transferSourceID,
                destinationPoolID: transferDestinationID,
                note: "储蓄 / 未分配转账"
            )
        )
        if await run(command) {
            transferAmountText = ""
            successMessage = "转账已保存，统计不受影响"
        }
    }

    // MARK: - Recovery

    public var selectedRecovery: RecoveryOptions? {
        state.content?.recoveryOptions.first { $0.key == recoveryKey }
    }

    /// The parse state of the typed recovery amounts.
    public var recoveryTotalState: RecoveryTotalState {
        guard let selected = selectedRecovery else { return .empty }
        var lotIDs: [String] = selected.candidates.map(\.lotID)
        lotIDs.append(contentsOf: selected.alternativeSources.map(\.lotID))
        var total = Money.zero
        var any = false
        for lotID in lotIDs {
            let text = (recoveryAmounts[lotID] ?? "").trimmingCharacters(in: .whitespaces)
            if text.isEmpty { continue }
            any = true
            guard let amount = Money(decimalString: text), amount.isPositive else {
                return .invalidFormat(lotID: lotID)
            }
            do {
                total = try total.adding(amount)
            } catch {
                return .overflow
            }
        }
        return any ? .valid(total) : .empty
    }

    /// The valid typed total, or `.zero` when the entry is empty/invalid. Callers
    /// that must not proceed on bad input should check ``recoveryTotalState``.
    public var recoverySelectedTotal: Money {
        if case .valid(let total) = recoveryTotalState { return total }
        return .zero
    }

    /// The recovery can be submitted only when the explicit selection exactly
    /// covers the unresolved gap (never more, never less) and every typed amount
    /// parsed cleanly.
    public var canSubmitRecovery: Bool {
        guard let selected = selectedRecovery, selected.unresolvedGap.isPositive else { return false }
        guard case .valid(let total) = recoveryTotalState else { return false }
        return total == selected.unresolvedGap
    }

    public func recover() async {
        guard !isSaving else { return }
        errorMessage = nil
        successMessage = nil
        guard let selected = selectedRecovery else {
            errorMessage = "请选择要追回的原始来源"
            return
        }
        let total: Money
        switch recoveryTotalState {
        case .empty:
            errorMessage = "请为至少一个来源填写偿还金额"
            return
        case .invalidFormat:
            errorMessage = "偿还金额格式不正确，需大于 0 且最多两位小数"
            return
        case .overflow:
            errorMessage = "偿还金额合计超出可表示范围"
            return
        case .valid(let value):
            total = value
        }
        guard total == selected.unresolvedGap else {
            errorMessage = "偿还合计必须正好等于未解决缺口 \(MoneyFormat.yuan(selected.unresolvedGap))"
            return
        }

        var selections: [RecoverySelection] = []
        for candidate in selected.candidates {
            guard let amount = typedAmount(for: candidate.lotID) else { continue }
            selections.append(
                RecoverySelection(
                    poolID: candidate.poolID,
                    lotID: candidate.lotID,
                    amount: amount,
                    isAlternative: false
                )
            )
        }
        for alternative in selected.alternativeSources {
            guard let amount = typedAmount(for: alternative.lotID) else { continue }
            selections.append(
                RecoverySelection(
                    poolID: alternative.poolID,
                    lotID: alternative.lotID,
                    amount: amount,
                    isAlternative: true
                )
            )
        }
        guard !selections.isEmpty else {
            errorMessage = "请为至少一个来源填写偿还金额"
            return
        }

        let command = LedgerCommand.recover(
            RecoveryCommand(
                id: "recover-\(UUID().uuidString)",
                originalExpenseID: selected.originalExpenseID,
                targetPoolID: selected.targetPoolID,
                deficitID: selected.deficitID,
                invalidSourceLotIDs: selected.invalidSourceLotIDs,
                selections: selections,
                occurredAt: now(),
                recordedAt: now(),
                note: "显式替代来源偿还"
            )
        )
        if await run(command) {
            recoveryAmounts = [:]
            successMessage = "追回已保存，来源与替代片段绑定同一次操作"
        }
    }

    private func typedAmount(for lotID: String) -> Money? {
        let text = (recoveryAmounts[lotID] ?? "").trimmingCharacters(in: .whitespaces)
        guard let amount = Money(decimalString: text), amount.isPositive else { return nil }
        return amount
    }

    // MARK: - Internals

    private func reconcileRecoverySelection(with overview: SavingsOverview) {
        guard let first = overview.recoveryOptions.first else {
            recoveryKey = ""
            recoveryAmounts = [:]
            return
        }
        if !overview.recoveryOptions.contains(where: { $0.key == recoveryKey }) {
            recoveryKey = first.key
            recoveryAmounts = [:]
        }
    }

    @discardableResult
    private func run(_ command: LedgerCommand) async -> Bool {
        let generation = session.generation
        isSaving = true
        defer { if generation == session.generation { isSaving = false } }
        do {
            let prepared = try await writer.prepare(command: command, idempotencyKey: command.commandID)
            guard generation == session.generation, !session.isLocked else { return false }
            _ = try await writer.commit(
                prepared,
                confirmation: prepared.plan.requiresUserConfirmation ? .confirmed : .notConfirmed
            )
            guard generation == session.generation, !session.isLocked else { return false }
            await load()
            return true
        } catch {
            guard generation == session.generation else { return false }
            if let coordinatorError = error as? LedgerCoordinatorError, coordinatorError == .databaseLocked {
                resetForLock()
            } else {
                // A stale/failed commit writes nothing and keeps the draft: only the
                // message changes, never the committed balance.
                errorMessage = LedgerUserError(error).message
            }
            return false
        }
    }
}
