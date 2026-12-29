import { formatIpcError, ipc } from "../ipc/client";
import type {
  BootstrapState,
  BudgetsView,
  CategoriesView,
  CompleteOnboardingRequest,
  FundsView,
  LedgerFilter,
  LedgerListView,
  OverviewView,
  RecurringView,
  ReminderScheduleStatusDto,
  RouteId,
  SecuritySettingsView,
  StatisticsGranularity,
  StatisticsView,
  ThemeMode,
  TransactionKind,
  TrashView,
  UnlockAttemptResult,
  UnlockFlowState,
  UnlockMethod,
} from "../ipc/types";

export type SessionPhase =
  | "loading"
  | "needs_setup"
  | "locked"
  | "lock_failed"
  | "ready"
  | "recovery_needed"
  | "error";

export function defaultUnlockFlow(): UnlockFlowState {
  return {
    biometric_available: false,
    biometric_enabled: false,
    biometric_attempt_in_flight: false,
    active_attempt_token: 0,
    consecutive_biometric_failures: 0,
    biometric_fallback_active: false,
    active_method: "password",
    focus_password_input: true,
    should_auto_prompt_biometric: false,
    last_notice: null,
  };
}

export interface AppState {
  phase: SessionPhase;
  errorMessage: string | null;
  lockErrorMessage: string | null;
  theme: ThemeMode;
  today: string;
  autoLockMinutes: number;
  biometricAvailable: boolean;
  unlockFlow: UnlockFlowState;
  unlockBusy: boolean;
  unlockError: string | null;
  route: RouteId;
  navSeq: number;
  pageLoading: boolean;
  pageError: string | null;
  overview: OverviewView | null;
  ledger: LedgerListView | null;
  ledgerKindFilter: TransactionKind | null;
  ledgerFilter: LedgerFilter;
  ledgerOffset: number;
  budgets: BudgetsView | null;
  budgetsKeyword: string;
  budgetsOffset: number;
  funds: FundsView | null;
  fundsPoolsKeyword: string;
  fundsPoolsOffset: number;
  categories: CategoriesView | null;
  categoriesKeyword: string;
  categoriesOffset: number;
  recurring: RecurringView | null;
  recurringPendingOffset: number;
  recurringRulesKeyword: string;
  recurringRulesOffset: number;
  statistics: StatisticsView | null;
  statsGranularity: StatisticsGranularity;
  statsAnchorDate: string;
  statsCustomStart: string;
  statsCustomEnd: string;
  trash: TrashView | null;
  trashOffset: number;
  securitySettings: SecuritySettingsView | null;
  reminderStatus: ReminderScheduleStatusDto | null;
}

export const LEDGER_PAGE_SIZE = 30;
export const MANAGEMENT_PAGE_SIZE = 50;
export const RECURRING_PENDING_PAGE_SIZE = 30;
export const TRASH_PAGE_SIZE = 30;

export function emptyLedgerFilter(): LedgerFilter {
  return {
    kind: null,
    start_date: null,
    end_date: null,
    category_id: null,
    budget_id: null,
    keyword: null,
  };
}

export function sameLedgerFilter(a: LedgerFilter, b: LedgerFilter): boolean {
  return (
    (a.kind ?? null) === (b.kind ?? null) &&
    (a.start_date ?? null) === (b.start_date ?? null) &&
    (a.end_date ?? null) === (b.end_date ?? null) &&
    (a.category_id ?? null) === (b.category_id ?? null) &&
    (a.budget_id ?? null) === (b.budget_id ?? null) &&
    (a.keyword ?? null) === (b.keyword ?? null)
  );
}

export function initialAppState(): AppState {
  return {
    phase: "loading",
    errorMessage: null,
    lockErrorMessage: null,
    theme: "system",
    today: "",
    autoLockMinutes: 5,
    biometricAvailable: false,
    unlockFlow: defaultUnlockFlow(),
    unlockBusy: false,
    unlockError: null,
    route: "overview",
    navSeq: 0,
    pageLoading: false,
    pageError: null,
    overview: null,
    ledger: null,
    ledgerKindFilter: null,
    ledgerFilter: emptyLedgerFilter(),
    ledgerOffset: 0,
    budgets: null,
    budgetsKeyword: "",
    budgetsOffset: 0,
    funds: null,
    fundsPoolsKeyword: "",
    fundsPoolsOffset: 0,
    categories: null,
    categoriesKeyword: "",
    categoriesOffset: 0,
    recurring: null,
    recurringPendingOffset: 0,
    recurringRulesKeyword: "",
    recurringRulesOffset: 0,
    statistics: null,
    statsGranularity: "month",
    statsAnchorDate: "",
    statsCustomStart: "",
    statsCustomEnd: "",
    trash: null,
    trashOffset: 0,
    securitySettings: null,
    reminderStatus: null,
  };
}

export function applyThemeToDocument(theme: ThemeMode): void {
  if (typeof document !== "undefined") {
    document.documentElement.dataset.theme = theme;
  }
}

type Listener = (state: AppState) => void;

export class AbacusStore {
  private state: AppState = initialAppState();
  private listeners = new Set<Listener>();
  private lockSeq = 0;
  private lastCommittedStatsQuery: {
    granularity: StatisticsGranularity;
    anchorDate: string;
    customStart: string;
    customEnd: string;
  } | null = null;

  getState(): AppState {
    return this.state;
  }

  subscribe(listener: Listener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private setState(patch: Partial<AppState>): void {
    this.state = { ...this.state, ...patch };
    for (const listener of this.listeners) {
      listener(this.state);
    }
  }

  private applyBootstrapState(boot: BootstrapState): void {
    applyThemeToDocument(boot.theme);
    const unlockFlow = boot.unlock_flow ?? defaultUnlockFlow();
    if (boot.recovery_needed) {
      this.clearDataToLocked(boot.theme, unlockFlow);
      this.setState({
        phase: "recovery_needed",
        errorMessage: boot.recovery_message ?? "检测到账本异常，请从加密备份恢复。",
        biometricAvailable: boot.biometric_available ?? false,
      });
      return;
    }
    if (!boot.initialized) {
      this.clearDataToLocked(boot.theme, unlockFlow);
      this.setState({
        phase: "needs_setup",
        biometricAvailable: boot.biometric_available ?? false,
      });
      return;
    }
    if (!boot.unlocked) {
      this.clearDataToLocked(boot.theme, unlockFlow);
      this.setState({
        biometricAvailable: boot.biometric_available ?? false,
        autoLockMinutes: boot.auto_lock_minutes ?? 5,
      });
      return;
    }
    const today = boot.today ?? "";
    this.lastCommittedStatsQuery = null;
    this.setState({
      phase: "ready",
      theme: boot.theme,
      today,
      autoLockMinutes: boot.auto_lock_minutes ?? 5,
      biometricAvailable: boot.biometric_available ?? false,
      unlockFlow,
      unlockBusy: false,
      unlockError: null,
      lockErrorMessage: null,
      statsAnchorDate: today,
      statsCustomStart: today ? `${today.slice(0, 7)}-01` : "",
      statsCustomEnd: today,
      errorMessage: null,
    });
  }

  async bootstrap(): Promise<void> {
    this.setState({ phase: "loading", errorMessage: null, lockErrorMessage: null });
    try {
      const boot = await ipc.bootstrap();
      this.applyBootstrapState(boot);
      if (boot.unlocked) {
        await this.loadRoute(this.state.route);
      }
    } catch (err) {
      this.setState({ phase: "error", errorMessage: formatIpcError(err) });
    }
  }

  async completeOnboarding(req: CompleteOnboardingRequest): Promise<void> {
    this.setState({ unlockBusy: true, unlockError: null });
    try {
      const boot = await ipc.completeOnboarding(req);
      this.applyBootstrapState(boot);
      if (boot.unlocked) {
        this.setState({ route: "overview" });
        await this.loadRoute("overview");
      }
    } catch (err) {
      this.setState({ unlockBusy: false, unlockError: formatIpcError(err) });
      throw err;
    }
  }

  private async finishUnlockAttempt(res: UnlockAttemptResult): Promise<boolean> {
    if (res.unlocked && res.bootstrap.unlocked) {
      this.applyBootstrapState(res.bootstrap);
      this.setState({ route: "overview" });
      await this.loadRoute("overview");
      return true;
    }
    this.setState({
      unlockBusy: false,
      unlockFlow: res.bootstrap.unlock_flow ?? this.state.unlockFlow,
      unlockError: res.error ? formatIpcError(res.error) : null,
    });
    return false;
  }

  async unlockWithPassword(password: string): Promise<boolean> {
    this.setState({ unlockBusy: true, unlockError: null });
    try {
      const res = await ipc.unlockWithPassword(password);
      return await this.finishUnlockAttempt(res);
    } catch (err) {
      this.setState({ unlockBusy: false, unlockError: formatIpcError(err) });
      return false;
    }
  }

  async unlockWithRecoveryKey(recoveryKey: string): Promise<boolean> {
    this.setState({ unlockBusy: true, unlockError: null });
    try {
      const res = await ipc.unlockWithRecoveryKey(recoveryKey);
      return await this.finishUnlockAttempt(res);
    } catch (err) {
      this.setState({ unlockBusy: false, unlockError: formatIpcError(err) });
      return false;
    }
  }

  async beginWindowsHelloUnlock(): Promise<boolean> {
    if (this.state.unlockBusy || this.state.phase !== "locked") return false;
    this.setState({ unlockBusy: true, unlockError: null });
    try {
      const res = await ipc.beginWindowsHelloUnlock();
      return await this.finishUnlockAttempt(res);
    } catch (err) {
      this.setState({ unlockBusy: false, unlockError: formatIpcError(err) });
      return false;
    }
  }

  async switchUnlockMethod(method: UnlockMethod): Promise<void> {
    try {
      const flow = await ipc.switchUnlockMethod(method);
      this.setState({ unlockFlow: flow, unlockError: null });
    } catch {
      this.setState({
        unlockFlow: {
          ...this.state.unlockFlow,
          active_method: method,
          focus_password_input: method === "password",
          should_auto_prompt_biometric: false,
        },
        unlockError: null,
      });
    }
  }

  async applyRestoredBootstrap(boot: BootstrapState): Promise<void> {
    const seq = this.lockSeq;
    if (!boot.unlocked || boot.recovery_needed) {
      this.applyBootstrapState(boot);
      return;
    }
    const liveBoot = await ipc.bootstrap().catch(() => null);
    if (this.lockSeq !== seq) {
      return;
    }
    const effective = liveBoot ?? boot;
    this.applyBootstrapState(effective);
    if (effective.unlocked && !effective.recovery_needed) {
      this.setState({ route: "overview" });
      await this.loadRoute("overview");
    }
  }

  /**
   * W06: Strictly distinguishes "sensitive UI cleared" from "backend DB connection released".
   * If `lock_session` IPC fails, transition to `lock_failed` with explicit alert & retry button
   * instead of claiming the database connection has been released.
   */
  async lock(): Promise<void> {
    this.lockSeq += 1;
    this.clearDataToLocked(this.state.theme, this.state.unlockFlow);
    try {
      await ipc.lockSession();
      this.setState({
        phase: "locked",
        lockErrorMessage: null,
        unlockError: null,
        unlockBusy: false,
      });
      try {
        const boot = await ipc.bootstrap();
        if (!boot.unlocked) {
          this.setState({
            unlockFlow: boot.unlock_flow ?? this.state.unlockFlow,
            biometricAvailable: boot.biometric_available ?? this.state.biometricAvailable,
          });
        }
      } catch {
        // Already confirmed locked by lockSession().
      }
    } catch (err) {
      this.setState({
        phase: "lock_failed",
        lockErrorMessage: formatIpcError(err),
        unlockBusy: false,
      });
    }
  }

  handleBackendLocked(): void {
    this.lockSeq += 1;
    this.clearDataToLocked(this.state.theme, this.state.unlockFlow);
    this.setState({ phase: "locked", lockErrorMessage: null });
  }

  clearDataToLocked(theme: ThemeMode, unlockFlow: UnlockFlowState = defaultUnlockFlow()): void {
    const nextSeq = this.state.navSeq + 1;
    this.lastCommittedStatsQuery = null;
    this.setState({
      phase: "locked",
      theme,
      today: "",
      unlockFlow,
      unlockBusy: false,
      unlockError: null,
      navSeq: nextSeq,
      pageLoading: false,
      pageError: null,
      errorMessage: null,
      overview: null,
      ledger: null,
      ledgerKindFilter: null,
      ledgerFilter: emptyLedgerFilter(),
      ledgerOffset: 0,
      budgets: null,
      budgetsKeyword: "",
      budgetsOffset: 0,
      funds: null,
      fundsPoolsKeyword: "",
      fundsPoolsOffset: 0,
      categories: null,
      categoriesKeyword: "",
      categoriesOffset: 0,
      recurring: null,
      recurringPendingOffset: 0,
      recurringRulesKeyword: "",
      recurringRulesOffset: 0,
      statistics: null,
      statsAnchorDate: "",
      statsCustomStart: "",
      statsCustomEnd: "",
      trash: null,
      trashOffset: 0,
      securitySettings: null,
      reminderStatus: null,
    });
  }

  private patchSecurityTheme(theme: ThemeMode): SecuritySettingsView | null {
    if (!this.state.securitySettings) return null;
    return {
      ...this.state.securitySettings,
      settings: {
        ...this.state.securitySettings.settings,
        appearance_theme: theme,
      },
    };
  }

  syncExternalTheme(theme: ThemeMode): void {
    applyThemeToDocument(theme);
    this.setState({
      theme,
      securitySettings: this.patchSecurityTheme(theme),
    });
  }

  async setTheme(theme: ThemeMode): Promise<void> {
    const previous = this.state.theme;
    applyThemeToDocument(theme);
    this.setState({
      theme,
      securitySettings: this.patchSecurityTheme(theme),
    });
    try {
      const saved = await ipc.setTheme(theme);
      applyThemeToDocument(saved);
      this.setState({
        theme: saved,
        securitySettings: this.patchSecurityTheme(saved),
      });
    } catch (err) {
      applyThemeToDocument(previous);
      this.setState({
        theme: previous,
        securitySettings: this.patchSecurityTheme(previous),
        pageError: formatIpcError(err),
      });
    }
  }

  async navigate(route: RouteId): Promise<void> {
    if (this.state.phase !== "ready") {
      return;
    }
    this.setState({ route, pageError: null });
    await this.loadRoute(route);
  }

  syncToday(today: string): void {
    if (this.state.phase === "ready" && today && today !== this.state.today) {
      this.setState({
        today,
        statsAnchorDate: this.state.statsAnchorDate || today,
      });
    }
  }

  async setLedgerFilter(kind: TransactionKind | null): Promise<void> {
    const nextFilter: LedgerFilter = { ...this.state.ledgerFilter, kind };
    this.setState({ ledgerKindFilter: kind, ledgerFilter: nextFilter, ledgerOffset: 0 });
    await this.loadRoute("ledger");
  }

  async applyLedgerFilter(filter: LedgerFilter): Promise<void> {
    this.setState({
      ledgerKindFilter: filter.kind,
      ledgerFilter: filter,
      ledgerOffset: 0,
    });
    await this.loadRoute("ledger");
  }

  async setLedgerOffset(offset: number): Promise<void> {
    this.setState({ ledgerOffset: Math.max(0, offset) });
    await this.loadRoute("ledger");
  }

  async setRecurringPendingOffset(offset: number): Promise<void> {
    this.setState({ recurringPendingOffset: Math.max(0, offset) });
    await this.loadRoute("recurring");
  }

  async setBudgetsQuery(keyword: string, offset: number): Promise<void> {
    this.setState({ budgetsKeyword: keyword, budgetsOffset: Math.max(0, offset) });
    await this.loadRoute("budgets");
  }

  async setCategoriesQuery(keyword: string, offset: number): Promise<void> {
    this.setState({ categoriesKeyword: keyword, categoriesOffset: Math.max(0, offset) });
    await this.loadRoute("categories");
  }

  async setFundsPoolsQuery(keyword: string, offset: number): Promise<void> {
    this.setState({ fundsPoolsKeyword: keyword, fundsPoolsOffset: Math.max(0, offset) });
    await this.loadRoute("funds");
  }

  async setRecurringRulesQuery(keyword: string, offset: number): Promise<void> {
    this.setState({ recurringRulesKeyword: keyword, recurringRulesOffset: Math.max(0, offset) });
    await this.loadRoute("recurring");
  }

  async setTrashOffset(offset: number): Promise<void> {
    this.setState({ trashOffset: Math.max(0, offset) });
    await this.loadRoute("trash");
  }

  async setStatisticsQuery(
    granularity: StatisticsGranularity,
    anchorDate: string,
    customStart: string,
    customEnd: string,
  ): Promise<void> {
    this.setState({
      statsGranularity: granularity,
      statsAnchorDate: anchorDate,
      statsCustomStart: customStart,
      statsCustomEnd: customEnd,
    });
    await this.loadRoute("statistics");
  }

  async refreshCurrent(): Promise<void> {
    if (this.state.phase !== "ready") {
      return;
    }
    await this.loadRoute(this.state.route);
  }

  /**
   * Interruptible route loader: increments `navSeq` and drops any stale response
   * if the user switched routes or locked while the IPC call was in flight.
   */
  async loadRoute(route: RouteId): Promise<void> {
    const reqSeq = this.state.navSeq + 1;
    this.setState({ navSeq: reqSeq, pageLoading: true, pageError: null });
    try {
      if (route === "overview") {
        const overview = await ipc.getOverview();
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({ overview, today: overview.today, pageLoading: false });
      } else if (route === "ledger") {
        const filter = this.state.ledgerFilter;
        const requestedOffset = this.state.ledgerOffset;
        let ledger = await ipc.getLedgerPage(
          filter.kind,
          LEDGER_PAGE_SIZE,
          requestedOffset,
          filter,
        );
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        // R23: Deleting the sole item on the last page leaves offset >= total_count.
        // Automatically clamp back to the last valid page and reload.
        if (
          ledger.total_count > 0 &&
          ledger.items.length === 0 &&
          requestedOffset >= ledger.total_count
        ) {
          const clampedOffset =
            Math.floor((ledger.total_count - 1) / ledger.limit) * ledger.limit;
          ledger = await ipc.getLedgerPage(
            filter.kind,
            LEDGER_PAGE_SIZE,
            clampedOffset,
            filter,
          );
          if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
          this.setState({ ledger, ledgerOffset: clampedOffset, pageLoading: false });
          return;
        }
        this.setState({ ledger, pageLoading: false });
      } else if (route === "budgets") {
        const budgets = await ipc.getBudgetsView(
          this.state.budgetsKeyword.trim() || null,
          MANAGEMENT_PAGE_SIZE,
          this.state.budgetsOffset,
        );
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({
          budgets,
          budgetsOffset: typeof budgets.offset === "number" ? budgets.offset : 0,
          today: budgets.today,
          pageLoading: false,
        });
      } else if (route === "funds") {
        const funds = await ipc.getFundsView(
          this.state.fundsPoolsKeyword.trim() || null,
          MANAGEMENT_PAGE_SIZE,
          this.state.fundsPoolsOffset,
        );
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({
          funds,
          fundsPoolsOffset: typeof funds.pools_offset === "number" ? funds.pools_offset : 0,
          today: funds.today,
          pageLoading: false,
        });
      } else if (route === "statistics") {
        const reqGranularity = this.state.statsGranularity;
        const reqAnchor = this.state.statsAnchorDate || this.state.today;
        const reqCustomStart = this.state.statsCustomStart;
        const reqCustomEnd = this.state.statsCustomEnd;
        const statistics = await ipc.getStatisticsView({
          granularity: reqGranularity,
          anchor_date: reqAnchor,
          custom_start:
            reqGranularity === "custom" ? reqCustomStart || reqAnchor : null,
          custom_end:
            reqGranularity === "custom" ? reqCustomEnd || reqAnchor : null,
        });
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.lastCommittedStatsQuery = {
          granularity: reqGranularity,
          anchorDate: reqAnchor,
          customStart: reqCustomStart,
          customEnd: reqCustomEnd,
        };
        this.setState({ statistics, pageLoading: false });
      } else if (route === "trash") {
        const trash = await ipc.getTrashView(TRASH_PAGE_SIZE, this.state.trashOffset);
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({
          trash,
          trashOffset: typeof trash.offset === "number" ? trash.offset : 0,
          pageLoading: false,
        });
      } else if (route === "recurring") {
        const recurring = await ipc.getRecurringView(
          RECURRING_PENDING_PAGE_SIZE,
          this.state.recurringPendingOffset,
          this.state.recurringRulesKeyword.trim() || null,
          MANAGEMENT_PAGE_SIZE,
          this.state.recurringRulesOffset,
        );
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({
          recurring,
          recurringPendingOffset: recurring.pending_offset,
          recurringRulesOffset:
            typeof recurring.rules_offset === "number" ? recurring.rules_offset : 0,
          today: recurring.today,
          pageLoading: false,
        });
      } else if (route === "settings") {
        const [securitySettings, reminderStatus] = await Promise.all([
          ipc.getSecuritySettings(),
          ipc.getReminderStatus().catch(() => null),
        ]);
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({
          securitySettings,
          reminderStatus,
          theme: securitySettings.settings.appearance_theme,
          autoLockMinutes:
            securitySettings.settings.auto_lock === "never"
              ? -1
              : securitySettings.settings.auto_lock === "immediate"
                ? 0
                : securitySettings.settings.auto_lock === "one_minute"
                  ? 1
                  : securitySettings.settings.auto_lock === "fifteen_minutes"
                    ? 15
                    : securitySettings.settings.auto_lock === "thirty_minutes"
                      ? 30
                      : 5,
          pageLoading: false,
        });
      } else {
        const categories = await ipc.getCategoriesView(
          this.state.categoriesKeyword.trim() || null,
          MANAGEMENT_PAGE_SIZE,
          this.state.categoriesOffset,
        );
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({
          categories,
          categoriesOffset: typeof categories.offset === "number" ? categories.offset : 0,
          pageLoading: false,
        });
      }
    } catch (err) {
      if (this.state.navSeq !== reqSeq) return;
      const code =
        err && typeof err === "object" && "code" in err
          ? String((err as { code: unknown }).code)
          : "";
      if (code === "DATABASE_LOCKED") {
        this.clearDataToLocked(this.state.theme);
        return;
      }
      if (route === "ledger" && this.state.ledger !== null) {
        const rollbackFilter = this.state.ledger.applied_filter ?? {
          ...emptyLedgerFilter(),
          kind: this.state.ledger.kind_filter,
        };
        this.setState({
          ledgerKindFilter: rollbackFilter.kind,
          ledgerFilter: rollbackFilter,
          ledgerOffset: this.state.ledger.offset,
          pageLoading: false,
          pageError: formatIpcError(err),
        });
        return;
      }
      if (route === "statistics" && this.state.statistics !== null && this.lastCommittedStatsQuery !== null) {
        // R24: Roll back invalid range parameters so controls and rendered charts never desync.
        const rollback = this.lastCommittedStatsQuery;
        this.setState({
          statsGranularity: rollback.granularity,
          statsAnchorDate: rollback.anchorDate,
          statsCustomStart: rollback.customStart,
          statsCustomEnd: rollback.customEnd,
          pageLoading: false,
          pageError: formatIpcError(err),
        });
        return;
      }
      this.setState({ pageLoading: false, pageError: formatIpcError(err) });
    }
  }
}
