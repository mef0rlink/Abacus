package com.abacus.app.features.budgets

import com.abacus.app.composition.LedgerSession
import com.abacus.core.application.BudgetProgress
import com.abacus.core.application.LedgerClock
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerQuerying
import com.abacus.core.application.LedgerSettlementQuerying
import com.abacus.core.application.LedgerUserError
import com.abacus.core.application.LedgerWriting
import com.abacus.core.application.PreparedChange
import com.abacus.core.application.SettlementRecoveryPreview
import com.abacus.core.application.UserConfirmation
import com.abacus.core.application.ViewState
import com.abacus.core.domain.AdjustBudgetCommand
import com.abacus.core.domain.ArchiveBudgetCommand
import com.abacus.core.domain.CreateBudgetCommand
import com.abacus.core.domain.DeleteBudgetCommand
import com.abacus.core.domain.ExtendBudgetCommand
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerDateRange
import com.abacus.core.domain.LedgerInputViolation
import com.abacus.core.domain.LinkExpenseBudgetCommand
import com.abacus.core.domain.MissingPeriodExpenseCandidate
import com.abacus.core.domain.Money
import com.abacus.core.domain.SettlementRecoverySelection
import com.abacus.core.domain.SettlementSourceCandidate
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class BudgetAdjustmentConfirmation(
    val budgetName: String,
    val overdraftTotal: Money,
)

data class BudgetDeletePreview(
    val budget: BudgetProgress,
    val carriedAmount: Money,
    val postingCount: Int,
    val requiresOverdraftConfirm: Boolean,
    val overdraftTotal: Money,
)

class BudgetsViewModel(
    private val queries: LedgerQuerying,
    private val settlementQueries: LedgerSettlementQuerying,
    private val writer: LedgerWriting,
    private val session: LedgerSession,
    private val clock: LedgerClock,
    private val onSaved: suspend () -> Unit,
    private val idGenerator: () -> String = { UUID.randomUUID().toString() },
) {
    private val _state = MutableStateFlow<ViewState<List<BudgetProgress>>>(
        if (session.isLocked.value) ViewState.Locked else ViewState.Loading,
    )
    val state: StateFlow<ViewState<List<BudgetProgress>>> = _state.asStateFlow()

    private val _isSaving = MutableStateFlow(false)
    val isSaving: StateFlow<Boolean> = _isSaving.asStateFlow()

    private val _errorMessage = MutableStateFlow<String?>(null)
    val errorMessage: StateFlow<String?> = _errorMessage.asStateFlow()

    private val _pendingConfirmation = MutableStateFlow<BudgetAdjustmentConfirmation?>(null)
    val pendingConfirmation: StateFlow<BudgetAdjustmentConfirmation?> = _pendingConfirmation.asStateFlow()

    private val _settlementPreview = MutableStateFlow<SettlementRecoveryPreview?>(null)
    val settlementPreview: StateFlow<SettlementRecoveryPreview?> = _settlementPreview.asStateFlow()

    private val _extensionPoolNames = MutableStateFlow<Map<String, String>>(emptyMap())
    val extensionPoolNames: StateFlow<Map<String, String>> = _extensionPoolNames.asStateFlow()

    private val _settlementSourceAmounts = MutableStateFlow<Map<String, String>>(emptyMap())
    val settlementSourceAmounts: StateFlow<Map<String, String>> = _settlementSourceAmounts.asStateFlow()

    private val _missingBudgetId = MutableStateFlow<String?>(null)
    val missingBudgetId: StateFlow<String?> = _missingBudgetId.asStateFlow()

    private val _missingExpenses = MutableStateFlow<List<MissingPeriodExpenseCandidate>>(emptyList())
    val missingExpenses: StateFlow<List<MissingPeriodExpenseCandidate>> = _missingExpenses.asStateFlow()

    private val _selectedMissingExpenseIds = MutableStateFlow<Set<String>>(emptySet())
    val selectedMissingExpenseIds: StateFlow<Set<String>> = _selectedMissingExpenseIds.asStateFlow()

    private val _pendingDeletePreview = MutableStateFlow<BudgetDeletePreview?>(null)
    val pendingDeletePreview: StateFlow<BudgetDeletePreview?> = _pendingDeletePreview.asStateFlow()

    private var preparedAdjustment: PreparedChange? = null
    private var preparedDelete: PreparedChange? = null
    private var pendingExtendContext: Pair<String, LedgerDateRange>? = null
    private var loadToken = 0

    init {
        session.registerLockCleanup { resetForLock() }
    }

    fun defaultDateRange(): Pair<LedgerDate, LedgerDate> {
        val today = LedgerDate.fromInstant(clock.now())
        return today.startOfMonth() to today.endOfMonth()
    }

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
            val rows = queries.budgetSummaries()
            if (token != loadToken || generation != session.generation.value || session.isLocked.value) return
            _state.value = if (rows.isEmpty()) ViewState.Empty else ViewState.Content(rows)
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

    suspend fun createBudget(
        name: String,
        amountText: String,
        startDateText: String,
        endDateText: String,
    ): Boolean {
        if (_isSaving.value) return false
        _errorMessage.value = null
        val trimmedName = name.trim()
        if (trimmedName.isEmpty()) {
            _errorMessage.value = "请输入预算名称"
            return false
        }
        val amount = Money.parseDecimalOrNull(amountText)
        if (amount == null || !amount.isPositive) {
            _errorMessage.value = "请输入大于 0 的有效金额"
            return false
        }
        val start = LedgerDate.parseIsoOrNull(startDateText.trim())
        val end = LedgerDate.parseIsoOrNull(endDateText.trim())
        if (start == null || end == null) {
            _errorMessage.value = "请输入有效的起止日期（YYYY-MM-DD）"
            return false
        }
        if (start > end) {
            _errorMessage.value = "结束日期不能早于开始日期"
            return false
        }

        val now = clock.now()
        val id = "budget-${idGenerator()}"
        val command = LedgerCommand.CreateBudget(
            CreateBudgetCommand(
                id = id,
                name = trimmedName,
                amount = amount,
                startDate = start,
                endDate = end,
                occurredAt = now,
                recordedAt = now,
            ),
        )
        return executeWrite(command = command, idempotencyKey = "create-$id")
    }

    suspend fun adjustBudget(
        budget: BudgetProgress,
        newName: String,
        newEndDateText: String,
        amountDeltaText: String,
        note: String?,
    ): Boolean {
        if (_isSaving.value) return false
        _errorMessage.value = null
        val trimmedName = newName.trim()
        if (trimmedName.isEmpty()) {
            _errorMessage.value = "预算名称不能为空"
            return false
        }
        val newEnd = LedgerDate.parseIsoOrNull(newEndDateText.trim())
        if (newEnd == null) {
            _errorMessage.value = "请输入有效的结束日期（YYYY-MM-DD）"
            return false
        }
        val deltaTrimmed = amountDeltaText.trim()
        val amountDelta = if (deltaTrimmed.isEmpty()) {
            Money.ZERO
        } else {
            val parsed = Money.parseDecimalOrNull(deltaTrimmed)
            if (parsed == null) {
                _errorMessage.value = "金额变动格式不正确（支持正负数，最多两位小数）"
                return false
            }
            parsed
        }

        val now = clock.now()
        val id = "adj-${idGenerator()}"
        val command = LedgerCommand.AdjustBudget(
            AdjustBudgetCommand(
                id = id,
                budgetId = budget.budgetId,
                newName = trimmedName.takeIf { it != budget.name },
                newEndDate = newEnd.takeIf { it != budget.endDate },
                amountDelta = amountDelta,
                occurredAt = now,
                recordedAt = now,
                note = note?.trim()?.takeIf { it.isNotEmpty() },
            ),
        )
        return executeWrite(command = command, idempotencyKey = id)
    }

    suspend fun archiveBudget(budgetId: String): Boolean {
        if (_isSaving.value) return false
        _errorMessage.value = null
        val now = clock.now()
        val id = "archive-${idGenerator()}"
        val command = LedgerCommand.ArchiveBudget(
            ArchiveBudgetCommand(
                id = id,
                budgetId = budgetId,
                occurredAt = now,
                recordedAt = now,
            ),
        )
        return executeWrite(command = command, idempotencyKey = id)
    }

    suspend fun loadExtensionSources(budgetId: String) {
        if (session.isLocked.value) return
        val generation = session.generation.value
        _settlementPreview.value = null
        _settlementSourceAmounts.value = emptyMap()
        _extensionPoolNames.value = emptyMap()
        try {
            val preview = try {
                settlementQueries.settlementRecoveryPreview(budgetId)
            } catch (_: LedgerInputViolation.UnknownSettlement) {
                null
            }
            val savings = queries.savingsOverview()
            if (!isCurrent(generation)) return
            _settlementPreview.value = preview
            _extensionPoolNames.value = savings.poolNames
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (!isCurrent(generation)) return
            _errorMessage.value = LedgerUserError.from(t).message
        }
    }

    fun sourceKey(source: SettlementSourceCandidate): String =
        "${source.lotId}#${source.isAlternative}"

    fun updateExtensionSourceAmount(source: SettlementSourceCandidate, text: String) {
        val updated = _settlementSourceAmounts.value.toMutableMap()
        updated[sourceKey(source)] = text
        _settlementSourceAmounts.value = updated
        _errorMessage.value = null
    }

    suspend fun extendBudget(
        budget: BudgetProgress,
        newEndDateText: String,
    ): Boolean {
        if (_isSaving.value) return false
        _errorMessage.value = null
        val newEnd = LedgerDate.parseIsoOrNull(newEndDateText.trim())
        if (newEnd == null || newEnd <= budget.endDate) {
            _errorMessage.value = "新的结束日期必须晚于原结束日期"
            return false
        }
        val choices = try {
            extensionSelections()
        } catch (_: Throwable) {
            _errorMessage.value = "来源金额格式不正确，需为正数且不超过可用金额"
            return false
        }

        val now = clock.now()
        val id = "extend-${idGenerator()}"
        val today = LedgerDate.fromInstant(now)
        val missingPeriod = if (today > budget.endDate) {
            val start = budget.endDate.plusDays(1)
            val end = if (today <= newEnd) today else newEnd
            if (start <= end) LedgerDateRange(start = start, end = end) else null
        } else {
            null
        }
        pendingExtendContext = missingPeriod?.let { budget.budgetId to it }
        val command = LedgerCommand.ExtendBudget(
            ExtendBudgetCommand(
                id = id,
                budgetId = budget.budgetId,
                newEndDate = newEnd,
                occurredAt = now,
                recordedAt = now,
                recoverySelections = choices,
            ),
        )
        val committed = executeWrite(command = command, idempotencyKey = id)
        if (!committed) {
            if (_pendingConfirmation.value == null) {
                pendingExtendContext = null
            }
            return false
        }
        _settlementPreview.value = null
        _settlementSourceAmounts.value = emptyMap()
        loadMissingExpensesIfNeeded()
        return true
    }

    fun toggleMissingExpense(expenseId: String) {
        val current = _selectedMissingExpenseIds.value
        _selectedMissingExpenseIds.value = if (expenseId in current) {
            current - expenseId
        } else {
            current + expenseId
        }
    }

    fun dismissMissingExpenses() {
        _missingBudgetId.value = null
        _missingExpenses.value = emptyList()
        _selectedMissingExpenseIds.value = emptySet()
    }

    suspend fun linkSelectedMissingExpenses(budgetId: String): Boolean {
        if (_isSaving.value) return false
        _errorMessage.value = null
        val selectedIds = _selectedMissingExpenseIds.value
        val toLink = _missingExpenses.value.filter { it.expenseId in selectedIds }
        for (expense in toLink) {
            val now = clock.now()
            val id = "backfill-${idGenerator()}"
            val saved = executeWrite(
                command = LedgerCommand.LinkExpenseBudget(
                    LinkExpenseBudgetCommand(
                        id = id,
                        expenseId = expense.expenseId,
                        budgetId = budgetId,
                        occurredAt = now,
                        recordedAt = now,
                    ),
                ),
                idempotencyKey = id,
            )
            if (!saved) {
                return false
            }
            _selectedMissingExpenseIds.value = _selectedMissingExpenseIds.value - expense.expenseId
            _missingExpenses.value = _missingExpenses.value.filterNot { it.expenseId == expense.expenseId }
        }
        if (_missingExpenses.value.isEmpty()) {
            dismissMissingExpenses()
        }
        return true
    }

    suspend fun prepareDeleteBudget(budget: BudgetProgress) {
        if (_isSaving.value || session.isLocked.value) return
        _errorMessage.value = null
        val generation = session.generation.value
        _isSaving.value = true
        try {
            val now = clock.now()
            val id = "delete-budget-${idGenerator()}"
            val prepared = writer.prepare(
                command = LedgerCommand.DeleteBudget(
                    DeleteBudgetCommand(
                        id = id,
                        budgetId = budget.budgetId,
                        recordedAt = now,
                    ),
                ),
                idempotencyKey = id,
            )
            if (!isCurrent(generation)) return
            preparedDelete = prepared
            val overdraftTotal = Money.sum(prepared.plan.overdraftWarnings.map { it.overdraft })
            _pendingDeletePreview.value = BudgetDeletePreview(
                budget = budget,
                carriedAmount = budget.carriedAmount,
                postingCount = prepared.plan.postings.size,
                requiresOverdraftConfirm = prepared.plan.requiresUserConfirmation,
                overdraftTotal = overdraftTotal,
            )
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

    suspend fun confirmDeleteBudget(): Boolean {
        val prepared = preparedDelete ?: return false
        val preview = _pendingDeletePreview.value ?: return false
        if (_isSaving.value) return false
        val generation = session.generation.value
        _isSaving.value = true
        return try {
            val confirmation = if (preview.requiresOverdraftConfirm) {
                UserConfirmation.CONFIRMED
            } else {
                UserConfirmation.NOT_CONFIRMED
            }
            writer.commit(prepared = prepared, confirmation = confirmation)
            if (!isCurrent(generation)) return false
            preparedDelete = null
            _errorMessage.value = null
            onSaved()
            if (!isCurrent(generation)) return false
            _pendingDeletePreview.value = null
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

    fun cancelDeleteBudget() {
        preparedDelete = null
        _pendingDeletePreview.value = null
    }

    private fun extensionSelections(): List<SettlementRecoverySelection> {
        val preview = _settlementPreview.value ?: return emptyList()
        val result = ArrayList<SettlementRecoverySelection>()
        for (source in preview.sameSourceCandidates + preview.alternativeSources) {
            val text = (_settlementSourceAmounts.value[sourceKey(source)] ?: "").trim()
            if (text.isEmpty()) continue
            val amount = Money.parseDecimalOrNull(text)
            if (amount == null || !amount.isPositive || amount > source.available) {
                throw LedgerInputViolation.AmountNotPositive("source.amount", Money.ZERO)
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
        return result
    }

    private suspend fun loadMissingExpensesIfNeeded() {
        val context = pendingExtendContext ?: return
        pendingExtendContext = null
        val (budgetId, period) = context
        val generation = session.generation.value
        try {
            val candidates = settlementQueries.missingPeriodExpenseCandidates(
                budgetId = budgetId,
                period = period,
            )
            if (!isCurrent(generation)) return
            if (candidates.isNotEmpty()) {
                _missingBudgetId.value = budgetId
                _missingExpenses.value = candidates
                _selectedMissingExpenseIds.value = emptySet()
            }
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (!isCurrent(generation)) return
            _errorMessage.value = LedgerUserError.from(t).message
        }
    }

    suspend fun confirmOverdraft(): Boolean {
        val prepared = preparedAdjustment ?: return false
        if (_isSaving.value) return false
        _pendingConfirmation.value = null
        val generation = session.generation.value
        _isSaving.value = true
        return try {
            writer.commit(prepared = prepared, confirmation = UserConfirmation.CONFIRMED)
            if (!isCurrent(generation)) return false
            preparedAdjustment = null
            _settlementPreview.value = null
            _settlementSourceAmounts.value = emptyMap()
            _errorMessage.value = null
            onSaved()
            loadMissingExpensesIfNeeded()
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

    fun cancelOverdraft() {
        _pendingConfirmation.value = null
        preparedAdjustment = null
        pendingExtendContext = null
    }

    fun clearError() {
        _errorMessage.value = null
    }

    fun resetForLock() {
        loadToken += 1
        _state.value = ViewState.Locked
        _isSaving.value = false
        _errorMessage.value = null
        _pendingConfirmation.value = null
        _settlementPreview.value = null
        _extensionPoolNames.value = emptyMap()
        _settlementSourceAmounts.value = emptyMap()
        _missingBudgetId.value = null
        _missingExpenses.value = emptyList()
        _selectedMissingExpenseIds.value = emptySet()
        _pendingDeletePreview.value = null
        preparedAdjustment = null
        preparedDelete = null
        pendingExtendContext = null
    }

    private suspend fun executeWrite(
        command: LedgerCommand,
        idempotencyKey: String,
    ): Boolean {
        val generation = session.generation.value
        _isSaving.value = true
        return try {
            val prepared = writer.prepare(command = command, idempotencyKey = idempotencyKey)
            if (!isCurrent(generation)) return false
            if (prepared.plan.requiresUserConfirmation) {
                preparedAdjustment = prepared
                val warning = prepared.plan.overdraftWarnings.firstOrNull()
                _pendingConfirmation.value = BudgetAdjustmentConfirmation(
                    budgetName = warning?.budgetName ?: "预算",
                    overdraftTotal = Money.sum(prepared.plan.overdraftWarnings.map { it.overdraft }),
                )
                false
            } else {
                writer.commit(prepared = prepared, confirmation = UserConfirmation.NOT_CONFIRMED)
                if (!isCurrent(generation)) return false
                onSaved()
                true
            }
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

    private fun isCurrent(generation: Int): Boolean =
        generation == session.generation.value && !session.isLocked.value
}
