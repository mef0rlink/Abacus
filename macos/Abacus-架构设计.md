# Abacus 架构设计

> 文档状态：架构设计 v1.2<br>
> 日期：2026-09-22<br>
> 基线：`Abacus-产品需求交接文档.md` 需求基线 v1.0（2026-09-22 UI 增补）<br>
> 当前事实：本仓库当前无应用代码，本文只描述目标架构，不声称任何实现或测试已完成。<br>
> 标注约定：凡超出需求基线或需求未确定、由本文代为取舍之处，统一标 **【架构推荐默认】**，可被后续实现计划替换，不代表用户已确认。<br>
> 约束来源：`AGENTS.md`；本文所有代码与配置落地必须由本机 DeepSeek Harness 执行，Codex 只做检查与验收。

## 1. 目标与不做

Abacus 的目标是：单用户、本机、离线、资金规则可追溯且可重建。架构仍以 **数据正确性、可恢复性与轻量运行** 为基础前提；同时需求 §17 已明确，**已确认的界面还原度和页面过渡动画是发布验收项**，不能把视觉表现当作可随意后置或删除的末位润色。因此 UI 的还原、主题与动效在本文有独立的架构位置与验收门槛（§14、§16），但其实现只消费 Application 的只读输出，**不改变资金模型与持久化边界**。真正的复杂度仍只允许集中在资金核心与加密/备份两条链路，其余部分保持薄。

明确不做：微服务、服务器、网络请求、消息队列、插件平台、TCA/DI 框架、完整事件溯源、泛型 `BaseRepository`。需求 §2.3 的"不做清单"（不管理真实账户、不多币种、不导入旧账、不留附件、不做比例预警、周期账目不自动入账、菜单栏不显示金额、不做云备份）同样是架构边界，任何一层都不得隐性引入。

## 2. 逻辑架构

单用户本机、模块化单体：**一个 macOS 15+ Swift 应用进程 + 一个 SQLCipher 数据库**。以下 Mermaid 是**源码依赖图**，箭头表示 import/编译期依赖，不是运行期数据流。

```mermaid
flowchart TD
  UI["UI：SwiftUI 页面 + ViewModel（@MainActor, Observation）"] --> APP["Application：用例 + LedgerCoordinator(actor)"]
  UI --> DOM["Domain：纯 Swift 资金/预算/统计规则"]
  APP --> DOM
  INFRA["Infrastructure：GRDB+SQLCipher / Security / CryptoKit / 通知 / 热键"] --> APP
  INFRA --> DOM
  COMP["AppComposition：构造并组装 UI / APP / INFRA"] --> UI
  COMP --> APP
  COMP --> INFRA
```

依赖方向固定为 `UI → Application → Domain`，`Infrastructure → Application`（实现 Application 定义的端口）与 `Infrastructure → Domain`（使用其值对象/错误）。**没有 `Application → Infrastructure` 的反向编译依赖**，因此不存在分层循环。该依赖图是**逻辑源码依赖约束**；Domain 与 Application 位于同一生产 target 的不同目录，编译器不强制目录间隔离，靠约定与测试守护。真实运行时，Application 通过协议调用注入的适配器对象，由 AppComposition 在启动时完成装配。

- **Domain（纯 Swift）**：不 import SwiftUI、不 import SQL/GRDB、不 import Keychain。只含值对象、纯函数计算器、不变量校验与错误类型，可脱离数据库单测。
- **Application**：用例编排（记账、退款、归档、延期、删除、恢复、备份、锁定），定义 `LedgerStore`、`BackupService`、`PlatformServices` 等端口协议；`LedgerCoordinator` actor 是全部账目写入的串行入口。
- **Infrastructure**：GRDB+SQLCipher 实现 `LedgerStore`；Security/LocalAuthentication、CryptoKit+CommonCrypto、UserNotifications、ServiceManagement、AppKit 分别实现平台端口。
- **UI**：SwiftUI 页面按 features 分组（非"每页面一个 package"）；ViewModel 用 Observation 并标注 `@MainActor`；只调用 Application 用例，不直接触库。

### 2.1 工程结构

一个 app target + 一个 `AbacusCore` package，对应单元/集成/UI 测试。**`AbacusCore` 是纯 Swift 包，只含 Domain 与 Application，不导入 GRDB、SQLCipher、Security/Keychain，也不含 UI**；其中**只有一个生产 target，Domain 与 Application 按目录分层**，另有**一个测试 target**。所有 Infrastructure 实现放在 app target 的 `AbacusApp/Infrastructure` 下。以下为精简目标树，**本文不创建这些目录**：

```
Abacus.xcodeproj / AbacusApp/
  App/             AppComposition、AppDelegate、MenuBarExtra、全局热键
  Features/        Overview Ledger Budget Savings Stats Category Trash Settings Onboarding
  SharedUI/        ThemePalette/DesignTokens、LayoutMetrics、MotionTokens、AccessibilityPolicy、通用组件
  Infrastructure/  GRDB 存储、迁移、加密信封、备份、通知、Keychain、SMAppService
AbacusCore/        （纯 Swift package：一个生产 target，Domain/Application 按目录分层）
  Domain/          Money、Posting、Lot、BudgetLifecycle、LedgerCalculator、ProvenanceResolver、ImpactPlanner
  Application/     用例、LedgerCoordinator、端口协议、ChangePlan、错误码
AbacusCoreTests/   CoreTests（纯 Swift，AbacusCore package 的测试 target）
AbacusAppTests/    Integration（app target，真实 SQLCipher）
AbacusUITests/     关键入口最小 UI 覆盖
```

`SharedUI` 是 app target 内的 UI 基础层，集中 `ThemePalette`/`DesignTokens`、`LayoutMetrics`、`MotionTokens`、`AccessibilityPolicy` 与通用组件；`Features` 仍按页面分组（总览、流水、预算、储蓄、统计、分类、最近删除、设置、引导）。**不引入第三方 UI、动画或截图依赖**；外部依赖仍仅为 GRDB 与 SQLCipher。

### 2.2 技术选型

- **语言与框架**：Swift 6（严格并发检查），SwiftUI + Observation（`@Observable`/`@MainActor`）构建界面，Swift Charts 绘制趋势/构成图。纯 Swift 包不引入 GRDB/SQLCipher/Security/UI。
- **持久化**：GRDB + SQLCipher。必须说明：**普通 SQLite 与普通 GRDB 构建不自动加密**；GRDB 官方 [Package.swift 注释](https://github.com/groue/GRDB.swift/blob/master/Package.swift) 指出 SQLCipher 需专门配置。因此按维护方文档集成 SQLCipher 构建，避免混链系统 SQLite，固定版本；SQLCipher 能力见[设计说明](https://www.zetetic.net/sqlcipher/design/)与[API 文档](https://www.zetetic.net/sqlcipher/sqlcipher-api/)。
- **存储位置**：数据库与密钥信封位于 App Sandbox 容器内 `Library/Application Support/Abacus`，按 generation 目录管理；导出/备份只使用用户所选本地目录与安全作用域书签，不启用网络/云同步权限。加密临时页/排序优先内存，不落明文临时数据库。以上复用现有框架，不增加平台框架或新的包。
- **并发**：`LedgerCoordinator` actor 串行控制写入，底层 GRDB `DatabaseQueue` 单连接起步。Swift actor 可重入，且 **actor 不代替 SQLite 事务**：预览与提交之间必须做版本检查。禁止事务内 `await` 或弹窗；锁定、备份、恢复、迁移共享同一写屏障。
- **外部依赖先仅 GRDB、SQLCipher**。版本号与构建细节待第一阶段验证，不声称已验证兼容。
- **系统能力封装**：Security/LocalAuthentication（Keychain、Touch ID）、CryptoKit + CommonCrypto（AES-GCM、PBKDF2/HKDF）、UserNotifications、ServiceManagement（[SMAppService](https://developer.apple.com/documentation/servicemanagement/smappservice/mainapp)）、AppKit（窗口/菜单栏）。**AppKit 本身没有一个全局热键 API**：由 `HotkeyAdapter` 封装系统热键注册接口（如 Carbon `RegisterEventHotKey`），在 macOS 15 真机确认组合与冲突；SwiftUI `keyboardShortcut` 只作用于应用内，不冒充全局快捷键。

第一阶段必须实测：macOS 15 arm64 编译、`PRAGMA cipher_version`、错误密钥打不开、WAL 中无账目明文、加密备份可恢复。

## 3. 领域模块

| 模块 | 职责 | 明确不做 |
|---|---|---|
| 账目/退款/分类 | 交易增改删、退款关联与累计校验、分类软删与删除保留交易快照 | 不做附件、不做导入 |
| 预算生命周期 | 创建、调整、超支判定、归档结转、延期、遗漏账目补入 | 不自动重复、不自动延长、不做比例预警 |
| 资金转移与来源追踪 | 池间转移、来源片段、按写入序 FIFO 消费、追回候选与替代偿还 | 不支持储蓄直接支付日常支出 |
| 统计查询 | 日/周/月/年/任意区间汇总、分类构成、储蓄趋势 | 不做 as-of 历史快照、不做复杂持久投影 |
| 安全与备份 | 加密信封、解锁会话、备份/恢复、CSV 导出 | 不做云备份、不做跨设备同步 |
| 系统集成 | 菜单栏、全局热键、本地通知、登录启动、主题 | 菜单栏不显示金额；**锁定状态不读账，未锁且后台可进行预算结算/备份** |

资金领域内部职责进一步拆为可测纯函数/值对象，**不做一个巨型业务类**：

- `Money`：Int64 分与溢出安全的加减乘除。
- `LedgerCalculator`：由交易与 postings 计算统计额、池余额、预算剩余。
- `ProvenanceResolver`：沿 `fund_lots` / `lot_movements` / `budget_settlements` 解析来源路径与可追回上限。
- `ImpactPlanner`：把一条命令编译成 `ChangePlan`（差额、受影响统计时间范围、超支提示、追回候选、替代来源、受影响闭包）。

## 4. 金钱语义与不变量

- `Money = Int64` 分；所有输入、加减、汇总做溢出检查；任何层不存 `Double`。**交易金额必须 `> 0`**，方向由交易类型与 posting 符号表达；而 **余额与 posting `delta` 可以为 0 或负数**（超支、抵销、补偿都会产生负 delta），不得写成"金额恒正"泛指到所有数值。
- **两套事实，同一来源**：`transactions` 是统计事实（收入/支出/退款按 §9.3 归属日期统计）；`postings` 是余额事实（余额 = `SUM(postings.delta)`）。二者由同一 `ChangePlan` 在同一事务生成，不允许各写一份。
- 余额没有可写列：**不允许更新余额字段**，只追加 posting。lot 的 `remaining` 也**不是可写列**，由 `lot_movements` 求和推导（§5）。视图缓存可丢弃，随时从权威记录重建。
- 所有金额修正用反向/补偿记录并关联原操作，**不覆盖 postings/lot 经济事实**；`transactions` 当前态及版本可更新（`transactions.revision`），操作审计保留必要 before/after 摘要；这是审计而非整个 app 的事件溯源。
- 一笔 38 元支出关联 2 个预算：两个预算各 `-3800` 分，个人支出只计 `3800` 分（不从预算分摊）。零预算关联不默认扣"未分配"。
- 初始预算与人工增加预算是**虚拟额度发行，不是实际收入**，也不代表真实银行资金。重叠预算的余额不能汇总当作资产；系统 posting 总和不要求为零。
- 真正的 transfer 必须在**同一 operation** 内等额负/正两端且来源去向不同；储蓄与未分配资金余额 `>= 0`；预算超支允许经确认后 `< 0`；资金转移与追溯回收**【架构推荐默认】**不得制造负余额。

## 5. 核心数据表

各表职责、关键字段与约束：

| 表 | 职责 | 关键字段 | 关键约束 |
|---|---|---|---|
| `transactions` | 统计事实：支出/收入/退款 | type, amount, occurredAt, accountingDate, categoryID, categoryNameSnapshot, originalExpenseID, deletedAt, revision | `originalExpenseID` 仅退款非空；累计退款≤原额 |
| `expense_budget_links` | 支出↔预算关联及每预算扣减事实 | expenseID, budgetID, deductedAmount | 唯一 pair；退款按此上限恢复 |
| `income_allocations` | 收入分配 | incomeID, targetPool, amount | 同笔各分配总额 = 收入额 |
| `budgets` | 预算生命周期 | name, poolID, startDate, endDate, status, lifecycleGeneration | 对应一个 pool；`start <= end`；状态 ∈ future/active/archived/deleted |
| `categories` | 分类定义 | name, icon, deletedAt | 软删除；**不在本表存单一快照名** |
| `pools` | 资金池 | kind(budget/savings/unallocated), budgetID | savings 与 unallocated 各唯一一行 |
| `operations` | 操作原子单元 | id, commandFingerprint, idempotencyKey, auditSummary, beforeSummary, afterSummary, recordedAt | 幂等键唯一；在此保存必要审计摘要 |
| `ledger_meta` | 全局账本元数据（单行） | revision, schemaVersion | 全部领域写入在同一事务内递增 `revision` |
| `postings` | 余额事实 | operationID, poolID, delta, effectiveDate, reversesPostingID, settlementID | 只追加；余额 = SUM(delta) |
| `fund_lots` | 不可变来源片段 | originalAmount, originOperationID, parentLotID, poolID, settlementID | **不存可写 remaining**；origin/parent 不可变；remaining 由 lot_movements 推导 |
| `lot_movements` | 片段的生成/转出/消费/释放/补偿/缺口 | lotID, operationID, kind, amount, postingID, sourceMovementID, reversesMovementID, consumedExpenseID, deficitID | 精确指向原消费片段；缺口行 lotID 为空 |
| `budget_settlements` | 每次归档结转 | budgetID, lifecycleGeneration, targetAmount, sourceSettlementID, reversesSettlementID | 唯一键防重复结转 |
| `budget_changes` | 预算金额/名称/日期变更历史 | budgetID, before, after, note, changedAt | 不覆盖历史 |
| `recurring_rules` | 周期支出模板与模式 | name, cadence, nextRunAt, template_json, is_enabled | template_json 含 confirmation/automatic 模式；旧模板默认 confirmation |
| `recurring_occurrences` | 每次到期实例 | ruleID, occurrenceKey, dueLocalDate, confirmedTransactionID, status | 唯一 `(ruleID, occurrenceKey)`；同一规则可无限次提醒 |
| `settings` | 应用设置（键值） | key, value, updatedAt | 不含明文密钥 |
| `trash_groups` | 最近删除分组 | groupID, memberRefs, deletedAt, purgeAfter | 30 天到期清理 |

索引：日期、refund parent、pool posting、budget link、lot parent、`lot_movements.source/reverses`、`deletedAt`。外键不使用级联硬删经济记录。每笔 operation 原子落地 transaction / link / allocation / posting / lot / movements / audit / revision。

**余额只能有一处可写来源**：`fund_lots.originalAmount` 与 `origin/parent` 写入后不可变；`remaining` 由 `lot_movements.amount` 的符号求和推导，任何地方不得再存一份可更新的 `remaining`，否则形成双重可写余额。

`lot_movements.kind` 的符号方向：

- 生成（预算额度发行/贷入）为 `+`，产生新片段；**任何贷入（退款、预算增加、转入、收入分配）先减少当前 deficit，剩余才生成可用片段**。
- 转出：父片段记 `-`、子片段记 `+`，新子片段**保留原根**；**多来源不合成一条**，按份额拆成各自持有单 parent 的行，避免丢失份额归属。
- 消费：对片段记 `-`（支出/预算扣减）。
- 释放（退款/撤销）：对原消费片段做**反向移动** `+`，`sourceMovementID` 指向被冲销的原消费 movement；`reversesMovementID` 指向被冲销的释放，防重复释放。
- 补偿：通用反向/差额记录，可正可负，用 `reversesMovementID` 指向被补偿的原 movement；对同一原记录的补偿累计不得超过原记录金额。
- deficit（缺口）：独立 kind，其 `lotID` 为空，新增缺口记 `+`、填补缺口记 `-`，关联 `expenseID` 与 `poolID`；每笔贷入记录来源如何填补哪些缺口，使后续撤销/退款释放准确。

退款/撤销的处理顺序：先撤销原支出相关的未偿还缺口，再释放已被真实片段承担的消费；若池中还有其他缺口，正向释放仍按池规则先冲缺口，避免可用 lot 与总欠额冲突。任何释放都必须引用原消费或原填补 movement，保证不能退款两次。

不变量一句话：**lot 余额不为负，deficit 未偿还量不为负，pool balance = live lot amount − outstanding deficit**；来源片段不负担自身短缺，补偿不得重复计入。

## 6. 日期与统计口径

- `occurredAt` 真实时间、`accountingDate` 固定账本时区 **Asia/Shanghai** 的 LocalDate、`recordedAt` 操作时间三者分开存储。补记不因重启或机器时区变化自动移动历史日/月。
- 预算起止**均含当天**；`endDate` 次日 0 时到期；查询用半开区间 `[start, end+1)`；周以周一首日，自然月固定。
- **【架构推荐默认】** 支出可关联预算的前提是发生日期在预算范围内；缩短预算日期需先预览已有关联并让用户显式解决，**不静默解绑**。
- 退款按原支出日期冲销统计，到账日只展示退款记录；按分类/预算的退款统计沿原支出属性，**先聚合退款再 join 预算**，避免多对多重复计数。同笔支出每个预算的退款恢复上限 = 该预算原实际扣减额（§6.1）。
- **分类快照挂在交易上**：`transactions.categoryID` + `categoryNameSnapshot`，在创建交易或更换该笔分类时固化当时的名称；**修改分类定义名称不批量覆盖历史交易快照**。一个分类可多次改名，因此不能用 `categories` 表里的单一 `snapshotName` 代表所有历史交易。
- 流水筛选汇总必须明示："收入/支出/净额按统计归属日；退款记录按到账日显示"，必要时另列"本期退款到账"。不得把 9 月退款算作 9 月收入或负支出。过去报表允许修正，**不是历史 as-of 快照**。

## 7. 来源追踪与追溯修正

来源不能只有 from/to 两列。每次可用额度增加都产生**有根来源的片段（lot）**；转移拆分片段并保留份额；支出/预算减少记录消费片段。默认按**写入序号 + ID FIFO** 消费，补记不重排既有消费归属。

- 退款/删除撤销释放原消费片段，且必须通过 `sourceMovementID`/`reversesMovementID` 精确到**原消费片段**；只用 `consumedExpenseID` 无法在多次部分退款时唯一撤销。**重复退款不得重复释放**。
- 预算不足部分独立记 deficit，不伪造负片段；后续贷入先弥补缺口，再生新可用片段，并记录这次资金填补了哪个缺口。
- 候选可追回 = `min(相关来源可用片段, 该池正可用余额)`；已消费额度不能假装可追回。
- 归档结转给片段增加 `settlement` 追踪标识，同时保留上游来源，可追踪多级转移与预算再次归档。
- 账户在池层面可形成循环，但**每次新片段/新操作构成时间有向无环图**；禁止用账户图递归，只能用片段/操作链传播，避免死循环。

**具体例（需求 §8.3）**：A 结转 1500 到储蓄，其中 1000 转给 B、500 转给 C；随后补记 A 的旧支出 300。用户选择从 B 追回 200、C 追回 100。结果：B、C 各 `-200/-100`；A 的最终结转修正为 1200；个人支出仅 `+300`。若 B 又已再次归档，必须沿新结转到储蓄继续追踪，并同时校准 B 自身的结转目标，不重复回收、不循环转账。

**不足追回（统一为架构推荐默认）**：首版规划"替代来源偿还"，闭环如下。

1. 先尝试可追回**同源未耗用片段**。
2. 若原追回来源已被接收预算耗用，明确列出"接收预算已耗用来源"的缺口。
3. 允许用户从这些接收预算 / 未分配 / 储蓄的**现有正可用片段**中显式选择替代来源；**禁止默认挪用无关额度**。
4. 把原失效来源/结转 ID、真实替代 lot、偿还额绑定到**同一 operation 的恢复分配**；原已耗用片段仍是已耗用，不伪造释放。
5. 只有真实资金转出能消除缺口；**单次偿还上限 = 尚未解决缺口**；全事务保证不重复偿还。
6. 若所有现有正额度也不足，**整项不提交**；用户可取消，或先通过正常收入分配/转入增加可用额度后重试，原草稿保留。

不得把这里的虚拟额度称为真实银行资金。

**事务内原则**：`ImpactPlanner` 先计算受影响闭包（来源片段 + 下游结转 + 统计时间范围），提交时在同一事务内按来源依赖顺序传播；任一步失败则整体回滚，**零业务写入**。

## 8. 统一写流程

所有入口（快速记账、编辑、退款、删除、恢复、归档、延期、转账）共用同一套引擎：

1. `prepare(command, revision) -> ChangePlan`：**只读**，进入前同样先通过 unlocked 会话与锁屏写屏障；不得写入任何事实。产物含原 command 及其 hash、会话标识、差额、受影响统计时间范围、超支提示、追回候选、替代来源、`planID`、`expectedRevision`。`expectedRevision` 是读取时的期望值。
2. UI 展示用户决策（仅风险/歧义才展示；简单记账无需强制弹预览）。
3. `commit(...)`：进入前必须先通过 unlocked 会话与锁屏写屏障；未解锁时连幂等记录都不得查询，直接拒绝。
4. 在已授权数据库事务内，先查已成功的幂等 key：同 key 且命令指纹相同则返回同指纹原结果，同 key 不同命令报错；再校验当前 `ledger_meta.revision` 与 plan 的会话仍有效、复核用户决定；不满足则拒绝。事务提交前，锁定请求不得跨越写屏障。
5. 事务内**复核选定资金来源与用户确认的影响**；若已变化，重新预览而不是沿用旧决定；**不在用户未同意时改追回来源**。只有余额/统计等派生查询缓存可以丢弃重算；分类名称快照、来源片段、操作审计和密钥信封属于必须持久保留的事实。
6. `cancel` 保留草稿，但不写任何部分事实。

并发要求：actor 可重入，两入口并发提交时由 `expectedRevision` 检测冲突（`STALE_PLAN`）；版本不符则作废并要求重新预览；失败零业务写入。**同一事务内写入新请求的幂等记录、所有财务修改并递增 `ledger_meta.revision`**，`fund_lots` 与 `postings` 同事务保持一致。幂等性优先于版本冲突，但永不优先于访问授权。操作后仅失效受影响读模型，首版用 SQL 聚合，避免复杂持久投影。

## 9. 预算归档、结转与延期

- 严格区分**"归档前修正后结余 R"**与**"结转后可用余额（通常为 0）"**；不能从已转出的 0 计算下一次归档目标。
- 每个生命周期计算排除自身结转及其补偿的 `R`：结转目标 `T = max(R, 0)`，已净结转 `S`，`Delta = T - S`。`Delta > 0` 追加储蓄；`Delta < 0` 走 §7 追踪回收后抵销净结转。
- **只有已归档预算才有自身的结转目标需要同步下调；活动预算在追溯中只变可用额，没有自成目标的结转要调**。归档 R 计算时排除"本代结转/返还对本池的影响"，但**不排除其他正常转入/转出**。
- 一个结转 generation 一个幂等 key，防重复结转；`R < 0` 时保留负余额且不结转。零/负 R、多次延期都必须防重复结算；所有改动金额在同一事务完成。
- 延期：先回收该代全部应返还的净结转，确认资金充分后再**原子修改 `endDate` 与活动状态**；保留金额、账目与历史。到期后至延期当天的支出逐项列出供用户勾选，作为独立后续确认，**不自动加入**。多次归档/延期分 generation，**已结束的旧代不随新延期重结算**。
- **【架构推荐默认】** 已归档预算收到延迟退款时进入储蓄，并沿用同一 `Delta` 通路与关联记录。
- 归档/补记/删除/恢复等一律走同一重算闭包。

**多跳结转例（A→储蓄→B→储蓄）**：追溯 A 的 300 时，经济效果必须为：储蓄 `-300`；B 回收其结转 `+300` 再向 A 返还 `-300`（B 净 0）；A 收回 `+300` 并新增旧支出 `-300`（A 净 0）。即 A、B 的**净结转各减少 300**，个人支出仅 `+300`，最终持有片段只能被扣一次。操作内部补偿**可以穿越中间预算，但只由最终持有人出可用额度**；按来源操作时间 DAG 的依赖顺序执行，防递归循环。

## 10. 删除与恢复语义

- 软删 30 天：业务效果在**软删那一刻**撤销/结算，并在删除前预览影响；永久删仅清理，**不再改变余额**。
- 支出带退款作为 `trashGroup` 一起预览删除/恢复；单独删除退款也校验累计退款不越界；**单独恢复退款必须原支出有效且额度合法**；**恢复 `trashGroup` 全部原子**。
- **支出编辑金额/日期/预算关联时，把已有退款与每个预算扣减/恢复一起重新规划**；已退款部分不能靠改预算关联重复恢复；若减额低于累计退款则拒绝。收入删除/减额必须追回既有分配及其去向，否则不提交。
- **【架构推荐默认】** 分类删除保留交易快照（交易已固化 `categoryNameSnapshot`），恢复复用稳定 ID，分类页面隐藏该分类。
- **预算删除（落实为推荐默认流程）**：删除未来/进行中预算先用一次 `delete-settlement` 把**正可用余额转储蓄**，0 不转，负余额保留为历史缺口；随后隐藏预算并禁止新关联。**已经归档的预算不重复结转**。恢复时按原日期判定未来/进行中/已到期：未到期且需恢复可用额度的，先按**同一个回收计划**撤销 `delete-settlement` 再恢复；已到期则恢复为归档，想继续使用须再显式延期；**不足不局部恢复**。永久删只清可恢复 payload，不第二次扣款。个人交易与其他预算不删除，原预算关联/经济链保留。
- **预算状态机**：`deleted` 优先；未删除时按今天判定——`today < start` 为 `future`，`start <= today <= end` 为 `active`，`today > end` 为 `archived`（相应结算经统一计划落地）。恒有 `start <= end`；所有状态切换共用同一规则，**不能把已过期的恢复为 active**，也不能把未来开始的预算误标为 `active`；延后 `endDate` 只是重新成为 `active` 的必要条件。
- 永久删除**不能简单级联**：清除可恢复 payload、备注、名称等，但保留**去标识化的最小必要经济凭证**（引用 stub）供来源追踪与计算使用——**不是保证匿名**。彻底物理擦除与审计链存在冲突，必须明确展示给用户；审计 before/after 中的备注/名称等同样清除；**旧备份不追溯删除**。若已无依赖才可清理安全数据，且不得破坏统计反转后的结果。

## 11. 安全闭环

- 创建随机 **256-bit DEK** 加密数据库。密码经 KDF（CommonCrypto `PBKDF2-HMAC-SHA256` + 随机盐，参数版本化并设合理上下限，M1 校准约 300ms 且设安全底线，具体参数第一阶段验证）；**不得**用密码直接 SHA-256 当密钥。
- 用 CryptoKit [AES-GCM](https://developer.apple.com/documentation/cryptokit/aes/gcm) 包裹 DEK。恢复密钥为随机 256-bit Base32 分组 + 校验，经 HKDF 派生独立包裹 key（格式引用 §13）。Touch ID 是 Keychain 中受 [`biometryCurrentSet`](https://developer.apple.com/documentation/security/secaccesscontrolcreateflags/biometrycurrentset) 约束的独立 DEK 获取通路（指纹集变化即失效，不锁死数据）；密码通路与恢复通路相互独立。**三者是 OR 方案，不是必须全有。**
- 安全信封放在**库外**，避免"要解锁数据库才能读密码包装"的循环；信封只含版本/salt/nonce/wrapped key 等，不含明文账目。所有访问都必须经过 unlocked 会话。
- 首次引导密码与恢复密钥**不可跳过**，Touch ID 可用则启用；"启动是否要求认证"是设置项，默认开。关闭该选项意味着用户明确选择本机非交互 Keychain 自动授权——**不等于明文数据库**；但手动锁定与系统锁屏后不得静默自动解锁。
- 锁定动作：清 UI/草稿/敏感 cache、关闭数据库、失效 `LAContext`、尽力清零 DEK 但**不许诺 Swift 绝对内存擦除**；不得保留后台解密连接。系统锁屏立即锁；离开整个应用（所有窗口与菜单 popover 合并计）按倒计时锁。通知只显示通用文字，操作后才要求解锁。
- **安全只禁止锁定后读数据**：未锁状态下允许后台记账/结算计算；窗口关闭继续运行时，未锁的后台预算结算/备份照常进行。

## 12. 备份与恢复

- **【架构推荐默认】** 使用专用备份密码（引用 §13；原需求未确定，此处代为设定）：在设置首次自动备份前建立，允许存本机 Keychain 以支持自动备份；备份文件**不含 Keychain 项**。备份用独立随机备份 DEK 与密码封装，`manifest`（日期、数量、版本、`user_version`）加密并认证，输入密码验证通过后才显示摘要。
- 导出用 `sqlcipher_export` 生成**独立加密的一致快照**：采用一致读快照 + 写屏障，用 `sqlcipher_export` 到**加密目标**，并记录 `schema`/`user_version`（[SQLCipher API](https://www.zetetic.net/sqlcipher/sqlcipher-api/) 说明 `user_version` 不自动拷贝）。**不能直接 copy 活动 sqlite 文件**（会漏 WAL），也不能让数据库只能靠本机 Keychain 打开。**只产生已加密的临时库**；封装写完并验证后原子改名；检查完整性、外键、schema 与财务不变量。
- **备份不依赖 GRDB/SQLite backup API**，采用专用 `sqlcipher_export` 方案，**先实测再定稿**。
- 恢复流程：解密校验到**加密的临时隔离库** → 显示摘要 → 先安全备份当前库并确认成功 → 停写/关闭连接 → **原子切换完整数据库 + 密钥信封 generation 指针**（原子目录指针，不能只替换 sqlite 而留下旧 WAL/key）→ 重新绑定本机 Keychain 与目录授权 → 验证通过才清旧 generation，保证断电可回到旧/新完整代。**恢复后的新本机 DEK 必须对导入 DB 实际导出/重加密匹配**，不能只替换包装 key 而让 DB 仍用旧 DEK。schema 版本不兼容的新版直接拒绝，**不支持 schema 自动降级**。
- **切换前新一代 DB 与 envelope 自校验**，并保留旧 generation 直至新一代成功；Keychain 在 DB 代切换后可重新授权。迁移在**加密克隆**上执行，失败原库不变。安全信封需做完整性与 schema 核验。
- 恢复后本机认证重设/保留策略必须明确：备份密码只能开备份；导入后用当前应用密码或新设置**重新封装新的本机 DEK**，Touch ID 重新授权，恢复 key 重新确认，旧密码不被误覆盖。
- 锁定、睡眠、完全退出**不保证**定时任务执行；自动备份、到期结算、清理在下次启动或解锁时**幂等补执行**。不得后台绕过锁读账（见 §11 对"锁定后"的限定）。

## 13. 系统集成与默认值

| 能力 | 设计 | 边界 |
|---|---|---|
| 菜单栏/窗口 | 主窗口关闭仍菜单栏运行，显式"退出"才结束；登录启动用 SMAppService，默认关闭 | 菜单栏不显示金额 |
| 全局热键 | `HotkeyAdapter` 封装系统热键注册接口（如 Carbon `RegisterEventHotKey`），macOS 15 真机确认组合与冲突 | SwiftUI `keyboardShortcut` 只应用内，不冒充全局 |
| 本地通知 | [本地排程通知](https://developer.apple.com/documentation/usernotifications/scheduling-a-notification-locally-from-your-app) 可系统送达，但不唤醒 app 做任意判断 | 通知仅通用文字 |
| 周期账目 | `recurring_rules` 存模板，`recurring_occurrences` 按 `(ruleID, occurrenceKey)` 去重；手动模式生成草稿，自动模式经同一 prepare→commit 写入，超支仍需确认 | 已入账后删除不自动重建；锁定期间不处理 |
| 条件提醒 | 预先按日排一次性提醒；提交后取消该日、删到零后重排，有限滚动窗口下次运行补排 | 窗口耗尽需再运行，不宣称永久精确执行 |

「每日固定」与「当天无记录才提醒」是两个独立开关。锁定不读账，但已排程的通用通知仍可显示。

需求 §16 默认值（均属架构推荐默认，顶部已统一标记）：

- 自动备份：未选目录前关闭；选择后建议每日 22:00，保留最近 7 每日 + 4 每周；安全备份不按普通轮换删除，直到恢复/迁移成功；无目录或盘离线时重试且不破坏旧备份。
- 提醒：每日 21:00，默认关闭。
- 自动锁：5 分钟，可选立即/1/5/15/30/永不（**时间单位均为分钟**；系统锁屏仍锁）。
- **恢复密钥格式：见 §11**（随机 256-bit Base32 分组 + 校验，HKDF 派生包裹 key）；**专用备份密码：见 §12**。这两项在需求基线中未确定，本文代为设定。
- **预置分类**：需求 §5.4 的十个，按既定顺序及推荐 SF Symbol 映射：餐饮 `fork.knife`、交通 `tram.fill`、购物 `bag.fill`、住房 `house.fill`、娱乐 `gamecontroller.fill`、医疗 `cross.case.fill`、教育 `book.fill`、旅行 `airplane`、订阅 `arrow.triangle.2.circlepath`、其他 `ellipsis.circle`；实际 SDK 可用性在开发时查验，缺项用通用 symbol。
- 快捷键：`⌥⌘K` 冲突时建议 `⌃⌥⌘K`，由用户确认。
- 不足回收：首版按 §7 的替代来源偿还闭环处理（整项不提交 / 用户显式选择替代来源）。
- 归档退款：自动结转储蓄（见 §9）。
- CSV：UTF-8 BOM、RFC4180；**日期 `YYYY-MM-DD`，时间 RFC3339 含时区偏移，人民币两位小数且不用浮点**；字段含 `id/type/date/time with offset/amount/category snapshot/budget names/note/originalExpenseID`；对分类、备注等文本做公式注入防护（`= + - @` 开头）；**未解锁不能导出**，明文导出必须由用户明确选择文件；明确 CSV 为明文且**不能用于恢复**。
- 主题用 design tokens 实现三套外观，不复制三套页面；不引入任何网络能力。`ThemeID`/`ThemePalette` 与布局 token 由 `SharedUI` 集中提供。
- **动效默认值（架构推荐默认，集中配置在 `MotionTokens`，不得在各页面复制常数）**：页面切换总时长 220 ms、中间态约 120 ms、内容水平位移 12 pt、列表/卡片/数值更新 180 ms，统一 ease-out/系统感缓动；系统 popover/menu 优先系统过渡。开启 macOS“减少动态效果”时移除位移与弹簧，改为最多 120 ms 淡入淡出或直接切换（详见 §14）。
- 每日"有记录"判定：账本当日存在任意类型的有效 transaction 即算有记录；**补记过去不会错误取消今天的提醒**；修改日期、软删、恢复都要**重排受影响日期**；仅撤销条件提醒，不撤销固定提醒。

## 14. UI 还原、主题与动效架构

本节只约束 UI 层：它消费 Application 的只读查询与用例结果，**不承载资金规则，也不改变持久化边界**（依赖方向仍是 §2 的 `UI → Application → Domain`）。

- **参考图是输入与验收基准，不打包**：`docs/ui-reference/` 只作为设计与验收输入，PNG 用于预览/验收，同名 SVG 是无损设计源；其中的示例金额、日期、名称只是演示数据，不是固定产品数据。**原生控件行为、可访问性与窗口自适应优先于逐像素复制**；但页面布局、间距关系、信息优先级与三套主题的核心差异必须保持。
- **稳定根容器与路由**：主窗口使用稳定的 `NavigationSplitView`/根容器；`AppRoute` 与 `NavigationCoordinator`（`@MainActor`）只管理 UI 路由。切换页面不销毁或复制整套应用架构；切换主题**不创建三棵不同页面树**，只换 token。
- **单向 ViewState**：ViewModel 接收 Application 的只读查询结果，映射为小型可观察 `ViewState`，使用稳定 ID。资金保存仍以 `commit` 成功为准，**动画只呈现已提交的新状态，不得为了动画先改余额**；图表输入由查询层预聚合，主线程只做展示。
- **组件层级（总览与快速记账）**：以 `01-dashboard-balanced` 与 `02-menu-bar-quick-entry` 为准。总览固定保留顶部金额卡、近 7 日趋势、进行中预算、最近账目与明显的“记一笔”；快速记账为单屏关键字段，金额优先、预算可多选，支持完整鼠标/键盘操作与 `⌘↩` 保存。使用 `FocusState`/标准焦点顺序、默认按钮、Esc 行为与可访问性标签；锁定时清理快速记账草稿。
- **自适应布局**：以参考图 1440×900 为视觉基准，同时验证 1280×800 与 1024×700；使用自适应 Grid/`ViewThatFits`/垂直滚动，主流程不产生不必要的水平滚动。**不得靠散落 fixed frame 硬拼参考图**；窗口变小时优先保持金额、主要操作与表单可用，次要说明再换行/下移。**不随意发明硬性最小窗体尺寸**。
- **主题 token 集中**：主题归纳为 `ThemeID`（`systemNative`/`warmLedger`/`darkData`）与语义 `ThemePalette`：`background`/`surface`/`elevatedSurface`/`primaryText`/`secondaryText`/`accent`/`income`/`expense`/`warning`/`divider`/`focusRing`/`chartSeries` 等，并共享 Typography/Spacing/Radius/Shadow/Layout tokens。Feature **禁止直接散写主题色**。`systemNative` 跟随系统浅/深，`warmLedger` 保持米白绿色，`darkData` 固定深色高对比；主题只改变 token，不改变布局、焦点顺序或操作语义。
- **动效 token 集中**：动效归纳为 `MotionPolicy` + `MotionTokens`（默认值见 §13）。推荐默认：页面切换总时长 220 ms，中间态约 120 ms，内容水平位移 12 pt 配合透明度，统一 ease-out/系统感缓动；列表、卡片与数值更新 180 ms；系统 popover/menu 优先系统过渡。自定义弹簧只能使用共享 token，短促且不过冲。动画必须 **value-scoped、可被下一次导航打断**，不作为保存/导航完成条件，不锁输入，不在根视图使用无边界隐式动画；三主题共享同一动效语义。
- **减少动态效果**：读取 macOS“减少动态效果”环境；启用时移除位移/弹簧，改为最多 120 ms 淡入淡出或直接切换。系统锁定/恢复、错误与确认对话**不能依赖动画表达关键状态**。始终保留 VoiceOver 标签、键盘焦点、足够对比度与系统字体。
- **UI 状态**：明确 `locked`/`loading`/`empty`/`content`/`error`；内容切换维持稳定容器，列表用稳定 identity，避免白屏、闪烁与整页重排。错误/空状态**不得泄露锁定数据**。

## 15. 可调试性与诊断

- `operationID` 串起 command → 校验 → SQL → 来源链，便于一次操作全链路定位。
- 错误码至少包括：`REFUND_EXCEEDS_EXPENSE`、`INSUFFICIENT_RECOVERABLE_FUNDS`、`STALE_PLAN`、`DATABASE_LOCKED`、`BACKUP_INCOMPATIBLE`。
- OSLog 本地只记 ID/code/耗时，**不记金额、备注、密码、key**；生产不开 SQL 明文日志。
- UI 用本地 `os_signpost`/OSLog 记录 route ID、transition ID、motion policy、开始/结束/取消、图表数据点数与渲染耗时；同样**不记录金额、备注或账目名称**。
- 提供**仅开发版** UI 诊断开关：可显示布局边界、当前主题/route/reduce-motion 与 `ViewState` 更新原因；生产构建关闭。
- 解锁后提供开发诊断：余额构成、来源路径、不变量检查、重算比对；只展示或导出用户明确选择的本地脱敏诊断。

## 16. 测试矩阵与实施阶段

测试务实分工：`AbacusCoreTests` 为**纯 Swift** 单测（Domain + Application 逻辑，不碰数据库）；集成测试放 app target 验证**真实 SQLCipher**；UI 只测**最少关键入口**。验收场景 **A–I 全部纳入**：A–H 以 Core/集成测试为主，I（原生界面与过渡动画）用**最少 UI 自动化 + 人工/截图证据**，不追求全部耗时的 UI 测试。矩阵须覆盖 A–I 与需求其他章节：

| 类别 | 覆盖点 |
|---|---|
| 幂等/并发 | 重复提交、两入口并发冲突、`expectedRevision` 失效、同 key 不同命令报错 |
| 随机组合 | 随机增/改/删/恢复后全量重算与增量结果相等 |
| 资金不变量 | 余额=SUM(posting)、lot remaining=SUM(movements)、退款上限、结转 Delta、储蓄/未分配≥0、来源守恒 |
| 时间边界 | 跨时区、月底、闰日、睡眠唤醒、补记不改历史归属 |
| 来源追踪 | 多跳转移、循环账户、已消费不足、替代来源偿还、多次结转延期、多来源片段不合成 |
| 需求覆盖 | §5 筛选/搜索、§9 统计、§11 最近删除恢复、§14 主题/动效、离线备份 |
| 安全/备份 | 恢复与迁移断电、错误 key、TouchID 失效、备份往返一致 |
| 系统集成 | 通知重复点击、热键冲突、菜单栏生命周期 |
| UI 结构与视觉回归 | 确定性 UI fixture：固定时钟、zh-Hans、CNY、固定演示数据、固定窗口尺寸。静态视觉验收时**关闭动画**，分别对总览、快速记账、三套主题在 1440×900 / 1280×800 / 1024×700 留存 XCUITest 截图，并与 `docs/ui-reference/` 比较信息层级、结构区域、主题语义、裁切/重叠；**原生控件不要求像素完全相同**，无需第三方 snapshot 包 |
| UI 动效与可访问性 | 连续快速切页可打断且最终 route 正确；保存后卡片/图表/列表更新不白屏；Reduce Motion 下无位移或弹簧；三主题语义一致；键盘与 VoiceOver 可操作 |
| 性能 | 目标 M1 MacBook Air 用 Instruments/屏幕录制检查滚动、图表与切页；查询/聚合不占主线程，常规交互不得有明显卡顿；**不虚构已测 FPS** |

实施阶段（表列交付与验收门槛；**本表不是已完成记录**）：

| 阶段 | 交付 | 验收门槛 |
|---|---|---|
| 0 技术可行性 | SQLCipher+GRDB 构建、加密信封、`sqlcipher_export` 备份最小闭环、资金领域值对象；**同步冻结 `docs/ui-reference/` 契约与确定性 UI fixture** | macOS15 arm64 编译、cipher_version、错钥拒开、WAL 无明文、备份可恢复；溢出与不变量单测通过；**本阶段资金/加密技术可行性优先，只建立 UI 输入契约，不堆界面** |
| 1 账目预算 MVP | 记账/退款/分类、预算创建/调整/手动关联/退款、统一写流程、总览与快速记账；**加密从阶段 0+1 即启用；两个界面从开始就使用 SharedUI tokens、稳定 `NavigationSplitView` 与 `MotionPolicy`** | 场景 A–C、F、G 通过；提交失败零写入；**总览与快速记账对参考图做结构核对（信息层级/区域/裁切/重叠）** |
| 2 历史追踪 | lot/来源追踪、补记追溯修正、追回与替代偿还、统计口径；**归档延期/追溯完整放此阶段** | 场景 D、E 通过；多跳/循环注入测试不越界 |
| 3 锁与备份完整恢复 | 三通路解锁、自动锁、备份恢复全流程、CSV | 场景 H、断电恢复、TouchID 失效、错误 key 通过 |
| 4 系统集成与发布收口 | 其余页面、三套主题、菜单栏、热键、通知、SMAppService、窗口适配、Reduce Motion、键盘/VoiceOver、场景 I、视觉回归与 M1 性能验收 | 场景 I 通过；三主题与多尺寸截图结构核对；动效/可访问性测试通过；真机冲突与通知测试通过；打包可运行 |

**不能先明文 MVP 再加密**：安全基础阶段 0+1 启用加密，阶段 3 完成完整锁/恢复。**不能在来源追踪尚未完成时就把自动归档交付给真实数据**。**主题/动效不是最后临时补丁**：共享 token 与 `MotionPolicy` 基础设施从阶段 1 就存在，阶段 4 只做全量收口。用户需求不删；以上均为未来验收标准，**不声称任何测试已通过**，也不得把阶段 0 的兼容性结论当作已验证事实。

## 17. 采用的产品语义建议

本文已为下列集中点给出推荐规则；后续产品变更时在这些点集中调整即可。

| 集中点 | 采用建议 |
|---|---|
| 预算日期缩短的既有冲突 | 移出冲突关联 / 修改日期 / 取消；任一处理都预览包含退款的整个操作 |
| 追回不足 | §7 替代来源偿还闭环：先同源未耗用片段，再列接收预算已耗用缺口，用户显式选正可用片段替代，不足整项不提交 |
| 删除后凭证 | 保留去标识化的最小必要经济凭证；软删不等于物理擦除、旧备份不追溯删除，需让用户知悉 |
| 备份密码 | 专用备份密码（§12），存本机 Keychain 以支持自动备份；文件不含 Keychain 项 |
| UI 基准与动效 | 参考图约束页面结构与信息优先级，原生控件行为与无障碍优先于逐像素复制；共享 `ThemeID`/`ThemePalette`/`MotionTokens`，默认切换 220 ms；Reduce Motion 下弱化位移与弹簧。**这些是已确认的发布验收项，不是可选项。** |

