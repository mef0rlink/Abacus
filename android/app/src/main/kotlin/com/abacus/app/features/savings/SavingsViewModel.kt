package com.abacus.app.features.savings

import com.abacus.app.composition.LedgerSession
import com.abacus.core.application.LedgerClock
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerQuerying
import com.abacus.core.application.LedgerUserError
import com.abacus.core.application.LedgerWriting
import com.abacus.core.application.RecoveryOptions
import com.abacus.core.application.SavingsOverview
import com.abacus.core.application.UserConfirmation
import com.abacus.core.application.ViewState
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.Money
import com.abacus.core.domain.MoneyException
import com.abacus.core.domain.RecoveryCommand
import com.abacus.core.domain.RecoverySelection
import com.abacus.core.domain.TransferCommand
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

sealed interface RecoveryTotalState {
    data object Empty : RecoveryTotalState
    data class InvalidFormat(val lotId: String) : RecoveryTotalState
    data object Overflow : RecoveryTotalState
    data class Valid(val total: Money) : RecoveryTotalState
}

/**
 * ViewModel for the Savings & Unallocated Funds screen.
 * Only committed query snapshots drive balances; never mutates balances optimistically.
 */
class SavingsViewModel(
    private val queries: LedgerQuerying,
    private val writer: LedgerWriting,
    private val session: LedgerSession,
    private val clock: LedgerClock,
    private val onSaved: suspend () -> Unit,
    private val idGenerator: () -> String = { UUID.randomUUID().toString() },
) {
    private val _state = MutableStateFlow<ViewState<SavingsOverview>>(
        if (session.isLocked.value) ViewState.Locked else ViewState.Loading,
    )
    val state: StateFlow<ViewState<SavingsOverview>> = _state.asStateFlow()

    private val _isSaving = MutableStateFlow(false)
    val isSaving: StateFlow<Boolean> = _isSaving.asStateFlow()

    private val _errorMessage = MutableStateFlow<String?>(null)
    val errorMessage: StateFlow<String?> = _errorMessage.asStateFlow()

    private val _successMessage = MutableStateFlow<String?>(null)
    val successMessage: StateFlow<String?> = _successMessage.asStateFlow()

    private val _transferSourceId = MutableStateFlow("")
    val transferSourceId: StateFlow<String> = _transferSourceId.asStateFlow()

    private val _transferDestinationId = MutableStateFlow("")
    val transferDestinationId: StateFlow<String> = _transferDestinationId.asStateFlow()

    private val _transferAmountText = MutableStateFlow("")
    val transferAmountText: StateFlow<String> = _transferAmountText.asStateFlow()

    private val _recoveryKey = MutableStateFlow("")
    val recoveryKey: StateFlow<String> = _recoveryKey.asStateFlow()

    private val _recoveryAmounts = MutableStateFlow<Map<String, String>>(emptyMap())
    val recoveryAmounts: StateFlow<Map<String, String>> = _recoveryAmounts.asStateFlow()

    private val _showRecoveryDialog = MutableStateFlow(false)
    val showRecoveryDialog: StateFlow<Boolean> = _showRecoveryDialog.asStateFlow()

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
        try {
            val overview = queries.savingsOverview()
            if (token != loadToken || !isCurrent(generation)) return
            _state.value = ViewState.Content(overview)
            reconcileSelection(overview)
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (token != loadToken || !isCurrent(generation)) return
            _state.value = if (t is LedgerCoordinatorError.DatabaseLocked) {
                ViewState.Locked
            } else {
                ViewState.Error(LedgerUserError.from(t))
            }
        }
    }

    fun selectTransferSource(poolId: String) {
        _transferSourceId.value = poolId
        _errorMessage.value = null
        _successMessage.value = null
    }

    fun selectTransferDestination(poolId: String) {
        _transferDestinationId.value = poolId
        _errorMessage.value = null
        _successMessage.value = null
    }

    fun updateTransferAmount(text: String) {
        _transferAmountText.value = text
        _errorMessage.value = null
        _successMessage.value = null
    }

    fun openRecoveryDialog(key: String) {
        _errorMessage.value = null
        _successMessage.value = null
        _recoveryKey.value = key
        _recoveryAmounts.value = emptyMap()
        _showRecoveryDialog.value = true
    }

    fun dismissRecoveryDialog() {
        _showRecoveryDialog.value = false
        _recoveryAmounts.value = emptyMap()
        _errorMessage.value = null
    }

    fun updateRecoveryAmount(lotId: String, text: String) {
        val updated = _recoveryAmounts.value.toMutableMap()
        updated[lotId] = text
        _recoveryAmounts.value = updated
        _errorMessage.value = null
    }

    fun selectedRecovery(overview: SavingsOverview, key: String): RecoveryOptions? =
        overview.recoveryOptions.firstOrNull { it.key == key }

    fun recoveryTotalState(
        selected: RecoveryOptions?,
        amounts: Map<String, String>,
    ): RecoveryTotalState {
        if (selected == null) return RecoveryTotalState.Empty
        val lotIds = selected.candidates.map { it.lotId } + selected.alternativeSources.map { it.lotId }
        var total = Money.ZERO
        var any = false
        for (lotId in lotIds) {
            val text = amounts[lotId].orEmpty().trim()
            if (text.isEmpty()) continue
            any = true
            val parsed = Money.parseDecimalOrNull(text)
            if (parsed == null || !parsed.isPositive) {
                return RecoveryTotalState.InvalidFormat(lotId)
            }
            total = try {
                total.plusExact(parsed)
            } catch (_: MoneyException.Overflow) {
                return RecoveryTotalState.Overflow
            }
        }
        return if (any) RecoveryTotalState.Valid(total) else RecoveryTotalState.Empty
    }

    fun canSubmitRecovery(
        selected: RecoveryOptions?,
        amounts: Map<String, String>,
    ): Boolean {
        if (selected == null || !selected.unresolvedGap.isPositive) return false
        val totalState = recoveryTotalState(selected, amounts)
        return totalState is RecoveryTotalState.Valid && totalState.total == selected.unresolvedGap
    }

    suspend fun transfer(): Boolean {
        if (_isSaving.value) return false
        _errorMessage.value = null
        _successMessage.value = null

        val sourceId = _transferSourceId.value
        val destId = _transferDestinationId.value
        if (sourceId.isEmpty()) {
            _errorMessage.value = "请选择转出资金池"
            return false
        }
        if (destId.isEmpty()) {
            _errorMessage.value = "请选择转入资金池"
            return false
        }
        if (sourceId == destId) {
            _errorMessage.value = "转出与转入不能是同一个资金池"
            return false
        }
        val amount = Money.parseDecimalOrNull(_transferAmountText.value)
        if (amount == null || !amount.isPositive) {
            _errorMessage.value = "转账金额格式不正确，需大于 0 且最多两位小数"
            return false
        }

        val now = clock.now()
        val id = "transfer-${idGenerator()}"
        val command = LedgerCommand.Transfer(
            TransferCommand(
                id = id,
                amount = amount,
                occurredAt = now,
                recordedAt = now,
                sourcePoolId = sourceId,
                destinationPoolId = destId,
                note = "储蓄 / 未分配转账",
            ),
        )
        return if (executeWrite(command = command, idempotencyKey = id)) {
            _transferAmountText.value = ""
            _successMessage.value = "转账已保存，统计不受影响"
            true
        } else {
            false
        }
    }

    suspend fun submitRecovery(): Boolean {
        if (_isSaving.value) return false
        _errorMessage.value = null
        _successMessage.value = null

        val overview = _state.value.contentOrNull ?: return false
        val selected = selectedRecovery(overview, _recoveryKey.value)
        if (selected == null) {
            _errorMessage.value = "请选择要追回的原始来源"
            return false
        }
        val amounts = _recoveryAmounts.value
        val total = when (val totalState = recoveryTotalState(selected, amounts)) {
            RecoveryTotalState.Empty -> {
                _errorMessage.value = "请为至少一个来源填写偿还金额"
                return false
            }
            is RecoveryTotalState.InvalidFormat -> {
                _errorMessage.value = "偿还金额格式不正确，需大于 0 且最多两位小数"
                return false
            }
            RecoveryTotalState.Overflow -> {
                _errorMessage.value = "偿还金额合计超出可表示范围"
                return false
            }
            is RecoveryTotalState.Valid -> totalState.total
        }
        if (total != selected.unresolvedGap) {
            _errorMessage.value = "偿还合计必须正好等于未解决缺口 ¥${selected.unresolvedGap.decimalString}"
            return false
        }

        val selections = ArrayList<RecoverySelection>()
        for (candidate in selected.candidates) {
            val amount = typedPositiveAmount(amounts[candidate.lotId]) ?: continue
            selections.add(
                RecoverySelection(
                    poolId = candidate.poolId,
                    lotId = candidate.lotId,
                    amount = amount,
                    isAlternative = false,
                ),
            )
        }
        for (alternative in selected.alternativeSources) {
            val amount = typedPositiveAmount(amounts[alternative.lotId]) ?: continue
            selections.add(
                RecoverySelection(
                    poolId = alternative.poolId,
                    lotId = alternative.lotId,
                    amount = amount,
                    isAlternative = true,
                ),
            )
        }
        if (selections.isEmpty()) {
            _errorMessage.value = "请为至少一个来源填写偿还金额"
            return false
        }

        val now = clock.now()
        val id = "recover-${idGenerator()}"
        val command = LedgerCommand.Recover(
            RecoveryCommand(
                id = id,
                originalExpenseId = selected.originalExpenseId,
                targetPoolId = selected.targetPoolId,
                deficitId = selected.deficitId,
                invalidSourceLotIds = selected.invalidSourceLotIds,
                selections = selections,
                occurredAt = now,
                recordedAt = now,
                note = "显式替代来源偿还",
            ),
        )
        return if (executeWrite(command = command, idempotencyKey = id)) {
            _recoveryAmounts.value = emptyMap()
            _showRecoveryDialog.value = false
            _successMessage.value = "追回已保存，来源与替代片段绑定同一次操作"
            true
        } else {
            false
        }
    }

    fun resetForLock() {
        loadToken += 1
        _state.value = ViewState.Locked
        _isSaving.value = false
        _errorMessage.value = null
        _successMessage.value = null
        _transferSourceId.value = ""
        _transferDestinationId.value = ""
        _transferAmountText.value = ""
        _recoveryKey.value = ""
        _recoveryAmounts.value = emptyMap()
        _showRecoveryDialog.value = false
    }

    private fun typedPositiveAmount(raw: String?): Money? {
        val parsed = Money.parseDecimalOrNull(raw.orEmpty()) ?: return null
        return if (parsed.isPositive) parsed else null
    }

    private fun reconcileSelection(overview: SavingsOverview) {
        val sourceIds = overview.transferSources.map { it.id }.toSet()
        if (_transferSourceId.value !in sourceIds) {
            _transferSourceId.value = ""
        }
        val destIds = overview.transferDestinations.map { it.id }.toSet()
        if (_transferDestinationId.value !in destIds) {
            _transferDestinationId.value = ""
        }
        val first = overview.recoveryOptions.firstOrNull()
        if (first == null) {
            _recoveryKey.value = ""
            _recoveryAmounts.value = emptyMap()
            _showRecoveryDialog.value = false
        } else if (overview.recoveryOptions.none { it.key == _recoveryKey.value }) {
            _recoveryKey.value = first.key
            _recoveryAmounts.value = emptyMap()
        }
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
            val confirmation = if (prepared.plan.requiresUserConfirmation) {
                UserConfirmation.CONFIRMED
            } else {
                UserConfirmation.NOT_CONFIRMED
            }
            writer.commit(prepared = prepared, confirmation = confirmation)
            if (!isCurrent(generation)) return false
            onSaved()
            true
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            if (generation == session.generation.value) {
                if (t is LedgerCoordinatorError.DatabaseLocked) {
                    resetForLock()
                } else {
                    _errorMessage.value = LedgerUserError.from(t).message
                }
            }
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
