import { useEffect, useRef, useState } from "preact/hooks";

import { IconTransfer } from "../components/SvgIcons";
import { formatIpcError, ipc } from "../ipc/client";
import type { FundsView, TransferHistoryItemDto } from "../ipc/types";
import {
  formatPlainYuan,
  formatYuan,
  generateIdempotencyKey,
} from "../utils/format";
import { RetryIntentCache, submitWithRetry } from "../utils/retryIntent";

interface FundsPageProps {
  data: FundsView | null;
  loading: boolean;
  error: string | null;
  onRefresh: () => Promise<void>;
  onStartRecovery: (transfer: TransferHistoryItemDto) => void;
}

export function FundsPage({
  data,
  loading,
  error,
  onRefresh,
  onStartRecovery,
}: FundsPageProps) {
  const [fromPoolId, setFromPoolId] = useState("");
  const [toPoolId, setToPoolId] = useState("");
  const [amountYuan, setAmountYuan] = useState("");
  const [transferError, setTransferError] = useState<string | null>(null);
  const [transferSuccess, setTransferSuccess] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [lotPoolFilter, setLotPoolFilter] = useState("");
  const mountedRef = useRef(true);
  const retryCacheRef = useRef(new RetryIntentCache());

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!data || data.pools.length === 0) return;
    const transferable = data.pools.filter((p) => !p.is_archived);
    if (transferable.length === 0) return;
    setFromPoolId((prev) =>
      prev && transferable.some((p) => p.id === prev) ? prev : data.unallocated_pool_id,
    );
    setToPoolId((prev) =>
      prev && transferable.some((p) => p.id === prev) ? prev : data.savings_pool_id,
    );
  }, [data]);

  const transferablePools = data ? data.pools.filter((p) => !p.is_archived) : [];
  const selectedFromPool = transferablePools.find((p) => p.id === fromPoolId);

  function fillMaxAvailable(): void {
    if (!selectedFromPool || selectedFromPool.available_lot_cents <= 0) return;
    setAmountYuan(formatPlainYuan(selectedFromPool.available_lot_cents));
  }

  async function handleTransferSubmit(e: Event): Promise<void> {
    e.preventDefault();
    setTransferError(null);
    setTransferSuccess(null);
    setSubmitting(true);
    try {
      const trimmedAmount = amountYuan.trim();
      await submitWithRetry({
        cache: retryCacheRef.current,
        signature: `transfer:${fromPoolId}:${toPoolId}:${trimmedAmount}`,
        makeIdempotencyKey: () => generateIdempotencyKey("transfer"),
        prepare: () =>
          ipc.prepareTransferFunds({
            from_pool_id: fromPoolId,
            to_pool_id: toPoolId,
            amount_yuan: trimmedAmount,
          }),
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
        allowAutoReprepareOnStale: true,
      });
      if (!mountedRef.current) return;
      setAmountYuan("");
      setTransferSuccess("资金转移已完成（不计入收支统计）。");
      await onRefresh();
    } catch (err) {
      if (!mountedRef.current) return;
      setTransferError(formatIpcError(err));
    } finally {
      if (mountedRef.current) {
        setSubmitting(false);
      }
    }
  }

  if (loading && !data) {
    return (
      <section class="page-enter">
        <div class="page-header">
          <h1 class="page-title">储蓄与资金</h1>
        </div>
        <div class="empty-box">正在加载资金池与来源片段…</div>
      </section>
    );
  }

  if (error && !data) {
    return (
      <section class="page-enter">
        <div class="page-header">
          <h1 class="page-title">储蓄与资金</h1>
        </div>
        <div class="alert alert-danger">{error}</div>
        <button type="button" class="btn btn-secondary" onClick={() => void onRefresh()}>
          重试
        </button>
      </section>
    );
  }

  if (!data) {
    return null;
  }

  const visibleLots = lotPoolFilter
    ? data.active_lots.filter((l) => l.pool_id === lotPoolFilter)
    : data.active_lots;

  return (
    <section class="page-enter">
      <div class="page-header">
        <div>
          <h1 class="page-title">储蓄与资金</h1>
          <p class="page-subtitle">
            独立 FIFO 来源追踪与池间等额转移；储蓄与未分配资金恒 ≥ 0，转移不计入收支
          </p>
        </div>
      </div>

      {error && <div class="alert alert-danger">{error}</div>}

      <div class="kpi-grid kpi-grid-2">
        <div class="kpi-card">
          <span class="kpi-label">当前储蓄总额</span>
          <span key={`funds-sav-${data.revision}`} class="kpi-value value-enter">
            {formatYuan(data.savings_balance_cents)}
          </span>
          <span class="kpi-note">不能直接支付日常支出，需先转入预算或未分配资金</span>
        </div>
        <div class="kpi-card">
          <span class="kpi-label">未分配资金</span>
          <span key={`funds-unal-${data.revision}`} class="kpi-value value-enter">
            {formatYuan(data.unallocated_balance_cents)}
          </span>
          <span class="kpi-note">可随时转入任意预算或储蓄资金池</span>
        </div>
      </div>

      <div class="overview-grid">
        <form class="panel form-stack" onSubmit={handleTransferSubmit}>
          <div class="panel-header">
            <h2 class="panel-title row-gap">
              <IconTransfer className="icon-sm" />
              <span>池间资金转移</span>
            </h2>
            <span class="hint-text">目标预算有缺口时优先补齐</span>
          </div>

          <div class="form-grid-2">
            <label class="field">
              <span class="field-label">转出资金池</span>
              <select
                class="input"
                value={fromPoolId}
                onChange={(e) => setFromPoolId((e.currentTarget as HTMLSelectElement).value)}
              >
                {transferablePools.map((pool) => (
                  <option key={pool.id} value={pool.id}>
                    {`${pool.name}（可用 ${formatYuan(pool.available_lot_cents)}）`}
                  </option>
                ))}
              </select>
            </label>
            <label class="field">
              <span class="field-label">转入资金池</span>
              <select
                class="input"
                value={toPoolId}
                onChange={(e) => setToPoolId((e.currentTarget as HTMLSelectElement).value)}
              >
                {transferablePools.map((pool) => (
                  <option key={pool.id} value={pool.id}>
                    {`${pool.name}（余额 ${formatYuan(pool.balance_cents)}）`}
                  </option>
                ))}
              </select>
            </label>
          </div>

          <div class="transfer-amount-row">
            <label class="field transfer-amount-input">
              <span class="field-label">转移金额（元）</span>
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
            <button
              type="button"
              class="btn btn-secondary"
              onClick={fillMaxAvailable}
              disabled={!selectedFromPool || selectedFromPool.available_lot_cents <= 0}
            >
              全额转出
            </button>
          </div>

          {transferError && <div class="alert alert-danger">{transferError}</div>}
          {transferSuccess && <div class="alert alert-info">{transferSuccess}</div>}

          <div class="row-end">
            <button
              type="submit"
              class="btn btn-primary"
              disabled={submitting || transferablePools.length < 2}
            >
              {submitting ? "转移中…" : "确认转移"}
            </button>
          </div>
        </form>

        <div class="panel">
          <div class="panel-header">
            <h2 class="panel-title">全部资金池状态</h2>
            <span class="hint-text">{`共 ${data.pools.length} 个`}</span>
          </div>
          <div class="pool-status-list">
            {data.pools.map((pool) => (
              <div key={pool.id} class="pool-status-row">
                <div class="pool-status-name">
                  <span>{pool.name}</span>
                  {pool.is_archived && (
                    <span class="badge badge-status-archived">已到期</span>
                  )}
                  <span class="hint-text">{`${pool.active_lot_count} 个正片段`}</span>
                </div>
                <div class="pool-status-metrics">
                  <strong class={pool.balance_cents < 0 ? "text-danger" : ""}>
                    {formatYuan(pool.balance_cents)}
                  </strong>
                  {pool.deficit_cents > 0 && (
                    <span class="badge badge-danger">
                      {`缺口 ${formatYuan(pool.deficit_cents)}`}
                    </span>
                  )}
                </div>
              </div>
            ))}
          </div>
        </div>
      </div>

      <div class="panel">
        <div class="panel-header">
          <h2 class="panel-title">近期资金转移与追回记录</h2>
          <span class="hint-text">最近 50 笔</span>
        </div>
        {data.recent_transfers.length === 0 ? (
          <div class="empty-inline">暂无池间转移记录。</div>
        ) : (
          <div class="tx-list">
            {data.recent_transfers.map((item) => (
              <div key={item.operation_id} class="tx-row">
                <div class="tx-main">
                  <div class="tx-title-line">
                    <span class="kind-tag kind-tag-refund">
                      {item.command_kind === "recover_funds"
                        ? "追回"
                        : item.command_kind === "archive_budget"
                          ? "归档结转"
                          : item.command_kind === "extend_budget"
                            ? "延期追回"
                            : "转移"}
                    </span>
                    <span class="tx-category">
                      {`${item.from_pool_names.join("、")} → ${item.to_pool_name}`}
                    </span>
                  </div>
                  <div class="tx-meta">
                    <span>{`操作：${item.operation_id}`}</span>
                  </div>
                </div>
                <div class="tx-right-actions">
                  <span class="tx-amount">{formatYuan(item.amount_cents)}</span>
                  {item.can_recover && (
                    <button
                      type="button"
                      class="btn btn-secondary btn-sm"
                      onClick={() => onStartRecovery(item)}
                    >
                      追回资金
                    </button>
                  )}
                </div>
              </div>
            ))}
          </div>
        )}
      </div>

      <div class="panel">
        <div class="panel-header">
          <h2 class="panel-title">活跃资金来源片段（FIFO 顺序）</h2>
          <select
            class="input input-compact lot-filter-select"
            aria-label="按资金池筛选来源片段"
            value={lotPoolFilter}
            onChange={(e) => setLotPoolFilter((e.currentTarget as HTMLSelectElement).value)}
          >
            <option value="">全部资金池</option>
            {data.pools.map((pool) => (
              <option key={pool.id} value={pool.id}>
                {pool.name}
              </option>
            ))}
          </select>
        </div>
        {visibleLots.length === 0 ? (
          <div class="empty-inline">当前筛选下没有可用正片段。</div>
        ) : (
          <div class="lot-list">
            {visibleLots.map((lot) => (
              <div key={lot.id} class="lot-row">
                <div class="tx-main">
                  <div class="tx-title-line">
                    <span class="badge badge-neutral">{`#${lot.created_order}`}</span>
                    <span class="tx-category">{lot.pool_name}</span>
                    <span class="badge badge-neutral">
                      {lot.parent_lot_id ? "转移子片段" : "原始入账"}
                    </span>
                  </div>
                  <div class="tx-meta">
                    <span>{`初始 ${formatYuan(lot.initial_amount_cents)}`}</span>
                    {lot.parent_lot_id && <span>{`父片段：${lot.parent_lot_id}`}</span>}
                  </div>
                </div>
                <strong class="tx-amount">{formatYuan(lot.remaining_cents)}</strong>
              </div>
            ))}
          </div>
        )}
      </div>
    </section>
  );
}
