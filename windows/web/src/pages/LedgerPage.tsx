import { useEffect, useState } from "preact/hooks";

import { BoundedBudgetSelect, BoundedCategorySelect } from "../components/OptionPickers";
import { IconEdit, IconSearch, IconTrash } from "../components/SvgIcons";
import { ipc } from "../ipc/client";
import type {
  BudgetSummaryDto,
  CategoryItemDto,
  LedgerFilter,
  LedgerListView,
  TransactionItemDto,
  TransactionKind,
} from "../ipc/types";
import { emptyLedgerFilter, sameLedgerFilter } from "../state/store";
import {
  formatKindLabel,
  formatYuan,
  UNCATEGORIZED_FILTER_KEY,
} from "../utils/format";

interface LedgerPageProps {
  data: LedgerListView | null;
  filter: LedgerFilter;
  offset: number;
  loading: boolean;
  error: string | null;
  searchFocusTick: number;
  onApplyFilter: (filter: LedgerFilter) => void;
  onPageChange: (offset: number) => void;
  onRetry: () => void;
  onStartRefund: (expenseId: string) => void;
  onStartEdit: (tx: TransactionItemDto) => void;
  onStartDelete: (tx: TransactionItemDto) => void;
}

const FILTER_OPTIONS: { value: TransactionKind | null; label: string }[] = [
  { value: null, label: "全部" },
  { value: "expense", label: "支出" },
  { value: "income", label: "收入" },
  { value: "refund", label: "退款" },
];

export function LedgerPage({
  data,
  filter,
  offset,
  loading,
  error,
  searchFocusTick,
  onApplyFilter,
  onPageChange,
  onRetry,
  onStartRefund,
  onStartEdit,
  onStartDelete,
}: LedgerPageProps) {
  const [categories, setCategories] = useState<CategoryItemDto[]>([]);
  const [categoriesTotal, setCategoriesTotal] = useState(0);
  const [categoriesHasMore, setCategoriesHasMore] = useState(false);
  const [budgets, setBudgets] = useState<BudgetSummaryDto[]>([]);
  const [budgetsTotal, setBudgetsTotal] = useState(0);
  const [budgetsHasMore, setBudgetsHasMore] = useState(false);
  const [keywordDraft, setKeywordDraft] = useState(filter.keyword ?? "");

  useEffect(() => {
    setKeywordDraft(filter.keyword ?? "");
  }, [filter.keyword]);

  useEffect(() => {
    let active = true;
    const selCat =
      filter.category_id && filter.category_id !== UNCATEGORIZED_FILTER_KEY
        ? filter.category_id
        : null;
    const selBudgets = filter.budget_id ? [filter.budget_id] : [];
    ipc
      .getQuickEntryMeta(null, selCat, selBudgets, [])
      .then((res) => {
        if (!active) return;
        setCategories(res.categories);
        setCategoriesTotal(res.categories_total_count ?? res.categories.length);
        setCategoriesHasMore(res.categories_has_more ?? false);
        setBudgets(res.budgets);
        setBudgetsTotal(res.budgets_total_count ?? res.budgets.length);
        setBudgetsHasMore(res.budgets_has_more ?? false);
      })
      .catch(() => {
        // Non-fatal: filter selects fall back to currently loaded options
      });
    return () => {
      active = false;
    };
  }, []);

  useEffect(() => {
    if (searchFocusTick > 0) {
      const el = document.getElementById("ledger-keyword-input");
      el?.focus();
    }
  }, [searchFocusTick]);

  const appliedFilter = data?.applied_filter ?? {
    ...emptyLedgerFilter(),
    kind: data?.kind_filter ?? null,
  };
  const dataMatchesQuery =
    !!data && sameLedgerFilter(appliedFilter, filter) && data.offset === offset;

  function patchFilter(patch: Partial<LedgerFilter>): void {
    onApplyFilter({ ...filter, ...patch });
  }

  function submitKeyword(e: Event): void {
    e.preventDefault();
    const trimmed = keywordDraft.trim();
    patchFilter({ keyword: trimmed || null });
  }

  function resetFilters(): void {
    setKeywordDraft("");
    onApplyFilter(emptyLedgerFilter());
  }

  const hasActiveFilters =
    filter.kind !== null ||
    filter.start_date !== null ||
    filter.end_date !== null ||
    filter.category_id !== null ||
    filter.budget_id !== null ||
    filter.keyword !== null;

  return (
    <section class="page-enter">
      <div class="page-header">
        <div>
          <h1 class="page-title">账目流水</h1>
          <p class="page-subtitle">跨月退款追溯冲销原支出日期，到账日仅保留退款记录</p>
        </div>
        <div class="segmented" role="tablist" aria-label="类型筛选">
          {FILTER_OPTIONS.map((opt) => (
            <button
              key={opt.label}
              type="button"
              role="tab"
              aria-selected={filter.kind === opt.value}
              class={
                filter.kind === opt.value
                  ? "segmented-item segmented-item-active"
                  : "segmented-item"
              }
              onClick={() => patchFilter({ kind: opt.value })}
            >
              {opt.label}
            </button>
          ))}
        </div>
      </div>

      <form class="panel ledger-filter-bar" onSubmit={submitKeyword}>
        <input
          type="date"
          class="input input-compact"
          aria-label="开始日期"
          value={filter.start_date ?? ""}
          onInput={(e) =>
            patchFilter({ start_date: (e.currentTarget as HTMLInputElement).value || null })
          }
        />
        <input
          type="date"
          class="input input-compact"
          aria-label="结束日期"
          value={filter.end_date ?? ""}
          onInput={(e) =>
            patchFilter({ end_date: (e.currentTarget as HTMLInputElement).value || null })
          }
        />
        <BoundedCategorySelect
          className="input input-compact"
          ariaLabel="按分类筛选"
          value={filter.category_id ?? ""}
          onChange={(val) => patchFilter({ category_id: val || null })}
          initialItems={categories}
          initialTotalCount={categoriesTotal}
          initialHasMore={categoriesHasMore}
          emptyOptionLabel="全部分类"
          extraOption={{ value: UNCATEGORIZED_FILTER_KEY, label: "未分类" }}
        />
        <BoundedBudgetSelect
          className="input input-compact"
          ariaLabel="按预算筛选"
          value={filter.budget_id ?? ""}
          onChange={(val) => patchFilter({ budget_id: val || null })}
          initialItems={budgets}
          initialTotalCount={budgetsTotal}
          initialHasMore={budgetsHasMore}
          includeArchived={true}
          emptyOptionLabel="全部预算"
        />
        <div class="ledger-search-wrap">
          <IconSearch className="icon-sm ledger-search-icon" />
          <input
            id="ledger-keyword-input"
            type="text"
            class="input input-compact ledger-search-input"
            placeholder="搜索备注或分类 (Ctrl+F)"
            value={keywordDraft}
            onInput={(e) => setKeywordDraft((e.currentTarget as HTMLInputElement).value)}
          />
        </div>
        <button type="submit" class="btn btn-secondary btn-sm">
          搜索
        </button>
        {hasActiveFilters && (
          <button type="button" class="btn btn-ghost btn-sm" onClick={resetFilters}>
            重置
          </button>
        )}
      </form>

      {error && <div class="alert alert-danger">{error}</div>}

      {data && dataMatchesQuery && (
        <div class="summary-strip">
          <span>
            筛选净支出：<strong class="text-expense">{formatYuan(data.totals.net_expense_cents)}</strong>
          </span>
          <span>
            筛选收入：<strong class="text-income">{formatYuan(data.totals.total_income_cents)}</strong>
          </span>
          <span>
            净额：<strong>{formatYuan(data.totals.net_cashflow_cents)}</strong>
          </span>
          <span>
            退款到账（不计收入）：<strong>{formatYuan(data.totals.period_refund_arrivals_cents)}</strong>
          </span>
        </div>
      )}

      <div class="panel">
        {!dataMatchesQuery ? (
          loading ? (
            <div class="empty-inline">正在加载流水…</div>
          ) : (
            <div class="empty-inline">
              <div class="muted-text">当前筛选结果未能加载，请重试。</div>
              <button type="button" class="btn btn-secondary btn-sm" onClick={onRetry}>
                重新加载
              </button>
            </div>
          )
        ) : data.items.length === 0 ? (
          data.total_count > 0 && data.offset > 0 ? (
            <div class="empty-inline">
              <div class="muted-text">{`当前页已超出记录范围（共 ${data.total_count} 笔）。`}</div>
              <button
                type="button"
                class="btn btn-secondary btn-sm"
                onClick={() =>
                  onPageChange(Math.floor((data.total_count - 1) / data.limit) * data.limit)
                }
              >
                返回上一页
              </button>
            </div>
          ) : (
            <div class="empty-inline">暂无符合条件的账目记录。</div>
          )
        ) : (
          <>
            <div class="tx-list">
              {data.items.map((tx) => (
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
                          {`关联预算：${tx.linked_budgets
                            .map(
                              (b) =>
                                `${b.budget_name}${b.is_deleted ? "（已失效）" : ""}(-${formatYuan(b.deducted_amount_cents)})`,
                            )
                            .join("、")}`}
                        </span>
                      )}
                      {tx.income_allocations.length > 0 && (
                        <span>
                          {`拆分：${tx.income_allocations.map((a) => `${a.target_name} ${formatYuan(a.amount_cents)}`).join("、")}`}
                        </span>
                      )}
                      {tx.kind === "expense" && tx.refunded_cents > 0 && (
                        <span class="text-income">
                          {`已退 ${formatYuan(tx.refunded_cents)}`}
                        </span>
                      )}
                    </div>
                  </div>
                  <div class="tx-right-actions">
                    <span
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
                    </span>
                    {tx.kind === "expense" && tx.refundable_cents > 0 && (
                      <button
                        type="button"
                        class="btn btn-ghost btn-sm"
                        onClick={() => onStartRefund(tx.id)}
                      >
                        退款
                      </button>
                    )}
                    <button
                      type="button"
                      class="icon-btn"
                      aria-label="编辑账目"
                      title="编辑"
                      onClick={() => onStartEdit(tx)}
                    >
                      <IconEdit className="icon-sm" />
                    </button>
                    <button
                      type="button"
                      class="icon-btn"
                      aria-label="删除账目"
                      title="移入最近删除"
                      onClick={() => onStartDelete(tx)}
                    >
                      <IconTrash className="icon-sm" />
                    </button>
                  </div>
                </div>
              ))}
            </div>

            <div class="pagination-bar">
              <span class="hint-text">
                {`共 ${data.total_count} 笔 · 当前 ${data.offset + 1}–${data.offset + data.items.length}`}
              </span>
              <div class="row-gap">
                <button
                  type="button"
                  class="btn btn-secondary btn-sm"
                  disabled={data.offset === 0}
                  onClick={() => onPageChange(Math.max(0, data.offset - data.limit))}
                >
                  上一页
                </button>
                <button
                  type="button"
                  class="btn btn-secondary btn-sm"
                  disabled={!data.has_more}
                  onClick={() => onPageChange(data.offset + data.limit)}
                >
                  下一页
                </button>
              </div>
            </div>
          </>
        )}
      </div>
    </section>
  );
}
