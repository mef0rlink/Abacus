import { useEffect, useRef, useState } from "preact/hooks";

import { BudgetProgressBar } from "../components/BudgetProgressBar";
import { OverdraftConfirmDialog } from "../components/OverdraftConfirmDialog";
import { IconPlus } from "../components/SvgIcons";
import { formatIpcError, ipc } from "../ipc/client";
import type {
  BudgetChangeDto,
  BudgetDetailDto,
  BudgetsView,
  PreparedMutationDto,
} from "../ipc/types";
import { useEscapeLayer } from "../utils/escStack";
import {
  formatBudgetStatusLabel,
  formatPlainYuan,
  formatYuan,
  generateIdempotencyKey,
} from "../utils/format";
import { RetryIntentCache, submitWithRetry } from "../utils/retryIntent";

interface BudgetsPageProps {
  data: BudgetsView | null;
  today: string;
  loading: boolean;
  error: string | null;
  onRefresh: () => Promise<void>;
  onStartExtend: (budget: BudgetDetailDto) => void;
}

const HISTORY_PAGE_SIZE = 10;

export function BudgetsPage({
  data,
  today,
  loading,
  error,
  onRefresh,
  onStartExtend,
}: BudgetsPageProps) {
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editingBaseRevision, setEditingBaseRevision] = useState<number | null>(null);
  const [showCreate, setShowCreate] = useState(false);

  // W30: On-demand paginated change history per expanded budget
  const [expandedHistoryId, setExpandedHistoryId] = useState<string | null>(null);
  const [historyItems, setHistoryItems] = useState<BudgetChangeDto[]>([]);
  const [historyTotal, setHistoryTotal] = useState(0);
  const [historyHasMore, setHistoryHasMore] = useState(false);
  const [historyLoading, setHistoryLoading] = useState(false);
  const [historyError, setHistoryError] = useState<string | null>(null);
  const historySeqRef = useRef(0);

  const effectiveToday =
    today && (!data?.today || today > data.today) ? today : (data?.today ?? today);
  const [name, setName] = useState("");
  const [amountYuan, setAmountYuan] = useState("");
  const [startDate, setStartDate] = useState(effectiveToday);
  const [endDate, setEndDate] = useState(effectiveToday);

  const [formError, setFormError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [pendingPlan, setPendingPlan] = useState<{
    dto: PreparedMutationDto;
    idempotencyKey: string;
  } | null>(null);
  const mountedRef = useRef(true);
  const retryCacheRef = useRef(new RetryIntentCache());

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  async function toggleHistory(budgetId: string): Promise<void> {
    if (expandedHistoryId === budgetId) {
      setExpandedHistoryId(null);
      return;
    }
    setExpandedHistoryId(budgetId);
    setHistoryItems([]);
    setHistoryTotal(0);
    setHistoryHasMore(false);
    setHistoryError(null);
    await loadHistoryPage(budgetId, 0, true);
  }

  async function loadHistoryPage(
    budgetId: string,
    offset: number,
    replace: boolean,
  ): Promise<void> {
    const seq = historySeqRef.current + 1;
    historySeqRef.current = seq;
    setHistoryLoading(true);
    setHistoryError(null);
    try {
      const page = await ipc.getBudgetChanges(budgetId, HISTORY_PAGE_SIZE, offset);
      if (!mountedRef.current || historySeqRef.current !== seq) return;
      setHistoryItems((prev) => (replace ? page.items : [...prev, ...page.items]));
      setHistoryTotal(page.total_count);
      setHistoryHasMore(page.has_more);
    } catch (err) {
      if (!mountedRef.current || historySeqRef.current !== seq) return;
      setHistoryError(formatIpcError(err));
    } finally {
      if (mountedRef.current && historySeqRef.current === seq) {
        setHistoryLoading(false);
      }
    }
  }

  function openCreate(): void {
    if (submitting) return;
    const baseToday = effectiveToday;
    const monthStart = baseToday ? `${baseToday.slice(0, 7)}-01` : "";
    setEditingId(null);
    setEditingBaseRevision(null);
    setName("");
    setAmountYuan("");
    setStartDate(monthStart);
    setEndDate(baseToday);
    setFormError(null);
    retryCacheRef.current.clear();
    setShowCreate(true);
  }

  function openEdit(budget: BudgetDetailDto): void {
    if (submitting) return;
    setShowCreate(false);
    setEditingId(budget.id);
    setEditingBaseRevision(data?.revision ?? null);
    setName(budget.name);
    setAmountYuan(formatPlainYuan(budget.amount_cents));
    setStartDate(budget.start_date);
    setEndDate(budget.end_date);
    setFormError(null);
    retryCacheRef.current.clear();
  }

  function closeForm(): void {
    if (submitting) return;
    setShowCreate(false);
    setEditingId(null);
    setEditingBaseRevision(null);
    setFormError(null);
    retryCacheRef.current.clear();
  }

  useEscapeLayer(Boolean(pendingPlan || showCreate || editingId), () => {
    if (submitting) return;
    if (pendingPlan) {
      setPendingPlan(null);
      setFormError(null);
    } else {
      setShowCreate(false);
      setEditingId(null);
      setEditingBaseRevision(null);
      setFormError(null);
      retryCacheRef.current.clear();
    }
  });

  async function handleSubmit(e: Event): Promise<void> {
    e.preventDefault();
    if (submitting) return;
    setFormError(null);
    setSubmitting(true);
    try {
      const signature = JSON.stringify({
        editingId,
        editingBaseRevision,
        name,
        amountYuan,
        startDate,
        endDate,
      });
      const outcome = await submitWithRetry({
        cache: retryCacheRef.current,
        signature,
        makeIdempotencyKey: () => generateIdempotencyKey("budget"),
        prepare: () =>
          editingId
            ? ipc.prepareUpdateBudget({
                budget_id: editingId,
                name,
                amount_yuan: amountYuan,
                start_date: startDate,
                end_date: endDate,
                expected_revision: editingBaseRevision,
              })
            : ipc.prepareCreateBudget({
                name,
                amount_yuan: amountYuan,
                start_date: startDate,
                end_date: endDate,
              }),
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
        // W04: Editing an existing budget must NEVER silently re-prepare over a newer revision.
        allowAutoReprepareOnStale: !editingId,
        onNeedsConfirmation: (dto, idempotencyKey) => {
          if (mountedRef.current) {
            setPendingPlan({ dto, idempotencyKey });
            setSubmitting(false);
          }
        },
      });
      if (!mountedRef.current || outcome === "needs_confirmation") return;
      setShowCreate(false);
      setEditingId(null);
      setEditingBaseRevision(null);
      setFormError(null);
      if (expandedHistoryId === editingId) {
        setExpandedHistoryId(null);
      }
      await onRefresh();
    } catch (err) {
      if (!mountedRef.current) return;
      setFormError(formatIpcError(err));
    } finally {
      if (mountedRef.current) setSubmitting(false);
    }
  }

  async function confirmOverdraft(): Promise<void> {
    if (!pendingPlan || submitting) return;
    setSubmitting(true);
    setFormError(null);
    try {
      await ipc.commitPlan(
        pendingPlan.dto.plan_token,
        pendingPlan.idempotencyKey,
        true,
      );
      if (!mountedRef.current) return;
      setPendingPlan(null);
      setShowCreate(false);
      setEditingId(null);
      setFormError(null);
      await onRefresh();
    } catch (err) {
      if (!mountedRef.current) return;
      setFormError(formatIpcError(err));
    } finally {
      if (mountedRef.current) setSubmitting(false);
    }
  }

  async function handleArchiveNow(budgetId: string): Promise<void> {
    if (submitting) return;
    setSubmitting(true);
    setActionError(null);
    try {
      const prepared = await ipc.prepareArchiveBudget(budgetId);
      await ipc.commitPlan(prepared.plan_token, generateIdempotencyKey("arch"), false);
      await onRefresh();
    } catch (err) {
      if (mountedRef.current) setActionError(formatIpcError(err));
    } finally {
      if (mountedRef.current) setSubmitting(false);
    }
  }

  async function handleDeleteBudget(budgetId: string): Promise<void> {
    if (submitting) return;
    setSubmitting(true);
    setActionError(null);
    try {
      const prepared = await ipc.prepareSoftDeleteBudget(budgetId);
      await ipc.commitPlan(prepared.plan_token, generateIdempotencyKey("del-bdg"), false);
      await onRefresh();
    } catch (err) {
      if (mountedRef.current) setActionError(formatIpcError(err));
    } finally {
      if (mountedRef.current) setSubmitting(false);
    }
  }

  return (
    <>
      <section class="page-enter">
        <div class="page-header">
          <div>
            <h1 class="page-title">预算管理</h1>
            <p class="page-subtitle">
              支持任意重叠周期、到期自动归档结转与重新延期追回；变更历史按需分页加载
            </p>
          </div>
          <button type="button" class="btn btn-primary" onClick={openCreate} disabled={submitting}>
            <IconPlus className="icon-sm" />
            <span>新建预算</span>
          </button>
        </div>

        {error && <div class="alert alert-danger">{error}</div>}
        {actionError && <div class="alert alert-danger">{actionError}</div>}

        {(showCreate || editingId) && (
          <form class="panel form-stack" onSubmit={handleSubmit}>
            <div class="panel-header">
              <h2 class="panel-title">{editingId ? "编辑预算" : "新建预算"}</h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={closeForm} disabled={submitting}>
                收起
              </button>
            </div>
            <div class="form-grid-2">
              <label class="field">
                <span class="field-label">预算名称</span>
                <input
                  type="text"
                  class="input"
                  placeholder="例如：月度餐饮、国庆旅行"
                  value={name}
                  onInput={(e) => setName((e.currentTarget as HTMLInputElement).value)}
                  required
                />
              </label>
              <label class="field">
                <span class="field-label">预算金额（元）</span>
                <input
                  type="text"
                  inputMode="decimal"
                  class="input"
                  placeholder="0.00"
                  value={amountYuan}
                  onInput={(e) => setAmountYuan((e.currentTarget as HTMLInputElement).value)}
                  required
                />
              </label>
              <label class="field">
                <span class="field-label">开始日期</span>
                <input
                  type="date"
                  class="input"
                  value={startDate}
                  onInput={(e) => setStartDate((e.currentTarget as HTMLInputElement).value)}
                  required
                />
              </label>
              <label class="field">
                <span class="field-label">结束日期（含当天）</span>
                <input
                  type="date"
                  class="input"
                  value={endDate}
                  onInput={(e) => setEndDate((e.currentTarget as HTMLInputElement).value)}
                  required
                />
              </label>
            </div>
            {formError && !pendingPlan && <div class="alert alert-danger">{formError}</div>}
            <div class="row-end">
              <button type="button" class="btn btn-secondary" onClick={closeForm} disabled={submitting}>
                取消
              </button>
              <button type="submit" class="btn btn-primary" disabled={submitting}>
                {submitting ? "保存中…" : editingId ? "保存修改" : "创建预算"}
              </button>
            </div>
          </form>
        )}

        {loading && !data ? (
          <div class="empty-box">正在加载预算…</div>
        ) : !data || data.budgets.length === 0 ? (
          <div class="panel empty-inline">暂无预算，点击右上角创建第一个预算。</div>
        ) : (
          <div class="budget-card-grid">
            {data.budgets.map((budget) => {
              const historyOpen = expandedHistoryId === budget.id;
              const isArchived = budget.status === "archived";
              const expiredNotSettled =
                effectiveToday > budget.end_date && budget.settled_carried_cents === 0 && !isArchived;
              return (
                <div key={budget.id} class="panel budget-card">
                  <div class="panel-header">
                    <div>
                      <div class="row-gap">
                        <h2 class="panel-title">{budget.name}</h2>
                        <span class={`badge badge-status-${budget.status}`}>
                          {formatBudgetStatusLabel(budget.status)}
                        </span>
                        {budget.lifecycle_generation > 1 && (
                          <span class="badge badge-neutral">
                            {`第${budget.lifecycle_generation}代`}
                          </span>
                        )}
                      </div>
                      <div class="hint-text">{`${budget.start_date} 至 ${budget.end_date}`}</div>
                    </div>
                    <div class="row-gap">
                      <button
                        type="button"
                        class="btn btn-secondary btn-sm"
                        disabled={submitting}
                        onClick={() => onStartExtend(budget)}
                      >
                        {isArchived ? "重新延期" : "延期"}
                      </button>
                      {expiredNotSettled && (
                        <button
                          type="button"
                          class="btn btn-ghost btn-sm"
                          disabled={submitting}
                          onClick={() => void handleArchiveNow(budget.id)}
                        >
                          立即归档
                        </button>
                      )}
                      <button
                        type="button"
                        class="btn btn-secondary btn-sm"
                        disabled={submitting}
                        onClick={() => openEdit(budget)}
                      >
                        编辑
                      </button>
                      <button
                        type="button"
                        class="btn btn-ghost btn-sm"
                        disabled={submitting}
                        onClick={() => void handleDeleteBudget(budget.id)}
                      >
                        删除
                      </button>
                    </div>
                  </div>

                  <div class="budget-amounts">
                    <span>
                      总额 <strong>{formatYuan(budget.amount_cents)}</strong>
                    </span>
                    {budget.total_funded_cents !== budget.amount_cents && (
                      <span>
                        总注资 <strong>{formatYuan(budget.total_funded_cents)}</strong>
                      </span>
                    )}
                    <span>
                      已用 <strong>{formatYuan(budget.spent_cents)}</strong>
                    </span>
                    <span class={budget.is_overdraft ? "text-danger" : ""}>
                      余额 <strong>{formatYuan(budget.balance_cents)}</strong>
                    </span>
                    {budget.settled_carried_cents > 0 && (
                      <span class="text-income">
                        已结转储蓄 <strong>{formatYuan(budget.settled_carried_cents)}</strong>
                      </span>
                    )}
                  </div>

                  <BudgetProgressBar
                    totalFundedCents={budget.total_funded_cents}
                    spentCents={budget.spent_cents}
                    isOverdraft={budget.is_overdraft}
                    label={budget.name}
                  />

                  {budget.is_overdraft && (
                    <div class="alert alert-warning">
                      {`当前超支 ${formatYuan(-budget.balance_cents)}`}
                    </div>
                  )}

                  {budget.change_count > 0 && (
                    <div class="history-section">
                      <button
                        type="button"
                        class="btn btn-ghost btn-sm"
                        onClick={() => void toggleHistory(budget.id)}
                      >
                        {historyOpen
                          ? `收起变更历史（${budget.change_count}）`
                          : `查看变更历史（${budget.change_count}）`}
                      </button>
                      {historyOpen && (
                        <div class="history-list">
                          {historyError && <div class="alert alert-danger">{historyError}</div>}
                          {historyLoading && historyItems.length === 0 ? (
                            <div class="hint-text">正在加载变更历史…</div>
                          ) : (
                            <>
                              {historyItems.map((chg) => (
                                <div key={chg.id} class="history-item">
                                  <span>
                                    {`${chg.old_name} → ${chg.new_name} · ${formatYuan(chg.old_amount_cents)} → ${formatYuan(chg.new_amount_cents)}`}
                                  </span>
                                  <span class="hint-text">
                                    {`${chg.old_start_date}~${chg.old_end_date} → ${chg.new_start_date}~${chg.new_end_date}`}
                                  </span>
                                </div>
                              ))}
                              {historyHasMore && (
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-sm"
                                  disabled={historyLoading}
                                  onClick={() =>
                                    void loadHistoryPage(budget.id, historyItems.length, false)
                                  }
                                >
                                  {historyLoading
                                    ? "加载中…"
                                    : `加载更多（${historyItems.length}/${historyTotal}）`}
                                </button>
                              )}
                            </>
                          )}
                        </div>
                      )}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </section>

      {pendingPlan && (
        <OverdraftConfirmDialog
          warnings={pendingPlan.dto.warnings}
          submitting={submitting}
          errorMessage={formError}
          onCancel={() => {
            if (submitting) return;
            setPendingPlan(null);
            setFormError(null);
          }}
          onConfirm={confirmOverdraft}
        />
      )}
    </>
  );
}
