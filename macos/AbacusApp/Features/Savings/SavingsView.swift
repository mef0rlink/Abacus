import AbacusCore
import SwiftUI

/// Savings / unallocated funds screen: committed balances plus the real transfer
/// and explicit recovery entry points. Balances are read-only committed values;
/// nothing is optimistically mutated. Recovery first lists same-source unconsumed
/// fragments and then explicit replacements, and every amount starts empty (= 0).
public struct SavingsView: View {
    @Environment(\.abacusTheme) private var theme
    @Bindable var model: SavingsViewModel

    public init(model: SavingsViewModel) {
        self.model = model
    }

    public var body: some View {
        Group {
            switch model.state {
            case .locked:
                EmptyStateView(title: "账本已锁定", message: "解锁后可查看储蓄与未分配资金", systemImage: "lock.fill")
            case .loading:
                LoadingStateView()
            case .error(let error):
                ErrorStateView(error: error) { Task { await model.load() } }
            case .empty, .content:
                content
            }
        }
        .task { await model.load() }
    }

    private var content: some View {
        ScrollView(.vertical) {
            VStack(alignment: .leading, spacing: theme.layout.cardSpacing) {
                if let overview = model.state.content {
                    statCards(overview)
                    transferCard(overview)
                    recoveryCard(overview)
                }
                if let success = model.successMessage {
                    Text(success)
                        .font(theme.typography.caption)
                        .foregroundStyle(theme.income)
                }
                if let error = model.errorMessage {
                    Text(error)
                        .font(theme.typography.caption)
                        .foregroundStyle(theme.expense)
                        .accessibilityIdentifier("savings.error")
                }
            }
            .padding(theme.layout.pagePadding)
            .frame(maxWidth: theme.layout.contentMaxWidth, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .background(theme.background)
        .accessibilityIdentifier("savings.content")
    }

    private func statCards(_ overview: SavingsOverview) -> some View {
        LazyVGrid(
            columns: [GridItem(.adaptive(minimum: theme.layout.statCardMinWidth), spacing: theme.layout.cardSpacing)],
            alignment: .leading,
            spacing: theme.layout.cardSpacing
        ) {
            StatCard(
                title: "储蓄",
                value: MoneyFormat.yuan(overview.savings.balance),
                caption: "虚拟储蓄池 · 不可为负",
                tint: theme.income,
                identifier: "savings.balance"
            )
            StatCard(
                title: "未分配资金",
                value: MoneyFormat.yuan(overview.unallocated.balance),
                caption: "收入未指定去向的部分",
                identifier: "savings.unallocated"
            )
        }
    }

    private func transferCard(_ overview: SavingsOverview) -> some View {
        SectionCard("资金转移", trailing: {
            Text("同一操作等额转出 / 转入，不计收支")
                .font(theme.typography.caption)
                .foregroundStyle(theme.tertiaryText)
        }) {
            VStack(alignment: .leading, spacing: theme.spacing.sm) {
                if overview.transferSources.isEmpty {
                    Text("暂无可转出的正余额资金池。")
                        .font(theme.typography.body)
                        .foregroundStyle(theme.secondaryText)
                } else {
                    Picker("转出", selection: $model.transferSourceID) {
                        Text("请选择").tag("")
                        ForEach(overview.transferSources) { pool in
                            Text("\(pool.name) · \(MoneyFormat.yuan(pool.balance))").tag(pool.id)
                        }
                    }
                    .accessibilityIdentifier("savings.transfer.source")

                    Picker("转入", selection: $model.transferDestinationID) {
                        Text("请选择").tag("")
                        ForEach(overview.transferDestinations) { pool in
                            Text("\(pool.name) · \(MoneyFormat.yuan(pool.balance))").tag(pool.id)
                        }
                    }
                    .accessibilityIdentifier("savings.transfer.destination")

                    TextField("金额（元）", text: $model.transferAmountText)
                        .textFieldStyle(.roundedBorder)
                        .accessibilityIdentifier("savings.transfer.amount")

                    HStack {
                        Spacer()
                        Button("确认转移") { Task { await model.transfer() } }
                            .buttonStyle(.borderedProminent)
                            .disabled(model.isSaving)
                            .accessibilityIdentifier("savings.transfer.submit")
                    }
                }
            }
        }
    }

    private func recoveryCard(_ overview: SavingsOverview) -> some View {
        SectionCard("来源追回与替代偿还", trailing: {
            Text("先同源未耗用，再显式选择替代片段，不足不提交")
                .font(theme.typography.caption)
                .foregroundStyle(theme.tertiaryText)
        }) {
            VStack(alignment: .leading, spacing: theme.spacing.sm) {
                if overview.recoveryOptions.isEmpty {
                    Text("没有需要追回的已耗用缺口。")
                        .font(theme.typography.body)
                        .foregroundStyle(theme.secondaryText)
                } else if let selected = model.selectedRecovery {
                    Picker("原始来源", selection: $model.recoveryKey) {
                        ForEach(overview.recoveryOptions, id: \.key) { option in
                            Text("\(option.targetPoolName) · \(option.expenseDate.iso8601) 支出 \(MoneyFormat.yuan(option.expenseAmount)) · 缺口 \(MoneyFormat.yuan(option.unresolvedGap))")
                                .tag(option.key)
                        }
                    }
                    .accessibilityIdentifier("savings.recovery.expense")

                    Text("未解决缺口 \(MoneyFormat.yuan(selected.unresolvedGap)) · 目标预算 \(selected.targetPoolName)")
                        .font(theme.typography.caption)
                        .foregroundStyle(theme.secondaryText)

                    group(
                        title: "同源未耗用片段",
                        caption: "来自原失效来源的下游未耗用片段",
                        rows: selected.candidates.map {
                            RecoveryRow(lotID: $0.lotID, poolID: $0.poolID, available: $0.recoverable, isAlternative: false)
                        },
                        overview: overview,
                        identifierPrefix: "savings.recovery.candidate"
                    )

                    group(
                        title: "可选替代来源",
                        caption: "相关接收预算 / 储蓄 / 未分配的现有正可用片段",
                        rows: selected.alternativeSources.map {
                            RecoveryRow(lotID: $0.lotID, poolID: $0.poolID, available: $0.available, isAlternative: true)
                        },
                        overview: overview,
                        identifierPrefix: "savings.recovery.alternative"
                    )

                    if selected.candidates.isEmpty, selected.alternativeSources.isEmpty {
                        Text("同源可用片段已被耗用，且没有相关替代来源。")
                            .font(theme.typography.caption)
                            .foregroundStyle(theme.expense)
                    }

                    HStack {
                        Text("已选合计 \(MoneyFormat.yuan(model.recoverySelectedTotal))")
                            .font(theme.typography.caption)
                            .foregroundStyle(theme.secondaryText)
                        Spacer()
                        Button("确认追回") { Task { await model.recover() } }
                            .buttonStyle(.borderedProminent)
                            .disabled(model.isSaving || !model.canSubmitRecovery)
                            .accessibilityIdentifier("savings.recovery.submit")
                    }
                }
            }
        }
    }

    private struct RecoveryRow {
        let lotID: String
        let poolID: String
        let available: Money
        let isAlternative: Bool
    }

    @ViewBuilder
    private func group(
        title: String,
        caption: String,
        rows: [RecoveryRow],
        overview: SavingsOverview,
        identifierPrefix: String
    ) -> some View {
        if !rows.isEmpty {
            VStack(alignment: .leading, spacing: theme.spacing.xxs) {
                Text(title)
                    .font(theme.typography.caption)
                    .foregroundStyle(theme.primaryText)
                Text(caption)
                    .font(theme.typography.caption)
                    .foregroundStyle(theme.tertiaryText)
                ForEach(rows, id: \.lotID) { row in
                    HStack(spacing: theme.spacing.sm) {
                        VStack(alignment: .leading, spacing: theme.spacing.xxs) {
                            Text(overview.poolNames[row.poolID] ?? row.poolID)
                                .font(theme.typography.caption)
                                .foregroundStyle(theme.primaryText)
                            Text("可用 \(MoneyFormat.yuan(row.available))")
                                .font(theme.typography.caption)
                                .foregroundStyle(theme.tertiaryText)
                        }
                        Spacer()
                        TextField(
                            "0.00",
                            text: Binding(
                                get: { model.recoveryAmounts[row.lotID] ?? "" },
                                set: { model.recoveryAmounts[row.lotID] = $0 }
                            )
                        )
                        .textFieldStyle(.roundedBorder)
                        .frame(width: 120)
                        .accessibilityIdentifier("\(identifierPrefix).amount.\(row.lotID)")
                    }
                }
            }
        }
    }
}
