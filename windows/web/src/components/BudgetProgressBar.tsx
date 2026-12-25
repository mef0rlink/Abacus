interface BudgetProgressBarProps {
  totalFundedCents: number;
  spentCents: number;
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
  totalFundedCents: number,
  spentCents: number,
  isOverdraft: boolean,
): number {
  const safeSpent = spentCents > 0 ? Math.trunc(spentCents) : 0;
  const safeTotal = totalFundedCents > 0 ? Math.trunc(totalFundedCents) : 0;
  if (safeTotal === 0) {
    return isOverdraft || safeSpent > 0 ? TRACK_WIDTH : 0;
  }
  const scaled = (BigInt(safeSpent) * BigInt(TRACK_WIDTH)) / BigInt(safeTotal);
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
  const safeTotal = totalFundedCents > 0 ? Math.trunc(totalFundedCents) : 1;
  const safeSpent = spentCents > 0 ? Math.trunc(spentCents) : 0;
  const fillWidth = computeProgressFillWidth(totalFundedCents, spentCents, isOverdraft);

  return (
    <svg
      class="progress-svg"
      viewBox={`0 0 ${TRACK_WIDTH} ${TRACK_HEIGHT}`}
      preserveAspectRatio="none"
      role="progressbar"
      aria-label={`${label} 预算使用进度`}
      aria-valuemin={0}
      aria-valuemax={safeTotal}
      aria-valuenow={Math.min(safeSpent, safeTotal)}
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
