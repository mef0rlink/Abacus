package com.abacus.data

import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerErrorCode
import com.abacus.core.application.UserConfirmation
import com.abacus.core.domain.LedgerRevision
import com.abacus.core.domain.Money
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P2CoordinatorIntegrationTest {
    @Test
    fun sameKeySameFingerprintReplaysWithoutDuplicateWrites() {
        P2Harness.withHarness("coord-idempotent-same") { harness ->
            val prepared = harness.coordinator.prepare(
                P2.expense(id = "e1", cents = 3_800L, on = P2.date(2026, 9, 22), note = "午餐"),
            )

            val first = harness.coordinator.commit(prepared)
            assertFalse(first.idempotentReplay)
            assertEquals(LedgerRevision(1L), first.revision)
            assertEquals(listOf("e1"), first.createdTransactionIds)

            // Replaying the same PreparedChange succeeds even though revision advanced.
            val second = harness.coordinator.commit(prepared)
            assertTrue(second.idempotentReplay)
            assertEquals(first.operationId, second.operationId)
            assertEquals(first.revision, second.revision)
            assertEquals(first.createdTransactionIds, second.createdTransactionIds)

            // Re-preparing at revision 1 with the same command + key also replays.
            val reprepared = harness.coordinator.prepare(
                P2.expense(id = "e1", cents = 3_800L, on = P2.date(2026, 9, 22), note = "午餐"),
            )
            val third = harness.coordinator.commit(reprepared)
            assertTrue(third.idempotentReplay)
            assertEquals(first.operationId, third.operationId)

            val counts = harness.store.businessTableCounts()
            assertEquals(1, counts["transactions"])
            assertEquals(1, counts["operations"])
            assertEquals(LedgerRevision(1L), harness.coordinator.currentRevision())
        }
    }

    @Test
    fun sameKeyDifferentCommandConflictsWithZeroNewWrites() {
        P2Harness.withHarness("coord-idempotent-conflict") { harness ->
            val first = harness.coordinator.prepare(
                command = P2.expense(id = "e1", cents = 100L, on = P2.date(2026, 9, 1)),
                idempotencyKey = "shared-key",
            )
            harness.coordinator.commit(first)

            val second = harness.coordinator.prepare(
                command = P2.expense(id = "e2", cents = 200L, on = P2.date(2026, 9, 1)),
                idempotencyKey = "shared-key",
            )
            try {
                harness.coordinator.commit(second)
                fail("Expected IdempotencyConflict")
            } catch (expected: LedgerCoordinatorError.IdempotencyConflict) {
                assertEquals("shared-key", expected.idempotencyKey)
                assertEquals(LedgerErrorCode.IDEMPOTENCY_CONFLICT, expected.errorCode)
            }

            val counts = harness.store.businessTableCounts()
            assertEquals(1, counts["transactions"])
            assertEquals(1, counts["operations"])
            assertEquals(LedgerRevision(1L), harness.coordinator.currentRevision())
        }
    }

    @Test
    fun sequentialStalePlanFailsWithZeroWrites() {
        P2Harness.withHarness("coord-stale-sequential") { harness ->
            val planA = harness.coordinator.prepare(
                P2.expense(id = "e-a", cents = 100L, on = P2.date(2026, 9, 1)),
            )
            val planB = harness.coordinator.prepare(
                P2.expense(id = "e-b", cents = 200L, on = P2.date(2026, 9, 1)),
            )
            assertEquals(LedgerRevision.INITIAL, planA.plan.expectedRevision)
            assertEquals(LedgerRevision.INITIAL, planB.plan.expectedRevision)

            harness.coordinator.commit(planA)
            try {
                harness.coordinator.commit(planB)
                fail("Expected StalePlan")
            } catch (expected: LedgerCoordinatorError.StalePlan) {
                assertEquals(LedgerRevision.INITIAL, expected.expected)
                assertEquals(LedgerRevision(1L), expected.actual)
                assertEquals(LedgerErrorCode.STALE_PLAN, expected.errorCode)
            }

            val counts = harness.store.businessTableCounts()
            assertEquals(1, counts["transactions"])
            assertEquals(1, counts["operations"])
        }
    }

    @Test
    fun concurrentCommitsAllowExactlyOneAndRejectOtherWithStalePlan() {
        P2Harness.withHarness("coord-stale-concurrent") { harness ->
            val planA = harness.coordinator.prepare(
                P2.expense(id = "e-a", cents = 100L, on = P2.date(2026, 9, 1)),
            )
            val planB = harness.coordinator.prepare(
                P2.expense(id = "e-b", cents = 200L, on = P2.date(2026, 9, 1)),
            )

            val outcomes = coroutineScope {
                listOf(
                    async(Dispatchers.Default) { runCatching { harness.coordinator.commit(planA) } },
                    async(Dispatchers.Default) { runCatching { harness.coordinator.commit(planB) } },
                ).awaitAll()
            }

            val successes = outcomes.filter { it.isSuccess }
            val failures = outcomes.mapNotNull { it.exceptionOrNull() }
            assertEquals(1, successes.size)
            assertEquals(1, failures.size)
            val stale = failures.single() as LedgerCoordinatorError.StalePlan
            assertEquals(LedgerRevision.INITIAL, stale.expected)
            assertEquals(LedgerRevision(1L), stale.actual)
            assertEquals(LedgerErrorCode.STALE_PLAN, stale.errorCode)

            val counts = harness.store.businessTableCounts()
            assertEquals(1, counts["transactions"])
            assertEquals(1, counts["operations"])
            assertEquals(LedgerRevision(1L), harness.coordinator.currentRevision())
        }
    }

    @Test
    fun lockedWriteBarrierAndSessionExpiryLeaveZeroWrites() {
        P2Harness.withHarness("coord-locked", locked = true) { harness ->
            val cmd = P2.expense(id = "e1", cents = 100L, on = P2.date(2026, 9, 1))

            val lockedPrepare = runCatching { harness.coordinator.prepare(cmd) }.exceptionOrNull()
            assertEquals(LedgerCoordinatorError.DatabaseLocked, lockedPrepare)
            assertEquals(LedgerErrorCode.DATABASE_LOCKED, (lockedPrepare as LedgerCoordinatorError).errorCode)

            harness.access.unlock()
            val prepared = harness.coordinator.prepare(cmd)

            harness.access.engageWriteBarrier()
            val prepareBarrier = runCatching { harness.coordinator.prepare(cmd) }.exceptionOrNull()
            assertEquals(LedgerCoordinatorError.WriteBarrierActive, prepareBarrier)
            val commitBarrier = runCatching { harness.coordinator.commit(prepared) }.exceptionOrNull()
            assertEquals(LedgerCoordinatorError.WriteBarrierActive, commitBarrier)
            assertEquals(LedgerErrorCode.WRITE_BARRIER_ACTIVE, (commitBarrier as LedgerCoordinatorError).errorCode)
            harness.access.disengageWriteBarrier()

            harness.access.lock()
            val lockedCommit = runCatching { harness.coordinator.commit(prepared) }.exceptionOrNull()
            assertEquals(LedgerCoordinatorError.DatabaseLocked, lockedCommit)

            val newSession = harness.access.unlock()
            val expiredCommit = runCatching { harness.coordinator.commit(prepared) }.exceptionOrNull()
            assertEquals(
                LedgerCoordinatorError.SessionExpired(expected = prepared.session, actual = newSession),
                expiredCommit,
            )
            assertEquals(LedgerErrorCode.SESSION_EXPIRED, (expiredCommit as LedgerCoordinatorError).errorCode)

            val counts = harness.store.businessTableCounts()
            assertEquals(0, counts["transactions"])
            assertEquals(0, counts["operations"])
            assertEquals(0, counts["postings"])
            assertEquals(LedgerRevision.INITIAL, harness.coordinator.currentRevision())
        }
    }

    @Test
    fun overdraftRequiresConfirmationThenPersistsNegativeBalance() {
        P2Harness.withHarness("coord-overdraft") { harness ->
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.createBudget(
                        id = "b-small",
                        name = "小额预算",
                        cents = 2_000L,
                        start = P2.date(2026, 9, 1),
                        end = P2.date(2026, 9, 30),
                        on = P2.date(2026, 9, 15),
                    ),
                ),
            )

            val plan = harness.coordinator.prepare(
                P2.expense(id = "e-over", cents = 5_000L, on = P2.date(2026, 9, 20), budgetIds = listOf("b-small")),
            )
            assertTrue(plan.plan.requiresUserConfirmation)
            assertEquals(Money(3_000L), plan.plan.overdraftWarnings.single().overdraft)

            val before = harness.store.businessTableCounts()
            val rejected = runCatching {
                harness.coordinator.commit(plan, confirmation = UserConfirmation.NOT_CONFIRMED)
            }.exceptionOrNull()
            assertEquals(LedgerCoordinatorError.ConfirmationRequired(Money(3_000L)), rejected)
            assertEquals(LedgerErrorCode.OVERDRAFT_NOT_CONFIRMED, (rejected as LedgerCoordinatorError).errorCode)
            assertEquals(before, harness.store.businessTableCounts())

            val result = harness.coordinator.commit(plan, confirmation = UserConfirmation.CONFIRMED)
            assertEquals(LedgerRevision(2L), result.revision)
            val small = harness.coordinator.budgetBalances().first { it.budgetId == "b-small" }
            assertEquals(Money(-3_000L), small.remaining)
        }
    }

    @Test
    fun midTransactionFailureRollsBackZeroBusinessWritesAndPreservesChecksum() {
        P2Harness.withHarness("coord-zero-write") { harness ->
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.expense(id = "dup", cents = 100L, on = P2.date(2026, 9, 1)),
                ),
            )

            // Different idempotency key + different fingerprint collides on transaction PK "dup"
            // AFTER insertOperation has run inside the transaction.
            val clashing = harness.coordinator.prepare(
                command = P2.expense(id = "dup", cents = 200L, on = P2.date(2026, 9, 1), note = "clash"),
                idempotencyKey = "dup-second",
            )
            val beforeCounts = harness.store.businessTableCounts()
            val checksumBefore = harness.store.postingDeltaSum()
            val revisionBefore = harness.coordinator.currentRevision()

            val failure = runCatching { harness.coordinator.commit(clashing) }.exceptionOrNull()
            assertTrue("Expected transaction PK collision failure", failure != null)

            assertEquals(beforeCounts, harness.store.businessTableCounts())
            assertEquals(checksumBefore, harness.store.postingDeltaSum())
            assertEquals(revisionBefore, harness.coordinator.currentRevision())
            val txs = harness.coordinator.transactions()
            assertEquals(1, txs.size)
            assertEquals("dup", txs.single().id)
        }
    }

    @Test
    fun revisionIncrementsMonotonicallyAndTransferIsWritableInP4() {
        P2Harness.withHarness("coord-revision-transfer") { harness ->
            assertEquals(LedgerRevision.INITIAL, harness.coordinator.currentRevision())
            for (index in 1..5) {
                harness.coordinator.commit(
                    harness.coordinator.prepare(
                        P2.expense(id = "e$index", cents = index * 100L, on = P2.date(2026, 9, 1)),
                    ),
                )
                assertEquals(LedgerRevision(index.toLong()), harness.coordinator.currentRevision())
            }
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.income(
                        id = "i-seed",
                        cents = 100_000L,
                        on = P2.date(2026, 9, 1),
                        allocations = listOf("pool-savings" to 100_000L),
                    ),
                ),
            )
            val statsBefore = harness.coordinator.statistics(
                P2.range(P2.date(2026, 9, 1), P2.date(2026, 9, 30)),
            )

            val transferPrepared = harness.coordinator.prepare(
                P2.transfer(
                    id = "t1",
                    cents = 40_000L,
                    on = P2.date(2026, 9, 2),
                    from = "pool-savings",
                    to = "pool-unallocated",
                ),
            )
            assertEquals(listOf(Money(-40_000L), Money(40_000L)), transferPrepared.plan.postings.map { it.delta })
            assertTrue(transferPrepared.plan.transactions.isEmpty())
            assertEquals(null, transferPrepared.plan.affectedStatisticsRange)
            harness.coordinator.commit(transferPrepared)

            val balances = harness.coordinator.poolBalances()
            assertEquals(Money(60_000L), balances.first { it.poolId == "pool-savings" }.balance)
            assertEquals(Money(40_000L), balances.first { it.poolId == "pool-unallocated" }.balance)
            val statsAfter = harness.coordinator.statistics(
                P2.range(P2.date(2026, 9, 1), P2.date(2026, 9, 30)),
            )
            assertEquals(statsBefore, statsAfter)

            val counts = harness.store.businessTableCounts()
            assertEquals(6, counts["transactions"])
            assertTrue((counts["fund_lots"] ?: 0) > 0)
            assertTrue((counts["lot_movements"] ?: 0) > 0)
            assertEquals(0, counts["budget_settlements"])
            assertEquals(LedgerRevision(7L), harness.coordinator.currentRevision())
        }
    }
}
