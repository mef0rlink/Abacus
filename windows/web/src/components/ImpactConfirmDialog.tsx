import { useEffect, useRef, useState } from "preact/hooks";

import { formatIpcError } from "../ipc/client";
import type {
  MutationImpactPreviewDto,
  PoolReplacementsRequest,
  PreparedMutationDto,
} from "../ipc/types";
import { useEscapeLayer } from "../utils/escStack";
import { formatKindLabel, formatYuan, generateIdempotencyKey } from "../utils/format";
import { RetryIntentCache, submitWithRetry } from "../utils/retryIntent";
import { ipc } from "../ipc/client";
import {
  isRecoverySelectionSatisfied,
  type PoolLotSelections,
  ReplacementSelectorPanel,
  toPoolReplacementsRequests,
} from "./ReplacementSelectorPanel";
import { IconClose, IconWarning } from "./SvgIcons";

interface ImpactConfirmDialogProps {
  title: string;
  subtitle: string;
  confirmLabel: string;
  danger?: boolean;
  loadPreview: () => Promise<MutationImpactPreviewDto>;
  prepare: (
    replacements: PoolReplacementsRequest[],
    expectedRevision: number,
    unlinkDeletedBudgets?: boolean,
  ) => Promise<PreparedMutationDto>;
  idempotencyPrefix: string;
  onClose: () => void;
  onCommitted: () => Promise<void>;
}

export function ImpactConfirmDialog({
  title,
  subtitle,
  confirmLabel,
  danger = false,
  loadPreview,
  prepare,
  idempotencyPrefix,
  onClose,
  onCommitted,
}: ImpactConfirmDialogProps) {
  const [preview, setPreview] = useState<MutationImpactPreviewDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selections, setSelections] = useState<PoolLotSelections>({});
  const [unlinkDeletedBudgets, setUnlinkDeletedBudgets] = useState(true);
  const mountedRef = useRef(true);
  const retryCacheRef = useRef(new RetryIntentCache());

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError(null);
    loadPreview()
      .then((res) => {
        if (active && mountedRef.current) {
          setPreview(res);
          setLoading(false);
        }
      })
      .catch((err) => {
        if (active && mountedRef.current) {
          setError(formatIpcError(err));
          setLoading(false);
        }
      });
    return () => {
      active = false;
    };
  }, []);

  useEscapeLayer(true, () => {
    if (!submitting) onClose();
  });

  const hasInvalidBudgets =
    !!preview && (preview.invalid_linked_budgets?.length ?? 0) > 0;
  const allSatisfied =
    !!preview &&
    preview.is_feasible &&
    (!hasInvalidBudgets || unlinkDeletedBudgets) &&
    preview.recovery_previews.every((rp) =>
      isRecoverySelectionSatisfied(rp, selections[rp.target_pool_id]),
    );

  async function handleConfirm(): Promise<void> {
    if (!preview || !allSatisfied || submitting) return;
    setSubmitting(true);
    setError(null);
    try {
      const repls = toPoolReplacementsRequests(preview.recovery_previews, selections);
      const userConfirmedOverdraft = preview.overdraft_warnings.length > 0;
      const signature = JSON.stringify({
        prefix: idempotencyPrefix,
        rev: preview.revision,
        repls,
        unlinkDeletedBudgets: hasInvalidBudgets && unlinkDeletedBudgets,
        userConfirmedOverdraft,
      });
      await submitWithRetry({
        cache: retryCacheRef.current,
        signature,
        makeIdempotencyKey: () => generateIdempotencyKey(idempotencyPrefix),
        prepare: () =>
          prepare(repls, preview.revision, hasInvalidBudgets && unlinkDeletedBudgets),
        commit: async (dto, key) => {
          await ipc.commitPlan(dto.plan_token, key, userConfirmedOverdraft);
        },
        allowAutoReprepareOnStale: false,
      });
      if (!mountedRef.current) return;
      await onCommitted();
      if (!mountedRef.current) return;
      onClose();
    } catch (err) {
      if (!mountedRef.current) return;
      setError(formatIpcError(err));
      setSubmitting(false);
    }
  }

  return (
    <div class="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="impact-dialog-title">
      <div class="modal-card modal-card-wide modal-enter">
        <div class="modal-header">
          <div>
            <h2 id="impact-dialog-title" class="modal-title">{title}</h2>
            <p class="page-subtitle">{subtitle}</p>
          </div>
          <button
            type="button"
            class="icon-btn"
            aria-label="关闭确认弹窗"
            disabled={submitting}
            onClick={onClose}
          >
            <IconClose />
          </button>
        </div>

        {error && <div class="alert alert-danger">{error}</div>}

        {loading ? (
          <div class="empty-box">正在分析操作影响与来源链…</div>
        ) : preview ? (
          <div class="recovery-sections">
            {!preview.is_feasible && (
              <div class="alert alert-danger row-gap">
                <IconWarning className="icon-sm" />
                <span>{preview.blocking_reason ?? "当前操作不可执行。"}</span>
              </div>
            )}

            {hasInvalidBudgets && (
              <div class="alert alert-warning form-stack">
                <span>
                  {`以下关联预算已删除或已清理：${(preview.invalid_linked_budgets ?? [])
                    .map((b) => b.budget_name)
                    .join("、")}`}
                </span>
                <label class="checkbox-row">
                  <input
                    type="checkbox"
                    checked={unlinkDeletedBudgets}
                    disabled={submitting}
                    onChange={(e) =>
                      setUnlinkDeletedBudgets((e.currentTarget as HTMLInputElement).checked)
                    }
                  />
                  <span>解除失效预算关联后恢复（收入分配将改入未分配资金池）</span>
                </label>
              </div>
            )}

            {preview.bundled_refunds.length > 0 && (
              <div class="recovery-block">
                <h3 class="recovery-block-title">
                  {`关联退款将一并处理（共 ${preview.bundled_refunds.length} 笔）`}
                </h3>
                <div class="recovery-leg-list">
                  {preview.bundled_refunds.map((rf) => (
                    <div key={rf.id} class="recovery-leg-row">
                      <span>{`${rf.accounting_date ?? ""} · ${formatKindLabel(rf.tx_kind ?? "refund")} · ${rf.note || rf.title}`}</span>
                      <strong>{formatYuan(rf.amount_cents)}</strong>
                    </div>
                  ))}
                </div>
              </div>
            )}

            {preview.recovery_previews.map((rp) => (
              <ReplacementSelectorPanel
                key={rp.target_pool_id}
                preview={rp}
                selectedMap={selections[rp.target_pool_id] ?? {}}
                disabled={submitting}
                onChange={(next) =>
                  setSelections((prev) => ({ ...prev, [rp.target_pool_id]: next }))
                }
              />
            ))}

            {preview.overdraft_warnings.length > 0 && (
              <div class="alert alert-warning">
                {preview.overdraft_warnings
                  .map(
                    (w) =>
                      `预算「${w.budget_name}」将超支至 ${formatYuan(w.balance_after_cents)}（超支 ${formatYuan(w.overdraft_amount_cents)}）`,
                  )
                  .join("；")}
                。点击确认将保留负余额并继续。
              </div>
            )}
          </div>
        ) : null}

        <div class="modal-footer">
          <button type="button" class="btn btn-secondary" onClick={onClose} disabled={submitting}>
            取消
          </button>
          <button
            type="button"
            class={danger ? "btn btn-danger" : "btn btn-primary"}
            disabled={!allSatisfied || loading || submitting}
            onClick={() => void handleConfirm()}
          >
            {submitting ? "处理中…" : confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
