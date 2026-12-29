import { afterEach, describe, expect, it } from "vitest";

import { setIpcBridgeForTest } from "./ipc/client";
import type {
  BootstrapState,
  LedgerListView,
  PreparedMutationDto,
  StatisticsView,
} from "./ipc/types";
import { AbacusStore, defaultUnlockFlow, emptyLedgerFilter } from "./state/store";
import {
  commitConfirmedWithRetry,
  RetryIntentCache,
  submitWithRetry,
} from "./utils/retryIntent";

afterEach(() => {
  setIpcBridgeForTest(null);
});

function makeBootstrap(): BootstrapState {
  return {
    app: "Abacus",
    version: "0.1.0",
    stage: "P7",
    currency: "CNY",
    initialized: true,
    unlocked: true,
    recovery_needed: false,
    recovery_message: null,
    theme: "system",
    today: "2026-09-22",
    unlock_flow: defaultUnlockFlow(),
    auto_lock_minutes: 5,
    biometric_available: false,
  };
}

function makeLedgerView(offset: number, totalCount: number, itemCount: number): LedgerListView {
  return {
    revision: 1,
    total_count: totalCount,
    limit: 30,
    offset,
    has_more: offset + itemCount < totalCount,
    kind_filter: null,
    applied_filter: emptyLedgerFilter(),
    totals: {
      gross_expense_cents: 0,
      retroactive_refunds_cents: 0,
      net_expense_cents: 0,
      total_income_cents: 0,
      net_cashflow_cents: 0,
      period_refund_arrivals_cents: 0,
    },
    items: Array.from({ length: itemCount }, (_, i) => ({
      id: `tx-${offset + i}`,
      kind: "expense",
      amount_cents: 100,
      occurred_at: 1,
      accounting_date: "2026-09-22",
      recorded_at: 1,
      category_id: null,
      category_name_snapshot: "未分类",
      original_expense_id: null,
      note: "",
      linked_budgets: [],
      income_allocations: [],
      refunded_cents: 0,
      refundable_cents: 100,
    })),
  };
}

function makeStatsView(startDate: string, endDate: string): StatisticsView {
  return {
    revision: 1,
    granularity: "custom",
    trend_bucket: "day",
    start_date: startDate,
    end_date: endDate,
    totals: {
      gross_expense_cents: 1000,
      retroactive_refunds_cents: 0,
      net_expense_cents: 1000,
      total_income_cents: 0,
      net_cashflow_cents: -1000,
      period_refund_arrivals_cents: 0,
    },
    trend: [],
    category_breakdown: [],
    monthly_savings: [],
  };
}

describe("Batch 2 frontend regressions (R16, R23, R24)", () => {
  it("R16 clears cached confirmation token on STALE_PLAN so retry re-prepares", async () => {
    const cache = new RetryIntentCache();
    let prepareCount = 0;
    const makeDto = (token: string): PreparedMutationDto => ({
      plan_token: token,
      expected_revision: prepareCount,
      command_kind: "record_expense",
      requires_confirmation: true,
      warnings: [],
    });

    const first = await submitWithRetry({
      cache,
      signature: "same-expense",
      makeIdempotencyKey: () => `key-${prepareCount}`,
      prepare: async () => {
        prepareCount += 1;
        return makeDto(`tok-${prepareCount}`);
      },
      commit: async () => {},
    });
    expect(first).toBe("needs_confirmation");
    const cached1 = cache.get("same-expense")!;
    expect(cached1.dto!.plan_token).toBe("tok-1");

    // External revision bump causes STALE_PLAN on confirmed commit
    await expect(
      commitConfirmedWithRetry({
        cache,
        dto: cached1.dto!,
        idempotencyKey: cached1.idempotencyKey,
        commit: async () => {
          throw { code: "STALE_PLAN", message: "stale" };
        },
      }),
    ).rejects.toMatchObject({ code: "STALE_PLAN" });
    expect(cache.get("same-expense")).toBeNull();

    // Retrying same unchanged form now prepares a fresh token (tok-2)
    const second = await submitWithRetry({
      cache,
      signature: "same-expense",
      makeIdempotencyKey: () => `key-${prepareCount}`,
      prepare: async () => {
        prepareCount += 1;
        return makeDto(`tok-${prepareCount}`);
      },
      commit: async () => {},
    });
    expect(second).toBe("needs_confirmation");
    expect(cache.get("same-expense")!.dto!.plan_token).toBe("tok-2");

    // Unknown error keeps cache intact for idempotent replay
    await expect(
      commitConfirmedWithRetry({
        cache,
        dto: cache.get("same-expense")!.dto!,
        idempotencyKey: cache.get("same-expense")!.idempotencyKey,
        commit: async () => {
          throw { code: "STORAGE_ERROR", message: "timeout" };
        },
      }),
    ).rejects.toMatchObject({ code: "STORAGE_ERROR" });
    expect(cache.get("same-expense")).not.toBeNull();
  });

  it("R23 clamps offset back to last valid page after deleting sole item on final page", async () => {
    const requestedOffsets: number[] = [];
    setIpcBridgeForTest(async <T>(cmd: string, args?: Record<string, unknown>): Promise<T> => {
      if (cmd === "bootstrap") return makeBootstrap() as T;
      if (cmd === "get_overview") {
        return {
          revision: 1,
          today: "2026-09-22",
          month_start: "2026-09-01",
          month_end: "2026-09-30",
          month_totals: makeLedgerView(0, 0, 0).totals,
          savings_balance_cents: 0,
          unallocated_balance_cents: 0,
          last_7_days: [],
          active_budgets: [],
          recent_transactions: [],
          is_empty: false,
        } as T;
      }
      if (cmd === "get_ledger_page") {
        const offset = Number(args?.offset ?? 0);
        requestedOffsets.push(offset);
        if (offset >= 30) return makeLedgerView(offset, 30, 0) as T;
        return makeLedgerView(offset, 30, 30) as T;
      }
      throw new Error(`unexpected cmd ${cmd}`);
    });

    const store = new AbacusStore();
    await store.bootstrap();
    await store.navigate("ledger");
    await store.setLedgerOffset(30);

    expect(requestedOffsets).toContain(30);
    expect(requestedOffsets[requestedOffsets.length - 1]).toBe(0);
    expect(store.getState().ledgerOffset).toBe(0);
    expect(store.getState().ledger?.items.length).toBe(30);
  });

  it("R24 rolls back invalid statistics custom range instead of showing stale chart with bad dates", async () => {
    setIpcBridgeForTest(async <T>(cmd: string, args?: Record<string, unknown>): Promise<T> => {
      if (cmd === "bootstrap") return makeBootstrap() as T;
      if (cmd === "get_overview") {
        return {
          revision: 1,
          today: "2026-09-22",
          month_start: "2026-09-01",
          month_end: "2026-09-30",
          month_totals: makeLedgerView(0, 0, 0).totals,
          savings_balance_cents: 0,
          unallocated_balance_cents: 0,
          last_7_days: [],
          active_budgets: [],
          recent_transactions: [],
          is_empty: false,
        } as T;
      }
      if (cmd === "get_statistics_view") {
        const req = args?.req as {
          granularity: string;
          custom_start?: string | null;
          custom_end?: string | null;
        };
        if (
          req.granularity === "custom" &&
          req.custom_start &&
          req.custom_end &&
          req.custom_start > req.custom_end
        ) {
          throw { code: "INVALID_DATE_RANGE", message: "start > end" };
        }
        return makeStatsView(
          req.custom_start ?? "2026-09-01",
          req.custom_end ?? "2026-09-22",
        ) as T;
      }
      throw new Error(`unexpected cmd ${cmd}`);
    });

    const store = new AbacusStore();
    await store.bootstrap();
    await store.navigate("statistics");
    await store.setStatisticsQuery("custom", "2026-09-22", "2026-09-01", "2026-09-22");
    expect(store.getState().pageError).toBeNull();

    // Now set invalid start > end
    await store.setStatisticsQuery("custom", "2026-09-22", "2026-09-29", "2026-09-22");
    expect(store.getState().pageError).toContain("日期范围不合法");
    expect(store.getState().statsCustomStart).toBe("2026-09-01");
    expect(store.getState().statsCustomEnd).toBe("2026-09-22");
    expect(store.getState().statistics?.start_date).toBe("2026-09-01");
  });
});
