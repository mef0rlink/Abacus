import Foundation
import Testing

@testable import AbacusCore

@Suite("P1 日期语义与统计口径")
struct P1DateTests {
    @Test("账本时区固定为 Asia/Shanghai")
    func ledgerTimeZoneIsFixed() {
        #expect(LedgerTimeZone.identifier == "Asia/Shanghai")
        #expect(LedgerTimeZone.timeZone.identifier == "Asia/Shanghai")
        #expect(LedgerTimeZone.calendar.firstWeekday == 2) // Monday
    }

    @Test("ISO 日期解析拒绝不存在的日期")
    func iso8601Parsing() {
        #expect(LocalDate(iso8601: "2026-09-22") == P1.date(2026, 9, 22))
        #expect(LocalDate(iso8601: "2024-02-29") == P1.date(2024, 2, 29)) // leap
        #expect(LocalDate(iso8601: "2023-02-29") == nil)
        #expect(LocalDate(iso8601: "2100-02-29") == nil) // century non-leap
        #expect(LocalDate(iso8601: "2026-13-01") == nil)
        #expect(LocalDate(iso8601: "2026-09-31") == nil)
        #expect(LocalDate(iso8601: "2026-9-22") == P1.date(2026, 9, 22))
        #expect(LocalDate(iso8601: "nope") == nil)
    }

    @Test("跨月、闰日与月末加减")
    func dateArithmeticAcrossBoundaries() throws {
        #expect(try P1.date(2026, 1, 31).nextDay == P1.date(2026, 2, 1))
        #expect(try P1.date(2024, 2, 28).nextDay == P1.date(2024, 2, 29))
        #expect(try P1.date(2024, 2, 29).nextDay == P1.date(2024, 3, 1))
        #expect(try P1.date(2024, 3, 1).previousDay == P1.date(2024, 2, 29))
        #expect(try P1.date(2026, 12, 31).nextDay == P1.date(2027, 1, 1))
        #expect(P1.date(2024, 3, 1).days(since: P1.date(2024, 2, 28)) == 2)
    }

    @Test("周以周一首日")
    func weekStartsOnMonday() throws {
        let monday = P1.date(2026, 9, 7)
        let sunday = P1.date(2026, 9, 13)
        #expect(monday.mondayBasedWeekdayIndex == 0)
        #expect(try monday.startOfWeek == monday)
        #expect(sunday.mondayBasedWeekdayIndex == 6)
        #expect(try sunday.startOfWeek == monday)
        #expect(try monday.adding(days: 6) == sunday)
    }

    @Test("自然月起止")
    func monthBounds() throws {
        #expect(P1.date(2026, 9, 22).startOfMonth == P1.date(2026, 9, 1))
        #expect(try P1.date(2026, 9, 22).endOfMonth == P1.date(2026, 9, 30))
        #expect(try P1.date(2024, 2, 10).endOfMonth == P1.date(2024, 2, 29))
        #expect(try P1.date(2026, 12, 5).startOfNextMonth == P1.date(2027, 1, 1))
    }

    @Test("日期算术越界明确抛错，不回退 epoch 或原日期")
    func dateArithmeticFailsExplicitly() throws {
        // Only years 1...9999 are representable ledger dates.
        #expect(LocalDate(year: 0, month: 1, day: 1) == nil)
        #expect(LocalDate(year: 10_000, month: 1, day: 1) == nil)
        #expect(LocalDate(iso8601: "10000-01-01") == nil)

        let last = P1.date(9999, 12, 31)
        #expect(throws: LocalDateError.outOfSupportedRange(year: 9999, month: 12, day: 31)) {
            _ = try last.adding(days: 1)
        }
        #expect(throws: LocalDateError.outOfSupportedRange(year: 9999, month: 12, day: 31)) {
            _ = try last.startOfNextMonth
        }

        let first = P1.date(1, 1, 1)
        #expect(throws: LocalDateError.outOfSupportedRange(year: 1, month: 1, day: 1)) {
            _ = try first.adding(days: -1)
        }

        // startOfDay is the real local midnight, never the Unix-epoch fallback.
        let day = P1.date(2026, 9, 22)
        #expect(day.startOfDay != Date(timeIntervalSince1970: 0))
        #expect(try LocalDate(date: day.startOfDay) == day)
        #expect(day.startOfDay == P1.instant(on: day, hour: 0))

        // days(since:) is exact and never falls back to 0.
        #expect(day.days(since: day) == 0)
        #expect(P1.date(2026, 9, 23).days(since: day) == 1)
    }

    @Test("预算范围含端点，查询用半开区间")
    func inclusiveVsHalfOpen() throws {
        let range = try P1.range(P1.date(2026, 8, 1), P1.date(2026, 8, 31))
        #expect(range.contains(P1.date(2026, 8, 1)))
        #expect(range.contains(P1.date(2026, 8, 31)))
        #expect(!range.contains(P1.date(2026, 9, 1)))
        #expect(try range.halfOpenEnd == P1.date(2026, 9, 1))
        #expect(try range.containsHalfOpen(P1.date(2026, 8, 31)))
        #expect(try range.containsHalfOpen(P1.date(2026, 9, 1)) == false)
    }

    @Test("重叠预算日期范围允许重叠")
    func overlappingRanges() throws {
        let a = try P1.range(P1.date(2026, 8, 27), P1.date(2027, 1, 8))
        let b = try P1.range(P1.date(2026, 9, 1), P1.date(2026, 9, 30))
        let c = try P1.range(P1.date(2027, 1, 9), P1.date(2027, 2, 1))
        #expect(a.overlaps(b))
        #expect(b.overlaps(a))
        #expect(!a.overlaps(c))
    }

    @Test("起止倒置抛出 invalidDateRange")
    func invalidRangeThrows() {
        #expect(throws: LedgerInvariantViolation.invalidDateRange(
            start: P1.date(2026, 9, 2),
            end: P1.date(2026, 9, 1)
        )) {
            _ = try P1.range(P1.date(2026, 9, 2), P1.date(2026, 9, 1))
        }
    }

    @Test("occurredAt 按固定账本时区投影 accountingDate")
    func accountingDateUsesLedgerTimeZone() throws {
        var utc = Calendar(identifier: .gregorian)
        utc.timeZone = TimeZone(identifier: "UTC")!
        // 2026-08-31 17:00 UTC is 2026-09-01 01:00 in Asia/Shanghai.
        let occurred = utc.date(from: DateComponents(year: 2026, month: 8, day: 31, hour: 17))!
        let recorded = utc.date(from: DateComponents(year: 2026, month: 9, day: 2, hour: 2))!

        let timestamps = try LedgerTimestamps(occurredAt: occurred, recordedAt: recorded)
        #expect(timestamps.accountingDate == P1.date(2026, 9, 1))
        #expect(try timestamps.recordedDate == P1.date(2026, 9, 2))
    }

    @Test("Date 转 LocalDate 对越界输入抛类型化错误而非 trap")
    func dateConversionFailsExplicitly() throws {
        // A normal ledger instant projects cleanly.
        #expect(try LocalDate(date: P1.instant(on: P1.date(2026, 9, 22))) == P1.date(2026, 9, 22))
        // `Date.distantFuture` is year 4001 in the ledger calendar, inside
        // 1...9999, so it must not trap.
        #expect(try LocalDate(date: Date.distantFuture) == P1.date(4001, 1, 1))

        // BCE (era 0) is outside the supported ledger range.
        var bceComponents = DateComponents()
        bceComponents.era = 0
        bceComponents.year = 44
        bceComponents.month = 3
        bceComponents.day = 15
        let bce = try #require(LedgerTimeZone.calendar.date(from: bceComponents))
        #expect(throws: LocalDateError.outOfSupportedRange(year: 44, month: 3, day: 15)) {
            _ = try LocalDate(date: bce)
        }

        // A year past 9999 is rejected instead of trapping.
        var beyondComponents = DateComponents()
        beyondComponents.year = 10_000
        beyondComponents.month = 1
        beyondComponents.day = 1
        let beyond = try #require(LedgerTimeZone.calendar.date(from: beyondComponents))
        #expect(throws: LocalDateError.outOfSupportedRange(year: 10_000, month: 1, day: 1)) {
            _ = try LocalDate(date: beyond)
        }
    }

    @Test("LedgerTimestamps 的 occurredAt/recordedAt 越界抛类型化错误")
    func timestampsRejectOutOfRangeInstants() throws {
        let occurred = P1.instant(on: P1.date(2026, 9, 22))

        var beyondComponents = DateComponents()
        beyondComponents.year = 10_000
        beyondComponents.month = 1
        beyondComponents.day = 1
        let beyond = try #require(LedgerTimeZone.calendar.date(from: beyondComponents))

        #expect(throws: LocalDateError.outOfSupportedRange(year: 10_000, month: 1, day: 1)) {
            _ = try LedgerTimestamps(occurredAt: beyond, recordedAt: occurred)
        }

        // `recordedAt` is validated lazily when `recordedDate` is read.
        let timestamps = try LedgerTimestamps(occurredAt: occurred, recordedAt: beyond)
        #expect(throws: LocalDateError.outOfSupportedRange(year: 10_000, month: 1, day: 1)) {
            _ = try timestamps.recordedDate
        }
    }

    @Test("LocalDate Codable 解码重新校验日期合法性")
    func localDateDecodingValidatesComponents() throws {
        let valid = Data(#"{"year":2026,"month":9,"day":22}"#.utf8)
        let decoded = try JSONDecoder().decode(LocalDate.self, from: valid)
        #expect(decoded == P1.date(2026, 9, 22))
        // A decoded date is safe for the non-failing `startOfDay` force unwrap.
        #expect(decoded.startOfDay == P1.instant(on: decoded, hour: 0))

        let impossible = Data(#"{"year":2026,"month":2,"day":30}"#.utf8)
        #expect(throws: DecodingError.self) {
            _ = try JSONDecoder().decode(LocalDate.self, from: impossible)
        }

        let zeroYear = Data(#"{"year":0,"month":1,"day":1}"#.utf8)
        #expect(throws: DecodingError.self) {
            _ = try JSONDecoder().decode(LocalDate.self, from: zeroYear)
        }
    }
}
