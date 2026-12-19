package com.abacus.core.domain

/**
 * One still-unresolved deficit group of an original expense, keyed by the exact [deficitId]
 * inside one pool. Recovery targets one concrete gap, never a cross-pool sum.
 */
data class UnresolvedGap(
    val deficitId: String,
    val poolId: String,
    val consumedExpenseId: String,
    val unresolved: Money,
)

/**
 * Read-only provenance queries: unresolved expense deficit groups, reachable same-source
 * fragments (capped by lot remaining and pool positive balance), and related explicit
 * alternative sources. Never mutates state and rejects parent-lot cycles deterministically.
 */
object ProvenanceResolver {
    fun unresolvedGaps(
        snapshot: LedgerSnapshot,
        originalExpenseId: String,
    ): List<UnresolvedGap> {
        val order = ArrayList<String>()
        val poolById = HashMap<String, String>()
        val expenseById = HashMap<String, String>()
        val outstandingById = HashMap<String, Money>()

        for (movement in snapshot.movements) {
            if (!movement.kind.isDeficit) continue
            if (movement.amount.isPositive) {
                if (movement.consumedExpenseId != originalExpenseId) continue
                val gapId = movement.deficitId ?: movement.id
                val consumer = movement.consumedExpenseId ?: continue
                if (!poolById.containsKey(gapId)) {
                    order.add(gapId)
                    poolById[gapId] = movement.poolId
                    expenseById[gapId] = consumer
                    outstandingById[gapId] = Money.ZERO
                }
                outstandingById[gapId] = (outstandingById[gapId] ?: Money.ZERO).plusExact(movement.amount)
            } else {
                val gapId = movement.deficitId ?: continue
                if (!poolById.containsKey(gapId)) continue
                outstandingById[gapId] = (outstandingById[gapId] ?: Money.ZERO).plusExact(movement.amount)
            }
        }

        val result = ArrayList<UnresolvedGap>()
        for (gapId in order) {
            val outstanding = outstandingById[gapId] ?: Money.ZERO
            if (!outstanding.isPositive) continue
            result.add(
                UnresolvedGap(
                    deficitId = gapId,
                    poolId = poolById[gapId].orEmpty(),
                    consumedExpenseId = expenseById[gapId] ?: originalExpenseId,
                    unresolved = outstanding,
                ),
            )
        }
        return result
    }

    fun unresolvedGap(
        snapshot: LedgerSnapshot,
        originalExpenseId: String,
    ): Money {
        val gaps = unresolvedGaps(snapshot = snapshot, originalExpenseId = originalExpenseId)
        return Money.sum(gaps.map { it.unresolved })
    }

    fun gap(
        snapshot: LedgerSnapshot,
        originalExpenseId: String,
        targetPoolId: String,
        deficitId: String,
    ): UnresolvedGap? =
        unresolvedGaps(snapshot = snapshot, originalExpenseId = originalExpenseId)
            .firstOrNull { it.deficitId == deficitId && it.poolId == targetPoolId }

    fun invalidSourceLotIds(
        snapshot: LedgerSnapshot,
        originalExpenseId: String,
        targetPoolId: String,
        deficitId: String,
    ): List<String> {
        val gapIndex = snapshot.movements.indexOfFirst {
            it.kind.isDeficit &&
                it.amount.isPositive &&
                (it.deficitId ?: it.id) == deficitId &&
                it.consumedExpenseId == originalExpenseId &&
                it.poolId == targetPoolId
        }
        if (gapIndex < 0) {
            throw LedgerInvariantViolation.RecoveryTargetNotGap(
                targetPoolId = targetPoolId,
                expenseId = originalExpenseId,
                deficitId = deficitId,
            )
        }

        val issueIndexByLot = HashMap<String, Int>()
        for ((index, movement) in snapshot.movements.withIndex()) {
            if (movement.kind != LotMovementKind.ISSUE) continue
            val lotId = movement.lotId ?: continue
            issueIndexByLot.putIfAbsent(lotId, index)
        }

        val roots = HashSet<String>()
        for (lot in snapshot.lots) {
            if (lot.poolId == targetPoolId && lot.parentLotId == null) {
                val issueIndex = issueIndexByLot[lot.id]
                if (issueIndex != null && issueIndex < gapIndex) {
                    roots.add(lot.id)
                }
            }
        }
        for (movement in snapshot.movements) {
            if (movement.kind == LotMovementKind.CONSUME &&
                movement.consumedExpenseId == originalExpenseId &&
                movement.poolId == targetPoolId
            ) {
                val lotId = movement.lotId ?: continue
                roots.add(lotId)
            }
        }
        return roots.sorted()
    }

    fun descendantLotIds(
        snapshot: LedgerSnapshot,
        fromRoots: List<String>,
    ): List<String> {
        val lotById = HashMap<String, FundLot>(snapshot.lots.size)
        for (lot in snapshot.lots) {
            if (lotById.containsKey(lot.id)) {
                throw LedgerInvariantViolation.DuplicateProvenanceId(lot.id)
            }
            lotById[lot.id] = lot
        }
        for (lot in snapshot.lots) {
            val parent = lot.parentLotId ?: continue
            if (!lotById.containsKey(parent)) {
                throw LedgerInvariantViolation.MissingProvenanceReference(parent)
            }
        }

        val childrenByParent = HashMap<String, MutableList<String>>()
        for (lot in snapshot.lots) {
            val parent = lot.parentLotId ?: continue
            childrenByParent.getOrPut(parent) { mutableListOf() }.add(lot.id)
        }
        for (list in childrenByParent.values) {
            list.sort()
        }

        val reachable = ArrayList<String>()
        val visited = HashSet<String>()
        val queue = ArrayDeque<String>()
        for (root in fromRoots) {
            if (lotById.containsKey(root)) {
                queue.addLast(root)
            }
        }
        while (queue.isNotEmpty()) {
            val id = queue.removeFirst()
            if (!visited.add(id)) continue
            reachable.add(id)
            for (child in childrenByParent[id].orEmpty()) {
                if (child !in visited) {
                    queue.addLast(child)
                }
            }
        }

        // Kahn cycle check over the reachable sub-graph.
        val inDegree = HashMap<String, Int>(reachable.size)
        for (id in reachable) {
            inDegree[id] = 0
        }
        for (id in reachable) {
            val parent = lotById[id]?.parentLotId ?: continue
            if (inDegree.containsKey(parent)) {
                inDegree[id] = (inDegree[id] ?: 0) + 1
            }
        }
        val ready = ArrayDeque<String>()
        for (id in reachable) {
            if ((inDegree[id] ?: 0) == 0) ready.addLast(id)
        }
        var processed = 0
        while (ready.isNotEmpty()) {
            val id = ready.removeFirst()
            processed += 1
            for (child in childrenByParent[id].orEmpty()) {
                if (!inDegree.containsKey(child)) continue
                val next = (inDegree[child] ?: 0) - 1
                inDegree[child] = next
                if (next == 0) ready.addLast(child)
            }
        }
        if (processed != reachable.size) {
            val cyclic = reachable.filter { (inDegree[it] ?: 0) > 0 }.sorted()
            throw LedgerInvariantViolation.MissingProvenanceReference(cyclic.firstOrNull() ?: "provenance-cycle")
        }
        return reachable
    }

    fun sameSourceCandidates(
        snapshot: LedgerSnapshot,
        originalExpenseId: String,
        targetPoolId: String,
        deficitId: String,
    ): List<RecoverableCandidate> {
        val roots = invalidSourceLotIds(
            snapshot = snapshot,
            originalExpenseId = originalExpenseId,
            targetPoolId = targetPoolId,
            deficitId = deficitId,
        )
        val reachable = descendantLotIds(snapshot = snapshot, fromRoots = roots)
        return candidates(snapshot = snapshot, lotIds = reachable)
    }

    fun relatedAlternativeSources(
        snapshot: LedgerSnapshot,
        invalidSourceLotIds: List<String>,
        targetPoolId: String,
        excludingLotIds: List<String> = emptyList(),
    ): List<AlternativeSource> {
        val excluded = excludingLotIds.toSet()
        val reachable = descendantLotIds(snapshot = snapshot, fromRoots = invalidSourceLotIds).toSet()
        val relevantPools = snapshot.lots
            .asSequence()
            .filter { it.id in reachable }
            .map { it.poolId }
            .toMutableSet()
        for (pool in snapshot.pools) {
            if (pool.kind == PoolKind.SAVINGS || pool.kind == PoolKind.UNALLOCATED) {
                relevantPools.add(pool.id)
            }
        }
        relevantPools.remove(targetPoolId)

        val result = ArrayList<AlternativeSource>()
        for (poolId in relevantPools.sorted()) {
            val poolBalance = LedgerCalculator.poolBalance(poolId = poolId, postings = snapshot.postings)
            val positive = if (poolBalance.isNegative) Money.ZERO else poolBalance
            if (!positive.isPositive) continue
            for (lot in snapshot.lots) {
                if (lot.poolId != poolId || lot.id in excluded) continue
                val remaining = LedgerCalculator.lotRemaining(lotId = lot.id, movements = snapshot.movements)
                if (!remaining.isPositive) continue
                val available = minOf(remaining, positive)
                if (!available.isPositive) continue
                result.add(AlternativeSource(poolId = poolId, lotId = lot.id, available = available))
            }
        }
        result.sortWith(compareBy<AlternativeSource> { it.poolId }.thenBy { it.lotId })
        return result
    }

    private fun candidates(
        snapshot: LedgerSnapshot,
        lotIds: List<String>,
    ): List<RecoverableCandidate> {
        val lotById = snapshot.lots.associateBy { it.id }
        val result = ArrayList<RecoverableCandidate>()
        for (id in lotIds) {
            val lot = lotById[id] ?: continue
            val remaining = LedgerCalculator.lotRemaining(lotId = id, movements = snapshot.movements)
            if (!remaining.isPositive) continue
            val poolBalance = LedgerCalculator.poolBalance(poolId = lot.poolId, postings = snapshot.postings)
            val positiveBalance = if (poolBalance.isNegative) Money.ZERO else poolBalance
            val recoverable = minOf(remaining, positiveBalance)
            if (!recoverable.isPositive) continue
            result.add(RecoverableCandidate(poolId = lot.poolId, lotId = lot.id, recoverable = recoverable))
        }
        return result
    }
}
