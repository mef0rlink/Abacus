import Foundation

/// The stable main-window routes (requirements §4.1).
///
/// P3 ships overview / ledger / budgets / categories; savings, stats, trash and
/// settings stay out of scope until later phases.
public enum AppRoute: String, Sendable, Hashable, Codable, CaseIterable, Identifiable {
    case overview
    case ledger
    case budgets
    case categories
    case savings
    case statistics
    case recurring
    case trash
    case settings

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .overview: return "总览"
        case .ledger: return "账目流水"
        case .budgets: return "预算"
        case .categories: return "分类"
        case .savings: return "储蓄"
        case .statistics: return "统计"
        case .recurring: return "周期支出"
        case .trash: return "最近删除"
        case .settings: return "设置"
        }
    }

    public var systemImage: String {
        switch self {
        case .overview: return "square.grid.2x2"
        case .ledger: return "list.bullet.rectangle"
        case .budgets: return "chart.pie"
        case .categories: return "tag"
        case .savings: return "banknote"
        case .statistics: return "chart.bar.xaxis"
        case .recurring: return "calendar.badge.clock"
        case .trash: return "trash"
        case .settings: return "gearshape"
        }
    }
}
