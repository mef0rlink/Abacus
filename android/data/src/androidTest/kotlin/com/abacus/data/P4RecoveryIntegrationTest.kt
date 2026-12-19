package com.abacus.data

import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerErrorCode
import com.abacus.core.application.LedgerPoolIds
import com.abacus.core.application.LedgerQueryService
import com.abacus.core.application.UserConfirmation
import com.abacus.core.application.errorCode
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerInvariantViolation
import com.abacus.core.domain.Money
import com.abacus.core.domain.RecoveryCommand
import com.abacus.core.domain.RecoverySelection
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P4RecoveryIntegrationTest {
    private val sep1 = P2.date(2026, 9, 1)
    private val sep5 = P2.date(2026, 9, 5)
    private val sep10 = P2.date(2026, 9, 10)
    private val sep12 = P2.date(2026, 9, 12)
    private val sep15 = P2.date(2026, 9, 15)
    private val sep20 = P2.date(2026, 9, 20)

    @Test
    fun multiHopRecoveryPersistsAuditSummaryAndKeepsIntermediatePoolsNetZero() {
        P2Harness.withHarness("p4-multihop-recovery") { harness ->
            val queries = LedgerQueryService(harness.coordinator)

            harness.coordinator.commit(
                harness.coordinator.prepare(P2.createBudget("a", "预算A", 10_000L, sep1, P2.date(2026, 9, 30), sep1)),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.createBudget("b", "预算B", 5_000L, sep1, P2.date(2026, 9, 30), sep1)),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.expense("e-b", 5_000L, sep1, listOf("b"))),
            )

            // Multi-hop: A -> savings -> B -> savings (100.00)
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.transfer("t1", 10_000L, sep5, "pool-budget-a", LedgerPoolIds.SAVINGS)),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.transfer("t2", 10_000L, sep10, LedgerPoolIds.SAVINGS, "pool-budget-b")),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.transfer("t3", 10_000L, sep12, "pool-budget-b", LedgerPoolIds.SAVINGS)),
            )

            val expPlan = harness.coordinator.prepare(P2.expense("e-gap", 6_000L, sep15, listOf("a")))
            harness.coordinator.commit(expPlan, UserConfirmation.CONFIRMED)

            val option = queries.savingsOverview().recoveryOptions.single()
            assertEquals(Money(6_000L), option.unresolvedGap)
            val candidate = option.candidates.single()
            assertEquals(LedgerPoolIds.SAVINGS, candidate.poolId)

            val recoverCmd = LedgerCommand.Recover(
                RecoveryCommand(
                    id = "rec-1",
                    originalExpenseId = "e-gap",
                    targetPoolId = "pool-budget-a",
                    deficitId = option.deficitId,
                    invalidSourceLotIds = option.invalidSourceLotIds,
                    selections = listOf(RecoverySelection(candidate.poolId, candidate.lotId, Money(6_000L), isAlternative = false)),
                    occurredAt = P2.instant(sep20),
                    recordedAt = P2.instant(sep20),
                ),
            )
            val prepared = harness.coordinator.prepare(recoverCmd)
            val commitResult = harness.coordinator.commit(prepared)

            val audit = harness.store.fetchOperationAuditSummary(commitResult.operationId)
            assertNotNull(audit)
            assertTrue(audit!!.contains("recoveryAllocations"))
            assertTrue(audit.contains("e-gap"))

            val after = queries.savingsOverview()
            assertTrue(after.recoveryOptions.isEmpty())
            assertEquals(Money(4_000L), after.savings.balance)
            assertEquals(Money.ZERO, harness.coordinator.budgetBalances().first { it.budgetId == "a" }.remaining)
            assertEquals(Money.ZERO, harness.coordinator.budgetBalances().first { it.budgetId == "b" }.remaining)
            assertEquals(0, harness.store.businessTableCounts()["budget_settlements"])
        }
    }

    @Test
    fun mixedSameSourceAndAlternativeRecoveryAndAtomicFailureRollback() {
        P2Harness.withHarness("p4-mixed-recovery") { harness ->
            val queries = LedgerQueryService(harness.coordinator)

            harness.coordinator.commit(
                harness.coordinator.prepare(P2.createBudget("a", "预算A", 5_000L, sep1, P2.date(2026, 9, 30), sep1)),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.transfer("t1", 3_000L, sep5, "pool-budget-a", LedgerPoolIds.SAVINGS)),
            )
            // Spend 20.00 from savings -> 10.00 same-source fragment left in savings.
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.transfer("t2", 2_000L, sep10, LedgerPoolIds.SAVINGS, LedgerPoolIds.UNALLOCATED),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.createBudget("b-sink", "消费预算", 0L.let { 2_000L }, sep1, P2.date(2026, 9, 30), sep1),
                ),
            )
            // Seed 50.00 directly into unallocated as an explicit alternative source (plus existing 20.00).
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.income("i-alt", 5_000L, sep10, listOf(LedgerPoolIds.UNALLOCATED to 5_000L)),
                ),
            )

            // Budget A has 20.00 left; expense of 60.00 leaves 40.00 unresolved gap.
            val expPlan = harness.coordinator.prepare(P2.expense("e-gap", 6_000L, sep15, listOf("a")))
            harness.coordinator.commit(expPlan, UserConfirmation.CONFIRMED)

            val option = queries.savingsOverview().recoveryOptions.single()
            assertEquals(Money(4_000L), option.unresolvedGap)
            val sameSource = option.candidates.first { it.poolId == LedgerPoolIds.SAVINGS }
            val altLot = option.alternativeSources.first { it.poolId == LedgerPoolIds.UNALLOCATED && it.available >= Money(3_000L) }

            val countsBefore = harness.store.businessTableCounts()
            val revBefore = harness.coordinator.currentRevision()

            // 1. Insufficient recovery (10.00 < 40.00) -> rejected read-only with zero writes.
            val shortErr = runCatching {
                harness.coordinator.prepare(
                    LedgerCommand.Recover(
                        RecoveryCommand(
                            id = "rec-short",
                            originalExpenseId = "e-gap",
                            targetPoolId = "pool-budget-a",
                            deficitId = option.deficitId,
                            invalidSourceLotIds = option.invalidSourceLotIds,
                            selections = listOf(RecoverySelection(sameSource.poolId, sameSource.lotId, Money(1_000L), isAlternative = false)),
                            occurredAt = P2.instant(sep20),
                            recordedAt = P2.instant(sep20),
                        ),
                    ),
                )
            }.exceptionOrNull()
            assertTrue(shortErr is LedgerInvariantViolation.RecoveryGapMismatch)
            assertEquals(LedgerErrorCode.INSUFFICIENT_RECOVERABLE_FUNDS, (shortErr as LedgerInvariantViolation).errorCode)
            assertEquals(countsBefore, harness.store.businessTableCounts())
            assertEquals(revBefore, harness.coordinator.currentRevision())

            // 2. Prepare valid mixed recovery (10.00 same-source + 30.00 alternative), advance revision, verify STALE_PLAN zero writes.
            val stalePrepared = harness.coordinator.prepare(
                LedgerCommand.Recover(
                    RecoveryCommand(
                        id = "rec-mixed",
                        originalExpenseId = "e-gap",
                        targetPoolId = "pool-budget-a",
                        deficitId = option.deficitId,
                        invalidSourceLotIds = option.invalidSourceLotIds,
                        selections = listOf(
                            RecoverySelection(sameSource.poolId, sameSource.lotId, Money(1_000L), isAlternative = false),
                            RecoverySelection(altLot.poolId, altLot.lotId, Money(3_000L), isAlternative = true),
                        ),
                        occurredAt = P2.instant(sep20),
                        recordedAt = P2.instant(sep20),
                    ),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.createCategory("cat-extra", "补充", on = sep20)),
            )
            val countsBeforeStaleCommit = harness.store.businessTableCounts()
            val staleErr = runCatching { harness.coordinator.commit(stalePrepared) }.exceptionOrNull()
            assertTrue(staleErr is LedgerCoordinatorError.StalePlan)
            assertEquals(countsBeforeStaleCommit, harness.store.businessTableCounts())

            // 3. Re-prepare at current revision and commit mixed recovery cleanly.
            val freshPrepared = harness.coordinator.prepare(stalePrepared.plan.command)
            val result = harness.coordinator.commit(freshPrepared)
            val audit = harness.store.fetchOperationAuditSummary(result.operationId)!!
            assertTrue(audit.contains("\"isAlternative\":false"))
            assertTrue(audit.contains("\"isAlternative\":true"))

            val finalOverview = queries.savingsOverview()
            assertTrue(finalOverview.recoveryOptions.isEmpty())
            assertEquals(Money.ZERO, finalOverview.savings.balance)
            assertEquals(Money(4_000L), finalOverview.unallocated.balance)
            assertEquals(Money.ZERO, harness.coordinator.budgetBalances().first { it.budgetId == "a" }.remaining)
            assertEquals(0, harness.store.businessTableCounts()["budget_settlements"])
        }
    }
}
