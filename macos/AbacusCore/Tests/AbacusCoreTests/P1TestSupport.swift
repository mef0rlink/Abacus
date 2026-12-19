import Foundation
import Testing

@testable import AbacusCore

/// Small builders shared by the P1 Core tests. Everything here is pure and uses
/// the fixed Asia/Shanghai ledger calendar, so tests stay deterministic.
enum P1 {
    static func date(_ year: Int, _ month: Int, _ day: Int) -> LocalDate {
        LocalDate(year: year, month: month, day: day)!
    }

    static func range(_ start: LocalDate, _ end: LocalDate) throws -> LedgerDateRange {
        try LedgerDateRange(start: start, end: end)
    }

    static func dayRange(_ date: LocalDate) throws -> LedgerDateRange {
        try LedgerDateRange(start: date, end: date)
    }

    /// A deterministic instant at `hour` on the given ledger-local date.
    static func instant(on date: LocalDate, hour: Int = 12) -> Date {
        var components = DateComponents()
        components.year = date.year
        components.month = date.month
        components.day = date.day
        components.hour = hour
        return LedgerTimeZone.calendar.date(from: components)!
    }

    // MARK: - Transactions

    static func expense(
        id: String,
        _ amount: Money,
        on date: LocalDate,
        category: CategorySnapshot = .uncategorized,
        note: String? = nil
    ) throws -> Transaction {
        let at = instant(on: date)
        return try Transaction(
            id: id,
            type: .expense,
            amount: amount,
            occurredAt: at,
            recordedAt: at,
            category: category,
            note: note
        )
    }

    static func income(
        id: String,
        _ amount: Money,
        on date: LocalDate,
        category: CategorySnapshot = .uncategorized
    ) throws -> Transaction {
        let at = instant(on: date)
        return try Transaction(
            id: id,
            type: .income,
            amount: amount,
            occurredAt: at,
            recordedAt: at,
            category: category
        )
    }

    static func refund(
        id: String,
        _ amount: Money,
        on date: LocalDate,
        original: Transaction
    ) throws -> Transaction {
        let at = instant(on: date)
        return try Transaction(
            id: id,
            type: .refund,
            amount: amount,
            occurredAt: at,
            recordedAt: at,
            originalExpenseID: original.id
        )
    }

    // MARK: - Pools / budgets / postings

    static func budgetPool(id: String, budgetID: String) throws -> Pool {
        try Pool(id: id, kind: .budget, budgetID: budgetID)
    }

    static func savingsPool(id: String = "pool-savings") throws -> Pool {
        try Pool(id: id, kind: .savings)
    }

    static func unallocatedPool(id: String = "pool-unallocated") throws -> Pool {
        try Pool(id: id, kind: .unallocated)
    }

    static func budget(
        id: String,
        name: String,
        poolID: String,
        start: LocalDate,
        end: LocalDate,
        status: BudgetStatus = .active
    ) throws -> Budget {
        try Budget(id: id, name: name, poolID: poolID, startDate: start, endDate: end, status: status)
    }

    static func posting(
        id: String,
        operationID: String = "op-1",
        poolID: String,
        delta: Money,
        date: LocalDate,
        settlementID: String? = nil
    ) throws -> Posting {
        try Posting(
            id: id,
            operationID: operationID,
            poolID: poolID,
            delta: delta,
            effectiveDate: date,
            settlementID: settlementID
        )
    }

    // MARK: - P4 opening provenance for hand-built snapshots

    /// P1-era tests build committed snapshots with seed postings but no lots.
    /// After P4 a committed snapshot always carries provenance, so this helper
    /// derives an explicit opening root fragment (or deficit) for every pool that
    /// has postings but no lots yet. It is test fixture setup only; the production
    /// migration reconstructs real per-operation provenance instead.
    static func provenanced(_ snapshot: LedgerSnapshot) throws -> LedgerSnapshot {
        var lots = snapshot.lots
        var movements = snapshot.movements
        let alreadyProvenanced = Set(snapshot.lots.map(\.poolID))

        var poolOrder: [String] = []
        for posting in snapshot.postings where !poolOrder.contains(posting.poolID) {
            poolOrder.append(posting.poolID)
        }

        for poolID in poolOrder where !alreadyProvenanced.contains(poolID) {
            let balance = try LedgerCalculator.poolBalance(poolID: poolID, postings: snapshot.postings)
            guard let first = snapshot.postings.first(where: { $0.poolID == poolID }) else { continue }
            let operationID = "seed-op-\(poolID)"
            if balance.isPositive {
                let lotID = "seed-lot-\(poolID)"
                lots.append(
                    try FundLot(
                        id: lotID,
                        poolID: poolID,
                        originalAmount: balance,
                        originOperationID: operationID,
                        issuedOn: first.effectiveDate
                    )
                )
                movements.append(
                    try LotMovement(
                        id: "seed-mv-\(poolID)",
                        lotID: lotID,
                        poolID: poolID,
                        operationID: operationID,
                        kind: .issue,
                        amount: balance,
                        effectiveDate: first.effectiveDate
                    )
                )
            } else if balance.isNegative {
                let deficit = try balance.negated()
                movements.append(
                    try LotMovement(
                        id: "seed-gap-\(poolID)",
                        lotID: nil,
                        poolID: poolID,
                        operationID: operationID,
                        kind: .deficit,
                        amount: deficit,
                        effectiveDate: first.effectiveDate,
                        deficitID: "seed-gap-\(poolID)"
                    )
                )
            }
        }

        return LedgerSnapshot(
            revision: snapshot.revision,
            pools: snapshot.pools,
            budgets: snapshot.budgets,
            categories: snapshot.categories,
            transactions: snapshot.transactions,
            expenseBudgetLinks: snapshot.expenseBudgetLinks,
            postings: snapshot.postings,
            lots: lots,
            movements: movements
        )
    }

    // MARK: - Committed expense provenance (refund fixtures)

    /// A committed budget issuance plus the consume of one expense, so a later
    /// refund has a real source fragment to release. The returned postings match
    /// the lot math exactly (`issue +amount`, `consume -amount`).
    static func issuedAndConsumedProvenance(
        poolID: String,
        expenseID: String,
        amount: Money,
        issuedOn: LocalDate,
        consumedOn: LocalDate
    ) throws -> (postings: [Posting], lots: [FundLot], movements: [LotMovement]) {
        let lotID = "seed-lot-\(poolID)"
        let lot = try FundLot(
            id: lotID,
            poolID: poolID,
            originalAmount: amount,
            originOperationID: "op-seed-\(poolID)",
            issuedOn: issuedOn
        )
        let issue = try LotMovement(
            id: "seed-mv-\(poolID)",
            lotID: lotID,
            poolID: poolID,
            operationID: "op-seed-\(poolID)",
            kind: .issue,
            amount: amount,
            effectiveDate: issuedOn
        )
        let consume = try LotMovement(
            id: "consume-\(expenseID)",
            lotID: lotID,
            poolID: poolID,
            operationID: "op-\(expenseID)",
            kind: .consume,
            amount: try amount.negated(),
            effectiveDate: consumedOn,
            consumedExpenseID: expenseID
        )
        let postings = [
            try posting(id: "seed-\(poolID)", poolID: poolID, delta: amount, date: issuedOn),
            try posting(id: "spend-\(expenseID)", poolID: poolID, delta: try amount.negated(), date: consumedOn),
        ]
        return (postings, [lot], [issue, consume])
    }

    /// Appends one committed expense (a spend posting and a FIFO consume on the
    /// pool's positive lots) to a provenanced snapshot. The source chain is then
    /// available for a later refund.
    static func addingCommittedExpense(
        to snapshot: LedgerSnapshot,
        poolID: String,
        expenseID: String,
        amount: Money,
        on date: LocalDate
    ) throws -> LedgerSnapshot {
        var postings = snapshot.postings
        postings.append(
            try posting(
                id: "spend-\(expenseID)",
                poolID: poolID,
                delta: try amount.negated(),
                date: date
            )
        )
        var lots = snapshot.lots
        var movements = snapshot.movements
        var remaining = amount
        for index in lots.indices where lots[index].poolID == poolID && remaining.isPositive {
            let available = try LedgerCalculator.lotRemaining(lotID: lots[index].id, movements: movements)
            guard available.isPositive else { continue }
            let take = min(remaining, available)
            movements.append(
                try LotMovement(
                    id: "consume-\(expenseID)-\(index)",
                    lotID: lots[index].id,
                    poolID: poolID,
                    operationID: "op-\(expenseID)",
                    kind: .consume,
                    amount: try take.negated(),
                    effectiveDate: date,
                    consumedExpenseID: expenseID
                )
            )
            remaining = try remaining.subtracting(take)
        }
        guard remaining.isZero else {
            throw LedgerInvariantViolation.recoverySelectionExceedsAvailable(
                lotID: poolID,
                requested: amount,
                available: try amount.subtracting(remaining)
            )
        }
        return LedgerSnapshot(
            revision: snapshot.revision,
            pools: snapshot.pools,
            budgets: snapshot.budgets,
            categories: snapshot.categories,
            transactions: snapshot.transactions,
            expenseBudgetLinks: snapshot.expenseBudgetLinks,
            postings: postings,
            lots: lots,
            movements: movements
        )
    }
}
