interface ListPaginationBarProps {
  totalCount: number;
  itemCount: number;
  limit: number;
  offset: number;
  hasMore: boolean;
  unit: string;
  disabled?: boolean;
  className?: string;
  onPageChange: (nextOffset: number) => void;
}

export function ListPaginationBar({
  totalCount,
  itemCount,
  limit,
  offset,
  hasMore,
  unit,
  disabled = false,
  className = "pagination-bar",
  onPageChange,
}: ListPaginationBarProps) {
  const safeLimit = Math.max(1, limit);
  if (totalCount <= safeLimit && offset === 0 && !hasMore) {
    return null;
  }
  const start = itemCount === 0 ? 0 : offset + 1;
  const end = offset + itemCount;
  return (
    <div class={className}>
      <span class="hint-text">{`共 ${totalCount} ${unit} · 当前 ${start}–${end}`}</span>
      <div class="row-gap">
        <button
          type="button"
          class="btn btn-secondary btn-sm"
          disabled={disabled || offset === 0}
          onClick={() => onPageChange(Math.max(0, offset - safeLimit))}
        >
          上一页
        </button>
        <button
          type="button"
          class="btn btn-secondary btn-sm"
          disabled={disabled || !hasMore}
          onClick={() => onPageChange(offset + safeLimit)}
        >
          下一页
        </button>
      </div>
    </div>
  );
}
