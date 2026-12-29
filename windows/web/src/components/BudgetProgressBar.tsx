import type { ExactCents } from "../ipc/types";
import { maxCents, toBigIntCents } from "../utils/format";

interface BudgetProgressBarProps {
  totalFundedCents: ExactCents;
  spentCents: ExactCents;
  isOverdraft: boolean;
  label: string;
}

const TRACK_WIDTH = 240;
const TRACK_HEIGHT = 8;

/**
 * Pure integer progress bar width computation using BigInt to avoid overflow.
 * Denominator is `totalFundedCents` (original budget + allocated income + net transfers).
 */
export function computeProgressFillWidth(
  totalFundedCents: ExactCents,
  spentCents: ExactCents,
  isOverdraft: boolean,
): number {
  const safeSpent = maxCents(spentCents, 0n);
  const safeTotal = maxCents(totalFundedCents, 0n);
  if (safeTotal === 0n) {
    return isOverdraft || safeSpent > 0n ? TRACK_WIDTH : 0;
  }
  const scaled = (safeSpent * BigInt(TRACK_WIDTH)) / safeTotal;
  if (scaled >= BigInt(TRACK_WIDTH)) {
    return TRACK_WIDTH;
  }
  return Number(scaled);
}

export function BudgetProgressBar({
  totalFundedCents,
  spentCents,
  isOverdraft,
  label,
}: BudgetProgressBarProps) {
  const totalBig = toBigIntCents(totalFundedCents);
  const spentBig = toBigIntCents(spentCents);
  const safeTotal = totalBig > 0n ? totalBig : 1n;
  const safeSpent = spentBig > 0n ? spentBig : 0n;
  const fillWidth = computeProgressFillWidth(totalFundedCents, spentCents, isOverdraft);

  return (
    <svg
      class="progress-svg"
      viewBox={`0 0 ${TRACK_WIDTH} ${TRACK_HEIGHT}`}
      preserveAspectRatio="none"
      role="progressbar"
      aria-label={`${label} 预算使用进度`}
      aria-valuemin={0}
      aria-valuemax={Number(safeTotal > BigInt(Number.MAX_SAFE_INTEGER) ? 100n : safeTotal)}
      aria-valuenow={Number(
        safeTotal > BigInt(Number.MAX_SAFE_INTEGER)
          ? safeSpent >= safeTotal
            ? 100n
            : (safeSpent * 100n) / safeTotal
          : safeSpent < safeTotal
            ? safeSpent
            : safeTotal,
      )}
    >
      <rect x="0" y="0" width={TRACK_WIDTH} height={TRACK_HEIGHT} rx="4" class="progress-track" />
      {fillWidth > 0 && (
        <rect
          x="0"
          y="0"
          width={fillWidth}
          height={TRACK_HEIGHT}
          rx="4"
          class={isOverdraft ? "progress-fill-danger" : "progress-fill"}
        />
      )}
    </svg>
  );
}
