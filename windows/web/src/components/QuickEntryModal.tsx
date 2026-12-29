import { useEffect, useRef, useState } from "preact/hooks";

import { formatIpcError, ipc } from "../ipc/client";
import type {
  BudgetSummaryDto,
  CategoryItemDto,
  ExpenseRequest,
  InteractiveSaveOutcomeDto,
  MutationImpactPreviewDto,
  PreparedMutationDto,
  QuickEntryMetaView,
  TransactionKind,
} from "../ipc/types";
import {
  formatBudgetOptionLabel,
  formatPlainYuan,
  formatYuan,
  generateIdempotencyKey,
  parsePositiveYuanToCents,
} from "../utils/format";
import { useEscapeLayer } from "../utils/escStack";
import {
  buildQuickEntrySignature,
  canonicalizePoolReplacements,
  commitConfirmedWithRetry,
  RetryIntentCache,
  submitSingleStepWithRetry,
  submitWithPreviewAndSingleStepRetry,
} from "../utils/retryIntent";
import {
  BoundedBudgetMultiSelect,
  BoundedCategorySelect,
  BoundedIncomeBudgetToolbar,
  buildIncomeSplitRowBudgets,
  mergePinnedBudgets,
  mergePinnedCategories,
} from "./OptionPickers";
import { OverdraftConfirmDialog } from "./OverdraftConfirmDialog";
import {
  isRecoverySelectionSatisfied,
  type PoolLotSelections,
  ReplacementSelectorPanel,
  toPoolReplacementsRequests,
} from "./ReplacementSelectorPanel";
import { IconClose, IconPlus, IconWarning } from "./SvgIcons";

interface QuickEntryModalProps {
  defaultDate: string;
  initialTab?: TransactionKind;
  initialRefundExpenseId?: string | null;
  standalone?: boolean;
  syncTrigger?: number;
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

export interface QuickEntrySplitDraft {
  id: string;
  targetPoolId: string;
  amountYuan: string;
}

export interface QuickEntryDraftState {
  accountingDate: string;
  dateTouched: boolean;
  categoryId: string;
  selectedBudgetIds: string[];
  splits: QuickEntrySplitDraft[];
  refundExpenseId: string;
  initialRefundExpenseId: string | null;
}

export interface QuickEntryMetaRequestSnapshot {
  categoryId: string;
  selectedBudgetIds: string[];
  splitPoolIds: string[];
  refundExpenseId: string;
}

export interface ReconciledQuickEntryDraft {
  accountingDate: string;
  categoryId: string;
  selectedBudgetIds: string[];
  splits: QuickEntrySplitDraft[];
  refundExpenseId: string;
  invalidCategory: boolean;
  removedBudgetIds: string[];
  invalidSplitRowIds: string[];
  invalidRefundExpense: boolean;
}

/**
 * Checks whether an expense touches any archived budget, including off-page budgets cached in
 * `knownBudgetsById` (F06).
 */
export function expenseTouchesArchivedBudget(
  selectedBudgetIds: string[],
  metaBudgets: BudgetSummaryDto[],
  knownBudgetsById?: ReadonlyMap<string, BudgetSummaryDto>,
): boolean {
  for (const bid of selectedBudgetIds) {
    const budget = metaBudgets.find((x) => x.id === bid) ?? knownBudgetsById?.get(bid);
    if (budget && budget.status === "archived") {
      return true;
    }
  }
  return false;
}

function errorCodeOf(err: unknown): string {
  if (err && typeof err === "object" && "code" in err) {
    return String((err as { code: unknown }).code);
  }
  return "";
}

export interface SubmitQuickEntryExpenseWithFallbackOptions {
  cache: RetryIntentCache;
  expReq: ExpenseRequest;
  touchesArchived: boolean;
  makeExpenseKey: () => string;
  makeRetroKey: () => string;
  saveExpense: (
    req: ExpenseRequest,
    idempotencyKey: string,
  ) => Promise<InteractiveSaveOutcomeDto>;
  previewRetroactive: (req: ExpenseRequest) => Promise<MutationImpactPreviewDto>;
  saveExpenseRetroactive: (
    req: {
      expense: ExpenseRequest;
      replacement_selections: [];
      expected_revision: number | null;
    },
    idempotencyKey: string,
  ) => Promise<InteractiveSaveOutcomeDto>;
  commit: (dto: PreparedMutationDto, idempotencyKey: string, confirmed: boolean) => Promise<void>;
  onInteractivePreview: (preview: MutationImpactPreviewDto) => void;
  onNeedsConfirmation: (dto: PreparedMutationDto, idempotencyKey: string) => void;
}

/**
 * F06 + H5 + H1: Submits a quick-entry expense via the single-snapshot path when possible,
 * routing directly to retroactive preview for known archived budgets and automatically falling
 * back to `previewRetroactive` if the backend returns `REPLACEMENT_SELECTION_REQUIRED`
 * (e.g., off-page archived budget or midnight rollover).
 */
export async function submitQuickEntryExpenseWithFallback(
  opts: SubmitQuickEntryExpenseWithFallbackOptions,
): Promise<"committed" | "needs_confirmation" | "needs_preview"> {
  const signature = buildQuickEntrySignature({
    tab: "expense",
    expReq: opts.expReq,
    repls: [],
  });

  const runRetroactivePath = async (): Promise<
    "committed" | "needs_confirmation" | "needs_preview"
  > => {
    try {
      return await submitWithPreviewAndSingleStepRetry({
        cache: opts.cache,
        signature,
        makeIdempotencyKey: opts.makeRetroKey,
        preview: () => opts.previewRetroactive(opts.expReq),
        revisionOf: (prev) => prev.revision,
        needsInteractivePreview: (prev) =>
          !prev.is_feasible || prev.requires_replacement_selection,
        onInteractivePreview: opts.onInteractivePreview,
        execute: (key, expectedRevision) =>
          opts.saveExpenseRetroactive(
            {
              expense: opts.expReq,
              replacement_selections: [],
              expected_revision: expectedRevision,
            },
            key,
          ),
        commit: opts.commit,
        allowAutoReprepareOnStale: true,
        onNeedsConfirmation: opts.onNeedsConfirmation,
      });
    } catch (err) {
      if (errorCodeOf(err) === "REPLACEMENT_SELECTION_REQUIRED") {
        const refreshed = await opts.previewRetroactive(opts.expReq);
        opts.onInteractivePreview(refreshed);
        return "needs_preview";
      }
      throw err;
    }
  };

  if (opts.touchesArchived) {
    return runRetroactivePath();
  }

  try {
    return await submitSingleStepWithRetry({
      cache: opts.cache,
      signature,
      makeIdempotencyKey: opts.makeExpenseKey,
      execute: (key) => opts.saveExpense(opts.expReq, key),
      commit: opts.commit,
      allowAutoReprepareOnStale: true,
      onNeedsConfirmation: opts.onNeedsConfirmation,
    });
  } catch (err) {
    if (errorCodeOf(err) === "REPLACEMENT_SELECTION_REQUIRED") {
      return runRetroactivePath();
    }
    throw err;
  }
}

/**
 * N5 + F05 + X2: Reconciles a live quick-entry draft against refreshed metadata from another window.
 * Never wipes user inputs, never silently switches a missing selected target (expense,
 * category, or income split pool) to another entry, and only treats an ID as deleted/invalid
 * when it was actually included in the in-flight request snapshot and confirmed missing.
 */
export function reconcileQuickEntryDraftWithMeta(
  draft: QuickEntryDraftState,
  nextMeta: QuickEntryMetaView,
  requested?: QuickEntryMetaRequestSnapshot,
): ReconciledQuickEntryDraft {
  const accountingDate = resolveQuickEntryDate(
    draft.accountingDate,
    nextMeta.today,
    draft.dateTouched,
  );

  const returnedCategoryIds = new Set(nextMeta.categories.map((c) => c.id));
  const hasExplicitMissingCats = Array.isArray(nextMeta.missing_selected_category_ids);
  const explicitMissingCats = new Set(nextMeta.missing_selected_category_ids ?? []);
  const invalidCategory =
    draft.categoryId !== "" &&
    !returnedCategoryIds.has(draft.categoryId) &&
    (hasExplicitMissingCats
      ? explicitMissingCats.has(draft.categoryId) &&
        (!requested || requested.categoryId === draft.categoryId)
      : !nextMeta.selected_ids_truncated &&
        (!requested || requested.categoryId === draft.categoryId));

  const returnedBudgetIds = new Set(nextMeta.budgets.map((b) => b.id));
  const hasExplicitMissingBudgets = Array.isArray(nextMeta.missing_selected_budget_ids);
  const explicitMissingBudgets = new Set(nextMeta.missing_selected_budget_ids ?? []);
  const requestedBudgetSet = requested ? new Set(requested.selectedBudgetIds) : null;
  const selectedBudgetIds: string[] = [];
  const removedBudgetIds: string[] = [];
  for (const bid of draft.selectedBudgetIds) {
    const shouldRemove =
      !returnedBudgetIds.has(bid) &&
      (hasExplicitMissingBudgets
        ? explicitMissingBudgets.has(bid) &&
          (!requestedBudgetSet || requestedBudgetSet.has(bid))
        : !nextMeta.selected_ids_truncated &&
          (!requestedBudgetSet || requestedBudgetSet.has(bid)));
    if (shouldRemove) {
      removedBudgetIds.push(bid);
    } else {
      selectedBudgetIds.push(bid);
    }
  }

  const validActivePoolIds = new Set<string>([
    nextMeta.savings_pool_id,
    nextMeta.unallocated_pool_id,
    ...nextMeta.budgets.filter((b) => b.status !== "archived").map((b) => b.pool_id),
  ]);
  const archivedPoolIds = new Set<string>(
    nextMeta.budgets.filter((b) => b.status === "archived").map((b) => b.pool_id),
  );
  const hasExplicitMissingPools = Array.isArray(nextMeta.missing_selected_pool_ids);
  const explicitMissingPools = new Set(nextMeta.missing_selected_pool_ids ?? []);
  const requestedPoolSet = requested ? new Set(requested.splitPoolIds) : null;
  const splits =
    draft.splits.length > 0
      ? draft.splits
      : [
          {
            id: "split-1",
            targetPoolId: nextMeta.savings_pool_id,
            amountYuan: "",
          },
        ];
  const invalidSplitRowIds = splits
    .filter((row) => {
      if (validActivePoolIds.has(row.targetPoolId)) {
        return false;
      }
      if (archivedPoolIds.has(row.targetPoolId)) {
        return true;
      }
      return hasExplicitMissingPools
        ? explicitMissingPools.has(row.targetPoolId) &&
            (!requestedPoolSet || requestedPoolSet.has(row.targetPoolId))
        : !nextMeta.selected_ids_truncated &&
            (!requestedPoolSet || requestedPoolSet.has(row.targetPoolId));
    })
    .map((row) => row.id);

  let refundExpenseId = draft.refundExpenseId;
  if (draft.initialRefundExpenseId && refundExpenseId === "") {
    refundExpenseId = draft.initialRefundExpenseId;
  } else if (refundExpenseId === "" && nextMeta.refundable_expenses.length > 0) {
    refundExpenseId = nextMeta.refundable_expenses[0].id;
  }
  const invalidRefundExpense =
    refundExpenseId !== "" &&
    !nextMeta.refundable_expenses.some((exp) => exp.id === refundExpenseId);

  return {
    accountingDate,
    categoryId: draft.categoryId,
    selectedBudgetIds,
    splits,
    refundExpenseId,
    invalidCategory,
    removedBudgetIds,
    invalidSplitRowIds,
    invalidRefundExpense,
  };
}

/**
 * Centralized guard ensuring incomplete metadata or invalid selections can never submit.
 */
export function canSubmitQuickEntry(
  tab: TransactionKind,
  hasMeta: boolean,
  loadingMeta: boolean,
  submitting: boolean,
  hasSelectedRefundExpense: boolean,
  hasInvalidCategory = false,
  hasInvalidIncomeTarget = false,
): boolean {
  if (!hasMeta || loadingMeta || submitting) {
    return false;
  }
  if (tab === "refund" && !hasSelectedRefundExpense) {
    return false;
  }
  if (tab !== "refund" && hasInvalidCategory) {
    return false;
  }
  if (tab === "income" && hasInvalidIncomeTarget) {
    return false;
  }
  return true;
}

type SplitRow = QuickEntrySplitDraft;

export function QuickEntryModal({
  defaultDate,
  initialTab = "expense",
  initialRefundExpenseId = null,
  standalone = false,
  syncTrigger = 0,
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
  const [removedBudgetNotice, setRemovedBudgetNotice] = useState<string | null>(null);

  const [pendingPlan, setPendingPlan] = useState<{
    dto: PreparedMutationDto;
    idempotencyKey: string;
    signature: string;
  } | null>(null);
  const [retroPreview, setRetroPreview] = useState<{
    req: ExpenseRequest;
    preview: MutationImpactPreviewDto;
  } | null>(null);
  const [retroSelections, setRetroSelections] = useState<PoolLotSelections>({});

  const amountInputRef = useRef<HTMLInputElement>(null);
  const dateTouchedRef = useRef(false);
  const mountedRef = useRef(true);
  const initialLoadedRef = useRef(false);
  const metaSeqRef = useRef(0);
  const retryCacheRef = useRef(new RetryIntentCache());
  const knownCategoriesByIdRef = useRef<Map<string, CategoryItemDto>>(new Map());
  const knownBudgetsByIdRef = useRef<Map<string, BudgetSummaryDto>>(new Map());
  const [confirmedMissingCategoryIds, setConfirmedMissingCategoryIds] = useState<string[]>([]);
  const [confirmedMissingPoolIds, setConfirmedMissingPoolIds] = useState<string[]>([]);
  const [incomePageBudgets, setIncomePageBudgets] = useState<BudgetSummaryDto[] | null>(null);
  const [incomeKnownByPool, setIncomeKnownByPool] = useState<Map<string, BudgetSummaryDto>>(
    () => new Map(),
  );
  const accountingDateRef = useRef(accountingDate);
  const categoryIdRef = useRef(categoryId);
  const selectedBudgetIdsRef = useRef(selectedBudgetIds);
  const splitsRef = useRef(splits);
  const refundExpenseIdRef = useRef(refundExpenseId);
  const submittingRef = useRef(submitting);
  const modalOverlayActiveRef = useRef(pendingPlan !== null || retroPreview !== null);

  accountingDateRef.current = accountingDate;
  categoryIdRef.current = categoryId;
  selectedBudgetIdsRef.current = selectedBudgetIds;
  splitsRef.current = splits;
  refundExpenseIdRef.current = refundExpenseId;
  submittingRef.current = submitting;
  modalOverlayActiveRef.current = pendingPlan !== null || retroPreview !== null;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  function applyReconciledMeta(
    res: QuickEntryMetaView,
    requested: QuickEntryMetaRequestSnapshot,
  ): void {
    const missingCatIds = res.missing_selected_category_ids ?? [];
    for (const cid of missingCatIds) {
      knownCategoriesByIdRef.current.delete(cid);
    }
    for (const cat of res.categories) {
      knownCategoriesByIdRef.current.set(cat.id, cat);
    }

    const missingBudgetIds = res.missing_selected_budget_ids ?? [];
    const missingPoolIds = res.missing_selected_pool_ids ?? [];
    const missingPoolSet = new Set(missingPoolIds);
    for (const bid of missingBudgetIds) {
      knownBudgetsByIdRef.current.delete(bid);
    }
    if (missingPoolSet.size > 0) {
      for (const [bid, budget] of knownBudgetsByIdRef.current.entries()) {
        if (missingPoolSet.has(budget.pool_id)) {
          knownBudgetsByIdRef.current.delete(bid);
        }
      }
    }
    for (const budget of res.budgets) {
      knownBudgetsByIdRef.current.set(budget.id, budget);
    }
    setIncomeKnownByPool((prev) => {
      const next = new Map(prev);
      for (const pid of missingPoolIds) {
        next.delete(pid);
      }
      for (const budget of res.budgets) {
        next.set(budget.pool_id, budget);
      }
      return next;
    });

    const reconciled = reconcileQuickEntryDraftWithMeta(
      {
        accountingDate: accountingDateRef.current,
        dateTouched: dateTouchedRef.current,
        categoryId: categoryIdRef.current,
        selectedBudgetIds: selectedBudgetIdsRef.current,
        splits: splitsRef.current,
        refundExpenseId: refundExpenseIdRef.current,
        initialRefundExpenseId,
      },
      res,
      requested,
    );

    let mergedCategories = res.categories;
    if (
      reconciled.categoryId !== "" &&
      !reconciled.invalidCategory &&
      !mergedCategories.some((c) => c.id === reconciled.categoryId)
    ) {
      const knownCat = knownCategoriesByIdRef.current.get(reconciled.categoryId);
      if (knownCat) {
        mergedCategories = mergePinnedCategories(mergedCategories, [knownCat]);
      }
    }

    let mergedBudgets = res.budgets;
    const invalidSplitSet = new Set(reconciled.invalidSplitRowIds);
    const activeBudgetsToPin: BudgetSummaryDto[] = [];
    for (const row of reconciled.splits) {
      if (invalidSplitSet.has(row.id)) continue;
      if (
        row.targetPoolId === res.savings_pool_id ||
        row.targetPoolId === res.unallocated_pool_id
      ) {
        continue;
      }
      if (mergedBudgets.some((b) => b.pool_id === row.targetPoolId)) {
        continue;
      }
      for (const knownBudget of knownBudgetsByIdRef.current.values()) {
        if (knownBudget.pool_id === row.targetPoolId && knownBudget.status !== "archived") {
          activeBudgetsToPin.push(knownBudget);
          break;
        }
      }
    }
    if (activeBudgetsToPin.length > 0) {
      mergedBudgets = mergePinnedBudgets(mergedBudgets, activeBudgetsToPin);
    }

    const nextConfirmedMissingCats = reconciled.invalidCategory ? [reconciled.categoryId] : [];
    const nextConfirmedMissingPools = reconciled.splits
      .filter((r) => invalidSplitSet.has(r.id))
      .map((r) => r.targetPoolId);
    setConfirmedMissingCategoryIds(nextConfirmedMissingCats);
    setConfirmedMissingPoolIds(nextConfirmedMissingPools);

    setMeta({
      ...res,
      categories: mergedCategories,
      budgets: mergedBudgets,
    });
    onTodaySynced?.(res.today);
    setAccountingDate(reconciled.accountingDate);
    setSelectedBudgetIds(reconciled.selectedBudgetIds);
    setSplits(reconciled.splits);
    setRefundExpenseId(reconciled.refundExpenseId);
    if (reconciled.removedBudgetIds.length > 0) {
      setRemovedBudgetNotice(
        `有 ${reconciled.removedBudgetIds.length} 个已勾选的预算已在其他窗口被删除并自动取消勾选，其余草稿已保留。`,
      );
    }
  }

  async function loadMeta(): Promise<void> {
    const seq = metaSeqRef.current + 1;
    metaSeqRef.current = seq;
    setLoadingMeta(true);
    setIncomePageBudgets(null);
    setError(null);
    setRemovedBudgetNotice(null);
    const requested: QuickEntryMetaRequestSnapshot = {
      categoryId: categoryIdRef.current,
      selectedBudgetIds: [...selectedBudgetIdsRef.current],
      splitPoolIds: splitsRef.current.map((s) => s.targetPoolId).filter(Boolean),
      refundExpenseId: initialRefundExpenseId ?? "",
    };
    try {
      const res = await ipc.getQuickEntryMeta(
        initialRefundExpenseId,
        requested.categoryId || null,
        requested.selectedBudgetIds,
        requested.splitPoolIds,
      );
      if (!mountedRef.current || metaSeqRef.current !== seq) return;
      initialLoadedRef.current = true;
      applyReconciledMeta(res, requested);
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

  async function refreshMetaInPlace(): Promise<void> {
    if (!mountedRef.current || submittingRef.current || modalOverlayActiveRef.current) return;
    const seq = metaSeqRef.current + 1;
    metaSeqRef.current = seq;
    const requested: QuickEntryMetaRequestSnapshot = {
      categoryId: categoryIdRef.current,
      selectedBudgetIds: [...selectedBudgetIdsRef.current],
      splitPoolIds: splitsRef.current.map((s) => s.targetPoolId).filter(Boolean),
      refundExpenseId: refundExpenseIdRef.current || initialRefundExpenseId || "",
    };
    try {
      const res = await ipc.getQuickEntryMeta(
        requested.refundExpenseId || null,
        requested.categoryId || null,
        requested.selectedBudgetIds,
        requested.splitPoolIds,
      );
      if (
        !mountedRef.current ||
        metaSeqRef.current !== seq ||
        submittingRef.current ||
        modalOverlayActiveRef.current
      ) {
        return;
      }
      initialLoadedRef.current = true;
      applyReconciledMeta(res, requested);
    } catch {
      // N5: Silent background refresh failure must preserve existing metadata and user draft.
    }
  }

  useEffect(() => {
    void loadMeta();
  }, [initialRefundExpenseId]);

  useEffect(() => {
    if (syncTrigger > 0 && initialLoadedRef.current) {
      void refreshMetaInPlace();
    }
  }, [syncTrigger]);

  useEffect(() => {
    const onFocus = () => {
      if (initialLoadedRef.current) {
        void refreshMetaInPlace();
      }
    };
    const onVisibility = () => {
      if (!document.hidden && initialLoadedRef.current) {
        void refreshMetaInPlace();
      }
    };
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, []);

  useEscapeLayer(true, () => {
    if (submitting) return;
    if (pendingPlan) {
      retryCacheRef.current.clearIfUncommitted();
      setPendingPlan(null);
      setError(null);
    } else if (retroPreview) {
      setRetroPreview(null);
      setRetroSelections({});
    } else {
      retryCacheRef.current.clear();
      onClose();
    }
  });

  function toggleBudget(budgetId: string): void {
    setRemovedBudgetNotice(null);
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
      if (tab === "expense") {
        const expReq: ExpenseRequest = {
          amount_yuan: amountYuan,
          accounting_date: accountingDate,
          category_id: categoryId || null,
          budget_ids: selectedBudgetIds,
          note,
        };
        const touchesArchived = expenseTouchesArchivedBudget(
          selectedBudgetIds,
          meta.budgets,
          knownBudgetsByIdRef.current,
        );
        const signature = buildQuickEntrySignature({
          tab: "expense",
          expReq,
          repls: [],
        });
        const outcome = await submitQuickEntryExpenseWithFallback({
          cache: retryCacheRef.current,
          expReq,
          touchesArchived,
          makeExpenseKey: () => generateIdempotencyKey("qe-expense"),
          makeRetroKey: () => generateIdempotencyKey("qe-retro"),
          saveExpense: (req, key) => ipc.saveExpense(req, key),
          previewRetroactive: (req) => ipc.previewExpenseRetroactive(req),
          saveExpenseRetroactive: (req, key) => ipc.saveExpenseRetroactive(req, key),
          commit: async (dto, key, confirmed) => {
            await ipc.commitPlan(dto.plan_token, key, confirmed);
          },
          onInteractivePreview: (prev) => {
            if (mountedRef.current) {
              setRetroPreview({ req: expReq, preview: prev });
              setRetroSelections({});
              setSubmitting(false);
            }
          },
          onNeedsConfirmation: (dto, idempotencyKey) => {
            if (mountedRef.current) {
              setPendingPlan({ dto, idempotencyKey, signature });
              setSubmitting(false);
            }
          },
        });
        if (
          !mountedRef.current ||
          outcome === "needs_confirmation" ||
          outcome === "needs_preview"
        ) {
          return;
        }
        await onCommitted();
        if (!mountedRef.current) return;
        onClose();
        return;
      }

      let executeFn: (key: string) => ReturnType<typeof ipc.saveIncome>;
      let signature: string;

      if (tab === "income") {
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
        signature = buildQuickEntrySignature({ tab: "income", incReq });
        executeFn = (key) => ipc.saveIncome(incReq, key);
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
        signature = buildQuickEntrySignature({ tab: "refund", refReq });
        executeFn = (key) => ipc.saveRefund(refReq, key);
      }

      const outcome = await submitSingleStepWithRetry({
        cache: retryCacheRef.current,
        signature,
        makeIdempotencyKey: () => generateIdempotencyKey(`qe-${tab}`),
        execute: (key) => executeFn(key),
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
        allowAutoReprepareOnStale: true,
        onNeedsConfirmation: (dto, idempotencyKey) => {
          if (mountedRef.current) {
            setPendingPlan({ dto, idempotencyKey, signature });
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
      const repls = canonicalizePoolReplacements(
        toPoolReplacementsRequests(
          retroPreview.preview.recovery_previews,
          retroSelections,
        ),
      );
      const signature = buildQuickEntrySignature({
        tab: "expense",
        expReq: retroPreview.req,
        repls,
      });
      const outcome = await submitSingleStepWithRetry({
        cache: retryCacheRef.current,
        signature,
        makeIdempotencyKey: () => generateIdempotencyKey("qe-retro"),
        expectedRevision: retroPreview.preview.revision,
        execute: (key, expectedRevision) =>
          ipc.saveExpenseRetroactive(
            {
              expense: retroPreview.req,
              replacement_selections: repls,
              expected_revision: expectedRevision,
            },
            key,
          ),
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
        allowAutoReprepareOnStale: false,
        onNeedsConfirmation: (dto, idempotencyKey) => {
          if (mountedRef.current) {
            setPendingPlan({ dto, idempotencyKey, signature });
            setSubmitting(false);
          }
        },
      });
      if (!mountedRef.current || outcome === "needs_confirmation") return;
      setRetroPreview(null);
      setRetroSelections({});
      await onCommitted();
      if (!mountedRef.current) return;
      onClose();
    } catch (err) {
      if (!mountedRef.current) return;
      const code =
        err && typeof err === "object" && "code" in err
          ? String((err as { code: unknown }).code)
          : "";
      if (code === "STALE_PLAN") {
        // Guaranteed uncommitted: clear stale token and refresh lot preview for re-confirmation.
        retryCacheRef.current.clear();
        try {
          const refreshed = await ipc.previewExpenseRetroactive(retroPreview.req);
          if (mountedRef.current) {
            setRetroPreview({ req: retroPreview.req, preview: refreshed });
            setRetroSelections({});
          }
        } catch {
          // Keep existing preview and surface original error below.
        }
      }
      setError(formatIpcError(err));
      setSubmitting(false);
    }
  }

  async function confirmOverdraftCommit(): Promise<void> {
    if (!pendingPlan || submitting) return;
    setSubmitting(true);
    setError(null);
    try {
      await commitConfirmedWithRetry({
        cache: retryCacheRef.current,
        dto: pendingPlan.dto,
        idempotencyKey: pendingPlan.idempotencyKey,
        signature: pendingPlan.signature,
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
      });
      if (!mountedRef.current) return;
      setPendingPlan(null);
      setRetroPreview(null);
      setRetroSelections({});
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
  // W16: Exclude archived budgets from new income allocation dropdown.
  const incomeTargetBudgets = meta?.budgets.filter((b) => b.status !== "archived") ?? [];
  const confirmedMissingCatSet = new Set(confirmedMissingCategoryIds);
  const confirmedMissingPoolSet = new Set(confirmedMissingPoolIds);
  const hasInvalidCategory =
    meta !== null &&
    categoryId !== "" &&
    confirmedMissingCatSet.has(categoryId) &&
    !meta.categories.some((c) => c.id === categoryId);
  const incomeKnownList = [...incomeKnownByPool.values()];
  const validIncomePoolIds = new Set<string>(
    meta
      ? [
          meta.savings_pool_id,
          meta.unallocated_pool_id,
          ...incomeTargetBudgets.map((b) => b.pool_id),
          ...incomeKnownList.filter((b) => b.status !== "archived").map((b) => b.pool_id),
        ]
      : [],
  );
  const archivedIncomePoolIds = new Set<string>(
    meta
      ? [
          ...meta.budgets.filter((b) => b.status === "archived").map((b) => b.pool_id),
          ...incomeKnownList.filter((b) => b.status === "archived").map((b) => b.pool_id),
        ]
      : [],
  );
  const isIncomePoolInvalid = (poolId: string): boolean => {
    if (meta === null || validIncomePoolIds.has(poolId)) return false;
    return archivedIncomePoolIds.has(poolId) || confirmedMissingPoolSet.has(poolId);
  };
  const hasInvalidIncomeTarget =
    meta !== null && splits.some((row) => isIncomePoolInvalid(row.targetPoolId));
  const submitAllowed = canSubmitQuickEntry(
    tab,
    meta !== null,
    loadingMeta,
    submitting,
    Boolean(selectedRefundExpense),
    hasInvalidCategory,
    hasInvalidIncomeTarget,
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
                    setIncomePageBudgets(null);
                    setError(null);
                    setRemovedBudgetNotice(null);
                    if (meta) void refreshMetaInPlace();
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
                    setRemovedBudgetNotice(null);
                    if (meta) void refreshMetaInPlace();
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
                    setIncomePageBudgets(null);
                    setError(null);
                    setRemovedBudgetNotice(null);
                    if (meta) void refreshMetaInPlace();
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
                        <div class={refundExpenseId !== "" ? "alert alert-warning" : "alert alert-info"}>
                          {refundExpenseId !== ""
                            ? "原选中的支出已不可退或已被删除，当前没有可退款的支出记录。"
                            : "当前没有可退款的支出记录。"}
                        </div>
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
                      <BoundedCategorySelect
                        value={hasInvalidCategory ? "__invalid__" : categoryId}
                        onChange={(val) => setCategoryId(val)}
                        onSelectItem={(item) => {
                          if (!item) return;
                          knownCategoriesByIdRef.current.set(item.id, item);
                          setConfirmedMissingCategoryIds((prev) =>
                            prev.filter((id) => id !== item.id),
                          );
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
                        invalidOption={
                          hasInvalidCategory
                            ? { value: "__invalid__", label: "原选中的分类已删除，请重新选择" }
                            : undefined
                        }
                        disabled={submitting}
                      />
                      {hasInvalidCategory && (
                        <div class="alert alert-warning">
                          原选中的分类已在其他窗口被删除，请重新选择或改为“未分类”后再保存。
                        </div>
                      )}
                    </label>
                  )}

                  {tab === "expense" && (
                    <div class="field">
                      <div class="field-label-row">
                        <span class="field-label">关联预算（选填，可多选）</span>
                        <span class="hint-text">多选时每个预算全额独立扣减</span>
                      </div>
                      {removedBudgetNotice && (
                        <div class="alert alert-warning">{removedBudgetNotice}</div>
                      )}
                      {meta.budgets.length === 0 ? (
                        <div class="hint-text">暂无可用预算，可在“预算”页创建。</div>
                      ) : (
                        <BoundedBudgetMultiSelect
                          ariaLabel="关联预算多选"
                          selectedBudgetIds={selectedBudgetIds}
                          onToggle={toggleBudget}
                          onKnownBudgetsChange={(loaded) => {
                            for (const b of loaded) {
                              knownBudgetsByIdRef.current.set(b.id, b);
                            }
                          }}
                          initialItems={meta.budgets}
                          initialTotalCount={meta.budgets_total_count ?? meta.budgets.length}
                          initialHasMore={meta.budgets_has_more ?? false}
                          includeArchived={true}
                          disabled={submitting}
                          getCardState={(budget, checked) => {
                            const archivedOutOfRange =
                              budget.status === "archived" &&
                              accountingDate !== "" &&
                              (accountingDate < budget.start_date ||
                                accountingDate > budget.end_date);
                            const willClawback =
                              budget.status === "archived" && !archivedOutOfRange;
                            return {
                              disabled: archivedOutOfRange && !checked,
                              metaSuffix: willClawback
                                ? "（将触发归档追溯修正）"
                                : archivedOutOfRange
                                  ? "（日期超期不可关联）"
                                  : "",
                            };
                          }}
                        />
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
                      <BoundedIncomeBudgetToolbar
                        totalCount={meta.budgets_total_count ?? meta.budgets.length}
                        hasMore={meta.budgets_has_more ?? false}
                        includeArchived={false}
                        selectedPoolIds={splits.map((s) => s.targetPoolId).filter(Boolean)}
                        disabled={submitting}
                        onLoaded={(pageItems, selectedItems) => {
                          for (const b of pageItems) {
                            knownBudgetsByIdRef.current.set(b.id, b);
                          }
                          for (const b of selectedItems) {
                            knownBudgetsByIdRef.current.set(b.id, b);
                          }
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
                          const isInvalidRow = isIncomePoolInvalid(row.targetPoolId);
                          const rowBudgets = buildIncomeSplitRowBudgets({
                            baseBudgets: meta.budgets,
                            searchPageBudgets: incomePageBudgets,
                            knownBudgetsByPoolId: incomeKnownByPool,
                            rowTargetPoolId: row.targetPoolId,
                            savingsPoolId: meta.savings_pool_id,
                            unallocatedPoolId: meta.unallocated_pool_id,
                            includeArchivedForSelected: false,
                          });
                          return (
                            <div key={row.id} class="split-row">
                              <select
                                class="input"
                                aria-label="分配目标"
                                value={isInvalidRow ? "__invalid__" : row.targetPoolId}
                                onChange={(e) => {
                                  const nextPoolId = (e.currentTarget as HTMLSelectElement).value;
                                  setConfirmedMissingPoolIds((prev) =>
                                    prev.filter((id) => id !== nextPoolId),
                                  );
                                  updateSplit(row.id, { targetPoolId: nextPoolId });
                                }}
                              >
                                {isInvalidRow && (
                                  <option value="__invalid__" disabled>
                                    原分配目标已归档或删除，请重新选择
                                  </option>
                                )}
                                <option value={meta.savings_pool_id}>储蓄资金池</option>
                                <option value={meta.unallocated_pool_id}>未分配资金池</option>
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
                          );
                        })}
                      </div>
                      {hasInvalidIncomeTarget && (
                        <div class="alert alert-warning">
                          部分收入分配目标已归档或删除，请重新选择后再保存。
                        </div>
                      )}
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
            // R16 + H1: Clear only if commit was never dispatched; preserve unknown-outcome retries.
            retryCacheRef.current.clearIfUncommitted();
            setPendingPlan(null);
            setError(null);
          }}
          onConfirm={confirmOverdraftCommit}
        />
      )}
    </>
  );
}
