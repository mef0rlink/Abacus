<p align="right">
  <a href="README.md">English</a> | <strong>简体中文</strong> | <a href="docs/USER_GUIDE.md">User Guide (EN)</a> | <a href="docs/USER_GUIDE.zh-CN.md">使用指南 (中文)</a>
</p>

# Abacus

离线、本地加密的个人记账应用，提供 **macOS 原生版（SwiftUI）** 与 **Android 版（Jetpack Compose）** 双端实现。

- **物理零网络**：不声明任何网络权限或网络 entitlement，不连接任何远程服务器，所有账本数据仅存储在设备本地。
- **全程本地加密**：数据库全生命周期采用 **SQLCipher** 加密，支持应用密码、离线恢复密钥与系统生物识别（macOS Touch ID / Android 强生物识别）解锁。
- **三套主题**：内置系统原生浅色、温暖记账本、深色数据面板三套配色主题，并支持主题关联动态应用图标。
- **完整账本能力**：支出记录、收入分配、退款、快速记账、预算管理与归档结转、资金来源追踪、储蓄转移与偿还、周期支出、本地提醒、分类管理、历史筛选编辑、回收站恢复与清理、跨平台加密备份恢复（`ABACUSB1`）以及 CSV 导出。

> **语言说明**：目前 macOS 版和 Android 版的应用内界面语言**仅支持简体中文**（金额货币符号默认为 `¥`）。

## 仓库结构

```text
Abacus/
├── docs/
│   ├── USER_GUIDE.md          # User Guide (English)
│   └── USER_GUIDE.zh-CN.md    # 使用指南（简体中文）
├── macos/                     # macOS 原生版源码（Swift / SwiftUI / SQLCipher）与设计验收文档
├── android/                   # Android 版源码（Kotlin / Jetpack Compose / SQLCipher）与架构验收文档
├── README.md                  # Project overview (English)
└── README.zh-CN.md            # 项目说明（简体中文）
```

> **隐私说明**：公开上传前已移除原始本地验证/签名日志与构建缓存，并对文档与工程配置中的个人邮箱、签名 Team ID、设备序列号及本机绝对路径做了脱敏处理。

## 下载安装包

请前往 [GitHub Releases (`v1.0.0`)](https://github.com/mef0rlink/Abacus/releases/tag/v1.0.0) 下载预编译安装包及 `SHA256SUMS.txt` 校验文件：

| 平台 | 文件名 | 说明 |
| --- | --- | --- |
| macOS (Universal) | `Abacus-v1.0.0-macOS-universal.dmg` | 支持 Apple Silicon (`arm64`) 与 Intel (`x86_64`)；公开包采用 ad-hoc 签名（未经过 Apple 公证） |
| Android | `Abacus-v1.0.0-android.apk` | 已签名 Release APK，零网络权限 |
| 校验文件 | `SHA256SUMS.txt` | 两个安装包的 SHA-256 校验值 |

### macOS 首次打开提示

由于公开 `.dmg` 已移除个人开发证书并改为 ad-hoc 签名（未经过 Apple 公证），将 `Abacus.app` 拖入 `/Applications` 后，若系统提示无法打开：

1. 在访达中右键点击 `Abacus.app` → 选择「打开」；或
2. 在终端执行 `xattr -cr /Applications/Abacus.app` 后正常启动。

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
