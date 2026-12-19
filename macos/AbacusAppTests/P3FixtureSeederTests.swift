import Foundation
import Testing

#if canImport(Abacus)
@testable import Abacus
#else
import AbacusInfrastructure
import AbacusUI
#endif
import AbacusCore

/// P3 DEBUG UI fixture tests: the fixture is a real encrypted ledger in an
/// isolated temporary directory, the demo refund has a legal original expense, and
/// the overview aggregates the seeded facts.
@Suite("P3 DEBUG UI fixture")
struct P3FixtureSeederTests {
    @Test("fixture 播种到隔离的临时加密库，退款有合法原支出")
    @MainActor
    func demoFixtureIsIsolatedAndValid() async throws {
        let root = P3.artifactsRoot()
            .appendingPathComponent("fixture-seed", isDirectory: true)
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        let paths = LedgerPaths(root: root)
        let clock = FixedLedgerClock(fixedNow: P3.instant(2026, 9, 22, 12))
        let composition = AppComposition(paths: paths, clock: clock, fixtureMode: .demo)
        try await composition.createLedger(passphrase: "")

        let services = try #require(composition.services)
        #expect(paths.databaseURL.path.hasPrefix(root.path))
        #expect(!paths.databaseURL.path.contains("Application Support/Abacus/ledger.db"))

        let overview = try await services.query.overview()
        #expect(overview.todayExpense == Money(cents: 3_800))
        #expect(overview.monthExpense == Money(cents: 17_800))
        #expect(overview.savingsBalance == Money(cents: 200_000))
        #expect(overview.activeBudgets.count == 2)

        let entries = try await services.query.ledgerEntries()
        let refund = try #require(entries.first { $0.id == "txn-demo-0004" })
        #expect(refund.type == .refund)
        #expect(refund.originalExpenseID == "txn-demo-orig")
        #expect(entries.contains { $0.id == "txn-demo-orig" && $0.type == .expense })

        let categories = try await services.query.categoryRows()
        #expect(categories.count >= 10)
        #expect(categories.first?.name == "餐饮")

        let options = try await services.query.quickEntryOptions()
        #expect(options.budgets.count == 2)
    }

    @Test("empty fixture 只播种分类/预算，总览为空状态")
    @MainActor
    func emptyFixtureHasNoTransactions() async throws {
        let root = P3.artifactsRoot()
            .appendingPathComponent("fixture-empty", isDirectory: true)
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        let paths = LedgerPaths(root: root)
        let clock = FixedLedgerClock(fixedNow: P3.instant(2026, 9, 22, 12))
        let composition = AppComposition(paths: paths, clock: clock, fixtureMode: .empty)
        try await composition.createLedger(passphrase: "")

        let services = try #require(composition.services)
        let overview = try await services.query.overview()
        #expect(overview.isEmpty)
        #expect(overview.todayExpense == .zero)
        let options = try await services.query.quickEntryOptions()
        #expect(options.budgets.count == 2)
    }

    @Test("生产路径指向 Application Support 而不是临时目录")
    func productionPathsAreStable() {
        let production = LedgerPaths.production()
        #expect(production.root.lastPathComponent == "Abacus")
        #expect(production.databaseURL.lastPathComponent == "ledger.db")
        #expect(production.envelopeURL.lastPathComponent == "key-envelope.json")
    }
}
