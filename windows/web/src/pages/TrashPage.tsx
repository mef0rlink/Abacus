import { ListPaginationBar } from "../components/ListPaginationBar";
import type { TrashGroupItemDto, TrashView } from "../ipc/types";
import { formatDateTimeSec, formatKindLabel, formatYuan } from "../utils/format";

interface TrashPageProps {
  data: TrashView | null;
  loading: boolean;
  error: string | null;
  onRetry: () => void;
  onPageChange: (offset: number) => void;
  onRestore: (group: TrashGroupItemDto) => void;
  onPurge: (group: TrashGroupItemDto) => void;
}

export function TrashPage({
  data,
  loading,
  error,
  onRetry,
  onPageChange,
  onRestore,
  onPurge,
}: TrashPageProps) {
  const totalCount = data?.total_count ?? data?.groups.length ?? 0;
  const limit = data?.limit ?? Math.max(1, data?.groups.length ?? 30);
  const offset = data?.offset ?? 0;
  const hasMore = data?.has_more ?? false;
  return (
    <section class="page-enter">
      <div class="page-header">
        <div>
          <h1 class="page-title">最近删除</h1>
          <p class="page-subtitle">
            默认保留 30 天，到期自动永久清理并去标识化（清除备注、分类与预算名称）
          </p>
        </div>
      </div>

      {error && (
        <div class="alert alert-danger row-between">
          <span>{error}</span>
          <button type="button" class="btn btn-secondary btn-sm" onClick={onRetry}>
            重试
          </button>
        </div>
      )}

      {loading && !data ? (
        <div class="empty-box">正在加载最近删除…</div>
      ) : !data || data.groups.length === 0 ? (
        <div class="panel empty-inline">最近删除为空。</div>
      ) : (
        <div class="trash-list">
          {data.groups.map((group) => {
            const refundCount = group.members.filter(
              (m) => m.tx_kind === "refund",
            ).length;
            const isBundledExpense =
              group.primary_kind === "expense" && refundCount > 0;
            return (
              <div key={group.group_id} class="panel trash-card">
                <div class="panel-header">
                  <div class="row-gap">
                    <span class="badge badge-neutral">
                      {group.primary_kind === "budget"
                        ? "预算"
                        : formatKindLabel(group.primary_kind)}
                    </span>
                    <span class="hint-text">
                      {`删除于 ${formatDateTimeSec(group.deleted_at)} · 剩余 ${group.remaining_days} 天`}
                    </span>
                    {isBundledExpense && (
                      <span class="badge badge-status-future">
                        {`含 ${refundCount} 笔关联退款`}
                      </span>
                    )}
                  </div>
                  <div class="row-gap">
                    <button
                      type="button"
                      class="btn btn-secondary btn-sm"
                      onClick={() => onRestore(group)}
                    >
                      恢复
                    </button>
                    <button
                      type="button"
                      class="btn btn-danger btn-sm"
                      onClick={() => onPurge(group)}
                    >
                      永久删除
                    </button>
                  </div>
                </div>
                <div class="tx-list">
                  {group.members.map((m) => (
                    <div key={m.id} class="tx-row">
                      <div class="tx-main">
                        <div class="tx-title-line">
                          <span class="tx-category">{m.title}</span>
                          {m.note && <span class="tx-note">{m.note}</span>}
                        </div>
                        {m.accounting_date && (
                          <div class="tx-meta">{m.accounting_date}</div>
                        )}
                      </div>
                      <span class="tx-amount">{formatYuan(m.amount_cents)}</span>
                    </div>
                  ))}
                </div>
              </div>
            );
          })}
          <ListPaginationBar
            totalCount={totalCount}
            itemCount={data.groups.length}
            limit={limit}
            offset={offset}
            hasMore={hasMore}
            unit="组"
            disabled={loading}
            className="panel pagination-bar"
            onPageChange={onPageChange}
          />
        </div>
      )}
    </section>
  );
}
