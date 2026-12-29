import { useEffect, useRef, useState } from "preact/hooks";

import { ListPaginationBar } from "../components/ListPaginationBar";
import { formatIpcError, ipc } from "../ipc/client";
import type { CategoriesView, CategoryItemDto } from "../ipc/types";
import { useEscapeLayer } from "../utils/escStack";
import { generateIdempotencyKey } from "../utils/format";
import { RetryIntentCache, submitSingleStepWithRetry } from "../utils/retryIntent";

interface CategoriesPageProps {
  data: CategoriesView | null;
  keyword?: string;
  loading: boolean;
  error: string | null;
  onQueryChange?: (keyword: string, offset: number) => void;
  onRefresh: () => Promise<void>;
}

export function CategoriesPage({
  data,
  keyword = "",
  loading,
  error,
  onQueryChange,
  onRefresh,
}: CategoriesPageProps) {
  const [newName, setNewName] = useState("");
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editingBaseRevision, setEditingBaseRevision] = useState<number | null>(null);
  const [editingName, setEditingName] = useState("");
  const [deletingTarget, setDeletingTarget] = useState<CategoryItemDto | null>(null);
  const [deletingBaseRevision, setDeletingBaseRevision] = useState<number | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const mountedRef = useRef(true);
  const retryCacheRef = useRef(new RetryIntentCache());

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEscapeLayer(deletingTarget !== null, () => {
    if (!submitting) {
      setDeletingTarget(null);
      setDeletingBaseRevision(null);
    }
  });

  useEscapeLayer(editingId !== null && deletingTarget === null, () => {
    if (!submitting) {
      setEditingId(null);
      setEditingBaseRevision(null);
      setEditingName("");
    }
  });

  async function handleCreate(e: Event): Promise<void> {
    e.preventDefault();
    if (submitting) return;
    setActionError(null);
    setSubmitting(true);
    try {
      await submitSingleStepWithRetry({
        cache: retryCacheRef.current,
        signature: `cat-create:${newName.trim()}`,
        makeIdempotencyKey: () => generateIdempotencyKey("cat-create"),
        execute: (key) => ipc.saveCreateCategory(newName, key),
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
        allowAutoReprepareOnStale: true,
      });
      if (!mountedRef.current) return;
      setNewName("");
      await onRefresh();
    } catch (err) {
      if (!mountedRef.current) return;
      setActionError(formatIpcError(err));
    } finally {
      if (mountedRef.current) {
        setSubmitting(false);
      }
    }
  }

  async function handleRename(categoryId: string): Promise<void> {
    if (submitting) return;
    setActionError(null);
    setSubmitting(true);
    try {
      const baseRev = editingBaseRevision;
      await submitSingleStepWithRetry({
        cache: retryCacheRef.current,
        signature: `cat-rename:${categoryId}:${editingName.trim()}:${baseRev ?? ""}`,
        makeIdempotencyKey: () => generateIdempotencyKey("cat-rename"),
        expectedRevision: baseRev,
        execute: (key, expectedRevision) =>
          ipc.saveRenameCategory(categoryId, editingName, expectedRevision, key),
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
        allowAutoReprepareOnStale: false,
      });
      if (!mountedRef.current) return;
      setEditingId(null);
      setEditingBaseRevision(null);
      setEditingName("");
      await onRefresh();
    } catch (err) {
      if (!mountedRef.current) return;
      setActionError(formatIpcError(err));
    } finally {
      if (mountedRef.current) {
        setSubmitting(false);
      }
    }
  }

  async function handleDelete(categoryId: string): Promise<void> {
    if (submitting) return;
    setActionError(null);
    setSubmitting(true);
    try {
      const baseRev = deletingBaseRevision;
      await submitSingleStepWithRetry({
        cache: retryCacheRef.current,
        signature: `cat-delete:${categoryId}:${baseRev ?? ""}`,
        makeIdempotencyKey: () => generateIdempotencyKey("cat-delete"),
        expectedRevision: baseRev,
        execute: (key, expectedRevision) =>
          ipc.saveDeleteCategory(categoryId, expectedRevision, key),
        commit: async (dto, key, confirmed) => {
          await ipc.commitPlan(dto.plan_token, key, confirmed);
        },
        allowAutoReprepareOnStale: false,
      });
      if (!mountedRef.current) return;
      setDeletingTarget(null);
      setDeletingBaseRevision(null);
      await onRefresh();
    } catch (err) {
      if (!mountedRef.current) return;
      setActionError(formatIpcError(err));
    } finally {
      if (mountedRef.current) {
        setSubmitting(false);
      }
    }
  }

  return (
    <>
      <section class="page-enter">
      <div class="page-header">
        <div>
          <h1 class="page-title">分类管理</h1>
          <p class="page-subtitle">
            改名或删除分类不会更改历史交易上已冻结的分类名称快照
          </p>
        </div>
      </div>

      {error && <div class="alert alert-danger">{error}</div>}
      {actionError && <div class="alert alert-danger">{actionError}</div>}

      <form class="panel inline-form" onSubmit={handleCreate}>
        <input
          type="text"
          class="input"
          placeholder="输入新分类名称（例如：咖啡、宠物）"
          value={newName}
          onInput={(e) => setNewName((e.currentTarget as HTMLInputElement).value)}
          required
        />
        <button type="submit" class="btn btn-primary" disabled={submitting}>
          新增分类
        </button>
      </form>

      <div class="panel">
        {onQueryChange && (
          <div class="option-picker-bar">
            <input
              type="text"
              class="input input-compact option-picker-search"
              aria-label="搜索分类"
              placeholder="按名称搜索分类"
              value={keyword}
              onInput={(e) => onQueryChange((e.currentTarget as HTMLInputElement).value, 0)}
            />
            <span class="hint-text">
              {`共 ${data?.total_count ?? data?.categories.length ?? 0} 个`}
            </span>
          </div>
        )}
        {loading && !data ? (
          <div class="empty-inline">正在加载分类…</div>
        ) : !data || data.categories.length === 0 ? (
          <div class="empty-inline">暂无分类。</div>
        ) : (
          <div class="category-list">
            {data.categories.map((cat) => {
              const isEditing = editingId === cat.id;
              return (
                <div key={cat.id} class="category-row">
                  {isEditing ? (
                    <div class="row-gap row-grow">
                      <input
                        type="text"
                        class="input"
                        value={editingName}
                        onInput={(e) =>
                          setEditingName((e.currentTarget as HTMLInputElement).value)
                        }
                      />
                      <button
                        type="button"
                        class="btn btn-primary btn-sm"
                        disabled={submitting}
                        onClick={() => handleRename(cat.id)}
                      >
                        保存
                      </button>
                      <button
                        type="button"
                        class="btn btn-secondary btn-sm"
                        disabled={submitting}
                        onClick={() => {
                          setEditingId(null);
                          setEditingBaseRevision(null);
                        }}
                      >
                        取消
                      </button>
                    </div>
                  ) : (
                    <>
                      <div class="row-gap">
                        <span class="category-name">{cat.name}</span>
                        <span class="badge badge-neutral">
                          {cat.is_preset ? "预置" : "自定义"}
                        </span>
                        <span class="hint-text">{`${cat.tx_count} 笔账目`}</span>
                      </div>
                      <div class="row-gap">
                        <button
                          type="button"
                          class="btn btn-secondary btn-sm"
                          disabled={submitting}
                          onClick={() => {
                            setEditingId(cat.id);
                            setEditingBaseRevision(data?.revision ?? null);
                            setEditingName(cat.name);
                            setActionError(null);
                          }}
                        >
                          改名
                        </button>
                        <button
                          type="button"
                          class="btn btn-ghost btn-sm text-danger"
                          disabled={submitting}
                          onClick={() => {
                            setDeletingTarget(cat);
                            setDeletingBaseRevision(data?.revision ?? null);
                            setActionError(null);
                          }}
                        >
                          删除
                        </button>
                      </div>
                    </>
                  )}
                </div>
              );
            })}
          </div>
        )}
        {data && onQueryChange && (
          <ListPaginationBar
            totalCount={data.total_count ?? data.categories.length}
            itemCount={data.categories.length}
            limit={data.limit ?? 50}
            offset={data.offset ?? 0}
            hasMore={data.has_more ?? false}
            unit="个"
            disabled={loading || submitting}
            onPageChange={(nextOffset) => onQueryChange(keyword, nextOffset)}
          />
        )}
      </div>

      </section>

      {deletingTarget && (
        <div class="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="del-cat-title">
          <div class="modal-card modal-card-narrow modal-enter">
            <h2 id="del-cat-title" class="modal-title">删除分类“{deletingTarget.name}”？</h2>
            <p class="muted-text">
              删除后该分类不再出现在新记账选项中；历史账目仍保留当时的“{deletingTarget.name}”快照名称。
            </p>
            <div class="modal-footer">
              <button
                type="button"
                class="btn btn-secondary"
                disabled={submitting}
                onClick={() => {
                  setDeletingTarget(null);
                  setDeletingBaseRevision(null);
                }}
              >
                取消
              </button>
              <button
                type="button"
                class="btn btn-danger"
                disabled={submitting}
                onClick={() => handleDelete(deletingTarget.id)}
              >
                确认删除
              </button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}
