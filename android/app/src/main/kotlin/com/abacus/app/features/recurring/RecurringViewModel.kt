package com.abacus.app.features.recurring

import com.abacus.app.composition.LedgerSession
import com.abacus.core.application.LedgerClock
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerQuerying
import com.abacus.core.application.LedgerUserError
import com.abacus.core.application.QuickEntryDraft
import com.abacus.core.application.QuickEntryOptions
import com.abacus.core.application.RecurringCadence
import com.abacus.core.application.RecurringManaging
import com.abacus.core.application.RecurringOccurrence
import com.abacus.core.application.RecurringPostingMode
import com.abacus.core.application.RecurringTemplate
import com.abacus.core.application.ViewState
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class RecurringFormState(
    val editingRule: RecurringTemplate? = null,
    val name: String = "",
    val amountText: String = "",
    val cadence: RecurringCadence = RecurringCadence.MONTHLY,
    val postingMode: RecurringPostingMode = RecurringPostingMode.AUTOMATIC,
    val startDateText: String = "",
    val categoryId: String? = null,
    val budgetIds: List<String> = emptyList(),
    val note: String = "",
)

data class RecurringScreenData(
    val rules: List<RecurringTemplate>,
    val pending: List<RecurringOccurrence>,
    val options: QuickEntryOptions,
    val failures: Map<String, String>,
)

class RecurringViewModel(
    private val serviceProvider: () -> RecurringManaging?,
    private val queries: LedgerQuerying,
    private val session: LedgerSession,
    private val clock: LedgerClock,
    private val onSaved: suspend () -> Unit,
    private val initialFailuresProvider: () -> Map<String, String> = { emptyMap() },
    private val idGenerator: () -> String = { UUID.randomUUID().toString() },
) {
    private val _state = MutableStateFlow<ViewState<RecurringScreenData>>(
        if (session.isLocked.value) ViewState.Locked else ViewState.Loading,
    )
    val state: StateFlow<ViewState<RecurringScreenData>> = _state.asStateFlow()

    private val _form = MutableStateFlow(defaultForm())
    val form: StateFlow<RecurringFormState> = _form.asStateFlow()

    private val _busy = MutableStateFlow(false)
    val busy: StateFlow<Boolean> = _busy.asStateFlow()

    private val _statusMessage = MutableStateFlow<String?>(null)
    val statusMessage: StateFlow<String?> = _statusMessage.asStateFlow()

    private val _errorMessage = MutableStateFlow<String?>(null)
    val errorMessage: StateFlow<String?> = _errorMessage.asStateFlow()

    private var loadToken = 0

    init {
        session.registerLockCleanup {
            loadToken += 1
            _state.value = ViewState.Locked
            _form.value = defaultForm()
            _busy.value = false
            _statusMessage.value = null
            _errorMessage.value = null
        }
    }

    suspend fun load(processDueNow: Boolean = true) {
        if (session.isLocked.value) {
            _state.value = ViewState.Locked
            return
        }
        val service = serviceProvider()
        if (service == null) {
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
            val now = clock.now()
            val processed = if (processDueNow) service.processDue(now) else null
            val loadedRules = service.rulesIncludingPaused()
            val loadedPending = service.pending()
            val loadedOptions = queries.quickEntryOptions()
            if (token != loadToken || generation != session.generation.value || session.isLocked.value) return
            val failures = processed?.failures ?: initialFailuresProvider()
            _state.value = ViewState.Content(
                RecurringScreenData(
                    rules = loadedRules,
                    pending = loadedPending,
                    options = loadedOptions,
                    failures = failures,
                ),
            )
            if (processed != null && processed.transactionIds.isNotEmpty()) {
                onSaved()
            }
        } catch (c: CancellationException) {
            throw c
        } catch (t: Throwable) {
            if (token != loadToken || generation != session.generation.value || session.isLocked.value) return
            _state.value = if (t is LedgerCoordinatorError.DatabaseLocked) {
                ViewState.Locked
            } else {
                ViewState.Error(LedgerUserError.from(t))
            }
        }
    }

    fun updateName(name: String) {
        _form.value = _form.value.copy(name = name)
        _errorMessage.value = null
    }

    fun updateAmount(amountText: String) {
        _form.value = _form.value.copy(amountText = amountText)
        _errorMessage.value = null
    }

    fun selectCadence(cadence: RecurringCadence) {
        _form.value = _form.value.copy(cadence = cadence)
    }

    fun selectPostingMode(mode: RecurringPostingMode) {
        _form.value = _form.value.copy(postingMode = mode)
    }

    fun updateStartDateText(text: String) {
        _form.value = _form.value.copy(startDateText = text)
        _errorMessage.value = null
    }

    fun selectCategory(categoryId: String?) {
        _form.value = _form.value.copy(categoryId = categoryId)
    }

    fun toggleBudget(budgetId: String) {
        val current = _form.value.budgetIds
        val updated = if (budgetId in current) current - budgetId else current + budgetId
        _form.value = _form.value.copy(budgetIds = updated)
    }

    fun updateNote(note: String) {
        _form.value = _form.value.copy(note = note)
    }

    fun edit(rule: RecurringTemplate) {
        _form.value = RecurringFormState(
            editingRule = rule,
            name = rule.name,
            amountText = rule.amount.decimalString,
            cadence = rule.cadence,
            postingMode = rule.postingMode,
            startDateText = rule.startDate.iso8601,
            categoryId = rule.categoryId,
            budgetIds = rule.budgetIds,
            note = rule.note,
        )
        _statusMessage.value = null
        _errorMessage.value = null
    }

    fun clearForm() {
        _form.value = defaultForm()
        _errorMessage.value = null
    }

    suspend fun saveRule() {
        if (_busy.value || session.isLocked.value) return
        val service = serviceProvider() ?: return
        val current = _form.value
        val trimmedName = current.name.trim()
        if (trimmedName.isEmpty()) {
            _errorMessage.value = "请输入周期支出名称"
            return
        }
        val money = Money.parseDecimalOrNull(current.amountText.trim())
        if (money == null || !money.isPositive) {
            _errorMessage.value = "请输入大于 0 的有效金额"
            return
        }
        val startDate = LedgerDate.parseIsoOrNull(current.startDateText.trim())
            ?.takeIf { it.iso8601 == current.startDateText.trim() }
        if (startDate == null) {
            _errorMessage.value = "请输入有效日期，如 2026-10-10"
            return
        }

        val options = _state.value.contentOrNull?.options
        val categoryName = current.categoryId?.let { id ->
            options?.categories?.firstOrNull { it.id == id }?.name ?: current.editingRule?.categoryName
        }
        val rule = RecurringTemplate(
            id = current.editingRule?.id ?: "rec-${idGenerator()}",
            name = trimmedName,
            amount = money,
            cadence = current.cadence,
            startDate = startDate,
            categoryId = current.categoryId,
            categoryName = categoryName,
            budgetIds = current.budgetIds.sorted(),
            note = current.note.trim(),
            enabled = current.editingRule?.enabled ?: true,
            postingMode = current.postingMode,
        )

        val generation = session.generation.value
        _busy.value = true
        _errorMessage.value = null
        _statusMessage.value = null
        try {
            service.save(rule, clock.now())
            if (generation != session.generation.value || session.isLocked.value) return
            clearForm()
            load(processDueNow = true)
            onSaved()
            _statusMessage.value = "周期支出已保存"
        } catch (c: CancellationException) {
            throw c
        } catch (t: Throwable) {
            if (generation != session.generation.value || session.isLocked.value) return
            _errorMessage.value = LedgerUserError.from(t).message
        } finally {
            if (generation == session.generation.value) _busy.value = false
        }
    }

    suspend fun toggleEnabled(rule: RecurringTemplate) {
        if (_busy.value || session.isLocked.value) return
        val service = serviceProvider() ?: return
        val generation = session.generation.value
        _busy.value = true
        _errorMessage.value = null
        _statusMessage.value = null
        try {
            val updated = rule.copy(enabled = !rule.enabled)
            service.save(updated, clock.now())
            if (generation != session.generation.value || session.isLocked.value) return
            if (_form.value.editingRule?.id == rule.id) {
                _form.value = _form.value.copy(editingRule = updated)
            }
            load(processDueNow = true)
            onSaved()
            _statusMessage.value = if (updated.enabled) "已启用「${updated.name}」" else "已暂停「${updated.name}」"
        } catch (c: CancellationException) {
            throw c
        } catch (t: Throwable) {
            if (generation != session.generation.value || session.isLocked.value) return
            _errorMessage.value = LedgerUserError.from(t).message
        } finally {
            if (generation == session.generation.value) _busy.value = false
        }
    }

    suspend fun deleteRule(ruleId: String) {
        if (_busy.value || session.isLocked.value) return
        val service = serviceProvider() ?: return
        val generation = session.generation.value
        _busy.value = true
        _errorMessage.value = null
        _statusMessage.value = null
        try {
            service.delete(ruleId)
            if (generation != session.generation.value || session.isLocked.value) return
            if (_form.value.editingRule?.id == ruleId) {
                clearForm()
            }
            load(processDueNow = false)
            onSaved()
            _statusMessage.value = "周期支出已移除"
        } catch (c: CancellationException) {
            throw c
        } catch (t: Throwable) {
            if (generation != session.generation.value || session.isLocked.value) return
            _errorMessage.value = LedgerUserError.from(t).message
        } finally {
            if (generation == session.generation.value) _busy.value = false
        }
    }

    suspend fun buildDraftForOccurrence(occurrence: RecurringOccurrence): QuickEntryDraft? {
        if (session.isLocked.value) return null
        val service = serviceProvider() ?: return null
        return try {
            service.draft(occurrence.ruleId, occurrence.dueDate)
        } catch (c: CancellationException) {
            throw c
        } catch (t: Throwable) {
            _errorMessage.value = LedgerUserError.from(t).message
            null
        }
    }

    private fun defaultForm(): RecurringFormState =
        RecurringFormState(
            startDateText = LedgerDate.fromInstant(clock.now()).iso8601,
        )
}
