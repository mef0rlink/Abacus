import { useEffect, useRef, useState } from "preact/hooks";

import { formatIpcError, ipc } from "../ipc/client";
import type {
  BudgetSummaryDto,
  LinkedBudgetTagDto,
  MutationImpactPreviewDto,
  QuickEntryMetaView,
  TransactionItemDto,
  UpdateTransactionPayloadRequest,
} from "../ipc/types";
import { useEscapeLayer } from "../utils/escStack";
import {
  formatBudgetOptionLabel,
  formatKindLabel,
  formatPlainYuan,
  formatYuan,
  generateIdempotencyKey,
} from "../utils/format";
import {
  canonicalizePoolReplacements,
  RetryIntentCache,
  submitWithPreviewAndRetry,
  submitWithRetry,
} from "../utils/retryIntent";
import {
  BoundedBudgetMultiSelect,
  BoundedCategorySelect,
  BoundedIncomeBudgetToolbar,
  buildIncomeSplitRowBudgets,
  mergePinnedCategories,
} from "./OptionPickers";
import {
  isRecoverySelectionSatisfied,
  type PoolLotSelections,
  ReplacementSelectorPanel,
  toPoolReplacementsRequests,
} from "./ReplacementSelectorPanel";
import { IconClose, IconPlus, IconWarning } from "./SvgIcons";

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

export function canToggleEditBudgetLink(
  status: string,
  startDate: string,
  endDate: string,
  accountingDate: string,
  originalDate: string,
  wasOriginallyLinked: boolean,
  currentlyChecked: boolean,
): { disabled: boolean; suffix: string } {
  const archivedOutOfRange =
    status === "archived" && (accountingDate < startDate || accountingDate > endDate);
  if (!archivedOutOfRange) {
    return { disabled: false, suffix: "" };
  }
  const canKeepSameDate = wasOriginallyLinked && accountingDate === originalDate;
  if (canKeepSameDate) {
    return { disabled: false, suffix: currentlyChecked ? "（已保留原关联）" : "" };
  }
  if (currentlyChecked) {
    return { disabled: false, suffix: "（改期超出归档预算范围，需先解绑）" };
  }
  return { disabled: true, suffix: "（日期超期不可关联）" };
}

export function resolveInvalidLinkedBudgets(
  linkedBudgets: LinkedBudgetTagDto[],
  selectedBudgetIds: string[],
  meta: QuickEntryMetaView,
): LinkedBudgetTagDto[] {
  const selectedSet = new Set(selectedBudgetIds);
  const loadedIds = new Set(meta.budgets.map((b) => b.id));
  const hasExplicitMissing = Array.isArray(meta.missing_selected_budget_ids);
  const missingSet = new Set(meta.missing_selected_budget_ids ?? []);
  return linkedBudgets.filter((lb) => {
    if (!selectedSet.has(lb.budget_id)) return false;
    if (lb.is_deleted) return true;
    if (loadedIds.has(lb.budget_id)) return false;
    return hasExplicitMissing
      ? missingSet.has(lb.budget_id)
      : !meta.selected_ids_truncated;
  });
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
  const [incomePageBudgets, setIncomePageBudgets] = useState<BudgetSummaryDto[] | null>(null);
  const [incomeKnownByPool, setIncomeKnownByPool] = useState<Map<string, BudgetSummaryDto>>(
    () => new Map(),
  );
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
  const frozenBaseRevisionRef = useRef<number | null>(baseRevision);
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
      .getQuickEntryMeta(
        null,
        tx.category_id,
        tx.linked_budgets.map((b) => b.budget_id),
        tx.income_allocations.map((a) => a.target_pool_id),
      )
      .then((res) => {
        if (active && mountedRef.current) {
          if (frozenBaseRevisionRef.current === null) {
            frozenBaseRevisionRef.current = res.revision;
          }
          setMeta(res);
          setIncomeKnownByPool(new Map(res.budgets.map((b) => [b.pool_id, b])));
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
      const signature = JSON.stringify({ txId: tx.id, payload, repls: [] });
      let needsRefreshedPreview = false;
      const outcome = await submitWithPreviewAndRetry({
        cache: retryCacheRef.current,
        signature,
        makeIdempotencyKey: () => generateIdempotencyKey("upd-tx"),
        preview: () => ipc.previewUpdateTransaction(tx.id, payload),
        needsInteractivePreview: (prev) =>
          !prev.is_feasible ||
          prev.requires_replacement_selection ||
          prev.overdraft_warnings.length > 0,
        onInteractivePreview: (prev) => {
          if (mountedRef.current) {
            setPreview(prev);
            setSelections({});
            setSubmitting(false);
          }
        },
        prepare: (prev) =>
          ipc.prepareUpdateTransaction({
            transaction_id: tx.id,
            payload,
            replacement_selections: [],
            expected_revision: frozenBaseRevisionRef.current ?? prev.revision,
          }),
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
        allowAutoReprepareOnStale: false,
        onNeedsConfirmation: () => {
          needsRefreshedPreview = true;
        },
      });
      if (!mountedRef.current || outcome === "needs_preview") return;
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
      const repls = canonicalizePoolReplacements(
        toPoolReplacementsRequests(preview.recovery_previews, selections),
      );
      const userConfirmedOverdraft = preview.overdraft_warnings.length > 0;
      const expectedRev = frozenBaseRevisionRef.current ?? preview.revision;
      const signature = JSON.stringify({
        txId: tx.id,
        payload,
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
                <BoundedCategorySelect
                  value={categoryId}
                  onChange={(val) => setCategoryId(val)}
                  onSelectItem={(item) => {
                    if (!item) return;
                    setMeta((prev) =>
                      prev
                        ? { ...prev, categories: mergePinnedCategories(prev.categories, [item]) }
                        : prev,
                    );
                  }}
                  initialItems={meta.categories}
                  initialTotalCount={meta.categories_total_count ?? meta.categories.length}
                  initialHasMore={meta.categories_has_more ?? false}
                  emptyOptionLabel="未分类"
                  disabled={submitting}
                />
              </label>
            )}

            {tx.kind === "expense" && (
              <div class="field">
                <span class="field-label">关联预算（可多选，全额扣减）</span>
                {(() => {
                  const invalidLinked = resolveInvalidLinkedBudgets(
                    tx.linked_budgets,
                    selectedBudgetIds,
                    meta,
                  );
                  if (invalidLinked.length === 0) return null;
                  return (
                    <div class="alert alert-warning form-stack">
                      <div class="field-label-row">
                        <span>检测到已删除/已清理的预算关联（不阻塞仅改备注或金额）</span>
                        <button
                          type="button"
                          class="btn btn-secondary btn-sm"
                          onClick={() => {
                            const bad = new Set(invalidLinked.map((x) => x.budget_id));
                            setSelectedBudgetIds((prev) => prev.filter((id) => !bad.has(id)));
                          }}
                        >
                          一键解绑全部失效预算
                        </button>
                      </div>
                      {invalidLinked.map((lb) => (
                        <div key={lb.budget_id} class="field-label-row">
                          <span>{`${lb.budget_name}（已失效）`}</span>
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            onClick={() =>
                              setSelectedBudgetIds((prev) =>
                                prev.filter((id) => id !== lb.budget_id),
                              )
                            }
                          >
                            解绑
                          </button>
                        </div>
                      ))}
                    </div>
                  );
                })()}
                <BoundedBudgetMultiSelect
                  ariaLabel="编辑关联预算"
                  selectedBudgetIds={selectedBudgetIds}
                  onToggle={(bid) =>
                    setSelectedBudgetIds((prev) =>
                      prev.includes(bid) ? prev.filter((id) => id !== bid) : [...prev, bid],
                    )
                  }
                  initialItems={meta.budgets}
                  initialTotalCount={meta.budgets_total_count ?? meta.budgets.length}
                  initialHasMore={meta.budgets_has_more ?? false}
                  includeArchived={true}
                  disabled={submitting}
                  getCardState={(b, checked) => {
                    const wasOriginallyLinked = tx.linked_budgets.some(
                      (lb) => lb.budget_id === b.id,
                    );
                    const toggleState = canToggleEditBudgetLink(
                      b.status,
                      b.start_date,
                      b.end_date,
                      accountingDate,
                      tx.accounting_date,
                      wasOriginallyLinked,
                      checked,
                    );
                    return { disabled: toggleState.disabled, metaSuffix: toggleState.suffix };
                  }}
                />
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
                <BoundedIncomeBudgetToolbar
                  totalCount={meta.budgets_total_count ?? meta.budgets.length}
                  hasMore={meta.budgets_has_more ?? false}
                  includeArchived={false}
                  selectedPoolIds={splits.map((s) => s.targetPoolId).filter(Boolean)}
                  disabled={submitting}
                  onLoaded={(pageItems, selectedItems) => {
                    setIncomePageBudgets(pageItems);
                    setIncomeKnownByPool((prev) => {
                      const next = new Map(prev);
                      for (const b of pageItems) next.set(b.pool_id, b);
                      for (const b of selectedItems) next.set(b.pool_id, b);
                      return next;
                    });
                  }}
                />
                <div class="split-list">
                  {splits.map((row) => {
                    const rowBudgets = buildIncomeSplitRowBudgets({
                      baseBudgets: meta.budgets,
                      searchPageBudgets: incomePageBudgets,
                      knownBudgetsByPoolId: incomeKnownByPool,
                      rowTargetPoolId: row.targetPoolId,
                      savingsPoolId: meta.savings_pool_id,
                      unallocatedPoolId: meta.unallocated_pool_id,
                      includeArchivedForSelected: true,
                    });
                    return (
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
                          {row.targetPoolId !== meta.savings_pool_id &&
                            row.targetPoolId !== meta.unallocated_pool_id &&
                            !rowBudgets.some((b) => b.pool_id === row.targetPoolId) && (
                              <option value={row.targetPoolId}>
                                {(() => {
                                  const targetName =
                                    tx.income_allocations.find(
                                      (a) => a.target_pool_id === row.targetPoolId,
                                    )?.target_name ?? row.targetPoolId;
                                  const confirmedMissingPool = Array.isArray(
                                    meta.missing_selected_pool_ids,
                                  )
                                    ? meta.missing_selected_pool_ids.includes(row.targetPoolId)
                                    : !meta.selected_ids_truncated;
                                  return confirmedMissingPool
                                    ? `预算：${targetName}（已失效）`
                                    : `预算：${targetName}`;
                                })()}
                              </option>
                            )}
                          {rowBudgets.map((b) => (
                            <option key={b.pool_id} value={b.pool_id}>
                              {formatBudgetOptionLabel(b, rowBudgets, "预算：")}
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
                    );
                  })}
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
