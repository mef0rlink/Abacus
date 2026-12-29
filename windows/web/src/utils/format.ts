import type { BudgetSummaryDto, ExactCents } from "../ipc/types";

/**
 * Pure BigInt integer-cents helpers (zero floating-point arithmetic, lossless beyond 2^53 - 1).
 */
export function toBigIntCents(cents: ExactCents | bigint): bigint {
  if (typeof cents === "bigint") return cents;
  if (typeof cents === "string") {
    const trimmed = cents.trim();
    if (/^[+-]?\d+$/.test(trimmed)) {
      return BigInt(trimmed);
    }
    return 0n;
  }
  return Number.isFinite(cents) ? BigInt(Math.trunc(cents)) : 0n;
}

export function negateCents(cents: ExactCents | bigint): bigint {
  return -toBigIntCents(cents);
}

export function absCents(cents: ExactCents | bigint): bigint {
  const v = toBigIntCents(cents);
  return v < 0n ? -v : v;
}

export function isNegativeCents(cents: ExactCents | bigint): boolean {
  return toBigIntCents(cents) < 0n;
}

export function isPositiveCents(cents: ExactCents | bigint): boolean {
  return toBigIntCents(cents) > 0n;
}

export function isZeroCents(cents: ExactCents | bigint): boolean {
  return toBigIntCents(cents) === 0n;
}

export function compareCents(a: ExactCents | bigint, b: ExactCents | bigint): number {
  const ba = toBigIntCents(a);
  const bb = toBigIntCents(b);
  return ba < bb ? -1 : ba > bb ? 1 : 0;
}

export function maxCents(a: ExactCents | bigint, b: ExactCents | bigint): bigint {
  const ba = toBigIntCents(a);
  const bb = toBigIntCents(b);
  return ba >= bb ? ba : bb;
}

export function formatYuan(cents: ExactCents | bigint, withSymbol = true): string {
  const val = toBigIntCents(cents);
  const negative = val < 0n;
  const abs = negative ? -val : val;
  const yuan = abs / 100n;
  const fen = abs % 100n;
  const yuanText = addThousandsSeparator(yuan.toString());
  const fenText = fen < 10n ? `0${fen.toString()}` : fen.toString();
  const prefix = negative ? "-" : "";
  const symbol = withSymbol ? "¥" : "";
  return `${prefix}${symbol}${yuanText}.${fenText}`;
}

export function formatPlainYuan(cents: ExactCents | bigint): string {
  return formatYuan(cents, false).replaceAll(",", "");
}

/**
 * R26: Disambiguates duplicate same-name same-period budgets in dropdowns and selection cards.
 * - Unique `(name, start_date, end_date)` keeps the concise `名称（起~止 · 状态）`.
 * - Colliding `(name, start_date, end_date)` appends `额度` & `余额`.
 * - If still colliding, appends a short `#ID` suffix.
 */
export function formatBudgetOptionLabel(
  budget: Pick<BudgetSummaryDto, "id" | "name" | "start_date" | "end_date" | "status" | "amount_cents" | "balance_cents">,
  allBudgets: ReadonlyArray<Pick<BudgetSummaryDto, "id" | "name" | "start_date" | "end_date" | "amount_cents" | "balance_cents">>,
  prefix = "",
): string {
  const base = `${prefix}${budget.name}（${budget.start_date}~${budget.end_date} · ${formatBudgetStatusLabel(budget.status)}）`;
  const sameNamePeriod = allBudgets.filter(
    (other) =>
      other.name === budget.name &&
      other.start_date === budget.start_date &&
      other.end_date === budget.end_date,
  );
  if (sameNamePeriod.length <= 1) {
    return base;
  }
  const withAmounts = `${prefix}${budget.name}（${budget.start_date}~${budget.end_date} · ${formatBudgetStatusLabel(budget.status)} · 额度 ${formatYuan(budget.amount_cents)} · 余额 ${formatYuan(budget.balance_cents)}）`;
  const sameAmounts = sameNamePeriod.filter(
    (other) =>
      toBigIntCents(other.amount_cents) === toBigIntCents(budget.amount_cents) &&
      toBigIntCents(other.balance_cents) === toBigIntCents(budget.balance_cents),
  );
  if (sameAmounts.length <= 1) {
    return withAmounts;
  }
  const shortId = budget.id.slice(-6);
  return `${prefix}${budget.name}（${budget.start_date}~${budget.end_date} · ${formatBudgetStatusLabel(budget.status)} · 额度 ${formatYuan(budget.amount_cents)} · 余额 ${formatYuan(budget.balance_cents)} · #${shortId}）`;
}

function addThousandsSeparator(digits: string): string {
  let out = "";
  let count = 0;
  for (let i = digits.length - 1; i >= 0; i -= 1) {
    if (count > 0 && count % 3 === 0) {
      out = `,${out}`;
    }
    out = digits[i] + out;
    count += 1;
  }
  return out;
}

export const MAX_BUSINESS_AMOUNT_CENTS = 10_000_000_000_000;
export const UNCATEGORIZED_FILTER_KEY = "__uncategorized__";

export function formatBpsPercent(bps: number): string {
  const safe = Number.isFinite(bps) ? Math.max(0, Math.trunc(bps)) : 0;
  const whole = Math.trunc(safe / 100);
  const frac = safe % 100;
  const fracText = frac < 10 ? `0${frac}` : String(frac);
  return `${whole}.${fracText}%`;
}

export function addDaysIso(iso: string, deltaDays: number): string {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso);
  if (!match) return iso;
  const dt = new Date(Date.UTC(Number(match[1]), Number(match[2]) - 1, Number(match[3]) + deltaDays));
  const y = String(dt.getUTCFullYear()).padStart(4, "0");
  const m = String(dt.getUTCMonth() + 1).padStart(2, "0");
  const d = String(dt.getUTCDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

export function shiftMonthIso(iso: string, deltaMonths: number): string {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso);
  if (!match) return iso;
  const dt = new Date(Date.UTC(Number(match[1]), Number(match[2]) - 1 + deltaMonths, 1));
  const y = String(dt.getUTCFullYear()).padStart(4, "0");
  const m = String(dt.getUTCMonth() + 1).padStart(2, "0");
  return `${y}-${m}-01`;
}

export function shiftYearIso(iso: string, deltaYears: number): string {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso);
  if (!match) return iso;
  const y = String(Number(match[1]) + deltaYears).padStart(4, "0");
  return `${y}-01-01`;
}

export function formatDateTimeSec(epochSec: number): string {
  if (!Number.isFinite(epochSec)) return "";
  const dt = new Date((Math.trunc(epochSec) + 8 * 3600) * 1000);
  const y = dt.getUTCFullYear();
  const m = String(dt.getUTCMonth() + 1).padStart(2, "0");
  const d = String(dt.getUTCDate()).padStart(2, "0");
  const hh = String(dt.getUTCHours()).padStart(2, "0");
  const mm = String(dt.getUTCMinutes()).padStart(2, "0");
  return `${y}-${m}-${d} ${hh}:${mm}`;
}

/**
 * Lightweight client-side syntax check for yuan input (Rust remains authoritative).
 * Returns parsed positive integer cents or null if invalid.
 */
export function parsePositiveYuanToCents(raw: string): number | null {
  const trimmed = raw.trim();
  if (!/^\d+(?:\.\d{1,2})?$/.test(trimmed)) {
    return null;
  }
  const [intPart, fracPart = ""] = trimmed.split(".");
  const paddedFrac = fracPart.length === 0 ? "00" : fracPart.length === 1 ? `${fracPart}0` : fracPart;
  const total = Number(intPart) * 100 + Number(paddedFrac);
  if (!Number.isSafeInteger(total) || total <= 0 || total > MAX_BUSINESS_AMOUNT_CENTS) {
    return null;
  }
  return total;
}

export function generateIdempotencyKey(prefix: string): string {
  const ts = Date.now().toString(36);
  const rand = Math.floor(Math.random() * 0xffffffff).toString(16);
  return `${prefix}-${ts}-${rand}`;
}

export function formatBudgetStatusLabel(status: string): string {
  switch (status) {
    case "active":
      return "进行中";
    case "future":
      return "未开始";
    case "archived":
      return "已到期";
    default:
      return status;
  }
}

export function formatKindLabel(kind: string): string {
  switch (kind) {
    case "expense":
      return "支出";
    case "income":
      return "收入";
    case "refund":
      return "退款";
    default:
      return kind;
  }
}
