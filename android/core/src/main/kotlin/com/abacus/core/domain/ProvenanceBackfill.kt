package com.abacus.core.domain

import java.time.Instant

/**
 * One committed operation as seen by legacy P0–P3 provenance backfill.
 */
data class LegacyOperation(
    val id: String,
    val kindWireName: String,
    val recordedAt: Instant,
    val resultRevision: Long = 0L,
    val createdTransactionIds: List<String>,
)

/**
 * A P0–P3 ledger snapshot read for backfill (has postings but no lots/movements).
 */
data class LegacyLedger(
    val operations: List<LegacyOperation>,
    val transactions: List<Transaction>,
    val links: List<ExpenseBudgetLink>,
    val postings: List<Posting>,
    val budgets: List<Budget>,
    val pools: List<Pool>,
)

sealed class ProvenanceBackfillError(message: String) : RuntimeException(message) {
    data class UnknownCommandKind(val operationId: String, val kind: String) :
        ProvenanceBackfillError("operation $operationId has unknown command kind $kind")

    data class UnreplayableOperation(val operationId: String, val reason: String) :
        ProvenanceBackfillError("operation $operationId cannot be replayed: $reason")

    data class DuplicateIdentifier(val table: String, val id: String) :
        ProvenanceBackfillError("legacy $table defines id $id more than once")

    data class InconsistentRebuild(val poolId: String) :
        ProvenanceBackfillError("rebuilt provenance does not conserve pool $poolId")
}

/**
 * Rebuilds [FundLot] and [LotMovement] rows for a P0–P3 ledger by replaying committed
 * operations in exact persisted write order (`resultRevision`, then input order).
 */
object ProvenanceBackfill {
    fun validateExisting(snapshot: LedgerSnapshot) {
        ProvenanceBuilder(
            snapshot = snapshot,
            idPrefix = "verify-",
            currentOperationId = "verify",
            planning = false,
        )
        LedgerInvariants.validatePoolLotConsistency(
            pools = snapshot.pools,
            postings = snapshot.postings,
            lots = snapshot.lots,
            movements = snapshot.movements,
        )
    }

    fun rebuild(ledger: LegacyLedger): Pair<List<FundLot>, List<LotMovement>> {
        val transactionsById = HashMap<String, Transaction>(ledger.transactions.size)
        for (transaction in ledger.transactions) {
            if (transactionsById.containsKey(transaction.id)) {
                throw ProvenanceBackfillError.DuplicateIdentifier(table = "transactions", id = transaction.id)
            }
            transactionsById[transaction.id] = transaction
        }

        val ordered = ledger.operations
            .withIndex()
            .sortedWith(
                compareBy<IndexedValue<LegacyOperation>> { it.value.resultRevision }
                    .thenBy { it.index },
            )
            .map { it.value }

        val seenOperations = HashSet<String>(ordered.size)
        val builder = ProvenanceBuilder(
            snapshot = LedgerSnapshot(
                revision = LedgerRevision.INITIAL,
                pools = ledger.pools,
                budgets = ledger.budgets,
            ),
            idPrefix = "backfill-",
            currentOperationId = "backfill-seed",
            planning = false,
        )

        for (operation in ordered) {
            if (!seenOperations.add(operation.id)) {
                throw ProvenanceBackfillError.DuplicateIdentifier(table = "operations", id = operation.id)
            }
            val postings = ledger.postings
                .filter { it.operationId == operation.id }
                .sortedBy { it.id }
            val kind = LedgerCommandKind.fromWireName(operation.kindWireName)
                ?: throw ProvenanceBackfillError.UnknownCommandKind(
                    operationId = operation.id,
                    kind = operation.kindWireName,
                )
            val created = ArrayList<Transaction>(operation.createdTransactionIds.size)
            for (transactionId in operation.createdTransactionIds) {
                val transaction = transactionsById[transactionId]
                    ?: throw ProvenanceBackfillError.UnreplayableOperation(
                        operationId = operation.id,
                        reason = "result_summary references unknown transaction $transactionId",
                    )
                created.add(transaction)
            }
            builder.beginOperation(operation.id)
            apply(
                kind = kind,
                operation = operation,
                postings = postings,
                created = created,
                builder = builder,
            )
        }

        val (lots, movements) = builder.toFinal()
        try {
            LedgerInvariants.validatePoolLotConsistency(
                pools = ledger.pools,
                postings = ledger.postings,
                lots = lots,
                movements = movements,
            )
        } catch (t: Throwable) {
            for (pool in ledger.pools) {
                val postingBalance = LedgerCalculator.poolBalance(poolId = pool.id, postings = ledger.postings)
                val lotBalance = LedgerCalculator.lotBalance(poolId = pool.id, lots = lots, movements = movements)
                val deficit = LedgerCalculator.outstandingDeficit(poolId = pool.id, movements = movements)
                if (lotBalance.minusExact(deficit) != postingBalance) {
                    throw ProvenanceBackfillError.InconsistentRebuild(pool.id)
                }
            }
            throw t
        }
        return lots to movements
    }

    private fun apply(
        kind: LedgerCommandKind,
        operation: LegacyOperation,
        postings: List<Posting>,
        created: List<Transaction>,
        builder: ProvenanceBuilder,
    ) {
        when (kind) {
            LedgerCommandKind.CREATE_BUDGET, LedgerCommandKind.ADJUST_BUDGET -> {
                for (posting in postings) {
                    if (posting.delta.isPositive) {
                        builder.credit(
                            poolId = posting.poolId,
                            amount = posting.delta,
                            effectiveDate = posting.effectiveDate,
                        )
                    } else if (posting.delta.isNegative) {
                        builder.debit(
                            poolId = posting.poolId,
                            amount = posting.delta.negatedExact(),
                            effectiveDate = posting.effectiveDate,
                            consumedExpenseId = null,
                        )
                    }
                }
            }
            LedgerCommandKind.RECORD_EXPENSE -> {
                val expense = created.firstOrNull { it.type == TransactionType.EXPENSE }
                if (expense == null) {
                    if (postings.isNotEmpty()) {
                        throw ProvenanceBackfillError.UnreplayableOperation(
                            operationId = operation.id,
                            reason = "expense operation has no created expense transaction",
                        )
                    }
                    return
                }
                var debited = Money.ZERO
                val negativePostings = postings.filter { it.delta.isNegative }
                for (posting in negativePostings) {
                    val amount = posting.delta.negatedExact()
                    debited = debited.plusExact(amount)
                    builder.debit(
                        poolId = posting.poolId,
                        amount = amount,
                        effectiveDate = expense.accountingDate,
                        consumedExpenseId = expense.id,
                    )
                }
                val expected = expense.amount.timesExact(negativePostings.size)
                if (debited != expected) {
                    throw ProvenanceBackfillError.UnreplayableOperation(
                        operationId = operation.id,
                        reason = "expense postings ${debited.decimalString} do not match deduction ${expected.decimalString}",
                    )
                }
            }
            LedgerCommandKind.RECORD_INCOME -> {
                if (created.none { it.type == TransactionType.INCOME }) {
                    if (postings.isNotEmpty()) {
                        throw ProvenanceBackfillError.UnreplayableOperation(
                            operationId = operation.id,
                            reason = "income operation has no created income transaction",
                        )
                    }
                    return
                }
                for (posting in postings) {
                    if (posting.delta.isPositive) {
                        builder.credit(
                            poolId = posting.poolId,
                            amount = posting.delta,
                            effectiveDate = posting.effectiveDate,
                        )
                    }
                }
            }
            LedgerCommandKind.RECORD_REFUND -> {
                val refund = created.firstOrNull { it.type == TransactionType.REFUND }
                val originalExpenseId = refund?.originalExpenseId
                if (refund == null || originalExpenseId == null) {
                    if (postings.isNotEmpty()) {
                        throw ProvenanceBackfillError.UnreplayableOperation(
                            operationId = operation.id,
                            reason = "refund operation has no created refund transaction",
                        )
                    }
                    return
                }
                for (posting in postings) {
                    if (posting.delta.isPositive) {
                        builder.refundRelease(
                            poolId = posting.poolId,
                            expenseId = originalExpenseId,
                            amount = posting.delta,
                            effectiveDate = posting.effectiveDate,
                        )
                    }
                }
            }
            LedgerCommandKind.TRANSFER -> {
                val negatives = postings.filter { it.delta.isNegative }
                val positives = postings.filter { it.delta.isPositive }
                if (negatives.size != 1 || positives.size != 1) {
                    if (postings.isNotEmpty()) {
                        throw ProvenanceBackfillError.UnreplayableOperation(
                            operationId = operation.id,
                            reason = "transfer operation is not a single equal-and-opposite pair",
                        )
                    }
                    return
                }
                val source = negatives[0]
                val destination = positives[0]
                if (source.delta.negatedExact() != destination.delta) {
                    throw ProvenanceBackfillError.UnreplayableOperation(
                        operationId = operation.id,
                        reason = "transfer legs are not equal and opposite",
                    )
                }
                builder.transfer(
                    sourcePoolId = source.poolId,
                    destinationPoolId = destination.poolId,
                    amount = destination.delta,
                    effectiveDate = destination.effectiveDate,
                )
            }
            LedgerCommandKind.CREATE_CATEGORY,
            LedgerCommandKind.RENAME_CATEGORY,
            LedgerCommandKind.DELETE_CATEGORY,
            -> return
            LedgerCommandKind.RECOVER,
            LedgerCommandKind.ARCHIVE_BUDGET,
            LedgerCommandKind.EXTEND_BUDGET,
            LedgerCommandKind.LINK_EXPENSE_BUDGET,
            LedgerCommandKind.RESTORE_CATEGORY,
            LedgerCommandKind.PURGE_TRASH,
            LedgerCommandKind.DELETE_EXPENSE,
            LedgerCommandKind.RESTORE_EXPENSE,
            LedgerCommandKind.DELETE_TRANSACTION,
            LedgerCommandKind.RESTORE_TRANSACTION,
            LedgerCommandKind.EDIT_TRANSACTION,
            LedgerCommandKind.EDIT_EXPENSE,
            LedgerCommandKind.DELETE_BUDGET,
            LedgerCommandKind.RESTORE_BUDGET,
            -> {
                throw ProvenanceBackfillError.UnreplayableOperation(
                    operationId = operation.id,
                    reason = "${kind.wireName} operations only exist after P4/P5 provenance is present",
                )
            }
        }
    }
}
