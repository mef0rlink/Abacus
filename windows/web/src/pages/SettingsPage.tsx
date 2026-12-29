import { useEffect, useRef, useState } from "preact/hooks";

import { formatIpcError, ipc } from "../ipc/client";
import type {
  AutoLockInterval,
  BackupFileEntry,
  BackupFrequency,
  BackupPreviewDto,
  BootstrapState,
  ReminderScheduleStatusDto,
  SecuritySettings,
  SecuritySettingsView,
  ThemeMode,
} from "../ipc/types";
import { useEscapeLayer } from "../utils/escStack";

/**
 * R05: Monotonic sequence guard ensuring backup path/password edits invalidate any pending
 * or previously verified restore preview so a stale preview can never authorize another file.
 */
export class RestorePreviewGuard {
  private seq = 0;

  begin(): number {
    this.seq += 1;
    return this.seq;
  }

  invalidate(): void {
    this.seq += 1;
  }

  isCurrent(token: number): boolean {
    return this.seq === token;
  }
}

interface SettingsPageProps {
  data: SecuritySettingsView | null;
  reminderStatus?: ReminderScheduleStatusDto | null;
  theme: ThemeMode;
  loading: boolean;
  error: string | null;
  onRetry: () => void;
  onRefresh: () => Promise<void>;
  onThemeChange: (theme: ThemeMode) => void;
  onRestored: (boot: BootstrapState) => Promise<void>;
  onModalOpenChange: (open: boolean) => void;
}

export function SettingsPage({
  data,
  reminderStatus = null,
  theme,
  loading,
  error,
  onRetry,
  onRefresh,
  onThemeChange,
  onRestored,
  onModalOpenChange,
}: SettingsPageProps) {
  const [notice, setNotice] = useState<string | null>(null);
  const [localError, setLocalError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [dirBackups, setDirBackups] = useState<BackupFileEntry[]>([]);

  // Sensitive modal states (rendered outside .page-enter per W19)
  const [pwDialogOpen, setPwDialogOpen] = useState(false);
  const [curPw, setCurPw] = useState("");
  const [newPw, setNewPw] = useState("");
  const [rotDialogOpen, setRotDialogOpen] = useState(false);
  const [rotCurPw, setRotCurPw] = useState("");
  const [rotatedKey, setRotatedKey] = useState<string | null>(null);
  const [backupPwInput, setBackupPwInput] = useState("");
  const [backupPwDialogOpen, setBackupPwDialogOpen] = useState(false);
  const [restoreDialogOpen, setRestoreDialogOpen] = useState(false);
  const [restorePath, setRestorePath] = useState("");
  const [restoreBackupPw, setRestoreBackupPw] = useState("");
  const [restoreNewAppPw, setRestoreNewAppPw] = useState("");
  const [restoreReplaceDefaultPw, setRestoreReplaceDefaultPw] = useState(false);
  const [restorePreview, setRestorePreview] = useState<BackupPreviewDto | null>(null);
  const [previewBusy, setPreviewBusy] = useState(false);
  const [restoredKey, setRestoredKey] = useState<string | null>(null);
  const [restoreSafetyPath, setRestoreSafetyPath] = useState<string | null>(null);
  const [restorePreservedPath, setRestorePreservedPath] = useState<string | null>(null);
  const [restoreUsedImportPw, setRestoreUsedImportPw] = useState(false);
  const [restoreImportWarnings, setRestoreImportWarnings] = useState<string[]>([]);
  const [restoreLaunchAuthReset, setRestoreLaunchAuthReset] = useState(false);
  const [pendingBoot, setPendingBoot] = useState<BootstrapState | null>(null);
  const previewGuardRef = useRef(new RestorePreviewGuard());

  const sensitiveOpen = pwDialogOpen || rotDialogOpen || backupPwDialogOpen || restoreDialogOpen;

  useEffect(() => {
    onModalOpenChange(sensitiveOpen);
    void ipc.setContentProtected(sensitiveOpen).catch(() => {});
  }, [sensitiveOpen, onModalOpenChange]);

  useEffect(() => () => onModalOpenChange(false), [onModalOpenChange]);

  useEscapeLayer(pwDialogOpen, () => {
    if (!busy) setPwDialogOpen(false);
  });
  useEscapeLayer(rotDialogOpen, () => {
    if (!busy) setRotDialogOpen(false);
  });
  useEscapeLayer(backupPwDialogOpen, () => {
    if (!busy) setBackupPwDialogOpen(false);
  });
  useEscapeLayer(restoreDialogOpen, () => {
    if (!busy) {
      previewGuardRef.current.invalidate();
      setPreviewBusy(false);
      setRestoreDialogOpen(false);
    }
  });

  useEffect(() => {
    const dir = data?.settings.backup_directory;
    if (dir) {
      void ipc
        .listDirectoryBackups(dir)
        .then(setDirBackups)
        .catch(() => setDirBackups([]));
    } else {
      setDirBackups([]);
    }
  }, [data?.settings.backup_directory]);

  if (loading && !data) {
    return (
      <section class="page-enter">
        <p class="muted-text">正在加载安全与备份设置…</p>
      </section>
    );
  }

  if (error && !data) {
    return (
      <section class="page-enter">
        <div class="alert alert-danger">{error}</div>
        <button type="button" class="btn btn-secondary" onClick={onRetry}>
          重试
        </button>
      </section>
    );
  }

  if (!data) {
    return null;
  }

  const s = data.settings;

  async function saveSettings(patch: Partial<SecuritySettings>, msg: string): Promise<void> {
    setBusy(true);
    setLocalError(null);
    setNotice(null);
    try {
      // R28: Always merge latest active theme so saving another setting never reverts it.
      await ipc.updateSecuritySettings({ ...s, appearance_theme: theme, ...patch });
      await onRefresh();
      setNotice(msg);
    } catch (err) {
      setLocalError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  }

  async function handlePickBackupDir(): Promise<void> {
    try {
      const chosen = await ipc.pickDirectory();
      if (chosen) {
        await saveSettings({ backup_directory: chosen }, "已更新加密备份目录。");
      }
    } catch (err) {
      setLocalError(formatIpcError(err));
    }
  }

  async function handleRunBackupNow(): Promise<void> {
    setBusy(true);
    setLocalError(null);
    setNotice(null);
    try {
      const dest = await ipc.pickSaveBackupFile("abacus-manual.abacusbackup");
      if (!dest) return;
      const summary = await ipc.createManualBackup(dest, null);
      await onRefresh();
      setNotice(`备份成功：含 ${summary.transaction_count} 笔账目、${summary.budget_count} 个预算。`);
    } catch (err) {
      setLocalError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleRunAutoBackupNow(): Promise<void> {
    setBusy(true);
    setLocalError(null);
    setNotice(null);
    try {
      const summary = await ipc.runAutoBackupNow();
      await onRefresh();
      if (summary) {
        setNotice(`已执行定时备份（共 ${summary.transaction_count} 笔账目）。`);
      } else {
        setLocalError("请先选择备份目录并设置专用备份密码。");
      }
    } catch (err) {
      setLocalError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleExportCsv(): Promise<void> {
    setBusy(true);
    setLocalError(null);
    setNotice(null);
    try {
      const dest = await ipc.pickSaveCsvFile("abacus-export.csv");
      if (!dest) return;
      const count = await ipc.exportCsv(dest);
      setNotice(`CSV 导出成功：共导出 ${count} 笔账目（UTF-8 BOM + 公式注入防护）。`);
    } catch (err) {
      setLocalError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleChangePassword(): Promise<void> {
    setBusy(true);
    setLocalError(null);
    try {
      await ipc.changeMasterPassword(curPw, newPw);
      setPwDialogOpen(false);
      setCurPw("");
      setNewPw("");
      setNotice("主密码已更新。");
    } catch (err) {
      setLocalError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleRotateRecovery(): Promise<void> {
    setBusy(true);
    setLocalError(null);
    try {
      const key = await ipc.rotateRecoveryKey(rotCurPw);
      setRotatedKey(key);
      setRotCurPw("");
    } catch (err) {
      setLocalError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleSaveBackupPassword(): Promise<void> {
    setBusy(true);
    setLocalError(null);
    try {
      await ipc.configureBackupPassword(backupPwInput);
      setBackupPwDialogOpen(false);
      setBackupPwInput("");
      await onRefresh();
      setNotice("专用备份密码已通过系统凭据加密保存。");
    } catch (err) {
      setLocalError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  }

  function updateRestorePath(nextPath: string): void {
    previewGuardRef.current.invalidate();
    setPreviewBusy(false);
    setRestorePath(nextPath);
    setRestorePreview(null);
    setLocalError(null);
  }

  function updateRestoreBackupPw(nextPw: string): void {
    previewGuardRef.current.invalidate();
    setPreviewBusy(false);
    setRestoreBackupPw(nextPw);
    setRestorePreview(null);
    setLocalError(null);
  }

  async function handlePreviewRestore(): Promise<void> {
    const token = previewGuardRef.current.begin();
    setPreviewBusy(true);
    setLocalError(null);
    setRestorePreview(null);
    try {
      const sum = await ipc.previewBackup(restorePath.trim(), restoreBackupPw);
      if (!previewGuardRef.current.isCurrent(token)) return;
      setRestorePreview(sum);
    } catch (err) {
      if (!previewGuardRef.current.isCurrent(token)) return;
      setLocalError(formatIpcError(err));
    } finally {
      if (previewGuardRef.current.isCurrent(token)) {
        setPreviewBusy(false);
      }
    }
  }

  async function handleConfirmRestore(): Promise<void> {
    if (!restorePreview) {
      setLocalError("请先验证并预览备份文件。");
      return;
    }
    if (restoreNewAppPw.length < 8) {
      setLocalError("恢复后的新主密码长度至少需要 8 个字符。");
      return;
    }
    setBusy(true);
    setLocalError(null);
    try {
      const res = await ipc.restoreFromBackup(
        restorePath.trim(),
        restoreBackupPw,
        restoreNewAppPw,
        false,
        restorePreview.file_sha256,
        restoreReplaceDefaultPw,
      );
      setRestoredKey(res.new_recovery_key);
      setRestoreSafetyPath(res.safety_backup_path);
      setRestorePreservedPath(res.preserved_generation_path);
      setRestoreUsedImportPw(res.safety_backup_used_import_password);
      setRestoreImportWarnings(res.import_warnings ?? []);
      setRestoreLaunchAuthReset(Boolean(res.launch_auth_reset_to_required));
      setPendingBoot(res.bootstrap);
    } catch (err) {
      const code =
        err && typeof err === "object" && "code" in err
          ? String((err as { code: unknown }).code)
          : "";
      if (code === "BACKUP_FILE_CHANGED") {
        previewGuardRef.current.invalidate();
        setRestorePreview(null);
      }
      setLocalError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <section class="page-enter settings-page">
        <header class="page-header">
          <div>
            <h1 class="page-title">安全、备份与设置</h1>
            <p class="page-subtitle">全本地 SQLCipher 4 加密 · 零网络 · 跨端 ABACUSB1 备份互通</p>
          </div>
        </header>

        {notice && <div class="alert alert-success">{notice}</div>}
        {(localError || error) && !sensitiveOpen && (
          <div class="alert alert-danger">{localError ?? error}</div>
        )}

        <div class="settings-grid">
          <div class="card settings-card">
            <h2 class="card-title">外观主题</h2>
            <div class="theme-choice-grid">
              {(
                [
                  { id: "system", label: "跟随系统" },
                  { id: "warm", label: "温暖记账本" },
                  { id: "dark", label: "深色数据面板" },
                ] as { id: ThemeMode; label: string }[]
              ).map((item) => (
                <button
                  key={item.id}
                  type="button"
                  class={theme === item.id ? "btn btn-primary" : "btn btn-secondary"}
                  onClick={() => onThemeChange(item.id)}
                >
                  {item.label}
                </button>
              ))}
            </div>
          </div>

          <div class="card settings-card">
            <h2 class="card-title">应用锁与生物识别</h2>
            <label class="checkbox-row">
              <input
                type="checkbox"
                checked={s.require_authentication_at_launch}
                disabled={busy}
                onChange={(e) =>
                  void saveSettings(
                    { require_authentication_at_launch: (e.currentTarget as HTMLInputElement).checked },
                    "已更新启动解锁策略。",
                  )
                }
              />
              <span>每次启动要求解锁</span>
            </label>
            <label class="checkbox-row">
              <input
                type="checkbox"
                checked={s.windows_hello_enabled}
                disabled={busy || !data.biometric_available}
                onChange={(e) =>
                  void saveSettings(
                    { windows_hello_enabled: (e.currentTarget as HTMLInputElement).checked },
                    "已更新 Windows Hello 设置。",
                  )
                }
              />
              <span>
                启用 Windows Hello 快速解锁
                {data.biometric_available ? "" : "（当前设备不可用）"}
              </span>
            </label>
            <div class="field-row-inline">
              <span class="muted-text">自动锁定时长</span>
              <select
                class="input input-compact"
                aria-label="自动锁定时长"
                value={s.auto_lock}
                disabled={busy}
                onChange={(e) =>
                  void saveSettings(
                    { auto_lock: (e.currentTarget as HTMLSelectElement).value as AutoLockInterval },
                    "已更新自动锁定时长。",
                  )
                }
              >
                <option value="immediate">立即</option>
                <option value="one_minute">1 分钟</option>
                <option value="five_minutes">5 分钟（默认）</option>
                <option value="fifteen_minutes">15 分钟</option>
                <option value="thirty_minutes">30 分钟</option>
                <option value="never">永不</option>
              </select>
            </div>
            <div class="settings-btn-row">
              <button
                type="button"
                class="btn btn-secondary"
                onClick={() => {
                  setLocalError(null);
                  setPwDialogOpen(true);
                }}
              >
                修改主密码
              </button>
              <button
                type="button"
                class="btn btn-secondary"
                onClick={() => {
                  setLocalError(null);
                  setRotatedKey(null);
                  setRotDialogOpen(true);
                }}
              >
                刷新恢复密钥
              </button>
            </div>
          </div>

          <div class="card settings-card">
            <h2 class="card-title">加密备份与恢复（ABACUSB1）</h2>
            <p class="muted-text">
              专用备份密码：{data.has_backup_password ? "已设置（已加密存储）" : "未设置"}
            </p>
            <div class="settings-btn-row">
              <button
                type="button"
                class="btn btn-secondary"
                onClick={() => {
                  setLocalError(null);
                  setBackupPwDialogOpen(true);
                }}
              >
                {data.has_backup_password ? "更新备份密码" : "设置备份密码"}
              </button>
              <button
                type="button"
                class="btn btn-secondary"
                disabled={busy}
                onClick={() => void handlePickBackupDir()}
              >
                选择备份目录
              </button>
            </div>
            {s.backup_directory && (
              <div class="muted-text path-wrap">当前目录：{s.backup_directory}</div>
            )}
            <div class="hint-text">
              {s.last_backup_at
                ? `最近成功备份：${new Date(s.last_backup_at * 1000).toLocaleString("zh-CN")}`
                : "最近成功备份：尚未创建备份"}
            </div>
            {data.auto_backup_last_error && (
              <div class="alert alert-warning">{data.auto_backup_last_error}</div>
            )}
            <label class="checkbox-row">
              <input
                type="checkbox"
                checked={s.automatic_backup}
                disabled={busy || !s.backup_directory || !data.has_backup_password}
                onChange={(e) =>
                  void saveSettings(
                    { automatic_backup: (e.currentTarget as HTMLInputElement).checked },
                    "已更新自动备份开关。",
                  )
                }
              />
              <span>启用自动加密备份（保留 7 日 + 4 周）</span>
            </label>
            <div class="field-row-inline">
              <span class="muted-text">备份频率</span>
              <select
                class="input input-compact"
                aria-label="备份频率"
                value={s.backup_frequency}
                disabled={busy}
                onChange={(e) =>
                  void saveSettings(
                    { backup_frequency: (e.currentTarget as HTMLSelectElement).value as BackupFrequency },
                    "已更新备份频率。",
                  )
                }
              >
                <option value="daily">每日</option>
                <option value="weekly">每周</option>
              </select>
            </div>
            <div class="settings-btn-row">
              <button
                type="button"
                class="btn btn-primary"
                disabled={busy || !data.has_backup_password}
                onClick={() => void handleRunBackupNow()}
              >
                另存为加密备份
              </button>
              <button
                type="button"
                class="btn btn-secondary"
                disabled={busy || !s.backup_directory || !data.has_backup_password}
                onClick={() => void handleRunAutoBackupNow()}
              >
                立即备份至目录
              </button>
              <button
                type="button"
                class="btn btn-secondary"
                onClick={() => {
                  previewGuardRef.current.invalidate();
                  setPreviewBusy(false);
                  setLocalError(null);
                  setRestorePreview(null);
                  setRestoreReplaceDefaultPw(false);
                  setRestoredKey(null);
                  setRestoreSafetyPath(null);
                  setRestorePreservedPath(null);
                  setRestoreUsedImportPw(false);
                  setRestoreLaunchAuthReset(false);
                  setPendingBoot(null);
                  setRestoreDialogOpen(true);
                }}
              >
                从备份恢复
              </button>
            </div>
            {dirBackups.length > 0 && (
              <div class="backup-list">
                {dirBackups.slice(0, 5).map((b) => (
                  <div key={b.path} class="backup-row">
                    <span class="path-wrap">{b.file_name}</span>
                    <button
                      type="button"
                      class="btn btn-secondary btn-xs"
                      onClick={() => {
                        updateRestorePath(b.path);
                        setRestoreReplaceDefaultPw(false);
                        setRestoredKey(null);
                        setRestoreSafetyPath(null);
                        setRestorePreservedPath(null);
                        setRestoreUsedImportPw(false);
                        setRestoreDialogOpen(true);
                      }}
                    >
                      选择恢复
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>

          <div class="card settings-card">
            <h2 class="card-title">每日记账提醒（零金额通用通知）</h2>
            <p class="muted-text">
              两个开关独立生效；所有系统通知文案均为通用提醒，绝不包含任何金额或备注。
            </p>
            <label class="checkbox-row">
              <input
                type="checkbox"
                checked={s.daily_reminder_enabled}
                disabled={busy}
                onChange={(e) =>
                  void saveSettings(
                    { daily_reminder_enabled: (e.currentTarget as HTMLInputElement).checked },
                    "已更新每日固定提醒开关。",
                  )
                }
              />
              <span>每日固定提醒（默认关闭）</span>
            </label>
            <label class="checkbox-row">
              <input
                type="checkbox"
                checked={s.empty_day_reminder_enabled}
                disabled={busy}
                onChange={(e) =>
                  void saveSettings(
                    { empty_day_reminder_enabled: (e.currentTarget as HTMLInputElement).checked },
                    "已更新当天无记录条件提醒开关。",
                  )
                }
              />
              <span>仅当天无记录时提醒（默认关闭）</span>
            </label>
            <div class="field-row-inline">
              <span class="muted-text">提醒时间（+08:00）</span>
              <input
                type="number"
                class="input input-compact"
                aria-label="提醒小时"
                min={0}
                max={23}
                value={s.reminder_hour}
                disabled={busy}
                onChange={(e) =>
                  void saveSettings(
                    { reminder_hour: Math.max(0, Math.min(23, Number((e.currentTarget as HTMLInputElement).value) || 0)) },
                    "已更新提醒小时。",
                  )
                }
              />
              <span class="muted-text">:</span>
              <input
                type="number"
                class="input input-compact"
                aria-label="提醒分钟"
                min={0}
                max={59}
                value={s.reminder_minute}
                disabled={busy}
                onChange={(e) =>
                  void saveSettings(
                    { reminder_minute: Math.max(0, Math.min(59, Number((e.currentTarget as HTMLInputElement).value) || 0)) },
                    "已更新提醒分钟。",
                  )
                }
              />
            </div>
            {reminderStatus && (
              <div class="hint-text">
                {reminderStatus.has_record_today ? "今日已有记账记录" : "今日尚无记账记录"}
                {reminderStatus.next_fire_kind
                  ? ` · 下次类型：${reminderStatus.next_fire_kind === "daily_fixed" ? "每日固定" : "无记录提醒"}`
                  : " · 当前未启用定时提醒"}
              </div>
            )}
            <div class="settings-btn-row">
              <button
                type="button"
                class="btn btn-secondary"
                disabled={busy}
                onClick={() => {
                  setLocalError(null);
                  void ipc
                    .sendTestReminder()
                    .then(() => setNotice("已发送本地测试提醒（不含任何金额）。"))
                    .catch((err) => setLocalError(formatIpcError(err)));
                }}
              >
                发送测试提醒
              </button>
            </div>
          </div>

          <div class="card settings-card">
            <h2 class="card-title">桌面效率与快捷键</h2>
            <label class="checkbox-row">
              <input
                type="checkbox"
                checked={s.global_hotkey_enabled ?? true}
                disabled={busy}
                onChange={(e) =>
                  void saveSettings(
                    { global_hotkey_enabled: (e.currentTarget as HTMLInputElement).checked },
                    "已更新全局热键开关。",
                  )
                }
              />
              <span>启用全局快速记账热键 Alt+Shift+K</span>
            </label>
            <label class="checkbox-row">
              <input
                type="checkbox"
                checked={s.minimize_to_tray_on_close ?? false}
                disabled={busy}
                onChange={(e) =>
                  void saveSettings(
                    { minimize_to_tray_on_close: (e.currentTarget as HTMLInputElement).checked },
                    "已更新关闭主窗口行为。",
                  )
                }
              />
              <span>关闭主窗口时最小化至系统托盘（关闭则彻底退出）</span>
            </label>
            <div class="hint-text">
              快捷键：Ctrl+K 快速记账 · Alt+Shift+K 全局独立记账窗 · Ctrl+L 立即锁定 · Ctrl+F 搜索流水 · Esc 逐层关闭弹窗
            </div>
            {data.desktop_hooks?.supported && (
              <div class="form-stack">
                <div class="hint-text">
                  {`原生集成状态：托盘${data.desktop_hooks.tray_active ? "已就绪" : "不可用"} · 全局热键${data.desktop_hooks.hotkey_active ? "已注册" : "未注册"} · 锁屏监听${data.desktop_hooks.session_lock_listener_active ? "已就绪" : "不可用"}`}
                </div>
                {data.desktop_hooks.tray_error && (
                  <div class="alert alert-warning">{data.desktop_hooks.tray_error}</div>
                )}
                {data.desktop_hooks.hotkey_error && (
                  <div class="alert alert-warning">{data.desktop_hooks.hotkey_error}</div>
                )}
                {data.desktop_hooks.session_lock_error && (
                  <div class="alert alert-warning">{data.desktop_hooks.session_lock_error}</div>
                )}
                {(s.minimize_to_tray_on_close ?? false) && !data.desktop_hooks.tray_active && (
                  <div class="alert alert-warning">
                    当前系统托盘不可用，关闭主窗口将直接退出应用（不会隐藏窗口）。
                  </div>
                )}
              </div>
            )}
            <div class="settings-btn-row">
              <button
                type="button"
                class="btn btn-secondary"
                onClick={() => {
                  void ipc.openQuickEntryWindow().catch((err) => setLocalError(formatIpcError(err)));
                }}
              >
                打开独立快速记账窗
              </button>
            </div>
          </div>

          <div class="card settings-card">
            <h2 class="card-title">数据导出</h2>
            <p class="muted-text">
              导出明文 CSV（UTF-8 BOM、RFC4180、公式注入防护）。导出前请妥善保管文件。
            </p>
            <button
              type="button"
              class="btn btn-secondary"
              disabled={busy}
              onClick={() => void handleExportCsv()}
            >
              导出 CSV 账目
            </button>
          </div>
        </div>
      </section>

      {pwDialogOpen && (
        <div class="modal-backdrop" role="dialog" aria-modal="true">
          <div class="modal-card modal-enter">
            <h2 class="modal-title">修改主密码</h2>
            <div class="form-stack">
              <input
                class="input"
                type="password"
                placeholder="当前主密码"
                value={curPw}
                onInput={(e) => setCurPw((e.currentTarget as HTMLInputElement).value)}
              />
              <input
                class="input"
                type="password"
                placeholder="新主密码（至少 8 位）"
                value={newPw}
                onInput={(e) => setNewPw((e.currentTarget as HTMLInputElement).value)}
              />
            </div>
            {localError && <div class="alert alert-danger">{localError}</div>}
            <div class="modal-footer">
              <button
                type="button"
                class="btn btn-secondary"
                disabled={busy}
                onClick={() => setPwDialogOpen(false)}
              >
                取消
              </button>
              <button
                type="button"
                class="btn btn-primary"
                disabled={busy}
                onClick={() => void handleChangePassword()}
              >
                确认修改
              </button>
            </div>
          </div>
        </div>
      )}

      {rotDialogOpen && (
        <div class="modal-backdrop" role="dialog" aria-modal="true">
          <div class="modal-card modal-enter">
            <h2 class="modal-title">刷新 58 位恢复密钥</h2>
            {rotatedKey ? (
              <div class="form-stack">
                <p class="muted-text">旧恢复密钥已失效，请立即保存新的 58 位恢复密钥：</p>
                <div class="recovery-key-box">{rotatedKey}</div>
                <div class="modal-footer">
                  <button
                    type="button"
                    class="btn btn-primary"
                    onClick={() => setRotDialogOpen(false)}
                  >
                    我已保存
                  </button>
                </div>
              </div>
            ) : (
              <>
                <input
                  class="input"
                  type="password"
                  placeholder="请输入当前主密码以确认"
                  value={rotCurPw}
                  onInput={(e) => setRotCurPw((e.currentTarget as HTMLInputElement).value)}
                />
                {localError && <div class="alert alert-danger">{localError}</div>}
                <div class="modal-footer">
                  <button
                    type="button"
                    class="btn btn-secondary"
                    disabled={busy}
                    onClick={() => setRotDialogOpen(false)}
                  >
                    取消
                  </button>
                  <button
                    type="button"
                    class="btn btn-primary"
                    disabled={busy}
                    onClick={() => void handleRotateRecovery()}
                  >
                    生成新恢复密钥
                  </button>
                </div>
              </>
            )}
          </div>
        </div>
      )}

      {backupPwDialogOpen && (
        <div class="modal-backdrop" role="dialog" aria-modal="true">
          <div class="modal-card modal-enter">
            <h2 class="modal-title">设置专用备份密码</h2>
            <p class="muted-text">备份密码独立于主密码，恢复跨端备份时必须输入此密码。</p>
            <input
              class="input"
              type="password"
              placeholder="输入备份密码（至少 8 位）"
              value={backupPwInput}
              onInput={(e) => setBackupPwInput((e.currentTarget as HTMLInputElement).value)}
            />
            {localError && <div class="alert alert-danger">{localError}</div>}
            <div class="modal-footer">
              <button
                type="button"
                class="btn btn-secondary"
                disabled={busy}
                onClick={() => setBackupPwDialogOpen(false)}
              >
                取消
              </button>
              <button
                type="button"
                class="btn btn-primary"
                disabled={busy}
                onClick={() => void handleSaveBackupPassword()}
              >
                保存
              </button>
            </div>
          </div>
        </div>
      )}

      {restoreDialogOpen && (
        <div class="modal-backdrop" role="dialog" aria-modal="true">
          <div class="modal-card modal-enter">
            <h2 class="modal-title">从加密备份恢复</h2>
            {restoredKey && pendingBoot ? (
              <div class="form-stack">
                <p class="muted-text">原子切代恢复成功，请妥善保存新生成的 58 位恢复密钥：</p>
                <div class="recovery-key-box">{restoredKey}</div>
                {restoreSafetyPath && (
                  <div class="alert alert-success path-wrap">
                    {`恢复前安全副本已保存至：${restoreSafetyPath}${
                      restoreUsedImportPw
                        ? "（本机未配置专用备份密码，该副本使用本次导入密码加密）"
                        : "（使用本机现有默认专用备份密码加密，默认密码未被覆盖）"
                    }`}
                  </div>
                )}
                {restorePreservedPath && (
                  <div class="alert alert-warning path-wrap">
                    {`原账本加密目录与指针已保全至：${restorePreservedPath}`}
                  </div>
                )}
                {restoreImportWarnings.length > 0 && (
                  <div class="alert alert-warning path-wrap">
                    <div>跨端历史数据转换提示：</div>
                    {restoreImportWarnings.map((w, i) => (
                      <div key={i}>{`· ${w}`}</div>
                    ))}
                  </div>
                )}
                {restoreLaunchAuthReset && (
                  <div class="alert alert-info">
                    为与本设备当前安全状态一致，已将“每次启动要求解锁”重置为开启；如需免解锁启动，请在进入账本后前往“设置”重新调整。
                  </div>
                )}
                {!pendingBoot.unlocked && (
                  <div class="alert alert-warning">
                    恢复已完成；由于恢复期间收到锁定请求，当前会话保持锁定。请先保存新恢复密钥，再返回解锁。
                  </div>
                )}
                <div class="modal-footer">
                  <button
                    type="button"
                    class="btn btn-primary"
                    onClick={() => {
                      setRestoreLaunchAuthReset(false);
                      setRestoreDialogOpen(false);
                      void onRestored(pendingBoot);
                    }}
                  >
                    {pendingBoot.unlocked ? "完成" : "我已保存，前往解锁"}
                  </button>
                </div>
              </div>
            ) : (
              <div class="form-stack">
                <div class="field-row-inline">
                  <input
                    class="input"
                    type="text"
                    placeholder="备份文件路径"
                    value={restorePath}
                    onInput={(e) => updateRestorePath((e.currentTarget as HTMLInputElement).value)}
                  />
                  <button
                    type="button"
                    class="btn btn-secondary"
                    onClick={() => {
                      void ipc.pickBackupFile().then((p) => {
                        if (p) updateRestorePath(p);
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
                  value={restoreBackupPw}
                  onInput={(e) =>
                    updateRestoreBackupPw((e.currentTarget as HTMLInputElement).value)
                  }
                />
                <button
                  type="button"
                  class="btn btn-secondary"
                  disabled={busy || previewBusy}
                  onClick={() => void handlePreviewRestore()}
                >
                  {previewBusy ? "验证中…" : "验证并预览备份"}
                </button>
                {restorePreview && (
                  <div class="alert alert-success path-wrap">
                    校验通过：v{restorePreview.schema_version} · {restorePreview.transaction_count} 笔账目 ·{" "}
                    {restorePreview.budget_count} 个预算 · 版本 rev {restorePreview.revision}
                  </div>
                )}
                {restorePreview && (restorePreview.import_warnings?.length ?? 0) > 0 && (
                  <div class="alert alert-warning path-wrap">
                    <div>跨端历史数据提示：</div>
                    {restorePreview.import_warnings?.map((w, i) => (
                      <div key={i}>{`· ${w}`}</div>
                    ))}
                  </div>
                )}
                {restorePreview && (
                  <div class="hint-text">
                    {data.has_backup_password
                      ? "恢复前安全副本将使用本机现有默认专用备份密码加密，不会自动覆盖默认备份密码。"
                      : "本机尚未配置专用备份密码，恢复前安全副本将使用本次导入密码加密。"}
                  </div>
                )}
                {restorePreview && (
                  <label class="checkbox-row">
                    <input
                      type="checkbox"
                      checked={restoreReplaceDefaultPw}
                      onChange={(e) =>
                        setRestoreReplaceDefaultPw((e.currentTarget as HTMLInputElement).checked)
                      }
                    />
                    <span>同时将本次导入备份密码设为本机默认专用备份密码</span>
                  </label>
                )}
                {restorePreview && (
                  <input
                    class="input"
                    type="password"
                    placeholder="恢复后的新主密码（至少 8 位）"
                    value={restoreNewAppPw}
                    onInput={(e) => setRestoreNewAppPw((e.currentTarget as HTMLInputElement).value)}
                  />
                )}
                {localError && <div class="alert alert-danger">{localError}</div>}
                <div class="modal-footer">
                  <button
                    type="button"
                    class="btn btn-secondary"
                    disabled={busy}
                    onClick={() => {
                      previewGuardRef.current.invalidate();
                      setPreviewBusy(false);
                      setRestoreDialogOpen(false);
                    }}
                  >
                    取消
                  </button>
                  <button
                    type="button"
                    class="btn btn-danger"
                    disabled={busy || previewBusy || !restorePreview}
                    onClick={() => void handleConfirmRestore()}
                  >
                    {busy ? "正在恢复…" : "先备份当前库并恢复"}
                  </button>
                </div>
              </div>
            )}
          </div>
        </div>
      )}
    </>
  );
}
