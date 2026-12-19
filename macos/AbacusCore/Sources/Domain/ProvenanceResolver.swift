import Foundation

/// One still-unresolved deficit group of an original expense, keyed by the exact
/// `deficitID` inside one pool. A recovery targets exactly one of these, never the
/// sum across pools.
public struct UnresolvedGap: Sendable, Equatable, Hashable {
    public let deficitID: String
    public let poolID: String
    public let consumedExpenseID: String
    public let unresolved: Money

    public init(deficitID: String, poolID: String, consumedExpenseID: String, unresolved: Money) {
        self.deficitID = deficitID
        self.poolID = poolID
        self.consumedExpenseID = consumedExpenseID
        self.unresolved = unresolved
    }
}

/// Read-only provenance queries: which specific deficit groups an expense left,
/// which fragments descend from the *original invalid source* and can still be
/// recovered, and which related pools offer explicit alternative funding. Nothing
/// here writes or recurses without a hard bound.
///
/// `recoverable = min(same-source fragment remaining, that pool's positive
/// balance)` — already consumed or transferred-away value can never be offered as
/// recoverable, and a later unrelated deposit in the source pool is never counted
/// as same-source because reachability starts only from the invalid source roots
/// that existed before the gap (architecture §7).
public enum ProvenanceResolver {
    // MARK: - Unresolved gaps

    /// Every still-unresolved deficit group of `originalExpenseID`, one entry per
    /// concrete `deficitID`/pool. A non-positive group is not returned.
    public static func unresolvedGaps(
        snapshot: LedgerSnapshot,
        originalExpenseID: String
    ) throws -> [UnresolvedGap] {
        var order: [String] = []
        var poolByID: [String: String] = [:]
        var expenseByID: [String: String] = [:]
        var outstandingByID: [String: Money] = [:]

        for movement in snapshot.movements where movement.kind.isDeficit {
            let isForExpense = movement.consumedExpenseID == originalExpenseID
            if movement.amount.isPositive {
                guard isForExpense else { continue }
                let gapID = movement.deficitID ?? movement.id
                guard let consumer = movement.consumedExpenseID else { continue }
                if poolByID[gapID] == nil {
                    order.append(gapID)
                    poolByID[gapID] = movement.poolID
                    expenseByID[gapID] = consumer
                    outstandingByID[gapID] = .zero
                }
                outstandingByID[gapID] = try outstandingByID[gapID, default: .zero]
                    .adding(movement.amount)
            } else {
                guard let gapID = movement.deficitID, poolByID[gapID] != nil else { continue }
                outstandingByID[gapID] = try outstandingByID[gapID, default: .zero]
                    .adding(movement.amount)
            }
        }

        var result: [UnresolvedGap] = []
        for gapID in order {
            let outstanding = outstandingByID[gapID] ?? .zero
            guard outstanding.isPositive else { continue }
            result.append(
                UnresolvedGap(
                    deficitID: gapID,
                    poolID: poolByID[gapID] ?? "",
                    consumedExpenseID: expenseByID[gapID] ?? originalExpenseID,
                    unresolved: outstanding
                )
            )
        }
        return result
    }

    /// The total still-unresolved gap of one expense across every pool. Recovery
    /// planning uses ``unresolvedGaps`` instead; this remains for summaries.
    public static func unresolvedGap(
        snapshot: LedgerSnapshot,
        originalExpenseID: String
    ) throws -> Money {
        let gaps = try unresolvedGaps(snapshot: snapshot, originalExpenseID: originalExpenseID)
        return try Money.sum(gaps.map(\.unresolved))
    }

    /// The exact deficit group for (expense, pool, deficitID), or nil.
    public static func gap(
        snapshot: LedgerSnapshot,
        originalExpenseID: String,
        targetPoolID: String,
        deficitID: String
    ) throws -> UnresolvedGap? {
        try unresolvedGaps(snapshot: snapshot, originalExpenseID: originalExpenseID)
            .first { $0.deficitID == deficitID && $0.poolID == targetPoolID }
    }

    // MARK: - Invalid source and descendants

    /// The concrete invalid source roots for one gap: the target pool's root lots
    /// written before the gap was created, plus the lots that the expense really
    /// consumed in that pool. Only descendants of these roots may be offered as
    /// same-source; a later unrelated deposit (a root issued after the gap) is not.
    public static func invalidSourceLotIDs(
        snapshot: LedgerSnapshot,
        originalExpenseID: String,
        targetPoolID: String,
        deficitID: String
    ) throws -> [String] {
        guard let gapIndex = snapshot.movements.firstIndex(where: {
            $0.kind.isDeficit
                && $0.amount.isPositive
                && ($0.deficitID ?? $0.id) == deficitID
                && $0.consumedExpenseID == originalExpenseID
                && $0.poolID == targetPoolID
        }) else {
            throw LedgerInvariantViolation.recoveryTargetNotGap(
                targetPoolID: targetPoolID,
                expenseID: originalExpenseID,
                deficitID: deficitID
            )
        }

        var issueIndexByLot: [String: Int] = [:]
        for (index, movement) in snapshot.movements.enumerated() where movement.kind == .issue {
            if let lotID = movement.lotID, issueIndexByLot[lotID] == nil {
                issueIndexByLot[lotID] = index
            }
        }

        var roots: Set<String> = []
        for lot in snapshot.lots
        where lot.poolID == targetPoolID && lot.parentLotID == nil {
            if let issueIndex = issueIndexByLot[lot.id], issueIndex < gapIndex {
                roots.insert(lot.id)
            }
        }
        for movement in snapshot.movements
        where movement.kind == .consume
            && movement.consumedExpenseID == originalExpenseID
            && movement.poolID == targetPoolID {
            if let lotID = movement.lotID { roots.insert(lotID) }
        }
        return roots.sorted()
    }

    /// All lots forward-reachable from `roots` through the parent/child DAG. A
    /// parent cycle is rejected with a typed error instead of recursing forever.
    public static func descendantLotIDs(
        snapshot: LedgerSnapshot,
        from roots: [String]
    ) throws -> [String] {
        var lotByID: [String: FundLot] = [:]
        for lot in snapshot.lots {
            guard lotByID[lot.id] == nil else {
                throw LedgerInvariantViolation.duplicateProvenanceID(id: lot.id)
            }
            lotByID[lot.id] = lot
        }
        for lot in snapshot.lots {
            if let parent = lot.parentLotID, lotByID[parent] == nil {
                throw LedgerInvariantViolation.missingProvenanceReference(id: parent)
            }
        }

        var childrenByParent: [String: [String]] = [:]
        for lot in snapshot.lots {
            guard let parent = lot.parentLotID else { continue }
            childrenByParent[parent, default: []].append(lot.id)
        }
        for key in childrenByParent.keys { childrenByParent[key]?.sort() }

        var reachable: [String] = []
        var visited = Set<String>()
        var queue = roots.filter { lotByID[$0] != nil }
        while let id = queue.first {
            queue.removeFirst()
            guard visited.insert(id).inserted else { continue }
            reachable.append(id)
            for child in childrenByParent[id] ?? [] where !visited.contains(child) {
                queue.append(child)
            }
        }

        // Kahn cycle check over the reachable sub-graph.
        var inDegree: [String: Int] = [:]
        for id in reachable { inDegree[id] = 0 }
        for id in reachable {
            guard let parent = lotByID[id]?.parentLotID, inDegree[parent] != nil else { continue }
            inDegree[id, default: 0] += 1
        }
        var ready = reachable.filter { (inDegree[$0] ?? 0) == 0 }
        var processed = 0
        while let id = ready.first {
            ready.removeFirst()
            processed += 1
            for child in childrenByParent[id] ?? [] where inDegree[child] != nil {
                inDegree[child]! -= 1
                if inDegree[child] == 0 { ready.append(child) }
            }
        }
        if processed != reachable.count {
            let cyclic = reachable.filter { (inDegree[$0] ?? 0) > 0 }.sorted()
            throw LedgerInvariantViolation.missingProvenanceReference(
                id: cyclic.first ?? "provenance-cycle"
            )
        }
        return reachable
    }

    // MARK: - Same-source candidates

    /// Recoverable same-source fragments for one concrete gap. Reachability starts
    /// at the gap's invalid source roots, so a later unrelated deposit in the same
    /// pool is never offered; each candidate is capped by the lot's remaining
    /// amount and the pool's positive balance.
    public static func sameSourceCandidates(
        snapshot: LedgerSnapshot,
        originalExpenseID: String,
        targetPoolID: String,
        deficitID: String
    ) throws -> [RecoverableCandidate] {
        let roots = try invalidSourceLotIDs(
            snapshot: snapshot,
            originalExpenseID: originalExpenseID,
            targetPoolID: targetPoolID,
            deficitID: deficitID
        )
        let reachable = try descendantLotIDs(snapshot: snapshot, from: roots)
        return try candidates(snapshot: snapshot, lotIDs: reachable)
    }

    // MARK: - Alternative sources

    /// Explicit replacement fragments: positive available lots in savings,
    /// unallocated and every pool that received value downstream of the invalid
    /// source (the "related receiving budgets"). Pools unrelated to the chain are
    /// never offered, so an unrelated budget can never be auto-appropriated. Lots
    /// already offered as same-source candidates are excluded so a fragment is
    /// presented exactly once.
    public static func relatedAlternativeSources(
        snapshot: LedgerSnapshot,
        invalidSourceLotIDs: [String],
        targetPoolID: String,
        excludingLotIDs: [String] = []
    ) throws -> [AlternativeSource] {
        let excluded = Set(excludingLotIDs)
        let reachable = try descendantLotIDs(snapshot: snapshot, from: invalidSourceLotIDs)
        var relevantPools = Set(
            snapshot.lots.filter { reachable.contains($0.id) }.map(\.poolID)
        )
        for pool in snapshot.pools where pool.kind == .savings || pool.kind == .unallocated {
            relevantPools.insert(pool.id)
        }
        relevantPools.remove(targetPoolID)

        var result: [AlternativeSource] = []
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
                    AlternativeSource(poolID: poolID, lotID: lot.id, available: available)
                )
            }
        }
        result.sort { lhs, rhs in
            if lhs.poolID != rhs.poolID { return lhs.poolID < rhs.poolID }
            return lhs.lotID < rhs.lotID
        }
        return result
    }

    // MARK: - Internals

    private static func candidates(
        snapshot: LedgerSnapshot,
        lotIDs: [String]
    ) throws -> [RecoverableCandidate] {
        var lotByID: [String: FundLot] = [:]
        for lot in snapshot.lots { lotByID[lot.id] = lot }

        var result: [RecoverableCandidate] = []
        for id in lotIDs {
            guard let lot = lotByID[id] else { continue }
            let remaining = try LedgerCalculator.lotRemaining(lotID: id, movements: snapshot.movements)
            guard remaining.isPositive else { continue }
            let poolBalance = try LedgerCalculator.poolBalance(poolID: lot.poolID, postings: snapshot.postings)
            let positiveBalance = poolBalance.isNegative ? Money.zero : poolBalance
            let recoverable = min(remaining, positiveBalance)
            guard recoverable.isPositive else { continue }
            result.append(RecoverableCandidate(poolID: lot.poolID, lotID: lot.id, recoverable: recoverable))
        }
        return result
    }
}
