import type {
  PoolReplacementsRequest,
  RecoveryPreviewDto,
  ReplacementSelectionRequest,
} from "../ipc/types";
import {
  formatPlainYuan,
  formatYuan,
  isZeroCents,
  parsePositiveYuanToCents,
  toBigIntCents,
} from "../utils/format";
import { IconCheck, IconWarning } from "./SvgIcons";

export type PoolLotSelections = Record<string, Record<string, string>>;

export function sumLotSelectionCents(map: Record<string, string> | undefined): bigint {
  if (!map) return 0n;
  let total = 0n;
  for (const val of Object.values(map)) {
    const parsed = parsePositiveYuanToCents(val);
    if (parsed !== null) total += BigInt(parsed);
  }
  return total;
}

export function isRecoverySelectionSatisfied(
  preview: RecoveryPreviewDto,
  lotMap: Record<string, string> | undefined,
): boolean {
  if (!preview.is_feasible) return false;
  if (!preview.requires_replacement_selection) return true;
  if (!lotMap) return false;
  const entries = Object.entries(lotMap).filter(([, v]) => v.trim().length > 0);
  if (entries.length === 0) return false;
  let sum = 0n;
  for (const [lotId, raw] of entries) {
    const parsed = parsePositiveYuanToCents(raw);
    if (parsed === null) return false;
    const cand = preview.replacement_candidates.find((c) => c.lot_id === lotId);
    if (!cand || parsed > cand.available_amount_cents) return false;
    sum += BigInt(parsed);
  }
  return sum === toBigIntCents(preview.shortfall_amount_cents);
}

export function toReplacementSelectionList(
  lotMap: Record<string, string> | undefined,
): ReplacementSelectionRequest[] {
  if (!lotMap) return [];
  return Object.entries(lotMap)
    .filter(([, amt]) => amt.trim().length > 0)
    .map(([lot_id, amount_yuan]) => ({
      lot_id,
      amount_yuan: amount_yuan.trim(),
    }));
}

export function toPoolReplacementsRequests(
  previews: RecoveryPreviewDto[],
  allSelections: PoolLotSelections,
): PoolReplacementsRequest[] {
  return previews
    .filter((p) => p.requires_replacement_selection)
    .map((p) => ({
      pool_id: p.target_pool_id,
      selections: toReplacementSelectionList(allSelections[p.target_pool_id]),
    }));
}

interface ReplacementSelectorPanelProps {
  preview: RecoveryPreviewDto;
  selectedMap: Record<string, string>;
  disabled?: boolean;
  onChange: (next: Record<string, string>) => void;
}

export function ReplacementSelectorPanel({
  preview,
  selectedMap,
  disabled = false,
  onChange,
}: ReplacementSelectorPanelProps) {
  function toggleCandidate(lotId: string, availableCents: number): void {
    const next = { ...selectedMap };
    if (lotId in next) {
      delete next[lotId];
    } else {
      const currentSelected = sumLotSelectionCents(next);
      const shortfall = toBigIntCents(preview.shortfall_amount_cents);
      const remainingNeed = shortfall > currentSelected ? shortfall - currentSelected : 0n;
      const availBig = BigInt(availableCents);
      const take = remainingNeed > 0n && remainingNeed < availBig ? remainingNeed : availBig;
      next[lotId] = formatPlainYuan(take);
    }
    onChange(next);
  }

  function updateCandidateAmount(lotId: string, value: string): void {
    onChange({ ...selectedMap, [lotId]: value });
  }

  const selectedTotalCents = sumLotSelectionCents(selectedMap);
  const diffCents = toBigIntCents(preview.shortfall_amount_cents) - selectedTotalCents;
  const hasInvalid = Object.entries(selectedMap).some(([lotId, raw]) => {
    const parsed = parsePositiveYuanToCents(raw);
    if (parsed === null) return true;
    const cand = preview.replacement_candidates.find((c) => c.lot_id === lotId);
    return !cand || parsed > cand.available_amount_cents;
  });

  return (
    <div class="recovery-sections">
      <div class="recovery-summary-grid">
        <div class="recovery-stat">
          <span class="hint-text">目标池</span>
          <strong>{preview.target_pool_name}</strong>
        </div>
        <div class="recovery-stat">
          <span class="hint-text">需追回</span>
          <strong>{formatYuan(preview.requested_amount_cents)}</strong>
        </div>
        <div class="recovery-stat">
          <span class="hint-text">同源可用</span>
          <strong>{formatYuan(preview.same_origin_available_total_cents)}</strong>
        </div>
        <div class="recovery-stat">
          <span class="hint-text">最大可追回</span>
          <strong class={preview.is_feasible ? "text-income" : "text-danger"}>
            {formatYuan(preview.max_recoverable_amount_cents)}
          </strong>
        </div>
      </div>

      {!preview.is_feasible && (
        <div class="alert alert-danger row-gap">
          <IconWarning className="icon-sm" />
          <span>
            {isZeroCents(preview.outstanding_outflow_cents) &&
            isZeroCents(preview.max_recoverable_amount_cents)
              ? "该笔转出资金已全部回流至原资金池，无需重复追回。"
              : `可追回总额（${formatYuan(preview.max_recoverable_amount_cents)}）不足以满足本次请求（${formatYuan(preview.requested_amount_cents)}），整项操作不可提交。`}
          </span>
        </div>
      )}

      {preview.same_origin_legs.length > 0 && (
        <div class="recovery-block">
          <h3 class="recovery-block-title">同源未耗用资金（自动按跳数与 FIFO 规划）</h3>
          <div class="recovery-leg-list">
            {preview.same_origin_legs.map((leg) => (
              <div key={leg.lot_id} class="recovery-leg-row">
                <div class="row-gap">
                  <span class="badge badge-neutral">{`${leg.hop_depth}跳`}</span>
                  <span>{leg.pool_name}</span>
                </div>
                <span class="tx-meta">
                  {`可用 ${formatYuan(leg.available_amount_cents)} · 计划 ${formatYuan(leg.planned_amount_cents)}`}
                </span>
              </div>
            ))}
          </div>
        </div>
      )}

      {preview.receiving_shortfalls.length > 0 && (
        <div class="recovery-block">
          <h3 class="recovery-block-title">接收资金池已耗用 / 缺口明细</h3>
          <div class="recovery-leg-list">
            {preview.receiving_shortfalls.map((sf) => (
              <div key={sf.pool_id} class="recovery-leg-row">
                <span>{sf.pool_name}</span>
                <span class="tx-meta text-danger">
                  {`消费 ${formatYuan(sf.consumed_amount_cents)} · 抵扣缺口 ${formatYuan(sf.deficit_absorbed_amount_cents)}`}
                </span>
              </div>
            ))}
          </div>
        </div>
      )}

      {preview.requires_replacement_selection && (
        <div class="recovery-block">
          <div class="field-label-row">
            <h3 class="recovery-block-title">显式勾选替代来源片段（严格补齐缺口）</h3>
            <span
              class={
                diffCents === 0n && !hasInvalid
                  ? "hint-text text-income"
                  : "hint-text text-danger"
              }
            >
              {`缺口 ${formatYuan(preview.shortfall_amount_cents)} · 已选 ${formatYuan(selectedTotalCents)} · ${
                diffCents === 0n
                  ? "已匹配"
                  : diffCents > 0n
                    ? `差 ${formatYuan(diffCents)}`
                    : `超 ${formatYuan(-diffCents)}`
              }`}
            </span>
          </div>
          <div class="budget-select-grid" role="group" aria-label="替代来源片段选择">
            {preview.replacement_candidates.map((cand) => {
              const checked = cand.lot_id in selectedMap;
              return (
                <div
                  key={cand.lot_id}
                  class={
                    checked
                      ? "budget-check-card budget-check-card-selected replacement-card"
                      : "budget-check-card replacement-card"
                  }
                >
                  <button
                    type="button"
                    role="checkbox"
                    aria-checked={checked}
                    disabled={disabled}
                    class="replacement-card-toggle"
                    onClick={() => toggleCandidate(cand.lot_id, cand.available_amount_cents)}
                  >
                    <span class={checked ? "check-box check-box-checked" : "check-box"}>
                      {checked && <IconCheck />}
                    </span>
                    <span class="budget-check-body">
                      <span class="budget-check-top">
                        <span class="budget-check-name">{cand.pool_name}</span>
                        <span
                          class={
                            checked
                              ? "state-pill state-pill-selected"
                              : "state-pill state-pill-idle"
                          }
                        >
                          {checked ? "已选" : "未选"}
                        </span>
                      </span>
                      <span class="budget-check-meta">
                        {`序号 #${cand.created_order} · 可调取 ${formatYuan(cand.available_amount_cents)}`}
                        {cand.is_from_shortfall_pool ? " · 缺口预算优先" : ""}
                      </span>
                    </span>
                  </button>
                  {checked && (
                    <input
                      type="text"
                      inputMode="decimal"
                      class="input input-compact"
                      aria-label={`${cand.pool_name} 替代金额`}
                      value={selectedMap[cand.lot_id]}
                      onInput={(e) =>
                        updateCandidateAmount(
                          cand.lot_id,
                          (e.currentTarget as HTMLInputElement).value,
                        )
                      }
                      disabled={disabled}
                    />
                  )}
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
