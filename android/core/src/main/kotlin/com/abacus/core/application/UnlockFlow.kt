package com.abacus.core.application

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

enum class BiometricUnlockResult {
    UNLOCKED,
    AUTHENTICATION_FAILED,
    USE_PASSWORD,
}

data class UnlockFlowState(
    val showsPassword: Boolean = false,
    val isAuthenticating: Boolean = false,
    val failedRequests: Int = 0,
    val requestId: Int = 0,
)

/**
 * Unified unlock state machine shared across main UI, auto-lock return, and quick-entry flows.
 * Automatically prompts biometrics up to 3 attempts, then falls back to password input cleanly
 * while discarding stale async biometric callbacks across epoch transitions.
 */
class UnlockFlow {
    private val _state = MutableStateFlow(UnlockFlowState())
    val state: StateFlow<UnlockFlowState> = _state.asStateFlow()

    private var automaticRequestPending: Boolean = true
    private var waitsForUserPresentation: Boolean = false
    private var epoch: Int = 0

    val current: UnlockFlowState
        get() = _state.value

    fun reset(automatic: Boolean) {
        epoch += 1
        automaticRequestPending = automatic
        waitsForUserPresentation = !automatic
        _state.value = UnlockFlowState(
            showsPassword = !automatic,
            isAuthenticating = false,
            failedRequests = 0,
            requestId = epoch,
        )
    }

    fun usePassword() {
        epoch += 1
        automaticRequestPending = false
        waitsForUserPresentation = false
        _state.value = _state.value.copy(
            showsPassword = true,
            isAuthenticating = false,
            requestId = epoch,
        )
    }

    fun prepareForUserPresentation() {
        if (!waitsForUserPresentation) return
        reset(automatic = true)
    }

    suspend fun startAutomatically(
        available: Boolean,
        isPresented: Boolean = true,
        authenticate: suspend () -> BiometricUnlockResult,
    ) {
        if (!isPresented || !automaticRequestPending) return
        automaticRequestPending = false
        requestBiometrics(available = available, authenticate = authenticate)
    }

    suspend fun requestBiometrics(
        available: Boolean,
        authenticate: suspend () -> BiometricUnlockResult,
    ) {
        if (_state.value.isAuthenticating) return
        automaticRequestPending = false
        waitsForUserPresentation = false
        if (!available) {
            _state.value = _state.value.copy(showsPassword = true)
            return
        }
        val token = epoch
        _state.value = _state.value.copy(
            showsPassword = false,
            isAuthenticating = true,
            failedRequests = 0,
        )
        var wasCancelled = false
        try {
            repeat(MAX_ATTEMPTS) {
                currentCoroutineContext().ensureActive()
                if (token != epoch) return
                val result = authenticate()
                currentCoroutineContext().ensureActive()
                if (token != epoch) return
                when (result) {
                    BiometricUnlockResult.UNLOCKED -> return
                    BiometricUnlockResult.USE_PASSWORD -> {
                        _state.value = _state.value.copy(showsPassword = true)
                        return
                    }
                    BiometricUnlockResult.AUTHENTICATION_FAILED -> {
                        _state.value = _state.value.copy(
                            failedRequests = _state.value.failedRequests + 1,
                        )
                    }
                }
            }
            if (token == epoch) {
                _state.value = _state.value.copy(showsPassword = true)
            }
        } catch (c: CancellationException) {
            wasCancelled = true
            throw c
        } finally {
            if (token == epoch) {
                _state.value = _state.value.copy(
                    isAuthenticating = false,
                    showsPassword = if (wasCancelled) true else _state.value.showsPassword,
                )
            }
        }
    }

    companion object {
        const val MAX_ATTEMPTS: Int = 3
    }
}
