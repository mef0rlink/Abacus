package com.abacus.data

import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.core.application.LedgerPoolIds
import com.abacus.core.application.LedgerQueryService
import com.abacus.core.application.UserConfirmation
import com.abacus.core.domain.ArchiveBudgetCommand
import com.abacus.core.domain.ExtendBudgetCommand
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerInvariantViolation
import com.abacus.core.domain.LinkExpenseBudgetCommand
import com.abacus.core.domain.Money
import com.abacus.core.domain.SettlementRecoverySelection
import com.abacus.core.domain.SettlementResolver
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P5SettlementIntegrationTest {
    private val sep1 = P2.date(2026, 9, 1)
    private val sep10 = P2.date(2026, 9, 10)
    private val sep20 = P2.date(2026, 9, 20)
    private val sep25 = P2.date(2026, 9, 25)
    private val oct1 = P2.date(2026, 10, 1)
    private val oct5 = P2.date(2026, 10, 5)
    private val oct8 = P2.date(2026, 10, 8)
    private val nov1 = P2.date(2026, 11, 1)

    @Test
    fun scenarioDArchiveCarryoverBackdatedRecoveryAndStaleCacheIgnored() {
        P2Harness.withHarness("p5-scenario-d") { harness ->
            val queries = LedgerQueryService(harness.coordinator)

            harness.coordinator.commit(
                harness.coordinator.prepare(P2.createBudget("b1", "餐饮", 20_000L, sep1, P2.date(2026, 9, 30), sep1)),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.expense("e1", 10_000L, sep10, listOf("b1"))),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.ArchiveBudget(ArchiveBudgetCommand("arch-1", "b1", P2.instant(oct1), P2.instant(oct1))),
                ),
            )
            // Idempotent repeat archive with distinct operation id produces zero extra carried postings
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.ArchiveBudget(ArchiveBudgetCommand("arch-1-dup", "b1", P2.instant(oct1), P2.instant(oct1))),
                ),
            )

            assertEquals(Money(10_000L), queries.savingsOverview().savings.balance)
            assertEquals(Money.ZERO, queries.budgetSummaries().single { it.budgetId == "b1" }.remaining)

            // Backdated expense 1 auto-unwinds 40.00 from carried savings
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.expense("e2-back", 4_000L, sep20, listOf("b1"))),
            )
            assertEquals(Money(6_000L), queries.savingsOverview().savings.balance)

            // Move remaining 60.00 across 2 hops: savings -> unallocated -> budget b2
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.createBudget("b2", "出行", 1_000L, oct1, P2.date(2026, 10, 31), oct1)),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.transfer("tr-1", 6_000L, oct5, LedgerPoolIds.SAVINGS, LedgerPoolIds.UNALLOCATED)),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.transfer("tr-2", 6_000L, oct5, LedgerPoolIds.UNALLOCATED, "pool-budget-b2")),
            )

            // Inject stale carried_amount_cents directly into SQLite cache; must be completely ignored!
            val settlementId = "settlement-b1-g1"
            harness.database.executeUpdate(
                "UPDATE budget_settlements SET carried_amount_cents = 500 WHERE id = ?",
                arrayOf(settlementId),
            )
            val preview = queries.settlementRecoveryPreview("b1")
            assertEquals(Money(6_000L), preview.carriedAmount)
            val sameSource = preview.sameSourceCandidates.single()
            assertEquals("pool-budget-b2", sameSource.poolId)

            // Backdating 50.00 without explicit source selection rejects explicitly
            var failedAsExpected = false
            try {
                harness.coordinator.prepare(P2.expense("e3-fail", 5_000L, sep25, listOf("b1")))
            } catch (e: LedgerInvariantViolation) {
                failedAsExpected = e is LedgerInvariantViolation.SettlementRecoveryInsufficient
            } catch (e: Throwable) {
                failedAsExpected = e.cause is LedgerInvariantViolation.SettlementRecoveryInsufficient
            }
            assertTrue("Expected SettlementRecoveryInsufficient", failedAsExpected)

            // With explicit same-source fragment now in b2, unwind succeeds across both hops cleanly
            val recoverCmd = LedgerCommand.RecordExpense(
                com.abacus.core.domain.ExpenseCommand(
                    id = "e3-ok",
                    amount = Money(5_000L),
                    occurredAt = P2.instant(sep25),
                    recordedAt = P2.instant(oct8),
                    budgetIds = listOf("b1"),
                    settlementRecoverySelections = listOf(
                        SettlementRecoverySelection(
                            settlementId = sameSource.settlementId,
                            rootLotId = sameSource.rootLotId,
                            poolId = sameSource.poolId,
                            lotId = sameSource.lotId,
                            amount = Money(5_000L),
                            isAlternative = false,
                        ),
                    ),
                ),
            )
            val commitRes = harness.coordinator.commit(harness.coordinator.prepare(recoverCmd), UserConfirmation.NOT_CONFIRMED)
            val audit = harness.store.fetchOperationAuditSummary(commitRes.operationId)
            assertNotNull(audit)
            assertTrue(audit!!.contains("settlementRecoveries"))

            val finalSnapshot = harness.store.readSnapshot()
            val settlement = SettlementResolver.settlement(finalSnapshot, "b1", 1)!!
            assertEquals(Money(1_000L), SettlementResolver.netCarriedAmount(finalSnapshot, settlement))
            assertEquals(Money(2_000L), queries.budgetSummaries().single { it.budgetId == "b2" }.remaining)
            assertEquals(Money.ZERO, queries.budgetSummaries().single { it.budgetId == "b1" }.remaining)
        }
    }

    @Test
    fun scenarioEExtendForgottenExpensesAndReArchiveIdempotency() {
        P2Harness.withHarness("p5-scenario-e") { harness ->
            val queries = LedgerQueryService(harness.coordinator)

            harness.coordinator.commit(
                harness.coordinator.prepare(P2.createBudget("b1", "购物", 10_000L, sep1, P2.date(2026, 9, 30), sep1)),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.ArchiveBudget(ArchiveBudgetCommand("arch-1", "b1", P2.instant(oct1), P2.instant(oct1))),
                ),
            )
            // Forgotten-period expense on Oct 5
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.expense("e-oct5", 2_500L, oct5)),
            )

            // Extend budget to Oct 31 -> bumps lifecycleGeneration to 2, carries back 100.00, does NOT auto-link e-oct5
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.ExtendBudget(
                        ExtendBudgetCommand("ext-1", "b1", P2.date(2026, 10, 31), P2.instant(oct8), P2.instant(oct8)),
                    ),
                ),
            )
            val b1AfterExtend = queries.budgetSummaries().single { it.budgetId == "b1" }
            assertEquals(2, b1AfterExtend.lifecycleGeneration)
            assertEquals(Money(10_000L), b1AfterExtend.remaining)

            val missing = queries.missingPeriodExpenseCandidates("b1", P2.range(oct1, oct8))
            assertEquals(listOf("e-oct5"), missing.map { it.expenseId })

            // Manual link of forgotten expense
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.LinkExpenseBudget(
                        LinkExpenseBudgetCommand("link-1", "e-oct5", "b1", P2.instant(oct8), P2.instant(oct8)),
                    ),
                ),
            )
            assertEquals(Money(7_500L), queries.budgetSummaries().single { it.budgetId == "b1" }.remaining)

            // Archive generation 2 -> settles 75.00 cleanly and idempotently
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.ArchiveBudget(ArchiveBudgetCommand("arch-2", "b1", P2.instant(nov1), P2.instant(nov1))),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.ArchiveBudget(ArchiveBudgetCommand("arch-2-dup", "b1", P2.instant(nov1), P2.instant(nov1))),
                ),
            )
            assertEquals(Money(7_500L), queries.savingsOverview().savings.balance)
            assertEquals(2, harness.store.businessTableCounts()["budget_settlements"])
        }
    }
}
