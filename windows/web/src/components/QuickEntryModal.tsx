import { useEffect, useRef, useState } from "preact/hooks";

import { formatIpcError, ipc } from "../ipc/client";
import type {
  ExpenseRequest,
  MutationImpactPreviewDto,
  PreparedMutationDto,
  QuickEntryMetaView,
  TransactionKind,
} from "../ipc/types";
import {
  formatBudgetStatusLabel,
  formatPlainYuan,
  formatYuan,
  generateIdempotencyKey,
  parsePositiveYuanToCents,
} from "../utils/format";
import { useEscapeLayer } from "../utils/escStack";
import { RetryIntentCache, submitWithRetry } from "../utils/retryIntent";
import { OverdraftConfirmDialog } from "./OverdraftConfirmDialog";
import {
  isRecoverySelectionSatisfied,
  type PoolLotSelections,
  ReplacementSelectorPanel,
  toPoolReplacementsRequests,
} from "./ReplacementSelectorPanel";
import { IconCheck, IconClose, IconPlus, IconWarning } from "./SvgIcons";

interface QuickEntryModalProps {
  defaultDate: string;
  initialTab?: TransactionKind;
  initialRefundExpenseId?: string | null;
  standalone?: boolean;
  onTodaySynced?: (today: string) => void;
  onClose: () => void;
  onCommitted: () => Promise<void>;
}

/**
 * Keep the server-reported Shanghai `today` when the user has not edited the date field.
 */
export function resolveQuickEntryDate(
  currentDate: string,
  serverToday: string,
  dateTouched: boolean,
): string {
  if (!dateTouched && serverToday) {
    return serverToday;
  }
  return currentDate || serverToday;
}

/**
 * Centralized guard ensuring incomplete metadata or unmatched refund selection can never submit.
 */
export function canSubmitQuickEntry(
  tab: TransactionKind,
  hasMeta: boolean,
  loadingMeta: boolean,
  submitting: boolean,
  hasSelectedRefundExpense: boolean,
): boolean {
  if (!hasMeta || loadingMeta || submitting) {
    return false;
  }
  if (tab === "refund" && !hasSelectedRefundExpense) {
    return false;
  }
  return true;
}

interface SplitRow {
  id: string;
  targetPoolId: string;
  amountYuan: string;
}

export function QuickEntryModal({
  defaultDate,
  initialTab = "expense",
  initialRefundExpenseId = null,
  standalone = false,
  onTodaySynced,
  onClose,
  onCommitted,
}: QuickEntryModalProps) {
  const [tab, setTab] = useState<TransactionKind>(initialTab);
  const [meta, setMeta] = useState<QuickEntryMetaView | null>(null);
  const [loadingMeta, setLoadingMeta] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const [amountYuan, setAmountYuan] = useState("");
  const [accountingDate, setAccountingDate] = useState(defaultDate);
  const [categoryId, setCategoryId] = useState<string>("");
  const [note, setNote] = useState("");
  const [selectedBudgetIds, setSelectedBudgetIds] = useState<string[]>([]);

  const [splits, setSplits] = useState<SplitRow[]>([]);
  const [refundExpenseId, setRefundExpenseId] = useState(initialRefundExpenseId ?? "");

  const [pendingPlan, setPendingPlan] = useState<{
    dto: PreparedMutationDto;
    idempotencyKey: string;
  } | null>(null);
  const [retroPreview, setRetroPreview] = useState<{
    req: ExpenseRequest;
    preview: MutationImpactPreviewDto;
  } | null>(null);
  const [retroSelections, setRetroSelections] = useState<PoolLotSelections>({});

  const amountInputRef = useRef<HTMLInputElement>(null);
  const dateTouchedRef = useRef(false);
  const mountedRef = useRef(true);
  const metaSeqRef = useRef(0);
  const retryCacheRef = useRef(new RetryIntentCache());

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  async function loadMeta(): Promise<void> {
    const seq = metaSeqRef.current + 1;
    metaSeqRef.current = seq;
    setLoadingMeta(true);
    setError(null);
    try {
      const res = await ipc.getQuickEntryMeta(initialRefundExpenseId);
      if (!mountedRef.current || metaSeqRef.current !== seq) return;
      setMeta(res);
      onTodaySynced?.(res.today);
      setAccountingDate((prev) =>
        resolveQuickEntryDate(prev, res.today, dateTouchedRef.current),
      );
      setSplits((prev) =>
        prev.length > 0
          ? prev
          : [
              {
                id: "split-1",
                targetPoolId: res.savings_pool_id,
                amountYuan: "",
              },
            ],
      );
      if (initialRefundExpenseId) {
        setRefundExpenseId(initialRefundExpenseId);
      } else if (res.refundable_expenses.length > 0) {
        setRefundExpenseId((prev) =>
          prev && res.refundable_expenses.some((x) => x.id === prev)
            ? prev
            : res.refundable_expenses[0].id,
        );
      }
      setLoadingMeta(false);
      setTimeout(() => {
        if (mountedRef.current) amountInputRef.current?.focus();
      }, 20);
    } catch (err) {
      if (!mountedRef.current || metaSeqRef.current !== seq) return;
      setMeta(null);
      setError(formatIpcError(err));
      setLoadingMeta(false);
    }
  }

  useEffect(() => {
    void loadMeta();
  }, [initialRefundExpenseId]);

  useEscapeLayer(true, () => {
    if (submitting) return;
    if (pendingPlan) {
      setPendingPlan(null);
    } else if (retroPreview) {
      setRetroPreview(null);
      setRetroSelections({});
    } else {
      retryCacheRef.current.clear();
      onClose();
    }
  });

  function toggleBudget(budgetId: string): void {
    setSelectedBudgetIds((prev) =>
      prev.includes(budgetId)
        ? prev.filter((id) => id !== budgetId)
        : [...prev, budgetId],
    );
  }

  function addSplitRow(): void {
    if (!meta) return;
    setSplits((prev) => [
      ...prev,
      {
        id: `split-${Date.now()}-${prev.length + 1}`,
        targetPoolId: meta.unallocated_pool_id,
        amountYuan: "",
      },
    ]);
  }

  function removeSplitRow(id: string): void {
    setSplits((prev) => (prev.length <= 1 ? prev : prev.filter((r) => r.id !== id)));
  }

  function updateSplit(id: string, patch: Partial<SplitRow>): void {
    setSplits((prev) => prev.map((r) => (r.id === id ? { ...r, ...patch } : r)));
  }

  function fillRemainingIntoRow(id: string): void {
    const totalCents = parsePositiveYuanToCents(amountYuan);
    if (totalCents === null) return;
    const otherCents = splits.reduce((sum, row) => {
      if (row.id === id) return sum;
      return sum + (parsePositiveYuanToCents(row.amountYuan) ?? 0);
    }, 0);
    const remain = totalCents - otherCents;
    if (remain > 0) {
      updateSplit(id, { amountYuan: formatPlainYuan(remain) });
    }
  }

  function incomeSplitDeltaText(): { text: string; matched: boolean } {
    const totalCents = parsePositiveYuanToCents(amountYuan) ?? 0;
    const assigned = splits.reduce(
      (sum, row) => sum + (parsePositiveYuanToCents(row.amountYuan) ?? 0),
      0,
    );
    const diff = totalCents - assigned;
    if (totalCents === 0) return { text: "请先输入收入总额", matched: false };
    if (diff === 0) return { text: `已全部分配：${formatYuan(assigned)}`, matched: true };
    if (diff > 0) return { text: `待分配：${formatYuan(diff)}`, matched: false };
    return { text: `超出总额：${formatYuan(-diff)}`, matched: false };
  }

  async function handleSubmit(e: Event): Promise<void> {
    e.preventDefault();
    if (!meta || submitting) return;
    setError(null);
    setSubmitting(true);
    try {
      let prepareFn: () => Promise<PreparedMutationDto>;
      let signature: string;

      if (tab === "expense") {
        const expReq: ExpenseRequest = {
          amount_yuan: amountYuan,
          accounting_date: accountingDate,
          category_id: categoryId || null,
          budget_ids: selectedBudgetIds,
          note,
        };
        const touchesArchived = selectedBudgetIds.some((bid) => {
          const b = meta.budgets.find((x) => x.id === bid);
          return b && b.status === "archived";
        });
        if (touchesArchived) {
          const prev = await ipc.previewExpenseRetroactive(expReq);
          if (!mountedRef.current) return;
          if (!prev.is_feasible || prev.requires_replacement_selection) {
            setRetroPreview({ req: expReq, preview: prev });
            setRetroSelections({});
            setSubmitting(false);
            return;
          }
          signature = JSON.stringify({ tab, expReq, rev: prev.revision });
          prepareFn = () =>
            ipc.prepareExpenseRetroactive({
              expense: expReq,
              replacement_selections: [],
              expected_revision: prev.revision,
            });
        } else {
          signature = JSON.stringify({ tab, expReq });
          prepareFn = () => ipc.prepareExpense(expReq);
        }
      } else if (tab === "income") {
        const incReq = {
          amount_yuan: amountYuan,
          accounting_date: accountingDate,
          category_id: categoryId || null,
          allocations: splits.map((r) => ({
            target_pool_id: r.targetPoolId,
            amount_yuan: r.amountYuan,
          })),
          note,
        };
        signature = JSON.stringify({ tab, incReq });
        prepareFn = () => ipc.prepareIncome(incReq);
      } else {
        const matched = meta.refundable_expenses.find((x) => x.id === refundExpenseId);
        if (!matched) {
          throw { code: "EXPENSE_NOT_FOUND", message: "请选择有效的可退款原支出。" };
        }
        const refReq = {
          original_expense_id: matched.id,
          amount_yuan: amountYuan,
          accounting_date: accountingDate,
          note,
        };
        signature = JSON.stringify({ tab, refReq });
        prepareFn = () => ipc.prepareRefund(refReq);
      }

      const outcome = await submitWithRetry({
        cache: retryCacheRef.current,
        signature,
        makeIdempotencyKey: () => generateIdempotencyKey(`qe-${tab}`),
        prepare: prepareFn,
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
        allowAutoReprepareOnStale: true,
        onNeedsConfirmation: (dto, idempotencyKey) => {
          if (mountedRef.current) {
            setPendingPlan({ dto, idempotencyKey });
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

  async function confirmRetroactiveSubmit(): Promise<void> {
    if (!retroPreview || submitting) return;
    setSubmitting(true);
    setError(null);
    try {
      const repls = toPoolReplacementsRequests(
        retroPreview.preview.recovery_previews,
        retroSelections,
      );
      const prepared = await ipc.prepareExpenseRetroactive({
        expense: retroPreview.req,
        replacement_selections: repls,
        expected_revision: retroPreview.preview.revision,
      });
      if (!mountedRef.current) return;
      const idempotencyKey = generateIdempotencyKey("qe-retro");
      setRetroPreview(null);
      setRetroSelections({});
      if (prepared.requires_confirmation) {
        setPendingPlan({ dto: prepared, idempotencyKey });
        setSubmitting(false);
        return;
      }
      await ipc.commitPlan(prepared.plan_token, idempotencyKey, false);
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

  async function confirmOverdraftCommit(): Promise<void> {
    if (!pendingPlan || submitting) return;
    setSubmitting(true);
    setError(null);
    try {
      await ipc.commitPlan(
        pendingPlan.dto.plan_token,
        pendingPlan.idempotencyKey,
        true,
      );
      if (!mountedRef.current) return;
      setPendingPlan(null);
      await onCommitted();
      if (!mountedRef.current) return;
      onClose();
    } catch (err) {
      if (!mountedRef.current) return;
      setError(formatIpcError(err));
      setSubmitting(false);
    }
  }

  const splitSummary = tab === "income" ? incomeSplitDeltaText() : null;
  const selectedRefundExpense = meta?.refundable_expenses.find(
    (x) => x.id === refundExpenseId,
  );
  const submitAllowed = canSubmitQuickEntry(
    tab,
    meta !== null,
    loadingMeta,
    submitting,
    Boolean(selectedRefundExpense),
  );
  const maxDate = meta?.today || defaultDate || undefined;
  const minDate =
    tab === "refund" && selectedRefundExpense
      ? selectedRefundExpense.accounting_date
      : undefined;
  const retroAllSatisfied =
    !!retroPreview &&
    retroPreview.preview.is_feasible &&
    retroPreview.preview.recovery_previews.every((rp) =>
      isRecoverySelectionSatisfied(rp, retroSelections[rp.target_pool_id]),
    );

  // W16: Exclude archived budgets from new income allocation dropdown.
  const incomeTargetBudgets = meta?.budgets.filter((b) => b.status !== "archived") ?? [];

  return (
    <>
      <div
        class={standalone ? "modal-backdrop modal-backdrop-standalone" : "modal-backdrop"}
        role="dialog"
        aria-modal="true"
        aria-labelledby="quick-entry-title"
      >
        <div
          class={
            standalone
              ? "modal-card modal-card-standalone"
              : retroPreview
                ? "modal-card modal-card-wide modal-enter"
                : "modal-card modal-enter"
          }
        >
          <div class="modal-header">
            <h2 id="quick-entry-title" class="modal-title">
              {retroPreview ? "归档预算追溯追回确认" : "快速记账"}
            </h2>
            <button
              type="button"
              class="icon-btn"
              aria-label="关闭快速记账"
              disabled={submitting}
              onClick={() => {
                if (!submitting) onClose();
              }}
            >
              <IconClose />
            </button>
          </div>

          {retroPreview ? (
            <div class="recovery-sections">
              {!retroPreview.preview.is_feasible && (
                <div class="alert alert-danger row-gap">
                  <IconWarning className="icon-sm" />
                  <span>{retroPreview.preview.blocking_reason ?? "可用或可追回资金不足。"}</span>
                </div>
              )}
              {retroPreview.preview.recovery_previews.map((rp) => (
                <ReplacementSelectorPanel
                  key={rp.target_pool_id}
                  preview={rp}
                  selectedMap={retroSelections[rp.target_pool_id] ?? {}}
                  disabled={submitting}
                  onChange={(next) =>
                    setRetroSelections((prev) => ({ ...prev, [rp.target_pool_id]: next }))
                  }
                />
              ))}
              {error && <div class="alert alert-danger">{error}</div>}
              <div class="modal-footer">
                <button
                  type="button"
                  class="btn btn-secondary"
                  disabled={submitting}
                  onClick={() => {
                    setRetroPreview(null);
                    setRetroSelections({});
                    setError(null);
                  }}
                >
                  返回修改
                </button>
                <button
                  type="button"
                  class="btn btn-primary"
                  disabled={!retroAllSatisfied || submitting}
                  onClick={() => void confirmRetroactiveSubmit()}
                >
                  {submitting ? "提交中…" : "确认追回并保存"}
                </button>
              </div>
            </div>
          ) : (
            <>
              <div class="segmented" role="tablist" aria-label="记账类型">
                <button
                  type="button"
                  role="tab"
                  aria-selected={tab === "expense"}
                  disabled={submitting}
                  class={tab === "expense" ? "segmented-item segmented-item-active" : "segmented-item"}
                  onClick={() => {
                    if (submitting) return;
                    setTab("expense");
                    setError(null);
                  }}
                >
                  支出
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={tab === "income"}
                  disabled={submitting}
                  class={tab === "income" ? "segmented-item segmented-item-active" : "segmented-item"}
                  onClick={() => {
                    if (submitting) return;
                    setTab("income");
                    setError(null);
                  }}
                >
                  收入
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={tab === "refund"}
                  disabled={submitting}
                  class={tab === "refund" ? "segmented-item segmented-item-active" : "segmented-item"}
                  onClick={() => {
                    if (submitting) return;
                    setTab("refund");
                    setError(null);
                  }}
                >
                  退款
                </button>
              </div>

              {loadingMeta ? (
                <div class="empty-box">正在加载分类与预算…</div>
              ) : !meta ? (
                <div class="form-stack">
                  <div class="alert alert-danger">{error ?? "加载分类与预算失败，请重试。"}</div>
                  <div class="modal-footer">
                    <button type="button" class="btn btn-secondary" onClick={onClose}>
                      取消
                    </button>
                    <button type="button" class="btn btn-primary" onClick={() => void loadMeta()}>
                      重新加载
                    </button>
                  </div>
                </div>
              ) : (
                <form class="form-stack" onSubmit={handleSubmit}>
                  <div class="form-grid-2">
                    <label class="field">
                      <span class="field-label">金额（元）</span>
                      <input
                        ref={amountInputRef}
                        type="text"
                        inputMode="decimal"
                        class="input input-amount"
                        placeholder="0.00"
                        value={amountYuan}
                        onInput={(e) => setAmountYuan((e.currentTarget as HTMLInputElement).value)}
                        required
                      />
                    </label>
                    <label class="field">
                      <span class="field-label">{tab === "refund" ? "到账日期" : "记账日期（支持补记）"}</span>
                      <input
                        type="date"
                        class="input"
                        min={minDate}
                        max={maxDate}
                        value={accountingDate}
                        onInput={(e) => {
                          dateTouchedRef.current = true;
                          setAccountingDate((e.currentTarget as HTMLInputElement).value);
                        }}
                        required
                      />
                    </label>
                  </div>

                  {tab === "refund" && (
                    <div class="field">
                      <span class="field-label">关联原支出</span>
                      {meta.refundable_expenses.length === 0 ? (
                        <div class="alert alert-info">当前没有可退款的支出记录。</div>
                      ) : (
                        <>
                          <select
                            class="input"
                            value={selectedRefundExpense ? refundExpenseId : ""}
                            onChange={(e) =>
                              setRefundExpenseId((e.currentTarget as HTMLSelectElement).value)
                            }
                          >
                            {!selectedRefundExpense && (
                              <option value="" disabled>
                                请选择可退款的原支出
                              </option>
                            )}
                            {meta.refundable_expenses.map((exp) => (
                              <option key={exp.id} value={exp.id}>
                                {`${exp.accounting_date} · ${exp.category_name_snapshot} · ${exp.note || "无备注"}（可退 ${formatYuan(exp.refundable_cents)}）`}
                              </option>
                            ))}
                          </select>
                          {!selectedRefundExpense && (
                            <div class="alert alert-warning">
                              原支出已不可退或不在可选列表中，请重新选择后再保存。
                            </div>
                          )}
                          {selectedRefundExpense && (
                            <div class="hint-text">
                              原支出 {formatYuan(selectedRefundExpense.amount_cents)}，已退{" "}
                              {formatYuan(selectedRefundExpense.refunded_cents)}，跨月退款将追溯冲销{" "}
                              {selectedRefundExpense.accounting_date} 统计，不计入普通收入；
                              {selectedRefundExpense.linked_budget_names.length > 0
                                ? `将独立恢复预算：${selectedRefundExpense.linked_budget_names.join("、")}。`
                                : "原支出未关联预算。"}
                            </div>
                          )}
                        </>
                      )}
                    </div>
                  )}

                  {tab !== "refund" && (
                    <label class="field">
                      <span class="field-label">分类（选填）</span>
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

                  {tab === "expense" && (
                    <div class="field">
                      <div class="field-label-row">
                        <span class="field-label">关联预算（选填，可多选）</span>
                        <span class="hint-text">多选时每个预算全额独立扣减</span>
                      </div>
                      {meta.budgets.length === 0 ? (
                        <div class="hint-text">暂无可用预算，可在“预算”页创建。</div>
                      ) : (
                        <div class="budget-select-grid" role="group" aria-label="关联预算多选">
                          {meta.budgets.map((budget) => {
                            const checked = selectedBudgetIds.includes(budget.id);
                            const archivedOutOfRange =
                              budget.status === "archived" &&
                              accountingDate !== "" &&
                              (accountingDate < budget.start_date ||
                                accountingDate > budget.end_date);
                            const willClawback =
                              budget.status === "archived" && !archivedOutOfRange;
                            return (
                              <button
                                key={budget.id}
                                type="button"
                                role="checkbox"
                                aria-checked={checked}
                                disabled={archivedOutOfRange && !checked}
                                class={
                                  checked
                                    ? "budget-check-card budget-check-card-selected"
                                    : "budget-check-card"
                                }
                                onClick={() => toggleBudget(budget.id)}
                              >
                                <span class={checked ? "check-box check-box-checked" : "check-box"}>
                                  {checked && <IconCheck />}
                                </span>
                                <span class="budget-check-body">
                                  <span class="budget-check-top">
                                    <span class="budget-check-name">{budget.name}</span>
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
                                    {`${budget.start_date}~${budget.end_date} · ${formatBudgetStatusLabel(budget.status)} · 余额 ${formatYuan(budget.balance_cents)}`}
                                    {willClawback
                                      ? "（将触发归档追溯修正）"
                                      : archivedOutOfRange
                                        ? "（日期超期不可关联）"
                                        : ""}
                                  </span>
                                </span>
                              </button>
                            );
                          })}
                        </div>
                      )}
                    </div>
                  )}

                  {tab === "income" && (
                    <div class="field">
                      <div class="field-label-row">
                        <span class="field-label">收入拆分去向（总和须等于收入总额）</span>
                        <button type="button" class="btn btn-ghost btn-sm" onClick={addSplitRow}>
                          <IconPlus className="icon-sm" />
                          <span>添加拆分</span>
                        </button>
                      </div>
                      <div class="split-list">
                        {splits.map((row) => (
                          <div key={row.id} class="split-row">
                            <select
                              class="input"
                              aria-label="分配目标"
                              value={row.targetPoolId}
                              onChange={(e) =>
                                updateSplit(row.id, {
                                  targetPoolId: (e.currentTarget as HTMLSelectElement).value,
                                })
                              }
                            >
                              <option value={meta.savings_pool_id}>储蓄资金池</option>
                              <option value={meta.unallocated_pool_id}>未分配资金池</option>
                              {incomeTargetBudgets.map((b) => (
                                <option key={b.pool_id} value={b.pool_id}>
                                  {`预算：${b.name}（${b.start_date}~${b.end_date} · ${formatBudgetStatusLabel(b.status)}）`}
                                </option>
                              ))}
                            </select>
                            <input
                              type="text"
                              inputMode="decimal"
                              class="input"
                              aria-label="分配金额"
                              placeholder="金额（元）"
                              value={row.amountYuan}
                              onInput={(e) =>
                                updateSplit(row.id, {
                                  amountYuan: (e.currentTarget as HTMLInputElement).value,
                                })
                              }
                              required
                            />
                            <button
                              type="button"
                              class="btn btn-secondary btn-sm"
                              onClick={() => fillRemainingIntoRow(row.id)}
                            >
                              填剩余
                            </button>
                            {splits.length > 1 && (
                              <button
                                type="button"
                                class="icon-btn"
                                aria-label="移除该拆分"
                                onClick={() => removeSplitRow(row.id)}
                              >
                                <IconClose className="icon-sm" />
                              </button>
                            )}
                          </div>
                        ))}
                      </div>
                      {splitSummary && (
                        <div class={splitSummary.matched ? "hint-text text-income" : "hint-text"}>
                          {splitSummary.text}
                        </div>
                      )}
                    </div>
                  )}

                  <label class="field">
                    <span class="field-label">备注（选填）</span>
                    <input
                      type="text"
                      class="input"
                      maxLength={120}
                      placeholder="简短记录用途或说明"
                      value={note}
                      onInput={(e) => setNote((e.currentTarget as HTMLInputElement).value)}
                    />
                  </label>

                  {error && !pendingPlan && <div class="alert alert-danger">{error}</div>}

                  <div class="modal-footer">
                    <button type="button" class="btn btn-secondary" onClick={onClose} disabled={submitting}>
                      取消
                    </button>
                    <button type="submit" class="btn btn-primary" disabled={!submitAllowed}>
                      {submitting ? "保存中…" : "保存"}
                    </button>
                  </div>
                </form>
              )}
            </>
          )}
        </div>
      </div>

      {pendingPlan && (
        <OverdraftConfirmDialog
          warnings={pendingPlan.dto.warnings}
          submitting={submitting}
          errorMessage={error}
          onCancel={() => {
            if (submitting) return;
            setPendingPlan(null);
            setError(null);
          }}
          onConfirm={confirmOverdraftCommit}
        />
      )}
    </>
  );
}
