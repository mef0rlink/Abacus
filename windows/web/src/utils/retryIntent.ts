import type { PreparedMutationDto } from "../ipc/types";

export interface CachedSaveIntent {
  signature: string;
  dto: PreparedMutationDto;
  idempotencyKey: string;
}

/**
 * Caches `(signature, prepared plan_token, idempotencyKey)` for a single user save intent (W03).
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

function errorCodeOf(err: unknown): string {
  if (err && typeof err === "object" && "code" in err) {
    return String((err as { code: unknown }).code);
  }
  return "";
}

/**
 * Executes `prepare -> commit` with idempotent retry support (W03) while respecting W04 edit locks.
 * Returns `"committed"` or `"needs_confirmation"`.
 */
export async function submitWithRetry(
  opts: SubmitWithRetryOptions,
): Promise<"committed" | "needs_confirmation"> {
  const existing = opts.cache.get(opts.signature);
  if (existing) {
    if (existing.dto.requires_confirmation) {
      opts.onNeedsConfirmation?.(existing.dto, existing.idempotencyKey);
      return "needs_confirmation";
    }
    try {
      await opts.commit(existing.dto, existing.idempotencyKey, false);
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
  opts.cache.set({ signature: opts.signature, dto, idempotencyKey });

  if (dto.requires_confirmation) {
    opts.onNeedsConfirmation?.(dto, idempotencyKey);
    return "needs_confirmation";
  }

  await opts.commit(dto, idempotencyKey, false);
  opts.cache.clear();
  return "committed";
}
