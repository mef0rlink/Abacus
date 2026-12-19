package com.abacus.data

import android.util.Log
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.core.domain.LedgerRevision
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.crypto.wipe
import com.abacus.data.storage.LedgerSchema
import com.abacus.data.storage.SqlCipherDatabase
import com.abacus.data.storage.SqlCipherLedgerStore
import com.abacus.data.storage.SqlCipherOpenException
import com.abacus.data.storage.UnsupportedSchemaVersionException
import java.io.File
import java.util.UUID
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P2SchemaIntegrationTest {
    @Test
    fun migrationCreatesAll17TablesIndexesAndForbidsWritableBalanceColumns() {
        P2Harness.withHarness("schema-core") { harness ->
            val tables = harness.tableNames()
            for (table in LedgerSchema.ALL_TABLES) {
                assertTrue("Missing core table $table", table in tables)
            }
            assertEquals(17, LedgerSchema.ALL_TABLES.size)

            val indexes = harness.indexNames()
            val expectedIndexes = listOf(
                "idx_categories_deleted_at",
                "idx_operations_recorded_at",
                "idx_budgets_dates",
                "idx_budgets_status",
                "idx_pools_singleton_kind",
                "idx_pools_budget",
                "idx_transactions_accounting_date",
                "idx_transactions_original_expense",
                "idx_transactions_deleted_at",
                "idx_expense_budget_links_budget",
                "idx_income_allocations_income",
                "idx_postings_pool",
                "idx_postings_effective_date",
                "idx_postings_operation",
                "idx_fund_lots_pool",
                "idx_fund_lots_parent",
                "idx_lot_movements_lot",
                "idx_lot_movements_pool",
                "idx_lot_movements_source",
                "idx_lot_movements_reverses",
                "idx_budget_changes_budget",
            )
            for (index in expectedIndexes) {
                assertTrue("Missing index $index", index in indexes)
            }

            assertEquals(1, harness.scalarInt("SELECT COUNT(*) FROM ledger_meta"))
            assertEquals(
                2,
                harness.scalarInt("SELECT COUNT(*) FROM pools WHERE kind IN ('savings', 'unallocated')"),
            )

            val poolColumns = harness.columns("pools")
            assertFalse("balance" in poolColumns)
            assertFalse("balance_cents" in poolColumns)

            val lotColumns = harness.columns("fund_lots")
            assertFalse("remaining" in lotColumns)
            assertFalse("remaining_cents" in lotColumns)

            val budgetColumns = harness.columns("budgets")
            assertFalse("amount_cents" in budgetColumns)

            assertEquals(LedgerSchema.CURRENT_VERSION, harness.scalarInt("PRAGMA user_version"))
            assertEquals(
                LedgerSchema.CURRENT_VERSION,
                harness.scalarInt("SELECT schema_version FROM ledger_meta WHERE id = 1"),
            )
            assertEquals(5000, harness.database.busyTimeout())
        }
    }

    @Test
    fun migrationIsReentrantWithoutDataLossOrDuplicateSeeds() {
        P2Harness.withHarness("schema-reentrant") { harness ->
            val prepared = harness.coordinator.prepare(
                P2.expense(id = "e1", cents = 100L, on = P2.date(2026, 9, 1)),
            )
            harness.coordinator.commit(prepared)

            val countsBefore = harness.store.businessTableCounts()

            LedgerSchema.migrate(harness.database)
            LedgerSchema.migrate(harness.database)

            val countsAfter = harness.store.businessTableCounts()
            assertEquals(countsBefore, countsAfter)
            assertEquals(
                2,
                harness.scalarInt("SELECT COUNT(*) FROM pools WHERE kind IN ('savings', 'unallocated')"),
            )
            assertEquals(1, harness.scalarInt("SELECT COUNT(*) FROM ledger_meta"))
            assertEquals(LedgerSchema.CURRENT_VERSION, harness.scalarInt("PRAGMA user_version"))
        }
    }

    @Test
    fun migratesExistingP0DatabaseAndPreservesProbeData() {
        val passphrase = hexPassphrase(ByteArray(32) { (it + 19).toByte() })
        try {
            P0TestSupport.withTempDir { dir ->
                val dbFile = File(dir, "p0-upgrade.db")
                SqlCipherDatabase.open(dbFile, passphrase).use { p0 ->
                    p0.immediateTransaction {
                        execute("CREATE TABLE p0_probe (id INTEGER PRIMARY KEY, label TEXT NOT NULL)")
                        execute("INSERT INTO p0_probe (id, label) VALUES (?, ?)", arrayOf<Any?>(1L, "p0-row"))
                        // Simulate pre-v4/v5 tables missing newer columns.
                        execute(
                            """
                            CREATE TABLE budget_settlements (
                                id TEXT PRIMARY KEY NOT NULL,
                                budget_id TEXT NOT NULL,
                                lifecycle_generation INTEGER NOT NULL,
                                target_amount_cents INTEGER NOT NULL,
                                source_settlement_id TEXT,
                                reverses_settlement_id TEXT,
                                operation_id TEXT NOT NULL,
                                created_at REAL NOT NULL,
                                UNIQUE (budget_id, lifecycle_generation)
                            )
                            """.trimIndent(),
                        )
                        execute(
                            """
                            CREATE TABLE recurring_rules (
                                id TEXT PRIMARY KEY NOT NULL,
                                name TEXT NOT NULL,
                                cadence TEXT NOT NULL,
                                next_run_at REAL
                            )
                            """.trimIndent(),
                        )
                    }
                    p0.userVersion = 2

                    SqlCipherLedgerStore(p0).use { store ->
                        assertEquals(
                            1,
                            p0.query("SELECT COUNT(*) FROM p0_probe WHERE label = 'p0-row'") { c ->
                                c.moveToFirst(); c.getInt(0)
                            },
                        )
                        assertEquals(LedgerSchema.CURRENT_VERSION, p0.userVersion)
                        assertEquals(
                            1,
                            p0.query("SELECT COUNT(*) FROM ledger_meta") { c ->
                                c.moveToFirst(); c.getInt(0)
                            },
                        )
                        assertEquals(
                            2,
                            p0.query("SELECT COUNT(*) FROM pools WHERE kind IN ('savings', 'unallocated')") { c ->
                                c.moveToFirst(); c.getInt(0)
                            },
                        )
                        val settlementCols = p0.query("PRAGMA table_info(budget_settlements)") { c ->
                            val set = mutableSetOf<String>()
                            val idx = c.getColumnIndexOrThrow("name")
                            while (c.moveToNext()) set += c.getString(idx)
                            set
                        }
                        assertTrue("carried_amount_cents" in settlementCols)
                        assertTrue("effective_date" in settlementCols)

                        val recurringCols = p0.query("PRAGMA table_info(recurring_rules)") { c ->
                            val set = mutableSetOf<String>()
                            val idx = c.getColumnIndexOrThrow("name")
                            while (c.moveToNext()) set += c.getString(idx)
                            set
                        }
                        assertTrue("template_json" in recurringCols)
                        assertTrue("is_enabled" in recurringCols)
                        assertEquals(LedgerRevision.INITIAL, kotlinx.coroutines.runBlocking { store.currentRevision() })
                    }
                }
            }
        } finally {
            passphrase.wipe()
        }
    }

    @Test
    fun rejectsNewerSchemaVersionDowngrade() {
        val passphrase = hexPassphrase(ByteArray(32) { (it + 23).toByte() })
        try {
            P0TestSupport.withTempDir { dir ->
                val dbFile = File(dir, "future.db")
                SqlCipherDatabase.open(dbFile, passphrase).use { db ->
                    db.userVersion = 99
                }
                try {
                    SqlCipherLedgerStore.open(dbFile, passphrase, create = false).close()
                    fail("Must reject database with user_version > 5")
                } catch (expected: UnsupportedSchemaVersionException) {
                    assertEquals(99, expected.foundVersion)
                    assertEquals(LedgerSchema.CURRENT_VERSION, expected.supportedVersion)
                }
            }
        } finally {
            passphrase.wipe()
        }
    }

    @Test
    fun schemaConstraintsRejectCorruptedInserts() {
        P2Harness.withHarness("schema-constraints") { harness ->
            fun expectSqlFailure(label: String, sql: String) {
                try {
                    harness.database.execute(sql)
                    fail("Expected SQL failure for: $label")
                } catch (_: Throwable) {
                    // expected
                }
            }

            expectSqlFailure(
                "ledger_meta second row",
                "INSERT INTO ledger_meta (id, revision, schema_version) VALUES (2, 0, 5)",
            )
            expectSqlFailure(
                "duplicate savings singleton pool",
                "INSERT INTO pools (id, kind, budget_id) VALUES ('pool-savings-2', 'savings', NULL)",
            )
            expectSqlFailure(
                "savings pool with budget_id",
                "INSERT INTO pools (id, kind, budget_id) VALUES ('pool-bad-1', 'savings', 'b-x')",
            )
            expectSqlFailure(
                "budget pool with null budget_id",
                "INSERT INTO pools (id, kind, budget_id) VALUES ('pool-bad-2', 'budget', NULL)",
            )
            expectSqlFailure(
                "zero amount expense",
                "INSERT INTO transactions (id, type, amount_cents, occurred_at, accounting_date, recorded_at) VALUES ('bad-e','expense',0,0,'2026-09-01',0)",
            )
            expectSqlFailure(
                "refund without original_expense_id",
                "INSERT INTO transactions (id, type, amount_cents, occurred_at, accounting_date, recorded_at) VALUES ('bad-r','refund',100,0,'2026-09-01',0)",
            )
            expectSqlFailure(
                "expense with original_expense_id",
                "INSERT INTO transactions (id, type, amount_cents, occurred_at, accounting_date, recorded_at, original_expense_id) VALUES ('bad-ep','expense',100,0,'2026-09-01',0,'missing')",
            )
            expectSqlFailure(
                "foreign key violation on expense_budget_links",
                "INSERT INTO expense_budget_links (expense_id, budget_id, deducted_amount_cents, operation_id) VALUES ('missing','missing',1,'missing')",
            )
            expectSqlFailure(
                "reversed budget dates",
                "INSERT INTO budgets (id, name, pool_id, start_date, end_date, status, lifecycle_generation) VALUES ('b-bad','x','pool-savings','2026-09-30','2026-09-01','active',1)",
            )
            expectSqlFailure(
                "deficit movement with non-null lot_id",
                "INSERT INTO lot_movements (id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date) VALUES ('m-bad','lot-x','pool-savings','op-x','deficit',100,'2026-09-01')",
            )
        }
    }

    @Test
    fun realFileEncryptionWrongKeyRefusedAndWalHasZeroPlaintext() {
        P2Harness.withHarness("schema-encryption") { harness ->
            assertEquals("wal", harness.database.journalMode()?.lowercase())
            assertTrue(harness.database.cipherVersion().isNotBlank())

            val canary = "ABACUS-P2-CANARY-早餐-${UUID.randomUUID()}"
            val needles = listOf(
                canary.toByteArray(Charsets.UTF_8),
                canary.toByteArray(Charsets.UTF_16LE),
                canary.toByteArray(Charsets.UTF_16BE),
            )

            // Write an expense containing the canary so both db and live -wal/-shm hold encrypted pages.
            val prepared = harness.coordinator.prepare(
                P2.expense(id = "e1", cents = 3_800L, on = P2.date(2026, 9, 22), note = canary),
            )
            harness.coordinator.commit(prepared)

            val walFile = File(harness.dbFile.absolutePath + "-wal")
            val shmFile = File(harness.dbFile.absolutePath + "-shm")
            assertTrue(harness.dbFile.exists())
            assertTrue("WAL file must exist while open", walFile.exists() && walFile.length() > 0L)
            assertTrue("SHM file must exist while open", shmFile.exists())

            val scanDirs = buildList {
                add(harness.directory)
                add(P0TestSupport.context().cacheDir)
                System.getProperty("java.io.tmpdir")?.let { add(File(it)) }
            }
            val scan = P0TestSupport.scanDirectories(scanDirs, needles)
            assertEquals("Encrypted db/wal/shm/temp must contain zero plaintext hits", 0, scan.hits)

            // Positive control confirms scanner detects plaintext when written unencrypted.
            val controlBytes = "control $canary control".toByteArray(Charsets.UTF_8)
            assertTrue(P0TestSupport.scanBytes(controlBytes, needles) >= 1)

            // Wrong key is refused at open time.
            val wrongPassphrase = "definitely-wrong-passphrase".toByteArray(Charsets.UTF_8)
            try {
                try {
                    harness.reopenDatabase(wrongPassphrase).close()
                    fail("Wrong passphrase must fail")
                } catch (_: SqlCipherOpenException) {
                    // expected
                }
            } finally {
                wrongPassphrase.wipe()
            }

            // Right key reopens and reads the encrypted transaction.
            SqlCipherLedgerStore(harness.reopenDatabase()).use { reopened ->
                val txs = reopened.readTransactions()
                assertTrue(txs.any { it.note == canary })
            }

            Log.i(
                P0TestSupport.TAG,
                "P2SchemaIntegrationTest cipher=${harness.database.cipherVersion()} filesScanned=${scan.filesScanned} hits=${scan.hits}",
            )
        }
    }
}
