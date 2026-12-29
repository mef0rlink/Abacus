import { afterEach, describe, expect, it } from "vitest";

import { formatIpcError, setIpcBridgeForTest } from "./ipc/client";
import type { BootstrapState } from "./ipc/types";
import { AbacusStore } from "./state/store";

const baseBoot: BootstrapState = {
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

afterEach(() => {
  setIpcBridgeForTest(null);
});

describe("Stage 1 reliability checks (H2/H4)", () => {
  it("H2: formatIpcError maps CORRUPT_DATABASE to recovery guidance and bootstrap routes to recovery_needed", async () => {
    const msg = formatIpcError({
      code: "CORRUPT_DATABASE",
      message: "empty file",
    });
    expect(msg).toContain("异常或为空");
    expect(msg).toContain("拒绝自动新建空账");

    setIpcBridgeForTest(async (cmd) => {
      if (cmd === "bootstrap") {
        return {
          ...baseBoot,
          unlocked: false,
          today: null,
          recovery_needed: true,
          recovery_message: "主数据库文件为空（0 字节）",
        } as never;
      }
      throw new Error(`unexpected cmd: ${cmd}`);
    });
    const store = new AbacusStore();
    await store.bootstrap();
    expect(store.getState().phase).toBe("recovery_needed");
    expect(store.getState().errorMessage).toContain("0 字节");
  });

  it("H4: applyRestoredBootstrap keeps session locked when result or live bootstrap is locked", async () => {
    let overviewCalls = 0;
    setIpcBridgeForTest(async (cmd) => {
      if (cmd === "get_overview") {
        overviewCalls += 1;
        throw new Error("must not fetch overview while locked");
      }
      if (cmd === "bootstrap") {
        return { ...baseBoot, unlocked: false, today: null } as never;
      }
      throw new Error(`unexpected cmd: ${cmd}`);
    });

    const store = new AbacusStore();
    await store.applyRestoredBootstrap({ ...baseBoot, unlocked: false, today: null });
    expect(store.getState().phase).toBe("locked");
    expect(overviewCalls).toBe(0);

    // Stale unlocked:true payload when live backend is already locked must stay locked.
    await store.applyRestoredBootstrap({ ...baseBoot, unlocked: true });
    expect(store.getState().phase).toBe("locked");
    expect(overviewCalls).toBe(0);
  });

  it("H4: applyRestoredBootstrap ignores unlocked result if lock arrives mid-flight", async () => {
    let overviewCalls = 0;
    let resolveBoot!: (value: BootstrapState) => void;
    setIpcBridgeForTest(async (cmd) => {
      if (cmd === "bootstrap") {
        return new Promise<BootstrapState>((resolve) => {
          resolveBoot = resolve;
        }) as never;
      }
      if (cmd === "get_overview") {
        overviewCalls += 1;
        return {} as never;
      }
      throw new Error(`unexpected cmd: ${cmd}`);
    });

    const store = new AbacusStore();
    const pending = store.applyRestoredBootstrap({ ...baseBoot, unlocked: true });
    store.handleBackendLocked();
    resolveBoot({ ...baseBoot, unlocked: true });
    await pending;

    expect(store.getState().phase).toBe("locked");
    expect(overviewCalls).toBe(0);
  });

  it("H4: applyRestoredBootstrap transitions to ready when both restore result and live bootstrap are unlocked", async () => {
    setIpcBridgeForTest(async (cmd) => {
      if (cmd === "bootstrap") {
        return { ...baseBoot, unlocked: true } as never;
      }
      if (cmd === "get_overview") {
        return {
          revision: 1,
          today: "2026-09-22",
          month_start: "2026-09-01",
          month_end: "2026-09-30",
          month_totals: {
            gross_expense_cents: 0,
            retroactive_refunds_cents: 0,
            net_expense_cents: 0,
            total_income_cents: 0,
            net_cashflow_cents: 0,
            period_refund_arrivals_cents: 0,
          },
          savings_balance_cents: 0,
          unallocated_balance_cents: 0,
          last_7_days: [],
          active_budgets: [],
          recent_transactions: [],
          is_empty: true,
        } as never;
      }
      throw new Error(`unexpected cmd: ${cmd}`);
    });

    const store = new AbacusStore();
    await store.applyRestoredBootstrap({ ...baseBoot, unlocked: true });
    expect(store.getState().phase).toBe("ready");
    expect(store.getState().route).toBe("overview");
  });
});
