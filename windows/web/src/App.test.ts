import { describe, expect, it } from "vitest";
import { APP_META, shouldOpenQuickEntryShortcut } from "./App";
import { computeProgressFillWidth } from "./components/BudgetProgressBar";
import {
  canSubmitQuickEntry,
  resolveQuickEntryDate,
} from "./components/QuickEntryModal";
import {
  isRecoverySelectionSatisfied,
  sumLotSelectionCents,
  toPoolReplacementsRequests,
} from "./components/ReplacementSelectorPanel";

describe("APP_META", () => {
  it("exposes expected baseline metadata", () => {
    expect(APP_META.name).toBe("Abacus");
    expect(APP_META.stage).toBe("P7");
    expect(APP_META.currency).toBe("CNY");
    expect(APP_META.locale).toBe("zh-Hans");
  });

  it("guards Ctrl+K shortcut when a modal or recovery dialog is already open (W02)", () => {
    expect(shouldOpenQuickEntryShortcut("ready", false, false)).toBe(true);
    expect(shouldOpenQuickEntryShortcut("ready", true, false)).toBe(false);
    expect(shouldOpenQuickEntryShortcut("ready", false, true)).toBe(false);
    expect(shouldOpenQuickEntryShortcut("locked", false, false)).toBe(false);
  });

  it("computes progress bar width using total funded cents with BigInt safety (W10)", () => {
    // 100 budget + 80 income = 180 total funded, 60 spent -> 1/3 * 240 = 80
    expect(computeProgressFillWidth(18_000, 6_000, false)).toBe(80);
    // Negative spent clamps to 0
    expect(computeProgressFillWidth(18_000, -100, false)).toBe(0);
    // Overdraft clamps to full bar (240)
    expect(computeProgressFillWidth(10_000, 15_000, true)).toBe(240);
    // Large business amounts (1,000 亿元) compute exact fraction without overflow
    expect(
      computeProgressFillWidth(10_000_000_000_000, 5_000_000_000_000, false),
    ).toBe(120);
  });

  it("updates untouched default date across midnight and preserves user edits (W12)", () => {
    expect(resolveQuickEntryDate("2026-09-22", "2026-09-23", false)).toBe("2026-09-23");
    expect(resolveQuickEntryDate("2026-09-20", "2026-09-23", true)).toBe("2026-09-20");
    expect(resolveQuickEntryDate("", "2026-09-23", true)).toBe("2026-09-23");
  });

  it("blocks submission when meta failed, submitting, or refund expense unmatched (W05/W13/W22)", () => {
    expect(canSubmitQuickEntry("expense", false, false, false, false)).toBe(false);
    expect(canSubmitQuickEntry("expense", true, true, false, false)).toBe(false);
    expect(canSubmitQuickEntry("expense", true, false, true, false)).toBe(false);
    expect(canSubmitQuickEntry("expense", true, false, false, false)).toBe(true);
    expect(canSubmitQuickEntry("refund", true, false, false, false)).toBe(false);
    expect(canSubmitQuickEntry("refund", true, false, false, true)).toBe(true);
  });

  it("validates shared recovery replacement selections and formats pool requests", () => {
    const preview = {
      revision: 1,
      target_pool_id: "pool-b",
      target_pool_name: "预算 B",
      original_outflow_cents: 2000,
      already_returned_to_target_cents: 0,
      outstanding_outflow_cents: 2000,
      requested_amount_cents: 2000,
      same_origin_available_total_cents: 0,
      same_origin_planned_total_cents: 0,
      shortfall_amount_cents: 2000,
      max_replacement_available_cents: 2500,
      max_recoverable_amount_cents: 2000,
      is_feasible: true,
      requires_replacement_selection: true,
      same_origin_legs: [],
      receiving_shortfalls: [],
      replacement_candidates: [
        {
          lot_id: "lot-1",
          pool_id: "pool-b",
          pool_name: "预算 B",
          origin_operation_id: "op-1",
          created_order: 1,
          created_at: 100,
          available_amount_cents: 1500,
          is_from_shortfall_pool: true,
        },
        {
          lot_id: "lot-2",
          pool_id: "pool-b",
          pool_name: "预算 B",
          origin_operation_id: "op-2",
          created_order: 2,
          created_at: 101,
          available_amount_cents: 1000,
          is_from_shortfall_pool: true,
        },
      ],
      trace_nodes: [],
    };
    const selections = {
      "pool-b": { "lot-1": "15.00", "lot-2": "5.00" },
    };
    expect(sumLotSelectionCents(selections["pool-b"])).toBe(2000n);
    expect(isRecoverySelectionSatisfied(preview, selections["pool-b"])).toBe(true);
    expect(
      isRecoverySelectionSatisfied(
        { ...preview, shortfall_amount_cents: 2500 },
        selections["pool-b"],
      ),
    ).toBe(false);
    expect(
      isRecoverySelectionSatisfied(
        preview,
        { "lot-1": "16.00", "lot-2": "4.00" },
      ),
    ).toBe(false);
    expect(toPoolReplacementsRequests([preview], selections)).toEqual([
      {
        pool_id: "pool-b",
        selections: [
          { lot_id: "lot-1", amount_yuan: "15.00" },
          { lot_id: "lot-2", amount_yuan: "5.00" },
        ],
      },
    ]);
  });
});
