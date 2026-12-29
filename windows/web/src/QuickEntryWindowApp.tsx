import { useEffect, useState } from "preact/hooks";

import { QuickEntryModal } from "./components/QuickEntryModal";
import { BrandLogo } from "./components/SvgIcons";
import {
  formatIpcError,
  ipc,
  listenLedgerChanged,
  listenSessionLocked,
  listenThemeChanged,
} from "./ipc/client";
import type { BootstrapState, UnlockMethod } from "./ipc/types";
import { LockPage } from "./pages/LockPage";
import { applyThemeToDocument } from "./state/store";

export function isQuickEntryWindowUrl(search: string): boolean {
  return new URLSearchParams(search).get("window") === "quick-entry";
}

/**
 * R03/R04: Synchronously transitions the standalone quick-entry window to locked state so
 * QuickEntryModal unmounts and clears any amount/note draft immediately on lock broadcast.
 */
export function applySessionLockedToBootstrap(prev: BootstrapState | null): BootstrapState | null {
  if (!prev) return null;
  return {
    ...prev,
    unlocked: false,
    today: null,
  };
}

/**
 * R03: Merges a read-only bootstrap refresh after a lock broadcast without ever re-unlocking.
 */
export function mergeLockedBootstrapSnapshot(
  prev: BootstrapState | null,
  next: BootstrapState,
): BootstrapState {
  if (!next.unlocked) return next;
  return {
    ...(prev ?? next),
    initialized: next.initialized,
    recovery_needed: next.recovery_needed,
    recovery_message: next.recovery_message,
    theme: next.theme,
    unlock_flow: next.unlock_flow,
    biometric_available: next.biometric_available,
    auto_lock_minutes: next.auto_lock_minutes,
    unlocked: false,
    today: null,
  };
}

/**
 * On-demand lightweight quick-entry window entry point (`460x560`).
 * Implements `IMP-002`/`IMP-005` (auto Windows Hello + 3-strike password fallback)
 * and destroys itself on save/cancel/Esc to free renderer memory.
 */
export function QuickEntryWindowApp() {
  const [boot, setBoot] = useState<BootstrapState | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [ledgerSyncTick, setLedgerSyncTick] = useState(0);

  async function refreshBootstrap(keepLocked = false): Promise<void> {
    try {
      const next = await ipc.bootstrap();
      applyThemeToDocument(next.theme);
      setBoot((prev) => (keepLocked ? mergeLockedBootstrapSnapshot(prev, next) : next));
      setError(null);
    } catch (err) {
      setError(formatIpcError(err));
    }
  }

  useEffect(() => {
    if (boot === null) return;
    void ipc.setContentProtected(!boot.unlocked).catch(() => {});
  }, [boot?.unlocked]);

  useEffect(() => {
    void refreshBootstrap(false);
    let unsubTheme: (() => void) | null = null;
    let unsubLock: (() => void) | null = null;
    let unsubLedger: (() => void) | null = null;
    void listenThemeChanged((theme) => {
      applyThemeToDocument(theme);
      setBoot((prev) => (prev ? { ...prev, theme } : prev));
    }).then((fn) => {
      unsubTheme = fn;
    });
    void listenLedgerChanged(() => {
      setLedgerSyncTick((n) => n + 1);
    }).then((fn) => {
      unsubLedger = fn;
    });
    void listenSessionLocked(() => {
      // Immediately clear draft UI & re-enable capture protection without triggering auto-unlock.
      setBoot((prev) => applySessionLockedToBootstrap(prev));
      setBusy(false);
      setError(null);
      void ipc.setContentProtected(true).catch(() => {});
      void refreshBootstrap(true);
    }).then((fn) => {
      unsubLock = fn;
    });
    return () => {
      if (unsubTheme) unsubTheme();
      if (unsubLedger) unsubLedger();
      if (unsubLock) unsubLock();
    };
  }, []);

  function closeWindow(): void {
    void ipc.closeQuickEntryWindow();
  }

  async function handleUnlockPassword(password: string): Promise<boolean> {
    setBusy(true);
    setError(null);
    try {
      const res = await ipc.unlockWithPassword(password);
      applyThemeToDocument(res.bootstrap.theme);
      setBoot(res.bootstrap);
      if (res.error) setError(formatIpcError(res.error));
      return res.unlocked;
    } catch (err) {
      setError(formatIpcError(err));
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function handleUnlockRecovery(recoveryKey: string): Promise<boolean> {
    setBusy(true);
    setError(null);
    try {
      const res = await ipc.unlockWithRecoveryKey(recoveryKey);
      applyThemeToDocument(res.bootstrap.theme);
      setBoot(res.bootstrap);
      if (res.error) setError(formatIpcError(res.error));
      return res.unlocked;
    } catch (err) {
      setError(formatIpcError(err));
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function handleTriggerBiometric(): Promise<boolean> {
    setBusy(true);
    setError(null);
    try {
      const res = await ipc.beginWindowsHelloUnlock();
      applyThemeToDocument(res.bootstrap.theme);
      setBoot(res.bootstrap);
      if (res.error) setError(formatIpcError(res.error));
      return res.unlocked;
    } catch (err) {
      setError(formatIpcError(err));
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function handleSwitchMethod(method: UnlockMethod): Promise<void> {
    try {
      const flow = await ipc.switchUnlockMethod(method);
      setBoot((prev) => (prev ? { ...prev, unlock_flow: flow } : prev));
      setError(null);
    } catch {
      // ignore
    }
  }

  if (!boot) {
    return (
      <main class="center-screen">
        <div class="center-card">
          <BrandLogo />
          <p class="muted-text">{error ?? "正在打开快速记账…"}</p>
          <button type="button" class="btn btn-secondary" onClick={closeWindow}>
            关闭
          </button>
        </div>
      </main>
    );
  }

  if (!boot.initialized || boot.recovery_needed) {
    return (
      <main class="center-screen">
        <div class="center-card">
          <BrandLogo />
          <h1 class="title">Abacus</h1>
          <p class="muted-text">请先打开主窗口完成初始化或恢复。</p>
          <button type="button" class="btn btn-primary" onClick={closeWindow}>
            关闭
          </button>
        </div>
      </main>
    );
  }

  if (!boot.unlocked) {
    return (
      <LockPage
        unlockFlow={boot.unlock_flow}
        busy={busy}
        error={error}
        onUnlockPassword={handleUnlockPassword}
        onUnlockRecovery={handleUnlockRecovery}
        onTriggerBiometric={handleTriggerBiometric}
        onSwitchMethod={handleSwitchMethod}
        onRestored={async (next) => {
          applyThemeToDocument(next.theme);
          setBoot(next);
        }}
      />
    );
  }

  return (
    <div class="quick-entry-standalone">
      <QuickEntryModal
        standalone
        defaultDate={boot.today ?? ""}
        initialTab="expense"
        syncTrigger={ledgerSyncTick}
        onClose={closeWindow}
        onCommitted={async () => {
          closeWindow();
        }}
      />
    </div>
  );
}
