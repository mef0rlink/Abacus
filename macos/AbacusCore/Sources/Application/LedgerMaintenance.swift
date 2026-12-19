import Foundation

public struct LedgerMaintenanceResult: Sendable, Equatable {
    public let purgedGroupIDs: [String]
    public let archivedBudgetIDs: [String]
    public init(purgedGroupIDs: [String], archivedBudgetIDs: [String]) {
        self.purgedGroupIDs = purgedGroupIDs; self.archivedBudgetIDs = archivedBudgetIDs
    }
}

/// Startup/unlock maintenance uses the same gated prepare/commit path as user
/// actions. No unlocked snapshot is retained and nothing runs against a locked DB.
public actor LedgerMaintenance {
    // Enabled after the P5 D/E real UI acceptance gates passed.
    public static let automaticArchivingEnabled = true
    private let reader: any LedgerReading
    private let writer: any LedgerWriting
    private let clock: any LedgerClock
    private let autoArchive: Bool
    private var running = false

    public init(reader: any LedgerReading, writer: any LedgerWriting, clock: any LedgerClock,
                autoArchive: Bool = LedgerMaintenance.automaticArchivingEnabled) {
        self.reader = reader; self.writer = writer; self.clock = clock; self.autoArchive = autoArchive
    }

    public func run() async throws -> LedgerMaintenanceResult {
        guard !running else { return LedgerMaintenanceResult(purgedGroupIDs: [], archivedBudgetIDs: []) }
        running = true
        defer { running = false }
        let now = clock.now
        var snapshot = try await reader.ledgerSnapshot()
        let expired = snapshot.trashGroups.filter { !$0.isRestorable(at: now) }.map(\.id).sorted()
        if !expired.isEmpty {
            let id = "maintenance-purge-\(UUID().uuidString)"
            let plan = try await writer.prepare(command: .purgeTrash(PurgeTrashCommand(id: id, groupIDs: expired, recordedAt: now)), idempotencyKey: id)
            _ = try await writer.commit(plan, confirmation: .notConfirmed)
            snapshot = try await reader.ledgerSnapshot()
        }
        var archived: [String] = []
        if autoArchive {
            let today = try LocalDate(date: now)
            let ids = snapshot.budgets.filter { $0.status != .deleted && $0.endDate < today }.map(\.id).sorted()
            for id in ids {
                // Each budget is one atomic command. Re-read after a preceding
                // archive so no plan can silently reuse stale source balances.
                let current = try await reader.ledgerSnapshot()
                guard let budget = current.budgets.first(where: { $0.id == id && $0.status != .deleted }),
                      SettlementResolver.settlement(snapshot: current, budgetID: id, generation: budget.lifecycleGeneration) == nil else { continue }
                let key = "auto-archive-\(id)-g\(budget.lifecycleGeneration)"
                let plan = try await writer.prepare(command: .archiveBudget(ArchiveBudgetCommand(id: key,
                    budgetID: id, occurredAt: now, recordedAt: now)), idempotencyKey: key)
                _ = try await writer.commit(plan, confirmation: .notConfirmed)
                archived.append(id)
            }
        }
        return LedgerMaintenanceResult(purgedGroupIDs: expired, archivedBudgetIDs: archived)
    }
}
