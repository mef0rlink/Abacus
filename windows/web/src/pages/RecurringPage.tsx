import { useEffect, useRef, useState } from "preact/hooks";

import { OverdraftConfirmDialog } from "../components/OverdraftConfirmDialog";
import { IconCheck, IconClose, IconPlus } from "../components/SvgIcons";
import { formatIpcError, ipc } from "../ipc/client";
import type {
  PreparedMutationDto,
  RecurringCadence,
  RecurringExecutionMode,
  RecurringOccurrenceDto,
  RecurringRuleDto,
  RecurringView,
} from "../ipc/types";
import { useEscapeLayer } from "../utils/escStack";
import {
  formatBudgetStatusLabel,
  formatPlainYuan,
  formatYuan,
  generateIdempotencyKey,
} from "../utils/format";
import { RetryIntentCache, submitWithRetry } from "../utils/retryIntent";

interface RecurringPageProps {
  data: RecurringView | null;
  today: string;
  loading: boolean;
  error: string | null;
  onRefresh: () => Promise<void>;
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

export function RecurringPage({
  data,
  today,
  loading,
  error,
  onRefresh,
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

  const [busy, setBusy] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  const mountedRef = useRef(true);
  const retryCacheRef = useRef(new RetryIntentCache());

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
    setLocalError(null);
    setFormOpen(true);
    setModalState(true);
  }

  function closeForm(): void {
    if (busy) return;
    setFormOpen(false);
    setEditingRule(null);
    setLocalError(null);
    setModalState(false);
  }

  function buildCadence(): RecurringCadence {
    if (cadenceKind === "daily") return { kind: "daily" };
    if (cadenceKind === "weekly") return { kind: "weekly", weekday_iso: weekdayIso };
    return { kind: "monthly", day_of_month: dayOfMonth };
  }

  async function handleSaveRule(e: Event): Promise<void> {
    e.preventDefault();
    if (busy) return;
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
        await ipc.updateRecurringRule({ ...payload, rule_id: editingRule.id });
      } else {
        await ipc.createRecurringRule(payload);
      }
      if (!mountedRef.current) return;
      setFormOpen(false);
      setEditingRule(null);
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
        signature: `rec-occ:${occ.id}:${data?.revision ?? ""}`,
        makeIdempotencyKey: () => generateIdempotencyKey(`rec-occ-${occ.id}`),
        prepare: () =>
          ipc.prepareConfirmRecurringOccurrence(occ.id, null, data?.revision ?? null),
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
      setLocalError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleConfirmOverdraftOccurrence(): Promise<void> {
    if (!pendingConfirm || busy) return;
    setBusy(true);
    setLocalError(null);
    try {
      await ipc.commitPlan(pendingConfirm.dto.plan_token, pendingConfirm.idempotencyKey, true);
      setPendingConfirm(null);
      setModalState(false);
      await onRefresh();
    } catch (err) {
      setLocalError(formatIpcError(err));
    } finally {
      setBusy(false);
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

  const enabledCount = data?.rules.filter((r) => r.is_enabled).length ?? 0;
  const pendingCount = data?.pending_occurrences.length ?? 0;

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
            <span class="kpi-note">{`共 ${data?.rules.length ?? 0} 条规则`}</span>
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
                  <span class="hint-text">{`共 ${data.pending_occurrences.length} 笔`}</span>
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
              </div>
            )}

            <div class="panel">
              <div class="panel-header">
                <h2 class="panel-title">固定支出规则</h2>
                <span class="hint-text">新建默认自动入账，也可切换为提醒后确认</span>
              </div>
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
                          {rule.next_due_date && (
                            <span>{`下次到期：${rule.next_due_date}`}</span>
                          )}
                        </div>
                        {rule.note && <div class="tx-note">{rule.note}</div>}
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
                          <span class="badge badge-neutral">{statusLabel(occ.status)}</span>
                        </div>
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
                  <select
                    class="input"
                    value={categoryId}
                    onChange={(e) => setCategoryId((e.currentTarget as HTMLSelectElement).value)}
                  >
                    <option value="">未分类</option>
                    {(data?.categories ?? []).map((c) => (
                      <option key={c.id} value={c.id}>
                        {c.name}
                      </option>
                    ))}
                  </select>
                </label>
              </div>

              {(data?.budgets.length ?? 0) > 0 && (
                <div class="field">
                  <span class="field-label">关联预算（选填，可多选，全额扣减）</span>
                  <div class="budget-select-grid" role="group" aria-label="周期支出关联预算">
                    {(data?.budgets ?? [])
                      .filter((b) => b.status !== "archived")
                      .map((b) => {
                        const checked = budgetIds.includes(b.id);
                        return (
                          <button
                            key={b.id}
                            type="button"
                            role="checkbox"
                            aria-checked={checked}
                            class={
                              checked
                                ? "budget-check-card budget-check-card-selected"
                                : "budget-check-card"
                            }
                            onClick={() =>
                              setBudgetIds((prev) =>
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
                <span>启用该规则</span>
              </label>

              {localError && <div class="alert alert-danger">{localError}</div>}
              <div class="modal-footer">
                <button type="button" class="btn btn-secondary" disabled={busy} onClick={closeForm}>
                  取消
                </button>
                <button type="submit" class="btn btn-primary" disabled={busy}>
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
