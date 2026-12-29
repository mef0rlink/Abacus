import { useEffect, useMemo, useRef, useState } from "preact/hooks";

import { AppShell } from "./components/AppShell";
import { BudgetExtendDialog } from "./components/BudgetExtendDialog";
import { FundRecoveryDialog } from "./components/FundRecoveryDialog";
import { ImpactConfirmDialog } from "./components/ImpactConfirmDialog";
import { QuickEntryModal } from "./components/QuickEntryModal";
import { BrandLogo, IconLock } from "./components/SvgIcons";
import { TransactionEditModal } from "./components/TransactionEditModal";
import { formatIpcError, ipc, listenLedgerChanged, listenSessionLocked, listenThemeChanged } from "./ipc/client";
import type {
  BudgetDetailDto,
  PurgeTrashGroupPreviewDto,
  TransactionItemDto,
  TransactionKind,
  TransferHistoryItemDto,
  TrashGroupItemDto,
} from "./ipc/types";
import { BudgetsPage } from "./pages/BudgetsPage";
import { CategoriesPage } from "./pages/CategoriesPage";
import { FundsPage } from "./pages/FundsPage";
import { LedgerPage } from "./pages/LedgerPage";
import { LockPage } from "./pages/LockPage";
import { OnboardingPage } from "./pages/OnboardingPage";
import { OverviewPage } from "./pages/OverviewPage";
import { RecurringPage } from "./pages/RecurringPage";
import { SettingsPage } from "./pages/SettingsPage";
import { StatisticsPage } from "./pages/StatisticsPage";
import { TrashPage } from "./pages/TrashPage";
import { AbacusStore, type AppState, type SessionPhase } from "./state/store";
import { useEscapeLayer } from "./utils/escStack";
import { formatKindLabel, formatYuan, generateIdempotencyKey, isPositiveCents } from "./utils/format";

export const APP_META = {
  name: "Abacus",
  stage: "P7",
  currency: "CNY",
  locale: "zh-Hans",
} as const;

export interface FrozenTransactionEditSession {
  tx: TransactionItemDto;
  baseRevision: number | null;
}

export function createFrozenTransactionEditSession(
  tx: TransactionItemDto,
  ledgerRevision: number | null,
): FrozenTransactionEditSession {
  return {
    tx,
    baseRevision: ledgerRevision,
  };
}

/**
 * Guard global Ctrl+K/Cmd+K shortcut so any open modal/dialog is never silently reset (W02).
 */
export function shouldOpenQuickEntryShortcut(
  phase: SessionPhase,
  quickEntryOpen: boolean,
  otherDialogOpen: boolean,
): boolean {
  return phase === "ready" && !quickEntryOpen && !otherDialogOpen;
}

export function App() {
  const store = useMemo(() => new AbacusStore(), []);
  const [state, setState] = useState<AppState>(() => store.getState());
  const [quickEntryOpen, setQuickEntryOpen] = useState(false);
  const [quickEntryTab, setQuickEntryTab] = useState<TransactionKind>("expense");
  const [refundExpenseId, setRefundExpenseId] = useState<string | null>(null);
  const [recoveryTransfer, setRecoveryTransfer] = useState<TransferHistoryItemDto | null>(null);
  const [extendingBudget, setExtendingBudget] = useState<BudgetDetailDto | null>(null);
  const [editingTx, setEditingTx] = useState<FrozenTransactionEditSession | null>(null);
  const [deletingTx, setDeletingTx] = useState<TransactionItemDto | null>(null);
  const [restoringGroup, setRestoringGroup] = useState<TrashGroupItemDto | null>(null);
  const [purgingGroup, setPurgingGroup] = useState<TrashGroupItemDto | null>(null);
  const [purgePreview, setPurgePreview] = useState<PurgeTrashGroupPreviewDto | null>(null);
  const [purgePreviewLoading, setPurgePreviewLoading] = useState(false);
  const [purgeEvacTarget, setPurgeEvacTarget] = useState<string>("");
  const [purgeBusy, setPurgeBusy] = useState(false);
  const [purgeError, setPurgeError] = useState<string | null>(null);
  const purgePreviewSeqRef = useRef(0);
  const [settingsModalOpen, setSettingsModalOpen] = useState(false);
  const [recoveryRestoreOpen, setRecoveryRestoreOpen] = useState(false);
  const [recPath, setRecPath] = useState("");
  const [recBackupPw, setRecBackupPw] = useState("");
  const [recNewAppPw, setRecNewAppPw] = useState("");
  const [recBusy, setRecBusy] = useState(false);
  const [recError, setRecError] = useState<string | null>(null);
  const [recNewKey, setRecNewKey] = useState<string | null>(null);
  const [recPreservedPath, setRecPreservedPath] = useState<string | null>(null);
  const [recLaunchAuthReset, setRecLaunchAuthReset] = useState(false);
  const [recPendingBoot, setRecPendingBoot] = useState<import("./ipc/types").BootstrapState | null>(null);
  const [searchFocusTick, setSearchFocusTick] = useState(0);
  const [ledgerSyncTick, setLedgerSyncTick] = useState(0);

  const anyOtherDialogOpen =
    recoveryTransfer !== null ||
    extendingBudget !== null ||
    editingTx !== null ||
    deletingTx !== null ||
    restoringGroup !== null ||
    purgingGroup !== null ||
    settingsModalOpen;

  useEffect(() => {
    const unsub = store.subscribe(setState);
    void store.bootstrap();
    let unlistenLock: (() => void) | null = null;
    let unlistenLedger: (() => void) | null = null;
    let unlistenTheme: (() => void) | null = null;
    void listenSessionLocked(() => {
      closeAllDialogs();
      store.handleBackendLocked();
    }).then((fn) => {
      unlistenLock = fn;
    });
    void listenLedgerChanged(() => {
      setLedgerSyncTick((n) => n + 1);
      void store.refreshCurrent();
    }).then((fn) => {
      unlistenLedger = fn;
    });
    void listenThemeChanged((theme) => {
      store.syncExternalTheme(theme);
    }).then((fn) => {
      unlistenTheme = fn;
    });
    return () => {
      unsub();
      if (unlistenLock) unlistenLock();
      if (unlistenLedger) unlistenLedger();
      if (unlistenTheme) unlistenTheme();
    };
  }, [store]);

  useEffect(() => {
    if (state.phase === "locked" || state.phase === "lock_failed") {
      void ipc.setContentProtected(true).catch(() => {});
      return;
    }
    if (state.phase !== "ready") return;
    void ipc.setContentProtected(false).catch(() => {});
    const minutes = state.autoLockMinutes;
    if (minutes < 0) return;

    if (minutes === 0) {
      const onVis = () => {
        if (document.hidden) {
          closeAllDialogs();
          void store.lock();
        }
      };
      document.addEventListener("visibilitychange", onVis);
      return () => document.removeEventListener("visibilitychange", onVis);
    }

    let timer: number | undefined;
    const resetTimer = () => {
      if (timer !== undefined) window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        closeAllDialogs();
        void store.lock();
      }, minutes * 60_000);
    };
    resetTimer();
    const events = ["mousedown", "keydown", "mousemove", "touchstart"] as const;
    for (const ev of events) window.addEventListener(ev, resetTimer, { passive: true });
    return () => {
      if (timer !== undefined) window.clearTimeout(timer);
      for (const ev of events) window.removeEventListener(ev, resetTimer);
    };
  }, [state.phase, state.autoLockMinutes, store]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "l") {
        if (state.phase === "ready") {
          e.preventDefault();
          closeAllDialogs();
          void store.lock();
        }
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        if (state.phase === "ready") {
          e.preventDefault();
          if (shouldOpenQuickEntryShortcut(state.phase, quickEntryOpen, anyOtherDialogOpen)) {
            setQuickEntryTab("expense");
            setRefundExpenseId(null);
            setQuickEntryOpen(true);
          }
        }
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
        if (state.phase === "ready" && state.route === "ledger" && !quickEntryOpen && !anyOtherDialogOpen) {
          e.preventDefault();
          setSearchFocusTick((n) => n + 1);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [state.phase, state.route, quickEntryOpen, anyOtherDialogOpen, store]);

  useEscapeLayer(purgingGroup !== null, () => {
    if (!purgeBusy) {
      purgePreviewSeqRef.current += 1;
      setPurgingGroup(null);
      setPurgePreview(null);
      setPurgePreviewLoading(false);
      setPurgeError(null);
    }
  });

  useEscapeLayer(recoveryRestoreOpen, () => {
    if (!recBusy) {
      setRecoveryRestoreOpen(false);
      setRecError(null);
    }
  });

  function openQuickEntry(tab: TransactionKind = "expense", expId: string | null = null): void {
    setQuickEntryTab(tab);
    setRefundExpenseId(expId);
    setQuickEntryOpen(true);
  }

  function closeAllDialogs(): void {
    setQuickEntryOpen(false);
    setRefundExpenseId(null);
    setRecoveryTransfer(null);
    setExtendingBudget(null);
    setEditingTx(null);
    setDeletingTx(null);
    setRestoringGroup(null);
    purgePreviewSeqRef.current += 1;
    setPurgingGroup(null);
    setPurgePreview(null);
    setPurgePreviewLoading(false);
    setPurgeError(null);
  }

  function openPurgeDialog(group: TrashGroupItemDto): void {
    const seq = purgePreviewSeqRef.current + 1;
    purgePreviewSeqRef.current = seq;
    setPurgeError(null);
    setPurgePreview(null);
    setPurgeEvacTarget("");
    setPurgePreviewLoading(true);
    setPurgingGroup(group);
    void ipc
      .previewPurgeTrashGroup(group.group_id)
      .then((prev) => {
        if (purgePreviewSeqRef.current !== seq) return;
        setPurgePreview(prev);
        if (prev.requires_evacuation) {
          setPurgeEvacTarget(prev.unallocated_pool_id);
        }
      })
      .catch((err) => {
        if (purgePreviewSeqRef.current !== seq) return;
        setPurgeError(formatIpcError(err));
      })
      .finally(() => {
        if (purgePreviewSeqRef.current === seq) {
          setPurgePreviewLoading(false);
        }
      });
  }

  async function confirmPermanentPurge(): Promise<void> {
    if (!purgingGroup || purgeBusy || purgePreviewLoading) return;
    if (purgePreview?.requires_evacuation && !purgeEvacTarget) {
      setPurgeError("请先选择剩余预算余额的迁出目标资金池。");
      return;
    }
    setPurgeBusy(true);
    setPurgeError(null);
    try {
      const evac = purgePreview?.requires_evacuation ? purgeEvacTarget : null;
      const prepared = await ipc.preparePurgeTrashGroup(purgingGroup.group_id, evac);
      await ipc.commitPlan(prepared.plan_token, generateIdempotencyKey("purge"), false);
      setPurgingGroup(null);
      setPurgePreview(null);
      await store.refreshCurrent();
    } catch (err) {
      setPurgeError(formatIpcError(err));
    } finally {
      setPurgeBusy(false);
    }
  }

  if (state.phase === "loading") {
    return (
      <main class="center-screen">
        <div class="center-card">
          <BrandLogo />
          <h1 class="title">{APP_META.name}</h1>
          <p class="muted-text">正在打开本地加密账本…</p>
        </div>
      </main>
    );
  }

  if (state.phase === "needs_setup") {
    return (
      <OnboardingPage
        biometricAvailable={state.biometricAvailable}
        initialTheme={state.theme}
        initialToday={state.today}
        busy={state.unlockBusy}
        error={state.unlockError}
        onComplete={(req) => store.completeOnboarding(req)}
        onRestored={(boot) => store.applyRestoredBootstrap(boot)}
      />
    );
  }

  if (state.phase === "lock_failed") {
    return (
      <main class="center-screen">
        <div class="center-card security-card">
          <IconLock />
          <h1 class="title">锁定失败</h1>
          <div class="alert alert-danger">
            敏感界面已遮蔽，但后端加密数据库连接尚未确认释放：{state.lockErrorMessage ?? "未知错误"}
          </div>
          <button type="button" class="btn btn-primary" onClick={() => void store.lock()}>
            重试锁定
          </button>
        </div>
      </main>
    );
  }

  if (state.phase === "recovery_needed") {
    if (recNewKey && recPendingBoot) {
      return (
        <main class="center-screen">
          <div class="center-card security-card">
            <BrandLogo />
            <h1 class="title">恢复完成，请保存新恢复密钥</h1>
            <div class="recovery-key-box">{recNewKey}</div>
            {recPreservedPath && (
              <div class="alert alert-warning path-wrap">
                {`原账本加密目录与指针已完整保全至：${recPreservedPath}。请确认新账本正常后再手动清理。`}
              </div>
            )}
            {recLaunchAuthReset && (
              <div class="alert alert-info">
                为与本设备当前安全状态一致，已将“每次启动要求解锁”重置为开启；如需免解锁启动，请在进入账本后前往“设置”重新调整。
              </div>
            )}
            {!recPendingBoot.unlocked && (
              <div class="alert alert-warning">
                恢复已完成；由于恢复期间收到锁定请求，当前会话保持锁定。请先保存新恢复密钥，再返回解锁。
              </div>
            )}
            <button
              type="button"
              class="btn btn-primary"
              onClick={() => {
                const boot = recPendingBoot;
                setRecNewKey(null);
                setRecPreservedPath(null);
                setRecLaunchAuthReset(false);
                setRecPendingBoot(null);
                setRecoveryRestoreOpen(false);
                void store.applyRestoredBootstrap(boot);
              }}
            >
              {recPendingBoot.unlocked ? "进入账本" : "我已保存，前往解锁"}
            </button>
          </div>
        </main>
      );
    }
    return (
      <main class="center-screen">
        <div class="center-card security-card">
          <BrandLogo />
          <h1 class="title">需要恢复账本</h1>
          <div class="alert alert-danger">{state.errorMessage ?? "账本数据状态异常"}</div>
          {recoveryRestoreOpen ? (
            <div class="form-stack">
              <div class="field-row-inline">
                <input
                  class="input"
                  type="text"
                  placeholder="备份文件路径 (.abacusbackup)"
                  value={recPath}
                  onInput={(e) => setRecPath((e.currentTarget as HTMLInputElement).value)}
                />
                <button
                  type="button"
                  class="btn btn-secondary"
                  onClick={() => {
                    void ipc.pickBackupFile().then((p) => {
                      if (p) setRecPath(p);
                    });
                  }}
                >
                  浏览
                </button>
              </div>
              <input
                class="input"
                type="password"
                placeholder="备份密码"
                value={recBackupPw}
                onInput={(e) => setRecBackupPw((e.currentTarget as HTMLInputElement).value)}
              />
              <input
                class="input"
                type="password"
                placeholder="设置新主密码（至少 8 位）"
                value={recNewAppPw}
                onInput={(e) => setRecNewAppPw((e.currentTarget as HTMLInputElement).value)}
              />
              {recError && <div class="alert alert-danger">{recError}</div>}
              <div class="security-actions">
                <button
                  type="button"
                  class="btn btn-secondary"
                  disabled={recBusy}
                  onClick={() => {
                    setRecoveryRestoreOpen(false);
                    setRecError(null);
                  }}
                >
                  取消
                </button>
                <button
                  type="button"
                  class="btn btn-primary"
                  disabled={recBusy}
                  onClick={() => {
                    if (!recPath.trim() || recNewAppPw.length < 8) {
                      setRecError("请选择备份文件并输入至少 8 位新主密码。");
                      return;
                    }
                    setRecBusy(true);
                    setRecError(null);
                    void ipc
                      .restoreFromBackup(recPath.trim(), recBackupPw, recNewAppPw, false)
                      .then((res) => {
                        setRecNewKey(res.new_recovery_key);
                        setRecPreservedPath(res.preserved_generation_path);
                        setRecLaunchAuthReset(Boolean(res.launch_auth_reset_to_required));
                        setRecPendingBoot(res.bootstrap);
                      })
                      .catch((err) => setRecError(formatIpcError(err)))
                      .finally(() => setRecBusy(false));
                  }}
                >
                  {recBusy ? "恢复中…" : "确认恢复"}
                </button>
              </div>
            </div>
          ) : (
            <div class="security-actions">
              <button
                type="button"
                class="btn btn-primary"
                onClick={() => setRecoveryRestoreOpen(true)}
              >
                从加密备份恢复
              </button>
              <button type="button" class="btn btn-secondary" onClick={() => void store.bootstrap()}>
                重新检测
              </button>
            </div>
          )}
        </div>
      </main>
    );
  }

  if (state.phase === "locked") {
    return (
      <LockPage
        unlockFlow={state.unlockFlow}
        busy={state.unlockBusy}
        error={state.unlockError}
        onUnlockPassword={(pw) => store.unlockWithPassword(pw)}
        onUnlockRecovery={(rk) => store.unlockWithRecoveryKey(rk)}
        onTriggerBiometric={() => store.beginWindowsHelloUnlock()}
        onSwitchMethod={(m) => store.switchUnlockMethod(m)}
        onRestored={(boot) => store.applyRestoredBootstrap(boot)}
      />
    );
  }

  if (state.phase === "error") {
    return (
      <main class="center-screen">
        <div class="center-card">
          <BrandLogo />
          <h1 class="title">{APP_META.name}</h1>
          <div class="alert alert-danger">{state.errorMessage ?? "初始化失败"}</div>
          <button type="button" class="btn btn-secondary" onClick={() => void store.bootstrap()}>
            重试
          </button>
        </div>
      </main>
    );
  }

  return (
    <>
      <AppShell
        route={state.route}
        theme={state.theme}
        today={state.today}
        onNavigate={(route) => void store.navigate(route)}
        onOpenQuickEntry={() => openQuickEntry("expense", null)}
        onThemeChange={(theme) => void store.setTheme(theme)}
        onLock={() => {
          closeAllDialogs();
          void store.lock();
        }}
      >
        {state.route === "overview" && (
          <OverviewPage
            data={state.overview}
            loading={state.pageLoading}
            error={state.pageError}
            onRetry={() => void store.refreshCurrent()}
            onOpenQuickEntry={() => openQuickEntry("expense", null)}
            onNavigate={(route) => void store.navigate(route)}
          />
        )}
        {state.route === "ledger" && (
          <LedgerPage
            data={state.ledger}
            filter={state.ledgerFilter}
            offset={state.ledgerOffset}
            loading={state.pageLoading}
            error={state.pageError}
            searchFocusTick={searchFocusTick}
            onApplyFilter={(filter) => void store.applyLedgerFilter(filter)}
            onPageChange={(offset) => void store.setLedgerOffset(offset)}
            onRetry={() => void store.refreshCurrent()}
            onStartRefund={(expId) => openQuickEntry("refund", expId)}
            onStartEdit={(tx) =>
              setEditingTx(createFrozenTransactionEditSession(tx, state.ledger?.revision ?? null))
            }
            onStartDelete={(tx) => setDeletingTx(tx)}
          />
        )}
        {state.route === "budgets" && (
          <BudgetsPage
            data={state.budgets}
            today={state.today}
            keyword={state.budgetsKeyword}
            loading={state.pageLoading}
            error={state.pageError}
            onQueryChange={(kw, offset) => void store.setBudgetsQuery(kw, offset)}
            onRefresh={() => store.refreshCurrent()}
            onStartExtend={(budget) => setExtendingBudget(budget)}
          />
        )}
        {state.route === "funds" && (
          <FundsPage
            data={state.funds}
            poolsKeyword={state.fundsPoolsKeyword}
            loading={state.pageLoading}
            error={state.pageError}
            onPoolsQueryChange={(kw, offset) => void store.setFundsPoolsQuery(kw, offset)}
            onRefresh={() => store.refreshCurrent()}
            onStartRecovery={(transfer) => setRecoveryTransfer(transfer)}
          />
        )}
        {state.route === "statistics" && (
          <StatisticsPage
            data={state.statistics}
            granularity={state.statsGranularity}
            anchorDate={state.statsAnchorDate}
            customStart={state.statsCustomStart}
            customEnd={state.statsCustomEnd}
            today={state.today}
            loading={state.pageLoading}
            error={state.pageError}
            onQueryChange={(g, a, cs, ce) => void store.setStatisticsQuery(g, a, cs, ce)}
            onRetry={() => void store.refreshCurrent()}
          />
        )}
        {state.route === "categories" && (
          <CategoriesPage
            data={state.categories}
            keyword={state.categoriesKeyword}
            loading={state.pageLoading}
            error={state.pageError}
            onQueryChange={(kw, offset) => void store.setCategoriesQuery(kw, offset)}
            onRefresh={() => store.refreshCurrent()}
          />
        )}
        {state.route === "recurring" && (
          <RecurringPage
            data={state.recurring}
            today={state.today}
            rulesKeyword={state.recurringRulesKeyword}
            loading={state.pageLoading}
            error={state.pageError}
            onRefresh={() => store.refreshCurrent()}
            onPendingPageChange={(offset) => void store.setRecurringPendingOffset(offset)}
            onRulesQueryChange={(kw, offset) => void store.setRecurringRulesQuery(kw, offset)}
            onModalOpenChange={setSettingsModalOpen}
          />
        )}
        {state.route === "trash" && (
          <TrashPage
            data={state.trash}
            loading={state.pageLoading}
            error={state.pageError}
            onRetry={() => void store.refreshCurrent()}
            onPageChange={(offset) => void store.setTrashOffset(offset)}
            onRestore={(group) => setRestoringGroup(group)}
            onPurge={(group) => openPurgeDialog(group)}
          />
        )}
        {state.route === "settings" && (
          <SettingsPage
            data={state.securitySettings}
            reminderStatus={state.reminderStatus}
            theme={state.theme}
            loading={state.pageLoading}
            error={state.pageError}
            onRetry={() => void store.refreshCurrent()}
            onRefresh={() => store.refreshCurrent()}
            onThemeChange={(theme) => void store.setTheme(theme)}
            onRestored={(boot) => store.applyRestoredBootstrap(boot)}
            onModalOpenChange={setSettingsModalOpen}
          />
        )}
      </AppShell>

      {quickEntryOpen && (
        <QuickEntryModal
          defaultDate={state.today}
          initialTab={quickEntryTab}
          initialRefundExpenseId={refundExpenseId}
          syncTrigger={ledgerSyncTick}
          onTodaySynced={(today) => store.syncToday(today)}
          onClose={() => {
            setQuickEntryOpen(false);
            setRefundExpenseId(null);
          }}
          onCommitted={() => store.refreshCurrent()}
        />
      )}

      {recoveryTransfer && (
        <FundRecoveryDialog
          transfer={recoveryTransfer}
          onClose={() => setRecoveryTransfer(null)}
          onCommitted={() => store.refreshCurrent()}
        />
      )}

      {extendingBudget && (
        <BudgetExtendDialog
          budget={extendingBudget}
          today={state.today}
          onClose={() => setExtendingBudget(null)}
          onCommitted={() => store.refreshCurrent()}
        />
      )}

      {editingTx && (
        <TransactionEditModal
          tx={editingTx.tx}
          today={state.today}
          baseRevision={editingTx.baseRevision}
          onClose={() => setEditingTx(null)}
          onCommitted={() => store.refreshCurrent()}
        />
      )}

      {deletingTx && (
        <ImpactConfirmDialog
          title="移入最近删除"
          subtitle={`${formatKindLabel(deletingTx.kind)} · ${deletingTx.category_name_snapshot} · ${formatYuan(deletingTx.amount_cents)}（保留 30 天，可随时恢复）`}
          confirmLabel="确认删除"
          danger
          loadPreview={() => ipc.previewSoftDeleteTransaction(deletingTx.id)}
          prepare={(repls, rev) =>
            ipc.prepareSoftDeleteTransaction({
              transaction_id: deletingTx.id,
              replacement_selections: repls,
              expected_revision: rev,
            })
          }
          idempotencyPrefix="del-tx"
          onClose={() => setDeletingTx(null)}
          onCommitted={() => store.refreshCurrent()}
        />
      )}

      {restoringGroup && (
        <ImpactConfirmDialog
          title="恢复最近删除项目"
          subtitle="将原子恢复该分组内的全部记录并重算受影响预算余额"
          confirmLabel="确认恢复"
          loadPreview={() => ipc.previewRestoreTrashGroup(restoringGroup.group_id)}
          prepare={(repls, rev, unlinkDeletedBudgets = false) =>
            ipc.prepareRestoreTrashGroup({
              group_id: restoringGroup.group_id,
              replacement_selections: repls,
              expected_revision: rev,
              unlink_deleted_budgets: unlinkDeletedBudgets,
            })
          }
          idempotencyPrefix="rest-grp"
          onClose={() => setRestoringGroup(null)}
          onCommitted={() => store.refreshCurrent()}
        />
      )}

      {purgingGroup && (
        <div class="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="purge-title">
          <div class="modal-card modal-enter">
            <h2 id="purge-title" class="modal-title">确认永久删除？</h2>
            <p class="muted-text">
              永久删除后无法恢复：备注、分类与预算名称将被彻底清除，仅保留去标识化最小经济凭证。
            </p>
            {purgePreviewLoading && <div class="hint-text">正在检查余额与关联依赖…</div>}
            {purgePreview?.has_budget_member &&
              (purgePreview.active_linked_expense_count > 0 ||
                purgePreview.trashed_linked_expense_group_count > 0 ||
                purgePreview.trashed_allocated_income_group_count > 0) && (
                <div class="alert alert-warning">
                  {`关联依赖提醒：活动支出 ${purgePreview.active_linked_expense_count} 笔、回收站支出组 ${purgePreview.trashed_linked_expense_group_count} 个、回收站分配收入组 ${purgePreview.trashed_allocated_income_group_count} 个。清理后仍可在编辑/恢复时一键解除失效关联。`}
                </div>
              )}
            {purgePreview?.requires_evacuation && (
              <div class="form-stack">
                <div class="alert alert-warning">
                  {`预算「${purgePreview.budget_name ?? ""}」仍有剩余正余额 ${formatYuan(purgePreview.remaining_balance_cents)}`}
                  {isPositiveCents(purgePreview.external_funded_remaining_cents)
                    ? `（含已分配收入/外部转入 ${formatYuan(purgePreview.external_funded_remaining_cents)}）`
                    : ""}
                  ，必须先迁出至可用资金池后再永久清理：
                </div>
                <label class="field">
                  <span class="field-label">迁出目标资金池</span>
                  <select
                    class="input"
                    value={purgeEvacTarget}
                    disabled={purgeBusy}
                    onChange={(e) => setPurgeEvacTarget((e.currentTarget as HTMLSelectElement).value)}
                  >
                    <option value={purgePreview.unallocated_pool_id}>未分配资金池</option>
                    <option value={purgePreview.savings_pool_id}>储蓄资金池</option>
                  </select>
                </label>
              </div>
            )}
            {purgeError && <div class="alert alert-danger">{purgeError}</div>}
            <div class="modal-footer">
              <button
                type="button"
                class="btn btn-secondary"
                disabled={purgeBusy}
                onClick={() => {
                  purgePreviewSeqRef.current += 1;
                  setPurgingGroup(null);
                  setPurgePreview(null);
                  setPurgePreviewLoading(false);
                  setPurgeError(null);
                }}
              >
                取消
              </button>
              <button
                type="button"
                class="btn btn-danger"
                disabled={
                  purgeBusy ||
                  purgePreviewLoading ||
                  !purgePreview ||
                  (purgePreview.requires_evacuation && !purgeEvacTarget)
                }
                onClick={() => void confirmPermanentPurge()}
              >
                {purgeBusy
                  ? "处理中…"
                  : purgePreview?.requires_evacuation
                    ? "迁出余额并永久删除"
                    : "确认永久删除"}
              </button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}
