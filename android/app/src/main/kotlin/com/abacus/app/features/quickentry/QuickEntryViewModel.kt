package com.abacus.app.features.quickentry

import com.abacus.app.composition.LedgerSession
import com.abacus.core.application.IncomeSplitDraft
import com.abacus.core.application.IncomeSplitKind
import com.abacus.core.application.LedgerClock
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerQuerying
import com.abacus.core.application.LedgerSettlementQuerying
import com.abacus.core.application.LedgerUserError
import com.abacus.core.application.LedgerWriting
import com.abacus.core.application.PreparedChange
import com.abacus.core.application.QuickEntryDraft
import com.abacus.core.application.QuickEntryKind
import com.abacus.core.application.QuickEntryOptions
import com.abacus.core.application.SettlementRecoveryPreview
import com.abacus.core.application.UserConfirmation
import com.abacus.core.application.ViewState
import com.abacus.core.application.DraftValidationError
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerInputViolation
import com.abacus.core.domain.Money
import com.abacus.core.domain.OverdraftWarning
import com.abacus.core.domain.SettlementRecoverySelection
import com.abacus.core.domain.SettlementSourceCandidate
import java.time.Instant
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class QuickEntryConfirmation(
    val overdraftTotal: Money,
    val warnings: List<OverdraftWarning>,
)

class QuickEntryViewModel(
    private val queries: LedgerQuerying,
    private val settlementQueries: LedgerSettlementQuerying,
    private val writer: LedgerWriting,
    private val session: LedgerSession,
    private val clock: LedgerClock,
    private val onSaved: suspend () -> Unit,
    private val onRecurringConfirmed: suspend (ruleId: String, dueDate: LedgerDate, transactionId: String) -> Unit = { _, _, _ -> },
    private val idGenerator: () -> String = { UUID.randomUUID().toString() },
) {
    private val _optionsState = MutableStateFlow<ViewState<QuickEntryOptions>>(
        if (session.isLocked.value) ViewState.Locked else ViewState.Loading,
    )
    val optionsState: StateFlow<ViewState<QuickEntryOptions>> = _optionsState.asStateFlow()

    private val _draft = MutableStateFlow(QuickEntryDraft(occurredAt = clock.now()))
    val draft: StateFlow<QuickEntryDraft> = _draft.asStateFlow()

    private val _dateText = MutableStateFlow(LedgerDate.fromInstant(clock.now()).iso8601)
    val dateText: StateFlow<String> = _dateText.asStateFlow()

    private val _isSaving = MutableStateFlow(false)
    val isSaving: StateFlow<Boolean> = _isSaving.asStateFlow()

    private val _pendingConfirmation = MutableStateFlow<QuickEntryConfirmation?>(null)
    val pendingConfirmation: StateFlow<QuickEntryConfirmation?> = _pendingConfirmation.asStateFlow()

    private val _errorMessage = MutableStateFlow<String?>(null)
    val errorMessage: StateFlow<String?> = _errorMessage.asStateFlow()

    private val _savedSequence = MutableStateFlow(0L)
    val savedSequence: StateFlow<Long> = _savedSequence.asStateFlow()

    private val _settlementPreviews = MutableStateFlow<List<SettlementRecoveryPreview>>(emptyList())
    val settlementPreviews: StateFlow<List<SettlementRecoveryPreview>> = _settlementPreviews.asStateFlow()

    private val _recoveryAmounts = MutableStateFlow<Map<String, String>>(emptyMap())
    val recoveryAmounts: StateFlow<Map<String, String>> = _recoveryAmounts.asStateFlow()

    private val _recoveryPoolNames = MutableStateFlow<Map<String, String>>(emptyMap())
    val recoveryPoolNames: StateFlow<Map<String, String>> = _recoveryPoolNames.asStateFlow()

    private data class RecurringTarget(
        val occurrenceId: String,
        val ruleId: String,
        val dueDate: LedgerDate,
    )

    private var preparedPlan: PreparedChange? = null
    private var commandId: String? = null
    private var pendingRecurring: RecurringTarget? = null
    private var loadToken = 0
    private var staleRetryCount = 0

    init {
        session.registerLockCleanup { resetForLock() }
    }

    suspend fun loadOptions() {
        if (session.isLocked.value) {
            _optionsState.value = ViewState.Locked
            return
        }
        loadToken += 1
        val token = loadToken
        val generation = session.generation.value
        if (_optionsState.value.contentOrNull == null) {
            _optionsState.value = ViewState.Loading
        }
        try {
            val options = queries.quickEntryOptions()
            if (token != loadToken || generation != session.generation.value || session.isLocked.value) return
            _optionsState.value = ViewState.Content(options)
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (token != loadToken || generation != session.generation.value || session.isLocked.value) return
            _optionsState.value = if (t is LedgerCoordinatorError.DatabaseLocked) {
                ViewState.Locked
            } else {
                ViewState.Error(LedgerUserError.from(t))
            }
        }
    }

    fun startExpense(preselectedBudgetId: String? = null) {
        val now = clock.now()
        _draft.value = QuickEntryDraft(
            kind = QuickEntryKind.EXPENSE,
            occurredAt = now,
            budgetIds = if (preselectedBudgetId != null) listOf(preselectedBudgetId) else emptyList(),
        )
        _dateText.value = LedgerDate.fromInstant(now).iso8601
        resetFlowState()
    }

    fun startIncome() {
        val now = clock.now()
        _draft.value = QuickEntryDraft(
            kind = QuickEntryKind.INCOME,
            occurredAt = now,
            incomeSplits = listOf(IncomeSplitDraft(id = idGenerator(), kind = IncomeSplitKind.UNALLOCATED)),
        )
        _dateText.value = LedgerDate.fromInstant(now).iso8601
        resetFlowState()
    }

    fun startRefund(originalExpenseId: String = "") {
        val now = clock.now()
        _draft.value = QuickEntryDraft(
            kind = QuickEntryKind.REFUND,
            occurredAt = now,
            originalExpenseId = originalExpenseId.ifBlank { null },
        )
        _dateText.value = LedgerDate.fromInstant(now).iso8601
        resetFlowState()
    }

    fun startRecurring(
        draft: QuickEntryDraft,
        occurrenceId: String,
        ruleId: String,
        dueDate: LedgerDate,
    ) {
        _draft.value = draft
        _dateText.value = dueDate.iso8601
        resetFlowState()
        commandId = occurrenceId
        pendingRecurring = RecurringTarget(
            occurrenceId = occurrenceId,
            ruleId = ruleId,
            dueDate = dueDate,
        )
    }

    fun selectKind(kind: QuickEntryKind) {
        if (_draft.value.kind == kind) return
        when (kind) {
            QuickEntryKind.EXPENSE -> startExpense()
            QuickEntryKind.INCOME -> startIncome()
            QuickEntryKind.REFUND -> startRefund()
        }
    }

    fun updateAmount(text: String) {
        _draft.value = _draft.value.copy(amountText = text)
        _errorMessage.value = null
    }

    fun updateDateText(text: String) {
        _dateText.value = text
        val parsed = LedgerDate.parseIsoOrNull(text)
        if (parsed != null && parsed.iso8601 == text) {
            val currentTime = _draft.value.occurredAt
            val newInstant = mergeDateWithInstantTime(parsed, currentTime)
            _draft.value = _draft.value.copy(occurredAt = newInstant)
        }
        _errorMessage.value = null
    }

    fun selectDate(date: LedgerDate) {
        _dateText.value = date.iso8601
        val newInstant = mergeDateWithInstantTime(date, _draft.value.occurredAt)
        _draft.value = _draft.value.copy(occurredAt = newInstant)
        _errorMessage.value = null
    }

    fun selectCategory(categoryId: String?, categoryName: String?) {
        _draft.value = _draft.value.copy(
            categoryId = categoryId,
            categoryName = categoryName,
        )
    }

    fun toggleBudget(budgetId: String) {
        val current = _draft.value.budgetIds
        val updated = if (budgetId in current) {
            current - budgetId
        } else {
            current + budgetId
        }
        _draft.value = _draft.value.copy(budgetIds = updated)
        _errorMessage.value = null
    }

    fun recoveryKey(source: SettlementSourceCandidate): String =
        "${source.settlementId}#${source.lotId}#${source.isAlternative}"

    fun updateRecoveryAmount(source: SettlementSourceCandidate, text: String) {
        val updated = _recoveryAmounts.value.toMutableMap()
        updated[recoveryKey(source)] = text
        _recoveryAmounts.value = updated
        _errorMessage.value = null
    }

    suspend fun loadRecoverySources() {
        if (session.isLocked.value || _draft.value.kind != QuickEntryKind.EXPENSE) {
            _settlementPreviews.value = emptyList()
            _recoveryAmounts.value = emptyMap()
            return
        }
        val ids = _draft.value.budgetIds
        if (ids.isEmpty()) {
            _settlementPreviews.value = emptyList()
            _recoveryAmounts.value = emptyMap()
            return
        }
        val generation = session.generation.value
        try {
            val previews = ArrayList<SettlementRecoveryPreview>()
            for (id in ids) {
                try {
                    previews.add(settlementQueries.settlementRecoveryPreview(id))
                } catch (_: LedgerInputViolation.UnknownSettlement) {
                    // Active/unsettled budget: no settlement recovery needed.
                }
            }
            val savings = queries.savingsOverview()
            if (!isCurrent(generation) || ids != _draft.value.budgetIds) return
            _settlementPreviews.value = previews
            _recoveryPoolNames.value = savings.poolNames
            _recoveryAmounts.value = emptyMap()
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (!isCurrent(generation)) return
            handleError(t)
        }
    }

    fun updateNote(note: String) {
        _draft.value = _draft.value.copy(note = note)
    }

    fun addIncomeSplit() {
        val current = _draft.value.incomeSplits
        _draft.value = _draft.value.copy(
            incomeSplits = current + IncomeSplitDraft(id = idGenerator(), kind = IncomeSplitKind.UNALLOCATED),
        )
        _errorMessage.value = null
    }

    fun updateIncomeSplitKind(splitId: String, kind: IncomeSplitKind) {
        val updated = _draft.value.incomeSplits.map { split ->
            if (split.id == splitId) {
                split.copy(
                    kind = kind,
                    budgetId = if (kind == IncomeSplitKind.BUDGET) split.budgetId else null,
                )
            } else {
                split
            }
        }
        _draft.value = _draft.value.copy(incomeSplits = updated)
        _errorMessage.value = null
    }

    fun updateIncomeSplitBudget(splitId: String, budgetId: String?) {
        val updated = _draft.value.incomeSplits.map { split ->
            if (split.id == splitId) split.copy(budgetId = budgetId) else split
        }
        _draft.value = _draft.value.copy(incomeSplits = updated)
        _errorMessage.value = null
    }

    fun updateIncomeSplitAmount(splitId: String, amountText: String) {
        val updated = _draft.value.incomeSplits.map { split ->
            if (split.id == splitId) split.copy(amountText = amountText) else split
        }
        _draft.value = _draft.value.copy(incomeSplits = updated)
        _errorMessage.value = null
    }

    fun removeIncomeSplit(splitId: String) {
        val updated = _draft.value.incomeSplits.filterNot { it.id == splitId }
        _draft.value = _draft.value.copy(incomeSplits = updated)
        _errorMessage.value = null
    }

    fun selectOriginalExpense(expenseId: String) {
        _draft.value = _draft.value.copy(originalExpenseId = expenseId.ifBlank { null })
        _errorMessage.value = null
    }

    suspend fun save() {
        if (_isSaving.value) return
        _errorMessage.value = null
        val parsedDate = LedgerDate.parseIsoOrNull(_dateText.value)
        if (parsedDate == null || parsedDate.iso8601 != _dateText.value) {
            _errorMessage.value = "请输入有效日期，如 2026-09-22"
            return
        }
        val currentDraft = _draft.value
        val id = commandId ?: "txn-${idGenerator()}".also { commandId = it }
        val command = try {
            val selections = selectedRecoveries()
            currentDraft
                .copy(settlementRecoverySelections = selections)
                .buildCommand(id = id, recordedAt = clock.now())
        } catch (t: Throwable) {
            _errorMessage.value = LedgerUserError.from(t).message
            return
        }

        val generation = session.generation.value
        _isSaving.value = true
        try {
            val prepared = writer.prepare(command = command, idempotencyKey = id)
            if (!isCurrent(generation)) return
            preparedPlan = prepared
            if (prepared.plan.requiresUserConfirmation) {
                _pendingConfirmation.value = confirmationFor(prepared)
                return
            }
            commitPrepared(prepared = prepared, confirmation = UserConfirmation.NOT_CONFIRMED, generation = generation)
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (!isCurrent(generation)) return
            handleError(t)
        } finally {
            if (generation == session.generation.value) {
                _isSaving.value = false
            }
        }
    }

    suspend fun confirmOverdraft() {
        if (_isSaving.value) return
        val plan = preparedPlan ?: return
        _pendingConfirmation.value = null
        val generation = session.generation.value
        _isSaving.value = true
        try {
            commitPrepared(prepared = plan, confirmation = UserConfirmation.CONFIRMED, generation = generation)
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (!isCurrent(generation)) return
            if (t is LedgerCoordinatorError.StalePlan && staleRetryCount < 1) {
                staleRetryCount += 1
                try {
                    val refreshed = writer.prepare(command = plan.plan.command, idempotencyKey = plan.idempotencyKey)
                    if (!isCurrent(generation)) return
                    preparedPlan = refreshed
                    if (refreshed.plan.requiresUserConfirmation) {
                        _pendingConfirmation.value = confirmationFor(refreshed)
                    } else {
                        commitPrepared(
                            prepared = refreshed,
                            confirmation = UserConfirmation.NOT_CONFIRMED,
                            generation = generation,
                        )
                    }
                } catch (retryError: Throwable) {
                    if (retryError is CancellationException) throw retryError
                    if (!isCurrent(generation)) return
                    handleError(retryError)
                }
            } else {
                handleError(t)
            }
        } finally {
            if (generation == session.generation.value) {
                _isSaving.value = false
            }
        }
    }

    fun cancelOverdraft() {
        _pendingConfirmation.value = null
        preparedPlan = null
    }

    fun resetForLock() {
        loadToken += 1
        _optionsState.value = ViewState.Locked
        _draft.value = _draft.value.cleared(clock.now())
        _dateText.value = LedgerDate.fromInstant(clock.now()).iso8601
        _isSaving.value = false
        resetFlowState()
    }

    private suspend fun commitPrepared(
        prepared: PreparedChange,
        confirmation: UserConfirmation,
        generation: Int,
    ) {
        writer.commit(prepared = prepared, confirmation = confirmation)
        if (!isCurrent(generation)) return
        val recurring = pendingRecurring
        preparedPlan = null
        commandId = null
        pendingRecurring = null
        staleRetryCount = 0
        _pendingConfirmation.value = null
        _errorMessage.value = null
        if (recurring != null) {
            onRecurringConfirmed(recurring.ruleId, recurring.dueDate, recurring.occurrenceId)
        }
        onSaved()
        _savedSequence.value += 1L
    }

    private fun handleError(t: Throwable) {
        _errorMessage.value = LedgerUserError.from(t).message
    }

    private fun confirmationFor(prepared: PreparedChange): QuickEntryConfirmation {
        val overdraftTotal = Money.sum(prepared.plan.overdraftWarnings.map { it.overdraft })
        return QuickEntryConfirmation(
            overdraftTotal = overdraftTotal,
            warnings = prepared.plan.overdraftWarnings,
        )
    }

    private fun isCurrent(generation: Int): Boolean =
        generation == session.generation.value && !session.isLocked.value

    private fun selectedRecoveries(): List<SettlementRecoverySelection> {
        val selectedBudgetIds = _draft.value.budgetIds.toSet()
        val result = ArrayList<SettlementRecoverySelection>()
        for (preview in _settlementPreviews.value) {
            if (preview.budgetId !in selectedBudgetIds) continue
            val candidates = preview.sameSourceCandidates + preview.alternativeSources
            for (source in candidates) {
                val text = (_recoveryAmounts.value[recoveryKey(source)] ?: "").trim()
                if (text.isEmpty()) continue
                val amount = Money.parseDecimalOrNull(text)
                if (amount == null || !amount.isPositive || amount > source.available) {
                    throw DraftValidationError.InvalidAmount(text)
                }
                result.add(
                    SettlementRecoverySelection(
                        settlementId = source.settlementId,
                        rootLotId = source.rootLotId,
                        poolId = source.poolId,
                        lotId = source.lotId,
                        amount = amount,
                        isAlternative = source.isAlternative,
                    ),
                )
            }
        }
        return result
    }

    private fun resetFlowState() {
        preparedPlan = null
        commandId = null
        pendingRecurring = null
        _pendingConfirmation.value = null
        _errorMessage.value = null
        staleRetryCount = 0
        _settlementPreviews.value = emptyList()
        _recoveryAmounts.value = emptyMap()
        _recoveryPoolNames.value = emptyMap()
    }

    private fun mergeDateWithInstantTime(date: LedgerDate, base: Instant): Instant {
        val baseZoneTime = base.atZone(com.abacus.core.domain.LedgerTimeZone.ID)
        val localTime = baseZoneTime.toLocalTime()
        return date.toJavaLocalDate().atTime(localTime).atZone(com.abacus.core.domain.LedgerTimeZone.ID).toInstant()
    }
}
