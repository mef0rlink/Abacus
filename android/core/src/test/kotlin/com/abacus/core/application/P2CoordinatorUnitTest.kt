package com.abacus.core.application

import com.abacus.core.domain.Budget
import com.abacus.core.domain.BudgetStatus
import com.abacus.core.domain.CategoryDefinition
import com.abacus.core.domain.ExpenseBudgetLink
import com.abacus.core.domain.ExpenseCommand
import com.abacus.core.domain.FundLot
import com.abacus.core.domain.IncomeAllocation
import com.abacus.core.domain.IncomeAllocationTarget
import com.abacus.core.domain.IncomeCommand
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerCommandKind
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerDateRange
import com.abacus.core.domain.LedgerRevision
import com.abacus.core.domain.LedgerSnapshot
import com.abacus.core.domain.LedgerTimeZone
import com.abacus.core.domain.LotMovement
import com.abacus.core.domain.LotMovementKind
import com.abacus.core.domain.LotRef
import com.abacus.core.domain.Money
import com.abacus.core.domain.MovementRef
import com.abacus.core.domain.PlannedBudgetAdjustment
import com.abacus.core.domain.PlannedBudgetCreation
import com.abacus.core.domain.PlannedBudgetLifecycle
import com.abacus.core.domain.PlannedExpenseLinksReplacement
import com.abacus.core.domain.PlannedIncomeAllocationsReplacement
import com.abacus.core.domain.PlannedLot
import com.abacus.core.domain.PlannedMovement
import com.abacus.core.domain.PlannedPosting
import com.abacus.core.domain.PlannedSettlementCreation
import com.abacus.core.domain.PlannedSettlementUpdate
import com.abacus.core.domain.PlannedTransactionState
import com.abacus.core.domain.Pool
import com.abacus.core.domain.PoolKind
import com.abacus.core.domain.Posting
import com.abacus.core.domain.Transaction
import com.abacus.core.domain.TransferCommand
import com.abacus.core.domain.TrashGroup
import com.abacus.core.domain.TrashMember
import java.time.Instant
import java.time.ZonedDateTime
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P2CoordinatorUnitTest {
    private val day = LedgerDate(2026, 9, 15)
    private val instant = ZonedDateTime.of(2026, 9, 15, 12, 0, 0, 0, LedgerTimeZone.ID).toInstant()

    @Test
    fun presetCategoriesContainFrozenTenInOrder() {
        assertEquals(10, LedgerPresetCategories.all.size)
        assertEquals(
            listOf("餐饮", "交通", "购物", "住房", "娱乐", "医疗", "教育", "旅行", "订阅", "其他"),
            LedgerPresetCategories.all.map { it.name },
        )
        assertEquals((0..9).toList(), LedgerPresetCategories.all.map { it.order })
        assertEquals(0, LedgerPresetCategories.rank("cat-preset-food"))
        assertEquals(Int.MAX_VALUE, LedgerPresetCategories.rank("custom"))
    }

    @Test
    fun accessGateLockAndBarrierWaitForInFlightWriter() = runBlocking {
        val gate = LedgerAccessGate(locked = false)
        val permit = gate.beginExclusiveWrite()

        val lockEntered = CountDownLatch(1)
        val lockDone = CountDownLatch(1)
        val lockThread = Thread {
            lockEntered.countDown()
            gate.lock()
            lockDone.countDown()
        }
        lockThread.start()
        assertTrue(lockEntered.await(2, TimeUnit.SECONDS))
        Thread.sleep(50)
        // Lock must not finish while write permit is held.
        assertFalse(lockDone.await(50, TimeUnit.MILLISECONDS))

        // Double release must remain balanced and release the waiting lock().
        permit.release()
        permit.release()
        assertTrue(lockDone.await(2, TimeUnit.SECONDS))
        assertFalse(gate.isUnlocked)
        assertNull(gate.currentSession)
    }

    @Test
    fun accessGatePendingBarrierBlocksNewWritersAheadOfLock() = runBlocking {
        val gate = LedgerAccessGate(locked = false)
        val firstPermit = gate.beginExclusiveWrite()

        val lockThread = Thread { gate.lock() }
        lockThread.start()
        Thread.sleep(40)

        val secondAttempt = async {
            runCatching { gate.beginExclusiveWrite() }
        }
        Thread.sleep(40)
        assertFalse(secondAttempt.isCompleted)

        firstPermit.release()
        val outcome = secondAttempt.await()
        assertTrue(outcome.isFailure)
        assertEquals(LedgerCoordinatorError.DatabaseLocked, outcome.exceptionOrNull())
        lockThread.join(2_000)
    }

    @Test
    fun coordinatorEnforcesIdempotencyStalePlanBarrierAndImpactDrift() = runBlocking {
        val store = InMemoryFakeStore()
        val gate = LedgerAccessGate(locked = true)
        val counter = AtomicInteger(0)
        val coordinator = LedgerCoordinator(
            store = store,
            access = gate,
            clock = FixedLedgerClock(instant),
            idGenerator = { counter.incrementAndGet().toString() },
        )

        val expense = LedgerCommand.RecordExpense(
            ExpenseCommand(
                id = "e1",
                amount = Money(3_800L),
                occurredAt = instant,
                recordedAt = instant,
            ),
        )

        // Locked refuses prepare and reads.
        assertThrows(LedgerCoordinatorError.DatabaseLocked::class.java) {
            runBlocking { coordinator.prepare(expense) }
        }
        assertThrows(LedgerCoordinatorError.DatabaseLocked::class.java) {
            runBlocking { coordinator.currentRevision() }
        }

        gate.unlock()

        // Transfer is open in P4: prepare/commit succeeds with equal-and-opposite postings.
        val seedIncome = coordinator.prepare(
            LedgerCommand.RecordIncome(
                IncomeCommand(
                    id = "i-seed",
                    amount = Money(500L),
                    occurredAt = instant,
                    recordedAt = instant,
                    allocations = listOf(IncomeAllocationTarget(LedgerPoolIds.SAVINGS, Money(500L))),
                ),
            ),
        )
        coordinator.commit(seedIncome)
        val transfer = LedgerCommand.Transfer(
            TransferCommand("t1", Money(100L), instant, instant, LedgerPoolIds.SAVINGS, LedgerPoolIds.UNALLOCATED),
        )
        val transferPlan = coordinator.prepare(transfer)
        val transferCommit = coordinator.commit(transferPlan)
        assertTrue(transferCommit.createdTransactionIds.isEmpty())
        assertEquals(Money(400L), coordinator.poolBalances().first { it.poolId == LedgerPoolIds.SAVINGS }.balance)
        assertEquals(Money(100L), coordinator.poolBalances().first { it.poolId == LedgerPoolIds.UNALLOCATED }.balance)

        val p1 = coordinator.prepare(expense)
        val p2 = coordinator.prepare(
            LedgerCommand.RecordExpense(
                ExpenseCommand("e2", Money(1_000L), instant, instant),
            ),
        )

        val firstCommit = coordinator.commit(p1)
        assertFalse(firstCommit.idempotentReplay)
        assertEquals(LedgerRevision(3L), firstCommit.revision)
        assertEquals(listOf("e1"), firstCommit.createdTransactionIds)

        // Replay of p1 succeeds even though revision moved to 3.
        val replay = coordinator.commit(p1)
        assertTrue(replay.idempotentReplay)
        assertEquals(firstCommit.operationId, replay.operationId)
        assertEquals(firstCommit.revision, replay.revision)

        // Same key with different command fails with IDEMPOTENCY_CONFLICT.
        val conflictCommand = LedgerCommand.RecordExpense(
            ExpenseCommand("e-diff", Money(5_000L), instant, instant),
        )
        val conflictPlan = coordinator.prepare(conflictCommand, idempotencyKey = p1.idempotencyKey)
        val conflictErr = runCatching { coordinator.commit(conflictPlan) }.exceptionOrNull()
        assertEquals(LedgerCoordinatorError.IdempotencyConflict(p1.idempotencyKey), conflictErr)

        // Stale plan fails with STALE_PLAN.
        val staleErr = runCatching { coordinator.commit(p2) }.exceptionOrNull()
        assertEquals(
            LedgerCoordinatorError.StalePlan(LedgerRevision(2L), LedgerRevision(3L)),
            staleErr,
        )

        // Write barrier blocks prepare and commit while allowing reads.
        val p3 = coordinator.prepare(
            LedgerCommand.RecordExpense(ExpenseCommand("e3", Money(2_000L), instant, instant)),
        )
        gate.engageWriteBarrier()
        assertEquals(LedgerRevision(3L), coordinator.currentRevision())
        assertEquals(
            LedgerCoordinatorError.WriteBarrierActive,
            runCatching { coordinator.prepare(expense) }.exceptionOrNull(),
        )
        assertEquals(
            LedgerCoordinatorError.WriteBarrierActive,
            runCatching { coordinator.commit(p3) }.exceptionOrNull(),
        )
        gate.disengageWriteBarrier()

        // Lock -> unlock rotates session and invalidates p3.
        gate.lock()
        val s2 = gate.unlock()
        val expiredErr = runCatching { coordinator.commit(p3) }.exceptionOrNull()
        assertEquals(LedgerCoordinatorError.SessionExpired(p3.session, s2), expiredErr)

        // Re-derivation mismatch inside transaction triggers PLAN_IMPACT_CHANGED.
        val bPlan = coordinator.prepare(
            LedgerCommand.CreateBudget(
                com.abacus.core.domain.CreateBudgetCommand(
                    "b1", "预算", Money(5_000L), day, day, instant, instant,
                ),
            ),
        )
        coordinator.commit(bPlan)
        val eWithBudget = coordinator.prepare(
            LedgerCommand.RecordExpense(
                ExpenseCommand("e4", Money(3_000L), instant, instant, budgetIds = listOf("b1")),
            ),
        )
        // Simulate external balance change at the same revision in fake store to verify step 5 guard.
        store.injectPostingWithoutRevisionBump(
            Posting("p-tamper", "op-tamper", "pool-budget-b1", Money(-4_000L), day),
            consumeFromLotId = store.firstLotIdForPool("pool-budget-b1"),
        )
        val impactErr = runCatching { coordinator.commit(eWithBudget) }.exceptionOrNull()
        assertEquals(LedgerCoordinatorError.PlanImpactChanged, impactErr)

        // Session rotation mid-read rejects with SESSION_EXPIRED instead of leaking stale-session facts.
        store.onNextRead = { gate.lock(); gate.unlock() }
        val midReadErr = runCatching { coordinator.ledgerSnapshot() }.exceptionOrNull()
        assertTrue(midReadErr is LedgerCoordinatorError.SessionExpired)
    }

    private class InMemoryFakeStore : LedgerStorePort {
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
        var onNextRead: (() -> Unit)? = null

        fun firstLotIdForPool(poolId: String): String = lots.first { it.poolId == poolId }.id

        fun injectPostingWithoutRevisionBump(posting: Posting, consumeFromLotId: String) {
            postings.add(posting)
            movements.add(
                LotMovement(
                    id = "mv-tamper",
                    lotId = consumeFromLotId,
                    poolId = posting.poolId,
                    operationId = posting.operationId,
                    kind = LotMovementKind.CONSUME,
                    amount = posting.delta,
                    effectiveDate = posting.effectiveDate,
                ),
            )
        }

        override suspend fun currentRevision(): LedgerRevision = revision

        override suspend fun readSnapshot(): LedgerSnapshot {
            onNextRead?.let { hook ->
                onNextRead = null
                hook()
            }
            return snapshotSync()
        }

        override suspend fun readCategories(includeDeleted: Boolean): List<CategoryDefinition> =
            categories.filter { includeDeleted || !it.isDeleted }

        override suspend fun readBudgets(includeDeleted: Boolean): List<Budget> =
            budgets.filter { includeDeleted || it.status != BudgetStatus.DELETED }

        override suspend fun readTransactions(): List<Transaction> = transactions.toList()

        override suspend fun poolBalances(): List<PoolBalance> =
            pools.map { pool ->
                PoolBalance(
                    poolId = pool.id,
                    kind = pool.kind,
                    balance = Money.sum(postings.filter { it.poolId == pool.id }.map { it.delta }),
                )
            }

        override suspend fun <T> performWrite(
            authorizedBy: LedgerWriteAuthorization,
            body: (LedgerWriteTransaction) -> T,
        ): T {
            val revBackup = revision
            val poolsBackup = pools.toList()
            val budgetsBackup = budgets.toList()
            val catsBackup = categories.toList()
            val txBackup = transactions.toList()
            val linksBackup = links.toList()
            val postingsBackup = postings.toList()
            val lotsBackup = lots.toList()
            val movementsBackup = movements.toList()
            val opsBackup = operations.toMap()

            return try {
                body(Tx())
            } catch (t: Throwable) {
                revision = revBackup
                pools.clear(); pools.addAll(poolsBackup)
                budgets.clear(); budgets.addAll(budgetsBackup)
                categories.clear(); categories.addAll(catsBackup)
                transactions.clear(); transactions.addAll(txBackup)
                links.clear(); links.addAll(linksBackup)
                postings.clear(); postings.addAll(postingsBackup)
                lots.clear(); lots.addAll(lotsBackup)
                movements.clear(); movements.addAll(movementsBackup)
                operations.clear(); operations.putAll(opsBackup)
                throw t
            }
        }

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
                val entry = operations.entries.first { it.value.id == operationId }
                operations[entry.key] = entry.value.copy(resultRevision = revision, resultSummary = summary)
            }

            override fun setRevision(revision: LedgerRevision) {
                this@InMemoryFakeStore.revision = revision
            }

            override fun insertTransaction(transaction: Transaction) {
                transactions.add(transaction)
            }

            override fun updateTransactionStates(states: List<PlannedTransactionState>) = Unit
            override fun updateTransactions(transactions: List<Transaction>) = Unit
            override fun replaceExpenseBudgetLinks(replacements: List<PlannedExpenseLinksReplacement>, operationId: String) = Unit

            override fun insertExpenseBudgetLinks(links: List<ExpenseBudgetLink>, operationId: String) {
                this@InMemoryFakeStore.links.addAll(links)
            }

            override fun replaceIncomeAllocations(replacements: List<PlannedIncomeAllocationsReplacement>) = Unit
            override fun insertIncomeAllocations(allocations: List<IncomeAllocation>) = Unit

            override fun insertPostings(postings: List<PlannedPosting>, operationId: String, recordedAt: Instant) {
                postings.forEachIndexed { idx, p ->
                    this@InMemoryFakeStore.postings.add(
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
                movements.filter { it.kind == LotMovementKind.DEFICIT && it.amount.isPositive }.forEach { m ->
                    val key = m.deficitId!!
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
                    this@InMemoryFakeStore.lots.add(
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
                    this@InMemoryFakeStore.movements.add(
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

            override fun adjustBudget(adjustment: PlannedBudgetAdjustment, operationId: String, recordedAt: Instant) {
                val idx = budgets.indexOfFirst { it.id == adjustment.budgetId }
                val old = budgets[idx]
                budgets[idx] = old.copy(name = adjustment.newName, endDate = adjustment.newEndDate)
            }

            override fun updateBudgetLifecycle(lifecycle: PlannedBudgetLifecycle, operationId: String, recordedAt: Instant) = Unit
            override fun insertSettlements(creations: List<PlannedSettlementCreation>, operationId: String, recordedAt: Instant) = Unit
            override fun updateSettlements(updates: List<PlannedSettlementUpdate>) = Unit

            override fun insertCategory(category: CategoryDefinition, recordedAt: Instant) {
                categories.add(category)
            }

            override fun updateCategory(category: CategoryDefinition, recordedAt: Instant) {
                val idx = categories.indexOfFirst { it.id == category.id }
                categories[idx] = category
            }

            override fun insertTrashGroups(groups: List<TrashGroup>) = Unit
            override fun purgeMembers(members: List<TrashMember>) = Unit
            override fun deleteTrashGroups(groupIds: List<String>) = Unit
        }
    }
}
