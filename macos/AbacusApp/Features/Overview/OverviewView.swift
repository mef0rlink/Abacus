import AbacusCore
import SwiftUI

/// The overview ("均衡总览") screen (requirements §4.2/§14.2).
public struct OverviewView: View {
    @Environment(\.abacusTheme) private var theme
    private let model: OverviewViewModel
    private let onAddEntry: () -> Void

    public init(model: OverviewViewModel, onAddEntry: @escaping () -> Void) {
        self.model = model
        self.onAddEntry = onAddEntry
    }

    public var body: some View {
        Group {
            switch model.state {
            case .locked:
                EmptyStateView(title: "账本已锁定", message: "解锁后可查看总览", systemImage: "lock.fill")
            case .loading:
                LoadingStateView()
            case .empty:
                emptyContent
            case .error(let error):
                ErrorStateView(error: error) { Task { await model.load() } }
            case .content(let snapshot):
                content(snapshot)
            }
        }
        .task { await model.load() }
    }

    private var emptyContent: some View {
        ScrollView(.vertical) {
            VStack(alignment: .leading, spacing: theme.spacing.lg) {
                header(model.today)
                AbacusCard {
                    VStack(alignment: .leading, spacing: theme.spacing.sm) {
                        Text("还没有账目")
                            .font(theme.typography.sectionTitle)
                            .foregroundStyle(theme.primaryText)
                        Text("点击“记一笔”记录第一笔收支，预算与趋势会立即显示。")
                            .font(theme.typography.body)
                            .foregroundStyle(theme.secondaryText)
                        Button("记一笔", action: onAddEntry)
                            .buttonStyle(.borderedProminent)
                            .accessibilityIdentifier("overview.emptyAdd")
                    }
                }
            }
            .padding(theme.layout.pagePadding)
            .frame(maxWidth: theme.layout.contentMaxWidth, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .background(theme.background)
        .accessibilityIdentifier("overview.empty")
    }

    private func content(_ snapshot: OverviewSnapshot) -> some View {
        ScrollView(.vertical) {
            VStack(alignment: .leading, spacing: theme.spacing.lg) {
                header(snapshot.today)
                statCards(snapshot)
                adaptiveRow {
                    SectionCard("近 7 日支出", trailing: {
                        Text("合计 \(MoneyFormat.yuan(totalTrend(snapshot)))")
                            .font(theme.typography.caption)
                            .foregroundStyle(theme.secondaryText)
                    }) {
                        TrendBarChart(points: snapshot.last7Days)
                    }
                    SectionCard("进行中的预算", trailing: {
                        Text("\(snapshot.activeBudgets.count) 个")
                            .font(theme.typography.caption)
                            .foregroundStyle(theme.secondaryText)
                    }) {
                        budgetList(snapshot)
                    }
                }
                SectionCard("最近账目", trailing: {
                    Text("\(snapshot.recentTransactions.count) 条")
                        .font(theme.typography.caption)
                        .foregroundStyle(theme.secondaryText)
                }) {
                    recentList(snapshot)
                }
            }
            .padding(theme.layout.pagePadding)
            .frame(maxWidth: theme.layout.contentMaxWidth, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .background(theme.background)
        .accessibilityIdentifier("overview.content")
    }

    private func header(_ today: LocalDate) -> some View {
        HStack(alignment: .center) {
            VStack(alignment: .leading, spacing: theme.spacing.xxs) {
                Text(DateFormat.greeting(hour: model.greetingHour))
                    .font(theme.typography.pageTitle)
                    .foregroundStyle(theme.primaryText)
                Text(DateFormat.fullChinese(today))
                    .font(theme.typography.pageSubtitle)
                    .foregroundStyle(theme.secondaryText)
            }
            Spacer(minLength: theme.spacing.lg)
            Button(action: onAddEntry) {
                Label("记一笔", systemImage: "plus")
                    .font(theme.typography.cardTitle)
                    .padding(.horizontal, theme.spacing.sm)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
            .accessibilityIdentifier("overview.addEntry")
        }
    }

    private func statCards(_ snapshot: OverviewSnapshot) -> some View {
        LazyVGrid(
            columns: [GridItem(.adaptive(minimum: theme.layout.statCardMinWidth), spacing: theme.layout.cardSpacing)],
            alignment: .leading,
            spacing: theme.layout.cardSpacing
        ) {
            StatCard(
                title: "今日支出",
                value: MoneyFormat.yuan(snapshot.todayExpense),
                caption: "\(snapshot.todayExpenseCount) 笔",
                tint: theme.expense,
                identifier: "overview.todayExpense"
            )
            StatCard(
                title: "本月支出",
                value: MoneyFormat.yuan(snapshot.monthExpense),
                caption: "自然月",
                identifier: "overview.monthExpense"
            )
            StatCard(
                title: "储蓄",
                value: MoneyFormat.yuan(snapshot.savingsBalance),
                caption: "虚拟储蓄池",
                tint: theme.income,
                identifier: "overview.savings"
            )
        }
    }

    private func budgetList(_ snapshot: OverviewSnapshot) -> some View {
        VStack(alignment: .leading, spacing: theme.spacing.md) {
            if snapshot.activeBudgets.isEmpty {
                Text("暂无进行中的预算")
                    .font(theme.typography.body)
                    .foregroundStyle(theme.secondaryText)
            } else {
                ForEach(snapshot.activeBudgets) { budget in
                    BudgetRow(progress: budget)
                }
            }
        }
    }

    private func recentList(_ snapshot: OverviewSnapshot) -> some View {
        VStack(alignment: .leading, spacing: theme.spacing.sm) {
            if snapshot.recentTransactions.isEmpty {
                Text("暂无账目")
                    .font(theme.typography.body)
                    .foregroundStyle(theme.secondaryText)
            } else {
                ForEach(snapshot.recentTransactions) { entry in
                    RecentEntryRow(entry: entry)
                    if entry.id != snapshot.recentTransactions.last?.id {
                        Divider().overlay(theme.divider)
                    }
                }
            }
        }
    }

    private func totalTrend(_ snapshot: OverviewSnapshot) -> Money {
        (try? Money.sum(snapshot.last7Days.map(\.amount))) ?? .zero
    }

    /// Two columns when there is room, one column when the window is narrow.
    private func adaptiveRow<Content: View>(@ViewBuilder content: () -> Content) -> some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .top, spacing: theme.layout.cardSpacing) { content() }
            VStack(alignment: .leading, spacing: theme.layout.cardSpacing) { content() }
        }
    }
}

/// One budget line in the overview list.
struct BudgetRow: View {
    @Environment(\.abacusTheme) private var theme
    let progress: BudgetProgress

    var body: some View {
        VStack(alignment: .leading, spacing: theme.spacing.xs) {
            HStack(alignment: .firstTextBaseline) {
                Text(progress.name)
                    .font(theme.typography.cardTitle)
                    .foregroundStyle(theme.primaryText)
                Spacer(minLength: theme.spacing.sm)
                Text(progress.isOverBudget
                    ? "已超支 \(MoneyFormat.yuan(progress.overdraft))"
                    : "剩余 \(MoneyFormat.yuan(progress.remaining))")
                    .font(theme.typography.caption)
                    .foregroundStyle(progress.isOverBudget ? theme.expense : theme.secondaryText)
            }
            BudgetProgressBar(
                remaining: progress.remaining,
                issued: progress.issued,
                isOverBudget: progress.isOverBudget
            )
            Text("\(DateFormat.slashDate(progress.startDate)) — \(DateFormat.slashDate(progress.endDate))")
                .font(theme.typography.caption)
                .foregroundStyle(theme.tertiaryText)
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("budget.row.\(progress.budgetID)")
    }
}

/// One recent-entry line in the overview list.
struct RecentEntryRow: View {
    @Environment(\.abacusTheme) private var theme
    let entry: RecentTransaction

    private var title: String {
        if let note = entry.note, !note.isEmpty { return note }
        return entry.categoryName
    }

    private var subtitle: String {
        var parts = [entry.categoryName]
        if !entry.budgetNames.isEmpty {
            parts.append(entry.budgetNames.joined(separator: "、"))
        }
        return parts.joined(separator: " · ")
    }

    private var amountTint: Color {
        switch entry.type {
        case .expense: return theme.expense
        case .income, .refund: return theme.income
        }
    }

    var body: some View {
        HStack(spacing: theme.spacing.sm) {
            EntryTypeBadge(type: entry.type)
            VStack(alignment: .leading, spacing: theme.spacing.xxs) {
                Text(title)
                    .font(theme.typography.body)
                    .foregroundStyle(theme.primaryText)
                    .lineLimit(1)
                Text(subtitle)
                    .font(theme.typography.caption)
                    .foregroundStyle(theme.secondaryText)
                    .lineLimit(1)
            }
            Spacer(minLength: theme.spacing.sm)
            Text(MoneyFormat.ledger(entry.type, amount: entry.amount))
                .font(theme.typography.cardTitle)
                .foregroundStyle(amountTint)
        }
        .frame(minHeight: theme.layout.rowMinHeight)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(title)，\(subtitle)，\(MoneyFormat.ledger(entry.type, amount: entry.amount))")
        .accessibilityIdentifier("recent.entry.\(entry.id)")
    }
}
