<p align="right">
  <strong>English</strong> | <a href="README.zh-CN.md">简体中文</a> | <a href="docs/USER_GUIDE.md">User Guide (EN)</a> | <a href="docs/USER_GUIDE.zh-CN.md">使用指南 (中文)</a>
</p>

# Abacus

An offline, locally encrypted personal ledger app built for **macOS (SwiftUI)**, **Android (Jetpack Compose)**, and **Windows (Tauri 2 + Rust + Preact)**.

- **Zero Network Permissions**: Declares no network permissions/entitlements and never connects to any remote server. All ledger data stays exclusively on your device.
- **End-to-End Local Encryption**: Uses **SQLCipher** across the entire database lifecycle, protected by an app password, an offline Recovery Key, and optional biometric unlock (Touch ID on macOS / Class 3 strong biometrics on Android / Windows Hello on Windows).
- **Three Built-In Themes**: System Light, Warm Ledger, and Dark Dashboard, with theme-matched dynamic app icons.
- **Complete Personal Ledger Features**: Expenses, income allocation, refunds, quick entry, budgets with archival & savings rollover, fund source tracking, savings transfers & repayment, recurring expenses, local reminders, category management, history filtering & editing, Trash recovery/purge, cross-platform encrypted backup/restore (`ABACUSB1`), and CSV export.

> **Language Note**: The in-app UI is currently **Simplified Chinese only** (with currency formatted in `¥`).

## Repository Layout

```text
Abacus/
├── docs/
│   ├── USER_GUIDE.md          # User Guide (English)
│   └── USER_GUIDE.zh-CN.md    # 使用指南（简体中文）
├── macos/                     # Native macOS app (Swift / SwiftUI / SQLCipher)
├── android/                   # Native Android app (Kotlin / Jetpack Compose / SQLCipher)
├── windows/                   # Desktop Windows app (Tauri 2 / Rust / Preact / SQLCipher)
├── .github/workflows/         # Manual Windows release build workflow (workflow_dispatch)
├── README.md                  # Project overview (English)
└── README.zh-CN.md            # 项目说明（简体中文）
```

## Download Installers

Pre-built packages and `SHA256SUMS.txt` are available on [GitHub Releases (`v1.0.0`)](https://github.com/mef0rlink/Abacus/releases/tag/v1.0.0):

| Platform | File | Description |
| --- | --- | --- |
| macOS (Universal) | `Abacus-v1.0.0-macOS-universal.dmg` | Apple Silicon (`arm64`) & Intel (`x86_64`), not Apple-notarized |
| Android | `Abacus-v1.0.0-android.apk` | Signed Release APK with zero network permissions |
| Checksums | `SHA256SUMS.txt` | SHA-256 verification checksums for both installers |

### First-Launch Note on macOS

This release build is not Apple-notarized. After dragging `Abacus.app` into `/Applications`, if macOS blocks the first launch:

1. Open **System Settings → Privacy & Security** and click **Open Anyway**; or
2. Run `xattr -cr /Applications/Abacus.app` in Terminal once.

After that, subsequent launches work normally.

For detailed instructions on every feature, see the [User Guide (EN)](docs/USER_GUIDE.md) or [使用指南 (中文)](docs/USER_GUIDE.zh-CN.md).

## Build from Source

### macOS (`macos/`)

- **Requirements**: macOS + Xcode (Swift 6 / SwiftUI)
- Open `macos/Abacus.xcodeproj`, select your own Signing Team in Signing & Capabilities, and build/run the `Abacus` scheme.
- Run core unit tests from `macos/` with `swift test`.

### Android (`android/`)

- **Requirements**: JDK 21 (`JAVA_HOME`), Android SDK 35 (`ANDROID_HOME`), and the bundled Gradle Wrapper.
- From `android/`:
  - Pure JVM core tests: `./gradlew :core:test`
  - Build Debug APK: `./gradlew :app:assembleDebug`
  - Build Release APK: `./gradlew :app:assembleRelease` (requires your own local `keystore.properties`)

### Windows (`windows/`)

- **Requirements**: Rust (`stable`, `clippy`, `rustfmt`, `x86_64-pc-windows-msvc`), Node.js `>= 20`, and on Windows 10/11: WebView2 runtime + NSIS.
- From `windows/` on Windows: run `pwsh scripts/build-windows.ps1` (frontend build/test → static invariant gates → Release build → NSIS installer & portable ZIP → size assertions & SHA-256).
- Or trigger the **Build Windows Release** workflow manually (`workflow_dispatch`) in GitHub Actions.
