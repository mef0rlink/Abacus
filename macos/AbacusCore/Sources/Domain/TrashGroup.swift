import Foundation

public struct TrashMember: Sendable, Equatable, Hashable, Codable {
    public enum Kind: String, Sendable, Codable { case transaction, budget, category }
    public let kind: Kind
    public let id: String

    public init(kind: Kind, id: String) {
        self.kind = kind
        self.id = id
    }
}

/// A deletion is grouped so dependent records can be restored atomically.
/// Purging a group revokes restoration while immutable financial facts stay for
/// audit and recomputation.
public struct TrashGroup: Sendable, Equatable, Identifiable, Codable {
    public let id: String
    public let members: [TrashMember]
    public let deletedAt: Date
    public let purgeAfter: Date

    public init(id: String, members: [TrashMember], deletedAt: Date, purgeAfter: Date) {
        self.id = id
        self.members = members
        self.deletedAt = deletedAt
        self.purgeAfter = purgeAfter
    }

    public func isRestorable(at now: Date) -> Bool { now < purgeAfter }
}

public struct RestoreCategoryCommand: Sendable, Equatable {
    public let id: String
    public let categoryID: String
    public let recordedAt: Date

    public init(id: String, categoryID: String, recordedAt: Date) {
        self.id = id
        self.categoryID = categoryID
        self.recordedAt = recordedAt
    }
}

public struct PurgeTrashCommand: Sendable, Equatable {
    public let id: String
    public let groupIDs: [String]
    public let recordedAt: Date

    public init(id: String, groupIDs: [String], recordedAt: Date) {
        self.id = id
        self.groupIDs = groupIDs
        self.recordedAt = recordedAt
    }
}

public struct DeleteExpenseCommand: Sendable, Equatable {
    public let id: String
    public let expenseID: String
    public let recordedAt: Date

    public init(id: String, expenseID: String, recordedAt: Date) {
        self.id = id
        self.expenseID = expenseID
        self.recordedAt = recordedAt
    }
}

public struct RestoreExpenseCommand: Sendable, Equatable {
    public let id: String
    public let expenseID: String
    public let recordedAt: Date
    public let settlementRecoverySelections: [SettlementRecoverySelection]

    public init(id: String, expenseID: String, recordedAt: Date,
                settlementRecoverySelections: [SettlementRecoverySelection] = []) {
        self.id = id
        self.expenseID = expenseID
        self.recordedAt = recordedAt
        self.settlementRecoverySelections = settlementRecoverySelections
    }
}

public struct PlannedTransactionState: Sendable, Equatable {
    public let id: String
    public let deletedAt: Date?

    public init(id: String, deletedAt: Date?) {
        self.id = id
        self.deletedAt = deletedAt
    }
}

public struct DeleteBudgetCommand: Sendable, Equatable {
    public let id: String
    public let budgetID: String
    public let recordedAt: Date

    public init(id: String, budgetID: String, recordedAt: Date) {
        self.id = id
        self.budgetID = budgetID
        self.recordedAt = recordedAt
    }
}

public struct RestoreBudgetCommand: Sendable, Equatable {
    public let id: String
    public let budgetID: String
    public let recordedAt: Date
    public let recoverySelections: [SettlementRecoverySelection]

    public init(id: String, budgetID: String, recordedAt: Date,
                recoverySelections: [SettlementRecoverySelection] = []) {
        self.id = id
        self.budgetID = budgetID
        self.recordedAt = recordedAt
        self.recoverySelections = recoverySelections
    }
}
