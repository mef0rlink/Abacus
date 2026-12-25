import { useEffect, useMemo, useState } from "preact/hooks";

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
import { AbacusStore, applyThemeToDocument, type AppState, type SessionPhase } from "./state/store";
import { useEscapeLayer } from "./utils/escStack";
import { formatKindLabel, formatYuan, generateIdempotencyKey } from "./utils/format";

export const APP_META = {
  name: "Abacus",
  stage: "P7",
  currency: "CNY",
  locale: "zh-Hans",
} as const;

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
  const [editingTx, setEditingTx] = useState<TransactionItemDto | null>(null);
  const [deletingTx, setDeletingTx] = useState<TransactionItemDto | null>(null);
  const [restoringGroup, setRestoringGroup] = useState<TrashGroupItemDto | null>(null);
  const [purgingGroup, setPurgingGroup] = useState<TrashGroupItemDto | null>(null);
  const [purgeBusy, setPurgeBusy] = useState(false);
  const [purgeError, setPurgeError] = useState<string | null>(null);
  const [settingsModalOpen, setSettingsModalOpen] = useState(false);
  const [recoveryRestoreOpen, setRecoveryRestoreOpen] = useState(false);
  const [recPath, setRecPath] = useState("");
  const [recBackupPw, setRecBackupPw] = useState("");
  const [recNewAppPw, setRecNewAppPw] = useState("");
  const [recBusy, setRecBusy] = useState(false);
  const [recError, setRecError] = useState<string | null>(null);
  const [recNewKey, setRecNewKey] = useState<string | null>(null);
  const [recPendingBoot, setRecPendingBoot] = useState<import("./ipc/types").BootstrapState | null>(null);
  const [searchFocusTick, setSearchFocusTick] = useState(0);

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
      void store.refreshCurrent();
    }).then((fn) => {
      unlistenLedger = fn;
    });
    void listenThemeChanged((theme) => {
      applyThemeToDocument(theme);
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
      setPurgingGroup(null);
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
    setPurgingGroup(null);
    setPurgeError(null);
  }

  async function confirmPermanentPurge(): Promise<void> {
    if (!purgingGroup || purgeBusy) return;
    setPurgeBusy(true);
    setPurgeError(null);
    try {
      const prepared = await ipc.preparePurgeTrashGroup(purgingGroup.group_id);
      await ipc.commitPlan(prepared.plan_token, generateIdempotencyKey("purge"), false);
      setPurgingGroup(null);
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
            <button
              type="button"
              class="btn btn-primary"
              onClick={() => {
                const boot = recPendingBoot;
                setRecNewKey(null);
                setRecPendingBoot(null);
                setRecoveryRestoreOpen(false);
                void store.applyRestoredBootstrap(boot);
              }}
            >
              进入账本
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
            onStartEdit={(tx) => setEditingTx(tx)}
            onStartDelete={(tx) => setDeletingTx(tx)}
          />
        )}
        {state.route === "budgets" && (
          <BudgetsPage
            data={state.budgets}
            today={state.today}
            loading={state.pageLoading}
            error={state.pageError}
            onRefresh={() => store.refreshCurrent()}
            onStartExtend={(budget) => setExtendingBudget(budget)}
          />
        )}
        {state.route === "funds" && (
          <FundsPage
            data={state.funds}
            loading={state.pageLoading}
            error={state.pageError}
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
            loading={state.pageLoading}
            error={state.pageError}
            onRefresh={() => store.refreshCurrent()}
          />
        )}
        {state.route === "recurring" && (
          <RecurringPage
            data={state.recurring}
            today={state.today}
            loading={state.pageLoading}
            error={state.pageError}
            onRefresh={() => store.refreshCurrent()}
            onModalOpenChange={setSettingsModalOpen}
          />
        )}
        {state.route === "trash" && (
          <TrashPage
            data={state.trash}
            loading={state.pageLoading}
            error={state.pageError}
            onRetry={() => void store.refreshCurrent()}
            onRestore={(group) => setRestoringGroup(group)}
            onPurge={(group) => {
              setPurgeError(null);
              setPurgingGroup(group);
            }}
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
          tx={editingTx}
          today={state.today}
          baseRevision={state.ledger?.revision ?? null}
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
          prepare={(repls, rev) =>
            ipc.prepareRestoreTrashGroup({
              group_id: restoringGroup.group_id,
              replacement_selections: repls,
              expected_revision: rev,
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
            {purgeError && <div class="alert alert-danger">{purgeError}</div>}
            <div class="modal-footer">
              <button
                type="button"
                class="btn btn-secondary"
                disabled={purgeBusy}
                onClick={() => {
                  setPurgingGroup(null);
                  setPurgeError(null);
                }}
              >
                取消
              </button>
              <button
                type="button"
                class="btn btn-danger"
                disabled={purgeBusy}
                onClick={() => void confirmPermanentPurge()}
              >
                {purgeBusy ? "删除中…" : "确认永久删除"}
              </button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}
