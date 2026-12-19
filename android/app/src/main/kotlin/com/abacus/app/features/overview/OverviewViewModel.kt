package com.abacus.app.features.overview

import com.abacus.app.composition.LedgerSession
import com.abacus.core.application.LedgerClock
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerQuerying
import com.abacus.core.application.LedgerUserError
import com.abacus.core.application.OverviewSnapshot
import com.abacus.core.application.ViewState
import com.abacus.core.domain.LedgerDate
import java.time.Instant
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

class OverviewViewModel(
    private val queries: LedgerQuerying,
    private val session: LedgerSession,
    private val clock: LedgerClock,
) {
    private val _state = MutableStateFlow<ViewState<OverviewSnapshot>>(
        if (session.isLocked.value) ViewState.Locked else ViewState.Loading,
    )
    val state: StateFlow<ViewState<OverviewSnapshot>> = _state.asStateFlow()

    private var loadToken = 0

    init {
        session.registerLockCleanup { resetForLock() }
    }

    fun currentInstant(): Instant = clock.now()

    fun currentDate(): LedgerDate = LedgerDate.fromInstant(clock.now())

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
            val snapshot = queries.overview()
            if (token != loadToken || generation != session.generation.value || session.isLocked.value) return
            _state.value = if (snapshot.isEmpty) ViewState.Empty else ViewState.Content(snapshot)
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

    fun resetForLock() {
        loadToken += 1
        _state.value = ViewState.Locked
    }
}
