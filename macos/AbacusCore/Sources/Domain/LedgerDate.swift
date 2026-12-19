import Foundation

/// Ledger time-zone and calendar constants.
///
/// The ledger time zone is fixed to Asia/Shanghai so that day/month attribution
/// never moves when the machine time zone changes (architecture §6).
public enum LedgerTimeZone {
    public static let identifier = "Asia/Shanghai"

    /// Asia/Shanghai. Falls back to a fixed +08:00 zone if the identifier is unavailable.
    public static var timeZone: TimeZone {
        TimeZone(identifier: identifier) ?? TimeZone(secondsFromGMT: 8 * 3600)!
    }

    /// Gregorian calendar pinned to the ledger time zone, Monday as first weekday.
    public static var calendar: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        calendar.locale = Locale(identifier: "zh-Hans")
        calendar.firstWeekday = 2 // Monday
        return calendar
    }
}

/// Failures raised by ``LocalDate`` arithmetic when a result cannot be represented
/// as a valid ledger date.
///
/// Date helpers fail **explicitly** instead of silently falling back to the Unix
/// epoch or the original date, because a silent fallback would move a transaction
/// into the wrong accounting period.
public enum LocalDateError: Error, Equatable, Sendable {
    /// The requested result is outside the supported ledger year range
    /// (``LocalDate/supportedYearRange``) or the Gregorian calendar cannot build it.
    case outOfSupportedRange(year: Int, month: Int, day: Int)
}

extension LocalDateError: CustomStringConvertible {
    public var description: String {
        switch self {
        case .outOfSupportedRange(let year, let month, let day):
            let monthText = month < 10 ? "0\(month)" : "\(month)"
            let dayText = day < 10 ? "0\(day)" : "\(day)"
            return "date \(year)-\(monthText)-\(dayText) is outside the supported ledger range"
        }
    }
}

/// A calendar date in the ledger time zone, with no time component.
///
/// `LocalDate` is restricted to the **supported ledger range**
/// (``supportedYearRange``, years `1...9999`), which the Gregorian calendar can
/// always represent. Because every instance is a real, representable date,
/// ``startOfDay`` cannot fail and never falls back to the epoch, and
/// ``adding(days:)`` throws ``LocalDateError`` when the result would leave the
/// range instead of silently returning the original date. `Codable` decoding
/// re-validates the components through ``init(year:month:day:)``, so a corrupt
/// payload cannot smuggle in an impossible date either.
public struct LocalDate: Sendable, Hashable, Comparable, Codable {
    /// The only years a `LocalDate` can hold. The Gregorian calendar in the ledger
    /// time zone represents every date in this range exactly.
    public static let supportedYearRange = 1...9999

    public let year: Int
    public let month: Int
    public let day: Int

    private enum CodingKeys: String, CodingKey {
        case year
        case month
        case day
    }

    private init(uncheckedYear year: Int, month: Int, day: Int) {
        self.year = year
        self.month = month
        self.day = day
    }

    /// Fails when the components do not form a real Gregorian date or the year is
    /// outside ``supportedYearRange``.
    public init?(year: Int, month: Int, day: Int) {
        guard Self.supportedYearRange.contains(year) else { return nil }
        let calendar = LedgerTimeZone.calendar
        var components = DateComponents()
        components.year = year
        components.month = month
        components.day = day
        guard let date = calendar.date(from: components) else { return nil }
        let resolved = calendar.dateComponents([.era, .year, .month, .day], from: date)
        guard resolved.era == 1,
              resolved.year == year,
              resolved.month == month,
              resolved.day == day
        else {
            return nil
        }
        self.init(uncheckedYear: year, month: month, day: day)
    }

    /// The ledger-local calendar date containing `date`, projected onto the fixed
    /// Asia/Shanghai ledger calendar.
    ///
    /// The ledger only stores real accounting instants inside
    /// ``supportedYearRange``. An instant outside it — a BCE date or a year past
    /// 9999, for example — throws
    /// ``LocalDateError/outOfSupportedRange(year:month:day:)`` instead of trapping
    /// in a `precondition` or silently coercing to the epoch. The ledger calendar
    /// is deliberately **not** injectable: day/month attribution must never move
    /// with a caller's `Calendar`.
    public init(date: Date) throws {
        let components = LedgerTimeZone.calendar.dateComponents([.era, .year, .month, .day], from: date)
        guard components.era == 1,
              let year = components.year,
              let month = components.month,
              let day = components.day,
              Self.supportedYearRange.contains(year),
              let validated = LocalDate(year: year, month: month, day: day)
        else {
            throw LocalDateError.outOfSupportedRange(
                year: components.year ?? 0,
                month: components.month ?? 0,
                day: components.day ?? 0
            )
        }
        self = validated
    }

    /// Decodes a stored ledger date and re-validates it, so a corrupt or hostile
    /// payload can never create an impossible `LocalDate` (e.g. `2026-02-30`) that
    /// would later make ``startOfDay`` crash on its force unwrap.
    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let year = try container.decode(Int.self, forKey: .year)
        let month = try container.decode(Int.self, forKey: .month)
        let day = try container.decode(Int.self, forKey: .day)
        guard let validated = LocalDate(year: year, month: month, day: day) else {
            throw DecodingError.dataCorruptedError(
                forKey: .day,
                in: container,
                debugDescription: "invalid ledger date \(year)-\(month)-\(day)"
            )
        }
        self = validated
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(year, forKey: .year)
        try container.encode(month, forKey: .month)
        try container.encode(day, forKey: .day)
    }

    public static func < (lhs: LocalDate, rhs: LocalDate) -> Bool {
        (lhs.year, lhs.month, lhs.day) < (rhs.year, rhs.month, rhs.day)
    }

    /// `YYYY-MM-DD`.
    public var iso8601: String {
        let monthText = month < 10 ? "0\(month)" : "\(month)"
        let dayText = day < 10 ? "0\(day)" : "\(day)"
        return "\(year)-\(monthText)-\(dayText)"
    }
}

// MARK: - P1 date helpers

extension LocalDate {
    /// Parses `YYYY-MM-DD`, rejecting impossible calendar dates (e.g. Feb 30) and
    /// years outside ``supportedYearRange``.
    public init?(iso8601: String) {
        let parts = iso8601.split(separator: "-", omittingEmptySubsequences: false)
        guard parts.count == 3,
              let year = Int(parts[0]),
              let month = Int(parts[1]),
              let day = Int(parts[2])
        else { return nil }
        self.init(year: year, month: month, day: day)
    }

    /// Midnight of this date in the ledger time zone.
    ///
    /// Guaranteed to succeed: the initializer only admits real, representable
    /// Gregorian dates, so there is no epoch fallback.
    public var startOfDay: Date {
        var components = DateComponents()
        components.year = year
        components.month = month
        components.day = day
        return LedgerTimeZone.calendar.date(from: components)!
    }

    /// This date shifted by `days`, or ``LocalDateError/outOfSupportedRange(year:month:day:)``
    /// when the result leaves ``supportedYearRange``.
    public func adding(days: Int) throws -> LocalDate {
        let calendar = LedgerTimeZone.calendar
        guard let date = calendar.date(byAdding: .day, value: days, to: startOfDay) else {
            throw LocalDateError.outOfSupportedRange(year: year, month: month, day: day)
        }
        let resolved = calendar.dateComponents([.era, .year, .month, .day], from: date)
        guard resolved.era == 1,
              let nextYear = resolved.year,
              let nextMonth = resolved.month,
              let nextDay = resolved.day,
              Self.supportedYearRange.contains(nextYear)
        else {
            throw LocalDateError.outOfSupportedRange(year: year, month: month, day: day)
        }
        return LocalDate(uncheckedYear: nextYear, month: nextMonth, day: nextDay)
    }

    public var nextDay: LocalDate {
        get throws { try adding(days: 1) }
    }

    public var previousDay: LocalDate {
        get throws { try adding(days: -1) }
    }

    /// Whole days from `other` to `self` (negative when `self` is earlier).
    ///
    /// Uses the proleptic Gregorian ordinal directly, so it is exact for every
    /// supported pair and never falls back to `0`.
    public func days(since other: LocalDate) -> Int {
        Self.gregorianDayNumber(year: year, month: month, day: day)
            - Self.gregorianDayNumber(year: other.year, month: other.month, day: other.day)
    }

    /// Days since the proleptic Gregorian epoch (1970-01-01) as an integer ordinal.
    /// Howard Hinnant's `days_from_civil`, valid for every supported year.
    private static func gregorianDayNumber(year: Int, month: Int, day: Int) -> Int {
        let adjustedYear = month <= 2 ? year - 1 : year
        let era = (adjustedYear >= 0 ? adjustedYear : adjustedYear - 399) / 400
        let yearOfEra = adjustedYear - era * 400
        let dayOfYear = (153 * (month + (month > 2 ? -3 : 9)) + 2) / 5 + day - 1
        let dayOfEra = yearOfEra * 365 + yearOfEra / 4 - yearOfEra / 100 + dayOfYear
        return era * 146_097 + dayOfEra - 719_468
    }

    /// Monday-based weekday index: Monday = 0 … Sunday = 6.
    public var mondayBasedWeekdayIndex: Int {
        // Gregorian weekday is Sunday = 1 … Saturday = 7.
        let weekday = LedgerTimeZone.calendar.component(.weekday, from: startOfDay)
        return (weekday + 5) % 7
    }

    /// The Monday that starts the week containing this date (周一首日).
    public var startOfWeek: LocalDate {
        get throws { try adding(days: -mondayBasedWeekdayIndex) }
    }

    public var startOfMonth: LocalDate {
        LocalDate(uncheckedYear: year, month: month, day: 1)
    }

    public var startOfNextMonth: LocalDate {
        get throws {
            if month == 12 {
                guard let next = LocalDate(year: year + 1, month: 1, day: 1) else {
                    throw LocalDateError.outOfSupportedRange(year: year, month: month, day: day)
                }
                return next
            }
            return LocalDate(uncheckedYear: year, month: month + 1, day: 1)
        }
    }

    public var endOfMonth: LocalDate {
        get throws { try startOfNextMonth.previousDay }
    }
}

/// An inclusive date interval: both `start` and `end` are part of the range.
///
/// Budget periods use inclusive endpoints (预算起止均含当天), while queries use the
/// half-open form `[start, end+1)` (architecture §6).
public struct LedgerDateRange: Sendable, Hashable, Codable {
    public let start: LocalDate
    public let end: LocalDate

    /// Fails when `start > end` so a malformed budget cannot exist.
    public init(start: LocalDate, end: LocalDate) throws {
        guard start <= end else {
            throw LedgerInvariantViolation.invalidDateRange(start: start, end: end)
        }
        self.start = start
        self.end = end
    }

    /// The exclusive upper bound (`end` 次日 0 时) used by statistics queries.
    public var halfOpenEnd: LocalDate {
        get throws { try end.nextDay }
    }

    /// 含端点判定：`start <= date <= end`.
    public func contains(_ date: LocalDate) -> Bool { start <= date && date <= end }

    /// 半开区间判定：`start <= date < end+1`.
    public func containsHalfOpen(_ date: LocalDate) throws -> Bool {
        guard date >= start else { return false }
        return date < (try halfOpenEnd)
    }

    /// Budget date ranges are allowed to overlap (requirements §7.1).
    public func overlaps(_ other: LedgerDateRange) -> Bool {
        start <= other.end && other.start <= end
    }
}

/// The three separate time facts required by architecture §6.
///
/// * `occurredAt` — the real instant the user reported;
/// * `accountingDate` — `occurredAt` projected onto the fixed Asia/Shanghai calendar;
/// * `recordedAt` — when the operation was actually written.
///
/// Keeping them apart is what makes back-dated entries stable across restarts and
/// machine time-zone changes.
public struct LedgerTimestamps: Sendable, Hashable, Codable {
    public let occurredAt: Date
    public let accountingDate: LocalDate
    public let recordedAt: Date

    public init(occurredAt: Date, recordedAt: Date) throws {
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
        self.accountingDate = try LocalDate(date: occurredAt)
    }

    /// Local date of the write itself (not the accounting date) in the fixed
    /// Asia/Shanghai ledger calendar.
    ///
    /// Throws when `recordedAt` is outside the supported ledger range.
    public var recordedDate: LocalDate {
        get throws { try LocalDate(date: recordedAt) }
    }
}

/// A source of "now" that can be frozen for deterministic tests and UI fixtures.
public protocol LedgerClock: Sendable {
    var now: Date { get }
}
/// A clock that always returns the same instant.
public struct FixedLedgerClock: LedgerClock {
    public let fixedNow: Date
    public init(fixedNow: Date) {
        self.fixedNow = fixedNow
    }

    public var now: Date { fixedNow }
}

/// The production clock: reads the wall clock on every access.
public struct SystemLedgerClock: LedgerClock {
    public init() {}
    public var now: Date { Date() }
}
