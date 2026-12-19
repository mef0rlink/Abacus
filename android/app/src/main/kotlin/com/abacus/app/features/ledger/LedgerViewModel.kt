package com.abacus.app.features.ledger

import com.abacus.app.composition.LedgerSession
import com.abacus.core.application.BudgetProgress
import com.abacus.core.application.CategoryRow
import com.abacus.core.application.FilteredLedgerPage
import com.abacus.core.application.HistoryActionContext
import com.abacus.core.application.IncomeSplitDraft
import com.abacus.core.application.IncomeSplitKind
import com.abacus.core.application.LedgerClock
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerEntryRow
import com.abacus.core.application.LedgerHistoryQuerying
import com.abacus.core.application.LedgerPoolIds
import com.abacus.core.application.LedgerQuerying
import com.abacus.core.application.LedgerUserError
import com.abacus.core.application.LedgerWriting
import com.abacus.core.application.PreparedChange
import com.abacus.core.application.UserConfirmation
import com.abacus.core.application.ViewState
import com.abacus.core.domain.CategorySnapshot
import com.abacus.core.domain.DeleteExpenseCommand
import com.abacus.core.domain.DeleteTransactionCommand
import com.abacus.core.domain.EditExpenseCommand
import com.abacus.core.domain.EditTransactionCommand
import com.abacus.core.domain.IncomeAllocationTarget
import com.abacus.core.domain.IncomeRecoverySelection
import com.abacus.core.domain.IncomeSourceCandidate
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerDateRange
import com.abacus.core.domain.LedgerEntryFilter
import com.abacus.core.domain.LedgerInputViolation
import com.abacus.core.domain.LedgerTimeZone
import com.abacus.core.domain.Money
import com.abacus.core.domain.SettlementRecoverySelection
import com.abacus.core.domain.SettlementSourceCandidate
import com.abacus.core.domain.TransactionType
import com.abacus.core.domain.TrashMember
import java.time.Instant
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class LedgerFilterUiState(
    val keyword: String = "",
    val type: TransactionType? = null,
    val startDateText: String = "",
    val endDateText: String = "",
    val category: LedgerEntryFilter.Category = LedgerEntryFilter.Category.All,
    val budgetId: String? = null,
) {
    val hasActiveFilter: Boolean
        get() = keyword.isNotBlank() ||
            type != null ||
            startDateText.isNotBlank() ||
            endDateText.isNotBlank() ||
            category != LedgerEntryFilter.Category.All ||
            budgetId != null
}

data class LedgerEditSession(
    val entry: LedgerEntryRow,
    val context: HistoryActionContext,
    val amountText: String,
    val dateText: String,
    val categoryId: String?,
    val categoryName: String?,
    val note: String,
    val selectedBudgetIds: List<String>,
    val incomeSplits: List<IncomeSplitDraft>,
    val settlementAmounts: Map<String, String> = emptyMap(),
    val incomeAmounts: Map<String, String> = emptyMap(),
)

data class LedgerDeletePreview(
    val entry: LedgerEntryRow,
    val context: HistoryActionContext,
    val prepared: PreparedChange?,
    val postingCount: Int,
    val overdraftTotal: Money,
    val requiresManualRecovery: Boolean,
    val infoMessage: String?,
    val settlementAmounts: Map<String, String> = emptyMap(),
    val incomeAmounts: Map<String, String> = emptyMap(),
)

data class LedgerOverdraftConfirmation(
    val title: String,
    val overdraftTotal: Money,
)

class LedgerViewModel(
    private val queries: LedgerQuerying,
    private val historyQueries: LedgerHistoryQuerying,
    private val writer: LedgerWriting,
    private val session: LedgerSession,
    private val clock: LedgerClock,
    private val onSaved: suspend () -> Unit,
    private val idGenerator: () -> String = { UUID.randomUUID().toString() },
) {
    private val _state = MutableStateFlow<ViewState<FilteredLedgerPage>>(
        if (session.isLocked.value) ViewState.Locked else ViewState.Loading,
    )
    val state: StateFlow<ViewState<FilteredLedgerPage>> = _state.asStateFlow()

    private val _filterUi = MutableStateFlow(LedgerFilterUiState())
    val filterUi: StateFlow<LedgerFilterUiState> = _filterUi.asStateFlow()

    private val _filterCategories = MutableStateFlow<List<CategoryRow>>(emptyList())
    val filterCategories: StateFlow<List<CategoryRow>> = _filterCategories.asStateFlow()

    private val _filterBudgets = MutableStateFlow<List<BudgetProgress>>(emptyList())
    val filterBudgets: StateFlow<List<BudgetProgress>> = _filterBudgets.asStateFlow()

    private val _editSession = MutableStateFlow<LedgerEditSession?>(null)
    val editSession: StateFlow<LedgerEditSession?> = _editSession.asStateFlow()

    private val _deletePreview = MutableStateFlow<LedgerDeletePreview?>(null)
    val deletePreview: StateFlow<LedgerDeletePreview?> = _deletePreview.asStateFlow()

    private val _pendingConfirmation = MutableStateFlow<LedgerOverdraftConfirmation?>(null)
    val pendingConfirmation: StateFlow<LedgerOverdraftConfirmation?> = _pendingConfirmation.asStateFlow()

    private val _isSaving = MutableStateFlow(false)
    val isSaving: StateFlow<Boolean> = _isSaving.asStateFlow()

    private val _errorMessage = MutableStateFlow<String?>(null)
    val errorMessage: StateFlow<String?> = _errorMessage.asStateFlow()

    private var preparedPendingConfirm: PreparedChange? = null
    private var loadToken = 0

    init {
        session.registerLockCleanup { resetForLock() }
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
        val filter = buildDomainFilterOrNull()
        if (filter == null) {
            return
        }
        try {
            val page = historyQueries.filteredLedgerPage(filter)
            val categories = queries.categoryRows().filter { !it.isDeleted }
            val budgets = queries.budgetSummaries()
            if (token != loadToken || generation != session.generation.value || session.isLocked.value) return
            _filterCategories.value = categories
            _filterBudgets.value = budgets
            _state.value = if (page.entries.isEmpty() && !_filterUi.value.hasActiveFilter) {
                ViewState.Empty
            } else {
                ViewState.Content(page)
            }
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

    fun updateKeyword(keyword: String) {
        _filterUi.value = _filterUi.value.copy(keyword = keyword)
    }

    fun updateStartDate(text: String) {
        _filterUi.value = _filterUi.value.copy(startDateText = text)
        _errorMessage.value = null
    }

    fun updateEndDate(text: String) {
        _filterUi.value = _filterUi.value.copy(endDateText = text)
        _errorMessage.value = null
    }

    fun selectType(type: TransactionType?) {
        _filterUi.value = _filterUi.value.copy(type = type)
    }

    fun selectFilterCategory(category: LedgerEntryFilter.Category) {
        _filterUi.value = _filterUi.value.copy(category = category)
    }

    fun selectFilterBudget(budgetId: String?) {
        _filterUi.value = _filterUi.value.copy(budgetId = budgetId)
    }

    suspend fun applyFilter() {
        _errorMessage.value = null
        load()
    }

    suspend fun resetFilter() {
        _errorMessage.value = null
        _filterUi.value = LedgerFilterUiState()
        load()
    }

    suspend fun startEdit(entry: LedgerEntryRow) {
        if (session.isLocked.value) return
        _errorMessage.value = null
        val generation = session.generation.value
        try {
            val ctx = historyQueries.historyContext(TrashMember(TrashMember.Kind.TRANSACTION, entry.id))
            if (!isCurrent(generation)) return
            val txn = ctx.transaction ?: return
            val splits = if (txn.type == TransactionType.INCOME) {
                ctx.incomeAllocations.map { alloc ->
                    val kind = when {
                        alloc.poolId == LedgerPoolIds.SAVINGS -> IncomeSplitKind.SAVINGS
                        alloc.poolId == LedgerPoolIds.UNALLOCATED -> IncomeSplitKind.UNALLOCATED
                        else -> IncomeSplitKind.BUDGET
                    }
                    val budgetId = if (kind == IncomeSplitKind.BUDGET) {
                        alloc.poolId.removePrefix("budget:")
                    } else {
                        null
                    }
                    IncomeSplitDraft(
                        id = idGenerator(),
                        kind = kind,
                        budgetId = budgetId,
                        amountText = alloc.amount.decimalString,
                    )
                }.ifEmpty {
                    listOf(IncomeSplitDraft(id = idGenerator(), kind = IncomeSplitKind.UNALLOCATED, amountText = txn.amount.decimalString))
                }
            } else {
                emptyList()
            }
            _editSession.value = LedgerEditSession(
                entry = entry,
                context = ctx,
                amountText = txn.amount.decimalString,
                dateText = txn.accountingDate.iso8601,
                categoryId = txn.category.categoryId,
                categoryName = txn.category.name,
                note = txn.note.orEmpty(),
                selectedBudgetIds = ctx.linkedBudgetIds,
                incomeSplits = splits,
            )
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (!isCurrent(generation)) return
            _errorMessage.value = LedgerUserError.from(t).message
        }
    }

    fun updateEditAmount(text: String) {
        _editSession.value = _editSession.value?.copy(amountText = text)
        _errorMessage.value = null
    }

    fun updateEditDate(text: String) {
        _editSession.value = _editSession.value?.copy(dateText = text)
        _errorMessage.value = null
    }

    fun selectEditCategory(categoryId: String?, categoryName: String?) {
        _editSession.value = _editSession.value?.copy(categoryId = categoryId, categoryName = categoryName)
    }

    fun updateEditNote(text: String) {
        _editSession.value = _editSession.value?.copy(note = text)
    }

    fun toggleEditBudget(budgetId: String) {
        val current = _editSession.value ?: return
        val updated = if (budgetId in current.selectedBudgetIds) {
            current.selectedBudgetIds - budgetId
        } else {
            current.selectedBudgetIds + budgetId
        }
        _editSession.value = current.copy(selectedBudgetIds = updated)
    }

    fun addEditIncomeSplit() {
        val current = _editSession.value ?: return
        _editSession.value = current.copy(
            incomeSplits = current.incomeSplits + IncomeSplitDraft(id = idGenerator(), kind = IncomeSplitKind.UNALLOCATED),
        )
    }

    fun updateEditIncomeSplitKind(splitId: String, kind: IncomeSplitKind) {
        val current = _editSession.value ?: return
        _editSession.value = current.copy(
            incomeSplits = current.incomeSplits.map {
                if (it.id == splitId) {
                    it.copy(kind = kind, budgetId = if (kind == IncomeSplitKind.BUDGET) it.budgetId else null)
                } else {
                    it
                }
            },
        )
    }

    fun updateEditIncomeSplitBudget(splitId: String, budgetId: String?) {
        val current = _editSession.value ?: return
        _editSession.value = current.copy(
            incomeSplits = current.incomeSplits.map { if (it.id == splitId) it.copy(budgetId = budgetId) else it },
        )
    }

    fun updateEditIncomeSplitAmount(splitId: String, text: String) {
        val current = _editSession.value ?: return
        _editSession.value = current.copy(
            incomeSplits = current.incomeSplits.map { if (it.id == splitId) it.copy(amountText = text) else it },
        )
    }

    fun removeEditIncomeSplit(splitId: String) {
        val current = _editSession.value ?: return
        _editSession.value = current.copy(incomeSplits = current.incomeSplits.filterNot { it.id == splitId })
    }

    fun updateEditSettlementAmount(source: SettlementSourceCandidate, text: String) {
        val current = _editSession.value ?: return
        val updated = current.settlementAmounts.toMutableMap()
        updated[settlementKey(source)] = text
        _editSession.value = current.copy(settlementAmounts = updated)
        _errorMessage.value = null
    }

    fun updateEditIncomeRecoveryAmount(source: IncomeSourceCandidate, text: String) {
        val current = _editSession.value ?: return
        val updated = current.incomeAmounts.toMutableMap()
        updated[source.id] = text
        _editSession.value = current.copy(incomeAmounts = updated)
        _errorMessage.value = null
    }

    fun dismissEdit() {
        _editSession.value = null
        _errorMessage.value = null
    }

    suspend fun saveEdit(): Boolean {
        val sessionState = _editSession.value ?: return false
        if (_isSaving.value) return false
        _errorMessage.value = null
        val amount = Money.parseDecimalOrNull(sessionState.amountText)
        if (amount == null || !amount.isPositive) {
            _errorMessage.value = "请输入大于 0 的有效金额"
            return false
        }
        val date = LedgerDate.parseIsoOrNull(sessionState.dateText.trim())
        if (date == null || date.iso8601 != sessionState.dateText.trim()) {
            _errorMessage.value = "请输入有效日期（YYYY-MM-DD）"
            return false
        }
        val originalTxn = sessionState.context.transaction ?: return false
        val occurredAt = mergeDateWithInstantTime(date, originalTxn.occurredAt)
        val now = clock.now()
        val category = if (sessionState.categoryId == null) {
            CategorySnapshot.UNCATEGORIZED
        } else {
            CategorySnapshot(categoryId = sessionState.categoryId, name = sessionState.categoryName)
        }
        val note = sessionState.note.trim().takeIf { it.isNotEmpty() }

        val settlementSelections = try {
            parseSettlementSelections(
                previews = sessionState.context.settlementPreviews,
                amounts = sessionState.settlementAmounts,
            )
        } catch (t: Throwable) {
            _errorMessage.value = LedgerUserError.from(t).message
            return false
        }
        val incomeSelections = try {
            parseIncomeSelections(
                sources = sessionState.context.incomeSources,
                amounts = sessionState.incomeAmounts,
            )
        } catch (t: Throwable) {
            _errorMessage.value = LedgerUserError.from(t).message
            return false
        }

        val id = "edit-${idGenerator()}"
        val command: LedgerCommand = when (sessionState.entry.type) {
            TransactionType.EXPENSE -> LedgerCommand.EditExpense(
                EditExpenseCommand(
                    id = id,
                    expenseId = sessionState.entry.id,
                    amount = amount,
                    occurredAt = occurredAt,
                    recordedAt = now,
                    category = category,
                    budgetIds = sessionState.selectedBudgetIds,
                    note = note,
                    settlementRecoverySelections = settlementSelections,
                ),
            )
            TransactionType.INCOME -> {
                if (sessionState.incomeSplits.isEmpty()) {
                    _errorMessage.value = "请为收入至少添加一项分配"
                    return false
                }
                val allocations = ArrayList<IncomeAllocationTarget>(sessionState.incomeSplits.size)
                var splitSum = Money.ZERO
                for (split in sessionState.incomeSplits) {
                    val splitAmt = split.parsedAmount
                    if (splitAmt == null || !splitAmt.isPositive) {
                        _errorMessage.value = "分配金额格式不正确"
                        return false
                    }
                    val poolId = try {
                        split.resolvedPoolId()
                    } catch (t: Throwable) {
                        _errorMessage.value = LedgerUserError.from(t).message
                        return false
                    }
                    allocations.add(IncomeAllocationTarget(poolId = poolId, amount = splitAmt))
                    splitSum = splitSum.plusExact(splitAmt)
                }
                if (splitSum != amount) {
                    _errorMessage.value = "各分配之和 ¥${splitSum.decimalString} 必须等于收入总额 ¥${amount.decimalString}"
                    return false
                }
                LedgerCommand.EditTransaction(
                    EditTransactionCommand(
                        id = id,
                        transactionId = sessionState.entry.id,
                        amount = amount,
                        occurredAt = occurredAt,
                        recordedAt = now,
                        category = category,
                        note = note,
                        incomeAllocations = allocations,
                        incomeRecoverySelections = incomeSelections,
                        settlementRecoverySelections = settlementSelections,
                    ),
                )
            }
            TransactionType.REFUND -> LedgerCommand.EditTransaction(
                EditTransactionCommand(
                    id = id,
                    transactionId = sessionState.entry.id,
                    amount = amount,
                    occurredAt = occurredAt,
                    recordedAt = now,
                    category = category,
                    note = note,
                    settlementRecoverySelections = settlementSelections,
                ),
            )
        }

        val generation = session.generation.value
        _isSaving.value = true
        return try {
            val prepared = writer.prepare(command = command, idempotencyKey = id)
            if (!isCurrent(generation)) return false
            if (prepared.plan.requiresUserConfirmation) {
                preparedPendingConfirm = prepared
                _pendingConfirmation.value = LedgerOverdraftConfirmation(
                    title = "编辑将导致超支",
                    overdraftTotal = Money.sum(prepared.plan.overdraftWarnings.map { it.overdraft }),
                )
                false
            } else {
                writer.commit(prepared = prepared, confirmation = UserConfirmation.NOT_CONFIRMED)
                if (!isCurrent(generation)) return false
                _errorMessage.value = null
                onSaved()
                if (!isCurrent(generation)) return false
                _editSession.value = null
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

    suspend fun startDelete(entry: LedgerEntryRow) {
        if (session.isLocked.value || _isSaving.value) return
        _errorMessage.value = null
        val generation = session.generation.value
        _isSaving.value = true
        try {
            val ctx = historyQueries.historyContext(TrashMember(TrashMember.Kind.TRANSACTION, entry.id))
            if (!isCurrent(generation)) return
            val initial = LedgerDeletePreview(
                entry = entry,
                context = ctx,
                prepared = null,
                postingCount = 0,
                overdraftTotal = Money.ZERO,
                requiresManualRecovery = false,
                infoMessage = null,
            )
            prepareDeletePreview(initial, generation)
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

    fun updateDeleteSettlementAmount(source: SettlementSourceCandidate, text: String) {
        val current = _deletePreview.value ?: return
        val updated = current.settlementAmounts.toMutableMap()
        updated[settlementKey(source)] = text
        _deletePreview.value = current.copy(settlementAmounts = updated)
        _errorMessage.value = null
    }

    fun updateDeleteIncomeAmount(source: IncomeSourceCandidate, text: String) {
        val current = _deletePreview.value ?: return
        val updated = current.incomeAmounts.toMutableMap()
        updated[source.id] = text
        _deletePreview.value = current.copy(incomeAmounts = updated)
        _errorMessage.value = null
    }

    suspend fun refreshDeletePreview() {
        val current = _deletePreview.value ?: return
        if (_isSaving.value) return
        val generation = session.generation.value
        _isSaving.value = true
        try {
            prepareDeletePreview(current, generation)
        } catch (e: CancellationException) {
            throw e
        } finally {
            if (generation == session.generation.value) {
                _isSaving.value = false
            }
        }
    }

    suspend fun confirmDelete(): Boolean {
        val preview = _deletePreview.value ?: return false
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
            _deletePreview.value = null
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

    fun dismissDelete() {
        _deletePreview.value = null
        _errorMessage.value = null
    }

    suspend fun confirmOverdraft(): Boolean {
        val prepared = preparedPendingConfirm ?: return false
        if (_isSaving.value) return false
        _pendingConfirmation.value = null
        val generation = session.generation.value
        _isSaving.value = true
        return try {
            writer.commit(prepared = prepared, confirmation = UserConfirmation.CONFIRMED)
            if (!isCurrent(generation)) return false
            preparedPendingConfirm = null
            _errorMessage.value = null
            onSaved()
            if (!isCurrent(generation)) return false
            _editSession.value = null
            _deletePreview.value = null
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
        preparedPendingConfirm = null
    }

    fun settlementKey(source: SettlementSourceCandidate): String =
        "${source.settlementId}#${source.lotId}#${source.isAlternative}"

    fun resetForLock() {
        loadToken += 1
        _state.value = ViewState.Locked
        _filterUi.value = LedgerFilterUiState()
        _filterCategories.value = emptyList()
        _filterBudgets.value = emptyList()
        _editSession.value = null
        _deletePreview.value = null
        _pendingConfirmation.value = null
        _isSaving.value = false
        _errorMessage.value = null
        preparedPendingConfirm = null
    }

    private suspend fun prepareDeletePreview(
        draftPreview: LedgerDeletePreview,
        generation: Int,
    ) {
        val settlementSelections = try {
            parseSettlementSelections(
                previews = draftPreview.context.settlementPreviews,
                amounts = draftPreview.settlementAmounts,
            )
        } catch (t: Throwable) {
            _deletePreview.value = draftPreview.copy(
                prepared = null,
                requiresManualRecovery = true,
                infoMessage = LedgerUserError.from(t).message,
            )
            return
        }
        val incomeSelections = try {
            parseIncomeSelections(
                sources = draftPreview.context.incomeSources,
                amounts = draftPreview.incomeAmounts,
            )
        } catch (t: Throwable) {
            _deletePreview.value = draftPreview.copy(
                prepared = null,
                requiresManualRecovery = true,
                infoMessage = LedgerUserError.from(t).message,
            )
            return
        }

        val now = clock.now()
        val id = "delete-txn-${idGenerator()}"
        val command: LedgerCommand = if (draftPreview.entry.type == TransactionType.EXPENSE) {
            LedgerCommand.DeleteExpense(
                DeleteExpenseCommand(
                    id = id,
                    expenseId = draftPreview.entry.id,
                    recordedAt = now,
                ),
            )
        } else {
            LedgerCommand.DeleteTransaction(
                DeleteTransactionCommand(
                    id = id,
                    transactionId = draftPreview.entry.id,
                    recordedAt = now,
                    incomeRecoverySelections = incomeSelections,
                    settlementRecoverySelections = settlementSelections,
                ),
            )
        }
        try {
            val prepared = writer.prepare(command = command, idempotencyKey = id)
            if (!isCurrent(generation)) return
            val overdraftTotal = Money.sum(prepared.plan.overdraftWarnings.map { it.overdraft })
            _deletePreview.value = draftPreview.copy(
                prepared = prepared,
                postingCount = prepared.plan.postings.size,
                overdraftTotal = overdraftTotal,
                requiresManualRecovery = false,
                infoMessage = null,
            )
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (!isCurrent(generation)) return
            val msg = LedgerUserError.from(t).message
            _deletePreview.value = draftPreview.copy(
                prepared = null,
                requiresManualRecovery = true,
                infoMessage = msg,
            )
        }
    }

    private fun buildDomainFilterOrNull(): LedgerEntryFilter? {
        val ui = _filterUi.value
        val start = if (ui.startDateText.isBlank()) {
            null
        } else {
            val parsed = LedgerDate.parseIsoOrNull(ui.startDateText.trim())
            if (parsed == null || parsed.iso8601 != ui.startDateText.trim()) {
                _errorMessage.value = "筛选开始日期格式无效（YYYY-MM-DD）"
                return null
            }
            parsed
        }
        val end = if (ui.endDateText.isBlank()) {
            null
        } else {
            val parsed = LedgerDate.parseIsoOrNull(ui.endDateText.trim())
            if (parsed == null || parsed.iso8601 != ui.endDateText.trim()) {
                _errorMessage.value = "筛选结束日期格式无效（YYYY-MM-DD）"
                return null
            }
            parsed
        }
        val range = if (start != null || end != null) {
            val resolvedStart = start ?: end!!
            val resolvedEnd = end ?: start!!
            if (resolvedStart > resolvedEnd) {
                _errorMessage.value = "筛选结束日期不能早于开始日期"
                return null
            }
            LedgerDateRange(start = resolvedStart, end = resolvedEnd)
        } else {
            null
        }
        return LedgerEntryFilter(
            range = range,
            type = ui.type,
            category = ui.category,
            budgetId = ui.budgetId,
            noteKeyword = ui.keyword,
        )
    }

    private fun parseSettlementSelections(
        previews: List<com.abacus.core.application.SettlementRecoveryPreview>,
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

    private fun parseIncomeSelections(
        sources: List<IncomeSourceCandidate>,
        amounts: Map<String, String>,
    ): List<IncomeRecoverySelection> {
        val result = ArrayList<IncomeRecoverySelection>()
        for (source in sources) {
            val text = (amounts[source.id] ?: "").trim()
            if (text.isEmpty()) continue
            val parsed = Money.parseDecimalOrNull(text)
            if (parsed == null || !parsed.isPositive || parsed > source.available) {
                throw LedgerInputViolation.AmountNotPositive("income.recovery.amount", Money.ZERO)
            }
            result.add(
                IncomeRecoverySelection(
                    rootLotId = source.rootLotId,
                    poolId = source.poolId,
                    lotId = source.lotId,
                    amount = parsed,
                    isAlternative = source.isAlternative,
                ),
            )
        }
        return result
    }

    private fun mergeDateWithInstantTime(date: LedgerDate, base: Instant): Instant {
        val localTime = base.atZone(LedgerTimeZone.ID).toLocalTime()
        return date.toJavaLocalDate().atTime(localTime).atZone(LedgerTimeZone.ID).toInstant()
    }

    private fun isCurrent(generation: Int): Boolean =
        generation == session.generation.value && !session.isLocked.value
}
