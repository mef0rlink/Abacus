# Abacus Android 开发计划

> 文档状态：开发计划 v1.0（Android 迁移执行基线）  
> 日期：2026-12-18  
> 依据文档：`Abacus-Android-架构设计.md`（v1.0）及 macOS 原版基线（`Abacus-产品需求交接文档.md`、`Abacus-开发计划.md`、`docs/改进清单.md`）  
> 目标目录：`<android-workspace>/`（所有新工程源码与验收产物均置于此目录下）

---

## 1. 本机环境前置现状核查

以下 Android 构建与测试环境均已补齐并统一安装至 `<android-toolchain>/`，已满足 `P0` 启动条件：

- **JDK 21 LTS**：`<android-toolchain>/jdk-21.jdk`（Temurin OpenJDK 21.0.13.1 LTS，macOS `aarch64`）
- **Gradle**：`<android-toolchain>/gradle-8.11.1`（Gradle 8.11.1）
- **Android SDK**：`<android-toolchain>/android-sdk`（已安装 `cmdline-tools/latest`、`platform-tools`、`platforms;android-35`、`build-tools;35.0.0`、`emulator`、`system-images;android-35;google_apis;arm64-v8a`）
- **Android 模拟器 AVD**：`<android-toolchain>/android-avd`（已创建 `abacus_api35`，Pixel 6 / API 35 / `arm64-v8a`）
- **Shell 环境变量**：已在 `~/.zshrc` 配置 `JAVA_21_HOME`、`ANDROID_HOME`、`ANDROID_SDK_ROOT`、`ANDROID_AVD_HOME`、`GRADLE_HOME` 与对应 `PATH`（保留原有 `~/.zprofile` 中的 `JAVA_HOME` 不变，构建时指定 `JAVA_21_HOME` 或 Gradle toolchain）

---

## 2. 使用方法与命令约定

1. **一阶段一对话，严格串行推进**：`P0 → P7` 每个阶段**必须在新开对话中独立执行**，阶段之间严格串行，**禁止跨阶段双线并行开发**；前置进程完成门槛未全绿并完成验收归档前，禁止进入下一进程。
2. **新对话接棒核查**：每个新对话开始施工前，先读取 `AGENTS.md`、`Abacus-Android-架构设计.md`、本文档以及上一阶段的 `docs/P<n-1>-验收报告.md`（P1 及之后），确认前置门槛与工作区 Git 状态干净后再动工。
3. **禁止跨进程提前施工**：每个进程严格限定在“本进程范围”内，“明确不做”的模块不得提前混入。
4. **计划模型独立 Review 门禁（严禁执行模型自审）**：每个阶段完成代码实现、本阶段全部测试与此前全量回归后，**执行模型不得自行宣布验收通过或直接提交阶段最终 Git commit**，必须将变更文件清单、diff 摘要及全部真实测试/回归命令与原始输出交回**计划模型**（在双模型执行模式下通过 `enter_plan_mode` 交回计划模型）进行独立 Review。计划模型负责审查代码质量、阶段边界、架构与轻量化红线、退出门槛及实测证据；若发现问题则退回执行模型修复并重新 Review，直至全项通过。
5. **验收归档与本地提交**：仅在**计划模型 Review 明确通过后**，方可定稿并落盘 `docs/P<n>-验收报告.md`（记录变更文件清单、本阶段与全量回归真实命令及原始输出、计划模型 Review 结论、遗留问题），随后初始化（仅 P0）或提交本地 Git（未经用户要求不 push）。
6. **常用验证命令约定（P0 工程落地后生效）**：
   - 纯 JVM 内核单测：`./gradlew :core:test`
   - 真实 SQLCipher 仪器测试：`./gradlew :data:connectedAndroidTest`
   - Compose UI 与端到端验收：`./gradlew :app:connectedAndroidTest`
   - Release 轻量化包体构建：`./gradlew :app:assembleRelease`（配合 `apkanalyzer` / APK 字节校验）

---

## 3. 一页式路线图表（M0–M4，P0–P7）

| 里程碑 | 进程 | 前置依赖 | 核心交付 | 退出门槛 |
|---|---|---|---|---|
| **M0 地基与资金内核** | **P0 工程骨架、环境与技术可行性** | 本机环境准备 | `:core`(纯 JVM) / `:data` / `:app` 三模块骨架；依赖白名单；`sqlcipher-android` 实测；最小密钥信封与 `sqlcipher_export` 往返；确定性 fixture；R8 空壳包体与零 `INTERNET` 权限基线 | JDK 21 + SDK 35 编译通过；`PRAGMA cipher_version` 非空；错钥拒开；WAL/临时文件明文扫描零命中；导出恢复往返成功；APK 无 `INTERNET` 权限且建立体积基线 |
| **M0** | **P1 纯 Kotlin 资金内核** | P0 | `Money`（Long 分溢出安全）、`LedgerDate`（Asia/Shanghai）、交易/分类快照/退款校验/收入拆分、重叠预算与超支、`postings`/`lots` 基础语义、`ChangePlan` 与不变量校验 | `:core:test` 全绿；不变量对构造脏数据必报错；静态/编译检查确认 `:core` 零 `android.*`/SQL/Compose 依赖；场景 A–C、F、G 规则逐条有单测对应 |
| **M1 加密账本与首个界面** | **P2 加密账本与统一写入** | P1 | 完整 v5 17 表 DDL 与迁移、`SqlCipherDatabase`、`SqlCipherLedgerStore`、`LedgerCoordinator`（Mutex + `BEGIN IMMEDIATE`）、`prepare→preview→commit`、`revision` (`STALE_PLAN`)、`idempotency_key` 幂等、基础账目/预算/分类用例 | `:data:connectedAndroidTest` 真实 SQLCipher 全绿；重复提交与并发冲突 `STALE_PLAN` 通过；失败事务零业务写入有表计数证据；A–C、F、G 集成层通过 |
| **M1** | **P3 首个可用纵向界面** | P2 | `AppComposition`、三主题语义 Token、`MotionPolicy`（220ms/180ms/动画缩放降级）、单向 `ViewState`、响应式双态主壳（底栏 4 Tab + FAB + 抽屉 / 宽屏 Rail）、总览（Canvas 7 日柱状图）、一屏快速记账 BottomSheet（含 `IMP-003`）、基础流水/预算/分类 | A–C、F、G 端到端 UI 测试通过；手机竖屏与平板横屏无裁切/重叠/多余横滑；快速切页可打断且最终路由正确；开启动画缩放为 0 时降级生效；无乐观改余额 |
| **M2 来源追踪与历史一致性** | **P4 来源追踪与资金转移** | P3 | 完整 FIFO `fund_lots`/`lot_movements`、独立 `deficit` 与贷入先补缺口、`ProvenanceResolver`、多跳与操作 DAG 防环、等额池间转移、精确 `sourceMovementID`/`reversesMovementID` 退款释放、显式替代来源偿还闭环、储蓄与未分配资金页面 | 多跳/循环注入/替代来源/不足整项不提交测试全绿；重复退款释放被拒；transfer 不计收支；储蓄与未分配余额恒 `≥ 0`；**确认尚未开启真实自动归档** |
| **M2** | **P5 历史生命周期与查询一致性** | P4 | 预算归档结转（`R/T/S/Delta` + generation 幂等）、延期/重新延期资金回收、遗漏期间账目逐笔勾选补入、补记/编辑/删除/恢复追溯修正、30 天最近删除（`trash_groups` 原子恢复与去标识化清理）、多条件搜索筛选、完整统计页（Canvas 图表 + “未分类”） | 场景 D、E 端到端通过；随机增改删恢复序列全量重算与增量完全一致；统计口径逐条有测试；**D、E 通过后才开启真实数据自动归档** |
| **M3 安全、备份与恢复** | **P6 安全闭环、加密备份与恢复** | P5 | 首次引导（密码与恢复密钥不可跳过）、三通路 OR 解锁（优先 `BiometricPrompt` 自动弹出，3 次失败回退密码并聚焦，覆盖启动/自动锁/快捷入口 `IMP-002`/`IMP-005`）、`FLAG_SECURE` 防截屏、专用备份密码、SAF 目录授权、`ABACUSB1` 加密备份与轮换、generation 原子恢复（先安全备份）、跨端 macOS 备份导入验证、CSV 导出 | 场景 H 通过；中断/强杀故障注入恢复落在完整旧代或完整新代；错钥/新指纹失效拒开；schema 降级拒绝；迁移失败原库不变；macOS `.abacusbackup` 实测导入通过；CSV 注入防护测试通过 |
| **M4 系统集成与轻量化收口** | **P7 系统集成、轻量化调优与发布** | P6 | 补全全部设置页（`IMP-004` 全局主题一致）、周期支出（含 `IMP-001` 自动入账与短月末顺延）、`AlarmManager` 本地通知（每日固定 + 当天无记录条件提醒）、App Shortcuts + Quick Settings Tile + 零金额隐私桌面小组件、主题联动动态图标（`<activity-alias>`）、TalkBack 无障碍、轻量化体积/内存实测与签名打包 | 场景 I 与 A–I 全回归通过；`arm64-v8a` Release APK **≤ 8.0 MB**、安装占盘 **≤ 18.0 MB**、冷启动 PSS **≤ 70 MB**；`AndroidManifest` 零 `INTERNET` 权限；0 常驻后台 Service；真机可安装运行 |

---

## 4. 进程详细施工模板（P0–P7）

### P0：工程骨架、环境与技术可行性

- **目标**：配置 JDK 21 与 Android SDK，建立 `:core`/`:data`/`:app` 三模块最小工程，实测 `sqlcipher-android`、库外密钥信封、`sqlcipher_export` 闭环及 R8 包体/权限基线。**不做业务页面**。
- **前置条件**：已确认迁移目标与 `Abacus-Android-架构设计.md`；完成 JDK 21 与 Android SDK 35 安装。
- **本进程范围**：
  - Gradle Wrapper + Kotlin 2.x + `libs.versions.toml`（严格锁定依赖白名单，禁止 Room、Hilt、`material-icons-extended`、WorkManager、网络库）。
  - `:core`（`kotlin("jvm")`）、`:data`、`app` 骨架及三层测试入口。
  - `SqlCipherDatabase` 最小探针、`KeyEnvelopeService`（PBKDF2-HMAC-SHA256 + AES-256-GCM）、`sqlcipher_export` 导出与恢复往返测试。
  - 确定性测试时钟（`Asia/Shanghai`、zh-Hans、CNY）与 UI fixture 契约。
- **按顺序的实施任务**：
  1. 搭建 Gradle 工程与 `:core` / `:data` / `:app` 模块，确认 `AndroidManifest.xml` 不含 `INTERNET` 权限。
  2. 集成 `sqlcipher-android` 4.x（按 `arm64-v8a` 拆分 ABI），在真机/模拟器实测 `PRAGMA cipher_version` 非空。
  3. 实测错误密码无法打开数据库，并扫描 `.db`、`-wal`、`-shm` 及临时目录确认账目明文零命中。
  4. 实现最小 `KeyEnvelope` 与设备端 PBKDF2 ~300ms 迭代数校准函数（100,000–2,000,000 边界校验）。
  5. 用 `sqlcipher_export` 完成“导出加密快照 → 错密码拒绝 → 正确密码恢复并校验 `user_version`”往返测试。
  6. 构建首个 `assembleRelease`（开启 R8 Full Mode + 资源压缩），记录空壳 APK 体积与 PSS 基准。
- **完成门槛**：三模块编译通过；`cipher_version` 有实测输出；错钥拒开；明文扫描零命中；`sqlcipher_export` 往返通过；Manifest 零网络权限有自动化检查证据。
- **本进程明确不做**：任何业务表、Compose 业务页面、导航、生物识别、SAF 备份与通知。
- **用户可复制的下达指令**：
  > 执行 P0：工程骨架、环境与技术可行性。严格按 `Abacus-Android-开发计划.md` P0 模板施工，输出变更清单、测试命令与原始输出、包体基线与遗留问题。

---

### P1：纯 Kotlin 资金内核（`:core`）

- **目标**：在纯 JVM 模块 `:core` 中实现全部与 Android/SQL/UI 无关的基础资金规则与不变量，用单元测试覆盖场景 A–C、F、G 的规则层。
- **前置条件**：P0 完成门槛通过。
- **本进程范围**：
  - `Money`（`Long` 分，溢出检查）；`LedgerDate`（`occurredAt` / `accountingDate` 固定 `Asia/Shanghai` / `recordedAt`，端点含当天、半开区间、周一首日）。
  - 交易类型（支出/收入/退款）、分类快照、退款累计校验、收入多份拆分总和等于总额。
  - 重叠预算、手动多选、每预算全额扣减、超支判定、`pools` / `postings` / `lots` 基础语义。
  - `ChangePlan`、`ImpactPlanner` 纯计算骨架与 `LedgerInvariants` 校验器。
- **按顺序的实施任务**：
  1. 实现 `Money` 及溢出异常（严禁浮点）。
  2. 实现 `LedgerDate` 与时区边界计算。
  3. 实现交易校验（支出 `>0`、退款必须关联原支出且不超额、收入分配总和相等）。
  4. 实现重叠预算全额扣减与超支预警计划生成。
  5. 实现 `postings`/`lots` 基础语义与不变量校验器。
  6. 编写覆盖 A–C、F、G 规则及构造脏数据必报错的 `:core:test` 测试用例。
- **完成门槛**：`./gradlew :core:test` 全绿；构建配置证明 `:core` 无任何 `android.*` / `androidx.*` / SQL 依赖；A–C、F、G 规则逐条对应测试。
- **本进程明确不做**：SQL DDL、SQLCipher 读写、Compose UI、Keystore、复杂来源追踪（P4）与归档结转（P5）。
- **用户可复制的下达指令**：
  > 执行 P1：纯 Kotlin 资金内核。严格按 `Abacus-Android-开发计划.md` P1 模板施工，只在 `:core` 中实现基础资金规则与不变量测试，完成后提交变更清单与原始测试输出。

---

### P2：加密账本与统一写入（`:data` + `:core`）

- **目标**：将 P1 资金内核接入真实 SQLCipher 数据库，落地完整 17 张核心表与迁移、串行写屏障及幂等/并发版本控制，跑通 A–C、F、G 真实落库。
- **前置条件**：P1 完成门槛通过。
- **本进程范围**：
  - `LedgerSchema`（一次性建齐 v5 17 张表及索引、触发/约束检查、`ledger_meta` 单行、`pools` 单例初始化）。
  - `SqlCipherDatabase` & `SqlCipherLedgerStore`（严格使用 `BEGIN IMMEDIATE`、`PRAGMA foreign_keys = ON`、`PRAGMA temp_store = MEMORY`）。
  - `LedgerCoordinator`（Coroutine `Mutex` 串行入口）：`prepare`（只读预览）→ `commit`（事务内查 `idempotency_key` 与 `expectedRevision` 冲突抛出 `STALE_PLAN`、递增 `revision`）。
  - 基础记账、收入分配、退款、分类与预算创建/调整用例接线。
- **按顺序的实施任务**：
  1. 编写完整 v5 DDL 与可重入迁移器（`user_version = 5`）。
  2. 实现 `SqlCipherDatabase` 事务与连接锁控封装。
  3. 实现 `SqlCipherLedgerStore` 与 `LedgerCoordinator` 串行写屏障（事务内禁止挂起弹窗）。
  4. 接线基础记账/退款/收入分配/分类/预算用例并校验 `idempotency_key` 与 `STALE_PLAN`。
  5. 编写 `:data:connectedAndroidTest` 真实 SQLCipher 集成测试（不使用内存假库），验证失败事务零写入、WAL 无明文、`revision` 严格递增及 A–C、F、G。
- **完成门槛**：`:data:connectedAndroidTest` 全绿；重复提交与并发 `STALE_PLAN` 测试通过；失败零业务写入有表行数与校验和证据；`:core:test` 回归全绿。
- **本进程明确不做**：来源追踪追回/替代来源、归档结转/延期、UI 页面、生物识别、SAF 备份。
- **用户可复制的下达指令**：
  > 执行 P2：加密账本与统一写入。严格按 `Abacus-Android-开发计划.md` P2 模板施工，实现 17 表 Schema、LedgerCoordinator 写屏障与真实 SQLCipher 集成测试，完成后提交全部测试输出。

---

### P3：首个可用纵向界面（`:app`）

- **目标**：打通 `AppComposition → LedgerCoordinator → SQLCipher → Compose` 首条可用纵向链路，落地轻量化导航壳、三主题 Token、可打断动效、Canvas 图表、总览页、一屏快速记账与基础流水/预算/分类页。
- **前置条件**：P2 完成门槛通过。
- **本进程范围**：
  - `AppComposition` 手动依赖装配；单向 `ViewState`（`Locked`/`Loading`/`Empty`/`Content`/`Error`）驱动 UI，禁止乐观改余额。
  - `ThemeID`/`AbacusThemePalette`/`DesignTokens`（系统原生/温暖记账本/深色数据面板）与 `MotionPolicy`（220ms 切页位移、180ms 更新，监听 `ANIMATOR_DURATION_SCALE`）。
  - 自适应双态壳：手机竖屏底栏 4 Tab + FAB + 抽屉；平板/横屏 `NavigationRail`。
  - 总览页（顶部金额卡、Compose Canvas 自绘近 7 日柱状图、进行中预算、最近账目、明显记一笔入口）。
  - 快速记账 BottomSheet（金额置顶、日期时间、分类标签、`IMP-003` 高辨识度关联预算勾选卡片、备注）及基础流水/预算/分类页面。
- **按顺序的实施任务**：
  1. 建立 `AppComposition`、`NavigationCoordinator` 与自适应主壳。
  2. 落地三主题 Token 与 `MotionPolicy`（接入系统动画缩放检测）。
  3. 落地总览页及 Canvas 7 日支出柱状图（确保无第三方图表库）。
  4. 落地一屏快速记账 BottomSheet（含 `IMP-003` 明显选中态与超支确认弹窗）。
  5. 落地基础账目流水、预算与分类管理页面。
  6. 编写 Compose UI 测试，覆盖 A–C、F、G 端到端流程、快速切页可打断、三主题切换不改布局及手机/平板尺寸无裁切重叠验证。
- **完成门槛**：A–C、F、G 端到端 UI 测试通过；手机/平板双布局截图核对无文字重叠/裁切/多余横滑；动画缩放为 0 时降级生效；`P0`~`P2` 全回归通过。
- **本进程明确不做**：System Tile/Widget/Shortcuts、储蓄/统计/最近删除/周期支出/设置完整页、来源追回、归档结转、完整安全引导与 SAF 备份。
- **用户可复制的下达指令**：
  > 执行 P3：首个可用纵向界面。严格按 `Abacus-Android-开发计划.md` P3 模板施工，实现轻量化 Compose 主壳、三主题 Token、Canvas 图表、总览与一屏快速记账，完成后提交端到端测试与布局验收结果。

---

### P4：来源追踪与资金转移

- **目标**：实现完整 FIFO `fund_lots`/`lot_movements`、独立 `deficit` 与贷入先补缺口、`ProvenanceResolver`、多跳防环、池间转移、精确退款释放、显式替代来源偿还闭环，以及储蓄与未分配资金页面。**仍不开启真实数据自动归档**。
- **前置条件**：P3 完成门槛通过。
- **本进程范围**：
  - 按写入序 + ID 的 FIFO 消费；多来源拆分各自保留单 `parent_lot_id`，绝不合并。
  - 独立 `deficit` 记录与贷入先补缺口规则；`ProvenanceResolver` 计算可追回上限与操作时间 DAG 防环。
  - 池间等额转移（同 operation 正负两端，不计收支）；精确退款释放（`source_movement_id`/`reverses_movement_id`）防重复释放。
  - 替代来源偿还闭环：同源未耗用 → 列出接收预算缺口 → 用户在弹窗中显式勾选替代正可用片段 → 不足整项不提交。
  - 储蓄与未分配资金页面（余额、转入转出流水、主动转入预算/未分配入口）。
- **按顺序的实施任务**：
  1. 在 `:core` 实现完整 lots/movements/deficit 算法与 `ProvenanceResolver` 防环逻辑。
  2. 在 `:data` 实现 lots/movements/deficit 持久化与 `ProvenanceMigration` 兼容逻辑。
  3. 接线资金池转移用例、精确退款释放与替代来源偿还弹窗交互。
  4. 实现 `:app` 储蓄与未分配资金页面（总览“当前储蓄总额”卡片可直达）。
  5. 编写多跳（`A→储蓄→B→储蓄`）、循环注入、多次部分退款、替代来源选择与不足回滚全套测试。
- **完成门槛**：多跳/循环/替代来源/不足整项不提交测试全绿；重复释放被拒；储蓄与未分配余额恒 `≥ 0`；确认未启用真实自动归档；`P0`~`P3` 回归全绿。
- **本进程明确不做**：`budget_settlements` 归档结算与延期（P5）、真实自动归档、补记追溯修正（P5）、安全备份与本地通知。
- **用户可复制的下达指令**：
  > 执行 P4：来源追踪与资金转移。严格按 `Abacus-Android-开发计划.md` P4 模板施工，实现完整 FIFO lots/deficit/ProvenanceResolver 与储蓄页面（保持不开启自动归档），完成后提交测试与回归结果。

---

### P5：历史生命周期与查询一致性

- **目标**：实现预算归档结转、延期与重新延期资金回收、遗漏账目补入、补记/编辑/删除/恢复的追溯修正、分类快照与 30 天最近删除、多条件搜索筛选与完整统计页。**通过 D、E 验收后才允许开启真实数据自动归档**。
- **前置条件**：P4 完成门槛通过。
- **本进程范围**：
  - 预算状态机（`deleted > future / active / archived`）与 `budget_settlements` 归档结转（严格区分 `R / T / S / Delta`、generation 幂等、负余额保留）。
  - 延期与从归档重新延期回收资金；逐笔列出遗漏期间账目供用户勾选补入（不自动加入）。
  - 补记旧支出、编辑金额/预算关联、软删/恢复/去标识化永久删除（`trash_groups` 30 天自动清理、影响预览、分类保留交易快照）。
  - 流水页多条件组合筛选（日期/类型/分类/预算/关键词）与统计口径提示；完整统计页（日/周/月/年/任意区间、Canvas 趋势与分类构成含“未分类”、按月储蓄趋势）。
- **按顺序的实施任务**：
  1. 实现归档结转 `Delta` 通路与多 generation 防重复结算。
  2. 实现延期/重新延期资金追回与遗漏期间账目逐笔勾选补入 UI。
  3. 实现补记/编辑/删除/恢复全量追溯修正闭包及 `trash_groups` 30 天自动清理。
  4. 完善流水组合搜索筛选与统计页 Compose Canvas 图表（禁止在主线程做全表聚合）。
  5. 运行场景 D、E 端到端测试及“随机增改删恢复序列全量重算一致”性质测试。
  6. D、E 验收全绿后，开启真实数据自动归档开关。
- **完成门槛**：场景 D、E 全绿；随机序列重算一致性测试通过；统计口径（跨月退款、转移不计收支、分类快照）逐条有测试；`P0`~`P4` 回归全绿。
- **本进程明确不做**：首次引导、生物识别锁、SAF 备份恢复、CSV、快捷入口与通知。
- **用户可复制的下达指令**：
  > 执行 P5：历史生命周期与查询一致性。严格按 `Abacus-Android-开发计划.md` P5 模板施工，完成归档结转、延期补入、追溯修正、最近删除、搜索筛选与 Canvas 统计页，并通过 D/E 验收。

---

### P6：安全闭环、加密备份与恢复

- **目标**：完成首次分步引导、密码/生物识别/恢复密钥三通路 OR 解锁（含 `IMP-002`/`IMP-005` 自动弹出指纹与 3 次失败回退）、`FLAG_SECURE` 锁屏保护、专用备份密码、SAF 持久化授权、`ABACUSB1` 加密备份与 macOS 跨端互通、generation 原子恢复与 CSV 导出。
- **前置条件**：P5 完成门槛通过。
- **本进程范围**：
  - 首次分步引导（欢迎 → 创建应用密码 → 开启生物识别 → 生成并确认 58 位 Base32 恢复密钥 → 选主题 → 提醒与首预算可跳过）。
  - `UnlockFlow` 统一解锁状态机（启动/自动锁返回/快捷入口自动请求 `BiometricPrompt` + `CryptoObject`，3 次失败或取消/不可用立即回退密码并自动聚焦；切入后台或锁定清空 DEK/草稿/`ViewState` 并挂载 `FLAG_SECURE`）。
  - 专用备份密码 + SAF `ACTION_OPEN_DOCUMENT_TREE` + 每日/每周自动备份调度（解锁前台补执行）与 7 日/4 周轮换保留。
  - `ABACUSB1` 加密备份生成与 generation 原子恢复（验证摘要 → 先安全备份当前库 → 停写切换指针 → 重新封装本机 DEK → 清理旧代），支持与 macOS 版双向导入；加密克隆迁移（拒绝降级）。
  - RFC4180 + UTF-8 BOM + 公式注入防护的明文 CSV 导出（未解锁拒绝）。
- **按顺序的实施任务**：
  1. 实现 `AndroidBiometricKeyStore`、`SecurityEnvelope` 三通路包装与恢复密钥校验。
  2. 实现 `UnlockFlow` 状态机、首次引导页、锁定页与 `ProcessLifecycleOwner` + `FLAG_SECURE` 监听。
  3. 实现 `EncryptedBackupService`（`ABACUSB1` 读写）、`SafDirectoryStore` 与 `BackupRetention`。
  4. 实现 `GenerationRestoreService` 原子切换与加密克隆迁移。
  5. 实现 `CsvExportService` 与设置页安全/备份管理入口。
  6. 执行场景 H、强杀断电故障注入测试，并使用 macOS 版真实导出的 `.abacusbackup` 样本验证 Android 恢复与反方向恢复。
- **完成门槛**：场景 H 全绿；断电/故障注入落在完整旧代或完整新代；错钥/新录入指纹失效拒开；schema 降级拒绝；跨端 macOS 备份样本恢复一致；CSV 注入防护测试通过；`P0`~`P5` 回归全绿。
- **本进程明确不做**：周期支出、本地通知、Shortcuts/Tile/小组件、动态应用图标、Release 轻量化极限压榨与签名发布。
- **用户可复制的下达指令**：
  > 执行 P6：安全闭环、加密备份与恢复。严格按 `Abacus-Android-开发计划.md` P6 模板施工，完成首次引导、三通路解锁、SAF 加密备份（含 macOS 互通）、generation 原子恢复与 CSV 导出，并提交故障注入与回归结果。

---

### P7：系统集成、轻量化调优与发布收口

- **目标**：补全剩余页面与设置（`IMP-004`）、周期支出（`IMP-001`）、`AlarmManager` 本地通知、Android 三大快捷入口（Shortcuts / Quick Settings Tile / 隐私桌面小组件）、主题联动动态应用图标、TalkBack 无障碍，完成**轻量化包体/内存/权限硬指标验收**与 A–I 全回归打包。
- **前置条件**：P6 完成门槛通过。
- **本进程范围**：
  - 周期支出页面与执行引擎（自动入账 + 提醒后确认、月末 29/30/31 日短月顺延、解锁幂等补记、`recurring_occurrences` 去重、异常待处理）。
  - `AlarmManager` + `BroadcastReceiver` + `BOOT_COMPLETED`（每日固定提醒 + 当天无记录条件提醒，触发不读加密库，通知仅通用文字）。
  - `QuickEntryActivity` 透明轻量窗体 + App Shortcuts + Quick Settings `TileService` + 纯 `RemoteViews` 隐私小组件（严禁显示金额）。
  - 三主题联动 `<activity-alias>` 交叠圆角方环动态应用图标。
  - 全页面 TalkBack 语义标签、大字体自适应、连续切页/动画缩放为 0 回归。
  - R8 混淆裁剪、资源压缩、APK 体积/安装占盘/冷启动 PSS 实测与签名 Release 产物构建。
- **按顺序的实施任务**：
  1. 完成设置全页、周期支出页面及 `IMP-004` 全弹窗主题继承复核。
  2. 实现周期自动入账/待处理引擎与 `AlarmManager` 通知调度（含补记/删除重排条件提醒）。
  3. 实现 `QuickEntryActivity`、Shortcuts、`TileService`、纯 `RemoteViews` 小组件与主题动态图标。
  4. 完善 TalkBack 无障碍标签与全页面字体缩放检查。
  5. 运行 R8 `assembleRelease`，执行轻量化专项体检：校验 APK 体积、安装后占盘、冷启动 PSS、`AndroidManifest` 零 `INTERNET` 权限、零后台常驻 Service。
  6. 运行场景 A–I 全回归与真机手工验收，产出最终签名 Release APK/AAB。
- **完成门槛**：A–I 全回归全绿；`arm64-v8a` Release APK **≤ 8.0 MB**、安装占盘 **≤ 18.0 MB**、冷启动 PSS **≤ 70 MB**；`INTERNET` 权限为 0；通知/磁贴/小组件/动态图标真机验证通过；资金语义零回归。
- **本进程明确不做**：任何新增产品范围外的网络同步、多币种、真实银行账户、附件照片或比例预警。
- **用户可复制的下达指令**：
  > 执行 P7：系统集成、轻量化调优与发布收口。严格按 `Abacus-Android-开发计划.md` P7 模板施工，完成周期支出、本地提醒、快捷入口、动态图标、轻量化指标验收与 A–I 全回归打包。

---

## 5. 全局执行规则与禁止混做的关键依赖

### 5.1 全局执行规则
1. **一阶段一对话，严禁跨阶段双线**：每次只在一个新对话中推进单个阶段 `P<n>`；未通过本进程全部退出门槛并产出验收报告前，不得进入下一阶段。
2. **默认值不重开**：直接采用 `Abacus-Android-架构设计.md` 第 6 节固化的默认值。
3. **测试范围叠加**：每个进程交付必须同时运行“本进程测试 + 此前所有已通过进程的回归”。
4. **阶段完成必须交由计划模型 Review（非执行模型自审）**：每个阶段开发与测试全绿后，执行模型必须将变更、测试结果与包体/性能数据交回**计划模型**进行独立 Review；不得由执行模型越过计划模型自审放行。计划模型 Review 通过是归档验收与本地 Git 提交的前置条件。
5. **证据可核查与本地提交**：所有通过结论必须附带真实终端命令与原始输出（含包体大小字节数、PSS 内存数据），待计划模型 Review 通过后写入 `docs/P<n>-验收报告.md`（附 Review 结论）并提交本地 Git（未经用户要求不 push）。

### 5.2 需求追踪矩阵

| 追踪对象 | 负责进程 | 最终回归 |
|---|---|---|
| 场景 A 快速记录日常支出 | P1（规则）→ P2（写屏障）→ P3（FAB/Sheet）→ P7（Tile/Shortcut/Widget） | P7 |
| 场景 B 任意周期与重叠预算 | P1 → P2 → P3 | P7 |
| 场景 C 预算超支提醒与负余额 | P1 → P2 → P3 | P7 |
| 场景 D 预算归档后延期与资金追回 | P4（来源追踪）→ P5 | P7 |
| 场景 E 补记导致追溯修正 | P4（来源追踪）→ P5 | P7 |
| 场景 F 拆分收入 | P1 → P2 → P3 | P7 |
| 场景 G 跨月退款 | P1 → P2 → P3（基础）→ P4（精确释放） | P7 |
| 场景 H 备份与恢复（含 macOS 互通） | P0（`sqlcipher_export`）→ P6 | P7 |
| 场景 I 界面过渡动画与主题一致性 | P3（基础 Token/Motion）→ P7（全量/无障碍收口） | P7 |
| `IMP-001` 固定支出自动入账与短月规则 | P7 | P7 |
| `IMP-002`/`IMP-005` 优先指纹与 3 次回退 | P6（主界面/锁屏）→ P7（快捷入口） | P7 |
| `IMP-003`/`IMP-004` 预算明显选中与全局主题 | P3（基础）→ P7（全页面/弹窗复核） | P7 |
| 轻量化硬指标（≤8MB / ≤70MB / 0 联网） | P0（基线）→ P7（终验） | P7 |

### 5.3 禁止混做的红线约束
1. **绝不先明文后加密**：从 P0 与 P2 起即强制 SQLCipher 加密，全生命周期禁止存在明文中间数据库。
2. **绝不绕过 `LedgerCoordinator`**：所有业务写操作一律经过 `prepare → commit` 与 Coroutine 写屏障。
3. **来源追踪未完备前绝不启用自动归档**：必须等到 P4 完成、P5 场景 D/E 通过后方能开启。
4. **严禁引入体积膨胀依赖**：整个工程生命周期内禁止引入 `material-icons-extended`、Room、Hilt/Koin、Gson、WorkManager、Glance 或任何第三方图表/网络库。
5. **物理零网络权限红线**：任何阶段不得在 `AndroidManifest.xml` 中加入 `INTERNET` 或 `ACCESS_NETWORK_STATE`。
