import type {
  ExpenseRequest,
  InteractiveSaveOutcomeDto,
  PoolReplacementsRequest,
  PreparedMutationDto,
} from "../ipc/types";

export interface CachedSaveIntent {
  signature: string;
  dto: PreparedMutationDto | null;
  idempotencyKey: string;
  expectedRevision?: number | null;
  commitAttempted?: boolean;
  confirmedAttempted?: boolean;
}

/**
 * Caches `(signature, prepared plan_token, idempotencyKey)` for a single user save intent (W03/H1).
 * Retrying the same unchanged form after a lost commit receipt reuses the exact same token and key
 * so the backend replays idempotently instead of recording a duplicate entry.
 */
export class RetryIntentCache {
  private cached: CachedSaveIntent | null = null;

  get(signature: string): CachedSaveIntent | null {
    if (this.cached && this.cached.signature === signature) {
      return this.cached;
    }
    return null;
  }

  set(intent: CachedSaveIntent): void {
    this.cached = intent;
  }

  clear(): void {
    this.cached = null;
  }

  /**
   * R16 + H1: Clears the cached confirmation token only when `commit` has not yet been attempted.
   * If a commit was already dispatched and failed with an unknown/transport error, keep the cache
   * so retrying the unchanged form replays the original `(plan_token, idempotencyKey)`.
   */
  clearIfUncommitted(): void {
    if (!this.cached?.commitAttempted) {
      this.cached = null;
    }
  }

  markConfirmedAttempted(planToken: string, idempotencyKey: string): void {
    if (
      this.cached &&
      this.cached.dto &&
      this.cached.dto.plan_token === planToken &&
      this.cached.idempotencyKey === idempotencyKey
    ) {
      this.cached.commitAttempted = true;
      this.cached.confirmedAttempted = true;
    }
  }
}

export function canonicalizeExpenseRequest(req: ExpenseRequest): ExpenseRequest {
  return {
    amount_yuan: req.amount_yuan,
    accounting_date: req.accounting_date,
    category_id: req.category_id,
    budget_ids: [...req.budget_ids].sort(),
    note: req.note,
  };
}

export function canonicalizePoolReplacements(
  repls: PoolReplacementsRequest[],
): PoolReplacementsRequest[] {
  return [...repls]
    .map((p) => ({
      pool_id: p.pool_id,
      selections: [...p.selections].sort((a, b) => a.lot_id.localeCompare(b.lot_id)),
    }))
    .sort((a, b) => a.pool_id.localeCompare(b.pool_id));
}

export function buildQuickEntrySignature(params: {
  tab: "expense" | "income" | "refund";
  expReq?: ExpenseRequest;
  incReq?: unknown;
  refReq?: unknown;
  repls?: PoolReplacementsRequest[];
}): string {
  if (params.tab === "expense" && params.expReq) {
    return JSON.stringify({
      tab: params.tab,
      expReq: canonicalizeExpenseRequest(params.expReq),
      repls: canonicalizePoolReplacements(params.repls ?? []),
    });
  }
  if (params.tab === "income") {
    return JSON.stringify({ tab: params.tab, incReq: params.incReq });
  }
  return JSON.stringify({ tab: params.tab, refReq: params.refReq });
}

export interface SubmitWithRetryOptions {
  cache: RetryIntentCache;
  signature: string;
  makeIdempotencyKey: () => string;
  prepare: () => Promise<PreparedMutationDto>;
  commit: (dto: PreparedMutationDto, idempotencyKey: string, confirmed: boolean) => Promise<void>;
  /**
   * When `true` (default for create forms), a non-replay `STALE_PLAN` clears the cached token
   * so the user can transparently re-prepare. When `false` (edit forms enforcing W04 optimistic locks),
   * `STALE_PLAN` is propagated so concurrent edits are never silently overwritten.
   */
  allowAutoReprepareOnStale?: boolean;
  onNeedsConfirmation?: (dto: PreparedMutationDto, idempotencyKey: string) => void;
}

export interface SubmitWithPreviewAndRetryOptions<TPreview> {
  cache: RetryIntentCache;
  signature: string;
  makeIdempotencyKey: () => string;
  preview: () => Promise<TPreview>;
  needsInteractivePreview: (preview: TPreview) => boolean;
  onInteractivePreview: (preview: TPreview) => void;
  prepare: (preview: TPreview) => Promise<PreparedMutationDto>;
  commit: (dto: PreparedMutationDto, idempotencyKey: string, confirmed: boolean) => Promise<void>;
  allowAutoReprepareOnStale?: boolean;
  onNeedsConfirmation?: (dto: PreparedMutationDto, idempotencyKey: string) => void;
}

function errorCodeOf(err: unknown): string {
  if (err && typeof err === "object" && "code" in err) {
    return String((err as { code: unknown }).code);
  }
  return "";
}

/**
 * Executes `prepare -> commit` with idempotent retry support (W03/H1) while respecting W04 edit locks.
 * Returns `"committed"` or `"needs_confirmation"`.
 */
export async function submitWithRetry(
  opts: SubmitWithRetryOptions,
): Promise<"committed" | "needs_confirmation"> {
  const existing = opts.cache.get(opts.signature);
  if (existing && existing.dto) {
    if (existing.dto.requires_confirmation && !existing.confirmedAttempted) {
      opts.onNeedsConfirmation?.(existing.dto, existing.idempotencyKey);
      return "needs_confirmation";
    }
    const useConfirmed = Boolean(existing.confirmedAttempted);
    existing.commitAttempted = true;
    try {
      await opts.commit(existing.dto, existing.idempotencyKey, useConfirmed);
      opts.cache.clear();
      return "committed";
    } catch (err) {
      if (errorCodeOf(err) === "STALE_PLAN" && opts.allowAutoReprepareOnStale !== false) {
        opts.cache.clear();
      } else {
        throw err;
      }
    }
  }

  const dto = await opts.prepare();
  const idempotencyKey = opts.makeIdempotencyKey();
  const entry: CachedSaveIntent = {
    signature: opts.signature,
    dto,
    idempotencyKey,
    commitAttempted: false,
    confirmedAttempted: false,
  };
  opts.cache.set(entry);

  if (dto.requires_confirmation) {
    opts.onNeedsConfirmation?.(dto, idempotencyKey);
    return "needs_confirmation";
  }

  entry.commitAttempted = true;
  try {
    await opts.commit(dto, idempotencyKey, false);
    opts.cache.clear();
    return "committed";
  } catch (err) {
    const code = errorCodeOf(err);
    if (
      (code === "STALE_PLAN" && opts.allowAutoReprepareOnStale !== false) ||
      code === "RECURRING_OCCURRENCE_ALREADY_PROCESSED"
    ) {
      opts.cache.clear();
    }
    throw err;
  }
}

/**
 * H1: Checks the retry cache FIRST before calling `preview`, using a pure content-only signature
 * that never embeds ledger `revision`. After a lost commit receipt, retrying the unchanged form
 * replays the cached `(plan_token, idempotencyKey)` directly instead of re-previewing and minting
 * a duplicate transaction.
 */
export async function submitWithPreviewAndRetry<TPreview>(
  opts: SubmitWithPreviewAndRetryOptions<TPreview>,
): Promise<"committed" | "needs_confirmation" | "needs_preview"> {
  const existing = opts.cache.get(opts.signature);
  if (existing && existing.dto) {
    if (existing.dto.requires_confirmation && !existing.confirmedAttempted) {
      opts.onNeedsConfirmation?.(existing.dto, existing.idempotencyKey);
      return "needs_confirmation";
    }
    const useConfirmed = Boolean(existing.confirmedAttempted);
    existing.commitAttempted = true;
    try {
      await opts.commit(existing.dto, existing.idempotencyKey, useConfirmed);
      opts.cache.clear();
      return "committed";
    } catch (err) {
      if (errorCodeOf(err) === "STALE_PLAN" && opts.allowAutoReprepareOnStale !== false) {
        opts.cache.clear();
      } else {
        throw err;
      }
    }
  }

  const prev = await opts.preview();
  if (opts.needsInteractivePreview(prev)) {
    opts.onInteractivePreview(prev);
    return "needs_preview";
  }

  const dto = await opts.prepare(prev);
  const idempotencyKey = opts.makeIdempotencyKey();
  const entry: CachedSaveIntent = {
    signature: opts.signature,
    dto,
    idempotencyKey,
    commitAttempted: false,
    confirmedAttempted: false,
  };
  opts.cache.set(entry);

  if (dto.requires_confirmation) {
    opts.onNeedsConfirmation?.(dto, idempotencyKey);
    return "needs_confirmation";
  }

  entry.commitAttempted = true;
  await opts.commit(dto, idempotencyKey, false);
  opts.cache.clear();
  return "committed";
}

const DEFINITELY_UNCOMMITTED_ERROR_CODES = new Set([
  "DATABASE_LOCKED",
  "INVALID_AMOUNT",
  "AMOUNT_OVERFLOW",
  "INVALID_DATE",
  "INVALID_DATE_RANGE",
  "EMPTY_NAME",
  "DUPLICATE_CATEGORY_NAME",
  "RESERVED_CATEGORY_NAME",
  "INCOME_ALLOCATION_MISMATCH",
  "EMPTY_ALLOCATIONS",
  "REFUND_EXCEEDS_EXPENSE",
  "INSUFFICIENT_RECOVERABLE_FUNDS",
  "SAME_POOL_TRANSFER",
  "BUDGET_ARCHIVED",
  "BUDGET_ARCHIVED_OUT_OF_RANGE",
  "BUDGET_DELETED",
  "BUDGET_OUT_OF_RANGE_EXPENSES",
  "EXPENSE_NOT_FOUND",
  "RECURRING_OCCURRENCE_ALREADY_PROCESSED",
  "REPLACEMENT_SELECTION_REQUIRED",
  "INVALID_REPLACEMENT_SELECTION",
]);

function shouldClearSingleStepOnError(
  code: string,
  allowAutoReprepareOnStale: boolean | undefined,
): boolean {
  if (code === "STALE_PLAN") {
    return allowAutoReprepareOnStale !== false;
  }
  return DEFINITELY_UNCOMMITTED_ERROR_CODES.has(code);
}

export interface SubmitSingleStepWithRetryOptions {
  cache: RetryIntentCache;
  signature: string;
  makeIdempotencyKey: () => string;
  expectedRevision?: number | null;
  execute: (
    idempotencyKey: string,
    expectedRevision: number | null,
  ) => Promise<InteractiveSaveOutcomeDto>;
  commit: (dto: PreparedMutationDto, idempotencyKey: string, confirmed: boolean) => Promise<void>;
  allowAutoReprepareOnStale?: boolean;
  onNeedsConfirmation?: (dto: PreparedMutationDto, idempotencyKey: string) => void;
}

export interface SubmitWithPreviewAndSingleStepRetryOptions<TPreview> {
  cache: RetryIntentCache;
  signature: string;
  makeIdempotencyKey: () => string;
  preview: () => Promise<TPreview>;
  revisionOf: (preview: TPreview) => number;
  needsInteractivePreview: (preview: TPreview) => boolean;
  onInteractivePreview: (preview: TPreview) => void;
  execute: (
    idempotencyKey: string,
    expectedRevision: number | null,
  ) => Promise<InteractiveSaveOutcomeDto>;
  commit: (dto: PreparedMutationDto, idempotencyKey: string, confirmed: boolean) => Promise<void>;
  allowAutoReprepareOnStale?: boolean;
  onNeedsConfirmation?: (dto: PreparedMutationDto, idempotencyKey: string) => void;
}

/**
 * H5: Single-snapshot interactive save helper. Executes validation, planning, and commit in one
 * backend round-trip while preserving H1/R16 idempotent replay and overdraft confirmation semantics.
 */
export async function submitSingleStepWithRetry(
  opts: SubmitSingleStepWithRetryOptions,
): Promise<"committed" | "needs_confirmation"> {
  const existing = opts.cache.get(opts.signature);
  if (existing && existing.dto) {
    if (existing.dto.requires_confirmation && !existing.confirmedAttempted) {
      opts.onNeedsConfirmation?.(existing.dto, existing.idempotencyKey);
      return "needs_confirmation";
    }
    const useConfirmed = Boolean(existing.confirmedAttempted);
    existing.commitAttempted = true;
    try {
      await opts.commit(existing.dto, existing.idempotencyKey, useConfirmed);
      opts.cache.clear();
      return "committed";
    } catch (err) {
      if (errorCodeOf(err) === "STALE_PLAN" && opts.allowAutoReprepareOnStale !== false) {
        opts.cache.clear();
      } else {
        throw err;
      }
    }
  }

  const reused = opts.cache.get(opts.signature);
  const idempotencyKey = reused ? reused.idempotencyKey : opts.makeIdempotencyKey();
  const expectedRevision = reused
    ? (reused.expectedRevision ?? null)
    : (opts.expectedRevision ?? null);
  opts.cache.set({
    signature: opts.signature,
    dto: null,
    idempotencyKey,
    expectedRevision,
    commitAttempted: true,
    confirmedAttempted: false,
  });

  try {
    const outcome = await opts.execute(idempotencyKey, expectedRevision);
    if (outcome.status === "committed") {
      opts.cache.clear();
      return "committed";
    }
    opts.cache.set({
      signature: opts.signature,
      dto: outcome.prepared,
      idempotencyKey,
      expectedRevision,
      commitAttempted: false,
      confirmedAttempted: false,
    });
    opts.onNeedsConfirmation?.(outcome.prepared, idempotencyKey);
    return "needs_confirmation";
  } catch (err) {
    if (shouldClearSingleStepOnError(errorCodeOf(err), opts.allowAutoReprepareOnStale)) {
      opts.cache.clear();
    }
    throw err;
  }
}

/**
 * H5 + H1: Preview-gated single-snapshot save for archived retroactive expenses.
 * Replays the cached idempotency key directly on retry after an unknown transport error
 * without re-previewing or minting a duplicate transaction.
 */
export async function submitWithPreviewAndSingleStepRetry<TPreview>(
  opts: SubmitWithPreviewAndSingleStepRetryOptions<TPreview>,
): Promise<"committed" | "needs_confirmation" | "needs_preview"> {
  const existing = opts.cache.get(opts.signature);
  if (existing) {
    if (existing.dto) {
      if (existing.dto.requires_confirmation && !existing.confirmedAttempted) {
        opts.onNeedsConfirmation?.(existing.dto, existing.idempotencyKey);
        return "needs_confirmation";
      }
      const useConfirmed = Boolean(existing.confirmedAttempted);
      existing.commitAttempted = true;
      try {
        await opts.commit(existing.dto, existing.idempotencyKey, useConfirmed);
        opts.cache.clear();
        return "committed";
      } catch (err) {
        if (errorCodeOf(err) === "STALE_PLAN" && opts.allowAutoReprepareOnStale !== false) {
          opts.cache.clear();
        } else {
          throw err;
        }
      }
    } else {
      try {
        const outcome = await opts.execute(
          existing.idempotencyKey,
          existing.expectedRevision ?? null,
        );
        if (outcome.status === "committed") {
          opts.cache.clear();
          return "committed";
        }
        opts.cache.set({
          signature: opts.signature,
          dto: outcome.prepared,
          idempotencyKey: existing.idempotencyKey,
          expectedRevision: existing.expectedRevision ?? null,
          commitAttempted: false,
          confirmedAttempted: false,
        });
        opts.onNeedsConfirmation?.(outcome.prepared, existing.idempotencyKey);
        return "needs_confirmation";
      } catch (err) {
        const code = errorCodeOf(err);
        if (code === "STALE_PLAN" && opts.allowAutoReprepareOnStale !== false) {
          opts.cache.clear();
        } else {
          if (shouldClearSingleStepOnError(code, opts.allowAutoReprepareOnStale)) {
            opts.cache.clear();
          }
          throw err;
        }
      }
    }
  }

  const prev = await opts.preview();
  if (opts.needsInteractivePreview(prev)) {
    opts.onInteractivePreview(prev);
    return "needs_preview";
  }

  const idempotencyKey = opts.makeIdempotencyKey();
  const expectedRevision = opts.revisionOf(prev);
  opts.cache.set({
    signature: opts.signature,
    dto: null,
    idempotencyKey,
    expectedRevision,
    commitAttempted: true,
    confirmedAttempted: false,
  });

  try {
    const outcome = await opts.execute(idempotencyKey, expectedRevision);
    if (outcome.status === "committed") {
      opts.cache.clear();
      return "committed";
    }
    opts.cache.set({
      signature: opts.signature,
      dto: outcome.prepared,
      idempotencyKey,
      expectedRevision,
      commitAttempted: false,
      confirmedAttempted: false,
    });
    opts.onNeedsConfirmation?.(outcome.prepared, idempotencyKey);
    return "needs_confirmation";
  } catch (err) {
    if (shouldClearSingleStepOnError(errorCodeOf(err), opts.allowAutoReprepareOnStale)) {
      opts.cache.clear();
    }
    throw err;
  }
}

export interface CommitConfirmedWithRetryOptions {
  cache: RetryIntentCache;
  dto: PreparedMutationDto;
  idempotencyKey: string;
  signature?: string;
  commit: (dto: PreparedMutationDto, idempotencyKey: string, confirmed: boolean) => Promise<void>;
}

/**
 * R16 + H1: Commits a confirmed overdraft plan. Clears the retry cache on success or when the
 * backend explicitly rejects with `STALE_PLAN` / `RECURRING_OCCURRENCE_ALREADY_PROCESSED`
 * (guaranteed not committed), so returning to edit and retrying prepares a fresh token instead of
 * looping forever. Unknown errors keep the cache intact with `commitAttempted` & `confirmedAttempted`
 * set so retrying the unchanged form replays idempotently with `confirmed = true`.
 */
export async function commitConfirmedWithRetry(
  opts: CommitConfirmedWithRetryOptions,
): Promise<void> {
  opts.cache.markConfirmedAttempted(opts.dto.plan_token, opts.idempotencyKey);
  try {
    await opts.commit(opts.dto, opts.idempotencyKey, true);
    opts.cache.clear();
  } catch (err) {
    const code = errorCodeOf(err);
    if (code === "STALE_PLAN" || code === "RECURRING_OCCURRENCE_ALREADY_PROCESSED") {
      opts.cache.clear();
    }
    throw err;
  }
}
