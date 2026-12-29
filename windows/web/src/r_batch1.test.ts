import { afterEach, describe, expect, it } from "vitest";

import { formatIpcError, setIpcBridgeForTest } from "./ipc/client";
import type { BootstrapState, SecuritySettingsView } from "./ipc/types";
import {
  applySessionLockedToBootstrap,
  mergeLockedBootstrapSnapshot,
} from "./QuickEntryWindowApp";
import { RestorePreviewGuard } from "./pages/SettingsPage";
import { AbacusStore } from "./state/store";

const sampleBoot: BootstrapState = {
  app: "Abacus",
  version: "0.1.0",
  stage: "P7",
  currency: "CNY",
  initialized: true,
  unlocked: true,
  recovery_needed: false,
  recovery_message: null,
  theme: "system",
  today: "2026-10-09",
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

describe("Batch 1 regression checks (R03/R04/R05/R11/R28)", () => {
  it("R03/R04: quick-entry lock transition immediately clears unlocked state and never re-unlocks", () => {
    const locked = applySessionLockedToBootstrap(sampleBoot);
    expect(locked?.unlocked).toBe(false);
    expect(locked?.today).toBeNull();

    // Even if a stale bootstrap response returns unlocked:true, merge keeps it locked
    const merged = mergeLockedBootstrapSnapshot(locked, {
      ...sampleBoot,
      unlocked: true,
      today: "2026-10-09",
    });
    expect(merged.unlocked).toBe(false);
    expect(merged.today).toBeNull();
  });

  it("R05: RestorePreviewGuard invalidates stale async preview responses on path/password changes", () => {
    const guard = new RestorePreviewGuard();
    const tokenA = guard.begin();
    expect(guard.isCurrent(tokenA)).toBe(true);

    // User changes path or password before A finishes
    guard.invalidate();
    expect(guard.isCurrent(tokenA)).toBe(false);

    // New preview B starts; stale A remains rejected
    const tokenB = guard.begin();
    expect(guard.isCurrent(tokenA)).toBe(false);
    expect(guard.isCurrent(tokenB)).toBe(true);
  });

  it("R11: formatIpcError shields raw SQLite errors from users", () => {
    const msg = formatIpcError({
      code: "STORAGE_ERROR",
      message: "ambiguous column name: id in SELECT * FROM transactions",
    });
    expect(msg).not.toContain("ambiguous column");
    expect(msg).not.toContain("SELECT");
    expect(msg).toContain("本地账本读写异常");

    const fileChanged = formatIpcError({
      code: "BACKUP_FILE_CHANGED",
      message: "changed",
    });
    expect(fileChanged).toContain("重新验证并预览");
  });

  it("R28: AbacusStore.setTheme keeps securitySettings.settings.appearance_theme in sync", async () => {
    const settingsView: SecuritySettingsView = {
      has_backup_password: false,
      biometric_available: false,
      settings: {
        require_authentication_at_launch: true,
        auto_lock: "five_minutes",
        windows_hello_enabled: false,
        automatic_backup: false,
        backup_frequency: "daily",
        backup_hour: 22,
        backup_minute: 0,
        backup_directory: null,
        last_backup_at: null,
        automatic_backup_enabled_at: null,
        appearance_theme: "system",
        daily_reminder_enabled: false,
        empty_day_reminder_enabled: false,
        reminder_hour: 21,
        reminder_minute: 0,
        global_hotkey_enabled: true,
        minimize_to_tray_on_close: false,
      },
    };
    setIpcBridgeForTest(async (cmd, args) => {
      if (cmd === "bootstrap") return sampleBoot as never;
      if (cmd === "get_overview") {
        return {
          revision: 1,
          today: "2026-10-09",
          month_start: "2026-10-01",
          month_end: "2026-10-31",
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
      if (cmd === "get_security_settings") return settingsView as never;
      if (cmd === "get_reminder_status") {
        return {
          daily_reminder_enabled: false,
          empty_day_reminder_enabled: false,
          reminder_hour: 21,
          reminder_minute: 0,
          has_record_today: false,
          next_fire_at_unix: null,
          next_fire_kind: null,
          next_fire_preview_body: null,
        } as never;
      }
      if (cmd === "set_theme") return args?.theme as never;
      throw new Error(`unexpected cmd: ${cmd}`);
    });

    const store = new AbacusStore();
    await store.bootstrap();
    await store.navigate("settings");
    expect(store.getState().securitySettings?.settings.appearance_theme).toBe("system");

    await store.setTheme("dark");
    expect(store.getState().theme).toBe("dark");
    expect(store.getState().securitySettings?.settings.appearance_theme).toBe("dark");
  });
});
