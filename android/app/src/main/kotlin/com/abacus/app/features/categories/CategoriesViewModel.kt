package com.abacus.app.features.categories

import com.abacus.app.composition.LedgerSession
import com.abacus.core.application.CategoryRow
import com.abacus.core.application.LedgerClock
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerQuerying
import com.abacus.core.application.LedgerUserError
import com.abacus.core.application.LedgerWriting
import com.abacus.core.application.UserConfirmation
import com.abacus.core.application.ViewState
import com.abacus.core.domain.CreateCategoryCommand
import com.abacus.core.domain.DeleteCategoryCommand
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.RenameCategoryCommand
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

class CategoriesViewModel(
    private val queries: LedgerQuerying,
    private val writer: LedgerWriting,
    private val session: LedgerSession,
    private val clock: LedgerClock,
    private val onSaved: suspend () -> Unit,
    private val idGenerator: () -> String = { UUID.randomUUID().toString() },
) {
    private val _state = MutableStateFlow<ViewState<List<CategoryRow>>>(
        if (session.isLocked.value) ViewState.Locked else ViewState.Loading,
    )
    val state: StateFlow<ViewState<List<CategoryRow>>> = _state.asStateFlow()

    private val _newCategoryName = MutableStateFlow("")
    val newCategoryName: StateFlow<String> = _newCategoryName.asStateFlow()

    private val _isSaving = MutableStateFlow(false)
    val isSaving: StateFlow<Boolean> = _isSaving.asStateFlow()

    private val _errorMessage = MutableStateFlow<String?>(null)
    val errorMessage: StateFlow<String?> = _errorMessage.asStateFlow()

    private var loadToken = 0

    init {
        session.registerLockCleanup { resetForLock() }
    }

    fun updateNewCategoryName(text: String) {
        _newCategoryName.value = text
        _errorMessage.value = null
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
            val activeRows = queries.categoryRows().filter { !it.isDeleted }
            if (token != loadToken || generation != session.generation.value || session.isLocked.value) return
            _state.value = if (activeRows.isEmpty()) ViewState.Empty else ViewState.Content(activeRows)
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

    suspend fun addCategory() {
        if (_isSaving.value) return
        _errorMessage.value = null
        val trimmed = _newCategoryName.value.trim()
        if (trimmed.isEmpty()) {
            _errorMessage.value = "请输入分类名称"
            return
        }
        val current = _state.value.contentOrNull.orEmpty()
        if (current.any { it.name == trimmed }) {
            _errorMessage.value = "同名分类已存在"
            return
        }
        val now = clock.now()
        val id = "cat-${idGenerator()}"
        val command = LedgerCommand.CreateCategory(
            CreateCategoryCommand(
                id = id,
                name = trimmed,
                icon = null,
                occurredAt = now,
                recordedAt = now,
            ),
        )
        if (executeWrite(command = command, idempotencyKey = "create-$id")) {
            _newCategoryName.value = ""
        }
    }

    suspend fun renameCategory(categoryId: String, newName: String): Boolean {
        if (_isSaving.value) return false
        _errorMessage.value = null
        val trimmed = newName.trim()
        if (trimmed.isEmpty()) {
            _errorMessage.value = "分类名称不能为空"
            return false
        }
        val current = _state.value.contentOrNull.orEmpty()
        if (current.any { it.id != categoryId && it.name == trimmed }) {
            _errorMessage.value = "同名分类已存在"
            return false
        }
        val now = clock.now()
        val opId = "rename-${idGenerator()}"
        val command = LedgerCommand.RenameCategory(
            RenameCategoryCommand(
                id = opId,
                categoryId = categoryId,
                newName = trimmed,
                occurredAt = now,
                recordedAt = now,
            ),
        )
        return executeWrite(command = command, idempotencyKey = opId)
    }

    suspend fun deleteCategory(categoryId: String): Boolean {
        if (_isSaving.value) return false
        _errorMessage.value = null
        val now = clock.now()
        val opId = "delete-${idGenerator()}"
        val command = LedgerCommand.DeleteCategory(
            DeleteCategoryCommand(
                id = opId,
                categoryId = categoryId,
                occurredAt = now,
                recordedAt = now,
            ),
        )
        return executeWrite(command = command, idempotencyKey = opId)
    }

    fun clearError() {
        _errorMessage.value = null
    }

    fun resetForLock() {
        loadToken += 1
        _state.value = ViewState.Locked
        _newCategoryName.value = ""
        _isSaving.value = false
        _errorMessage.value = null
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
            writer.commit(prepared = prepared, confirmation = UserConfirmation.NOT_CONFIRMED)
            if (!isCurrent(generation)) return false
            onSaved()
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

    private fun isCurrent(generation: Int): Boolean =
        generation == session.generation.value && !session.isLocked.value
}
