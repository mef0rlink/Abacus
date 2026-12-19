package com.abacus.core.domain

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P4ProvenanceTest {
    private val sep1 = P1.date(2026, 9, 1)
    private val sep5 = P1.date(2026, 9, 5)
    private val sep10 = P1.date(2026, 9, 10)
    private val sep12 = P1.date(2026, 9, 12)
    private val sep15 = P1.date(2026, 9, 15)
    private val sep20 = P1.date(2026, 9, 20)

    private fun baseSnapshot(): LedgerSnapshot = LedgerSnapshot(
        revision = LedgerRevision.INITIAL,
        pools = listOf(
            P1.savingsPool(),
            P1.unallocatedPool(),
            P1.budgetPool("pool-a", "a"),
            P1.budgetPool("pool-b", "b"),
        ),
        budgets = listOf(
            P1.budget("a", "预算A", "pool-a", P1.date(2026, 8, 1), P1.date(2026, 9, 30)),
            P1.budget("b", "预算B", "pool-b", P1.date(2026, 8, 1), P1.date(2026, 9, 30)),
        ),
    )

    @Test
    fun fifoFollowsWriteOrderEvenWhenAccountingDateIsBackdated() {
        val builder = ProvenanceBuilder(
            snapshot = baseSnapshot(),
            idPrefix = "t-",
            currentOperationId = "op-1",
            planning = false,
        )
        builder.beginOperation("op-root-1")
        builder.credit(poolId = "pool-a", amount = Money(5_000L), effectiveDate = sep10)
        builder.beginOperation("op-root-2")
        // Backdated accounting date (sep1), but written AFTER op-root-1.
        builder.credit(poolId = "pool-a", amount = Money(8_000L), effectiveDate = sep1)

        builder.beginOperation("op-exp")
        builder.debit(poolId = "pool-a", amount = Money(7_000L), effectiveDate = sep15, consumedExpenseId = "e1")

        val (lots, movements) = builder.toFinal()
        assertEquals(2, lots.size)
        val firstLot = lots[0]
        val secondLot = lots[1]
        assertEquals("op-root-1", firstLot.originOperationId)
        assertEquals("op-root-2", secondLot.originOperationId)

        // Write-order FIFO exhausts firstLot (50.00) completely before touching secondLot (20.00 of 80.00).
        assertEquals(Money.ZERO, LedgerCalculator.lotRemaining(firstLot.id, movements))
        assertEquals(Money(6_000L), LedgerCalculator.lotRemaining(secondLot.id, movements))
        assertEquals(Money(6_000L), builder.balance("pool-a"))
    }

    @Test
    fun multiSourceTransferPreservesSingleParentWithoutMerging() {
        val builder = ProvenanceBuilder(
            snapshot = baseSnapshot(),
            idPrefix = "t-",
            currentOperationId = "op-1",
            planning = false,
        )
        builder.beginOperation("op-inc-1")
        builder.credit("pool-a", Money(4_000L), sep1)
        builder.beginOperation("op-inc-2")
        builder.credit("pool-a", Money(6_000L), sep5)

        builder.beginOperation("op-tx")
        val childIds = builder.transfer("pool-a", "pool-savings", Money(7_000L), sep10)
        assertEquals(2, childIds.size)

        val (lots, movements) = builder.toFinal()
        val root1 = lots[0]
        val root2 = lots[1]
        val child1 = lots.first { it.id == childIds[0] }
        val child2 = lots.first { it.id == childIds[1] }

        assertEquals(root1.id, child1.parentLotId)
        assertEquals("op-inc-1", child1.originOperationId)
        assertEquals(Money(4_000L), child1.originalAmount)

        assertEquals(root2.id, child2.parentLotId)
        assertEquals("op-inc-2", child2.originOperationId)
        assertEquals(Money(3_000L), child2.originalAmount)

        val transferIn1 = movements.single { it.lotId == child1.id && it.kind == LotMovementKind.TRANSFER_IN }
        val transferOut1 = movements.single { it.id == transferIn1.sourceMovementId }
        assertEquals(LotMovementKind.TRANSFER_OUT, transferOut1.kind)
        assertEquals(root1.id, transferOut1.lotId)
        assertEquals(Money(-4_000L), transferOut1.amount)
    }

    @Test
    fun deficitCreatedOnOverdraftIsFilledFirstBySubsequentCreditAndTransfer() {
        val builder = ProvenanceBuilder(
            snapshot = baseSnapshot(),
            idPrefix = "t-",
            currentOperationId = "op-1",
            planning = false,
        )
        builder.beginOperation("op-seed")
        builder.credit("pool-a", Money(3_000L), sep1)
        builder.credit("pool-savings", Money(5_000L), sep1)

        builder.beginOperation("op-overdraft")
        builder.debit("pool-a", Money(10_000L), sep5, consumedExpenseId = "e-over")
        assertEquals(Money(-7_000L), builder.balance("pool-a"))

        // Credit 40.00 -> issues full 40.00 root lot, then immediately fills 40.00 of the 70.00 gap.
        builder.beginOperation("op-topup")
        builder.credit("pool-a", Money(4_000L), sep10)
        assertEquals(Money(-3_000L), builder.balance("pool-a"))

        // Transfer 50.00 from savings -> fills remaining 30.00 gap, leaving 20.00 spendable in pool-a.
        builder.beginOperation("op-transfer")
        builder.transfer("pool-savings", "pool-a", Money(5_000L), sep12)
        assertEquals(Money(2_000L), builder.balance("pool-a"))
        assertEquals(Money.ZERO, builder.balance("pool-savings"))

        val (lots, movements) = builder.toFinal()
        val snap = baseSnapshot().copy(lots = lots, movements = movements)
        assertTrue(ProvenanceResolver.unresolvedGaps(snap, "e-over").isEmpty())
        assertEquals(Money.ZERO, LedgerCalculator.outstandingDeficit("pool-a", movements))
        assertEquals(Money(2_000L), LedgerCalculator.lotBalance("pool-a", lots, movements))
    }

    @Test
    fun multiHopReachabilityExcludesLaterUnrelatedDepositAndRejectsCycles() {
        val builder = ProvenanceBuilder(
            snapshot = baseSnapshot(),
            idPrefix = "t-",
            currentOperationId = "op-1",
            planning = false,
        )
        // Pool A gets 100.00, transfers 100.00 -> savings -> B -> savings (multi-hop), then A overspends 60.00.
        builder.beginOperation("op-root")
        builder.credit("pool-a", Money(10_000L), sep1)
        builder.beginOperation("op-hop-1")
        builder.transfer("pool-a", "pool-savings", Money(10_000L), sep5)
        builder.beginOperation("op-hop-2")
        builder.transfer("pool-savings", "pool-b", Money(10_000L), sep10)
        builder.beginOperation("op-hop-3")
        builder.transfer("pool-b", "pool-savings", Money(10_000L), sep12)

        // Spend 40.00 in savings before overdraft gap, leaving 60.00 reachable in savings.
        builder.beginOperation("op-spend-s")
        builder.debit("pool-savings", Money(4_000L), sep12, consumedExpenseId = "e-s")

        builder.beginOperation("op-gap")
        builder.debit("pool-a", Money(6_000L), sep15, consumedExpenseId = "e-gap")

        // Later unrelated deposit into pool-a's sibling or pool-b must NOT be same-source for e-gap.
        // Note: depositing into pool-a would auto-fill gap; deposit into pool-b and verify same-source only hits savings lot.
        builder.beginOperation("op-unrelated")
        builder.credit("pool-b", Money(5_000L), sep20)

        val (lots, movements) = builder.toFinal()
        val postings = listOf(
            P1.posting("p1", "pool-a", Money(-6_000L), sep15),
            P1.posting("p2", "pool-savings", Money(6_000L), sep12),
            P1.posting("p3", "pool-b", Money(5_000L), sep20),
        )
        val snapshot = baseSnapshot().copy(postings = postings, lots = lots, movements = movements)

        val gaps = ProvenanceResolver.unresolvedGaps(snapshot, "e-gap")
        assertEquals(1, gaps.size)
        val gap = gaps.single()
        assertEquals(Money(6_000L), gap.unresolved)

        val candidates = ProvenanceResolver.sameSourceCandidates(snapshot, "e-gap", "pool-a", gap.deficitId)
        assertEquals(1, candidates.size)
        assertEquals("pool-savings", candidates.single().poolId)
        assertEquals(Money(6_000L), candidates.single().recoverable)

        // Cycle injection in parent_lot_id must throw instead of infinite loop.
        val cyclicLots = listOf(
            FundLot("lot-x", "pool-a", Money(1_000L), "op-1", parentLotId = "lot-y", issuedOn = sep1),
            FundLot("lot-y", "pool-savings", Money(1_000L), "op-1", parentLotId = "lot-x", issuedOn = sep1),
        )
        val cyclicSnapshot = baseSnapshot().copy(lots = cyclicLots)
        assertThrows(LedgerInvariantViolation.MissingProvenanceReference::class.java) {
            ProvenanceResolver.descendantLotIds(cyclicSnapshot, listOf("lot-x"))
        }
        assertThrows(LedgerInvariantViolation.MissingProvenanceReference::class.java) {
            ProvenanceBackfill.validateExisting(cyclicSnapshot)
        }
    }

    @Test
    fun refundReleaseCancelsOwnGapThenReleasesConsumeFillsOtherGapAndRejectsDuplicateRelease() {
        val builder = ProvenanceBuilder(
            snapshot = baseSnapshot(),
            idPrefix = "t-",
            currentOperationId = "op-1",
            planning = false,
        )
        builder.beginOperation("op-seed")
        builder.credit("pool-a", Money(10_000L), sep1)

        // e1 spends 120.00 -> 100.00 consume + 20.00 deficit
        builder.beginOperation("op-e1")
        builder.debit("pool-a", Money(12_000L), sep5, consumedExpenseId = "e1")

        // e2 spends 30.00 -> 30.00 deficit
        builder.beginOperation("op-e2")
        builder.debit("pool-a", Money(3_000L), sep10, consumedExpenseId = "e2")

        // Partial refund on e1 of 50.00:
        // 1) cancels e1's own 20.00 deficit
        // 2) releases 30.00 of e1's consume
        // 3) routes the 30.00 released to fill e2's 30.00 gap!
        builder.beginOperation("op-r1")
        builder.refundRelease("pool-a", "e1", Money(5_000L), sep15)
        assertEquals(Money.ZERO, builder.balance("pool-a"))
        assertEquals(Money.ZERO, builder.deficits.first { it.consumedExpenseId == "e1" }.outstanding)
        assertEquals(Money.ZERO, builder.deficits.first { it.consumedExpenseId == "e2" }.outstanding)

        // Second refund of 70.00 releases remaining 70.00 of e1's 100.00 consume -> pool-a becomes +70.00.
        builder.beginOperation("op-r2")
        builder.refundRelease("pool-a", "e1", Money(7_000L), sep20)
        assertEquals(Money(7_000L), builder.balance("pool-a"))

        // Attempting to release another 1.00 for e1 must be rejected (no double release of same consume).
        builder.beginOperation("op-r3")
        assertThrows(LedgerInvariantViolation.ReleaseSourceUnavailable::class.java) {
            builder.refundRelease("pool-a", "e1", Money(100L), sep20)
        }
    }

    @Test
    fun compensateRejectsSameDirectionAndOverCompensation() {
        val builder = ProvenanceBuilder(
            snapshot = baseSnapshot(),
            idPrefix = "t-",
            currentOperationId = "op-1",
            planning = false,
        )
        builder.beginOperation("op-seed")
        builder.credit("pool-a", Money(5_000L), sep1)
        builder.beginOperation("op-tx")
        builder.transfer("pool-a", "pool-savings", Money(5_000L), sep5)

        val transferIn = builder.movements.first { it.kind == LotMovementKind.TRANSFER_IN }

        // Same direction (+ instead of -) rejected.
        assertThrows(LedgerInvariantViolation.CompensationSameDirection::class.java) {
            builder.compensate(transferIn.id, Money(1_000L), sep10)
        }

        // Valid partial reversal (-30.00).
        builder.compensate(transferIn.id, Money(-3_000L), sep10)

        // Cumulative reversal (-30.00 - 21.00 = -51.00 > 50.00) rejected.
        assertThrows(LedgerInvariantViolation.DuplicateCompensation::class.java) {
            builder.compensate(transferIn.id, Money(-2_100L), sep10)
        }
    }

    @Test
    fun backfillRebuildsP0ToP3LedgerByResultRevisionAndRejectsInvalidLegacyOperations() {
        val pools = listOf(P1.savingsPool(), P1.unallocatedPool(), P1.budgetPool("pool-a", "a"))
        val budgets = listOf(P1.budget("a", "预算A", "pool-a", sep1, P1.date(2026, 9, 30)))
        val exp = P1.expense("e1", Money(4_000L), sep10)
        val inc = P1.income("i1", Money(10_000L), sep1)
        val ref = P1.refund("r1", Money(1_500L), sep15, exp)

        val operations = listOf(
            LegacyOperation("op-budget", LedgerCommandKind.CREATE_BUDGET.wireName, P1.instant(sep1), 1L, emptyList()),
            LegacyOperation("op-exp", LedgerCommandKind.RECORD_EXPENSE.wireName, P1.instant(sep10), 2L, listOf("e1")),
            LegacyOperation("op-inc", LedgerCommandKind.RECORD_INCOME.wireName, P1.instant(sep1), 3L, listOf("i1")),
            LegacyOperation("op-tx", LedgerCommandKind.TRANSFER.wireName, P1.instant(sep12), 4L, emptyList()),
            LegacyOperation("op-ref", LedgerCommandKind.RECORD_REFUND.wireName, P1.instant(sep15), 5L, listOf("r1")),
        )
        val postings = listOf(
            P1.posting("p1", "pool-a", Money(5_000L), sep1, "op-budget"),
            P1.posting("p2", "pool-a", Money(-4_000L), sep10, "op-exp"),
            P1.posting("p3", "pool-savings", Money(10_000L), sep1, "op-inc"),
            P1.posting("p4", "pool-savings", Money(-3_000L), sep12, "op-tx"),
            P1.posting("p5", "pool-unallocated", Money(3_000L), sep12, "op-tx"),
            P1.posting("p6", "pool-a", Money(1_500L), sep15, "op-ref"),
        )
        val ledger = LegacyLedger(
            operations = operations.reversed(), // Intentionally shuffled to assert resultRevision ordering
            transactions = listOf(exp, inc, ref),
            links = listOf(ExpenseBudgetLink("e1", "a", Money(4_000L))),
            postings = postings,
            budgets = budgets,
            pools = pools,
        )

        val (lots, movements) = ProvenanceBackfill.rebuild(ledger)
        val rebuiltSnapshot = LedgerSnapshot(
            revision = LedgerRevision(5L),
            pools = pools,
            budgets = budgets,
            transactions = listOf(exp, inc, ref),
            expenseBudgetLinks = ledger.links,
            postings = postings,
            lots = lots,
            movements = movements,
        )
        ProvenanceBackfill.validateExisting(rebuiltSnapshot)
        assertEquals(Money(2_500L), LedgerCalculator.lotBalance("pool-a", lots, movements))
        assertEquals(Money(7_000L), LedgerCalculator.lotBalance("pool-savings", lots, movements))
        assertEquals(Money(3_000L), LedgerCalculator.lotBalance("pool-unallocated", lots, movements))

        // Unknown command kind is explicitly rejected.
        val badLedger = ledger.copy(
            operations = listOf(
                LegacyOperation("op-bad", "unknownKind", P1.instant(sep1), 1L, emptyList()),
            ),
        )
        assertThrows(ProvenanceBackfillError.UnknownCommandKind::class.java) {
            ProvenanceBackfill.rebuild(badLedger)
        }
        assertFalse(lots.isEmpty())
    }
}
