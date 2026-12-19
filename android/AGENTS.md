# AGENTS.md

## 1. 适用范围与目录边界

1. 本规则适用于 `<android-workspace>` 及其所有子目录。
2. 所有 Android 新工程源码、配置文件、测试、构建产物与验收报告均必须存放在 `<android-workspace>` 内。
3. `<macos-workspace>` 仅为只读参考基线，**严禁创建、修改或删除其中的任何文件**。

## 2. 执行主体与阶段协作规范

1. **一阶段一对话**：`P0` 至 `P7` 共 8 个阶段，**每个阶段必须在新开对话中独立执行**，不允许在同一对话跨进程顺延施工。
2. **阶段间严格串行**：必须严格按照 `P0 → P1 → P2 → P3 → P4 → P5 → P6 → P7` 顺序推进，**禁止跨阶段双线并行开发**。前置阶段完成门槛未全绿并完成验收归档前，不得开始后续阶段。
3. **执行与 Review 职责分离**：
   - **执行模型**负责需求核对、代码编写、修改、构建、运行测试与修复，严格保留用户已有工作，不覆盖无关改动；
   - **计划模型**负责每阶段完成后的独立 Review 与最终放行；**严禁由执行模型自审通过并直接终结阶段或做最终 Git 提交**。
4. **阶段内不越界**：每次仅执行用户指定的单个阶段 `P<n>`，严格遵守 `Abacus-Android-开发计划.md` 中该阶段的“本进程范围”与“本进程明确不做”，不得提前混做后续阶段内容。

## 3. 新对话接棒流程（收到“执行 P<n>”时）

每次新开对话开始施工前，必须按顺序完成以下核查：

1. 读取 `<android-workspace>/AGENTS.md`（本文件）、`Abacus-Android-架构设计.md` 与 `Abacus-Android-开发计划.md`；
2. 若执行 `P1` 及之后阶段，必须先读取上一阶段的 `docs/P<n-1>-验收报告.md` 与核查 `git status`，确认前置阶段退出门槛已全绿通过；
3. 核对本阶段范围、退出门槛与架构约束后，再开始创建或修改代码；
4. 实现完毕后，运行本阶段全部测试及此前所有已通过阶段的回归测试，核查真实命令与原始输出；未满足完成门槛前继续修复，不以部分通过替代整阶段验收；
5. **交回计划模型独立 Review（不可跳过）**：
   - 执行模型完成本阶段实现、全部测试与全量回归后，必须通过 `enter_plan_mode` 将变更文件清单、关键 diff 摘要、全部测试与回归原始输出以及架构/轻量化核查结果交回**计划模型**进行 Review，不得自审放行；
   - 计划模型逐项审查代码质量、阶段边界、红线约束、退出门槛与真实输出；如发现问题，由计划模型退回执行模型修复并再次 Review，直至全部通过；
6. **Review 通过后归档与本地提交**：
   - 仅在计划模型 Review 明确通过后，定稿产出 `<android-workspace>/docs/P<n>-验收报告.md`（记录变更文件清单、本阶段与回归测试命令及原始输出、计划模型 Review 结论、包体/架构核查证据、遗留问题）；
   - 初始化（仅 `P0`）或提交当前阶段到本地 Git（规范提交信息如 `feat(p<n>): ...`）；**未经用户明确要求不得 `git push`**。

## 4. 本机工具链与环境约定

所有 Android 构建与测试工具统一位于 `<android-toolchain>/`：

- **JDK 21（构建必须使用）**：`<android-toolchain>/jdk-21.jdk/Contents/Home`（`JAVA_21_HOME`）
- **Gradle**：`<android-toolchain>/gradle-8.11.1`
- **Android SDK**：`<android-toolchain>/android-sdk`（`ANDROID_HOME`）
- **Android 模拟器目录**：`<android-toolchain>/android-avd`（`ANDROID_AVD_HOME`，已配置 AVD `abacus_api35`）

注意：执行 Gradle / `sdkmanager` / `avdmanager` 命令时，请显式传入 `JAVA_HOME="<android-toolchain>/jdk-21.jdk/Contents/Home"` 与 `ANDROID_HOME="<android-toolchain>/android-sdk"`，**不得修改用户 `~/.zprofile` 中原有的 `JAVA_HOME` 配置**。

## 5. 架构与轻量化红线

1. **物理零网络**：任何阶段均严禁在 `AndroidManifest.xml` 中声明 `android.permission.INTERNET` 或 `ACCESS_NETWORK_STATE`。
2. **依赖白名单**：禁止引入 `material-icons-extended`、Room、Hilt/Dagger/Koin、Gson、WorkManager、Glance 或任何第三方图表库/网络库。
3. **模块边界**：`:core` 保持纯 `kotlin("jvm")` 模块，物理禁止 import `android.*`、`androidx.*`、SQL 或 Compose。
4. **金钱与账本不变量**：金额统一使用 `Long` 整数分（禁止 `Float`/`Double`）；全生命周期强制 SQLCipher 加密，禁止先做明文版；所有账目写入必须经由 `LedgerCoordinator` 串行写屏障与统一 `prepare → commit` 流程。
5. **UI 与功能对等**：保留原版三套主题色彩质感与全部功能等价性，并按移动端单手交互、自适应布局与轻量化目标做好适配。

## 6. 技能使用规则

1. 除非用户明确要求使用某个技能，不主动读取、调用或使用任何技能。
2. 不得因为“每次对话开始”或类似理由重复读取技能。
3. 若平台或系统的强制规则要求读取某个技能，必须先向用户说明该冲突及原因，再执行。
