import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

import {
  buildBoundedPoolSelectOptions,
  buildIncomeSplitRowBudgets,
  mergePinnedBudgets,
  mergePinnedCategories,
  nextOptionPageOffset,
  shouldShowOptionPager,
} from "./components/OptionPickers";
import {
  canSubmitQuickEntry,
  expenseTouchesArchivedBudget,
  reconcileQuickEntryDraftWithMeta,
  submitQuickEntryExpenseWithFallback,
} from "./components/QuickEntryModal";
import { resolveInvalidLinkedBudgets } from "./components/TransactionEditModal";
import { setIpcBridgeForTest } from "./ipc/client";
import type {
  BudgetSummaryDto,
  CategoryItemDto,
  MutationImpactPreviewDto,
  QuickEntryMetaView,
} from "./ipc/types";
import { AbacusStore, TRASH_PAGE_SIZE } from "./state/store";
import { RetryIntentCache, submitSingleStepWithRetry } from "./utils/retryIntent";

const SRC_ROOT = path.resolve(import.meta.dirname);

function readSrc(rel: string): string {
  return fs.readFileSync(path.join(SRC_ROOT, rel), "utf8");
}

function makeCat(id: string, name: string): CategoryItemDto {
  return { id, name, is_preset: false, tx_count: 0 };
}

function makeBudget(id: string, name: string): BudgetSummaryDto {
  return {
    id,
    pool_id: `pool-${id}`,
    name,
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
  };
}

describe("Stage 5 H6 bounded option pickers & trash pagination", () => {
  it("shows pager only when count exceeds page size, offset > 0, hasMore, or keyword active", () => {
    expect(shouldShowOptionPager(10, 50, false, 0, "")).toBe(false);
    expect(shouldShowOptionPager(51, 50, true, 0, "")).toBe(true);
    expect(shouldShowOptionPager(10, 50, false, 50, "")).toBe(true);
    expect(shouldShowOptionPager(5, 50, false, 0, "餐饮")).toBe(true);
  });

  it("computes next/prev page offsets safely", () => {
    expect(nextOptionPageOffset(0, 50, "prev", true)).toBe(0);
    expect(nextOptionPageOffset(0, 50, "next", true)).toBe(50);
    expect(nextOptionPageOffset(50, 50, "next", false)).toBe(50);
    expect(nextOptionPageOffset(50, 50, "prev", false)).toBe(0);
  });

  it("merges pinned categories and budgets without duplicates across pagination", () => {
    const mergedCats = mergePinnedCategories(
      [makeCat("c1", "餐饮"), makeCat("c2", "交通")],
      [makeCat("c2", "交通"), makeCat("c99", "远端分类")],
    );
    expect(mergedCats.map((c) => c.id)).toEqual(["c1", "c2", "c99"]);

    const mergedBudgets = mergePinnedBudgets(
      [makeBudget("b1", "预算1")],
      [makeBudget("b1", "预算1"), makeBudget("b99", "远端预算")],
    );
    expect(mergedBudgets.map((b) => b.id)).toEqual(["b1", "b99"]);
  });

  it("merges page-2 selected category into meta without false invalidation while still flagging deleted IDs", () => {
    const baseMeta: QuickEntryMetaView = {
      revision: 1,
      today: "2026-09-22",
      savings_pool_id: "pool-s",
      unallocated_pool_id: "pool-u",
      categories: [makeCat("c1", "餐饮")],
      categories_total_count: 80,
      categories_has_more: true,
      budgets: [makeBudget("b1", "预算1")],
      budgets_total_count: 80,
      budgets_has_more: true,
      refundable_expenses: [],
    };
    const mergedMeta: QuickEntryMetaView = {
      ...baseMeta,
      categories: mergePinnedCategories(baseMeta.categories, [makeCat("c75", "页2分类")]),
    };

    const okDraft = reconcileQuickEntryDraftWithMeta(
      {
        accountingDate: "2026-09-22",
        dateTouched: false,
        categoryId: "c75",
        selectedBudgetIds: [],
        splits: [{ id: "s1", targetPoolId: "pool-s", amountYuan: "" }],
        refundExpenseId: "",
        initialRefundExpenseId: null,
      },
      mergedMeta,
    );
    expect(okDraft.invalidCategory).toBe(false);
    expect(canSubmitQuickEntry("expense", true, false, false, false, okDraft.invalidCategory, false)).toBe(true);

    const deletedDraft = reconcileQuickEntryDraftWithMeta(
      {
        accountingDate: "2026-09-22",
        dateTouched: false,
        categoryId: "c-deleted",
        selectedBudgetIds: [],
        splits: [{ id: "s1", targetPoolId: "pool-s", amountYuan: "" }],
        refundExpenseId: "",
        initialRefundExpenseId: null,
      },
      mergedMeta,
    );
    expect(deletedDraft.invalidCategory).toBe(true);
    expect(canSubmitQuickEntry("expense", true, false, false, false, deletedDraft.invalidCategory, false)).toBe(false);
  });

  it("wires bounded pickers across LedgerPage, QuickEntryModal, TransactionEditModal, and RecurringPage", () => {
    expect(readSrc("pages/LedgerPage.tsx")).toContain("BoundedCategorySelect");
    expect(readSrc("pages/LedgerPage.tsx")).toContain("BoundedBudgetSelect");
    expect(readSrc("components/QuickEntryModal.tsx")).toContain("BoundedCategorySelect");
    expect(readSrc("components/QuickEntryModal.tsx")).toContain("BoundedBudgetMultiSelect");
    expect(readSrc("components/TransactionEditModal.tsx")).toContain("BoundedCategorySelect");
    expect(readSrc("components/TransactionEditModal.tsx")).toContain("BoundedBudgetMultiSelect");
    expect(readSrc("pages/RecurringPage.tsx")).toContain("BoundedCategorySelect");
    expect(readSrc("pages/RecurringPage.tsx")).toContain("BoundedBudgetMultiSelect");
    expect(readSrc("pages/TrashPage.tsx")).toContain("onPageChange");
  });

  it("AbacusStore requests paged trash view and clamps returned offset", async () => {
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = [];
    setIpcBridgeForTest(async (cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "bootstrap") {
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
        } as never;
      }
      if (cmd === "get_overview") {
        return {
          revision: 1,
          today: "2026-09-22",
          month_start: "2026-09-01",
          month_end: "2026-09-30",
          month_totals: {
            gross_expense_cents: "0",
            retroactive_refunds_cents: "0",
            net_expense_cents: "0",
            total_income_cents: "0",
            net_cashflow_cents: "0",
            period_refund_arrivals_cents: "0",
          },
          savings_balance_cents: "0",
          unallocated_balance_cents: "0",
          last_7_days: [],
          active_budgets: [],
          recent_transactions: [],
          is_empty: true,
        } as never;
      }
      if (cmd === "get_trash_view") {
        const requestedOffset = Number(args?.offset ?? 0);
        return {
          revision: 1,
          now: 1790054100,
          total_count: 75,
          limit: TRASH_PAGE_SIZE,
          offset: requestedOffset >= 75 ? 60 : requestedOffset,
          has_more: requestedOffset < 60,
          groups: [],
        } as never;
      }
      throw new Error(`unexpected cmd: ${cmd}`);
    });

    const store = new AbacusStore();
    await store.bootstrap();
    await store.navigate("trash");
    await store.setTrashOffset(90);

    expect(calls.some((c) => c.cmd === "get_trash_view" && c.args?.limit === TRASH_PAGE_SIZE && c.args?.offset === 90)).toBe(true);
    expect(store.getState().trashOffset).toBe(60);
    setIpcBridgeForTest(null);
  });

  it("F05 + X2: protects 205 valid budgets, in-flight page-2 selections, and truncated IDs while intercepting real deletions", () => {
    const all205 = Array.from({ length: 205 }, (_, i) => makeBudget(`B${i}`, `预算${i}`));
    const meta205: QuickEntryMetaView = {
      revision: 2,
      today: "2026-09-22",
      savings_pool_id: "pool-s",
      unallocated_pool_id: "pool-u",
      categories: [makeCat("c1", "餐饮")],
      budgets: all205,
      refundable_expenses: [],
      missing_selected_category_ids: [],
      missing_selected_budget_ids: [],
      missing_selected_pool_ids: [],
      selected_ids_truncated: false,
    };
    const draft205 = reconcileQuickEntryDraftWithMeta(
      {
        accountingDate: "2026-09-22",
        dateTouched: false,
        categoryId: "",
        selectedBudgetIds: all205.map((b) => b.id),
        splits: [{ id: "s1", targetPoolId: "pool-s", amountYuan: "" }],
        refundExpenseId: "",
        initialRefundExpenseId: null,
      },
      meta205,
      {
        categoryId: "",
        selectedBudgetIds: all205.map((b) => b.id),
        splitPoolIds: ["pool-s"],
        refundExpenseId: "",
      },
    );
    expect(draft205.selectedBudgetIds).toHaveLength(205);
    expect(draft205.removedBudgetIds).toEqual([]);

    // In-flight refresh race: request had none of the page-2 selections, response returns page 1 only.
    const page1Meta: QuickEntryMetaView = {
      revision: 3,
      today: "2026-09-22",
      savings_pool_id: "pool-s",
      unallocated_pool_id: "pool-u",
      categories: [makeCat("c1", "餐饮")],
      budgets: [makeBudget("B001", "首页预算")],
      refundable_expenses: [],
      missing_selected_category_ids: [],
      missing_selected_budget_ids: [],
      missing_selected_pool_ids: [],
      selected_ids_truncated: false,
    };
    const raced = reconcileQuickEntryDraftWithMeta(
      {
        accountingDate: "2026-09-22",
        dateTouched: false,
        categoryId: "K060",
        selectedBudgetIds: ["B055"],
        splits: [{ id: "s1", targetPoolId: "pool-P055", amountYuan: "10.00" }],
        refundExpenseId: "",
        initialRefundExpenseId: null,
      },
      page1Meta,
      {
        categoryId: "",
        selectedBudgetIds: [],
        splitPoolIds: ["pool-s"],
        refundExpenseId: "",
      },
    );
    expect(raced.selectedBudgetIds).toEqual(["B055"]);
    expect(raced.removedBudgetIds).toEqual([]);
    expect(raced.invalidCategory).toBe(false);
    expect(raced.invalidSplitRowIds).toEqual([]);
    expect(
      canSubmitQuickEntry(
        "income",
        true,
        false,
        false,
        false,
        raced.invalidCategory,
        raced.invalidSplitRowIds.length > 0,
      ),
    ).toBe(true);

    // Real cross-window deletion (included in request AND reported in missing_selected_*) still intercepted.
    const deletedMeta: QuickEntryMetaView = {
      ...page1Meta,
      missing_selected_category_ids: ["K060"],
      missing_selected_budget_ids: ["B055"],
      missing_selected_pool_ids: ["pool-P055"],
    };
    const intercepted = reconcileQuickEntryDraftWithMeta(
      {
        accountingDate: "2026-09-22",
        dateTouched: false,
        categoryId: "K060",
        selectedBudgetIds: ["B055"],
        splits: [{ id: "s1", targetPoolId: "pool-P055", amountYuan: "10.00" }],
        refundExpenseId: "",
        initialRefundExpenseId: null,
      },
      deletedMeta,
      {
        categoryId: "K060",
        selectedBudgetIds: ["B055"],
        splitPoolIds: ["pool-P055"],
        refundExpenseId: "",
      },
    );
    expect(intercepted.removedBudgetIds).toEqual(["B055"]);
    expect(intercepted.invalidCategory).toBe(true);
    expect(intercepted.invalidSplitRowIds).toEqual(["s1"]);

    // Truncated selection keeps unverified beyond-cap IDs.
    const truncatedMeta: QuickEntryMetaView = {
      ...page1Meta,
      selected_ids_truncated: true,
    };
    const keptTruncated = reconcileQuickEntryDraftWithMeta(
      {
        accountingDate: "2026-09-22",
        dateTouched: false,
        categoryId: "",
        selectedBudgetIds: ["B-OVER-CAP"],
        splits: [{ id: "s1", targetPoolId: "pool-s", amountYuan: "" }],
        refundExpenseId: "",
        initialRefundExpenseId: null,
      },
      truncatedMeta,
      {
        categoryId: "",
        selectedBudgetIds: ["B-OVER-CAP"],
        splitPoolIds: ["pool-s"],
        refundExpenseId: "",
      },
    );
    expect(keptTruncated.selectedBudgetIds).toEqual(["B-OVER-CAP"]);
    expect(keptTruncated.removedBudgetIds).toEqual([]);

    // TransactionEditModal resolveInvalidLinkedBudgets handles >200 valid links and real deletions.
    const links205 = all205.map((b) => ({
      budget_id: b.id,
      budget_name: b.name,
      is_deleted: false,
    }));
    expect(resolveInvalidLinkedBudgets(links205, links205.map((l) => l.budget_id), meta205)).toEqual([]);
    expect(
      resolveInvalidLinkedBudgets(
        [
          { budget_id: "B-OVER-CAP", budget_name: "超上限", is_deleted: false },
          { budget_id: "B-DEL", budget_name: "已删", is_deleted: true },
        ],
        ["B-OVER-CAP", "B-DEL"],
        truncatedMeta,
      ).map((x) => x.budget_id),
    ).toEqual(["B-DEL"]);
  });

  it("F06: routes off-page archived budget via knownBudgetsById and falls back on REPLACEMENT_SELECTION_REQUIRED with H1 retry", async () => {
    const oldAug: BudgetSummaryDto = {
      ...makeBudget("OLD-AUG", "OLD-AUG"),
      start_date: "2026-08-01",
      end_date: "2026-08-31",
      status: "archived",
      balance_cents: 0,
      settled_carried_cents: 10000,
    };
    const knownMap = new Map<string, BudgetSummaryDto>([[oldAug.id, oldAug]]);
    expect(expenseTouchesArchivedBudget(["OLD-AUG"], [makeBudget("B1", "首页")], knownMap)).toBe(true);
    expect(expenseTouchesArchivedBudget(["B1"], [makeBudget("B1", "首页")], knownMap)).toBe(false);

    const fakePreview: MutationImpactPreviewDto = {
      revision: 7,
      is_feasible: true,
      blocking_reason: null,
      requires_replacement_selection: true,
      recovery_previews: [],
      overdraft_warnings: [],
    };
    const cache = new RetryIntentCache();
    let previewCalls = 0;
    let shownPreview: MutationImpactPreviewDto | null = null;
    const outcome = await submitQuickEntryExpenseWithFallback({
      cache,
      expReq: {
        amount_yuan: "9.99",
        accounting_date: "2026-08-18",
        category_id: "cat-1",
        budget_ids: ["OLD-AUG"],
        note: "补记",
      },
      touchesArchived: false,
      makeExpenseKey: () => "k-exp-1",
      makeRetroKey: () => "k-retro-1",
      saveExpense: async () => {
        throw { code: "REPLACEMENT_SELECTION_REQUIRED", message: "need repl" };
      },
      previewRetroactive: async () => {
        previewCalls += 1;
        return fakePreview;
      },
      saveExpenseRetroactive: async () => {
        throw new Error("should stop at interactive preview");
      },
      commit: async () => {},
      onInteractivePreview: (p) => {
        shownPreview = p;
      },
      onNeedsConfirmation: () => {},
    });
    expect(outcome).toBe("needs_preview");
    expect(previewCalls).toBe(1);
    expect(shownPreview).toEqual(fakePreview);

    // H1 lost receipt retry after selecting replacement lot reuses exact idempotencyKey & revision.
    const seenKeys: string[] = [];
    const seenRevs: Array<number | null> = [];
    let failFirst = true;
    const runConfirm = () =>
      submitSingleStepWithRetry({
        cache,
        signature: "retro-repl-999",
        makeIdempotencyKey: () => "k-repl-1",
        expectedRevision: fakePreview.revision,
        execute: async (key, rev) => {
          seenKeys.push(key);
          seenRevs.push(rev);
          if (failFirst) {
            failFirst = false;
            throw { code: "STORAGE_ERROR", message: "lost receipt" };
          }
          return {
            status: "committed",
            result: { operation_id: "op-1", revision: 8, idempotent_replay: true },
          };
        },
        commit: async () => {},
        allowAutoReprepareOnStale: false,
      });
    await expect(runConfirm()).rejects.toMatchObject({ code: "STORAGE_ERROR" });
    await expect(runConfirm()).resolves.toBe("committed");
    expect(seenKeys).toEqual(["k-repl-1", "k-repl-1"]);
    expect(seenRevs).toEqual([7, 7]);
  });

  it("F11 + X3: keeps frozen edit base revisions wired across BudgetsPage, App, TransactionEditModal, and CategoriesPage", () => {
    const budgetsSrc = readSrc("pages/BudgetsPage.tsx");
    expect(budgetsSrc).not.toContain("setEditingBaseRevision(preview.revision)");
    expect(budgetsSrc).toContain("hasBudgetPreviewRevisionConflict");
    expect(budgetsSrc).toContain("disabled={submitting || outOfRangeRevisionConflict}");

    const appSrc = readSrc("App.tsx");
    expect(appSrc).toContain("createFrozenTransactionEditSession");
    expect(appSrc).toContain("baseRevision={editingTx.baseRevision}");
    expect(appSrc).not.toContain("baseRevision={state.ledger?.revision ?? null}");

    const editSrc = readSrc("components/TransactionEditModal.tsx");
    expect(editSrc).toContain("frozenBaseRevisionRef");

    const catSrc = readSrc("pages/CategoriesPage.tsx");
    expect(catSrc).toContain("editingBaseRevision");
    expect(catSrc).toContain("deletingBaseRevision");
    expect(catSrc).toContain("const baseRev = editingBaseRevision;");
    expect(catSrc).toContain("const baseRev = deletingBaseRevision;");
  });

  it("F07: separates income search page results from meta.budgets and retained per-row selections", () => {
    const all61 = Array.from({ length: 61 }, (_, i) =>
      makeBudget(`B${String(i).padStart(3, "0")}`, `B${String(i).padStart(3, "0")}`),
    );
    const page1 = all61.slice(0, 50);
    const b014 = all61[14];
    const b060 = all61[60];
    const knownByPool = new Map<string, BudgetSummaryDto>([
      ...page1.map((b) => [b.pool_id, b] as const),
      [b060.pool_id, b060],
    ]);

    // Initial page 1: 50 budgets.
    expect(
      buildIncomeSplitRowBudgets({
        baseBudgets: page1,
        searchPageBudgets: null,
        knownBudgetsByPoolId: knownByPool,
        rowTargetPoolId: "pool-s",
        savingsPoolId: "pool-s",
        unallocatedPoolId: "pool-u",
      }),
    ).toHaveLength(50);

    // Search B014 -> 1 match.
    expect(
      buildIncomeSplitRowBudgets({
        baseBudgets: page1,
        searchPageBudgets: [b014],
        knownBudgetsByPoolId: knownByPool,
        rowTargetPoolId: "pool-s",
        savingsPoolId: "pool-s",
        unallocatedPoolId: "pool-u",
      }).map((b) => b.name),
    ).toEqual(["B014"]);

    // Search zzz-not-found (0 matches): fixed-pool row gets 0 budgets; B060 row keeps ONLY B060.
    expect(
      buildIncomeSplitRowBudgets({
        baseBudgets: page1,
        searchPageBudgets: [],
        knownBudgetsByPoolId: knownByPool,
        rowTargetPoolId: "pool-s",
        savingsPoolId: "pool-s",
        unallocatedPoolId: "pool-u",
      }),
    ).toEqual([]);
    expect(
      buildIncomeSplitRowBudgets({
        baseBudgets: page1,
        searchPageBudgets: [],
        knownBudgetsByPoolId: knownByPool,
        rowTargetPoolId: b060.pool_id,
        savingsPoolId: "pool-s",
        unallocatedPoolId: "pool-u",
      }).map((b) => b.name),
    ).toEqual(["B060"]);

    // Clear search -> returns back to 50 page-1 items (not accumulated 51/52).
    expect(
      buildIncomeSplitRowBudgets({
        baseBudgets: page1,
        searchPageBudgets: page1,
        knownBudgetsByPoolId: knownByPool,
        rowTargetPoolId: "pool-s",
        savingsPoolId: "pool-s",
        unallocatedPoolId: "pool-u",
      }),
    ).toHaveLength(50);

    // Edit mode retains an archived selected target on that row only.
    const arch: BudgetSummaryDto = { ...makeBudget("B-ARCH", "归档预算"), status: "archived" };
    const knownWithArch = new Map(knownByPool);
    knownWithArch.set(arch.pool_id, arch);
    expect(
      buildIncomeSplitRowBudgets({
        baseBudgets: page1,
        searchPageBudgets: [],
        knownBudgetsByPoolId: knownWithArch,
        rowTargetPoolId: arch.pool_id,
        savingsPoolId: "pool-s",
        unallocatedPoolId: "pool-u",
        includeArchivedForSelected: true,
      }).map((b) => b.id),
    ).toEqual(["B-ARCH"]);

    // Neither modal monotonically merges toolbar results into meta.budgets.
    expect(readSrc("components/QuickEntryModal.tsx")).not.toContain(
      "budgets: mergePinnedBudgets(prev.budgets, loaded)",
    );
    expect(readSrc("components/TransactionEditModal.tsx")).not.toContain(
      "budgets: mergePinnedBudgets(prev.budgets, loaded)",
    );
  });

  it("F08: pins singleton pools in BoundedPoolSelect and wires ListPaginationBar across management views", () => {
    const savings = {
      id: "pool-savings",
      kind: "savings",
      budget_id: null,
      name: "储蓄资金池",
      balance_cents: 0,
      deficit_cents: 0,
      available_lot_cents: 0,
      active_lot_count: 0,
      is_archived: false,
    };
    const unallocated = {
      id: "pool-unallocated",
      kind: "unallocated",
      budget_id: null,
      name: "未分配资金池",
      balance_cents: 5000,
      deficit_cents: 0,
      available_lot_cents: 5000,
      active_lot_count: 1,
      is_archived: false,
    };
    const p499 = {
      id: "pool-0499",
      kind: "budget",
      budget_id: "b-0499",
      name: "池预算0499",
      balance_cents: 0,
      deficit_cents: 0,
      available_lot_cents: 0,
      active_lot_count: 0,
      is_archived: false,
    };
    const opts = buildBoundedPoolSelectOptions({
      singletonPools: [savings, unallocated],
      pageItems: [p499],
      selectedPool: null,
      includeArchived: false,
    });
    expect(opts.map((p) => p.id)).toEqual(["pool-savings", "pool-unallocated", "pool-0499"]);

    expect(readSrc("pages/OverviewPage.tsx")).toContain("active_budgets_total_count");
    expect(readSrc("pages/BudgetsPage.tsx")).toContain("ListPaginationBar");
    expect(readSrc("pages/CategoriesPage.tsx")).toContain("ListPaginationBar");
    expect(readSrc("pages/FundsPage.tsx")).toContain("BoundedPoolSelect");
    expect(readSrc("pages/FundsPage.tsx")).toContain("ListPaginationBar");
    expect(readSrc("pages/RecurringPage.tsx")).toContain("enabled_rules_count");
    expect(readSrc("pages/RecurringPage.tsx")).toContain("rules_total_count");
    expect(readSrc("pages/RecurringPage.tsx")).toContain("ListPaginationBar");
    expect(readSrc("pages/TrashPage.tsx")).toContain("ListPaginationBar");
  });
});
