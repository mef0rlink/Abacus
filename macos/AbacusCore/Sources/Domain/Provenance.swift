import Foundation

// P4 provenance: the pure, side-effect-free engine that derives fund lots and
// lot movements for every economically meaningful command. It is shared by:
//   * `ImpactPlanner` (Domain) for the live prepare -> commit write path, and
//   * the legacy backfill migration (Application/Infrastructure) that rebuilds
//     provenance for P0–P3 databases which only have postings.
//
// Invariants enforced here (architecture §4/§5/§7):
//   * `lot remaining = SUM(movements.amount)`; nothing stores a writable remaining;
//   * `deficit outstanding = SUM(deficit movements)` and never negative;
//   * `pool balance = SUM(postings.delta) = live lot amount − outstanding deficit`;
//   * every credit issues a full root lot first and then consumes that lot to fill
//     outstanding gaps, so a credit that is entirely used for gaps still keeps its
//     real root and a precise consume/fill chain (architecture §5/§7);
//   * FIFO consumption follows the real write sequence (the snapshot array order,
//     which the store reads `ORDER BY rowid`) plus id, never `accountingDate`;
//   * transfers split into single-parent child lots that inherit the root origin,
//     and every source slice keeps its own share (multi-source never merged);
//   * refunds cancel their own gap first, then release the real consume fragments
//     and route a positive release into other pool gaps before it becomes usable;
//     a repeated partial refund can never release the same fragment twice.

// MARK: - Planned provenance value types (public, part of ChangePlan)

/// Reference to a lot that already exists (committed) or that this very plan
/// creates by index.
public enum LotRef: Sendable, Hashable {
    case existing(String)
    case planned(Int)
}

/// Reference to a movement that already exists (committed) or that this plan
/// creates by index.
public enum MovementRef: Sendable, Hashable {
    case existing(String)
    case planned(Int)
}

/// One immutable lot the plan will append. It has no id: the store mints one
/// inside the transaction, which keeps prepare deterministic and re-derivable.
public struct PlannedLot: Sendable, Equatable {
    public let poolID: String
    public let originalAmount: Money
    /// `nil` for a root issuance.
    public let parentLot: LotRef?
    /// A real committed operation id when the lot inherits an upstream root;
    /// `nil` means "the operation being committed right now".
    public let inheritOriginOperationID: String?
    public let settlementID: String?
    public let issuedOn: LocalDate

    public init(
        poolID: String,
        originalAmount: Money,
        parentLot: LotRef? = nil,
        inheritOriginOperationID: String? = nil,
        settlementID: String? = nil,
        issuedOn: LocalDate
    ) {
        self.poolID = poolID
        self.originalAmount = originalAmount
        self.parentLot = parentLot
        self.inheritOriginOperationID = inheritOriginOperationID
        self.settlementID = settlementID
        self.issuedOn = issuedOn
    }
}

/// One movement the plan will append. `lot == nil` iff `kind == .deficit`.
public struct PlannedMovement: Sendable, Equatable {
    public let lot: LotRef?
    public let poolID: String
    public let kind: LotMovementKind
    public let amount: Money
    public let effectiveDate: LocalDate
    public let sourceMovement: MovementRef?
    public let reversesMovement: MovementRef?
    public let consumedExpenseID: String?
    public let deficitID: String?

    public init(
        lot: LotRef?,
        poolID: String,
        kind: LotMovementKind,
        amount: Money,
        effectiveDate: LocalDate,
        sourceMovement: MovementRef? = nil,
        reversesMovement: MovementRef? = nil,
        consumedExpenseID: String? = nil,
        deficitID: String? = nil
    ) {
        self.lot = lot
        self.poolID = poolID
        self.kind = kind
        self.amount = amount
        self.effectiveDate = effectiveDate
        self.sourceMovement = sourceMovement
        self.reversesMovement = reversesMovement
        self.consumedExpenseID = consumedExpenseID
        self.deficitID = deficitID
    }
}

// MARK: - Engine working values

/// A working lot with its derived remaining amount.
struct EngineLot: Sendable, Equatable {
    var id: String
    var poolID: String
    var originalAmount: Money
    var originOperationID: String
    var parentLotID: String?
    var settlementID: String?
    var issuedOn: LocalDate
    var remaining: Money
    var planned: Bool
}

/// A working movement.
struct EngineMovement: Sendable, Equatable {
    var id: String
    var lotID: String?
    var poolID: String
    var kind: LotMovementKind
    var amount: Money
    var effectiveDate: LocalDate
    var postingID: String?
    var sourceMovementID: String?
    var reversesMovementID: String?
    var consumedExpenseID: String?
    var deficitID: String?
    var planned: Bool
    /// Only meaningful for the legacy backfill: the operation that owns this row.
    var operationID: String?

    init(
        id: String,
        lotID: String?,
        poolID: String,
        kind: LotMovementKind,
        amount: Money,
        effectiveDate: LocalDate,
        postingID: String? = nil,
        sourceMovementID: String? = nil,
        reversesMovementID: String? = nil,
        consumedExpenseID: String? = nil,
        deficitID: String? = nil,
        planned: Bool,
        operationID: String? = nil
    ) {
        self.id = id
        self.lotID = lotID
        self.poolID = poolID
        self.kind = kind
        self.amount = amount
        self.effectiveDate = effectiveDate
        self.postingID = postingID
        self.sourceMovementID = sourceMovementID
        self.reversesMovementID = reversesMovementID
        self.consumedExpenseID = consumedExpenseID
        self.deficitID = deficitID
        self.planned = planned
        self.operationID = operationID
    }

    init(from movement: LotMovement) {
        self.id = movement.id
        self.lotID = movement.lotID
        self.poolID = movement.poolID
        self.kind = movement.kind
        self.amount = movement.amount
        self.effectiveDate = movement.effectiveDate
        self.postingID = movement.postingID
        self.sourceMovementID = movement.sourceMovementID
        self.reversesMovementID = movement.reversesMovementID
        self.consumedExpenseID = movement.consumedExpenseID
        self.deficitID = movement.deficitID
        self.planned = false
        self.operationID = movement.operationID
    }
}

/// One still-outstanding gap of a pool, created when a debit was not fully
/// covered by live lots.
struct DeficitGap: Sendable, Equatable {
    var id: String
    var poolID: String
    var consumedExpenseID: String?
    var outstanding: Money
    var order: Int
}

/// Mutable provenance builder. Every mutation is overflow-checked.
///
/// It is deliberately defensive: a snapshot with duplicate ids, dangling
/// lot/movement/parent references, a parent cycle, an invalid movement sign, an
/// over-release or an over-compensation is rejected with a typed error instead of
/// crashing or silently producing wrong provenance.
struct ProvenanceBuilder {
    /// When planning, new items are marked `planned` and their origin operation is
    /// the marker resolved to "the current operation" at commit time. When running
    /// the legacy backfill, new items carry their real operation id directly.
    static let currentOperationMarker = "$current-operation$"

    private(set) var lots: [EngineLot]
    private(set) var movements: [EngineMovement]
    private(set) var deficits: [DeficitGap]

    let idPrefix: String
    private(set) var currentOperationID: String
    let planning: Bool

    private var nextLot = 0
    private var nextMovement = 0
    private var nextGap = 0

    init(
        snapshot: LedgerSnapshot,
        idPrefix: String,
        currentOperationID: String,
        planning: Bool
    ) throws {
        self.idPrefix = idPrefix
        self.currentOperationID = currentOperationID
        self.planning = planning

        // 1. Lots, rejecting duplicate ids.
        var lotIndexByID: [String: Int] = [:]
        var engineLots: [EngineLot] = []
        engineLots.reserveCapacity(snapshot.lots.count)
        for lot in snapshot.lots {
            guard lotIndexByID[lot.id] == nil else {
                throw LedgerInvariantViolation.duplicateProvenanceID(id: lot.id)
            }
            lotIndexByID[lot.id] = engineLots.count
            engineLots.append(
                EngineLot(
                    id: lot.id,
                    poolID: lot.poolID,
                    originalAmount: lot.originalAmount,
                    originOperationID: lot.originOperationID,
                    parentLotID: lot.parentLotID,
                    settlementID: lot.settlementID,
                    issuedOn: lot.issuedOn,
                    remaining: .zero,
                    planned: false
                )
            )
        }
        self.lots = engineLots

        // 2. Movements, rejecting duplicate ids and dangling lot references.
        var movementByID: [String: EngineMovement] = [:]
        var movementIndexByID: [String: Int] = [:]
        var engineMovements: [EngineMovement] = []
        engineMovements.reserveCapacity(snapshot.movements.count)
        for movement in snapshot.movements {
            guard movementByID[movement.id] == nil else {
                throw LedgerInvariantViolation.duplicateProvenanceID(id: movement.id)
            }
            if let lotID = movement.lotID, lotIndexByID[lotID] == nil {
                throw LedgerInvariantViolation.missingProvenanceReference(id: lotID)
            }
            try Self.validateMovementSign(movement)
            let engine = EngineMovement(from: movement)
            movementByID[movement.id] = engine
            movementIndexByID[movement.id] = engineMovements.count
            engineMovements.append(engine)
        }
        self.movements = engineMovements

        // 3. Cross references: every reference resolves, points *earlier* in write
        // order (so the reversal graph is a time DAG, not a cycle), keeps the
        // declared pool/expense scope and — for a transfer pairing — the exact
        // reversible share relation.
        for (index, movement) in engineMovements.enumerated() {
            if let lotID = movement.lotID,
               let lotIndex = lotIndexByID[lotID],
               engineLots[lotIndex].poolID != movement.poolID {
                throw LedgerInvariantViolation.movementPoolMismatch(
                    movementID: movement.id,
                    poolID: movement.poolID,
                    lotPoolID: engineLots[lotIndex].poolID
                )
            }
            if let sourceID = movement.sourceMovementID {
                guard let original = movementByID[sourceID] else {
                    throw LedgerInvariantViolation.missingProvenanceReference(id: sourceID)
                }
                guard let sourceIndex = movementIndexByID[sourceID], sourceIndex < index else {
                    throw LedgerInvariantViolation.movementReferenceNotEarlier(
                        movementID: movement.id,
                        referenceID: sourceID
                    )
                }
                if movement.kind == .transferIn {
                    let childParent = movement.lotID
                        .flatMap { lotIndexByID[$0] }
                        .flatMap { engineLots[$0].parentLotID }
                    guard original.kind == .transferOut,
                          try original.amount.negated() == movement.amount,
                          childParent == original.lotID else {
                        throw LedgerInvariantViolation.transferPairMismatch(
                            movementID: movement.id,
                            sourceID: sourceID
                        )
                    }
                }
                if movement.kind == .release {
                    guard original.kind == .consume else {
                        throw LedgerInvariantViolation.releaseSourceNotConsume(
                            movementID: movement.id,
                            sourceID: sourceID
                        )
                    }
                    guard original.lotID == movement.lotID,
                          original.poolID == movement.poolID,
                          original.consumedExpenseID == movement.consumedExpenseID else {
                        throw LedgerInvariantViolation.releaseScopeMismatch(
                            movementID: movement.id,
                            sourceID: sourceID
                        )
                    }
                }
            } else if movement.kind == .transferIn {
                // A transfer-in always came from a concrete transfer-out; a missing
                // reference is broken provenance, not something to guess later.
                throw LedgerInvariantViolation.transferInMissingSource(movementID: movement.id)
            }
            if let reverseID = movement.reversesMovementID {
                guard movementByID[reverseID] != nil else {
                    throw LedgerInvariantViolation.missingProvenanceReference(id: reverseID)
                }
                guard let reverseIndex = movementIndexByID[reverseID], reverseIndex < index else {
                    throw LedgerInvariantViolation.movementReferenceNotEarlier(
                        movementID: movement.id,
                        referenceID: reverseID
                    )
                }
            }
        }

        // 4. Parent references, a parent DAG (no cycle, no self-parent), root
        // inheritance and a share that never grows out of thin air.
        try Self.validateLotDAG(lots: engineLots, lotIndexByID: lotIndexByID)
        try Self.validateFragmentShares(lots: engineLots, lotIndexByID: lotIndexByID)

        // 5. Derived remaining per lot.
        var remainingByLot: [String: Money] = [:]
        for movement in engineMovements {
            guard let lotID = movement.lotID else { continue }
            let current = remainingByLot[lotID] ?? .zero
            remainingByLot[lotID] = try current.adding(movement.amount)
        }
        for index in self.lots.indices {
            self.lots[index].remaining = remainingByLot[self.lots[index].id] ?? .zero
        }

        // 6. Reconstruct the outstanding gap of every deficit group from the
        // committed movements (new gap +, fill -). A fill must reference a known
        // gap in the *same pool*; a gap may never go negative and one deficit id can
        // never span two pools.
        var gaps: [DeficitGap] = []
        var indexByID: [String: Int] = [:]
        for movement in engineMovements where movement.kind.isDeficit {
            if movement.amount.isPositive {
                let gapID = movement.deficitID ?? movement.id
                if let index = indexByID[gapID] {
                    guard gaps[index].poolID == movement.poolID else {
                        throw LedgerInvariantViolation.deficitPoolMismatch(
                            deficitID: gapID,
                            expectedPoolID: gaps[index].poolID,
                            movementPoolID: movement.poolID
                        )
                    }
                    gaps[index].outstanding = try gaps[index].outstanding.adding(movement.amount)
                } else {
                    indexByID[gapID] = gaps.count
                    gaps.append(
                        DeficitGap(
                            id: gapID,
                            poolID: movement.poolID,
                            consumedExpenseID: movement.consumedExpenseID,
                            outstanding: movement.amount,
                            order: gaps.count
                        )
                    )
                }
            } else {
                guard let deficitID = movement.deficitID, let index = indexByID[deficitID] else {
                    throw LedgerInvariantViolation.missingProvenanceReference(
                        id: movement.deficitID ?? movement.id
                    )
                }
                guard gaps[index].poolID == movement.poolID else {
                    throw LedgerInvariantViolation.deficitPoolMismatch(
                        deficitID: deficitID,
                        expectedPoolID: gaps[index].poolID,
                        movementPoolID: movement.poolID
                    )
                }
                let updated = try gaps[index].outstanding.adding(movement.amount)
                guard !updated.isNegative else {
                    throw LedgerInvariantViolation.outstandingDeficitNegative(
                        poolID: gaps[index].poolID,
                        deficit: updated
                    )
                }
                gaps[index].outstanding = updated
            }
        }
        self.deficits = gaps

        // 7. Guard rails that only make sense once remaining/gaps are known.
        for lot in self.lots where lot.remaining.isNegative {
            throw LedgerInvariantViolation.lotRemainingNegative(lotID: lot.id, remaining: lot.remaining)
        }
        try Self.validateReleasesAndCompensations(engineMovements)
        // "No share out of thin air": a lot can never derive more than it was
        // issued, and reachability never fabricates extra value.
        for lot in self.lots where lot.remaining > lot.originalAmount {
            throw LedgerInvariantViolation.lotRemainingExceedsOriginal(
                lotID: lot.id,
                remaining: lot.remaining,
                original: lot.originalAmount
            )
        }
    }

    /// A child must inherit its parent's root and may never individually claim more
    /// than the parent ever held. (The *aggregate* of children may legitimately
    /// exceed the parent's original amount once a later compensation reduces one
    /// child's remaining and the parent re-issues the restored share, so only the
    /// per-child share and the derived non-negative remaining are invariants.)
    private static func validateFragmentShares(
        lots: [EngineLot],
        lotIndexByID: [String: Int]
    ) throws {
        for lot in lots {
            guard let parentID = lot.parentLotID, let parentIndex = lotIndexByID[parentID] else { continue }
            let parent = lots[parentIndex]
            guard lot.originOperationID == parent.originOperationID else {
                throw LedgerInvariantViolation.parentOriginMismatch(lotID: lot.id, parentID: parentID)
            }
            guard lot.originalAmount <= parent.originalAmount else {
                throw LedgerInvariantViolation.childShareExceedsParent(
                    lotID: lot.id,
                    parentID: parentID,
                    share: lot.originalAmount,
                    parentShare: parent.originalAmount
                )
            }
        }
    }

    // MARK: - Fact append helpers

    /// Switches the owning operation while replaying a legacy ledger. New lots and
    /// movements appended afterwards are stamped with `operationID`.
    mutating func beginOperation(_ operationID: String) {
        currentOperationID = operationID
    }

    @discardableResult
    private mutating func appendLot(
        poolID: String,
        amount: Money,
        originOperationID: String,
        parentLotID: String?,
        settlementID: String? = nil,
        issuedOn: LocalDate
    ) -> String {
        let id = "\(idPrefix)lot-\(nextLot)"
        nextLot += 1
        lots.append(
            EngineLot(
                id: id,
                poolID: poolID,
                originalAmount: amount,
                originOperationID: originOperationID,
                parentLotID: parentLotID,
                settlementID: settlementID,
                issuedOn: issuedOn,
                remaining: amount,
                planned: planning
            )
        )
        return id
    }

    @discardableResult
    private mutating func appendMovement(
        lotID: String?,
        poolID: String,
        kind: LotMovementKind,
        amount: Money,
        effectiveDate: LocalDate,
        sourceMovementID: String? = nil,
        reversesMovementID: String? = nil,
        consumedExpenseID: String? = nil,
        deficitID: String? = nil
    ) -> String {
        let id = "\(idPrefix)movement-\(nextMovement)"
        nextMovement += 1
        movements.append(
            EngineMovement(
                id: id,
                lotID: lotID,
                poolID: poolID,
                kind: kind,
                amount: amount,
                effectiveDate: effectiveDate,
                postingID: nil,
                sourceMovementID: sourceMovementID,
                reversesMovementID: reversesMovementID,
                consumedExpenseID: consumedExpenseID,
                deficitID: deficitID,
                planned: planning,
                operationID: planning ? nil : currentOperationID
            )
        )
        return id
    }

    // MARK: - Queries

    /// `pool balance = live lot amount − outstanding deficit`.
    func balance(poolID: String) throws -> Money {
        let lotBalance = try lots
            .lazy
            .filter { $0.poolID == poolID }
            .map(\.remaining)
            .reduce(Money.zero) { try $0.adding($1) }
        let deficit = try deficits
            .lazy
            .filter { $0.poolID == poolID }
            .map(\.outstanding)
            .reduce(Money.zero) { try $0.adding($1) }
        return try lotBalance.subtracting(deficit)
    }

    /// How much of one consume movement has already been released, net of any
    /// compensation that reversed a release. Never negative for valid data.
    private func releasedAmount(consumeMovementID: String) throws -> Money {
        var releaseIDs: Set<String> = []
        var total = Money.zero
        for movement in movements where movement.kind == .release && movement.sourceMovementID == consumeMovementID {
            total = try total.adding(movement.amount)
            releaseIDs.insert(movement.id)
        }
        for movement in movements where movement.kind == .compensate {
            guard let reversed = movement.reversesMovementID, releaseIDs.contains(reversed) else { continue }
            total = try total.adding(movement.amount)
        }
        return total
    }

    /// Consumes `amount` from one existing lot and returns the consume movement id.
    @discardableResult
    private mutating func consume(
        lotIndex: Int,
        amount: Money,
        effectiveDate: LocalDate,
        consumedExpenseID: String?,
        deficitID: String?
    ) throws -> String {
        guard amount.isPositive else {
            throw LedgerInvariantViolation.transactionAmountNotPositive(amount)
        }
        let lotID = lots[lotIndex].id
        let poolID = lots[lotIndex].poolID
        let movementID = appendMovement(
            lotID: lotID,
            poolID: poolID,
            kind: .consume,
            amount: try amount.negated(),
            effectiveDate: effectiveDate,
            consumedExpenseID: consumedExpenseID,
            deficitID: deficitID
        )
        lots[lotIndex].remaining = try lots[lotIndex].remaining.subtracting(amount)
        return movementID
    }

    /// Fills `amount` of one outstanding gap using one lot as the real bearer:
    /// appends a consume on that lot (so a later refund can release the actual
    /// fragment) and a deficit fill that references the consume.
    private mutating func fillGap(
        gapIndex: Int,
        fromLotIndex lotIndex: Int,
        amount: Money,
        effectiveDate: LocalDate
    ) throws {
        guard amount.isPositive else {
            throw LedgerInvariantViolation.transactionAmountNotPositive(amount)
        }
        let gap = deficits[gapIndex]
        let consumeID = try consume(
            lotIndex: lotIndex,
            amount: amount,
            effectiveDate: effectiveDate,
            consumedExpenseID: gap.consumedExpenseID,
            deficitID: gap.id
        )
        _ = appendMovement(
            lotID: nil,
            poolID: gap.poolID,
            kind: .deficit,
            amount: try amount.negated(),
            effectiveDate: effectiveDate,
            sourceMovementID: consumeID,
            consumedExpenseID: gap.consumedExpenseID,
            deficitID: gap.id
        )
        deficits[gapIndex].outstanding = try deficits[gapIndex].outstanding.subtracting(amount)
    }

    // MARK: - Credit (issue / income allocation / budget increase / transfer in)

    /// Applies a credit. A full root lot is issued first, so even a credit that is
    /// entirely consumed to fill gaps keeps its real root and a precise chain. The
    /// outstanding gaps are then filled FIFO from that lot; only the remainder stays
    /// available.
    mutating func credit(
        poolID: String,
        amount: Money,
        effectiveDate: LocalDate,
        inheritOriginOperationID: String? = nil
    ) throws {
        guard amount.isPositive else {
            throw LedgerInvariantViolation.transactionAmountNotPositive(amount)
        }
        let lotID = appendLot(
            poolID: poolID,
            amount: amount,
            originOperationID: inheritOriginOperationID ?? currentOperationID,
            parentLotID: nil,
            issuedOn: effectiveDate
        )
        _ = appendMovement(
            lotID: lotID,
            poolID: poolID,
            kind: .issue,
            amount: amount,
            effectiveDate: effectiveDate
        )
        let lotIndex = lots.count - 1
        var remaining = amount
        for index in deficits.indices
        where deficits[index].poolID == poolID && deficits[index].outstanding.isPositive {
            guard remaining.isPositive else { break }
            let take = min(remaining, deficits[index].outstanding)
            try fillGap(gapIndex: index, fromLotIndex: lotIndex, amount: take, effectiveDate: effectiveDate)
            remaining = try remaining.subtracting(take)
        }
    }

    // MARK: - Debit (expense / budget decrease)

    /// Consumes live lots FIFO and records a deficit for any uncovered remainder.
    mutating func debit(
        poolID: String,
        amount: Money,
        effectiveDate: LocalDate,
        consumedExpenseID: String?
    ) throws {
        guard amount.isPositive else {
            throw LedgerInvariantViolation.transactionAmountNotPositive(amount)
        }
        var remaining = amount

        for index in lots.indices
        where lots[index].poolID == poolID && lots[index].remaining.isPositive {
            guard remaining.isPositive else { break }
            let take = min(remaining, lots[index].remaining)
            guard take.isPositive else { continue }
            let movementID = appendMovement(
                lotID: lots[index].id,
                poolID: poolID,
                kind: .consume,
                amount: try take.negated(),
                effectiveDate: effectiveDate,
                consumedExpenseID: consumedExpenseID
            )
            _ = movementID
            lots[index].remaining = try lots[index].remaining.subtracting(take)
            remaining = try remaining.subtracting(take)
        }

        if remaining.isPositive {
            let gapID = "\(idPrefix)gap-\(nextGap)"
            nextGap += 1
            deficits.append(
                DeficitGap(
                    id: gapID,
                    poolID: poolID,
                    consumedExpenseID: consumedExpenseID,
                    outstanding: remaining,
                    order: deficits.count
                )
            )
            _ = appendMovement(
                lotID: nil,
                poolID: poolID,
                kind: .deficit,
                amount: remaining,
                effectiveDate: effectiveDate,
                consumedExpenseID: consumedExpenseID,
                deficitID: gapID
            )
        }
    }

    // MARK: - Transfer

    /// Equal-and-opposite pool transfer. The source is consumed FIFO and each
    /// source slice becomes its own single-parent child lot in the destination;
    /// destination deficits are then filled FIFO from those child lots, so a
    /// multi-source transfer that partly fills a gap keeps each slice's root and
    /// only the true remainder stays available.
    ///
    /// `settlementID` tags every child lot so a later settlement recovery can find
    /// the exact fragments a budget carryover created.
    @discardableResult
    mutating func transfer(
        sourcePoolID: String,
        destinationPoolID: String,
        amount: Money,
        effectiveDate: LocalDate,
        settlementID: String? = nil
    ) throws -> [String] {
        guard sourcePoolID != destinationPoolID else {
            throw LedgerInputViolation.insufficientPoolBalance(
                poolID: sourcePoolID,
                balance: .zero,
                requested: amount
            )
        }
        guard amount.isPositive else {
            throw LedgerInvariantViolation.transactionAmountNotPositive(amount)
        }
        let sourceBalance = try balance(poolID: sourcePoolID)
        let after = try sourceBalance.subtracting(amount)
        guard !after.isNegative else {
            throw LedgerInputViolation.insufficientPoolBalance(
                poolID: sourcePoolID,
                balance: sourceBalance,
                requested: amount
            )
        }

        // 1. Consume the source FIFO, one transferOut per source slice.
        var remaining = amount
        var slices: [(lotID: String, amount: Money, originOperationID: String, outMovementID: String)] = []
        for index in lots.indices
        where lots[index].poolID == sourcePoolID && lots[index].remaining.isPositive {
            guard remaining.isPositive else { break }
            let take = min(remaining, lots[index].remaining)
            guard take.isPositive else { continue }
            let outID = appendMovement(
                lotID: lots[index].id,
                poolID: sourcePoolID,
                kind: .transferOut,
                amount: try take.negated(),
                effectiveDate: effectiveDate
            )
            lots[index].remaining = try lots[index].remaining.subtracting(take)
            slices.append((lots[index].id, take, lots[index].originOperationID, outID))
            remaining = try remaining.subtracting(take)
        }
        guard remaining.isZero else {
            throw LedgerInputViolation.insufficientRecoverableFunds(
                requested: amount,
                available: sourceBalance
            )
        }

        // 2. One child lot per source slice, preserving the single parent/root. The
        // transfer-in precisely references the transfer-out it came from, so the
        // reversible share relation survives and recovery can unwind one hop
        // without guessing.
        var childLotIndices: [Int] = []
        var childLotIDs: [String] = []
        for slice in slices {
            let childID = appendLot(
                poolID: destinationPoolID,
                amount: slice.amount,
                originOperationID: slice.originOperationID,
                parentLotID: slice.lotID,
                settlementID: settlementID,
                issuedOn: effectiveDate
            )
            _ = appendMovement(
                lotID: childID,
                poolID: destinationPoolID,
                kind: .transferIn,
                amount: slice.amount,
                effectiveDate: effectiveDate,
                sourceMovementID: slice.outMovementID
            )
            childLotIndices.append(lots.count - 1)
            childLotIDs.append(childID)
        }

        // 3. Fill destination gaps FIFO from the child lots, slice by slice.
        var childCursor = 0
        for gapIndex in deficits.indices
        where deficits[gapIndex].poolID == destinationPoolID && deficits[gapIndex].outstanding.isPositive {
            guard childCursor < childLotIndices.count else { break }
            let gapRemaining = deficits[gapIndex].outstanding
            var filled = Money.zero
            while filled < gapRemaining && childCursor < childLotIndices.count {
                let lotIndex = childLotIndices[childCursor]
                let available = lots[lotIndex].remaining
                guard available.isPositive else {
                    childCursor += 1
                    continue
                }
                let take = min(try gapRemaining.subtracting(filled), available)
                guard take.isPositive else { break }
                try fillGap(gapIndex: gapIndex, fromLotIndex: lotIndex, amount: take, effectiveDate: effectiveDate)
                filled = try filled.adding(take)
                if lots[lotIndex].remaining.isZero { childCursor += 1 }
            }
        }
        return childLotIDs
    }

    // MARK: - Settlement carryover / return

    /// One explicit settlement-return fragment the planner records for the audit.
    struct SettlementRecoveryLeg: Sendable, Equatable {
        let sourcePoolID: String
        let sourceLotID: String
        let amount: Money
        let isAlternative: Bool
        let originPoolID: String
        let originLotID: String
        let hops: [RecoveryAllocation.TransferHop]
    }

    /// One settlement whose current carried score must move down by `amount`
    /// because the return path unwound its carryover child fragment.
    struct SettlementAdjustment: Sendable, Equatable {
        let settlementID: String
        let amount: Money
    }

    struct SettlementRecoveryResult: Sendable, Equatable {
        let leg: SettlementRecoveryLeg
        let postingLegs: [RecoveryPostingLeg]
        let settlementAdjustments: [SettlementAdjustment]
        /// The lot that now holds the returned value inside the target pool; the
        /// planner consumes it to clear a matching outstanding deficit.
        let targetLotID: String
    }

    /// Returns `amount` of a settlement's carried money from a real fragment back
    /// to its originating budget pool.
    ///
    /// A same-source fragment is walked back along its single-parent lot DAG with
    /// the exact `transferIn`/`transferOut` references; each hop compensates one
    /// real transfer, every intermediate budget nets to zero and any settlement
    /// whose carryover child was unwound has its carried score reduced by that hop.
    /// An explicit alternative is drawn down directly and never claims the original
    /// invalid source. The budget pool receives the value exactly once, and the
    /// engine refuses rather than guessing a broken chain.
    @discardableResult
    mutating func recoverSettlement(
        sourceLotID: String,
        amount: Money,
        targetPoolID: String,
        targetSettlementID: String?,
        targetRootLotID: String? = nil,
        isAlternative: Bool,
        effectiveDate: LocalDate
    ) throws -> SettlementRecoveryResult {
        guard amount.isPositive else {
            throw LedgerInvariantViolation.transactionAmountNotPositive(amount)
        }
        guard let sourceIndex = lots.firstIndex(where: { $0.id == sourceLotID }) else {
            throw LedgerInputViolation.unknownLot(lotID: sourceLotID)
        }
        let sourceAvailable = lots[sourceIndex].remaining
        guard amount <= sourceAvailable else {
            throw LedgerInvariantViolation.settlementSelectionExceedsAvailable(
                lotID: sourceLotID,
                requested: amount,
                available: sourceAvailable
            )
        }

        var hops: [RecoveryAllocation.TransferHop] = []
        var postingLegs: [RecoveryPostingLeg] = []
        var adjustmentByID: [String: Money] = [:]
        var originIndex = sourceIndex
        var targetLotID = sourceLotID

        if !isAlternative {
            var currentIndex = sourceIndex
            var steps = 0
            while targetRootLotID.map({ lots[currentIndex].id != $0 }) ?? (lots[currentIndex].poolID != targetPoolID) {
                let child = lots[currentIndex]
                guard let parentID = child.parentLotID else {
                    throw LedgerInvariantViolation.settlementSelectionNotAllowed(
                        settlementID: targetSettlementID ?? "income",
                        lotID: child.id,
                        poolID: child.poolID
                    )
                }
                guard let parentIndex = lots.firstIndex(where: { $0.id == parentID }) else {
                    throw LedgerInvariantViolation.missingProvenanceReference(id: parentID)
                }
                let inCandidates = movements.filter { $0.lotID == child.id && $0.kind == .transferIn }
                guard inCandidates.count == 1, let transferIn = inCandidates.first else {
                    throw LedgerInvariantViolation.recoveryTransferLinkMissing(lotID: child.id)
                }
                guard let outID = transferIn.sourceMovementID else {
                    throw LedgerInvariantViolation.transferInMissingSource(movementID: transferIn.id)
                }
                guard let outMovement = movements.first(where: { $0.id == outID }) else {
                    throw LedgerInvariantViolation.missingProvenanceReference(id: outID)
                }
                guard outMovement.kind == .transferOut, outMovement.lotID == parentID else {
                    throw LedgerInvariantViolation.transferPairMismatch(
                        movementID: transferIn.id,
                        sourceID: outID
                    )
                }
                let parent = lots[parentIndex]
                try compensate(movementID: transferIn.id, amount: try amount.negated(), effectiveDate: effectiveDate)
                postingLegs.append(
                    RecoveryPostingLeg(
                        poolID: child.poolID,
                        delta: try amount.negated(),
                        kind: .compensate,
                        reversesMovementID: transferIn.id,
                        settlementID: child.settlementID
                    )
                )
                try compensate(movementID: outMovement.id, amount: amount, effectiveDate: effectiveDate)
                postingLegs.append(
                    RecoveryPostingLeg(
                        poolID: parent.poolID,
                        delta: amount,
                        kind: .compensate,
                        reversesMovementID: outMovement.id,
                        settlementID: child.settlementID
                    )
                )
                if let settlementID = child.settlementID {
                    let current = adjustmentByID[settlementID] ?? .zero
                    adjustmentByID[settlementID] = try current.adding(amount)
                }
                hops.append(
                    RecoveryAllocation.TransferHop(
                        childPoolID: child.poolID,
                        childLotID: child.id,
                        parentPoolID: parent.poolID,
                        parentLotID: parent.id,
                        transferInMovementID: transferIn.id,
                        transferOutMovementID: outMovement.id,
                        amount: amount
                    )
                )
                currentIndex = parentIndex
                steps += 1
                guard steps <= lots.count else {
                    throw LedgerInvariantViolation.missingProvenanceReference(id: child.id)
                }
            }
            guard lots[currentIndex].poolID == targetPoolID else {
                throw LedgerInvariantViolation.settlementSelectionNotAllowed(
                    settlementID: targetSettlementID ?? "income",
                    lotID: lots[currentIndex].id,
                    poolID: lots[currentIndex].poolID
                )
            }
            originIndex = currentIndex
            targetLotID = lots[currentIndex].id
        } else {
            // The replacement is never presented as the invalid source: its own
            // history is untouched and only its real bearer is drawn down.
            let outID = appendMovement(
                lotID: sourceLotID,
                poolID: lots[sourceIndex].poolID,
                kind: .transferOut,
                amount: try amount.negated(),
                effectiveDate: effectiveDate
            )
            lots[sourceIndex].remaining = try lots[sourceIndex].remaining.subtracting(amount)
            postingLegs.append(
                RecoveryPostingLeg(
                    poolID: lots[sourceIndex].poolID,
                    delta: try amount.negated(),
                    kind: .transferOut,
                    reversesMovementID: nil,
                    settlementID: targetSettlementID
                )
            )
            let childID = appendLot(
                poolID: targetPoolID,
                amount: amount,
                originOperationID: lots[sourceIndex].originOperationID,
                parentLotID: sourceLotID,
                issuedOn: effectiveDate
            )
            targetLotID = childID
            _ = appendMovement(
                lotID: childID,
                poolID: targetPoolID,
                kind: .transferIn,
                amount: amount,
                effectiveDate: effectiveDate,
                sourceMovementID: outID
            )
            postingLegs.append(
                RecoveryPostingLeg(
                    poolID: targetPoolID,
                    delta: amount,
                    kind: .transferIn,
                    reversesMovementID: nil,
                    settlementID: targetSettlementID
                )
            )
        }

        // The originating budget's own settlement must always move down by the whole
        // returned amount. A same-source walk normally reaches it through the tagged
        // child fragment; an alternative does not, so add the remainder explicitly.
        if let targetSettlementID, (adjustmentByID[targetSettlementID] ?? .zero) < amount {
            adjustmentByID[targetSettlementID] = amount
        }
        let adjustments = adjustmentByID
            .map { SettlementAdjustment(settlementID: $0.key, amount: $0.value) }
            .sorted { $0.settlementID < $1.settlementID }

        return SettlementRecoveryResult(
            leg: SettlementRecoveryLeg(
                sourcePoolID: lots[sourceIndex].poolID,
                sourceLotID: sourceLotID,
                amount: amount,
                isAlternative: isAlternative,
                originPoolID: lots[originIndex].poolID,
                originLotID: lots[originIndex].id,
                hops: hops
            ),
            postingLegs: postingLegs,
            settlementAdjustments: adjustments,
            targetLotID: targetLotID
        )
    }

    /// Refund handling order (architecture §5/§7):
    ///   1. cancel this expense's unpaid deficit in the pool,
    ///   2. release the real consume fragments of the expense, referencing
    ///      `sourceMovementID` so a repeated partial refund can never release the
    ///      same fragment twice,
    ///   3. route the released positive amount into the pool's other outstanding
    ///      gaps first (recording the real bearer), and only the remainder stays
    ///      usable.
    ///
    /// A refund whose amount cannot be traced to a deficit or a real consume
    /// fragment is rejected; the engine never fabricates a new root.
    mutating func refundRelease(
        poolID: String,
        expenseID: String,
        amount: Money,
        effectiveDate: LocalDate
    ) throws {
        guard amount.isPositive else {
            throw LedgerInvariantViolation.transactionAmountNotPositive(amount)
        }
        var remaining = amount

        // 1. Cancel this expense's own outstanding deficits in the pool.
        for index in deficits.indices
        where deficits[index].poolID == poolID
            && deficits[index].consumedExpenseID == expenseID
            && deficits[index].outstanding.isPositive {
            guard remaining.isPositive else { break }
            let take = min(remaining, deficits[index].outstanding)
            guard take.isPositive else { continue }
            _ = appendMovement(
                lotID: nil,
                poolID: poolID,
                kind: .deficit,
                amount: try take.negated(),
                effectiveDate: effectiveDate,
                consumedExpenseID: expenseID,
                deficitID: deficits[index].id
            )
            deficits[index].outstanding = try deficits[index].outstanding.subtracting(take)
            remaining = try remaining.subtracting(take)
        }
        guard remaining.isPositive else { return }

        // 2. Release the expense's real consume fragments FIFO.
        var releasedLots: [Int] = []
        var releaseRemaining = remaining
        for consumeMovement in movements
        where consumeMovement.kind == .consume
            && consumeMovement.poolID == poolID
            && consumeMovement.consumedExpenseID == expenseID {
            guard releaseRemaining.isPositive else { break }
            let consumed = try consumeMovement.amount.negated()
            let already = try releasedAmount(consumeMovementID: consumeMovement.id)
            let available = try consumed.subtracting(already)
            guard available.isPositive else { continue }
            guard let lotID = consumeMovement.lotID,
                  let lotIndex = lots.firstIndex(where: { $0.id == lotID }) else {
                throw LedgerInvariantViolation.missingProvenanceReference(
                    id: consumeMovement.lotID ?? consumeMovement.id
                )
            }
            let take = min(releaseRemaining, available)
            guard take.isPositive else { continue }
            _ = appendMovement(
                lotID: lotID,
                poolID: poolID,
                kind: .release,
                amount: take,
                effectiveDate: effectiveDate,
                sourceMovementID: consumeMovement.id,
                consumedExpenseID: expenseID
            )
            lots[lotIndex].remaining = try lots[lotIndex].remaining.adding(take)
            releasedLots.append(lotIndex)
            releaseRemaining = try releaseRemaining.subtracting(take)
        }
        guard releaseRemaining.isZero else {
            throw LedgerInvariantViolation.releaseSourceUnavailable(
                poolID: poolID,
                expenseID: expenseID,
                requested: releaseRemaining
            )
        }

        // 3. The released positive amount first fills the pool's other gaps.
        var cursor = 0
        for gapIndex in deficits.indices
        where deficits[gapIndex].poolID == poolID && deficits[gapIndex].outstanding.isPositive {
            guard cursor < releasedLots.count else { break }
            let gapRemaining = deficits[gapIndex].outstanding
            var filled = Money.zero
            while filled < gapRemaining && cursor < releasedLots.count {
                let lotIndex = releasedLots[cursor]
                let available = lots[lotIndex].remaining
                guard available.isPositive else {
                    cursor += 1
                    continue
                }
                let take = min(try gapRemaining.subtracting(filled), available)
                guard take.isPositive else { break }
                try fillGap(gapIndex: gapIndex, fromLotIndex: lotIndex, amount: take, effectiveDate: effectiveDate)
                filled = try filled.adding(take)
                if lots[lotIndex].remaining.isZero { cursor += 1 }
            }
        }
    }

    // MARK: - Explicit recovery (same-source unwind / alternative source repayment)

    /// One authoritative pool-balance leg the recovery appends, in execution order.
    /// The planner turns each leg into a real posting of the same operation, so the
    /// operation records the complete path (`+amount`/`−amount` per traversed pool),
    /// not merely the final two net entries.
    struct RecoveryPostingLeg: Sendable, Equatable {
        let poolID: String
        let delta: Money
        let kind: LotMovementKind
        /// The exact original movement this leg compensates, when it is a reversal.
        let reversesMovementID: String?
        var settlementID: String? = nil
    }

    /// Everything one selected fragment contributes: the persistent allocation leg
    /// (with the complete original-movement path) and the ordered posting legs.
    struct RecoveryPlanResult: Sendable, Equatable {
        let allocationLeg: RecoveryAllocation.Leg
        let postingLegs: [RecoveryPostingLeg]
    }

    /// Consumes one explicitly selected fragment and routes its value into
    /// `targetPoolID` to fill the concrete gap `deficitID`, preserving the real
    /// bearer and root.
    ///
    /// Same-source rule (architecture §7/§9): the selected fragment is walked back
    /// along its **single-parent lot DAG** using each child's exact
    /// `transferIn.sourceMovementID`, one real compensation per original
    /// `transferIn`/`transferOut` pair, until the bound invalid source node in the
    /// target pool is reached. The final holder is debited exactly once, every
    /// intermediate pool nets to zero, and the walk never recurses on the account
    /// graph (a pool may legitimately repeat). A broken or missing transfer
    /// reference is rejected instead of being guessed.
    ///
    /// Explicit alternative rule: the selected replacement lot is never presented
    /// as the invalid source. Its own unrelated transfer history is left untouched
    /// and the real bearer is simply drawn down to fill the gap.
    @discardableResult
    mutating func recover(
        sourceLotID: String,
        amount: Money,
        targetPoolID: String,
        expenseID: String,
        deficitID: String,
        invalidSourceLotIDs: [String],
        isAlternative: Bool,
        effectiveDate: LocalDate
    ) throws -> RecoveryPlanResult {
        guard amount.isPositive else {
            throw LedgerInvariantViolation.transactionAmountNotPositive(amount)
        }
        guard let sourceIndex = lots.firstIndex(where: { $0.id == sourceLotID }) else {
            throw LedgerInputViolation.unknownLot(lotID: sourceLotID)
        }
        let available = lots[sourceIndex].remaining
        guard amount <= available else {
            throw LedgerInvariantViolation.recoverySelectionExceedsAvailable(
                lotID: sourceLotID,
                requested: amount,
                available: available
            )
        }
        guard let gapIndex = deficits.firstIndex(where: {
            $0.id == deficitID && $0.poolID == targetPoolID && $0.consumedExpenseID == expenseID
        }) else {
            throw LedgerInvariantViolation.recoveryTargetNotGap(
                targetPoolID: targetPoolID,
                expenseID: expenseID,
                deficitID: deficitID
            )
        }
        guard amount <= deficits[gapIndex].outstanding else {
            throw LedgerInvariantViolation.recoveryGapMismatch(
                expenseID: expenseID,
                unresolved: deficits[gapIndex].outstanding,
                selected: amount
            )
        }

        let boundRoots = Set(invalidSourceLotIDs)
        var hops: [RecoveryAllocation.TransferHop] = []
        var postingLegs: [RecoveryPostingLeg] = []
        var currentIndex = sourceIndex

        if !isAlternative {
            // Iterate the full single-parent chain to the bound invalid source
            // node, never just one hop and never by account recursion.
            var steps = 0
            while !boundRoots.contains(lots[currentIndex].id) {
                let child = lots[currentIndex]
                guard let parentID = child.parentLotID else {
                    throw LedgerInvariantViolation.recoverySourceNotAllowed(
                        lotID: child.id,
                        poolID: child.poolID
                    )
                }
                guard let parentIndex = lots.firstIndex(where: { $0.id == parentID }) else {
                    throw LedgerInvariantViolation.missingProvenanceReference(id: parentID)
                }
                let inCandidates = movements.filter { $0.lotID == child.id && $0.kind == .transferIn }
                guard inCandidates.count == 1, let transferIn = inCandidates.first else {
                    throw LedgerInvariantViolation.recoveryTransferLinkMissing(lotID: child.id)
                }
                guard let outID = transferIn.sourceMovementID else {
                    // Never fall back to "the last transferOut of the parent": the
                    // exact reference is required.
                    throw LedgerInvariantViolation.transferInMissingSource(movementID: transferIn.id)
                }
                guard let outMovement = movements.first(where: { $0.id == outID }) else {
                    throw LedgerInvariantViolation.missingProvenanceReference(id: outID)
                }
                guard outMovement.kind == .transferOut, outMovement.lotID == parentID else {
                    throw LedgerInvariantViolation.transferPairMismatch(
                        movementID: transferIn.id,
                        sourceID: outID
                    )
                }
                let parent = lots[parentIndex]
                try compensate(
                    movementID: transferIn.id,
                    amount: try amount.negated(),
                    effectiveDate: effectiveDate
                )
                postingLegs.append(
                    RecoveryPostingLeg(
                        poolID: child.poolID,
                        delta: try amount.negated(),
                        kind: .compensate,
                        reversesMovementID: transferIn.id
                    )
                )
                try compensate(movementID: outMovement.id, amount: amount, effectiveDate: effectiveDate)
                postingLegs.append(
                    RecoveryPostingLeg(
                        poolID: parent.poolID,
                        delta: amount,
                        kind: .compensate,
                        reversesMovementID: outMovement.id
                    )
                )
                hops.append(
                    RecoveryAllocation.TransferHop(
                        childPoolID: child.poolID,
                        childLotID: child.id,
                        parentPoolID: parent.poolID,
                        parentLotID: parent.id,
                        transferInMovementID: transferIn.id,
                        transferOutMovementID: outMovement.id,
                        amount: amount
                    )
                )
                currentIndex = parentIndex
                steps += 1
                guard steps <= lots.count else {
                    throw LedgerInvariantViolation.missingProvenanceReference(id: child.id)
                }
            }
            // A same-source recovery must restore a node inside the gap's own pool.
            guard lots[currentIndex].poolID == targetPoolID else {
                throw LedgerInvariantViolation.recoverySourceNotAllowed(
                    lotID: lots[currentIndex].id,
                    poolID: lots[currentIndex].poolID
                )
            }
        }

        // Forward the restored / alternative amount from its real origin to the
        // gap's pool and let a real lot consume it to fill the concrete gap.
        let originLotID = lots[currentIndex].id
        let originPoolID = lots[currentIndex].poolID
        let outID = appendMovement(
            lotID: originLotID,
            poolID: originPoolID,
            kind: .transferOut,
            amount: try amount.negated(),
            effectiveDate: effectiveDate,
            consumedExpenseID: expenseID
        )
        lots[currentIndex].remaining = try lots[currentIndex].remaining.subtracting(amount)
        postingLegs.append(
            RecoveryPostingLeg(
                poolID: originPoolID,
                delta: try amount.negated(),
                kind: .transferOut,
                reversesMovementID: nil
            )
        )

        let childID = appendLot(
            poolID: targetPoolID,
            amount: amount,
            originOperationID: lots[currentIndex].originOperationID,
            parentLotID: originLotID,
            issuedOn: effectiveDate
        )
        _ = appendMovement(
            lotID: childID,
            poolID: targetPoolID,
            kind: .transferIn,
            amount: amount,
            effectiveDate: effectiveDate,
            sourceMovementID: outID
        )
        postingLegs.append(
            RecoveryPostingLeg(
                poolID: targetPoolID,
                delta: amount,
                kind: .transferIn,
                reversesMovementID: nil
            )
        )
        let childIndex = lots.count - 1
        // `fillGap` consumes the real child lot and cancels the deficit; the pair
        // nets to zero on the pool balance, so it adds no separate posting leg.
        try fillGap(gapIndex: gapIndex, fromLotIndex: childIndex, amount: amount, effectiveDate: effectiveDate)

        let allocationLeg = RecoveryAllocation.Leg(
            sourcePoolID: lots[sourceIndex].poolID,
            sourceLotID: sourceLotID,
            amount: amount,
            isAlternative: isAlternative,
            originPoolID: originPoolID,
            originLotID: originLotID,
            hops: hops
        )
        return RecoveryPlanResult(allocationLeg: allocationLeg, postingLegs: postingLegs)
    }

    /// Consumes a returned fragment to clear an outstanding deficit created by the
    /// same operation, so a settlement correction does not leave a phantom
    /// unresolved gap behind while its pool balance is already cured.
    mutating func fillDeficit(
        poolID: String,
        consumedExpenseID: String?,
        lotID: String,
        amount: Money,
        effectiveDate: LocalDate
    ) throws {
        guard amount.isPositive else { return }
        guard let gapIndex = deficits.firstIndex(where: {
            $0.poolID == poolID
                && $0.consumedExpenseID == consumedExpenseID
                && $0.outstanding.isPositive
        }) else { return }
        guard let lotIndex = lots.firstIndex(where: { $0.id == lotID }) else {
            throw LedgerInvariantViolation.missingProvenanceReference(id: lotID)
        }
        let take = min(amount, deficits[gapIndex].outstanding)
        guard take.isPositive else { return }
        try fillGap(gapIndex: gapIndex, fromLotIndex: lotIndex, amount: take, effectiveDate: effectiveDate)
    }

    // MARK: - Compensation (reversals, duplicate-guarded)

    /// Appends a generic compensation against an existing movement. The
    /// compensation must point in the opposite direction of the original, its
    /// cumulative absolute amount of one original may never exceed that original,
    /// and the working derived value (lot remaining or gap outstanding) is updated
    /// so the in-memory state matches the appended facts. A deficit original is
    /// reversed with a `deficit` movement (never `compensate` with a nil lot), which
    /// keeps the `(kind = 'deficit') = (lot_id IS NULL)` schema check valid.
    mutating func compensate(
        movementID: String,
        amount: Money,
        effectiveDate: LocalDate
    ) throws {
        guard amount != .zero else {
            throw LedgerInvariantViolation.zeroAmountMovement(movementID: movementID, kind: .compensate)
        }
        guard let original = movements.first(where: { $0.id == movementID }) else {
            throw LedgerInputViolation.unknownMovement(movementID: movementID)
        }
        guard (amount.isNegative) != (original.amount.isNegative) else {
            throw LedgerInvariantViolation.compensationSameDirection(
                movementID: movementID,
                original: original.amount,
                compensation: amount
            )
        }

        var compensated = Money.zero
        for movement in movements where movement.reversesMovementID == movementID {
            let magnitude = movement.amount.isNegative ? try movement.amount.negated() : movement.amount
            compensated = try compensated.adding(magnitude)
        }
        let newMagnitude = amount.isNegative ? try amount.negated() : amount
        let projected = try compensated.adding(newMagnitude)
        let originalMagnitude = original.amount.isNegative ? try original.amount.negated() : original.amount
        guard projected <= originalMagnitude else {
            throw LedgerInvariantViolation.duplicateCompensation(
                movementID: movementID,
                compensated: projected,
                original: originalMagnitude
            )
        }

        if original.kind.isDeficit {
            let deficitID = original.deficitID ?? original.id
            guard let gapIndex = deficits.firstIndex(where: { $0.id == deficitID }) else {
                throw LedgerInvariantViolation.missingProvenanceReference(id: deficitID)
            }
            _ = appendMovement(
                lotID: nil,
                poolID: original.poolID,
                kind: .deficit,
                amount: amount,
                effectiveDate: effectiveDate,
                reversesMovementID: movementID,
                consumedExpenseID: original.consumedExpenseID,
                deficitID: deficitID
            )
            let updated = try deficits[gapIndex].outstanding.adding(amount)
            guard !updated.isNegative else {
                throw LedgerInvariantViolation.outstandingDeficitNegative(
                    poolID: original.poolID,
                    deficit: updated
                )
            }
            deficits[gapIndex].outstanding = updated
        } else {
            guard let lotID = original.lotID,
                  let lotIndex = lots.firstIndex(where: { $0.id == lotID }) else {
                throw LedgerInvariantViolation.missingProvenanceReference(id: original.lotID ?? original.id)
            }
            _ = appendMovement(
                lotID: lotID,
                poolID: original.poolID,
                kind: .compensate,
                amount: amount,
                effectiveDate: effectiveDate,
                reversesMovementID: movementID,
                consumedExpenseID: original.consumedExpenseID,
                deficitID: original.deficitID
            )
            let updated = try lots[lotIndex].remaining.adding(amount)
            guard !updated.isNegative else {
                throw LedgerInvariantViolation.lotRemainingNegative(lotID: lotID, remaining: updated)
            }
            lots[lotIndex].remaining = updated
        }
    }

    /// Removes actual available value from one bound lot, without borrowing FIFO
    /// funds from unrelated roots or making a negative lot.
    mutating func retractLot(lotID: String, amount: Money, effectiveDate: LocalDate) throws {
        guard let index = lots.firstIndex(where: { $0.id == lotID }), amount.isPositive else {
            throw LedgerInputViolation.unknownLot(lotID: lotID)
        }
        guard amount <= lots[index].remaining, amount <= (try Money.sum(lots.filter { $0.poolID == lots[index].poolID }.map(\.remaining)).subtracting(Money.sum(deficits.filter { $0.poolID == lots[index].poolID }.map(\.outstanding)))) else {
            throw LedgerInputViolation.insufficientRecoverableFunds(requested: amount, available: lots[index].remaining)
        }
        _ = appendMovement(lotID: lotID, poolID: lots[index].poolID, kind: .consume,
                           amount: try amount.negated(), effectiveDate: effectiveDate)
        lots[index].remaining = try lots[index].remaining.subtracting(amount)
    }

    // MARK: - Validation

    func lotRemaining(lotID: String) throws -> Money {
        guard let lot = lots.first(where: { $0.id == lotID }) else {
            throw LedgerInputViolation.unknownLot(lotID: lotID)
        }
        return lot.remaining
    }

    private static func validateMovementSign(_ movement: LotMovement) throws {
        switch movement.kind {
        case .issue, .transferIn, .release:
            guard movement.amount.isPositive else {
                throw LedgerInvariantViolation.invalidMovementSign(
                    movementID: movement.id,
                    kind: movement.kind,
                    amount: movement.amount
                )
            }
        case .transferOut, .consume:
            guard movement.amount.isNegative else {
                throw LedgerInvariantViolation.invalidMovementSign(
                    movementID: movement.id,
                    kind: movement.kind,
                    amount: movement.amount
                )
            }
        case .compensate, .deficit:
            guard movement.amount != .zero else {
                throw LedgerInvariantViolation.zeroAmountMovement(movementID: movement.id, kind: movement.kind)
            }
        }
    }

    /// Every parent must resolve, and the parent relation must be acyclic.
    private static func validateLotDAG(lots: [EngineLot], lotIndexByID: [String: Int]) throws {
        var childrenByParent: [Int: [Int]] = [:]
        var inDegree = [Int](repeating: 0, count: lots.count)
        for (index, lot) in lots.enumerated() {
            guard let parentID = lot.parentLotID else { continue }
            guard let parentIndex = lotIndexByID[parentID] else {
                throw LedgerInvariantViolation.missingProvenanceReference(id: parentID)
            }
            childrenByParent[parentIndex, default: []].append(index)
            inDegree[index] += 1
        }
        var ready = lots.indices.filter { inDegree[$0] == 0 }
        var processed = 0
        while let index = ready.first {
            ready.removeFirst()
            processed += 1
            for child in childrenByParent[index] ?? [] {
                inDegree[child] -= 1
                if inDegree[child] == 0 { ready.append(child) }
            }
        }
        guard processed == lots.count else {
            let cyclic = lots.indices.first { inDegree[$0] > 0 }.map { lots[$0].id } ?? "provenance-cycle"
            throw LedgerInvariantViolation.missingProvenanceReference(id: cyclic)
        }
    }

    /// A release may not exceed the consume it reverses; a reversal (compensate or
    /// deficit fill) may not point the same way as, or exceed, the original it
    /// reverses.
    private static func validateReleasesAndCompensations(_ movements: [EngineMovement]) throws {
        let byID = Dictionary(movements.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })

        // Cumulative reversal magnitude per original movement id.
        var reversedByID: [String: Money] = [:]
        for movement in movements {
            guard let reversedID = movement.reversesMovementID else { continue }
            guard let original = byID[reversedID] else {
                throw LedgerInvariantViolation.missingProvenanceReference(id: reversedID)
            }
            guard (movement.amount.isNegative) != (original.amount.isNegative) else {
                throw LedgerInvariantViolation.compensationSameDirection(
                    movementID: movement.id,
                    original: original.amount,
                    compensation: movement.amount
                )
            }
            let magnitude = movement.amount.isNegative ? try movement.amount.negated() : movement.amount
            let current = reversedByID[reversedID] ?? .zero
            reversedByID[reversedID] = try current.adding(magnitude)
        }
        for (reversedID, total) in reversedByID {
            guard let original = byID[reversedID] else { continue }
            let originalMagnitude = original.amount.isNegative ? try original.amount.negated() : original.amount
            guard total <= originalMagnitude else {
                throw LedgerInvariantViolation.duplicateCompensation(
                    movementID: reversedID,
                    compensated: total,
                    original: originalMagnitude
                )
            }
        }

        // Releases must resolve to a consume on the same lot, and the *net* release
        // (releases minus compensations that reverse them) must stay within the
        // consumed amount, mirroring `releasedAmount`.
        var consumeIDByReleaseID: [String: String] = [:]
        var representativeReleaseByConsume: [String: String] = [:]
        var netReleasedByConsume: [String: Money] = [:]
        for movement in movements where movement.kind == .release {
            guard let sourceID = movement.sourceMovementID, let original = byID[sourceID] else {
                throw LedgerInvariantViolation.missingProvenanceReference(
                    id: movement.sourceMovementID ?? movement.id
                )
            }
            guard movement.lotID == original.lotID else {
                throw LedgerInvariantViolation.missingProvenanceReference(id: movement.lotID ?? movement.id)
            }
            consumeIDByReleaseID[movement.id] = sourceID
            representativeReleaseByConsume[sourceID] = movement.id
            let current = netReleasedByConsume[sourceID] ?? .zero
            netReleasedByConsume[sourceID] = try current.adding(movement.amount)
        }
        for movement in movements where movement.kind == .compensate {
            guard let reversedID = movement.reversesMovementID,
                  let consumeID = consumeIDByReleaseID[reversedID] else { continue }
            let current = netReleasedByConsume[consumeID] ?? .zero
            netReleasedByConsume[consumeID] = try current.adding(movement.amount)
        }
        for (consumeID, released) in netReleasedByConsume {
            guard let consume = byID[consumeID] else { continue }
            let consumed = consume.amount.isNegative ? try consume.amount.negated() : consume.amount
            guard released <= consumed else {
                throw LedgerInvariantViolation.releaseExceedsConsume(
                    movementID: representativeReleaseByConsume[consumeID] ?? consumeID,
                    released: released,
                    consumed: consumed
                )
            }
        }
    }

    /// Full post-condition: `pool balance = lotBalance − outstanding deficit`,
    /// no negative lot remaining, no negative deficit and non-negative
    /// savings/unallocated balances.
    func validateBalances(
        snapshot: LedgerSnapshot,
        plannedPostings: [PlannedPosting],
        additionalPools: [Pool]
    ) throws {
        var deltaByPool: [String: Money] = [:]
        for posting in snapshot.postings {
            deltaByPool[posting.poolID, default: .zero] = try deltaByPool[posting.poolID, default: .zero]
                .adding(posting.delta)
        }
        for posting in plannedPostings {
            deltaByPool[posting.poolID, default: .zero] = try deltaByPool[posting.poolID, default: .zero]
                .adding(posting.delta)
        }

        var pools = snapshot.pools
        for extra in additionalPools where !pools.contains(where: { $0.id == extra.id }) {
            pools.append(extra)
        }

        for lot in lots where lot.remaining.isNegative {
            throw LedgerInvariantViolation.lotRemainingNegative(lotID: lot.id, remaining: lot.remaining)
        }
        for gap in deficits where gap.outstanding.isNegative {
            throw LedgerInvariantViolation.outstandingDeficitNegative(
                poolID: gap.poolID,
                deficit: gap.outstanding
            )
        }
        for pool in pools {
            let lotBalance = try lots
                .lazy
                .filter { $0.poolID == pool.id }
                .map(\.remaining)
                .reduce(Money.zero) { try $0.adding($1) }
            let deficit = try deficits
                .lazy
                .filter { $0.poolID == pool.id }
                .map(\.outstanding)
                .reduce(Money.zero) { try $0.adding($1) }
            let postingBalance = deltaByPool[pool.id] ?? .zero
            let expected = try lotBalance.subtracting(deficit)
            guard postingBalance == expected else {
                throw LedgerInvariantViolation.poolLotMismatch(
                    poolID: pool.id,
                    postingBalance: postingBalance,
                    lotBalance: lotBalance,
                    deficit: deficit
                )
            }
            if pool.kind.requiresNonNegativeBalance, postingBalance.isNegative {
                switch pool.kind {
                case .savings:
                    throw LedgerInvariantViolation.savingsPoolNegative(poolID: pool.id, balance: postingBalance)
                case .unallocated:
                    throw LedgerInvariantViolation.unallocatedPoolNegative(poolID: pool.id, balance: postingBalance)
                case .budget:
                    break
                }
            }
        }
    }

    // MARK: - Output conversion

    /// Converts the planned items to index-referenced plan values.
    func toPlanned() -> (lots: [PlannedLot], movements: [PlannedMovement]) {
        let plannedLots = lots.filter(\.planned)
        var lotIndexByID: [String: Int] = [:]
        for (index, lot) in plannedLots.enumerated() { lotIndexByID[lot.id] = index }

        let plannedMovements = movements.filter(\.planned)
        var movementIndexByID: [String: Int] = [:]
        for (index, movement) in plannedMovements.enumerated() { movementIndexByID[movement.id] = index }

        func lotRef(_ id: String?) -> LotRef? {
            guard let id else { return nil }
            if let index = lotIndexByID[id] { return .planned(index) }
            return .existing(id)
        }
        func movementRef(_ id: String?) -> MovementRef? {
            guard let id else { return nil }
            if let index = movementIndexByID[id] { return .planned(index) }
            return .existing(id)
        }

        let lotsOut = plannedLots.map { lot in
            PlannedLot(
                poolID: lot.poolID,
                originalAmount: lot.originalAmount,
                parentLot: lotRef(lot.parentLotID),
                inheritOriginOperationID: lot.originOperationID == Self.currentOperationMarker
                    ? nil
                    : lot.originOperationID,
                settlementID: lot.settlementID,
                issuedOn: lot.issuedOn
            )
        }
        let movementsOut = plannedMovements.map { movement in
            PlannedMovement(
                lot: lotRef(movement.lotID),
                poolID: movement.poolID,
                kind: movement.kind,
                amount: movement.amount,
                effectiveDate: movement.effectiveDate,
                sourceMovement: movementRef(movement.sourceMovementID),
                reversesMovement: movementRef(movement.reversesMovementID),
                consumedExpenseID: movement.consumedExpenseID,
                deficitID: movement.deficitID
            )
        }
        return (lotsOut, movementsOut)
    }

    /// Converts every working lot/movement to concrete rows (legacy backfill).
    func toFinal() throws -> (lots: [FundLot], movements: [LotMovement]) {
        let lotsOut = try lots.map { lot in
            try FundLot(
                id: lot.id,
                poolID: lot.poolID,
                originalAmount: lot.originalAmount,
                originOperationID: lot.originOperationID,
                parentLotID: lot.parentLotID,
                settlementID: lot.settlementID,
                issuedOn: lot.issuedOn
            )
        }
        let movementsOut = try movements.map { movement in
            try LotMovement(
                id: movement.id,
                lotID: movement.lotID,
                poolID: movement.poolID,
                operationID: movement.operationID ?? currentOperationID,
                kind: movement.kind,
                amount: movement.amount,
                effectiveDate: movement.effectiveDate,
                postingID: movement.postingID,
                sourceMovementID: movement.sourceMovementID,
                reversesMovementID: movement.reversesMovementID,
                consumedExpenseID: movement.consumedExpenseID,
                deficitID: movement.deficitID
            )
        }
        return (lotsOut, movementsOut)
    }
}
