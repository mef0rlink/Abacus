import Foundation
import Testing

@testable import AbacusCore

/// P4 rule-layer coverage: FIFO by real write order, multi-source split, deficit
/// chains, credit root preservation, refund release and compensation rules, plus
/// the builder's defensive validation.
@Suite("P4 来源追踪与退款释放")
struct P4ProvenanceTests {
    // MARK: - Builders

    private func pool(_ id: String, budgetID: String? = nil, kind: PoolKind = .budget) throws -> Pool {
        try Pool(id: id, kind: kind, budgetID: budgetID)
    }

    private func posting(_ id: String, _ poolID: String, _ cents: Int64, _ date: LocalDate) throws -> Posting {
        try P1.posting(id: id, poolID: poolID, delta: Money(cents: cents), date: date)
    }

    private func lot(
        _ id: String,
        _ poolID: String,
        _ cents: Int64,
        issuedOn: LocalDate = P1.date(2026, 1, 1),
        parent: String? = nil,
        origin: String = "op-origin"
    ) throws -> FundLot {
        try FundLot(
            id: id,
            poolID: poolID,
            originalAmount: Money(cents: cents),
            originOperationID: origin,
            parentLotID: parent,
            issuedOn: issuedOn
        )
    }

    private func movement(
        _ id: String,
        lot: String?,
        _ poolID: String,
        _ kind: LotMovementKind,
        _ cents: Int64,
        date: LocalDate = P1.date(2026, 1, 1),
        operation: String = "op-origin",
        source: String? = nil,
        reverses: String? = nil,
        expense: String? = nil,
        deficitID: String? = nil
    ) throws -> LotMovement {
        try LotMovement(
            id: id,
            lotID: lot,
            poolID: poolID,
            operationID: operation,
            kind: kind,
            amount: Money(cents: cents),
            effectiveDate: date,
            sourceMovementID: source,
            reversesMovementID: reverses,
            consumedExpenseID: expense,
            deficitID: deficitID
        )
    }

    private func builder(
        pools: [Pool],
        postings: [Posting] = [],
        lots: [FundLot] = [],
        movements: [LotMovement] = []
    ) throws -> ProvenanceBuilder {
        try ProvenanceBuilder(
            snapshot: LedgerSnapshot(
                revision: LedgerRevision(1),
                pools: pools,
                postings: postings,
                lots: lots,
                movements: movements
            ),
            idPrefix: "t-",
            currentOperationID: "op-test",
            planning: false
        )
    }

    private func assertConserves(
        _ builder: ProvenanceBuilder,
        pools: [Pool],
        postings: [Posting]
    ) throws {
        let (lots, movements) = try builder.toFinal()
        try LedgerInvariants.validateDerivedBalances(pools: pools, postings: postings, lots: lots, movements: movements)
        try LedgerInvariants.validatePoolLotConsistency(
            pools: pools,
            postings: postings,
            lots: lots,
            movements: movements
        )
    }

    // MARK: - FIFO

    @Test("FIFO 按真实写入序消费，不按 issuedOn/effectiveDate")
    func fifoFollowsWriteOrderNotDates() throws {
        // Lot A is written first but carries a later date; B is written second with
        // an earlier date. FIFO must still consume A first.
        let a = try lot("lot-a", "p", 10_000, issuedOn: P1.date(2026, 3, 1))
        let b = try lot("lot-b", "p", 10_000, issuedOn: P1.date(2026, 1, 1))
        let issueA = try movement("mv-a", lot: "lot-a", "p", .issue, 10_000, date: P1.date(2026, 3, 1))
        let issueB = try movement("mv-b", lot: "lot-b", "p", .issue, 10_000, date: P1.date(2026, 1, 1))
        var subject = try builder(
            pools: [try pool("p", budgetID: "b")],
            lots: [a, b],
            movements: [issueA, issueB]
        )
        try subject.debit(poolID: "p", amount: Money(cents: 15_000), effectiveDate: P1.date(2026, 4, 1), consumedExpenseID: "e1")

        let consumes = subject.movements.filter { $0.kind == .consume }
        #expect(consumes.map(\.lotID) == ["lot-a", "lot-b"])
        #expect(consumes.map(\.amount) == [Money(cents: -10_000), Money(cents: -5_000)])
        #expect(try subject.lotRemaining(lotID: "lot-a") == .zero)
        #expect(try subject.lotRemaining(lotID: "lot-b") == Money(cents: 5_000))
    }

    // MARK: - Multi-source transfer

    @Test("转移多来源不合成：每个 slice 单 parent 且保留根")
    func transferSplitsWithoutMerging() throws {
        let a = try lot("lot-a", "src", 6_000, origin: "op-a")
        let b = try lot("lot-b", "src", 4_000, origin: "op-b")
        let issueA = try movement("mv-a", lot: "lot-a", "src", .issue, 6_000, operation: "op-a")
        let issueB = try movement("mv-b", lot: "lot-b", "src", .issue, 4_000, operation: "op-b")
        var subject = try builder(
            pools: [try pool("src", budgetID: "b1"), try pool("dst", budgetID: "b2")],
            lots: [a, b],
            movements: [issueA, issueB]
        )
        try subject.transfer(
            sourcePoolID: "src",
            destinationPoolID: "dst",
            amount: Money(cents: 8_000),
            effectiveDate: P1.date(2026, 2, 1)
        )

        let outs = subject.movements.filter { $0.kind == .transferOut }
        #expect(outs.map(\.amount) == [Money(cents: -6_000), Money(cents: -2_000)])

        let children = subject.lots.filter { $0.parentLotID != nil }
        #expect(children.count == 2)
        #expect(children.map(\.parentLotID) == ["lot-a", "lot-b"])
        #expect(children.map(\.originalAmount) == [Money(cents: 6_000), Money(cents: 2_000)])
        #expect(children.map(\.originOperationID) == ["op-a", "op-b"])
        #expect(children.allSatisfy { $0.parentLotID != nil })
    }

    @Test("转移部分填缺口时剩余按 slice FIFO 归属，不从第一个 slice 重取")
    func transferIntoDeficitKeepsSliceAttribution() throws {
        let a = try lot("lot-a", "src", 6_000, origin: "op-a")
        let b = try lot("lot-b", "src", 6_000, origin: "op-b")
        let issueA = try movement("mv-a", lot: "lot-a", "src", .issue, 6_000, operation: "op-a")
        let issueB = try movement("mv-b", lot: "lot-b", "src", .issue, 6_000, operation: "op-b")
        // Destination already has an uncovered 100 元 gap.
        let gap = try movement("gap-d", lot: nil, "dst", .deficit, 10_000, expense: "e-d")
        let postings = [
            try posting("ps", "src", 12_000, P1.date(2026, 1, 1)),
            try posting("pd", "dst", -10_000, P1.date(2026, 1, 1)),
        ]
        var subject = try builder(
            pools: [try pool("src", budgetID: "b1"), try pool("dst", budgetID: "b2")],
            postings: postings,
            lots: [a, b],
            movements: [issueA, issueB, gap]
        )
        try subject.transfer(
            sourcePoolID: "src",
            destinationPoolID: "dst",
            amount: Money(cents: 12_000),
            effectiveDate: P1.date(2026, 2, 1)
        )

        let children = subject.lots.filter { $0.poolID == "dst" && $0.parentLotID != nil }
        #expect(children.count == 2)
        // Child A (60) is fully consumed by the gap; child B keeps the 20 remainder.
        #expect(try subject.lotRemaining(lotID: children[0].id) == .zero)
        #expect(try subject.lotRemaining(lotID: children[1].id) == Money(cents: 2_000))
        #expect(children[1].parentLotID == "lot-b")
        #expect(subject.deficits.first(where: { $0.id == "gap-d" })?.outstanding == .zero)
        try assertConserves(subject, pools: [try pool("src", budgetID: "b1"), try pool("dst", budgetID: "b2")], postings: postings + [try posting("pt-o", "src", -12_000, P1.date(2026, 2, 1)), try posting("pt-i", "dst", 12_000, P1.date(2026, 2, 1))])
    }

    // MARK: - Deficits

    @Test("两笔独立缺口跨池不合并，贷入只填本池缺口")
    func independentDeficitsStaySeparate() throws {
        let postings = [
            try posting("p1", "p1", -10_000, P1.date(2026, 1, 1)),
            try posting("p2", "p2", -5_000, P1.date(2026, 1, 1)),
        ]
        var subject = try builder(
            pools: [try pool("p1", budgetID: "b1"), try pool("p2", budgetID: "b2")],
            postings: postings
        )
        try subject.debit(poolID: "p1", amount: Money(cents: 10_000), effectiveDate: P1.date(2026, 1, 1), consumedExpenseID: "e1")
        try subject.debit(poolID: "p2", amount: Money(cents: 5_000), effectiveDate: P1.date(2026, 1, 1), consumedExpenseID: "e2")
        #expect(subject.deficits.count == 2)
        #expect(Set(subject.deficits.map(\.id)).count == 2)
        #expect(subject.deficits.map(\.poolID) == ["p1", "p2"])

        try subject.credit(poolID: "p1", amount: Money(cents: 3_000), effectiveDate: P1.date(2026, 1, 2))
        #expect(subject.deficits.first(where: { $0.poolID == "p1" })?.outstanding == Money(cents: 7_000))
        #expect(subject.deficits.first(where: { $0.poolID == "p2" })?.outstanding == Money(cents: 5_000))
    }

    @Test("贷入先填缺口且不丢根：整笔填缺口也保留 root lot 与精确 consume")
    func creditFillsGapAndKeepsRoot() throws {
        let postings = [try posting("p1", "p", -10_000, P1.date(2026, 1, 1))]
        var subject = try builder(pools: [try pool("p", budgetID: "b")], postings: postings)
        try subject.debit(poolID: "p", amount: Money(cents: 10_000), effectiveDate: P1.date(2026, 1, 1), consumedExpenseID: "e1")
        try subject.credit(poolID: "p", amount: Money(cents: 15_000), effectiveDate: P1.date(2026, 1, 2))

        // Exactly one root lot, preserving the full credit amount.
        let roots = subject.lots.filter { $0.parentLotID == nil }
        #expect(roots.count == 1)
        #expect(roots.first?.originalAmount == Money(cents: 15_000))
        #expect(roots.first?.originOperationID == "op-test")

        // The gap is filled by a consume on that root plus the deficit fill.
        let consumesForExpense = subject.movements.filter { $0.kind == .consume && $0.consumedExpenseID == "e1" }
        #expect(consumesForExpense.count == 1)
        #expect(consumesForExpense.first?.lotID == roots.first?.id)
        #expect(consumesForExpense.first?.amount == Money(cents: -10_000))
        let fills = subject.movements.filter { $0.kind == .deficit && $0.amount.isNegative }
        #expect(fills.count == 1)
        #expect(fills.first?.sourceMovementID == consumesForExpense.first?.id)
        #expect(try subject.lotRemaining(lotID: try #require(roots.first?.id)) == Money(cents: 5_000))
        #expect(subject.deficits.allSatisfy { $0.outstanding == .zero })
        try assertConserves(
            subject,
            pools: [try pool("p", budgetID: "b")],
            postings: postings + [try posting("credit", "p", 15_000, P1.date(2026, 1, 2))]
        )
    }

    // MARK: - Refund release

    private func consumedSnapshot() throws -> (pools: [Pool], postings: [Posting], lots: [FundLot], movements: [LotMovement]) {
        let lot = try self.lot("lot-1", "p", 10_000)
        let issue = try movement("mv-issue", lot: "lot-1", "p", .issue, 10_000)
        let consume = try movement("mv-consume", lot: "lot-1", "p", .consume, -10_000, expense: "e1")
        let postings = [
            try posting("p-issue", "p", 10_000, P1.date(2026, 1, 1)),
            try posting("p-spend", "p", -10_000, P1.date(2026, 1, 1)),
        ]
        return ([try pool("p", budgetID: "b")], postings, [lot], [issue, consume])
    }

    @Test("部分退款精确释放原消费并更新派生余量，重复释放被拒")
    func partialRefundsReleasePrecisely() throws {
        let fixture = try consumedSnapshot()
        var subject = try builder(
            pools: fixture.pools,
            postings: fixture.postings,
            lots: fixture.lots,
            movements: fixture.movements
        )
        // First partial refund 30.
        try subject.refundRelease(poolID: "p", expenseID: "e1", amount: Money(cents: 3_000), effectiveDate: P1.date(2026, 2, 1))
        let release = try #require(subject.movements.first { $0.kind == .release })
        #expect(release.sourceMovementID == "mv-consume")
        #expect(release.amount == Money(cents: 3_000))
        #expect(try subject.lotRemaining(lotID: "lot-1") == Money(cents: 3_000))

        // Second partial refund 20; only the unreleased 70 is available.
        try subject.refundRelease(poolID: "p", expenseID: "e1", amount: Money(cents: 2_000), effectiveDate: P1.date(2026, 2, 2))
        #expect(try subject.lotRemaining(lotID: "lot-1") == Money(cents: 5_000))

        // Asking for more than the remaining 50 must be refused rather than
        // fabricating a new root; the unsatisfied remainder is reported.
        #expect(throws: LedgerInvariantViolation.releaseSourceUnavailable(poolID: "p", expenseID: "e1", requested: Money(cents: 1_000))) {
            try subject.refundRelease(poolID: "p", expenseID: "e1", amount: Money(cents: 6_000), effectiveDate: P1.date(2026, 2, 3))
        }
    }

    @Test("退款释放先填同池其他支出的缺口，并记录真实承担片段")
    func refundFillsOtherExpenseGapFirst() throws {
        // E1 consumed the whole 100 lot; E2 has an uncovered 50 gap.
        let lot = try self.lot("lot-1", "p", 10_000)
        let issue = try movement("mv-issue", lot: "lot-1", "p", .issue, 10_000)
        let consumeE1 = try movement("mv-e1", lot: "lot-1", "p", .consume, -10_000, expense: "e1")
        let gapE2 = try movement("gap-e2", lot: nil, "p", .deficit, 5_000, expense: "e2")
        let postings = [
            try posting("p-issue", "p", 10_000, P1.date(2026, 1, 1)),
            try posting("p-e1", "p", -10_000, P1.date(2026, 1, 1)),
            try posting("p-e2", "p", -5_000, P1.date(2026, 1, 1)),
        ]
        let pools = [try pool("p", budgetID: "b")]
        var subject = try builder(pools: pools, postings: postings, lots: [lot], movements: [issue, consumeE1, gapE2])

        try subject.refundRelease(poolID: "p", expenseID: "e1", amount: Money(cents: 8_000), effectiveDate: P1.date(2026, 2, 1))

        // E2's gap is filled by a consume on the released fragment (real bearer).
        let fillE2Consume = try #require(subject.movements.first { $0.kind == .consume && $0.consumedExpenseID == "e2" })
        #expect(fillE2Consume.lotID == "lot-1")
        #expect(fillE2Consume.amount == Money(cents: -5_000))
        let fillE2 = try #require(subject.movements.first { $0.kind == .deficit && $0.deficitID == "gap-e2" })
        #expect(fillE2.amount == Money(cents: -5_000))
        #expect(fillE2.sourceMovementID == fillE2Consume.id)
        #expect(subject.deficits.allSatisfy { $0.outstanding == .zero })
        // Released 80, 50 re-used for E2, 30 left available.
        #expect(try subject.lotRemaining(lotID: "lot-1") == Money(cents: 3_000))
        try assertConserves(subject, pools: pools, postings: postings + [try posting("p-refund", "p", 8_000, P1.date(2026, 2, 1))])

        // A later refund of E2 releases the *actual* fragment that bore it (the
        // consume created on E1's released lot), proving the chain is precise.
        try subject.refundRelease(poolID: "p", expenseID: "e2", amount: Money(cents: 2_000), effectiveDate: P1.date(2026, 3, 1))
        let releaseE2 = try #require(subject.movements.first { $0.kind == .release && $0.consumedExpenseID == "e2" })
        #expect(releaseE2.sourceMovementID == fillE2Consume.id)
        #expect(try subject.lotRemaining(lotID: "lot-1") == Money(cents: 5_000))
    }

    @Test("无来源可释放时拒绝，不 credit 伪造新根")
    func refundWithoutSourceIsRejected() throws {
        // Inconsistent data: an expense with neither an outstanding gap nor a real
        // consume fragment. The engine must refuse instead of fabricating a root.
        let pools = [try pool("p", budgetID: "b")]
        var subject = try builder(pools: pools)
        #expect(throws: LedgerInvariantViolation.releaseSourceUnavailable(
            poolID: "p",
            expenseID: "e1",
            requested: Money(cents: 5_000)
        )) {
            try subject.refundRelease(poolID: "p", expenseID: "e1", amount: Money(cents: 5_000), effectiveDate: P1.date(2026, 2, 1))
        }
        #expect(subject.lots.isEmpty)

        // A refund that only cancels an unpaid gap does not need a real fragment,
        // and still must not create any lot.
        let gap = try movement("gap-1", lot: nil, "p", .deficit, 5_000, expense: "e2")
        var cancelling = try builder(pools: pools, movements: [gap])
        try cancelling.refundRelease(poolID: "p", expenseID: "e2", amount: Money(cents: 5_000), effectiveDate: P1.date(2026, 2, 1))
        #expect(cancelling.lots.isEmpty)
        #expect(cancelling.deficits.allSatisfy { $0.outstanding == .zero })
    }

    // MARK: - Compensation

    @Test("补偿必须反向、累计不超原额，并更新派生量")
    func compensationRules() throws {
        let fixture = try consumedSnapshot()
        var subject = try builder(
            pools: fixture.pools,
            postings: fixture.postings,
            lots: fixture.lots,
            movements: fixture.movements
        )
        // Opposite direction: consume is negative, compensation is positive.
        try subject.compensate(movementID: "mv-consume", amount: Money(cents: 1_000), effectiveDate: P1.date(2026, 2, 1))
        #expect(try subject.lotRemaining(lotID: "lot-1") == Money(cents: 1_000))

        // Same direction as the consume is rejected.
        #expect(throws: LedgerInvariantViolation.compensationSameDirection(
            movementID: "mv-consume",
            original: Money(cents: -10_000),
            compensation: Money(cents: -1_000)
        )) {
            try subject.compensate(movementID: "mv-consume", amount: Money(cents: -1_000), effectiveDate: P1.date(2026, 2, 2))
        }

        // Cumulative compensation may not exceed the original 100.
        #expect(throws: LedgerInvariantViolation.duplicateCompensation(
            movementID: "mv-consume",
            compensated: Money(cents: 11_000),
            original: Money(cents: 10_000)
        )) {
            try subject.compensate(movementID: "mv-consume", amount: Money(cents: 10_000), effectiveDate: P1.date(2026, 2, 3))
        }
    }

    @Test("补偿 deficit 用 deficit movement，不违反 lot_id 约束")
    func compensationOfDeficitKeepsNilLot() throws {
        let gap = try movement("gap-1", lot: nil, "p", .deficit, 5_000, expense: "e1")
        let pools = [try pool("p", budgetID: "b")]
        var subject = try builder(pools: pools, postings: [try posting("p1", "p", -5_000, P1.date(2026, 1, 1))], movements: [gap])
        try subject.compensate(movementID: "gap-1", amount: Money(cents: -2_000), effectiveDate: P1.date(2026, 2, 1))
        let compensation = try #require(subject.movements.first { $0.reversesMovementID == "gap-1" })
        #expect(compensation.kind == .deficit)
        #expect(compensation.lotID == nil)
        #expect(subject.deficits.first(where: { $0.id == "gap-1" })?.outstanding == Money(cents: 3_000))
    }

    // MARK: - Builder validation

    @Test("Builder 拒绝重复 ID、悬空引用、环、非法符号、超额释放与负值")
    func builderRejectsCorruptProvenance() throws {
        let pools = [try pool("p", budgetID: "b")]

        // Duplicate lot id.
        #expect(throws: LedgerInvariantViolation.duplicateProvenanceID(id: "lot-1")) {
            _ = try self.builder(
                pools: pools,
                lots: [try self.lot("lot-1", "p", 100), try self.lot("lot-1", "p", 100)]
            )
        }

        // Duplicate movement id.
        #expect(throws: LedgerInvariantViolation.duplicateProvenanceID(id: "mv-1")) {
            _ = try self.builder(
                pools: pools,
                lots: [try self.lot("lot-1", "p", 100)],
                movements: [
                    try self.movement("mv-1", lot: "lot-1", "p", .issue, 100),
                    try self.movement("mv-1", lot: "lot-1", "p", .issue, 100),
                ]
            )
        }

        // Dangling movement lot reference.
        #expect(throws: LedgerInvariantViolation.missingProvenanceReference(id: "ghost")) {
            _ = try self.builder(
                pools: pools,
                movements: [try self.movement("mv-1", lot: "ghost", "p", .issue, 100)]
            )
        }

        // Dangling parent reference.
        #expect(throws: LedgerInvariantViolation.missingProvenanceReference(id: "ghost")) {
            _ = try self.builder(
                pools: pools,
                lots: [try self.lot("lot-1", "p", 100, parent: "ghost")]
            )
        }

        // Parent cycle A -> B -> A.
        #expect(throws: LedgerInvariantViolation.missingProvenanceReference(id: "lot-a")) {
            _ = try self.builder(
                pools: pools,
                lots: [
                    try self.lot("lot-a", "p", 100, parent: "lot-b"),
                    try self.lot("lot-b", "p", 100, parent: "lot-a"),
                ]
            )
        }

        // Invalid sign: an issue must be positive.
        #expect(throws: LedgerInvariantViolation.invalidMovementSign(
            movementID: "mv-1",
            kind: .issue,
            amount: Money(cents: -100)
        )) {
            _ = try self.builder(
                pools: pools,
                lots: [try self.lot("lot-1", "p", 100)],
                movements: [try self.movement("mv-1", lot: "lot-1", "p", .issue, -100)]
            )
        }

        // Over-release beyond the consume.
        #expect(throws: LedgerInvariantViolation.releaseExceedsConsume(
            movementID: "mv-rel",
            released: Money(cents: 5_000),
            consumed: Money(cents: 4_000)
        )) {
            _ = try self.builder(
                pools: pools,
                lots: [try self.lot("lot-1", "p", 10_000)],
                movements: [
                    try self.movement("mv-issue", lot: "lot-1", "p", .issue, 10_000),
                    try self.movement("mv-consume", lot: "lot-1", "p", .consume, -4_000, expense: "e1"),
                    try self.movement("mv-rel", lot: "lot-1", "p", .release, 5_000, source: "mv-consume", expense: "e1"),
                ]
            )
        }

        // Negative lot remaining.
        #expect(throws: LedgerInvariantViolation.lotRemainingNegative(lotID: "lot-1", remaining: Money(cents: -500))) {
            _ = try self.builder(
                pools: pools,
                lots: [try self.lot("lot-1", "p", 1_000)],
                movements: [
                    try self.movement("mv-issue", lot: "lot-1", "p", .issue, 1_000),
                    try self.movement("mv-consume", lot: "lot-1", "p", .consume, -1_500, expense: "e1"),
                ]
            )
        }

        // Negative outstanding deficit (over-fill).
        #expect(throws: LedgerInvariantViolation.outstandingDeficitNegative(poolID: "p", deficit: Money(cents: -1_000))) {
            _ = try self.builder(
                pools: pools,
                movements: [
                    try self.movement("gap", lot: nil, "p", .deficit, 5_000, deficitID: "gap"),
                    try self.movement("fill", lot: nil, "p", .deficit, -6_000, deficitID: "gap"),
                ]
            )
        }
    }

    // MARK: - Deficit id independence

    @Test("同一计划内跨池缺口 ID 独立且各自引用")
    func multipleGapsInOnePlanAreDistinct() throws {
        let a = try lot("lot-a", "p1", 20_000)
        let issueA = try movement("mv-a", lot: "lot-a", "p1", .issue, 20_000)
        var subject = try builder(
            pools: [try pool("p1", budgetID: "b1"), try pool("p2", budgetID: "b2")],
            postings: [
                try posting("pa", "p1", 20_000, P1.date(2026, 1, 1)),
                try posting("pb", "p2", 0, P1.date(2026, 1, 1)),
            ],
            lots: [a],
            movements: [issueA]
        )
        try subject.debit(poolID: "p1", amount: Money(cents: 30_000), effectiveDate: P1.date(2026, 2, 1), consumedExpenseID: "e1")
        try subject.debit(poolID: "p2", amount: Money(cents: 4_000), effectiveDate: P1.date(2026, 2, 1), consumedExpenseID: "e2")
        let gaps = subject.deficits
        #expect(gaps.count == 2)
        #expect(Set(gaps.map(\.id)).count == 2)
        #expect(gaps.map(\.consumedExpenseID) == ["e1", "e2"])
        // Both gaps are referenced by their own positive deficit movements.
        let positive = subject.movements.filter { $0.kind == .deficit && $0.amount.isPositive }
        #expect(Set(positive.compactMap(\.deficitID)) == Set(gaps.map(\.id)))
    }
}
