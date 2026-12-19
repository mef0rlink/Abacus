import AbacusCore
import Foundation
import Observation

/// Ledger (流水) screen model.
@MainActor
@Observable
public final class LedgerViewModel {
    public private(set) var state: ViewState<[LedgerEntryRow]> = .loading
    public private(set) var summary: LedgerStatistics?
    public private(set) var categories: [CategoryRow] = []
    public private(set) var budgets: [BudgetProgress] = []
    public var filter = LedgerEntryFilter()
    public let actions: HistoryActionsModel?

    private let queries: any LedgerQuerying
    private let session: LedgerSession
    private var loadToken = 0

    public init(queries: any LedgerQuerying, session: LedgerSession, writer: (any LedgerWriting)? = nil,
                now: @escaping @MainActor () -> Date = { Date() }) {
        self.actions = writer.map { HistoryActionsModel(queries: queries, writer: $0, session: session, now: now) }
        self.queries = queries
        self.session = session
    }

    public func load() async {
        loadToken += 1
        let token = loadToken
        let generation = session.generation
        if state.content == nil {
            state = .loading
        }
        do {
            let entries: [LedgerEntryRow]
            let totals: LedgerStatistics?
            if let history = queries as? any LedgerHistoryQuerying {
                let page = try await history.filteredLedgerPage(filter)
                entries = page.entries
                totals = page.summary
            } else {
                entries = try await queries.ledgerEntries()
                totals = nil
            }
            let loadedCategories = try await queries.categoryRows()
            let loadedBudgets = try await queries.budgetSummaries()
            guard token == loadToken, generation == session.generation, !session.isLocked else { return }
            summary = totals
            categories = loadedCategories
            budgets = loadedBudgets
            state = entries.isEmpty ? .empty : .content(entries)
        } catch {
            guard token == loadToken, generation == session.generation, !session.isLocked else { return }
            if let coordinatorError = error as? LedgerCoordinatorError, coordinatorError == .databaseLocked {
                state = .locked
            } else {
                state = .error(LedgerUserError(error))
            }
        }
    }

    public func resetForLock() {
        loadToken += 1
        state = .locked
        summary = nil
        categories = []
        budgets = []
        filter = LedgerEntryFilter()
        actions?.resetForLock()
    }
}

@MainActor
@Observable
public final class StatisticsViewModel {
    public let initialDate: Date
    public private(set) var state: ViewState<DetailedStatistics> = .loading
    private let history: (any LedgerHistoryQuerying)?
    private let session: LedgerSession
    private var loadToken = 0

    public init(queries: any LedgerQuerying, session: LedgerSession, now: @escaping @MainActor () -> Date = { Date() }) {
        self.initialDate = now()
        self.history = queries as? any LedgerHistoryQuerying
        self.session = session
    }

    public func load(_ period: StatisticsPeriod) async {
        loadToken += 1
        let token = loadToken
        let generation = session.generation
        guard let history else { return }
        if state.content == nil { state = .loading }
        do {
            let statistics = try await history.detailedStatistics(period)
            guard token == loadToken, generation == session.generation, !session.isLocked else { return }
            state = .content(statistics)
        } catch {
            guard token == loadToken, generation == session.generation, !session.isLocked else { return }
            if let coordinatorError = error as? LedgerCoordinatorError, coordinatorError == .databaseLocked {
                state = .locked
            } else {
                state = .error(LedgerUserError(error))
            }
        }
    }

    public func resetForLock() {
        loadToken += 1
        state = .locked
    }
}

public enum HistoryAction: String, Identifiable {
    case edit, delete, restore, purge
    public var id: String { rawValue }
    public var title: String {
        switch self { case .edit: "编辑"; case .delete: "移到最近删除"; case .restore: "恢复"; case .purge: "永久删除" }
    }
}

@MainActor
@Observable
public final class HistoryActionsModel {
    public private(set) var context: HistoryActionContext?
    public private(set) var trash: [TrashItemRow] = []
    public private(set) var errorMessage: String?
    public private(set) var previewMessage: String?
    public private(set) var isSaving = false
    public private(set) var completion = 0
    public var amountText = ""
    public var occurredAt = Date()
    public var categoryID = ""
    public var note = ""
    public var budgetIDs = Set<String>()
    public var allocationAmounts: [String: String] = [:]
    public var incomeSourceAmounts: [String: String] = [:]
    public var settlementSourceAmounts: [String: String] = [:]
    private var prepared: PreparedChange?
    private let queries: any LedgerQuerying
    private let writer: any LedgerWriting
    private let session: LedgerSession
    private let now: @MainActor () -> Date
    private var token = 0

    public init(queries: any LedgerQuerying, writer: any LedgerWriting, session: LedgerSession,
                now: @escaping @MainActor () -> Date = { Date() }) {
        self.queries = queries; self.writer = writer; self.session = session; self.now = now
    }

    public func loadTrash() async {
        guard let history = queries as? any LedgerHistoryQuerying else { return }
        let generation = session.generation
        do {
            let rows = try await history.trashItems()
            guard generation == session.generation, !session.isLocked else { return }
            trash = rows
        } catch {
            guard generation == session.generation, !session.isLocked else { return }
            errorMessage = LedgerUserError(error).message
        }
    }

    public func load(_ member: TrashMember) async {
        token += 1
        let captured = token, generation = session.generation
        context = nil; errorMessage = nil; previewMessage = nil; prepared = nil
        incomeSourceAmounts = [:]; settlementSourceAmounts = [:]; allocationAmounts = [:]
        guard let history = queries as? any LedgerHistoryQuerying else { return }
        do {
            let value = try await history.historyContext(member)
            guard captured == token, generation == session.generation, !session.isLocked else { return }
            context = value
            amountText = value.transaction?.amount.decimalString ?? ""
            occurredAt = value.transaction?.occurredAt ?? now()
            categoryID = value.transaction?.category.categoryID ?? ""
            note = value.transaction?.note ?? ""
            budgetIDs = Set(value.linkedBudgetIDs)
            var allocations: [String: Money] = [:]
            for allocation in value.incomeAllocations { allocations[allocation.poolID] = try (allocations[allocation.poolID] ?? .zero).adding(allocation.amount) }
            allocationAmounts = allocations.mapValues(\.decimalString)
        } catch {
            guard captured == token, generation == session.generation, !session.isLocked else { return }
            errorMessage = LedgerUserError(error).message
        }
    }

    public func preview(_ action: HistoryAction, groupID: String? = nil) async {
        guard !isSaving else { return }
        errorMessage = nil; previewMessage = nil; prepared = nil
        let generation = session.generation
        isSaving = true
        defer { if generation == session.generation { isSaving = false } }
        do {
            let id = "history-\(UUID().uuidString)", at = now()
            let command: LedgerCommand
            if action == .purge, let groupID {
                command = .purgeTrash(PurgeTrashCommand(id: id, groupIDs: [groupID], recordedAt: at))
            } else {
                guard let context else { return }
                let settlements = try context.settlementPreviews.flatMap { preview in
                    try (preview.sameSourceCandidates + preview.alternativeSources).compactMap { source -> SettlementRecoverySelection? in
                        guard let amount = try parseChoice(settlementSourceAmounts[QuickEntryViewModel.recoveryKey(source)], available: source.available) else { return nil }
                        return SettlementRecoverySelection(settlementID: source.settlementID, rootLotID: source.rootLotID,
                            poolID: source.poolID, lotID: source.lotID, amount: amount, isAlternative: source.isAlternative)
                    }
                }
                let income = try context.incomeSources.compactMap { source -> IncomeRecoverySelection? in
                    guard let amount = try parseChoice(incomeSourceAmounts[source.id], available: source.available) else { return nil }
                    return IncomeRecoverySelection(rootLotID: source.rootLotID, poolID: source.poolID, lotID: source.lotID,
                        amount: amount, isAlternative: source.isAlternative)
                }
                switch context.member.kind {
                case .budget:
                    if action == .restore {
                        command = .restoreBudget(RestoreBudgetCommand(id: id, budgetID: context.member.id, recordedAt: at, recoverySelections: settlements))
                    } else {
                        command = .deleteBudget(DeleteBudgetCommand(id: id, budgetID: context.member.id, recordedAt: at))
                    }
                case .category:
                    if action == .restore {
                        command = .restoreCategory(RestoreCategoryCommand(id: id, categoryID: context.member.id, recordedAt: at))
                    } else {
                        command = .deleteCategory(DeleteCategoryCommand(id: id, categoryID: context.member.id, occurredAt: at, recordedAt: at))
                    }
                case .transaction:
                    guard let transaction = context.transaction else { return }
                    if action == .delete {
                        command = transaction.type == .expense
                            ? .deleteExpense(DeleteExpenseCommand(id: id, expenseID: transaction.id, recordedAt: at))
                            : .deleteTransaction(DeleteTransactionCommand(id: id, transactionID: transaction.id, recordedAt: at,
                                incomeRecoverySelections: income, settlementRecoverySelections: settlements))
                    } else if action == .restore {
                        command = transaction.type == .expense
                            ? .restoreExpense(RestoreExpenseCommand(id: id, expenseID: transaction.id, recordedAt: at, settlementRecoverySelections: settlements))
                            : .restoreTransaction(RestoreTransactionCommand(id: id, transactionID: transaction.id, recordedAt: at))
                    } else {
                        guard let amount = Money(decimalString: amountText), amount.isPositive else { throw DraftValidationError.invalidAmount(amountText) }
                        let category = categoryID.isEmpty ? CategorySnapshot.uncategorized : CategorySnapshot(categoryID: categoryID,
                            name: context.categories.first { $0.id == categoryID }?.name ?? transaction.category.name)
                        let trimmed = note.trimmingCharacters(in: .whitespacesAndNewlines)
                        if transaction.type == .expense {
                            command = .editExpense(EditExpenseCommand(id: id, expenseID: transaction.id, amount: amount,
                                occurredAt: occurredAt, recordedAt: at, category: category, budgetIDs: budgetIDs.sorted(),
                                note: trimmed.isEmpty ? nil : trimmed, settlementRecoverySelections: settlements))
                        } else {
                            let allocations = try allocationAmounts.keys.sorted().compactMap { pool -> IncomeAllocationTarget? in
                                let text = allocationAmounts[pool] ?? ""
                                guard !text.trimmingCharacters(in: .whitespaces).isEmpty else { return nil }
                                guard let value = Money(decimalString: text), value.isPositive else { throw DraftValidationError.invalidAmount(text) }
                                return IncomeAllocationTarget(poolID: pool, amount: value)
                            }
                            command = .editTransaction(EditTransactionCommand(id: id, transactionID: transaction.id,
                                amount: amount, occurredAt: occurredAt, recordedAt: at, category: category,
                                note: trimmed.isEmpty ? nil : trimmed, incomeAllocations: allocations,
                                incomeRecoverySelections: income, settlementRecoverySelections: settlements))
                        }
                    }
                }
            }
            let plan = try await writer.prepare(command: command, idempotencyKey: command.commandID)
            guard generation == session.generation, !session.isLocked else { return }
            prepared = plan
            var changes: [String: Money] = [:]
            for posting in plan.plan.postings { changes[posting.poolID] = try (changes[posting.poolID] ?? .zero).adding(posting.delta) }
            let impact = changes.keys.sorted().map { "\(context?.poolNames[$0] ?? $0)：\(MoneyFormat.yuan(changes[$0] ?? .zero))" }.joined(separator: "\n")
            previewMessage = action == .purge
                ? "清除可恢复内容、备注和名称，保留计算所需的最小经济凭证；余额不再变化。旧备份不追溯删除。"
                : "影响账目 \(plan.plan.transactionStates.count + plan.plan.transactionEdits.count) 笔（支出会包含其有效退款）。\n\(impact.isEmpty ? "余额不变" : impact)\n\(plan.plan.requiresUserConfirmation ? "部分预算将超支，确认后保存。" : "确认后整体保存。")"
        } catch {
            guard generation == session.generation, !session.isLocked else { return }
            errorMessage = (error as? DraftValidationError)?.message ?? LedgerUserError(error).message
        }
    }

    public func confirm() async {
        guard !isSaving, let prepared else { return }
        let generation = session.generation
        isSaving = true
        defer { if generation == session.generation { isSaving = false } }
        do {
            _ = try await writer.commit(prepared, confirmation: .confirmed)
            guard generation == session.generation, !session.isLocked else { return }
            self.prepared = nil; previewMessage = nil; errorMessage = nil; completion += 1
            await loadTrash()
        } catch {
            guard generation == session.generation, !session.isLocked else { return }
            self.prepared = nil; previewMessage = nil
            errorMessage = LedgerUserError(error).message
        }
    }

    public func cancelPreview() { prepared = nil; previewMessage = nil }
    private func parseChoice(_ text: String?, available: Money) throws -> Money? {
        let trimmed = (text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        guard let value = Money(decimalString: trimmed), value.isPositive, value <= available else { throw DraftValidationError.invalidAmount(trimmed) }
        return value
    }
    public func resetForLock() {
        token += 1; context = nil; trash = []; prepared = nil; errorMessage = nil; previewMessage = nil
        amountText = ""; note = ""; categoryID = ""; budgetIDs = []; allocationAmounts = [:]
        incomeSourceAmounts = [:]; settlementSourceAmounts = [:]; isSaving = false
    }
}
