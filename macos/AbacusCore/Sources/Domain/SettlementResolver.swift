import Foundation

/// P5 read-only settlement queries: the archived generation's carryover, the real
/// fragments that can return it, the explicit related alternatives, and the
/// forgotten-period expense candidates. Nothing here writes; the planner re-derives
/// every binding inside one atomic commit (architecture §7/§9).
public enum SettlementResolver {
    // MARK: - Settlement lookup

    /// The settlement of one `(budgetID, lifecycleGeneration)`, if archived.
    public static func settlement(
        snapshot: LedgerSnapshot,
        budgetID: String,
        generation: Int
    ) -> BudgetSettlement? {
        snapshot.settlements.first {
            $0.budgetID == budgetID && $0.lifecycleGeneration == generation
        }
    }

    /// All settlements of a budget ordered by generation.
    public static func settlements(snapshot: LedgerSnapshot, budgetID: String) -> [BudgetSettlement] {
        snapshot.settlements
            .filter { $0.budgetID == budgetID }
            .sorted { $0.lifecycleGeneration < $1.lifecycleGeneration }
    }

    /// The lots the settlement actually carried into savings.
    public static func carriedLotIDs(snapshot: LedgerSnapshot, settlementID: String) -> [String] {
        snapshot.lots.filter { $0.settlementID == settlementID }.map(\.id)
    }

    /// S is derived only from immutable carryover and return postings in this
    /// settlement's originating budget pool. Stored scores never authorize money.
    public static func netCarriedAmount(snapshot: LedgerSnapshot, settlement: BudgetSettlement, additionalPostings: [PlannedPosting] = []) throws -> Money {
        guard let budget = snapshot.budgets.first(where: { $0.id == settlement.budgetID }) else {
            throw LedgerInputViolation.unknownBudget(budgetID: settlement.budgetID)
        }
        let amount = try Money.sum(snapshot.postings.lazy.filter {
            $0.poolID == budget.poolID && $0.settlementID == settlement.id
        }.map(\.delta)).adding(Money.sum(additionalPostings.filter {
            $0.poolID == budget.poolID && $0.settlementID == settlement.id
        }.map(\.delta))).negated()
        guard !amount.isNegative else { throw LedgerInvariantViolation.settlementCarriedNegative(amount) }
        return amount
    }

    // MARK: - Same-source candidates

    /// Positive fragments reachable downstream from a settlement's carried lots.
    ///
    /// A fragment is bound to the exact settlement, the invalid-source root in the
    /// budget pool, the concrete pool and the concrete lot, so an unrelated deposit
    /// can never be presented as same-source.
    public static func sameSourceCandidates(
        snapshot: LedgerSnapshot,
        settlement: BudgetSettlement
    ) throws -> [SettlementSourceCandidate] {
        let carried = carriedLotIDs(snapshot: snapshot, settlementID: settlement.id)
        guard !carried.isEmpty else { return [] }

        let lotByID = Dictionary(snapshot.lots.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let descendants = try ProvenanceResolver.descendantLotIDs(snapshot: snapshot, from: carried)

        var result: [SettlementSourceCandidate] = []
        for lotID in descendants {
            guard let lot = lotByID[lotID] else { continue }
            let remaining = try LedgerCalculator.lotRemaining(lotID: lotID, movements: snapshot.movements)
            guard remaining.isPositive else { continue }
            let poolBalance = try LedgerCalculator.poolBalance(poolID: lot.poolID, postings: snapshot.postings)
            let positive = poolBalance.isNegative ? Money.zero : poolBalance
            let available = min(remaining, positive)
            guard available.isPositive else { continue }
            guard let rootLotID = try rootLotID(
                for: lotID,
                carriedLotIDs: Set(carried),
                lotByID: lotByID
            ) else { continue }
            result.append(
                SettlementSourceCandidate(
                    settlementID: settlement.id,
                    rootLotID: rootLotID,
                    poolID: lot.poolID,
                    lotID: lot.id,
                    available: available,
                    isAlternative: false
                )
            )
        }
        return result.sorted { ($0.poolID, $0.lotID) < ($1.poolID, $1.lotID) }
    }

    /// Same-source fragments that are still directly in savings as a child of the
    /// originating budget's own pool, which the engine may return automatically
    /// without a user choice (requirements §7.8).
    ///
    /// A fragment that only reached savings *through another budget* is excluded:
    /// that flow must be resolved with an explicit user selection, never silently.
    public static func autoSameSourceCandidates(
        snapshot: LedgerSnapshot,
        settlement: BudgetSettlement
    ) throws -> [SettlementSourceCandidate] {
        let savingsPoolIDs = Set(snapshot.pools.filter { $0.kind == .savings }.map(\.id))
        guard let budgetPoolID = snapshot.budgets.first(where: { $0.id == settlement.budgetID })?.poolID else {
            return []
        }
        let lotByID = Dictionary(snapshot.lots.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return try sameSourceCandidates(snapshot: snapshot, settlement: settlement)
            .filter { candidate in
                guard savingsPoolIDs.contains(candidate.poolID) else { return false }
                guard let lot = lotByID[candidate.lotID],
                      let parentID = lot.parentLotID,
                      let parent = lotByID[parentID] else { return false }
                return parent.poolID == budgetPoolID
            }
    }

    // MARK: - Explicit alternatives

    /// Related pools that may explicitly fund a return: every pool that received
    /// value downstream of the settlement (the receiving budgets), plus savings and
    /// unallocated. Unrelated pools are never offered, and same-source fragments are
    /// excluded so a fragment is presented exactly once.
    public static func relatedAlternativeSources(
        snapshot: LedgerSnapshot,
        settlement: BudgetSettlement,
        excludingLotIDs: [String] = []
    ) throws -> [SettlementSourceCandidate] {
        let excluded = Set(excludingLotIDs)
        let carried = carriedLotIDs(snapshot: snapshot, settlementID: settlement.id)
        let descendants = try ProvenanceResolver.descendantLotIDs(snapshot: snapshot, from: carried)
        var relevantPools = Set(
            snapshot.lots.filter { descendants.contains($0.id) }.map(\.poolID)
        )
        for pool in snapshot.pools where pool.kind == .savings || pool.kind == .unallocated {
            relevantPools.insert(pool.id)
        }
        // The originating budget's own pool is same-source territory, not an
        // alternative, so it is never offered as a replacement.
        if let budget = snapshot.budgets.first(where: { $0.id == settlement.budgetID }) {
            relevantPools.remove(budget.poolID)
        }

        var result: [SettlementSourceCandidate] = []
        for poolID in relevantPools.sorted() {
            let poolBalance = try LedgerCalculator.poolBalance(poolID: poolID, postings: snapshot.postings)
            let positive = poolBalance.isNegative ? Money.zero : poolBalance
            guard positive.isPositive else { continue }
            for lot in snapshot.lots where lot.poolID == poolID {
                guard !excluded.contains(lot.id) else { continue }
                let remaining = try LedgerCalculator.lotRemaining(lotID: lot.id, movements: snapshot.movements)
                guard remaining.isPositive else { continue }
                let available = min(remaining, positive)
                guard available.isPositive else { continue }
                result.append(
                    SettlementSourceCandidate(
                        settlementID: settlement.id,
                        rootLotID: lot.id,
                        poolID: poolID,
                        lotID: lot.id,
                        available: available,
                        isAlternative: true
                    )
                )
            }
        }
        return result.sorted { ($0.poolID, $0.lotID) < ($1.poolID, $1.lotID) }
    }

    // MARK: - Forgotten-period candidates

    /// Live expenses inside `period` that are not already linked to `budgetID`.
    /// They are only offered, never auto-linked (requirements §7.6).
    public static func missingPeriodExpenseCandidates(
        snapshot: LedgerSnapshot,
        budgetID: String,
        period: LedgerDateRange
    ) -> [MissingPeriodExpenseCandidate] {
        var linksByExpense: [String: [String]] = [:]
        for link in snapshot.expenseBudgetLinks {
            linksByExpense[link.expenseID, default: []].append(link.budgetID)
        }
        return snapshot.transactions
            .filter { transaction in
                guard transaction.isLive, transaction.type == .expense else { return false }
                guard period.contains(transaction.accountingDate) else { return false }
                let linked = linksByExpense[transaction.id] ?? []
                return !linked.contains(budgetID)
            }
            .sorted { ($0.accountingDate, $0.id) < ($1.accountingDate, $1.id) }
            .map { transaction in
                MissingPeriodExpenseCandidate(
                    expenseID: transaction.id,
                    amount: transaction.amount,
                    accountingDate: transaction.accountingDate,
                    categoryName: transaction.category.displayName,
                    note: transaction.note,
                    alreadyLinkedBudgetIDs: (linksByExpense[transaction.id] ?? []).sorted()
                )
            }
    }

    // MARK: - Internals

    /// The invalid-source root for a same-source candidate: walk up the single-parent
    /// chain until the carried lot, then return its budget-pool parent.
    private static func rootLotID(
        for lotID: String,
        carriedLotIDs: Set<String>,
        lotByID: [String: FundLot]
    ) throws -> String? {
        var current = lotID
        var steps = 0
        while !carriedLotIDs.contains(current) {
            guard let lot = lotByID[current], let parent = lot.parentLotID else { return nil }
            current = parent
            steps += 1
            guard steps <= lotByID.count else { return nil }
        }
        return lotByID[current]?.parentLotID
    }
}
