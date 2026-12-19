package com.abacus.app.navigation

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class NavigationState(
    val currentRoute: AppRoute = AppRoute.OVERVIEW,
    val previousRoute: AppRoute = AppRoute.OVERVIEW,
    val direction: Int = 0,
    val transitionSeq: Long = 0L,
)

/**
 * Lightweight, synchronous, interruptible navigation state holder.
 * Never blocks user input when rapid consecutive route switches occur.
 */
class NavigationCoordinator(
    initialRoute: AppRoute = AppRoute.OVERVIEW,
) {
    private val _state = MutableStateFlow(
        NavigationState(
            currentRoute = initialRoute,
            previousRoute = initialRoute,
            direction = 0,
            transitionSeq = 0L,
        ),
    )
    val state: StateFlow<NavigationState> = _state.asStateFlow()

    fun navigateTo(route: AppRoute) {
        val current = _state.value
        if (current.currentRoute == route) return
        val direction = if (route.ordinal >= current.currentRoute.ordinal) 1 else -1
        _state.value = NavigationState(
            currentRoute = route,
            previousRoute = current.currentRoute,
            direction = direction,
            transitionSeq = current.transitionSeq + 1L,
        )
    }
}
