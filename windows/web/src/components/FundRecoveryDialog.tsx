import { useEffect, useRef, useState } from "preact/hooks";

import { formatIpcError, ipc } from "../ipc/client";
import type { RecoveryPreviewDto, TransferHistoryItemDto } from "../ipc/types";
import { useEscapeLayer } from "../utils/escStack";
import {
  formatPlainYuan,
  formatYuan,
  generateIdempotencyKey,
  isPositiveCents,
  parsePositiveYuanToCents,
} from "../utils/format";
import { RetryIntentCache, submitWithRetry } from "../utils/retryIntent";
import {
  isRecoverySelectionSatisfied,
  ReplacementSelectorPanel,
  toReplacementSelectionList,
} from "./ReplacementSelectorPanel";
import { IconClose } from "./SvgIcons";

interface FundRecoveryDialogProps {
  transfer: TransferHistoryItemDto;
  onClose: () => void;
  onCommitted: () => Promise<void>;
}

export function FundRecoveryDialog({
  transfer,
  onClose,
  onCommitted,
}: FundRecoveryDialogProps) {
  const targetPoolId = transfer.from_pool_ids[0] ?? "";
  const [requestedAmountYuan, setRequestedAmountYuan] = useState("");
  const [preview, setPreview] = useState<RecoveryPreviewDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [selectedMap, setSelectedMap] = useState<Record<string, string>>({});
  const previewSeqRef = useRef(0);
  const mountedRef = useRef(true);
  const retryCacheRef = useRef(new RetryIntentCache());

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  async function loadPreview(amountOverride: string | null): Promise<void> {
    const seq = previewSeqRef.current + 1;
    previewSeqRef.current = seq;
    setLoading(true);
    setError(null);
    setSelectedMap({});
    try {
      const res = await ipc.previewFundRecovery({
        target_pool_id: targetPoolId,
        transfer_operation_id: transfer.operation_id,
        requested_amount_yuan:
          amountOverride && amountOverride.trim() ? amountOverride.trim() : null,
      });
      if (previewSeqRef.current !== seq) return;
      setPreview(res);
      if (!amountOverride) {
        setRequestedAmountYuan(
          isPositiveCents(res.outstanding_outflow_cents)
            ? formatPlainYuan(res.outstanding_outflow_cents)
            : "",
        );
      }
    } catch (err) {
      if (previewSeqRef.current !== seq) return;
      setError(formatIpcError(err));
      setPreview(null);
    } finally {
      if (previewSeqRef.current === seq) {
        setLoading(false);
      }
    }
  }

  useEffect(() => {
    void loadPreview(null);
  }, [transfer.operation_id, targetPoolId]);

  useEscapeLayer(true, () => {
    if (!submitting) onClose();
  });

  function handleReanalyze(e: Event): void {
    e.preventDefault();
    void loadPreview(requestedAmountYuan);
  }

  async function handleConfirm(): Promise<void> {
    if (!preview || !preview.is_feasible || submitting) return;
    setError(null);
    setSubmitting(true);
    try {
      const replacementSelections = preview.requires_replacement_selection
        ? toReplacementSelectionList(selectedMap)
        : [];
      const reqAmount = formatPlainYuan(preview.requested_amount_cents);
      const signature = JSON.stringify({
        targetPoolId,
        opId: transfer.operation_id,
        reqAmount,
        replacementSelections,
        rev: preview.revision,
      });
      await submitWithRetry({
        cache: retryCacheRef.current,
        signature,
        makeIdempotencyKey: () => generateIdempotencyKey("recover"),
        prepare: () =>
          ipc.prepareRecoverFunds({
            target_pool_id: targetPoolId,
            transfer_operation_id: transfer.operation_id,
            requested_amount_yuan: reqAmount,
            replacement_selections: replacementSelections,
            expected_revision: preview.revision,
          }),
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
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

  const trimmedRequested = requestedAmountYuan.trim();
  const isPreviewDirty =
    !!preview &&
    (trimmedRequested.length > 0
      ? parsePositiveYuanToCents(trimmedRequested) !== preview.requested_amount_cents
      : preview.requested_amount_cents !== preview.outstanding_outflow_cents);
  const canConfirm =
    !!preview &&
    !isPreviewDirty &&
    !loading &&
    !submitting &&
    isRecoverySelectionSatisfied(preview, selectedMap);

  return (
    <div class="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="fund-recovery-title">
      <div class="modal-card modal-card-wide modal-enter">
        <div class="modal-header">
          <div>
            <h2 id="fund-recovery-title" class="modal-title">追回已转出资金</h2>
            <p class="page-subtitle">
              {`追回至「${transfer.from_pool_names.join("、")}」 · 原转出 ${formatYuan(transfer.amount_cents)}`}
            </p>
          </div>
          <button
            type="button"
            class="icon-btn"
            aria-label="关闭追回弹窗"
            onClick={onClose}
            disabled={submitting}
          >
            <IconClose />
          </button>
        </div>

        <form class="recovery-toolbar" onSubmit={handleReanalyze}>
          <label class="field recovery-amount-field">
            <span class="field-label">本次追回金额（元）</span>
            <input
              type="text"
              inputMode="decimal"
              class="input"
              placeholder="留空按全部未追回余额"
              value={requestedAmountYuan}
              onInput={(e) => setRequestedAmountYuan((e.currentTarget as HTMLInputElement).value)}
              disabled={submitting}
            />
          </label>
          <button type="submit" class="btn btn-secondary" disabled={loading || submitting}>
            {loading ? "分析中…" : "重新分析"}
          </button>
        </form>

        {isPreviewDirty && (
          <div class="alert alert-warning">追回金额已变更，请先点击「重新分析」核对来源与缺口。</div>
        )}
        {error && <div class="alert alert-danger">{error}</div>}

        {loading && !preview ? (
          <div class="empty-box">正在沿来源链防环分析可追回资金…</div>
        ) : (
          preview && (
            <ReplacementSelectorPanel
              preview={preview}
              selectedMap={selectedMap}
              disabled={submitting}
              onChange={setSelectedMap}
            />
          )
        )}

        <div class="modal-footer">
          <button type="button" class="btn btn-secondary" onClick={onClose} disabled={submitting}>
            取消
          </button>
          <button type="button" class="btn btn-primary" disabled={!canConfirm} onClick={() => void handleConfirm()}>
            {submitting ? "追回中…" : "确认追回"}
          </button>
        </div>
      </div>
    </div>
  );
}
