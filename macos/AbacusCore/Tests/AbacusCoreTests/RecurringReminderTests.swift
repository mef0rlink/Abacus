import Foundation
import Testing
@testable import AbacusCore

@Suite("P7 recurring and reminder policy")
struct RecurringReminderTests {
    private let today = LocalDate(year: 2026, month: 10, day: 10)!

    @Test func legacyTemplatesRemainManualAndAutomaticModeRoundTrips() throws {
        var rule = RecurringTemplate(name: "房租", amount: Money(cents: 120000), cadence: .monthly, startDate: today,
                                     postingMode: .automatic)
        #expect(try JSONDecoder().decode(RecurringTemplate.self, from: JSONEncoder().encode(rule)) == rule)
        var legacy = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(rule)) as? [String: Any])
        legacy.removeValue(forKey: "postingMode")
        rule.postingMode = .confirmation
        #expect(try JSONDecoder().decode(RecurringTemplate.self, from: JSONSerialization.data(withJSONObject: legacy)) == rule)
        legacy["postingMode"] = "unknown-future-mode"
        #expect(throws: (any Error).self) {
            try JSONDecoder().decode(RecurringTemplate.self, from: JSONSerialization.data(withJSONObject: legacy))
        }
    }

    @Test func monthlyRecurrenceRetainsOriginalAnchor() throws {
        let rule = RecurringTemplate(name: "订阅", amount: Money(cents: 1280), cadence: .monthly,
                                     startDate: LocalDate(year: 2026, month: 1, day: 31)!)
        let february = try rule.next(after: rule.startDate)
        #expect(february.iso8601 == "2026-02-28")
        #expect(try rule.next(after: february).iso8601 == "2026-03-31")
        #expect(try rule.firstOccurrence(onOrAfter: LocalDate(year: 2026, month: 10, day: 1)!).iso8601 == "2026-10-31")
    }

    @Test func longAbsenceFastForwardsWeeklyAndDaily() throws {
        let start = LocalDate(year: 2000, month: 1, day: 1)!
        let daily = RecurringTemplate(name: "提醒", amount: Money(cents: 1), cadence: .daily, startDate: start)
        #expect(try daily.firstOccurrence(onOrAfter: today) == today)
        let weekly = RecurringTemplate(name: "提醒", amount: Money(cents: 1), cadence: .weekly, startDate: start)
        let next = try weekly.firstOccurrence(onOrAfter: today)
        #expect(next >= today)
        #expect(next < (try today.adding(days: 7)))
        let difference = LedgerTimeZone.calendar.dateComponents([.day], from: start.startOfDay, to: next.startOfDay).day!
        #expect(difference % 7 == 0)
    }

    @Test func independentSwitchesAndDeletionToZeroReschedule() throws {
        var settings = SecuritySettings()
        settings.dailyReminderEnabled = true
        settings.emptyDayReminderEnabled = true
        let noon = today.startOfDay.addingTimeInterval(12 * 3600)
        let empty = try LocalReminderPlanner.requests(settings: settings, recordedDates: [], rules: [], now: noon)
        #expect(empty.filter { $0.kind == .daily }.count == 1)
        #expect(empty.filter { $0.kind == .emptyDay }.count == 30)
        let recorded = try LocalReminderPlanner.requests(settings: settings, recordedDates: [today], rules: [], now: noon)
        #expect(recorded.contains { $0.kind == .daily })
        #expect(!recorded.contains { $0.kind == .emptyDay && $0.dueDate == today })
        let restored = try LocalReminderPlanner.requests(settings: settings, recordedDates: [], rules: [], now: noon)
        #expect(restored == empty)
        settings.dailyReminderEnabled = false
        #expect(try LocalReminderPlanner.requests(settings: settings, recordedDates: [], rules: [], now: noon).allSatisfy { $0.kind == .emptyDay })
    }

    @Test func confirmedAndPastOccurrencesAreExcludedAndScheduleIsBounded() throws {
        let rule = RecurringTemplate(id: "rule", name: "private name", amount: Money(cents: 123456), cadence: .daily,
                                     startDate: today, note: "private note")
        let noon = today.startOfDay.addingTimeInterval(12 * 3600)
        let confirmed = "recurring-rule-" + today.iso8601
        let plan = try LocalReminderPlanner.requests(settings: SecuritySettings(), recordedDates: [], rules: [rule], confirmedIDs: [confirmed], now: noon)
        #expect(!plan.contains { $0.dueDate == today })
        #expect(plan.allSatisfy { !$0.id.contains("private") && $0.kind == .recurring })
        let late = try LocalReminderPlanner.requests(settings: SecuritySettings(), recordedDates: [], rules: [rule], now: today.startOfDay.addingTimeInterval(22 * 3600))
        #expect(late.allSatisfy { $0.fireAt > today.startOfDay.addingTimeInterval(22 * 3600) })
        let many = (0..<10).map { RecurringTemplate(id: "\($0)", name: "提醒", amount: Money(cents: 1), cadence: .daily, startDate: today) }
        #expect(try LocalReminderPlanner.requests(settings: SecuritySettings(), recordedDates: [], rules: many, now: noon).count == 64)
    }

    @Test func legacyPreferencesDecodeWithDefaultsAndInvalidTimeRefuses() throws {
        let settings = try JSONDecoder().decode(SecuritySettings.self, from: Data("{\"onboardingReminderEnabled\":true,\"onboardingReminderHour\":20}".utf8))
        #expect(settings.dailyReminderEnabled && !settings.emptyDayReminderEnabled)
        #expect(settings.reminderHour == 20 && settings.reminderMinute == 0)
        #expect(!settings.launchAtLogin && settings.hotkeyChoice == .optionCommandK)
        var invalid = settings; invalid.reminderHour = 24
        #expect(throws: LocalReminderPlanError.invalidTime) {
            try LocalReminderPlanner.requests(settings: invalid, recordedDates: [], rules: [], now: today.startOfDay)
        }
    }

    @Test func bulkRefundIndexMatchesOriginalScansIncludingDeletionAndCrossMonthAttribution() throws {
        var transactions: [Transaction] = []
        for index in 0..<80 {
            let expense = try P1.expense(id: "expense-\(index)", Money(cents: Int64(1000 + index)),
                on: P1.date(2026, index % 2 == 0 ? 9 : 10, 1 + index % 20))
            transactions.append(expense)
            for part in 0..<3 {
                let at = P1.instant(on: today)
                transactions.append(try Transaction(id: "refund-\(index)-\(part)", type: .refund,
                    amount: Money(cents: Int64(10 + part)), occurredAt: at, recordedAt: at,
                    originalExpenseID: expense.id, deletedAt: part == 2 ? at : nil))
            }
        }
        for month in [9, 10] {
            let range = try StatisticsPeriod.month(P1.date(2026, month, 1)).range
            let expenses = transactions.filter { $0.isLive && $0.type == .expense && range.contains($0.accountingDate) }
            // The pre-P7 scan remains the independent reference for each expense.
            let oldRefunds = try Money.sum(expenses.map {
                try LedgerCalculator.cumulativeRefunded(originalExpenseID: $0.id, transactions: transactions)
            })
            let expectedExpense = try Money.sum(expenses.map(\.amount)).subtracting(oldRefunds)
            let bulk = try LedgerCalculator.statistics(in: range, transactions: transactions)
            #expect(bulk.refundApplied == oldRefunds && bulk.expense == expectedExpense)
            let snapshot = LedgerSnapshot(revision: .initial, transactions: transactions)
            let filtered = try HistoryQueries.filtered(snapshot: snapshot, filter: LedgerEntryFilter(range: range))
            let detail = try HistoryQueries.statistics(snapshot: snapshot, period: .custom(range))
            #expect(filtered.statistics == bulk && detail.totals == bulk)
            #expect(try Money.sum(detail.dailyExpense.map(\.amount)) == expectedExpense)
            #expect(try Money.sum(detail.categoryExpense.map(\.amount)) == expectedExpense)
        }
    }
}
