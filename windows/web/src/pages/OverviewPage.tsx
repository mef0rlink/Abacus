import { BudgetProgressBar } from "../components/BudgetProgressBar";
import { SevenDayBarChart } from "../components/SevenDayBarChart";
import { IconPlus } from "../components/SvgIcons";
import type { OverviewView, RouteId } from "../ipc/types";
import { formatKindLabel, formatYuan, negateCents, toBigIntCents } from "../utils/format";

interface OverviewPageProps {
  data: OverviewView | null;
  loading: boolean;
  error: string | null;
  onRetry: () => void;
  onOpenQuickEntry: () => void;
  onNavigate: (route: RouteId) => void;
}

export function OverviewPage({
  data,
  loading,
  error,
  onRetry,
  onOpenQuickEntry,
  onNavigate,
}: OverviewPageProps) {
  if (loading && !data) {
    return (
      <section class="page-enter">
        <div class="page-header">
          <h1 class="page-title">总览</h1>
        </div>
        <div class="empty-box">正在加载账本数据…</div>
      </section>
    );
  }

  if (error && !data) {
    return (
      <section class="page-enter">
        <div class="page-header">
          <h1 class="page-title">总览</h1>
        </div>
        <div class="alert alert-danger">{error}</div>
        <button type="button" class="btn btn-secondary" onClick={onRetry}>
          重试
        </button>
      </section>
    );
  }

  if (!data) {
    return null;
  }

  return (
    <section class="page-enter">
      <div class="page-header">
        <div>
          <h1 class="page-title">总览</h1>
          <p class="page-subtitle">
            {`${data.month_start} 至 ${data.month_end} · 固定东八区账务口径`}
          </p>
        </div>
        <button type="button" class="btn btn-primary" onClick={onOpenQuickEntry}>
          <IconPlus className="icon-sm" />
          <span>记一笔</span>
        </button>
      </div>

      {error && <div class="alert alert-danger">{error}</div>}

      <div class="kpi-grid">
        <div class="kpi-card">
          <span class="kpi-label">本月净支出</span>
          <span key={`net-exp-${data.revision}`} class="kpi-value text-expense value-enter">
            {formatYuan(data.month_totals.net_expense_cents)}
          </span>
          <span class="kpi-note">
            {`毛支出 ${formatYuan(data.month_totals.gross_expense_cents)} · 冲销 ${formatYuan(data.month_totals.retroactive_refunds_cents)}`}
          </span>
        </div>

        <div class="kpi-card">
          <span class="kpi-label">本月收入</span>
          <span key={`inc-${data.revision}`} class="kpi-value text-income value-enter">
            {formatYuan(data.month_totals.total_income_cents)}
          </span>
          <span class="kpi-note">
            {`本期退款到账 ${formatYuan(data.month_totals.period_refund_arrivals_cents)}（不计入收入）`}
          </span>
        </div>

        <div class="kpi-card">
          <span class="kpi-label">本月净结余</span>
          <span key={`cashflow-${data.revision}`} class="kpi-value value-enter">
            {formatYuan(data.month_totals.net_cashflow_cents)}
          </span>
          <span class="kpi-note">收入 − 净支出</span>
        </div>

        <button
          type="button"
          class="kpi-card kpi-card-link"
          onClick={() => onNavigate("funds")}
          aria-label="查看储蓄与未分配资金"
        >
          <span class="kpi-label">当前储蓄总额 →</span>
          <span key={`savings-${data.revision}`} class="kpi-value value-enter">
            {formatYuan(data.savings_balance_cents)}
          </span>
          <span class="kpi-note">
            {`未分配资金 ${formatYuan(data.unallocated_balance_cents)} · 点击管理`}
          </span>
        </button>
      </div>

      {data.is_empty ? (
        <div class="panel empty-hero">
          <h2 class="panel-title">账本已就绪，开始记录第一笔账目</h2>
          <p class="muted-text">
            支持支出多预算独立全额扣减、收入拆分分配、跨月退款追溯冲销与历史补记。
          </p>
          <div class="row-gap">
            <button type="button" class="btn btn-primary" onClick={onOpenQuickEntry}>
              记一笔（Ctrl+K）
            </button>
            <button
              type="button"
              class="btn btn-secondary"
              onClick={() => onNavigate("budgets")}
            >
              创建第一个预算
            </button>
          </div>
        </div>
      ) : (
        <div class="overview-grid">
          <div class="panel">
            <div class="panel-header">
              <h2 class="panel-title">近 7 日净支出</h2>
              <span class="hint-text">单位：元</span>
            </div>
            <SevenDayBarChart points={data.last_7_days} />
          </div>

          <div class="panel">
            <div class="panel-header">
              <h2 class="panel-title">进行中预算</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => onNavigate("budgets")}
              >
                {(data.active_budgets_total_count ?? data.active_budgets.length) >
                data.active_budgets.length
                  ? `查看全部（${data.active_budgets_total_count}）`
                  : "管理预算"}
              </button>
            </div>
            {data.active_budgets.length === 0 ? (
              <div class="empty-inline">当前没有进行中的预算。</div>
            ) : (
              <div class="budget-mini-list">
                {data.active_budgets.map((budget) => (
                  <div key={budget.id} class="budget-mini-item">
                    <div class="budget-mini-top">
                      <span class="budget-mini-name">{budget.name}</span>
                      <span
                        class={
                          budget.is_overdraft
                            ? "badge badge-danger"
                            : "badge badge-neutral"
                        }
                      >
                        {budget.is_overdraft
                          ? `超支 ${formatYuan(negateCents(budget.balance_cents))}`
                          : `剩 ${formatYuan(budget.balance_cents)}`}
                      </span>
                    </div>
                    <BudgetProgressBar
                      totalFundedCents={budget.total_funded_cents}
                      spentCents={budget.spent_cents}
                      isOverdraft={budget.is_overdraft}
                      label={budget.name}
                    />
                    <div class="budget-mini-sub">
                      <span>{`${budget.start_date} ~ ${budget.end_date}`}</span>
                      <span>
                        {toBigIntCents(budget.total_funded_cents) !== toBigIntCents(budget.amount_cents)
                          ? `已用 ${formatYuan(budget.spent_cents)} / 注资 ${formatYuan(budget.total_funded_cents)}`
                          : `已用 ${formatYuan(budget.spent_cents)} / 总额 ${formatYuan(budget.amount_cents)}`}
                      </span>
                    </div>
                  </div>
                ))}
                {(data.active_budgets_total_count ?? data.active_budgets.length) >
                  data.active_budgets.length && (
                  <button
                    type="button"
                    class="btn btn-secondary btn-sm"
                    onClick={() => onNavigate("budgets")}
                  >
                    {`还有 ${(data.active_budgets_total_count ?? 0) - data.active_budgets.length} 个进行中预算，前往预算管理查看`}
                  </button>
                )}
              </div>
            )}
          </div>
        </div>
      )}

      {data.recent_transactions.length > 0 && (
        <div class="panel">
          <div class="panel-header">
            <h2 class="panel-title">最近账目</h2>
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              onClick={() => onNavigate("ledger")}
            >
              查看全部流水
            </button>
          </div>
          <div class="tx-list">
            {data.recent_transactions.map((tx) => (
              <div key={tx.id} class="tx-row">
                <div class="tx-main">
                  <div class="tx-title-line">
                    <span class={`kind-tag kind-tag-${tx.kind}`}>
                      {formatKindLabel(tx.kind)}
                    </span>
                    <span class="tx-category">{tx.category_name_snapshot}</span>
                    {tx.note && <span class="tx-note">{tx.note}</span>}
                  </div>
                  <div class="tx-meta">
                    <span>{tx.accounting_date}</span>
                    {tx.linked_budgets.length > 0 && (
                      <span>
                        {`预算：${tx.linked_budgets.map((b) => b.budget_name).join("、")}`}
                      </span>
                    )}
                    {tx.income_allocations.length > 0 && (
                      <span>
                        {`分配：${tx.income_allocations.map((a) => `${a.target_name} ${formatYuan(a.amount_cents)}`).join("，")}`}
                      </span>
                    )}
                  </div>
                </div>
                <div
                  class={
                    tx.kind === "expense"
                      ? "tx-amount text-expense"
                      : tx.kind === "income"
                        ? "tx-amount text-income"
                        : "tx-amount"
                  }
                >
                  {tx.kind === "expense"
                    ? `-${formatYuan(tx.amount_cents)}`
                    : `+${formatYuan(tx.amount_cents)}`}
                </div>
              </div>
            ))}
          </div>
        </div>
      )}
    </section>
  );
}
