import type {
  CategoryBreakdownItemDto,
  MonthlySavingsPointDto,
  TrendPointDto,
} from "../ipc/types";
import {
  absCents,
  formatBpsPercent,
  formatYuan,
  isNegativeCents,
  isPositiveCents,
  maxCents,
  toBigIntCents,
} from "../utils/format";

const CHART_CLASSES = [
  "chart-seg-1",
  "chart-seg-2",
  "chart-seg-3",
  "chart-seg-4",
  "chart-seg-5",
  "chart-seg-6",
];

const W = 560;
const H = 190;
const PAD_L = 44;
const PAD_R = 20;
const PAD_T = 22;
const PAD_B = 34;
const PLOT_W = W - PAD_L - PAD_R;
const PLOT_H = H - PAD_T - PAD_B;
const BASE_Y = PAD_T + PLOT_H;

export function TrendChart({ points }: { points: TrendPointDto[] }) {
  if (points.length === 0) {
    return <div class="empty-inline">当前区间暂无趋势数据。</div>;
  }
  const maxVal = points.reduce(
    (m, p) => maxCents(maxCents(m, maxCents(p.net_expense_cents, 0n)), maxCents(p.income_cents, 0n)),
    0n,
  );
  const scaleMax = maxVal > 0n ? maxVal : 1n;
  const count = points.length;
  const slotW = PLOT_W / count;
  const labelStep = count > 16 ? Math.ceil(count / 10) : 1;

  const scaleY = (raw: bigint) => BASE_Y - Number((raw * BigInt(PLOT_H)) / scaleMax);

  const expenseLine = points
    .map((p, i) => {
      const cx = Math.round(PAD_L + i * slotW + slotW / 2);
      const cy = Math.round(scaleY(maxCents(p.net_expense_cents, 0n)));
      return `${cx},${cy}`;
    })
    .join(" ");

  const incomeLine = points
    .map((p, i) => {
      const cx = Math.round(PAD_L + i * slotW + slotW / 2);
      const cy = Math.round(scaleY(maxCents(p.income_cents, 0n)));
      return `${cx},${cy}`;
    })
    .join(" ");

  return (
    <div>
      <svg class="chart-svg" viewBox={`0 0 ${W} ${H}`} role="img" aria-label="支出与收入趋势图">
        <line x1={PAD_L} y1={PAD_T} x2={W - PAD_R} y2={PAD_T} class="chart-grid" />
        <line x1={PAD_L} y1={Math.round(PAD_T + PLOT_H / 2)} x2={W - PAD_R} y2={Math.round(PAD_T + PLOT_H / 2)} class="chart-grid" />
        <line x1={PAD_L} y1={BASE_Y} x2={W - PAD_R} y2={BASE_Y} class="chart-axis" />
        <text x={PAD_L - 6} y={PAD_T + 4} text-anchor="end" class="chart-label">
          {maxVal > 0n ? formatYuan(maxVal, false) : "0"}
        </text>
        <text x={PAD_L - 6} y={BASE_Y + 4} text-anchor="end" class="chart-label">0</text>
        {count > 1 && <polyline points={incomeLine} fill="none" class="chart-line-income" />}
        {count > 1 && <polyline points={expenseLine} fill="none" class="chart-line-expense" />}
        {points.map((p, i) => {
          const cx = Math.round(PAD_L + i * slotW + slotW / 2);
          const ey = Math.round(scaleY(maxCents(p.net_expense_cents, 0n)));
          const iy = Math.round(scaleY(maxCents(p.income_cents, 0n)));
          const showLabel = i % labelStep === 0 || i === count - 1;
          return (
            <g key={p.key}>
              <title>{`${p.key} · 净支出 ${formatYuan(p.net_expense_cents)} · 收入 ${formatYuan(p.income_cents)}`}</title>
              <circle cx={cx} cy={iy} r={count > 20 ? 2 : 3.2} class="chart-dot-income" />
              <circle cx={cx} cy={ey} r={count > 20 ? 2 : 3.2} class="chart-dot-expense" />
              {showLabel && (
                <text x={cx} y={BASE_Y + 18} text-anchor="middle" class="chart-label">
                  {p.label}
                </text>
              )}
            </g>
          );
        })}
      </svg>
      <div class="chart-legend">
        <span class="chart-legend-item">
          <svg class="legend-swatch" viewBox="0 0 12 12" aria-hidden="true">
            <rect width="12" height="12" rx="3" class="chart-dot-expense" />
          </svg>
          净支出（跨月退款已回溯）
        </span>
        <span class="chart-legend-item">
          <svg class="legend-swatch" viewBox="0 0 12 12" aria-hidden="true">
            <rect width="12" height="12" rx="3" class="chart-dot-income" />
          </svg>
          普通收入
        </span>
      </div>
    </div>
  );
}

export function CategoryDonutAndBars({ items }: { items: CategoryBreakdownItemDto[] }) {
  if (items.length === 0) {
    return <div class="empty-inline">当前区间暂无分类支出记录。</div>;
  }
  const positiveItems = items.filter((i) => isPositiveCents(i.net_expense_cents));
  const totalPositive = positiveItems.reduce((s, i) => s + toBigIntCents(i.net_expense_cents), 0n);
  const maxItem = items.reduce((m, i) => maxCents(m, maxCents(i.net_expense_cents, 0n)), 1n);

  // Donut via SVG stroke-dasharray on normalized 100-unit circumference (pure integer math)
  let accBps = 0;
  const r = 48;
  const circ = 301; // ~ 2 * pi * 48 rounded to integer

  return (
    <div class="cat-chart-layout">
      <svg class="donut-svg" viewBox="0 0 132 132" role="img" aria-label="分类支出占比环形图">
        <circle cx="66" cy="66" r={r} fill="none" stroke-width="18" class="donut-track" />
        {totalPositive > 0n &&
          positiveItems.map((item, idx) => {
            const len = Math.max(1, Math.round((item.share_bps * circ) / 10000));
            const offset = -Math.round((accBps * circ) / 10000);
            accBps += item.share_bps;
            const cls = CHART_CLASSES[idx % CHART_CLASSES.length];
            return (
              <circle
                key={`${item.category_id ?? "uncat"}-${item.category_name}`}
                cx="66"
                cy="66"
                r={r}
                fill="none"
                stroke-width="18"
                stroke-dasharray={`${len} ${circ}`}
                stroke-dashoffset={offset}
                transform="rotate(-90 66 66)"
                class={cls}
              >
                <title>{`${item.category_name}：${formatYuan(item.net_expense_cents)}（${formatBpsPercent(item.share_bps)}）`}</title>
              </circle>
            );
          })}
        <text x="66" y="62" text-anchor="middle" class="donut-center-label">净支出</text>
        <text x="66" y="79" text-anchor="middle" class="donut-center-val">
          {formatYuan(totalPositive, false)}
        </text>
      </svg>

      <div class="cat-bar-list">
        {items.map((item, idx) => {
          const barW = Number((maxCents(item.net_expense_cents, 0n) * 200n) / maxItem);
          const cls = CHART_CLASSES[idx % CHART_CLASSES.length];
          return (
            <div key={`${item.category_id ?? "uncat"}-${item.category_name}`} class="cat-bar-row">
              <div class="cat-bar-head">
                <span class="row-gap">
                  <svg class="legend-swatch" viewBox="0 0 12 12" aria-hidden="true">
                    <rect width="12" height="12" rx="3" class={cls} />
                  </svg>
                  <span>{item.category_name}</span>
                  {isPositiveCents(item.retroactive_refunds_cents) && (
                    <span class="hint-text">
                      {`已冲销 ${formatYuan(item.retroactive_refunds_cents)}`}
                    </span>
                  )}
                </span>
                <span class="cat-bar-meta">
                  <strong>{formatYuan(item.net_expense_cents)}</strong>
                  <span class="hint-text">{formatBpsPercent(item.share_bps)}</span>
                </span>
              </div>
              <svg class="progress-svg" viewBox="0 0 200 7" preserveAspectRatio="none" aria-hidden="true">
                <rect x="0" y="0" width="200" height="7" rx="3.5" class="progress-track" />
                {barW > 0 && (
                  <rect x="0" y="0" width={barW} height="7" rx="3.5" class={cls} />
                )}
              </svg>
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function MonthlySavingsChart({ points }: { points: MonthlySavingsPointDto[] }) {
  if (points.length === 0) {
    return <div class="empty-inline">暂无按月储蓄趋势数据。</div>;
  }
  const maxAbs = points.reduce(
    (m, p) => maxCents(maxCents(m, absCents(p.net_change_cents)), maxCents(p.closing_balance_cents, 0n)),
    0n,
  );
  const scaleMax = maxAbs > 0n ? maxAbs : 1n;
  const count = points.length;
  const slotW = PLOT_W / count;
  const barW = Math.min(34, Math.max(12, Math.trunc(slotW / 2)));

  const scaleY = (raw: bigint) => BASE_Y - Number((raw * BigInt(PLOT_H)) / scaleMax);

  const linePts = points
    .map((p, i) => {
      const cx = Math.round(PAD_L + i * slotW + slotW / 2);
      const cy = Math.round(scaleY(maxCents(p.closing_balance_cents, 0n)));
      return `${cx},${cy}`;
    })
    .join(" ");

  return (
    <div>
      <svg class="chart-svg" viewBox={`0 0 ${W} ${H}`} role="img" aria-label="按月储蓄趋势图">
        <line x1={PAD_L} y1={PAD_T} x2={W - PAD_R} y2={PAD_T} class="chart-grid" />
        <line x1={PAD_L} y1={BASE_Y} x2={W - PAD_R} y2={BASE_Y} class="chart-axis" />
        <text x={PAD_L - 6} y={PAD_T + 4} text-anchor="end" class="chart-label">
          {maxAbs > 0n ? formatYuan(maxAbs, false) : "0"}
        </text>
        <text x={PAD_L - 6} y={BASE_Y + 4} text-anchor="end" class="chart-label">0</text>
        {points.map((p, i) => {
          const cx = Math.round(PAD_L + i * slotW + slotW / 2);
          const bx = cx - Math.trunc(barW / 2);
          const mag = absCents(p.net_change_cents);
          const bh = mag > 0n ? Math.max(5, Number((mag * BigInt(PLOT_H)) / scaleMax)) : 3;
          const by = BASE_Y - bh;
          return (
            <g key={p.month}>
              <title>{`${p.month} · 净变动 ${formatYuan(p.net_change_cents)} · 月末储蓄 ${formatYuan(p.closing_balance_cents)}`}</title>
              <rect
                x={bx}
                y={by}
                width={barW}
                height={bh}
                rx="4"
                class={isNegativeCents(p.net_change_cents) ? "chart-bar-outflow" : "chart-bar"}
              />
              <text x={cx} y={BASE_Y + 18} text-anchor="middle" class="chart-label">
                {p.label}
              </text>
            </g>
          );
        })}
        {count > 1 && <polyline points={linePts} fill="none" class="chart-line-savings" />}
        {points.map((p, i) => {
          const cx = Math.round(PAD_L + i * slotW + slotW / 2);
          const cy = Math.round(scaleY(maxCents(p.closing_balance_cents, 0n)));
          return <circle key={`pt-${p.month}`} cx={cx} cy={cy} r="3.2" class="chart-dot-savings" />;
        })}
      </svg>
      <div class="chart-legend">
        <span class="chart-legend-item">
          <svg class="legend-swatch" viewBox="0 0 12 12" aria-hidden="true">
            <rect width="12" height="12" rx="3" class="chart-bar" />
          </svg>
          月度净流入
        </span>
        <span class="chart-legend-item">
          <svg class="legend-swatch" viewBox="0 0 12 12" aria-hidden="true">
            <rect width="12" height="12" rx="3" class="chart-bar-outflow" />
          </svg>
          月度净流出
        </span>
        <span class="chart-legend-item">
          <svg class="legend-swatch" viewBox="0 0 12 12" aria-hidden="true">
            <rect width="12" height="12" rx="3" class="chart-dot-savings" />
          </svg>
          月末储蓄余额
        </span>
      </div>
    </div>
  );
}
