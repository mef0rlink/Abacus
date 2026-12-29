import { useEffect, useRef, useState } from "preact/hooks";

import { formatIpcError, ipc } from "../ipc/client";
import type {
  BudgetDetailDto,
  MissedExpensesView,
  MutationImpactPreviewDto,
  PreparedMutationDto,
} from "../ipc/types";
import { useEscapeLayer } from "../utils/escStack";
import {
  addDaysIso,
  formatYuan,
  generateIdempotencyKey,
  isPositiveCents,
} from "../utils/format";
import {
  commitConfirmedWithRetry,
  RetryIntentCache,
  submitWithRetry,
} from "../utils/retryIntent";
import { OverdraftConfirmDialog } from "./OverdraftConfirmDialog";
import {
  isRecoverySelectionSatisfied,
  ReplacementSelectorPanel,
  toReplacementSelectionList,
} from "./ReplacementSelectorPanel";
import { IconCheck, IconClose, IconWarning } from "./SvgIcons";

interface BudgetExtendDialogProps {
  budget: BudgetDetailDto;
  today: string;
  onClose: () => void;
  onCommitted: () => Promise<void>;
}

export function BudgetExtendDialog({
  budget,
  today,
  onClose,
  onCommitted,
}: BudgetExtendDialogProps) {
  const isArchived = budget.status === "archived" || isPositiveCents(budget.settled_carried_cents);
  const oldEnd = budget.end_date;
  const minNewEnd = isArchived
    ? today > oldEnd
      ? today
      : addDaysIso(oldEnd, 1)
    : addDaysIso(oldEnd, 1);

  const [step, setStep] = useState<1 | 2>(1);
  const [newEndDate, setNewEndDate] = useState(minNewEnd);
  const [preview, setPreview] = useState<MutationImpactPreviewDto | null>(null);
  const [selectedLots, setSelectedLots] = useState<Record<string, string>>({});
  const [missed, setMissed] = useState<MissedExpensesView | null>(null);
  const [checkedExpenseIds, setCheckedExpenseIds] = useState<string[]>([]);
  const [pendingAttachPlan, setPendingAttachPlan] = useState<{
    dto: PreparedMutationDto;
    idempotencyKey: string;
  } | null>(null);
  const [loading, setLoading] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const previewSeqRef = useRef(0);
  const mountedRef = useRef(true);
  const retryCacheRef = useRef(new RetryIntentCache());

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  async function runPreview(targetDate: string): Promise<void> {
    if (!targetDate) return;
    const seq = previewSeqRef.current + 1;
    previewSeqRef.current = seq;
    setLoading(true);
    setError(null);
    setSelectedLots({});
    try {
      const res = await ipc.previewExtendBudget(budget.id, targetDate);
      if (previewSeqRef.current !== seq || !mountedRef.current) return;
      setPreview(res);
    } catch (err) {
      if (previewSeqRef.current !== seq || !mountedRef.current) return;
      setPreview(null);
      setError(formatIpcError(err));
    } finally {
      if (previewSeqRef.current === seq && mountedRef.current) {
        setLoading(false);
      }
    }
  }

  useEffect(() => {
    void runPreview(newEndDate);
  }, [budget.id]);

  useEscapeLayer(true, () => {
    if (submitting) return;
    if (pendingAttachPlan) {
      setPendingAttachPlan(null);
      setError(null);
    } else {
      onClose();
    }
  });

  const recovery = preview?.recovery_previews[0] ?? null;
  const canExtend =
    !!preview &&
    preview.is_feasible &&
    !loading &&
    !submitting &&
    (!recovery || isRecoverySelectionSatisfied(recovery, selectedLots));

const MISSED_PAGE_SIZE = 30;

  async function loadMissedPage(offset: number): Promise<void> {
    const windowStart = addDaysIso(oldEnd, 1);
    const windowEnd = newEndDate < today ? newEndDate : today;
    if (windowStart > windowEnd) return;
    setLoading(true);
    setError(null);
    try {
      const missedRes = await ipc.getMissedExpensesForBudget(
        budget.id,
        windowStart,
        windowEnd,
        MISSED_PAGE_SIZE,
        offset,
      );
      if (!mountedRef.current) return;
      setMissed(missedRes);
    } catch (err) {
      if (mountedRef.current) setError(formatIpcError(err));
    } finally {
      if (mountedRef.current) setLoading(false);
    }
  }

  async function handleConfirmExtend(): Promise<void> {
    if (!preview || !canExtend) return;
    setSubmitting(true);
    setError(null);
    try {
      const repls = recovery?.requires_replacement_selection
        ? toReplacementSelectionList(selectedLots)
        : [];
      const signature = JSON.stringify({
        step: "extend",
        budgetId: budget.id,
        newEndDate,
        repls,
        rev: preview.revision,
      });
      await submitWithRetry({
        cache: retryCacheRef.current,
        signature,
        makeIdempotencyKey: () => generateIdempotencyKey("extend"),
        prepare: () =>
          ipc.prepareExtendBudget({
            budget_id: budget.id,
            new_end_date: newEndDate,
            replacement_selections: repls,
            expected_revision: preview.revision,
          }),
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
        allowAutoReprepareOnStale: false,
      });
      if (!mountedRef.current) return;
      await onCommitted();

      // Strictly query missed expenses only in [old_end + 1, min(today, new_end)].
      const windowStart = addDaysIso(oldEnd, 1);
      const windowEnd = newEndDate < today ? newEndDate : today;
      if (windowStart <= windowEnd) {
        const missedRes = await ipc.getMissedExpensesForBudget(
          budget.id,
          windowStart,
          windowEnd,
          MISSED_PAGE_SIZE,
          0,
        );
        if (!mountedRef.current) return;
        if (missedRes.total_count > 0 || missedRes.items.length > 0) {
          setMissed(missedRes);
          setCheckedExpenseIds([]); // Strictly default unchecked!
          setStep(2);
          setSubmitting(false);
          return;
        }
      }
      if (!mountedRef.current) return;
      onClose();
    } catch (err) {
      if (!mountedRef.current) return;
      setError(formatIpcError(err));
      setSubmitting(false);
    }
  }

  function toggleExpense(id: string): void {
    setCheckedExpenseIds((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  }

  async function handleAttachMissed(): Promise<void> {
    if (!missed || checkedExpenseIds.length === 0 || submitting) return;
    setSubmitting(true);
    setError(null);
    try {
      const signature = JSON.stringify({
        step: "attach",
        budgetId: budget.id,
        checkedExpenseIds,
        rev: missed.revision,
      });
      const outcome = await submitWithRetry({
        cache: retryCacheRef.current,
        signature,
        makeIdempotencyKey: () => generateIdempotencyKey("attach"),
        prepare: () =>
          ipc.prepareAttachExpensesToBudget(
            budget.id,
            checkedExpenseIds,
            missed.revision,
          ),
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
        allowAutoReprepareOnStale: false,
        onNeedsConfirmation: (dto, idempotencyKey) => {
          if (mountedRef.current) {
            setPendingAttachPlan({ dto, idempotencyKey });
            setSubmitting(false);
          }
        },
      });
      if (!mountedRef.current || outcome === "needs_confirmation") return;
      await onCommitted();
      if (!mountedRef.current) return;
      onClose();
    } catch (err) {
      if (!mountedRef.current) return;
      setError(formatIpcError(err));
      setSubmitting(false);
    }
  }

  async function confirmAttachOverdraft(): Promise<void> {
    if (!pendingAttachPlan || submitting) return;
    setSubmitting(true);
    setError(null);
    try {
      await commitConfirmedWithRetry({
        cache: retryCacheRef.current,
        dto: pendingAttachPlan.dto,
        idempotencyKey: pendingAttachPlan.idempotencyKey,
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
      });
      if (!mountedRef.current) return;
      setPendingAttachPlan(null);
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
    <>
      <div class="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="extend-budget-title">
      <div class="modal-card modal-card-wide modal-enter">
        <div class="modal-header">
          <div>
            <h2 id="extend-budget-title" class="modal-title">
              {step === 1
                ? isArchived
                  ? `重新延期「${budget.name}」`
                  : `延期预算「${budget.name}」`
                : "逐笔补入遗漏期间支出"}
            </h2>
            <p class="page-subtitle">
              {step === 1
                ? `原周期 ${budget.start_date} ~ ${budget.end_date}${
                    isPositiveCents(budget.settled_carried_cents)
                      ? ` · 已结转储蓄 ${formatYuan(budget.settled_carried_cents)}`
                      : ""
                  }`
                : "不会自动加入任何账目，仅将你勾选的遗漏支出计入本预算"}
            </p>
          </div>
          <button
            type="button"
            class="icon-btn"
            aria-label="关闭延期弹窗"
            disabled={submitting}
            onClick={onClose}
          >
            <IconClose />
          </button>
        </div>

        {error && <div class="alert alert-danger">{error}</div>}

        {step === 1 ? (
          <div class="recovery-sections">
            <div class="recovery-toolbar">
              <label class="field recovery-amount-field">
                <span class="field-label">新结束日期（含当天）</span>
                <input
                  type="date"
                  class="input"
                  min={minNewEnd}
                  value={newEndDate}
                  disabled={submitting}
                  onInput={(e) => {
                    const val = (e.currentTarget as HTMLInputElement).value;
                    setNewEndDate(val);
                    void runPreview(val);
                  }}
                />
              </label>
              <button
                type="button"
                class="btn btn-secondary"
                disabled={loading || submitting}
                onClick={() => void runPreview(newEndDate)}
              >
                {loading ? "分析中…" : "重新分析"}
              </button>
            </div>

            {loading && !preview ? (
              <div class="empty-box">正在分析结转资金追回路径…</div>
            ) : preview ? (
              <>
                {!preview.is_feasible && (
                  <div class="alert alert-danger row-gap">
                    <IconWarning className="icon-sm" />
                    <span>{preview.blocking_reason ?? "资金不足，无法完成重新延期。"}</span>
                  </div>
                )}
                {recovery ? (
                  <ReplacementSelectorPanel
                    preview={recovery}
                    selectedMap={selectedLots}
                    disabled={submitting}
                    onChange={setSelectedLots}
                  />
                ) : (
                  <div class="alert alert-info">
                    当前无已结转储蓄资金需要追回，确认后直接更新预算结束日期。
                  </div>
                )}
              </>
            ) : null}

            {missed && missed.total_count > missed.limit && (
              <div class="pagination-bar">
                <span class="hint-text">
                  {`共 ${missed.total_count} 笔 · 当前 ${missed.offset + 1}–${missed.offset + missed.items.length}`}
                </span>
                <div class="row-gap">
                  <button
                    type="button"
                    class="btn btn-secondary btn-sm"
                    disabled={loading || submitting || missed.offset === 0}
                    onClick={() => void loadMissedPage(Math.max(0, missed.offset - missed.limit))}
                  >
                    上一页
                  </button>
                  <button
                    type="button"
                    class="btn btn-secondary btn-sm"
                    disabled={loading || submitting || !missed.has_more}
                    onClick={() => void loadMissedPage(missed.offset + missed.limit)}
                  >
                    下一页
                  </button>
                </div>
              </div>
            )}

            <div class="modal-footer">
              <button type="button" class="btn btn-secondary" onClick={onClose} disabled={submitting}>
                取消
              </button>
              <button
                type="button"
                class="btn btn-primary"
                disabled={!canExtend}
                onClick={() => void handleConfirmExtend()}
              >
                {submitting ? "处理中…" : isArchived ? "确认追回并重新延期" : "确认延期"}
              </button>
            </div>
          </div>
        ) : (
          <div class="recovery-sections">
            <div class="budget-select-grid" role="group" aria-label="遗漏期间支出勾选">
              {missed?.items.map((item) => {
                const checked = checkedExpenseIds.includes(item.id);
                return (
                  <button
                    key={item.id}
                    type="button"
                    role="checkbox"
                    aria-checked={checked}
                    disabled={submitting}
                    class={
                      checked
                        ? "budget-check-card budget-check-card-selected"
                        : "budget-check-card"
                    }
                    onClick={() => toggleExpense(item.id)}
                  >
                    <span class={checked ? "check-box check-box-checked" : "check-box"}>
                      {checked && <IconCheck />}
                    </span>
                    <span class="budget-check-body">
                      <span class="budget-check-top">
                        <span class="budget-check-name">{`${item.category_name_snapshot} · ${item.note || "无备注"}`}</span>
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
                        {`${item.accounting_date} · 净额 ${formatYuan(item.net_expense_cents)}`}
                        {item.refunded_cents > 0
                          ? `（原 ${formatYuan(item.amount_cents)}，已退 ${formatYuan(item.refunded_cents)}）`
                          : ""}
                      </span>
                    </span>
                  </button>
                );
              })}
            </div>

            {missed && missed.total_count > missed.limit && (
              <div class="pagination-bar">
                <span class="hint-text">
                  {`共 ${missed.total_count} 笔 · 当前 ${missed.offset + 1}–${missed.offset + missed.items.length}`}
                </span>
                <div class="row-gap">
                  <button
                    type="button"
                    class="btn btn-secondary btn-sm"
                    disabled={loading || submitting || missed.offset === 0}
                    onClick={() => void loadMissedPage(Math.max(0, missed.offset - missed.limit))}
                  >
                    上一页
                  </button>
                  <button
                    type="button"
                    class="btn btn-secondary btn-sm"
                    disabled={loading || submitting || !missed.has_more}
                    onClick={() => void loadMissedPage(missed.offset + missed.limit)}
                  >
                    下一页
                  </button>
                </div>
              </div>
            )}

            <div class="modal-footer">
              <button type="button" class="btn btn-secondary" onClick={onClose} disabled={submitting}>
                暂不补入
              </button>
              <button
                type="button"
                class="btn btn-primary"
                disabled={checkedExpenseIds.length === 0 || submitting}
                onClick={() => void handleAttachMissed()}
              >
                {submitting
                  ? "补入中…"
                  : `补入已选（${checkedExpenseIds.length} 笔）`}
              </button>
            </div>
          </div>
        )}
      </div>
    </div>

      {pendingAttachPlan && (
        <OverdraftConfirmDialog
          warnings={pendingAttachPlan.dto.warnings}
          submitting={submitting}
          errorMessage={error}
          onCancel={() => {
            if (submitting) return;
            retryCacheRef.current.clear();
            setPendingAttachPlan(null);
            setError(null);
          }}
          onConfirm={confirmAttachOverdraft}
        />
      )}
    </>
  );
}
