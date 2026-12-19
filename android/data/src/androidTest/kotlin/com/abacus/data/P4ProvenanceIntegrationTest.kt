package com.abacus.data

import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.core.application.LedgerPoolIds
import com.abacus.core.application.UserConfirmation
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerCommandKind
import com.abacus.core.domain.LedgerInvariantViolation
import com.abacus.core.domain.Money
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.crypto.wipe
import com.abacus.data.storage.LedgerSchema
import com.abacus.data.storage.SqlCipherDatabase
import com.abacus.data.storage.SqlCipherLedgerStore
import java.io.File
import java.util.UUID
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P4ProvenanceIntegrationTest {
    private val sep1 = P2.date(2026, 9, 1)
    private val sep5 = P2.date(2026, 9, 5)
    private val sep10 = P2.date(2026, 9, 10)
    private val sep12 = P2.date(2026, 9, 12)

    @Test
    fun realSqlCipherFifoMultiSourceTransferAndDeficitFill() {
        P2Harness.withHarness("p4-fifo-transfer") { harness ->
            // Two separate income allocations to savings -> 2 distinct root lots.
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.income("i1", 4_000L, sep1, listOf(LedgerPoolIds.SAVINGS to 4_000L)),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.income("i2", 6_000L, sep5, listOf(LedgerPoolIds.SAVINGS to 6_000L)),
                ),
            )
            val statsBefore = harness.coordinator.statistics(P2.range(sep1, P2.date(2026, 9, 30)))

            // Multi-source transfer 70.00 savings -> unallocated (splits 40.00 + 30.00, never merges).
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.transfer("t1", 7_000L, sep10, LedgerPoolIds.SAVINGS, LedgerPoolIds.UNALLOCATED),
                ),
            )

            val statsAfter = harness.coordinator.statistics(P2.range(sep1, P2.date(2026, 9, 30)))
            assertEquals(statsBefore, statsAfter)

            val snapshot1 = harness.coordinator.ledgerSnapshot()
            val unallocatedLots = snapshot1.lots.filter { it.poolId == LedgerPoolIds.UNALLOCATED }
            assertEquals(2, unallocatedLots.size)
            assertEquals(listOf(Money(4_000L), Money(3_000L)), unallocatedLots.map { it.originalAmount })
            assertTrue(unallocatedLots.all { it.parentLotId != null })
            assertEquals(2, unallocatedLots.map { it.originOperationId }.distinct().size)

            // Every transferIn movement points to a persisted transferOut movement.
            val transferIns = snapshot1.movements.filter { it.kind.wireName == "transferIn" }
            assertEquals(2, transferIns.size)
            assertTrue(transferIns.all { it.sourceMovementId != null })

            // Budget overdraft creates deficit, then incoming transfer fills deficit first.
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.createBudget("b1", "日用", 3_000L, sep1, P2.date(2026, 9, 30), sep1),
                ),
            )
            val expPlan = harness.coordinator.prepare(
                P2.expense("e-over", 8_000L, sep10, listOf("b1")),
            )
            assertTrue(expPlan.plan.requiresUserConfirmation)
            harness.coordinator.commit(expPlan, UserConfirmation.CONFIRMED)

            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.transfer("t2", 7_000L, sep12, LedgerPoolIds.UNALLOCATED, "pool-budget-b1"),
                ),
            )

            val balances = harness.coordinator.poolBalances()
            val savingsBal = balances.first { it.poolId == LedgerPoolIds.SAVINGS }.balance
            val unallocBal = balances.first { it.poolId == LedgerPoolIds.UNALLOCATED }.balance
            val budgetBal = balances.first { it.poolId == "pool-budget-b1" }.balance
            assertEquals(Money(3_000L), savingsBal)
            assertEquals(Money.ZERO, unallocBal)
            assertEquals(Money(2_000L), budgetBal)
            assertTrue(savingsBal >= Money.ZERO)
            assertTrue(unallocBal >= Money.ZERO)

            // Auto-archiving must still be disabled.
            assertEquals(0, harness.store.businessTableCounts()["budget_settlements"])
        }
    }

    @Test
    fun partialCrossMonthRefundPersistsSourceMovementIdAndRejectsOverRefund() {
        P2Harness.withHarness("p4-refund-release") { harness ->
            val aug1 = P2.date(2026, 8, 1)
            val aug20 = P2.date(2026, 8, 20)
            val sep10 = P2.date(2026, 9, 10)
            val sep15 = P2.date(2026, 9, 15)

            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.createBudget("b-cloth", "服装", 30_000L, aug1, P2.date(2026, 9, 30), aug1),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.expense("e-aug", 30_000L, aug20, listOf("b-cloth")),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.refund("r1", 10_000L, sep10, "e-aug"),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.refund("r2", 20_000L, sep15, "e-aug"),
                ),
            )

            val snapshot = harness.coordinator.ledgerSnapshot()
            val releases = snapshot.movements.filter { it.kind.wireName == "release" }
            assertEquals(2, releases.size)
            assertTrue(releases.all { it.sourceMovementId != null })
            assertEquals(Money(30_000L), harness.coordinator.budgetBalances().first { it.budgetId == "b-cloth" }.remaining)
            assertEquals(0, harness.store.businessTableCounts()["budget_settlements"])

            val countsBefore = harness.store.businessTableCounts()
            val err = runCatching {
                harness.coordinator.prepare(P2.refund("r3", 100L, sep15, "e-aug"))
            }.exceptionOrNull()
            assertTrue(err is LedgerInvariantViolation.RefundExceedsOriginal)
            assertEquals(countsBefore, harness.store.businessTableCounts())
        }
    }

    @Test
    fun provenanceMigrationBackfillsLegacyDatabaseReentrantlyAndRejectsCorruptProvenance() {
        val dek = ByteArray(32) { (it + 33).toByte() }
        val passphrase = hexPassphrase(dek)
        dek.wipe()
        try {
            P0TestSupport.withTempDir { dir ->
                val dbFile = File(dir, "legacy-p3.db")
                SqlCipherDatabase.open(dbFile, passphrase, create = true, enableWal = true).use { db ->
                    db.immediateTransaction {
                        for (stmt in LedgerSchema.coreSchemaStatements) {
                            execute(stmt)
                        }
                        // Seed legacy P0-P3 ledger (postings/operations/transactions with 0 lots/movements).
                        execute(
                            "INSERT INTO pools (id, kind, budget_id) VALUES ('pool-budget-b1', 'budget', 'b1')",
                        )
                        execute(
                            "INSERT INTO budgets (id, name, pool_id, start_date, end_date, status, lifecycle_generation) VALUES ('b1', '九月预算', 'pool-budget-b1', '2026-09-01', '2026-09-30', 'active', 1)",
                        )
                        execute(
                            """
                            INSERT INTO operations (id, command_fingerprint, idempotency_key, command_kind, audit_summary, before_summary, after_summary, recorded_at, result_revision, result_summary)
                            VALUES ('op-1', 'fp1', 'k1', 'createBudget', '{}', '{}', '{}', 1788220800.0, 1, '{"createdTransactionIDs":[]}')
                            """.trimIndent(),
                        )
                        execute(
                            "INSERT INTO postings (id, operation_id, pool_id, delta_cents, effective_date) VALUES ('p-1', 'op-1', 'pool-budget-b1', 50000, '2026-09-01')",
                        )
                        execute(
                            """
                            INSERT INTO transactions (id, type, amount_cents, occurred_at, accounting_date, recorded_at)
                            VALUES ('e-1', 'expense', 20000, 1788307200.0, '2026-09-02', 1788307200.0)
                            """.trimIndent(),
                        )
                        execute(
                            """
                            INSERT INTO operations (id, command_fingerprint, idempotency_key, command_kind, audit_summary, before_summary, after_summary, recorded_at, result_revision, result_summary)
                            VALUES ('op-2', 'fp2', 'k2', 'recordExpense', '{}', '{}', '{}', 1788307200.0, 2, '{"createdTransactionIDs":["e-1"]}')
                            """.trimIndent(),
                        )
                        execute(
                            "INSERT INTO expense_budget_links (expense_id, budget_id, deducted_amount_cents, operation_id) VALUES ('e-1', 'b1', 20000, 'op-2')",
                        )
                        execute(
                            "INSERT INTO postings (id, operation_id, pool_id, delta_cents, effective_date) VALUES ('p-2', 'op-2', 'pool-budget-b1', -20000, '2026-09-02')",
                        )
                        execute("UPDATE ledger_meta SET revision = 2, schema_version = 5 WHERE id = 1")
                        userVersion = 5
                    }
                }

                // First open runs ProvenanceMigration backfill.
                SqlCipherLedgerStore.open(dbFile, passphrase, create = false).use { store ->
                    val counts = runBlocking { store.businessTableCounts() }
                    assertEquals(1, counts["fund_lots"])
                    assertEquals(2, counts["lot_movements"])
                    val snapshot = runBlocking { store.readSnapshot() }
                    assertEquals(1, snapshot.lots.size)
                    assertEquals(Money(50_000L), snapshot.lots.single().originalAmount)
                }

                // Second open is re-entrant and does not duplicate lots/movements.
                SqlCipherLedgerStore.open(dbFile, passphrase, create = false).use { store ->
                    val counts = runBlocking { store.businessTableCounts() }
                    assertEquals(1, counts["fund_lots"])
                    assertEquals(2, counts["lot_movements"])
                }

                // Corrupt provenance (mismatching movement amount) -> store open must reject.
                SqlCipherDatabase.open(dbFile, passphrase, create = false).use { db ->
                    db.execute("UPDATE lot_movements SET amount_cents = -10000 WHERE kind = 'consume'")
                }
                try {
                    SqlCipherLedgerStore.open(dbFile, passphrase, create = false).close()
                    fail("Corrupt provenance must be rejected on store open")
                } catch (expected: LedgerInvariantViolation.PoolLotMismatch) {
                    assertEquals("pool-budget-b1", expected.poolId)
                }
            }
        } finally {
            passphrase.wipe()
        }
    }
}
