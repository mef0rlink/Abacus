import Foundation

/// Fixed window sizes used by the deterministic UI/structure fixture
/// (architecture §14, requirements §14.2).
public struct WindowSize: Sendable, Hashable, Codable {
    public let width: Int
    public let height: Int

    public init(width: Int, height: Int) {
        self.width = width
        self.height = height
    }
}

/// One deterministic demo ledger entry. Demo data is not fixed product content
/// (docs/ui-reference/README.md).
public struct DemoTransaction: Sendable, Hashable, Codable {
    public enum Kind: String, Sendable, Codable, CaseIterable {
        case expense
        case income
        case refund
    }

    public let id: String
    public let kind: Kind
    public let amountCents: Int64
    /// RFC3339 timestamp with the explicit `+08:00` ledger offset.
    public let occurredAt: String
    public let category: String?
    public let note: String?

    public init(id: String, kind: Kind, amountCents: Int64, occurredAt: String, category: String?, note: String?) {
        self.id = id
        self.kind = kind
        self.amountCents = amountCents
        self.occurredAt = occurredAt
        self.category = category
        self.note = note
    }
}

/// One deterministic demo budget.
public struct DemoBudget: Sendable, Hashable, Codable {
    public let id: String
    public let name: String
    public let amountCents: Int64
    /// `YYYY-MM-DD`, inclusive start.
    public let startDate: String
    /// `YYYY-MM-DD`, inclusive end.
    public let endDate: String

    public init(id: String, name: String, amountCents: Int64, startDate: String, endDate: String) {
        self.id = id
        self.name = name
        self.amountCents = amountCents
        self.startDate = startDate
        self.endDate = endDate
    }
}

/// The complete deterministic fixture document. Its canonical on-disk form lives
/// at `Fixtures/p0-fixture.json` and is asserted equal by
/// `AbacusCoreTests/FixtureContractTests`.
public struct FixtureDocument: Sendable, Hashable, Codable {
    public let schemaVersion: Int
    public let fixedClock: String
    public let timeZone: String
    public let locale: String
    public let currency: String
    public let windowSizes: [WindowSize]
    public let transactions: [DemoTransaction]
    public let budgets: [DemoBudget]

    public init(
        schemaVersion: Int,
        fixedClock: String,
        timeZone: String,
        locale: String,
        currency: String,
        windowSizes: [WindowSize],
        transactions: [DemoTransaction],
        budgets: [DemoBudget]
    ) {
        self.schemaVersion = schemaVersion
        self.fixedClock = fixedClock
        self.timeZone = timeZone
        self.locale = locale
        self.currency = currency
        self.windowSizes = windowSizes
        self.transactions = transactions
        self.budgets = budgets
    }
}

/// Canonical P0 deterministic fixture contract.
///
/// Frozen dimensions: fixed clock, Asia/Shanghai, zh-Hans, CNY, fixed demo data,
/// and the three structural window sizes.
public enum FixtureContract {
    public static let schemaVersion = 1
    public static let fixedClockISO8601 = "2026-09-22T12:00:00+08:00"
    public static let timeZoneIdentifier = "Asia/Shanghai"
    public static let localeIdentifier = "zh-Hans"
    public static let currencyCode = "CNY"

    public static let windowSizes: [WindowSize] = [
        WindowSize(width: 1440, height: 900),
        WindowSize(width: 1280, height: 800),
        WindowSize(width: 1024, height: 700),
    ]

    public static let transactions: [DemoTransaction] = [
        DemoTransaction(
            id: "txn-demo-0001",
            kind: .expense,
            amountCents: 3_800,
            occurredAt: "2026-09-22T12:30:00+08:00",
            category: "餐饮",
            note: "工作日午餐"
        ),
        DemoTransaction(
            id: "txn-demo-0002",
            kind: .expense,
            amountCents: 12_000,
            occurredAt: "2026-09-21T09:15:00+08:00",
            category: "交通",
            note: "地铁月票"
        ),
        DemoTransaction(
            id: "txn-demo-0003",
            kind: .income,
            amountCents: 1_000_000,
            occurredAt: "2026-09-01T10:00:00+08:00",
            category: nil,
            note: "九月工资"
        ),
        DemoTransaction(
            id: "txn-demo-0004",
            kind: .refund,
            amountCents: 1_000,
            occurredAt: "2026-09-15T14:00:00+08:00",
            category: "购物",
            note: "退货"
        ),
    ]

    public static let budgets: [DemoBudget] = [
        DemoBudget(
            id: "budget-demo-0001",
            name: "长期日常预算",
            amountCents: 800_000,
            startDate: "2026-08-27",
            endDate: "2027-01-08"
        ),
        DemoBudget(
            id: "budget-demo-0002",
            name: "餐饮预算",
            amountCents: 300_000,
            startDate: "2026-09-01",
            endDate: "2026-09-30"
        ),
    ]

    public static let document = FixtureDocument(
        schemaVersion: schemaVersion,
        fixedClock: fixedClockISO8601,
        timeZone: timeZoneIdentifier,
        locale: localeIdentifier,
        currency: currencyCode,
        windowSizes: windowSizes,
        transactions: transactions,
        budgets: budgets
    )

    /// Parses ``fixedClockISO8601``. Returns `nil` only if the frozen constant is
    /// malformed, which the fixture tests guard against.
    public static var fixedNow: Date? {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime]
        return formatter.date(from: fixedClockISO8601)
    }
}
