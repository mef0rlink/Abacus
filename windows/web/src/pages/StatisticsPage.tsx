import {
  CategoryDonutAndBars,
  MonthlySavingsChart,
  TrendChart,
} from "../components/SvgCharts";
import type { StatisticsGranularity, StatisticsView } from "../ipc/types";
import {
  addDaysIso,
  formatYuan,
  shiftMonthIso,
  shiftYearIso,
} from "../utils/format";

interface StatisticsPageProps {
  data: StatisticsView | null;
  granularity: StatisticsGranularity;
  anchorDate: string;
  customStart: string;
  customEnd: string;
  today: string;
  loading: boolean;
  error: string | null;
  onQueryChange: (
    g: StatisticsGranularity,
    anchor: string,
    cStart: string,
    cEnd: string,
  ) => void;
  onRetry: () => void;
}

const GRANULARITY_TABS: { id: StatisticsGranularity; label: string }[] = [
  { id: "day", label: "日" },
  { id: "week", label: "周" },
  { id: "month", label: "月" },
  { id: "year", label: "年" },
  { id: "custom", label: "自定义" },
];

export function StatisticsPage({
  data,
  granularity,
  anchorDate,
  customStart,
  customEnd,
  today,
  loading,
  error,
  onQueryChange,
  onRetry,
}: StatisticsPageProps) {
  function shiftPeriod(dir: -1 | 1): void {
    const base = anchorDate || today;
    if (!base) return;
    if (granularity === "day") {
      onQueryChange(granularity, addDaysIso(base, dir), customStart, customEnd);
    } else if (granularity === "week") {
      onQueryChange(granularity, addDaysIso(base, dir * 7), customStart, customEnd);
    } else if (granularity === "month") {
      onQueryChange(granularity, shiftMonthIso(base, dir), customStart, customEnd);
    } else if (granularity === "year") {
      onQueryChange(granularity, shiftYearIso(base, dir), customStart, customEnd);
    }
  }

  const expectedCustomStart = customStart || anchorDate || today;
  const expectedCustomEnd = customEnd || anchorDate || today;
  const dataMatchesQuery =
    !!data &&
    data.granularity === granularity &&
    (granularity !== "custom" ||
      (data.start_date === expectedCustomStart && data.end_date === expectedCustomEnd));

  return (
    <section class="page-enter">
      <div class="page-header">
        <div>
          <h1 class="page-title">收支统计</h1>
          <p class="page-subtitle">
            {dataMatchesQuery && data
              ? `${data.start_date} 至 ${data.end_date} · 跨月退款追溯冲销原支出日期，不计入收入`
              : "按日、周（周一首日）、月、年或任意区间统计"}
          </p>
        </div>
        <div class="segmented" role="tablist" aria-label="统计周期">
          {GRANULARITY_TABS.map((t) => (
            <button
              key={t.id}
              type="button"
              role="tab"
              aria-selected={granularity === t.id}
              class={
                granularity === t.id
                  ? "segmented-item segmented-item-active"
                  : "segmented-item"
              }
              onClick={() => onQueryChange(t.id, anchorDate || today, customStart, customEnd)}
            >
              {t.label}
            </button>
          ))}
        </div>
      </div>

      <div class="panel stats-toolbar">
        {granularity === "custom" ? (
          <div class="row-gap stats-custom-range">
            <input
              type="date"
              class="input input-compact"
              aria-label="开始日期"
              value={customStart}
              onInput={(e) =>
                onQueryChange(
                  "custom",
                  anchorDate || today,
                  (e.currentTarget as HTMLInputElement).value,
                  customEnd,
                )
              }
            />
            <span class="hint-text">至</span>
            <input
              type="date"
              class="input input-compact"
              aria-label="结束日期"
              value={customEnd}
              onInput={(e) =>
                onQueryChange(
                  "custom",
                  anchorDate || today,
                  customStart,
                  (e.currentTarget as HTMLInputElement).value,
                )
              }
            />
          </div>
        ) : (
          <div class="row-gap">
            <button type="button" class="btn btn-secondary btn-sm" onClick={() => shiftPeriod(-1)}>
              上一期
            </button>
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              onClick={() => onQueryChange(granularity, today, customStart, customEnd)}
            >
              回到本期
            </button>
            <button type="button" class="btn btn-secondary btn-sm" onClick={() => shiftPeriod(1)}>
              下一期
            </button>
          </div>
        )}
      </div>

      {error && (
        <div class="alert alert-danger row-between">
          <span>{error}</span>
          <button type="button" class="btn btn-secondary btn-sm" onClick={onRetry}>
            重试
          </button>
        </div>
      )}

      {!dataMatchesQuery ? (
        loading ? (
          <div class="empty-box">正在聚合统计数据…</div>
        ) : (
          <div class="empty-box">当前统计条件尚未生效，请修正日期范围后重试。</div>
        )
      ) : data ? (
        <>
          <div class="kpi-grid">
            <div class="kpi-card">
              <span class="kpi-label">期间净支出</span>
              <span class="kpi-value text-expense value-enter">
                {formatYuan(data.totals.net_expense_cents)}
              </span>
              <span class="kpi-note">
                {`毛支出 ${formatYuan(data.totals.gross_expense_cents)}`}
              </span>
            </div>
            <div class="kpi-card">
              <span class="kpi-label">期间普通收入</span>
              <span class="kpi-value text-income value-enter">
                {formatYuan(data.totals.total_income_cents)}
              </span>
              <span class="kpi-note">资金转移与退款不计入收入</span>
            </div>
            <div class="kpi-card">
              <span class="kpi-label">收支净额</span>
              <span class="kpi-value value-enter">
                {formatYuan(data.totals.net_cashflow_cents)}
              </span>
              <span class="kpi-note">普通收入 − 净支出</span>
            </div>
            <div class="kpi-card">
              <span class="kpi-label">期间退款到账</span>
              <span class="kpi-value value-enter">
                {formatYuan(data.totals.period_refund_arrivals_cents)}
              </span>
              <span class="kpi-note">
                {`回溯冲销本期 ${formatYuan(data.totals.retroactive_refunds_cents)}`}
              </span>
            </div>
          </div>

          <div class="panel">
            <div class="panel-header">
              <h2 class="panel-title">
                {data.trend_bucket === "day" ? "每日收支趋势" : "每月收支趋势"}
              </h2>
            </div>
            <TrendChart points={data.trend} />
          </div>

          <div class="overview-grid">
            <div class="panel">
              <div class="panel-header">
                <h2 class="panel-title">分类净支出构成</h2>
                <span class="hint-text">始终独立区分“未分类”</span>
              </div>
              <CategoryDonutAndBars items={data.category_breakdown} />
            </div>

            <div class="panel">
              <div class="panel-header">
                <h2 class="panel-title">按月储蓄趋势</h2>
                <span class="hint-text">储蓄资金池流入/流出与余额</span>
              </div>
              <MonthlySavingsChart points={data.monthly_savings} />
            </div>
          </div>
        </>
      ) : null}
    </section>
  );
}
