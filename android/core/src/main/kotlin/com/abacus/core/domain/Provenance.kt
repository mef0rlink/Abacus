package com.abacus.core.domain

/**
 * Reference to a lot that already exists (committed) or that this plan creates by index.
 */
sealed interface LotRef {
    data class Existing(val id: String) : LotRef
    data class Planned(val index: Int) : LotRef
}

/**
 * Reference to a movement that already exists (committed) or that this plan creates by index.
 */
sealed interface MovementRef {
    data class Existing(val id: String) : MovementRef
    data class Planned(val index: Int) : MovementRef
}

/**
 * Immutable provenance slice planned for insertion.
 * [id] is minted by the store inside the commit transaction.
 */
data class PlannedLot(
    val poolId: String,
    val originalAmount: Money,
    val parentLot: LotRef? = null,
    val inheritOriginOperationId: String? = null,
    val settlementId: String? = null,
    val issuedOn: LedgerDate,
)

/**
 * Append-only provenance movement planned for insertion.
 * `lot == null` iff `kind == LotMovementKind.DEFICIT`.
 */
data class PlannedMovement(
    val lot: LotRef?,
    val poolId: String,
    val kind: LotMovementKind,
    val amount: Money,
    val effectiveDate: LedgerDate,
    val sourceMovement: MovementRef? = null,
    val reversesMovement: MovementRef? = null,
    val consumedExpenseId: String? = null,
    val deficitId: String? = null,
)

internal data class EngineLot(
    val id: String,
    val poolId: String,
    val originalAmount: Money,
    val originOperationId: String,
    val parentLotId: String?,
    val settlementId: String?,
    val issuedOn: LedgerDate,
    var remaining: Money,
    val planned: Boolean,
)

internal data class EngineMovement(
    val id: String,
    val lotId: String?,
    val poolId: String,
    val kind: LotMovementKind,
    val amount: Money,
    val effectiveDate: LedgerDate,
    val postingId: String? = null,
    val sourceMovementId: String? = null,
    val reversesMovementId: String? = null,
    val consumedExpenseId: String? = null,
    val deficitId: String? = null,
    val planned: Boolean,
    val operationId: String? = null,
) {
    constructor(movement: LotMovement) : this(
        id = movement.id,
        lotId = movement.lotId,
        poolId = movement.poolId,
        kind = movement.kind,
        amount = movement.amount,
        effectiveDate = movement.effectiveDate,
        postingId = movement.postingId,
        sourceMovementId = movement.sourceMovementId,
        reversesMovementId = movement.reversesMovementId,
        consumedExpenseId = movement.consumedExpenseId,
        deficitId = movement.deficitId,
        planned = false,
        operationId = movement.operationId,
    )
}

internal data class DeficitGap(
    val id: String,
    val poolId: String,
    val consumedExpenseId: String?,
    var outstanding: Money,
    val order: Int,
)

internal data class RecoveryPostingLeg(
    val poolId: String,
    val delta: Money,
    val kind: LotMovementKind,
    val reversesMovementId: String?,
    val settlementId: String? = null,
)

internal data class RecoveryPlanResult(
    val allocationLeg: RecoveryAllocation.Leg,
    val postingLegs: List<RecoveryPostingLeg>,
)

internal data class SettlementRecoveryLeg(
    val sourcePoolId: String,
    val sourceLotId: String,
    val amount: Money,
    val isAlternative: Boolean,
    val originPoolId: String,
    val originLotId: String,
    val hops: List<RecoveryAllocation.TransferHop>,
)

internal data class SettlementAdjustment(
    val settlementId: String,
    val amount: Money,
)

internal data class SettlementRecoveryResult(
    val leg: SettlementRecoveryLeg,
    val postingLegs: List<RecoveryPostingLeg>,
    val settlementAdjustments: List<SettlementAdjustment>,
    val targetLotId: String,
)

/**
 * Pure, side-effect-free provenance engine deriving [FundLot] and [LotMovement]
 * facts for every economically meaningful command and for P0–P3 backfill.
 */
internal class ProvenanceBuilder(
    snapshot: LedgerSnapshot,
    private val idPrefix: String,
    private var currentOperationId: String,
    private val planning: Boolean,
) {
    val lots: MutableList<EngineLot>
    val movements: MutableList<EngineMovement>
    val deficits: MutableList<DeficitGap>

    private var nextLot = 0
    private var nextMovement = 0
    private var nextGap = 0

    init {
        val lotIndexById = HashMap<String, Int>(snapshot.lots.size)
        val engineLots = ArrayList<EngineLot>(snapshot.lots.size)
        for (lot in snapshot.lots) {
            if (lotIndexById.containsKey(lot.id)) {
                throw LedgerInvariantViolation.DuplicateProvenanceId(lot.id)
            }
            lotIndexById[lot.id] = engineLots.size
            engineLots.add(
                EngineLot(
                    id = lot.id,
                    poolId = lot.poolId,
                    originalAmount = lot.originalAmount,
                    originOperationId = lot.originOperationId,
                    parentLotId = lot.parentLotId,
                    settlementId = lot.settlementId,
                    issuedOn = lot.issuedOn,
                    remaining = Money.ZERO,
                    planned = false,
                ),
            )
        }
        lots = engineLots

        val movementById = HashMap<String, EngineMovement>(snapshot.movements.size)
        val movementIndexById = HashMap<String, Int>(snapshot.movements.size)
        val engineMovements = ArrayList<EngineMovement>(snapshot.movements.size)
        for (movement in snapshot.movements) {
            if (movementById.containsKey(movement.id)) {
                throw LedgerInvariantViolation.DuplicateProvenanceId(movement.id)
            }
            val lotId = movement.lotId
            if (lotId != null && !lotIndexById.containsKey(lotId)) {
                throw LedgerInvariantViolation.MissingProvenanceReference(lotId)
            }
            validateMovementSign(movement)
            val engine = EngineMovement(movement)
            movementById[movement.id] = engine
            movementIndexById[movement.id] = engineMovements.size
            engineMovements.add(engine)
        }
        movements = engineMovements

        // Validate pool consistency and time-DAG references (source / reverses must be earlier in write order).
        for ((index, movement) in engineMovements.withIndex()) {
            val lotId = movement.lotId
            if (lotId != null) {
                val lotIndex = lotIndexById[lotId]
                if (lotIndex != null && engineLots[lotIndex].poolId != movement.poolId) {
                    throw LedgerInvariantViolation.MovementPoolMismatch(
                        movementId = movement.id,
                        poolId = movement.poolId,
                        lotPoolId = engineLots[lotIndex].poolId,
                    )
                }
            }

            val sourceId = movement.sourceMovementId
            if (sourceId != null) {
                val original = movementById[sourceId]
                    ?: throw LedgerInvariantViolation.MissingProvenanceReference(sourceId)
                val sourceIndex = movementIndexById[sourceId]
                if (sourceIndex == null || sourceIndex >= index) {
                    throw LedgerInvariantViolation.MovementReferenceNotEarlier(
                        movementId = movement.id,
                        referenceId = sourceId,
                    )
                }
                if (movement.kind == LotMovementKind.TRANSFER_IN) {
                    val childParent = movement.lotId
                        ?.let { lotIndexById[it] }
                        ?.let { engineLots[it].parentLotId }
                    if (original.kind != LotMovementKind.TRANSFER_OUT ||
                        original.amount.negatedExact() != movement.amount ||
                        childParent != original.lotId
                    ) {
                        throw LedgerInvariantViolation.TransferPairMismatch(
                            movementId = movement.id,
                            sourceId = sourceId,
                        )
                    }
                }
                if (movement.kind == LotMovementKind.RELEASE) {
                    if (original.kind != LotMovementKind.CONSUME) {
                        throw LedgerInvariantViolation.ReleaseSourceNotConsume(
                            movementId = movement.id,
                            sourceId = sourceId,
                        )
                    }
                    if (original.lotId != movement.lotId ||
                        original.poolId != movement.poolId ||
                        original.consumedExpenseId != movement.consumedExpenseId
                    ) {
                        throw LedgerInvariantViolation.ReleaseScopeMismatch(
                            movementId = movement.id,
                            sourceId = sourceId,
                        )
                    }
                }
            } else if (movement.kind == LotMovementKind.TRANSFER_IN) {
                throw LedgerInvariantViolation.TransferInMissingSource(movement.id)
            }

            val reverseId = movement.reversesMovementId
            if (reverseId != null) {
                if (!movementById.containsKey(reverseId)) {
                    throw LedgerInvariantViolation.MissingProvenanceReference(reverseId)
                }
                val reverseIndex = movementIndexById[reverseId]
                if (reverseIndex == null || reverseIndex >= index) {
                    throw LedgerInvariantViolation.MovementReferenceNotEarlier(
                        movementId = movement.id,
                        referenceId = reverseId,
                    )
                }
            }
        }

        validateLotDag(engineLots, lotIndexById)
        validateFragmentShares(engineLots, lotIndexById)

        val remainingByLot = HashMap<String, Money>()
        for (movement in engineMovements) {
            val id = movement.lotId ?: continue
            val current = remainingByLot[id] ?: Money.ZERO
            remainingByLot[id] = current.plusExact(movement.amount)
        }
        for (i in lots.indices) {
            lots[i].remaining = remainingByLot[lots[i].id] ?: Money.ZERO
        }

        val gaps = ArrayList<DeficitGap>()
        val indexByGapId = HashMap<String, Int>()
        for (movement in engineMovements) {
            if (!movement.kind.isDeficit) continue
            if (movement.amount.isPositive) {
                val gapId = movement.deficitId ?: movement.id
                val existingIndex = indexByGapId[gapId]
                if (existingIndex != null) {
                    if (gaps[existingIndex].poolId != movement.poolId) {
                        throw LedgerInvariantViolation.DeficitPoolMismatch(
                            deficitId = gapId,
                            expectedPoolId = gaps[existingIndex].poolId,
                            movementPoolId = movement.poolId,
                        )
                    }
                    gaps[existingIndex].outstanding = gaps[existingIndex].outstanding.plusExact(movement.amount)
                } else {
                    indexByGapId[gapId] = gaps.size
                    gaps.add(
                        DeficitGap(
                            id = gapId,
                            poolId = movement.poolId,
                            consumedExpenseId = movement.consumedExpenseId,
                            outstanding = movement.amount,
                            order = gaps.size,
                        ),
                    )
                }
            } else {
                val deficitId = movement.deficitId
                    ?: throw LedgerInvariantViolation.MissingProvenanceReference(movement.id)
                val gapIndex = indexByGapId[deficitId]
                    ?: throw LedgerInvariantViolation.MissingProvenanceReference(deficitId)
                if (gaps[gapIndex].poolId != movement.poolId) {
                    throw LedgerInvariantViolation.DeficitPoolMismatch(
                        deficitId = deficitId,
                        expectedPoolId = gaps[gapIndex].poolId,
                        movementPoolId = movement.poolId,
                    )
                }
                val updated = gaps[gapIndex].outstanding.plusExact(movement.amount)
                if (updated.isNegative) {
                    throw LedgerInvariantViolation.OutstandingDeficitNegative(
                        poolId = gaps[gapIndex].poolId,
                        deficit = updated,
                    )
                }
                gaps[gapIndex].outstanding = updated
            }
        }
        deficits = gaps

        for (lot in lots) {
            if (lot.remaining.isNegative) {
                throw LedgerInvariantViolation.LotRemainingNegative(lotId = lot.id, remaining = lot.remaining)
            }
        }
        validateReleasesAndCompensations(engineMovements)
        for (lot in lots) {
            if (lot.remaining > lot.originalAmount) {
                throw LedgerInvariantViolation.LotRemainingExceedsOriginal(
                    lotId = lot.id,
                    remaining = lot.remaining,
                    original = lot.originalAmount,
                )
            }
        }
    }

    fun beginOperation(operationId: String) {
        currentOperationId = operationId
    }

    private fun appendLot(
        poolId: String,
        amount: Money,
        originOperationId: String,
        parentLotId: String?,
        settlementId: String? = null,
        issuedOn: LedgerDate,
    ): String {
        val id = "${idPrefix}lot-$nextLot"
        nextLot += 1
        lots.add(
            EngineLot(
                id = id,
                poolId = poolId,
                originalAmount = amount,
                originOperationId = originOperationId,
                parentLotId = parentLotId,
                settlementId = settlementId,
                issuedOn = issuedOn,
                remaining = amount,
                planned = planning,
            ),
        )
        return id
    }

    private fun appendMovement(
        lotId: String?,
        poolId: String,
        kind: LotMovementKind,
        amount: Money,
        effectiveDate: LedgerDate,
        sourceMovementId: String? = null,
        reversesMovementId: String? = null,
        consumedExpenseId: String? = null,
        deficitId: String? = null,
    ): String {
        val id = "${idPrefix}movement-$nextMovement"
        nextMovement += 1
        movements.add(
            EngineMovement(
                id = id,
                lotId = lotId,
                poolId = poolId,
                kind = kind,
                amount = amount,
                effectiveDate = effectiveDate,
                postingId = null,
                sourceMovementId = sourceMovementId,
                reversesMovementId = reversesMovementId,
                consumedExpenseId = consumedExpenseId,
                deficitId = deficitId,
                planned = planning,
                operationId = if (planning) null else currentOperationId,
            ),
        )
        return id
    }

    fun balance(poolId: String): Money {
        val lotBalance = Money.sum(lots.asSequence().filter { it.poolId == poolId }.map { it.remaining }.asIterable())
        val deficit = Money.sum(deficits.asSequence().filter { it.poolId == poolId }.map { it.outstanding }.asIterable())
        return lotBalance.minusExact(deficit)
    }

    fun lotRemaining(lotId: String): Money =
        lots.firstOrNull { it.id == lotId }?.remaining
            ?: throw LedgerInputViolation.UnknownLot(lotId)

    private fun releasedAmount(consumeMovementId: String): Money {
        val releaseIds = HashSet<String>()
        var total = Money.ZERO
        for (movement in movements) {
            if (movement.kind == LotMovementKind.RELEASE && movement.sourceMovementId == consumeMovementId) {
                total = total.plusExact(movement.amount)
                releaseIds.add(movement.id)
            }
        }
        for (movement in movements) {
            if (movement.kind == LotMovementKind.COMPENSATE) {
                val reversed = movement.reversesMovementId ?: continue
                if (reversed in releaseIds) {
                    total = total.plusExact(movement.amount)
                }
            }
        }
        return total
    }

    private fun consume(
        lotIndex: Int,
        amount: Money,
        effectiveDate: LedgerDate,
        consumedExpenseId: String?,
        deficitId: String?,
    ): String {
        if (!amount.isPositive) {
            throw LedgerInvariantViolation.TransactionAmountNotPositive(amount)
        }
        val lot = lots[lotIndex]
        val movementId = appendMovement(
            lotId = lot.id,
            poolId = lot.poolId,
            kind = LotMovementKind.CONSUME,
            amount = amount.negatedExact(),
            effectiveDate = effectiveDate,
            consumedExpenseId = consumedExpenseId,
            deficitId = deficitId,
        )
        lot.remaining = lot.remaining.minusExact(amount)
        return movementId
    }

    private fun fillGap(
        gapIndex: Int,
        fromLotIndex: Int,
        amount: Money,
        effectiveDate: LedgerDate,
    ) {
        if (!amount.isPositive) {
            throw LedgerInvariantViolation.TransactionAmountNotPositive(amount)
        }
        val gap = deficits[gapIndex]
        val consumeId = consume(
            lotIndex = fromLotIndex,
            amount = amount,
            effectiveDate = effectiveDate,
            consumedExpenseId = gap.consumedExpenseId,
            deficitId = gap.id,
        )
        appendMovement(
            lotId = null,
            poolId = gap.poolId,
            kind = LotMovementKind.DEFICIT,
            amount = amount.negatedExact(),
            effectiveDate = effectiveDate,
            sourceMovementId = consumeId,
            consumedExpenseId = gap.consumedExpenseId,
            deficitId = gap.id,
        )
        gap.outstanding = gap.outstanding.minusExact(amount)
    }

    fun credit(
        poolId: String,
        amount: Money,
        effectiveDate: LedgerDate,
        inheritOriginOperationId: String? = null,
    ) {
        if (!amount.isPositive) {
            throw LedgerInvariantViolation.TransactionAmountNotPositive(amount)
        }
        val lotId = appendLot(
            poolId = poolId,
            amount = amount,
            originOperationId = inheritOriginOperationId ?: currentOperationId,
            parentLotId = null,
            issuedOn = effectiveDate,
        )
        appendMovement(
            lotId = lotId,
            poolId = poolId,
            kind = LotMovementKind.ISSUE,
            amount = amount,
            effectiveDate = effectiveDate,
        )
        val lotIndex = lots.lastIndex
        var remaining = amount
        for (index in deficits.indices) {
            val gap = deficits[index]
            if (gap.poolId != poolId || !gap.outstanding.isPositive) continue
            if (!remaining.isPositive) break
            val take = minOf(remaining, gap.outstanding)
            fillGap(gapIndex = index, fromLotIndex = lotIndex, amount = take, effectiveDate = effectiveDate)
            remaining = remaining.minusExact(take)
        }
    }

    fun debit(
        poolId: String,
        amount: Money,
        effectiveDate: LedgerDate,
        consumedExpenseId: String?,
    ) {
        if (!amount.isPositive) {
            throw LedgerInvariantViolation.TransactionAmountNotPositive(amount)
        }
        var remaining = amount
        for (index in lots.indices) {
            val lot = lots[index]
            if (lot.poolId != poolId || !lot.remaining.isPositive) continue
            if (!remaining.isPositive) break
            val take = minOf(remaining, lot.remaining)
            if (!take.isPositive) continue
            appendMovement(
                lotId = lot.id,
                poolId = poolId,
                kind = LotMovementKind.CONSUME,
                amount = take.negatedExact(),
                effectiveDate = effectiveDate,
                consumedExpenseId = consumedExpenseId,
            )
            lot.remaining = lot.remaining.minusExact(take)
            remaining = remaining.minusExact(take)
        }

        if (remaining.isPositive) {
            val gapId = "${idPrefix}gap-$nextGap"
            nextGap += 1
            deficits.add(
                DeficitGap(
                    id = gapId,
                    poolId = poolId,
                    consumedExpenseId = consumedExpenseId,
                    outstanding = remaining,
                    order = deficits.size,
                ),
            )
            appendMovement(
                lotId = null,
                poolId = poolId,
                kind = LotMovementKind.DEFICIT,
                amount = remaining,
                effectiveDate = effectiveDate,
                consumedExpenseId = consumedExpenseId,
                deficitId = gapId,
            )
        }
    }

    fun transfer(
        sourcePoolId: String,
        destinationPoolId: String,
        amount: Money,
        effectiveDate: LedgerDate,
        settlementId: String? = null,
    ): List<String> {
        if (sourcePoolId == destinationPoolId) {
            throw LedgerInputViolation.InsufficientPoolBalance(
                poolId = sourcePoolId,
                balance = Money.ZERO,
                requested = amount,
            )
        }
        if (!amount.isPositive) {
            throw LedgerInvariantViolation.TransactionAmountNotPositive(amount)
        }
        val sourceBalance = balance(sourcePoolId)
        val after = sourceBalance.minusExact(amount)
        if (after.isNegative) {
            throw LedgerInputViolation.InsufficientPoolBalance(
                poolId = sourcePoolId,
                balance = sourceBalance,
                requested = amount,
            )
        }

        var remaining = amount
        val slices = ArrayList<TransferSlice>()
        for (index in lots.indices) {
            val lot = lots[index]
            if (lot.poolId != sourcePoolId || !lot.remaining.isPositive) continue
            if (!remaining.isPositive) break
            val take = minOf(remaining, lot.remaining)
            if (!take.isPositive) continue
            val outId = appendMovement(
                lotId = lot.id,
                poolId = sourcePoolId,
                kind = LotMovementKind.TRANSFER_OUT,
                amount = take.negatedExact(),
                effectiveDate = effectiveDate,
            )
            lot.remaining = lot.remaining.minusExact(take)
            slices.add(TransferSlice(lot.id, take, lot.originOperationId, outId))
            remaining = remaining.minusExact(take)
        }
        if (!remaining.isZero) {
            throw LedgerInputViolation.InsufficientRecoverableFunds(
                requested = amount,
                available = sourceBalance,
            )
        }

        val childLotIndices = ArrayList<Int>(slices.size)
        val childLotIds = ArrayList<String>(slices.size)
        for (slice in slices) {
            val childId = appendLot(
                poolId = destinationPoolId,
                amount = slice.amount,
                originOperationId = slice.originOperationId,
                parentLotId = slice.lotId,
                settlementId = settlementId,
                issuedOn = effectiveDate,
            )
            appendMovement(
                lotId = childId,
                poolId = destinationPoolId,
                kind = LotMovementKind.TRANSFER_IN,
                amount = slice.amount,
                effectiveDate = effectiveDate,
                sourceMovementId = slice.outMovementId,
            )
            childLotIndices.add(lots.lastIndex)
            childLotIds.add(childId)
        }

        var childCursor = 0
        for (gapIndex in deficits.indices) {
            val gap = deficits[gapIndex]
            if (gap.poolId != destinationPoolId || !gap.outstanding.isPositive) continue
            if (childCursor >= childLotIndices.size) break
            val gapRemaining = gap.outstanding
            var filled = Money.ZERO
            while (filled < gapRemaining && childCursor < childLotIndices.size) {
                val lotIndex = childLotIndices[childCursor]
                val available = lots[lotIndex].remaining
                if (!available.isPositive) {
                    childCursor += 1
                    continue
                }
                val take = minOf(gapRemaining.minusExact(filled), available)
                if (!take.isPositive) break
                fillGap(gapIndex = gapIndex, fromLotIndex = lotIndex, amount = take, effectiveDate = effectiveDate)
                filled = filled.plusExact(take)
                if (lots[lotIndex].remaining.isZero) {
                    childCursor += 1
                }
            }
        }
        return childLotIds
    }

    fun recoverSettlement(
        sourceLotId: String,
        amount: Money,
        targetPoolId: String,
        targetSettlementId: String?,
        targetRootLotId: String? = null,
        isAlternative: Boolean,
        effectiveDate: LedgerDate,
    ): SettlementRecoveryResult {
        if (!amount.isPositive) {
            throw LedgerInvariantViolation.TransactionAmountNotPositive(amount)
        }
        val sourceIndex = lots.indexOfFirst { it.id == sourceLotId }
        if (sourceIndex < 0) {
            throw LedgerInputViolation.UnknownLot(sourceLotId)
        }
        val sourceAvailable = lots[sourceIndex].remaining
        if (amount > sourceAvailable) {
            throw LedgerInvariantViolation.SettlementSelectionExceedsAvailable(
                lotId = sourceLotId,
                requested = amount,
                available = sourceAvailable,
            )
        }

        val hops = ArrayList<RecoveryAllocation.TransferHop>()
        val postingLegs = ArrayList<RecoveryPostingLeg>()
        val adjustmentById = HashMap<String, Money>()
        var originIndex = sourceIndex
        var targetLotId = sourceLotId

        if (!isAlternative) {
            var currentIndex = sourceIndex
            var steps = 0
            while (if (targetRootLotId != null) lots[currentIndex].id != targetRootLotId else lots[currentIndex].poolId != targetPoolId) {
                val child = lots[currentIndex]
                val parentId = child.parentLotId
                    ?: throw LedgerInvariantViolation.SettlementSelectionNotAllowed(
                        settlementId = targetSettlementId ?: "income",
                        lotId = child.id,
                        poolId = child.poolId,
                    )
                val parentIndex = lots.indexOfFirst { it.id == parentId }
                if (parentIndex < 0) {
                    throw LedgerInvariantViolation.MissingProvenanceReference(parentId)
                }
                val inCandidates = movements.filter { it.lotId == child.id && it.kind == LotMovementKind.TRANSFER_IN }
                if (inCandidates.size != 1) {
                    throw LedgerInvariantViolation.RecoveryTransferLinkMissing(child.id)
                }
                val transferIn = inCandidates[0]
                val outId = transferIn.sourceMovementId
                    ?: throw LedgerInvariantViolation.TransferInMissingSource(transferIn.id)
                val outMovement = movements.firstOrNull { it.id == outId }
                    ?: throw LedgerInvariantViolation.MissingProvenanceReference(outId)
                if (outMovement.kind != LotMovementKind.TRANSFER_OUT || outMovement.lotId != parentId) {
                    throw LedgerInvariantViolation.TransferPairMismatch(
                        movementId = transferIn.id,
                        sourceId = outId,
                    )
                }
                val parent = lots[parentIndex]
                compensate(
                    movementId = transferIn.id,
                    amount = amount.negatedExact(),
                    effectiveDate = effectiveDate,
                )
                postingLegs.add(
                    RecoveryPostingLeg(
                        poolId = child.poolId,
                        delta = amount.negatedExact(),
                        kind = LotMovementKind.COMPENSATE,
                        reversesMovementId = transferIn.id,
                        settlementId = child.settlementId,
                    ),
                )
                compensate(
                    movementId = outMovement.id,
                    amount = amount,
                    effectiveDate = effectiveDate,
                )
                postingLegs.add(
                    RecoveryPostingLeg(
                        poolId = parent.poolId,
                        delta = amount,
                        kind = LotMovementKind.COMPENSATE,
                        reversesMovementId = outMovement.id,
                        settlementId = child.settlementId,
                    ),
                )
                val childSettlementId = child.settlementId
                if (childSettlementId != null) {
                    adjustmentById[childSettlementId] = (adjustmentById[childSettlementId] ?: Money.ZERO).plusExact(amount)
                }
                hops.add(
                    RecoveryAllocation.TransferHop(
                        childPoolId = child.poolId,
                        childLotId = child.id,
                        parentPoolId = parent.poolId,
                        parentLotId = parent.id,
                        transferInMovementId = transferIn.id,
                        transferOutMovementId = outMovement.id,
                        amount = amount,
                    ),
                )
                currentIndex = parentIndex
                steps += 1
                if (steps > lots.size) {
                    throw LedgerInvariantViolation.MissingProvenanceReference(child.id)
                }
            }
            if (lots[currentIndex].poolId != targetPoolId) {
                throw LedgerInvariantViolation.SettlementSelectionNotAllowed(
                    settlementId = targetSettlementId ?: "income",
                    lotId = lots[currentIndex].id,
                    poolId = lots[currentIndex].poolId,
                )
            }
            originIndex = currentIndex
            targetLotId = lots[currentIndex].id
        } else {
            val sourceLot = lots[sourceIndex]
            val outId = appendMovement(
                lotId = sourceLotId,
                poolId = sourceLot.poolId,
                kind = LotMovementKind.TRANSFER_OUT,
                amount = amount.negatedExact(),
                effectiveDate = effectiveDate,
            )
            sourceLot.remaining = sourceLot.remaining.minusExact(amount)
            postingLegs.add(
                RecoveryPostingLeg(
                    poolId = sourceLot.poolId,
                    delta = amount.negatedExact(),
                    kind = LotMovementKind.TRANSFER_OUT,
                    reversesMovementId = null,
                    settlementId = targetSettlementId,
                ),
            )
            val childId = appendLot(
                poolId = targetPoolId,
                amount = amount,
                originOperationId = sourceLot.originOperationId,
                parentLotId = sourceLotId,
                issuedOn = effectiveDate,
            )
            targetLotId = childId
            appendMovement(
                lotId = childId,
                poolId = targetPoolId,
                kind = LotMovementKind.TRANSFER_IN,
                amount = amount,
                effectiveDate = effectiveDate,
                sourceMovementId = outId,
            )
            postingLegs.add(
                RecoveryPostingLeg(
                    poolId = targetPoolId,
                    delta = amount,
                    kind = LotMovementKind.TRANSFER_IN,
                    reversesMovementId = null,
                    settlementId = targetSettlementId,
                ),
            )
        }

        if (targetSettlementId != null && (adjustmentById[targetSettlementId] ?: Money.ZERO) < amount) {
            adjustmentById[targetSettlementId] = amount
        }
        val adjustments = adjustmentById.entries
            .map { SettlementAdjustment(settlementId = it.key, amount = it.value) }
            .sortedBy { it.settlementId }

        return SettlementRecoveryResult(
            leg = SettlementRecoveryLeg(
                sourcePoolId = lots[sourceIndex].poolId,
                sourceLotId = sourceLotId,
                amount = amount,
                isAlternative = isAlternative,
                originPoolId = lots[originIndex].poolId,
                originLotId = lots[originIndex].id,
                hops = hops,
            ),
            postingLegs = postingLegs,
            settlementAdjustments = adjustments,
            targetLotId = targetLotId,
        )
    }

    fun refundRelease(
        poolId: String,
        expenseId: String,
        amount: Money,
        effectiveDate: LedgerDate,
    ) {
        if (!amount.isPositive) {
            throw LedgerInvariantViolation.TransactionAmountNotPositive(amount)
        }
        var remaining = amount

        // 1. Cancel this expense's own outstanding deficits in the pool.
        for (index in deficits.indices) {
            val gap = deficits[index]
            if (gap.poolId != poolId || gap.consumedExpenseId != expenseId || !gap.outstanding.isPositive) continue
            if (!remaining.isPositive) break
            val take = minOf(remaining, gap.outstanding)
            if (!take.isPositive) continue
            appendMovement(
                lotId = null,
                poolId = poolId,
                kind = LotMovementKind.DEFICIT,
                amount = take.negatedExact(),
                effectiveDate = effectiveDate,
                consumedExpenseId = expenseId,
                deficitId = gap.id,
            )
            gap.outstanding = gap.outstanding.minusExact(take)
            remaining = remaining.minusExact(take)
        }
        if (!remaining.isPositive) return

        // 2. Release the expense's real consume fragments FIFO (snapshot movements iterated without mutating size errors).
        val releasedLots = ArrayList<Int>()
        var releaseRemaining = remaining
        val existingMovementsCount = movements.size
        for (i in 0 until existingMovementsCount) {
            val consumeMovement = movements[i]
            if (consumeMovement.kind != LotMovementKind.CONSUME ||
                consumeMovement.poolId != poolId ||
                consumeMovement.consumedExpenseId != expenseId
            ) {
                continue
            }
            if (!releaseRemaining.isPositive) break
            val consumed = consumeMovement.amount.negatedExact()
            val already = releasedAmount(consumeMovement.id)
            val available = consumed.minusExact(already)
            if (!available.isPositive) continue
            val lotId = consumeMovement.lotId
                ?: throw LedgerInvariantViolation.MissingProvenanceReference(consumeMovement.id)
            val lotIndex = lots.indexOfFirst { it.id == lotId }
            if (lotIndex < 0) {
                throw LedgerInvariantViolation.MissingProvenanceReference(lotId)
            }
            val take = minOf(releaseRemaining, available)
            if (!take.isPositive) continue
            appendMovement(
                lotId = lotId,
                poolId = poolId,
                kind = LotMovementKind.RELEASE,
                amount = take,
                effectiveDate = effectiveDate,
                sourceMovementId = consumeMovement.id,
                consumedExpenseId = expenseId,
            )
            lots[lotIndex].remaining = lots[lotIndex].remaining.plusExact(take)
            releasedLots.add(lotIndex)
            releaseRemaining = releaseRemaining.minusExact(take)
        }
        if (!releaseRemaining.isZero) {
            throw LedgerInvariantViolation.ReleaseSourceUnavailable(
                poolId = poolId,
                expenseId = expenseId,
                requested = releaseRemaining,
            )
        }

        // 3. Route positive released funds into the pool's other outstanding gaps first.
        var cursor = 0
        for (gapIndex in deficits.indices) {
            val gap = deficits[gapIndex]
            if (gap.poolId != poolId || !gap.outstanding.isPositive) continue
            if (cursor >= releasedLots.size) break
            val gapRemaining = gap.outstanding
            var filled = Money.ZERO
            while (filled < gapRemaining && cursor < releasedLots.size) {
                val lotIndex = releasedLots[cursor]
                val available = lots[lotIndex].remaining
                if (!available.isPositive) {
                    cursor += 1
                    continue
                }
                val take = minOf(gapRemaining.minusExact(filled), available)
                if (!take.isPositive) break
                fillGap(gapIndex = gapIndex, fromLotIndex = lotIndex, amount = take, effectiveDate = effectiveDate)
                filled = filled.plusExact(take)
                if (lots[lotIndex].remaining.isZero) {
                    cursor += 1
                }
            }
        }
    }

    fun recover(
        sourceLotId: String,
        amount: Money,
        targetPoolId: String,
        expenseId: String,
        deficitId: String,
        invalidSourceLotIds: List<String>,
        isAlternative: Boolean,
        effectiveDate: LedgerDate,
    ): RecoveryPlanResult {
        if (!amount.isPositive) {
            throw LedgerInvariantViolation.TransactionAmountNotPositive(amount)
        }
        val sourceIndex = lots.indexOfFirst { it.id == sourceLotId }
        if (sourceIndex < 0) {
            throw LedgerInputViolation.UnknownLot(sourceLotId)
        }
        val available = lots[sourceIndex].remaining
        if (amount > available) {
            throw LedgerInvariantViolation.RecoverySelectionExceedsAvailable(
                lotId = sourceLotId,
                requested = amount,
                available = available,
            )
        }
        val gapIndex = deficits.indexOfFirst {
            it.id == deficitId && it.poolId == targetPoolId && it.consumedExpenseId == expenseId
        }
        if (gapIndex < 0) {
            throw LedgerInvariantViolation.RecoveryTargetNotGap(
                targetPoolId = targetPoolId,
                expenseId = expenseId,
                deficitId = deficitId,
            )
        }
        if (amount > deficits[gapIndex].outstanding) {
            throw LedgerInvariantViolation.RecoveryGapMismatch(
                expenseId = expenseId,
                unresolved = deficits[gapIndex].outstanding,
                selected = amount,
            )
        }

        val boundRoots = invalidSourceLotIds.toSet()
        val hops = ArrayList<RecoveryAllocation.TransferHop>()
        val postingLegs = ArrayList<RecoveryPostingLeg>()
        var currentIndex = sourceIndex

        if (!isAlternative) {
            var steps = 0
            while (lots[currentIndex].id !in boundRoots) {
                val child = lots[currentIndex]
                val parentId = child.parentLotId
                    ?: throw LedgerInvariantViolation.RecoverySourceNotAllowed(lotId = child.id, poolId = child.poolId)
                val parentIndex = lots.indexOfFirst { it.id == parentId }
                if (parentIndex < 0) {
                    throw LedgerInvariantViolation.MissingProvenanceReference(parentId)
                }
                val inCandidates = movements.filter { it.lotId == child.id && it.kind == LotMovementKind.TRANSFER_IN }
                if (inCandidates.size != 1) {
                    throw LedgerInvariantViolation.RecoveryTransferLinkMissing(child.id)
                }
                val transferIn = inCandidates[0]
                val outId = transferIn.sourceMovementId
                    ?: throw LedgerInvariantViolation.TransferInMissingSource(transferIn.id)
                val outMovement = movements.firstOrNull { it.id == outId }
                    ?: throw LedgerInvariantViolation.MissingProvenanceReference(outId)
                if (outMovement.kind != LotMovementKind.TRANSFER_OUT || outMovement.lotId != parentId) {
                    throw LedgerInvariantViolation.TransferPairMismatch(
                        movementId = transferIn.id,
                        sourceId = outId,
                    )
                }
                val parent = lots[parentIndex]
                compensate(
                    movementId = transferIn.id,
                    amount = amount.negatedExact(),
                    effectiveDate = effectiveDate,
                )
                postingLegs.add(
                    RecoveryPostingLeg(
                        poolId = child.poolId,
                        delta = amount.negatedExact(),
                        kind = LotMovementKind.COMPENSATE,
                        reversesMovementId = transferIn.id,
                    ),
                )
                compensate(
                    movementId = outMovement.id,
                    amount = amount,
                    effectiveDate = effectiveDate,
                )
                postingLegs.add(
                    RecoveryPostingLeg(
                        poolId = parent.poolId,
                        delta = amount,
                        kind = LotMovementKind.COMPENSATE,
                        reversesMovementId = outMovement.id,
                    ),
                )
                hops.add(
                    RecoveryAllocation.TransferHop(
                        childPoolId = child.poolId,
                        childLotId = child.id,
                        parentPoolId = parent.poolId,
                        parentLotId = parent.id,
                        transferInMovementId = transferIn.id,
                        transferOutMovementId = outMovement.id,
                        amount = amount,
                    ),
                )
                currentIndex = parentIndex
                steps += 1
                if (steps > lots.size) {
                    throw LedgerInvariantViolation.MissingProvenanceReference(child.id)
                }
            }
            if (lots[currentIndex].poolId != targetPoolId) {
                throw LedgerInvariantViolation.RecoverySourceNotAllowed(
                    lotId = lots[currentIndex].id,
                    poolId = lots[currentIndex].poolId,
                )
            }
        }

        val originLot = lots[currentIndex]
        val originLotId = originLot.id
        val originPoolId = originLot.poolId
        val outId = appendMovement(
            lotId = originLotId,
            poolId = originPoolId,
            kind = LotMovementKind.TRANSFER_OUT,
            amount = amount.negatedExact(),
            effectiveDate = effectiveDate,
            consumedExpenseId = expenseId,
        )
        originLot.remaining = originLot.remaining.minusExact(amount)
        postingLegs.add(
            RecoveryPostingLeg(
                poolId = originPoolId,
                delta = amount.negatedExact(),
                kind = LotMovementKind.TRANSFER_OUT,
                reversesMovementId = null,
            ),
        )

        val childId = appendLot(
            poolId = targetPoolId,
            amount = amount,
            originOperationId = originLot.originOperationId,
            parentLotId = originLotId,
            issuedOn = effectiveDate,
        )
        appendMovement(
            lotId = childId,
            poolId = targetPoolId,
            kind = LotMovementKind.TRANSFER_IN,
            amount = amount,
            effectiveDate = effectiveDate,
            sourceMovementId = outId,
        )
        postingLegs.add(
            RecoveryPostingLeg(
                poolId = targetPoolId,
                delta = amount,
                kind = LotMovementKind.TRANSFER_IN,
                reversesMovementId = null,
            ),
        )
        val childIndex = lots.lastIndex
        fillGap(gapIndex = gapIndex, fromLotIndex = childIndex, amount = amount, effectiveDate = effectiveDate)

        val allocationLeg = RecoveryAllocation.Leg(
            sourcePoolId = lots[sourceIndex].poolId,
            sourceLotId = sourceLotId,
            amount = amount,
            isAlternative = isAlternative,
            originPoolId = originPoolId,
            originLotId = originLotId,
            hops = hops,
        )
        return RecoveryPlanResult(allocationLeg = allocationLeg, postingLegs = postingLegs)
    }

    fun fillDeficit(
        poolId: String,
        consumedExpenseId: String?,
        lotId: String,
        amount: Money,
        effectiveDate: LedgerDate,
    ) {
        if (!amount.isPositive) return
        val gapIndex = deficits.indexOfFirst {
            it.poolId == poolId && it.consumedExpenseId == consumedExpenseId && it.outstanding.isPositive
        }
        if (gapIndex < 0) return
        val lotIndex = lots.indexOfFirst { it.id == lotId }
        if (lotIndex < 0) {
            throw LedgerInvariantViolation.MissingProvenanceReference(lotId)
        }
        val take = minOf(amount, deficits[gapIndex].outstanding)
        if (!take.isPositive) return
        fillGap(gapIndex = gapIndex, fromLotIndex = lotIndex, amount = take, effectiveDate = effectiveDate)
    }

    fun retractLot(
        lotId: String,
        amount: Money,
        effectiveDate: LedgerDate,
    ) {
        val index = lots.indexOfFirst { it.id == lotId }
        if (index < 0 || !amount.isPositive) {
            throw LedgerInputViolation.UnknownLot(lotId)
        }
        val lot = lots[index]
        val poolLotSum = Money.sum(lots.asSequence().filter { it.poolId == lot.poolId }.map { it.remaining }.asIterable())
        val poolDeficitSum = Money.sum(deficits.asSequence().filter { it.poolId == lot.poolId }.map { it.outstanding }.asIterable())
        val poolAvailable = poolLotSum.minusExact(poolDeficitSum)
        if (amount > lot.remaining || amount > poolAvailable) {
            throw LedgerInputViolation.InsufficientRecoverableFunds(requested = amount, available = lot.remaining)
        }
        appendMovement(
            lotId = lotId,
            poolId = lot.poolId,
            kind = LotMovementKind.CONSUME,
            amount = amount.negatedExact(),
            effectiveDate = effectiveDate,
        )
        lot.remaining = lot.remaining.minusExact(amount)
    }

    fun compensate(
        movementId: String,
        amount: Money,
        effectiveDate: LedgerDate,
    ) {
        if (amount == Money.ZERO) {
            throw LedgerInvariantViolation.ZeroAmountMovement(movementId = movementId, kind = LotMovementKind.COMPENSATE)
        }
        val original = movements.firstOrNull { it.id == movementId }
            ?: throw LedgerInputViolation.UnknownMovement(movementId)
        if (amount.isNegative == original.amount.isNegative) {
            throw LedgerInvariantViolation.CompensationSameDirection(
                movementId = movementId,
                original = original.amount,
                compensation = amount,
            )
        }

        var compensated = Money.ZERO
        for (movement in movements) {
            if (movement.reversesMovementId == movementId) {
                val magnitude = if (movement.amount.isNegative) movement.amount.negatedExact() else movement.amount
                compensated = compensated.plusExact(magnitude)
            }
        }
        val newMagnitude = if (amount.isNegative) amount.negatedExact() else amount
        val projected = compensated.plusExact(newMagnitude)
        val originalMagnitude = if (original.amount.isNegative) original.amount.negatedExact() else original.amount
        if (projected > originalMagnitude) {
            throw LedgerInvariantViolation.DuplicateCompensation(
                movementId = movementId,
                compensated = projected,
                original = originalMagnitude,
            )
        }

        if (original.kind.isDeficit) {
            val deficitId = original.deficitId ?: original.id
            val gapIndex = deficits.indexOfFirst { it.id == deficitId }
            if (gapIndex < 0) {
                throw LedgerInvariantViolation.MissingProvenanceReference(deficitId)
            }
            appendMovement(
                lotId = null,
                poolId = original.poolId,
                kind = LotMovementKind.DEFICIT,
                amount = amount,
                effectiveDate = effectiveDate,
                reversesMovementId = movementId,
                consumedExpenseId = original.consumedExpenseId,
                deficitId = deficitId,
            )
            val updated = deficits[gapIndex].outstanding.plusExact(amount)
            if (updated.isNegative) {
                throw LedgerInvariantViolation.OutstandingDeficitNegative(
                    poolId = original.poolId,
                    deficit = updated,
                )
            }
            deficits[gapIndex].outstanding = updated
        } else {
            val lotId = original.lotId
                ?: throw LedgerInvariantViolation.MissingProvenanceReference(original.id)
            val lotIndex = lots.indexOfFirst { it.id == lotId }
            if (lotIndex < 0) {
                throw LedgerInvariantViolation.MissingProvenanceReference(lotId)
            }
            appendMovement(
                lotId = lotId,
                poolId = original.poolId,
                kind = LotMovementKind.COMPENSATE,
                amount = amount,
                effectiveDate = effectiveDate,
                reversesMovementId = movementId,
                consumedExpenseId = original.consumedExpenseId,
                deficitId = original.deficitId,
            )
            val updated = lots[lotIndex].remaining.plusExact(amount)
            if (updated.isNegative) {
                throw LedgerInvariantViolation.LotRemainingNegative(lotId = lotId, remaining = updated)
            }
            lots[lotIndex].remaining = updated
        }
    }

    fun validateBalances(
        snapshot: LedgerSnapshot,
        plannedPostings: List<PlannedPosting>,
        additionalPools: List<Pool>,
    ) {
        val deltaByPool = HashMap<String, Money>()
        for (posting in snapshot.postings) {
            val current = deltaByPool[posting.poolId] ?: Money.ZERO
            deltaByPool[posting.poolId] = current.plusExact(posting.delta)
        }
        for (posting in plannedPostings) {
            val current = deltaByPool[posting.poolId] ?: Money.ZERO
            deltaByPool[posting.poolId] = current.plusExact(posting.delta)
        }

        val pools = snapshot.pools.toMutableList()
        for (extra in additionalPools) {
            if (pools.none { it.id == extra.id }) {
                pools.add(extra)
            }
        }

        for (lot in lots) {
            if (lot.remaining.isNegative) {
                throw LedgerInvariantViolation.LotRemainingNegative(lotId = lot.id, remaining = lot.remaining)
            }
        }
        for (gap in deficits) {
            if (gap.outstanding.isNegative) {
                throw LedgerInvariantViolation.OutstandingDeficitNegative(
                    poolId = gap.poolId,
                    deficit = gap.outstanding,
                )
            }
        }
        for (pool in pools) {
            val lotBalance = Money.sum(lots.asSequence().filter { it.poolId == pool.id }.map { it.remaining }.asIterable())
            val deficit = Money.sum(deficits.asSequence().filter { it.poolId == pool.id }.map { it.outstanding }.asIterable())
            val postingBalance = deltaByPool[pool.id] ?: Money.ZERO
            val expected = lotBalance.minusExact(deficit)
            if (postingBalance != expected) {
                throw LedgerInvariantViolation.PoolLotMismatch(
                    poolId = pool.id,
                    postingBalance = postingBalance,
                    lotBalance = lotBalance,
                    deficit = deficit,
                )
            }
            if (pool.kind.requiresNonNegativeBalance && postingBalance.isNegative) {
                when (pool.kind) {
                    PoolKind.SAVINGS ->
                        throw LedgerInvariantViolation.SavingsPoolNegative(poolId = pool.id, balance = postingBalance)
                    PoolKind.UNALLOCATED ->
                        throw LedgerInvariantViolation.UnallocatedPoolNegative(poolId = pool.id, balance = postingBalance)
                    PoolKind.BUDGET -> Unit
                }
            }
        }
    }

    fun toPlanned(): Pair<List<PlannedLot>, List<PlannedMovement>> {
        val plannedLots = lots.filter { it.planned }
        val lotIndexById = HashMap<String, Int>(plannedLots.size)
        for ((index, lot) in plannedLots.withIndex()) {
            lotIndexById[lot.id] = index
        }

        val plannedMovements = movements.filter { it.planned }
        val movementIndexById = HashMap<String, Int>(plannedMovements.size)
        for ((index, movement) in plannedMovements.withIndex()) {
            movementIndexById[movement.id] = index
        }

        fun lotRef(id: String?): LotRef? {
            if (id == null) return null
            val idx = lotIndexById[id]
            return if (idx != null) LotRef.Planned(idx) else LotRef.Existing(id)
        }

        fun movementRef(id: String?): MovementRef? {
            if (id == null) return null
            val idx = movementIndexById[id]
            return if (idx != null) MovementRef.Planned(idx) else MovementRef.Existing(id)
        }

        val lotsOut = plannedLots.map { lot ->
            PlannedLot(
                poolId = lot.poolId,
                originalAmount = lot.originalAmount,
                parentLot = lotRef(lot.parentLotId),
                inheritOriginOperationId = if (lot.originOperationId == CURRENT_OPERATION_MARKER) {
                    null
                } else {
                    lot.originOperationId
                },
                settlementId = lot.settlementId,
                issuedOn = lot.issuedOn,
            )
        }
        val movementsOut = plannedMovements.map { movement ->
            PlannedMovement(
                lot = lotRef(movement.lotId),
                poolId = movement.poolId,
                kind = movement.kind,
                amount = movement.amount,
                effectiveDate = movement.effectiveDate,
                sourceMovement = movementRef(movement.sourceMovementId),
                reversesMovement = movementRef(movement.reversesMovementId),
                consumedExpenseId = movement.consumedExpenseId,
                deficitId = movement.deficitId,
            )
        }
        return lotsOut to movementsOut
    }

    fun toFinal(): Pair<List<FundLot>, List<LotMovement>> {
        val lotsOut = lots.map { lot ->
            FundLot(
                id = lot.id,
                poolId = lot.poolId,
                originalAmount = lot.originalAmount,
                originOperationId = lot.originOperationId,
                parentLotId = lot.parentLotId,
                settlementId = lot.settlementId,
                issuedOn = lot.issuedOn,
            )
        }
        val movementsOut = movements.map { movement ->
            LotMovement(
                id = movement.id,
                lotId = movement.lotId,
                poolId = movement.poolId,
                operationId = movement.operationId ?: currentOperationId,
                kind = movement.kind,
                amount = movement.amount,
                effectiveDate = movement.effectiveDate,
                postingId = movement.postingId,
                sourceMovementId = movement.sourceMovementId,
                reversesMovementId = movement.reversesMovementId,
                consumedExpenseId = movement.consumedExpenseId,
                deficitId = movement.deficitId,
            )
        }
        return lotsOut to movementsOut
    }

    private data class TransferSlice(
        val lotId: String,
        val amount: Money,
        val originOperationId: String,
        val outMovementId: String,
    )

    companion object {
        const val CURRENT_OPERATION_MARKER: String = "\$current-operation\$"

        private fun validateMovementSign(movement: LotMovement) {
            when (movement.kind) {
                LotMovementKind.ISSUE, LotMovementKind.TRANSFER_IN, LotMovementKind.RELEASE -> {
                    if (!movement.amount.isPositive) {
                        throw LedgerInvariantViolation.InvalidMovementSign(
                            movementId = movement.id,
                            kind = movement.kind,
                            amount = movement.amount,
                        )
                    }
                }
                LotMovementKind.TRANSFER_OUT, LotMovementKind.CONSUME -> {
                    if (!movement.amount.isNegative) {
                        throw LedgerInvariantViolation.InvalidMovementSign(
                            movementId = movement.id,
                            kind = movement.kind,
                            amount = movement.amount,
                        )
                    }
                }
                LotMovementKind.COMPENSATE, LotMovementKind.DEFICIT -> {
                    if (movement.amount == Money.ZERO) {
                        throw LedgerInvariantViolation.ZeroAmountMovement(
                            movementId = movement.id,
                            kind = movement.kind,
                        )
                    }
                }
            }
        }

        private fun validateLotDag(lots: List<EngineLot>, lotIndexById: Map<String, Int>) {
            val childrenByParent = HashMap<Int, MutableList<Int>>()
            val inDegree = IntArray(lots.size)
            for ((index, lot) in lots.withIndex()) {
                val parentId = lot.parentLotId ?: continue
                val parentIndex = lotIndexById[parentId]
                    ?: throw LedgerInvariantViolation.MissingProvenanceReference(parentId)
                childrenByParent.getOrPut(parentIndex) { mutableListOf() }.add(index)
                inDegree[index] += 1
            }
            val ready = ArrayDeque<Int>()
            for (index in lots.indices) {
                if (inDegree[index] == 0) ready.addLast(index)
            }
            var processed = 0
            while (ready.isNotEmpty()) {
                val index = ready.removeFirst()
                processed += 1
                for (child in childrenByParent[index].orEmpty()) {
                    inDegree[child] -= 1
                    if (inDegree[child] == 0) ready.addLast(child)
                }
            }
            if (processed != lots.size) {
                val cyclic = lots.indices.firstOrNull { inDegree[it] > 0 }?.let { lots[it].id } ?: "provenance-cycle"
                throw LedgerInvariantViolation.MissingProvenanceReference(cyclic)
            }
        }

        private fun validateFragmentShares(lots: List<EngineLot>, lotIndexById: Map<String, Int>) {
            for (lot in lots) {
                val parentId = lot.parentLotId ?: continue
                val parentIndex = lotIndexById[parentId] ?: continue
                val parent = lots[parentIndex]
                if (lot.originOperationId != parent.originOperationId) {
                    throw LedgerInvariantViolation.ParentOriginMismatch(lotId = lot.id, parentId = parentId)
                }
                if (lot.originalAmount > parent.originalAmount) {
                    throw LedgerInvariantViolation.ChildShareExceedsParent(
                        lotId = lot.id,
                        parentId = parentId,
                        share = lot.originalAmount,
                        parentShare = parent.originalAmount,
                    )
                }
            }
        }

        private fun validateReleasesAndCompensations(movements: List<EngineMovement>) {
            val byId = HashMap<String, EngineMovement>(movements.size)
            for (movement in movements) {
                byId.putIfAbsent(movement.id, movement)
            }

            val reversedById = HashMap<String, Money>()
            for (movement in movements) {
                val reversedId = movement.reversesMovementId ?: continue
                val original = byId[reversedId]
                    ?: throw LedgerInvariantViolation.MissingProvenanceReference(reversedId)
                if (movement.amount.isNegative == original.amount.isNegative) {
                    throw LedgerInvariantViolation.CompensationSameDirection(
                        movementId = movement.id,
                        original = original.amount,
                        compensation = movement.amount,
                    )
                }
                val magnitude = if (movement.amount.isNegative) movement.amount.negatedExact() else movement.amount
                val current = reversedById[reversedId] ?: Money.ZERO
                reversedById[reversedId] = current.plusExact(magnitude)
            }
            for ((reversedId, total) in reversedById) {
                val original = byId[reversedId] ?: continue
                val originalMagnitude = if (original.amount.isNegative) original.amount.negatedExact() else original.amount
                if (total > originalMagnitude) {
                    throw LedgerInvariantViolation.DuplicateCompensation(
                        movementId = reversedId,
                        compensated = total,
                        original = originalMagnitude,
                    )
                }
            }

            val consumeIdByReleaseId = HashMap<String, String>()
            val representativeReleaseByConsume = HashMap<String, String>()
            val netReleasedByConsume = HashMap<String, Money>()
            for (movement in movements) {
                if (movement.kind != LotMovementKind.RELEASE) continue
                val sourceId = movement.sourceMovementId
                    ?: throw LedgerInvariantViolation.MissingProvenanceReference(movement.id)
                val original = byId[sourceId]
                    ?: throw LedgerInvariantViolation.MissingProvenanceReference(sourceId)
                if (movement.lotId != original.lotId) {
                    throw LedgerInvariantViolation.MissingProvenanceReference(movement.lotId ?: movement.id)
                }
                consumeIdByReleaseId[movement.id] = sourceId
                representativeReleaseByConsume[sourceId] = movement.id
                val current = netReleasedByConsume[sourceId] ?: Money.ZERO
                netReleasedByConsume[sourceId] = current.plusExact(movement.amount)
            }
            for (movement in movements) {
                if (movement.kind != LotMovementKind.COMPENSATE) continue
                val reversedId = movement.reversesMovementId ?: continue
                val consumeId = consumeIdByReleaseId[reversedId] ?: continue
                val current = netReleasedByConsume[consumeId] ?: Money.ZERO
                netReleasedByConsume[consumeId] = current.plusExact(movement.amount)
            }
            for ((consumeId, released) in netReleasedByConsume) {
                val consume = byId[consumeId] ?: continue
                val consumed = if (consume.amount.isNegative) consume.amount.negatedExact() else consume.amount
                if (released > consumed) {
                    throw LedgerInvariantViolation.ReleaseExceedsConsume(
                        movementId = representativeReleaseByConsume[consumeId] ?: consumeId,
                        released = released,
                        consumed = consumed,
                    )
                }
            }
        }
    }
}
