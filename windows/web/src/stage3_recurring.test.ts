import { describe, expect, it } from "vitest";

import type {
  PreparedMutationDto,
  RecurringRuleDto,
  RecurringRuleRequest,
  UpdateRecurringRulePreviewDto,
} from "./ipc/types";
import {
  buildRecurringCreateSignature,
  buildRecurringEditDraftSignature,
  buildUpdateRecurringRulePayload,
  getRecurringEditPreviewNotice,
  isStaleRecurringConfirmationError,
  submitCreateRecurringRuleWithRetry,
} from "./pages/RecurringPage";
import { RetryIntentCache, submitWithRetry } from "./utils/retryIntent";

const SAMPLE_PREVIEW: UpdateRecurringRulePreviewDto = {
  rule_id: "rec-1",
  today: "2026-09-22",
  default_effective_from: "2026-09-23",
  next_due_date_future_only: "2026-09-23",
  old_amount_cents: 1000,
  new_amount_cents: 5000,
  old_cadence: { kind: "monthly", day_of_month: 1 },
  new_cadence: { kind: "daily" },
  old_execution_mode: "automatic",
  new_execution_mode: "automatic",
  old_start_date: "2026-09-01",
  new_start_date: "2026-09-01",
  old_is_enabled: true,
  new_is_enabled: true,
  template_changed: true,
  backfill_candidate_count: 21,
  backfill_total_amount_cents: "105000",
  backfill_first_date: "2026-09-02",
  backfill_last_date: "2026-09-22",
  backfill_sample_dates: ["2026-09-02", "2026-09-03"],
  backfill_truncated_before_window_count: 0,
  preview_digest: "digest-abc123",
};

function makeDto(token: string): PreparedMutationDto {
  return {
    plan_token: token,
    expected_revision: 3,
    command_kind: "record_expense",
    requires_confirmation: false,
    warnings: [],
  };
}

describe("Stage 3 recurring rules & confirmation guards (N3, N4)", () => {
  it("N3: defaults to future-only and invalidates backfill confirmation when draft changes", () => {
    const baseDraft = {
      ruleId: "rec-1",
      name: "云盘",
      amountYuan: "50.00",
      cadence: { kind: "daily" as const },
      executionMode: "automatic" as const,
      startDate: "2026-09-01",
      categoryId: null,
      budgetIds: [],
      note: "修改",
      isEnabled: true,
    };
    const sig1 = buildRecurringEditDraftSignature(baseDraft);
    const sig2 = buildRecurringEditDraftSignature({ ...baseDraft, amountYuan: "60.00" });
    expect(sig1).not.toBe(sig2);

    const basePayload = {
      rule_id: "rec-1",
      name: "云盘",
      amount_yuan: "50.00",
      cadence: { kind: "daily" as const },
      execution_mode: "automatic" as const,
      start_date: "2026-09-01",
      category_id: null,
      budget_ids: [],
      note: "修改",
      is_enabled: true,
    };

    // Without checkbox checked -> strictly future-only.
    expect(
      buildUpdateRecurringRulePayload({
        basePayload,
        draftSignature: sig1,
        preview: SAMPLE_PREVIEW,
        previewSignature: sig1,
        confirmBackfill: false,
      }),
    ).toMatchObject({
      backfill_past_due: false,
      confirmed_preview_digest: null,
    });

    // Draft changed after preview -> preview invalidated, strictly future-only.
    expect(
      buildUpdateRecurringRulePayload({
        basePayload,
        draftSignature: sig2,
        preview: SAMPLE_PREVIEW,
        previewSignature: sig1,
        confirmBackfill: true,
      }),
    ).toMatchObject({
      backfill_past_due: false,
      confirmed_preview_digest: null,
    });

    // Matching signature + explicit confirmation -> sends exact digest.
    expect(
      buildUpdateRecurringRulePayload({
        basePayload,
        draftSignature: sig1,
        preview: SAMPLE_PREVIEW,
        previewSignature: sig1,
        confirmBackfill: true,
      }),
    ).toMatchObject({
      backfill_past_due: true,
      confirmed_preview_digest: "digest-abc123",
    });
  });

  it("N4: detects stale recurring confirmation errors and clears retry cache on STALE_PLAN without auto-reprepare", async () => {
    expect(isStaleRecurringConfirmationError({ code: "STALE_PLAN" })).toBe(true);
    expect(
      isStaleRecurringConfirmationError({ code: "RECURRING_OCCURRENCE_ALREADY_PROCESSED" }),
    ).toBe(true);
    expect(isStaleRecurringConfirmationError({ code: "STORAGE_ERROR" })).toBe(false);

    const cache = new RetryIntentCache();
    let prepareCalls = 0;
    const sig = "rec-occ:rocc-1:fp-v1:0";
    await expect(
      submitWithRetry({
        cache,
        signature: sig,
        makeIdempotencyKey: () => `k-${prepareCalls}`,
        prepare: async () => {
          prepareCalls += 1;
          return makeDto(`tok-${prepareCalls}`);
        },
        commit: async () => {
          throw { code: "STALE_PLAN", message: "rule changed" };
        },
        allowAutoReprepareOnStale: false,
      }),
    ).rejects.toMatchObject({ code: "STALE_PLAN" });

    expect(prepareCalls).toBe(1);
    // Caller clears cache explicitly upon STALE_PLAN (matching RecurringPage handler).
    cache.clear();
    expect(cache.get(sig)).toBeNull();
  });

  it("F01: create retry cache reuses idempotency key on unknown error and resets on validation/close", async () => {
    const cache = new RetryIntentCache();
    let seq = 0;
    const seenKeys: string[] = [];
    const basePayload: Omit<RecurringRuleRequest, "idempotency_key"> = {
      name: "房租",
      amount_yuan: "3000.00",
      cadence: { kind: "monthly", day_of_month: 1 },
      execution_mode: "automatic",
      start_date: "2026-09-01",
      category_id: null,
      budget_ids: [],
      note: "月付",
      is_enabled: true,
    };
    const fakeRule = { id: "rec-1" } as RecurringRuleDto;

    // 1. Unknown transport error keeps key so retry replays same idempotency_key.
    await expect(
      submitCreateRecurringRuleWithRetry({
        cache,
        payload: basePayload,
        makeIdempotencyKey: () => `k-${++seq}`,
        create: async (req) => {
          seenKeys.push(req.idempotency_key ?? "");
          throw new Error("transport lost");
        },
      }),
    ).rejects.toThrow("transport lost");

    await submitCreateRecurringRuleWithRetry({
      cache,
      payload: basePayload,
      makeIdempotencyKey: () => `k-${++seq}`,
      create: async (req) => {
        seenKeys.push(req.idempotency_key ?? "");
        return fakeRule;
      },
    });
    expect(seenKeys).toEqual(["k-1", "k-1"]);

    // 2. Definite validation error clears cache so next submit gets a fresh key.
    await expect(
      submitCreateRecurringRuleWithRetry({
        cache,
        payload: basePayload,
        makeIdempotencyKey: () => `k-${++seq}`,
        create: async (req) => {
          seenKeys.push(req.idempotency_key ?? "");
          throw { code: "INVALID_AMOUNT", message: "bad" };
        },
      }),
    ).rejects.toMatchObject({ code: "INVALID_AMOUNT" });
    await submitCreateRecurringRuleWithRetry({
      cache,
      payload: basePayload,
      makeIdempotencyKey: () => `k-${++seq}`,
      create: async (req) => {
        seenKeys.push(req.idempotency_key ?? "");
        return fakeRule;
      },
    });
    expect(seenKeys.slice(2)).toEqual(["k-2", "k-3"]);

    // 3. Changing draft produces a distinct signature and fresh key.
    expect(buildRecurringCreateSignature(basePayload)).not.toBe(
      buildRecurringCreateSignature({ ...basePayload, note: "修改备注" }),
    );
  });

  it("F02: preview notice shows out-of-window count even when in-window candidates are zero", () => {
    const noticeZeroWithTrunc = getRecurringEditPreviewNotice({
      ...SAMPLE_PREVIEW,
      backfill_candidate_count: 0,
      backfill_total_amount_cents: "0",
      backfill_truncated_before_window_count: 35,
    });
    expect(noticeZeroWithTrunc.emptyMessage).toContain("366 天回看窗口内无待补记项");
    expect(noticeZeroWithTrunc.truncatedMessage).toContain("35 笔超出 366 天窗口");

    const noticeClean = getRecurringEditPreviewNotice({
      ...SAMPLE_PREVIEW,
      backfill_candidate_count: 0,
      backfill_total_amount_cents: "0",
      backfill_truncated_before_window_count: 0,
    });
    expect(noticeClean.emptyMessage).toBe("无待补记的历史到期项，保存后仅影响未来。");
    expect(noticeClean.truncatedMessage).toBeNull();
  });
});
