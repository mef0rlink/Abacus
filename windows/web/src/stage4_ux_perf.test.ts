import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

import {
  canSubmitQuickEntry,
  reconcileQuickEntryDraftWithMeta,
} from "./components/QuickEntryModal";
import type { PreparedMutationDto, QuickEntryMetaView } from "./ipc/types";
import {
  RetryIntentCache,
  submitSingleStepWithRetry,
  submitWithPreviewAndSingleStepRetry,
} from "./utils/retryIntent";

const SRC_ROOT = path.resolve(import.meta.dirname);

function readSrc(rel: string): string {
  return fs.readFileSync(path.join(SRC_ROOT, rel), "utf8");
}

function makeMeta(overrides: Partial<QuickEntryMetaView> = {}): QuickEntryMetaView {
  return {
    revision: 1,
    today: "2026-09-22",
    savings_pool_id: "pool-savings",
    unallocated_pool_id: "pool-unallocated",
    categories: [
      { id: "cat-1", name: "餐饮", is_preset: true, tx_count: 1 },
      { id: "cat-2", name: "交通", is_preset: true, tx_count: 0 },
    ],
    budgets: [
      {
        id: "b-1",
        pool_id: "pool-b1",
        name: "九月预算",
        amount_cents: 10000,
        total_funded_cents: 10000,
        balance_cents: 10000,
        spent_cents: 0,
        start_date: "2026-09-01",
        end_date: "2026-09-30",
        status: "active",
        is_overdraft: false,
        lifecycle_generation: 1,
        settled_carried_cents: 0,
      },
      {
        id: "b-arch",
        pool_id: "pool-barch",
        name: "八月预算",
        amount_cents: 10000,
        total_funded_cents: 10000,
        balance_cents: 0,
        spent_cents: 0,
        start_date: "2026-08-01",
        end_date: "2026-08-31",
        status: "archived",
        is_overdraft: false,
        lifecycle_generation: 1,
        settled_carried_cents: 10000,
      },
    ],
    refundable_expenses: [
      {
        id: "exp-1",
        accounting_date: "2026-09-22",
        category_name_snapshot: "餐饮",
        amount_cents: 1234,
        refunded_cents: 0,
        refundable_cents: 1234,
        note: "午餐",
        linked_budget_names: ["九月预算"],
      },
    ],
    ...overrides,
  };
}

function makeDto(token: string, requiresConfirmation = false): PreparedMutationDto {
  return {
    plan_token: token,
    expected_revision: 1,
    command_kind: "record_expense",
    requires_confirmation: requiresConfirmation,
    warnings: [],
  };
}

describe("Stage 4 UX and perf tests (N5, N6, H5)", () => {
  it("N5: exposes newly added expense from other window while preserving draft fields", () => {
    const meta = makeMeta();
    const reconciled = reconcileQuickEntryDraftWithMeta(
      {
        accountingDate: "2026-09-20",
        dateTouched: true,
        categoryId: "cat-1",
        selectedBudgetIds: ["b-1"],
        splits: [{ id: "split-1", targetPoolId: "pool-b1", amountYuan: "12.34" }],
        refundExpenseId: "",
        initialRefundExpenseId: null,
      },
      meta,
    );

    expect(reconciled.accountingDate).toBe("2026-09-20");
    expect(reconciled.categoryId).toBe("cat-1");
    expect(reconciled.selectedBudgetIds).toEqual(["b-1"]);
    expect(reconciled.splits).toEqual([
      { id: "split-1", targetPoolId: "pool-b1", amountYuan: "12.34" },
    ]);
    expect(reconciled.refundExpenseId).toBe("exp-1");
    expect(reconciled.invalidRefundExpense).toBe(false);
    expect(reconciled.invalidCategory).toBe(false);
    expect(reconciled.removedBudgetIds).toEqual([]);
    expect(reconciled.invalidSplitRowIds).toEqual([]);
  });

  it("N5: keeps untouched date synced and never mis-selects another refund expense when selected disappears", () => {
    const metaWithTwo = makeMeta({
      today: "2026-09-23",
      refundable_expenses: [
        {
          id: "exp-other",
          accounting_date: "2026-09-23",
          category_name_snapshot: "交通",
          amount_cents: 500,
          refunded_cents: 0,
          refundable_cents: 500,
          note: "地铁",
          linked_budget_names: [],
        },
      ],
    });

    const reconciled = reconcileQuickEntryDraftWithMeta(
      {
        accountingDate: "2026-09-22",
        dateTouched: false,
        categoryId: "cat-deleted",
        selectedBudgetIds: ["b-1", "b-deleted"],
        splits: [{ id: "s1", targetPoolId: "pool-barch", amountYuan: "5.00" }],
        refundExpenseId: "exp-1",
        initialRefundExpenseId: null,
      },
      metaWithTwo,
    );

    expect(reconciled.accountingDate).toBe("2026-09-23");
    expect(reconciled.refundExpenseId).toBe("exp-1");
    expect(reconciled.invalidRefundExpense).toBe(true);
    expect(reconciled.invalidCategory).toBe(true);
    expect(reconciled.selectedBudgetIds).toEqual(["b-1"]);
    expect(reconciled.removedBudgetIds).toEqual(["b-deleted"]);
    expect(reconciled.invalidSplitRowIds).toEqual(["s1"]);
    expect(reconciled.splits[0].targetPoolId).toBe("pool-barch");

    // Guard blocks submit on invalid selection for every affected tab
    expect(canSubmitQuickEntry("refund", true, false, false, false)).toBe(false);
    expect(canSubmitQuickEntry("expense", true, false, false, false, true, false)).toBe(false);
    expect(canSubmitQuickEntry("income", true, false, false, false, false, true)).toBe(false);

    // 2-step sequence: exp-1 disappears leaving empty list, then exp-3 appears -> still must not mis-select exp-3
    const step1 = reconcileQuickEntryDraftWithMeta(
      {
        accountingDate: "2026-09-22",
        dateTouched: false,
        categoryId: "",
        selectedBudgetIds: [],
        splits: [],
        refundExpenseId: "exp-1",
        initialRefundExpenseId: null,
      },
      makeMeta({ refundable_expenses: [] }),
    );
    expect(step1.refundExpenseId).toBe("exp-1");
    expect(step1.invalidRefundExpense).toBe(true);

    const step2 = reconcileQuickEntryDraftWithMeta(
      {
        accountingDate: "2026-09-22",
        dateTouched: false,
        categoryId: "",
        selectedBudgetIds: [],
        splits: [],
        refundExpenseId: step1.refundExpenseId,
        initialRefundExpenseId: null,
      },
      makeMeta({
        refundable_expenses: [
          {
            id: "exp-3",
            accounting_date: "2026-09-23",
            category_name_snapshot: "餐饮",
            amount_cents: 800,
            refunded_cents: 0,
            refundable_cents: 800,
            note: "新支出",
            linked_budget_names: [],
          },
        ],
      }),
    );
    expect(step2.refundExpenseId).toBe("exp-1");
    expect(step2.invalidRefundExpense).toBe(true);
  });

  it("N5: standalone window listens for ledger changes and passes syncTrigger without remounting on theme", () => {
    const winApp = readSrc("QuickEntryWindowApp.tsx");
    expect(winApp).toContain("listenLedgerChanged");
    expect(winApp).toContain("syncTrigger={ledgerSyncTick}");
    expect(winApp).not.toContain("key={boot.theme}");
  });

  it("N6: restore completion UIs surface launch_auth_reset_to_required notice", () => {
    for (const rel of [
      "pages/SettingsPage.tsx",
      "pages/LockPage.tsx",
      "pages/OnboardingPage.tsx",
      "App.tsx",
    ]) {
      expect(readSrc(rel), `${rel} must surface N6 reset notice`).toContain(
        "launch_auth_reset_to_required",
      );
    }
  });

  it("H5: submitSingleStepWithRetry commits once, replays identical key on lost receipt, and handles overdraft/STALE_PLAN", async () => {
    const cache = new RetryIntentCache();
    let keySeq = 0;
    const keys: string[] = [];
    let mode: "lost" | "ok" | "overdraft" | "stale" = "lost";

    const run = (allowAuto: boolean) =>
      submitSingleStepWithRetry({
        cache,
        signature: "exp:10.00",
        makeIdempotencyKey: () => `k-${++keySeq}`,
        execute: async (key) => {
          keys.push(key);
          if (mode === "lost") {
            throw { code: "STORAGE_ERROR", message: "lost receipt" };
          }
          if (mode === "stale") {
            throw { code: "STALE_PLAN", message: "stale" };
          }
          if (mode === "overdraft") {
            return { status: "needs_confirmation", prepared: makeDto("tok-ov", true) };
          }
          return {
            status: "committed",
            result: { operation_id: "op-1", revision: 2, idempotent_replay: true },
          };
        },
        commit: async () => {},
        allowAutoReprepareOnStale: allowAuto,
      });

    await expect(run(true)).rejects.toMatchObject({ code: "STORAGE_ERROR" });
    mode = "ok";
    await expect(run(true)).resolves.toBe("committed");
    expect(keys).toEqual(["k-1", "k-1"]);
    expect(cache.get("exp:10.00")).toBeNull();

    // Overdraft needs confirmation -> cancel before commit clears cache
    mode = "overdraft";
    await expect(run(true)).resolves.toBe("needs_confirmation");
    expect(cache.get("exp:10.00")?.dto?.plan_token).toBe("tok-ov");
    cache.clearIfUncommitted();
    expect(cache.get("exp:10.00")).toBeNull();

    // STALE_PLAN with allowAuto=false preserves cache entry? No, edits propagate error cleanly.
    mode = "stale";
    await expect(run(false)).rejects.toMatchObject({ code: "STALE_PLAN" });
  });

  it("H5 + H1: submitWithPreviewAndSingleStepRetry replays lost receipt without re-previewing", async () => {
    const cache = new RetryIntentCache();
    let previewCalls = 0;
    let execKeys: string[] = [];
    let failFirst = true;

    const run = () =>
      submitWithPreviewAndSingleStepRetry({
        cache,
        signature: "retro:9.99",
        makeIdempotencyKey: () => `retro-k-${previewCalls}`,
        preview: async () => {
          previewCalls += 1;
          return { revision: 3 };
        },
        revisionOf: (p) => p.revision,
        needsInteractivePreview: () => false,
        onInteractivePreview: () => {},
        execute: async (key) => {
          execKeys.push(key);
          if (failFirst) {
            failFirst = false;
            throw { code: "STORAGE_ERROR", message: "dropped" };
          }
          return {
            status: "committed",
            result: { operation_id: "op-r", revision: 4, idempotent_replay: true },
          };
        },
        commit: async () => {},
      });

    await expect(run()).rejects.toMatchObject({ code: "STORAGE_ERROR" });
    await expect(run()).resolves.toBe("committed");
    expect(previewCalls).toBe(1);
    expect(execKeys).toEqual(["retro-k-1", "retro-k-1"]);
  });

  it("H5: interactive forms use single-step save_* IPC methods", () => {
    const qe = readSrc("components/QuickEntryModal.tsx");
    expect(qe).toContain("ipc.saveExpense(");
    expect(qe).toContain("ipc.saveIncome(");
    expect(qe).toContain("ipc.saveRefund(");
    expect(qe).toContain("ipc.saveExpenseRetroactive(");
    expect(readSrc("pages/BudgetsPage.tsx")).toContain("ipc.saveCreateBudget(");
    expect(readSrc("pages/BudgetsPage.tsx")).toContain("ipc.saveUpdateBudget(");
    expect(readSrc("pages/FundsPage.tsx")).toContain("ipc.saveTransferFunds(");
    expect(readSrc("pages/CategoriesPage.tsx")).toContain("ipc.saveCreateCategory(");
  });
});
