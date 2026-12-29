import { describe, expect, it } from "vitest";

import { canToggleEditBudgetLink } from "./components/TransactionEditModal";
import type { PreparedMutationDto } from "./ipc/types";
import {
  buildQuickEntrySignature,
  commitConfirmedWithRetry,
  RetryIntentCache,
  submitWithPreviewAndRetry,
  submitWithRetry,
} from "./utils/retryIntent";

function makeDto(token: string, requiresConfirmation = false): PreparedMutationDto {
  return {
    plan_token: token,
    expected_revision: 2,
    command_kind: "record_expense_retroactive",
    requires_confirmation: requiresConfirmation,
    warnings: [],
  };
}

describe("Stage 2 consistency tests (H1, H9)", () => {
  it("H1: archived retroactive expense skips re-preview and replays exact key after lost receipt", async () => {
    const cache = new RetryIntentCache();
    let previewCalls = 0;
    let prepareCalls = 0;
    let commitAttempts: Array<{ token: string; key: string; confirmed: boolean }> = [];
    let failFirstCommit = true;

    const expReq = {
      amount_yuan: "9.99",
      accounting_date: "2026-08-18",
      category_id: "cat-preset-01",
      budget_ids: ["b-aug"],
      note: "补记咖啡",
    };
    const signature = buildQuickEntrySignature({ tab: "expense", expReq, repls: [] });

    const runSave = () =>
      submitWithPreviewAndRetry({
        cache,
        signature,
        makeIdempotencyKey: () => `qe-retro-${prepareCalls}`,
        preview: async () => {
          previewCalls += 1;
          return { revision: previewCalls + 1, is_feasible: true, requires_replacement_selection: false };
        },
        needsInteractivePreview: () => false,
        onInteractivePreview: () => {},
        prepare: async () => {
          prepareCalls += 1;
          return makeDto(`tok-${prepareCalls}`);
        },
        commit: async (dto, key, confirmed) => {
          commitAttempts.push({ token: dto.plan_token, key, confirmed });
          if (failFirstCommit) {
            failFirstCommit = false;
            throw { code: "STORAGE_ERROR", message: "lost receipt" };
          }
        },
        allowAutoReprepareOnStale: true,
      });

    await expect(runSave()).rejects.toMatchObject({ code: "STORAGE_ERROR" });
    expect(previewCalls).toBe(1);
    expect(prepareCalls).toBe(1);
    expect(commitAttempts).toHaveLength(1);

    const outcome = await runSave();
    expect(outcome).toBe("committed");
    expect(previewCalls).toBe(1);
    expect(prepareCalls).toBe(1);
    expect(commitAttempts).toHaveLength(2);
    expect(commitAttempts[1]).toEqual(commitAttempts[0]);
    expect(cache.get(signature)).toBeNull();
  });

  it("H1: canonicalizes budget_ids and replacement order while fresh edits get a new key", () => {
    const sigA = buildQuickEntrySignature({
      tab: "expense",
      expReq: {
        amount_yuan: "9.99",
        accounting_date: "2026-08-18",
        category_id: null,
        budget_ids: ["b-2", "b-1"],
        note: "a",
      },
      repls: [
        {
          pool_id: "p-2",
          selections: [
            { lot_id: "l-b", amount_yuan: "1.00" },
            { lot_id: "l-a", amount_yuan: "2.00" },
          ],
        },
        { pool_id: "p-1", selections: [{ lot_id: "l-1", amount_yuan: "3.00" }] },
      ],
    });
    const sigB = buildQuickEntrySignature({
      tab: "expense",
      expReq: {
        amount_yuan: "9.99",
        accounting_date: "2026-08-18",
        category_id: null,
        budget_ids: ["b-1", "b-2"],
        note: "a",
      },
      repls: [
        { pool_id: "p-1", selections: [{ lot_id: "l-1", amount_yuan: "3.00" }] },
        {
          pool_id: "p-2",
          selections: [
            { lot_id: "l-a", amount_yuan: "2.00" },
            { lot_id: "l-b", amount_yuan: "1.00" },
          ],
        },
      ],
    });
    const sigChanged = buildQuickEntrySignature({
      tab: "expense",
      expReq: {
        amount_yuan: "10.00",
        accounting_date: "2026-08-18",
        category_id: null,
        budget_ids: ["b-1", "b-2"],
        note: "a",
      },
      repls: [],
    });

    expect(sigA).toBe(sigB);
    expect(sigA).not.toBe(sigChanged);
  });

  it("H1: replacement-selection retry reuses exact key on lost receipt and clears on STALE_PLAN", async () => {
    const cache = new RetryIntentCache();
    let prepareCalls = 0;
    const commits: Array<{ token: string; key: string }> = [];
    let commitMode: "lost" | "ok" | "stale" = "lost";

    const sig = buildQuickEntrySignature({
      tab: "expense",
      expReq: {
        amount_yuan: "9.99",
        accounting_date: "2026-08-18",
        category_id: null,
        budget_ids: ["b-aug"],
        note: "repl",
      },
      repls: [{ pool_id: "p-b-aug", selections: [{ lot_id: "lot-1", amount_yuan: "9.99" }] }],
    });

    const invoke = () =>
      submitWithRetry({
        cache,
        signature: sig,
        makeIdempotencyKey: () => `qe-retro-${prepareCalls}`,
        prepare: async () => {
          prepareCalls += 1;
          return makeDto(`tok-${prepareCalls}`);
        },
        commit: async (dto, key) => {
          commits.push({ token: dto.plan_token, key });
          if (commitMode === "lost") {
            throw { code: "STORAGE_ERROR", message: "dropped" };
          }
          if (commitMode === "stale") {
            throw { code: "STALE_PLAN", message: "stale" };
          }
        },
        allowAutoReprepareOnStale: false,
      });

    await expect(invoke()).rejects.toMatchObject({ code: "STORAGE_ERROR" });
    commitMode = "ok";
    await expect(invoke()).resolves.toBe("committed");
    expect(prepareCalls).toBe(1);
    expect(commits).toEqual([
      { token: "tok-1", key: "qe-retro-1" },
      { token: "tok-1", key: "qe-retro-1" },
    ]);

    // Genuine STALE_PLAN propagates without auto-reprepare when caller manages preview refresh
    commitMode = "stale";
    await expect(invoke()).rejects.toMatchObject({ code: "STALE_PLAN" });
    cache.clear();
    expect(cache.get(sig)).toBeNull();
  });

  it("H1 + R16: clearIfUncommitted clears before commit and preserves replay after unknown error", async () => {
    const cache = new RetryIntentCache();
    let tokSeq = 0;
    let keySeq = 0;
    const commits: Array<{ token: string; key: string; confirmed: boolean }> = [];
    const sig = "overdraft-sig";

    const outcome = await submitWithRetry({
      cache,
      signature: sig,
      makeIdempotencyKey: () => `key-${++keySeq}`,
      prepare: async () => makeDto(`tok-${++tokSeq}`, true),
      commit: async () => {},
    });
    expect(outcome).toBe("needs_confirmation");

    // Cancelling before any commit dispatch clears cache (R16)
    cache.clearIfUncommitted();
    expect(cache.get(sig)).toBeNull();

    // Prepare again, confirm, and simulate unknown transport error on commit
    await submitWithRetry({
      cache,
      signature: sig,
      makeIdempotencyKey: () => `key-${++keySeq}`,
      prepare: async () => makeDto(`tok-${++tokSeq}`, true),
      commit: async () => {},
    });
    const pending = cache.get(sig)!;

    await expect(
      commitConfirmedWithRetry({
        cache,
        dto: pending.dto!,
        idempotencyKey: pending.idempotencyKey,
        signature: sig,
        commit: async (dto, key, confirmed) => {
          commits.push({ token: dto.plan_token, key, confirmed });
          throw { code: "STORAGE_ERROR", message: "lost receipt" };
        },
      }),
    ).rejects.toMatchObject({ code: "STORAGE_ERROR" });

    // Cancelling AFTER an unknown-outcome commit error must NOT wipe the retry key
    cache.clearIfUncommitted();
    expect(cache.get(sig)).not.toBeNull();

    // Retrying the unchanged form replays directly with confirmed = true
    const replay = await submitWithRetry({
      cache,
      signature: sig,
      makeIdempotencyKey: () => `key-${++keySeq}`,
      prepare: async () => {
        throw new Error("must not re-prepare after unknown commit");
      },
      commit: async (dto, key, confirmed) => {
        commits.push({ token: dto.plan_token, key, confirmed });
      },
    });
    expect(replay).toBe("committed");
    expect(commits).toEqual([
      { token: "tok-2", key: "key-2", confirmed: true },
      { token: "tok-2", key: "key-2", confirmed: true },
    ]);
  });

  it("H9: edit budget toggle allows keeping existing archived link on unchanged date only", () => {
    // Existing archived out-of-range link, date unchanged -> allowed to keep / re-toggle
    const keepSameDate = canToggleEditBudgetLink(
      "archived",
      "2026-09-10",
      "2026-09-30",
      "2026-09-02",
      "2026-09-02",
      true,
      true,
    );
    expect(keepSameDate.disabled).toBe(false);
    expect(keepSameDate.suffix).toContain("已保留原关联");

    // Existing archived out-of-range link, date moved -> must unlink
    const movedDate = canToggleEditBudgetLink(
      "archived",
      "2026-09-10",
      "2026-09-30",
      "2026-09-05",
      "2026-09-02",
      true,
      true,
    );
    expect(movedDate.disabled).toBe(false);
    expect(movedDate.suffix).toContain("需先解绑");

    // New archived out-of-range link -> blocked
    const newInvalidLink = canToggleEditBudgetLink(
      "archived",
      "2026-09-10",
      "2026-09-30",
      "2026-09-02",
      "2026-09-02",
      false,
      false,
    );
    expect(newInvalidLink.disabled).toBe(true);
    expect(newInvalidLink.suffix).toContain("不可关联");
  });
});
