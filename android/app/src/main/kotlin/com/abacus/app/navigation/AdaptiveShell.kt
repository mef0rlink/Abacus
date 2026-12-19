package com.abacus.app.navigation

import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.NavigationDrawerItem
import androidx.compose.material3.NavigationDrawerItemDefaults
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.NavigationRailItemDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.rememberDrawerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.abacus.app.R
import com.abacus.app.composition.AppComposition
import com.abacus.app.composition.AppPhase
import com.abacus.app.features.budgets.BudgetsScreen
import com.abacus.app.features.categories.CategoriesScreen
import com.abacus.app.features.ledger.LedgerScreen
import com.abacus.app.features.lock.LockScreen
import com.abacus.app.features.onboarding.OnboardingScreen
import com.abacus.app.features.overview.OverviewScreen
import com.abacus.app.features.quickentry.QuickEntryBottomSheet
import com.abacus.app.features.recurring.RecurringScreen
import com.abacus.app.features.savings.SavingsScreen
import com.abacus.app.features.settings.SafPickerCallbacks
import com.abacus.app.features.settings.SettingsScreen
import com.abacus.app.features.statistics.StatisticsScreen
import com.abacus.app.features.trash.TrashScreen
import com.abacus.app.components.EmptyStateView
import com.abacus.app.components.LoadingStateView
import com.abacus.app.theme.AbacusTheme
import com.abacus.app.theme.LocalAbacusTheme
import com.abacus.app.theme.LocalMotionPolicy
import com.abacus.app.theme.MotionPolicy
import com.abacus.app.theme.ThemeId
import com.abacus.app.theme.rememberMotionPolicy
import com.abacus.core.application.QuickEntryDraft
import com.abacus.core.application.RecurringOccurrence
import kotlinx.coroutines.launch

@Composable
fun AbacusAppRoot(
    composition: AppComposition,
    motionPolicyOverride: MotionPolicy? = null,
    systemDarkOverride: Boolean? = null,
    autoBootstrap: Boolean = true,
    useProductionSecurityBootstrap: Boolean = false,
    isForeground: Boolean = true,
    safCallbacks: SafPickerCallbacks = SafPickerCallbacks(),
) {
    val themeId by composition.themeId.collectAsState()
    val phase by composition.phase.collectAsState()
    val authError by composition.authError.collectAsState()
    val startupError by composition.startupError.collectAsState()
    val motionPolicy = motionPolicyOverride ?: rememberMotionPolicy()

    if (autoBootstrap) {
        LaunchedEffect(composition, useProductionSecurityBootstrap) {
            if (useProductionSecurityBootstrap) {
                runCatching { composition.bootstrap() }
            } else {
                runCatching { composition.bootstrapAndUnlock() }
            }
        }
    }

    AbacusTheme(
        themeId = themeId,
        motionPolicy = motionPolicy,
        systemDarkOverride = systemDarkOverride,
    ) {
        if (!useProductionSecurityBootstrap) {
            // Preserve P3-P5 test harness behavior: render AdaptiveShell directly (including locked screen states on lock()).
            AdaptiveShell(composition = composition, safCallbacks = safCallbacks)
        } else {
            when (phase) {
                AppPhase.STARTING -> LoadingStateView(
                    message = "正在打开 Abacus...",
                    modifier = Modifier.testTag("root.starting"),
                )
                AppPhase.NEEDS_SETUP,
                AppPhase.NEEDS_SECURITY_UPGRADE -> OnboardingScreen(
                    isUpgrade = phase == AppPhase.NEEDS_SECURITY_UPGRADE,
                    biometricAvailable = composition.biometricAvailable,
                    clock = composition.clock,
                    errorMessage = authError,
                    makeRecoveryKey = { composition.generateRecoveryKeyFormatted() },
                    onThemeSelected = { composition.setTheme(it) },
                    onCreate = { pw, rk, legacyPw, settings ->
                        composition.createSecureLedger(
                            password = pw,
                            recoveryFormatted = rk,
                            legacyPassword = legacyPw,
                            initialSettings = settings,
                        )
                    },
                )
                AppPhase.LOCKED -> LockScreen(
                    unlockFlow = composition.unlockFlow,
                    biometricAvailable = composition.biometricUnlockAvailable,
                    isForeground = isForeground,
                    errorMessage = authError,
                    onBiometricUnlock = { composition.unlockWithBiometrics() },
                    onPasswordUnlock = { pw -> composition.unlockWithPassword(pw) },
                    onRecoveryUnlock = { rk -> composition.unlockWithRecoveryKey(rk) },
                    onUsePassword = { composition.usePasswordUnlock() },
                )
                AppPhase.RESTORING -> LoadingStateView(
                    message = "正在验证并切换加密账本...",
                    modifier = Modifier.testTag("root.restoring"),
                )
                AppPhase.FAILED -> EmptyStateView(
                    title = "账本无法打开",
                    message = startupError ?: authError ?: "请重试",
                    iconRes = R.drawable.ic_lock,
                    tag = "root.failed",
                )
                AppPhase.READY -> AdaptiveShell(
                    composition = composition,
                    safCallbacks = safCallbacks,
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AdaptiveShell(
    composition: AppComposition,
    safCallbacks: SafPickerCallbacks = SafPickerCallbacks(),
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val motion = LocalMotionPolicy.current
    val density = LocalDensity.current
    val scope = rememberCoroutineScope()

    val navState by composition.navigationCoordinator.state.collectAsState()
    val themeId by composition.themeId.collectAsState()
    val isLocked by composition.session.isLocked.collectAsState()
    val pendingQuickEntry by composition.pendingQuickEntryRequest.collectAsState()

    var showQuickEntry by rememberSaveable { mutableStateOf(false) }
    var showThemeDialog by rememberSaveable { mutableStateOf(false) }

    LaunchedEffect(isLocked) {
        if (isLocked) {
            showQuickEntry = false
        }
    }

    LaunchedEffect(isLocked, pendingQuickEntry) {
        val request = pendingQuickEntry ?: return@LaunchedEffect
        if (isLocked) return@LaunchedEffect
        composition.consumeQuickEntryRequest()
        val ruleId = request.ruleId
        val dueDate = request.dueDate
        if (ruleId != null && dueDate != null) {
            val draft = runCatching { composition.recurringService?.draft(ruleId, dueDate) }.getOrNull()
            if (draft != null) {
                composition.quickEntryViewModel.startRecurring(
                    draft = draft,
                    occurrenceId = RecurringOccurrence.idFor(ruleId, dueDate),
                    ruleId = ruleId,
                    dueDate = dueDate,
                )
                showQuickEntry = true
                return@LaunchedEffect
            }
        }
        composition.quickEntryViewModel.startExpense(null)
        showQuickEntry = true
    }

    val openExpenseEntry: (String?) -> Unit = { preselectedBudgetId ->
        if (!isLocked) {
            composition.quickEntryViewModel.startExpense(preselectedBudgetId)
            showQuickEntry = true
        }
    }
    val openRefundEntry: (String) -> Unit = { expenseId ->
        if (!isLocked) {
            composition.quickEntryViewModel.startRefund(expenseId)
            showQuickEntry = true
        }
    }
    val openRecurringDraft: (RecurringOccurrence, QuickEntryDraft) -> Unit = { occurrence, draft ->
        if (!isLocked) {
            composition.quickEntryViewModel.startRecurring(
                draft = draft,
                occurrenceId = occurrence.id,
                ruleId = occurrence.ruleId,
                dueDate = occurrence.dueDate,
            )
            showQuickEntry = true
        }
    }

    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(theme.background),
    ) {
        val isCompactWidth = maxWidth < theme.layout.compactBreakpoint

        if (isCompactWidth) {
            val drawerState = rememberDrawerState(initialValue = DrawerValue.Closed)
            ModalNavigationDrawer(
                drawerState = drawerState,
                drawerContent = {
                    ModalDrawerSheet(
                        drawerContainerColor = theme.navigationSurface,
                        drawerContentColor = theme.primaryText,
                        modifier = Modifier.testTag("shell.drawer"),
                    ) {
                        Column(
                            modifier = Modifier
                                .fillMaxHeight()
                                .verticalScroll(rememberScrollState())
                                .padding(vertical = theme.spacing.md),
                        ) {
                            Text(
                                text = "导航与外观",
                                style = theme.typography.sectionTitle,
                                color = theme.primaryText,
                                modifier = Modifier.padding(horizontal = theme.spacing.lg, vertical = theme.spacing.sm),
                            )
                            Text(
                                text = "更多页面与主题",
                                style = theme.typography.caption,
                                color = theme.secondaryText,
                                modifier = Modifier.padding(horizontal = theme.spacing.lg),
                            )
                            Spacer(modifier = Modifier.height(theme.spacing.sm))
                            HorizontalDivider(color = theme.divider.copy(alpha = 0.6f))
                            Spacer(modifier = Modifier.height(theme.spacing.sm))

                            AppRoute.drawerRoutes.forEach { route ->
                                val selected = navState.currentRoute == route
                                NavigationDrawerItem(
                                    label = { Text(text = route.title) },
                                    selected = selected,
                                    onClick = {
                                        composition.navigationCoordinator.navigateTo(route)
                                        scope.launch { drawerState.close() }
                                    },
                                    icon = {
                                        Icon(
                                            painter = painterResource(id = route.iconRes),
                                            contentDescription = null,
                                            modifier = Modifier.size(20.dp),
                                        )
                                    },
                                    colors = NavigationDrawerItemDefaults.colors(
                                        selectedContainerColor = theme.navigationSelection,
                                        selectedIconColor = theme.accent,
                                        selectedTextColor = theme.primaryText,
                                        unselectedIconColor = theme.secondaryText,
                                        unselectedTextColor = theme.primaryText,
                                    ),
                                    modifier = Modifier
                                        .padding(horizontal = theme.spacing.sm)
                                        .testTag("nav.drawer.${route.id}"),
                                )
                            }

                            Spacer(modifier = Modifier.height(theme.spacing.md))
                            HorizontalDivider(color = theme.divider.copy(alpha = 0.6f))
                            Spacer(modifier = Modifier.height(theme.spacing.sm))

                            NavigationDrawerItem(
                                label = { Text(text = "主题：${themeId.displayName}") },
                                selected = false,
                                onClick = {
                                    scope.launch { drawerState.close() }
                                    showThemeDialog = true
                                },
                                icon = {
                                    Icon(
                                        painter = painterResource(id = R.drawable.ic_palette),
                                        contentDescription = null,
                                        modifier = Modifier.size(20.dp),
                                    )
                                },
                                colors = NavigationDrawerItemDefaults.colors(
                                    unselectedIconColor = theme.accent,
                                    unselectedTextColor = theme.primaryText,
                                ),
                                modifier = Modifier
                                    .padding(horizontal = theme.spacing.sm)
                                    .testTag("nav.drawer.theme"),
                            )
                        }
                    }
                },
            ) {
                Scaffold(
                    containerColor = theme.background,
                    contentColor = theme.primaryText,
                    topBar = {
                        TopAppBar(
                            colors = TopAppBarDefaults.topAppBarColors(
                                containerColor = theme.navigationSurface,
                                titleContentColor = theme.primaryText,
                                navigationIconContentColor = theme.primaryText,
                                actionIconContentColor = theme.accent,
                            ),
                            navigationIcon = {
                                IconButton(
                                    onClick = { scope.launch { drawerState.open() } },
                                    modifier = Modifier.testTag("shell.drawerButton"),
                                ) {
                                    Icon(
                                        painter = painterResource(id = R.drawable.ic_menu),
                                        contentDescription = "打开菜单",
                                    )
                                }
                            },
                            title = {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text(
                                        text = "Abacus",
                                        style = theme.typography.sectionTitle,
                                        color = theme.primaryText,
                                        maxLines = 1,
                                    )
                                    Text(
                                        text = " · ${navState.currentRoute.title}",
                                        style = theme.typography.body,
                                        color = theme.secondaryText,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                            },
                            actions = {
                                IconButton(
                                    onClick = { composition.lock(automaticUnlock = false) },
                                    modifier = Modifier.testTag("shell.lockButton"),
                                ) {
                                    Icon(
                                        painter = painterResource(id = R.drawable.ic_lock),
                                        contentDescription = "锁定账本",
                                    )
                                }
                                IconButton(
                                    onClick = { showThemeDialog = true },
                                    modifier = Modifier.testTag("shell.themeButton"),
                                ) {
                                    Icon(
                                        painter = painterResource(id = R.drawable.ic_palette),
                                        contentDescription = "切换主题",
                                    )
                                }
                            },
                        )
                    },
                    bottomBar = {
                        NavigationBar(
                            containerColor = theme.navigationSurface,
                            contentColor = theme.primaryText,
                            modifier = Modifier.testTag("shell.bottomBar"),
                        ) {
                            AppRoute.primaryTabs.forEach { route ->
                                val selected = navState.currentRoute == route
                                NavigationBarItem(
                                    selected = selected,
                                    onClick = { composition.navigationCoordinator.navigateTo(route) },
                                    icon = {
                                        Icon(
                                            painter = painterResource(id = route.iconRes),
                                            contentDescription = null,
                                            modifier = Modifier.size(20.dp),
                                        )
                                    },
                                    label = {
                                        Text(
                                            text = route.title,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    },
                                    colors = NavigationBarItemDefaults.colors(
                                        selectedIconColor = theme.accent,
                                        selectedTextColor = theme.accent,
                                        indicatorColor = theme.navigationSelection,
                                        unselectedIconColor = theme.secondaryText,
                                        unselectedTextColor = theme.secondaryText,
                                    ),
                                    modifier = Modifier.testTag("nav.tab.${route.id}"),
                                )
                            }
                        }
                    },
                    floatingActionButton = {
                        FloatingActionButton(
                            onClick = { openExpenseEntry(null) },
                            containerColor = theme.accent,
                            contentColor = theme.onAccent,
                            modifier = Modifier.testTag("shell.fab"),
                        ) {
                            Icon(
                                painter = painterResource(id = R.drawable.ic_add),
                                contentDescription = "记一笔",
                            )
                        }
                    },
                ) { innerPadding ->
                    RouteAnimatedContent(
                        composition = composition,
                        navState = navState,
                        transitionTransform = motion.pageContentTransform(navState.direction, density),
                        safCallbacks = safCallbacks,
                        onAddEntry = { openExpenseEntry(null) },
                        onAddExpenseForBudget = { budgetId -> openExpenseEntry(budgetId) },
                        onRefund = openRefundEntry,
                        onOpenRecurringDraft = openRecurringDraft,
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(innerPadding),
                    )
                }
            }
        } else {
            Row(
                modifier = Modifier
                    .fillMaxSize()
                    .background(theme.background),
            ) {
                NavigationRail(
                    containerColor = theme.navigationSurface,
                    contentColor = theme.primaryText,
                    modifier = Modifier
                        .fillMaxHeight()
                        .testTag("shell.rail"),
                    header = {
                        Column(
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                            modifier = Modifier.padding(vertical = theme.spacing.sm),
                        ) {
                            Text(
                                text = "Abacus",
                                style = theme.typography.cardTitle,
                                color = theme.primaryText,
                            )
                            FloatingActionButton(
                                onClick = { openExpenseEntry(null) },
                                containerColor = theme.accent,
                                contentColor = theme.onAccent,
                                modifier = Modifier.testTag("shell.fab"),
                            ) {
                                Icon(
                                    painter = painterResource(id = R.drawable.ic_add),
                                    contentDescription = "记一笔",
                                )
                            }
                            Row {
                                IconButton(
                                    onClick = { composition.lock(automaticUnlock = false) },
                                    modifier = Modifier.testTag("shell.lockButton"),
                                ) {
                                    Icon(
                                        painter = painterResource(id = R.drawable.ic_lock),
                                        contentDescription = "锁定账本",
                                        tint = theme.accent,
                                    )
                                }
                                IconButton(
                                    onClick = { showThemeDialog = true },
                                    modifier = Modifier.testTag("shell.themeButton"),
                                ) {
                                    Icon(
                                        painter = painterResource(id = R.drawable.ic_palette),
                                        contentDescription = "切换主题",
                                        tint = theme.accent,
                                    )
                                }
                            }
                        }
                    },
                ) {
                    Column(
                        modifier = Modifier
                            .fillMaxHeight()
                            .verticalScroll(rememberScrollState()),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        AppRoute.entries.forEach { route ->
                            val selected = navState.currentRoute == route
                            NavigationRailItem(
                                selected = selected,
                                onClick = { composition.navigationCoordinator.navigateTo(route) },
                                icon = {
                                    Icon(
                                        painter = painterResource(id = route.iconRes),
                                        contentDescription = null,
                                        modifier = Modifier.size(20.dp),
                                    )
                                },
                                label = {
                                    Text(
                                        text = route.title,
                                        maxLines = 1,
                                    )
                                },
                                colors = NavigationRailItemDefaults.colors(
                                    selectedIconColor = theme.accent,
                                    selectedTextColor = theme.accent,
                                    indicatorColor = theme.navigationSelection,
                                    unselectedIconColor = theme.secondaryText,
                                    unselectedTextColor = theme.secondaryText,
                                ),
                                modifier = Modifier.testTag("nav.rail.${route.id}"),
                            )
                        }
                    }
                }

                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxHeight()
                        .background(theme.background),
                ) {
                    RouteAnimatedContent(
                        composition = composition,
                        navState = navState,
                        transitionTransform = motion.pageContentTransform(navState.direction, density),
                        safCallbacks = safCallbacks,
                        onAddEntry = { openExpenseEntry(null) },
                        onAddExpenseForBudget = { budgetId -> openExpenseEntry(budgetId) },
                        onRefund = openRefundEntry,
                        onOpenRecurringDraft = openRecurringDraft,
                        modifier = Modifier.fillMaxSize(),
                    )
                }
            }
        }
    }

    if (showQuickEntry) {
        QuickEntryBottomSheet(
            model = composition.quickEntryViewModel,
            onDismiss = { showQuickEntry = false },
        )
    }

    if (showThemeDialog) {
        ThemeSwitcherDialog(
            currentTheme = themeId,
            onSelectTheme = { selected ->
                composition.setTheme(selected)
                showThemeDialog = false
            },
            onDismiss = { showThemeDialog = false },
        )
    }
}

@Composable
private fun RouteAnimatedContent(
    composition: AppComposition,
    navState: NavigationState,
    transitionTransform: androidx.compose.animation.ContentTransform,
    safCallbacks: SafPickerCallbacks,
    onAddEntry: () -> Unit,
    onAddExpenseForBudget: (String) -> Unit,
    onRefund: (String) -> Unit,
    onOpenRecurringDraft: (RecurringOccurrence, QuickEntryDraft) -> Unit,
    modifier: Modifier = Modifier,
) {
    val themeId by composition.themeId.collectAsState()
    AnimatedContent(
        targetState = navState.currentRoute,
        transitionSpec = { transitionTransform },
        label = "abacusRouteContent",
        modifier = modifier,
    ) { route ->
        when (route) {
            AppRoute.OVERVIEW -> OverviewScreen(
                model = composition.overviewViewModel,
                onAddEntry = onAddEntry,
                onOpenSavings = { composition.navigationCoordinator.navigateTo(AppRoute.SAVINGS) },
            )
            AppRoute.LEDGER -> LedgerScreen(
                model = composition.ledgerViewModel,
                onAddEntry = onAddEntry,
                onRefund = onRefund,
            )
            AppRoute.BUDGETS -> BudgetsScreen(
                model = composition.budgetsViewModel,
                onAddExpenseForBudget = onAddExpenseForBudget,
            )
            AppRoute.CATEGORIES -> CategoriesScreen(
                model = composition.categoriesViewModel,
            )
            AppRoute.SAVINGS -> SavingsScreen(
                model = composition.savingsViewModel,
            )
            AppRoute.STATISTICS -> StatisticsScreen(
                model = composition.statisticsViewModel,
            )
            AppRoute.TRASH -> TrashScreen(
                model = composition.trashViewModel,
            )
            AppRoute.SETTINGS -> SettingsScreen(
                model = composition.settingsViewModel,
                currentTheme = themeId,
                onSelectTheme = { composition.setTheme(it) },
                safCallbacks = safCallbacks,
            )
            AppRoute.RECURRING -> RecurringScreen(
                model = composition.recurringViewModel,
                onOpenDraft = onOpenRecurringDraft,
            )
        }
    }
}

@Composable
private fun ThemeSwitcherDialog(
    currentTheme: ThemeId,
    onSelectTheme: (ThemeId) -> Unit,
    onDismiss: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = theme.surface,
        titleContentColor = theme.primaryText,
        textContentColor = theme.secondaryText,
        title = {
            Text(
                text = "切换外观主题",
                style = theme.typography.sectionTitle,
                color = theme.primaryText,
            )
        },
        text = {
            Column(
                modifier = Modifier.testTag("theme.dialog"),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                ThemeId.entries.forEach { option ->
                    val selected = option == currentTheme
                    val shape = RoundedCornerShape(theme.radius.sm)
                    Surface(
                        shape = shape,
                        color = if (selected) theme.accent.copy(alpha = 0.16f) else theme.elevatedSurface,
                        border = BorderStroke(
                            width = if (selected) 2.dp else 1.dp,
                            color = if (selected) theme.accent else theme.divider,
                        ),
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(shape)
                            .clickable { onSelectTheme(option) }
                            .testTag("theme.option.${option.wireName}"),
                    ) {
                        Column(
                            modifier = Modifier.padding(theme.spacing.md),
                            verticalArrangement = Arrangement.spacedBy(2.dp),
                        ) {
                            Text(
                                text = option.displayName,
                                style = theme.typography.cardTitle,
                                color = if (selected) theme.accent else theme.primaryText,
                            )
                            Text(
                                text = option.subtitle,
                                style = theme.typography.caption,
                                color = theme.secondaryText,
                            )
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss) {
                Text("关闭", color = theme.accent)
            }
        },
    )
}
