import Foundation

public enum RecurringCadence: String, Codable, Sendable, CaseIterable, Identifiable {
    case daily, weekly, monthly
    public var id: String { rawValue }
    public var title: String {
        switch self { case .daily: "每天"; case .weekly: "每周"; case .monthly: "每月" }
    }
}

public enum RecurringPostingMode: String, Codable, Sendable, CaseIterable, Identifiable {
    case confirmation, automatic
    public var id: String { rawValue }
    public var title: String { self == .automatic ? "自动入账" : "提醒后确认" }
}

/// Existing templates retain confirmation mode; automatic mode is an explicit opt-in.
public struct RecurringTemplate: Codable, Sendable, Identifiable, Equatable {
    public let id: String
    public var name: String
    public var amount: Money
    public var cadence: RecurringCadence
    public var startDate: LocalDate
    public var categoryID: String?
    public var categoryName: String?
    public var budgetIDs: [String]
    public var note: String
    public var enabled: Bool
    public var postingMode: RecurringPostingMode

    public init(id: String = UUID().uuidString, name: String, amount: Money, cadence: RecurringCadence,
                startDate: LocalDate, categoryID: String? = nil, categoryName: String? = nil,
                budgetIDs: [String] = [], note: String = "", enabled: Bool = true,
                postingMode: RecurringPostingMode = .confirmation) {
        self.id = id; self.name = name; self.amount = amount; self.cadence = cadence
        self.startDate = startDate; self.categoryID = categoryID; self.categoryName = categoryName
        self.budgetIDs = budgetIDs; self.note = note; self.enabled = enabled
        self.postingMode = postingMode
    }

    private enum CodingKeys: String, CodingKey {
        case id, name, amount, cadence, startDate, categoryID, categoryName, budgetIDs, note, enabled, postingMode
    }

    public init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        id = try values.decode(String.self, forKey: .id)
        name = try values.decode(String.self, forKey: .name)
        amount = try values.decode(Money.self, forKey: .amount)
        cadence = try values.decode(RecurringCadence.self, forKey: .cadence)
        startDate = try values.decode(LocalDate.self, forKey: .startDate)
        categoryID = try values.decodeIfPresent(String.self, forKey: .categoryID)
        categoryName = try values.decodeIfPresent(String.self, forKey: .categoryName)
        budgetIDs = try values.decode([String].self, forKey: .budgetIDs)
        note = try values.decode(String.self, forKey: .note)
        enabled = try values.decode(Bool.self, forKey: .enabled)
        postingMode = try values.decodeIfPresent(RecurringPostingMode.self, forKey: .postingMode) ?? .confirmation
    }

    public func draft(on date: LocalDate) -> QuickEntryDraft {
        QuickEntryDraft(kind: .expense, amountText: amount.decimalString, occurredAt: date.startOfDay,
                        categoryID: categoryID, categoryName: categoryName, budgetIDs: budgetIDs, note: note)
    }

    public func next(after date: LocalDate) throws -> LocalDate {
        let calendar = LedgerTimeZone.calendar
        let base = date.startOfDay
        switch cadence {
        case .daily: return try LocalDate(date: calendar.date(byAdding: .day, value: 1, to: base)!)
        case .weekly: return try LocalDate(date: calendar.date(byAdding: .day, value: 7, to: base)!)
        case .monthly:
            let nextMonth = calendar.date(byAdding: .month, value: 1, to: calendar.date(from: DateComponents(year: date.year, month: date.month, day: 1))!)!
            let lastDay = calendar.range(of: .day, in: .month, for: nextMonth)!.count
            var parts = calendar.dateComponents([.year, .month], from: nextMonth)
            parts.day = min(startDate.day, lastDay)
            return try LocalDate(date: calendar.date(from: parts)!)
        }
    }

    /// Fast-forward without replaying years of daily reminders.
    public func firstOccurrence(onOrAfter date: LocalDate) throws -> LocalDate {
        guard date > startDate else { return startDate }
        switch cadence {
        case .daily: return date
        case .weekly:
            let days = LedgerTimeZone.calendar.dateComponents([.day], from: startDate.startOfDay, to: date.startOfDay).day!
            return try startDate.adding(days: ((days + 6) / 7) * 7)
        case .monthly:
            let calendar = LedgerTimeZone.calendar
            let lastDay = calendar.range(of: .day, in: .month, for: date.startOfDay)!.count
            let candidate = LocalDate(year: date.year, month: date.month, day: min(startDate.day, lastDay))!
            return candidate >= date ? candidate : try next(after: candidate)
        }
    }
}

public struct RecurringOccurrence: Sendable, Equatable, Identifiable {
    public let id: String
    public let ruleID: String
    public let ruleName: String
    public let dueDate: LocalDate
    public let confirmedTransactionID: String?

    public init(id: String, ruleID: String, ruleName: String, dueDate: LocalDate, confirmedTransactionID: String? = nil) {
        self.id = id; self.ruleID = ruleID; self.ruleName = ruleName; self.dueDate = dueDate
        self.confirmedTransactionID = confirmedTransactionID
    }
}

public protocol RecurringManaging: Sendable {
    func rules() async throws -> [RecurringTemplate]
    func rulesIncludingPaused() async throws -> [RecurringTemplate]
    func save(_ rule: RecurringTemplate, now: Date) async throws
    func delete(ruleID: String) async throws
    func materialize(now: Date) async throws -> [RecurringOccurrence]
    func pending() async throws -> [RecurringOccurrence]
    func draft(ruleID: String, on date: LocalDate) async throws -> QuickEntryDraft?
    func confirm(ruleID: String, on date: LocalDate, transactionID: String) async throws
    func confirmedOccurrenceIDs() async throws -> Set<String>
    func processDue(now: Date) async throws -> RecurringProcessingResult
}

public extension RecurringManaging {
    func save(_ rule: RecurringTemplate) async throws { try await save(rule, now: Date()) }
}

public struct RecurringProcessingResult: Sendable, Equatable {
    public var transactionIDs: [String] = []
    public var failures: [String: String] = [:]
    public init() {}
}

public enum LocalReminderKind: String, Sendable, Equatable { case daily, emptyDay, recurring }

public struct LocalReminderRequest: Sendable, Equatable, Identifiable {
    public let id: String
    public let kind: LocalReminderKind
    public let fireAt: Date
    public let ruleID: String?
    public let dueDate: LocalDate
    public var repeats: Bool { kind == .daily }
    public init(id: String, kind: LocalReminderKind, fireAt: Date, ruleID: String?, dueDate: LocalDate) {
        self.id = id; self.kind = kind; self.fireAt = fireAt; self.ruleID = ruleID; self.dueDate = dueDate
    }
}

/// A bounded local schedule. Regenerate after writes (including deletion to zero)
/// and on unlock. No background callback needs to decrypt a locked ledger.
public enum LocalReminderPlanner {
    public static let prefix = "abacus.p7."
    public static let windowDays = 30

    public static func requests(settings: SecuritySettings, recordedDates: Set<LocalDate>,
                                rules: [RecurringTemplate], confirmedIDs: Set<String> = [],
                                now: Date) throws -> [LocalReminderRequest] {
        guard (0..<24).contains(settings.reminderHour), (0..<60).contains(settings.reminderMinute) else {
            throw LocalReminderPlanError.invalidTime
        }
        let today = try LocalDate(date: now)
        let horizon = try today.adding(days: windowDays)
        let minuteOffset = settings.reminderHour * 60 + settings.reminderMinute
        func fire(_ day: LocalDate) -> Date {
            LedgerTimeZone.calendar.date(byAdding: .minute, value: minuteOffset, to: day.startOfDay)!
        }
        var result: [LocalReminderRequest] = []
        if settings.dailyReminderEnabled {
            let due = fire(today) > now ? today : try today.adding(days: 1)
            result.append(LocalReminderRequest(id: prefix + "daily", kind: .daily, fireAt: fire(due), ruleID: nil, dueDate: due))
        }
        if settings.emptyDayReminderEnabled {
            for offset in 0..<windowDays {
                let day = try today.adding(days: offset)
                if !recordedDates.contains(day), fire(day) > now {
                    result.append(LocalReminderRequest(id: prefix + "empty." + day.iso8601, kind: .emptyDay,
                                                       fireAt: fire(day), ruleID: nil, dueDate: day))
                }
            }
        }
        for rule in rules.filter(\.enabled) {
            var due = try rule.firstOccurrence(onOrAfter: today)
            while due < horizon {
                let occurrenceID = "recurring-\(rule.id)-\(due.iso8601)"
                if fire(due) > now, !confirmedIDs.contains(occurrenceID) {
                    result.append(LocalReminderRequest(id: prefix + occurrenceID, kind: .recurring,
                                                       fireAt: fire(due), ruleID: rule.id, dueDate: due))
                }
                due = try rule.next(after: due)
            }
        }
        // macOS has a finite pending-notification budget. Keep the earliest
        // one-shot dates; the next app run replenishes the rolling window.
        return Array(result.sorted { ($0.fireAt, $0.id) < ($1.fireAt, $1.id) }.prefix(64))
    }
}

public enum LocalReminderPlanError: Error, Sendable { case invalidTime }
