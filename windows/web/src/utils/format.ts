/**
 * Pure integer-cents formatting helpers (zero floating-point arithmetic).
 */

export function formatYuan(cents: number, withSymbol = true): string {
  const safe = Number.isFinite(cents) ? Math.trunc(cents) : 0;
  const negative = safe < 0;
  const abs = negative ? -safe : safe;
  const yuan = Math.trunc(abs / 100);
  const fen = abs % 100;
  const yuanText = addThousandsSeparator(String(yuan));
  const fenText = fen < 10 ? `0${fen}` : String(fen);
  const prefix = negative ? "-" : "";
  const symbol = withSymbol ? "¥" : "";
  return `${prefix}${symbol}${yuanText}.${fenText}`;
}

export function formatPlainYuan(cents: number): string {
  return formatYuan(cents, false).replaceAll(",", "");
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
