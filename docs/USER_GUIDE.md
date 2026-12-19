<p align="right">
  <a href="../README.md">README (EN)</a> | <a href="../README.zh-CN.md">README (中文)</a> | <strong>User Guide (EN)</strong> | <a href="USER_GUIDE.zh-CN.md">使用指南 (中文)</a>
</p>

# Abacus User Guide

Welcome to **Abacus**, an offline, SQLCipher-encrypted personal ledger for **macOS** and **Android**.

> **UI Language Note**: Both the macOS and Android apps currently display their in-app interface in **Simplified Chinese** only, with currency formatted in `¥`. English labels are provided alongside Chinese labels below for convenience.

---

## 1. Installation & First Launch

### macOS (`Abacus-v1.0.0-macOS-universal.dmg`)
1. Download `Abacus-v1.0.0-macOS-universal.dmg` from [Releases (`v1.0.0`)](https://github.com/mef0rlink/Abacus/releases/tag/v1.0.0).
2. Double-click the `.dmg` and drag `Abacus.app` into the `Applications` folder.
3. Because the public build is **ad-hoc signed** (no Apple notarization), if macOS blocks the first launch:
   - Right-click `Abacus.app` in `/Applications` → click **Open** → confirm **Open**; or
   - Run `xattr -cr /Applications/Abacus.app` in Terminal, then open the app normally.

### Android (`Abacus-v1.0.0-android.apk`)
1. Download `Abacus-v1.0.0-android.apk` from [Releases (`v1.0.0`)](https://github.com/mef0rlink/Abacus/releases/tag/v1.0.0).
2. Tap the APK to install (allow "Install unknown apps" for your browser or file manager if prompted).
3. The app enables Android's **`FLAG_SECURE`** screen protection to block screenshots and hide ledger contents in the recent-apps switcher.

---

## 2. Creating a Ledger & Security

On first launch, follow the onboarding flow to initialize your encrypted SQLCipher ledger:
1. **Set an App Password**: Protects your encrypted ledger database.
2. **Save Your Recovery Key**: Generated offline during setup. Store it in a safe place outside the device — if you ever forget your app password, the Recovery Key is required to unlock your ledger.
3. **Optional Biometric Unlock**:
   - **macOS**: Touch ID (prioritized when resuming a locked ledger if enabled).
   - **Android**: Class 3 strong biometrics (e.g., enrolled hardware fingerprint). Face unlock classified as "convenience" level is rejected by design so hardware Keystore protection is never downgraded.
4. **Locking & Auto-Lock**:
   - **macOS**: Press `Cmd+Shift+L` or click the lock button in the sidebar.
   - **Android**: Lock manually from the app or automatically according to your auto-lock settings in **设置** (Settings).

---

## 3. Quick Entry

Record transactions fast without navigating deep into the app:
- **macOS**:
  - Open Quick Entry with **`Cmd+N`** or from the **menu bar**.
  - Press **`Cmd+Return`** to save, or **`Esc`** to cancel.
- **Android**:
  - Add the **Abacus home-screen widget** (shows a quick-entry button only, never displays amounts).
  - Long-press the app icon to use the **记一笔** launcher shortcut.
  - Add the **记一笔** tile to Android **Quick Settings**.
  - Tap the in-app add button on the Overview/Ledger screen.
- **Supported Entry Types**:
  - **Expenses** (支出): optionally linked to an active budget.
  - **Income Allocation** (收入分配): allocate income directly across budgets and/or savings.
  - **Refunds** (退款): record a refund tied to an existing expense.

---

## 4. Core Views

| Chinese UI Label | English Meaning | What You Can Do |
| --- | --- | --- |
| **总览** | Overview | View current greeting, summary totals, quick actions, and recent activity. |
| **账目流水** | Ledger | Browse, filter, edit, refund, or delete entries. |
| **预算** | Budgets | Create/manage time-bounded budgets, view spent/remaining progress, archive ended budgets, and roll remaining balances into savings. |
| **分类** | Categories | Add, rename, and remove spending categories. |
| **储蓄** | Savings | View savings balance, track funding sources, transfer funds between pools, and record repayments from alternate sources. |
| **统计** | Statistics | Switch reporting periods to inspect income, expense, net totals, and trend charts. |
| **周期支出** | Recurring Expenses | Configure recurring expense rules and track due items; configure local reminders. |
| **回收站** | Trash | Restore soft-deleted expenses or permanently purge them. |
| **设置** | Settings | Switch themes, manage security & lock settings, configure reminders, export/restore encrypted backups, and export CSV. |

---

## 5. Themes & Dynamic App Icons

Switch between three visual themes inside **设置** (Settings):
1. **系统原生浅色** (System Light)
2. **温暖记账本** (Warm Ledger)
3. **深色数据面板** (Dark Dashboard)

Both macOS and Android dynamically update the app icon to match your selected theme.

---

## 6. Encrypted Backups (`ABACUSB1`), Restore & CSV Export

- **Encrypted Backup (`ABACUSB1`)**: Export your full ledger as a password-encrypted `.abacusbackup` archive from **设置** (Settings). The `ABACUSB1` format is compatible across macOS and Android, so you can migrate or mirror your encrypted ledger between devices offline.
- **Restore**: Select an `ABACUSB1` backup file and enter the backup password to restore.
- **CSV Export**: Export readable transaction records as CSV for spreadsheets or personal archiving. Store exported CSV files carefully, as CSV files are **unencrypted**.

---

## 7. FAQ & Notes

- **Does Abacus upload any data?** No. Both apps have zero network permissions/entitlements and work completely offline.
- **Can I switch the app UI to English?** Not yet — both apps currently ship with Simplified Chinese UI strings only and format amounts in `¥`.
- **Android reminders don't fire on time (Xiaomi / vivo / Huawei / etc.)**: Some Android OEM skins aggressively freeze background apps (e.g., OriginOS `fast_freezer`). If you rely on scheduled local reminders, allow Abacus to run in the background / auto-start in your phone's battery settings.
- **Forgot both password and Recovery Key?** Because Abacus uses true local encryption with no cloud server or backdoor, a ledger cannot be decrypted without either the password, the Recovery Key, or a previously saved backup + its password.
