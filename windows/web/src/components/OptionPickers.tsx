import { useEffect, useRef, useState } from "preact/hooks";

import { ipc } from "../ipc/client";
import type { BudgetSummaryDto, CategoryItemDto, PoolSummaryDto } from "../ipc/types";
import { formatBudgetOptionLabel, formatBudgetStatusLabel, formatYuan } from "../utils/format";
import { IconCheck, IconClose } from "./SvgIcons";

export const OPTION_PAGE_SIZE = 50;

export function shouldShowOptionPager(
  totalCount: number,
  pageSize: number,
  hasMore: boolean,
  offset: number,
  keyword: string,
): boolean {
  return totalCount > pageSize || hasMore || offset > 0 || keyword.trim() !== "";
}

export function nextOptionPageOffset(
  currentOffset: number,
  limit: number,
  direction: "prev" | "next",
  hasMore: boolean,
): number {
  const safeLimit = Math.max(1, limit);
  if (direction === "prev") {
    return Math.max(0, currentOffset - safeLimit);
  }
  return hasMore ? currentOffset + safeLimit : currentOffset;
}

export function mergePinnedCategories(
  pageItems: CategoryItemDto[],
  selectedItems: CategoryItemDto[],
): CategoryItemDto[] {
  const seen = new Set(pageItems.map((c) => c.id));
  const out = [...pageItems];
  for (const item of selectedItems) {
    if (!seen.has(item.id)) {
      seen.add(item.id);
      out.push(item);
    }
  }
  return out;
}

export function mergePinnedBudgets(
  pageItems: BudgetSummaryDto[],
  selectedItems: BudgetSummaryDto[],
): BudgetSummaryDto[] {
  const seen = new Set(pageItems.map((b) => b.id));
  const out = [...pageItems];
  for (const item of selectedItems) {
    if (!seen.has(item.id)) {
      seen.add(item.id);
      out.push(item);
    }
  }
  return out;
}

/**
 * F07: Computes visible budget options for a single income split row without monotonically
 * accumulating prior search results into `meta.budgets`.
 */
export function buildIncomeSplitRowBudgets(params: {
  baseBudgets: BudgetSummaryDto[];
  searchPageBudgets: BudgetSummaryDto[] | null;
  knownBudgetsByPoolId: ReadonlyMap<string, BudgetSummaryDto>;
  rowTargetPoolId: string;
  savingsPoolId: string;
  unallocatedPoolId: string;
  includeArchivedForSelected?: boolean;
}): BudgetSummaryDto[] {
  const {
    baseBudgets,
    searchPageBudgets,
    knownBudgetsByPoolId,
    rowTargetPoolId,
    savingsPoolId,
    unallocatedPoolId,
    includeArchivedForSelected = false,
  } = params;
  const source = searchPageBudgets !== null ? searchPageBudgets : baseBudgets;
  const visible = source.filter((b) => b.status !== "archived");
  if (
    !rowTargetPoolId ||
    rowTargetPoolId === savingsPoolId ||
    rowTargetPoolId === unallocatedPoolId ||
    visible.some((b) => b.pool_id === rowTargetPoolId)
  ) {
    return visible;
  }
  const retained =
    knownBudgetsByPoolId.get(rowTargetPoolId) ??
    baseBudgets.find((b) => b.pool_id === rowTargetPoolId);
  if (retained && (includeArchivedForSelected || retained.status !== "archived")) {
    return [...visible, retained];
  }
  return visible;
}

/**
 * F08: Keeps singleton pools (`储蓄资金池`, `未分配资金池`) pinned at the top of transfer
 * selectors regardless of search keyword or page offset, while retaining any off-page selection.
 */
export function buildBoundedPoolSelectOptions(params: {
  singletonPools: PoolSummaryDto[];
  pageItems: PoolSummaryDto[];
  selectedPool: PoolSummaryDto | null;
  includeArchived?: boolean;
}): PoolSummaryDto[] {
  const { singletonPools, pageItems, selectedPool, includeArchived = false } = params;
  const seen = new Set<string>();
  const out: PoolSummaryDto[] = [];
  for (const p of singletonPools) {
    if (!seen.has(p.id)) {
      seen.add(p.id);
      out.push(p);
    }
  }
  for (const p of pageItems) {
    if (!includeArchived && p.is_archived) continue;
    if (!seen.has(p.id)) {
      seen.add(p.id);
      out.push(p);
    }
  }
  if (selectedPool && !seen.has(selectedPool.id) && (includeArchived || !selectedPool.is_archived)) {
    out.push(selectedPool);
  }
  return out;
}

interface BoundedCategorySelectProps {
  id?: string;
  className?: string;
  ariaLabel?: string;
  value: string;
  onChange: (value: string) => void;
  onSelectItem?: (item: CategoryItemDto | null) => void;
  initialItems: CategoryItemDto[];
  initialTotalCount: number;
  initialHasMore: boolean;
  emptyOptionLabel: string;
  extraOption?: { value: string; label: string };
  invalidOption?: { value: string; label: string };
  disabled?: boolean;
  pageSize?: number;
}

export function BoundedCategorySelect({
  id,
  className = "input",
  ariaLabel,
  value,
  onChange,
  onSelectItem,
  initialItems,
  initialTotalCount,
  initialHasMore,
  emptyOptionLabel,
  extraOption,
  invalidOption,
  disabled = false,
  pageSize = OPTION_PAGE_SIZE,
}: BoundedCategorySelectProps) {
  const [items, setItems] = useState<CategoryItemDto[]>(initialItems);
  const [totalCount, setTotalCount] = useState(initialTotalCount);
  const [hasMore, setHasMore] = useState(initialHasMore);
  const [offset, setOffset] = useState(0);
  const [keyword, setKeyword] = useState("");
  const [loading, setLoading] = useState(false);
  const seqRef = useRef(0);
  const hydratedRef = useRef<Set<string>>(new Set());

  useEffect(() => {
    if (offset === 0 && keyword.trim() === "") {
      setItems(initialItems);
      setTotalCount(initialTotalCount);
      setHasMore(initialHasMore);
    }
  }, [initialItems, initialTotalCount, initialHasMore]);

  useEffect(() => {
    if (
      !initialHasMore ||
      !value ||
      value === extraOption?.value ||
      value === invalidOption?.value ||
      items.some((c) => c.id === value) ||
      hydratedRef.current.has(value)
    ) {
      return;
    }
    hydratedRef.current.add(value);
    void fetchPage(keyword, offset);
  }, [value, initialHasMore]);

  async function fetchPage(nextKw: string, nextOffset: number): Promise<void> {
    const seq = seqRef.current + 1;
    seqRef.current = seq;
    setLoading(true);
    try {
      const sel = value && value !== extraOption?.value && value !== invalidOption?.value ? [value] : [];
      const res = await ipc.getCategoryOptions(
        nextKw.trim() || null,
        pageSize,
        nextOffset,
        sel,
      );
      if (seqRef.current !== seq) return;
      setItems(mergePinnedCategories(res.items, res.selected_items ?? []));
      setTotalCount(res.total_count);
      setHasMore(res.has_more);
      setOffset(res.offset);
    } catch {
      // Keep current options on transient search error.
    } finally {
      if (seqRef.current === seq) setLoading(false);
    }
  }

  const showPager = shouldShowOptionPager(
    totalCount,
    pageSize,
    hasMore,
    offset,
    keyword,
  );

  return (
    <div class="option-picker-stack">
      <select
        id={id}
        class={className}
        aria-label={ariaLabel}
        value={value}
        disabled={disabled}
        onChange={(e) => {
          const nextVal = (e.currentTarget as HTMLSelectElement).value;
          if (onSelectItem) {
            onSelectItem(items.find((c) => c.id === nextVal) ?? null);
          }
          onChange(nextVal);
        }}
      >
        {invalidOption && (
          <option value={invalidOption.value} disabled>
            {invalidOption.label}
          </option>
        )}
        <option value="">{emptyOptionLabel}</option>
        {extraOption && <option value={extraOption.value}>{extraOption.label}</option>}
        {items.map((c) => (
          <option key={c.id} value={c.id}>
            {c.name}
          </option>
        ))}
      </select>
      {showPager && (
        <div class="option-picker-bar">
          <input
            type="text"
            class="input input-compact option-picker-search"
            aria-label="筛选分类选项"
            placeholder={`搜索分类 (${totalCount})`}
            value={keyword}
            disabled={disabled}
            onInput={(e) => {
              const v = (e.currentTarget as HTMLInputElement).value;
              setKeyword(v);
              void fetchPage(v, 0);
            }}
          />
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            disabled={disabled || loading || offset === 0}
            onClick={() => void fetchPage(keyword, nextOptionPageOffset(offset, pageSize, "prev", hasMore))}
          >
            ‹
          </button>
          <span class="hint-text">{`${Math.floor(offset / pageSize) + 1}/${Math.max(1, Math.ceil(totalCount / pageSize))}`}</span>
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            disabled={disabled || loading || !hasMore}
            onClick={() => void fetchPage(keyword, nextOptionPageOffset(offset, pageSize, "next", hasMore))}
          >
            ›
          </button>
        </div>
      )}
    </div>
  );
}

interface BoundedBudgetSelectProps {
  id?: string;
  className?: string;
  ariaLabel?: string;
  value: string;
  onChange: (value: string) => void;
  initialItems: BudgetSummaryDto[];
  initialTotalCount: number;
  initialHasMore: boolean;
  includeArchived?: boolean;
  emptyOptionLabel: string;
  disabled?: boolean;
  pageSize?: number;
}

export function BoundedBudgetSelect({
  id,
  className = "input",
  ariaLabel,
  value,
  onChange,
  initialItems,
  initialTotalCount,
  initialHasMore,
  includeArchived = true,
  emptyOptionLabel,
  disabled = false,
  pageSize = OPTION_PAGE_SIZE,
}: BoundedBudgetSelectProps) {
  const [items, setItems] = useState<BudgetSummaryDto[]>(initialItems);
  const [totalCount, setTotalCount] = useState(initialTotalCount);
  const [hasMore, setHasMore] = useState(initialHasMore);
  const [offset, setOffset] = useState(0);
  const [keyword, setKeyword] = useState("");
  const [loading, setLoading] = useState(false);
  const seqRef = useRef(0);
  const hydratedRef = useRef<Set<string>>(new Set());

  useEffect(() => {
    if (offset === 0 && keyword.trim() === "") {
      setItems(initialItems);
      setTotalCount(initialTotalCount);
      setHasMore(initialHasMore);
    }
  }, [initialItems, initialTotalCount, initialHasMore]);

  useEffect(() => {
    if (
      !initialHasMore ||
      !value ||
      items.some((b) => b.id === value) ||
      hydratedRef.current.has(value)
    ) {
      return;
    }
    hydratedRef.current.add(value);
    void fetchPage(keyword, offset);
  }, [value, initialHasMore]);

  async function fetchPage(nextKw: string, nextOffset: number): Promise<void> {
    const seq = seqRef.current + 1;
    seqRef.current = seq;
    setLoading(true);
    try {
      const res = await ipc.getBudgetOptions(
        nextKw.trim() || null,
        includeArchived,
        pageSize,
        nextOffset,
        value ? [value] : [],
        [],
      );
      if (seqRef.current !== seq) return;
      setItems(mergePinnedBudgets(res.items, res.selected_items ?? []));
      setTotalCount(res.total_count);
      setHasMore(res.has_more);
      setOffset(res.offset);
    } catch {
      // Keep current options on transient search error.
    } finally {
      if (seqRef.current === seq) setLoading(false);
    }
  }

  const showPager = shouldShowOptionPager(
    totalCount,
    pageSize,
    hasMore,
    offset,
    keyword,
  );

  return (
    <div class="option-picker-stack">
      <select
        id={id}
        class={className}
        aria-label={ariaLabel}
        value={value}
        disabled={disabled}
        onChange={(e) => onChange((e.currentTarget as HTMLSelectElement).value)}
      >
        <option value="">{emptyOptionLabel}</option>
        {items.map((b) => (
          <option key={b.id} value={b.id}>
            {formatBudgetOptionLabel(b, items)}
          </option>
        ))}
      </select>
      {showPager && (
        <div class="option-picker-bar">
          <input
            type="text"
            class="input input-compact option-picker-search"
            aria-label="筛选预算选项"
            placeholder={`搜索预算 (${totalCount})`}
            value={keyword}
            disabled={disabled}
            onInput={(e) => {
              const v = (e.currentTarget as HTMLInputElement).value;
              setKeyword(v);
              void fetchPage(v, 0);
            }}
          />
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            disabled={disabled || loading || offset === 0}
            onClick={() => void fetchPage(keyword, nextOptionPageOffset(offset, pageSize, "prev", hasMore))}
          >
            ‹
          </button>
          <span class="hint-text">{`${Math.floor(offset / pageSize) + 1}/${Math.max(1, Math.ceil(totalCount / pageSize))}`}</span>
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            disabled={disabled || loading || !hasMore}
            onClick={() => void fetchPage(keyword, nextOptionPageOffset(offset, pageSize, "next", hasMore))}
          >
            ›
          </button>
        </div>
      )}
    </div>
  );
}

interface BoundedBudgetMultiSelectProps {
  ariaLabel: string;
  selectedBudgetIds: string[];
  onToggle: (budgetId: string) => void;
  onKnownBudgetsChange?: (budgets: BudgetSummaryDto[]) => void;
  initialItems: BudgetSummaryDto[];
  initialTotalCount: number;
  initialHasMore: boolean;
  includeArchived?: boolean;
  disabled?: boolean;
  pageSize?: number;
  getCardState?: (
    budget: BudgetSummaryDto,
    checked: boolean,
  ) => { disabled: boolean; metaSuffix: string };
}

export function BoundedBudgetMultiSelect({
  ariaLabel,
  selectedBudgetIds,
  onToggle,
  onKnownBudgetsChange,
  initialItems,
  initialTotalCount,
  initialHasMore,
  includeArchived = true,
  disabled = false,
  pageSize = OPTION_PAGE_SIZE,
  getCardState,
}: BoundedBudgetMultiSelectProps) {
  const [pageItems, setPageItems] = useState<BudgetSummaryDto[]>(initialItems);
  const [knownMap, setKnownMap] = useState<Map<string, BudgetSummaryDto>>(
    () => new Map(initialItems.map((b) => [b.id, b])),
  );
  const [totalCount, setTotalCount] = useState(initialTotalCount);
  const [hasMore, setHasMore] = useState(initialHasMore);
  const [offset, setOffset] = useState(0);
  const [keyword, setKeyword] = useState("");
  const [loading, setLoading] = useState(false);
  const seqRef = useRef(0);
  const hydratedKeyRef = useRef("");

  useEffect(() => {
    setKnownMap((prev) => {
      const next = new Map(prev);
      for (const b of initialItems) next.set(b.id, b);
      return next;
    });
    if (offset === 0 && keyword.trim() === "") {
      setPageItems(initialItems);
      setTotalCount(initialTotalCount);
      setHasMore(initialHasMore);
    }
  }, [initialItems, initialTotalCount, initialHasMore]);

  useEffect(() => {
    if (!initialHasMore || selectedBudgetIds.length === 0) return;
    const missing = selectedBudgetIds.filter((id) => !knownMap.has(id));
    if (missing.length === 0) return;
    const key = missing.join(",");
    if (hydratedKeyRef.current === key) return;
    hydratedKeyRef.current = key;
    void fetchPage(keyword, offset);
  }, [selectedBudgetIds.join(","), initialHasMore]);

  async function fetchPage(nextKw: string, nextOffset: number): Promise<void> {
    const seq = seqRef.current + 1;
    seqRef.current = seq;
    setLoading(true);
    try {
      const res = await ipc.getBudgetOptions(
        nextKw.trim() || null,
        includeArchived,
        pageSize,
        nextOffset,
        selectedBudgetIds,
        [],
      );
      if (seqRef.current !== seq) return;
      setPageItems(res.items);
      const selectedItems = res.selected_items ?? [];
      setKnownMap((prev) => {
        const next = new Map(prev);
        for (const b of res.items) next.set(b.id, b);
        for (const b of selectedItems) next.set(b.id, b);
        return next;
      });
      onKnownBudgetsChange?.([...res.items, ...selectedItems]);
      setTotalCount(res.total_count);
      setHasMore(res.has_more);
      setOffset(res.offset);
    } catch {
      // Keep current page on transient search error.
    } finally {
      if (seqRef.current === seq) setLoading(false);
    }
  }

  const showPager = shouldShowOptionPager(
    totalCount,
    pageSize,
    hasMore,
    offset,
    keyword,
  );
  const pageIdSet = new Set(pageItems.map((b) => b.id));
  const offPageSelectedIds = selectedBudgetIds.filter((id) => !pageIdSet.has(id));

  return (
    <div class="option-picker-stack">
      {showPager && (
        <div class="option-picker-bar">
          <input
            type="text"
            class="input input-compact option-picker-search"
            aria-label="搜索关联预算"
            placeholder={`搜索预算（共 ${totalCount} 个）`}
            value={keyword}
            disabled={disabled}
            onInput={(e) => {
              const v = (e.currentTarget as HTMLInputElement).value;
              setKeyword(v);
              void fetchPage(v, 0);
            }}
          />
          <button
            type="button"
            class="btn btn-secondary btn-sm"
            disabled={disabled || loading || offset === 0}
            onClick={() => void fetchPage(keyword, nextOptionPageOffset(offset, pageSize, "prev", hasMore))}
          >
            上一页
          </button>
          <span class="hint-text">{`${Math.floor(offset / pageSize) + 1}/${Math.max(1, Math.ceil(totalCount / pageSize))}`}</span>
          <button
            type="button"
            class="btn btn-secondary btn-sm"
            disabled={disabled || loading || !hasMore}
            onClick={() => void fetchPage(keyword, nextOptionPageOffset(offset, pageSize, "next", hasMore))}
          >
            下一页
          </button>
        </div>
      )}
      {offPageSelectedIds.length > 0 && (
        <div class="option-selected-chips" aria-label="已选的其他页预算">
          {offPageSelectedIds.map((bid) => {
            const known = knownMap.get(bid);
            return (
              <span key={bid} class="option-chip">
                <span>{known ? known.name : bid}</span>
                <button
                  type="button"
                  class="icon-btn"
                  aria-label={`取消关联 ${known ? known.name : bid}`}
                  disabled={disabled}
                  onClick={() => onToggle(bid)}
                >
                  <IconClose className="icon-sm" />
                </button>
              </span>
            );
          })}
        </div>
      )}
      <div class="budget-select-grid" role="group" aria-label={ariaLabel}>
        {pageItems.map((budget) => {
          const checked = selectedBudgetIds.includes(budget.id);
          const state = getCardState
            ? getCardState(budget, checked)
            : { disabled: false, metaSuffix: "" };
          return (
            <button
              key={budget.id}
              type="button"
              role="checkbox"
              aria-checked={checked}
              disabled={disabled || state.disabled}
              class={
                checked
                  ? "budget-check-card budget-check-card-selected"
                  : "budget-check-card"
              }
              onClick={() => {
                onKnownBudgetsChange?.([budget]);
                onToggle(budget.id);
              }}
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
                  {`${budget.start_date}~${budget.end_date} · ${formatBudgetStatusLabel(budget.status)} · 余额 ${formatYuan(budget.balance_cents)}${state.metaSuffix}`}
                </span>
              </span>
            </button>
          );
        })}
      </div>
    </div>
  );
}

interface BoundedIncomeBudgetToolbarProps {
  totalCount: number;
  hasMore: boolean;
  includeArchived?: boolean;
  selectedPoolIds: string[];
  disabled?: boolean;
  pageSize?: number;
  onLoaded: (
    pageItems: BudgetSummaryDto[],
    selectedItems: BudgetSummaryDto[],
    totalCount: number,
    hasMore: boolean,
  ) => void;
}

export function BoundedIncomeBudgetToolbar({
  totalCount,
  hasMore,
  includeArchived = false,
  selectedPoolIds,
  disabled = false,
  pageSize = OPTION_PAGE_SIZE,
  onLoaded,
}: BoundedIncomeBudgetToolbarProps) {
  const [keyword, setKeyword] = useState("");
  const [offset, setOffset] = useState(0);
  const [curTotal, setCurTotal] = useState(totalCount);
  const [curHasMore, setCurHasMore] = useState(hasMore);
  const [loading, setLoading] = useState(false);
  const seqRef = useRef(0);

  useEffect(() => {
    if (offset === 0 && keyword.trim() === "") {
      setCurTotal(totalCount);
      setCurHasMore(hasMore);
    }
  }, [totalCount, hasMore]);

  if (!shouldShowOptionPager(curTotal, pageSize, curHasMore, offset, keyword)) {
    return null;
  }

  async function fetchPage(nextKw: string, nextOffset: number): Promise<void> {
    const seq = seqRef.current + 1;
    seqRef.current = seq;
    setLoading(true);
    try {
      const res = await ipc.getBudgetOptions(
        nextKw.trim() || null,
        includeArchived,
        pageSize,
        nextOffset,
        [],
        selectedPoolIds,
      );
      if (seqRef.current !== seq) return;
      setCurTotal(res.total_count);
      setCurHasMore(res.has_more);
      setOffset(res.offset);
      onLoaded(res.items, res.selected_items ?? [], res.total_count, res.has_more);
    } catch {
      // Keep current split targets on transient search error.
    } finally {
      if (seqRef.current === seq) setLoading(false);
    }
  }

  return (
    <div class="option-picker-bar">
      <input
        type="text"
        class="input input-compact option-picker-search"
        aria-label="搜索收入分配预算"
        placeholder={`搜索目标预算 (${curTotal})`}
        value={keyword}
        disabled={disabled}
        onInput={(e) => {
          const v = (e.currentTarget as HTMLInputElement).value;
          setKeyword(v);
          void fetchPage(v, 0);
        }}
      />
      <button
        type="button"
        class="btn btn-secondary btn-sm"
        disabled={disabled || loading || offset === 0}
        onClick={() => void fetchPage(keyword, nextOptionPageOffset(offset, pageSize, "prev", curHasMore))}
      >
        上一页
      </button>
      <span class="hint-text">{`${Math.floor(offset / pageSize) + 1}/${Math.max(1, Math.ceil(curTotal / pageSize))}`}</span>
      <button
        type="button"
        class="btn btn-secondary btn-sm"
        disabled={disabled || loading || !curHasMore}
        onClick={() => void fetchPage(keyword, nextOptionPageOffset(offset, pageSize, "next", curHasMore))}
      >
        下一页
      </button>
    </div>
  );
}

interface BoundedPoolSelectProps {
  id?: string;
  className?: string;
  ariaLabel: string;
  value: string;
  onChange: (value: string) => void;
  onSelectPool?: (pool: PoolSummaryDto | null) => void;
  singletonPools: PoolSummaryDto[];
  initialItems: PoolSummaryDto[];
  initialTotalCount: number;
  initialHasMore: boolean;
  includeArchived?: boolean;
  formatOptionLabel: (pool: PoolSummaryDto) => string;
  disabled?: boolean;
  pageSize?: number;
  refreshRevision?: number;
}

export function BoundedPoolSelect({
  id,
  className = "input",
  ariaLabel,
  value,
  onChange,
  onSelectPool,
  singletonPools,
  initialItems,
  initialTotalCount,
  initialHasMore,
  includeArchived = false,
  formatOptionLabel,
  disabled = false,
  pageSize = OPTION_PAGE_SIZE,
  refreshRevision = 0,
}: BoundedPoolSelectProps) {
  const [pageItems, setPageItems] = useState<PoolSummaryDto[]>(initialItems);
  const [selectedPool, setSelectedPool] = useState<PoolSummaryDto | null>(null);
  const [totalCount, setTotalCount] = useState(initialTotalCount);
  const [hasMore, setHasMore] = useState(initialHasMore);
  const [offset, setOffset] = useState(0);
  const [keyword, setKeyword] = useState("");
  const [loading, setLoading] = useState(false);
  const seqRef = useRef(0);
  const hydratedKeyRef = useRef("");

  useEffect(() => {
    if (offset === 0 && keyword.trim() === "") {
      setPageItems(initialItems);
      setTotalCount(initialTotalCount);
      setHasMore(initialHasMore);
    }
    const foundSingleton = singletonPools.find((p) => p.id === value);
    if (foundSingleton) {
      setSelectedPool(foundSingleton);
      onSelectPool?.(foundSingleton);
    }
  }, [initialItems, initialTotalCount, initialHasMore, singletonPools, refreshRevision]);

  useEffect(() => {
    if (!value) {
      setSelectedPool(null);
      return;
    }
    const isFreshHome = keyword.trim() === "" && offset === 0;
    const fromSingleton = singletonPools.find((p) => p.id === value);
    const fromInitial = isFreshHome ? initialItems.find((p) => p.id === value) : undefined;
    const fromLocal = fromSingleton ?? fromInitial ?? pageItems.find((p) => p.id === value);
    if (fromLocal) {
      setSelectedPool(fromLocal);
      onSelectPool?.(fromLocal);
    }
    if (isFreshHome && (fromSingleton || fromInitial || !initialHasMore)) return;
    const key = `${value}:${refreshRevision}`;
    if (hydratedKeyRef.current === key) return;
    hydratedKeyRef.current = key;
    void fetchPage(keyword, offset);
  }, [value, refreshRevision, initialHasMore]);

  async function fetchPage(nextKw: string, nextOffset: number): Promise<void> {
    const seq = seqRef.current + 1;
    seqRef.current = seq;
    setLoading(true);
    try {
      const res = await ipc.getPoolOptions(
        nextKw.trim() || null,
        includeArchived,
        pageSize,
        nextOffset,
        value ? [value] : [],
      );
      if (seqRef.current !== seq) return;
      setPageItems(res.items);
      const sel = (res.selected_items ?? []).find((p) => p.id === value) ?? null;
      if (sel) {
        setSelectedPool(sel);
        onSelectPool?.(sel);
      }
      setTotalCount(res.total_count);
      setHasMore(res.has_more);
      setOffset(res.offset);
    } catch {
      // Keep current options on transient search error.
    } finally {
      if (seqRef.current === seq) setLoading(false);
    }
  }

  const options = buildBoundedPoolSelectOptions({
    singletonPools,
    pageItems,
    selectedPool,
    includeArchived,
  });
  const showPager = shouldShowOptionPager(
    totalCount,
    pageSize,
    hasMore,
    offset,
    keyword,
  );

  return (
    <div class="option-picker-stack">
      <select
        id={id}
        class={className}
        aria-label={ariaLabel}
        value={value}
        disabled={disabled}
        onChange={(e) => {
          const nextVal = (e.currentTarget as HTMLSelectElement).value;
          const picked = options.find((p) => p.id === nextVal) ?? null;
          setSelectedPool(picked);
          onSelectPool?.(picked);
          onChange(nextVal);
        }}
      >
        {options.map((pool) => (
          <option key={pool.id} value={pool.id}>
            {formatOptionLabel(pool)}
          </option>
        ))}
      </select>
      {showPager && (
        <div class="option-picker-bar">
          <input
            type="text"
            class="input input-compact option-picker-search"
            aria-label={`搜索${ariaLabel}`}
            placeholder={`搜索资金池 (${totalCount})`}
            value={keyword}
            disabled={disabled}
            onInput={(e) => {
              const v = (e.currentTarget as HTMLInputElement).value;
              setKeyword(v);
              void fetchPage(v, 0);
            }}
          />
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            disabled={disabled || loading || offset === 0}
            onClick={() => void fetchPage(keyword, nextOptionPageOffset(offset, pageSize, "prev", hasMore))}
          >
            ‹
          </button>
          <span class="hint-text">{`${Math.floor(offset / pageSize) + 1}/${Math.max(1, Math.ceil(totalCount / pageSize))}`}</span>
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            disabled={disabled || loading || !hasMore}
            onClick={() => void fetchPage(keyword, nextOptionPageOffset(offset, pageSize, "next", hasMore))}
          >
            ›
          </button>
        </div>
      )}
    </div>
  );
}
