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
  funds: FundsView | null;
  categories: CategoriesView | null;
  recurring: RecurringView | null;
  statistics: StatisticsView | null;
  statsGranularity: StatisticsGranularity;
  statsAnchorDate: string;
  statsCustomStart: string;
  statsCustomEnd: string;
  trash: TrashView | null;
  securitySettings: SecuritySettingsView | null;
  reminderStatus: ReminderScheduleStatusDto | null;
}

export const LEDGER_PAGE_SIZE = 30;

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
    funds: null,
    categories: null,
    recurring: null,
    statistics: null,
    statsGranularity: "month",
    statsAnchorDate: "",
    statsCustomStart: "",
    statsCustomEnd: "",
    trash: null,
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
    this.applyBootstrapState(boot);
    if (boot.unlocked) {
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
    this.clearDataToLocked(this.state.theme, this.state.unlockFlow);
    this.setState({ phase: "locked", lockErrorMessage: null });
  }

  clearDataToLocked(theme: ThemeMode, unlockFlow: UnlockFlowState = defaultUnlockFlow()): void {
    const nextSeq = this.state.navSeq + 1;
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
      funds: null,
      categories: null,
      recurring: null,
      statistics: null,
      statsAnchorDate: "",
      statsCustomStart: "",
      statsCustomEnd: "",
      trash: null,
      securitySettings: null,
      reminderStatus: null,
    });
  }

  async setTheme(theme: ThemeMode): Promise<void> {
    const previous = this.state.theme;
    applyThemeToDocument(theme);
    this.setState({ theme });
    try {
      const saved = await ipc.setTheme(theme);
      applyThemeToDocument(saved);
      this.setState({ theme: saved });
    } catch (err) {
      applyThemeToDocument(previous);
      this.setState({ theme: previous, pageError: formatIpcError(err) });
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
        const ledger = await ipc.getLedgerPage(
          filter.kind,
          LEDGER_PAGE_SIZE,
          this.state.ledgerOffset,
          filter,
        );
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({ ledger, pageLoading: false });
      } else if (route === "budgets") {
        const budgets = await ipc.getBudgetsView();
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({ budgets, today: budgets.today, pageLoading: false });
      } else if (route === "funds") {
        const funds = await ipc.getFundsView();
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({ funds, today: funds.today, pageLoading: false });
      } else if (route === "statistics") {
        const anchor = this.state.statsAnchorDate || this.state.today;
        const statistics = await ipc.getStatisticsView({
          granularity: this.state.statsGranularity,
          anchor_date: anchor,
          custom_start:
            this.state.statsGranularity === "custom"
              ? this.state.statsCustomStart || anchor
              : null,
          custom_end:
            this.state.statsGranularity === "custom"
              ? this.state.statsCustomEnd || anchor
              : null,
        });
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({ statistics, pageLoading: false });
      } else if (route === "trash") {
        const trash = await ipc.getTrashView();
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({ trash, pageLoading: false });
      } else if (route === "recurring") {
        const recurring = await ipc.getRecurringView();
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({ recurring, today: recurring.today, pageLoading: false });
      } else if (route === "settings") {
        const [securitySettings, reminderStatus] = await Promise.all([
          ipc.getSecuritySettings(),
          ipc.getReminderStatus().catch(() => null),
        ]);
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({
          securitySettings,
          reminderStatus,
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
        const categories = await ipc.getCategoriesView();
        if (this.state.navSeq !== reqSeq || this.state.phase !== "ready") return;
        this.setState({ categories, pageLoading: false });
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
      this.setState({ pageLoading: false, pageError: formatIpcError(err) });
    }
  }
}
