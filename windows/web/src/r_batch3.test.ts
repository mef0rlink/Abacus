import { describe, expect, it } from "vitest";

import { computeProgressFillWidth } from "./components/BudgetProgressBar";
import type { BudgetSummaryDto } from "./ipc/types";
import {
  formatBudgetOptionLabel,
  formatYuan,
  negateCents,
} from "./utils/format";

function mkBudget(
  id: string,
  name: string,
  start_date: string,
  end_date: string,
  amount_cents: number,
  balance_cents: string | number,
): BudgetSummaryDto {
  return {
    id,
    pool_id: `pool-${id}`,
    name,
    amount_cents,
    total_funded_cents: amount_cents,
    balance_cents,
    spent_cents: 0,
    start_date,
    end_date,
    status: "active",
    is_overdraft: false,
    lifecycle_generation: 1,
    settled_carried_cents: 0,
  };
}

describe("Batch 3 regression tests (R26, R35)", () => {
  it("R26: disambiguates same-name same-period budgets cleanly", () => {
    const unique = mkBudget("bdg-unique", "差旅", "2026-09-01", "2026-09-30", 50_000, 50_000);
    const dupA = mkBudget("bdg-aaa111", "餐饮", "2026-09-01", "2026-09-30", 10_000, 8_000);
    const dupB = mkBudget("bdg-bbb222", "餐饮", "2026-09-01", "2026-09-30", 25_000, 20_000);
    const list = [unique, dupA, dupB];

    const uLabel = formatBudgetOptionLabel(unique, list);
    expect(uLabel).toBe("差旅（2026-09-01~2026-09-30 · 进行中）");

    const aLabel = formatBudgetOptionLabel(dupA, list, "预算：");
    const bLabel = formatBudgetOptionLabel(dupB, list, "预算：");
    expect(aLabel).toContain("额度 ¥100.00");
    expect(aLabel).toContain("余额 ¥80.00");
    expect(bLabel).toContain("额度 ¥250.00");
    expect(bLabel).toContain("余额 ¥200.00");
    expect(aLabel).not.toBe(bLabel);

    // Same name, period, amount AND balance -> short ID suffix keeps them distinct
    const cloneA = mkBudget("bdg-111aaa", "日常", "2026-09-01", "2026-09-30", 10_000, 10_000);
    const cloneB = mkBudget("bdg-222bbb", "日常", "2026-09-01", "2026-09-30", 10_000, 10_000);
    const clA = formatBudgetOptionLabel(cloneA, [cloneA, cloneB]);
    const clB = formatBudgetOptionLabel(cloneB, [cloneA, cloneB]);
    expect(clA).toContain("#111aaa");
    expect(clB).toContain("#222bbb");
    expect(clA).not.toBe(clB);
  });

  it("R35: formats and computes amounts exceeding Number.MAX_SAFE_INTEGER with zero rounding error", () => {
    const overSafe = "9007199254740993"; // 2^53 + 1
    expect(formatYuan(overSafe)).toBe("¥90,071,992,547,409.93");
    expect(formatYuan(`-${overSafe}`)).toBe("-¥90,071,992,547,409.93");
    expect(formatYuan(negateCents(`-${overSafe}`))).toBe("¥90,071,992,547,409.93");
    expect(formatYuan("9223372036854775807")).toBe("¥92,233,720,368,547,758.07");
    expect(formatYuan("-9223372036854775808")).toBe("-¥92,233,720,368,547,758.08");

    expect(computeProgressFillWidth("18014398509481986", overSafe, false)).toBe(120);
  });
});
