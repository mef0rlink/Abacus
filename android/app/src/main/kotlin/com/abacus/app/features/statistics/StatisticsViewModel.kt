package com.abacus.app.features.statistics

import com.abacus.app.composition.LedgerSession
import com.abacus.core.application.LedgerClock
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerHistoryQuerying
import com.abacus.core.application.LedgerUserError
import com.abacus.core.application.ViewState
import com.abacus.core.domain.DetailedStatistics
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerDateRange
import com.abacus.core.domain.StatisticsPeriod
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

enum class StatisticsPeriodKind(
    val wireName: String,
    val displayName: String,
) {
    DAY("day", "按日"),
    WEEK("week", "按周"),
    MONTH("month", "按月"),
    YEAR("year", "按年"),
    CUSTOM("custom", "自定义"),
}

data class StatisticsFilterUi(
    val kind: StatisticsPeriodKind = StatisticsPeriodKind.MONTH,
    val anchorDate: LedgerDate,
    val customStartText: String,
    val customEndText: String,
) {
    fun buildPeriod(): StatisticsPeriod? =
        when (kind) {
            StatisticsPeriodKind.DAY -> StatisticsPeriod.Day(anchorDate)
            StatisticsPeriodKind.WEEK -> StatisticsPeriod.Week(anchorDate)
            StatisticsPeriodKind.MONTH -> StatisticsPeriod.Month(anchorDate)
            StatisticsPeriodKind.YEAR -> StatisticsPeriod.Year(anchorDate.year)
            StatisticsPeriodKind.CUSTOM -> {
                val s = LedgerDate.parseIsoOrNull(customStartText.trim())
                val e = LedgerDate.parseIsoOrNull(customEndText.trim())
                if (s != null && e != null && s.iso8601 == customStartText.trim() && e.iso8601 == customEndText.trim() && s <= e) {
                    StatisticsPeriod.Custom(LedgerDateRange(start = s, end = e))
                } else {
                    null
                }
            }
        }
}

class StatisticsViewModel(
    private val historyQueries: LedgerHistoryQuerying,
    private val session: LedgerSession,
    private val clock: LedgerClock,
) {
    private val _state = MutableStateFlow<ViewState<DetailedStatistics>>(
        if (session.isLocked.value) ViewState.Locked else ViewState.Loading,
    )
    val state: StateFlow<ViewState<DetailedStatistics>> = _state.asStateFlow()

    private val _filterUi = MutableStateFlow(defaultFilter())
    val filterUi: StateFlow<StatisticsFilterUi> = _filterUi.asStateFlow()

    private val _errorMessage = MutableStateFlow<String?>(null)
    val errorMessage: StateFlow<String?> = _errorMessage.asStateFlow()

    private var loadToken = 0

    init {
        session.registerLockCleanup { resetForLock() }
    }

    suspend fun load() {
        if (session.isLocked.value) {
            _state.value = ViewState.Locked
            return
        }
        val period = _filterUi.value.buildPeriod()
        if (period == null) {
            _errorMessage.value = "请输入有效的起止日期（YYYY-MM-DD）且结束日期不早于开始日期"
            return
        }
        _errorMessage.value = null
        loadToken += 1
        val token = loadToken
        val generation = session.generation.value
        if (_state.value.contentOrNull == null) {
            _state.value = ViewState.Loading
        }
        try {
            val stats = historyQueries.detailedStatistics(period)
            if (token != loadToken || generation != session.generation.value || session.isLocked.value) return
            _state.value = ViewState.Content(stats)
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

    suspend fun selectKind(kind: StatisticsPeriodKind) {
        _filterUi.value = _filterUi.value.copy(kind = kind)
        load()
    }

    suspend fun stepPeriod(delta: Int) {
        val current = _filterUi.value
        val nextAnchor = when (current.kind) {
            StatisticsPeriodKind.DAY -> current.anchorDate.plusDays(delta.toLong())
            StatisticsPeriodKind.WEEK -> current.anchorDate.plusDays(delta.toLong() * 7L)
            StatisticsPeriodKind.MONTH -> {
                val shifted = current.anchorDate.toJavaLocalDate().plusMonths(delta.toLong())
                LedgerDate(shifted.year, shifted.monthValue, shifted.dayOfMonth)
            }
            StatisticsPeriodKind.YEAR -> {
                val shifted = current.anchorDate.toJavaLocalDate().plusYears(delta.toLong())
                LedgerDate(shifted.year, shifted.monthValue, shifted.dayOfMonth)
            }
            StatisticsPeriodKind.CUSTOM -> return
        }
        _filterUi.value = current.copy(anchorDate = nextAnchor)
        load()
    }

    suspend fun selectAnchorDate(date: LedgerDate) {
        _filterUi.value = _filterUi.value.copy(anchorDate = date)
        load()
    }

    fun updateCustomStart(text: String) {
        _filterUi.value = _filterUi.value.copy(customStartText = text)
        _errorMessage.value = null
    }

    fun updateCustomEnd(text: String) {
        _filterUi.value = _filterUi.value.copy(customEndText = text)
        _errorMessage.value = null
    }

    suspend fun applyCustomRange() {
        load()
    }

    fun resetForLock() {
        loadToken += 1
        _state.value = ViewState.Locked
        _filterUi.value = defaultFilter()
        _errorMessage.value = null
    }

    private fun defaultFilter(): StatisticsFilterUi {
        val today = LedgerDate.fromInstant(clock.now())
        return StatisticsFilterUi(
            kind = StatisticsPeriodKind.MONTH,
            anchorDate = today,
            customStartText = today.startOfMonth().iso8601,
            customEndText = today.endOfMonth().iso8601,
        )
    }
}
