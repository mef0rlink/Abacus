import type { DailyExpensePointDto } from "../ipc/types";
import { formatYuan } from "../utils/format";

interface SevenDayBarChartProps {
  points: DailyExpensePointDto[];
}

const CHART_WIDTH = 560;
const CHART_HEIGHT = 176;
const BAR_TOP = 24;
const BAR_BOTTOM = 136;
const BAR_MAX_HEIGHT = BAR_BOTTOM - BAR_TOP;
const SLOT_WIDTH = 72;
const BAR_WIDTH = 36;
const LEFT_PAD = 28;

export function SevenDayBarChart({ points }: SevenDayBarChartProps) {
  const maxValue = points.reduce(
    (max, p) => (p.net_expense_cents > max ? p.net_expense_cents : max),
    0,
  );
  const scaleMax = maxValue > 0 ? maxValue : 1;

  return (
    <svg
      class="chart-svg"
      viewBox={`0 0 ${CHART_WIDTH} ${CHART_HEIGHT}`}
      role="img"
      aria-label="近 7 日净支出柱状图"
    >
      <line
        x1={LEFT_PAD}
        y1={BAR_BOTTOM}
        x2={CHART_WIDTH - LEFT_PAD}
        y2={BAR_BOTTOM}
        class="chart-axis"
      />
      {points.map((point, index) => {
        const clampedNet = point.net_expense_cents > 0 ? point.net_expense_cents : 0;
        const barHeight =
          clampedNet > 0
            ? Math.max(6, Math.trunc((clampedNet * BAR_MAX_HEIGHT) / scaleMax))
            : 3;
        const slotX = LEFT_PAD + index * SLOT_WIDTH;
        const barX = slotX + Math.trunc((SLOT_WIDTH - BAR_WIDTH) / 2);
        const barY = BAR_BOTTOM - barHeight;
        const centerX = slotX + Math.trunc(SLOT_WIDTH / 2);
        const hasSpend = clampedNet > 0;
        return (
          <g key={point.date}>
            <title>
              {`${point.date} 净支出 ${formatYuan(point.net_expense_cents)}（毛支出 ${formatYuan(
                point.gross_expense_cents,
              )}，冲销 ${formatYuan(point.retroactive_refund_cents)}）`}
            </title>
            {hasSpend && (
              <text
                x={centerX}
                y={barY - 6}
                text-anchor="middle"
                class="chart-value"
              >
                {formatYuan(clampedNet, false)}
              </text>
            )}
            <rect
              x={barX}
              y={barY}
              width={BAR_WIDTH}
              height={barHeight}
              rx="6"
              class={hasSpend ? "chart-bar" : "chart-bar-empty"}
            />
            <text
              x={centerX}
              y={BAR_BOTTOM + 20}
              text-anchor="middle"
              class="chart-label"
            >
              {point.label}
            </text>
          </g>
        );
      })}
    </svg>
  );
}
