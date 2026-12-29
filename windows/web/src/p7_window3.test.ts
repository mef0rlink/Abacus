import { describe, expect, it, vi } from "vitest";

import { createFrozenTransactionEditSession } from "./App";
import type { PreparedMutationDto, TransactionItemDto } from "./ipc/types";
import { hasBudgetPreviewRevisionConflict } from "./pages/BudgetsPage";
import { dispatchTopEscape, escapeLayerCount, pushEscapeLayer } from "./utils/escStack";
import { RetryIntentCache, submitWithRetry } from "./utils/retryIntent";

function makePlan(token: string, requiresConfirmation = false): PreparedMutationDto {
  return {
    plan_token: token,
    expected_revision: 1,
    command_kind: "record_expense",
    requires_confirmation: requiresConfirmation,
    warnings: [],
  };
}

describe("W20 escStack LIFO layering", () => {
  it("dismisses only the topmost layer and leaves lower drafts intact", () => {
    const closeBudgetDraft = vi.fn();
    const closeQuickEntry = vi.fn();

    const popBudget = pushEscapeLayer(closeBudgetDraft);
    const popQuick = pushEscapeLayer(closeQuickEntry);
    expect(escapeLayerCount()).toBe(2);

    expect(dispatchTopEscape()).toBe(true);
    expect(closeQuickEntry).toHaveBeenCalledTimes(1);
    expect(closeBudgetDraft).not.toHaveBeenCalled();

    popQuick();
    expect(escapeLayerCount()).toBe(1);

    expect(dispatchTopEscape()).toBe(true);
    expect(closeBudgetDraft).toHaveBeenCalledTimes(1);
    popBudget();
    expect(escapeLayerCount()).toBe(0);
  });

  it("blocks fall-through when the topmost layer is submitting (no-op)", () => {
    const closeUnderlying = vi.fn();
    const popUnder = pushEscapeLayer(closeUnderlying);
    const popSubmitting = pushEscapeLayer(() => {
      // Submitting guard swallows Escape without closing or penetrating.
    });

    dispatchTopEscape();
    expect(closeUnderlying).not.toHaveBeenCalled();

    popSubmitting();
    popUnder();
  });
});

describe("W03 RetryIntentCache idempotent retry", () => {
  it("reuses the exact plan_token and idempotencyKey when retrying after lost receipt", async () => {
    const cache = new RetryIntentCache();
    const prepare = vi.fn().mockResolvedValue(makePlan("plan-1"));
    const commit = vi
      .fn()
      .mockRejectedValueOnce(new Error("simulated lost receipt"))
      .mockResolvedValueOnce(undefined);

    await expect(
      submitWithRetry({
        cache,
        signature: "exp-100",
        makeIdempotencyKey: () => "idem-1",
        prepare,
        commit,
      }),
    ).rejects.toThrow("simulated lost receipt");

    const res = await submitWithRetry({
      cache,
      signature: "exp-100",
      makeIdempotencyKey: () => "idem-2-should-not-be-used",
      prepare,
      commit,
    });
    expect(res).toBe("committed");
    expect(prepare).toHaveBeenCalledTimes(1);
    expect(commit).toHaveBeenNthCalledWith(2, makePlan("plan-1"), "idem-1", false);
  });

  it("propagates STALE_PLAN on edit forms without auto-repreparing (W04)", async () => {
    const cache = new RetryIntentCache();
    const staleErr = { code: "STALE_PLAN", message: "stale" };
    const prepare = vi.fn().mockResolvedValue(makePlan("plan-edit-1"));
    const commit = vi.fn().mockRejectedValue(staleErr);

    await expect(
      submitWithRetry({
        cache,
        signature: "edit-b1-rev1",
        makeIdempotencyKey: () => "idem-edit",
        prepare,
        commit,
        allowAutoReprepareOnStale: false,
      }),
    ).rejects.toEqual(staleErr);

    await expect(
      submitWithRetry({
        cache,
        signature: "edit-b1-rev1",
        makeIdempotencyKey: () => "idem-edit-2",
        prepare,
        commit,
        allowAutoReprepareOnStale: false,
      }),
    ).rejects.toEqual(staleErr);

    expect(prepare).toHaveBeenCalledTimes(1);
  });
});

describe("F11 + X3 frozen edit base revision contracts", () => {
  it("detects budget preview revision conflicts and freezes transaction edit session", () => {
    expect(hasBudgetPreviewRevisionConflict(null, 5)).toBe(false);
    expect(hasBudgetPreviewRevisionConflict(2, 2)).toBe(false);
    expect(hasBudgetPreviewRevisionConflict(2, 3)).toBe(true);

    const fakeTx = { id: "tx-1" } as TransactionItemDto;
    const session = createFrozenTransactionEditSession(fakeTx, 42);
    expect(session.tx).toBe(fakeTx);
    expect(session.baseRevision).toBe(42);
  });
});
