import { useEffect, useRef, useState } from "preact/hooks";

import { ListPaginationBar } from "../components/ListPaginationBar";
import {
  BoundedBudgetMultiSelect,
  BoundedCategorySelect,
} from "../components/OptionPickers";
import { OverdraftConfirmDialog } from "../components/OverdraftConfirmDialog";
import { IconClose, IconPlus } from "../components/SvgIcons";
import { formatIpcError, ipc } from "../ipc/client";
import type {
  PreparedMutationDto,
  RecurringCadence,
  RecurringExecutionMode,
  RecurringOccurrenceDto,
  RecurringRuleDto,
  RecurringRuleRequest,
  RecurringView,
  UpdateRecurringRulePreviewDto,
  UpdateRecurringRuleRequest,
} from "../ipc/types";
import { useEscapeLayer } from "../utils/escStack";
import {
  formatPlainYuan,
  formatYuan,
  generateIdempotencyKey,
} from "../utils/format";
import {
  commitConfirmedWithRetry,
  RetryIntentCache,
  submitWithRetry,
} from "../utils/retryIntent";

interface RecurringPageProps {
  data: RecurringView | null;
  today: string;
  rulesKeyword?: string;
  loading: boolean;
  error: string | null;
  onRefresh: () => Promise<void>;
  onPendingPageChange?: (offset: number) => void;
  onRulesQueryChange?: (keyword: string, offset: number) => void;
  onModalOpenChange?: (open: boolean) => void;
}

const WEEKDAY_OPTIONS = [
  { value: 1, label: "周一" },
  { value: 2, label: "周二" },
  { value: 3, label: "周三" },
  { value: 4, label: "周四" },
  { value: 5, label: "周五" },
  { value: 6, label: "周六" },
  { value: 7, label: "周日" },
];

function formatCadenceLabel(cadence: RecurringCadence): string {
  if (cadence.kind === "daily") return "每日";
  if (cadence.kind === "weekly") {
    const label = WEEKDAY_OPTIONS.find((w) => w.value === cadence.weekday_iso)?.label ?? `周${cadence.weekday_iso}`;
    return `每周 ${label}`;
  }
  const suffix = cadence.day_of_month >= 29 ? "（短月顺延月末）" : "";
  return `每月 ${cadence.day_of_month} 日${suffix}`;
}

function statusLabel(status: RecurringOccurrenceDto["status"]): string {
  switch (status) {
    case "recorded":
      return "已入账";
    case "skipped":
      return "已跳过";
    case "failed":
      return "失败";
    default:
      return "待处理";
  }
}

export function buildRecurringEditDraftSignature(params: {
  ruleId: string;
  name: string;
  amountYuan: string;
  cadence: RecurringCadence;
  executionMode: RecurringExecutionMode;
  startDate: string;
  categoryId: string | null;
  budgetIds: string[];
  note: string;
  isEnabled: boolean;
}): string {
  return JSON.stringify({
    ruleId: params.ruleId,
    name: params.name.trim(),
    amountYuan: params.amountYuan.trim(),
    cadence: params.cadence,
    executionMode: params.executionMode,
    startDate: params.startDate,
    categoryId: params.categoryId || null,
    budgetIds: [...params.budgetIds],
    note: params.note.trim(),
    isEnabled: params.isEnabled,
  });
}

export function buildUpdateRecurringRulePayload(params: {
  basePayload: Omit<UpdateRecurringRuleRequest, "backfill_past_due" | "confirmed_preview_digest">;
  draftSignature: string;
  preview: UpdateRecurringRulePreviewDto | null;
  previewSignature: string | null;
  confirmBackfill: boolean;
}): UpdateRecurringRuleRequest {
  const previewValid =
    params.preview !== null &&
    params.previewSignature === params.draftSignature &&
    params.preview.backfill_candidate_count > 0 &&
    params.confirmBackfill;
  return {
    ...params.basePayload,
    backfill_past_due: previewValid,
    confirmed_preview_digest: previewValid ? params.preview!.preview_digest : null,
  };
}

const DEFINITELY_UNCOMMITTED_RECURRING_CREATE_ERRORS = new Set([
  "DATABASE_LOCKED",
  "EMPTY_NAME",
  "INVALID_AMOUNT",
  "AMOUNT_OVERFLOW",
  "INVALID_DATE",
  "INVALID_RECURRING_RULE",
  "DUPLICATE_BUDGET_LINK",
  "EMPTY_IDEMPOTENCY_KEY",
  "IDEMPOTENCY_CONFLICT",
]);

export function buildRecurringCreateSignature(
  payload: Omit<RecurringRuleRequest, "idempotency_key">,
): string {
  return JSON.stringify({
    op: "create_recurring_rule",
    name: payload.name.trim(),
    amount_yuan: payload.amount_yuan.trim(),
    cadence: payload.cadence,
    execution_mode: payload.execution_mode,
    start_date: payload.start_date,
    category_id: payload.category_id || null,
    budget_ids: [...payload.budget_ids],
    note: payload.note.trim(),
    is_enabled: payload.is_enabled,
  });
}

export async function submitCreateRecurringRuleWithRetry(opts: {
  cache: RetryIntentCache;
  payload: Omit<RecurringRuleRequest, "idempotency_key">;
  makeIdempotencyKey: () => string;
  create: (req: RecurringRuleRequest) => Promise<RecurringRuleDto>;
}): Promise<RecurringRuleDto> {
  const signature = buildRecurringCreateSignature(opts.payload);
  const existing = opts.cache.get(signature);
  const idempotencyKey = existing ? existing.idempotencyKey : opts.makeIdempotencyKey();
  opts.cache.set({
    signature,
    dto: null,
    idempotencyKey,
    commitAttempted: true,
    confirmedAttempted: false,
  });
  try {
    const result = await opts.create({
      ...opts.payload,
      idempotency_key: idempotencyKey,
    });
    opts.cache.clear();
    return result;
  } catch (err) {
    const code =
      err && typeof err === "object" && "code" in err
        ? String((err as { code: unknown }).code)
        : "";
    if (DEFINITELY_UNCOMMITTED_RECURRING_CREATE_ERRORS.has(code)) {
      opts.cache.clear();
    }
    throw err;
  }
}

export function getRecurringEditPreviewNotice(preview: UpdateRecurringRulePreviewDto): {
  emptyMessage: string | null;
  truncatedMessage: string | null;
} {
  const truncatedMessage =
    preview.backfill_truncated_before_window_count > 0
      ? `另有 ${preview.backfill_truncated_before_window_count} 笔超出 366 天窗口，保存后可在规则卡片分批追补。`
      : null;
  const emptyMessage =
    preview.backfill_candidate_count === 0
      ? preview.backfill_truncated_before_window_count > 0
        ? "366 天回看窗口内无待补记项，保存后修改仅影响未来。"
        : "无待补记的历史到期项，保存后仅影响未来。"
      : null;
  return { emptyMessage, truncatedMessage };
}

export function isStaleRecurringConfirmationError(err: unknown): boolean {
  const code =
    err && typeof err === "object" && "code" in err
      ? String((err as { code: unknown }).code)
      : "";
  return code === "STALE_PLAN" || code === "RECURRING_OCCURRENCE_ALREADY_PROCESSED";
}

export function RecurringPage({
  data,
  today,
  rulesKeyword = "",
  loading,
  error,
  onRefresh,
  onPendingPageChange,
  onRulesQueryChange,
  onModalOpenChange,
}: RecurringPageProps) {
  const [formOpen, setFormOpen] = useState(false);
  const [editingRule, setEditingRule] = useState<RecurringRuleDto | null>(null);
  const [deletingRule, setDeletingRule] = useState<RecurringRuleDto | null>(null);
  const [pendingConfirm, setPendingConfirm] = useState<{
    dto: PreparedMutationDto;
    idempotencyKey: string;
    occId: string;
  } | null>(null);

  const [name, setName] = useState("");
  const [amountYuan, setAmountYuan] = useState("");
  const [cadenceKind, setCadenceKind] = useState<RecurringCadence["kind"]>("monthly");
  const [weekdayIso, setWeekdayIso] = useState(1);
  const [dayOfMonth, setDayOfMonth] = useState(1);
  const [executionMode, setExecutionMode] = useState<RecurringExecutionMode>("automatic");
  const [startDate, setStartDate] = useState(today);
  const [categoryId, setCategoryId] = useState("");
  const [budgetIds, setBudgetIds] = useState<string[]>([]);
  const [note, setNote] = useState("");
  const [isEnabled, setIsEnabled] = useState(true);
  const [editPreview, setEditPreview] = useState<UpdateRecurringRulePreviewDto | null>(null);
  const [editPreviewSignature, setEditPreviewSignature] = useState<string | null>(null);
  const [confirmBackfill, setConfirmBackfill] = useState(false);
  const [previewLoading, setPreviewLoading] = useState(false);

  const [busy, setBusy] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  const mountedRef = useRef(true);
  const retryCacheRef = useRef(new RetryIntentCache());
  const createRetryCacheRef = useRef(new RetryIntentCache());

  const anyModalOpen = formOpen || deletingRule !== null || pendingConfirm !== null;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      onModalOpenChange?.(false);
    };
  }, [onModalOpenChange]);

  useEffect(() => {
    onModalOpenChange?.(anyModalOpen);
  }, [anyModalOpen, onModalOpenChange]);

  function setModalState(open: boolean): void {
    onModalOpenChange?.(open);
  }

  useEscapeLayer(formOpen, () => {
    if (!busy) {
      createRetryCacheRef.current.clear();
      setFormOpen(false);
      setEditingRule(null);
      setLocalError(null);
      setModalState(false);
    }
  });

  useEscapeLayer(deletingRule !== null, () => {
    if (!busy) {
      setDeletingRule(null);
      setLocalError(null);
      setModalState(false);
    }
  });

  useEscapeLayer(pendingConfirm !== null, () => {
    if (!busy) {
      setPendingConfirm(null);
      setLocalError(null);
      setModalState(false);
    }
  });

  function openCreate(): void {
    createRetryCacheRef.current.clear();
    setEditingRule(null);
    setName("");
    setAmountYuan("");
    setCadenceKind("monthly");
    setWeekdayIso(1);
    setDayOfMonth(1);
    setExecutionMode("automatic");
    setStartDate(data?.today || today);
    setCategoryId("");
    setBudgetIds([]);
    setNote("");
    setIsEnabled(true);
    setEditPreview(null);
    setEditPreviewSignature(null);
    setConfirmBackfill(false);
    setLocalError(null);
    setFormOpen(true);
    setModalState(true);
  }

  function openEdit(rule: RecurringRuleDto): void {
    setEditingRule(rule);
    setName(rule.name);
    setAmountYuan(formatPlainYuan(rule.amount_cents));
    setCadenceKind(rule.cadence.kind);
    if (rule.cadence.kind === "weekly") setWeekdayIso(rule.cadence.weekday_iso);
    if (rule.cadence.kind === "monthly") setDayOfMonth(rule.cadence.day_of_month);
    setExecutionMode(rule.execution_mode);
    setStartDate(rule.start_date);
    setCategoryId(rule.category_id ?? "");
    setBudgetIds(rule.budget_ids);
    setNote(rule.note);
    setIsEnabled(rule.is_enabled);
    setEditPreview(null);
    setEditPreviewSignature(null);
    setConfirmBackfill(false);
    setLocalError(null);
    setFormOpen(true);
    setModalState(true);
  }

  function closeForm(): void {
    if (busy || previewLoading) return;
    createRetryCacheRef.current.clear();
    setFormOpen(false);
    setEditingRule(null);
    setEditPreview(null);
    setEditPreviewSignature(null);
    setConfirmBackfill(false);
    setLocalError(null);
    setModalState(false);
  }

  function buildCadence(): RecurringCadence {
    if (cadenceKind === "daily") return { kind: "daily" };
    if (cadenceKind === "weekly") return { kind: "weekly", weekday_iso: weekdayIso };
    return { kind: "monthly", day_of_month: dayOfMonth };
  }

  const currentEditDraftSignature = editingRule
    ? buildRecurringEditDraftSignature({
        ruleId: editingRule.id,
        name,
        amountYuan,
        cadence: buildCadence(),
        executionMode,
        startDate,
        categoryId: categoryId || null,
        budgetIds,
        note,
        isEnabled,
      })
    : "";

  useEffect(() => {
    if (editPreview && editPreviewSignature !== currentEditDraftSignature) {
      setEditPreview(null);
      setEditPreviewSignature(null);
      setConfirmBackfill(false);
    }
  }, [currentEditDraftSignature, editPreview, editPreviewSignature]);

  async function handlePreviewEdit(): Promise<void> {
    if (!editingRule || busy || previewLoading) return;
    setPreviewLoading(true);
    setLocalError(null);
    const sig = currentEditDraftSignature;
    try {
      const preview = await ipc.previewUpdateRecurringRule({
        rule_id: editingRule.id,
        name: name.trim(),
        amount_yuan: amountYuan.trim(),
        cadence: buildCadence(),
        execution_mode: executionMode,
        start_date: startDate,
        category_id: categoryId || null,
        budget_ids: budgetIds,
        note: note.trim(),
        is_enabled: isEnabled,
      });
      if (!mountedRef.current) return;
      setEditPreview(preview);
      setEditPreviewSignature(sig);
      setConfirmBackfill(false);
    } catch (err) {
      if (mountedRef.current) setLocalError(formatIpcError(err));
    } finally {
      if (mountedRef.current) setPreviewLoading(false);
    }
  }

  async function handleSaveRule(e: Event): Promise<void> {
    e.preventDefault();
    if (busy || previewLoading) return;
    setBusy(true);
    setLocalError(null);
    try {
      const payload = {
        name: name.trim(),
        amount_yuan: amountYuan.trim(),
        cadence: buildCadence(),
        execution_mode: executionMode,
        start_date: startDate,
        category_id: categoryId || null,
        budget_ids: budgetIds,
        note: note.trim(),
        is_enabled: isEnabled,
      };
      if (editingRule) {
        const updatePayload = buildUpdateRecurringRulePayload({
          basePayload: { ...payload, rule_id: editingRule.id },
          draftSignature: currentEditDraftSignature,
          preview: editPreview,
          previewSignature: editPreviewSignature,
          confirmBackfill,
        });
        await ipc.updateRecurringRule(updatePayload);
      } else {
        await submitCreateRecurringRuleWithRetry({
          cache: createRetryCacheRef.current,
          payload,
          makeIdempotencyKey: () => generateIdempotencyKey("rec-create"),
          create: (req) => ipc.createRecurringRule(req),
        });
      }
      if (!mountedRef.current) return;
      setFormOpen(false);
      setEditingRule(null);
      setEditPreview(null);
      setEditPreviewSignature(null);
      setConfirmBackfill(false);
      setModalState(false);
      await onRefresh();
    } catch (err) {
      if (mountedRef.current) setLocalError(formatIpcError(err));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleToggle(rule: RecurringRuleDto): Promise<void> {
    if (busy) return;
    setBusy(true);
    setLocalError(null);
    try {
      await ipc.toggleRecurringRule(rule.id, !rule.is_enabled);
      await onRefresh();
    } catch (err) {
      setLocalError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleDeleteRule(): Promise<void> {
    if (!deletingRule || busy) return;
    setBusy(true);
    setLocalError(null);
    try {
      await ipc.deleteRecurringRule(deletingRule.id);
      setDeletingRule(null);
      setModalState(false);
      await onRefresh();
    } catch (err) {
      setLocalError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleConfirmOccurrence(occ: RecurringOccurrenceDto): Promise<void> {
    if (busy) return;
    setBusy(true);
    setLocalError(null);
    try {
      const outcome = await submitWithRetry({
        cache: retryCacheRef.current,
        signature: `rec-occ:${occ.id}:${occ.rule_fingerprint ?? ""}:${data?.revision ?? ""}`,
        makeIdempotencyKey: () => generateIdempotencyKey(`rec-occ-${occ.id}`),
        prepare: () =>
          ipc.prepareConfirmRecurringOccurrence(
            occ.id,
            null,
            data?.revision ?? null,
            occ.rule_fingerprint ?? null,
          ),
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
        allowAutoReprepareOnStale: false,
        onNeedsConfirmation: (dto, idempotencyKey) => {
          if (mountedRef.current) {
            setPendingConfirm({ dto, idempotencyKey, occId: occ.id });
            setModalState(true);
            setBusy(false);
          }
        },
      });
      if (!mountedRef.current || outcome === "needs_confirmation") return;
      await onRefresh();
    } catch (err) {
      if (isStaleRecurringConfirmationError(err)) {
        retryCacheRef.current.clear();
        setPendingConfirm(null);
        setModalState(false);
        await onRefresh();
        if (mountedRef.current) {
          const code =
            err && typeof err === "object" && "code" in err
              ? String((err as { code: unknown }).code)
              : "";
          setLocalError(
            code === "STALE_PLAN"
              ? "周期支出规则或账本已发生变化，已自动刷新最新内容，请核对后重新确认。"
              : formatIpcError(err),
          );
        }
      } else if (mountedRef.current) {
        setLocalError(formatIpcError(err));
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleConfirmOverdraftOccurrence(): Promise<void> {
    if (!pendingConfirm || busy) return;
    setBusy(true);
    setLocalError(null);
    try {
      await commitConfirmedWithRetry({
        cache: retryCacheRef.current,
        dto: pendingConfirm.dto,
        idempotencyKey: pendingConfirm.idempotencyKey,
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
      });
      setPendingConfirm(null);
      setModalState(false);
      await onRefresh();
    } catch (err) {
      if (isStaleRecurringConfirmationError(err)) {
        retryCacheRef.current.clear();
        setPendingConfirm(null);
        setModalState(false);
        await onRefresh();
        if (mountedRef.current) {
          const code =
            err && typeof err === "object" && "code" in err
              ? String((err as { code: unknown }).code)
              : "";
          setLocalError(
            code === "STALE_PLAN"
              ? "周期支出规则或账本已发生变化，已自动刷新最新内容，请核对后重新确认。"
              : formatIpcError(err),
          );
        }
      } else if (mountedRef.current) {
        setLocalError(formatIpcError(err));
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleSkipOccurrence(occ: RecurringOccurrenceDto): Promise<void> {
    if (busy) return;
    setBusy(true);
    setLocalError(null);
    try {
      await ipc.skipRecurringOccurrence(occ.id);
      await onRefresh();
    } catch (err) {
      setLocalError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleCatchupHistory(rule: RecurringRuleDto): Promise<void> {
    if (busy) return;
    setBusy(true);
    setLocalError(null);
    try {
      await ipc.catchupRecurringRuleHistory(rule.id);
      await onRefresh();
    } catch (err) {
      setLocalError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  }

  const rulesTotalCount = data?.rules_total_count ?? data?.rules.length ?? 0;
  const enabledCount =
    data?.enabled_rules_count ?? data?.rules.filter((r) => r.is_enabled).length ?? 0;
  const rulesLimit = data?.rules_limit ?? 50;
  const rulesOffset = data?.rules_offset ?? 0;
  const rulesHasMore = data?.rules_has_more ?? false;
  const pendingCount = data?.pending_total_count ?? data?.pending_occurrences.length ?? 0;
  const pendingLimit = data?.pending_limit || 30;
  const pendingOffset = data?.pending_offset || 0;
  const pendingHasMore = data?.pending_has_more ?? false;

  return (
    <>
      <section class="page-enter">
        <div class="page-header">
          <div>
            <h1 class="page-title">周期支出</h1>
            <p class="page-subtitle">
              支持每日、每周、每月（29/30/31 日遇短月顺延月末），默认自动入账并按唯一键幂等补记
            </p>
          </div>
          <button type="button" class="btn btn-primary" disabled={busy} onClick={openCreate}>
            <IconPlus className="icon-sm" />
            <span>新建规则</span>
          </button>
        </div>

        {(error || (localError && !anyModalOpen)) && (
          <div class="alert alert-danger">{localError ?? error}</div>
        )}

        <div class="kpi-grid kpi-grid-2">
          <div class="kpi-card">
            <span class="kpi-label">已启用规则</span>
            <span class="kpi-value">{`${enabledCount} 条`}</span>
            <span class="kpi-note">{`共 ${rulesTotalCount} 条规则`}</span>
          </div>
          <div class="kpi-card">
            <span class="kpi-label">待处理到期项</span>
            <span class={pendingCount > 0 ? "kpi-value text-warning" : "kpi-value"}>
              {`${pendingCount} 笔`}
            </span>
            <span class="kpi-note">提醒后确认、超支或关联失效的到期项目会进入此处</span>
          </div>
        </div>

        {loading && !data ? (
          <div class="empty-box">正在加载周期支出规则…</div>
        ) : (
          <>
            {data && data.pending_occurrences.length > 0 && (
              <div class="panel">
                <div class="panel-header">
                  <h2 class="panel-title">待处理到期项目</h2>
                  <span class="hint-text">
                    {`共 ${pendingCount} 笔 · 当前 ${pendingOffset + 1}–${pendingOffset + data.pending_occurrences.length}`}
                  </span>
                </div>
                <div class="tx-list">
                  {data.pending_occurrences.map((occ) => (
                    <div key={occ.id} class="tx-row">
                      <div class="tx-main">
                        <div class="tx-title-line">
                          <span class="badge badge-status-future">{occ.due_date}</span>
                          <span class="tx-category">{occ.rule_name}</span>
                          <span class="badge badge-neutral">{occ.category_name}</span>
                        </div>
                        <div class="tx-meta">
                          <span>{occ.attention_reason ?? "等待确认入账"}</span>
                          {occ.budget_names.length > 0 && (
                            <span>{`预算：${occ.budget_names.join("、")}`}</span>
                          )}
                        </div>
                      </div>
                      <div class="tx-right-actions">
                        <strong class="tx-amount">{formatYuan(occ.amount_cents)}</strong>
                        <button
                          type="button"
                          class="btn btn-primary btn-sm"
                          disabled={busy}
                          onClick={() => void handleConfirmOccurrence(occ)}
                        >
                          确认入账
                        </button>
                        <button
                          type="button"
                          class="btn btn-secondary btn-sm"
                          disabled={busy}
                          onClick={() => void handleSkipOccurrence(occ)}
                        >
                          跳过
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
                <ListPaginationBar
                  totalCount={pendingCount}
                  itemCount={data.pending_occurrences.length}
                  limit={pendingLimit}
                  offset={pendingOffset}
                  hasMore={pendingHasMore}
                  unit="笔"
                  disabled={busy}
                  onPageChange={(nextOffset) => onPendingPageChange?.(nextOffset)}
                />
              </div>
            )}

            <div class="panel">
              <div class="panel-header">
                <h2 class="panel-title">固定支出规则</h2>
                <span class="hint-text">新建默认自动入账，也可切换为提醒后确认</span>
              </div>
              {onRulesQueryChange && (
                <div class="option-picker-bar">
                  <input
                    type="text"
                    class="input input-compact option-picker-search"
                    aria-label="搜索周期规则"
                    placeholder="按名称搜索规则"
                    value={rulesKeyword}
                    onInput={(e) => onRulesQueryChange((e.currentTarget as HTMLInputElement).value, 0)}
                  />
                  <span class="hint-text">{`共 ${rulesTotalCount} 条`}</span>
                </div>
              )}
              {!data || data.rules.length === 0 ? (
                <div class="empty-inline">暂无周期支出规则，点击右上角创建房租、订阅等固定支出。</div>
              ) : (
                <div class="tx-list">
                  {data.rules.map((rule) => (
                    <div key={rule.id} class="tx-row">
                      <div class="tx-main">
                        <div class="tx-title-line">
                          <span class="tx-category">{rule.name}</span>
                          <span class={rule.is_enabled ? "badge badge-status-active" : "badge badge-neutral"}>
                            {rule.is_enabled ? "启用中" : "已停用"}
                          </span>
                          <span class="badge badge-neutral">
                            {rule.execution_mode === "automatic" ? "自动入账" : "提醒确认"}
                          </span>
                          {rule.pending_count > 0 && (
                            <span class="badge badge-danger">{`待处理 ${rule.pending_count}`}</span>
                          )}
                        </div>
                        <div class="tx-meta">
                          <span>{formatCadenceLabel(rule.cadence)}</span>
                          <span>{`分类：${rule.category_name}`}</span>
                          {rule.budget_names.length > 0 && (
                            <span>{`预算：${rule.budget_names.join("、")}`}</span>
                          )}
                          {rule.schedule_effective_from &&
                            rule.schedule_effective_from > rule.start_date && (
                              <span>{`生效日：${rule.schedule_effective_from}`}</span>
                            )}
                          {rule.next_due_date && (
                            <span>{`下次到期：${rule.next_due_date}`}</span>
                          )}
                        </div>
                        {rule.note && <div class="tx-note">{rule.note}</div>}
                        {(rule.skipped_before_window_count ?? 0) > 0 && (
                          <div class="alert alert-warning row-between">
                            <span>
                              {`超出 366 天自动回看窗口：${rule.skipped_before_window_start} 至 ${rule.skipped_before_window_end} 共 ${rule.skipped_before_window_count} 笔未生成`}
                            </span>
                            <button
                              type="button"
                              class="btn btn-secondary btn-sm"
                              disabled={busy}
                              onClick={() => void handleCatchupHistory(rule)}
                            >
                              分批追补较早期
                            </button>
                          </div>
                        )}
                      </div>
                      <div class="tx-right-actions">
                        <strong class="tx-amount">{formatYuan(rule.amount_cents)}</strong>
                        <button
                          type="button"
                          class="btn btn-secondary btn-sm"
                          disabled={busy}
                          onClick={() => void handleToggle(rule)}
                        >
                          {rule.is_enabled ? "停用" : "启用"}
                        </button>
                        <button
                          type="button"
                          class="btn btn-secondary btn-sm"
                          disabled={busy}
                          onClick={() => openEdit(rule)}
                        >
                          编辑
                        </button>
                        <button
                          type="button"
                          class="btn btn-ghost btn-sm text-danger"
                          disabled={busy}
                          onClick={() => {
                            setDeletingRule(rule);
                            setLocalError(null);
                            setModalState(true);
                          }}
                        >
                          删除
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              )}
              {data && onRulesQueryChange && (
                <ListPaginationBar
                  totalCount={rulesTotalCount}
                  itemCount={data.rules.length}
                  limit={rulesLimit}
                  offset={rulesOffset}
                  hasMore={rulesHasMore}
                  unit="条"
                  disabled={busy || loading}
                  onPageChange={(nextOffset) => onRulesQueryChange(rulesKeyword, nextOffset)}
                />
              )}
            </div>

            {data && data.recent_occurrences.length > 0 && (
              <div class="panel">
                <div class="panel-header">
                  <h2 class="panel-title">近期执行记录</h2>
                  <span class="hint-text">最近 50 笔</span>
                </div>
                <div class="tx-list">
                  {data.recent_occurrences.map((occ) => (
                    <div key={occ.id} class="tx-row">
                      <div class="tx-main">
                        <div class="tx-title-line">
                          <span class="badge badge-neutral">{occ.due_date}</span>
                          <span class="tx-category">{occ.rule_name}</span>
                          <span class="badge badge-neutral">{occ.category_name}</span>
                          <span class="badge badge-neutral">{statusLabel(occ.status)}</span>
                        </div>
                        {(occ.budget_names.length > 0 || occ.note) && (
                          <div class="tx-meta">
                            {occ.budget_names.length > 0 && (
                              <span>{`预算：${occ.budget_names.join("、")}`}</span>
                            )}
                            {occ.note && <span>{occ.note}</span>}
                          </div>
                        )}
                      </div>
                      <span class="tx-amount">{formatYuan(occ.amount_cents)}</span>
                    </div>
                  ))}
                </div>
              </div>
            )}
          </>
        )}
      </section>

      {formOpen && (
        <div class="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="rec-form-title">
          <div class="modal-card modal-card-wide modal-enter">
            <div class="modal-header">
              <h2 id="rec-form-title" class="modal-title">
                {editingRule ? "编辑周期支出规则" : "新建周期支出规则"}
              </h2>
              <button
                type="button"
                class="icon-btn"
                aria-label="关闭规则弹窗"
                disabled={busy}
                onClick={closeForm}
              >
                <IconClose />
              </button>
            </div>

            <form class="form-stack" onSubmit={(e) => void handleSaveRule(e)}>
              <div class="form-grid-2">
                <label class="field">
                  <span class="field-label">规则名称</span>
                  <input
                    type="text"
                    class="input"
                    placeholder="例如：房租、宽带、音乐订阅"
                    value={name}
                    onInput={(e) => setName((e.currentTarget as HTMLInputElement).value)}
                    required
                  />
                </label>
                <label class="field">
                  <span class="field-label">金额（元）</span>
                  <input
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
                  <span class="field-label">重复频率</span>
                  <select
                    class="input"
                    value={cadenceKind}
                    onChange={(e) =>
                      setCadenceKind((e.currentTarget as HTMLSelectElement).value as RecurringCadence["kind"])
                    }
                  >
                    <option value="monthly">每月</option>
                    <option value="weekly">每周</option>
                    <option value="daily">每日</option>
                  </select>
                </label>
                {cadenceKind === "weekly" && (
                  <label class="field">
                    <span class="field-label">每周几</span>
                    <select
                      class="input"
                      value={weekdayIso}
                      onChange={(e) => setWeekdayIso(Number((e.currentTarget as HTMLSelectElement).value))}
                    >
                      {WEEKDAY_OPTIONS.map((w) => (
                        <option key={w.value} value={w.value}>
                          {w.label}
                        </option>
                      ))}
                    </select>
                  </label>
                )}
                {cadenceKind === "monthly" && (
                  <label class="field">
                    <span class="field-label">每月几日（29/30/31 遇短月取月末）</span>
                    <input
                      type="number"
                      class="input"
                      min={1}
                      max={31}
                      value={dayOfMonth}
                      onInput={(e) => setDayOfMonth(Number((e.currentTarget as HTMLInputElement).value))}
                      required
                    />
                  </label>
                )}
                <label class="field">
                  <span class="field-label">执行模式</span>
                  <select
                    class="input"
                    value={executionMode}
                    onChange={(e) =>
                      setExecutionMode(
                        (e.currentTarget as HTMLSelectElement).value as RecurringExecutionMode,
                      )
                    }
                  >
                    <option value="automatic">自动入账（默认）</option>
                    <option value="confirmation">提醒后确认</option>
                  </select>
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
                  <span class="field-label">分类（选填）</span>
                  <BoundedCategorySelect
                    value={categoryId}
                    onChange={(val) => setCategoryId(val)}
                    initialItems={data?.categories ?? []}
                    initialTotalCount={data?.categories_total_count ?? data?.categories.length ?? 0}
                    initialHasMore={data?.categories_has_more ?? false}
                    emptyOptionLabel="未分类"
                    disabled={busy}
                  />
                </label>
              </div>

              {(data?.budgets.length ?? 0) > 0 && (
                <div class="field">
                  <span class="field-label">关联预算（选填，可多选，全额扣减）</span>
                  <BoundedBudgetMultiSelect
                    ariaLabel="周期支出关联预算"
                    selectedBudgetIds={budgetIds}
                    onToggle={(bid) =>
                      setBudgetIds((prev) =>
                        prev.includes(bid) ? prev.filter((id) => id !== bid) : [...prev, bid],
                      )
                    }
                    initialItems={(data?.budgets ?? []).filter((b) => b.status !== "archived")}
                    initialTotalCount={data?.budgets_total_count ?? data?.budgets.length ?? 0}
                    initialHasMore={data?.budgets_has_more ?? false}
                    includeArchived={false}
                    disabled={busy}
                  />
                </div>
              )}

              <label class="field">
                <span class="field-label">备注（选填）</span>
                <input
                  type="text"
                  class="input"
                  maxLength={120}
                  value={note}
                  onInput={(e) => setNote((e.currentTarget as HTMLInputElement).value)}
                />
              </label>

              <label class="checkbox-row">
                <input
                  type="checkbox"
                  checked={isEnabled}
                  onChange={(e) => setIsEnabled((e.currentTarget as HTMLInputElement).checked)}
                />
                <span>启用该规则（停用期间默认不追补，重新启用后自当日起恢复）</span>
              </label>

              {editingRule && (
                <div class="alert alert-warning">
                  <div class="row-between">
                    <span>保存修改默认仅对未来生效，不会静默补记历史账目。</span>
                    <button
                      type="button"
                      class="btn btn-secondary btn-sm"
                      disabled={busy || previewLoading}
                      onClick={() => void handlePreviewEdit()}
                    >
                      {previewLoading ? "预览中…" : "预览修改影响 / 历史补记"}
                    </button>
                  </div>
                </div>
              )}

              {editingRule && editPreview && editPreviewSignature === currentEditDraftSignature && (
                <div class="panel">
                  <div class="panel-header">
                    <h3 class="panel-title">修改影响预览</h3>
                    <span class="hint-text">{`当前账务日：${editPreview.today}`}</span>
                  </div>
                  <div class="tx-meta">
                    <span>
                      {`金额：${formatYuan(editPreview.old_amount_cents)} → ${formatYuan(editPreview.new_amount_cents)}`}
                    </span>
                    <span>
                      {`频率：${formatCadenceLabel(editPreview.old_cadence)} → ${formatCadenceLabel(editPreview.new_cadence)}`}
                    </span>
                    <span>
                      {`模式：${editPreview.old_execution_mode === "automatic" ? "自动入账" : "提醒确认"} → ${editPreview.new_execution_mode === "automatic" ? "自动入账" : "提醒确认"}`}
                    </span>
                    {editPreview.default_effective_from && (
                      <span>{`默认生效日：${editPreview.default_effective_from}`}</span>
                    )}
                    {editPreview.next_due_date_future_only && (
                      <span>{`下次到期：${editPreview.next_due_date_future_only}`}</span>
                    )}
                  </div>
                  {(() => {
                    const notice = getRecurringEditPreviewNotice(editPreview);
                    return (
                      <>
                        {editPreview.backfill_candidate_count === 0 ? (
                          <div class="hint-text">{notice.emptyMessage}</div>
                        ) : (
                          <>
                            <div class="tx-meta">
                              <span>
                                {`可选历史补记：${editPreview.backfill_first_date} 至 ${editPreview.backfill_last_date}，共 ${editPreview.backfill_candidate_count} 笔，合计 ${formatYuan(editPreview.backfill_total_amount_cents)}`}
                              </span>
                            </div>
                            <div class="hint-text">
                              {`补记日期样本：${editPreview.backfill_sample_dates.join("、")}`}
                              {editPreview.backfill_candidate_count >
                              editPreview.backfill_sample_dates.length
                                ? " …"
                                : ""}
                            </div>
                            <label class="checkbox-row">
                              <input
                                type="checkbox"
                                checked={confirmBackfill}
                                onChange={(e) =>
                                  setConfirmBackfill((e.currentTarget as HTMLInputElement).checked)
                                }
                              />
                              <span>
                                {`我已核对以上补记日期与合计金额，保存时一并补记这 ${editPreview.backfill_candidate_count} 笔`}
                              </span>
                            </label>
                          </>
                        )}
                        {notice.truncatedMessage && (
                          <div class="hint-text">{notice.truncatedMessage}</div>
                        )}
                      </>
                    );
                  })()}
                </div>
              )}

              {localError && <div class="alert alert-danger">{localError}</div>}
              <div class="modal-footer">
                <button
                  type="button"
                  class="btn btn-secondary"
                  disabled={busy || previewLoading}
                  onClick={closeForm}
                >
                  取消
                </button>
                <button
                  type="submit"
                  class="btn btn-primary"
                  disabled={busy || previewLoading}
                >
                  {busy ? "保存中…" : editingRule ? "保存修改" : "创建规则"}
                </button>
              </div>
            </form>
          </div>
        </div>
      )}

      {deletingRule && (
        <div class="modal-backdrop" role="dialog" aria-modal="true">
          <div class="modal-card modal-card-narrow modal-enter">
            <h2 class="modal-title">{`删除规则「${deletingRule.name}」？`}</h2>
            <p class="muted-text">删除规则不会影响已入账的历史支出记录。</p>
            {localError && <div class="alert alert-danger">{localError}</div>}
            <div class="modal-footer">
              <button
                type="button"
                class="btn btn-secondary"
                disabled={busy}
                onClick={() => {
                  setDeletingRule(null);
                  setModalState(false);
                }}
              >
                取消
              </button>
              <button
                type="button"
                class="btn btn-danger"
                disabled={busy}
                onClick={() => void handleDeleteRule()}
              >
                {busy ? "删除中…" : "确认删除"}
              </button>
            </div>
          </div>
        </div>
      )}

      {pendingConfirm && (
        <OverdraftConfirmDialog
          warnings={pendingConfirm.dto.warnings}
          submitting={busy}
          errorMessage={localError}
          onCancel={() => {
            if (busy) return;
            retryCacheRef.current.clear();
            setPendingConfirm(null);
            setModalState(false);
            setLocalError(null);
          }}
          onConfirm={handleConfirmOverdraftOccurrence}
        />
      )}
    </>
  );
}
