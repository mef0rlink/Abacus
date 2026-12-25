import { describe, expect, it } from "vitest";

import {
  addDaysIso,
  formatBpsPercent,
  formatBudgetStatusLabel,
  formatKindLabel,
  formatPlainYuan,
  formatYuan,
  MAX_BUSINESS_AMOUNT_CENTS,
  parsePositiveYuanToCents,
  shiftMonthIso,
  shiftYearIso,
} from "./utils/format";

describe("integer money formatting", () => {
  it("formats positive, negative, zero, and large values without floats", () => {
    expect(formatYuan(0)).toBe("¥0.00");
    expect(formatYuan(5)).toBe("¥0.05");
    expect(formatYuan(3850)).toBe("¥38.50");
    expect(formatYuan(-1205)).toBe("-¥12.05");
    expect(formatYuan(123456789)).toBe("¥1,234,567.89");
    expect(formatPlainYuan(123456789)).toBe("1234567.89");
  });

  it("parses valid positive yuan strings strictly and enforces business max", () => {
    expect(parsePositiveYuanToCents("38.50")).toBe(3850);
    expect(parsePositiveYuanToCents("38.5")).toBe(3850);
    expect(parsePositiveYuanToCents("100")).toBe(10000);
    expect(parsePositiveYuanToCents("100000000000.00")).toBe(MAX_BUSINESS_AMOUNT_CENTS);
    expect(parsePositiveYuanToCents("100000000000.01")).toBeNull();
    expect(parsePositiveYuanToCents("90071992547409.93")).toBeNull();
    expect(parsePositiveYuanToCents("0")).toBeNull();
    expect(parsePositiveYuanToCents("-5")).toBeNull();
    expect(parsePositiveYuanToCents("12.345")).toBeNull();
    expect(parsePositiveYuanToCents("abc")).toBeNull();
  });

  it("maps status and transaction kind labels to Chinese", () => {
    expect(formatBudgetStatusLabel("active")).toBe("进行中");
    expect(formatBudgetStatusLabel("future")).toBe("未开始");
    expect(formatBudgetStatusLabel("archived")).toBe("已到期");
    expect(formatKindLabel("expense")).toBe("支出");
    expect(formatKindLabel("income")).toBe("收入");
    expect(formatKindLabel("refund")).toBe("退款");
  });

  it("formats basis-point percentages and shifts ISO dates accurately", () => {
    expect(formatBpsPercent(0)).toBe("0.00%");
    expect(formatBpsPercent(3335)).toBe("33.35%");
    expect(formatBpsPercent(10000)).toBe("100.00%");
    expect(formatBpsPercent(-5)).toBe("0.00%");
    expect(addDaysIso("2026-02-28", 1)).toBe("2026-03-01");
    expect(addDaysIso("2026-03-01", -1)).toBe("2026-02-28");
    expect(shiftMonthIso("2026-01-31", 1)).toBe("2026-02-01");
    expect(shiftMonthIso("2026-03-31", -1)).toBe("2026-02-01");
    expect(shiftYearIso("2024-02-29", 1)).toBe("2025-01-01");
  });
});
