import { afterEach, describe, expect, it } from "vitest";

import { setIpcBridgeForTest } from "./ipc/client";
import type {
  BootstrapState,
  CategoriesView,
  FundsView,
  OverviewView,
  StatisticsView,
  TrashView,
} from "./ipc/types";
import { AbacusStore, emptyLedgerFilter } from "./state/store";

function makeDeferred<T>() {
  let resolve!: (val: T) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const sampleBootstrap: BootstrapState = {
  app: "Abacus",
  version: "0.1.0",
  stage: "P6",
  currency: "CNY",
  initialized: true,
  unlocked: true,
  recovery_needed: false,
  recovery_message: null,
  theme: "warm",
  today: "2026-09-22",
  auto_lock_minutes: 5,
  biometric_available: false,
  unlock_flow: {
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
  },
};

const sampleOverview: OverviewView = {
  revision: 3,
  today: "2026-09-22",
  month_start: "2026-09-01",
  month_end: "2026-09-30",
  month_totals: {
    gross_expense_cents: 10000,
    retroactive_refunds_cents: 2000,
    net_expense_cents: 8000,
    total_income_cents: 50000,
    net_cashflow_cents: 42000,
    period_refund_arrivals_cents: 2000,
  },
  savings_balance_cents: 30000,
  unallocated_balance_cents: 10000,
  last_7_days: [],
  active_budgets: [],
  recent_transactions: [],
  is_empty: false,
};

const sampleCategories: CategoriesView = {
  revision: 3,
  categories: [{ id: "cat-1", name: "餐饮", is_preset: true, tx_count: 1 }],
};

const sampleFunds: FundsView = {
  revision: 3,
  today: "2026-09-22",
  savings_pool_id: "pool-savings",
  unallocated_pool_id: "pool-unallocated",
  savings_balance_cents: 30000,
  unallocated_balance_cents: 10000,
  pools: [],
  active_lots: [],
  recent_transfers: [],
};

const sampleStatistics: StatisticsView = {
  revision: 3,
  granularity: "month",
  trend_bucket: "day",
  start_date: "2026-09-01",
  end_date: "2026-09-30",
  totals: sampleOverview.month_totals,
  trend: [],
  category_breakdown: [],
  monthly_savings: [],
};

const sampleTrash: TrashView = {
  revision: 3,
  now: 1790000000,
  groups: [],
};

afterEach(() => {
  setIpcBridgeForTest(null);
});

describe("AbacusStore state machine", () => {
  it("drops stale out-of-order responses on rapid route switching", async () => {
    const slowOverview = makeDeferred<OverviewView>();
    setIpcBridgeForTest(async (cmd) => {
      if (cmd === "bootstrap") return sampleBootstrap as never;
      if (cmd === "get_overview") return slowOverview.promise as never;
      if (cmd === "get_categories_view") return sampleCategories as never;
      throw new Error(`unexpected cmd: ${cmd}`);
    });

    const store = new AbacusStore();
    const bootTask = store.bootstrap();
    // Wait a tick for bootstrap to kick off get_overview
    await Promise.resolve();
    await Promise.resolve();

    // Interrupt immediately by navigating to categories
    await store.navigate("categories");
    expect(store.getState().route).toBe("categories");
    expect(store.getState().categories?.categories[0].name).toBe("餐饮");
    expect(store.getState().pageLoading).toBe(false);

    // Now the stale overview arrives; it must be ignored
    slowOverview.resolve(sampleOverview);
    await bootTask;
    expect(store.getState().overview).toBeNull();
    expect(store.getState().route).toBe("categories");
  });

  it("clears all data immediately on lock and on DATABASE_LOCKED responses", async () => {
    let locked = false;
    setIpcBridgeForTest(async (cmd) => {
      if (cmd === "bootstrap") return sampleBootstrap as never;
      if (cmd === "lock_session") {
        locked = true;
        return undefined as never;
      }
      if (cmd === "get_overview") {
        if (locked) throw { code: "DATABASE_LOCKED", message: "locked" };
        return sampleOverview as never;
      }
      throw new Error(`unexpected cmd: ${cmd}`);
    });

    const store = new AbacusStore();
    await store.bootstrap();
    expect(store.getState().phase).toBe("ready");
    expect(store.getState().overview?.month_totals.net_expense_cents).toBe(8000);

    await store.lock();
    expect(store.getState().phase).toBe("locked");
    expect(store.getState().overview).toBeNull();
    expect(store.getState().budgets).toBeNull();
    expect(store.getState().funds).toBeNull();
    expect(store.getState().ledger).toBeNull();
    expect(store.getState().categories).toBeNull();
    expect(store.getState().statistics).toBeNull();
    expect(store.getState().trash).toBeNull();
  });

  it("loads funds route and drops stale responses on lock", async () => {
    const slowFunds = makeDeferred<FundsView>();
    setIpcBridgeForTest(async (cmd) => {
      if (cmd === "bootstrap") return sampleBootstrap as never;
      if (cmd === "get_overview") return sampleOverview as never;
      if (cmd === "get_funds_view") return slowFunds.promise as never;
      if (cmd === "lock_session") return undefined as never;
      throw new Error(`unexpected cmd: ${cmd}`);
    });

    const store = new AbacusStore();
    await store.bootstrap();
    const navTask = store.navigate("funds");
    await Promise.resolve();
    await store.lock();
    slowFunds.resolve(sampleFunds);
    await navTask;
    expect(store.getState().phase).toBe("locked");
    expect(store.getState().funds).toBeNull();
  });

  it("transitions to locked when a backend query returns DATABASE_LOCKED", async () => {
    setIpcBridgeForTest(async (cmd) => {
      if (cmd === "bootstrap") return sampleBootstrap as never;
      if (cmd === "get_overview") throw { code: "DATABASE_LOCKED", message: "locked" };
      throw new Error(`unexpected cmd: ${cmd}`);
    });

    const store = new AbacusStore();
    await store.bootstrap();
    expect(store.getState().phase).toBe("locked");
    expect(store.getState().overview).toBeNull();
  });

  it("rolls back ledger filter and offset on failed query and syncs today across midnight", async () => {
    let failRefund = false;
    setIpcBridgeForTest(async (cmd, args) => {
      if (cmd === "bootstrap") return sampleBootstrap as never;
      if (cmd === "get_overview") return sampleOverview as never;
      if (cmd === "get_ledger_page") {
        const filter = (args?.filter ?? {}) as { kind?: string | null; keyword?: string | null };
        if (failRefund && (filter.kind === "refund" || filter.keyword === "不存在")) {
          throw { code: "STORAGE_ERROR", message: "simulated read failure" };
        }
        return {
          revision: 3,
          total_count: 1,
          limit: 30,
          offset: 0,
          has_more: false,
          kind_filter: filter.kind ?? null,
          applied_filter: emptyLedgerFilter(),
          totals: sampleOverview.month_totals,
          items: [],
        } as never;
      }
      throw new Error(`unexpected cmd: ${cmd}`);
    });

    const store = new AbacusStore();
    await store.bootstrap();
    await store.navigate("ledger");
    expect(store.getState().ledgerFilter.kind).toBeNull();

    failRefund = true;
    await store.applyLedgerFilter({ ...emptyLedgerFilter(), kind: "refund", keyword: "不存在" });
    expect(store.getState().ledgerFilter).toEqual(emptyLedgerFilter());
    expect(store.getState().ledgerOffset).toBe(0);
    expect(store.getState().pageError).toContain("simulated read failure");

    // W12: syncToday updates cached Shanghai date
    store.syncToday("2026-09-23");
    expect(store.getState().today).toBe("2026-09-23");
  });

  it("loads statistics and trash routes and clears them on lock", async () => {
    setIpcBridgeForTest(async (cmd) => {
      if (cmd === "bootstrap") return sampleBootstrap as never;
      if (cmd === "get_overview") return sampleOverview as never;
      if (cmd === "get_statistics_view") return sampleStatistics as never;
      if (cmd === "get_trash_view") return sampleTrash as never;
      if (cmd === "lock_session") return undefined as never;
      throw new Error(`unexpected cmd: ${cmd}`);
    });

    const store = new AbacusStore();
    await store.bootstrap();

    await store.navigate("statistics");
    expect(store.getState().route).toBe("statistics");
    expect(store.getState().statistics?.granularity).toBe("month");

    await store.navigate("trash");
    expect(store.getState().route).toBe("trash");
    expect(store.getState().trash?.groups).toEqual([]);

    await store.lock();
    expect(store.getState().statistics).toBeNull();
    expect(store.getState().trash).toBeNull();
  });

  it("handles lock_session failure without claiming database is released (W06)", async () => {
    let shouldFail = true;
    setIpcBridgeForTest(async (cmd) => {
      if (cmd === "bootstrap") return sampleBootstrap as never;
      if (cmd === "get_overview") return sampleOverview as never;
      if (cmd === "lock_session") {
        if (shouldFail) throw { code: "STORAGE_ERROR", message: "disk busy" };
        return undefined as never;
      }
      throw new Error(`unexpected cmd: ${cmd}`);
    });

    const store = new AbacusStore();
    await store.bootstrap();
    expect(store.getState().phase).toBe("ready");

    await store.lock();
    expect(store.getState().phase).toBe("lock_failed");
    expect(store.getState().overview).toBeNull();
    expect(store.getState().lockErrorMessage).toContain("disk busy");

    shouldFail = false;
    await store.lock();
    expect(store.getState().phase).toBe("locked");
    expect(store.getState().lockErrorMessage).toBeNull();
  });

  it("routes uninitialized and recovery_needed states properly (W07/W08)", async () => {
    setIpcBridgeForTest(async (cmd) => {
      if (cmd === "bootstrap") {
        return {
          ...sampleBootstrap,
          initialized: false,
          unlocked: false,
          today: null,
        } as never;
      }
      throw new Error(`unexpected cmd: ${cmd}`);
    });
    const s1 = new AbacusStore();
    await s1.bootstrap();
    expect(s1.getState().phase).toBe("needs_setup");

    setIpcBridgeForTest(async (cmd) => {
      if (cmd === "bootstrap") {
        return {
          ...sampleBootstrap,
          initialized: true,
          unlocked: false,
          recovery_needed: true,
          recovery_message: "主数据库文件缺失",
          today: null,
        } as never;
      }
      throw new Error(`unexpected cmd: ${cmd}`);
    });
    const s2 = new AbacusStore();
    await s2.bootstrap();
    expect(s2.getState().phase).toBe("recovery_needed");
    expect(s2.getState().errorMessage).toContain("主数据库文件缺失");
  });

  it("F08: passes bounded limit/offset/keyword for management views, clamps offset, and resets on lock", async () => {
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = [];
    setIpcBridgeForTest(async (cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "bootstrap") return sampleBootstrap as never;
      if (cmd === "get_overview") return sampleOverview as never;
      if (cmd === "lock_session") return undefined as never;
      if (cmd === "get_budgets_view") {
        return {
          revision: 3,
          today: "2026-09-22",
          savings_pool_id: "pool-savings",
          unallocated_pool_id: "pool-unallocated",
          total_count: 50,
          limit: 50,
          offset: 0,
          has_more: false,
          budgets: [],
        } as never;
      }
      if (cmd === "get_categories_view") {
        return {
          revision: 3,
          total_count: 50,
          limit: 50,
          offset: 0,
          has_more: false,
          categories: [],
        } as never;
      }
      if (cmd === "get_funds_view") {
        return {
          ...sampleFunds,
          singleton_pools: [],
          pools_total_count: 52,
          pools_limit: 50,
          pools_offset: 0,
          pools_has_more: true,
        } as never;
      }
      if (cmd === "get_recurring_view") {
        return {
          revision: 3,
          today: "2026-09-22",
          rules: [],
          rules_total_count: 50,
          enabled_rules_count: 40,
          rules_limit: 50,
          rules_offset: 0,
          rules_has_more: false,
          pending_occurrences: [],
          pending_total_count: 0,
          pending_limit: 30,
          pending_offset: 0,
          pending_has_more: false,
          recent_occurrences: [],
          categories: [],
          budgets: [],
        } as never;
      }
      throw new Error(`unexpected cmd: ${cmd}`);
    });

    const store = new AbacusStore();
    await store.bootstrap();

    await store.navigate("budgets");
    await store.setBudgetsQuery("B01", 50);
    expect(store.getState().budgetsOffset).toBe(0);
    expect(
      calls.some(
        (c) =>
          c.cmd === "get_budgets_view" &&
          c.args?.keyword === "B01" &&
          c.args?.limit === 50 &&
          c.args?.offset === 50,
      ),
    ).toBe(true);

    await store.navigate("categories");
    await store.setCategoriesQuery("餐", 50);
    expect(store.getState().categoriesOffset).toBe(0);

    await store.navigate("funds");
    await store.setFundsPoolsQuery("0499", 50);
    expect(store.getState().fundsPoolsOffset).toBe(0);

    await store.navigate("recurring");
    await store.setRecurringRulesQuery("房租", 50);
    expect(store.getState().recurringRulesOffset).toBe(0);

    await store.lock();
    expect(store.getState().budgetsKeyword).toBe("");
    expect(store.getState().categoriesKeyword).toBe("");
    expect(store.getState().fundsPoolsKeyword).toBe("");
    expect(store.getState().recurringRulesKeyword).toBe("");
  });
});
