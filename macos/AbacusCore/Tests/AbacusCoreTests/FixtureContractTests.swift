import Foundation
import Testing

@testable import AbacusCore

@Suite("P0 确定性 fixture 契约")
struct FixtureContractTests {
    /// `.../AbacusCore/Tests/AbacusCoreTests/FixtureContractTests.swift` -> repository root.
    private static var repositoryRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // AbacusCoreTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // AbacusCore
            .deletingLastPathComponent() // repository root
    }

    @Test("固定维度常量符合契约")
    func frozenDimensions() {
        #expect(FixtureContract.timeZoneIdentifier == "Asia/Shanghai")
        #expect(FixtureContract.localeIdentifier == "zh-Hans")
        #expect(FixtureContract.currencyCode == "CNY")
        #expect(FixtureContract.windowSizes == [
            WindowSize(width: 1440, height: 900),
            WindowSize(width: 1280, height: 800),
            WindowSize(width: 1024, height: 700),
        ])

        let now = FixtureContract.fixedNow
        #expect(now != nil)
        if let now {
            // The fixed instant must resolve to 2026-09-22 12:00 in Asia/Shanghai.
            let parts = LedgerTimeZone.calendar.dateComponents([.year, .month, .day, .hour], from: now)
            #expect(parts.year == 2026)
            #expect(parts.month == 9)
            #expect(parts.day == 22)
            #expect(parts.hour == 12)
        }
    }

    @Test("Fixtures/p0-fixture.json 与 FixtureContract.document 完全一致")
    func jsonMatchesSwiftContract() throws {
        let url = Self.repositoryRoot.appendingPathComponent("Fixtures/p0-fixture.json")
        let data = try Data(contentsOf: url)
        let decoded = try JSONDecoder().decode(FixtureDocument.self, from: data)
        #expect(decoded == FixtureContract.document)
    }

    @Test("演示数据只有固定条目且金额为整数分")
    func demoDataShape() {
        #expect(FixtureContract.transactions.count == 4)
        #expect(FixtureContract.budgets.count == 2)
        #expect(FixtureContract.transactions.allSatisfy { $0.amountCents > 0 })
        #expect(FixtureContract.transactions.contains { $0.kind == .refund })
        #expect(FixtureContract.budgets.contains { $0.name == "长期日常预算" })
    }
}
