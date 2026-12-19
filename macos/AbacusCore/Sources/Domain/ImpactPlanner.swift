import Foundation

/// Compiles a user command into a side-effect-free ``ChangePlan`` against a
/// committed ``LedgerSnapshot`` (architecture §3/§8).
///
/// P1 is deliberately a **pure computation skeleton**: it derives the transaction
/// facts, the full per-budget deductions, the resulting postings, the affected
/// statistics range and the overdraft warnings that must be confirmed. It never
/// reads a database and never writes. Provenance recovery (FIFO lots, deficits,
/// alternative sources) is reserved for P4 and therefore always empty here.
public enum ImpactPlanner {
    // MARK: - Entry point

    /// Prepares a plan. Throws a typed ``LedgerError``/domain violation for bad
    /// input or contradictory facts instead of clamping or partially applying.
    public static func prepare(
        command: LedgerCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        switch command {
        case .recordExpense(let expense):
            return try prepareExpense(expense, snapshot: snapshot)
        case .recordIncome(let income):
            return try prepareIncome(income, snapshot: snapshot)
        case .recordRefund(let refund):
            return try prepareRefund(refund, snapshot: snapshot)
        case .transfer(let transfer):
            return try prepareTransfer(transfer, snapshot: snapshot)
        case .recover(let recovery):
            return try prepareRecovery(recovery, snapshot: snapshot)
        case .createBudget(let budget):
            return try prepareCreateBudget(budget, snapshot: snapshot)
        case .adjustBudget(let adjustment):
            return try prepareAdjustBudget(adjustment, snapshot: snapshot)
        case .archiveBudget(let archive):
            return try prepareArchiveBudget(archive, snapshot: snapshot)
        case .extendBudget(let extend):
            return try prepareExtendBudget(extend, snapshot: snapshot)
        case .linkExpenseBudget(let link):
            return try prepareLinkExpenseBudget(link, snapshot: snapshot)
        case .createCategory(let category):
            return try prepareCreateCategory(category, snapshot: snapshot)
        case .renameCategory(let rename):
            return try prepareRenameCategory(rename, snapshot: snapshot)
        case .deleteCategory(let delete):
            return try prepareDeleteCategory(delete, snapshot: snapshot)
        case .restoreCategory(let restore):
            return try prepareRestoreCategory(restore, snapshot: snapshot)
        case .purgeTrash(let purge):
            return try preparePurgeTrash(purge, snapshot: snapshot)
        case .deleteExpense(let delete):
            return try prepareDeleteExpense(delete, snapshot: snapshot)
        case .restoreExpense(let restore):
            return try prepareRestoreExpense(restore, snapshot: snapshot)
        case .editExpense(let edit):
            return try prepareEditExpense(edit, snapshot: snapshot)
        case .deleteTransaction, .restoreTransaction, .editTransaction:
            return try prepareTransactionHistory(command, snapshot: snapshot)
        case .deleteBudget(let delete):
            return try prepareDeleteBudget(delete, snapshot: snapshot)
        case .restoreBudget(let restore):
            return try prepareRestoreBudget(restore, snapshot: snapshot)
        }
    }

    // MARK: - Fingerprint

    /// A deterministic, collision-free fingerprint of a command, stable for the
    /// same command values. P2 reuses it for idempotency (`same key, same fingerprint`).
    ///
    /// Each field is encoded as a UTF-8 **byte-length prefix** (`<count>:<bytes>`)
    /// instead of a separator such as `|` or `,`. A separator can be forged by a
    /// value that itself contains it (a note or category name containing `|`, or a
    /// budget id containing `,`), which makes two different commands collide; the
    /// length prefix is injective, so distinct commands always get distinct
    /// fingerprints. Optional fields carry an explicit `S`/`N` tag and lists carry
    /// their element count, so the encoding is also self-delimiting.
    ///
    /// P1 deliberately uses this self-contained injective encoding rather than a
    /// cryptographic digest so `AbacusCore` keeps its no-CryptoKit dependency
    /// boundary. P2 may swap the body for a vetted hash (e.g. SHA-256 computed in
    /// the Application/Infrastructure layer) while keeping this signature and the
    /// "same command -> same fingerprint" contract; because P1 keeps the full
    /// fingerprint in `planID` (never a prefix), uniqueness does not rely on the
    /// hash being collision-resistant.
    public static func commandFingerprint(_ command: LedgerCommand) -> String {
        var builder = FingerprintBuilder()
        switch command {
        case .recordExpense(let c):
            builder.field("expense")
            builder.field(c.id)
            builder.money(c.amount)
            builder.date(c.occurredAt)
            builder.date(c.recordedAt)
            builder.optional(c.category.categoryID)
            builder.optional(c.category.name)
            builder.list(c.budgetIDs)
            builder.optional(c.note)
            builder.settlementSelections(c.settlementRecoverySelections)
        case .recordIncome(let c):
            builder.field("income")
            builder.field(c.id)
            builder.money(c.amount)
            builder.date(c.occurredAt)
            builder.date(c.recordedAt)
            builder.optional(c.category.categoryID)
            builder.optional(c.category.name)
            builder.field(Int64(c.allocations.count))
            for allocation in c.allocations {
                builder.field(allocation.poolID)
                builder.money(allocation.amount)
            }
            builder.optional(c.note)
        case .recordRefund(let c):
            builder.field("refund")
            builder.field(c.id)
            builder.money(c.amount)
            builder.date(c.occurredAt)
            builder.date(c.recordedAt)
            builder.field(c.originalExpenseID)
            builder.optional(c.note)
        case .transfer(let c):
            builder.field("transfer")
            builder.field(c.id)
            builder.money(c.amount)
            builder.date(c.occurredAt)
            builder.date(c.recordedAt)
            builder.field(c.sourcePoolID)
            builder.field(c.destinationPoolID)
            builder.optional(c.note)
        case .recover(let c):
            builder.field("recover")
            builder.field(c.id)
            builder.field(c.originalExpenseID)
            builder.field(c.targetPoolID)
            builder.field(c.deficitID)
            builder.field(Int64(c.invalidSourceLotIDs.count))
            for lotID in c.invalidSourceLotIDs {
                builder.field(lotID)
            }
            builder.field(Int64(c.selections.count))
            for selection in c.selections {
                builder.field(selection.poolID)
                builder.field(selection.lotID)
                builder.money(selection.amount)
                builder.field(selection.isAlternative ? "1" : "0")
            }
            builder.date(c.occurredAt)
            builder.date(c.recordedAt)
            builder.optional(c.note)
        case .createBudget(let c):
            builder.field("createBudget")
            builder.field(c.id)
            builder.field(c.name)
            builder.money(c.amount)
            builder.localDate(c.startDate)
            builder.localDate(c.endDate)
            builder.date(c.occurredAt)
            builder.date(c.recordedAt)
        case .adjustBudget(let c):
            builder.field("adjustBudget")
            builder.field(c.id)
            builder.field(c.budgetID)
            builder.optional(c.newName)
            builder.optional(c.newEndDate)
            builder.money(c.amountDelta)
            builder.date(c.occurredAt)
            builder.date(c.recordedAt)
            builder.optional(c.note)
            builder.settlementSelections(c.settlementRecoverySelections)
        case .archiveBudget(let c):
            builder.field("archiveBudget")
            builder.field(c.id)
            builder.field(c.budgetID)
            builder.date(c.occurredAt)
            builder.date(c.recordedAt)
            builder.optional(c.note)
        case .extendBudget(let c):
            builder.field("extendBudget")
            builder.field(c.id)
            builder.field(c.budgetID)
            builder.localDate(c.newEndDate)
            builder.date(c.occurredAt)
            builder.date(c.recordedAt)
            builder.optional(c.note)
            builder.settlementSelections(c.recoverySelections)
        case .linkExpenseBudget(let c):
            builder.field("linkExpenseBudget")
            builder.field(c.id)
            builder.field(c.expenseID)
            builder.field(c.budgetID)
            builder.date(c.occurredAt)
            builder.date(c.recordedAt)
            builder.optional(c.note)
            builder.settlementSelections(c.recoverySelections)
        case .createCategory(let c):
            builder.field("createCategory")
            builder.field(c.id)
            builder.field(c.name)
            builder.optional(c.icon)
            builder.date(c.occurredAt)
            builder.date(c.recordedAt)
        case .renameCategory(let c):
            builder.field("renameCategory")
            builder.field(c.id)
            builder.field(c.categoryID)
            builder.field(c.newName)
            builder.date(c.occurredAt)
            builder.date(c.recordedAt)
        case .deleteCategory(let c):
            builder.field("deleteCategory")
            builder.field(c.id)
            builder.field(c.categoryID)
            builder.date(c.occurredAt)
            builder.date(c.recordedAt)
        case .restoreCategory(let c):
            builder.field("restoreCategory")
            builder.field(c.id)
            builder.field(c.categoryID)
            builder.date(c.recordedAt)
        case .purgeTrash(let c):
            builder.field("purgeTrash")
            builder.field(c.id)
            builder.list(c.groupIDs)
            builder.date(c.recordedAt)
        case .deleteExpense(let c):
            builder.field("deleteExpense")
            builder.field(c.id)
            builder.field(c.expenseID)
            builder.date(c.recordedAt)
        case .restoreExpense(let c):
            builder.field("restoreExpense")
            builder.field(c.id)
            builder.field(c.expenseID)
            builder.date(c.recordedAt)
            builder.settlementSelections(c.settlementRecoverySelections)
        case .editExpense(let c):
            builder.field("editExpense")
            builder.field(c.id)
            builder.field(c.expenseID)
            builder.money(c.amount)
            builder.date(c.occurredAt)
            builder.date(c.recordedAt)
            builder.optional(c.category.categoryID)
            builder.optional(c.category.name)
            builder.list(c.budgetIDs)
            builder.optional(c.note)
            builder.settlementSelections(c.settlementRecoverySelections)
        case .deleteTransaction(let c):
            builder.field("deleteTransaction"); builder.field(c.id); builder.field(c.transactionID)
            builder.date(c.recordedAt); builder.incomeSelections(c.incomeRecoverySelections)
            builder.settlementSelections(c.settlementRecoverySelections)
        case .restoreTransaction(let c):
            builder.field("restoreTransaction"); builder.field(c.id); builder.field(c.transactionID)
            builder.date(c.recordedAt)
        case .editTransaction(let c):
            builder.field("editTransaction"); builder.field(c.id); builder.field(c.transactionID)
            builder.money(c.amount); builder.date(c.occurredAt); builder.date(c.recordedAt)
            builder.optional(c.category.categoryID); builder.optional(c.category.name); builder.optional(c.note)
            builder.field(Int64(c.incomeAllocations.count))
            for allocation in c.incomeAllocations { builder.field(allocation.poolID); builder.money(allocation.amount) }
            builder.incomeSelections(c.incomeRecoverySelections)
            builder.settlementSelections(c.settlementRecoverySelections)
        case .deleteBudget(let c):
            builder.field("deleteBudget")
            builder.field(c.id)
            builder.field(c.budgetID)
            builder.date(c.recordedAt)
        case .restoreBudget(let c):
            builder.field("restoreBudget")
            builder.field(c.id)
            builder.field(c.budgetID)
            builder.date(c.recordedAt)
            builder.settlementSelections(c.recoverySelections)
        }
        return builder.value
    }

    // MARK: - Expense (scenarios A, B, C)

    private static func prepareExpense(
        _ command: ExpenseCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        // Build the statistical fact first: it also resolves accountingDate in the
        // fixed ledger time zone.
        let transaction = try Transaction(
            id: command.id,
            type: .expense,
            amount: command.amount,
            occurredAt: command.occurredAt,
            recordedAt: command.recordedAt,
            category: try resolveCategory(command.category, categories: snapshot.categories),
            note: command.note
        )
        try LedgerInvariants.validateTransactionAmount(transaction.amount)

        var budgetsByID: [String: Budget] = [:]
        for budget in snapshot.budgets { budgetsByID[budget.id] = budget }

        var links: [ExpenseBudgetLink] = []
        var seen = Set<String>()
        for budgetID in command.budgetIDs {
            guard seen.insert(budgetID).inserted else {
                throw LedgerInvariantViolation.duplicateBudgetLink(
                    expenseID: command.id,
                    budgetID: budgetID
                )
            }
            guard let budget = budgetsByID[budgetID] else {
                throw LedgerInputViolation.unknownBudget(budgetID: budgetID)
            }
            guard budget.status != .deleted else {
                throw LedgerInputViolation.deletedBudget(budgetID: budgetID)
            }
            // The expense may only join a budget whose inclusive range contains
            // the expense accounting date (architecture §6).
            try LedgerInvariants.validateBudgetContains(
                budget,
                date: transaction.accountingDate,
                expenseID: command.id
            )
            links.append(
                try ExpenseBudgetLink(
                    expenseID: command.id,
                    budgetID: budgetID,
                    deductedAmount: transaction.amount
                )
            )
        }
        // Each linked budget deducts the full amount exactly once.
        try LedgerInvariants.validateBudgetLinks(expense: transaction, links: links)

        var postings: [PlannedPosting] = []
        var warnings: [OverdraftWarning] = []
        var affectedBudgetIDs: [String] = []
        var affectedPools = Set<String>()

        // Budgets already archived with a positive settlement: the deduction is
        // closed by returning the settlement's carryover in the same operation, so
        // it is never a plain overdraft and must not emit a false warning.
        var archivedBudgetIDs = Set<String>()
        for link in links {
            guard let budget = budgetsByID[link.budgetID] else { continue }
            if let settlement = SettlementResolver.settlement(
                snapshot: snapshot,
                budgetID: budget.id,
                generation: budget.lifecycleGeneration
            ), (try SettlementResolver.netCarriedAmount(snapshot: snapshot, settlement: settlement)).isPositive {
                archivedBudgetIDs.insert(budget.id)
            }
        }

        for link in links {
            guard let budget = budgetsByID[link.budgetID] else { continue }
            guard snapshot.pools.contains(where: { $0.id == budget.poolID }) else {
                throw LedgerInputViolation.unknownPool(poolID: budget.poolID)
            }
            let before = try LedgerCalculator.poolBalance(poolID: budget.poolID, postings: snapshot.postings)
            let after = try LedgerCalculator.remainingAfterDeduction(
                currentBalance: before,
                expenseAmount: transaction.amount
            )
            postings.append(
                PlannedPosting(
                    poolID: budget.poolID,
                    delta: try transaction.amount.negated(),
                    effectiveDate: transaction.accountingDate
                )
            )
            if after.isNegative, !archivedBudgetIDs.contains(budget.id) {
                warnings.append(
                    OverdraftWarning(
                        budgetID: budget.id,
                        budgetName: budget.name,
                        remainingBefore: before,
                        remainingAfter: after,
                        overdraft: try LedgerCalculator.overdraftAmount(balance: after)
                    )
                )
            }
            if affectedPools.insert(budget.poolID).inserted {
                affectedBudgetIDs.append(budget.id)
            }
        }

        var provenance = try ProvenanceBuilder(
            snapshot: snapshot,
            idPrefix: "expense-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker,
            planning: true
        )
        for link in links {
            guard let budget = budgetsByID[link.budgetID] else { continue }
            try provenance.debit(
                poolID: budget.poolID,
                amount: link.deductedAmount,
                effectiveDate: transaction.accountingDate,
                consumedExpenseID: transaction.id
            )
        }

        var settlementCreations: [PlannedSettlementCreation] = []
        var settlementUpdates: [PlannedSettlementUpdate] = []
        var settlementRecoveries: [SettlementRecoveryAudit] = []
        if !command.settlementRecoverySelections.isEmpty, archivedBudgetIDs.isEmpty {
            throw LedgerInputViolation.unknownSettlement(
                settlementID: command.settlementRecoverySelections[0].settlementID
            )
        }
        let affectedSettlementIDs = Set(snapshot.settlements.filter { settlement in
            archivedBudgetIDs.contains(settlement.budgetID) && snapshot.budgets.contains { budget in
                budget.id == settlement.budgetID && budget.lifecycleGeneration == settlement.lifecycleGeneration
            }
        }.map(\.id))
        for selection in command.settlementRecoverySelections where !affectedSettlementIDs.contains(selection.settlementID) {
            throw LedgerInputViolation.unknownSettlement(settlementID: selection.settlementID)
        }
        for budgetID in affectedBudgetIDs where archivedBudgetIDs.contains(budgetID) {
            guard let budget = budgetsByID[budgetID] else { continue }
            guard let settlement = SettlementResolver.settlement(
                snapshot: snapshot,
                budgetID: budget.id,
                generation: budget.lifecycleGeneration
            ) else { continue }
            let effect = try applySettlement(
                provenance: &provenance,
                snapshot: snapshot,
                budget: budget,
                generation: budget.lifecycleGeneration,
                settlementID: settlement.id,
                selections: command.settlementRecoverySelections.filter { $0.settlementID == settlement.id },
                effectiveDate: transaction.accountingDate,
                fillDeficitForExpenseID: transaction.id,
                priorPostings: postings
            )
            postings.append(contentsOf: effect.postings)
            settlementCreations.append(contentsOf: effect.creations)
            settlementUpdates.append(contentsOf: effect.updates)
            settlementRecoveries.append(contentsOf: effect.recoveries)
        }

        return try makePlan(
            command: .recordExpense(command),
            snapshot: snapshot,
            transactions: [transaction],
            expenseBudgetLinks: links,
            postings: postings,
            settlementCreations: settlementCreations,
            settlementUpdates: settlementUpdates,
            settlementRecoveries: settlementRecoveries,
            provenance: provenance,
            affectedStatisticsRange: try dayRange(transaction.accountingDate),
            affectedBudgetIDs: affectedBudgetIDs,
            overdraftWarnings: warnings
        )
    }

    // MARK: - Income (scenario F)

    private static func prepareIncome(
        _ command: IncomeCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        let transaction = try Transaction(
            id: command.id,
            type: .income,
            amount: command.amount,
            occurredAt: command.occurredAt,
            recordedAt: command.recordedAt,
            category: try resolveCategory(command.category, categories: snapshot.categories),
            note: command.note
        )
        try LedgerInvariants.validateTransactionAmount(transaction.amount)

        let allocations = try command.allocations.map { target in
            try IncomeAllocation(incomeID: command.id, poolID: target.poolID, amount: target.amount)
        }
        // Slices must be positive, target known pools and sum exactly to income.
        try LedgerInvariants.validateAllocations(
            income: transaction.amount,
            allocations: allocations,
            pools: snapshot.pools
        )
        for allocation in allocations {
            if let deleted = snapshot.budgets.first(where: { $0.poolID == allocation.poolID && $0.status == .deleted }) {
                throw LedgerInputViolation.deletedBudget(budgetID: deleted.id)
            }
        }

        var postings = allocations.map { allocation in
            PlannedPosting(
                poolID: allocation.poolID,
                delta: allocation.amount,
                effectiveDate: transaction.accountingDate
            )
        }

        var provenance = try ProvenanceBuilder(
            snapshot: snapshot,
            idPrefix: "income-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker,
            planning: true
        )
        for allocation in allocations {
            try provenance.credit(
                poolID: allocation.poolID,
                amount: allocation.amount,
                effectiveDate: transaction.accountingDate
            )
        }

        // A historical income allocation into an archived budget changes its
        // pre-archive remainder. Close that generation in the same operation.
        var settlementCreations: [PlannedSettlementCreation] = []
        var settlementUpdates: [PlannedSettlementUpdate] = []
        for budget in snapshot.budgets where allocations.contains(where: { $0.poolID == budget.poolID }) {
            guard let settlement = SettlementResolver.settlement(
                snapshot: snapshot, budgetID: budget.id, generation: budget.lifecycleGeneration
            ) else { continue }
            let effect = try applySettlement(
                provenance: &provenance, snapshot: snapshot, budget: budget,
                generation: budget.lifecycleGeneration, settlementID: settlement.id,
                selections: [], effectiveDate: transaction.accountingDate,
                priorPostings: postings
            )
            postings.append(contentsOf: effect.postings)
            settlementCreations.append(contentsOf: effect.creations)
            settlementUpdates.append(contentsOf: effect.updates)
        }

        return try makePlan(
            command: .recordIncome(command),
            snapshot: snapshot,
            transactions: [transaction],
            expenseBudgetLinks: [],
            incomeAllocations: allocations,
            postings: postings,
            settlementCreations: settlementCreations,
            settlementUpdates: settlementUpdates,
            provenance: provenance,
            affectedStatisticsRange: try dayRange(transaction.accountingDate),
            affectedBudgetIDs: [],
            overdraftWarnings: []
        )
    }

    // MARK: - Refund (scenario G)

    private static func prepareRefund(
        _ command: RefundCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard let original = snapshot.transactions.first(where: { $0.id == command.originalExpenseID }) else {
            throw LedgerInputViolation.unknownExpense(expenseID: command.originalExpenseID)
        }
        // Cumulative cap against the original expense (requirements §6.1).
        let cumulative = try LedgerInvariants.validateRefund(
            original: original,
            existingRefunds: snapshot.transactions,
            refundAmount: command.amount
        )

        let links = snapshot.expenseBudgetLinks.filter { $0.expenseID == original.id }
        // Every linked budget restores the full refund, capped by its own
        // deduction (requirements §6.1).
        try LedgerInvariants.validateRefundRestorations(
            original: original,
            links: links,
            cumulativeRefund: cumulative
        )

        let transaction = try Transaction(
            id: command.id,
            type: .refund,
            amount: command.amount,
            occurredAt: command.occurredAt,
            recordedAt: command.recordedAt,
            // Architecture §6: refund statistics follow the original expense's
            // attributes, so the refund freezes the *original* category snapshot
            // rather than trusting the caller's category.
            category: original.category,
            originalExpenseID: original.id,
            note: command.note
        )

        var budgetsByID: [String: Budget] = [:]
        for budget in snapshot.budgets { budgetsByID[budget.id] = budget }

        var postings: [PlannedPosting] = []
        var affectedBudgetIDs: [String] = []
        var seenBudgets = Set<String>()
        for link in links {
            guard let budget = budgetsByID[link.budgetID] else {
                throw LedgerInputViolation.unknownBudget(budgetID: link.budgetID)
            }
            guard snapshot.pools.contains(where: { $0.id == budget.poolID }) else {
                throw LedgerInputViolation.unknownPool(poolID: budget.poolID)
            }
            if seenBudgets.insert(budget.id).inserted {
                affectedBudgetIDs.append(budget.id)
            }
            postings.append(
                PlannedPosting(
                    poolID: budget.poolID,
                    delta: transaction.amount,
                    effectiveDate: original.accountingDate
                )
            )
        }

        // Two statistics facts change:
        //   * the original expense date (expense is revised down by the refund),
        //   * the refund arrival date (`refundReceived` gains this refund).
        // The affected range must cover both, so a cross-month refund widens the
        // range to the whole span (a conservative superset for cache invalidation).
        // Postings still restore on the original expense date (§6.2).
        let originalDate = original.accountingDate
        let arrivalDate = transaction.accountingDate

        var provenance = try ProvenanceBuilder(
            snapshot: snapshot,
            idPrefix: "refund-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker,
            planning: true
        )
        for link in links {
            guard let budget = budgetsByID[link.budgetID] else { continue }
            try provenance.refundRelease(
                poolID: budget.poolID,
                expenseID: original.id,
                amount: transaction.amount,
                effectiveDate: original.accountingDate
            )
        }

        // A refund of an already-archived budget raises its pre-archive balance, so
        // the extra is carried into savings through the same settlement Δ path
        // (requirements §7.8, architecture §9).
        var settlementCreations: [PlannedSettlementCreation] = []
        var settlementUpdates: [PlannedSettlementUpdate] = []
        var settlementRecoveries: [SettlementRecoveryAudit] = []
        for budgetID in affectedBudgetIDs {
            guard let budget = budgetsByID[budgetID] else { continue }
            guard let settlement = SettlementResolver.settlement(
                snapshot: snapshot,
                budgetID: budget.id,
                generation: budget.lifecycleGeneration
            ) else { continue }
            let effect = try applySettlement(
                provenance: &provenance,
                snapshot: snapshot,
                budget: budget,
                generation: budget.lifecycleGeneration,
                settlementID: settlement.id,
                selections: [],
                effectiveDate: original.accountingDate,
                priorPostings: postings
            )
            postings.append(contentsOf: effect.postings)
            settlementCreations.append(contentsOf: effect.creations)
            settlementUpdates.append(contentsOf: effect.updates)
            settlementRecoveries.append(contentsOf: effect.recoveries)
        }

        return try makePlan(
            command: .recordRefund(command),
            snapshot: snapshot,
            transactions: [transaction],
            expenseBudgetLinks: [],
            postings: postings,
            settlementCreations: settlementCreations,
            settlementUpdates: settlementUpdates,
            settlementRecoveries: settlementRecoveries,
            provenance: provenance,
            affectedStatisticsRange: try LedgerDateRange(
                start: min(originalDate, arrivalDate),
                end: max(originalDate, arrivalDate)
            ),
            affectedBudgetIDs: affectedBudgetIDs,
            overdraftWarnings: []
        )
    }

    // MARK: - Transfer (scenario F step 6)

    /// P1 only proves the *statistics* boundary of a transfer: it produces an
    /// equal-and-opposite pair of postings and **no** transaction, so a transfer is
    /// never counted as ordinary income or expense. Complete user fund transfer —
    /// FIFO lot consumption, deficits, multi-hop/cycle protection, recoverable
    /// candidates and explicit alternative sources — is deliberately **P4** and is
    /// not implemented here; the reserved P4 fields stay empty.
    private static func prepareTransfer(
        _ command: TransferCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        try LedgerInvariants.validateTransactionAmount(command.amount)
        guard command.sourcePoolID != command.destinationPoolID else {
            throw LedgerInputViolation.insufficientPoolBalance(
                poolID: command.sourcePoolID,
                balance: .zero,
                requested: command.amount
            )
        }
        guard let source = snapshot.pools.first(where: { $0.id == command.sourcePoolID }) else {
            throw LedgerInputViolation.unknownPool(poolID: command.sourcePoolID)
        }
        guard snapshot.pools.contains(where: { $0.id == command.destinationPoolID }) else {
            throw LedgerInputViolation.unknownPool(poolID: command.destinationPoolID)
        }
        if let deleted = snapshot.budgets.first(where: {
            ($0.poolID == source.id || $0.poolID == command.destinationPoolID) && $0.status == .deleted
        }) {
            throw LedgerInputViolation.deletedBudget(budgetID: deleted.id)
        }

        let effectiveDate = try LocalDate(date: command.occurredAt)
        let currentBalance = try LedgerCalculator.poolBalance(poolID: source.id, postings: snapshot.postings)
        // Transfers must not manufacture a negative balance (architecture §4).
        try LedgerInvariants.validateTransferSource(
            source: source,
            currentBalance: currentBalance,
            amount: command.amount
        )

        var postings = [
            PlannedPosting(
                poolID: source.id,
                delta: try command.amount.negated(),
                effectiveDate: effectiveDate
            ),
            PlannedPosting(
                poolID: command.destinationPoolID,
                delta: command.amount,
                effectiveDate: effectiveDate
            ),
        ]

        var provenance = try ProvenanceBuilder(
            snapshot: snapshot,
            idPrefix: "transfer-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker,
            planning: true
        )
        try provenance.transfer(
            sourcePoolID: source.id,
            destinationPoolID: command.destinationPoolID,
            amount: command.amount,
            effectiveDate: effectiveDate
        )

        var settlementCreations: [PlannedSettlementCreation] = []
        var settlementUpdates: [PlannedSettlementUpdate] = []
        if let destinationBudget = snapshot.budgets.first(where: { $0.poolID == command.destinationPoolID }),
           let settlement = SettlementResolver.settlement(
                snapshot: snapshot, budgetID: destinationBudget.id,
                generation: destinationBudget.lifecycleGeneration
           ) {
            let effect = try applySettlement(
                provenance: &provenance, snapshot: snapshot, budget: destinationBudget,
                generation: destinationBudget.lifecycleGeneration, settlementID: settlement.id,
                selections: [], effectiveDate: effectiveDate, priorPostings: postings
            )
            postings.append(contentsOf: effect.postings)
            settlementCreations.append(contentsOf: effect.creations)
            settlementUpdates.append(contentsOf: effect.updates)
        }

        // No transaction is produced: a transfer is neither income nor expense.
        return try makePlan(
            command: .transfer(command),
            snapshot: snapshot,
            transactions: [],
            expenseBudgetLinks: [],
            postings: postings,
            settlementCreations: settlementCreations,
            settlementUpdates: settlementUpdates,
            provenance: provenance,
            affectedStatisticsRange: nil,
            affectedBudgetIDs: [],
            overdraftWarnings: []
        )
    }

    // MARK: - Explicit recovery (P4)

    /// Plans an explicit repayment for **one concrete** deficits gap. The plan is
    /// bound to (original expense, target pool, deficitID, invalid source roots) and
    /// to every concrete replacement lot, so it can neither leak across pools nor
    /// silently auto-appropriate an unrelated balance. Anything short, over,
    /// duplicated or sourced from an unrelated pool is rejected read-only, so a
    /// failed recovery never writes.
    private static func prepareRecovery(
        _ command: RecoveryCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard !command.id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "recovery.id") }
        guard !command.originalExpenseID.isEmpty else {
            throw LedgerInputViolation.emptyIdentifier(field: "recovery.originalExpenseID")
        }
        guard !command.deficitID.isEmpty else {
            throw LedgerInputViolation.emptyIdentifier(field: "recovery.deficitID")
        }
        guard let targetPool = snapshot.pools.first(where: { $0.id == command.targetPoolID }) else {
            throw LedgerInputViolation.unknownPool(poolID: command.targetPoolID)
        }
        guard let original = snapshot.transactions.first(where: { $0.id == command.originalExpenseID }) else {
            throw LedgerInputViolation.unknownExpense(expenseID: command.originalExpenseID)
        }
        guard original.type == .expense else {
            throw LedgerInputViolation.originalExpenseNotExpense(found: original.type)
        }

        // The target must carry a real outstanding gap for *this* concrete deficit.
        guard let gap = try ProvenanceResolver.gap(
            snapshot: snapshot,
            originalExpenseID: original.id,
            targetPoolID: targetPool.id,
            deficitID: command.deficitID
        ) else {
            let all = try ProvenanceResolver.unresolvedGaps(
                snapshot: snapshot,
                originalExpenseID: original.id
            )
            if all.isEmpty {
                throw LedgerInvariantViolation.recoveryGapAlreadyResolved(expenseID: original.id)
            }
            throw LedgerInvariantViolation.recoveryTargetNotGap(
                targetPoolID: targetPool.id,
                expenseID: original.id,
                deficitID: command.deficitID
            )
        }

        guard !command.selections.isEmpty else {
            throw LedgerInvariantViolation.recoveryGapMismatch(
                expenseID: original.id,
                unresolved: gap.unresolved,
                selected: .zero
            )
        }

        // Bind the decision to the resolver's exact invalid source, so a stale or
        // fabricated source set re-derives differently and is rejected at commit.
        let invalidSource = try ProvenanceResolver.invalidSourceLotIDs(
            snapshot: snapshot,
            originalExpenseID: original.id,
            targetPoolID: targetPool.id,
            deficitID: gap.deficitID
        )
        guard command.invalidSourceLotIDs.sorted() == invalidSource else {
            throw LedgerInvariantViolation.recoveryInvalidSourceMismatch(
                expenseID: original.id,
                expected: invalidSource,
                provided: command.invalidSourceLotIDs.sorted()
            )
        }

        let candidates = try ProvenanceResolver.sameSourceCandidates(
            snapshot: snapshot,
            originalExpenseID: original.id,
            targetPoolID: targetPool.id,
            deficitID: gap.deficitID
        )
        let alternativeSources = try ProvenanceResolver.relatedAlternativeSources(
            snapshot: snapshot,
            invalidSourceLotIDs: invalidSource,
            targetPoolID: targetPool.id,
            excludingLotIDs: candidates.map(\.lotID)
        )

        let effectiveDate = try LocalDate(date: command.occurredAt)
        var provenance = try ProvenanceBuilder(
            snapshot: snapshot,
            idPrefix: "recover-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker,
            planning: true
        )

        var selectedTotal = Money.zero
        var perPool: [String: Money] = [:]
        var seenLots = Set<String>()
        var postings: [PlannedPosting] = []
        var legs: [RecoveryAllocation.Leg] = []

        for selection in command.selections {
            guard selection.amount.isPositive else {
                throw LedgerInvariantViolation.transactionAmountNotPositive(selection.amount)
            }
            guard seenLots.insert(selection.lotID).inserted else {
                throw LedgerInvariantViolation.duplicateRecoveryLot(lotID: selection.lotID)
            }
            let candidate = candidates.first {
                $0.lotID == selection.lotID && $0.poolID == selection.poolID
            }
            let alternative = alternativeSources.first {
                $0.lotID == selection.lotID && $0.poolID == selection.poolID
            }
            if selection.isAlternative {
                // An explicit replacement must be a real related source; a
                // same-source fragment is never silently relabelled.
                guard let alternative, candidate == nil else {
                    throw LedgerInvariantViolation.recoverySourceNotAllowed(
                        lotID: selection.lotID,
                        poolID: selection.poolID
                    )
                }
                guard selection.amount <= alternative.available else {
                    throw LedgerInvariantViolation.recoverySelectionExceedsAvailable(
                        lotID: selection.lotID,
                        requested: selection.amount,
                        available: alternative.available
                    )
                }
            } else {
                guard let candidate else {
                    throw LedgerInvariantViolation.recoverySourceNotAllowed(
                        lotID: selection.lotID,
                        poolID: selection.poolID
                    )
                }
                guard selection.amount <= candidate.recoverable else {
                    throw LedgerInvariantViolation.recoverySelectionExceedsAvailable(
                        lotID: selection.lotID,
                        requested: selection.amount,
                        available: candidate.recoverable
                    )
                }
            }

            selectedTotal = try selectedTotal.adding(selection.amount)
            perPool[selection.poolID, default: .zero] = try perPool[selection.poolID, default: .zero]
                .adding(selection.amount)
            let result = try provenance.recover(
                sourceLotID: selection.lotID,
                amount: selection.amount,
                targetPoolID: targetPool.id,
                expenseID: original.id,
                deficitID: gap.deficitID,
                invalidSourceLotIDs: invalidSource,
                isAlternative: selection.isAlternative,
                effectiveDate: effectiveDate
            )
            legs.append(result.allocationLeg)
            // One authoritative posting per real leg of the same operation: the
            // complete compensation path and the forward transfer, never just a
            // source/target net pair. This is what makes the intermediate pools'
            // `+amount`/`−amount` visible and auditable at the posting level.
            for leg in result.postingLegs {
                postings.append(
                    PlannedPosting(
                        poolID: leg.poolID,
                        delta: leg.delta,
                        effectiveDate: effectiveDate
                    )
                )
            }
        }

        // A single pool may be selected through several of its lots; the combined
        // repayment still may not exceed that pool's positive usable balance.
        for (poolID, total) in perPool {
            let balance = try LedgerCalculator.poolBalance(poolID: poolID, postings: snapshot.postings)
            let positive = balance.isNegative ? Money.zero : balance
            guard total <= positive else {
                throw LedgerInvariantViolation.recoverySelectionExceedsAvailable(
                    lotID: poolID,
                    requested: total,
                    available: positive
                )
            }
        }

        guard selectedTotal == gap.unresolved else {
            throw LedgerInvariantViolation.recoveryGapMismatch(
                expenseID: original.id,
                unresolved: gap.unresolved,
                selected: selectedTotal
            )
        }

        let allocation = RecoveryAllocation(
            originalExpenseID: original.id,
            targetPoolID: targetPool.id,
            deficitID: gap.deficitID,
            invalidSourceLotIDs: invalidSource,
            legs: legs
        )

        return try makePlan(
            command: .recover(command),
            snapshot: snapshot,
            transactions: [],
            expenseBudgetLinks: [],
            postings: postings,
            provenance: provenance,
            affectedStatisticsRange: nil,
            affectedBudgetIDs: [],
            overdraftWarnings: [],
            recoverableCandidates: candidates,
            alternativeSources: alternativeSources,
            recoveryAllocations: [allocation]
        )
    }

    // MARK: - Budget management (P2)

    private static func prepareCreateBudget(
        _ command: CreateBudgetCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard !command.id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "budget.id") }
        guard !command.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw LedgerInputViolation.emptyName(field: "budget.name")
        }
        guard command.amount.isPositive else {
            throw LedgerInvariantViolation.budgetIssuanceNotPositive(command.amount)
        }
        guard !snapshot.budgets.contains(where: { $0.id == command.id }) else {
            throw LedgerInputViolation.duplicateBudget(budgetID: command.id)
        }
        let occurredDate = try LocalDate(date: command.occurredAt)
        let status = BudgetStatus.resolve(today: occurredDate, start: command.startDate, end: command.endDate)
        let poolID = "pool-budget-\(command.id)"
        guard !snapshot.pools.contains(where: { $0.id == poolID }) else {
            throw LedgerInvariantViolation.duplicatePool(poolID: poolID)
        }
        let pool = try Pool(id: poolID, kind: .budget, budgetID: command.id)
        let budget = try Budget(
            id: command.id,
            name: command.name,
            poolID: poolID,
            startDate: command.startDate,
            endDate: command.endDate,
            status: status,
            lifecycleGeneration: 1
        )
        let creation = PlannedBudgetCreation(
            budget: budget,
            pool: pool,
            initialAmount: command.amount,
            effectiveDate: command.startDate
        )
        // The initial issuance is an append-only posting, never a stored balance.
        let postings = [
            PlannedPosting(poolID: poolID, delta: command.amount, effectiveDate: command.startDate),
        ]
        var provenance = try ProvenanceBuilder(
            snapshot: snapshot,
            idPrefix: "create-budget-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker,
            planning: true
        )
        try provenance.credit(
            poolID: poolID,
            amount: command.amount,
            effectiveDate: command.startDate
        )
        return try makePlan(
            command: .createBudget(command),
            snapshot: snapshot,
            transactions: [],
            expenseBudgetLinks: [],
            postings: postings,
            budgetCreations: [creation],
            provenance: provenance,
            affectedStatisticsRange: nil,
            affectedBudgetIDs: [budget.id],
            overdraftWarnings: []
        )
    }

    private static func prepareAdjustBudget(
        _ command: AdjustBudgetCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard !command.id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "adjustment.id") }
        guard !command.budgetID.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "adjustment.budgetID") }
        guard let budget = snapshot.budgets.first(where: { $0.id == command.budgetID }) else {
            throw LedgerInputViolation.unknownBudget(budgetID: command.budgetID)
        }
        guard budget.status != .deleted else {
            throw LedgerInputViolation.deletedBudget(budgetID: budget.id)
        }
        guard snapshot.pools.contains(where: { $0.id == budget.poolID }) else {
            throw LedgerInputViolation.unknownPool(poolID: budget.poolID)
        }
        let newName = command.newName ?? budget.name
        guard !newName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw LedgerInputViolation.emptyName(field: "budget.name")
        }
        let newEndDate = command.newEndDate ?? budget.endDate
        guard budget.startDate <= newEndDate else {
            throw LedgerError.invariant(.invalidDateRange(start: budget.startDate, end: newEndDate))
        }
        let existingSettlement = SettlementResolver.settlement(
            snapshot: snapshot,
            budgetID: budget.id,
            generation: budget.lifecycleGeneration
        )
        let isArchived = existingSettlement != nil || budget.status == .archived
        // Reviving an archived budget must return its carryover atomically; a plain
        // adjustment of the end date must not do that silently.
        if isArchived, command.newEndDate != nil, newEndDate != budget.endDate {
            throw LedgerInputViolation.archivedBudgetRequiresExtension(budgetID: budget.id)
        }
        // Architecture §6: shortening a budget must first preview the existing
        // links and let the user resolve them; it is never a silent unbinding.
        // P2 has no conflict-resolution flow yet, so a shrink that would leave an
        // already-linked expense outside the new inclusive range is refused in the
        // read-only prepare (and therefore also in the in-transaction re-derivation).
        if newEndDate < budget.endDate {
            let orphanedExpenseIDs = snapshot.expenseBudgetLinks
                .filter { $0.budgetID == budget.id }
                .compactMap { link -> String? in
                    guard let expense = snapshot.transactions.first(where: { $0.id == link.expenseID }) else {
                        return nil
                    }
                    return expense.accountingDate > newEndDate ? expense.id : nil
                }
                .sorted()
            if !orphanedExpenseIDs.isEmpty {
                throw LedgerInvariantViolation.budgetShorteningConflictsWithLinkedExpenses(
                    budgetID: budget.id,
                    newEndDate: newEndDate,
                    linkedExpenseIDs: orphanedExpenseIDs
                )
            }
        }
        let effectiveDate = try LocalDate(date: command.occurredAt)
        let balanceBefore = try LedgerCalculator.poolBalance(poolID: budget.poolID, postings: snapshot.postings)

        var postings: [PlannedPosting] = []
        var warnings: [OverdraftWarning] = []
        if command.amountDelta != .zero {
            postings.append(
                PlannedPosting(poolID: budget.poolID, delta: command.amountDelta, effectiveDate: effectiveDate)
            )
            let after = try balanceBefore.adding(command.amountDelta)
            // A negative adjustment that takes an *active* budget below zero is a
            // confirmed overdraft, exactly like an expense that overspends. An
            // archived budget instead routes through its settlement closure.
            if after.isNegative, !isArchived {
                warnings.append(
                    OverdraftWarning(
                        budgetID: budget.id,
                        budgetName: newName,
                        remainingBefore: balanceBefore,
                        remainingAfter: after,
                        overdraft: try LedgerCalculator.overdraftAmount(balance: after)
                    )
                )
            }
        }
        let adjustment = PlannedBudgetAdjustment(
            budgetID: budget.id,
            poolID: budget.poolID,
            previousName: budget.name,
            newName: newName,
            previousEndDate: budget.endDate,
            newEndDate: newEndDate,
            amountDelta: command.amountDelta,
            effectiveDate: effectiveDate,
            note: command.note
        )
        var provenance = try ProvenanceBuilder(
            snapshot: snapshot,
            idPrefix: "adjust-budget-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker,
            planning: true
        )
        if command.amountDelta.isPositive {
            try provenance.credit(
                poolID: budget.poolID,
                amount: command.amountDelta,
                effectiveDate: effectiveDate
            )
        } else if command.amountDelta.isNegative {
            try provenance.debit(
                poolID: budget.poolID,
                amount: try command.amountDelta.negated(),
                effectiveDate: effectiveDate,
                consumedExpenseID: nil
            )
        }

        var settlementCreations: [PlannedSettlementCreation] = []
        var settlementUpdates: [PlannedSettlementUpdate] = []
        var settlementRecoveries: [SettlementRecoveryAudit] = []
        if command.amountDelta != .zero, let existingSettlement {
            if !command.settlementRecoverySelections.isEmpty {
                // Selections are only meaningful for a negative delta; a positive
                // delta is always a same-source automatic carry.
                if command.amountDelta.isPositive {
                    throw LedgerInputViolation.unknownSettlement(
                        settlementID: command.settlementRecoverySelections[0].settlementID
                    )
                }
            }
            let effect = try applySettlement(
                provenance: &provenance,
                snapshot: snapshot,
                budget: budget,
                generation: budget.lifecycleGeneration,
                settlementID: existingSettlement.id,
                selections: command.settlementRecoverySelections,
                effectiveDate: effectiveDate
            )
            postings.append(contentsOf: effect.postings)
            settlementCreations.append(contentsOf: effect.creations)
            settlementUpdates.append(contentsOf: effect.updates)
            settlementRecoveries.append(contentsOf: effect.recoveries)
        }
        return try makePlan(
            command: .adjustBudget(command),
            snapshot: snapshot,
            transactions: [],
            expenseBudgetLinks: [],
            postings: postings,
            budgetAdjustments: [adjustment],
            settlementCreations: settlementCreations,
            settlementUpdates: settlementUpdates,
            settlementRecoveries: settlementRecoveries,
            provenance: provenance,
            affectedStatisticsRange: nil,
            affectedBudgetIDs: [budget.id],
            overdraftWarnings: warnings
        )
    }

    // MARK: - Budget lifecycle & settlements (P5)

    /// The settlement material a plan accumulates: postings already turned into
    /// `PlannedPosting`, plus the settlement rows to insert/update.
    private struct SettlementEffect {
        var postings: [PlannedPosting] = []
        var creations: [PlannedSettlementCreation] = []
        var updates: [PlannedSettlementUpdate] = []
        var recoveries: [SettlementRecoveryAudit] = []
    }

    private static func prepareDeleteBudget(
        _ command: DeleteBudgetCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard let budget = snapshot.budgets.first(where: { $0.id == command.budgetID }) else {
            throw LedgerInputViolation.unknownBudget(budgetID: command.budgetID)
        }
        guard budget.status != .deleted else { throw LedgerInputViolation.deletedBudget(budgetID: budget.id) }
        let day = try LocalDate(date: command.recordedAt)
        let existing = SettlementResolver.settlement(snapshot: snapshot,
            budgetID: budget.id, generation: budget.lifecycleGeneration)
        var provenance = try ProvenanceBuilder(snapshot: snapshot, idPrefix: "delete-budget-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker, planning: true)
        let effect = try applySettlement(provenance: &provenance, snapshot: snapshot,
            budget: budget, generation: budget.lifecycleGeneration,
            settlementID: existing?.id ?? "delete-settlement-\(budget.id)-g\(budget.lifecycleGeneration)",
            selections: [], effectiveDate: day)
        let lifecycle = PlannedBudgetLifecycle(budgetID: budget.id,
            previousName: budget.name, newName: budget.name,
            previousEndDate: budget.endDate, newEndDate: budget.endDate,
            status: .deleted, lifecycleGeneration: budget.lifecycleGeneration, note: "delete")
        let group = TrashGroup(id: "trash-\(command.id)",
            members: [TrashMember(kind: .budget, id: budget.id)], deletedAt: command.recordedAt,
            purgeAfter: command.recordedAt.addingTimeInterval(30 * 24 * 60 * 60))
        return try makePlan(command: .deleteBudget(command), snapshot: snapshot,
            transactions: [], expenseBudgetLinks: [], postings: effect.postings,
            budgetLifecycles: [lifecycle], settlementCreations: effect.creations,
            settlementUpdates: effect.updates, settlementRecoveries: effect.recoveries,
            provenance: provenance, trashGroupCreations: [group],
            affectedStatisticsRange: nil, affectedBudgetIDs: [budget.id], overdraftWarnings: [])
    }

    private static func prepareRestoreBudget(
        _ command: RestoreBudgetCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard let budget = snapshot.budgets.first(where: { $0.id == command.budgetID }) else {
            throw LedgerInputViolation.unknownBudget(budgetID: command.budgetID)
        }
        guard budget.status == .deleted else { throw LedgerInputViolation.budgetNotDeleted(budgetID: budget.id) }
        guard let group = snapshot.trashGroups.first(where: {
            $0.members.contains(TrashMember(kind: .budget, id: budget.id))
        }) else { throw LedgerInputViolation.unknownTrashGroup(groupID: "budget:\(budget.id)") }
        guard group.isRestorable(at: command.recordedAt) else { throw LedgerInputViolation.trashExpired(groupID: group.id) }
        let day = try LocalDate(date: command.recordedAt)
        let status = BudgetStatus.resolve(today: day, start: budget.startDate, end: budget.endDate)
        var provenance = try ProvenanceBuilder(snapshot: snapshot, idPrefix: "restore-budget-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker, planning: true)
        var effect = SettlementEffect()
        var generation = budget.lifecycleGeneration
        if status != .archived,
           let settlement = SettlementResolver.settlement(snapshot: snapshot,
                budgetID: budget.id, generation: budget.lifecycleGeneration) {
            effect = try applySettlement(provenance: &provenance, snapshot: snapshot,
                budget: budget, generation: budget.lifecycleGeneration, settlementID: settlement.id,
                selections: command.recoverySelections, effectiveDate: day,
                forcedReturn: SettlementResolver.netCarriedAmount(snapshot: snapshot, settlement: settlement))
            generation += 1
        } else if !command.recoverySelections.isEmpty {
            throw LedgerInputViolation.unusedSettlementRecoverySelection(settlementID: command.recoverySelections[0].settlementID)
        }
        let lifecycle = PlannedBudgetLifecycle(budgetID: budget.id,
            previousName: budget.name, newName: budget.name,
            previousEndDate: budget.endDate, newEndDate: budget.endDate,
            status: status, lifecycleGeneration: generation, note: "restore")
        return try makePlan(command: .restoreBudget(command), snapshot: snapshot,
            transactions: [], expenseBudgetLinks: [], postings: effect.postings,
            budgetLifecycles: [lifecycle], settlementCreations: effect.creations,
            settlementUpdates: effect.updates, settlementRecoveries: effect.recoveries,
            provenance: provenance, trashGroupDeletions: [group.id],
            affectedStatisticsRange: nil, affectedBudgetIDs: [budget.id], overdraftWarnings: [])
    }

    private static func prepareArchiveBudget(
        _ command: ArchiveBudgetCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard !command.id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "archive.id") }
        guard let budget = snapshot.budgets.first(where: { $0.id == command.budgetID }) else {
            throw LedgerInputViolation.unknownBudget(budgetID: command.budgetID)
        }
        guard budget.status != .deleted else {
            throw LedgerInputViolation.deletedBudget(budgetID: budget.id)
        }
        guard snapshot.pools.contains(where: { $0.id == budget.poolID }) else {
            throw LedgerInputViolation.unknownPool(poolID: budget.poolID)
        }
        let effectiveDate = try LocalDate(date: command.occurredAt)
        let existing = SettlementResolver.settlement(
            snapshot: snapshot,
            budgetID: budget.id,
            generation: budget.lifecycleGeneration
        )
        // A first archive requires the inclusive period to have ended; a repeat
        // archive of an already-settled generation is an idempotent no-op.
        if existing == nil {
            let status = BudgetStatus.resolve(today: effectiveDate, start: budget.startDate, end: budget.endDate)
            guard status == .archived else {
                throw LedgerInvariantViolation.budgetNotArchivable(budgetID: budget.id, status: status)
            }
        }

        let settlementID = existing?.id ?? settlementID(budgetID: budget.id, generation: budget.lifecycleGeneration)
        var provenance = try ProvenanceBuilder(
            snapshot: snapshot,
            idPrefix: "archive-budget-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker,
            planning: true
        )
        let effect = try applySettlement(
            provenance: &provenance,
            snapshot: snapshot,
            budget: budget,
            generation: budget.lifecycleGeneration,
            settlementID: settlementID,
            selections: [],
            effectiveDate: effectiveDate
        )
        let lifecycle = PlannedBudgetLifecycle(
            budgetID: budget.id,
            previousName: budget.name,
            newName: budget.name,
            previousEndDate: budget.endDate,
            newEndDate: budget.endDate,
            status: .archived,
            lifecycleGeneration: budget.lifecycleGeneration,
            note: command.note
        )
        return try makePlan(
            command: .archiveBudget(command),
            snapshot: snapshot,
            transactions: [],
            expenseBudgetLinks: [],
            postings: effect.postings,
            budgetLifecycles: [lifecycle],
            settlementCreations: effect.creations,
            settlementUpdates: effect.updates,
            settlementRecoveries: effect.recoveries,
            provenance: provenance,
            affectedStatisticsRange: nil,
            affectedBudgetIDs: [budget.id],
            overdraftWarnings: []
        )
    }

    private static func prepareExtendBudget(
        _ command: ExtendBudgetCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard !command.id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "extend.id") }
        guard let budget = snapshot.budgets.first(where: { $0.id == command.budgetID }) else {
            throw LedgerInputViolation.unknownBudget(budgetID: command.budgetID)
        }
        guard budget.status != .deleted else {
            throw LedgerInputViolation.deletedBudget(budgetID: budget.id)
        }
        guard snapshot.pools.contains(where: { $0.id == budget.poolID }) else {
            throw LedgerInputViolation.unknownPool(poolID: budget.poolID)
        }
        guard command.newEndDate > budget.endDate else {
            throw LedgerError.invariant(.invalidDateRange(start: budget.endDate, end: command.newEndDate))
        }
        let effectiveDate = try LocalDate(date: command.occurredAt)
        let currentStatus = BudgetStatus.resolve(today: effectiveDate, start: budget.startDate, end: budget.endDate)
        let existing = SettlementResolver.settlement(
            snapshot: snapshot,
            budgetID: budget.id,
            generation: budget.lifecycleGeneration
        )
        // Re-extending an ended (or already settled) generation returns the whole
        // net carryover before the budget becomes active again. A proactive
        // extension of an active/future budget needs no meaningless new generation.
        let isReextension = existing != nil || currentStatus == .archived

        var provenance = try ProvenanceBuilder(
            snapshot: snapshot,
            idPrefix: "extend-budget-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker,
            planning: true
        )
        var effect = SettlementEffect()
        if isReextension, let existing {
            effect = try applySettlement(
                provenance: &provenance,
                snapshot: snapshot,
                budget: budget,
                generation: budget.lifecycleGeneration,
                settlementID: existing.id,
                selections: command.recoverySelections,
                effectiveDate: effectiveDate,
                forcedReturn: try SettlementResolver.netCarriedAmount(snapshot: snapshot, settlement: existing)
            )
        } else if !command.recoverySelections.isEmpty {
            throw LedgerInputViolation.unknownSettlement(
                settlementID: command.recoverySelections[0].settlementID
            )
        }

        let newGeneration = isReextension ? budget.lifecycleGeneration + 1 : budget.lifecycleGeneration
        let newStatus = BudgetStatus.resolve(today: effectiveDate, start: budget.startDate, end: command.newEndDate)
        let lifecycle = PlannedBudgetLifecycle(
            budgetID: budget.id,
            previousName: budget.name,
            newName: budget.name,
            previousEndDate: budget.endDate,
            newEndDate: command.newEndDate,
            status: newStatus,
            lifecycleGeneration: newGeneration,
            note: command.note
        )
        return try makePlan(
            command: .extendBudget(command),
            snapshot: snapshot,
            transactions: [],
            expenseBudgetLinks: [],
            postings: effect.postings,
            budgetLifecycles: [lifecycle],
            settlementCreations: effect.creations,
            settlementUpdates: effect.updates,
            settlementRecoveries: effect.recoveries,
            provenance: provenance,
            affectedStatisticsRange: nil,
            affectedBudgetIDs: [budget.id],
            overdraftWarnings: []
        )
    }

    private static func prepareLinkExpenseBudget(
        _ command: LinkExpenseBudgetCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard !command.id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "link.id") }
        guard let expense = snapshot.transactions.first(where: { $0.id == command.expenseID }) else {
            throw LedgerInputViolation.unknownExpense(expenseID: command.expenseID)
        }
        guard expense.type == .expense else {
            throw LedgerInputViolation.originalExpenseNotExpense(found: expense.type)
        }
        guard expense.isLive else {
            throw LedgerInputViolation.deletedExpense(expenseID: expense.id)
        }
        guard let budget = snapshot.budgets.first(where: { $0.id == command.budgetID }) else {
            throw LedgerInputViolation.unknownBudget(budgetID: command.budgetID)
        }
        guard budget.status != .deleted else {
            throw LedgerInputViolation.deletedBudget(budgetID: budget.id)
        }
        guard snapshot.pools.contains(where: { $0.id == budget.poolID }) else {
            throw LedgerInputViolation.unknownPool(poolID: budget.poolID)
        }
        guard !snapshot.expenseBudgetLinks.contains(where: {
            $0.expenseID == expense.id && $0.budgetID == budget.id
        }) else {
            throw LedgerInputViolation.expenseAlreadyLinked(expenseID: expense.id, budgetID: budget.id)
        }
        try LedgerInvariants.validateBudgetContains(
            budget,
            date: expense.accountingDate,
            expenseID: expense.id
        )
        // The link records the full expense so the refund restoration cap stays
        // intact, while the pool is only debited the still-net amount. Refunds that
        // arrived before the link were never restored to this budget, so the whole
        // link is reprocessed once and never double-restored (requirements §7.6).
        let refunded = try LedgerCalculator.cumulativeRefunded(
            originalExpenseID: expense.id,
            transactions: snapshot.transactions
        )
        try LedgerInvariants.validateCumulativeRefund(refunded: refunded, original: expense.amount)
        let net = try expense.amount.subtracting(refunded)
        let link = try ExpenseBudgetLink(
            expenseID: expense.id,
            budgetID: budget.id,
            deductedAmount: expense.amount
        )

        var postings: [PlannedPosting] = []
        var provenance = try ProvenanceBuilder(
            snapshot: snapshot,
            idPrefix: "link-expense-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker,
            planning: true
        )
        if net.isPositive {
            postings.append(
                PlannedPosting(
                    poolID: budget.poolID,
                    delta: try net.negated(),
                    effectiveDate: expense.accountingDate
                )
            )
            try provenance.debit(
                poolID: budget.poolID,
                amount: net,
                effectiveDate: expense.accountingDate,
                consumedExpenseID: expense.id
            )
        }

        var settlementCreations: [PlannedSettlementCreation] = []
        var settlementUpdates: [PlannedSettlementUpdate] = []
        var settlementRecoveries: [SettlementRecoveryAudit] = []
        if let settlement = SettlementResolver.settlement(
            snapshot: snapshot,
            budgetID: budget.id,
            generation: budget.lifecycleGeneration
        ) {
            let effect = try applySettlement(
                provenance: &provenance,
                snapshot: snapshot,
                budget: budget,
                generation: budget.lifecycleGeneration,
                settlementID: settlement.id,
                selections: command.recoverySelections,
                effectiveDate: expense.accountingDate,
                fillDeficitForExpenseID: expense.id
            )
            postings.append(contentsOf: effect.postings)
            settlementCreations.append(contentsOf: effect.creations)
            settlementUpdates.append(contentsOf: effect.updates)
            settlementRecoveries.append(contentsOf: effect.recoveries)
        } else if !command.recoverySelections.isEmpty {
            throw LedgerInputViolation.unknownSettlement(
                settlementID: command.recoverySelections[0].settlementID
            )
        }

        return try makePlan(
            command: .linkExpenseBudget(command),
            snapshot: snapshot,
            transactions: [],
            expenseBudgetLinks: [link],
            postings: postings,
            settlementCreations: settlementCreations,
            settlementUpdates: settlementUpdates,
            settlementRecoveries: settlementRecoveries,
            provenance: provenance,
            affectedStatisticsRange: nil,
            affectedBudgetIDs: [budget.id],
            overdraftWarnings: []
        )
    }

    /// Applies the `Δ = T − S` carryover path for one budget generation against the
    /// builder's current pool state.
    ///
    /// `R` is the pre-archive corrected balance excluding this generation's own net
    /// carryover (`R = poolBalance + S`), so normal transfers in/out stay part of
    /// `R` while the carryover itself cancels. `T = max(R, 0)`; a positive `Δ` is
    /// carried to savings, a negative `Δ` is returned from the settlement's real
    /// fragments. A re-extension passes `forcedReturn` to return the whole `S`.
    private static func applySettlement(
        provenance: inout ProvenanceBuilder,
        snapshot: LedgerSnapshot,
        budget: Budget,
        generation: Int,
        settlementID: String,
        selections: [SettlementRecoverySelection],
        effectiveDate: LocalDate,
        forcedReturn: Money? = nil,
        fillDeficitForExpenseID: String? = nil,
        priorPostings: [PlannedPosting] = []
    ) throws -> SettlementEffect {
        let existing = SettlementResolver.settlement(
            snapshot: snapshot,
            budgetID: budget.id,
            generation: generation
        )
        var carried = try existing.map { try SettlementResolver.netCarriedAmount(snapshot: snapshot, settlement: $0, additionalPostings: priorPostings) } ?? .zero
        let balance = try provenance.balance(poolID: budget.poolID)
        let preArchive = try balance.adding(carried)
        let target: Money
        let delta: Money
        if let forcedReturn {
            target = .zero
            delta = try forcedReturn.negated()
        } else {
            target = preArchive.isNegative ? .zero : preArchive
            delta = try target.subtracting(carried)
        }
        if !delta.isNegative, !selections.isEmpty {
            throw LedgerInputViolation.unusedSettlementRecoverySelection(settlementID: selections[0].settlementID)
        }

        var effect = SettlementEffect()
        if delta.isPositive {
            guard let savings = snapshot.pools.first(where: { $0.kind == .savings }) else {
                throw LedgerInputViolation.unknownPool(poolID: LedgerPoolIDs.savings)
            }
            try provenance.transfer(
                sourcePoolID: budget.poolID,
                destinationPoolID: savings.id,
                amount: delta,
                effectiveDate: effectiveDate,
                settlementID: settlementID
            )
            effect.postings.append(
                PlannedPosting(
                    poolID: budget.poolID,
                    delta: try delta.negated(),
                    effectiveDate: effectiveDate,
                    settlementID: settlementID
                )
            )
            effect.postings.append(
                PlannedPosting(
                    poolID: savings.id,
                    delta: delta,
                    effectiveDate: effectiveDate,
                    settlementID: settlementID
                )
            )
            carried = target
        } else if delta.isNegative {
            guard let existing else {
                throw LedgerInvariantViolation.settlementRecoveryInsufficient(
                    budgetID: budget.id,
                    requested: try delta.negated(),
                    available: .zero
                )
            }
            let amount = try delta.negated()
            let legs = try settlementReturnLegs(
                snapshot: snapshot,
                settlement: existing,
                amount: amount,
                selections: selections
            )
            var adjustmentByID: [String: Money] = [:]
            for leg in legs {
                let available = min(try provenance.lotRemaining(lotID: leg.lotID),
                                    max(try provenance.balance(poolID: snapshot.lots.first(where: { $0.id == leg.lotID })?.poolID ?? ""), .zero))
                guard leg.amount <= available else {
                    throw LedgerInvariantViolation.settlementRecoveryInsufficient(budgetID: budget.id, requested: leg.amount, available: available)
                }
                let result = try provenance.recoverSettlement(
                    sourceLotID: leg.lotID,
                    amount: leg.amount,
                    targetPoolID: budget.poolID,
                    targetSettlementID: settlementID,
                    isAlternative: leg.isAlternative,
                    effectiveDate: effectiveDate
                )
                let roots = SettlementResolver.carriedLotIDs(snapshot: snapshot, settlementID: settlementID)
                    .compactMap { id in snapshot.lots.first(where: { $0.id == id })?.parentLotID }
                effect.recoveries.append(SettlementRecoveryAudit(
                    settlementID: settlementID, budgetID: budget.id, lifecycleGeneration: generation,
                    invalidSourceLotIDs: roots.sorted(), sourcePoolID: result.leg.sourcePoolID,
                    sourceLotID: result.leg.sourceLotID, amount: result.leg.amount,
                    isAlternative: result.leg.isAlternative, originPoolID: result.leg.originPoolID,
                    originLotID: result.leg.originLotID, hops: result.leg.hops))
                for postingLeg in result.postingLegs {
                    effect.postings.append(
                        PlannedPosting(
                            poolID: postingLeg.poolID,
                            delta: postingLeg.delta,
                            effectiveDate: effectiveDate,
                            settlementID: postingLeg.settlementID
                        )
                    )
                }
                for adjustment in result.settlementAdjustments {
                    let current = adjustmentByID[adjustment.settlementID] ?? .zero
                    adjustmentByID[adjustment.settlementID] = try current.adding(adjustment.amount)
                }
                // A negative correction always leaves the pool with a matching
                // outstanding gap; consume the returned fragment to clear it so no
                // phantom unresolved gap survives the settlement closure.
                try provenance.fillDeficit(
                    poolID: budget.poolID,
                    consumedExpenseID: fillDeficitForExpenseID,
                    lotID: result.targetLotID,
                    amount: leg.amount,
                    effectiveDate: effectiveDate
                )
            }
            carried = target
            for id in adjustmentByID.keys.sorted() where id != settlementID {
                guard let other = snapshot.settlements.first(where: { $0.id == id }) else {
                    throw LedgerInputViolation.unknownSettlement(settlementID: id)
                }
                let newCarried = try SettlementResolver.netCarriedAmount(snapshot: snapshot, settlement: other, additionalPostings: priorPostings + effect.postings)
                guard !newCarried.isNegative else {
                    throw LedgerInvariantViolation.settlementCarriedNegative(newCarried)
                }
                // The intermediate budget's pool nets to zero through the unwind,
                // so its corrected target equals its reduced carried score.
                effect.updates.append(
                    PlannedSettlementUpdate(id: id, targetAmount: newCarried, carriedAmount: newCarried)
                )
            }
        }

        if let existing {
            if existing.targetAmount != target || existing.carriedAmount != carried {
                effect.updates.append(
                    PlannedSettlementUpdate(id: existing.id, targetAmount: target, carriedAmount: carried)
                )
            }
        } else {
            effect.creations.append(
                PlannedSettlementCreation(
                    id: settlementID,
                    budgetID: budget.id,
                    lifecycleGeneration: generation,
                    targetAmount: target,
                    carriedAmount: carried,
                    effectiveDate: effectiveDate
                )
            )
        }
        return effect
    }

    /// Resolves the real fragments that return `amount` to the budget pool.
    ///
    /// When no explicit selection is supplied, only same-source fragments still
    /// directly in savings are used. Once a fragment reached savings through another
    /// budget, the user must select it; an under- or over-selection refuses the whole
    /// operation so nothing is silently moved.
    private static func settlementReturnLegs(
        snapshot: LedgerSnapshot,
        settlement: BudgetSettlement,
        amount: Money,
        selections: [SettlementRecoverySelection]
    ) throws -> [(lotID: String, amount: Money, isAlternative: Bool)] {
        if selections.isEmpty {
            let candidates = try SettlementResolver.autoSameSourceCandidates(
                snapshot: snapshot,
                settlement: settlement
            )
            var remaining = amount
            var legs: [(lotID: String, amount: Money, isAlternative: Bool)] = []
            for candidate in candidates {
                guard remaining.isPositive else { break }
                let take = min(remaining, candidate.available)
                guard take.isPositive else { continue }
                legs.append((candidate.lotID, take, false))
                remaining = try remaining.subtracting(take)
            }
            guard remaining.isZero else {
                let available = try amount.subtracting(remaining)
                throw LedgerInvariantViolation.settlementRecoveryInsufficient(
                    budgetID: settlement.budgetID,
                    requested: amount,
                    available: available
                )
            }
            return legs
        }

        let sameSource = try SettlementResolver.sameSourceCandidates(snapshot: snapshot, settlement: settlement)
        let alternatives = try SettlementResolver.relatedAlternativeSources(
            snapshot: snapshot,
            settlement: settlement,
            excludingLotIDs: sameSource.map(\.lotID)
        )
        var remaining = amount
        var seen = Set<String>()
        var legs: [(lotID: String, amount: Money, isAlternative: Bool)] = []
        for selection in selections {
            guard selection.amount.isPositive else {
                throw LedgerInvariantViolation.transactionAmountNotPositive(selection.amount)
            }
            guard seen.insert(selection.lotID).inserted else {
                throw LedgerInvariantViolation.duplicateSettlementSelection(lotID: selection.lotID)
            }
            let candidates = selection.isAlternative ? alternatives : sameSource
            guard let candidate = candidates.first(where: {
                $0.settlementID == selection.settlementID
                    && $0.rootLotID == selection.rootLotID
                    && $0.poolID == selection.poolID
                    && $0.lotID == selection.lotID
            }) else {
                throw LedgerInvariantViolation.settlementSelectionNotAllowed(
                    settlementID: selection.settlementID,
                    lotID: selection.lotID,
                    poolID: selection.poolID
                )
            }
            guard selection.amount <= candidate.available else {
                throw LedgerInvariantViolation.settlementSelectionExceedsAvailable(
                    lotID: selection.lotID,
                    requested: selection.amount,
                    available: candidate.available
                )
            }
            legs.append((selection.lotID, selection.amount, selection.isAlternative))
            remaining = try remaining.subtracting(selection.amount)
        }
        guard remaining.isZero else {
            let covered = try amount.subtracting(remaining)
            throw LedgerInvariantViolation.settlementRecoveryInsufficient(
                budgetID: settlement.budgetID,
                requested: amount,
                available: covered
            )
        }
        return legs
    }

    private static func settlementID(budgetID: String, generation: Int) -> String {
        "settlement-\(budgetID)-g\(generation)"
    }

    // MARK: - Category management (P2)

    private static func prepareCreateCategory(
        _ command: CreateCategoryCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard !command.id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "category.id") }
        guard !snapshot.categories.contains(where: { $0.id == command.id }) else {
            throw LedgerInputViolation.duplicateCategory(categoryID: command.id)
        }
        let category = try CategoryDefinition(
            id: command.id,
            name: command.name,
            icon: command.icon,
            deletedAt: nil
        )
        return try makePlan(
            command: .createCategory(command),
            snapshot: snapshot,
            transactions: [],
            expenseBudgetLinks: [],
            postings: [],
            categoryCreations: [category],
            affectedStatisticsRange: nil,
            affectedBudgetIDs: [],
            overdraftWarnings: []
        )
    }

    private static func prepareRenameCategory(
        _ command: RenameCategoryCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard let existing = snapshot.categories.first(where: { $0.id == command.categoryID }) else {
            throw LedgerInputViolation.unknownCategory(categoryID: command.categoryID)
        }
        guard !existing.isDeleted else {
            throw LedgerInputViolation.deletedCategory(categoryID: existing.id)
        }
        let updated = try CategoryDefinition(
            id: existing.id,
            name: command.newName,
            icon: existing.icon,
            deletedAt: existing.deletedAt
        )
        return try makePlan(
            command: .renameCategory(command),
            snapshot: snapshot,
            transactions: [],
            expenseBudgetLinks: [],
            postings: [],
            categoryUpdates: [updated],
            affectedStatisticsRange: nil,
            affectedBudgetIDs: [],
            overdraftWarnings: []
        )
    }

    private static func prepareDeleteCategory(
        _ command: DeleteCategoryCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard let existing = snapshot.categories.first(where: { $0.id == command.categoryID }) else {
            throw LedgerInputViolation.unknownCategory(categoryID: command.categoryID)
        }
        guard !existing.isDeleted else {
            throw LedgerInputViolation.deletedCategory(categoryID: existing.id)
        }
        let updated = try CategoryDefinition(
            id: existing.id,
            name: existing.name,
            icon: existing.icon,
            deletedAt: command.recordedAt
        )
        let group = TrashGroup(id: "trash-\(command.id)",
            members: [TrashMember(kind: .category, id: existing.id)],
            deletedAt: command.recordedAt,
            purgeAfter: command.recordedAt.addingTimeInterval(30 * 24 * 60 * 60))
        return try makePlan(
            command: .deleteCategory(command),
            snapshot: snapshot,
            transactions: [],
            expenseBudgetLinks: [],
            postings: [],
            categoryUpdates: [updated],
            trashGroupCreations: [group],
            affectedStatisticsRange: nil,
            affectedBudgetIDs: [],
            overdraftWarnings: []
        )
    }

    private static func prepareRestoreCategory(
        _ command: RestoreCategoryCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard let existing = snapshot.categories.first(where: { $0.id == command.categoryID }) else {
            throw LedgerInputViolation.unknownCategory(categoryID: command.categoryID)
        }
        guard existing.isDeleted else {
            throw LedgerInputViolation.categoryNotDeleted(categoryID: existing.id)
        }
        guard let group = snapshot.trashGroups.first(where: {
            $0.members.contains(TrashMember(kind: .category, id: existing.id))
        }) else {
            throw LedgerInputViolation.unknownTrashGroup(groupID: "category:\(existing.id)")
        }
        guard group.isRestorable(at: command.recordedAt) else {
            throw LedgerInputViolation.trashExpired(groupID: group.id)
        }
        let restored = try CategoryDefinition(id: existing.id, name: existing.name,
            icon: existing.icon, deletedAt: nil)
        return try makePlan(command: .restoreCategory(command), snapshot: snapshot,
            transactions: [], expenseBudgetLinks: [], postings: [],
            categoryUpdates: [restored], trashGroupDeletions: [group.id],
            affectedStatisticsRange: nil, affectedBudgetIDs: [], overdraftWarnings: [])
    }

    private static func preparePurgeTrash(
        _ command: PurgeTrashCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard !command.groupIDs.isEmpty else {
            throw LedgerInputViolation.emptyIdentifier(field: "purge.groupIDs")
        }
        guard Set(command.groupIDs).count == command.groupIDs.count else {
            throw LedgerInputViolation.emptyIdentifier(field: "purge.duplicateGroupIDs")
        }
        for id in command.groupIDs where !snapshot.trashGroups.contains(where: { $0.id == id }) {
            throw LedgerInputViolation.unknownTrashGroup(groupID: id)
        }
        return try makePlan(command: .purgeTrash(command), snapshot: snapshot,
            transactions: [], expenseBudgetLinks: [], postings: [],
            purgedMembers: snapshot.trashGroups.filter { command.groupIDs.contains($0.id) }.flatMap(\.members),
            trashGroupDeletions: command.groupIDs,
            affectedStatisticsRange: nil, affectedBudgetIDs: [], overdraftWarnings: [])
    }

    private static func prepareEditExpense(
        _ command: EditExpenseCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard let original = snapshot.transactions.first(where: { $0.id == command.expenseID }) else {
            throw LedgerInputViolation.unknownExpense(expenseID: command.expenseID)
        }
        guard original.type == .expense else {
            throw LedgerInputViolation.originalExpenseNotExpense(found: original.type)
        }
        guard original.isLive else {
            throw LedgerInputViolation.deletedExpense(expenseID: original.id)
        }
        let category = command.category.categoryID == original.category.categoryID
            ? original.category
            : try resolveCategory(command.category, categories: snapshot.categories)
        let edited = try Transaction(id: original.id, type: .expense,
            amount: command.amount, occurredAt: command.occurredAt,
            recordedAt: original.recordedAt, category: category, note: command.note,
            revision: original.revision + 1)
        let refunds = snapshot.transactions.filter {
            $0.isLive && $0.type == .refund && $0.originalExpenseID == original.id
        }
        let refunded = try Money.sum(refunds.map(\.amount))
        try LedgerInvariants.validateCumulativeRefund(refunded: refunded, original: edited.amount)
        let oldNet = try original.amount.subtracting(refunded)
        let newNet = try edited.amount.subtracting(refunded)
        let oldLinks = snapshot.expenseBudgetLinks.filter { $0.expenseID == original.id }
        var newLinks: [ExpenseBudgetLink] = []
        var seen = Set<String>()
        for id in command.budgetIDs {
            guard seen.insert(id).inserted else {
                throw LedgerInvariantViolation.duplicateBudgetLink(expenseID: original.id, budgetID: id)
            }
            guard let budget = snapshot.budgets.first(where: { $0.id == id }) else {
                throw LedgerInputViolation.unknownBudget(budgetID: id)
            }
            guard budget.status != .deleted else { throw LedgerInputViolation.deletedBudget(budgetID: id) }
            try LedgerInvariants.validateBudgetContains(budget, date: edited.accountingDate, expenseID: original.id)
            newLinks.append(try ExpenseBudgetLink(expenseID: original.id,
                budgetID: id, deductedAmount: edited.amount))
        }
        try LedgerInvariants.validateBudgetLinks(expense: edited, links: newLinks)
        let affected = Set(oldLinks.map(\.budgetID) + newLinks.map(\.budgetID)).sorted()
        var provenance = try ProvenanceBuilder(snapshot: snapshot, idPrefix: "edit-expense-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker, planning: true)
        var postings: [PlannedPosting] = []
        // Release only the unrefunded old deduction, then consume the new net
        // deduction. This supports amount/date/link changes without replaying or
        // reordering earlier FIFO facts, and keeps every release bound to a real
        // consume fragment.
        for link in oldLinks where oldNet.isPositive {
            guard let budget = snapshot.budgets.first(where: { $0.id == link.budgetID }) else {
                throw LedgerInputViolation.unknownBudget(budgetID: link.budgetID)
            }
            try provenance.refundRelease(poolID: budget.poolID, expenseID: original.id,
                amount: oldNet, effectiveDate: original.accountingDate)
            postings.append(PlannedPosting(poolID: budget.poolID, delta: oldNet,
                effectiveDate: original.accountingDate))
        }
        for link in newLinks where newNet.isPositive {
            guard let budget = snapshot.budgets.first(where: { $0.id == link.budgetID }) else {
                throw LedgerInputViolation.unknownBudget(budgetID: link.budgetID)
            }
            try provenance.debit(poolID: budget.poolID, amount: newNet,
                effectiveDate: edited.accountingDate, consumedExpenseID: original.id)
            postings.append(PlannedPosting(poolID: budget.poolID, delta: try newNet.negated(),
                effectiveDate: edited.accountingDate))
        }
        var settlementIDs = Set<String>()
        var settlementUpdates: [PlannedSettlementUpdate] = []
        var settlementRecoveries: [SettlementRecoveryAudit] = []
        for id in affected {
            guard let budget = snapshot.budgets.first(where: { $0.id == id }),
                  let settlement = SettlementResolver.settlement(snapshot: snapshot,
                    budgetID: id, generation: budget.lifecycleGeneration) else { continue }
            settlementIDs.insert(settlement.id)
            let effect = try applySettlement(provenance: &provenance, snapshot: snapshot,
                budget: budget, generation: budget.lifecycleGeneration, settlementID: settlement.id,
                selections: command.settlementRecoverySelections.filter { $0.settlementID == settlement.id },
                effectiveDate: edited.accountingDate, fillDeficitForExpenseID: original.id,
                priorPostings: postings)
            postings.append(contentsOf: effect.postings)
            settlementUpdates.append(contentsOf: effect.updates)
            settlementRecoveries.append(contentsOf: effect.recoveries)
        }
        for selection in command.settlementRecoverySelections where !settlementIDs.contains(selection.settlementID) {
            throw LedgerInputViolation.unknownSettlement(settlementID: selection.settlementID)
        }
        var edits = [edited]
        if edited.category != original.category {
            edits.append(contentsOf: try refunds.map { refund in
                try Transaction(id: refund.id, type: .refund, amount: refund.amount,
                    occurredAt: refund.occurredAt, recordedAt: refund.recordedAt,
                    category: edited.category, originalExpenseID: original.id,
                    note: refund.note, revision: refund.revision + 1)
            })
        }
        let dates = [original.accountingDate, edited.accountingDate] + refunds.map(\.accountingDate)
        return try makePlan(command: .editExpense(command), snapshot: snapshot,
            transactions: [], transactionEdits: edits,
            expenseLinksReplacements: [PlannedExpenseLinksReplacement(expenseID: original.id, links: newLinks)],
            expenseBudgetLinks: [], postings: postings,
            settlementUpdates: settlementUpdates, settlementRecoveries: settlementRecoveries,
            provenance: provenance,
            affectedStatisticsRange: try LedgerDateRange(start: dates.min()!, end: dates.max()!),
            affectedBudgetIDs: affected, overdraftWarnings: [])
    }

    private static func prepareDeleteExpense(
        _ command: DeleteExpenseCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard let expense = snapshot.transactions.first(where: { $0.id == command.expenseID }) else {
            throw LedgerInputViolation.unknownExpense(expenseID: command.expenseID)
        }
        guard expense.type == .expense else {
            throw LedgerInputViolation.originalExpenseNotExpense(found: expense.type)
        }
        guard expense.isLive else {
            throw LedgerInputViolation.deletedExpense(expenseID: expense.id)
        }
        let refunds = snapshot.transactions.filter {
            $0.isLive && $0.type == .refund && $0.originalExpenseID == expense.id
        }
        let refunded = try Money.sum(refunds.map(\.amount))
        try LedgerInvariants.validateCumulativeRefund(refunded: refunded, original: expense.amount)
        let net = try expense.amount.subtracting(refunded)
        let links = snapshot.expenseBudgetLinks.filter { $0.expenseID == expense.id }
        var provenance = try ProvenanceBuilder(snapshot: snapshot, idPrefix: "delete-expense-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker, planning: true)
        var postings: [PlannedPosting] = []
        var updates: [PlannedSettlementUpdate] = []
        var recoveries: [SettlementRecoveryAudit] = []
        var affected: [String] = []
        for link in links {
            guard let budget = snapshot.budgets.first(where: { $0.id == link.budgetID }) else {
                throw LedgerInputViolation.unknownBudget(budgetID: link.budgetID)
            }
            affected.append(budget.id)
            guard net.isPositive else { continue }
            try provenance.refundRelease(poolID: budget.poolID, expenseID: expense.id,
                amount: net, effectiveDate: expense.accountingDate)
            postings.append(PlannedPosting(poolID: budget.poolID, delta: net,
                effectiveDate: expense.accountingDate))
            if let settlement = SettlementResolver.settlement(snapshot: snapshot,
                budgetID: budget.id, generation: budget.lifecycleGeneration) {
                let effect = try applySettlement(provenance: &provenance, snapshot: snapshot,
                    budget: budget, generation: budget.lifecycleGeneration,
                    settlementID: settlement.id, selections: [],
                    effectiveDate: expense.accountingDate, priorPostings: postings)
                postings.append(contentsOf: effect.postings)
                updates.append(contentsOf: effect.updates)
                recoveries.append(contentsOf: effect.recoveries)
            }
        }
        let members = [expense] + refunds
        let group = TrashGroup(id: "trash-\(command.id)",
            members: members.map { TrashMember(kind: .transaction, id: $0.id) },
            deletedAt: command.recordedAt,
            purgeAfter: command.recordedAt.addingTimeInterval(30 * 24 * 60 * 60))
        let end = refunds.map(\.accountingDate).max() ?? expense.accountingDate
        return try makePlan(command: .deleteExpense(command), snapshot: snapshot,
            transactions: [], transactionStates: members.map { PlannedTransactionState(id: $0.id, deletedAt: command.recordedAt) },
            expenseBudgetLinks: [], postings: postings,
            settlementUpdates: updates, settlementRecoveries: recoveries,
            provenance: provenance, trashGroupCreations: [group],
            affectedStatisticsRange: try LedgerDateRange(start: min(expense.accountingDate, end),
                end: max(expense.accountingDate, end)),
            affectedBudgetIDs: affected, overdraftWarnings: [])
    }

    private static func prepareRestoreExpense(
        _ command: RestoreExpenseCommand,
        snapshot: LedgerSnapshot
    ) throws -> ChangePlan {
        guard let expense = snapshot.transactions.first(where: { $0.id == command.expenseID }) else {
            throw LedgerInputViolation.unknownExpense(expenseID: command.expenseID)
        }
        guard expense.type == .expense else {
            throw LedgerInputViolation.originalExpenseNotExpense(found: expense.type)
        }
        guard !expense.isLive else {
            throw LedgerInputViolation.expenseNotDeleted(expenseID: expense.id)
        }
        guard let group = snapshot.trashGroups.first(where: {
            $0.members.contains(TrashMember(kind: .transaction, id: expense.id))
        }) else {
            throw LedgerInputViolation.unknownTrashGroup(groupID: "expense:\(expense.id)")
        }
        guard group.isRestorable(at: command.recordedAt) else {
            throw LedgerInputViolation.trashExpired(groupID: group.id)
        }
        let memberIDs = Set(group.members.filter { $0.kind == .transaction }.map(\.id))
        let members = snapshot.transactions.filter { memberIDs.contains($0.id) }
        guard members.count == memberIDs.count, members.allSatisfy({ !$0.isLive }) else {
            throw LedgerInputViolation.unknownTrashGroup(groupID: group.id)
        }
        let refunds = members.filter { $0.type == .refund && $0.originalExpenseID == expense.id }
        guard refunds.count == members.count - 1 else {
            throw LedgerInputViolation.unknownTrashGroup(groupID: group.id)
        }
        let refunded = try Money.sum(refunds.map(\.amount))
        try LedgerInvariants.validateCumulativeRefund(refunded: refunded, original: expense.amount)
        let net = try expense.amount.subtracting(refunded)
        let links = snapshot.expenseBudgetLinks.filter { $0.expenseID == expense.id }
        var provenance = try ProvenanceBuilder(snapshot: snapshot, idPrefix: "restore-expense-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker, planning: true)
        var postings: [PlannedPosting] = []
        var updates: [PlannedSettlementUpdate] = []
        var recoveries: [SettlementRecoveryAudit] = []
        var affected: [String] = []
        var settlementIDs = Set<String>()
        for link in links {
            guard let budget = snapshot.budgets.first(where: { $0.id == link.budgetID }) else {
                throw LedgerInputViolation.unknownBudget(budgetID: link.budgetID)
            }
            affected.append(budget.id)
            guard net.isPositive else { continue }
            try provenance.debit(poolID: budget.poolID, amount: net,
                effectiveDate: expense.accountingDate, consumedExpenseID: expense.id)
            postings.append(PlannedPosting(poolID: budget.poolID,
                delta: try net.negated(), effectiveDate: expense.accountingDate))
            if let settlement = SettlementResolver.settlement(snapshot: snapshot,
                budgetID: budget.id, generation: budget.lifecycleGeneration) {
                settlementIDs.insert(settlement.id)
                let effect = try applySettlement(provenance: &provenance, snapshot: snapshot,
                    budget: budget, generation: budget.lifecycleGeneration,
                    settlementID: settlement.id,
                    selections: command.settlementRecoverySelections.filter { $0.settlementID == settlement.id },
                    effectiveDate: expense.accountingDate,
                    fillDeficitForExpenseID: expense.id, priorPostings: postings)
                postings.append(contentsOf: effect.postings)
                updates.append(contentsOf: effect.updates)
                recoveries.append(contentsOf: effect.recoveries)
            }
        }
        for selection in command.settlementRecoverySelections where !settlementIDs.contains(selection.settlementID) {
            throw LedgerInputViolation.unknownSettlement(settlementID: selection.settlementID)
        }
        let end = refunds.map(\.accountingDate).max() ?? expense.accountingDate
        return try makePlan(command: .restoreExpense(command), snapshot: snapshot,
            transactions: [], transactionStates: members.map { PlannedTransactionState(id: $0.id, deletedAt: nil) },
            expenseBudgetLinks: [], postings: postings,
            settlementUpdates: updates, settlementRecoveries: recoveries,
            provenance: provenance, trashGroupDeletions: [group.id],
            affectedStatisticsRange: try LedgerDateRange(start: min(expense.accountingDate, end),
                end: max(expense.accountingDate, end)),
            affectedBudgetIDs: affected, overdraftWarnings: [])
    }

    private static func withdrawIncome(
        _ income: Transaction, selections: [IncomeRecoverySelection], requestedByPool: [String: Money]? = nil, snapshot: LedgerSnapshot,
        provenance: inout ProvenanceBuilder, postings: inout [PlannedPosting]
    ) throws -> [IncomeRecoveryAudit] {
        let roots = try IncomeSourceResolver.roots(snapshot: snapshot, incomeID: income.id)
        guard try Money.sum(roots.map { try $0.originalAmount.subtracting(snapshot.incomeRetractions[$0.id] ?? .zero) }) == income.amount else {
            throw LedgerInputViolation.emptyIdentifier(field: "income.originAmounts")
        }
        let candidates = try IncomeSourceResolver.candidates(snapshot: snapshot, incomeID: income.id)
        guard Set(selections.map { "\($0.rootLotID)#\($0.lotID)" }).count == selections.count else {
            throw LedgerInputViolation.emptyIdentifier(field: "income.duplicateSources")
        }
        for choice in selections {
            guard choice.amount.isPositive, candidates.contains(where: {
                $0.rootLotID == choice.rootLotID && $0.lotID == choice.lotID && $0.poolID == choice.poolID
                    && $0.isAlternative == choice.isAlternative && choice.amount <= $0.available
            }) else { throw LedgerInputViolation.unknownLot(lotID: choice.lotID) }
        }
        var audits: [IncomeRecoveryAudit] = []
        var needed = requestedByPool ?? [:]
        if requestedByPool == nil {
            for root in roots { needed[root.poolID] = try (needed[root.poolID] ?? .zero).adding(root.originalAmount.subtracting(snapshot.incomeRetractions[root.id] ?? .zero)) }
        }
        for root in roots {
            let obligation = try root.originalAmount.subtracting(snapshot.incomeRetractions[root.id] ?? .zero)
            let request = min(obligation, needed[root.poolID] ?? .zero)
            needed[root.poolID] = try (needed[root.poolID] ?? .zero).subtracting(request)
            guard request.isPositive else {
                guard !selections.contains(where: { $0.rootLotID == root.id }) else { throw LedgerInputViolation.unknownLot(lotID: root.id) }
                continue
            }
            let chosen = selections.filter { $0.rootLotID == root.id }
            let selected = try Money.sum(chosen.map(\.amount))
            guard selected <= request else {
                throw LedgerInputViolation.insufficientRecoverableFunds(requested: selected, available: request)
            }
            let automatic = min(try request.subtracting(selected),
                min(try provenance.lotRemaining(lotID: root.id),
                    max(try LedgerCalculator.poolBalance(poolID: root.poolID, postings: snapshot.postings), .zero)))
            if automatic.isPositive {
                try provenance.retractLot(lotID: root.id, amount: automatic, effectiveDate: income.accountingDate)
                postings.append(PlannedPosting(poolID: root.poolID, delta: try automatic.negated(), effectiveDate: income.accountingDate))
                audits.append(IncomeRecoveryAudit(incomeID: income.id, rootLotID: root.id,
                    sourcePoolID: root.poolID, sourceLotID: root.id, amount: automatic, isAlternative: false, hops: []))
            }
            guard try automatic.adding(selected) == request else {
                throw LedgerInputViolation.insufficientRecoverableFunds(requested: request,
                    available: try automatic.adding(selected))
            }
            for choice in chosen {
                let result = try provenance.recoverSettlement(sourceLotID: choice.lotID, amount: choice.amount,
                    targetPoolID: root.poolID, targetSettlementID: nil, targetRootLotID: root.id,
                    isAlternative: choice.isAlternative, effectiveDate: income.accountingDate)
                postings.append(contentsOf: result.postingLegs.map {
                    PlannedPosting(poolID: $0.poolID, delta: $0.delta, effectiveDate: income.accountingDate, settlementID: $0.settlementID)
                })
                try provenance.retractLot(lotID: result.targetLotID, amount: choice.amount, effectiveDate: income.accountingDate)
                postings.append(PlannedPosting(poolID: root.poolID, delta: try choice.amount.negated(), effectiveDate: income.accountingDate))
                audits.append(IncomeRecoveryAudit(incomeID: income.id, rootLotID: root.id,
                    sourcePoolID: choice.poolID, sourceLotID: choice.lotID, amount: choice.amount,
                    isAlternative: choice.isAlternative, hops: result.leg.hops))
            }
        }
        guard needed.values.allSatisfy(\.isZero) else {
            throw LedgerInputViolation.insufficientRecoverableFunds(requested: try Money.sum(needed.values), available: .zero)
        }
        return audits
    }

    /// Income/refund corrections retain their original identifiers and append
    /// economic compensation facts. Expense group corrections use the dedicated
    /// handlers above because they include all live dependent refunds.
    private static func prepareTransactionHistory(_ command: LedgerCommand, snapshot: LedgerSnapshot) throws -> ChangePlan {
        let id: String
        let deleting: Bool
        let restoring: Bool
        let edit: EditTransactionCommand?
        let incomeChoices: [IncomeRecoverySelection]
        let settlementChoices: [SettlementRecoverySelection]
        switch command {
        case .deleteTransaction(let c):
            id = c.transactionID; deleting = true; restoring = false; edit = nil
            incomeChoices = c.incomeRecoverySelections; settlementChoices = c.settlementRecoverySelections
        case .restoreTransaction(let c):
            id = c.transactionID; deleting = false; restoring = true; edit = nil
            incomeChoices = []; settlementChoices = []
        case .editTransaction(let c):
            id = c.transactionID; deleting = false; restoring = false; edit = c
            incomeChoices = c.incomeRecoverySelections; settlementChoices = c.settlementRecoverySelections
        default: throw LedgerInputViolation.emptyIdentifier(field: "history.command")
        }
        guard let original = snapshot.transactions.first(where: { $0.id == id }), original.type != .expense else {
            throw LedgerInputViolation.unknownExpense(expenseID: id)
        }
        guard original.isLive != restoring else {
            throw LedgerInputViolation.expenseNotDeleted(expenseID: id)
        }
        var group: TrashGroup?
        if restoring {
            group = snapshot.trashGroups.first { $0.members.contains(TrashMember(kind: .transaction, id: id)) }
            guard let group, group.members == [TrashMember(kind: .transaction, id: id)] else {
                throw LedgerInputViolation.unknownTrashGroup(groupID: id)
            }
            guard group.isRestorable(at: command.recordedAt) else { throw LedgerInputViolation.trashExpired(groupID: group.id) }
        }
        let category: CategorySnapshot
        if original.type == .refund { category = original.category }
        else if let edit, edit.category.categoryID != original.category.categoryID {
            category = try resolveCategory(edit.category, categories: snapshot.categories)
        } else { category = original.category }
        let after = try Transaction(id: id, type: original.type, amount: edit?.amount ?? original.amount,
            occurredAt: edit?.occurredAt ?? original.occurredAt, recordedAt: original.recordedAt,
            category: category, originalExpenseID: original.originalExpenseID,
            note: edit?.note ?? (edit == nil ? original.note : nil), revision: original.revision + 1)
        var provenance = try ProvenanceBuilder(snapshot: snapshot, idPrefix: "transaction-history-",
            currentOperationID: ProvenanceBuilder.currentOperationMarker, planning: true)
        var postings: [PlannedPosting] = []
        var incomeAudits: [IncomeRecoveryAudit] = []
        var replacements: [PlannedIncomeAllocationsReplacement] = []
        var dates = [original.accountingDate, after.accountingDate]
        if original.type == .income {
            let previous = snapshot.incomeAllocations.filter { $0.incomeID == id }
            let targets = edit?.incomeAllocations.isEmpty == false ? edit!.incomeAllocations :
                previous.map { IncomeAllocationTarget(poolID: $0.poolID, amount: $0.amount) }
            let allocations = try targets.map { try IncomeAllocation(incomeID: id, poolID: $0.poolID, amount: $0.amount) }
            if !deleting { try LedgerInvariants.validateAllocations(income: after.amount, allocations: allocations, pools: snapshot.pools) }
            var beforeByPool: [String: Money] = [:], afterByPool: [String: Money] = [:]
            if !restoring { for allocation in previous { beforeByPool[allocation.poolID] = try (beforeByPool[allocation.poolID] ?? .zero).adding(allocation.amount) } }
            if !deleting { for allocation in allocations { afterByPool[allocation.poolID] = try (afterByPool[allocation.poolID] ?? .zero).adding(allocation.amount) } }
            let pools = Set(beforeByPool.keys).union(afterByPool.keys)
            var reductions: [String: Money] = [:]
            for pool in pools {
                reductions[pool] = max(try (beforeByPool[pool] ?? .zero).subtracting(afterByPool[pool] ?? .zero), .zero)
            }
            if reductions.values.contains(where: \.isPositive) {
                incomeAudits = try withdrawIncome(original, selections: incomeChoices, requestedByPool: reductions, snapshot: snapshot,
                    provenance: &provenance, postings: &postings)
            } else if !incomeChoices.isEmpty { throw LedgerInputViolation.emptyIdentifier(field: "income.unusedSources") }
            for pool in pools.sorted() {
                let old = beforeByPool[pool] ?? .zero, new = afterByPool[pool] ?? .zero
                let additional = max(try new.subtracting(old), .zero)
                if additional.isPositive {
                    if let budget = snapshot.budgets.first(where: { $0.poolID == pool && $0.status == .deleted }), !restoring {
                        throw LedgerInputViolation.deletedBudget(budgetID: budget.id)
                    }
                    try provenance.credit(poolID: pool, amount: additional, effectiveDate: after.accountingDate)
                    postings.append(PlannedPosting(poolID: pool, delta: additional, effectiveDate: after.accountingDate))
                }
                if let edit, edit.occurredAt != original.occurredAt {
                    let retained = min(old, new)
                    if retained.isPositive {
                        postings.append(PlannedPosting(poolID: pool, delta: try retained.negated(), effectiveDate: original.accountingDate))
                        postings.append(PlannedPosting(poolID: pool, delta: retained, effectiveDate: after.accountingDate))
                    }
                }
            }
            if !deleting { replacements = [PlannedIncomeAllocationsReplacement(incomeID: id, allocations: allocations)] }
        } else {
            guard incomeChoices.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "refund.incomeSources") }
            guard let expense = snapshot.transactions.first(where: { $0.id == original.originalExpenseID && $0.isLive && $0.type == .expense }) else {
                throw LedgerInputViolation.deletedExpense(expenseID: original.originalExpenseID ?? "")
            }
            dates.append(expense.accountingDate)
            let otherRefunds = snapshot.transactions.filter { $0.id != id && $0.isLive && $0.type == .refund && $0.originalExpenseID == expense.id }
            if !deleting {
                try LedgerInvariants.validateCumulativeRefund(refunded: Money.sum(otherRefunds.map(\.amount)).adding(after.amount), original: expense.amount)
            }
            let delta = try (deleting ? Money.zero : after.amount).subtracting(restoring ? .zero : original.amount)
            for link in snapshot.expenseBudgetLinks where link.expenseID == expense.id {
                guard let budget = snapshot.budgets.first(where: { $0.id == link.budgetID }) else { throw LedgerInputViolation.unknownBudget(budgetID: link.budgetID) }
                if delta.isPositive {
                    try provenance.refundRelease(poolID: budget.poolID, expenseID: expense.id, amount: delta, effectiveDate: expense.accountingDate)
                } else if delta.isNegative {
                    try provenance.debit(poolID: budget.poolID, amount: delta.negated(), effectiveDate: expense.accountingDate, consumedExpenseID: expense.id)
                }
                if !delta.isZero { postings.append(PlannedPosting(poolID: budget.poolID, delta: delta, effectiveDate: expense.accountingDate)) }
            }
        }
        var updates: [PlannedSettlementUpdate] = []
        var recoveries: [SettlementRecoveryAudit] = []
        let affectedPools = Set(postings.map(\.poolID))
        let affected = snapshot.budgets.filter { affectedPools.contains($0.poolID) }
        var used = Set<String>()
        for budget in affected {
            if let settlement = SettlementResolver.settlement(snapshot: snapshot, budgetID: budget.id, generation: budget.lifecycleGeneration) {
                used.insert(settlement.id)
                let effect = try applySettlement(provenance: &provenance, snapshot: snapshot, budget: budget,
                    generation: budget.lifecycleGeneration, settlementID: settlement.id,
                    selections: settlementChoices.filter { $0.settlementID == settlement.id },
                    effectiveDate: original.accountingDate,
                    fillDeficitForExpenseID: original.originalExpenseID, priorPostings: postings)
                postings.append(contentsOf: effect.postings); updates.append(contentsOf: effect.updates)
                recoveries.append(contentsOf: effect.recoveries)
            }
        }
        for choice in settlementChoices where !used.contains(choice.settlementID) {
            throw LedgerInputViolation.unknownSettlement(settlementID: choice.settlementID)
        }
        let deletedGroup = TrashGroup(id: "trash-\(command.commandID)", members: [TrashMember(kind: .transaction, id: id)],
            deletedAt: command.recordedAt, purgeAfter: command.recordedAt.addingTimeInterval(30 * 24 * 60 * 60))
        return try makePlan(command: command, snapshot: snapshot, transactions: [],
            transactionStates: edit == nil ? [PlannedTransactionState(id: id, deletedAt: deleting ? command.recordedAt : nil)] : [],
            transactionEdits: edit == nil ? [] : [after],
            incomeAllocationReplacements: replacements, incomeRecoveries: incomeAudits,
            expenseBudgetLinks: [], postings: postings, settlementUpdates: updates,
            settlementRecoveries: recoveries, provenance: provenance,
            trashGroupCreations: deleting ? [deletedGroup] : [], trashGroupDeletions: group.map { [$0.id] } ?? [],
            affectedStatisticsRange: try LedgerDateRange(start: dates.min()!, end: dates.max()!),
            affectedBudgetIDs: affected.map(\.id), overdraftWarnings: [])
    }

    // MARK: - Helpers

    private static func makePlan(
        command: LedgerCommand,
        snapshot: LedgerSnapshot,
        transactions: [Transaction],
        transactionStates: [PlannedTransactionState] = [],
        transactionEdits: [Transaction] = [],
        expenseLinksReplacements: [PlannedExpenseLinksReplacement] = [],
        incomeAllocationReplacements: [PlannedIncomeAllocationsReplacement] = [],
        incomeRecoveries: [IncomeRecoveryAudit] = [],
        expenseBudgetLinks: [ExpenseBudgetLink],
        incomeAllocations: [IncomeAllocation] = [],
        postings: [PlannedPosting],
        budgetCreations: [PlannedBudgetCreation] = [],
        budgetAdjustments: [PlannedBudgetAdjustment] = [],
        budgetLifecycles: [PlannedBudgetLifecycle] = [],
        settlementCreations: [PlannedSettlementCreation] = [],
        settlementUpdates: [PlannedSettlementUpdate] = [],
        settlementRecoveries: [SettlementRecoveryAudit] = [],
        provenance: ProvenanceBuilder? = nil,
        categoryCreations: [CategoryDefinition] = [],
        categoryUpdates: [CategoryDefinition] = [],
        trashGroupCreations: [TrashGroup] = [],
        purgedMembers: [TrashMember] = [],
        trashGroupDeletions: [String] = [],
        affectedStatisticsRange: LedgerDateRange?,
        affectedBudgetIDs: [String],
        overdraftWarnings: [OverdraftWarning],
        recoverableCandidates: [RecoverableCandidate] = [],
        alternativeSources: [AlternativeSource] = [],
        recoveryAllocations: [RecoveryAllocation] = []
    ) throws -> ChangePlan {
        var finalWarnings = overdraftWarnings
        switch command.kind {
        case .recordExpense, .adjustBudget, .linkExpenseBudget, .restoreExpense, .editExpense, .deleteTransaction, .editTransaction:
            finalWarnings = try affectedBudgetIDs.compactMap { id in
                guard let budget = snapshot.budgets.first(where: { $0.id == id }) else { return nil }
                let before = try LedgerCalculator.poolBalance(poolID: budget.poolID, postings: snapshot.postings)
                let after = try before.adding(Money.sum(postings.filter { $0.poolID == budget.poolID }.map(\.delta)))
                guard after.isNegative else { return nil }
                return OverdraftWarning(budgetID: id, budgetName: budget.name, remainingBefore: before,
                                        remainingAfter: after, overdraft: try after.negated())
            }
        default: break
        }
        let fingerprint = commandFingerprint(command)
        var lotCreations: [PlannedLot] = []
        var movements: [PlannedMovement] = []
        if let provenance {
            try provenance.validateBalances(
                snapshot: snapshot,
                plannedPostings: postings,
                additionalPools: budgetCreations.map(\.pool)
            )
            let planned = provenance.toPlanned()
            lotCreations = planned.lots
            movements = planned.movements
        }
        // The planID embeds the **complete** fingerprint, not a prefix: a truncated
        // id could collide for two different commands. P2 may shorten it once the
        // fingerprint is a fixed-length digest.
        return ChangePlan(
            planID: "plan-\(snapshot.revision.value)-\(fingerprint)",
            command: command,
            commandFingerprint: fingerprint,
            expectedRevision: snapshot.revision,
            transactions: transactions,
            transactionStates: transactionStates,
            transactionEdits: transactionEdits,
            incomeAllocationReplacements: incomeAllocationReplacements,
            expenseLinksReplacements: expenseLinksReplacements,
            expenseBudgetLinks: expenseBudgetLinks,
            incomeAllocations: incomeAllocations,
            postings: postings,
            budgetCreations: budgetCreations,
            budgetAdjustments: budgetAdjustments,
            budgetLifecycles: budgetLifecycles,
            settlementCreations: settlementCreations,
            settlementUpdates: Dictionary(settlementUpdates.map { ($0.id, $0) }, uniquingKeysWith: { _, last in last }).values.sorted { $0.id < $1.id },
            lotCreations: lotCreations,
            movements: movements,
            categoryCreations: categoryCreations,
            categoryUpdates: categoryUpdates,
            trashGroupCreations: trashGroupCreations,
            purgedMembers: purgedMembers,
            trashGroupDeletions: trashGroupDeletions,
            affectedStatisticsRange: affectedStatisticsRange,
            affectedBudgetIDs: affectedBudgetIDs,
            overdraftWarnings: finalWarnings,
            requiresUserConfirmation: !finalWarnings.isEmpty,
            recoverableCandidates: recoverableCandidates,
            alternativeSources: alternativeSources,
            recoveryAllocations: recoveryAllocations,
            incomeRecoveries: incomeRecoveries,
            settlementRecoveries: settlementRecoveries
        )
    }

    private static func dayRange(_ date: LocalDate) throws -> LedgerDateRange {
        try LedgerDateRange(start: date, end: date)
    }

    /// Freezes a category reference against the **current** `categories` facts
    /// (architecture §6).
    ///
    /// The caller's `name` is never trusted: when a definition exists it is the
    /// source of truth, so a rename is picked up by new transactions while every
    /// historical transaction keeps its frozen snapshot. A reference to an unknown
    /// or soft-deleted definition is refused instead of persisting a dangling or
    /// stale snapshot. `nil` means explicitly uncategorized.
    private static func resolveCategory(
        _ reference: CategorySnapshot,
        categories: [CategoryDefinition]
    ) throws -> CategorySnapshot {
        guard let categoryID = reference.categoryID else {
            return .uncategorized
        }
        guard let definition = categories.first(where: { $0.id == categoryID }) else {
            throw LedgerInputViolation.unknownCategory(categoryID: categoryID)
        }
        guard !definition.isDeleted else {
            throw LedgerInputViolation.deletedCategory(categoryID: categoryID)
        }
        return definition.snapshot()
    }

    /// Self-delimiting, injective encoder for ``commandFingerprint(_:)``.
    ///
    /// Grammar (all text is UTF-8):
    /// * field  := `<decimal byte count> ":" <bytes>`
    /// * some   := `"S" field`
    /// * none   := `"N"`
    /// * list   := `<count field>` `field` × count
    ///
    /// No field value can be confused with another encoding because every field is
    /// consumed by its declared byte count and the tag characters are not digits.
    private struct FingerprintBuilder {
        private var output = ""

        var value: String { output }

        mutating func field(_ value: String) {
            output += "\(value.utf8.count):"
            output += value
        }

        mutating func field(_ value: Int64) {
            field(String(value))
        }

        mutating func field(_ value: UInt64) {
            field(String(value))
        }

        mutating func money(_ value: Money) {
            field(value.cents)
        }

        /// Exact locale-independent timestamp token: the raw IEEE-754 bit pattern,
        /// so the fingerprint never depends on formatting or the current time zone.
        mutating func date(_ value: Date) {
            field(value.timeIntervalSince1970.bitPattern)
        }

        mutating func optional(_ value: String?) {
            if let value {
                output += "S"
                field(value)
            } else {
                output += "N"
            }
        }

        mutating func localDate(_ value: LocalDate) {
            field(value.iso8601)
        }

        mutating func optional(_ value: LocalDate?) {
            if let value {
                output += "S"
                localDate(value)
            } else {
                output += "N"
            }
        }

        mutating func list(_ values: [String]) {
            field(Int64(values.count))
            for value in values {
                field(value)
            }
        }

        mutating func incomeSelections(_ values: [IncomeRecoverySelection]) {
            field(Int64(values.count))
            for value in values {
                field(value.rootLotID); field(value.poolID); field(value.lotID)
                money(value.amount); field(value.isAlternative ? "1" : "0")
            }
        }

        mutating func settlementSelections(_ values: [SettlementRecoverySelection]) {
            field(Int64(values.count))
            for value in values {
                field(value.settlementID)
                field(value.rootLotID)
                field(value.poolID)
                field(value.lotID)
                money(value.amount)
                field(value.isAlternative ? "1" : "0")
            }
        }
    }
}
