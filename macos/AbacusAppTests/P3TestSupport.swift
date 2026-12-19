import Foundation

#if canImport(Abacus)
@testable import Abacus
#else
import AbacusInfrastructure
import AbacusUI
#endif
import AbacusCore

/// Shared P3 test helpers: a real file-backed SQLCipher ledger built through the
/// production `LedgerFactory`, plus pure app-target builders.
enum P3 {
    static var repositoryRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // AbacusAppTests
            .deletingLastPathComponent() // repository root
    }

    static func artifactsRoot() -> URL {
        if let override = ProcessInfo.processInfo.environment["ABACUS_P3_ARTIFACTS"] {
            return URL(fileURLWithPath: override)
        }
        return repositoryRoot.appendingPathComponent(".p3-artifacts", isDirectory: true)
    }

    static func date(_ year: Int, _ month: Int, _ day: Int) -> LocalDate {
        LocalDate(year: year, month: month, day: day)!
    }

    /// A deterministic instant at `hour:minute` on the given ledger-local date.
    static func instant(
        _ year: Int,
        _ month: Int,
        _ day: Int,
        _ hour: Int = 12,
        _ minute: Int = 0
    ) -> Date {
        var components = DateComponents()
        components.year = year
        components.month = month
        components.day = day
        components.hour = hour
        components.minute = minute
        return LedgerTimeZone.calendar.date(from: components)!
    }

    static func dayRange(_ date: LocalDate) throws -> LedgerDateRange {
        try LedgerDateRange(start: date, end: date)
    }

    static func range(_ start: LocalDate, _ end: LocalDate) throws -> LedgerDateRange {
        try LedgerDateRange(start: start, end: end)
    }

    // MARK: - Commands

    static func createBudget(
        id: String,
        name: String,
        cents: Int64,
        start: LocalDate,
        end: LocalDate,
        on date: LocalDate
    ) -> LedgerCommand {
        .createBudget(
            CreateBudgetCommand(
                id: id,
                name: name,
                amount: Money(cents: cents),
                startDate: start,
                endDate: end,
                occurredAt: instant(date.year, date.month, date.day),
                recordedAt: instant(date.year, date.month, date.day)
            )
        )
    }
}

/// One real encrypted ledger for P3 integration tests.
struct P3Runtime: Sendable {
    let root: URL
    let access: LedgerAccessGate
    let services: LedgerServices

    var coordinator: LedgerCoordinator { services.coordinator }
    var query: LedgerQueryService { services.query }

    static func make(name: String, fixedNow: Date) async throws -> P3Runtime {
        let root = P3.artifactsRoot()
            .appendingPathComponent(name, isDirectory: true)
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let paths = LedgerPaths(root: root)
        let access = LedgerAccessGate(locked: true)
        let clock = FixedLedgerClock(fixedNow: fixedNow)
        let services = try await LedgerFactory.createLedger(
            paths: paths,
            passphrase: "p3-integration-passphrase",
            access: access,
            clock: clock
        )
        access.unlock()
        return P3Runtime(root: root, access: access, services: services)
    }
}
