package com.abacus.core.domain

import com.abacus.core.application.FixedLedgerClock
import com.abacus.core.application.LedgerAccessGate
import com.abacus.core.application.LedgerCoordinator
import com.abacus.core.application.LedgerErrorCode
import com.abacus.core.application.LedgerPoolIds
import com.abacus.core.application.LedgerQueryService
import com.abacus.core.application.LedgerStorePort
import com.abacus.core.application.LedgerWriteAuthorization
import com.abacus.core.application.LedgerWriteTransaction
import com.abacus.core.application.OperationRecord
import com.abacus.core.application.PoolBalance
import com.abacus.core.application.errorCode
import java.time.Instant
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P4RecoveryTest {
    private val sep1 = P1.date(2026, 9, 1)
    private val sep5 = P1.date(2026, 9, 5)
    private val sep10 = P1.date(2026, 9, 10)
    private val sep12 = P1.date(2026, 9, 12)
    private val sep15 = P1.date(2026, 9, 15)
    private val sep20 = P1.date(2026, 9, 20)

    private class MemoryLedgerStore : LedgerStorePort {
        private var revision = LedgerRevision.INITIAL
        private val pools = mutableListOf(
            Pool(LedgerPoolIds.SAVINGS, PoolKind.SAVINGS),
            Pool(LedgerPoolIds.UNALLOCATED, PoolKind.UNALLOCATED),
        )
        private val budgets = mutableListOf<Budget>()
        private val categories = mutableListOf<CategoryDefinition>()
        private val transactions = mutableListOf<Transaction>()
        private val links = mutableListOf<ExpenseBudgetLink>()
        private val postings = mutableListOf<Posting>()
        private val lots = mutableListOf<FundLot>()
        private val movements = mutableListOf<LotMovement>()
        private val operations = mutableMapOf<String, OperationRecord>()

        override suspend fun currentRevision(): LedgerRevision = revision

        override suspend fun readSnapshot(): LedgerSnapshot = snapshotSync()

        override suspend fun readCategories(includeDeleted: Boolean): List<CategoryDefinition> =
            categories.filter { includeDeleted || !it.isDeleted }

        override suspend fun readBudgets(includeDeleted: Boolean): List<Budget> =
            budgets.filter { includeDeleted || it.status != BudgetStatus.DELETED }

        override suspend fun readTransactions(): List<Transaction> = transactions.toList()

        override suspend fun poolBalances(): List<PoolBalance> =
            pools.map {
                PoolBalance(it.id, it.kind, LedgerCalculator.poolBalance(it.id, postings))
            }

        override suspend fun <T> performWrite(
            authorizedBy: LedgerWriteAuthorization,
            body: (LedgerWriteTransaction) -> T,
        ): T = body(Tx())

        override suspend fun businessTableCounts(): Map<String, Int> = emptyMap()

        override suspend fun postingDeltaSum(): Money = Money.sum(postings.map { it.delta })

        private fun snapshotSync(): LedgerSnapshot = LedgerSnapshot(
            revision = revision,
            pools = pools.toList(),
            budgets = budgets.toList(),
            categories = categories.toList(),
            transactions = transactions.toList(),
            expenseBudgetLinks = links.toList(),
            postings = postings.toList(),
            lots = lots.toList(),
            movements = movements.toList(),
            operationKinds = operations.values.associate { it.id to it.commandKind },
        )

        private inner class Tx : LedgerWriteTransaction {
            override fun currentRevision(): LedgerRevision = revision
            override fun snapshot(): LedgerSnapshot = snapshotSync()
            override fun matchesFingerprint(stored: String, proposed: String): Boolean = stored == proposed
            override fun operation(idempotencyKey: String): OperationRecord? = operations[idempotencyKey]
            override fun insertOperation(operation: OperationRecord) {
                operations[operation.idempotencyKey] = operation
            }

            override fun updateOperationResult(operationId: String, revision: LedgerRevision, summary: String) {
                val key = operations.entries.first { it.value.id == operationId }.key
                operations[key] = operations[key]!!.copy(resultRevision = revision, resultSummary = summary)
            }

            override fun setRevision(revision: LedgerRevision) {
                this@MemoryLedgerStore.revision = revision
            }

            override fun insertTransaction(transaction: Transaction) {
                transactions.add(transaction)
            }

            override fun updateTransactionStates(states: List<PlannedTransactionState>) = Unit
            override fun updateTransactions(transactions: List<Transaction>) = Unit
            override fun replaceExpenseBudgetLinks(replacements: List<PlannedExpenseLinksReplacement>, operationId: String) = Unit

            override fun insertExpenseBudgetLinks(links: List<ExpenseBudgetLink>, operationId: String) {
                this@MemoryLedgerStore.links.addAll(links)
            }

            override fun replaceIncomeAllocations(replacements: List<PlannedIncomeAllocationsReplacement>) = Unit
            override fun insertIncomeAllocations(allocations: List<IncomeAllocation>) = Unit

            override fun insertPostings(postings: List<PlannedPosting>, operationId: String, recordedAt: Instant) {
                postings.forEachIndexed { idx, p ->
                    this@MemoryLedgerStore.postings.add(
                        Posting("p-$operationId-$idx", operationId, p.poolId, p.delta, p.effectiveDate, settlementId = p.settlementId),
                    )
                }
            }

            override fun insertProvenance(
                lots: List<PlannedLot>,
                movements: List<PlannedMovement>,
                operationId: String,
                recordedAt: Instant,
            ) {
                val gapMap = mutableMapOf<String, String>()
                movements.filter { it.kind == LotMovementKind.DEFICIT && it.amount.isPositive }.forEach {
                    val key = it.deficitId!!
                    gapMap.getOrPut(key) { "deficit-$operationId-${gapMap.size}" }
                }
                val lotIds = mutableListOf<String>()
                lots.forEachIndexed { idx, planned ->
                    val id = "lot-$operationId-$idx"
                    val parentId = when (val ref = planned.parentLot) {
                        null -> null
                        is LotRef.Existing -> ref.id
                        is LotRef.Planned -> lotIds[ref.index]
                    }
                    this@MemoryLedgerStore.lots.add(
                        FundLot(
                            id = id,
                            poolId = planned.poolId,
                            originalAmount = planned.originalAmount,
                            originOperationId = planned.inheritOriginOperationId ?: operationId,
                            parentLotId = parentId,
                            settlementId = planned.settlementId,
                            issuedOn = planned.issuedOn,
                        ),
                    )
                    lotIds.add(id)
                }
                val mvIds = mutableListOf<String>()
                movements.forEachIndexed { idx, planned ->
                    val id = "mv-$operationId-$idx"
                    val lotId = when (val ref = planned.lot) {
                        null -> null
                        is LotRef.Existing -> ref.id
                        is LotRef.Planned -> lotIds[ref.index]
                    }
                    val srcId = when (val ref = planned.sourceMovement) {
                        null -> null
                        is MovementRef.Existing -> ref.id
                        is MovementRef.Planned -> mvIds[ref.index]
                    }
                    val revId = when (val ref = planned.reversesMovement) {
                        null -> null
                        is MovementRef.Existing -> ref.id
                        is MovementRef.Planned -> mvIds[ref.index]
                    }
                    this@MemoryLedgerStore.movements.add(
                        LotMovement(
                            id = id,
                            lotId = lotId,
                            poolId = planned.poolId,
                            operationId = operationId,
                            kind = planned.kind,
                            amount = planned.amount,
                            effectiveDate = planned.effectiveDate,
                            sourceMovementId = srcId,
                            reversesMovementId = revId,
                            consumedExpenseId = planned.consumedExpenseId,
                            deficitId = planned.deficitId?.let { gapMap[it] ?: it },
                        ),
                    )
                    mvIds.add(id)
                }
            }

            override fun createBudget(creation: PlannedBudgetCreation, operationId: String, recordedAt: Instant) {
                pools.add(creation.pool)
                budgets.add(creation.budget)
            }

            override fun adjustBudget(adjustment: PlannedBudgetAdjustment, operationId: String, recordedAt: Instant) = Unit
            override fun updateBudgetLifecycle(lifecycle: PlannedBudgetLifecycle, operationId: String, recordedAt: Instant) = Unit
            override fun insertSettlements(creations: List<PlannedSettlementCreation>, operationId: String, recordedAt: Instant) = Unit
            override fun updateSettlements(updates: List<PlannedSettlementUpdate>) = Unit
            override fun insertCategory(category: CategoryDefinition, recordedAt: Instant) = Unit
            override fun updateCategory(category: CategoryDefinition, recordedAt: Instant) = Unit
            override fun insertTrashGroups(groups: List<TrashGroup>) = Unit
            override fun purgeMembers(members: List<TrashMember>) = Unit
            override fun deleteTrashGroups(groupIds: List<String>) = Unit
        }
    }

    private fun newCoordinator(store: MemoryLedgerStore): LedgerCoordinator {
        val gate = LedgerAccessGate(locked = false)
        val seq = AtomicInteger(0)
        return LedgerCoordinator(
            store = store,
            access = gate,
            clock = FixedLedgerClock(P1.instant(sep20)),
            idGenerator = { "${seq.incrementAndGet()}" },
        )
    }

    @Test
    fun sameSourceMultiHopRecoveryUnwindsChainWithIntermediatePoolsNetZero() = runBlocking {
        val store = MemoryLedgerStore()
        val coordinator = newCoordinator(store)
        val queries = LedgerQueryService(coordinator, FixedLedgerClock(P1.instant(sep20)))

        suspend fun run(cmd: LedgerCommand) = coordinator.commit(coordinator.prepare(cmd))

        run(LedgerCommand.CreateBudget(CreateBudgetCommand("a", "预算A", Money(10_000L), sep1, P1.date(2026, 9, 30), P1.instant(sep1), P1.instant(sep1))))
        run(LedgerCommand.CreateBudget(CreateBudgetCommand("b", "预算B", Money(5_000L), sep1, P1.date(2026, 9, 30), P1.instant(sep1), P1.instant(sep1))))
        // Exhaust B's initial 50.00 so A's 100.00 passes through B -> savings as a clean single-parent 3-hop lot.
        run(LedgerCommand.RecordExpense(ExpenseCommand("e-b-seed", Money(5_000L), P1.instant(sep1), P1.instant(sep1), budgetIds = listOf("b"))))

        // Multi-hop: A -> savings -> B -> savings (100.00)
        run(LedgerCommand.Transfer(TransferCommand("t1", Money(10_000L), P1.instant(sep5), P1.instant(sep5), "pool-budget-a", LedgerPoolIds.SAVINGS)))
        run(LedgerCommand.Transfer(TransferCommand("t2", Money(10_000L), P1.instant(sep10), P1.instant(sep10), LedgerPoolIds.SAVINGS, "pool-budget-b")))
        run(LedgerCommand.Transfer(TransferCommand("t3", Money(10_000L), P1.instant(sep12), P1.instant(sep12), "pool-budget-b", LedgerPoolIds.SAVINGS)))

        // Expense on A leaves 60.00 gap.
        val exp = LedgerCommand.RecordExpense(
            ExpenseCommand("e-gap", Money(6_000L), P1.instant(sep15), P1.instant(sep15), budgetIds = listOf("a")),
        )
        coordinator.commit(coordinator.prepare(exp), com.abacus.core.application.UserConfirmation.CONFIRMED)

        val overview = queries.savingsOverview()
        assertEquals(1, overview.recoveryOptions.size)
        val option = overview.recoveryOptions.single()
        assertEquals(Money(6_000L), option.unresolvedGap)
        assertEquals(1, option.candidates.size)
        val candidate = option.candidates.single()
        assertEquals(LedgerPoolIds.SAVINGS, candidate.poolId)
        assertEquals(Money(10_000L), candidate.recoverable)

        // Recover full 60.00 from same-source multi-hop fragment.
        val recoverCmd = LedgerCommand.Recover(
            RecoveryCommand(
                id = "rec-1",
                originalExpenseId = "e-gap",
                targetPoolId = "pool-budget-a",
                deficitId = option.deficitId,
                invalidSourceLotIds = option.invalidSourceLotIds,
                selections = listOf(RecoverySelection(candidate.poolId, candidate.lotId, Money(6_000L), isAlternative = false)),
                occurredAt = P1.instant(sep20),
                recordedAt = P1.instant(sep20),
            ),
        )
        val prepared = coordinator.prepare(recoverCmd)
        val allocation = prepared.plan.recoveryAllocations.single()
        assertEquals(1, allocation.legs.size)
        assertEquals(3, allocation.legs.single().hops.size)
        // Intermediate pool-budget-b net delta in recovery postings is 0 (+60.00 - 60.00).
        val intermediateNet = Money.sum(prepared.plan.postings.filter { it.poolId == "pool-budget-b" }.map { it.delta })
        assertEquals(Money.ZERO, intermediateNet)

        coordinator.commit(prepared)

        val afterOverview = queries.savingsOverview()
        assertTrue(afterOverview.recoveryOptions.isEmpty())
        assertEquals(Money(4_000L), afterOverview.savings.balance)
        assertEquals(Money.ZERO, coordinator.budgetBalances().first { it.budgetId == "a" }.remaining)
        assertEquals(Money.ZERO, coordinator.budgetBalances().first { it.budgetId == "b" }.remaining)
        // Recovery does not inflate budget A's issued amount (remains 100.00)
        val budgetASummary = queries.budgetSummaries().first { it.budgetId == "a" }
        assertEquals(Money(10_000L), budgetASummary.issued)
    }

    @Test
    fun explicitAlternativeSourceValidationRejectsMismatchesAndUnrelatedBudgets() = runBlocking {
        val store = MemoryLedgerStore()
        val coordinator = newCoordinator(store)
        val queries = LedgerQueryService(coordinator, FixedLedgerClock(P1.instant(sep20)))

        suspend fun run(cmd: LedgerCommand) = coordinator.commit(coordinator.prepare(cmd))

        run(LedgerCommand.CreateBudget(CreateBudgetCommand("a", "预算A", Money(5_000L), sep1, P1.date(2026, 9, 30), P1.instant(sep1), P1.instant(sep1))))
        run(LedgerCommand.CreateBudget(CreateBudgetCommand("unrelated", "无关预算", Money(20_000L), sep1, P1.date(2026, 9, 30), P1.instant(sep1), P1.instant(sep1))))
        run(LedgerCommand.RecordIncome(IncomeCommand("i-alt", Money(8_000L), P1.instant(sep5), P1.instant(sep5), allocations = listOf(IncomeAllocationTarget(LedgerPoolIds.UNALLOCATED, Money(8_000L))))))

        // Transfer A's 50.00 to savings and spend it in savings via another budget or consume?
        // Actually transfer A -> savings (50.00), then A spends 40.00 creating gap 40.00, while unrelated has 200.00 and unallocated has 80.00.
        run(LedgerCommand.Transfer(TransferCommand("t1", Money(5_000L), P1.instant(sep5), P1.instant(sep5), "pool-budget-a", LedgerPoolIds.SAVINGS)))
        coordinator.commit(
            coordinator.prepare(
                LedgerCommand.RecordExpense(ExpenseCommand("e-gap", Money(4_000L), P1.instant(sep10), P1.instant(sep10), budgetIds = listOf("a"))),
            ),
            com.abacus.core.application.UserConfirmation.CONFIRMED,
        )

        val overview = queries.savingsOverview()
        val option = overview.recoveryOptions.single()
        val sameSource = option.candidates.single()
        val altUnallocated = option.alternativeSources.first { it.poolId == LedgerPoolIds.UNALLOCATED }
        // Unrelated budget must NOT appear in alternativeSources.
        assertFalse(option.alternativeSources.any { it.poolId == "pool-budget-unrelated" })

        val revBefore = coordinator.currentRevision()

        // 1. Short recovery (30.00 != 40.00) -> rejected with INSUFFICIENT_RECOVERABLE_FUNDS.
        val shortErr = assertThrows(LedgerInvariantViolation.RecoveryGapMismatch::class.java) {
            runBlocking {
                coordinator.prepare(
                    LedgerCommand.Recover(
                        RecoveryCommand(
                            id = "rec-short",
                            originalExpenseId = "e-gap",
                            targetPoolId = "pool-budget-a",
                            deficitId = option.deficitId,
                            invalidSourceLotIds = option.invalidSourceLotIds,
                            selections = listOf(RecoverySelection(altUnallocated.poolId, altUnallocated.lotId, Money(3_000L), isAlternative = true)),
                            occurredAt = P1.instant(sep20),
                            recordedAt = P1.instant(sep20),
                        ),
                    ),
                )
            }
        }
        assertEquals(LedgerErrorCode.INSUFFICIENT_RECOVERABLE_FUNDS, shortErr.errorCode)

        // 2. Mislabeled isAlternative flag (marking same-source as alternative or alternative as same-source) -> rejected.
        assertThrows(LedgerInvariantViolation.RecoverySourceNotAllowed::class.java) {
            runBlocking {
                coordinator.prepare(
                    LedgerCommand.Recover(
                        RecoveryCommand(
                            id = "rec-mislabel",
                            originalExpenseId = "e-gap",
                            targetPoolId = "pool-budget-a",
                            deficitId = option.deficitId,
                            invalidSourceLotIds = option.invalidSourceLotIds,
                            selections = listOf(RecoverySelection(sameSource.poolId, sameSource.lotId, Money(4_000L), isAlternative = true)),
                            occurredAt = P1.instant(sep20),
                            recordedAt = P1.instant(sep20),
                        ),
                    ),
                )
            }
        }

        // 3. Unrelated budget lot -> rejected.
        val unrelatedLot = store.readSnapshot().lots.first { it.poolId == "pool-budget-unrelated" }
        assertThrows(LedgerInvariantViolation.RecoverySourceNotAllowed::class.java) {
            runBlocking {
                coordinator.prepare(
                    LedgerCommand.Recover(
                        RecoveryCommand(
                            id = "rec-unrel",
                            originalExpenseId = "e-gap",
                            targetPoolId = "pool-budget-a",
                            deficitId = option.deficitId,
                            invalidSourceLotIds = option.invalidSourceLotIds,
                            selections = listOf(RecoverySelection("pool-budget-unrelated", unrelatedLot.id, Money(4_000L), isAlternative = true)),
                            occurredAt = P1.instant(sep20),
                            recordedAt = P1.instant(sep20),
                        ),
                    ),
                )
            }
        }

        // 4. Duplicate lot selection -> rejected.
        assertThrows(LedgerInvariantViolation.DuplicateRecoveryLot::class.java) {
            runBlocking {
                coordinator.prepare(
                    LedgerCommand.Recover(
                        RecoveryCommand(
                            id = "rec-dup",
                            originalExpenseId = "e-gap",
                            targetPoolId = "pool-budget-a",
                            deficitId = option.deficitId,
                            invalidSourceLotIds = option.invalidSourceLotIds,
                            selections = listOf(
                                RecoverySelection(altUnallocated.poolId, altUnallocated.lotId, Money(2_000L), isAlternative = true),
                                RecoverySelection(altUnallocated.poolId, altUnallocated.lotId, Money(2_000L), isAlternative = true),
                            ),
                            occurredAt = P1.instant(sep20),
                            recordedAt = P1.instant(sep20),
                        ),
                    ),
                )
            }
        }

        // 5. Tampered invalidSourceLotIds -> rejected.
        assertThrows(LedgerInvariantViolation.RecoveryInvalidSourceMismatch::class.java) {
            runBlocking {
                coordinator.prepare(
                    LedgerCommand.Recover(
                        RecoveryCommand(
                            id = "rec-tamper",
                            originalExpenseId = "e-gap",
                            targetPoolId = "pool-budget-a",
                            deficitId = option.deficitId,
                            invalidSourceLotIds = emptyList(),
                            selections = listOf(RecoverySelection(altUnallocated.poolId, altUnallocated.lotId, Money(4_000L), isAlternative = true)),
                            occurredAt = P1.instant(sep20),
                            recordedAt = P1.instant(sep20),
                        ),
                    ),
                )
            }
        }

        assertEquals(revBefore, coordinator.currentRevision())

        // 6. Valid explicit alternative repayment (40.00 from unallocated) commits cleanly.
        val validPlan = coordinator.prepare(
            LedgerCommand.Recover(
                RecoveryCommand(
                    id = "rec-ok",
                    originalExpenseId = "e-gap",
                    targetPoolId = "pool-budget-a",
                    deficitId = option.deficitId,
                    invalidSourceLotIds = option.invalidSourceLotIds,
                    selections = listOf(RecoverySelection(altUnallocated.poolId, altUnallocated.lotId, Money(4_000L), isAlternative = true)),
                    occurredAt = P1.instant(sep20),
                    recordedAt = P1.instant(sep20),
                ),
            ),
        )
        coordinator.commit(validPlan)
        val finalOverview = queries.savingsOverview()
        assertTrue(finalOverview.recoveryOptions.isEmpty())
        assertEquals(Money(4_000L), finalOverview.unallocated.balance)
        assertEquals(Money(5_000L), finalOverview.savings.balance)
        assertTrue(finalOverview.fundFlows.any { it.kind == LedgerCommandKind.RECOVER })
    }
}
