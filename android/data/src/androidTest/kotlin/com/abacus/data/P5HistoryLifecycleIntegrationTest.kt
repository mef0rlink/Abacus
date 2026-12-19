package com.abacus.data

import android.os.Looper
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.core.application.FixedLedgerClock
import com.abacus.core.application.LedgerAccessGate
import com.abacus.core.application.LedgerCoordinator
import com.abacus.core.application.LedgerMaintenance
import com.abacus.core.application.LedgerPoolIds
import com.abacus.core.application.LedgerQueryService
import com.abacus.core.application.UserConfirmation
import com.abacus.core.domain.ArchiveBudgetCommand
import com.abacus.core.domain.BudgetStatus
import com.abacus.core.domain.CategorySnapshot
import com.abacus.core.domain.CreateBudgetCommand
import com.abacus.core.domain.DeleteBudgetCommand
import com.abacus.core.domain.DeleteCategoryCommand
import com.abacus.core.domain.DeleteExpenseCommand
import com.abacus.core.domain.EditExpenseCommand
import com.abacus.core.domain.ExtendBudgetCommand
import com.abacus.core.domain.HistoryQueries
import com.abacus.core.domain.LedgerCalculator
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerEntryFilter
import com.abacus.core.domain.Money
import com.abacus.core.domain.PurgeTrashCommand
import com.abacus.core.domain.RestoreBudgetCommand
import com.abacus.core.domain.RestoreExpenseCommand
import com.abacus.core.domain.SettlementResolver
import com.abacus.core.domain.StatisticsPeriod
import com.abacus.core.domain.TransactionType
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.crypto.wipe
import com.abacus.data.storage.SqlCipherLedgerStore
import java.io.File
import java.util.Random
import java.util.UUID
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P5HistoryLifecycleIntegrationTest {
    private val sep1 = P2.date(2026, 9, 1)
    private val sep5 = P2.date(2026, 9, 5)
    private val sep10 = P2.date(2026, 9, 10)
    private val oct25 = P2.date(2026, 10, 25)

    @Test
    fun editDeleteRestoreAndPurgeScrubPersistsAcrossDbReopen() {
        P2Harness.withHarness("p5-history-scrub") { harness ->
            val queries = LedgerQueryService(harness.coordinator)

            harness.coordinator.commit(
                harness.coordinator.prepare(P2.createCategory("cat-dine", "餐饮美食", "food", sep1)),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.createBudget("b1", "秘密预算", 10_000L, sep1, P2.date(2026, 9, 30), sep1)),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.expense(
                        id = "e1",
                        cents = 4_000L,
                        on = sep5,
                        budgetIds = listOf("b1"),
                        category = CategorySnapshot("cat-dine", "餐饮美食"),
                        note = "绝密私房菜",
                    ),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.refund("r1", 1_000L, sep10, "e1", note = "秘密退款")),
            )

            // Edit expense updates note & amount cleanly
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.EditExpense(
                        EditExpenseCommand(
                            id = "edit-1",
                            expenseId = "e1",
                            amount = Money(5_000L),
                            occurredAt = P2.instant(sep5),
                            recordedAt = P2.instant(sep5),
                            category = CategorySnapshot("cat-dine", "餐饮美食"),
                            budgetIds = listOf("b1"),
                            note = "绝密更新备注",
                        ),
                    ),
                ),
            )
            assertEquals(Money(6_000L), queries.budgetSummaries().single { it.budgetId == "b1" }.remaining)

            // Soft delete expense -> groups e1 + r1 together; restore brings both back
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.DeleteExpense(DeleteExpenseCommand("del-exp", "e1", P2.instant(sep10))),
                ),
            )
            assertEquals(1, queries.trashItems().size)
            assertEquals(Money(10_000L), queries.budgetSummaries().single { it.budgetId == "b1" }.remaining)

            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.RestoreExpense(RestoreExpenseCommand("res-exp", "e1", P2.instant(sep10))),
                ),
            )
            assertTrue(queries.trashItems().isEmpty())
            assertEquals(Money(6_000L), queries.budgetSummaries().single { it.budgetId == "b1" }.remaining)

            // Delete expense, budget, and category, then purge all trash groups
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.DeleteExpense(DeleteExpenseCommand("del-exp-2", "e1", P2.instant(sep10))),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.DeleteBudget(DeleteBudgetCommand("del-b1", "b1", P2.instant(sep10))),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.deleteCategory("del-cat", "cat-dine", sep10)),
            )
            val allGroupIds = queries.trashItems().map { it.id }
            assertEquals(3, allGroupIds.size)
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.PurgeTrash(PurgeTrashCommand("purge-all", allGroupIds, P2.instant(sep10))),
                ),
            )
            assertTrue(queries.trashItems().isEmpty())

            // Reopen database & verify personal identifiers were completely scrubbed across tables
            harness.store.close()
            harness.reopenDatabase().use { db ->
                assertEquals(0, db.query("SELECT COUNT(*) FROM transactions WHERE note IS NOT NULL OR category_name_snapshot IS NOT NULL") { c -> c.moveToFirst(); c.getInt(0) })
                assertEquals(0, db.query("SELECT COUNT(*) FROM budgets WHERE name = '秘密预算'") { c -> c.moveToFirst(); c.getInt(0) })
                assertEquals(0, db.query("SELECT COUNT(*) FROM categories WHERE name = '餐饮美食'") { c -> c.moveToFirst(); c.getInt(0) })
                assertEquals(0, db.query("SELECT COUNT(*) FROM budget_changes WHERE note LIKE '%秘密%' OR after_value LIKE '%秘密预算%'") { c -> c.moveToFirst(); c.getInt(0) })
                assertEquals(0, db.query("SELECT COUNT(*) FROM operations WHERE command_fingerprint LIKE '%绝密%' OR audit_summary LIKE '%绝密%' OR audit_summary LIKE '%秘密预算%'") { c -> c.moveToFirst(); c.getInt(0) })
            }
        }
    }

    @Test
    fun ledgerMaintenance30DayPurgeAndExplicitAutoArchiveIdempotency() {
        P0TestSupport.withTempDir { dir ->
            val dbFile = File(dir, "maintenance.db")
            val dek = ByteArray(32) { idx -> (idx + 33).toByte() }
            val passphrase = hexPassphrase(dek)
            dek.wipe()
            val store = SqlCipherLedgerStore.open(dbFile, passphrase, create = true, enableWal = true)
            try {
                val mutableClock = object : com.abacus.core.application.LedgerClock {
                    var current = P2.instant(sep1)
                    override fun now() = current
                }
                val access = LedgerAccessGate(locked = false)
                val opCounter = AtomicInteger(0)
                val coordinator = LedgerCoordinator(
                    store = store,
                    access = access,
                    clock = mutableClock,
                    idGenerator = { "m-${opCounter.incrementAndGet()}" },
                )
                val queries = LedgerQueryService(coordinator, mutableClock)

                runBlocking {
                    coordinator.commit(
                        coordinator.prepare(P2.createBudget("b-exp", "九月预算", 5_000L, sep1, P2.date(2026, 9, 30), sep1)),
                    )
                    coordinator.commit(
                        coordinator.prepare(P2.expense("e-del", 1_000L, sep5, note = "过期待删")),
                    )
                    coordinator.commit(
                        coordinator.prepare(LedgerCommand.DeleteExpense(DeleteExpenseCommand("del-e", "e-del", P2.instant(sep5)))),
                    )
                    assertEquals(1, queries.trashItems().size)

                    // Advance past Sep 30 and past 30-day trash window -> Oct 25
                    mutableClock.current = P2.instant(oct25)
                    val maintenance = LedgerMaintenance(
                        reader = coordinator,
                        writer = coordinator,
                        clock = mutableClock,
                        autoArchive = true,
                    )
                    val firstRun = maintenance.run()
                    assertEquals(1, firstRun.purgedGroupIds.size)
                    assertEquals(listOf("b-exp"), firstRun.archivedBudgetIds)
                    assertTrue(queries.trashItems().isEmpty())
                    assertEquals(Money(5_000L), queries.savingsOverview().savings.balance)

                    // Idempotent second run on same instant does zero duplicate archiving
                    val secondRun = maintenance.run()
                    assertTrue(secondRun.purgedGroupIds.isEmpty())
                    assertTrue(secondRun.archivedBudgetIds.isEmpty())
                    assertEquals(Money(5_000L), queries.savingsOverview().savings.balance)
                    assertEquals(1, store.businessTableCounts()["budget_settlements"])
                }
            } finally {
                runBlocking { store.close() }
                passphrase.wipe()
            }
        }
    }

    @Test
    fun randomizedHistory3Seeds90StepsMatchesRecomputeAndMaintainsZeroDrift() {
        val seeds = longArrayOf(20260901L, 77889900L, 42424242L)
        for (seed in seeds) {
            P2Harness.withHarness("p5-rand-$seed") { harness ->
                val rng = Random(seed)
                val queries = LedgerQueryService(harness.coordinator)
                val categories = listOf(
                    CategorySnapshot("cat-1", "餐饮") to "cat-1",
                    CategorySnapshot("cat-2", "交通") to "cat-2",
                    CategorySnapshot.UNCATEGORIZED to null,
                )
                harness.coordinator.commit(harness.coordinator.prepare(P2.createCategory("cat-1", "餐饮", null, sep1)))
                harness.coordinator.commit(harness.coordinator.prepare(P2.createCategory("cat-2", "交通", null, sep1)))
                harness.coordinator.commit(
                    harness.coordinator.prepare(P2.createBudget("b1", "日用", 30_000L, sep1, P2.date(2026, 9, 30), sep1)),
                )
                harness.coordinator.commit(
                    harness.coordinator.prepare(P2.createBudget("b2", "出行", 20_000L, sep1, P2.date(2026, 10, 31), sep1)),
                )
                harness.coordinator.commit(
                    harness.coordinator.prepare(P2.income("inc-init", 50_000L, sep1, listOf(LedgerPoolIds.SAVINGS to 50_000L))),
                )

                for (step in 1..90) {
                    val day = P2.date(2026, 9, 1 + (step % 29))
                    val snap = harness.store.readSnapshot()
                    val activeBudgets = snap.budgets.filter { it.status != BudgetStatus.DELETED }
                    val liveExpenses = snap.transactions.filter { it.isLive && it.type == TransactionType.EXPENSE }
                    val deletedBudgets = snap.budgets.filter { it.status == BudgetStatus.DELETED }
                    val cmd: LedgerCommand? = when (rng.nextInt(11)) {
                        0 -> {
                            val bIds = if (activeBudgets.isNotEmpty() && rng.nextBoolean()) {
                                listOf(activeBudgets[rng.nextInt(activeBudgets.size)].id)
                            } else {
                                emptyList()
                            }
                            val cat = categories[rng.nextInt(categories.size)].first
                            P2.expense("e-$seed-$step", 100L + rng.nextInt(15) * 100L, day, bIds, cat, "随机支出$step")
                        }
                        1 -> {
                            val savBal = LedgerCalculator.poolBalance(LedgerPoolIds.SAVINGS, snap.postings).cents
                            if (savBal >= 500L) {
                                P2.transfer("tr-$seed-$step", 500L, day, LedgerPoolIds.SAVINGS, LedgerPoolIds.UNALLOCATED)
                            } else null
                        }
                        2 -> {
                            val unallocBal = LedgerCalculator.poolBalance(LedgerPoolIds.UNALLOCATED, snap.postings).cents
                            if (unallocBal >= 500L && activeBudgets.isNotEmpty()) {
                                val target = activeBudgets[rng.nextInt(activeBudgets.size)]
                                P2.transfer("trb-$seed-$step", 500L, day, LedgerPoolIds.UNALLOCATED, target.poolId)
                            } else null
                        }
                        3 -> {
                            if (liveExpenses.isNotEmpty()) {
                                val target = liveExpenses[rng.nextInt(liveExpenses.size)]
                                P2.refund("r-$seed-$step", 50L, day, target.id)
                            } else null
                        }
                        4 -> {
                            if (liveExpenses.isNotEmpty()) {
                                val target = liveExpenses[rng.nextInt(liveExpenses.size)]
                                LedgerCommand.EditExpense(
                                    EditExpenseCommand(
                                        id = "ed-$seed-$step",
                                        expenseId = target.id,
                                        amount = target.amount,
                                        occurredAt = target.occurredAt,
                                        recordedAt = P2.instant(day),
                                        category = categories[rng.nextInt(categories.size)].first,
                                        budgetIds = snap.expenseBudgetLinks.filter { it.expenseId == target.id }.map { it.budgetId },
                                        note = "改备注$step",
                                    ),
                                )
                            } else null
                        }
                        5 -> {
                            if (liveExpenses.isNotEmpty()) {
                                val target = liveExpenses[rng.nextInt(liveExpenses.size)]
                                LedgerCommand.DeleteExpense(DeleteExpenseCommand("dl-$seed-$step", target.id, P2.instant(day)))
                            } else null
                        }
                        6 -> {
                            val tg = snap.trashGroups.firstOrNull { g ->
                                g.members.firstOrNull()?.kind == com.abacus.core.domain.TrashMember.Kind.TRANSACTION
                            }
                            val firstExp = tg?.members?.firstOrNull()?.id?.let { id ->
                                snap.transactions.firstOrNull { it.id == id && it.type == TransactionType.EXPENSE }
                            }
                            if (firstExp != null) {
                                LedgerCommand.RestoreExpense(RestoreExpenseCommand("rs-$seed-$step", firstExp.id, P2.instant(day)))
                            } else null
                        }
                        7 -> {
                            val archivable = activeBudgets.firstOrNull {
                                SettlementResolver.settlement(snap, it.id, it.lifecycleGeneration) == null
                            }
                            if (archivable != null) {
                                val archInstant = P2.instant(archivable.endDate.plusDays(1))
                                LedgerCommand.ArchiveBudget(ArchiveBudgetCommand("ar-$seed-$step", archivable.id, archInstant, archInstant))
                            } else null
                        }
                        8 -> {
                            val extendable = activeBudgets.firstOrNull {
                                SettlementResolver.settlement(snap, it.id, it.lifecycleGeneration) != null
                            }
                            if (extendable != null) {
                                val extInstant = P2.instant(extendable.endDate.plusDays(1))
                                LedgerCommand.ExtendBudget(
                                    ExtendBudgetCommand("ex-$seed-$step", extendable.id, extendable.endDate.plusDays(10), extInstant, extInstant),
                                )
                            } else null
                        }
                        9 -> {
                            if (activeBudgets.size > 1) {
                                val target = activeBudgets[rng.nextInt(activeBudgets.size)]
                                LedgerCommand.DeleteBudget(DeleteBudgetCommand("db-$seed-$step", target.id, P2.instant(day)))
                            } else null
                        }
                        else -> {
                            if (deletedBudgets.isNotEmpty()) {
                                val target = deletedBudgets[rng.nextInt(deletedBudgets.size)]
                                LedgerCommand.RestoreBudget(RestoreBudgetCommand("rb-$seed-$step", target.id, P2.instant(day)))
                            } else null
                        }
                    }

                    if (cmd != null) {
                        runCatching {
                            val prepared = harness.coordinator.prepare(cmd)
                            harness.coordinator.commit(prepared, UserConfirmation.CONFIRMED)
                        }
                    }
                }

                // Final full recomputation consistency verification against SQLite snapshot
                val finalSnap = harness.store.readSnapshot()
                for (pool in finalSnap.pools) {
                    val postingSum = LedgerCalculator.poolBalance(pool.id, finalSnap.postings)
                    val lotNet = LedgerCalculator.lotBalance(pool.id, finalSnap.lots, finalSnap.movements)
                        .minusExact(LedgerCalculator.outstandingDeficit(pool.id, finalSnap.movements))
                    assertEquals("Lot/posting parity on ${pool.id} (seed=$seed)", postingSum, lotNet)
                }
                for (st in finalSnap.settlements) {
                    val derived = SettlementResolver.netCarriedAmount(finalSnap, st)
                    assertEquals(derived, st.carriedAmount)
                }
                val expectedStats = HistoryQueries.statistics(finalSnap, StatisticsPeriod.Month(sep1))
                val serviceStats = queries.detailedStatistics(StatisticsPeriod.Month(sep1))
                assertEquals(expectedStats, serviceStats)
                val expectedFiltered = HistoryQueries.filtered(finalSnap, LedgerEntryFilter(type = TransactionType.EXPENSE))
                val serviceFiltered = queries.filteredLedger(LedgerEntryFilter(type = TransactionType.EXPENSE))
                assertEquals(expectedFiltered, serviceFiltered)
            }
        }
    }

    @Test
    fun queryServiceAggregationsExecuteOffMainThread() {
        P2Harness.withHarness("p5-off-main-thread") { harness ->
            val queries = LedgerQueryService(
                reader = harness.coordinator,
                computeDispatcher = Dispatchers.Default,
                isMainThread = { Looper.getMainLooper().isCurrentThread },
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.createBudget("b1", "餐饮", 10_000L, sep1, P2.date(2026, 9, 30), sep1)),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.expense("e1", 2_000L, sep5, listOf("b1"), note = "午饭")),
            )
            val oct1 = P2.date(2026, 10, 1)
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.ArchiveBudget(ArchiveBudgetCommand("arch-1", "b1", P2.instant(oct1), P2.instant(oct1))),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(LedgerCommand.DeleteExpense(DeleteExpenseCommand("del-1", "e1", P2.instant(sep10)))),
            )

            queries.filteredLedgerPage(LedgerEntryFilter())
            queries.detailedStatistics(StatisticsPeriod.Month(sep1))
            queries.settlementRecoveryPreview("b1")
            queries.missingPeriodExpenseCandidates("b1", P2.range(sep1, sep10))
            queries.trashItems()

            val evidence = queries.aggregationEvidence()
            assertFalse(evidence.isEmpty())
            assertTrue(evidence.all { !it.ranOnMainThread })
        }
    }
}
