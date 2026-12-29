import { useEffect, useRef, useState } from "preact/hooks";

import { IconLock } from "../components/SvgIcons";
import { formatIpcError, ipc } from "../ipc/client";
import type { BootstrapState, UnlockFlowState, UnlockMethod } from "../ipc/types";

interface LockPageProps {
  unlockFlow: UnlockFlowState;
  busy: boolean;
  error: string | null;
  onUnlockPassword: (password: string) => Promise<boolean>;
  onUnlockRecovery: (recoveryKey: string) => Promise<boolean>;
  onTriggerBiometric: () => Promise<boolean>;
  onSwitchMethod: (method: UnlockMethod) => Promise<void>;
  onRestored: (boot: BootstrapState) => Promise<void>;
}

/**
 * Unified 3-path OR unlock screen implementing `IMP-002` & `IMP-005`:
 * - Automatically invokes Windows Hello when enabled & available.
 * - Falls back to password input and auto-focuses the field on 3 failures, cancel, or unavailable.
 */
export function LockPage({
  unlockFlow,
  busy,
  error,
  onUnlockPassword,
  onUnlockRecovery,
  onTriggerBiometric,
  onSwitchMethod,
  onRestored,
}: LockPageProps) {
  const [password, setPassword] = useState("");
  const [recoveryKey, setRecoveryKey] = useState("");
  const [autoPrompted, setAutoPrompted] = useState(false);
  const [restoreOpen, setRestoreOpen] = useState(false);
  const [backupPath, setBackupPath] = useState("");
  const [backupPassword, setBackupPassword] = useState("");
  const [newAppPassword, setNewAppPassword] = useState("");
  const [restoreError, setRestoreError] = useState<string | null>(null);
  const [restoring, setRestoring] = useState(false);
  const [restoredRecoveryKey, setRestoredRecoveryKey] = useState<string | null>(null);
  const [preservedPath, setPreservedPath] = useState<string | null>(null);
  const [importWarnings, setImportWarnings] = useState<string[]>([]);
  const [launchAuthReset, setLaunchAuthReset] = useState(false);
  const [pendingRestoreBoot, setPendingRestoreBoot] = useState<BootstrapState | null>(null);
  const passwordInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (unlockFlow.should_auto_prompt_biometric && !autoPrompted && !busy) {
      setAutoPrompted(true);
      void onTriggerBiometric();
    }
  }, [unlockFlow.should_auto_prompt_biometric, autoPrompted, busy, onTriggerBiometric]);

  useEffect(() => {
    if (unlockFlow.focus_password_input && unlockFlow.active_method === "password") {
      passwordInputRef.current?.focus();
    }
  }, [unlockFlow.focus_password_input, unlockFlow.active_method, unlockFlow.biometric_fallback_active]);

  async function handleSubmit(e: Event): Promise<void> {
    e.preventDefault();
    if (busy) return;
    if (unlockFlow.active_method === "password") {
      const ok = await onUnlockPassword(password);
      if (ok) setPassword("");
    } else {
      const ok = await onUnlockRecovery(recoveryKey);
      if (ok) setRecoveryKey("");
    }
  }

  async function handleRestore(): Promise<void> {
    setRestoreError(null);
    if (!backupPath.trim()) {
      setRestoreError("请先选择加密备份文件。");
      return;
    }
    if (newAppPassword.length < 8) {
      setRestoreError("新主密码长度至少需要 8 个字符。");
      return;
    }
    setRestoring(true);
    try {
      const res = await ipc.restoreFromBackup(
        backupPath.trim(),
        backupPassword,
        newAppPassword,
        false,
      );
      setRestoredRecoveryKey(res.new_recovery_key);
      setPreservedPath(res.preserved_generation_path);
      setImportWarnings(res.import_warnings ?? []);
      setLaunchAuthReset(Boolean(res.launch_auth_reset_to_required));
      setPendingRestoreBoot(res.bootstrap);
    } catch (err) {
      setRestoreError(formatIpcError(err));
    } finally {
      setRestoring(false);
    }
  }

  if (restoredRecoveryKey && pendingRestoreBoot) {
    return (
      <main class="center-screen">
        <div class="center-card security-card">
          <IconLock />
          <h1 class="title">恢复完成，请保存新恢复密钥</h1>
          <p class="muted-text">新代次已生成独立密钥信封，请妥善保存以下 58 位恢复密钥：</p>
          <div class="recovery-key-box">{restoredRecoveryKey}</div>
          {preservedPath && (
            <div class="alert alert-warning path-wrap">
              {`原加密账本目录与指针已完整保全至：${preservedPath}。请确认新账本正常打开后再手动清理。`}
            </div>
          )}
          {importWarnings.length > 0 && (
            <div class="alert alert-warning path-wrap">
              <div>跨端历史数据转换提示：</div>
              {importWarnings.map((w, i) => (
                <div key={i}>{`· ${w}`}</div>
              ))}
            </div>
          )}
          {launchAuthReset && (
            <div class="alert alert-info">
              为与本设备当前安全状态一致，已将“每次启动要求解锁”重置为开启；如需免解锁启动，请在进入账本后前往“设置”重新调整。
            </div>
          )}
          {!pendingRestoreBoot.unlocked && (
            <div class="alert alert-warning">
              恢复已完成；由于恢复期间收到锁定请求，当前会话保持锁定。请先保存新恢复密钥，再返回解锁。
            </div>
          )}
          <button
            type="button"
            class="btn btn-primary"
            onClick={() => {
              const boot = pendingRestoreBoot;
              setRestoredRecoveryKey(null);
              setPreservedPath(null);
              setImportWarnings([]);
              setLaunchAuthReset(false);
              setPendingRestoreBoot(null);
              setRestoreOpen(false);
              void onRestored(boot);
            }}
          >
            {pendingRestoreBoot.unlocked ? "我已保存，进入账本" : "我已保存，前往解锁"}
          </button>
        </div>
      </main>
    );
  }

  if (restoreOpen) {
    return (
      <main class="center-screen">
        <div class="center-card security-card">
          <IconLock />
          <h1 class="title">从加密备份恢复</h1>
          <div class="alert alert-warning">
            锁定状态下无法生成恢复前安全副本；恢复切换后，原加密账本目录与指针将完整迁至独立保全目录，不会自动删除。
          </div>
          <div class="form-stack">
            <div class="field-row-inline">
              <input
                class="input"
                type="text"
                placeholder="备份文件路径"
                value={backupPath}
                onInput={(e) => setBackupPath((e.currentTarget as HTMLInputElement).value)}
              />
              <button
                type="button"
                class="btn btn-secondary"
                onClick={() => {
                  void ipc.pickBackupFile().then((p) => {
                    if (p) setBackupPath(p);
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
              value={backupPassword}
              onInput={(e) => setBackupPassword((e.currentTarget as HTMLInputElement).value)}
            />
            <input
              class="input"
              type="password"
              placeholder="新主密码（至少 8 位）"
              value={newAppPassword}
              onInput={(e) => setNewAppPassword((e.currentTarget as HTMLInputElement).value)}
            />
          </div>
          {restoreError && <div class="alert alert-danger">{restoreError}</div>}
          <div class="security-actions">
            <button
              type="button"
              class="btn btn-secondary"
              disabled={restoring}
              onClick={() => setRestoreOpen(false)}
            >
              返回解锁
            </button>
            <button
              type="button"
              class="btn btn-primary"
              disabled={restoring}
              onClick={() => void handleRestore()}
            >
              {restoring ? "恢复中…" : "确认恢复"}
            </button>
          </div>
        </div>
      </main>
    );
  }

  return (
    <main class="center-screen">
      <div class="center-card security-card">
        <IconLock />
        <h1 class="title">账本已锁定</h1>
        <p class="muted-text">加密数据库连接已释放，验证身份后方可查看与记账。</p>

        {unlockFlow.biometric_enabled &&
          unlockFlow.biometric_available &&
          !unlockFlow.biometric_fallback_active && (
            <button
              type="button"
              class="btn btn-primary"
              disabled={busy}
              onClick={() => void onTriggerBiometric()}
            >
              {unlockFlow.biometric_attempt_in_flight
                ? "正在等待 Windows Hello…"
                : "使用 Windows Hello 解锁"}
            </button>
          )}

        <div class="tab-bar">
          <button
            type="button"
            class={unlockFlow.active_method === "password" ? "tab-btn tab-btn-active" : "tab-btn"}
            onClick={() => void onSwitchMethod("password")}
          >
            主密码
          </button>
          <button
            type="button"
            class={
              unlockFlow.active_method === "recovery_key" ? "tab-btn tab-btn-active" : "tab-btn"
            }
            onClick={() => void onSwitchMethod("recovery_key")}
          >
            58 位恢复密钥
          </button>
        </div>

        <form class="form-stack" onSubmit={(e) => void handleSubmit(e)}>
          {unlockFlow.active_method === "password" ? (
            <input
              ref={passwordInputRef}
              class="input"
              type="password"
              aria-label="主密码"
              placeholder="输入主密码"
              value={password}
              onInput={(e) => setPassword((e.currentTarget as HTMLInputElement).value)}
            />
          ) : (
            <input
              class="input recovery-input"
              type="text"
              aria-label="58 位恢复密钥"
              placeholder="输入 58 位 Base32 恢复密钥"
              value={recoveryKey}
              onInput={(e) => setRecoveryKey((e.currentTarget as HTMLInputElement).value)}
            />
          )}

          {unlockFlow.last_notice && (
            <div class="alert alert-warning">{unlockFlow.last_notice}</div>
          )}
          {error && <div class="alert alert-danger">{error}</div>}

          <button type="submit" class="btn btn-primary" disabled={busy}>
            {busy ? "正在验证…" : "解锁账本"}
          </button>
        </form>

        <button
          type="button"
          class="btn-link"
          onClick={() => setRestoreOpen(true)}
        >
          无法解锁？从加密备份恢复
        </button>
      </div>
    </main>
  );
}
