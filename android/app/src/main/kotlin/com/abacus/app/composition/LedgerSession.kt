package com.abacus.app.composition

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * Shared unlocked-session generation token.
 * Locking bumps [generation] and invokes registered cleanup callbacks immediately
 * so stale async queries can never repaint locked UI state.
 */
class LedgerSession(initiallyLocked: Boolean = true) {
    private val _generation = MutableStateFlow(0)
    val generation: StateFlow<Int> = _generation.asStateFlow()

    private val _isLocked = MutableStateFlow(initiallyLocked)
    val isLocked: StateFlow<Boolean> = _isLocked.asStateFlow()

    private val lockCleanups = mutableListOf<() -> Unit>()

    fun registerLockCleanup(cleanup: () -> Unit) {
        lockCleanups.add(cleanup)
    }

    fun markUnlocked() {
        _isLocked.value = false
        _generation.value += 1
    }

    fun lock() {
        _isLocked.value = true
        _generation.value += 1
        val callbacks = lockCleanups.toList()
        for (callback in callbacks) {
            callback()
        }
    }
}
