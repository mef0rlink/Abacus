import Foundation

/// The three pool kinds (architecture §4).
///
/// Savings and unallocated balances must stay `>= 0`; a budget pool is allowed to
/// go negative after the user confirms an overdraft.
public enum PoolKind: String, Sendable, Hashable, Codable, CaseIterable {
    case budget
    case savings
    case unallocated

    /// Savings and unallocated pools may never hold a negative balance.
    public var requiresNonNegativeBalance: Bool {
        self == .savings || self == .unallocated
    }
}

/// A fund pool. Balances are never stored on the pool — they are derived from
/// postings (architecture §4/§5).
public struct Pool: Sendable, Hashable, Codable, Identifiable {
    public let id: String
    public let kind: PoolKind
    /// Set iff `kind == .budget`.
    public let budgetID: String?

    public init(id: String, kind: PoolKind, budgetID: String? = nil) throws {
        guard !id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "pool.id") }
        switch kind {
        case .budget:
            guard let budgetID, !budgetID.isEmpty else {
                throw LedgerInputViolation.budgetPoolRequiresBudgetID(poolID: id)
            }
        case .savings, .unallocated:
            guard budgetID == nil else {
                throw LedgerInputViolation.nonBudgetPoolHasBudgetID(poolID: id, budgetID: budgetID ?? "")
            }
        }
        self.id = id
        self.kind = kind
        self.budgetID = budgetID
    }
}

/// One slice of an income split (architecture §5, requirements §5.3).
///
/// Every slice is strictly positive and all slices must sum exactly to the income
/// amount before the plan can be built.
public struct IncomeAllocation: Sendable, Hashable, Codable {
    public let incomeID: String
    public let poolID: String
    public let amount: Money

    public init(incomeID: String, poolID: String, amount: Money) throws {
        guard !incomeID.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "allocation.incomeID") }
        guard !poolID.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "allocation.poolID") }
        guard amount.isPositive else {
            throw LedgerError.invariant(.allocationAmountNotPositive(amount))
        }
        self.incomeID = incomeID
        self.poolID = poolID
        self.amount = amount
    }
}

/// An append-only balance fact. `pool balance = SUM(postings.delta)`.
///
/// `delta` is intentionally allowed to be zero or negative; only transaction
/// amounts are required to be positive (architecture §4).
public struct Posting: Sendable, Hashable, Codable, Identifiable {
    public let id: String
    public let operationID: String
    public let poolID: String
    public let delta: Money
    public let effectiveDate: LocalDate
    public let reversesPostingID: String?
    public let settlementID: String?

    public init(
        id: String,
        operationID: String,
        poolID: String,
        delta: Money,
        effectiveDate: LocalDate,
        reversesPostingID: String? = nil,
        settlementID: String? = nil
    ) throws {
        guard !id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "posting.id") }
        guard !operationID.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "posting.operationID") }
        guard !poolID.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "posting.poolID") }
        self.id = id
        self.operationID = operationID
        self.poolID = poolID
        self.delta = delta
        self.effectiveDate = effectiveDate
        self.reversesPostingID = reversesPostingID
        self.settlementID = settlementID
    }
}

/// An immutable source slice. It stores `originalAmount` and origin links only;
/// its remaining amount is **derived** from ``LotMovement`` rows and must never be
/// stored as a writable property (architecture §5).
public struct FundLot: Sendable, Hashable, Codable, Identifiable {
    public let id: String
    public let poolID: String
    public let originalAmount: Money
    public let originOperationID: String
    public let parentLotID: String?
    public let settlementID: String?
    public let issuedOn: LocalDate

    public init(
        id: String,
        poolID: String,
        originalAmount: Money,
        originOperationID: String,
        parentLotID: String? = nil,
        settlementID: String? = nil,
        issuedOn: LocalDate
    ) throws {
        guard !id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "lot.id") }
        guard !poolID.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "lot.poolID") }
        guard !originOperationID.isEmpty else {
            throw LedgerInputViolation.emptyIdentifier(field: "lot.originOperationID")
        }
        guard originalAmount.isPositive else {
            throw LedgerInvariantViolation.lotOriginalAmountNotPositive(lotID: id, amount: originalAmount)
        }
        self.id = id
        self.poolID = poolID
        self.originalAmount = originalAmount
        self.originOperationID = originOperationID
        self.parentLotID = parentLotID
        self.settlementID = settlementID
        self.issuedOn = issuedOn
    }
}

/// Sign direction of a lot movement (architecture §5).
public enum LotMovementKind: String, Sendable, Hashable, Codable, CaseIterable {
    /// Budget issuance / credit — `+`, creates a new lot.
    case issue
    /// Transfer to a child lot — `-` on the parent.
    case transferOut
    /// Transfer from a parent lot — `+` on the child.
    case transferIn
    /// Spending / budget deduction — `-`.
    case consume
    /// Refund / reversal release — `+` against the original consumption.
    case release
    /// Generic correction, positive or negative.
    case compensate
    /// Outstanding gap. `lotID` is `nil`; new gap `+`, fill `-`.
    case deficit

    public var isDeficit: Bool { self == .deficit }
}

/// One movement against a fund lot. `lot remaining = SUM(movements.amount)`.
public struct LotMovement: Sendable, Hashable, Codable, Identifiable {
    public let id: String
    /// `nil` iff `kind == .deficit`.
    public let lotID: String?
    public let poolID: String
    public let operationID: String
    public let kind: LotMovementKind
    public let amount: Money
    public let effectiveDate: LocalDate
    public let postingID: String?
    public let sourceMovementID: String?
    public let reversesMovementID: String?
    public let consumedExpenseID: String?
    public let deficitID: String?

    public init(
        id: String,
        lotID: String?,
        poolID: String,
        operationID: String,
        kind: LotMovementKind,
        amount: Money,
        effectiveDate: LocalDate,
        postingID: String? = nil,
        sourceMovementID: String? = nil,
        reversesMovementID: String? = nil,
        consumedExpenseID: String? = nil,
        deficitID: String? = nil
    ) throws {
        guard !id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "movement.id") }
        guard !poolID.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "movement.poolID") }
        guard !operationID.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "movement.operationID") }
        if kind.isDeficit {
            guard lotID == nil else {
                throw LedgerInvariantViolation.deficitMovementHasLot(movementID: id, lotID: lotID ?? "")
            }
            guard amount != .zero else {
                throw LedgerInvariantViolation.zeroAmountMovement(movementID: id, kind: kind)
            }
        } else {
            guard lotID != nil else {
                throw LedgerInvariantViolation.lotMovementWithoutLot(movementID: id, kind: kind)
            }
            guard amount != .zero else {
                throw LedgerInvariantViolation.zeroAmountMovement(movementID: id, kind: kind)
            }
        }
        self.id = id
        self.lotID = lotID
        self.poolID = poolID
        self.operationID = operationID
        self.kind = kind
        self.amount = amount
        self.effectiveDate = effectiveDate
        self.postingID = postingID
        self.sourceMovementID = sourceMovementID
        self.reversesMovementID = reversesMovementID
        self.consumedExpenseID = consumedExpenseID
        self.deficitID = deficitID
    }
}
