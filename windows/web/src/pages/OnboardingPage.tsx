import { useEffect, useState } from "preact/hooks";

import { BrandLogo, IconShield } from "../components/SvgIcons";
import { formatIpcError, ipc } from "../ipc/client";
import type { BootstrapState, CompleteOnboardingRequest, ThemeMode } from "../ipc/types";
import { applyThemeToDocument } from "../state/store";
import { parsePositiveYuanToCents } from "../utils/format";

interface OnboardingPageProps {
  biometricAvailable: boolean;
  initialTheme: ThemeMode;
  initialToday: string;
  busy: boolean;
  error: string | null;
  onComplete: (req: CompleteOnboardingRequest) => Promise<void>;
  onRestored: (boot: BootstrapState) => Promise<void>;
}

const TOTAL_STEPS = 6;

function defaultMonthRange(todayStr: string): { start: string; end: string } {
  const base = /^\d{4}-\d{2}-\d{2}$/.test(todayStr)
    ? todayStr
    : new Date().toISOString().slice(0, 10);
  const year = Number(base.slice(0, 4));
  const month = Number(base.slice(5, 7));
  const lastDay = new Date(Date.UTC(year, month, 0)).getUTCDate();
  const ym = `${String(year).padStart(4, "0")}-${String(month).padStart(2, "0")}`;
  return { start: `${ym}-01`, end: `${ym}-${String(lastDay).padStart(2, "0")}` };
}

export function OnboardingPage({
  biometricAvailable,
  initialTheme,
  initialToday,
  busy,
  error,
  onComplete,
  onRestored,
}: OnboardingPageProps) {
  const initRange = defaultMonthRange(initialToday);
  const [step, setStep] = useState(1);
  const [password, setPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [enableHello, setEnableHello] = useState(biometricAvailable);
  const [recoveryKey, setRecoveryKey] = useState("");
  const [recoveryConfirmed, setRecoveryConfirmed] = useState(false);
  const [copiedNotice, setCopiedNotice] = useState(false);
  const [theme, setTheme] = useState<ThemeMode>(initialTheme);
  const [dailyReminder, setDailyReminder] = useState(false);
  const [emptyDayReminder, setEmptyDayReminder] = useState(false);
  const [firstBudgetName, setFirstBudgetName] = useState("");
  const [firstBudgetYuan, setFirstBudgetYuan] = useState("");
  const [firstBudgetStart, setFirstBudgetStart] = useState(initRange.start);
  const [firstBudgetEnd, setFirstBudgetEnd] = useState(initRange.end);
  const [localError, setLocalError] = useState<string | null>(null);

  // Restore-from-backup path during onboarding
  const [restoreOpen, setRestoreOpen] = useState(false);
  const [backupPath, setBackupPath] = useState("");
  const [backupPassword, setBackupPassword] = useState("");
  const [newAppPassword, setNewAppPassword] = useState("");
  const [restoring, setRestoring] = useState(false);
  const [restoredRecoveryKey, setRestoredRecoveryKey] = useState<string | null>(null);
  const [importWarnings, setImportWarnings] = useState<string[]>([]);
  const [launchAuthReset, setLaunchAuthReset] = useState(false);
  const [pendingRestoreBoot, setPendingRestoreBoot] = useState<BootstrapState | null>(null);

  useEffect(() => {
    void ipc.generateOnboardingRecoveryKey().then(setRecoveryKey).catch(() => {});
  }, []);

  function selectTheme(next: ThemeMode): void {
    setTheme(next);
    applyThemeToDocument(next);
  }

  function handleNext(): void {
    setLocalError(null);
    if (step === 2) {
      if (password.length < 8) {
        setLocalError("主密码长度至少需要 8 个字符。");
        return;
      }
      if (password !== confirmPassword) {
        setLocalError("两次输入的主密码不一致。");
        return;
      }
    }
    if (step === 4 && (!recoveryKey || !recoveryConfirmed)) {
      setLocalError("请先抄写或保存 58 位恢复密钥，并勾选确认已安全备份。");
      return;
    }
    setStep((s) => Math.min(TOTAL_STEPS, s + 1));
  }

  async function handleFinish(): Promise<void> {
    setLocalError(null);
    const trimmedName = firstBudgetName.trim();
    const trimmedYuan = firstBudgetYuan.trim();
    const hasAnyBudgetInput = trimmedName !== "" || trimmedYuan !== "";
    if (hasAnyBudgetInput) {
      if (!trimmedName) {
        setLocalError("请填写首个预算名称，或同时留空名称与金额以跳过。");
        return;
      }
      if (parsePositiveYuanToCents(trimmedYuan) === null) {
        setLocalError("首个预算金额必须为大于 0 且最多两位小数的有效金额（不超过 1,000 亿元）。");
        return;
      }
      if (!firstBudgetStart || !firstBudgetEnd || firstBudgetStart > firstBudgetEnd) {
        setLocalError("首个预算开始日期不能晚于结束日期。");
        return;
      }
    }
    try {
      await onComplete({
        password,
        recovery_key: recoveryKey,
        enable_windows_hello: enableHello && biometricAvailable,
        theme,
        daily_reminder_enabled: dailyReminder,
        empty_day_reminder_enabled: emptyDayReminder,
        reminder_hour: 21,
        reminder_minute: 0,
        first_budget: hasAnyBudgetInput
          ? {
              name: trimmedName,
              amount_yuan: trimmedYuan,
              start_date: firstBudgetStart,
              end_date: firstBudgetEnd,
            }
          : null,
      });
    } catch (err) {
      setLocalError(formatIpcError(err));
    }
  }

  async function handleRestore(): Promise<void> {
    setLocalError(null);
    if (!backupPath.trim()) {
      setLocalError("请先选择加密备份文件。");
      return;
    }
    if (newAppPassword.length < 8) {
      setLocalError("恢复后的新主密码至少需要 8 个字符。");
      return;
    }
    setRestoring(true);
    try {
      const res = await ipc.restoreFromBackup(
        backupPath.trim(),
        backupPassword,
        newAppPassword,
        enableHello && biometricAvailable,
      );
      setRestoredRecoveryKey(res.new_recovery_key);
      setImportWarnings(res.import_warnings ?? []);
      setLaunchAuthReset(Boolean(res.launch_auth_reset_to_required));
      setPendingRestoreBoot(res.bootstrap);
    } catch (err) {
      setLocalError(formatIpcError(err));
    } finally {
      setRestoring(false);
    }
  }

  function copyRecoveryKey(): void {
    if (typeof navigator !== "undefined" && navigator.clipboard) {
      void navigator.clipboard.writeText(recoveryKey).then(() => {
        setCopiedNotice(true);
        setTimeout(() => setCopiedNotice(false), 1800);
      });
    }
  }

  if (restoredRecoveryKey && pendingRestoreBoot) {
    return (
      <main class="center-screen">
        <div class="center-card security-card">
          <IconShield />
          <h1 class="title">恢复完成，请保存新恢复密钥</h1>
          <p class="muted-text">新代次已生成独立密钥信封，请妥善保存以下 58 位恢复密钥：</p>
          <div class="recovery-key-box">{restoredRecoveryKey}</div>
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
            onClick={() => void onRestored(pendingRestoreBoot)}
          >
            {pendingRestoreBoot.unlocked ? "进入账本" : "我已保存，前往解锁"}
          </button>
        </div>
      </main>
    );
  }

  if (restoreOpen) {
    return (
      <main class="center-screen">
        <div class="center-card security-card">
          <BrandLogo />
          <h1 class="title">从加密备份恢复</h1>
          <p class="muted-text">选择来自 Windows、macOS 或 Android 版的 `.abacusbackup` 文件。</p>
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
              placeholder="专用备份密码"
              value={backupPassword}
              onInput={(e) => setBackupPassword((e.currentTarget as HTMLInputElement).value)}
            />
            <input
              class="input"
              type="password"
              placeholder="设置本机新主密码（至少 8 位）"
              value={newAppPassword}
              onInput={(e) => setNewAppPassword((e.currentTarget as HTMLInputElement).value)}
            />
          </div>
          {localError && <div class="alert alert-danger">{localError}</div>}
          <div class="security-actions">
            <button
              type="button"
              class="btn btn-secondary"
              disabled={restoring}
              onClick={() => {
                setRestoreOpen(false);
                setLocalError(null);
              }}
            >
              返回引导
            </button>
            <button
              type="button"
              class="btn btn-primary"
              disabled={restoring}
              onClick={() => void handleRestore()}
            >
              {restoring ? "验证并恢复中…" : "确认恢复"}
            </button>
          </div>
        </div>
      </main>
    );
  }

  return (
    <main class="center-screen">
      <div class="center-card security-card">
        <div class="onboarding-header">
          <BrandLogo />
          <span class="step-badge">第 {step} / {TOTAL_STEPS} 步</span>
        </div>

        {step === 1 && (
          <div class="onboarding-body">
            <h1 class="title">欢迎使用 Abacus</h1>
            <p class="muted-text">
              纯本地、零网络、全库 SQLCipher 加密的个人记账本。所有金额以整数分精确存储，无云端账号。
            </p>
            <button
              type="button"
              class="btn btn-secondary"
              onClick={() => setRestoreOpen(true)}
            >
              已有加密备份？从备份恢复
            </button>
          </div>
        )}

        {step === 2 && (
          <div class="onboarding-body">
            <h1 class="title">设置主密码</h1>
            <p class="muted-text">主密码用于保护本地加密账本，至少 8 个字符。</p>
            <input
              class="input"
              type="password"
              placeholder="输入主密码（至少 8 位）"
              value={password}
              onInput={(e) => setPassword((e.currentTarget as HTMLInputElement).value)}
            />
            <input
              class="input"
              type="password"
              placeholder="再次输入主密码"
              value={confirmPassword}
              onInput={(e) => setConfirmPassword((e.currentTarget as HTMLInputElement).value)}
            />
          </div>
        )}

        {step === 3 && (
          <div class="onboarding-body">
            <h1 class="title">Windows Hello 快速解锁</h1>
            <p class="muted-text">
              {biometricAvailable
                ? "开启后优先弹出 Windows Hello（指纹/人脸/PIN）；连续失败 3 次自动回退主密码。"
                : "当前设备未检测到可用 Windows Hello，您仍可通过主密码与 58 位恢复密钥解锁。"}
            </p>
            <label class="checkbox-row">
              <input
                type="checkbox"
                checked={enableHello && biometricAvailable}
                disabled={!biometricAvailable}
                onChange={(e) => setEnableHello((e.currentTarget as HTMLInputElement).checked)}
              />
              <span>启用 Windows Hello 解锁</span>
            </label>
          </div>
        )}

        {step === 4 && (
          <div class="onboarding-body">
            <h1 class="title">保存 58 位恢复密钥</h1>
            <p class="muted-text">
              忘记主密码时，这是唯一可解锁账本的应急凭证。与 macOS / Android 版通用。
            </p>
            <div class="recovery-key-box">{recoveryKey || "正在生成…"}</div>
            <button type="button" class="btn btn-secondary" onClick={copyRecoveryKey}>
              {copiedNotice ? "已复制" : "复制恢复密钥"}
            </button>
            <label class="checkbox-row">
              <input
                type="checkbox"
                checked={recoveryConfirmed}
                onChange={(e) => setRecoveryConfirmed((e.currentTarget as HTMLInputElement).checked)}
              />
              <span>我已将恢复密钥妥善保存到离线位置</span>
            </label>
          </div>
        )}

        {step === 5 && (
          <div class="onboarding-body">
            <h1 class="title">选择外观主题</h1>
            <p class="muted-text">可随时在侧边栏或设置页切换。</p>
            <div class="theme-choice-grid">
              {(
                [
                  { id: "system", label: "系统原生简洁" },
                  { id: "warm", label: "温暖记账本" },
                  { id: "dark", label: "深色数据面板" },
                ] as { id: ThemeMode; label: string }[]
              ).map((item) => (
                <button
                  key={item.id}
                  type="button"
                  class={theme === item.id ? "btn btn-primary" : "btn btn-secondary"}
                  onClick={() => selectTheme(item.id)}
                >
                  {item.label}
                </button>
              ))}
            </div>
          </div>
        )}

        {step === 6 && (
          <div class="onboarding-body">
            <h1 class="title">提醒与首个预算（可跳过）</h1>
            <label class="checkbox-row">
              <input
                type="checkbox"
                checked={dailyReminder}
                onChange={(e) => setDailyReminder((e.currentTarget as HTMLInputElement).checked)}
              />
              <span>每日 21:00 固定记账提醒偏好（无金额文案）</span>
            </label>
            <label class="checkbox-row">
              <input
                type="checkbox"
                checked={emptyDayReminder}
                onChange={(e) => setEmptyDayReminder((e.currentTarget as HTMLInputElement).checked)}
              />
              <span>当天无记录时才提醒</span>
            </label>
            <input
              class="input"
              type="text"
              placeholder="可选：首个预算名称（如 年度生活费）"
              value={firstBudgetName}
              onInput={(e) => setFirstBudgetName((e.currentTarget as HTMLInputElement).value)}
            />
            <input
              class="input"
              type="text"
              placeholder="可选：预算金额（元）"
              value={firstBudgetYuan}
              onInput={(e) => setFirstBudgetYuan((e.currentTarget as HTMLInputElement).value)}
            />
            <div class="field-row-inline">
              <input
                class="input input-compact"
                type="date"
                aria-label="首个预算开始日期"
                value={firstBudgetStart}
                onInput={(e) => setFirstBudgetStart((e.currentTarget as HTMLInputElement).value)}
              />
              <span class="muted-text">至</span>
              <input
                class="input input-compact"
                type="date"
                aria-label="首个预算结束日期"
                value={firstBudgetEnd}
                onInput={(e) => setFirstBudgetEnd((e.currentTarget as HTMLInputElement).value)}
              />
            </div>
          </div>
        )}

        {(localError || error) && (
          <div class="alert alert-danger">{localError ?? error}</div>
        )}

        <div class="security-actions">
          {step > 1 ? (
            <button
              type="button"
              class="btn btn-secondary"
              disabled={busy}
              onClick={() => {
                setLocalError(null);
                setStep((s) => s - 1);
              }}
            >
              上一步
            </button>
          ) : (
            <span />
          )}
          {step < TOTAL_STEPS ? (
            <button type="button" class="btn btn-primary" onClick={handleNext}>
              下一步
            </button>
          ) : (
            <button
              type="button"
              class="btn btn-primary"
              disabled={busy}
              onClick={() => void handleFinish()}
            >
              {busy ? "正在创建加密账本…" : "完成并进入账本"}
            </button>
          )}
        </div>
      </div>
    </main>
  );
}
