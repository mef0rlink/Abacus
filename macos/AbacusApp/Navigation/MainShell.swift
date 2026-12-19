import AbacusCore
import SwiftUI

/// The stable main-window shell: a `NavigationSplitView` with the app routes
/// and a value-scoped, interruptible page transition (architecture §14).
public struct MainShell: View {
    @Environment(\.accessibilityReduceMotion) private var systemReduceMotion

    @State private var navigation: NavigationCoordinator
    @State private var overview: OverviewViewModel
    @State private var ledger: LedgerViewModel
    @State private var history: HistoryActionsModel
    @State private var statistics: StatisticsViewModel
    @State private var budgets: BudgetsViewModel
    @State private var categories: CategoriesViewModel
    @State private var savings: SavingsViewModel
    @State private var quickEntry: QuickEntryViewModel
    @State private var showQuickEntry = false
    @State private var historyRequest: HistoryRequest?
    @State private var diagnosticTask: Task<Void, Never>?
    #if DEBUG
    @AppStorage("abacus.developerDiagnostics") private var showDiagnostics = false
    #endif

    private let session: LedgerSession
    private let themeStore: ThemeStore
    private let onLock: () -> Void
    private let securityActions: SecuritySettingsActions?
    private let biometricAvailable: Bool
    private let recurring: (any RecurringManaging)?
    private let queries: any LedgerQuerying
    private let now: @MainActor () -> Date
    private let onRecurringDraft: (RecurringOccurrence) -> Void
    private let onLedgerChanged: () -> Void

    public init(
        queries: any LedgerQuerying,
        writer: any LedgerWriting,
        session: LedgerSession,
        themeStore: ThemeStore,
        onLock: @escaping () -> Void,
        securityActions: SecuritySettingsActions? = nil,
        biometricAvailable: Bool = false,
        recurring: (any RecurringManaging)? = nil,
        onRecurringDraft: @escaping (RecurringOccurrence) -> Void = { _ in },
        onLedgerChanged: @escaping () -> Void = {},
        now: @escaping @MainActor () -> Date = { Date() }
    ) {
        let overviewModel = OverviewViewModel(queries: queries, session: session, now: now)
        let ledgerModel = LedgerViewModel(queries: queries, session: session, writer: writer, now: now)
        let statisticsModel = StatisticsViewModel(queries: queries, session: session, now: now)
        let budgetsModel = BudgetsViewModel(queries: queries, writer: writer, session: session, now: now)
        let categoriesModel = CategoriesViewModel(queries: queries, writer: writer, session: session, now: now)
        let savingsModel = SavingsViewModel(queries: queries, writer: writer, session: session, now: now)
        let quickEntryModel = QuickEntryViewModel(queries: queries, writer: writer, session: session, now: now)
        let historyModel = HistoryActionsModel(queries: queries, writer: writer, session: session, now: now)
        quickEntryModel.onSaved = { [weak overviewModel, weak ledgerModel, weak budgetsModel, weak savingsModel] in
            onLedgerChanged()
            Task {
                await overviewModel?.load()
                await ledgerModel?.load()
                await budgetsModel?.load()
                await savingsModel?.load()
            }
        }
        _navigation = State(initialValue: NavigationCoordinator())
        _overview = State(initialValue: overviewModel)
        _ledger = State(initialValue: ledgerModel)
        _history = State(initialValue: historyModel)
        _statistics = State(initialValue: statisticsModel)
        _budgets = State(initialValue: budgetsModel)
        _categories = State(initialValue: categoriesModel)
        _savings = State(initialValue: savingsModel)
        _quickEntry = State(initialValue: quickEntryModel)
        self.session = session
        self.themeStore = themeStore
        self.onLock = onLock
        self.securityActions = securityActions
        self.biometricAvailable = biometricAvailable
        self.recurring = recurring; self.queries = queries; self.now = now
        self.onRecurringDraft = onRecurringDraft; self.onLedgerChanged = onLedgerChanged
        session.registerLockCleanup { [weak overviewModel, weak ledgerModel, weak statisticsModel,
                                       weak budgetsModel, weak categoriesModel, weak savingsModel, weak quickEntryModel, weak historyModel] in
            overviewModel?.resetForLock(); ledgerModel?.resetForLock(); statisticsModel?.resetForLock()
            budgetsModel?.resetForLock(); categoriesModel?.resetForLock(); savingsModel?.resetForLock(); quickEntryModel?.resetForLock()
            historyModel?.resetForLock()
        }
    }

    private var motion: MotionPolicy {
        .resolved(systemReduceMotion: systemReduceMotion)
    }

    public var body: some View {
        NavigationSplitView {
            sidebar
        } detail: {
            detail
        }
        .navigationTitle(navigation.route.title)
        .environment(\.abacusTheme, themeStore.palette)
        .environment(\.abacusMotion, motion)
        .tint(themeStore.palette.accent)
        .sheet(isPresented: $showQuickEntry) {
            QuickEntryView(model: quickEntry)
                .environment(\.abacusTheme, themeStore.palette)
        }
        .sheet(item: $historyRequest) { request in
            HistoryActionSheet(model: history, member: request.member, action: request.action, groupID: request.groupID)
                .environment(\.abacusTheme, themeStore.palette)
        }
        .onChange(of: ledger.actions?.completion) { _, _ in onLedgerChanged(); Task { await budgets.load(); await overview.load(); await savings.load() } }
        .onChange(of: history.completion) { _, _ in onLedgerChanged(); Task { await budgets.load(); await ledger.load(); await overview.load(); await savings.load() } }
        .onReceive(NotificationCenter.default.publisher(for: .abacusLedgerCommitted)) { _ in
            Task { await overview.load(); await ledger.load(); await budgets.load(); await savings.load() }
        }
        .onChange(of: session.generation) { _, _ in
            if session.isLocked { resetForLock() }
        }
        .onChange(of: navigation.route) { _, route in
            diagnosticTask?.cancel()
            let interval = UIDiagnostics.begin(route: route, transition: navigation.transitionCount, policy: motion)
            let duration = motion.pageDuration
            diagnosticTask = Task {
                do { try await Task.sleep(for: .seconds(duration)); UIDiagnostics.end(interval, cancelled: false) }
                catch { UIDiagnostics.end(interval, cancelled: true) }
            }
        }
        .onDisappear { diagnosticTask?.cancel() }
        #if DEBUG
        .overlay(alignment: .bottomTrailing) {
            if showDiagnostics {
                Text("\(themeStore.theme.rawValue) · \(navigation.route.rawValue) · reduceMotion=\(motion.reduceMotion) · translation=\(Int(motion.horizontalOffset)) · updates=\(navigation.transitionCount)")
                    .font(.caption.monospaced()).padding(8).background(.regularMaterial)
                    .accessibilityIdentifier("diagnostics.policy").allowsHitTesting(false)
            }
        }
        #endif
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("main.shell")
    }

    // MARK: - Sidebar

    private var sidebar: some View {
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: themeStore.palette.spacing.xxs) {
                Text("Abacus")
                    .font(themeStore.palette.typography.pageTitle)
                    .foregroundStyle(themeStore.palette.primaryText)
                Text("本地 · 已加密")
                    .font(themeStore.palette.typography.caption)
                    .foregroundStyle(themeStore.palette.secondaryText)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(themeStore.palette.spacing.md)

            List(selection: routeSelection) {
                ForEach(AppRoute.allCases) { route in
                    Label(route.title, systemImage: route.systemImage)
                        .tag(route)
                        .accessibilityIdentifier("sidebar.\(route.rawValue)")
                }
            }
            .listStyle(.sidebar)

            Divider()
            sidebarFooter
        }
        .frame(minWidth: themeStore.palette.layout.sidebarMinWidth)
        .background(themeStore.palette.sidebarBackground)
        // The sidebar hosts native AppKit controls whose label colors come from
        // the *effective* color scheme. A fixed dark theme over a light system
        // appearance otherwise renders near-black navigation text/icons on the
        // dark-blue background. `systemNative` passes `nil` and keeps following
        // the system setting. Only colors change; the layout is untouched.
        .modifier(SidebarColorScheme(scheme: themeStore.palette.preferredColorScheme))
    }

    private var routeSelection: Binding<AppRoute?> {
        Binding(
            get: { navigation.route },
            set: { newValue in
                if let newValue { navigation.select(newValue) }
            }
        )
    }

    private var sidebarFooter: some View {
        VStack(alignment: .leading, spacing: themeStore.palette.spacing.sm) {
            Picker("主题", selection: themeBinding) {
                ForEach(ThemeID.allCases) { theme in
                    Text(theme.displayName).tag(theme)
                }
            }
            .labelsHidden()
            .accessibilityIdentifier("sidebar.theme")
            Button {
                lock()
            } label: {
                Label("锁定账本", systemImage: "lock")
                    // Token-based foreground so the footer control stays legible
                    // on every sidebar background instead of inheriting the
                    // system label color.
                    .foregroundStyle(themeStore.palette.primaryText)
            }
            .controlSize(.large)
            .accessibilityIdentifier("sidebar.lock")
        }
        .padding(themeStore.palette.spacing.md)
    }

    private var themeBinding: Binding<ThemeID> {
        Binding(
            get: { themeStore.theme },
            set: { themeStore.select($0) }
        )
    }

    // MARK: - Detail

    @ViewBuilder
    private var destination: some View {
        switch navigation.route {
        case .overview:
            OverviewView(model: overview) {
                quickEntry.startExpense()
                showQuickEntry = true
            }
        case .ledger:
            LedgerView(model: ledger) { expenseID in
                quickEntry.startRefund(expenseID: expenseID)
                showQuickEntry = true
            }
        case .budgets:
            BudgetsView(model: budgets, onDelete: { budgetID in
                historyRequest = HistoryRequest(member: TrashMember(kind: .budget, id: budgetID), action: .delete)
            }) { budgetID in
                quickEntry.startExpense(budgetID: budgetID)
                showQuickEntry = true
            }
        case .categories:
            CategoriesView(model: categories)
        case .savings:
            SavingsView(model: savings)
        case .statistics:
            StatisticsView(model: statistics)
        case .recurring:
            if let recurring {
                RecurringView(service: recurring, queries: queries, session: session, now: now,
                              onDraft: onRecurringDraft, onChanged: onLedgerChanged)
            }
        case .trash:
            TrashView(model: history)
        case .settings:
            if let securityActions {
                SecuritySettingsView(actions: securityActions, biometricAvailable: biometricAvailable)
            }
        }
    }

    private var detail: some View {
        ZStack {
            destination
                .id(navigation.route)
                .transition(pageTransition)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(themeStore.palette.background)
        .animation(motion.pageAnimation, value: navigation.route)
    }

    private var pageTransition: AnyTransition {
        guard motion.allowsTranslation else { return .opacity }
        return .asymmetric(
            insertion: .offset(x: motion.horizontalOffset).combined(with: .opacity),
            removal: .offset(x: -motion.horizontalOffset).combined(with: .opacity)
        )
    }

    // MARK: - Lock

    private func lock() {
        resetForLock()
        onLock()
    }

    private func resetForLock() {
        overview.resetForLock()
        ledger.resetForLock()
        statistics.resetForLock()
        history.resetForLock()
        budgets.resetForLock()
        categories.resetForLock()
        savings.resetForLock()
        quickEntry.resetForLock()
        showQuickEntry = false
        historyRequest = nil
    }
}

/// Applies a fixed color scheme to the sidebar subtree, or leaves the system
/// appearance in place when `scheme` is `nil` (``ThemeID/systemNative``).
private struct SidebarColorScheme: ViewModifier {
    let scheme: ColorScheme?

    @ViewBuilder
    func body(content: Content) -> some View {
        if let scheme {
            content.environment(\.colorScheme, scheme)
        } else {
            content
        }
    }
}
