package com.abacus.data.storage

import com.abacus.core.application.LedgerAccessGate
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerUserError
import com.abacus.core.application.LedgerWriting
import com.abacus.core.application.QuickEntryDraft
import com.abacus.core.application.RecurringCadence
import com.abacus.core.application.RecurringManaging
import com.abacus.core.application.RecurringOccurrence
import com.abacus.core.application.RecurringPostingMode
import com.abacus.core.application.RecurringProcessingResult
import com.abacus.core.application.RecurringTemplate
import com.abacus.core.application.SecurityServiceException
import com.abacus.core.application.UserConfirmation
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import java.time.Instant
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

/**
 * Metadata-only writes to the already-encrypted ledger (`recurring_rules` / `recurring_occurrences`).
 * Actual expense entries always go through [LedgerWriting] (`prepare -> commit`) with a stable
 * occurrence idempotency key; this service never writes `transactions`/`postings` itself.
 *
 * The JSON wire format of a template is byte-compatible with the macOS `RecurringTemplate` Codable
 * representation so `.abacusbackup` files remain interchangeable in both directions.
 */
class SqlCipherRecurringService(
    private val database: SqlCipherDatabase,
    private val access: LedgerAccessGate,
    private val writer: LedgerWriting? = null,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) : RecurringManaging {
    private val processMutex = Mutex()

    override suspend fun rules(): List<RecurringTemplate> = readRules(includePaused = false)

    override suspend fun rulesIncludingPaused(): List<RecurringTemplate> = readRules(includePaused = true)

    private suspend fun readRules(includePaused: Boolean): List<RecurringTemplate> {
        val session = access.authorizeRead()
        val result = withContext(ioDispatcher) {
            database.readConsistent {
                val rows = query(
                    "SELECT template_json, is_enabled FROM recurring_rules " +
                        "WHERE (${if (includePaused) "1" else "0"} = 1 OR is_enabled = 1) AND template_json IS NOT NULL ORDER BY name, id",
                ) { cursor ->
                    val out = ArrayList<Pair<String, Boolean>>()
                    while (cursor.moveToNext()) {
                        out += cursor.getString(0) to (cursor.getInt(1) != 0)
                    }
                    out
                }
                rows.mapNotNull { (json, rowEnabled) ->
                    val rule = decode(json)
                    // Older releases removed a reminder by disabling only the row, leaving enabled=true in JSON.
                    if (!rowEnabled && rule.enabled) null else rule
                }
            }
        }
        access.validateSession(session)
        return result
    }

    override suspend fun save(rule: RecurringTemplate, now: Instant) {
        processMutex.withLock {
            if (rule.id.isEmpty() || rule.name.isBlank() || !rule.amount.isPositive) {
                throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
            }
            val permit = access.beginMaintenance()
            try {
                val json = encode(rule)
                val today = LedgerDate.fromInstant(now)
                withContext(ioDispatcher) {
                    database.immediateTransaction {
                        val previousJson = query(
                            "SELECT template_json FROM recurring_rules WHERE id = ?",
                            arrayOf(rule.id),
                        ) { cursor -> if (cursor.moveToFirst() && !cursor.isNull(0)) cursor.getString(0) else null }
                        val previous = previousJson?.let { decode(it) }
                        val changedSchedule = previous != null &&
                            (previous.cadence != rule.cadence || previous.startDate != rule.startDate)
                        val resumed = previous?.enabled == false && rule.enabled
                        val resetSchedule = changedSchedule || resumed
                        val firstDate = if (resetSchedule) rule.firstOccurrence(today) else rule.startDate
                        reconcileConfirmed(this)
                        if (changedSchedule) {
                            // Confirmed occurrences retain their immutable operation key.
                            executeUpdate(
                                "DELETE FROM recurring_occurrences WHERE rule_id = ? AND status = 'pending'",
                                arrayOf(rule.id),
                            )
                        }
                        executeUpdate(
                            """
                            INSERT INTO recurring_rules (id, name, cadence, next_run_at, template_json, is_enabled)
                            VALUES (?, ?, ?, ?, ?, ?)
                            ON CONFLICT(id) DO UPDATE SET name = excluded.name, cadence = excluded.cadence,
                                template_json = excluded.template_json, is_enabled = excluded.is_enabled,
                                next_run_at = CASE WHEN ? = 1 THEN excluded.next_run_at ELSE recurring_rules.next_run_at END
                            """.trimIndent(),
                            arrayOf<Any?>(
                                rule.id,
                                rule.name,
                                rule.cadence.wireName,
                                firstDate.startOfDay().epochSecond.toDouble(),
                                json,
                                if (rule.enabled) 1 else 0,
                                if (resetSchedule) 1 else 0,
                            ),
                        )
                    }
                }
            } finally {
                permit.release()
            }
        }
    }

    override suspend fun delete(ruleId: String) {
        processMutex.withLock {
            val permit = access.beginMaintenance()
            try {
                withContext(ioDispatcher) {
                    database.immediateTransaction {
                        // Keep the rule row and its occurrences for audit and existing FK references.
                        executeUpdate(
                            "UPDATE recurring_rules SET is_enabled = 0, template_json = NULL WHERE id = ?",
                            arrayOf(ruleId),
                        )
                    }
                }
            } finally {
                permit.release()
            }
        }
    }

    /**
     * Materializes elapsed dates once and advances `next_run_at`. The bounded loop avoids an
     * unbounded launch after a very long absence; the next run resumes.
     */
    override suspend fun materialize(now: Instant): List<RecurringOccurrence> {
        val permit = access.beginMaintenance()
        try {
            val today = LedgerDate.fromInstant(now)
            return withContext(ioDispatcher) {
                database.immediateTransaction {
                    val rows = query(
                        "SELECT id, next_run_at, template_json FROM recurring_rules " +
                            "WHERE is_enabled = 1 AND template_json IS NOT NULL",
                    ) { cursor ->
                        val out = ArrayList<Triple<String, Double?, String>>()
                        while (cursor.moveToNext()) {
                            val nextRun = if (cursor.isNull(1)) null else cursor.getDouble(1)
                            out += Triple(cursor.getString(0), nextRun, cursor.getString(2))
                        }
                        out
                    }
                    for ((id, nextRunAt, json) in rows) {
                        if (nextRunAt == null) continue
                        val rule = decode(json)
                        var due = LedgerDate.fromInstant(Instant.ofEpochSecond(nextRunAt.toLong()))
                        var count = 0
                        while (due <= today && count < MAX_MATERIALIZE_PER_RULE) {
                            val key = due.iso8601
                            executeUpdate(
                                """
                                INSERT OR IGNORE INTO recurring_occurrences (id, rule_id, occurrence_key, due_local_date, status)
                                VALUES (?, ?, ?, ?, 'pending')
                                """.trimIndent(),
                                arrayOf<Any?>(RecurringOccurrence.idFor(id, due), id, key, key),
                            )
                            due = rule.next(due)
                            count += 1
                        }
                        executeUpdate(
                            "UPDATE recurring_rules SET next_run_at = ? WHERE id = ?",
                            arrayOf<Any?>(due.startOfDay().epochSecond.toDouble(), id),
                        )
                    }
                    reconcileConfirmed(this)
                    pendingRows(this)
                }
            }
        } finally {
            permit.release()
        }
    }

    override suspend fun pending(): List<RecurringOccurrence> {
        val session = access.authorizeRead()
        val result = withContext(ioDispatcher) { database.readConsistent { pendingRows(this) } }
        access.validateSession(session)
        return result
    }

    override suspend fun draft(ruleId: String, on: LedgerDate): QuickEntryDraft? {
        val permit = access.beginMaintenance()
        try {
            return withContext(ioDispatcher) {
                database.immediateTransaction {
                    val json = query(
                        "SELECT template_json FROM recurring_rules WHERE id = ? AND is_enabled = 1",
                        arrayOf(ruleId),
                    ) { cursor -> if (cursor.moveToFirst() && !cursor.isNull(0)) cursor.getString(0) else null }
                        ?: return@immediateTransaction null
                    val rule = decode(json)
                    val key = on.iso8601
                    executeUpdate(
                        """
                        INSERT OR IGNORE INTO recurring_occurrences (id, rule_id, occurrence_key, due_local_date, status)
                        VALUES (?, ?, ?, ?, 'pending')
                        """.trimIndent(),
                        arrayOf<Any?>(RecurringOccurrence.idFor(ruleId, on), ruleId, key, key),
                    )
                    reconcileConfirmed(this)
                    val status = query(
                        "SELECT status FROM recurring_occurrences WHERE rule_id = ? AND occurrence_key = ?",
                        arrayOf(ruleId, key),
                    ) { cursor -> if (cursor.moveToFirst()) cursor.getString(0) else null }
                    if (status == "pending") rule.draft(on) else null
                }
            }
        } finally {
            permit.release()
        }
    }

    override suspend fun confirm(ruleId: String, on: LedgerDate, transactionId: String) {
        val permit = access.beginMaintenance()
        try {
            withContext(ioDispatcher) {
                database.immediateTransaction {
                    executeUpdate(
                        """
                        UPDATE recurring_occurrences SET status = 'confirmed', confirmed_transaction_id = ?
                        WHERE rule_id = ? AND occurrence_key = ? AND status = 'pending'
                        """.trimIndent(),
                        arrayOf<Any?>(transactionId, ruleId, on.iso8601),
                    )
                }
            }
        } finally {
            permit.release()
        }
    }

    override suspend fun confirmedOccurrenceIds(): Set<String> {
        val session = access.authorizeRead()
        val result = withContext(ioDispatcher) {
            database.readConsistent {
                query("SELECT id FROM recurring_occurrences WHERE status = 'confirmed'") { cursor ->
                    val out = LinkedHashSet<String>()
                    while (cursor.moveToNext()) out += cursor.getString(0)
                    out
                }
            }
        }
        access.validateSession(session)
        return result
    }

    /**
     * Coalesces launch, timer and page requests. All financial writes still use the coordinator;
     * metadata writes never hold a maintenance permit across it.
     */
    override suspend fun processDue(now: Instant): RecurringProcessingResult =
        processMutex.withLock { processOccurrences(now) }

    private suspend fun processOccurrences(now: Instant): RecurringProcessingResult {
        val session = access.authorizeRead()
        val occurrences = materialize(now)
        val templates = rules().associateBy { it.id }
        val transactionIds = ArrayList<String>()
        val failures = LinkedHashMap<String, String>()
        for (occurrence in occurrences) {
            access.validateSession(session)
            val rule = templates[occurrence.ruleId] ?: continue
            if (rule.postingMode != RecurringPostingMode.AUTOMATIC) continue
            val activeWriter = writer
            if (activeWriter == null) {
                failures[occurrence.id] = "自动入账服务不可用，请重新打开账本"
                continue
            }
            try {
                // Reconcile the commit/metadata crash gap before constructing a new command whose
                // recordedAt may differ from the original.
                val draft = draft(rule.id, occurrence.dueDate) ?: continue
                val command = draft.buildCommand(id = occurrence.id, recordedAt = now)
                var committed = false
                var replay = false
                for (attempt in 0 until MAX_STALE_ATTEMPTS) {
                    access.validateSession(session)
                    val prepared = activeWriter.prepare(command = command, idempotencyKey = occurrence.id)
                    access.validateSession(session)
                    try {
                        val result = activeWriter.commit(prepared, UserConfirmation.NOT_CONFIRMED)
                        committed = true
                        replay = result.idempotentReplay
                        break
                    } catch (e: LedgerCoordinatorError.StalePlan) {
                        if (attempt < MAX_STALE_ATTEMPTS - 1) continue
                        throw e
                    }
                }
                if (committed) {
                    confirm(rule.id, occurrence.dueDate, occurrence.id)
                    if (!replay) transactionIds += occurrence.id
                }
            } catch (c: CancellationException) {
                throw c
            } catch (t: Throwable) {
                access.validateSession(session)
                failures[occurrence.id] = LedgerUserError.from(t).message
            }
        }
        return RecurringProcessingResult(transactionIds = transactionIds, failures = failures)
    }

    private fun pendingRows(db: SqlCipherDatabase): List<RecurringOccurrence> =
        db.query(
            """
            SELECT o.id, o.rule_id, r.name, o.due_local_date, o.confirmed_transaction_id
            FROM recurring_occurrences o JOIN recurring_rules r ON r.id = o.rule_id
            WHERE o.status = 'pending' AND r.is_enabled = 1
            ORDER BY o.due_local_date, r.name
            """.trimIndent(),
        ) { cursor ->
            val out = ArrayList<RecurringOccurrence>()
            while (cursor.moveToNext()) {
                val due = LedgerDate.parseIsoOrNull(cursor.getString(3)) ?: continue
                out += RecurringOccurrence(
                    id = cursor.getString(0),
                    ruleId = cursor.getString(1),
                    ruleName = cursor.getString(2),
                    dueDate = due,
                    confirmedTransactionId = if (cursor.isNull(4)) null else cursor.getString(4),
                )
            }
            out
        }

    /**
     * Recovers a crash between a successful ledger commit and the metadata update. The immutable
     * operation survives deletion/purge of the confirmed entry.
     */
    private fun reconcileConfirmed(db: SqlCipherDatabase) {
        db.executeUpdate(
            """
            UPDATE recurring_occurrences
            SET status = 'confirmed',
                confirmed_transaction_id = (SELECT id FROM transactions WHERE id = recurring_occurrences.id)
            WHERE status = 'pending' AND EXISTS (
                SELECT 1 FROM operations WHERE idempotency_key = recurring_occurrences.id
            )
            """.trimIndent(),
        )
    }

    @Serializable
    internal data class TemplateWire(
        val id: String,
        val name: String,
        val amount: Money,
        val cadence: String,
        val startDate: LedgerDate,
        val categoryID: String? = null,
        val categoryName: String? = null,
        val budgetIDs: List<String> = emptyList(),
        val note: String = "",
        val enabled: Boolean = true,
        val postingMode: String? = null,
    )

    companion object {
        private const val MAX_MATERIALIZE_PER_RULE = 366
        private const val MAX_STALE_ATTEMPTS = 3

        private val wireJson = Json {
            ignoreUnknownKeys = true
            encodeDefaults = true
            explicitNulls = false
        }

        internal fun encode(rule: RecurringTemplate): String =
            wireJson.encodeToString(
                TemplateWire(
                    id = rule.id,
                    name = rule.name,
                    amount = rule.amount,
                    cadence = rule.cadence.wireName,
                    startDate = rule.startDate,
                    categoryID = rule.categoryId,
                    categoryName = rule.categoryName,
                    budgetIDs = rule.budgetIds,
                    note = rule.note,
                    enabled = rule.enabled,
                    postingMode = rule.postingMode.wireName,
                ),
            )

        internal fun decode(json: String): RecurringTemplate {
            val wire = try {
                wireJson.decodeFromString<TemplateWire>(json)
            } catch (t: Throwable) {
                throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED, cause = t)
            }
            return RecurringTemplate(
                id = wire.id,
                name = wire.name,
                amount = wire.amount,
                cadence = RecurringCadence.fromWireName(wire.cadence),
                startDate = wire.startDate,
                categoryId = wire.categoryID,
                categoryName = wire.categoryName,
                budgetIds = wire.budgetIDs,
                note = wire.note,
                enabled = wire.enabled,
                postingMode = RecurringPostingMode.fromWireName(wire.postingMode),
            )
        }
    }
}
