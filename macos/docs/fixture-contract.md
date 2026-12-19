# P0 确定性 fixture 与 UI 输入契约

> 状态：P0 交付物（冻结契约）
> 适用范围：`AbacusCoreTests`、`AbacusAppTests`、以及 P3/P7 的 UI 结构/视觉验收。
> 依据：`Abacus-架构设计.md` §14、§16；`Abacus-产品需求交接文档.md` §14.2、§14.3；`docs/ui-reference/README.md`。

## 1. 目的

本文件把“可复现”的测试与验收条件固定下来，避免 UI 结构核对和截图对比受时间、时区、语言、币种、演示数据或窗口尺寸漂移影响。

权威常量定义在 `AbacusCore/Sources/Application/FixtureContract.swift`，其规范化 JSON 形式为 `Fixtures/p0-fixture.json`；两者一致性由 `AbacusCoreTests/FixtureContractTests` 断言。

## 2. 固定维度

| 维度 | 冻结值 | 说明 |
|---|---|---|
| 固定时钟 | `2026-09-22T12:00:00+08:00` | 测试与截图使用同一“现在” |
| 账本时区 | `Asia/Shanghai` | 日/月归属固定，不随机器时区移动 |
| 界面语言 | `zh-Hans` | 第一版仅简体中文 |
| 货币 | `CNY` | 金额以整数分表示，不使用浮点 |
| 基准窗口 | `1440×900` | P3/P7 视觉基准 |
| 适配窗口 | `1280×800`、`1024×700` | 结构验收：无文字重叠、控件裁切、多余水平滚动 |

## 3. 固定演示数据

演示数据仅用于测试与截图，不是固定产品内容（见 `docs/ui-reference/README.md`）。

账目（4 条）：

| id | 类型 | 金额（分） | 发生时间 | 分类 | 备注 |
|---|---|---|---|---|---|
| `txn-demo-0001` | expense | 3800 | 2026-09-22T12:30:00+08:00 | 餐饮 | 工作日午餐 |
| `txn-demo-0002` | expense | 12000 | 2026-09-21T09:15:00+08:00 | 交通 | 地铁月票 |
| `txn-demo-0003` | income | 1000000 | 2026-09-01T10:00:00+08:00 | — | 九月工资 |
| `txn-demo-0004` | refund | 1000 | 2026-09-15T14:00:00+08:00 | 购物 | 退货 |

预算（2 条）：

| id | 名称 | 金额（分） | 开始（含） | 结束（含） |
|---|---|---|---|---|
| `budget-demo-0001` | 长期日常预算 | 800000 | 2026-08-27 | 2027-01-08 |
| `budget-demo-0002` | 餐饮预算 | 300000 | 2026-09-01 | 2026-09-30 |

说明：演示数据只保留可验证 fixture 所需的最小字段，完整的交易/预算/来源追踪 schema 属于 P2 及以后。

## 4. `docs/ui-reference/` 的契约

- `docs/ui-reference/` 中的 PNG/SVG 只作为**设计与验收输入**，不是应用资源。
- P0 **不把**参考图、fixture JSON 或任何本目录文件加入 app target 的 Copy Bundle Resources；`Abacus.xcodeproj` 中 P0 三个 target 的 Resources build phase 均为空。
- `Fixtures/p0-fixture.json` 只作为仓库内契约文件，供测试读取；同样不打包进应用。
- 参考图中的示例金额、日期、名称仅为演示数据；原生控件行为、无障碍与窗口自适应优先于逐像素复制。
- 三套主题只改变颜色与表面风格，不改变布局、控件位置、操作顺序与信息层级。

## 5. 如何验证

```bash
# 契约与不变量（纯 Swift）
swift test --package-path AbacusCore --disable-sandbox --cache-path .spm-cache/deps

# 真实 SQLCipher + 信封 + 导出（Swift Testing）
swift test --disable-sandbox --cache-path .spm-cache/deps
```

`FixtureContractTests.jsonMatchesSwiftContract` 会在 JSON 与 Swift 常量不一致时失败，从而防止契约漂移。

## 6. 与后续进程的边界

- P0 只冻结输入契约，**不实现 UI、导航、主题或动画**。
- P3 起在真实界面上使用同一组固定维度做结构核对；P7 做三主题 × 三尺寸的最终视觉验收。
- 参考图不打包、demo 数据不视为产品内容这两条约束在 P3/P7 仍然有效。

## 7. P7 隔离扩展

- `p7Performance`：以同一 demo 为基础，在 DEBUG 临时加密库加入 10,000 条合成支出行，仅用于读取、聚合与界面渲染，禁止用于资金正确性验收或保存测试。
- `p7StaleRecurring`：以同一 demo 为基础加入一个周期模板，引用在其首次到期日尚未开始的“餐饮预算”和一个不存在的预算 ID。用于验证无效关联仍能被用户明确移除，移除后才通过原有 prepare→commit 保存。
- 扩展不改冻结的 P0 JSON 或 demo 事实。Release 忽略所有 fixture 环境变量，播种代码仅在 DEBUG 编译。
