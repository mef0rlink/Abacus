# Abacus Android 架构设计

> 文档状态：架构设计 v1.0（Android 迁移基线）  
> 日期：2026-12-18  
> 迁移源基线：macOS 版 Abacus（`Abacus-产品需求交接文档.md` v1.0、`Abacus-架构设计.md` v1.2、P0–P7 已验收实现及改进项 `IMP-001`~`IMP-005`、主题联动应用图标）  
> 目标目录：`<android-workspace>/`  
> 核心约束：极致轻量化、极低内存与存储占用、100% 本地离线、严格保持原版资金语义与安全闭环

---

## 1. 迁移目标、功能基线与产品边界

### 1.1 迁移目标
将原 macOS 原生个人记账应用 **Abacus** 完整迁移为**原生轻量化 Android 应用**，在保持全部财务计算口径、数据安全性、视觉层次与交互质感一致的前提下，针对移动端（手机与平板/折叠屏）特点重构导航、快捷记账入口、生物识别安全闭环与省电后台模型，实现更低的安装包体积、内存占用和磁盘开销。

### 1.2 100% 功能复刻基线
新 Android 版完整承接 macOS 版（含 P0–P7 及 `IMP-001`~`IMP-005`）的全部功能：

1. **基础定位与币种**：单用户、纯本地、完全离线、简体中文界面、人民币精确到分（`Long` 整数分表示，严禁任何层使用 `Float`/`Double`）。
2. **核心账目与退款**：
   - 支持支出、收入、退款三类账目；支持新增、编辑、不设时间上限的历史补记。
   - **支出**：金额必填、日期时间（默认当前，可改过去）、分类（选填，未选显示“未分类”）、关联预算（选填且可多选，勾选多个预算时每预算**全额扣减**而不分摊）、备注（选填）。
   - **收入**：普通收入不自动增加预算；支持拆分为多份分配至预算、储蓄或未分配资金，各份之和必须等于收入总额；后续资金转移不再次计作收入。
   - **退款**：必须关联原支出，支持部分与多次退款，累计退款不得超过原支出金额；**跨月退款追溯冲销原支出归属日统计**，到账日仅保留独立退款记录（不计入普通收入）；多预算关联支出退款时按原扣减额独立恢复各预算额度。
3. **任意周期重叠预算与储蓄资金池**：
   - 预算包含名称、金额、起止日期（含端点，允许任意时长与日期重叠）；支持预算金额、名称、日期修改历史记录（不覆盖历史）；支持超支前预警确认后保存（保留负余额与超支提示）。
   - 唯一虚拟**储蓄资金池**与**未分配资金池**；储蓄资金不能直接支付日常支出，需先转入预算或未分配资金。
   - 预算到期自动归档：正剩余自动转入储蓄，零不转，超支保留负余额；支持到期前手动延期与归档后重新延期；重新延期时自动取回储蓄资金或沿转移链追踪并由用户选择追回来源，随后逐笔列出遗漏期间账目供勾选补入。
4. **来源追踪与追溯修正**：
   - 基于 `fund_lots`、`lot_movements` 与独立 `deficit` 的按写入序 + ID **FIFO** 来源追踪；多来源不合并、各自保留根来源。
   - 补记旧支出、编辑金额/关联、删除或恢复导致已结转/已转出资金变动时，沿操作时间 DAG 追踪接收预算，支持**同源未耗用追回 + 显式替代来源偿还闭环**，不足时整项不提交，绝不静默制造储蓄/未分配负余额。
5. **流水、统计、分类与最近删除**：
   - 多条件组合筛选（日期范围、类型、分类、关联预算、备注关键词）及收入/支出/净额汇总（明确口径提示与本期退款到账）。
   - 日/周/月/年/任意区间统计：支出总额、收入总额、净额、每日支出趋势、分类构成（始终含“未分类”）、按月储蓄趋势。
   - 分类支持预置 10 类与自定义增改删；删除分类保留交易上的 `categoryNameSnapshot` 快照。
   - 软删进入“最近删除”（默认保留 30 天，到期自动永久清理）；支出带退款按 `trash_groups` 原子预览、删除与恢复；永久删除清除备注/名称等可恢复 payload，仅保留去标识化最小必要经济凭证。
6. **周期支出与本地提醒（含 `IMP-001`）**：
   - 支持每日/每周/每月固定支出规则；支持“自动入账”与“提醒后确认”双模式（新建默认自动入账）；月末 29/30/31 日遇短月自动按当月最后一天执行，后续仍按原设定日计算；同一规则同次到期幂等只记一笔，解锁时自动补记离线期间到期项目；超支或关联失效转为待处理。
   - 每日固定提醒与“当天无记录才提醒”双独立本地通知开关，默认 21:00。
7. **安全隐私、备份与导出（含 `IMP-002`、`IMP-005`）**：
   - 本地全库加密（SQLCipher）；库外版本化安全信封；密码（PBKDF2）、生物识别（指纹/面容，`AndroidKeyStore`）、256-bit Base32 恢复密钥 **三通路 OR 解锁**。
   - **优先生物识别（`IMP-002` / `IMP-005`）**：启动、自动锁返回及快捷入口记账需要认证时，自动弹出系统生物识别验证；连续认证失败达到阈值（最多 3 次请求）或取消/不可用/系统锁定时自动回退密码输入并聚焦输入框。
   - 支持“每次启动要求解锁”、离开前台倒计时自动锁定（立即/1/5/15/30/永不）、系统锁屏立即锁定。
   - **专用备份密码** + `ABACUSB1` 加密完整备份（含手动与按每日/每周自动备份至 SAF 本地目录/OTG U 盘）、generation 原子恢复（恢复前先安全备份当前库）、**与 macOS 版加密备份双向互通**；支持 RFC4180 + UTF-8 BOM + 公式注入防护的明文 CSV 导出。
8. **外观、动效与主题联动图标（含 `IMP-003`、`IMP-004`）**：
   - 三套统一语义 Token 主题：`系统原生简洁`（跟随系统明暗）、`温暖记账本`（米白与绿色）、`深色数据面板`（固定深色高对比）。
   - `IMP-003`：快速记账与编辑弹窗中的关联预算采用高辨识度勾选方框、主题底色、加粗边框及“已关联/未关联”文字提示。
   - `IMP-004`：所有主页面、最近删除页、BottomSheet、编辑弹窗完整继承当前主题表面色与文字对比度。
   - 主题联动应用图标：交叠圆角方环造型随主题自动切换颜色。

### 1.3 严格保留的“不做清单”与物理离线保证
- **业务不做清单**：不管理银行卡/支付宝/微信/现金等真实账户余额；不支持多币种与汇率；不导入旧账或从 CSV 导入；不保存小票照片附件；不提供预算使用比例预警或到期前预警；不在桌面小组件/锁屏/通知中显示具体金额；不做云同步与联网检查更新。
- **Android 物理级离线保证**：`AndroidManifest.xml` **完全不声明 `android.permission.INTERNET` 与 `android.permission.ACCESS_NETWORK_STATE`**，从操作系统沙盒层面杜绝任何网络请求可能。

---

## 2. 轻量化技术栈选型与对比论证

### 2.1 方案选型对比

| 候选技术栈 | Release APK (`arm64-v8a`) 体积预估 | 冷启动内存 (PSS) | 后台与启动开销 | 加密与跨端模型契合度 | 结论 |
|---|---|---|---|---|---|
| **纯原生 Kotlin + 精简 Compose + 直连 SQLCipher（无 Room / 无 Hilt）** | **~5.5 – 8.0 MB** | **~55 – 70 MB** | **无引擎预热、无常驻进程** | 100% 掌控 `BEGIN IMMEDIATE`、`temp_store=MEMORY` 与 `sqlcipher_export` | **采用** |
| 原生 Kotlin + Room + Hilt + Navigation-Compose + 扩展图标库 | ~18 – 30 MB | ~85 – 115 MB | KSP/反射/包装层开销大 | Room 隐式事务/连接池与定制 `sqlcipher_export` 耦合高 | 不采用 |
| Kotlin Multiplatform (KMP) + Compose Multiplatform | ~16 – 25 MB | ~90 – 120 MB | 跨平台抽象层冗余 | 仅支持单一 Android 目标，KMP 无必要复杂度 | 不采用 |
| Flutter + `sqflite_sqlcipher` | ~20 – 28 MB (含 `libflutter.so`) | ~110 – 150 MB | Skia/Impeller 引擎常驻显存高 | 非原生系统控件与生物识别/SAF 桥接成本高 | 不采用 |
| React Native / Hermes | ~25 – 35 MB+ | ~130 – 180 MB+ | JS Bridge/Herms VM 初始化慢 | 内存/包体远超轻量目标，安全内存清理不可控 | 不采用 |

### 2.2 精简技术栈清单（依赖白名单）

严格控制第三方库数量，只保留必要核心依赖：

| 层级 | 技术选型 | 轻量化与工程理由 | 明确剔除的常见重型库 |
|---|---|---|---|
| **语言与标准库** | Kotlin 2.0+、Kotlin Coroutines、Compile-time `kotlinx.serialization-json` | 无反射序列化、空安全、结构化并发 | Gson / Moshi（反射开销）、RxJava |
| **Android API 级别** | `minSdk = 26` (Android 8.0), `targetSdk = 35` (Android 15) | 原生内置 `java.time` (`Instant`/`LocalDate`/`ZoneId`)，免除 `coreLibraryDesugaring` 膨胀（省 ~1.2 MB） | Java 8 Desugaring 兼容包 |
| **UI 渲染** | Jetpack Compose（**仅** `ui` / `foundation` / `material3` / `activity-compose`） | 声明式单页面树、动态语义主题 Token、原生 Canvas 绘图 | `appcompat`、`fragment`、`constraintlayout`、Material Views |
| **导航与状态** | 自研轻量 `NavigationCoordinator`（~60 行）+ `StateFlow` + `AnimatedContent` | 零参数路由反射开销、完全可控的可打断 220ms 过渡动画 | `navigation-compose`、TCA/MVI 框架 |
| **图标资源** | 精简内置 Android Vector Drawable XML（~25 个，总计 < 40 KB） | 按需矢量缩放、极小包体 | **`material-icons-extended`**（会暴涨 **15–20 MB**） |
| **图表绘制** | Compose `Canvas` 原生自绘（~250 行） | 7 日柱状图、折线/面积趋势、分类构成条/环图，零三方库、无多余对象分配 | MPAndroidChart、Vico、Compose Charts |
| **依赖注入** | 纯手动构造注入 `AppComposition` | 零 KSP/kapt 编译开销、零运行期图构建内存 | Hilt、Dagger、Koin |
| **加密数据库** | `net.zetetic:sqlcipher-android`（固定 4.x，ABI 按 `arm64-v8a` 拆分） | 与原 macOS SQLCipher 4.x 字节级兼容，直接控制 `PRAGMA` 与 `sqlcipher_export` | **Room ORM**、Realm、ObjectBox |
| **密码学原语** | Android JDK 原生 `javax.crypto` (`PBKDF2WithHmacSHA256`, `AES/GCM/NoPadding`)、`AndroidKeyStore` + ~35 行 Kotlin `HKDF-SHA256` | 零额外加密库体积、硬件级 Keystore 绑定 | BouncyCastle、Tink、Jetpack Security-Crypto（已废弃且冗余） |
| **生物识别** | `androidx.biometric:biometric` | 官方标准 `BiometricPrompt` + `CryptoObject` 硬件密钥解封 | 厂商私有指纹 SDK |
| **本地提醒与快捷入口** | 原生 `AlarmManager` + `BroadcastReceiver` + `NotificationCompat`；`RemoteViews` 桌面小组件；`TileService`；`ShortcutManagerCompat` | 零常驻后台 Service、零 WorkManager 冗余数据库开销 | WorkManager（无需后台持久化任务队列）、Glance（小组件重型 Compose 桥接，省 ~1.5 MB） |

### 2.3 轻量化硬性量化指标（纳入 P0 与 P7 验收门槛）

- **Release APK 体积（`arm64-v8a`，启用 R8 Full Mode + `isShrinkResources = true`）**：**≤ 8.0 MB**（其中 `libsqlcipher.so` 约 3.0 MB，业务 + Compose 代码与资源 ≤ 5.0 MB）。
- **安装后应用自身占盘**（不含用户账本与本地备份）：**≤ 18.0 MB**。
- **冷启动后首页内存占用（PSS）**：**≤ 70 MB**。
- **后台资源开销**：**0 个常驻后台 Service**、**0 个常驻通知栏图标**、**0 个网络权限**、仅在用户开启提醒时注册系统级精确/准时闹钟。

---

## 3. 逻辑架构与三模块工程结构

### 3.1 源码编译依赖图

采用与原版一致的严格单向分层原则，利用 Gradle 多模块在**编译期物理阻断**循环依赖：

```mermaid
flowchart TD
  APP[":app (Android Application)<br/>Compose UI / ViewModels / AppComposition / Shortcuts / Tile / Widget"] --> CORE[":core (Pure JVM Kotlin)<br/>Domain 资金内核 + Application 用例 & LedgerCoordinator & 端口协议"]
  APP -->|仅在 AppComposition 中装配| DATA[":data (Android Library)<br/>SqlCipherDatabase / KeyEnvelope / Biometric / Backup / Alarm / CSV"]
  DATA --> CORE
```

- **`:core`（纯 `kotlin("jvm")` 模块）**：**物理禁止** import `android.*`、`androidx.*`、`net.sqlcipher.*` 或 UI 库。所有资金计算、不变量校验、`ProvenanceResolver`、`ImpactPlanner`、`LedgerCoordinator` 与端口接口均在此模块中，可在无模拟器的纯 JVM 环境 2 秒内完成全部核心单测。
- **`:data`（Android Library 模块）**：实现 `:core` 定义的 `LedgerStore`、`BackupService`、`SecurityPlatformPort`、`ReminderSchedulerPort` 等端口，封装 SQLCipher、AndroidKeyStore、SAF 文件系统与闹钟调度。
- **`:app`（Android Application 模块）**：包含 Compose UI、单向 `ViewState` ViewModel、`ThemeRegistry`、`MotionPolicy`、`AppComposition` 及 Android 系统入口（`MainActivity`、`QuickEntryActivity`、`AbacusTileService`、`QuickEntryWidgetProvider`、`ReminderReceiver`）。

### 3.2 目标工程目录树

```text
AbacusAndroid/
├── gradle/libs.versions.toml         # 集中锁定极简依赖版本
├── build.gradle.kts
├── settings.gradle.kts
├── core/                             # 纯 JVM Kotlin 模块（零 Android / SQL / UI 依赖）
│   └── src/
│       ├── main/kotlin/com/abacus/core/
│       │   ├── domain/               # Money, LedgerDate, Transaction, Budget, Funds,
│       │   │                         # LedgerCalculator, ProvenanceResolver, ImpactPlanner,
│       │   │                         # SettlementResolver, ChangePlan, LedgerInvariants
│       │   └── application/          # LedgerCoordinator, LedgerStorePort, SecuritySettings,
│       │                             # QuickEntryDraft, RecurringReminder, LedgerQueryService, ViewState
│       └── test/kotlin/com/abacus/core/
├── data/                             # Android 存储、加密、备份与平台服务模块
│   └── src/
│       ├── main/kotlin/com/abacus/data/
│       │   ├── storage/              # SqlCipherDatabase, LedgerSchema, SqlCipherLedgerStore,
│       │   │                         # GenerationStore, GenerationRestoreService,
│       │   │                         # ConsistentExportService, EncryptedBackupService,
│       │   │                         # BackupRetention, CsvExportService, LedgerValidation
│       │   ├── crypto/               # KeyEnvelopeService, HkdfSha256, SecurityEnvelope,
│       │   │                         # AndroidBiometricKeyStore, RecoveryKey
│       │   └── platform/             # AlarmReminderScheduler, SafDirectoryStore,
│       │                             # RecurringCatchUpRunner, AppIconSwitcher
│       └── androidTest/kotlin/com/abacus/data/  # 真实 SQLCipher / 断电故障注入 / 跨端备份测试
└── app/                              # Android 轻量化 UI 与系统入口模块
    └── src/
        ├── main/
        │   ├── AndroidManifest.xml   # 严禁声明 INTERNET 权限；含 3 个主题 icon activity-alias
        │   ├── res/drawable/         # ~25 个精简 Vector XML + 3 套交叠方环图标资源
        │   ├── res/layout/           # 隐私小组件极简 RemoteViews XML
        │   └── kotlin/com/abacus/app/
        │       ├── composition/      # AbacusApplication, AppComposition, AppSessionModel
        │       ├── navigation/       # AppRoute, NavigationCoordinator, AdaptiveShell
        │       ├── theme/            # ThemeID, ThemePalette, DesignTokens, MotionPolicy, CanvasCharts
        │       ├── features/         # overview, quickentry, ledger, budgets, savings,
        │       │                     # statistics, categories, recurring, trash, settings, lock, onboarding
        │       └── android/          # MainActivity, QuickEntryActivity, AbacusTileService,
        │                             # QuickEntryWidgetProvider, ReminderReceiver, BootReceiver
        └── androidTest/kotlin/com/abacus/app/   # Compose UI 流程、三主题与轻量化包体/内存验收
```

---

## 4. 核心资金模型、数据表与跨端兼容设计

### 4.1 金钱语义、日期与不变量（完全继承原版）

1. **`Money` 定点整数分**：内部为 `cents: Long`，提供溢出安全的 `plusExact` / `minusExact` / `timesExact`（使用 `Math.addExact` 等）。交易金额严格 `> 0`；池余额与 `posting.delta` 可为 `0` 或负数。
2. **双事实同源同事务**：`transactions` 为统计事实，`postings` 为只追加的余额事实（`balance = SUM(postings.delta)`）。二者由 `ImpactPlanner` 编译出的同一个 `ChangePlan` 在单次 `BEGIN IMMEDIATE` SQLite 事务中原子写入。**任何表不存可写 `balance` 或 `remaining` 字段**。
3. **时间与统计口径**：
   - `occurredAt`（真实时间戳 `Long` epoch millis/seconds）、`accountingDate`（固定 `Asia/Shanghai` 时区的 `LocalDate` `YYYY-MM-DD`）、`recordedAt`（操作时间戳）三者独立存储，避免跨时区旅游或系统时区变化改变历史账日。
   - 预算起止含当天，半开区间 `[start, end + 1)`；周以周一为首日，自然月固定；预算关联时允许覆盖或日期校验按原规则一致。
   - 分类快照固化在 `transactions.category_name_snapshot` 中，修改分类定义名不追溯篡改历史记录。

### 4.2 17 张核心数据表（`user_version = 5`，与 macOS 版 Schema 对齐）

为保证财务逻辑严谨性并支持与 macOS 版加密备份直接互通，Android 版 SQLCipher 表结构与 `AbacusApp/Infrastructure/Storage/LedgerSchema.swift` 保持逐表一致：

| 序号 | 表名 | 职责 | 核心约束 |
|---|---|---|---|
| 1 | `ledger_meta` | 全局单行元数据 (`id=1`) | `revision` 每次域写入递增，`schema_version = 5` |
| 2 | `categories` | 分类定义 | 软删除 (`deleted_at`) |
| 3 | `operations` | 原子操作与幂等审计 | `idempotency_key UNIQUE`，保存 `command_fingerprint` 与脱敏前后摘要 |
| 4 | `budgets` | 预算生命周期 | `start_date <= end_date`；`status IN ('future','active','archived','deleted')`；`lifecycle_generation` |
| 5 | `pools` | 资金池定义 | `kind IN ('budget','savings','unallocated')`；`savings` 与 `unallocated` 各唯一 |
| 6 | `transactions` | 统计事实（支出/收入/退款） | `amount_cents > 0`；`(type = 'refund') = (original_expense_id IS NOT NULL)` |
| 7 | `expense_budget_links` | 支出↔预算全额扣减事实 | `PRIMARY KEY (expense_id, budget_id)`，记录各自 `deducted_amount_cents` |
| 8 | `income_allocations` | 收入多份拆分去向 | 同笔分配之和必须等于收入总额 |
| 9 | `postings` | 只追加余额事实 | `balance = SUM(delta_cents)` |
| 10 | `fund_lots` | 不可变来源片段 | 禁止存可写 `remaining`；`origin_operation_id` 与 `parent_lot_id` 不可变 |
| 11 | `lot_movements` | 片段流转/消费/释放/补偿/缺口 | `kind IN ('issue','transferOut','transferIn','consume','release','compensate','deficit')` |
| 12 | `budget_settlements` | 归档结转记录 | `UNIQUE (budget_id, lifecycle_generation)`，记录 `target_amount_cents` 与 `carried_amount_cents` |
| 13 | `budget_changes` | 预算金额/名称/日期变更历史 | 只追加，不覆盖历史 |
| 14 | `recurring_rules` | 周期支出模板 | `template_json`（含 `automatic`/`confirmation` 模式与短月末规则）、`is_enabled` |
| 15 | `recurring_occurrences` | 周期到期实例去重 | `UNIQUE (rule_id, occurrence_key)` |
| 16 | `settings` | 非密钥应用设置 | 键值存储，严禁存放明文密钥 |
| 17 | `trash_groups` | 最近删除原子分组 | `group_id`, `member_refs`, `deleted_at`, `purge_after`（默认 30 天） |

### 4.3 统一写屏障与事务流程

```text
UI 发起命令
  └─▶ LedgerCoordinator (Coroutine Mutex 串行化 + Dispatchers.IO)
        1. prepare(command, expectedRevision): 只读状态校验解锁态 -> 运算 ImpactPlanner -> 返回 ChangePlan（零写入）
        2. UI 决策: 仅在存在超支 / 追回源选择 / 删除影响时弹窗确认；普通记账直接进入提交
        3. commit(plan, userSelections, idempotencyKey):
             └─▶ 开启 SQLCipher `BEGIN IMMEDIATE` 事务（事务内严禁挂起/弹窗）
                   a. 复检会话未锁定（锁定直接拒绝）
                   b. 查询 operations(idempotency_key)：同 key 同指纹幂等返回；同 key 不同指纹报错
                   c. 校验 ledger_meta.revision == plan.expectedRevision，不符抛出 STALE_PLAN
                   d. 事务内复核资金池与 lot 可用额度（不擅自替用户更改追回来源）
                   e. 原子写入 transaction / links / allocations / postings / lots / movements / audit / revision + 1
                   f. COMMIT；失败全部 ROLLBACK，保证零残留
```

---

## 5. 移动端（Android）专项架构重构

macOS 桌面环境与 Android 移动环境在交互形态、后台生命周期、存储权限和密钥硬件上存在本质差异。本节明确迁移中的架构重构策略：

### 5.1 平台能力映射总表

| 能力域 | macOS 原版实现 | Android 轻量重构方案 |
|---|---|---|
| **主窗口导航** | `NavigationSplitView` 固定左侧边栏（9 项） | **响应式双态壳**：手机竖屏底栏 4 Tab + FAB + 抽屉；平板/横屏自动切换左侧 `NavigationRail` |
| **快速记账入口** | 顶部菜单栏图标 + 全局快捷键 `⌥⌘K` | **四重零常驻入口**：应用内常驻 FAB + 桌面长按 App Shortcut + 下拉控制中心 Tile + 隐私桌面小组件，直达透明 `QuickEntryActivity` / BottomSheet |
| **后台与定时任务** | 菜单栏常驻进程后台执行 | **零常驻进程**：自动入账、归档结转、30 天清理、待补自动备份在**解锁进入前台时幂等补执行**；本地提醒交由系统 `AlarmManager` |
| **应用锁与生物识别** | Keychain (`biometryCurrentSet`) + `LAContext` | `AndroidKeyStore` 硬件级对称密钥（`setUserAuthenticationRequired(true)` + 生物特征变更失效）+ `BiometricPrompt` + `CryptoObject` |
| **防截屏与锁屏保护** | 离开窗口合并倒计时 + 锁屏通知 | `ProcessLifecycleOwner` 前后台监听 + 锁定时/切后台启用 `WindowManager.LayoutParams.FLAG_SECURE` 屏蔽多任务缩略图 |
| **数据存储与备份目录** | App Sandbox `Application Support` + 安全书签 | 私有目录 `filesDir/ledger/gen-<id>/` + SAF `ACTION_OPEN_DOCUMENT_TREE` 持久化目录权限（支持本地存储与 OTG U 盘） |
| **动态应用图标** | 运行时 `NSApplication.applicationIconImage` | 3 组 `<activity-alias>` + 同一套矢量 Adaptive Icon，切主题后在切后台时安全生效 |

### 5.2 移动端导航与信息架构（9 大页面的手机适配）

原 macOS 版有 9 个一级路由，手机小屏若全部塞入底部导航会导致严重拥挤。重构为：
- **手机模式（`< 600dp`）**：
  - **BottomNavigationBar（4 个高频 Tab）**：`总览`、`账目流水`、`预算`、`统计`。
  - **居中/右下醒目“记一笔”FAB**：任意核心页面一键唤起一屏快速记账 BottomSheet。
  - **左上角抽屉菜单（`ModalNavigationDrawer`）**：直达剩余 5 个低频/管理页（`储蓄`、`分类`、`周期支出`、`最近删除`、`设置`），同时支持从`总览`页的“当前储蓄总额”卡片直接点击跳转至`储蓄`页。
- **平板/折叠屏展开/横屏（`≥ 600dp`）**：
  - 自动切换为左侧 `NavigationRail`（展开或紧凑图标列），并保持内容区 `maxWidth = 900dp` 居中留白，完整延续桌面端的清晰层次。

### 5.3 轻量级快速记账矩阵（替代菜单栏与全局热键）

在保持“**不常驻后台、不在外部显示金额**”的前提下，为 Android 提供与 macOS `⌥⌘K` 同等迅捷的 4 条触发路径：
1. **应用内 FAB**：点击立即弹出单屏 `ModalBottomSheet`，字段从上到下保持原版优先级：账目类型切换（支出/收入/退款）→ 超大数字金额输入（自动拉起或内置轻量化数字小键盘）→ 日期时间 → 分类标签 → 高对比度多选预算卡片（`IMP-003`）→ 备注 → 保存。
2. **Android App Shortcuts（静态 + 可固定桌面）**：长按桌面 Abacus 图标显示“记一笔”，支持用户在系统桌面直接拖出独立的“记一笔”快捷图标，点击直达轻量透明窗口 `QuickEntryActivity`。
3. **Quick Settings Tile（控制中心磁贴）**：实现 `TileService`（系统仅在用户下拉状态栏时绑定，平时 0 内存消耗）。用户在微信/支付宝消费后，下拉控制中心点击“Abacus 记一笔”直接弹出快速记账窗。
4. **隐私桌面小组件（`AppWidgetProvider` + 纯 `RemoteViews`）**：提供 1×1 与 2×1 极简“记一笔”卡片，仅展示主题方环图标与按钮文字，**不显示余额或今日支出**，触发前不打开数据库。

### 5.4 安全闭环与生物识别细节（落实 `IMP-002` & `IMP-005`）

1. **三通路 OR 密钥信封**：
   - 数据库主密钥为随机生成的 256-bit `DEK`（`ByteArray(32)`）。
   - **密码通路**：密码 + 随机 16 字节盐经 `PBKDF2WithHmacSHA256`（设备校准 ~300ms，下限 100,000 次、上限 2,000,000 次迭代）派生 `KEK`，再用 `AES/GCM/NoPadding` 包裹 `DEK`，写入库外 `envelope.json`。
   - **恢复密钥通路**：随机 256-bit 数据附带 4 字节 SHA-256 校验码，编码为 58 位 Base32 分组字符串（格式与 macOS 版 `RecoveryKey.swift` **逐字符兼容**），经 `HKDF-SHA256` 派生独立密钥包裹同一份 `DEK`。
   - **生物识别通路**：在 `AndroidKeyStore` 生成硬件级 `AES-256-GCM` 密钥 `abacus_bio_kek_<genID>`，强制设置 `setUserAuthenticationRequired(true)`（仅强生物识别 `BIOMETRIC_STRONG`）及 `setInvalidatedByBiometricEnrollment(true)`（系统录入新指纹即失效，防止篡改，且用户仍可通过密码或恢复密钥正常访问）。开启指纹时，将 `DEK` 用此密钥加密保存；解锁时经 `BiometricPrompt.authenticate(promptInfo, CryptoObject(cipher))` 硬件解封 `DEK`。
2. **统一 `UnlockFlow` 状态机**：
   - 主界面、自动锁定返回、`QuickEntryActivity` 共享同一份会话解锁状态机，确保“未解锁绝对不查库、不渲染草稿”。
   - 满足“已配置生物识别且当前需要认证”时，界面呈现即自动触发 `BiometricPrompt`，无需先点击按钮。
   - **最多连续 3 次**返回系统级错误/失败后，或遇到用户点击取消/负向按钮“使用密码”、硬件不可用、系统生物识别锁定（`ERROR_LOCKOUT`）时，立即关闭生物识别请求并自动聚焦到密码输入框；切换前后端或切换快捷窗口时不重置失败次数，防止无限弹窗骚扰；切入密码模式后若出现迟到的异步回调结果，立即按会话 token 丢弃。
3. **内存清理与后台隐私遮罩**：
   - 锁定动作执行：清空 Compose ViewModel 中的 `ViewState` 与快速记账草稿 → 取消挂起的协程读取 → 关闭 `SqlCipherDatabase` → 将持有的 `DEK` `ByteArray` 逐字节覆写为 `0` → 为 `Activity` 窗口挂载 `FLAG_SECURE`。

### 5.5 加密存储、Generation 原子恢复与 macOS 备份双向互通

1. **目录与 Generation 指针**：
   - 应用私有目录结构：
     ```text
     filesDir/ledger/
     ├── active_generation.json        # 原子写入切换代次指针 + SHA-256 校验
     └── generations/<gen-uuid>/
         ├── ledger.db                 # SQLCipher 4 加密主库（PRAGMA temp_store = MEMORY）
         ├── ledger.db-wal / -shm
         └── envelope.json             # 库外安全信封（密码 + 恢复密钥 + 生物识别密文引用）
     ```
2. **跨端兼容的 `ABACUSB1` 加密备份容器**：
   - 完整沿用 macOS 版 `EncryptedBackupService.swift` 的二进制容器规范：
     - 8 字节魔数 `"ABACUSB1"`
     - 4 字节 Big-Endian Header 长度 + JSON Header（`formatVersion = 1`、专用备份密码 `KeyEnvelope`、AES-GCM 加密的 `Manifest`）
     - 使用 `sqlcipher_export` 生成的独立加密 SQLite 载荷（附带文件级 SHA-256 校验与 `schemaDigest` 校验）
   - 实测保证：macOS 导出的 `.abacusbackup` 文件复制到 Android 后输入同一备份密码可直接验证恢复；Android 导出的备份文件在 macOS 版上同样可恢复（版本 `user_version <= 5`）。
3. **原子恢复安全网**：
   - 选择备份并输入备份密码校验通过 → 在加密隔离目录还原并验证账目不变量 → **先自动为当前在用库创建一份本地安全备份** → 获取写屏障停止所有读写并关闭连接 → 迁移（仅允许低版本升至高版本，**拒绝 schema 降级**）并原子切换 `active_generation.json` → 用本机应用密码与生物识别重新封装新 `DEK` → 验证成功后再清理旧代。任意环节失败或强杀，重启后自动回落到完整旧代或完整新代。

### 5.6 主题系统、动效与动态应用图标

1. **单棵 UI 树 + 语义 Token 替换**：
   - 定义 `AbacusThemePalette`（含 `background`、`surface`、`elevatedSurface`、`primaryText`、`secondaryText`、`accent`、`income`、`expense`、`warning`、`divider`、`focusRing`、`chartSeries`），所有页面与弹窗统一读取 `LocalAbacusTheme.current`，**严禁硬编码十六进制色值**（确保 `IMP-004` 全局一致）。
   - 三套主题：`SystemNative`（跟随 Android 系统浅/深色）、`WarmLedger`（米白 `#FAF6EE` + 纸质卡片 `#FFFFFF` + 深森绿 `#2E6F56` 强调）、`DarkData`（深邃蓝黑 `#0E141B` + 高对比薄荷绿 `#4FD1A5`）。
2. **可打断动效与无障碍适配**：
   - 集中定义 `MotionTokens`：页面切换 `220ms`（FastOutSlowInEasing）配合 `12dp` 水平轻位移与淡入淡出；卡片/数字更新 `180ms`；全部动画基于状态 `AnimatedContent` 实现，支持随时打断，**永不阻塞用户输入或保存操作**。
   - 运行时监听系统 `Settings.Global.ANIMATOR_DURATION_SCALE`（当为 `0f` 时自动降级为 `≤ 120ms` 淡入或直接切换，等价于 macOS Reduce Motion）。
3. **主题联动应用图标**：
   - 在 `AndroidManifest.xml` 为主入口声明 3 个 `<activity-alias>`（分别对应 `SystemNative`、`WarmLedger`、`DarkData` 图标，均采用原版“两个交叠圆角方环”矢量前景 + 对应主题底色）。
   - 切换主题后记录目标别名；为避免部分国产 Android ROM 在切换主启动器 alias 时立即杀掉前台进程导致界面闪烁，默认在**应用切入后台时**或用户确认切换后立即通过 `PackageManager.setComponentEnabledSetting(..., DONT_KILL_APP)` 完成图标切换，同时不打断快捷方式和通知状态。

---

## 6. 默认值固化、诊断与测试金字塔

### 6.1 固化的产品默认值

| 配置项 | 默认值与可选范围 |
|---|---|
| 自动备份 | 选定 SAF 目录前关闭；开启后默认每日 `22:00` 检查窗口（实际在未锁前台/下次解锁时执行），保留最近 **7 份每日 + 4 份每周** |
| 每日记账提醒 | 默认 `21:00`，默认关闭；“固定提醒”与“当天无记录才提醒”双独立开关 |
| 自动锁定时长 | 默认 **5 分钟**；可选 `立即 / 1 / 5 / 15 / 30 分钟 / 永不`（系统锁屏始终立即锁定） |
| 恢复密钥格式 | 随机 256-bit + 4 字节 SHA-256 校验，58 位 Base32 按 5 字符短横线分组 |
| 预置分类（10 个） | 餐饮、交通、购物、住房、娱乐、医疗、教育、旅行、订阅、其他（各配精简 Vector 图标） |
| CSV 导出规范 | UTF-8 BOM + RFC4180、`YYYY-MM-DD`、RFC3339 带时区时间、人民币两位小数字符串、`= + - @ \t \r` 开头公式注入转义；未解锁禁止导出 |
| 核心错误码 | `REFUND_EXCEEDS_EXPENSE`、`INSUFFICIENT_RECOVERABLE_FUNDS`、`STALE_PLAN`、`DATABASE_LOCKED`、`BACKUP_INCOMPATIBLE` |

### 6.2 脱敏诊断与三层测试金字塔

- **脱敏日志边界**：仅在 Debug 包输出 `operationID`、`errorCode`、页面路由与耗时毫秒；**严禁在 Logcat、Crash 栈或本地文件中记录金额、备注、分类名称、密码、恢复密钥或 SQL 明文**。Release 包通过 R8 移除 `Log.d`/`Log.v`。
- **三层测试金字塔**：
  1. **`:core` 纯 JVM 单测（`./gradlew :core:test`）**：毫秒级运行，覆盖全部 `Money` 溢出、时区边界、预算生命周期、FIFO 来源追踪、多跳防环、替代偿还、随机操作序列全量重算等价性。
  2. **`:data` 真实 SQLCipher 仪器测试（`./gradlew :data:connectedAndroidTest`）**：真机/模拟器实测 `PRAGMA cipher_version`、错误密码/密钥拒开、WAL/临时目录明文扫描零命中、并发 `STALE_PLAN` 零写入、`ABACUSB1` 断电故障注入恢复、macOS 备份样本跨端导入验证。
  3. **`:app` Compose UI 与轻量化专项验收**：覆盖端到端场景 A–I、三主题 × 手机/平板布局无裁切重叠、快速切页可打断、动画缩放为 0 降级、APK 体积 / 安装占盘 / 冷启动 PSS / 零 `INTERNET` 权限自动化检查。
