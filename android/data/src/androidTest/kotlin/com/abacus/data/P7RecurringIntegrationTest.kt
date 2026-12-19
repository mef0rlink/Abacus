package com.abacus.data

import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.core.application.CommitResult
import com.abacus.core.application.LedgerAccessGate
import com.abacus.core.application.LedgerCoordinator
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerPoolIds
import com.abacus.core.application.LedgerWriting
import com.abacus.core.application.LocalReminderKind
import com.abacus.core.application.LocalReminderRequest
import com.abacus.core.application.PreparedChange
import com.abacus.core.application.RecurringCadence
import com.abacus.core.application.RecurringPostingMode
import com.abacus.core.application.RecurringTemplate
import com.abacus.core.application.UserConfirmation
import com.abacus.core.domain.DeleteExpenseCommand
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import com.abacus.core.domain.TransactionType
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.platform.AlarmReminderScheduler
import com.abacus.data.storage.ConsistentExportService
import com.abacus.data.storage.LedgerValidation
import com.abacus.data.storage.SqlCipherDatabase
import com.abacus.data.storage.SqlCipherRecurringService
import java.io.File
import java.time.Instant
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P7RecurringIntegrationTest {
    private val date = P2.date(2026, 10, 10)
    private val now: Instant = P2.instant(date)

    private fun service(harness: P2Harness, writer: LedgerWriting? = harness.coordinator) =
        SqlCipherRecurringService(harness.database, harness.access, writer)

    private suspend fun createBudget(harness: P2Harness, id: String, cents: Long, start: LedgerDate, end: LedgerDate) {
        harness.coordinator.commit(
            harness.coordinator.prepare(P2.createBudget(id, "预算-$id", cents, start, end, on = date)),
        )
    }

    private fun rule(
        id: String,
        cents: Long,
        start: LedgerDate = date,
        budgetIds: List<String> = emptyList(),
        categoryId: String? = null,
        mode: RecurringPostingMode = RecurringPostingMode.AUTOMATIC,
        cadence: RecurringCadence = RecurringCadence.MONTHLY,
        name: String = "规则-$id",
        note: String = "",
    ) = RecurringTemplate(
        id = id,
        name = name,
        amount = Money(cents),
        cadence = cadence,
        startDate = start,
        categoryId = categoryId,
        categoryName = categoryId?.let { "分类" },
        budgetIds = budgetIds,
        note = note,
        postingMode = mode,
    )

    @Test
    fun automaticCatchUpKeepsOriginalDatesAndBudgetIsDeductedExactlyOnce() {
        P2Harness.withHarness("p7-catchup") { harness ->
            createBudget(harness, "rent-budget", 100_000, P2.date(2026, 1, 1), P2.date(2026, 12, 31))
            val svc = service(harness)
            val rule = rule("rent-auto", 10_000, start = P2.date(2026, 8, 10), budgetIds = listOf("rent-budget"), note = "fixed-rent")
            svc.save(rule, now)

            val results = coroutineScope {
                val first = async { svc.processDue(now) }
                val concurrent = async { svc.processDue(now) }
                first.await() to concurrent.await()
            }
            assertTrue(results.first.failures.isEmpty() && results.second.failures.isEmpty())
            assertEquals(3, results.first.transactionIds.size + results.second.transactionIds.size)

            val expenses = harness.coordinator.transactions()
                .filter { it.type == TransactionType.EXPENSE }
                .sortedBy { it.accountingDate }
            assertEquals(listOf("2026-08-10", "2026-09-10", "2026-10-10"), expenses.map { it.accountingDate.iso8601 })
            assertTrue(expenses.all { it.amount == rule.amount && it.note == "fixed-rent" && it.recordedAt == now })
            assertEquals(Money(70_000), harness.coordinator.budgetBalances().first().remaining)
            assertTrue(svc.pending().isEmpty())

            val before = harness.store.businessTableCounts()
            assertTrue(svc.processDue(now.plusSeconds(3600)).transactionIds.isEmpty())
            assertEquals(before, harness.store.businessTableCounts())

            harness.access.lock()
            try {
                svc.processDue(now)
                fail("locked ledger must reject processing")
            } catch (_: LedgerCoordinatorError.DatabaseLocked) {
            }
        }
    }

    @Test
    fun overdraftAndInvalidCategoryStayPendingWhileOtherRulesProceed() {
        P2Harness.withHarness("p7-blocked") { harness ->
            createBudget(harness, "small", 100, date, date)
            val svc = service(harness)
            val rules = listOf(
                rule("overdraft", 200, budgetIds = listOf("small")),
                rule("category", 100, categoryId = "missing"),
                rule("valid", 10),
            )
            rules.forEach { svc.save(it, now) }

            val result = svc.processDue(now)
            assertEquals(listOf("recurring-valid-2026-10-10"), result.transactionIds)
            assertEquals(2, result.failures.size)
            assertTrue(result.failures.getValue("recurring-overdraft-2026-10-10").contains("超支"))
            assertEquals(1, harness.coordinator.transactions().count { it.type == TransactionType.EXPENSE })
            assertEquals(Money(100), harness.coordinator.budgetBalances().first().remaining)
            assertEquals(2, svc.pending().size)

            svc.save(rules[1].copy(categoryId = null, categoryName = null), now)
            assertEquals(listOf("recurring-category-2026-10-10"), svc.processDue(now).transactionIds)
        }
    }

    @Test
    fun pauseSkipsPausedMonthsAndEditsAffectOnlyFutureEntries() {
        P2Harness.withHarness("p7-pause") { harness ->
            val svc = service(harness)
            var rule = rule("monthly", 500)
            svc.save(rule, now)
            assertEquals(1, svc.processDue(now).transactionIds.size)

            rule = rule.copy(enabled = false)
            svc.save(rule, now)
            assertTrue(svc.rules().isEmpty())
            assertEquals(listOf(rule), svc.rulesIncludingPaused())
            assertTrue(svc.processDue(P2.instant(P2.date(2026, 11, 10))).transactionIds.isEmpty())

            val december = P2.date(2026, 12, 10)
            rule = rule.copy(enabled = true, amount = Money(600))
            svc.save(rule, P2.instant(december))
            assertEquals(1, svc.processDue(P2.instant(december)).transactionIds.size)
            val expenses = harness.coordinator.transactions().filter { it.type == TransactionType.EXPENSE }
            assertEquals(2, expenses.size)
            assertEquals(Money(500), expenses.first { it.accountingDate == date }.amount)
            assertEquals(Money(600), expenses.first { it.accountingDate == december }.amount)

            svc.delete(rule.id)
            assertTrue(svc.rulesIncludingPaused().isEmpty())
            assertTrue(svc.processDue(P2.instant(P2.date(2027, 1, 10))).transactionIds.isEmpty())

            // Pre-IMP-001 removal only disabled the row while JSON still said enabled=true: stay removed.
            harness.database.executeUpdate(
                "UPDATE recurring_rules SET template_json = ?, is_enabled = 0 WHERE id = ?",
                arrayOf<Any?>(SqlCipherRecurringService.encode(rule.copy(enabled = true)), rule.id),
            )
            assertTrue(svc.rulesIncludingPaused().isEmpty())
        }
    }

    @Test
    fun monthEndAndCommitCrashGapNeverRecreateDeletedEntries() {
        P2Harness.withHarness("p7-crash") { harness ->
            val svc = service(harness)
            val rule = rule("month-end", 100, start = P2.date(2026, 1, 31))
            svc.save(rule, now)
            val january = P2.instant(P2.date(2026, 1, 31))
            val occurrence = svc.materialize(january).first()
            val draft = svc.draft(rule.id, occurrence.dueDate)!!
            harness.coordinator.commit(
                harness.coordinator.prepare(draft.buildCommand(id = occurrence.id, recordedAt = january), idempotencyKey = occurrence.id),
            )
            // Lose the metadata confirmation, then delete the transaction before "reopening".
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    LedgerCommand.DeleteExpense(DeleteExpenseCommand("delete-january", occurrence.id, now)),
                ),
            )
            val reopened = service(harness)
            val march = P2.instant(P2.date(2026, 3, 31))
            assertEquals(2, reopened.processDue(march).transactionIds.size)
            val live = harness.coordinator.transactions().filter { it.type == TransactionType.EXPENSE && it.isLive }
            assertEquals(setOf("2026-02-28", "2026-03-31"), live.map { it.accountingDate.iso8601 }.toSet())
            assertTrue(reopened.processDue(march).transactionIds.isEmpty())
        }
    }

    private class TestWriter(
        private val coordinator: LedgerCoordinator,
        private val access: LedgerAccessGate,
        private val lockAfterPrepare: Boolean,
        private val competing: LedgerCommand?,
    ) : LedgerWriting {
        val commitAttempts = AtomicInteger(0)

        override suspend fun prepare(command: LedgerCommand, idempotencyKey: String?): PreparedChange {
            val prepared = coordinator.prepare(command, idempotencyKey)
            if (lockAfterPrepare) access.lock()
            return prepared
        }

        override suspend fun commit(prepared: PreparedChange, confirmation: UserConfirmation): CommitResult {
            if (commitAttempts.incrementAndGet() == 1 && competing != null) {
                coordinator.commit(coordinator.prepare(competing))
            }
            return coordinator.commit(prepared, confirmation)
        }
    }

    @Test
    fun lockBetweenPrepareAndCommitAbortsAndStalePlansRetry() {
        P2Harness.withHarness("p7-session") { harness ->
            val locking = TestWriter(harness.coordinator, harness.access, lockAfterPrepare = true, competing = null)
            val svc = service(harness, locking)
            val rule = rule("session", 100)
            svc.save(rule, now)
            try {
                svc.processDue(now)
                fail("session lock must abort automatic posting")
            } catch (_: LedgerCoordinatorError) {
            }
            harness.access.unlock()
            assertTrue(harness.coordinator.transactions().isEmpty())

            val competing = P2.income("competing-entry", 1, date, listOf(LedgerPoolIds.UNALLOCATED to 1L))
            val stale = TestWriter(harness.coordinator, harness.access, lockAfterPrepare = false, competing = competing)
            val reopened = service(harness, stale)
            assertEquals(listOf("recurring-session-2026-10-10"), reopened.processDue(now).transactionIds)
            assertEquals(2, stale.commitAttempts.get())
            assertEquals(1, harness.coordinator.transactions().count { it.type == TransactionType.EXPENSE })
        }
    }

    @Test
    fun templatesAndElapsedDatesNeverCreateFinancialEntriesAndStayEncrypted() {
        P2Harness.withHarness("p7-template") { harness ->
            val svc = service(harness, writer = null)
            val before = harness.store.businessTableCounts()
            val revisionBefore = harness.coordinator.currentRevision()
            val rule = rule(
                id = "rent",
                cents = 120_000,
                start = P2.date(2026, 8, 10),
                mode = RecurringPostingMode.CONFIRMATION,
                name = "P7-PRIVATE-TEMPLATE-NAME",
                note = "P7-PRIVATE-TEMPLATE-NOTE",
            )
            svc.save(rule, now)
            assertEquals(listOf(rule), svc.rules())
            val pending = svc.materialize(now)
            assertEquals(listOf("2026-08-10", "2026-09-10", "2026-10-10"), pending.map { it.dueDate.iso8601 })
            assertEquals(pending, svc.materialize(now))
            val draft = svc.draft(rule.id, date)!!
            assertEquals("1200.00", draft.amountText)
            assertEquals("P7-PRIVATE-TEMPLATE-NOTE", draft.note)
            assertEquals(before, harness.store.businessTableCounts())
            assertEquals(revisionBefore, harness.coordinator.currentRevision())
            assertEquals(Money.ZERO, harness.store.postingDeltaSum())

            val needles = listOf("P7-PRIVATE-TEMPLATE-NAME", "P7-PRIVATE-TEMPLATE-NOTE").map { it.toByteArray() }
            val summary = P0TestSupport.scanDirectories(listOf(harness.directory), needles)
            assertTrue(summary.filesScanned > 0)
            assertEquals(0, summary.hits)

            // Confirmation-mode rules are never auto-posted.
            val processed = service(harness).processDue(now)
            assertTrue(processed.transactionIds.isEmpty())

            harness.access.lock()
            for (action in listOf<suspend () -> Unit>({ svc.rules() }, { svc.draft(rule.id, date) }, { svc.pending() })) {
                try {
                    action()
                    fail("locked ledger must reject metadata access")
                } catch (_: LedgerCoordinatorError.DatabaseLocked) {
                }
            }
        }
    }

    @Test
    fun encryptedExportKeepsTemplatesAndPendingMetadataAndValidates() {
        P2Harness.withHarness("p7-export") { harness ->
            val svc = service(harness)
            val rule = rule("r", 1, mode = RecurringPostingMode.CONFIRMATION)
            svc.save(rule, now)
            svc.materialize(now)

            val key = hexPassphrase(ByteArray(32) { (it + 9).toByte() })
            val export = File(harness.directory, "metadata-export.db")
            ConsistentExportService.exportEncryptedSnapshot(harness.database, export, key)
            SqlCipherDatabase.open(export, key, create = false, enableWal = false).use { restored ->
                val restoredService = SqlCipherRecurringService(restored, LedgerAccessGate(locked = false))
                assertEquals(listOf(rule), restoredService.rules())
                assertEquals(1, restoredService.pending().size)
                LedgerValidation.validate(restored, now)
            }
        }
    }

    @Test
    fun alarmSchedulerStoresOnlyOpaqueMetadataAndReschedulesWithoutDatabase() {
        val context = P0TestSupport.context()
        val scheduler = AlarmReminderScheduler(context, receiverClassName = "com.abacus.data.test.NoSuchReceiver")
        val nowMillis = System.currentTimeMillis()
        val daily = LocalReminderRequest(
            id = "abacus.p7.daily",
            kind = LocalReminderKind.DAILY,
            fireAt = Instant.ofEpochMilli(nowMillis - 2 * 3_600_000L),
            ruleId = null,
            dueDate = LedgerDate.fromInstant(Instant.ofEpochMilli(nowMillis)),
        )
        val pastOneShot = daily.copy(
            id = "abacus.p7.empty.past",
            kind = LocalReminderKind.EMPTY_DAY,
            fireAt = Instant.ofEpochMilli(nowMillis - 3_600_000L),
        )
        val futureRecurring = daily.copy(
            id = "abacus.p7.recurring-rule-9-future",
            kind = LocalReminderKind.RECURRING,
            fireAt = Instant.ofEpochMilli(nowMillis + 3 * 86_400_000L),
            ruleId = "rule-9",
        )
        try {
            runBlocking { scheduler.refresh(listOf(daily, pastOneShot, futureRecurring)) }
            val raw = context.getSharedPreferences(AlarmReminderScheduler.PREFS_NAME, android.content.Context.MODE_PRIVATE)
                .getString("requests", "")!!
            for (forbidden in listOf("房租", "amount", "cents", "note", "name")) {
                assertFalse("stored schedule leaked $forbidden", raw.contains(forbidden))
            }
            assertFalse(scheduler.isRegistered(daily.id))
            assertTrue(scheduler.isRegistered(futureRecurring.id))

            scheduler.rescheduleStored(nowMillis)
            val ids = scheduler.storedRequests().map { it.id }
            assertEquals(listOf("abacus.p7.daily", "abacus.p7.recurring-rule-9-future"), ids)
            val rolled = scheduler.storedRequests().first { it.id == daily.id }
            assertTrue(rolled.fireAtMillis > nowMillis)
            assertTrue(scheduler.isRegistered(daily.id))
            assertTrue(scheduler.isRegistered(futureRecurring.id))

            scheduler.advanceDailyAfterFire(daily.id, rolled.fireAtMillis)
            val advancedAgain = scheduler.storedRequests().first { it.id == daily.id }
            assertEquals(rolled.fireAtMillis + 86_400_000L, advancedAgain.fireAtMillis)
            assertNotNull(advancedAgain)
        } finally {
            scheduler.cancelAll()
        }
        assertFalse(scheduler.isRegistered(futureRecurring.id))
        assertTrue(scheduler.storedRequests().isEmpty())
    }
}
