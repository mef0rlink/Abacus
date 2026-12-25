import { useEffect, useRef, useState } from "preact/hooks";

import { formatIpcError, ipc } from "../ipc/client";
import type {
  MutationImpactPreviewDto,
  QuickEntryMetaView,
  TransactionItemDto,
  UpdateTransactionPayloadRequest,
} from "../ipc/types";
import { useEscapeLayer } from "../utils/escStack";
import {
  formatBudgetStatusLabel,
  formatKindLabel,
  formatPlainYuan,
  formatYuan,
  generateIdempotencyKey,
} from "../utils/format";
import { RetryIntentCache, submitWithRetry } from "../utils/retryIntent";
import {
  isRecoverySelectionSatisfied,
  type PoolLotSelections,
  ReplacementSelectorPanel,
  toPoolReplacementsRequests,
} from "./ReplacementSelectorPanel";
import { IconCheck, IconClose, IconPlus, IconWarning } from "./SvgIcons";

interface TransactionEditModalProps {
  tx: TransactionItemDto;
  today: string;
  baseRevision?: number | null;
  onClose: () => void;
  onCommitted: () => Promise<void>;
}

interface SplitRow {
  id: string;
  targetPoolId: string;
  amountYuan: string;
}

export function TransactionEditModal({
  tx,
  today,
  baseRevision = null,
  onClose,
  onCommitted,
}: TransactionEditModalProps) {
  const [meta, setMeta] = useState<QuickEntryMetaView | null>(null);
  const [loadingMeta, setLoadingMeta] = useState(true);
  const [amountYuan, setAmountYuan] = useState(formatPlainYuan(tx.amount_cents));
  const [accountingDate, setAccountingDate] = useState(tx.accounting_date);
  const [categoryId, setCategoryId] = useState(tx.category_id ?? "");
  const [note, setNote] = useState(tx.note);
  const [selectedBudgetIds, setSelectedBudgetIds] = useState<string[]>(
    tx.linked_budgets.map((b) => b.budget_id),
  );
  const [splits, setSplits] = useState<SplitRow[]>(
    tx.income_allocations.map((a, i) => ({
      id: `split-${i}`,
      targetPoolId: a.target_pool_id,
      amountYuan: formatPlainYuan(a.amount_cents),
    })),
  );

  const [preview, setPreview] = useState<MutationImpactPreviewDto | null>(null);
  const [selections, setSelections] = useState<PoolLotSelections>({});
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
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
    ipc
      .getQuickEntryMeta()
      .then((res) => {
        if (active && mountedRef.current) {
          setMeta(res);
          setLoadingMeta(false);
        }
      })
      .catch((err) => {
        if (active && mountedRef.current) {
          setError(formatIpcError(err));
          setLoadingMeta(false);
        }
      });
    return () => {
      active = false;
    };
  }, []);

  useEscapeLayer(true, () => {
    if (submitting) return;
    if (preview) {
      setPreview(null);
      setSelections({});
    } else {
      onClose();
    }
  });

  function buildPayload(): UpdateTransactionPayloadRequest {
    if (tx.kind === "expense") {
      return {
        kind: "expense",
        amount_yuan: amountYuan,
        accounting_date: accountingDate,
        category_id: categoryId || null,
        budget_ids: selectedBudgetIds,
        note,
      };
    }
    if (tx.kind === "income") {
      return {
        kind: "income",
        amount_yuan: amountYuan,
        accounting_date: accountingDate,
        category_id: categoryId || null,
        allocations: splits.map((r) => ({
          target_pool_id: r.targetPoolId,
          amount_yuan: r.amountYuan,
        })),
        note,
      };
    }
    return {
      kind: "refund",
      amount_yuan: amountYuan,
      accounting_date: accountingDate,
      note,
    };
  }

  async function handlePreviewOrSave(e: Event): Promise<void> {
    e.preventDefault();
    if (!meta || submitting) return;
    setError(null);
    setSubmitting(true);
    try {
      const payload = buildPayload();
      const prev = await ipc.previewUpdateTransaction(tx.id, payload);
      if (!mountedRef.current) return;
      if (
        !prev.is_feasible ||
        prev.requires_replacement_selection ||
        prev.overdraft_warnings.length > 0
      ) {
        setPreview(prev);
        setSelections({});
        setSubmitting(false);
        return;
      }
      const expectedRev = baseRevision ?? prev.revision;
      const signature = JSON.stringify({ txId: tx.id, payload, expectedRev, repls: [] });
      let needsRefreshedPreview = false;
      await submitWithRetry({
        cache: retryCacheRef.current,
        signature,
        makeIdempotencyKey: () => generateIdempotencyKey("upd-tx"),
        prepare: () =>
          ipc.prepareUpdateTransaction({
            transaction_id: tx.id,
            payload,
            replacement_selections: [],
            expected_revision: expectedRev,
          }),
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
        allowAutoReprepareOnStale: false,
        onNeedsConfirmation: () => {
          needsRefreshedPreview = true;
        },
      });
      if (!mountedRef.current) return;
      if (needsRefreshedPreview) {
        const refreshed = await ipc.previewUpdateTransaction(tx.id, payload);
        if (!mountedRef.current) return;
        setPreview(refreshed);
        setSelections({});
        setSubmitting(false);
        return;
      }
      await onCommitted();
      if (!mountedRef.current) return;
      onClose();
    } catch (err) {
      if (!mountedRef.current) return;
      setError(formatIpcError(err));
      setSubmitting(false);
    }
  }

  async function handleConfirmPreview(): Promise<void> {
    if (!preview || !preview.is_feasible || submitting) return;
    setSubmitting(true);
    setError(null);
    try {
      const payload = buildPayload();
      const repls = toPoolReplacementsRequests(preview.recovery_previews, selections);
      const userConfirmedOverdraft = preview.overdraft_warnings.length > 0;
      const expectedRev = baseRevision ?? preview.revision;
      const signature = JSON.stringify({
        txId: tx.id,
        payload,
        expectedRev,
        repls,
        userConfirmedOverdraft,
      });
      await submitWithRetry({
        cache: retryCacheRef.current,
        signature,
        makeIdempotencyKey: () => generateIdempotencyKey("upd-tx"),
        prepare: () =>
          ipc.prepareUpdateTransaction({
            transaction_id: tx.id,
            payload,
            replacement_selections: repls,
            expected_revision: expectedRev,
          }),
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

  const allSatisfied =
    !!preview &&
    preview.is_feasible &&
    preview.recovery_previews.every((rp) =>
      isRecoverySelectionSatisfied(rp, selections[rp.target_pool_id]),
    );

  return (
    <div class="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="edit-tx-title">
      <div class="modal-card modal-card-wide modal-enter">
        <div class="modal-header">
          <h2 id="edit-tx-title" class="modal-title">{`编辑${formatKindLabel(tx.kind)}`}</h2>
          <button
            type="button"
            class="icon-btn"
            aria-label="关闭编辑弹窗"
            disabled={submitting}
            onClick={onClose}
          >
            <IconClose />
          </button>
        </div>

        {loadingMeta ? (
          <div class="empty-box">正在加载编辑选项…</div>
        ) : !meta ? (
          <div class="alert alert-danger">{error ?? "加载失败"}</div>
        ) : preview ? (
          <div class="recovery-sections">
            {!preview.is_feasible && (
              <div class="alert alert-danger row-gap">
                <IconWarning className="icon-sm" />
                <span>{preview.blocking_reason ?? "当前修改不可执行。"}</span>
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
                  .map((w) => `预算「${w.budget_name}」将变为 ${formatYuan(w.balance_after_cents)}`)
                  .join("；")}
                。确认后将保留负余额。
              </div>
            )}
            {error && <div class="alert alert-danger">{error}</div>}
            <div class="modal-footer">
              <button
                type="button"
                class="btn btn-secondary"
                disabled={submitting}
                onClick={() => {
                  setPreview(null);
                  setError(null);
                }}
              >
                返回修改
              </button>
              <button
                type="button"
                class="btn btn-primary"
                disabled={!allSatisfied || submitting}
                onClick={() => void handleConfirmPreview()}
              >
                {submitting ? "保存中…" : "确认保存"}
              </button>
            </div>
          </div>
        ) : (
          <form class="form-stack" onSubmit={handlePreviewOrSave}>
            <div class="form-grid-2">
              <label class="field">
                <span class="field-label">金额（元）</span>
                <input
                  type="text"
                  inputMode="decimal"
                  class="input input-amount"
                  value={amountYuan}
                  onInput={(e) => setAmountYuan((e.currentTarget as HTMLInputElement).value)}
                  required
                />
              </label>
              <label class="field">
                <span class="field-label">日期</span>
                <input
                  type="date"
                  class="input"
                  max={meta.today || today || undefined}
                  value={accountingDate}
                  onInput={(e) => setAccountingDate((e.currentTarget as HTMLInputElement).value)}
                  required
                />
              </label>
            </div>

            {tx.kind !== "refund" && (
              <label class="field">
                <span class="field-label">分类</span>
                <select
                  class="input"
                  value={categoryId}
                  onChange={(e) => setCategoryId((e.currentTarget as HTMLSelectElement).value)}
                >
                  <option value="">未分类</option>
                  {meta.categories.map((cat) => (
                    <option key={cat.id} value={cat.id}>
                      {cat.name}
                    </option>
                  ))}
                </select>
              </label>
            )}

            {tx.kind === "expense" && (
              <div class="field">
                <span class="field-label">关联预算（可多选，全额扣减）</span>
                <div class="budget-select-grid" role="group" aria-label="编辑关联预算">
                  {meta.budgets.map((b) => {
                    const checked = selectedBudgetIds.includes(b.id);
                    const archivedOutOfRange =
                      b.status === "archived" &&
                      (accountingDate < b.start_date || accountingDate > b.end_date);
                    return (
                      <button
                        key={b.id}
                        type="button"
                        role="checkbox"
                        aria-checked={checked}
                        disabled={archivedOutOfRange && !checked}
                        class={
                          checked
                            ? "budget-check-card budget-check-card-selected"
                            : "budget-check-card"
                        }
                        onClick={() =>
                          setSelectedBudgetIds((prev) =>
                            prev.includes(b.id)
                              ? prev.filter((id) => id !== b.id)
                              : [...prev, b.id],
                          )
                        }
                      >
                        <span class={checked ? "check-box check-box-checked" : "check-box"}>
                          {checked && <IconCheck />}
                        </span>
                        <span class="budget-check-body">
                          <span class="budget-check-top">
                            <span class="budget-check-name">{b.name}</span>
                            <span
                              class={
                                checked
                                  ? "state-pill state-pill-selected"
                                  : "state-pill state-pill-idle"
                              }
                            >
                              {checked ? "已关联" : "未关联"}
                            </span>
                          </span>
                          <span class="budget-check-meta">
                            {`${b.start_date}~${b.end_date} · ${formatBudgetStatusLabel(b.status)}`}
                          </span>
                        </span>
                      </button>
                    );
                  })}
                </div>
              </div>
            )}

            {tx.kind === "income" && (
              <div class="field">
                <div class="field-label-row">
                  <span class="field-label">收入拆分去向</span>
                  <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    onClick={() =>
                      setSplits((prev) => [
                        ...prev,
                        {
                          id: `split-${Date.now()}`,
                          targetPoolId: meta.unallocated_pool_id,
                          amountYuan: "",
                        },
                      ])
                    }
                  >
                    <IconPlus className="icon-sm" />
                    <span>添加拆分</span>
                  </button>
                </div>
                <div class="split-list">
                  {splits.map((row) => (
                    <div key={row.id} class="split-row">
                      <select
                        class="input"
                        value={row.targetPoolId}
                        onChange={(e) => {
                          const val = (e.currentTarget as HTMLSelectElement).value;
                          setSplits((prev) =>
                            prev.map((r) => (r.id === row.id ? { ...r, targetPoolId: val } : r)),
                          );
                        }}
                      >
                        <option value={meta.savings_pool_id}>储蓄资金池</option>
                        <option value={meta.unallocated_pool_id}>未分配资金池</option>
                        {meta.budgets
                          .filter(
                            (b) => b.status !== "archived" || b.pool_id === row.targetPoolId,
                          )
                          .map((b) => (
                            <option key={b.pool_id} value={b.pool_id}>
                              {`预算：${b.name}（${b.start_date}~${b.end_date} · ${formatBudgetStatusLabel(b.status)}）`}
                            </option>
                          ))}
                      </select>
                      <input
                        type="text"
                        inputMode="decimal"
                        class="input"
                        value={row.amountYuan}
                        onInput={(e) => {
                          const val = (e.currentTarget as HTMLInputElement).value;
                          setSplits((prev) =>
                            prev.map((r) => (r.id === row.id ? { ...r, amountYuan: val } : r)),
                          );
                        }}
                        required
                      />
                      {splits.length > 1 && (
                        <button
                          type="button"
                          class="icon-btn"
                          aria-label="移除拆分"
                          onClick={() =>
                            setSplits((prev) => prev.filter((r) => r.id !== row.id))
                          }
                        >
                          <IconClose className="icon-sm" />
                        </button>
                      )}
                    </div>
                  ))}
                </div>
              </div>
            )}

            <label class="field">
              <span class="field-label">备注</span>
              <input
                type="text"
                class="input"
                maxLength={120}
                value={note}
                onInput={(e) => setNote((e.currentTarget as HTMLInputElement).value)}
              />
            </label>

            {error && <div class="alert alert-danger">{error}</div>}
            <div class="modal-footer">
              <button type="button" class="btn btn-secondary" onClick={onClose} disabled={submitting}>
                取消
              </button>
              <button type="submit" class="btn btn-primary" disabled={submitting}>
                {submitting ? "检查中…" : "保存修改"}
              </button>
            </div>
          </form>
        )}
      </div>
    </div>
  );
}
