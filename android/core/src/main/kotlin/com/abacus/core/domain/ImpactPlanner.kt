package com.abacus.core.domain

import java.time.Instant

/**
 * Pure computation engine that compiles a [LedgerCommand] against a read-only [LedgerSnapshot]
 * into a deterministic [ChangePlan]. Never reads from or writes to storage.
 */
object ImpactPlanner {
    private const val TRASH_RETENTION_SECONDS: Long = 30L * 24L * 60L * 60L

    fun prepare(
        command: LedgerCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan =
        when (command) {
            is LedgerCommand.RecordExpense -> prepareExpense(command.command, snapshot)
            is LedgerCommand.RecordIncome -> prepareIncome(command.command, snapshot)
            is LedgerCommand.RecordRefund -> prepareRefund(command.command, snapshot)
            is LedgerCommand.Transfer -> prepareTransfer(command.command, snapshot)
            is LedgerCommand.Recover -> prepareRecovery(command.command, snapshot)
            is LedgerCommand.CreateBudget -> prepareCreateBudget(command.command, snapshot)
            is LedgerCommand.AdjustBudget -> prepareAdjustBudget(command.command, snapshot)
            is LedgerCommand.ArchiveBudget -> prepareArchiveBudget(command.command, snapshot)
            is LedgerCommand.ExtendBudget -> prepareExtendBudget(command.command, snapshot)
            is LedgerCommand.LinkExpenseBudget -> prepareLinkExpenseBudget(command.command, snapshot)
            is LedgerCommand.CreateCategory -> prepareCreateCategory(command.command, snapshot)
            is LedgerCommand.RenameCategory -> prepareRenameCategory(command.command, snapshot)
            is LedgerCommand.DeleteCategory -> prepareDeleteCategory(command.command, snapshot)
            is LedgerCommand.RestoreCategory -> prepareRestoreCategory(command.command, snapshot)
            is LedgerCommand.PurgeTrash -> preparePurgeTrash(command.command, snapshot)
            is LedgerCommand.DeleteExpense -> prepareDeleteExpense(command.command, snapshot)
            is LedgerCommand.RestoreExpense -> prepareRestoreExpense(command.command, snapshot)
            is LedgerCommand.DeleteTransaction,
            is LedgerCommand.RestoreTransaction,
            is LedgerCommand.EditTransaction,
            -> prepareTransactionHistory(command, snapshot)
            is LedgerCommand.EditExpense -> prepareEditExpense(command.command, snapshot)
            is LedgerCommand.DeleteBudget -> prepareDeleteBudget(command.command, snapshot)
            is LedgerCommand.RestoreBudget -> prepareRestoreBudget(command.command, snapshot)
        }

    /**
     * Deterministic, collision-free injective fingerprint using UTF-8 byte-length prefixes.
     */
    fun commandFingerprint(command: LedgerCommand): String {
        val builder = FingerprintBuilder()
        when (command) {
            is LedgerCommand.RecordExpense -> {
                val c = command.command
                builder.field("expense")
                builder.field(c.id)
                builder.money(c.amount)
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
                builder.optional(c.category.categoryId)
                builder.optional(c.category.name)
                builder.list(c.budgetIds)
                builder.optional(c.note)
                builder.settlementSelections(c.settlementRecoverySelections)
            }
            is LedgerCommand.RecordIncome -> {
                val c = command.command
                builder.field("income")
                builder.field(c.id)
                builder.money(c.amount)
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
                builder.optional(c.category.categoryId)
                builder.optional(c.category.name)
                builder.field(c.allocations.size.toLong())
                for (allocation in c.allocations) {
                    builder.field(allocation.poolId)
                    builder.money(allocation.amount)
                }
                builder.optional(c.note)
            }
            is LedgerCommand.RecordRefund -> {
                val c = command.command
                builder.field("refund")
                builder.field(c.id)
                builder.money(c.amount)
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
                builder.field(c.originalExpenseId)
                builder.optional(c.category.categoryId)
                builder.optional(c.category.name)
                builder.optional(c.note)
            }
            is LedgerCommand.Transfer -> {
                val c = command.command
                builder.field("transfer")
                builder.field(c.id)
                builder.money(c.amount)
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
                builder.field(c.sourcePoolId)
                builder.field(c.destinationPoolId)
                builder.optional(c.note)
            }
            is LedgerCommand.Recover -> {
                val c = command.command
                builder.field("recover")
                builder.field(c.id)
                builder.field(c.originalExpenseId)
                builder.field(c.targetPoolId)
                builder.field(c.deficitId)
                builder.list(c.invalidSourceLotIds)
                builder.field(c.selections.size.toLong())
                for (selection in c.selections) {
                    builder.field(selection.poolId)
                    builder.field(selection.lotId)
                    builder.money(selection.amount)
                    builder.field(if (selection.isAlternative) "1" else "0")
                }
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
                builder.optional(c.note)
            }
            is LedgerCommand.CreateBudget -> {
                val c = command.command
                builder.field("createBudget")
                builder.field(c.id)
                builder.field(c.name)
                builder.money(c.amount)
                builder.field(c.startDate.iso8601)
                builder.field(c.endDate.iso8601)
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
            }
            is LedgerCommand.AdjustBudget -> {
                val c = command.command
                builder.field("adjustBudget")
                builder.field(c.id)
                builder.field(c.budgetId)
                builder.optional(c.newName)
                builder.optional(c.newEndDate?.iso8601)
                builder.money(c.amountDelta)
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
                builder.optional(c.note)
                builder.settlementSelections(c.settlementRecoverySelections)
            }
            is LedgerCommand.ArchiveBudget -> {
                val c = command.command
                builder.field("archiveBudget")
                builder.field(c.id)
                builder.field(c.budgetId)
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
                builder.optional(c.note)
            }
            is LedgerCommand.ExtendBudget -> {
                val c = command.command
                builder.field("extendBudget")
                builder.field(c.id)
                builder.field(c.budgetId)
                builder.field(c.newEndDate.iso8601)
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
                builder.optional(c.note)
                builder.settlementSelections(c.recoverySelections)
            }
            is LedgerCommand.LinkExpenseBudget -> {
                val c = command.command
                builder.field("linkExpenseBudget")
                builder.field(c.id)
                builder.field(c.expenseId)
                builder.field(c.budgetId)
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
                builder.optional(c.note)
                builder.settlementSelections(c.recoverySelections)
            }
            is LedgerCommand.CreateCategory -> {
                val c = command.command
                builder.field("createCategory")
                builder.field(c.id)
                builder.field(c.name)
                builder.optional(c.icon)
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
            }
            is LedgerCommand.RenameCategory -> {
                val c = command.command
                builder.field("renameCategory")
                builder.field(c.id)
                builder.field(c.categoryId)
                builder.field(c.newName)
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
            }
            is LedgerCommand.DeleteCategory -> {
                val c = command.command
                builder.field("deleteCategory")
                builder.field(c.id)
                builder.field(c.categoryId)
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
            }
            is LedgerCommand.RestoreCategory -> {
                val c = command.command
                builder.field("restoreCategory")
                builder.field(c.id)
                builder.field(c.categoryId)
                builder.instant(c.recordedAt)
            }
            is LedgerCommand.PurgeTrash -> {
                val c = command.command
                builder.field("purgeTrash")
                builder.field(c.id)
                builder.list(c.groupIds)
                builder.instant(c.recordedAt)
            }
            is LedgerCommand.DeleteExpense -> {
                val c = command.command
                builder.field("deleteExpense")
                builder.field(c.id)
                builder.field(c.expenseId)
                builder.instant(c.recordedAt)
            }
            is LedgerCommand.RestoreExpense -> {
                val c = command.command
                builder.field("restoreExpense")
                builder.field(c.id)
                builder.field(c.expenseId)
                builder.instant(c.recordedAt)
                builder.settlementSelections(c.settlementRecoverySelections)
            }
            is LedgerCommand.EditExpense -> {
                val c = command.command
                builder.field("editExpense")
                builder.field(c.id)
                builder.field(c.expenseId)
                builder.money(c.amount)
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
                builder.optional(c.category.categoryId)
                builder.optional(c.category.name)
                builder.list(c.budgetIds)
                builder.optional(c.note)
                builder.settlementSelections(c.settlementRecoverySelections)
            }
            is LedgerCommand.DeleteTransaction -> {
                val c = command.command
                builder.field("deleteTransaction")
                builder.field(c.id)
                builder.field(c.transactionId)
                builder.instant(c.recordedAt)
                builder.incomeSelections(c.incomeRecoverySelections)
                builder.settlementSelections(c.settlementRecoverySelections)
            }
            is LedgerCommand.RestoreTransaction -> {
                val c = command.command
                builder.field("restoreTransaction")
                builder.field(c.id)
                builder.field(c.transactionId)
                builder.instant(c.recordedAt)
            }
            is LedgerCommand.EditTransaction -> {
                val c = command.command
                builder.field("editTransaction")
                builder.field(c.id)
                builder.field(c.transactionId)
                builder.money(c.amount)
                builder.instant(c.occurredAt)
                builder.instant(c.recordedAt)
                builder.optional(c.category.categoryId)
                builder.optional(c.category.name)
                builder.optional(c.note)
                builder.field(c.incomeAllocations.size.toLong())
                for (allocation in c.incomeAllocations) {
                    builder.field(allocation.poolId)
                    builder.money(allocation.amount)
                }
                builder.incomeSelections(c.incomeRecoverySelections)
                builder.settlementSelections(c.settlementRecoverySelections)
            }
            is LedgerCommand.DeleteBudget -> {
                val c = command.command
                builder.field("deleteBudget")
                builder.field(c.id)
                builder.field(c.budgetId)
                builder.instant(c.recordedAt)
            }
            is LedgerCommand.RestoreBudget -> {
                val c = command.command
                builder.field("restoreBudget")
                builder.field(c.id)
                builder.field(c.budgetId)
                builder.instant(c.recordedAt)
                builder.settlementSelections(c.recoverySelections)
            }
        }
        return builder.value()
    }

    // MARK: - Expense (scenarios A, B, C, E)

    private fun prepareExpense(
        command: ExpenseCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        val transaction = Transaction.create(
            id = command.id,
            type = TransactionType.EXPENSE,
            amount = command.amount,
            occurredAt = command.occurredAt,
            recordedAt = command.recordedAt,
            category = resolveCategory(command.category, snapshot.categories),
            note = command.note,
        )
        LedgerInvariants.validateTransactionAmount(transaction.amount)

        val budgetsById = snapshot.budgets.associateBy { it.id }
        val links = ArrayList<ExpenseBudgetLink>(command.budgetIds.size)
        val seenBudgets = HashSet<String>()

        for (budgetId in command.budgetIds) {
            if (!seenBudgets.add(budgetId)) {
                throw LedgerInvariantViolation.DuplicateBudgetLink(
                    expenseId = command.id,
                    budgetId = budgetId,
                )
            }
            val budget = budgetsById[budgetId] ?: throw LedgerInputViolation.UnknownBudget(budgetId)
            if (budget.status == BudgetStatus.DELETED) {
                throw LedgerInputViolation.DeletedBudget(budgetId)
            }
            LedgerInvariants.validateBudgetContains(
                budget = budget,
                date = transaction.accountingDate,
                expenseId = command.id,
            )
            links.add(
                ExpenseBudgetLink(
                    expenseId = command.id,
                    budgetId = budgetId,
                    deductedAmount = transaction.amount,
                ),
            )
        }
        LedgerInvariants.validateBudgetLinks(expense = transaction, links = links)

        val knownPoolIds = snapshot.pools.mapTo(HashSet()) { it.id }
        val postings = ArrayList<PlannedPosting>(links.size)
        val warnings = ArrayList<OverdraftWarning>()
        val affectedBudgetIds = ArrayList<String>(links.size)
        val affectedPools = HashSet<String>()

        val archivedBudgetIds = HashSet<String>()
        for (link in links) {
            val budget = budgetsById[link.budgetId] ?: continue
            val settlement = SettlementResolver.settlement(
                snapshot = snapshot,
                budgetId = budget.id,
                generation = budget.lifecycleGeneration,
            )
            if (settlement != null && SettlementResolver.netCarriedAmount(snapshot, settlement).isPositive) {
                archivedBudgetIds.add(budget.id)
            }
        }

        for (link in links) {
            val budget = budgetsById[link.budgetId] ?: continue
            if (budget.poolId !in knownPoolIds) {
                throw LedgerInputViolation.UnknownPool(budget.poolId)
            }
            val before = LedgerCalculator.poolBalance(poolId = budget.poolId, postings = snapshot.postings)
            val after = LedgerCalculator.remainingAfterDeduction(
                currentBalance = before,
                expenseAmount = transaction.amount,
            )
            postings.add(
                PlannedPosting(
                    poolId = budget.poolId,
                    delta = transaction.amount.negatedExact(),
                    effectiveDate = transaction.accountingDate,
                ),
            )
            if (after.isNegative && budget.id !in archivedBudgetIds) {
                warnings.add(
                    OverdraftWarning(
                        budgetId = budget.id,
                        budgetName = budget.name,
                        remainingBefore = before,
                        remainingAfter = after,
                        overdraft = LedgerCalculator.overdraftAmount(after),
                    ),
                )
            }
            if (affectedPools.add(budget.poolId)) {
                affectedBudgetIds.add(budget.id)
            }
        }

        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "expense-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        for (link in links) {
            val budget = budgetsById[link.budgetId] ?: continue
            provenance.debit(
                poolId = budget.poolId,
                amount = link.deductedAmount,
                effectiveDate = transaction.accountingDate,
                consumedExpenseId = transaction.id,
            )
        }

        val settlementCreations = ArrayList<PlannedSettlementCreation>()
        val settlementUpdates = ArrayList<PlannedSettlementUpdate>()
        val settlementRecoveries = ArrayList<SettlementRecoveryAudit>()
        if (command.settlementRecoverySelections.isNotEmpty() && archivedBudgetIds.isEmpty()) {
            throw LedgerInputViolation.UnknownSettlement(command.settlementRecoverySelections[0].settlementId)
        }
        val affectedSettlementIds = snapshot.settlements
            .filter { settlement ->
                settlement.budgetId in archivedBudgetIds &&
                    snapshot.budgets.any { budget ->
                        budget.id == settlement.budgetId &&
                            budget.lifecycleGeneration == settlement.lifecycleGeneration
                    }
            }
            .mapTo(HashSet()) { it.id }
        for (selection in command.settlementRecoverySelections) {
            if (selection.settlementId !in affectedSettlementIds) {
                throw LedgerInputViolation.UnknownSettlement(selection.settlementId)
            }
        }
        for (budgetId in affectedBudgetIds) {
            if (budgetId !in archivedBudgetIds) continue
            val budget = budgetsById[budgetId] ?: continue
            val settlement = SettlementResolver.settlement(
                snapshot = snapshot,
                budgetId = budget.id,
                generation = budget.lifecycleGeneration,
            ) ?: continue
            val effect = applySettlement(
                provenance = provenance,
                snapshot = snapshot,
                budget = budget,
                generation = budget.lifecycleGeneration,
                settlementId = settlement.id,
                selections = command.settlementRecoverySelections.filter { it.settlementId == settlement.id },
                effectiveDate = transaction.accountingDate,
                fillDeficitForExpenseId = transaction.id,
                priorPostings = postings,
            )
            postings.addAll(effect.postings)
            settlementCreations.addAll(effect.creations)
            settlementUpdates.addAll(effect.updates)
            settlementRecoveries.addAll(effect.recoveries)
        }

        return makePlan(
            command = LedgerCommand.RecordExpense(command),
            snapshot = snapshot,
            transactions = listOf(transaction),
            expenseBudgetLinks = links,
            postings = postings,
            settlementCreations = settlementCreations,
            settlementUpdates = settlementUpdates,
            settlementRecoveries = settlementRecoveries,
            provenance = provenance,
            affectedStatisticsRange = dayRange(transaction.accountingDate),
            affectedBudgetIds = affectedBudgetIds,
            overdraftWarnings = warnings,
        )
    }

    // MARK: - Income (scenario F)

    private fun prepareIncome(
        command: IncomeCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        val transaction = Transaction.create(
            id = command.id,
            type = TransactionType.INCOME,
            amount = command.amount,
            occurredAt = command.occurredAt,
            recordedAt = command.recordedAt,
            category = resolveCategory(command.category, snapshot.categories),
            note = command.note,
        )
        LedgerInvariants.validateTransactionAmount(transaction.amount)

        val allocations = command.allocations.map { target ->
            IncomeAllocation(
                incomeId = command.id,
                poolId = target.poolId,
                amount = target.amount,
            )
        }
        LedgerInvariants.validateAllocations(
            income = transaction.amount,
            allocations = allocations,
            pools = snapshot.pools,
        )
        for (allocation in allocations) {
            val deletedBudget = snapshot.budgets.firstOrNull {
                it.poolId == allocation.poolId && it.status == BudgetStatus.DELETED
            }
            if (deletedBudget != null) {
                throw LedgerInputViolation.DeletedBudget(deletedBudget.id)
            }
        }

        val postings = allocations.mapTo(ArrayList(allocations.size)) { allocation ->
            PlannedPosting(
                poolId = allocation.poolId,
                delta = allocation.amount,
                effectiveDate = transaction.accountingDate,
            )
        }

        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "income-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        for (allocation in allocations) {
            provenance.credit(
                poolId = allocation.poolId,
                amount = allocation.amount,
                effectiveDate = transaction.accountingDate,
            )
        }

        val settlementCreations = ArrayList<PlannedSettlementCreation>()
        val settlementUpdates = ArrayList<PlannedSettlementUpdate>()
        val allocatedPools = allocations.mapTo(HashSet()) { it.poolId }
        for (budget in snapshot.budgets) {
            if (budget.poolId !in allocatedPools) continue
            val settlement = SettlementResolver.settlement(
                snapshot = snapshot,
                budgetId = budget.id,
                generation = budget.lifecycleGeneration,
            ) ?: continue
            val effect = applySettlement(
                provenance = provenance,
                snapshot = snapshot,
                budget = budget,
                generation = budget.lifecycleGeneration,
                settlementId = settlement.id,
                selections = emptyList(),
                effectiveDate = transaction.accountingDate,
                priorPostings = postings,
            )
            postings.addAll(effect.postings)
            settlementCreations.addAll(effect.creations)
            settlementUpdates.addAll(effect.updates)
        }

        return makePlan(
            command = LedgerCommand.RecordIncome(command),
            snapshot = snapshot,
            transactions = listOf(transaction),
            expenseBudgetLinks = emptyList(),
            incomeAllocations = allocations,
            postings = postings,
            settlementCreations = settlementCreations,
            settlementUpdates = settlementUpdates,
            provenance = provenance,
            affectedStatisticsRange = dayRange(transaction.accountingDate),
            affectedBudgetIds = emptyList(),
            overdraftWarnings = emptyList(),
        )
    }

    // MARK: - Refund (scenario G)

    private fun prepareRefund(
        command: RefundCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        val original = snapshot.transactions.firstOrNull { it.id == command.originalExpenseId }
            ?: throw LedgerInputViolation.UnknownExpense(command.originalExpenseId)

        val cumulative = LedgerInvariants.validateRefund(
            original = original,
            existingRefunds = snapshot.transactions,
            refundAmount = command.amount,
        )
        val links = snapshot.expenseBudgetLinks.filter { it.expenseId == original.id }
        LedgerInvariants.validateRefundRestorations(
            original = original,
            links = links,
            cumulativeRefund = cumulative,
        )

        val transaction = Transaction.create(
            id = command.id,
            type = TransactionType.REFUND,
            amount = command.amount,
            occurredAt = command.occurredAt,
            recordedAt = command.recordedAt,
            category = original.category,
            originalExpenseId = original.id,
            note = command.note,
        )

        val budgetsById = snapshot.budgets.associateBy { it.id }
        val knownPoolIds = snapshot.pools.mapTo(HashSet()) { it.id }
        val postings = ArrayList<PlannedPosting>(links.size)
        val affectedBudgetIds = ArrayList<String>(links.size)
        val seenBudgets = HashSet<String>()

        for (link in links) {
            val budget = budgetsById[link.budgetId] ?: throw LedgerInputViolation.UnknownBudget(link.budgetId)
            if (budget.poolId !in knownPoolIds) {
                throw LedgerInputViolation.UnknownPool(budget.poolId)
            }
            if (seenBudgets.add(budget.id)) {
                affectedBudgetIds.add(budget.id)
            }
            postings.add(
                PlannedPosting(
                    poolId = budget.poolId,
                    delta = transaction.amount,
                    effectiveDate = original.accountingDate,
                ),
            )
        }

        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "refund-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        for (link in links) {
            val budget = budgetsById[link.budgetId] ?: continue
            provenance.refundRelease(
                poolId = budget.poolId,
                expenseId = original.id,
                amount = transaction.amount,
                effectiveDate = original.accountingDate,
            )
        }

        val settlementCreations = ArrayList<PlannedSettlementCreation>()
        val settlementUpdates = ArrayList<PlannedSettlementUpdate>()
        val settlementRecoveries = ArrayList<SettlementRecoveryAudit>()
        for (budgetId in affectedBudgetIds) {
            val budget = budgetsById[budgetId] ?: continue
            val settlement = SettlementResolver.settlement(
                snapshot = snapshot,
                budgetId = budget.id,
                generation = budget.lifecycleGeneration,
            ) ?: continue
            val effect = applySettlement(
                provenance = provenance,
                snapshot = snapshot,
                budget = budget,
                generation = budget.lifecycleGeneration,
                settlementId = settlement.id,
                selections = emptyList(),
                effectiveDate = original.accountingDate,
                priorPostings = postings,
            )
            postings.addAll(effect.postings)
            settlementCreations.addAll(effect.creations)
            settlementUpdates.addAll(effect.updates)
            settlementRecoveries.addAll(effect.recoveries)
        }

        val originalDate = original.accountingDate
        val arrivalDate = transaction.accountingDate
        val startDate = if (originalDate <= arrivalDate) originalDate else arrivalDate
        val endDate = if (originalDate >= arrivalDate) originalDate else arrivalDate

        return makePlan(
            command = LedgerCommand.RecordRefund(command),
            snapshot = snapshot,
            transactions = listOf(transaction),
            expenseBudgetLinks = emptyList(),
            postings = postings,
            settlementCreations = settlementCreations,
            settlementUpdates = settlementUpdates,
            settlementRecoveries = settlementRecoveries,
            provenance = provenance,
            affectedStatisticsRange = LedgerDateRange(start = startDate, end = endDate),
            affectedBudgetIds = affectedBudgetIds,
            overdraftWarnings = emptyList(),
        )
    }

    // MARK: - Transfer

    private fun prepareTransfer(
        command: TransferCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("transfer.id")
        }
        LedgerInvariants.validateTransactionAmount(command.amount)
        if (command.sourcePoolId == command.destinationPoolId) {
            throw LedgerInputViolation.InsufficientPoolBalance(
                poolId = command.sourcePoolId,
                balance = Money.ZERO,
                requested = command.amount,
            )
        }
        val source = snapshot.pools.firstOrNull { it.id == command.sourcePoolId }
            ?: throw LedgerInputViolation.UnknownPool(command.sourcePoolId)
        val destination = snapshot.pools.firstOrNull { it.id == command.destinationPoolId }
            ?: throw LedgerInputViolation.UnknownPool(command.destinationPoolId)

        val deletedBudget = snapshot.budgets.firstOrNull {
            (it.poolId == source.id || it.poolId == destination.id) && it.status == BudgetStatus.DELETED
        }
        if (deletedBudget != null) {
            throw LedgerInputViolation.DeletedBudget(deletedBudget.id)
        }

        val effectiveDate = LedgerDate.fromInstant(command.occurredAt)
        val currentBalance = LedgerCalculator.poolBalance(poolId = source.id, postings = snapshot.postings)
        LedgerInvariants.validateTransferSource(
            source = source,
            currentBalance = currentBalance,
            amount = command.amount,
        )

        val postings = mutableListOf(
            PlannedPosting(
                poolId = source.id,
                delta = command.amount.negatedExact(),
                effectiveDate = effectiveDate,
            ),
            PlannedPosting(
                poolId = destination.id,
                delta = command.amount,
                effectiveDate = effectiveDate,
            ),
        )

        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "transfer-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        provenance.transfer(
            sourcePoolId = source.id,
            destinationPoolId = destination.id,
            amount = command.amount,
            effectiveDate = effectiveDate,
        )

        val settlementCreations = ArrayList<PlannedSettlementCreation>()
        val settlementUpdates = ArrayList<PlannedSettlementUpdate>()
        val destinationBudget = snapshot.budgets.firstOrNull { it.poolId == destination.id }
        if (destinationBudget != null) {
            val settlement = SettlementResolver.settlement(
                snapshot = snapshot,
                budgetId = destinationBudget.id,
                generation = destinationBudget.lifecycleGeneration,
            )
            if (settlement != null) {
                val effect = applySettlement(
                    provenance = provenance,
                    snapshot = snapshot,
                    budget = destinationBudget,
                    generation = destinationBudget.lifecycleGeneration,
                    settlementId = settlement.id,
                    selections = emptyList(),
                    effectiveDate = effectiveDate,
                    priorPostings = postings,
                )
                postings.addAll(effect.postings)
                settlementCreations.addAll(effect.creations)
                settlementUpdates.addAll(effect.updates)
            }
        }

        return makePlan(
            command = LedgerCommand.Transfer(command),
            snapshot = snapshot,
            transactions = emptyList(),
            expenseBudgetLinks = emptyList(),
            postings = postings,
            settlementCreations = settlementCreations,
            settlementUpdates = settlementUpdates,
            provenance = provenance,
            affectedStatisticsRange = null,
            affectedBudgetIds = emptyList(),
            overdraftWarnings = emptyList(),
        )
    }

    // MARK: - Explicit recovery (P4)

    private fun prepareRecovery(
        command: RecoveryCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("recovery.id")
        }
        if (command.originalExpenseId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("recovery.originalExpenseId")
        }
        if (command.deficitId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("recovery.deficitId")
        }
        val targetPool = snapshot.pools.firstOrNull { it.id == command.targetPoolId }
            ?: throw LedgerInputViolation.UnknownPool(command.targetPoolId)
        val original = snapshot.transactions.firstOrNull { it.id == command.originalExpenseId }
            ?: throw LedgerInputViolation.UnknownExpense(command.originalExpenseId)
        if (original.type != TransactionType.EXPENSE) {
            throw LedgerInputViolation.OriginalExpenseNotExpense(original.type)
        }

        val gap = ProvenanceResolver.gap(
            snapshot = snapshot,
            originalExpenseId = original.id,
            targetPoolId = targetPool.id,
            deficitId = command.deficitId,
        ) ?: run {
            val all = ProvenanceResolver.unresolvedGaps(snapshot = snapshot, originalExpenseId = original.id)
            if (all.isEmpty()) {
                throw LedgerInvariantViolation.RecoveryGapAlreadyResolved(original.id)
            }
            throw LedgerInvariantViolation.RecoveryTargetNotGap(
                targetPoolId = targetPool.id,
                expenseId = original.id,
                deficitId = command.deficitId,
            )
        }

        if (command.selections.isEmpty()) {
            throw LedgerInvariantViolation.RecoveryGapMismatch(
                expenseId = original.id,
                unresolved = gap.unresolved,
                selected = Money.ZERO,
            )
        }

        val invalidSource = ProvenanceResolver.invalidSourceLotIds(
            snapshot = snapshot,
            originalExpenseId = original.id,
            targetPoolId = targetPool.id,
            deficitId = gap.deficitId,
        )
        val providedSorted = command.invalidSourceLotIds.sorted()
        if (providedSorted != invalidSource) {
            throw LedgerInvariantViolation.RecoveryInvalidSourceMismatch(
                expenseId = original.id,
                expected = invalidSource,
                provided = providedSorted,
            )
        }

        val candidates = ProvenanceResolver.sameSourceCandidates(
            snapshot = snapshot,
            originalExpenseId = original.id,
            targetPoolId = targetPool.id,
            deficitId = gap.deficitId,
        )
        val alternativeSources = ProvenanceResolver.relatedAlternativeSources(
            snapshot = snapshot,
            invalidSourceLotIds = invalidSource,
            targetPoolId = targetPool.id,
            excludingLotIds = candidates.map { it.lotId },
        )

        val effectiveDate = LedgerDate.fromInstant(command.occurredAt)
        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "recover-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )

        var selectedTotal = Money.ZERO
        val perPool = HashMap<String, Money>()
        val seenLots = HashSet<String>()
        val postings = ArrayList<PlannedPosting>()
        val legs = ArrayList<RecoveryAllocation.Leg>()

        for (selection in command.selections) {
            if (!selection.amount.isPositive) {
                throw LedgerInvariantViolation.TransactionAmountNotPositive(selection.amount)
            }
            if (!seenLots.add(selection.lotId)) {
                throw LedgerInvariantViolation.DuplicateRecoveryLot(selection.lotId)
            }
            val candidate = candidates.firstOrNull {
                it.lotId == selection.lotId && it.poolId == selection.poolId
            }
            val alternative = alternativeSources.firstOrNull {
                it.lotId == selection.lotId && it.poolId == selection.poolId
            }
            if (selection.isAlternative) {
                if (alternative == null || candidate != null) {
                    throw LedgerInvariantViolation.RecoverySourceNotAllowed(
                        lotId = selection.lotId,
                        poolId = selection.poolId,
                    )
                }
                if (selection.amount > alternative.available) {
                    throw LedgerInvariantViolation.RecoverySelectionExceedsAvailable(
                        lotId = selection.lotId,
                        requested = selection.amount,
                        available = alternative.available,
                    )
                }
            } else {
                if (candidate == null) {
                    throw LedgerInvariantViolation.RecoverySourceNotAllowed(
                        lotId = selection.lotId,
                        poolId = selection.poolId,
                    )
                }
                if (selection.amount > candidate.recoverable) {
                    throw LedgerInvariantViolation.RecoverySelectionExceedsAvailable(
                        lotId = selection.lotId,
                        requested = selection.amount,
                        available = candidate.recoverable,
                    )
                }
            }

            selectedTotal = selectedTotal.plusExact(selection.amount)
            perPool[selection.poolId] = (perPool[selection.poolId] ?: Money.ZERO).plusExact(selection.amount)

            val result = provenance.recover(
                sourceLotId = selection.lotId,
                amount = selection.amount,
                targetPoolId = targetPool.id,
                expenseId = original.id,
                deficitId = gap.deficitId,
                invalidSourceLotIds = invalidSource,
                isAlternative = selection.isAlternative,
                effectiveDate = effectiveDate,
            )
            legs.add(result.allocationLeg)
            for (leg in result.postingLegs) {
                postings.add(
                    PlannedPosting(
                        poolId = leg.poolId,
                        delta = leg.delta,
                        effectiveDate = effectiveDate,
                    ),
                )
            }
        }

        for ((poolId, total) in perPool) {
            val balance = LedgerCalculator.poolBalance(poolId = poolId, postings = snapshot.postings)
            val positive = if (balance.isNegative) Money.ZERO else balance
            if (total > positive) {
                throw LedgerInvariantViolation.RecoverySelectionExceedsAvailable(
                    lotId = poolId,
                    requested = total,
                    available = positive,
                )
            }
        }

        if (selectedTotal != gap.unresolved) {
            throw LedgerInvariantViolation.RecoveryGapMismatch(
                expenseId = original.id,
                unresolved = gap.unresolved,
                selected = selectedTotal,
            )
        }

        val allocation = RecoveryAllocation(
            originalExpenseId = original.id,
            targetPoolId = targetPool.id,
            deficitId = gap.deficitId,
            invalidSourceLotIds = invalidSource,
            legs = legs,
        )

        return makePlan(
            command = LedgerCommand.Recover(command),
            snapshot = snapshot,
            transactions = emptyList(),
            expenseBudgetLinks = emptyList(),
            postings = postings,
            provenance = provenance,
            affectedStatisticsRange = null,
            affectedBudgetIds = emptyList(),
            overdraftWarnings = emptyList(),
            recoverableCandidates = candidates,
            alternativeSources = alternativeSources,
            recoveryAllocations = listOf(allocation),
        )
    }

    // MARK: - Budget management

    private fun prepareCreateBudget(
        command: CreateBudgetCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("budget.id")
        }
        if (command.name.isBlank()) {
            throw LedgerInputViolation.EmptyName("budget.name")
        }
        if (!command.amount.isPositive) {
            throw LedgerInvariantViolation.BudgetIssuanceNotPositive(command.amount)
        }
        if (snapshot.budgets.any { it.id == command.id }) {
            throw LedgerInputViolation.DuplicateBudget(command.id)
        }

        val occurredDate = LedgerDate.fromInstant(command.occurredAt)
        val status = BudgetStatus.resolve(
            today = occurredDate,
            start = command.startDate,
            end = command.endDate,
        )
        val poolId = "pool-budget-${command.id}"
        if (snapshot.pools.any { it.id == poolId }) {
            throw LedgerInvariantViolation.DuplicatePool(poolId)
        }
        val pool = Pool(id = poolId, kind = PoolKind.BUDGET, budgetId = command.id)
        val budget = Budget(
            id = command.id,
            name = command.name,
            poolId = poolId,
            startDate = command.startDate,
            endDate = command.endDate,
            status = status,
            lifecycleGeneration = 1,
        )
        val creation = PlannedBudgetCreation(
            budget = budget,
            pool = pool,
            initialAmount = command.amount,
            effectiveDate = command.startDate,
        )
        val postings = listOf(
            PlannedPosting(
                poolId = poolId,
                delta = command.amount,
                effectiveDate = command.startDate,
            ),
        )
        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "create-budget-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        provenance.credit(
            poolId = poolId,
            amount = command.amount,
            effectiveDate = command.startDate,
        )
        return makePlan(
            command = LedgerCommand.CreateBudget(command),
            snapshot = snapshot,
            transactions = emptyList(),
            expenseBudgetLinks = emptyList(),
            postings = postings,
            budgetCreations = listOf(creation),
            provenance = provenance,
            affectedStatisticsRange = null,
            affectedBudgetIds = listOf(budget.id),
            overdraftWarnings = emptyList(),
        )
    }

    private fun prepareAdjustBudget(
        command: AdjustBudgetCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("adjustment.id")
        }
        if (command.budgetId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("adjustment.budgetId")
        }
        val budget = snapshot.budgets.firstOrNull { it.id == command.budgetId }
            ?: throw LedgerInputViolation.UnknownBudget(command.budgetId)
        if (budget.status == BudgetStatus.DELETED) {
            throw LedgerInputViolation.DeletedBudget(budget.id)
        }
        if (snapshot.pools.none { it.id == budget.poolId }) {
            throw LedgerInputViolation.UnknownPool(budget.poolId)
        }
        val newName = command.newName ?: budget.name
        if (newName.isBlank()) {
            throw LedgerInputViolation.EmptyName("budget.name")
        }
        val newEndDate = command.newEndDate ?: budget.endDate
        if (budget.startDate > newEndDate) {
            throw LedgerError.Invariant(
                LedgerInvariantViolation.InvalidDateRange(start = budget.startDate, end = newEndDate),
            )
        }
        val existingSettlement = SettlementResolver.settlement(
            snapshot = snapshot,
            budgetId = budget.id,
            generation = budget.lifecycleGeneration,
        )
        val isArchived = existingSettlement != null || budget.status == BudgetStatus.ARCHIVED
        if (isArchived && command.newEndDate != null && newEndDate != budget.endDate) {
            throw LedgerInputViolation.ArchivedBudgetRequiresExtension(budget.id)
        }
        if (newEndDate < budget.endDate) {
            val transactionsById = snapshot.transactions.associateBy { it.id }
            val orphanedExpenseIds = snapshot.expenseBudgetLinks
                .asSequence()
                .filter { it.budgetId == budget.id }
                .mapNotNull { link ->
                    val expense = transactionsById[link.expenseId] ?: return@mapNotNull null
                    if (expense.isLive && expense.accountingDate > newEndDate) expense.id else null
                }
                .distinct()
                .sorted()
                .toList()
            if (orphanedExpenseIds.isNotEmpty()) {
                throw LedgerInvariantViolation.BudgetShorteningConflictsWithLinkedExpenses(
                    budgetId = budget.id,
                    newEndDate = newEndDate,
                    linkedExpenseIds = orphanedExpenseIds,
                )
            }
        }

        val effectiveDate = LedgerDate.fromInstant(command.occurredAt)
        val balanceBefore = LedgerCalculator.poolBalance(poolId = budget.poolId, postings = snapshot.postings)
        val postings = ArrayList<PlannedPosting>(2)
        val warnings = ArrayList<OverdraftWarning>(1)
        if (command.amountDelta != Money.ZERO) {
            postings.add(
                PlannedPosting(
                    poolId = budget.poolId,
                    delta = command.amountDelta,
                    effectiveDate = effectiveDate,
                ),
            )
            val after = balanceBefore.plusExact(command.amountDelta)
            if (after.isNegative && !isArchived) {
                warnings.add(
                    OverdraftWarning(
                        budgetId = budget.id,
                        budgetName = newName,
                        remainingBefore = balanceBefore,
                        remainingAfter = after,
                        overdraft = LedgerCalculator.overdraftAmount(after),
                    ),
                )
            }
        }

        val adjustment = PlannedBudgetAdjustment(
            budgetId = budget.id,
            poolId = budget.poolId,
            previousName = budget.name,
            newName = newName,
            previousEndDate = budget.endDate,
            newEndDate = newEndDate,
            amountDelta = command.amountDelta,
            effectiveDate = effectiveDate,
            note = command.note,
        )
        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "adjust-budget-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        if (command.amountDelta.isPositive) {
            provenance.credit(
                poolId = budget.poolId,
                amount = command.amountDelta,
                effectiveDate = effectiveDate,
            )
        } else if (command.amountDelta.isNegative) {
            provenance.debit(
                poolId = budget.poolId,
                amount = command.amountDelta.negatedExact(),
                effectiveDate = effectiveDate,
                consumedExpenseId = null,
            )
        }

        val settlementCreations = ArrayList<PlannedSettlementCreation>()
        val settlementUpdates = ArrayList<PlannedSettlementUpdate>()
        val settlementRecoveries = ArrayList<SettlementRecoveryAudit>()
        if (command.amountDelta != Money.ZERO && existingSettlement != null) {
            if (command.settlementRecoverySelections.isNotEmpty() && command.amountDelta.isPositive) {
                throw LedgerInputViolation.UnknownSettlement(command.settlementRecoverySelections[0].settlementId)
            }
            val effect = applySettlement(
                provenance = provenance,
                snapshot = snapshot,
                budget = budget,
                generation = budget.lifecycleGeneration,
                settlementId = existingSettlement.id,
                selections = command.settlementRecoverySelections,
                effectiveDate = effectiveDate,
                priorPostings = postings,
            )
            postings.addAll(effect.postings)
            settlementCreations.addAll(effect.creations)
            settlementUpdates.addAll(effect.updates)
            settlementRecoveries.addAll(effect.recoveries)
        } else if (command.settlementRecoverySelections.isNotEmpty()) {
            throw LedgerInputViolation.UnknownSettlement(command.settlementRecoverySelections[0].settlementId)
        }

        return makePlan(
            command = LedgerCommand.AdjustBudget(command),
            snapshot = snapshot,
            transactions = emptyList(),
            expenseBudgetLinks = emptyList(),
            postings = postings,
            budgetAdjustments = listOf(adjustment),
            settlementCreations = settlementCreations,
            settlementUpdates = settlementUpdates,
            settlementRecoveries = settlementRecoveries,
            provenance = provenance,
            affectedStatisticsRange = null,
            affectedBudgetIds = listOf(budget.id),
            overdraftWarnings = warnings,
        )
    }

    // MARK: - Budget lifecycle & settlements (P5)

    private class SettlementEffect {
        val postings = ArrayList<PlannedPosting>()
        val creations = ArrayList<PlannedSettlementCreation>()
        val updates = ArrayList<PlannedSettlementUpdate>()
        val recoveries = ArrayList<SettlementRecoveryAudit>()
    }

    private fun prepareDeleteBudget(
        command: DeleteBudgetCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) throw LedgerInputViolation.EmptyIdentifier("deleteBudget.id")
        val budget = snapshot.budgets.firstOrNull { it.id == command.budgetId }
            ?: throw LedgerInputViolation.UnknownBudget(command.budgetId)
        if (budget.status == BudgetStatus.DELETED) {
            throw LedgerInputViolation.DeletedBudget(budget.id)
        }
        val day = LedgerDate.fromInstant(command.recordedAt)
        val existing = SettlementResolver.settlement(
            snapshot = snapshot,
            budgetId = budget.id,
            generation = budget.lifecycleGeneration,
        )
        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "delete-budget-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        val effect = applySettlement(
            provenance = provenance,
            snapshot = snapshot,
            budget = budget,
            generation = budget.lifecycleGeneration,
            settlementId = existing?.id ?: "delete-settlement-${budget.id}-g${budget.lifecycleGeneration}",
            selections = emptyList(),
            effectiveDate = day,
        )
        val lifecycle = PlannedBudgetLifecycle(
            budgetId = budget.id,
            previousName = budget.name,
            newName = budget.name,
            previousEndDate = budget.endDate,
            newEndDate = budget.endDate,
            status = BudgetStatus.DELETED,
            lifecycleGeneration = budget.lifecycleGeneration,
            note = "delete",
        )
        val group = TrashGroup(
            id = "trash-${command.id}",
            members = listOf(TrashMember(kind = TrashMember.Kind.BUDGET, id = budget.id)),
            deletedAt = command.recordedAt,
            purgeAfter = command.recordedAt.plusSeconds(TRASH_RETENTION_SECONDS),
        )
        return makePlan(
            command = LedgerCommand.DeleteBudget(command),
            snapshot = snapshot,
            transactions = emptyList(),
            expenseBudgetLinks = emptyList(),
            postings = effect.postings,
            budgetLifecycles = listOf(lifecycle),
            settlementCreations = effect.creations,
            settlementUpdates = effect.updates,
            settlementRecoveries = effect.recoveries,
            provenance = provenance,
            trashGroupCreations = listOf(group),
            affectedStatisticsRange = null,
            affectedBudgetIds = listOf(budget.id),
            overdraftWarnings = emptyList(),
        )
    }

    private fun prepareRestoreBudget(
        command: RestoreBudgetCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) throw LedgerInputViolation.EmptyIdentifier("restoreBudget.id")
        val budget = snapshot.budgets.firstOrNull { it.id == command.budgetId }
            ?: throw LedgerInputViolation.UnknownBudget(command.budgetId)
        if (budget.status != BudgetStatus.DELETED) {
            throw LedgerInputViolation.BudgetNotDeleted(budget.id)
        }
        val group = snapshot.trashGroups.firstOrNull {
            TrashMember(kind = TrashMember.Kind.BUDGET, id = budget.id) in it.members
        } ?: throw LedgerInputViolation.UnknownTrashGroup("budget:${budget.id}")
        if (!group.isRestorable(command.recordedAt)) {
            throw LedgerInputViolation.TrashExpired(group.id)
        }
        val day = LedgerDate.fromInstant(command.recordedAt)
        val status = BudgetStatus.resolve(today = day, start = budget.startDate, end = budget.endDate)
        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "restore-budget-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        var effect = SettlementEffect()
        var generation = budget.lifecycleGeneration
        val existingSettlement = SettlementResolver.settlement(
            snapshot = snapshot,
            budgetId = budget.id,
            generation = budget.lifecycleGeneration,
        )
        if (status != BudgetStatus.ARCHIVED && existingSettlement != null) {
            effect = applySettlement(
                provenance = provenance,
                snapshot = snapshot,
                budget = budget,
                generation = budget.lifecycleGeneration,
                settlementId = existingSettlement.id,
                selections = command.recoverySelections,
                effectiveDate = day,
                forcedReturn = SettlementResolver.netCarriedAmount(snapshot, existingSettlement),
            )
            generation += 1
        } else if (command.recoverySelections.isNotEmpty()) {
            throw LedgerInputViolation.UnusedSettlementRecoverySelection(command.recoverySelections[0].settlementId)
        }
        val lifecycle = PlannedBudgetLifecycle(
            budgetId = budget.id,
            previousName = budget.name,
            newName = budget.name,
            previousEndDate = budget.endDate,
            newEndDate = budget.endDate,
            status = status,
            lifecycleGeneration = generation,
            note = "restore",
        )
        return makePlan(
            command = LedgerCommand.RestoreBudget(command),
            snapshot = snapshot,
            transactions = emptyList(),
            expenseBudgetLinks = emptyList(),
            postings = effect.postings,
            budgetLifecycles = listOf(lifecycle),
            settlementCreations = effect.creations,
            settlementUpdates = effect.updates,
            settlementRecoveries = effect.recoveries,
            provenance = provenance,
            trashGroupDeletions = listOf(group.id),
            affectedStatisticsRange = null,
            affectedBudgetIds = listOf(budget.id),
            overdraftWarnings = emptyList(),
        )
    }

    private fun prepareArchiveBudget(
        command: ArchiveBudgetCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) throw LedgerInputViolation.EmptyIdentifier("archive.id")
        val budget = snapshot.budgets.firstOrNull { it.id == command.budgetId }
            ?: throw LedgerInputViolation.UnknownBudget(command.budgetId)
        if (budget.status == BudgetStatus.DELETED) {
            throw LedgerInputViolation.DeletedBudget(budget.id)
        }
        if (snapshot.pools.none { it.id == budget.poolId }) {
            throw LedgerInputViolation.UnknownPool(budget.poolId)
        }
        val effectiveDate = LedgerDate.fromInstant(command.occurredAt)
        val existing = SettlementResolver.settlement(
            snapshot = snapshot,
            budgetId = budget.id,
            generation = budget.lifecycleGeneration,
        )
        if (existing == null) {
            val status = BudgetStatus.resolve(today = effectiveDate, start = budget.startDate, end = budget.endDate)
            if (status != BudgetStatus.ARCHIVED) {
                throw LedgerInvariantViolation.BudgetNotArchivable(budgetId = budget.id, status = status)
            }
        }
        val settlementId = existing?.id ?: settlementId(budgetId = budget.id, generation = budget.lifecycleGeneration)
        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "archive-budget-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        val effect = applySettlement(
            provenance = provenance,
            snapshot = snapshot,
            budget = budget,
            generation = budget.lifecycleGeneration,
            settlementId = settlementId,
            selections = emptyList(),
            effectiveDate = effectiveDate,
        )
        val lifecycle = PlannedBudgetLifecycle(
            budgetId = budget.id,
            previousName = budget.name,
            newName = budget.name,
            previousEndDate = budget.endDate,
            newEndDate = budget.endDate,
            status = BudgetStatus.ARCHIVED,
            lifecycleGeneration = budget.lifecycleGeneration,
            note = command.note,
        )
        return makePlan(
            command = LedgerCommand.ArchiveBudget(command),
            snapshot = snapshot,
            transactions = emptyList(),
            expenseBudgetLinks = emptyList(),
            postings = effect.postings,
            budgetLifecycles = listOf(lifecycle),
            settlementCreations = effect.creations,
            settlementUpdates = effect.updates,
            settlementRecoveries = effect.recoveries,
            provenance = provenance,
            affectedStatisticsRange = null,
            affectedBudgetIds = listOf(budget.id),
            overdraftWarnings = emptyList(),
        )
    }

    private fun prepareExtendBudget(
        command: ExtendBudgetCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) throw LedgerInputViolation.EmptyIdentifier("extend.id")
        val budget = snapshot.budgets.firstOrNull { it.id == command.budgetId }
            ?: throw LedgerInputViolation.UnknownBudget(command.budgetId)
        if (budget.status == BudgetStatus.DELETED) {
            throw LedgerInputViolation.DeletedBudget(budget.id)
        }
        if (snapshot.pools.none { it.id == budget.poolId }) {
            throw LedgerInputViolation.UnknownPool(budget.poolId)
        }
        if (command.newEndDate <= budget.endDate) {
            throw LedgerError.Invariant(
                LedgerInvariantViolation.InvalidDateRange(start = budget.endDate, end = command.newEndDate),
            )
        }
        val effectiveDate = LedgerDate.fromInstant(command.occurredAt)
        val currentStatus = BudgetStatus.resolve(today = effectiveDate, start = budget.startDate, end = budget.endDate)
        val existing = SettlementResolver.settlement(
            snapshot = snapshot,
            budgetId = budget.id,
            generation = budget.lifecycleGeneration,
        )
        val isReextension = existing != null || currentStatus == BudgetStatus.ARCHIVED

        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "extend-budget-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        var effect = SettlementEffect()
        if (isReextension && existing != null) {
            effect = applySettlement(
                provenance = provenance,
                snapshot = snapshot,
                budget = budget,
                generation = budget.lifecycleGeneration,
                settlementId = existing.id,
                selections = command.recoverySelections,
                effectiveDate = effectiveDate,
                forcedReturn = SettlementResolver.netCarriedAmount(snapshot, existing),
            )
        } else if (command.recoverySelections.isNotEmpty()) {
            throw LedgerInputViolation.UnknownSettlement(command.recoverySelections[0].settlementId)
        }

        val newGeneration = if (isReextension) budget.lifecycleGeneration + 1 else budget.lifecycleGeneration
        val newStatus = BudgetStatus.resolve(today = effectiveDate, start = budget.startDate, end = command.newEndDate)
        val lifecycle = PlannedBudgetLifecycle(
            budgetId = budget.id,
            previousName = budget.name,
            newName = budget.name,
            previousEndDate = budget.endDate,
            newEndDate = command.newEndDate,
            status = newStatus,
            lifecycleGeneration = newGeneration,
            note = command.note,
        )
        return makePlan(
            command = LedgerCommand.ExtendBudget(command),
            snapshot = snapshot,
            transactions = emptyList(),
            expenseBudgetLinks = emptyList(),
            postings = effect.postings,
            budgetLifecycles = listOf(lifecycle),
            settlementCreations = effect.creations,
            settlementUpdates = effect.updates,
            settlementRecoveries = effect.recoveries,
            provenance = provenance,
            affectedStatisticsRange = null,
            affectedBudgetIds = listOf(budget.id),
            overdraftWarnings = emptyList(),
        )
    }

    private fun prepareLinkExpenseBudget(
        command: LinkExpenseBudgetCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) throw LedgerInputViolation.EmptyIdentifier("link.id")
        val expense = snapshot.transactions.firstOrNull { it.id == command.expenseId }
            ?: throw LedgerInputViolation.UnknownExpense(command.expenseId)
        if (expense.type != TransactionType.EXPENSE) {
            throw LedgerInputViolation.OriginalExpenseNotExpense(expense.type)
        }
        if (!expense.isLive) {
            throw LedgerInputViolation.DeletedExpense(expense.id)
        }
        val budget = snapshot.budgets.firstOrNull { it.id == command.budgetId }
            ?: throw LedgerInputViolation.UnknownBudget(command.budgetId)
        if (budget.status == BudgetStatus.DELETED) {
            throw LedgerInputViolation.DeletedBudget(budget.id)
        }
        if (snapshot.pools.none { it.id == budget.poolId }) {
            throw LedgerInputViolation.UnknownPool(budget.poolId)
        }
        if (snapshot.expenseBudgetLinks.any { it.expenseId == expense.id && it.budgetId == budget.id }) {
            throw LedgerInputViolation.ExpenseAlreadyLinked(expenseId = expense.id, budgetId = budget.id)
        }
        LedgerInvariants.validateBudgetContains(budget = budget, date = expense.accountingDate, expenseId = expense.id)

        val refunded = LedgerCalculator.cumulativeRefunded(
            originalExpenseId = expense.id,
            transactions = snapshot.transactions,
        )
        LedgerInvariants.validateCumulativeRefund(refunded = refunded, original = expense.amount)
        val net = expense.amount.minusExact(refunded)
        val link = ExpenseBudgetLink(
            expenseId = expense.id,
            budgetId = budget.id,
            deductedAmount = expense.amount,
        )

        val postings = ArrayList<PlannedPosting>()
        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "link-expense-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        if (net.isPositive) {
            postings.add(
                PlannedPosting(
                    poolId = budget.poolId,
                    delta = net.negatedExact(),
                    effectiveDate = expense.accountingDate,
                ),
            )
            provenance.debit(
                poolId = budget.poolId,
                amount = net,
                effectiveDate = expense.accountingDate,
                consumedExpenseId = expense.id,
            )
        }

        val settlementCreations = ArrayList<PlannedSettlementCreation>()
        val settlementUpdates = ArrayList<PlannedSettlementUpdate>()
        val settlementRecoveries = ArrayList<SettlementRecoveryAudit>()
        val settlement = SettlementResolver.settlement(
            snapshot = snapshot,
            budgetId = budget.id,
            generation = budget.lifecycleGeneration,
        )
        if (settlement != null) {
            val effect = applySettlement(
                provenance = provenance,
                snapshot = snapshot,
                budget = budget,
                generation = budget.lifecycleGeneration,
                settlementId = settlement.id,
                selections = command.recoverySelections,
                effectiveDate = expense.accountingDate,
                fillDeficitForExpenseId = expense.id,
                priorPostings = postings,
            )
            postings.addAll(effect.postings)
            settlementCreations.addAll(effect.creations)
            settlementUpdates.addAll(effect.updates)
            settlementRecoveries.addAll(effect.recoveries)
        } else if (command.recoverySelections.isNotEmpty()) {
            throw LedgerInputViolation.UnknownSettlement(command.recoverySelections[0].settlementId)
        }

        return makePlan(
            command = LedgerCommand.LinkExpenseBudget(command),
            snapshot = snapshot,
            transactions = emptyList(),
            expenseBudgetLinks = listOf(link),
            postings = postings,
            settlementCreations = settlementCreations,
            settlementUpdates = settlementUpdates,
            settlementRecoveries = settlementRecoveries,
            provenance = provenance,
            affectedStatisticsRange = null,
            affectedBudgetIds = listOf(budget.id),
            overdraftWarnings = emptyList(),
        )
    }

    private fun applySettlement(
        provenance: ProvenanceBuilder,
        snapshot: LedgerSnapshot,
        budget: Budget,
        generation: Int,
        settlementId: String,
        selections: List<SettlementRecoverySelection>,
        effectiveDate: LedgerDate,
        forcedReturn: Money? = null,
        fillDeficitForExpenseId: String? = null,
        priorPostings: List<PlannedPosting> = emptyList(),
    ): SettlementEffect {
        val existing = SettlementResolver.settlement(
            snapshot = snapshot,
            budgetId = budget.id,
            generation = generation,
        )
        var carried = existing?.let {
            SettlementResolver.netCarriedAmount(snapshot, it, additionalPostings = priorPostings)
        } ?: Money.ZERO
        val balance = provenance.balance(budget.poolId)
        val preArchive = balance.plusExact(carried)
        val target: Money
        val delta: Money
        if (forcedReturn != null) {
            target = Money.ZERO
            delta = forcedReturn.negatedExact()
        } else {
            target = if (preArchive.isNegative) Money.ZERO else preArchive
            delta = target.minusExact(carried)
        }
        if (!delta.isNegative && selections.isNotEmpty()) {
            throw LedgerInputViolation.UnusedSettlementRecoverySelection(selections[0].settlementId)
        }

        val effect = SettlementEffect()
        if (delta.isPositive) {
            val savings = snapshot.pools.firstOrNull { it.kind == PoolKind.SAVINGS }
                ?: throw LedgerInputViolation.UnknownPool("pool-savings")
            provenance.transfer(
                sourcePoolId = budget.poolId,
                destinationPoolId = savings.id,
                amount = delta,
                effectiveDate = effectiveDate,
                settlementId = settlementId,
            )
            effect.postings.add(
                PlannedPosting(
                    poolId = budget.poolId,
                    delta = delta.negatedExact(),
                    effectiveDate = effectiveDate,
                    settlementId = settlementId,
                ),
            )
            effect.postings.add(
                PlannedPosting(
                    poolId = savings.id,
                    delta = delta,
                    effectiveDate = effectiveDate,
                    settlementId = settlementId,
                ),
            )
            carried = target
        } else if (delta.isNegative) {
            if (existing == null) {
                throw LedgerInvariantViolation.SettlementRecoveryInsufficient(
                    budgetId = budget.id,
                    requested = delta.negatedExact(),
                    available = Money.ZERO,
                )
            }
            val amount = delta.negatedExact()
            val legs = settlementReturnLegs(
                snapshot = snapshot,
                settlement = existing,
                amount = amount,
                selections = selections,
            )
            val adjustmentById = HashMap<String, Money>()
            val roots = SettlementResolver.carriedLotIds(snapshot, settlementId)
                .mapNotNull { lotId -> snapshot.lots.firstOrNull { it.id == lotId }?.parentLotId }
                .sorted()

            for (leg in legs) {
                val lotPoolId = snapshot.lots.firstOrNull { it.id == leg.lotId }?.poolId.orEmpty()
                val poolBalance = if (lotPoolId.isEmpty()) Money.ZERO else provenance.balance(lotPoolId)
                val positivePool = if (poolBalance.isNegative) Money.ZERO else poolBalance
                val available = minOf(provenance.lotRemaining(leg.lotId), positivePool)
                if (leg.amount > available) {
                    throw LedgerInvariantViolation.SettlementRecoveryInsufficient(
                        budgetId = budget.id,
                        requested = leg.amount,
                        available = available,
                    )
                }
                val result = provenance.recoverSettlement(
                    sourceLotId = leg.lotId,
                    amount = leg.amount,
                    targetPoolId = budget.poolId,
                    targetSettlementId = settlementId,
                    isAlternative = leg.isAlternative,
                    effectiveDate = effectiveDate,
                )
                effect.recoveries.add(
                    SettlementRecoveryAudit(
                        settlementId = settlementId,
                        budgetId = budget.id,
                        lifecycleGeneration = generation,
                        invalidSourceLotIds = roots,
                        sourcePoolId = result.leg.sourcePoolId,
                        sourceLotId = result.leg.sourceLotId,
                        amount = result.leg.amount,
                        isAlternative = result.leg.isAlternative,
                        originPoolId = result.leg.originPoolId,
                        originLotId = result.leg.originLotId,
                        hops = result.leg.hops,
                    ),
                )
                for (postingLeg in result.postingLegs) {
                    effect.postings.add(
                        PlannedPosting(
                            poolId = postingLeg.poolId,
                            delta = postingLeg.delta,
                            effectiveDate = effectiveDate,
                            settlementId = postingLeg.settlementId,
                        ),
                    )
                }
                for (adjustment in result.settlementAdjustments) {
                    adjustmentById[adjustment.settlementId] =
                        (adjustmentById[adjustment.settlementId] ?: Money.ZERO).plusExact(adjustment.amount)
                }
                provenance.fillDeficit(
                    poolId = budget.poolId,
                    consumedExpenseId = fillDeficitForExpenseId,
                    lotId = result.targetLotId,
                    amount = leg.amount,
                    effectiveDate = effectiveDate,
                )
            }
            carried = target
            val combinedPostings = priorPostings + effect.postings
            for (otherId in adjustmentById.keys.sorted()) {
                if (otherId == settlementId) continue
                val other = snapshot.settlements.firstOrNull { it.id == otherId }
                    ?: throw LedgerInputViolation.UnknownSettlement(otherId)
                val newCarried = SettlementResolver.netCarriedAmount(
                    snapshot = snapshot,
                    settlement = other,
                    additionalPostings = combinedPostings,
                )
                if (newCarried.isNegative) {
                    throw LedgerInvariantViolation.SettlementCarriedNegative(newCarried)
                }
                effect.updates.add(
                    PlannedSettlementUpdate(
                        id = otherId,
                        targetAmount = newCarried,
                        carriedAmount = newCarried,
                    ),
                )
            }
        }

        if (existing != null) {
            if (existing.targetAmount != target || existing.carriedAmount != carried) {
                effect.updates.add(
                    PlannedSettlementUpdate(
                        id = existing.id,
                        targetAmount = target,
                        carriedAmount = carried,
                    ),
                )
            }
        } else {
            effect.creations.add(
                PlannedSettlementCreation(
                    id = settlementId,
                    budgetId = budget.id,
                    lifecycleGeneration = generation,
                    targetAmount = target,
                    carriedAmount = carried,
                    effectiveDate = effectiveDate,
                ),
            )
        }
        return effect
    }

    private data class ReturnLegSpec(
        val lotId: String,
        val amount: Money,
        val isAlternative: Boolean,
    )

    private fun settlementReturnLegs(
        snapshot: LedgerSnapshot,
        settlement: BudgetSettlement,
        amount: Money,
        selections: List<SettlementRecoverySelection>,
    ): List<ReturnLegSpec> {
        if (selections.isEmpty()) {
            val candidates = SettlementResolver.autoSameSourceCandidates(snapshot = snapshot, settlement = settlement)
            var remaining = amount
            val legs = ArrayList<ReturnLegSpec>()
            for (candidate in candidates) {
                if (!remaining.isPositive) break
                val take = minOf(remaining, candidate.available)
                if (!take.isPositive) continue
                legs.add(ReturnLegSpec(lotId = candidate.lotId, amount = take, isAlternative = false))
                remaining = remaining.minusExact(take)
            }
            if (!remaining.isZero) {
                val available = amount.minusExact(remaining)
                throw LedgerInvariantViolation.SettlementRecoveryInsufficient(
                    budgetId = settlement.budgetId,
                    requested = amount,
                    available = available,
                )
            }
            return legs
        }

        val sameSource = SettlementResolver.sameSourceCandidates(snapshot = snapshot, settlement = settlement)
        val alternatives = SettlementResolver.relatedAlternativeSources(
            snapshot = snapshot,
            settlement = settlement,
            excludingLotIds = sameSource.map { it.lotId },
        )
        var remaining = amount
        val seen = HashSet<String>()
        val legs = ArrayList<ReturnLegSpec>(selections.size)
        for (selection in selections) {
            if (!selection.amount.isPositive) {
                throw LedgerInvariantViolation.TransactionAmountNotPositive(selection.amount)
            }
            if (!seen.add(selection.lotId)) {
                throw LedgerInvariantViolation.DuplicateSettlementSelection(selection.lotId)
            }
            val candidates = if (selection.isAlternative) alternatives else sameSource
            val candidate = candidates.firstOrNull {
                it.settlementId == selection.settlementId &&
                    it.rootLotId == selection.rootLotId &&
                    it.poolId == selection.poolId &&
                    it.lotId == selection.lotId
            } ?: throw LedgerInvariantViolation.SettlementSelectionNotAllowed(
                settlementId = selection.settlementId,
                lotId = selection.lotId,
                poolId = selection.poolId,
            )
            if (selection.amount > candidate.available) {
                throw LedgerInvariantViolation.SettlementSelectionExceedsAvailable(
                    lotId = selection.lotId,
                    requested = selection.amount,
                    available = candidate.available,
                )
            }
            legs.add(ReturnLegSpec(lotId = selection.lotId, amount = selection.amount, isAlternative = selection.isAlternative))
            remaining = remaining.minusExact(selection.amount)
        }
        if (!remaining.isZero) {
            val covered = amount.minusExact(remaining)
            throw LedgerInvariantViolation.SettlementRecoveryInsufficient(
                budgetId = settlement.budgetId,
                requested = amount,
                available = covered,
            )
        }
        return legs
    }

    private fun settlementId(budgetId: String, generation: Int): String =
        "settlement-$budgetId-g$generation"

    // MARK: - Category management & trash

    private fun prepareCreateCategory(
        command: CreateCategoryCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("category.id")
        }
        if (snapshot.categories.any { it.id == command.id }) {
            throw LedgerInputViolation.DuplicateCategory(command.id)
        }
        val category = CategoryDefinition(
            id = command.id,
            name = command.name,
            icon = command.icon,
            deletedAt = null,
        )
        return makePlan(
            command = LedgerCommand.CreateCategory(command),
            snapshot = snapshot,
            transactions = emptyList(),
            expenseBudgetLinks = emptyList(),
            postings = emptyList(),
            categoryCreations = listOf(category),
            affectedStatisticsRange = null,
            affectedBudgetIds = emptyList(),
            overdraftWarnings = emptyList(),
        )
    }

    private fun prepareRenameCategory(
        command: RenameCategoryCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("category.renameId")
        }
        if (command.categoryId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("category.id")
        }
        val existing = snapshot.categories.firstOrNull { it.id == command.categoryId }
            ?: throw LedgerInputViolation.UnknownCategory(command.categoryId)
        if (existing.isDeleted) {
            throw LedgerInputViolation.DeletedCategory(existing.id)
        }
        val updated = CategoryDefinition(
            id = existing.id,
            name = command.newName,
            icon = existing.icon,
            deletedAt = existing.deletedAt,
        )
        return makePlan(
            command = LedgerCommand.RenameCategory(command),
            snapshot = snapshot,
            transactions = emptyList(),
            expenseBudgetLinks = emptyList(),
            postings = emptyList(),
            categoryUpdates = listOf(updated),
            affectedStatisticsRange = null,
            affectedBudgetIds = emptyList(),
            overdraftWarnings = emptyList(),
        )
    }

    private fun prepareDeleteCategory(
        command: DeleteCategoryCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("category.deleteId")
        }
        if (command.categoryId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("category.id")
        }
        val existing = snapshot.categories.firstOrNull { it.id == command.categoryId }
            ?: throw LedgerInputViolation.UnknownCategory(command.categoryId)
        if (existing.isDeleted) {
            throw LedgerInputViolation.DeletedCategory(existing.id)
        }
        val updated = CategoryDefinition(
            id = existing.id,
            name = existing.name,
            icon = existing.icon,
            deletedAt = command.recordedAt,
        )
        val group = TrashGroup(
            id = "trash-${command.id}",
            members = listOf(TrashMember(kind = TrashMember.Kind.CATEGORY, id = existing.id)),
            deletedAt = command.recordedAt,
            purgeAfter = command.recordedAt.plusSeconds(TRASH_RETENTION_SECONDS),
        )
        return makePlan(
            command = LedgerCommand.DeleteCategory(command),
            snapshot = snapshot,
            transactions = emptyList(),
            expenseBudgetLinks = emptyList(),
            postings = emptyList(),
            categoryUpdates = listOf(updated),
            trashGroupCreations = listOf(group),
            affectedStatisticsRange = null,
            affectedBudgetIds = emptyList(),
            overdraftWarnings = emptyList(),
        )
    }

    private fun prepareRestoreCategory(
        command: RestoreCategoryCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) throw LedgerInputViolation.EmptyIdentifier("restoreCategory.id")
        val existing = snapshot.categories.firstOrNull { it.id == command.categoryId }
            ?: throw LedgerInputViolation.UnknownCategory(command.categoryId)
        if (!existing.isDeleted) {
            throw LedgerInputViolation.CategoryNotDeleted(existing.id)
        }
        val group = snapshot.trashGroups.firstOrNull {
            TrashMember(kind = TrashMember.Kind.CATEGORY, id = existing.id) in it.members
        } ?: throw LedgerInputViolation.UnknownTrashGroup("category:${existing.id}")
        if (!group.isRestorable(command.recordedAt)) {
            throw LedgerInputViolation.TrashExpired(group.id)
        }
        val restored = CategoryDefinition(
            id = existing.id,
            name = existing.name,
            icon = existing.icon,
            deletedAt = null,
        )
        return makePlan(
            command = LedgerCommand.RestoreCategory(command),
            snapshot = snapshot,
            transactions = emptyList(),
            expenseBudgetLinks = emptyList(),
            postings = emptyList(),
            categoryUpdates = listOf(restored),
            trashGroupDeletions = listOf(group.id),
            affectedStatisticsRange = null,
            affectedBudgetIds = emptyList(),
            overdraftWarnings = emptyList(),
        )
    }

    private fun preparePurgeTrash(
        command: PurgeTrashCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) throw LedgerInputViolation.EmptyIdentifier("purge.id")
        if (command.groupIds.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("purge.groupIds")
        }
        if (command.groupIds.toSet().size != command.groupIds.size) {
            throw LedgerInputViolation.EmptyIdentifier("purge.duplicateGroupIds")
        }
        for (id in command.groupIds) {
            if (snapshot.trashGroups.none { it.id == id }) {
                throw LedgerInputViolation.UnknownTrashGroup(id)
            }
        }
        val groupIdSet = command.groupIds.toSet()
        val purged = snapshot.trashGroups
            .filter { it.id in groupIdSet }
            .flatMap { it.members }
        return makePlan(
            command = LedgerCommand.PurgeTrash(command),
            snapshot = snapshot,
            transactions = emptyList(),
            expenseBudgetLinks = emptyList(),
            postings = emptyList(),
            purgedMembers = purged,
            trashGroupDeletions = command.groupIds,
            affectedStatisticsRange = null,
            affectedBudgetIds = emptyList(),
            overdraftWarnings = emptyList(),
        )
    }

    // MARK: - Transaction editing / deletion / restoration

    private fun prepareEditExpense(
        command: EditExpenseCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) throw LedgerInputViolation.EmptyIdentifier("editExpense.id")
        val original = snapshot.transactions.firstOrNull { it.id == command.expenseId }
            ?: throw LedgerInputViolation.UnknownExpense(command.expenseId)
        if (original.type != TransactionType.EXPENSE) {
            throw LedgerInputViolation.OriginalExpenseNotExpense(original.type)
        }
        if (!original.isLive) {
            throw LedgerInputViolation.DeletedExpense(original.id)
        }
        val category = if (command.category.categoryId == original.category.categoryId) {
            original.category
        } else {
            resolveCategory(command.category, snapshot.categories)
        }
        val edited = Transaction.create(
            id = original.id,
            type = TransactionType.EXPENSE,
            amount = command.amount,
            occurredAt = command.occurredAt,
            recordedAt = original.recordedAt,
            category = category,
            note = command.note,
            revision = original.revision + 1L,
        )
        val refunds = snapshot.transactions.filter {
            it.isLive && it.type == TransactionType.REFUND && it.originalExpenseId == original.id
        }
        val refunded = Money.sum(refunds.map { it.amount })
        LedgerInvariants.validateCumulativeRefund(refunded = refunded, original = edited.amount)
        val oldNet = original.amount.minusExact(refunded)
        val newNet = edited.amount.minusExact(refunded)

        val oldLinks = snapshot.expenseBudgetLinks.filter { it.expenseId == original.id }
        val newLinks = ArrayList<ExpenseBudgetLink>(command.budgetIds.size)
        val seen = HashSet<String>()
        for (budgetId in command.budgetIds) {
            if (!seen.add(budgetId)) {
                throw LedgerInvariantViolation.DuplicateBudgetLink(expenseId = original.id, budgetId = budgetId)
            }
            val budget = snapshot.budgets.firstOrNull { it.id == budgetId }
                ?: throw LedgerInputViolation.UnknownBudget(budgetId)
            if (budget.status == BudgetStatus.DELETED) {
                throw LedgerInputViolation.DeletedBudget(budgetId)
            }
            LedgerInvariants.validateBudgetContains(budget = budget, date = edited.accountingDate, expenseId = original.id)
            newLinks.add(
                ExpenseBudgetLink(
                    expenseId = original.id,
                    budgetId = budgetId,
                    deductedAmount = edited.amount,
                ),
            )
        }
        LedgerInvariants.validateBudgetLinks(expense = edited, links = newLinks)

        val affected = (oldLinks.map { it.budgetId } + newLinks.map { it.budgetId }).distinct().sorted()
        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "edit-expense-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        val postings = ArrayList<PlannedPosting>()
        for (link in oldLinks) {
            if (!oldNet.isPositive) continue
            val budget = snapshot.budgets.firstOrNull { it.id == link.budgetId }
                ?: throw LedgerInputViolation.UnknownBudget(link.budgetId)
            provenance.refundRelease(
                poolId = budget.poolId,
                expenseId = original.id,
                amount = oldNet,
                effectiveDate = original.accountingDate,
            )
            postings.add(
                PlannedPosting(
                    poolId = budget.poolId,
                    delta = oldNet,
                    effectiveDate = original.accountingDate,
                ),
            )
        }
        for (link in newLinks) {
            if (!newNet.isPositive) continue
            val budget = snapshot.budgets.firstOrNull { it.id == link.budgetId }
                ?: throw LedgerInputViolation.UnknownBudget(link.budgetId)
            provenance.debit(
                poolId = budget.poolId,
                amount = newNet,
                effectiveDate = edited.accountingDate,
                consumedExpenseId = original.id,
            )
            postings.add(
                PlannedPosting(
                    poolId = budget.poolId,
                    delta = newNet.negatedExact(),
                    effectiveDate = edited.accountingDate,
                ),
            )
        }

        val settlementIds = HashSet<String>()
        val settlementUpdates = ArrayList<PlannedSettlementUpdate>()
        val settlementRecoveries = ArrayList<SettlementRecoveryAudit>()
        for (budgetId in affected) {
            val budget = snapshot.budgets.firstOrNull { it.id == budgetId } ?: continue
            val settlement = SettlementResolver.settlement(
                snapshot = snapshot,
                budgetId = budgetId,
                generation = budget.lifecycleGeneration,
            ) ?: continue
            settlementIds.add(settlement.id)
            val effect = applySettlement(
                provenance = provenance,
                snapshot = snapshot,
                budget = budget,
                generation = budget.lifecycleGeneration,
                settlementId = settlement.id,
                selections = command.settlementRecoverySelections.filter { it.settlementId == settlement.id },
                effectiveDate = edited.accountingDate,
                fillDeficitForExpenseId = original.id,
                priorPostings = postings,
            )
            postings.addAll(effect.postings)
            settlementUpdates.addAll(effect.updates)
            settlementRecoveries.addAll(effect.recoveries)
        }
        for (selection in command.settlementRecoverySelections) {
            if (selection.settlementId !in settlementIds) {
                throw LedgerInputViolation.UnknownSettlement(selection.settlementId)
            }
        }

        val edits = ArrayList<Transaction>(1 + refunds.size)
        edits.add(edited)
        if (edited.category != original.category) {
            for (refund in refunds) {
                edits.add(
                    Transaction.create(
                        id = refund.id,
                        type = TransactionType.REFUND,
                        amount = refund.amount,
                        occurredAt = refund.occurredAt,
                        recordedAt = refund.recordedAt,
                        category = edited.category,
                        originalExpenseId = original.id,
                        note = refund.note,
                        revision = refund.revision + 1L,
                    ),
                )
            }
        }
        val dates = listOf(original.accountingDate, edited.accountingDate) + refunds.map { it.accountingDate }
        return makePlan(
            command = LedgerCommand.EditExpense(command),
            snapshot = snapshot,
            transactions = emptyList(),
            transactionEdits = edits,
            expenseLinksReplacements = listOf(PlannedExpenseLinksReplacement(expenseId = original.id, links = newLinks)),
            expenseBudgetLinks = emptyList(),
            postings = postings,
            settlementUpdates = settlementUpdates,
            settlementRecoveries = settlementRecoveries,
            provenance = provenance,
            affectedStatisticsRange = LedgerDateRange(start = dates.min(), end = dates.max()),
            affectedBudgetIds = affected,
            overdraftWarnings = emptyList(),
        )
    }

    private fun prepareDeleteExpense(
        command: DeleteExpenseCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) throw LedgerInputViolation.EmptyIdentifier("deleteExpense.id")
        val expense = snapshot.transactions.firstOrNull { it.id == command.expenseId }
            ?: throw LedgerInputViolation.UnknownExpense(command.expenseId)
        if (expense.type != TransactionType.EXPENSE) {
            throw LedgerInputViolation.OriginalExpenseNotExpense(expense.type)
        }
        if (!expense.isLive) {
            throw LedgerInputViolation.DeletedExpense(expense.id)
        }
        val refunds = snapshot.transactions.filter {
            it.isLive && it.type == TransactionType.REFUND && it.originalExpenseId == expense.id
        }
        val refunded = Money.sum(refunds.map { it.amount })
        LedgerInvariants.validateCumulativeRefund(refunded = refunded, original = expense.amount)
        val net = expense.amount.minusExact(refunded)
        val links = snapshot.expenseBudgetLinks.filter { it.expenseId == expense.id }

        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "delete-expense-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        val postings = ArrayList<PlannedPosting>()
        val updates = ArrayList<PlannedSettlementUpdate>()
        val recoveries = ArrayList<SettlementRecoveryAudit>()
        val affected = ArrayList<String>(links.size)
        for (link in links) {
            val budget = snapshot.budgets.firstOrNull { it.id == link.budgetId }
                ?: throw LedgerInputViolation.UnknownBudget(link.budgetId)
            affected.add(budget.id)
            if (!net.isPositive) continue
            provenance.refundRelease(
                poolId = budget.poolId,
                expenseId = expense.id,
                amount = net,
                effectiveDate = expense.accountingDate,
            )
            postings.add(
                PlannedPosting(
                    poolId = budget.poolId,
                    delta = net,
                    effectiveDate = expense.accountingDate,
                ),
            )
            val settlement = SettlementResolver.settlement(
                snapshot = snapshot,
                budgetId = budget.id,
                generation = budget.lifecycleGeneration,
            )
            if (settlement != null) {
                val effect = applySettlement(
                    provenance = provenance,
                    snapshot = snapshot,
                    budget = budget,
                    generation = budget.lifecycleGeneration,
                    settlementId = settlement.id,
                    selections = emptyList(),
                    effectiveDate = expense.accountingDate,
                    priorPostings = postings,
                )
                postings.addAll(effect.postings)
                updates.addAll(effect.updates)
                recoveries.addAll(effect.recoveries)
            }
        }

        val members = listOf(expense) + refunds
        val group = TrashGroup(
            id = "trash-${command.id}",
            members = members.map { TrashMember(kind = TrashMember.Kind.TRANSACTION, id = it.id) },
            deletedAt = command.recordedAt,
            purgeAfter = command.recordedAt.plusSeconds(TRASH_RETENTION_SECONDS),
        )
        val dates = listOf(expense.accountingDate) + refunds.map { it.accountingDate }
        return makePlan(
            command = LedgerCommand.DeleteExpense(command),
            snapshot = snapshot,
            transactions = emptyList(),
            transactionStates = members.map { PlannedTransactionState(id = it.id, deletedAt = command.recordedAt) },
            expenseBudgetLinks = emptyList(),
            postings = postings,
            settlementUpdates = updates,
            settlementRecoveries = recoveries,
            provenance = provenance,
            trashGroupCreations = listOf(group),
            affectedStatisticsRange = LedgerDateRange(start = dates.min(), end = dates.max()),
            affectedBudgetIds = affected,
            overdraftWarnings = emptyList(),
        )
    }

    private fun prepareRestoreExpense(
        command: RestoreExpenseCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        if (command.id.isEmpty()) throw LedgerInputViolation.EmptyIdentifier("restoreExpense.id")
        val expense = snapshot.transactions.firstOrNull { it.id == command.expenseId }
            ?: throw LedgerInputViolation.UnknownExpense(command.expenseId)
        if (expense.type != TransactionType.EXPENSE) {
            throw LedgerInputViolation.OriginalExpenseNotExpense(expense.type)
        }
        if (expense.isLive) {
            throw LedgerInputViolation.ExpenseNotDeleted(expense.id)
        }
        val group = snapshot.trashGroups.firstOrNull {
            TrashMember(kind = TrashMember.Kind.TRANSACTION, id = expense.id) in it.members
        } ?: throw LedgerInputViolation.UnknownTrashGroup("expense:${expense.id}")
        if (!group.isRestorable(command.recordedAt)) {
            throw LedgerInputViolation.TrashExpired(group.id)
        }
        val memberIds = group.members
            .asSequence()
            .filter { it.kind == TrashMember.Kind.TRANSACTION }
            .map { it.id }
            .toSet()
        val members = snapshot.transactions.filter { it.id in memberIds }
        if (members.size != memberIds.size || members.any { it.isLive }) {
            throw LedgerInputViolation.UnknownTrashGroup(group.id)
        }
        val refunds = members.filter { it.type == TransactionType.REFUND && it.originalExpenseId == expense.id }
        if (refunds.size != members.size - 1) {
            throw LedgerInputViolation.UnknownTrashGroup(group.id)
        }
        val refunded = Money.sum(refunds.map { it.amount })
        LedgerInvariants.validateCumulativeRefund(refunded = refunded, original = expense.amount)
        val net = expense.amount.minusExact(refunded)
        val links = snapshot.expenseBudgetLinks.filter { it.expenseId == expense.id }

        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "restore-expense-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        val postings = ArrayList<PlannedPosting>()
        val updates = ArrayList<PlannedSettlementUpdate>()
        val recoveries = ArrayList<SettlementRecoveryAudit>()
        val affected = ArrayList<String>(links.size)
        val settlementIds = HashSet<String>()
        for (link in links) {
            val budget = snapshot.budgets.firstOrNull { it.id == link.budgetId }
                ?: throw LedgerInputViolation.UnknownBudget(link.budgetId)
            affected.add(budget.id)
            if (!net.isPositive) continue
            provenance.debit(
                poolId = budget.poolId,
                amount = net,
                effectiveDate = expense.accountingDate,
                consumedExpenseId = expense.id,
            )
            postings.add(
                PlannedPosting(
                    poolId = budget.poolId,
                    delta = net.negatedExact(),
                    effectiveDate = expense.accountingDate,
                ),
            )
            val settlement = SettlementResolver.settlement(
                snapshot = snapshot,
                budgetId = budget.id,
                generation = budget.lifecycleGeneration,
            )
            if (settlement != null) {
                settlementIds.add(settlement.id)
                val effect = applySettlement(
                    provenance = provenance,
                    snapshot = snapshot,
                    budget = budget,
                    generation = budget.lifecycleGeneration,
                    settlementId = settlement.id,
                    selections = command.settlementRecoverySelections.filter { it.settlementId == settlement.id },
                    effectiveDate = expense.accountingDate,
                    fillDeficitForExpenseId = expense.id,
                    priorPostings = postings,
                )
                postings.addAll(effect.postings)
                updates.addAll(effect.updates)
                recoveries.addAll(effect.recoveries)
            }
        }
        for (selection in command.settlementRecoverySelections) {
            if (selection.settlementId !in settlementIds) {
                throw LedgerInputViolation.UnknownSettlement(selection.settlementId)
            }
        }
        val dates = listOf(expense.accountingDate) + refunds.map { it.accountingDate }
        return makePlan(
            command = LedgerCommand.RestoreExpense(command),
            snapshot = snapshot,
            transactions = emptyList(),
            transactionStates = members.map { PlannedTransactionState(id = it.id, deletedAt = null) },
            expenseBudgetLinks = emptyList(),
            postings = postings,
            settlementUpdates = updates,
            settlementRecoveries = recoveries,
            provenance = provenance,
            trashGroupDeletions = listOf(group.id),
            affectedStatisticsRange = LedgerDateRange(start = dates.min(), end = dates.max()),
            affectedBudgetIds = affected,
            overdraftWarnings = emptyList(),
        )
    }

    private fun withdrawIncome(
        income: Transaction,
        selections: List<IncomeRecoverySelection>,
        requestedByPool: Map<String, Money>? = null,
        snapshot: LedgerSnapshot,
        provenance: ProvenanceBuilder,
        postings: MutableList<PlannedPosting>,
    ): List<IncomeRecoveryAudit> {
        val roots = IncomeSourceResolver.roots(snapshot = snapshot, incomeId = income.id)
        val rootObligationSum = Money.sum(
            roots.map { root ->
                root.originalAmount.minusExact(snapshot.incomeRetractions[root.id] ?: Money.ZERO)
            },
        )
        if (rootObligationSum != income.amount) {
            throw LedgerInputViolation.EmptyIdentifier("income.originAmounts")
        }
        val candidates = IncomeSourceResolver.candidates(snapshot = snapshot, incomeId = income.id)
        if (selections.mapTo(HashSet()) { "${it.rootLotId}#${it.lotId}" }.size != selections.size) {
            throw LedgerInputViolation.EmptyIdentifier("income.duplicateSources")
        }
        for (choice in selections) {
            val matched = choice.amount.isPositive && candidates.any {
                it.rootLotId == choice.rootLotId &&
                    it.lotId == choice.lotId &&
                    it.poolId == choice.poolId &&
                    it.isAlternative == choice.isAlternative &&
                    choice.amount <= it.available
            }
            if (!matched) {
                throw LedgerInputViolation.UnknownLot(choice.lotId)
            }
        }

        val audits = ArrayList<IncomeRecoveryAudit>()
        val needed = HashMap<String, Money>()
        if (requestedByPool != null) {
            needed.putAll(requestedByPool)
        } else {
            for (root in roots) {
                val obligation = root.originalAmount.minusExact(snapshot.incomeRetractions[root.id] ?: Money.ZERO)
                needed[root.poolId] = (needed[root.poolId] ?: Money.ZERO).plusExact(obligation)
            }
        }

        for (root in roots) {
            val obligation = root.originalAmount.minusExact(snapshot.incomeRetractions[root.id] ?: Money.ZERO)
            val currentNeeded = needed[root.poolId] ?: Money.ZERO
            val request = minOf(obligation, currentNeeded)
            needed[root.poolId] = currentNeeded.minusExact(request)
            if (!request.isPositive) {
                if (selections.any { it.rootLotId == root.id }) {
                    throw LedgerInputViolation.UnknownLot(root.id)
                }
                continue
            }
            val chosen = selections.filter { it.rootLotId == root.id }
            val selected = Money.sum(chosen.map { it.amount })
            if (selected > request) {
                throw LedgerInputViolation.InsufficientRecoverableFunds(requested = selected, available = request)
            }
            val poolBalance = LedgerCalculator.poolBalance(poolId = root.poolId, postings = snapshot.postings)
            val positivePool = if (poolBalance.isNegative) Money.ZERO else poolBalance
            val automatic = minOf(
                request.minusExact(selected),
                minOf(provenance.lotRemaining(root.id), positivePool),
            )
            if (automatic.isPositive) {
                provenance.retractLot(lotId = root.id, amount = automatic, effectiveDate = income.accountingDate)
                postings.add(
                    PlannedPosting(
                        poolId = root.poolId,
                        delta = automatic.negatedExact(),
                        effectiveDate = income.accountingDate,
                    ),
                )
                audits.add(
                    IncomeRecoveryAudit(
                        incomeId = income.id,
                        rootLotId = root.id,
                        sourcePoolId = root.poolId,
                        sourceLotId = root.id,
                        amount = automatic,
                        isAlternative = false,
                        hops = emptyList(),
                    ),
                )
            }
            val covered = automatic.plusExact(selected)
            if (covered != request) {
                throw LedgerInputViolation.InsufficientRecoverableFunds(requested = request, available = covered)
            }
            for (choice in chosen) {
                val result = provenance.recoverSettlement(
                    sourceLotId = choice.lotId,
                    amount = choice.amount,
                    targetPoolId = root.poolId,
                    targetSettlementId = null,
                    targetRootLotId = root.id,
                    isAlternative = choice.isAlternative,
                    effectiveDate = income.accountingDate,
                )
                for (postingLeg in result.postingLegs) {
                    postings.add(
                        PlannedPosting(
                            poolId = postingLeg.poolId,
                            delta = postingLeg.delta,
                            effectiveDate = income.accountingDate,
                            settlementId = postingLeg.settlementId,
                        ),
                    )
                }
                provenance.retractLot(
                    lotId = result.targetLotId,
                    amount = choice.amount,
                    effectiveDate = income.accountingDate,
                )
                postings.add(
                    PlannedPosting(
                        poolId = root.poolId,
                        delta = choice.amount.negatedExact(),
                        effectiveDate = income.accountingDate,
                    ),
                )
                audits.add(
                    IncomeRecoveryAudit(
                        incomeId = income.id,
                        rootLotId = root.id,
                        sourcePoolId = choice.poolId,
                        sourceLotId = choice.lotId,
                        amount = choice.amount,
                        isAlternative = choice.isAlternative,
                        hops = result.leg.hops,
                    ),
                )
            }
        }
        if (!needed.values.all { it.isZero }) {
            throw LedgerInputViolation.InsufficientRecoverableFunds(
                requested = Money.sum(needed.values),
                available = Money.ZERO,
            )
        }
        return audits
    }

    private fun prepareTransactionHistory(
        command: LedgerCommand,
        snapshot: LedgerSnapshot,
    ): ChangePlan {
        val id: String
        val deleting: Boolean
        val restoring: Boolean
        val edit: EditTransactionCommand?
        val incomeChoices: List<IncomeRecoverySelection>
        val settlementChoices: List<SettlementRecoverySelection>
        when (command) {
            is LedgerCommand.DeleteTransaction -> {
                val c = command.command
                id = c.transactionId
                deleting = true
                restoring = false
                edit = null
                incomeChoices = c.incomeRecoverySelections
                settlementChoices = c.settlementRecoverySelections
            }
            is LedgerCommand.RestoreTransaction -> {
                val c = command.command
                id = c.transactionId
                deleting = false
                restoring = true
                edit = null
                incomeChoices = emptyList()
                settlementChoices = emptyList()
            }
            is LedgerCommand.EditTransaction -> {
                val c = command.command
                id = c.transactionId
                deleting = false
                restoring = false
                edit = c
                incomeChoices = c.incomeRecoverySelections
                settlementChoices = c.settlementRecoverySelections
            }
            else -> throw LedgerInputViolation.EmptyIdentifier("history.command")
        }
        if (command.commandId.isEmpty()) throw LedgerInputViolation.EmptyIdentifier("history.id")

        val original = snapshot.transactions.firstOrNull { it.id == id && it.type != TransactionType.EXPENSE }
            ?: throw LedgerInputViolation.UnknownExpense(id)
        if (original.isLive == restoring) {
            throw LedgerInputViolation.ExpenseNotDeleted(id)
        }

        var group: TrashGroup? = null
        if (restoring) {
            val foundGroup = snapshot.trashGroups.firstOrNull {
                TrashMember(kind = TrashMember.Kind.TRANSACTION, id = id) in it.members
            }
            if (foundGroup == null || foundGroup.members != listOf(TrashMember(kind = TrashMember.Kind.TRANSACTION, id = id))) {
                throw LedgerInputViolation.UnknownTrashGroup(id)
            }
            if (!foundGroup.isRestorable(command.recordedAt)) {
                throw LedgerInputViolation.TrashExpired(foundGroup.id)
            }
            group = foundGroup
        }

        val category = when {
            original.type == TransactionType.REFUND -> original.category
            edit != null && edit.category.categoryId != original.category.categoryId ->
                resolveCategory(edit.category, snapshot.categories)
            else -> original.category
        }
        val after = Transaction.create(
            id = id,
            type = original.type,
            amount = edit?.amount ?: original.amount,
            occurredAt = edit?.occurredAt ?: original.occurredAt,
            recordedAt = original.recordedAt,
            category = category,
            originalExpenseId = original.originalExpenseId,
            note = if (edit != null) edit.note else original.note,
            revision = original.revision + 1L,
        )

        val provenance = ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "transaction-history-",
            currentOperationId = ProvenanceBuilder.CURRENT_OPERATION_MARKER,
            planning = true,
        )
        val postings = ArrayList<PlannedPosting>()
        var incomeAudits: List<IncomeRecoveryAudit> = emptyList()
        var replacements: List<PlannedIncomeAllocationsReplacement> = emptyList()
        val dates = mutableListOf(original.accountingDate, after.accountingDate)

        if (original.type == TransactionType.INCOME) {
            val previous = snapshot.incomeAllocations.filter { it.incomeId == id }
            val targets = if (edit != null && edit.incomeAllocations.isNotEmpty()) {
                edit.incomeAllocations
            } else {
                previous.map { IncomeAllocationTarget(poolId = it.poolId, amount = it.amount) }
            }
            val allocations = targets.map { IncomeAllocation(incomeId = id, poolId = it.poolId, amount = it.amount) }
            if (!deleting) {
                LedgerInvariants.validateAllocations(
                    income = after.amount,
                    allocations = allocations,
                    pools = snapshot.pools,
                )
            }
            val beforeByPool = HashMap<String, Money>()
            val afterByPool = HashMap<String, Money>()
            if (!restoring) {
                for (allocation in previous) {
                    beforeByPool[allocation.poolId] = (beforeByPool[allocation.poolId] ?: Money.ZERO).plusExact(allocation.amount)
                }
            }
            if (!deleting) {
                for (allocation in allocations) {
                    afterByPool[allocation.poolId] = (afterByPool[allocation.poolId] ?: Money.ZERO).plusExact(allocation.amount)
                }
            }
            val pools = (beforeByPool.keys + afterByPool.keys).toSet()
            val reductions = HashMap<String, Money>()
            for (pool in pools) {
                val diff = (beforeByPool[pool] ?: Money.ZERO).minusExact(afterByPool[pool] ?: Money.ZERO)
                reductions[pool] = if (diff.isNegative) Money.ZERO else diff
            }
            if (reductions.values.any { it.isPositive }) {
                incomeAudits = withdrawIncome(
                    income = original,
                    selections = incomeChoices,
                    requestedByPool = reductions,
                    snapshot = snapshot,
                    provenance = provenance,
                    postings = postings,
                )
            } else if (incomeChoices.isNotEmpty()) {
                throw LedgerInputViolation.EmptyIdentifier("income.unusedSources")
            }

            for (pool in pools.sorted()) {
                val old = beforeByPool[pool] ?: Money.ZERO
                val newVal = afterByPool[pool] ?: Money.ZERO
                val diff = newVal.minusExact(old)
                val additional = if (diff.isNegative) Money.ZERO else diff
                if (additional.isPositive) {
                    val deletedBudget = if (!restoring) {
                        snapshot.budgets.firstOrNull { it.poolId == pool && it.status == BudgetStatus.DELETED }
                    } else {
                        null
                    }
                    if (deletedBudget != null) {
                        throw LedgerInputViolation.DeletedBudget(deletedBudget.id)
                    }
                    provenance.credit(poolId = pool, amount = additional, effectiveDate = after.accountingDate)
                    postings.add(PlannedPosting(poolId = pool, delta = additional, effectiveDate = after.accountingDate))
                }
                if (edit != null && edit.occurredAt != original.occurredAt) {
                    val retained = minOf(old, newVal)
                    if (retained.isPositive) {
                        postings.add(
                            PlannedPosting(
                                poolId = pool,
                                delta = retained.negatedExact(),
                                effectiveDate = original.accountingDate,
                            ),
                        )
                        postings.add(
                            PlannedPosting(
                                poolId = pool,
                                delta = retained,
                                effectiveDate = after.accountingDate,
                            ),
                        )
                    }
                }
            }
            if (!deleting) {
                replacements = listOf(PlannedIncomeAllocationsReplacement(incomeId = id, allocations = allocations))
            }
        } else {
            if (incomeChoices.isNotEmpty()) {
                throw LedgerInputViolation.EmptyIdentifier("refund.incomeSources")
            }
            val expense = snapshot.transactions.firstOrNull {
                it.id == original.originalExpenseId && it.isLive && it.type == TransactionType.EXPENSE
            } ?: throw LedgerInputViolation.DeletedExpense(original.originalExpenseId.orEmpty())
            dates.add(expense.accountingDate)
            val otherRefunds = snapshot.transactions.filter {
                it.id != id && it.isLive && it.type == TransactionType.REFUND && it.originalExpenseId == expense.id
            }
            if (!deleting) {
                LedgerInvariants.validateCumulativeRefund(
                    refunded = Money.sum(otherRefunds.map { it.amount }).plusExact(after.amount),
                    original = expense.amount,
                )
            }
            val targetAmount = if (deleting) Money.ZERO else after.amount
            val baseAmount = if (restoring) Money.ZERO else original.amount
            val delta = targetAmount.minusExact(baseAmount)
            for (link in snapshot.expenseBudgetLinks) {
                if (link.expenseId != expense.id) continue
                val budget = snapshot.budgets.firstOrNull { it.id == link.budgetId }
                    ?: throw LedgerInputViolation.UnknownBudget(link.budgetId)
                if (delta.isPositive) {
                    provenance.refundRelease(
                        poolId = budget.poolId,
                        expenseId = expense.id,
                        amount = delta,
                        effectiveDate = expense.accountingDate,
                    )
                } else if (delta.isNegative) {
                    provenance.debit(
                        poolId = budget.poolId,
                        amount = delta.negatedExact(),
                        effectiveDate = expense.accountingDate,
                        consumedExpenseId = expense.id,
                    )
                }
                if (!delta.isZero) {
                    postings.add(
                        PlannedPosting(
                            poolId = budget.poolId,
                            delta = delta,
                            effectiveDate = expense.accountingDate,
                        ),
                    )
                }
            }
        }

        val updates = ArrayList<PlannedSettlementUpdate>()
        val recoveries = ArrayList<SettlementRecoveryAudit>()
        val affectedPools = postings.mapTo(HashSet()) { it.poolId }
        val affected = snapshot.budgets.filter { it.poolId in affectedPools }
        val used = HashSet<String>()
        for (budget in affected) {
            val settlement = SettlementResolver.settlement(
                snapshot = snapshot,
                budgetId = budget.id,
                generation = budget.lifecycleGeneration,
            ) ?: continue
            used.add(settlement.id)
            val effect = applySettlement(
                provenance = provenance,
                snapshot = snapshot,
                budget = budget,
                generation = budget.lifecycleGeneration,
                settlementId = settlement.id,
                selections = settlementChoices.filter { it.settlementId == settlement.id },
                effectiveDate = original.accountingDate,
                fillDeficitForExpenseId = original.originalExpenseId,
                priorPostings = postings,
            )
            postings.addAll(effect.postings)
            updates.addAll(effect.updates)
            recoveries.addAll(effect.recoveries)
        }
        for (choice in settlementChoices) {
            if (choice.settlementId !in used) {
                throw LedgerInputViolation.UnknownSettlement(choice.settlementId)
            }
        }

        val deletedGroup = TrashGroup(
            id = "trash-${command.commandId}",
            members = listOf(TrashMember(kind = TrashMember.Kind.TRANSACTION, id = id)),
            deletedAt = command.recordedAt,
            purgeAfter = command.recordedAt.plusSeconds(TRASH_RETENTION_SECONDS),
        )
        return makePlan(
            command = command,
            snapshot = snapshot,
            transactions = emptyList(),
            transactionStates = if (edit == null) {
                listOf(PlannedTransactionState(id = id, deletedAt = if (deleting) command.recordedAt else null))
            } else {
                emptyList()
            },
            transactionEdits = if (edit == null) emptyList() else listOf(after),
            incomeAllocationReplacements = replacements,
            incomeRecoveries = incomeAudits,
            expenseBudgetLinks = emptyList(),
            postings = postings,
            settlementUpdates = updates,
            settlementRecoveries = recoveries,
            provenance = provenance,
            trashGroupCreations = if (deleting) listOf(deletedGroup) else emptyList(),
            trashGroupDeletions = group?.let { listOf(it.id) } ?: emptyList(),
            affectedStatisticsRange = LedgerDateRange(start = dates.min(), end = dates.max()),
            affectedBudgetIds = affected.map { it.id },
            overdraftWarnings = emptyList(),
        )
    }

    // MARK: - Helpers

    private fun makePlan(
        command: LedgerCommand,
        snapshot: LedgerSnapshot,
        transactions: List<Transaction>,
        transactionStates: List<PlannedTransactionState> = emptyList(),
        transactionEdits: List<Transaction> = emptyList(),
        incomeAllocationReplacements: List<PlannedIncomeAllocationsReplacement> = emptyList(),
        expenseLinksReplacements: List<PlannedExpenseLinksReplacement> = emptyList(),
        incomeRecoveries: List<IncomeRecoveryAudit> = emptyList(),
        expenseBudgetLinks: List<ExpenseBudgetLink>,
        incomeAllocations: List<IncomeAllocation> = emptyList(),
        postings: List<PlannedPosting>,
        budgetCreations: List<PlannedBudgetCreation> = emptyList(),
        budgetAdjustments: List<PlannedBudgetAdjustment> = emptyList(),
        budgetLifecycles: List<PlannedBudgetLifecycle> = emptyList(),
        settlementCreations: List<PlannedSettlementCreation> = emptyList(),
        settlementUpdates: List<PlannedSettlementUpdate> = emptyList(),
        settlementRecoveries: List<SettlementRecoveryAudit> = emptyList(),
        provenance: ProvenanceBuilder? = null,
        categoryCreations: List<CategoryDefinition> = emptyList(),
        categoryUpdates: List<CategoryDefinition> = emptyList(),
        trashGroupCreations: List<TrashGroup> = emptyList(),
        purgedMembers: List<TrashMember> = emptyList(),
        trashGroupDeletions: List<String> = emptyList(),
        affectedStatisticsRange: LedgerDateRange?,
        affectedBudgetIds: List<String>,
        overdraftWarnings: List<OverdraftWarning>,
        recoverableCandidates: List<RecoverableCandidate> = emptyList(),
        alternativeSources: List<AlternativeSource> = emptyList(),
        recoveryAllocations: List<RecoveryAllocation> = emptyList(),
    ): ChangePlan {
        val finalWarnings = when (command.kind) {
            LedgerCommandKind.RECORD_EXPENSE,
            LedgerCommandKind.ADJUST_BUDGET,
            LedgerCommandKind.LINK_EXPENSE_BUDGET,
            LedgerCommandKind.RESTORE_EXPENSE,
            LedgerCommandKind.EDIT_EXPENSE,
            LedgerCommandKind.DELETE_TRANSACTION,
            LedgerCommandKind.EDIT_TRANSACTION,
            -> {
                affectedBudgetIds.mapNotNull { id ->
                    val budget = snapshot.budgets.firstOrNull { it.id == id } ?: return@mapNotNull null
                    val before = LedgerCalculator.poolBalance(poolId = budget.poolId, postings = snapshot.postings)
                    val deltaSum = Money.sum(postings.filter { it.poolId == budget.poolId }.map { it.delta })
                    val after = before.plusExact(deltaSum)
                    if (!after.isNegative) {
                        null
                    } else {
                        OverdraftWarning(
                            budgetId = id,
                            budgetName = budget.name,
                            remainingBefore = before,
                            remainingAfter = after,
                            overdraft = after.negatedExact(),
                        )
                    }
                }
            }
            else -> overdraftWarnings
        }

        val fingerprint = commandFingerprint(command)
        var lotCreations: List<PlannedLot> = emptyList()
        var movements: List<PlannedMovement> = emptyList()
        if (provenance != null) {
            provenance.validateBalances(
                snapshot = snapshot,
                plannedPostings = postings,
                additionalPools = budgetCreations.map { it.pool },
            )
            val planned = provenance.toPlanned()
            lotCreations = planned.first
            movements = planned.second
        }

        val dedupedUpdates = LinkedHashMap<String, PlannedSettlementUpdate>()
        for (update in settlementUpdates) {
            dedupedUpdates[update.id] = update
        }
        val sortedUpdates = dedupedUpdates.values.sortedBy { it.id }

        return ChangePlan(
            planId = "plan-${snapshot.revision.value}-$fingerprint",
            command = command,
            commandFingerprint = fingerprint,
            expectedRevision = snapshot.revision,
            transactions = transactions,
            transactionStates = transactionStates,
            transactionEdits = transactionEdits,
            incomeAllocationReplacements = incomeAllocationReplacements,
            expenseLinksReplacements = expenseLinksReplacements,
            expenseBudgetLinks = expenseBudgetLinks,
            incomeAllocations = incomeAllocations,
            postings = postings,
            budgetCreations = budgetCreations,
            budgetAdjustments = budgetAdjustments,
            budgetLifecycles = budgetLifecycles,
            settlementCreations = settlementCreations,
            settlementUpdates = sortedUpdates,
            lotCreations = lotCreations,
            movements = movements,
            categoryCreations = categoryCreations,
            categoryUpdates = categoryUpdates,
            trashGroupCreations = trashGroupCreations,
            purgedMembers = purgedMembers,
            trashGroupDeletions = trashGroupDeletions,
            affectedStatisticsRange = affectedStatisticsRange,
            affectedBudgetIds = affectedBudgetIds,
            overdraftWarnings = finalWarnings,
            requiresUserConfirmation = finalWarnings.isNotEmpty(),
            recoverableCandidates = recoverableCandidates,
            alternativeSources = alternativeSources,
            recoveryAllocations = recoveryAllocations,
            incomeRecoveries = incomeRecoveries,
            settlementRecoveries = settlementRecoveries,
        )
    }

    private fun dayRange(date: LedgerDate): LedgerDateRange = LedgerDateRange(start = date, end = date)

    private fun resolveCategory(
        reference: CategorySnapshot,
        categories: List<CategoryDefinition>,
    ): CategorySnapshot {
        val categoryId = reference.categoryId ?: return CategorySnapshot.UNCATEGORIZED
        val definition = categories.firstOrNull { it.id == categoryId }
            ?: throw LedgerInputViolation.UnknownCategory(categoryId)
        if (definition.isDeleted) {
            throw LedgerInputViolation.DeletedCategory(categoryId)
        }
        return definition.snapshot()
    }

    private class FingerprintBuilder {
        private val output = StringBuilder()

        fun value(): String = output.toString()

        fun field(text: String) {
            val byteLength = text.encodeToByteArray().size
            output.append(byteLength).append(':').append(text)
        }

        fun field(number: Long) {
            field(number.toString())
        }

        fun money(money: Money) {
            field(money.cents)
        }

        fun instant(instant: Instant) {
            field(instant.epochSecond)
            field(instant.nano.toLong())
        }

        fun optional(text: String?) {
            if (text != null) {
                output.append('S')
                field(text)
            } else {
                output.append('N')
            }
        }

        fun list(values: List<String>) {
            field(values.size.toLong())
            for (item in values) {
                field(item)
            }
        }

        fun incomeSelections(values: List<IncomeRecoverySelection>) {
            field(values.size.toLong())
            for (value in values) {
                field(value.rootLotId)
                field(value.poolId)
                field(value.lotId)
                money(value.amount)
                field(if (value.isAlternative) "1" else "0")
            }
        }

        fun settlementSelections(values: List<SettlementRecoverySelection>) {
            field(values.size.toLong())
            for (value in values) {
                field(value.settlementId)
                field(value.rootLotId)
                field(value.poolId)
                field(value.lotId)
                money(value.amount)
                field(if (value.isAlternative) "1" else "0")
            }
        }
    }
}
