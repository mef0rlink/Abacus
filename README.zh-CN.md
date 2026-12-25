<p align="right">
  <a href="README.md">English</a> | <strong>简体中文</strong> | <a href="docs/USER_GUIDE.md">User Guide (EN)</a> | <a href="docs/USER_GUIDE.zh-CN.md">使用指南 (中文)</a>
</p>

# Abacus

离线、本地加密的个人记账应用，提供 **macOS 原生版（SwiftUI）**、**Android 版（Jetpack Compose）** 与 **Windows 桌面版（Tauri 2 + Rust + Preact）** 三端实现。

- **物理零网络**：不声明任何网络权限或网络 entitlement，不连接任何远程服务器，所有账本数据仅存储在设备本地。
- **全程本地加密**：数据库全生命周期采用 **SQLCipher** 加密，支持应用密码、离线恢复密钥与系统生物识别（macOS Touch ID / Android 强生物识别 / Windows Hello）解锁。
- **三套主题**：内置系统原生浅色、温暖记账本、深色数据面板三套配色主题，并支持主题关联动态应用图标。
- **完整账本能力**：支出记录、收入分配、退款、快速记账、预算管理与归档结转、资金来源追踪、储蓄转移与偿还、周期支出、本地提醒、分类管理、历史筛选编辑、回收站恢复与清理、跨平台加密备份恢复（`ABACUSB1`）以及 CSV 导出。

> **语言说明**：目前各端的应用内界面语言**仅支持简体中文**（金额货币符号默认为 `¥`）。

## 仓库结构

```text
Abacus/
├── docs/
│   ├── USER_GUIDE.md          # User Guide (English)
│   └── USER_GUIDE.zh-CN.md    # 使用指南（简体中文）
├── macos/                     # macOS 原生版源码（Swift / SwiftUI / SQLCipher）
├── android/                   # Android 版源码（Kotlin / Jetpack Compose / SQLCipher）
├── windows/                   # Windows 桌面版源码（Tauri 2 / Rust / Preact / SQLCipher）
├── .github/workflows/         # Windows 手动打包工作流（workflow_dispatch）
├── README.md                  # Project overview (English)
└── README.zh-CN.md            # 项目说明（简体中文）
```

## 下载安装包

请前往 [GitHub Releases (`v1.0.0`)](https://github.com/mef0rlink/Abacus/releases/tag/v1.0.0) 下载预编译安装包及 `SHA256SUMS.txt` 校验文件：

| 平台 | 文件名 | 说明 |
| --- | --- | --- |
| macOS (Universal) | `Abacus-v1.0.0-macOS-universal.dmg` | 支持 Apple Silicon (`arm64`) 与 Intel (`x86_64`)，未经过 Apple 公证 |
| Android | `Abacus-v1.0.0-android.apk` | 已签名 Release APK，零网络权限 |
| 校验文件 | `SHA256SUMS.txt` | 两个安装包的 SHA-256 校验值 |

### macOS 首次打开提示

本发布包暂未经过 Apple 公证。将 `Abacus.app` 拖入 `/Applications` 后，首次打开如遇系统拦截：

1. 在「系统设置 → 隐私与安全性」中点击「仍要打开」；或
2. 在终端运行 `xattr -cr /Applications/Abacus.app`。

仅首次需要放行一次，之后即可正常双击打开。

功能详解请查阅 [使用指南 (中文)](docs/USER_GUIDE.zh-CN.md) 或 [User Guide (EN)](docs/USER_GUIDE.md)。

## 从源码构建

### macOS (`macos/`)

- **环境**：macOS + Xcode（Swift 6 / SwiftUI）
- 打开 `macos/Abacus.xcodeproj`，在 Signing & Capabilities 中配置你自己的 Signing Team，然后选择 `Abacus` Scheme 运行或归档。
- 可在 `macos/` 目录下执行 `swift test` 运行核心逻辑单元测试。

### Android (`android/`)

- **环境**：JDK 21（设置 `JAVA_HOME`）、Android SDK 35（设置 `ANDROID_HOME`），内置 Gradle Wrapper。
- 进入 `android/` 目录执行：
  - 纯 JVM 核心测试：`./gradlew :core:test`
  - 构建 Debug APK：`./gradlew :app:assembleDebug`
  - 构建 Release APK：`./gradlew :app:assembleRelease`（需自行配置本地 `keystore.properties`）

### Windows (`windows/`)

- **环境**：Rust（`stable`、`clippy`、`rustfmt`、`x86_64-pc-windows-msvc`）、Node.js `>= 20`，Windows 10/11 原生打包需 WebView2 运行时与 NSIS。
- 在 Windows 上进入 `windows/` 目录执行 `pwsh scripts/build-windows.ps1`（先构建测试前端 → 静态门禁 → Release 构建 → NSIS 安装包与便携 ZIP → 体积硬上限断言与 SHA-256）。
- 也可在 GitHub Actions 中手动触发 **Build Windows Release**（`workflow_dispatch`）完成 Windows 打包。
