import Foundation
import GRDB

#if canImport(Abacus)
import Abacus
#else
import AbacusInfrastructure
#endif
import AbacusCore

/// Shared command builders and read helpers for the P5 settlement integration
/// tests. Every test runs against a **real file SQLCipher** database.
enum P5 {
    static func archive(
        id: String,
        budgetID: String,
        on date: LocalDate,
        note: String? = nil
    ) -> LedgerCommand {
        let at = P2.instant(on: date)
        return .archiveBudget(
            ArchiveBudgetCommand(
                id: id,
                budgetID: budgetID,
                occurredAt: at,
                recordedAt: at,
                note: note
            )
        )
    }

    static func extend(
        id: String,
        budgetID: String,
        newEnd: LocalDate,
        on date: LocalDate,
        selections: [SettlementRecoverySelection] = [],
        note: String? = nil
    ) -> LedgerCommand {
        let at = P2.instant(on: date)
        return .extendBudget(
            ExtendBudgetCommand(
                id: id,
                budgetID: budgetID,
                newEndDate: newEnd,
                occurredAt: at,
                recordedAt: at,
                note: note,
                recoverySelections: selections
            )
        )
    }

    static func linkExpense(
        id: String,
        expenseID: String,
        budgetID: String,
        on date: LocalDate,
        selections: [SettlementRecoverySelection] = [],
        note: String? = nil
    ) -> LedgerCommand {
        let at = P2.instant(on: date)
        return .linkExpenseBudget(
            LinkExpenseBudgetCommand(
                id: id,
                expenseID: expenseID,
                budgetID: budgetID,
                occurredAt: at,
                recordedAt: at,
                note: note,
                recoverySelections: selections
            )
        )
    }

    static func expenseWithSelections(
        id: String,
        cents: Int64,
        on date: LocalDate,
        budgetIDs: [String],
        selections: [SettlementRecoverySelection]
    ) -> LedgerCommand {
        let at = P2.instant(on: date)
        return .recordExpense(
            ExpenseCommand(
                id: id,
                amount: Money(cents: cents),
                occurredAt: at,
                recordedAt: at,
                budgetIDs: budgetIDs,
                settlementRecoverySelections: selections
            )
        )
    }

    static func adjustWithSelections(
        id: String,
        budgetID: String,
        on date: LocalDate,
        amountDelta: Int64,
        selections: [SettlementRecoverySelection]
    ) -> LedgerCommand {
        let at = P2.instant(on: date)
        return .adjustBudget(
            AdjustBudgetCommand(
                id: id,
                budgetID: budgetID,
                amountDelta: Money(cents: amountDelta),
                occurredAt: at,
                recordedAt: at,
                settlementRecoverySelections: selections
            )
        )
    }
}

extension P2Harness {
    func settlement(budgetID: String, generation: Int? = nil) async throws -> BudgetSettlement? {
        let snapshot = try await store.readSnapshot()
        guard let budget = snapshot.budgets.first(where: { $0.id == budgetID }) else { return nil }
        return SettlementResolver.settlement(
            snapshot: snapshot,
            budgetID: budgetID,
            generation: generation ?? budget.lifecycleGeneration
        )
    }

    func budget(_ budgetID: String) async throws -> Budget? {
        let snapshot = try await store.readSnapshot()
        return snapshot.budgets.first { $0.id == budgetID }
    }

    func poolBalance(_ poolID: String) async throws -> Money {
        let snapshot = try await store.readSnapshot()
        return try LedgerCalculator.poolBalance(poolID: poolID, postings: snapshot.postings)
    }

    func snapshot() async throws -> LedgerSnapshot {
        try await store.readSnapshot()
    }

    func committedRevision() async throws -> LedgerRevision {
        try await store.currentRevision()
    }

    /// Commits one prepared command and returns the result.
    @discardableResult
    func commit(
        _ command: LedgerCommand,
        confirmation: UserConfirmation = .notConfirmed
    ) async throws -> CommitResult {
        let prepared = try await coordinator.prepare(command: command)
        return try await coordinator.commit(prepared, confirmation: confirmation)
    }
}
