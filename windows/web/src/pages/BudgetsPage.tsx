import { useEffect, useRef, useState } from "preact/hooks";

import { BudgetProgressBar } from "../components/BudgetProgressBar";
import { ListPaginationBar } from "../components/ListPaginationBar";
import { OverdraftConfirmDialog } from "../components/OverdraftConfirmDialog";
import { IconPlus } from "../components/SvgIcons";
import { formatIpcError, ipc } from "../ipc/client";
import type {
  BudgetChangeDto,
  BudgetDeletePreviewDto,
  BudgetDetailDto,
  BudgetsView,
  PreparedMutationDto,
  UpdateBudgetPreviewDto,
} from "../ipc/types";
import { useEscapeLayer } from "../utils/escStack";
import {
  formatBudgetStatusLabel,
  formatPlainYuan,
  formatYuan,
  generateIdempotencyKey,
  isPositiveCents,
  isZeroCents,
  negateCents,
  toBigIntCents,
} from "../utils/format";
import {
  commitConfirmedWithRetry,
  RetryIntentCache,
  submitSingleStepWithRetry,
} from "../utils/retryIntent";

interface BudgetsPageProps {
  data: BudgetsView | null;
  today: string;
  keyword?: string;
  loading: boolean;
  error: string | null;
  onQueryChange?: (keyword: string, offset: number) => void;
  onRefresh: () => Promise<void>;
  onStartExtend: (budget: BudgetDetailDto) => void;
}

const HISTORY_PAGE_SIZE = 10;

export const BUDGET_EDIT_REVISION_CONFLICT_MESSAGE =
  "账本已在其他操作中更新，为避免覆盖最新更改，已阻止本次保存。请取消并刷新后重试。";

export function hasBudgetPreviewRevisionConflict(
  formBaseRevision: number | null,
  previewRevision: number,
): boolean {
  return formBaseRevision !== null && previewRevision !== formBaseRevision;
}

export function BudgetsPage({
  data,
  today,
  keyword = "",
  loading,
  error,
  onQueryChange,
  onRefresh,
  onStartExtend,
}: BudgetsPageProps) {
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editingBaseRevision, setEditingBaseRevision] = useState<number | null>(null);
  const [editingOrigStart, setEditingOrigStart] = useState("");
  const [editingOrigEnd, setEditingOrigEnd] = useState("");
  const [outOfRangePreview, setOutOfRangePreview] = useState<UpdateBudgetPreviewDto | null>(null);
  const [unlinkExpenseIds, setUnlinkExpenseIds] = useState<string[]>([]);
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
  const [deletingBudget, setDeletingBudget] = useState<BudgetDetailDto | null>(null);
  const [deletePreview, setDeletePreview] = useState<BudgetDeletePreviewDto | null>(null);
  const [deletePreviewLoading, setDeletePreviewLoading] = useState(false);
  const [deleteEvacTarget, setDeleteEvacTarget] = useState<string>("");
  const [deleteModalError, setDeleteModalError] = useState<string | null>(null);
  const [pendingPlan, setPendingPlan] = useState<{
    dto: PreparedMutationDto;
    idempotencyKey: string;
  } | null>(null);
  const mountedRef = useRef(true);
  const retryCacheRef = useRef(new RetryIntentCache());
  const deletePreviewSeqRef = useRef(0);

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
    setEditingOrigStart(budget.start_date);
    setEditingOrigEnd(budget.end_date);
    setOutOfRangePreview(null);
    setUnlinkExpenseIds([]);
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
    setOutOfRangePreview(null);
    setUnlinkExpenseIds([]);
    setFormError(null);
    retryCacheRef.current.clear();
  }

  useEscapeLayer(
    Boolean(pendingPlan || outOfRangePreview || deletingBudget || showCreate || editingId),
    () => {
      if (submitting) return;
      if (pendingPlan) {
        setPendingPlan(null);
        setFormError(null);
      } else if (outOfRangePreview) {
        setOutOfRangePreview(null);
        setUnlinkExpenseIds([]);
        setFormError(null);
      } else if (deletingBudget) {
        deletePreviewSeqRef.current += 1;
        setDeletingBudget(null);
        setDeletePreview(null);
        setDeletePreviewLoading(false);
        setDeleteModalError(null);
      } else {
        setShowCreate(false);
        setEditingId(null);
        setEditingBaseRevision(null);
        setOutOfRangePreview(null);
        setUnlinkExpenseIds([]);
        setFormError(null);
        retryCacheRef.current.clear();
      }
    },
  );

  async function executeSaveBudget(
    unlinkIds: string[],
    confirmKeepOutOfRange: boolean,
  ): Promise<void> {
    if (
      editingId &&
      outOfRangePreview &&
      hasBudgetPreviewRevisionConflict(editingBaseRevision, outOfRangePreview.revision)
    ) {
      setFormError(BUDGET_EDIT_REVISION_CONFLICT_MESSAGE);
      return;
    }
    setFormError(null);
    setSubmitting(true);
    try {
      const sortedUnlink = [...unlinkIds].sort();
      const signature = JSON.stringify({
        editingId,
        editingBaseRevision,
        name,
        amountYuan,
        startDate,
        endDate,
        unlinkIds: sortedUnlink,
        confirmKeepOutOfRange,
      });
      const outcome = await submitSingleStepWithRetry({
        cache: retryCacheRef.current,
        signature,
        makeIdempotencyKey: () => generateIdempotencyKey("budget"),
        expectedRevision: editingId ? editingBaseRevision : null,
        execute: (key, expectedRevision) =>
          editingId
            ? ipc.saveUpdateBudget(
                {
                  budget_id: editingId,
                  name,
                  amount_yuan: amountYuan,
                  start_date: startDate,
                  end_date: endDate,
                  unlink_out_of_range_expense_ids: sortedUnlink,
                  confirm_keep_out_of_range_expenses: confirmKeepOutOfRange,
                  expected_revision: expectedRevision,
                },
                key,
              )
            : ipc.saveCreateBudget(
                {
                  name,
                  amount_yuan: amountYuan,
                  start_date: startDate,
                  end_date: endDate,
                },
                key,
              ),
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
        // W04: Editing an existing budget must NEVER silently re-prepare over a newer revision.
        allowAutoReprepareOnStale: !editingId,
        onNeedsConfirmation: (dto, idempotencyKey) => {
          if (mountedRef.current) {
            setOutOfRangePreview(null);
            setPendingPlan({ dto, idempotencyKey });
            setSubmitting(false);
          }
        },
      });
      if (!mountedRef.current || outcome === "needs_confirmation") return;
      setOutOfRangePreview(null);
      setUnlinkExpenseIds([]);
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

  async function handleSubmit(e: Event): Promise<void> {
    e.preventDefault();
    if (submitting) return;
    if (editingId && (startDate !== editingOrigStart || endDate !== editingOrigEnd)) {
      setFormError(null);
      setSubmitting(true);
      try {
        const preview = await ipc.previewUpdateBudget(editingId, startDate, endDate);
        if (!mountedRef.current) return;
        const conflict = hasBudgetPreviewRevisionConflict(editingBaseRevision, preview.revision);
        if (conflict) {
          if (preview.out_of_range_expenses.length > 0) {
            setOutOfRangePreview(preview);
            setUnlinkExpenseIds(preview.out_of_range_expenses.map((x) => x.expense_id));
          }
          setFormError(BUDGET_EDIT_REVISION_CONFLICT_MESSAGE);
          setSubmitting(false);
          return;
        }
        if (preview.out_of_range_expenses.length > 0) {
          setOutOfRangePreview(preview);
          setUnlinkExpenseIds(preview.out_of_range_expenses.map((x) => x.expense_id));
          setSubmitting(false);
          return;
        }
      } catch (err) {
        if (mountedRef.current) {
          setFormError(formatIpcError(err));
          setSubmitting(false);
        }
        return;
      }
      setSubmitting(false);
    }
    await executeSaveBudget([], false);
  }

  async function confirmOverdraft(): Promise<void> {
    if (!pendingPlan || submitting) return;
    setSubmitting(true);
    setFormError(null);
    try {
      await commitConfirmedWithRetry({
        cache: retryCacheRef.current,
        dto: pendingPlan.dto,
        idempotencyKey: pendingPlan.idempotencyKey,
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
      });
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

  function openDeleteBudgetDialog(budget: BudgetDetailDto): void {
    if (submitting) return;
    const seq = deletePreviewSeqRef.current + 1;
    deletePreviewSeqRef.current = seq;
    setActionError(null);
    setDeleteModalError(null);
    setDeletePreview(null);
    setDeleteEvacTarget("");
    setDeletePreviewLoading(true);
    setDeletingBudget(budget);
    void ipc
      .previewSoftDeleteBudget(budget.id)
      .then((prev) => {
        if (!mountedRef.current || deletePreviewSeqRef.current !== seq) return;
        setDeletePreview(prev);
        if (prev.requires_evacuation) {
          setDeleteEvacTarget(prev.unallocated_pool_id);
        }
      })
      .catch((err) => {
        if (!mountedRef.current || deletePreviewSeqRef.current !== seq) return;
        setDeleteModalError(formatIpcError(err));
      })
      .finally(() => {
        if (mountedRef.current && deletePreviewSeqRef.current === seq) {
          setDeletePreviewLoading(false);
        }
      });
  }

  async function confirmDeleteBudget(): Promise<void> {
    if (!deletingBudget || submitting || deletePreviewLoading || !deletePreview) return;
    if (deletePreview.requires_evacuation && !deleteEvacTarget) {
      setDeleteModalError("请先选择剩余余额的迁出目标资金池。");
      return;
    }
    setSubmitting(true);
    setDeleteModalError(null);
    try {
      const evac = deletePreview.requires_evacuation ? deleteEvacTarget : null;
      const prepared = await ipc.prepareSoftDeleteBudget(
        deletingBudget.id,
        deletePreview.revision,
        evac,
      );
      await ipc.commitPlan(prepared.plan_token, generateIdempotencyKey("del-bdg"), false);
      if (!mountedRef.current) return;
      setDeletingBudget(null);
      setDeletePreview(null);
      await onRefresh();
    } catch (err) {
      if (mountedRef.current) setDeleteModalError(formatIpcError(err));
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

        {onQueryChange && (
          <div class="panel inline-form">
            <input
              type="text"
              class="input"
              aria-label="搜索预算"
              placeholder="按名称搜索预算"
              value={keyword}
              onInput={(e) => onQueryChange((e.currentTarget as HTMLInputElement).value, 0)}
            />
            <span class="hint-text">
              {`共 ${data?.total_count ?? data?.budgets.length ?? 0} 个`}
            </span>
          </div>
        )}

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
                effectiveToday > budget.end_date && isZeroCents(budget.settled_carried_cents) && !isArchived;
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
                        onClick={() => openDeleteBudgetDialog(budget)}
                      >
                        删除
                      </button>
                    </div>
                  </div>

                  <div class="budget-amounts">
                    <span>
                      总额 <strong>{formatYuan(budget.amount_cents)}</strong>
                    </span>
                    {toBigIntCents(budget.total_funded_cents) !== toBigIntCents(budget.amount_cents) && (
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
                    {isPositiveCents(budget.settled_carried_cents) && (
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
                      {`当前超支 ${formatYuan(negateCents(budget.balance_cents))}`}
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
        {data && onQueryChange && (
          <ListPaginationBar
            totalCount={data.total_count ?? data.budgets.length}
            itemCount={data.budgets.length}
            limit={data.limit ?? 50}
            offset={data.offset ?? 0}
            hasMore={data.has_more ?? false}
            unit="个"
            disabled={loading || submitting}
            className="panel pagination-bar"
            onPageChange={(nextOffset) => onQueryChange(keyword, nextOffset)}
          />
        )}
      </section>

      {deletingBudget && (
        <div class="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="del-budget-title">
          <div class="modal-card modal-enter">
            <h2 id="del-budget-title" class="modal-title">{`移入最近删除：${deletingBudget.name}`}</h2>
            <p class="muted-text">
              预算移入最近删除后保留 30 天，可随时恢复。
            </p>
            {deletePreviewLoading && <div class="hint-text">正在检查剩余余额与关联支出…</div>}
            {deletePreview &&
              (deletePreview.active_linked_expense_count > 0 ||
                deletePreview.trashed_linked_expense_group_count > 0) && (
                <div class="alert alert-warning">
                  {`关联依赖提醒：活动支出 ${deletePreview.active_linked_expense_count} 笔、回收站支出组 ${deletePreview.trashed_linked_expense_group_count} 个。删除后仍可在编辑或恢复支出时一键解除失效关联。`}
                </div>
              )}
            {deletePreview?.requires_evacuation && (
              <div class="form-stack">
                <div class="alert alert-warning">
                  {`当前预算仍有剩余正余额 ${formatYuan(deletePreview.remaining_balance_cents)}`}
                  {isPositiveCents(deletePreview.external_funded_remaining_cents)
                    ? `（含已分配收入/外部转入 ${formatYuan(deletePreview.external_funded_remaining_cents)}）`
                    : ""}
                  ，请显式选择迁出目标资金池后再移入最近删除：
                </div>
                <label class="field">
                  <span class="field-label">迁出目标资金池</span>
                  <select
                    class="input"
                    value={deleteEvacTarget}
                    disabled={submitting}
                    onChange={(e) => setDeleteEvacTarget((e.currentTarget as HTMLSelectElement).value)}
                  >
                    <option value={deletePreview.unallocated_pool_id}>未分配资金池</option>
                    <option value={deletePreview.savings_pool_id}>储蓄资金池</option>
                  </select>
                </label>
              </div>
            )}
            {deleteModalError && <div class="alert alert-danger">{deleteModalError}</div>}
            <div class="modal-footer">
              <button
                type="button"
                class="btn btn-secondary"
                disabled={submitting}
                onClick={() => {
                  deletePreviewSeqRef.current += 1;
                  setDeletingBudget(null);
                  setDeletePreview(null);
                  setDeletePreviewLoading(false);
                  setDeleteModalError(null);
                }}
              >
                取消
              </button>
              <button
                type="button"
                class="btn btn-danger"
                disabled={
                  submitting ||
                  deletePreviewLoading ||
                  !deletePreview ||
                  (deletePreview.requires_evacuation && !deleteEvacTarget)
                }
                onClick={() => void confirmDeleteBudget()}
              >
                {submitting
                  ? "处理中…"
                  : deletePreview?.requires_evacuation
                    ? "迁出余额并删除"
                    : "确认删除"}
              </button>
            </div>
          </div>
        </div>
      )}

      {outOfRangePreview && (() => {
        const outOfRangeRevisionConflict = hasBudgetPreviewRevisionConflict(
          editingBaseRevision,
          outOfRangePreview.revision,
        );
        return (
        <div
          class="modal-backdrop"
          role="dialog"
          aria-modal="true"
          aria-labelledby="out-of-range-title"
        >
          <div class="modal-card modal-card-wide modal-enter">
            <h2 id="out-of-range-title" class="modal-title">
              {`周期变更会影响 ${outOfRangePreview.out_of_range_expenses.length} 笔已关联支出`}
            </h2>
            <p class="muted-text">
              {`新周期 ${outOfRangePreview.new_start_date} ~ ${outOfRangePreview.new_end_date} 之外仍存在以下旧支出。请勾选需要解绑的支出，未勾选的支出将在确认后保留在预算内。`}
            </p>
            <div class="tx-list">
              {outOfRangePreview.out_of_range_expenses.map((item) => {
                const checked = unlinkExpenseIds.includes(item.expense_id);
                return (
                  <label key={item.expense_id} class="tx-row checkbox-row">
                    <input
                      type="checkbox"
                      checked={checked}
                      disabled={submitting}
                      onChange={(e) => {
                        const isChecked = (e.currentTarget as HTMLInputElement).checked;
                        setUnlinkExpenseIds((prev) =>
                          isChecked
                            ? prev.includes(item.expense_id)
                              ? prev
                              : [...prev, item.expense_id]
                            : prev.filter((id) => id !== item.expense_id),
                        );
                      }}
                    />
                    <div class="tx-main">
                      <div class="tx-title-line">
                        <span class="badge badge-neutral">{item.accounting_date}</span>
                        <span class="tx-category">{item.category_name_snapshot}</span>
                        {item.note && <span class="tx-note">{item.note}</span>}
                      </div>
                      <div class="tx-meta">
                        <span>{`净扣减 ${formatYuan(item.net_expense_cents)}`}</span>
                        {item.refunded_cents > 0 && (
                          <span>{`（原 ${formatYuan(item.amount_cents)}，已退 ${formatYuan(item.refunded_cents)}）`}</span>
                        )}
                      </div>
                    </div>
                  </label>
                );
              })}
            </div>
            {formError && <div class="alert alert-danger">{formError}</div>}
            <div class="modal-footer">
              <button
                type="button"
                class="btn btn-secondary"
                disabled={submitting}
                onClick={() => {
                  setOutOfRangePreview(null);
                  setUnlinkExpenseIds([]);
                  setFormError(null);
                }}
              >
                取消
              </button>
              <button
                type="button"
                class="btn btn-secondary"
                disabled={submitting || outOfRangeRevisionConflict}
                onClick={() => void executeSaveBudget([], true)}
              >
                全部保留并保存
              </button>
              <button
                type="button"
                class="btn btn-primary"
                disabled={submitting || outOfRangeRevisionConflict || unlinkExpenseIds.length === 0}
                onClick={() => {
                  const keepRemaining =
                    unlinkExpenseIds.length < outOfRangePreview.out_of_range_expenses.length;
                  void executeSaveBudget(unlinkExpenseIds, keepRemaining);
                }}
              >
                {submitting
                  ? "保存中…"
                  : `解绑已选（${unlinkExpenseIds.length} 笔）并保存`}
              </button>
            </div>
          </div>
        </div>
        );
      })()}

      {pendingPlan && (
        <OverdraftConfirmDialog
          warnings={pendingPlan.dto.warnings}
          submitting={submitting}
          errorMessage={formError}
          onCancel={() => {
            if (submitting) return;
            retryCacheRef.current.clear();
            setPendingPlan(null);
            setFormError(null);
          }}
          onConfirm={confirmOverdraft}
        />
      )}
    </>
  );
}
