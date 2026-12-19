# P0 确定性 Fixture 与 UI 输入契约（Android）

> 状态：P0 交付物（冻结契约）
> 权威实现：`core/src/main/kotlin/com/abacus/core/application/FixtureContract.kt`
> 规范 JSON：`fixtures/p0-fixture.json`

## 1. 固定维度

| 维度 | 冻结值 | 说明 |
|---|---|---|
| 固定时钟 | `2026-09-22T12:00:00+08:00` | 测试与 UI 验收使用同一“现在” |
| 账本时区 | `Asia/Shanghai` | 会计日归属固定，不随设备/JVM 时区变化 |
| 界面语言 | `zh-Hans` | 简体中文 |
| 货币 | `CNY` | 金额使用 `Long` 整数分，禁止浮点 |
| Android 视口（dp） | `phone-portrait` `411×914`、`phone-compact` `360×640`、`tablet-landscape` `1280×800` | 移动端自适应（底栏 vs NavigationRail）结构验收 |

## 2. 固定演示数据（非产品固定内容）

### 账目（4 条）

| id | kind | amountCents | occurredAt | category | note |
|---|---|---:|---|---|---|
| `txn-demo-0001` | `expense` | 3800 | `2026-09-22T12:30:00+08:00` | 餐饮 | 工作日午餐 |
| `txn-demo-0002` | `expense` | 12000 | `2026-09-21T09:15:00+08:00` | 交通 | 地铁月票 |
| `txn-demo-0003` | `income` | 1000000 | `2026-09-01T10:00:00+08:00` | `null` | 九月工资 |
| `txn-demo-0004` | `refund` | 1000 | `2026-09-15T14:00:00+08:00` | 购物 | 退货 |

### 预算（2 条）

| id | name | amountCents | startDate（含） | endDate（含） |
|---|---|---:|---|---|
| `budget-demo-0001` | 长期日常预算 | 800000 | `2026-08-27` | `2027-01-08` |
| `budget-demo-0002` | 餐饮预算 | 300000 | `2026-09-01` | `2026-09-30` |

## 3. 打包与边界约束

- `fixtures/p0-fixture.json` 仅供测试读取，**严禁打包进 `:app` APK/AAB 资源或 assets**。
- `FixtureContractTest` 在 `:core:test` 中校验 `fixtures/p0-fixture.json` 与 `FixtureContract.document` 逐字段一致，防止契约漂移。
- P0 仅冻结契约，不实现业务 UI、导航或主题系统。
