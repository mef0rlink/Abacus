package com.abacus.core.application

import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerSnapshot
import com.abacus.core.domain.SettlementResolver
import com.abacus.core.domain.ArchiveBudgetCommand
import com.abacus.core.domain.BudgetStatus
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.PurgeTrashCommand
import kotlinx.coroutines.sync.Mutex

data class LedgerMaintenanceResult(
    val purgedGroupIds: List<String>,
    val archivedBudgetIds: List<String>,
)

/**
 * Startup/unlock maintenance executed through the exact same gated [LedgerCoordinator]
 * prepare -> commit pipeline as user actions.
 */
class LedgerMaintenance(
    private val reader: LedgerReading,
    private val writer: LedgerWriting,
    private val clock: LedgerClock = SystemLedgerClock,
    private val autoArchive: Boolean = AUTOMATIC_ARCHIVING_ENABLED,
    private val idGenerator: () -> String = { java.util.UUID.randomUUID().toString() },
) {
    private val runMutex = Mutex()

    suspend fun run(): LedgerMaintenanceResult {
        if (!runMutex.tryLock()) {
            return LedgerMaintenanceResult(purgedGroupIds = emptyList(), archivedBudgetIds = emptyList())
        }
        try {
            val now = clock.now()
            var snapshot: LedgerSnapshot = reader.ledgerSnapshot()
            val expired = snapshot.trashGroups
                .filter { !it.isRestorable(now) }
                .map { it.id }
                .sorted()
            if (expired.isNotEmpty()) {
                val id = "maintenance-purge-${idGenerator()}"
                val plan = writer.prepare(
                    command = LedgerCommand.PurgeTrash(
                        PurgeTrashCommand(
                            id = id,
                            groupIds = expired,
                            recordedAt = now,
                        ),
                    ),
                    idempotencyKey = id,
                )
                writer.commit(prepared = plan, confirmation = UserConfirmation.NOT_CONFIRMED)
                snapshot = reader.ledgerSnapshot()
            }

            val archived = ArrayList<String>()
            if (autoArchive) {
                val today = LedgerDate.fromInstant(now)
                val candidateIds = snapshot.budgets
                    .filter { it.status != BudgetStatus.DELETED && it.endDate < today }
                    .map { it.id }
                    .sorted()
                for (id in candidateIds) {
                    val current = reader.ledgerSnapshot()
                    val budget = current.budgets.firstOrNull { it.id == id && it.status != BudgetStatus.DELETED }
                        ?: continue
                    if (SettlementResolver.settlement(current, budgetId = id, generation = budget.lifecycleGeneration) != null) {
                        continue
                    }
                    val key = "auto-archive-$id-g${budget.lifecycleGeneration}"
                    val plan = writer.prepare(
                        command = LedgerCommand.ArchiveBudget(
                            ArchiveBudgetCommand(
                                id = key,
                                budgetId = id,
                                occurredAt = now,
                                recordedAt = now,
                            ),
                        ),
                        idempotencyKey = key,
                    )
                    writer.commit(prepared = plan, confirmation = UserConfirmation.NOT_CONFIRMED)
                    archived.add(id)
                }
            }
            return LedgerMaintenanceResult(purgedGroupIds = expired, archivedBudgetIds = archived)
        } finally {
            runMutex.unlock()
        }
    }

    companion object {
        /**
         * Enabled after P5 scenario D/E acceptance gates passed.
         */
        const val AUTOMATIC_ARCHIVING_ENABLED: Boolean = true
    }
}
