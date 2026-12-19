import Foundation

/// Well-known fund-pool identifiers shared by the Application layer and the SQL
/// adapter.
///
/// The savings and unallocated pools are singletons; a budget owns exactly one
/// pool. Keeping the naming in one place means the pure quick-entry draft can
/// resolve an income split to a pool without importing SQL (architecture §4).
public enum LedgerPoolIDs {
    /// The single virtual savings pool.
    public static let savings = "pool-savings"
    /// The single unallocated-income pool.
    public static let unallocated = "pool-unallocated"

    /// The dedicated pool of a budget (`budgets` 1:1 `pools`).
    public static func budgetPool(_ budgetID: String) -> String {
        "pool-budget-\(budgetID)"
    }
}

/// One preset category from architecture §13 (requirements §5.4).
public struct PresetCategory: Sendable, Hashable, Codable, Identifiable {
    public let id: String
    public let name: String
    public let icon: String
    /// Canonical display order (餐饮 first … 其他 last).
    public let order: Int

    public init(id: String, name: String, icon: String, order: Int) {
        self.id = id
        self.name = name
        self.icon = icon
        self.order = order
    }
}

/// The ten preset categories, in the frozen order and with the recommended SF
/// Symbol mapping (architecture §13).
///
/// The IDs are stable so the first-run seeding is idempotent and the category
/// list can be ordered without trusting the user's sort order.
public enum LedgerPresetCategories {
    public static let all: [PresetCategory] = [
        PresetCategory(id: "cat-preset-food", name: "餐饮", icon: "fork.knife", order: 0),
        PresetCategory(id: "cat-preset-transport", name: "交通", icon: "tram.fill", order: 1),
        PresetCategory(id: "cat-preset-shopping", name: "购物", icon: "bag.fill", order: 2),
        PresetCategory(id: "cat-preset-housing", name: "住房", icon: "house.fill", order: 3),
        PresetCategory(id: "cat-preset-entertainment", name: "娱乐", icon: "gamecontroller.fill", order: 4),
        PresetCategory(id: "cat-preset-medical", name: "医疗", icon: "cross.case.fill", order: 5),
        PresetCategory(id: "cat-preset-education", name: "教育", icon: "book.fill", order: 6),
        PresetCategory(id: "cat-preset-travel", name: "旅行", icon: "airplane", order: 7),
        PresetCategory(id: "cat-preset-subscription", name: "订阅", icon: "arrow.triangle.2.circlepath", order: 8),
        PresetCategory(id: "cat-preset-other", name: "其他", icon: "ellipsis.circle", order: 9),
    ]

    private static let orderByID: [String: Int] = {
        Dictionary(uniqueKeysWithValues: all.map { ($0.id, $0.order) })
    }()

    /// Sort rank of a category id: preset order first, then unknown ids keep a
    /// name-based order at the end.
    public static func rank(of id: String) -> Int {
        orderByID[id] ?? Int.max
    }
}
