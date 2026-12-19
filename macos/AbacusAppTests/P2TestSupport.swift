import Foundation
import GRDB

#if canImport(Abacus)
import Abacus
#else
import AbacusInfrastructure
#endif
import AbacusCore

/// Shared builders for the P2 integration tests. Every test opens a **real file
/// SQLCipher** database; there is no in-memory mock.
enum P2 {
    /// `.../AbacusAppTests/P2TestSupport.swift` -> repository root.
    static var repositoryRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // AbacusAppTests
            .deletingLastPathComponent() // repository root
    }

    /// Deterministic, workspace-local artifact directory (gitignored).
    static func makeArtifactsDirectory(_ name: String) throws -> URL {
        let base: URL
        if let override = ProcessInfo.processInfo.environment["ABACUS_P2_ARTIFACTS"] {
            base = URL(fileURLWithPath: override)
        } else {
            base = repositoryRoot.appendingPathComponent(".p2-artifacts")
        }
        let directory = base.appendingPathComponent(name)
        if FileManager.default.fileExists(atPath: directory.path) {
            try FileManager.default.removeItem(at: directory)
        }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory
    }

    static func date(_ year: Int, _ month: Int, _ day: Int) -> LocalDate {
        LocalDate(year: year, month: month, day: day)!
    }

    /// A deterministic instant at `hour` on the given ledger-local date.
    static func instant(on date: LocalDate, hour: Int = 12) -> Date {
        var components = DateComponents()
        components.year = date.year
        components.month = date.month
        components.day = date.day
        components.hour = hour
        return LedgerTimeZone.calendar.date(from: components)!
    }

    static func range(_ start: LocalDate, _ end: LocalDate) throws -> LedgerDateRange {
        try LedgerDateRange(start: start, end: end)
    }

    static func dayRange(_ date: LocalDate) throws -> LedgerDateRange {
        try LedgerDateRange(start: date, end: date)
    }

    // MARK: - Commands

    static func expense(
        id: String,
        cents: Int64,
        on date: LocalDate,
        budgetIDs: [String] = [],
        category: CategorySnapshot = .uncategorized,
        note: String? = nil
    ) -> LedgerCommand {
        let at = instant(on: date)
        return .recordExpense(
            ExpenseCommand(
                id: id,
                amount: Money(cents: cents),
                occurredAt: at,
                recordedAt: at,
                category: category,
                budgetIDs: budgetIDs,
                note: note
            )
        )
    }

    static func income(
        id: String,
        cents: Int64,
        on date: LocalDate,
        allocations: [(poolID: String, cents: Int64)],
        note: String? = nil
    ) -> LedgerCommand {
        let at = instant(on: date)
        return .recordIncome(
            IncomeCommand(
                id: id,
                amount: Money(cents: cents),
                occurredAt: at,
                recordedAt: at,
                allocations: allocations.map {
                    IncomeAllocationTarget(poolID: $0.poolID, amount: Money(cents: $0.cents))
                },
                note: note
            )
        )
    }

    static func refund(
        id: String,
        cents: Int64,
        on date: LocalDate,
        originalExpenseID: String,
        category: CategorySnapshot = .uncategorized
    ) -> LedgerCommand {
        let at = instant(on: date)
        return .recordRefund(
            RefundCommand(
                id: id,
                amount: Money(cents: cents),
                occurredAt: at,
                recordedAt: at,
                originalExpenseID: originalExpenseID,
                category: category
            )
        )
    }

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
                occurredAt: instant(on: date),
                recordedAt: instant(on: date)
            )
        )
    }

    static func adjustBudget(
        id: String,
        budgetID: String,
        on date: LocalDate,
        newName: String? = nil,
        newEndDate: LocalDate? = nil,
        amountDelta: Int64 = 0,
        note: String? = nil
    ) -> LedgerCommand {
        .adjustBudget(
            AdjustBudgetCommand(
                id: id,
                budgetID: budgetID,
                newName: newName,
                newEndDate: newEndDate,
                amountDelta: Money(cents: amountDelta),
                occurredAt: instant(on: date),
                recordedAt: instant(on: date),
                note: note
            )
        )
    }

    static func createCategory(id: String, name: String, icon: String? = nil, on date: LocalDate) -> LedgerCommand {
        .createCategory(
            CreateCategoryCommand(
                id: id,
                name: name,
                icon: icon,
                occurredAt: instant(on: date),
                recordedAt: instant(on: date)
            )
        )
    }

    static func renameCategory(id: String, categoryID: String, newName: String, on date: LocalDate) -> LedgerCommand {
        .renameCategory(
            RenameCategoryCommand(
                id: id,
                categoryID: categoryID,
                newName: newName,
                occurredAt: instant(on: date),
                recordedAt: instant(on: date)
            )
        )
    }

    static func deleteCategory(id: String, categoryID: String, on date: LocalDate) -> LedgerCommand {
        .deleteCategory(
            DeleteCategoryCommand(
                id: id,
                categoryID: categoryID,
                occurredAt: instant(on: date),
                recordedAt: instant(on: date)
            )
        )
    }

    static func transfer(id: String, cents: Int64, on date: LocalDate, from: String, to: String) -> LedgerCommand {
        let at = instant(on: date)
        return .transfer(
            TransferCommand(
                id: id,
                amount: Money(cents: cents),
                occurredAt: at,
                recordedAt: at,
                sourcePoolID: from,
                destinationPoolID: to
            )
        )
    }
}

/// One real encrypted ledger plus its coordinator and access gate.
struct P2Harness {
    let directory: URL
    let databasePath: String
    let passphrase: String
    let database: SQLCipherDatabase
    let store: GRDBLedgerStore
    let access: LedgerAccessGate
    let coordinator: LedgerCoordinator

    static func make(
        name: String,
        passphrase: String = "p2-correct-passphrase",
        locked: Bool = false
    ) throws -> P2Harness {
        let directory = try P2.makeArtifactsDirectory(name)
        let databasePath = directory.appendingPathComponent("ledger.db").path
        let database = try SQLCipherDatabase.open(path: databasePath, passphrase: passphrase)
        let store = try GRDBLedgerStore(database: database)
        let access = LedgerAccessGate(locked: locked)
        if !locked {
            access.unlock()
        }
        let coordinator = LedgerCoordinator(store: store, access: access)
        return P2Harness(
            directory: directory,
            databasePath: databasePath,
            passphrase: passphrase,
            database: database,
            store: store,
            access: access,
            coordinator: coordinator
        )
    }

    /// Opens a second, independent connection to the same encrypted file.
    func reopen(passphrase: String? = nil) throws -> SQLCipherDatabase {
        try SQLCipherDatabase.open(path: databasePath, passphrase: passphrase ?? self.passphrase)
    }

    func tableNames() throws -> [String] {
        try database.dbQueue.read { db in
            try String.fetchAll(
                db,
                sql: "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name"
            )
        }
    }

    func indexNames() throws -> [String] {
        try database.dbQueue.read { db in
            try String.fetchAll(
                db,
                sql: "SELECT name FROM sqlite_master WHERE type = 'index' AND name IS NOT NULL ORDER BY name"
            )
        }
    }

    func columns(of table: String) throws -> [String] {
        try database.dbQueue.read { db in
            try String.fetchAll(db, sql: "SELECT name FROM pragma_table_info('\(table)')")
        }
    }

    func scalarInt(_ sql: String) throws -> Int {
        try database.dbQueue.read { db in try Int.fetchOne(db, sql: sql) ?? 0 }
    }
}

/// Runs an async throwing closure and returns the thrown error, if any.
func p2Catch<T>(_ body: () async throws -> T) async -> (any Error)? {
    do {
        _ = try await body()
        return nil
    } catch {
        return error
    }
}
