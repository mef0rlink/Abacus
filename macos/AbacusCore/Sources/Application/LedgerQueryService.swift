import Foundation
import os

/// Derived progress of one budget. Balances are never stored.
public struct BudgetProgress: Sendable, Equatable, Identifiable {
    public let budgetID: String
    public let name: String
    public let remaining: Money
    /// Total positive funding ever issued into the budget pool.
    public let issued: Money
    /// Positive overdraft amount when `remaining < 0`, otherwise zero.
    public let overdraft: Money
    public let startDate: LocalDate
    public let endDate: LocalDate
    public let status: BudgetStatus

    public var id: String { budgetID }
    public var isActive: Bool { status == .active }
    public var isOverBudget: Bool { remaining.isNegative }

    public init(
        budgetID: String,
        name: String,
        remaining: Money,
        issued: Money,
        overdraft: Money,
        startDate: LocalDate,
        endDate: LocalDate,
        status: BudgetStatus
    ) {
        self.budgetID = budgetID
        self.name = name
        self.remaining = remaining
        self.issued = issued
        self.overdraft = overdraft
        self.startDate = startDate
        self.endDate = endDate
        self.status = status
    }
}

/// A compact row for the overview's recent list.
public struct RecentTransaction: Sendable, Equatable, Identifiable {
    public let id: String
    public let type: TransactionType
    public let amount: Money
    public let accountingDate: LocalDate
    public let categoryName: String
    public let budgetNames: [String]
    public let note: String?

    public init(
        id: String,
        type: TransactionType,
        amount: Money,
        accountingDate: LocalDate,
        categoryName: String,
        budgetNames: [String],
        note: String?
    ) {
        self.id = id
        self.type = type
        self.amount = amount
        self.accountingDate = accountingDate
        self.categoryName = categoryName
        self.budgetNames = budgetNames
        self.note = note
    }
}

/// The pre-aggregated overview content. The main thread only renders it.
public struct OverviewSnapshot: Sendable, Equatable {
    public let revision: LedgerRevision
    public let today: LocalDate
    public let todayExpense: Money
    public let todayExpenseCount: Int
    public let monthExpense: Money
    public let savingsBalance: Money
    public let last7Days: [DailyExpense]
    public let activeBudgets: [BudgetProgress]
    public let recentTransactions: [RecentTransaction]

    public init(
        revision: LedgerRevision,
        today: LocalDate,
        todayExpense: Money,
        todayExpenseCount: Int,
        monthExpense: Money,
        savingsBalance: Money,
        last7Days: [DailyExpense],
        activeBudgets: [BudgetProgress],
        recentTransactions: [RecentTransaction]
    ) {
        self.revision = revision
        self.today = today
        self.todayExpense = todayExpense
        self.todayExpenseCount = todayExpenseCount
        self.monthExpense = monthExpense
        self.savingsBalance = savingsBalance
        self.last7Days = last7Days
        self.activeBudgets = activeBudgets
        self.recentTransactions = recentTransactions
    }

    /// A ledger with no transaction facts shows the empty state. Seeded
    /// categories/budgets alone are not "content" until the first entry exists.
    public var isEmpty: Bool {
        recentTransactions.isEmpty
    }
}

/// A full ledger row for the ledger page, including refund linkage.
public struct LedgerEntryRow: Sendable, Equatable, Identifiable {
    public let id: String
    public let type: TransactionType
    public let amount: Money
    public let accountingDate: LocalDate
    public let occurredAt: Date
    public let categoryName: String
    public let budgetNames: [String]
    public let note: String?
    public let originalExpenseID: String?
    /// Cumulative refunds applied to this row when it is an expense.
    public let refundedAmount: Money
    /// Still-refundable amount when this row is an expense, else zero.
    public let refundableAmount: Money

    public init(
        id: String,
        type: TransactionType,
        amount: Money,
        accountingDate: LocalDate,
        occurredAt: Date,
        categoryName: String,
        budgetNames: [String],
        note: String?,
        originalExpenseID: String?,
        refundedAmount: Money,
        refundableAmount: Money
    ) {
        self.id = id
        self.type = type
        self.amount = amount
        self.accountingDate = accountingDate
        self.occurredAt = occurredAt
        self.categoryName = categoryName
        self.budgetNames = budgetNames
        self.note = note
        self.originalExpenseID = originalExpenseID
        self.refundedAmount = refundedAmount
        self.refundableAmount = refundableAmount
    }
}

/// A category row for the category page.
public struct CategoryRow: Sendable, Equatable, Identifiable {
    public let id: String
    public let name: String
    public let icon: String?
    public let isDeleted: Bool
    public let transactionCount: Int

    public init(id: String, name: String, icon: String?, isDeleted: Bool, transactionCount: Int) {
        self.id = id
        self.name = name
        self.icon = icon
        self.isDeleted = isDeleted
        self.transactionCount = transactionCount
    }
}

/// One selectable category in the quick-entry form.
public struct CategoryOption: Sendable, Equatable, Identifiable {
    public let id: String
    public let name: String
    public let icon: String?

    public init(id: String, name: String, icon: String?) {
        self.id = id
        self.name = name
        self.icon = icon
    }
}

/// One selectable budget in the quick-entry form.
public struct BudgetOption: Sendable, Equatable, Identifiable {
    public let id: String
    public let name: String
    public let remaining: Money
    public let issued: Money
    public let startDate: LocalDate
    public let endDate: LocalDate
    public let isActive: Bool

    public init(
        id: String,
        name: String,
        remaining: Money,
        issued: Money,
        startDate: LocalDate,
        endDate: LocalDate,
        isActive: Bool
    ) {
        self.id = id
        self.name = name
        self.remaining = remaining
        self.issued = issued
        self.startDate = startDate
        self.endDate = endDate
        self.isActive = isActive
    }

    /// Whether this budget's inclusive period contains `date`.
    public func contains(_ date: LocalDate) -> Bool {
        startDate <= date && date <= endDate
    }
}

/// A live expense that can still receive a refund.
public struct RefundableExpenseOption: Sendable, Equatable, Identifiable {
    public let id: String
    public let amount: Money
    public let refundable: Money
    public let categoryName: String
    public let accountingDate: LocalDate
    public let note: String?

    public init(
        id: String,
        amount: Money,
        refundable: Money,
        categoryName: String,
        accountingDate: LocalDate,
        note: String?
    ) {
        self.id = id
        self.amount = amount
        self.refundable = refundable
        self.categoryName = categoryName
        self.accountingDate = accountingDate
        self.note = note
    }
}

/// Everything the quick-entry form needs.
public struct QuickEntryOptions: Sendable, Equatable {
    public let categories: [CategoryOption]
    public let budgets: [BudgetOption]
    public let refundableExpenses: [RefundableExpenseOption]

    public init(
        categories: [CategoryOption],
        budgets: [BudgetOption],
        refundableExpenses: [RefundableExpenseOption]
    ) {
        self.categories = categories
        self.budgets = budgets
        self.refundableExpenses = refundableExpenses
    }
}

/// One selectable fund pool with its committed (never optimistic) balance.
public struct FundPoolOption: Sendable, Equatable, Identifiable {
    public let id: String
    public let kind: PoolKind
    public let name: String
    public let balance: Money

    public var isPositive: Bool { balance.isPositive }

    public init(id: String, kind: PoolKind, name: String, balance: Money) {
        self.id = id
        self.kind = kind
        self.name = name
        self.balance = balance
    }
}

/// Explicit recovery planning for one concrete unresolved gap. Everything the UI
/// needs to present the choice in user language (names, original expense date and
/// amount, source explanation) plus the exact binding the command must echo.
public struct RecoveryOptions: Sendable, Equatable {
    public let originalExpenseID: String
    public let expenseAmount: Money
    public let expenseDate: LocalDate
    public let targetPoolID: String
    public let targetPoolName: String
    /// The concrete deficit group inside the target pool.
    public let deficitID: String
    /// The resolver-derived invalid source roots the command must echo exactly.
    public let invalidSourceLotIDs: [String]
    public let unresolvedGap: Money
    /// Same-source unconsumed fragments, tried first.
    public let candidates: [RecoverableCandidate]
    /// Explicit replacement fragments from related receiving pools + savings +
    /// unallocated. Never auto-selected.
    public let alternativeSources: [AlternativeSource]

    public var key: String { "\(originalExpenseID)#\(targetPoolID)#\(deficitID)" }

    public init(
        originalExpenseID: String,
        expenseAmount: Money,
        expenseDate: LocalDate,
        targetPoolID: String,
        targetPoolName: String,
        deficitID: String,
        invalidSourceLotIDs: [String],
        unresolvedGap: Money,
        candidates: [RecoverableCandidate],
        alternativeSources: [AlternativeSource]
    ) {
        self.originalExpenseID = originalExpenseID
        self.expenseAmount = expenseAmount
        self.expenseDate = expenseDate
        self.targetPoolID = targetPoolID
        self.targetPoolName = targetPoolName
        self.deficitID = deficitID
        self.invalidSourceLotIDs = invalidSourceLotIDs
        self.unresolvedGap = unresolvedGap
        self.candidates = candidates
        self.alternativeSources = alternativeSources
    }
}

/// The savings / unallocated view plus everything the transfer and recovery
/// entry points need. All balances are read from one committed snapshot.
public struct SavingsOverview: Sendable, Equatable {
    public let revision: LedgerRevision
    public let savings: FundPoolOption
    public let unallocated: FundPoolOption
    /// Every pool with a strictly positive balance: valid transfer **sources**.
    public let transferSources: [FundPoolOption]
    /// Every legal non-deleted destination (budgets including 0/negative, plus
    /// savings and unallocated). A transfer in may top up an overdrawn budget.
    public let transferDestinations: [FundPoolOption]
    /// Display names by pool id, so the UI never shows raw ids as labels.
    public let poolNames: [String: String]
    public let recoveryOptions: [RecoveryOptions]

    public init(
        revision: LedgerRevision,
        savings: FundPoolOption,
        unallocated: FundPoolOption,
        transferSources: [FundPoolOption],
        transferDestinations: [FundPoolOption],
        poolNames: [String: String],
        recoveryOptions: [RecoveryOptions]
    ) {
        self.revision = revision
        self.savings = savings
        self.unallocated = unallocated
        self.transferSources = transferSources
        self.transferDestinations = transferDestinations
        self.poolNames = poolNames
        self.recoveryOptions = recoveryOptions
    }
}

/// Read-only settlement material for a budget-generation re-extension or a
/// backdated correction. The UI presents the auto-usable same-source fragments and
/// the explicit choices; the planner still re-derives every binding at commit.
public struct SettlementRecoveryPreview: Sendable, Equatable {
    public let budgetID: String
    public let budgetName: String
    public let lifecycleGeneration: Int
    public let targetAmount: Money
    public let carriedAmount: Money
    /// Same-source fragments still directly in savings: usable automatically.
    public let automaticCandidates: [SettlementSourceCandidate]
    /// Every same-source descendant, including value that flowed through a budget.
    public let sameSourceCandidates: [SettlementSourceCandidate]
    /// Related receiving budgets / savings / unallocated: explicit alternatives.
    public let alternativeSources: [SettlementSourceCandidate]

    public init(
        budgetID: String,
        budgetName: String,
        lifecycleGeneration: Int,
        targetAmount: Money,
        carriedAmount: Money,
        automaticCandidates: [SettlementSourceCandidate],
        sameSourceCandidates: [SettlementSourceCandidate],
        alternativeSources: [SettlementSourceCandidate]
    ) {
        self.budgetID = budgetID
        self.budgetName = budgetName
        self.lifecycleGeneration = lifecycleGeneration
        self.targetAmount = targetAmount
        self.carriedAmount = carriedAmount
        self.automaticCandidates = automaticCandidates
        self.sameSourceCandidates = sameSourceCandidates
        self.alternativeSources = alternativeSources
    }
}

/// P5 read-only settlement queries. It is a separate protocol (not a new
/// requirement on ``LedgerQuerying``) so existing query adapters and test doubles
/// keep compiling while the settlement UI is wired in the next batch.
public protocol LedgerSettlementQuerying: Sendable {
    func settlementRecoveryPreview(budgetID: String) async throws -> SettlementRecoveryPreview
    func missingPeriodExpenseCandidates(
        budgetID: String,
        period: LedgerDateRange
    ) async throws -> [MissingPeriodExpenseCandidate]
}

public protocol LedgerHistoryQuerying: Sendable {
    func filteredLedger(_ filter: LedgerEntryFilter) async throws -> LedgerFilteredSummary
    func filteredLedgerPage(_ filter: LedgerEntryFilter) async throws -> FilteredLedgerPage
    func detailedStatistics(_ period: StatisticsPeriod) async throws -> DetailedStatistics
    func historyContext(_ member: TrashMember) async throws -> HistoryActionContext
    func trashItems() async throws -> [TrashItemRow]
}

public struct TrashItemRow: Sendable, Equatable, Identifiable {
    public let group: TrashGroup
    public let primary: TrashMember
    public let title: String
    public var id: String { group.id }
}

public struct HistoryActionContext: Sendable, Equatable {
    public let member: TrashMember
    public let transaction: Transaction?
    public let budget: Budget?
    public let category: CategoryDefinition?
    public let linkedBudgetIDs: [String]
    public let incomeAllocations: [IncomeAllocation]
    public let categories: [CategoryDefinition]
    public let budgets: [Budget]
    public let poolNames: [String: String]
    public let incomeSources: [IncomeSourceCandidate]
    public let settlementPreviews: [SettlementRecoveryPreview]
}

public struct AggregationExecution: Sendable, Equatable {
    public let name: String
    public let ranOnMainThread: Bool
}

public struct FilteredLedgerPage: Sendable, Equatable {
    public let entries: [LedgerEntryRow]
    public let summary: LedgerStatistics

    public init(entries: [LedgerEntryRow], summary: LedgerStatistics) {
        self.entries = entries
        self.summary = summary
    }
}

/// The read-only pre-aggregation port the view models consume.
public protocol LedgerQuerying: Sendable {
    func overview() async throws -> OverviewSnapshot
    func ledgerEntries() async throws -> [LedgerEntryRow]
    func budgetSummaries() async throws -> [BudgetProgress]
    func categoryRows() async throws -> [CategoryRow]
    func quickEntryOptions() async throws -> QuickEntryOptions
    func savingsOverview() async throws -> SavingsOverview
}

/// The query layer: reads one committed snapshot and pre-aggregates everything
/// the UI needs off the main thread.
///
/// It never writes and never derives a balance that can be shown before a commit
/// succeeds; the coordinator still gates every read, so a locked ledger throws
/// instead of returning facts (architecture §8/§14).
public actor LedgerQueryService: LedgerQuerying, LedgerSettlementQuerying, LedgerHistoryQuerying {
    private let signposter = OSSignposter(subsystem: "local.abacus", category: "P5Queries")
    private var aggregationExecutions: [AggregationExecution] = []
    public func aggregationEvidence() -> [AggregationExecution] { aggregationExecutions }
    private func recordAggregation(_ name: String) {
        let onMain = Thread.isMainThread
        aggregationExecutions.append(AggregationExecution(name: name, ranOnMainThread: onMain))
        signposter.emitEvent("AggregationExecutor", "mainThread=\(onMain)")
        if aggregationExecutions.count > 32 { aggregationExecutions.removeFirst() }
    }

    private let reader: any LedgerReading
    private let clock: any LedgerClock

    public init(reader: any LedgerReading, clock: any LedgerClock = FixedLedgerClock(fixedNow: Date())) {
        self.reader = reader
        self.clock = clock
    }

    // MARK: - Overview

    public func overview() async throws -> OverviewSnapshot {
        let snapshot = try await reader.ledgerSnapshot()
        let transactions = snapshot.transactions
        let today = try LocalDate(date: clock.now)

        let monthRange = try LedgerDateRange(start: today.startOfMonth, end: try today.endOfMonth)
        let monthStats = try LedgerCalculator.statistics(in: monthRange, transactions: transactions)
        let todayStats = try LedgerCalculator.statistics(in: try dayRange(today), transactions: transactions)
        let todayExpenseCount = transactions.filter {
            $0.isLive && $0.type == .expense && $0.accountingDate == today
        }.count

        var last7Days: [DailyExpense] = []
        for offset in stride(from: -6, through: 0, by: 1) {
            let day = try today.adding(days: offset)
            let stats = try LedgerCalculator.statistics(in: try dayRange(day), transactions: transactions)
            last7Days.append(DailyExpense(date: day, amount: stats.expense))
        }

        let savingsBalance = try savingsBalance(in: snapshot)
        let budgets = try budgetProgress(in: snapshot, today: today)

        return OverviewSnapshot(
            revision: snapshot.revision,
            today: today,
            todayExpense: todayStats.expense,
            todayExpenseCount: todayExpenseCount,
            monthExpense: monthStats.expense,
            savingsBalance: savingsBalance,
            last7Days: last7Days,
            activeBudgets: budgets.filter(\.isActive),
            recentTransactions: recentTransactions(in: snapshot, limit: 5)
        )
    }

    // MARK: - Ledger

    public func ledgerEntries() async throws -> [LedgerEntryRow] {
        let snapshot = try await reader.ledgerSnapshot()
        return try ledgerEntries(in: snapshot)
    }

    private func ledgerEntries(in snapshot: LedgerSnapshot) throws -> [LedgerEntryRow] {
        let names = budgetNames(in: snapshot)
        let refunded = try cumulativeRefunds(in: snapshot)
        return try snapshot.transactions
            .filter(\.isLive)
            .sorted { ($0.occurredAt, $0.id) > ($1.occurredAt, $1.id) }
            .map { transaction in
                let refundedAmount = refunded[transaction.id] ?? .zero
                let refundable = try refundableAmount(for: transaction, refunded: refundedAmount)
                return LedgerEntryRow(
                    id: transaction.id,
                    type: transaction.type,
                    amount: transaction.amount,
                    accountingDate: transaction.accountingDate,
                    occurredAt: transaction.occurredAt,
                    categoryName: transaction.category.displayName,
                    budgetNames: names[transaction.id] ?? [],
                    note: transaction.note,
                    originalExpenseID: transaction.originalExpenseID,
                    refundedAmount: refundedAmount,
                    refundableAmount: refundable
                )
            }
    }

    public func filteredLedger(_ filter: LedgerEntryFilter) async throws -> LedgerFilteredSummary {
        try HistoryQueries.filtered(snapshot: await reader.ledgerSnapshot(), filter: filter)
    }

    public func filteredLedgerPage(_ filter: LedgerEntryFilter) async throws -> FilteredLedgerPage {
        let snapshot = try await reader.ledgerSnapshot()
        let interval = signposter.beginInterval("FilteredLedger")
        defer { signposter.endInterval("FilteredLedger", interval) }
        recordAggregation("FilteredLedger")
        let result = try HistoryQueries.filtered(snapshot: snapshot, filter: filter)
        let rowsByID = Dictionary(uniqueKeysWithValues: try ledgerEntries(in: snapshot).map { ($0.id, $0) })
        return FilteredLedgerPage(entries: result.transactionIDs.compactMap { rowsByID[$0] },
                                  summary: result.statistics)
    }

    public func detailedStatistics(_ period: StatisticsPeriod) async throws -> DetailedStatistics {
        let snapshot = try await reader.ledgerSnapshot()
        let interval = signposter.beginInterval("DetailedStatistics")
        defer { signposter.endInterval("DetailedStatistics", interval) }
        recordAggregation("DetailedStatistics")
        return try HistoryQueries.statistics(snapshot: snapshot, period: period)
    }

    public func historyContext(_ member: TrashMember) async throws -> HistoryActionContext {
        let snapshot = try await reader.ledgerSnapshot()
        let transaction = snapshot.transactions.first { member.kind == .transaction && $0.id == member.id }
        let budget = snapshot.budgets.first { member.kind == .budget && $0.id == member.id }
        let category = snapshot.categories.first { member.kind == .category && $0.id == member.id }
        guard transaction != nil || budget != nil || category != nil else { throw LedgerInputViolation.unknownExpense(expenseID: member.id) }
        let links = snapshot.expenseBudgetLinks.filter { $0.expenseID == (transaction?.originalExpenseID ?? member.id) }.map(\.budgetID)
        let affected = budget.map { [$0.id] } ?? (transaction?.type == .expense
            ? snapshot.budgets.filter { $0.status != .deleted || links.contains($0.id) }.map(\.id) : links)
        var previews: [SettlementRecoveryPreview] = []
        for id in affected {
            if let budget = snapshot.budgets.first(where: { $0.id == id }),
               let settlement = SettlementResolver.settlement(snapshot: snapshot, budgetID: id, generation: budget.lifecycleGeneration) {
                let automatic = try SettlementResolver.autoSameSourceCandidates(snapshot: snapshot, settlement: settlement)
                let same = try SettlementResolver.sameSourceCandidates(snapshot: snapshot, settlement: settlement)
                let alternatives = try SettlementResolver.relatedAlternativeSources(snapshot: snapshot, settlement: settlement, excludingLotIDs: same.map(\.lotID))
                previews.append(SettlementRecoveryPreview(budgetID: id, budgetName: budget.name,
                    lifecycleGeneration: budget.lifecycleGeneration, targetAmount: settlement.targetAmount,
                    carriedAmount: try SettlementResolver.netCarriedAmount(snapshot: snapshot, settlement: settlement),
                    automaticCandidates: automatic, sameSourceCandidates: same,
                    alternativeSources: alternatives))
            }
        }
        var names = [LedgerPoolIDs.savings: "储蓄", LedgerPoolIDs.unallocated: "未分配"]
        for budget in snapshot.budgets { names[budget.poolID] = budget.name }
        return HistoryActionContext(member: member, transaction: transaction, budget: budget, category: category,
            linkedBudgetIDs: links, incomeAllocations: snapshot.incomeAllocations.filter { $0.incomeID == member.id },
            categories: snapshot.categories.filter { !$0.isDeleted }, budgets: snapshot.budgets,
            poolNames: names, incomeSources: transaction?.type == .income && transaction?.isLive == true
                ? try IncomeSourceResolver.candidates(snapshot: snapshot, incomeID: member.id) : [], settlementPreviews: previews)
    }

    public func trashItems() async throws -> [TrashItemRow] {
        let snapshot = try await reader.ledgerSnapshot()
        return snapshot.trashGroups.map { group in
            let expense = group.members.first { member in snapshot.transactions.contains { $0.id == member.id && $0.type == .expense } }
            let primary = expense ?? group.members[0]
            let title: String
            switch primary.kind {
            case .transaction:
                let transaction = snapshot.transactions.first { $0.id == primary.id }
                title = transaction?.note ?? transaction?.category.displayName ?? "账目"
            case .budget: title = snapshot.budgets.first { $0.id == primary.id }?.name ?? "预算"
            case .category: title = snapshot.categories.first { $0.id == primary.id }?.name ?? "分类"
            }
            return TrashItemRow(group: group, primary: primary, title: title)
        }.sorted { $0.group.deletedAt > $1.group.deletedAt }
    }

    // MARK: - Budgets / categories

    public func budgetSummaries() async throws -> [BudgetProgress] {
        let snapshot = try await reader.ledgerSnapshot()
        let today = try LocalDate(date: clock.now)
        return try budgetProgress(in: snapshot, today: today)
    }

    public func categoryRows() async throws -> [CategoryRow] {
        let snapshot = try await reader.ledgerSnapshot()
        var counts: [String: Int] = [:]
        for transaction in snapshot.transactions where transaction.isLive {
            if let id = transaction.category.categoryID {
                counts[id, default: 0] += 1
            }
        }
        return snapshot.categories
            .map { definition in
                CategoryRow(
                    id: definition.id,
                    name: definition.name,
                    icon: definition.icon,
                    isDeleted: definition.isDeleted,
                    transactionCount: counts[definition.id] ?? 0
                )
            }
            .sorted { lhs, rhs in
                let leftRank = LedgerPresetCategories.rank(of: lhs.id)
                let rightRank = LedgerPresetCategories.rank(of: rhs.id)
                if leftRank != rightRank { return leftRank < rightRank }
                return (lhs.name, lhs.id) < (rhs.name, rhs.id)
            }
    }

    public func quickEntryOptions() async throws -> QuickEntryOptions {
        let snapshot = try await reader.ledgerSnapshot()
        let today = try LocalDate(date: clock.now)
        let refunded = try cumulativeRefunds(in: snapshot)

        let categories = snapshot.categories
            .filter { !$0.isDeleted }
            .sorted { lhs, rhs in
                let leftRank = LedgerPresetCategories.rank(of: lhs.id)
                let rightRank = LedgerPresetCategories.rank(of: rhs.id)
                if leftRank != rightRank { return leftRank < rightRank }
                return (lhs.name, lhs.id) < (rhs.name, rhs.id)
            }
            .map { CategoryOption(id: $0.id, name: $0.name, icon: $0.icon) }

        let budgets = try budgetProgress(in: snapshot, today: today)
            .map {
                BudgetOption(
                    id: $0.budgetID,
                    name: $0.name,
                    remaining: $0.remaining,
                    issued: $0.issued,
                    startDate: $0.startDate,
                    endDate: $0.endDate,
                    isActive: $0.isActive
                )
            }

        let refundables = try snapshot.transactions
            .filter { $0.isLive && $0.type == .expense }
            .compactMap { transaction -> RefundableExpenseOption? in
                let used = refunded[transaction.id] ?? .zero
                let refundable = try refundableAmount(for: transaction, refunded: used)
                guard refundable.isPositive else { return nil }
                return RefundableExpenseOption(
                    id: transaction.id,
                    amount: transaction.amount,
                    refundable: refundable,
                    categoryName: transaction.category.displayName,
                    accountingDate: transaction.accountingDate,
                    note: transaction.note
                )
            }
            .sorted { ($0.accountingDate, $0.id) > ($1.accountingDate, $1.id) }

        return QuickEntryOptions(categories: categories, budgets: budgets, refundableExpenses: refundables)
    }

    // MARK: - Savings / unallocated / recovery

    public func savingsOverview() async throws -> SavingsOverview {
        let snapshot = try await reader.ledgerSnapshot()
        let names = budgetNamesByID(in: snapshot)
        let deletedBudgetIDs = Set(snapshot.budgets.filter { $0.status == .deleted }.map(\.id))

        func option(for pool: Pool) throws -> FundPoolOption {
            let balance = try LedgerCalculator.poolBalance(poolID: pool.id, postings: snapshot.postings)
            let name: String
            switch pool.kind {
            case .savings: name = "储蓄"
            case .unallocated: name = "未分配资金"
            case .budget: name = pool.budgetID.flatMap { names[$0] } ?? "预算"
            }
            return FundPoolOption(id: pool.id, kind: pool.kind, name: name, balance: balance)
        }

        // The two singleton pools always exist in a migrated ledger; fall back to a
        // zero-valued option if a hand-built snapshot omitted them.
        let savingsPool = snapshot.pools.first(where: { $0.kind == .savings })
        let unallocatedPool = snapshot.pools.first(where: { $0.kind == .unallocated })
        let savings = try savingsPool.map(option(for:))
            ?? FundPoolOption(id: LedgerPoolIDs.savings, kind: .savings, name: "储蓄", balance: .zero)
        let unallocated = try unallocatedPool.map(option(for:))
            ?? FundPoolOption(id: LedgerPoolIDs.unallocated, kind: .unallocated, name: "未分配资金", balance: .zero)

        var sources: [FundPoolOption] = []
        var destinations: [FundPoolOption] = []
        var poolNames: [String: String] = [:]
        for pool in snapshot.pools {
            if pool.kind == .budget, let budgetID = pool.budgetID, deletedBudgetIDs.contains(budgetID) {
                continue
            }
            let option = try option(for: pool)
            poolNames[pool.id] = option.name
            destinations.append(option)
            if option.balance.isPositive { sources.append(option) }
        }
        let order: (FundPoolOption, FundPoolOption) -> Bool = { lhs, rhs in
            if lhs.kind != rhs.kind { return lhs.kind.rawValue < rhs.kind.rawValue }
            if lhs.name != rhs.name { return lhs.name < rhs.name }
            return lhs.id < rhs.id
        }
        sources.sort(by: order)
        destinations.sort(by: order)

        var recoveries: [RecoveryOptions] = []
        for transaction in snapshot.transactions where transaction.isLive && transaction.type == .expense {
            let gaps = try ProvenanceResolver.unresolvedGaps(
                snapshot: snapshot,
                originalExpenseID: transaction.id
            )
            for gap in gaps {
                let invalidSource = try ProvenanceResolver.invalidSourceLotIDs(
                    snapshot: snapshot,
                    originalExpenseID: transaction.id,
                    targetPoolID: gap.poolID,
                    deficitID: gap.deficitID
                )
                let candidates = try ProvenanceResolver.sameSourceCandidates(
                    snapshot: snapshot,
                    originalExpenseID: transaction.id,
                    targetPoolID: gap.poolID,
                    deficitID: gap.deficitID
                )
                let alternatives = try ProvenanceResolver.relatedAlternativeSources(
                    snapshot: snapshot,
                    invalidSourceLotIDs: invalidSource,
                    targetPoolID: gap.poolID,
                    excludingLotIDs: candidates.map(\.lotID)
                )
                recoveries.append(
                    RecoveryOptions(
                        originalExpenseID: transaction.id,
                        expenseAmount: transaction.amount,
                        expenseDate: transaction.accountingDate,
                        targetPoolID: gap.poolID,
                        targetPoolName: poolNames[gap.poolID] ?? "预算",
                        deficitID: gap.deficitID,
                        invalidSourceLotIDs: invalidSource,
                        unresolvedGap: gap.unresolved,
                        candidates: candidates,
                        alternativeSources: alternatives
                    )
                )
            }
        }
        recoveries.sort { $0.key < $1.key }

        return SavingsOverview(
            revision: snapshot.revision,
            savings: savings,
            unallocated: unallocated,
            transferSources: sources,
            transferDestinations: destinations,
            poolNames: poolNames,
            recoveryOptions: recoveries
        )
    }

    // MARK: - Settlements (P5)

    public func settlementRecoveryPreview(budgetID: String) async throws -> SettlementRecoveryPreview {
        let snapshot = try await reader.ledgerSnapshot()
        guard let budget = snapshot.budgets.first(where: { $0.id == budgetID }) else {
            throw LedgerInputViolation.unknownBudget(budgetID: budgetID)
        }
        guard let settlement = SettlementResolver.settlement(
            snapshot: snapshot,
            budgetID: budget.id,
            generation: budget.lifecycleGeneration
        ) else {
            throw LedgerInputViolation.unknownSettlement(
                settlementID: "settlement-\(budget.id)-g\(budget.lifecycleGeneration)"
            )
        }
        let automatic = try SettlementResolver.autoSameSourceCandidates(snapshot: snapshot, settlement: settlement)
        let sameSource = try SettlementResolver.sameSourceCandidates(snapshot: snapshot, settlement: settlement)
        let alternatives = try SettlementResolver.relatedAlternativeSources(
            snapshot: snapshot,
            settlement: settlement,
            excludingLotIDs: sameSource.map(\.lotID)
        )
        return SettlementRecoveryPreview(
            budgetID: budget.id,
            budgetName: budget.name,
            lifecycleGeneration: budget.lifecycleGeneration,
            targetAmount: settlement.targetAmount,
            carriedAmount: settlement.carriedAmount,
            automaticCandidates: automatic,
            sameSourceCandidates: sameSource,
            alternativeSources: alternatives
        )
    }

    public func missingPeriodExpenseCandidates(
        budgetID: String,
        period: LedgerDateRange
    ) async throws -> [MissingPeriodExpenseCandidate] {
        let snapshot = try await reader.ledgerSnapshot()
        guard snapshot.budgets.contains(where: { $0.id == budgetID }) else {
            throw LedgerInputViolation.unknownBudget(budgetID: budgetID)
        }
        return SettlementResolver.missingPeriodExpenseCandidates(
            snapshot: snapshot,
            budgetID: budgetID,
            period: period
        )
    }

    // MARK: - Internals

    private func budgetNamesByID(in snapshot: LedgerSnapshot) -> [String: String] {
        var result: [String: String] = [:]
        for budget in snapshot.budgets where result[budget.id] == nil {
            result[budget.id] = budget.name
        }
        return result
    }

    private func dayRange(_ date: LocalDate) throws -> LedgerDateRange {
        try LedgerDateRange(start: date, end: date)
    }

    private func savingsBalance(in snapshot: LedgerSnapshot) throws -> Money {
        guard let savings = snapshot.pools.first(where: { $0.kind == .savings }) else { return .zero }
        return try LedgerCalculator.poolBalance(poolID: savings.id, postings: snapshot.postings)
    }

    private func budgetProgress(in snapshot: LedgerSnapshot, today: LocalDate) throws -> [BudgetProgress] {
        let refundCredits = try refundCreditsByPool(in: snapshot)
        // Income edits can issue genuinely new funding. Date relocation and
        // release/recovery postings are compensations and must not count again.
        let editedFunding = snapshot.movements.filter {
            $0.kind == .issue && snapshot.operationKinds[$0.operationID] == .editTransaction
        }
        let progress = try snapshot.budgets
            .filter { $0.status != .deleted }
            .map { budget -> BudgetProgress in
                let poolPostings = snapshot.postings.filter { $0.poolID == budget.poolID }
                let remaining = try Money.sum(poolPostings.map(\.delta))
                let fundingKinds: Set<LedgerCommandKind> = [.createBudget, .adjustBudget, .recordIncome, .transfer]
                let positiveFunding = try Money.sum(poolPostings.filter { posting in
                    guard posting.delta.isPositive, posting.settlementID == nil else { return false }
                    guard let kind = snapshot.operationKinds[posting.operationID] else { return true }
                    return fundingKinds.contains(kind)
                }.map(\.delta))
                // A refund restoration is a positive posting but not new issuance
                // or income, so it must not inflate `issued` (a refunded expense is
                // spendable again, not newly funded).
                let refundCredit = snapshot.operationKinds.isEmpty ? refundCredits[budget.poolID] ?? .zero : .zero
                let editedIssuance = try Money.sum(editedFunding.filter { $0.poolID == budget.poolID }.map(\.amount))
                let issued = try positiveFunding.adding(editedIssuance).subtracting(refundCredit)
                guard !issued.isNegative else {
                    throw LedgerInvariantViolation.refundRestorationExceedsDeduction(
                        budgetID: budget.id,
                        restored: refundCredit,
                        deducted: positiveFunding
                    )
                }
                let overdraft = try LedgerCalculator.overdraftAmount(balance: remaining)
                let status = BudgetStatus.resolve(today: today, start: budget.startDate, end: budget.endDate)
                return BudgetProgress(
                    budgetID: budget.id,
                    name: budget.name,
                    remaining: remaining,
                    issued: issued,
                    overdraft: overdraft,
                    startDate: budget.startDate,
                    endDate: budget.endDate,
                    status: status
                )
            }
        return progress.sorted { lhs, rhs in
            if lhs.isActive != rhs.isActive { return lhs.isActive }
            return (lhs.startDate, lhs.budgetID) < (rhs.startDate, rhs.budgetID)
        }
    }

    private func recentTransactions(in snapshot: LedgerSnapshot, limit: Int) -> [RecentTransaction] {
        let names = budgetNames(in: snapshot)
        return snapshot.transactions
            .filter(\.isLive)
            .sorted { ($0.occurredAt, $0.id) > ($1.occurredAt, $1.id) }
            .prefix(limit)
            .map { transaction in
                RecentTransaction(
                    id: transaction.id,
                    type: transaction.type,
                    amount: transaction.amount,
                    accountingDate: transaction.accountingDate,
                    categoryName: transaction.category.displayName,
                    budgetNames: names[transaction.id] ?? [],
                    note: transaction.note
                )
            }
    }

    private func budgetNames(in snapshot: LedgerSnapshot) -> [String: [String]] {
        var nameByID: [String: String] = [:]
        for budget in snapshot.budgets where nameByID[budget.id] == nil {
            nameByID[budget.id] = budget.name
        }
        var result: [String: [String]] = [:]
        for link in snapshot.expenseBudgetLinks {
            guard let name = nameByID[link.budgetID] else { continue }
            result[link.expenseID, default: []].append(name)
        }
        return result.mapValues { $0.sorted() }
    }

    private func cumulativeRefunds(in snapshot: LedgerSnapshot) throws -> [String: Money] {
        var result: [String: Money] = [:]
        for transaction in snapshot.transactions where transaction.isLive && transaction.type == .refund {
            guard let originalID = transaction.originalExpenseID else { continue }
            let current = result[originalID] ?? .zero
            // A dirty ledger that overflows Int64 cents must surface as an error
            // ViewState, never be silently clamped back to the previous total.
            result[originalID] = try current.adding(transaction.amount)
        }
        return result
    }

    /// The still-refundable amount of one expense row.
    ///
    /// `0` for non-expenses. For an expense it throws instead of dropping dirty
    /// data: a cumulative refund greater than the original means the ledger is
    /// inconsistent, so the whole query fails and the error reaches the UI.
    private func refundableAmount(for transaction: Transaction, refunded: Money) throws -> Money {
        guard transaction.type == .expense else { return .zero }
        guard refunded <= transaction.amount else {
            throw LedgerInvariantViolation.refundExceedsOriginal(
                refunded: refunded,
                original: transaction.amount
            )
        }
        return try transaction.amount.subtracting(refunded)
    }

    /// Refund restorations per budget pool, used to keep ``BudgetProgress/issued``
    /// from counting a refund as fresh issuance or income.
    ///
    /// The planner restores a refund to every budget linked to the original
    /// expense, so each such pool received `refund.amount` even though it is not
    /// new funding.
    private func refundCreditsByPool(in snapshot: LedgerSnapshot) throws -> [String: Money] {
        var budgetPoolByID: [String: String] = [:]
        for budget in snapshot.budgets { budgetPoolByID[budget.id] = budget.poolID }
        var linksByExpense: [String: [ExpenseBudgetLink]] = [:]
        for link in snapshot.expenseBudgetLinks {
            linksByExpense[link.expenseID, default: []].append(link)
        }

        var credits: [String: Money] = [:]
        for transaction in snapshot.transactions where transaction.isLive && transaction.type == .refund {
            guard let originalID = transaction.originalExpenseID else { continue }
            for link in linksByExpense[originalID] ?? [] {
                guard let poolID = budgetPoolByID[link.budgetID] else { continue }
                let current = credits[poolID] ?? .zero
                credits[poolID] = try current.adding(transaction.amount)
            }
        }
        return credits
    }
}
