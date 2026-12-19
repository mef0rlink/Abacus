#if DEBUG
import AbacusCore
import Foundation
import GRDB

/// Seeds the deterministic, DEBUG-only UI fixture into an isolated encrypted
/// ledger (architecture §16, docs/fixture-contract.md).
///
/// The fixed demo transactions come from `FixtureContract`. One deliberate
/// extension is required: the contract's demo refund (`txn-demo-0004`) has no
/// original expense in the frozen P0 fixture, but a refund is only valid when it
/// references a live expense. The helper expense `txn-demo-orig` (购物 30.00,
/// 2026-09-10) is therefore seeded as the refund's legal original. This keeps the
/// demo refund demonstrable end-to-end without editing the frozen contract.
public enum UIFixtureSeeder {
    public static func seed(
        _ services: LedgerServices,
        mode: AppLaunchOptions.FixtureMode,
        now: Date
    ) async throws {
        let coordinator = services.coordinator

        for preset in LedgerPresetCategories.all {
            try await commit(
                coordinator,
                .createCategory(
                    CreateCategoryCommand(
                        id: preset.id,
                        name: preset.name,
                        icon: preset.icon,
                        occurredAt: now,
                        recordedAt: now
                    )
                )
            )
        }

        if [.p5Direct, .p5D, .p5E].contains(mode) {
            try await seedP5(coordinator, mode: mode, now: now)
            return
        }

        try await commit(
            coordinator,
            .createBudget(
                CreateBudgetCommand(
                    id: "budget-demo-0001",
                    name: "长期日常预算",
                    amount: Money(cents: 800_000),
                    startDate: date(2026, 8, 27),
                    endDate: date(2027, 1, 8),
                    occurredAt: now,
                    recordedAt: now
                )
            )
        )
        try await commit(
            coordinator,
            .createBudget(
                CreateBudgetCommand(
                    id: "budget-demo-0002",
                    name: "餐饮预算",
                    amount: Money(cents: 300_000),
                    startDate: date(2026, 9, 1),
                    endDate: date(2026, 9, 30),
                    occurredAt: now,
                    recordedAt: now
                )
            )
        )

        guard mode == .demo || mode == .p7Performance || mode == .p7StaleRecurring else { return }

        let foodSnapshot = CategorySnapshot(categoryID: "cat-preset-food", name: "餐饮")
        let transportSnapshot = CategorySnapshot(categoryID: "cat-preset-transport", name: "交通")
        let shoppingSnapshot = CategorySnapshot(categoryID: "cat-preset-shopping", name: "购物")

        // Contract demo income, split explicitly (requirements §5.3).
        try await commit(
            coordinator,
            .recordIncome(
                IncomeCommand(
                    id: "txn-demo-0003",
                    amount: Money(cents: 1_000_000),
                    occurredAt: instant(2026, 9, 1, 10),
                    recordedAt: instant(2026, 9, 1, 10),
                    category: .uncategorized,
                    allocations: [
                        IncomeAllocationTarget(
                            poolID: LedgerPoolIDs.budgetPool("budget-demo-0002"),
                            amount: Money(cents: 300_000)
                        ),
                        IncomeAllocationTarget(poolID: LedgerPoolIDs.savings, amount: Money(cents: 200_000)),
                        IncomeAllocationTarget(poolID: LedgerPoolIDs.unallocated, amount: Money(cents: 500_000)),
                    ],
                    note: "九月工资"
                )
            )
        )

        // Helper original expense so the contract refund is legal (see type doc).
        try await commit(
            coordinator,
            .recordExpense(
                ExpenseCommand(
                    id: "txn-demo-orig",
                    amount: Money(cents: 3_000),
                    occurredAt: instant(2026, 9, 10, 10),
                    recordedAt: instant(2026, 9, 10, 10),
                    category: shoppingSnapshot,
                    budgetIDs: ["budget-demo-0001"],
                    note: "退货原单"
                )
            )
        )

        try await commit(
            coordinator,
            .recordExpense(
                ExpenseCommand(
                    id: "txn-demo-0001",
                    amount: Money(cents: 3_800),
                    occurredAt: instant(2026, 9, 22, 12, 30),
                    recordedAt: instant(2026, 9, 22, 12, 30),
                    category: foodSnapshot,
                    budgetIDs: ["budget-demo-0001", "budget-demo-0002"],
                    note: "工作日午餐"
                )
            )
        )
        try await commit(
            coordinator,
            .recordExpense(
                ExpenseCommand(
                    id: "txn-demo-0002",
                    amount: Money(cents: 12_000),
                    occurredAt: instant(2026, 9, 21, 9, 15),
                    recordedAt: instant(2026, 9, 21, 9, 15),
                    category: transportSnapshot,
                    budgetIDs: ["budget-demo-0001"],
                    note: "地铁月票"
                )
            )
        )
        try await commit(
            coordinator,
            .recordRefund(
                RefundCommand(
                    id: "txn-demo-0004",
                    amount: Money(cents: 1_000),
                    occurredAt: instant(2026, 9, 15, 14),
                    recordedAt: instant(2026, 9, 15, 14),
                    originalExpenseID: "txn-demo-orig",
                    note: "退货"
                )
            )
        )
        if mode == .p7Performance { try await seedPerformanceReadFixture(services.database) }
        if mode == .p7StaleRecurring {
            let start = date(2026, 8, 22)
            let rule = RecurringTemplate(id: "p7-stale-reference", name: "预算变更后的订阅", amount: Money(cents: 100),
                cadence: .monthly, startDate: start, budgetIDs: ["budget-demo-0002", "removed-budget"],
                note: "P7-stale-reference-confirmed")
            let json = String(decoding: try JSONEncoder().encode(rule), as: UTF8.self)
            try await services.database.writeAsync { db in
                try db.execute(sql: "INSERT INTO recurring_rules (id, name, cadence, next_run_at, template_json, is_enabled) VALUES (?, ?, ?, ?, ?, 1)",
                    arguments: [rule.id, rule.name, rule.cadence.rawValue, start.startOfDay.timeIntervalSince1970, json])
            }
        }
    }

    /// Synthetic query/render load only, never a money acceptance fixture.
    /// DEBUG plus the isolated fixture gate excludes this input from Release.
    public static func seedPerformanceReadFixture(_ database: SQLCipherDatabase, count: Int = 10_000) async throws {
        try await database.writeAsync { db in
            let insert = try db.makeStatement(sql: """
                INSERT INTO transactions (id, type, amount_cents, occurred_at, accounting_date, recorded_at,
                    category_id, category_name_snapshot, note) VALUES (?, 'expense', ?, ?, ?, ?, ?, ?, ?)
                """)
            for index in 0..<count {
                let day = try date(2026, 9, 1).adding(days: index % 22)
                let timestamp = day.startOfDay.timeIntervalSince1970
                try insert.execute(arguments: ["p7-perf-\(index)", Int64(100 + index % 9900), timestamp,
                    day.iso8601, timestamp, "cat-preset-food", "餐饮", "性能样本 \(index)"])
            }
        }
    }

    /// D/E start from already committed archive/transfer facts. Tests perform
    /// extension/backdate/source choices themselves through the real views.
    private static func seedP5(_ coordinator: LedgerCoordinator, mode: AppLaunchOptions.FixtureMode, now: Date) async throws {
        let earlier = instant(2026, 9, 1, 12)
        for (id, name, cents, end) in [
            ("p5-a", "P5A", Int64(150000), date(2026, 9, 21)),
            ("p5-b", "P5B", Int64(1), mode == .p5E ? date(2026, 9, 21) : date(2026, 12, 31)),
            ("p5-c", "P5C", Int64(1), date(2026, 12, 31))
        ] {
            try await commit(coordinator, .createBudget(CreateBudgetCommand(id: id, name: name, amount: Money(cents: cents),
                startDate: date(2026, 9, 1), endDate: end, occurredAt: earlier, recordedAt: earlier)))
        }
        try await commit(coordinator, .archiveBudget(ArchiveBudgetCommand(id: "p5-archive-a", budgetID: "p5-a", occurredAt: now, recordedAt: now)))
        if mode != .p5Direct {
            for (id, target, amount) in [("p5-to-b", "p5-b", Int64(100000)), ("p5-to-c", "p5-c", Int64(50000))] {
                try await commit(coordinator, .transfer(TransferCommand(id: id, amount: Money(cents: amount), occurredAt: now, recordedAt: now,
                    sourcePoolID: LedgerPoolIDs.savings, destinationPoolID: LedgerPoolIDs.budgetPool(target))))
            }
        }
        if mode == .p5E {
            try await commit(coordinator, .archiveBudget(ArchiveBudgetCommand(id: "p5-archive-b", budgetID: "p5-b", occurredAt: now, recordedAt: now)))
        } else {
            try await commit(coordinator, .recordExpense(ExpenseCommand(id: "p5-missed", amount: Money(cents: 3000),
                occurredAt: now, recordedAt: now, note: "P5遗漏期间支出")))
        }
    }

    // MARK: - Helpers

    private static func commit(_ coordinator: LedgerCoordinator, _ command: LedgerCommand) async throws {
        let prepared = try await coordinator.prepare(command: command, idempotencyKey: command.commandID)
        _ = try await coordinator.commit(
            prepared,
            confirmation: prepared.plan.requiresUserConfirmation ? .confirmed : .notConfirmed
        )
    }

    private static func date(_ year: Int, _ month: Int, _ day: Int) -> LocalDate {
        LocalDate(year: year, month: month, day: day)!
    }

    private static func instant(
        _ year: Int,
        _ month: Int,
        _ day: Int,
        _ hour: Int,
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
}
#endif
