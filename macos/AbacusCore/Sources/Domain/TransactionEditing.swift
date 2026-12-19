import Foundation

public struct EditExpenseCommand: Sendable, Equatable {
    public let id: String
    public let expenseID: String
    public let amount: Money
    public let occurredAt: Date
    public let recordedAt: Date
    public let category: CategorySnapshot
    public let budgetIDs: [String]
    public let note: String?
    public let settlementRecoverySelections: [SettlementRecoverySelection]

    public init(id: String, expenseID: String, amount: Money, occurredAt: Date,
                recordedAt: Date, category: CategorySnapshot = .uncategorized,
                budgetIDs: [String] = [], note: String? = nil,
                settlementRecoverySelections: [SettlementRecoverySelection] = []) {
        self.id = id
        self.expenseID = expenseID
        self.amount = amount
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
        self.category = category
        self.budgetIDs = budgetIDs
        self.note = note
        self.settlementRecoverySelections = settlementRecoverySelections
    }
}

public struct PlannedExpenseLinksReplacement: Sendable, Equatable {
    public let expenseID: String
    public let links: [ExpenseBudgetLink]

    public init(expenseID: String, links: [ExpenseBudgetLink]) {
        self.expenseID = expenseID
        self.links = links
    }
}

/// Explicit source for withdrawing an income's allocations and downstream funds.
public struct IncomeRecoverySelection: Sendable, Equatable, Codable {
    public let rootLotID: String
    public let poolID: String
    public let lotID: String
    public let amount: Money
    public let isAlternative: Bool
    public init(rootLotID: String, poolID: String, lotID: String, amount: Money, isAlternative: Bool = false) {
        self.rootLotID = rootLotID; self.poolID = poolID; self.lotID = lotID
        self.amount = amount; self.isAlternative = isAlternative
    }
}

public struct DeleteTransactionCommand: Sendable, Equatable {
    public let id: String
    public let transactionID: String
    public let recordedAt: Date
    public let incomeRecoverySelections: [IncomeRecoverySelection]
    public let settlementRecoverySelections: [SettlementRecoverySelection]
    public init(id: String, transactionID: String, recordedAt: Date,
                incomeRecoverySelections: [IncomeRecoverySelection] = [],
                settlementRecoverySelections: [SettlementRecoverySelection] = []) {
        self.id = id; self.transactionID = transactionID; self.recordedAt = recordedAt
        self.incomeRecoverySelections = incomeRecoverySelections
        self.settlementRecoverySelections = settlementRecoverySelections
    }
}

public struct RestoreTransactionCommand: Sendable, Equatable {
    public let id: String
    public let transactionID: String
    public let recordedAt: Date
    public init(id: String, transactionID: String, recordedAt: Date) {
        self.id = id; self.transactionID = transactionID; self.recordedAt = recordedAt
    }
}

public struct EditTransactionCommand: Sendable, Equatable {
    public let id: String
    public let transactionID: String
    public let amount: Money
    public let occurredAt: Date
    public let recordedAt: Date
    public let category: CategorySnapshot
    public let note: String?
    public let incomeAllocations: [IncomeAllocationTarget]
    public let incomeRecoverySelections: [IncomeRecoverySelection]
    public let settlementRecoverySelections: [SettlementRecoverySelection]
    public init(id: String, transactionID: String, amount: Money, occurredAt: Date, recordedAt: Date,
                category: CategorySnapshot = .uncategorized, note: String? = nil,
                incomeAllocations: [IncomeAllocationTarget] = [],
                incomeRecoverySelections: [IncomeRecoverySelection] = [],
                settlementRecoverySelections: [SettlementRecoverySelection] = []) {
        self.id = id; self.transactionID = transactionID; self.amount = amount
        self.occurredAt = occurredAt; self.recordedAt = recordedAt; self.category = category; self.note = note
        self.incomeAllocations = incomeAllocations; self.incomeRecoverySelections = incomeRecoverySelections
        self.settlementRecoverySelections = settlementRecoverySelections
    }
}

public struct PlannedIncomeAllocationsReplacement: Sendable, Equatable {
    public let incomeID: String
    public let allocations: [IncomeAllocation]
    public init(incomeID: String, allocations: [IncomeAllocation]) {
        self.incomeID = incomeID; self.allocations = allocations
    }
}

public struct IncomeRecoveryAudit: Sendable, Equatable, Codable {
    public let incomeID: String
    public let rootLotID: String
    public let sourcePoolID: String
    public let sourceLotID: String
    public let amount: Money
    public let isAlternative: Bool
    public let hops: [RecoveryAllocation.TransferHop]
}

public struct IncomeSourceCandidate: Sendable, Equatable, Identifiable {
    public let rootLotID: String
    public let poolID: String
    public let lotID: String
    public let available: Money
    public let isAlternative: Bool
    public var id: String { "\(rootLotID)#\(lotID)#\(isAlternative)" }
}

public enum IncomeSourceResolver {
    public static func roots(snapshot: LedgerSnapshot, incomeID: String) throws -> [FundLot] {
        guard let operation = snapshot.transactionOperationIDs[incomeID] else {
            throw LedgerInputViolation.emptyIdentifier(field: "income.originOperation")
        }
        let operations = Set(snapshot.incomeOperationIDs[incomeID] ?? [operation])
        return snapshot.lots.filter { operations.contains($0.originOperationID) && $0.parentLotID == nil
            && $0.originalAmount > (snapshot.incomeRetractions[$0.id] ?? .zero) }
    }

    public static func candidates(snapshot: LedgerSnapshot, incomeID: String) throws -> [IncomeSourceCandidate] {
        let roots = try roots(snapshot: snapshot, incomeID: incomeID)
        let index = Dictionary(uniqueKeysWithValues: snapshot.lots.map { ($0.id, $0) })
        let remaining = try Dictionary(uniqueKeysWithValues: snapshot.lots.map {
            ($0.id, try LedgerCalculator.lotRemaining(lotID: $0.id, movements: snapshot.movements))
        })
        var result: [IncomeSourceCandidate] = []
        for root in roots {
            func isDescendant(_ lot: FundLot) -> Bool {
                var current: FundLot? = lot
                var seen = Set<String>()
                while let node = current, seen.insert(node.id).inserted {
                    if node.id == root.id { return true }
                    current = node.parentLotID.flatMap { index[$0] }
                }
                return false
            }
            let family = snapshot.lots.filter(isDescendant)
            let holders = Set(family.map(\.poolID)).union([LedgerPoolIDs.savings, LedgerPoolIDs.unallocated])
            for lot in snapshot.lots where holders.contains(lot.poolID) {
                let positive = max(try LedgerCalculator.poolBalance(poolID: lot.poolID, postings: snapshot.postings), .zero)
                let available = min(remaining[lot.id] ?? .zero, positive)
                guard available.isPositive else { continue }
                result.append(IncomeSourceCandidate(rootLotID: root.id, poolID: lot.poolID,
                    lotID: lot.id, available: available, isAlternative: !isDescendant(lot)))
            }
        }
        return result
    }
}
