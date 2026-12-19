package com.abacus.app.features.trash

import com.abacus.app.composition.LedgerSession
import com.abacus.core.application.HistoryActionContext
import com.abacus.core.application.LedgerClock
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerHistoryQuerying
import com.abacus.core.application.LedgerUserError
import com.abacus.core.application.LedgerWriting
import com.abacus.core.application.PreparedChange
import com.abacus.core.application.SettlementRecoveryPreview
import com.abacus.core.application.TrashItemRow
import com.abacus.core.application.UserConfirmation
import com.abacus.core.application.ViewState
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerInputViolation
import com.abacus.core.domain.Money
import com.abacus.core.domain.PurgeTrashCommand
import com.abacus.core.domain.RestoreBudgetCommand
import com.abacus.core.domain.RestoreCategoryCommand
import com.abacus.core.domain.RestoreExpenseCommand
import com.abacus.core.domain.RestoreTransactionCommand
import com.abacus.core.domain.SettlementRecoverySelection
import com.abacus.core.domain.SettlementSourceCandidate
import com.abacus.core.domain.TransactionType
import com.abacus.core.domain.TrashMember
import java.time.temporal.ChronoUnit
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class TrashRestorePreview(
    val item: TrashItemRow,
    val context: HistoryActionContext,
    val prepared: PreparedChange?,
    val postingCount: Int,
    val overdraftTotal: Money,
    val requiresManualRecovery: Boolean,
    val infoMessage: String?,
    val settlementAmounts: Map<String, String> = emptyMap(),
)

class TrashViewModel(
    private val historyQueries: LedgerHistoryQuerying,
    private val writer: LedgerWriting,
    private val session: LedgerSession,
    private val clock: LedgerClock,
    private val onSaved: suspend () -> Unit,
    private val idGenerator: () -> String = { UUID.randomUUID().toString() },
) {
    private val _state = MutableStateFlow<ViewState<List<TrashItemRow>>>(
        if (session.isLocked.value) ViewState.Locked else ViewState.Loading,
    )
    val state: StateFlow<ViewState<List<TrashItemRow>>> = _state.asStateFlow()

    private val _restorePreview = MutableStateFlow<TrashRestorePreview?>(null)
    val restorePreview: StateFlow<TrashRestorePreview?> = _restorePreview.asStateFlow()

    private val _purgeCandidate = MutableStateFlow<TrashItemRow?>(null)
    val purgeCandidate: StateFlow<TrashItemRow?> = _purgeCandidate.asStateFlow()

    private val _isSaving = MutableStateFlow(false)
    val isSaving: StateFlow<Boolean> = _isSaving.asStateFlow()

    private val _errorMessage = MutableStateFlow<String?>(null)
    val errorMessage: StateFlow<String?> = _errorMessage.asStateFlow()

    private var loadToken = 0

    init {
        session.registerLockCleanup { resetForLock() }
    }

    fun remainingDays(item: TrashItemRow): Long {
        val now = clock.now()
        return ChronoUnit.DAYS.between(now, item.group.purgeAfter).coerceAtLeast(0L)
    }

    fun settlementKey(source: SettlementSourceCandidate): String =
        "${source.settlementId}#${source.lotId}#${source.isAlternative}"

    suspend fun load() {
        if (session.isLocked.value) {
            _state.value = ViewState.Locked
            return
        }
        loadToken += 1
        val token = loadToken
        val generation = session.generation.value
        if (_state.value.contentOrNull == null) {
            _state.value = ViewState.Loading
        }
        try {
            val items = historyQueries.trashItems()
            if (token != loadToken || generation != session.generation.value || session.isLocked.value) return
            _state.value = if (items.isEmpty()) ViewState.Empty else ViewState.Content(items)
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (token != loadToken || generation != session.generation.value || session.isLocked.value) return
            _state.value = if (t is LedgerCoordinatorError.DatabaseLocked) {
                ViewState.Locked
            } else {
                ViewState.Error(LedgerUserError.from(t))
            }
        }
    }

    suspend fun startRestore(item: TrashItemRow) {
        if (session.isLocked.value || _isSaving.value) return
        _errorMessage.value = null
        val generation = session.generation.value
        _isSaving.value = true
        try {
            val ctx = historyQueries.historyContext(item.primary)
            if (!isCurrent(generation)) return
            val initial = TrashRestorePreview(
                item = item,
                context = ctx,
                prepared = null,
                postingCount = 0,
                overdraftTotal = Money.ZERO,
                requiresManualRecovery = false,
                infoMessage = null,
            )
            prepareRestorePreview(initial, generation)
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (!isCurrent(generation)) return
            _errorMessage.value = LedgerUserError.from(t).message
        } finally {
            if (generation == session.generation.value) {
                _isSaving.value = false
            }
        }
    }

    fun updateRestoreSettlementAmount(source: SettlementSourceCandidate, text: String) {
        val current = _restorePreview.value ?: return
        val updated = current.settlementAmounts.toMutableMap()
        updated[settlementKey(source)] = text
        _restorePreview.value = current.copy(settlementAmounts = updated)
        _errorMessage.value = null
    }

    suspend fun refreshRestorePreview() {
        val current = _restorePreview.value ?: return
        if (_isSaving.value) return
        val generation = session.generation.value
        _isSaving.value = true
        try {
            prepareRestorePreview(current, generation)
        } catch (e: CancellationException) {
            throw e
        } finally {
            if (generation == session.generation.value) {
                _isSaving.value = false
            }
        }
    }

    suspend fun confirmRestore(): Boolean {
        val preview = _restorePreview.value ?: return false
        val prepared = preview.prepared ?: return false
        if (_isSaving.value) return false
        val generation = session.generation.value
        _isSaving.value = true
        return try {
            val confirm = if (prepared.plan.requiresUserConfirmation) {
                UserConfirmation.CONFIRMED
            } else {
                UserConfirmation.NOT_CONFIRMED
            }
            writer.commit(prepared = prepared, confirmation = confirm)
            if (!isCurrent(generation)) return false
            _errorMessage.value = null
            onSaved()
            if (!isCurrent(generation)) return false
            _restorePreview.value = null
            true
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (!isCurrent(generation)) return false
            _errorMessage.value = LedgerUserError.from(t).message
            false
        } finally {
            if (generation == session.generation.value) {
                _isSaving.value = false
            }
        }
    }

    fun dismissRestore() {
        _restorePreview.value = null
        _errorMessage.value = null
    }

    fun requestPurge(item: TrashItemRow) {
        _errorMessage.value = null
        _purgeCandidate.value = item
    }

    fun dismissPurge() {
        _purgeCandidate.value = null
    }

    suspend fun confirmPurge(): Boolean {
        val target = _purgeCandidate.value ?: return false
        if (_isSaving.value) return false
        val generation = session.generation.value
        _isSaving.value = true
        return try {
            val id = "purge-${idGenerator()}"
            val prepared = writer.prepare(
                command = LedgerCommand.PurgeTrash(
                    PurgeTrashCommand(
                        id = id,
                        groupIds = listOf(target.id),
                        recordedAt = clock.now(),
                    ),
                ),
                idempotencyKey = id,
            )
            if (!isCurrent(generation)) return false
            writer.commit(prepared = prepared, confirmation = UserConfirmation.NOT_CONFIRMED)
            if (!isCurrent(generation)) return false
            _errorMessage.value = null
            onSaved()
            if (!isCurrent(generation)) return false
            _purgeCandidate.value = null
            true
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (!isCurrent(generation)) return false
            _errorMessage.value = LedgerUserError.from(t).message
            false
        } finally {
            if (generation == session.generation.value) {
                _isSaving.value = false
            }
        }
    }

    fun resetForLock() {
        loadToken += 1
        _state.value = ViewState.Locked
        _restorePreview.value = null
        _purgeCandidate.value = null
        _isSaving.value = false
        _errorMessage.value = null
    }

    private suspend fun prepareRestorePreview(
        draft: TrashRestorePreview,
        generation: Int,
    ) {
        val selections = try {
            parseSettlementSelections(
                previews = draft.context.settlementPreviews,
                amounts = draft.settlementAmounts,
            )
        } catch (t: Throwable) {
            _restorePreview.value = draft.copy(
                prepared = null,
                requiresManualRecovery = true,
                infoMessage = LedgerUserError.from(t).message,
            )
            return
        }

        val now = clock.now()
        val id = "restore-${idGenerator()}"
        val command: LedgerCommand = when (draft.item.primary.kind) {
            TrashMember.Kind.CATEGORY -> LedgerCommand.RestoreCategory(
                RestoreCategoryCommand(
                    id = id,
                    categoryId = draft.item.primary.id,
                    recordedAt = now,
                ),
            )
            TrashMember.Kind.BUDGET -> LedgerCommand.RestoreBudget(
                RestoreBudgetCommand(
                    id = id,
                    budgetId = draft.item.primary.id,
                    recordedAt = now,
                    recoverySelections = selections,
                ),
            )
            TrashMember.Kind.TRANSACTION -> {
                if (draft.context.transaction?.type == TransactionType.EXPENSE) {
                    LedgerCommand.RestoreExpense(
                        RestoreExpenseCommand(
                            id = id,
                            expenseId = draft.item.primary.id,
                            recordedAt = now,
                            settlementRecoverySelections = selections,
                        ),
                    )
                } else {
                    LedgerCommand.RestoreTransaction(
                        RestoreTransactionCommand(
                            id = id,
                            transactionId = draft.item.primary.id,
                            recordedAt = now,
                        ),
                    )
                }
            }
        }

        try {
            val prepared = writer.prepare(command = command, idempotencyKey = id)
            if (!isCurrent(generation)) return
            val overdraft = Money.sum(prepared.plan.overdraftWarnings.map { it.overdraft })
            _restorePreview.value = draft.copy(
                prepared = prepared,
                postingCount = prepared.plan.postings.size,
                overdraftTotal = overdraft,
                requiresManualRecovery = false,
                infoMessage = null,
            )
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (!isCurrent(generation)) return
            _restorePreview.value = draft.copy(
                prepared = null,
                requiresManualRecovery = true,
                infoMessage = LedgerUserError.from(t).message,
            )
        }
    }

    private fun parseSettlementSelections(
        previews: List<SettlementRecoveryPreview>,
        amounts: Map<String, String>,
    ): List<SettlementRecoverySelection> {
        val result = ArrayList<SettlementRecoverySelection>()
        for (preview in previews) {
            for (source in preview.sameSourceCandidates + preview.alternativeSources) {
                val text = (amounts[settlementKey(source)] ?: "").trim()
                if (text.isEmpty()) continue
                val parsed = Money.parseDecimalOrNull(text)
                if (parsed == null || !parsed.isPositive || parsed > source.available) {
                    throw LedgerInputViolation.AmountNotPositive("recovery.amount", Money.ZERO)
                }
                result.add(
                    SettlementRecoverySelection(
                        settlementId = source.settlementId,
                        rootLotId = source.rootLotId,
                        poolId = source.poolId,
                        lotId = source.lotId,
                        amount = parsed,
                        isAlternative = source.isAlternative,
                    ),
                )
            }
        }
        return result
    }

    private fun isCurrent(generation: Int): Boolean =
        generation == session.generation.value && !session.isLocked.value
}
