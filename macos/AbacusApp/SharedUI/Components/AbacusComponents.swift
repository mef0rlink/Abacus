import AbacusCore
import SwiftUI

/// Shared budget selection feedback for entry and history-edit forms.
public struct BudgetSelectionButton: View {
    @Environment(\.abacusTheme) private var theme
    private let name: String
    private let selected: Bool
    private let onToggle: () -> Void

    public init(name: String, selected: Bool, onToggle: @escaping () -> Void) {
        self.name = name; self.selected = selected; self.onToggle = onToggle
    }

    public var body: some View {
        Button(action: onToggle) {
            HStack(spacing: theme.spacing.sm) {
                Image(systemName: selected ? "checkmark.square.fill" : "square")
                    .font(.system(size: 18, weight: .semibold))
                    .foregroundStyle(selected ? theme.accent : theme.secondaryText)
                    .frame(width: 18)
                Text(name)
                    .font(theme.typography.body)
                    .foregroundStyle(theme.primaryText)
                    .fixedSize(horizontal: false, vertical: true)
                Text(selected ? "已关联" : "未关联")
                    .font(theme.typography.caption)
                    .foregroundStyle(selected ? theme.accent : theme.secondaryText)
                    .fixedSize()
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, theme.spacing.md)
            .padding(.vertical, theme.spacing.sm)
            .frame(minHeight: 36)
            .background(selected ? theme.accent.opacity(0.16) : theme.elevatedSurface,
                        in: RoundedRectangle(cornerRadius: theme.radius.sm))
            .overlay {
                RoundedRectangle(cornerRadius: theme.radius.sm)
                    .strokeBorder(selected ? theme.accent : theme.divider, lineWidth: selected ? 2 : 1)
            }
            .contentShape(RoundedRectangle(cornerRadius: theme.radius.sm))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(name)
        .accessibilityValue(selected ? "已关联" : "未关联")
        .accessibilityHint(selected ? "点击取消关联" : "点击关联此预算")
        .accessibilityAddTraits(.isButton)
        .help(selected ? "已关联，再次点击取消" : "点击关联此预算")
    }
}

/// A surface card honoring the active theme's radius, padding and shadow.
public struct AbacusCard<Content: View>: View {
    @Environment(\.abacusTheme) private var theme
    private let padding: CGFloat?
    private let content: Content

    public init(padding: CGFloat? = nil, @ViewBuilder content: () -> Content) {
        self.padding = padding
        self.content = content()
    }

    public var body: some View {
        content
            .padding(padding ?? theme.layout.cardPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                theme.surface,
                in: RoundedRectangle(cornerRadius: theme.radius.lg, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: theme.radius.lg, style: .continuous)
                    .strokeBorder(theme.divider.opacity(0.45), lineWidth: 1)
            )
            .shadow(color: .black.opacity(theme.shadow.opacity), radius: theme.shadow.radius, y: theme.shadow.y)
    }
}

/// A titled card with an optional trailing accessory.
public struct SectionCard<Content: View, Trailing: View>: View {
    @Environment(\.abacusTheme) private var theme
    private let title: String
    private let trailing: Trailing
    private let content: Content

    public init(
        _ title: String,
        @ViewBuilder trailing: () -> Trailing,
        @ViewBuilder content: () -> Content
    ) {
        self.title = title
        self.trailing = trailing()
        self.content = content()
    }

    public var body: some View {
        AbacusCard {
            VStack(alignment: .leading, spacing: theme.spacing.md) {
                HStack(alignment: .firstTextBaseline) {
                    Text(title)
                        .font(theme.typography.sectionTitle)
                        .foregroundStyle(theme.primaryText)
                    Spacer(minLength: theme.spacing.sm)
                    trailing
                }
                content
            }
        }
    }
}

extension SectionCard where Trailing == EmptyView {
    public init(_ title: String, @ViewBuilder content: () -> Content) {
        self.init(title, trailing: { EmptyView() }, content: content)
    }
}

/// A top overview metric card.
public struct StatCard: View {
    @Environment(\.abacusTheme) private var theme
    @Environment(\.abacusMotion) private var motion
    private let title: String
    private let value: String
    private let caption: String?
    private let tint: Color?
    private let identifier: String?

    public init(
        title: String,
        value: String,
        caption: String? = nil,
        tint: Color? = nil,
        identifier: String? = nil
    ) {
        self.title = title
        self.value = value
        self.caption = caption
        self.tint = tint
        self.identifier = identifier
    }

    public var body: some View {
        AbacusCard {
            VStack(alignment: .leading, spacing: theme.spacing.sm) {
                Text(title)
                    .font(theme.typography.caption)
                    .foregroundStyle(theme.secondaryText)
                Text(value)
                    .contentTransition(motion.reduceMotion ? .identity : .numericText())
                    .font(theme.typography.amountLarge)
                    .foregroundStyle(tint ?? theme.primaryText)
                    .lineLimit(1)
                    .minimumScaleFactor(0.6)
                if let caption {
                    Text(caption)
                        .font(theme.typography.caption)
                        .foregroundStyle(theme.tertiaryText)
                }
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(title) \(value)")
        .modifier(OptionalIdentifier(identifier: identifier))
        .animation(motion.updateAnimation, value: value)
    }
}

/// A budget progress bar. Geometry ratio is display-only; money stays integer.
public struct BudgetProgressBar: View {
    @Environment(\.abacusTheme) private var theme
    @Environment(\.abacusMotion) private var motion
    private let remaining: Money
    private let issued: Money
    private let isOverBudget: Bool

    public init(remaining: Money, issued: Money, isOverBudget: Bool) {
        self.remaining = remaining
        self.issued = issued
        self.isOverBudget = isOverBudget
    }

    private var fraction: CGFloat {
        guard issued.isPositive, remaining.isPositive else { return isOverBudget ? 1 : 0 }
        let ratio = Double(remaining.cents) / Double(issued.cents)
        return CGFloat(min(max(ratio, 0), 1))
    }

    public var body: some View {
        GeometryReader { geometry in
            ZStack(alignment: .leading) {
                Capsule().fill(theme.divider.opacity(0.4))
                Capsule()
                    .fill(isOverBudget ? theme.expense : theme.accent)
                    .frame(width: geometry.size.width * fraction)
            }
        }
        .frame(height: theme.layout.progressBarHeight)
        .accessibilityHidden(true)
        .animation(motion.updateAnimation, value: fraction)
    }
}

/// A compact 7-day expense bar chart, drawn natively so it stays deterministic.
public struct TrendBarChart: View {
    @Environment(\.abacusTheme) private var theme
    @Environment(\.abacusMotion) private var motion
    private let points: [DailyExpense]

    public init(points: [DailyExpense]) {
        self.points = points
    }

    private var maximumCents: Int64 {
        max(points.map(\.amount.cents).max() ?? 0, 1)
    }

    public var body: some View {
        HStack(alignment: .bottom, spacing: theme.spacing.sm) {
            ForEach(points) { point in
                VStack(spacing: theme.spacing.xs) {
                    RoundedRectangle(cornerRadius: theme.radius.sm, style: .continuous)
                        .fill(barColor(for: point))
                        .frame(height: barHeight(for: point))
                    Text(shortLabel(point.date))
                        .font(.system(size: 10))
                        .foregroundStyle(isToday(point.date) ? theme.accent : theme.tertiaryText)
                }
                .frame(maxWidth: .infinity)
            }
        }
        .frame(height: theme.layout.chartHeight, alignment: .bottom)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilitySummary)
        .animation(motion.updateAnimation, value: points.map(\.amount))
        .onAppear { UIDiagnostics.chart(points: points.count) }
    }

    private func barHeight(for point: DailyExpense) -> CGFloat {
        guard point.amount.isPositive else { return 4 }
        let ratio = Double(point.amount.cents) / Double(maximumCents)
        return max(6, theme.layout.chartHeight * 0.72 * CGFloat(ratio))
    }

    private func barColor(for point: DailyExpense) -> Color {
        isToday(point.date) ? theme.accent : theme.chartSeries.first ?? theme.accent
    }

    private func isToday(_ date: LocalDate) -> Bool {
        date == points.last?.date
    }

    private func shortLabel(_ date: LocalDate) -> String {
        if isToday(date) { return "今天" }
        let weekdays = ["一", "二", "三", "四", "五", "六", "日"]
        return "周\(weekdays[date.mondayBasedWeekdayIndex])"
    }

    private var accessibilitySummary: String {
        let total = (try? Money.sum(points.map(\.amount))) ?? .zero
        return "近 7 日支出合计 \(MoneyFormat.yuan(total))"
    }
}

/// A colored icon badge identifying an entry kind.
public struct EntryTypeBadge: View {
    @Environment(\.abacusTheme) private var theme
    private let type: TransactionType

    public init(type: TransactionType) {
        self.type = type
    }

    private var symbol: String {
        switch type {
        case .expense: return "arrow.up.right"
        case .income: return "arrow.down.left"
        case .refund: return "arrow.uturn.backward"
        }
    }

    private var tint: Color {
        switch type {
        case .expense: return theme.expense
        case .income: return theme.income
        case .refund: return theme.accent
        }
    }

    public var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 12, weight: .semibold))
            .foregroundStyle(tint)
            .frame(width: 28, height: 28)
            .background(tint.opacity(0.14), in: Circle())
            .accessibilityHidden(true)
    }
}

/// Applies an accessibility identifier only when one is supplied.
private struct OptionalIdentifier: ViewModifier {
    let identifier: String?

    func body(content: Content) -> some View {
        if let identifier {
            content.accessibilityIdentifier(identifier)
        } else {
            content
        }
    }
}

/// zh-Hans date helpers for headings and rows, all in the fixed ledger calendar.
public enum DateFormat {
    public static func fullChinese(_ date: LocalDate) -> String {
        "\(date.year) 年 \(date.month) 月 \(date.day) 日 · 星期\(weekdayName(date))"
    }

    public static func slashDate(_ date: LocalDate) -> String {
        "\(date.year)/\(date.month)/\(date.day)"
    }

    public static func compact(_ date: LocalDate) -> String {
        "\(date.month) 月 \(date.day) 日"
    }

    public static func weekdayName(_ date: LocalDate) -> String {
        let names = ["一", "二", "三", "四", "五", "六", "日"]
        return names[date.mondayBasedWeekdayIndex]
    }

    /// Time-of-day greeting used by the overview header.
    public static func greeting(hour: Int) -> String {
        switch hour {
        case 5..<12: return "上午好"
        case 12..<18: return "下午好"
        default: return "晚上好"
        }
    }
}
