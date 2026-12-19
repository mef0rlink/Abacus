package com.abacus.core.domain

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P1FundsTest {
    @Test
    fun poolKindRules() {
        val budgetPool = P1.budgetPool(id = "pool-b", budgetId = "b1")
        assertEquals(PoolKind.BUDGET, budgetPool.kind)
        assertEquals("b1", budgetPool.budgetId)

        val missingBudgetId = assertThrows(LedgerInputViolation.BudgetPoolRequiresBudgetId::class.java) {
            Pool(id = "pool-b", kind = PoolKind.BUDGET)
        }
        assertEquals("pool-b", missingBudgetId.poolId)

        val savingsWithBudget = assertThrows(LedgerInputViolation.NonBudgetPoolHasBudgetId::class.java) {
            Pool(id = "pool-s", kind = PoolKind.SAVINGS, budgetId = "b1")
        }
        assertEquals(LedgerInputViolation.NonBudgetPoolHasBudgetId("pool-s", "b1"), savingsWithBudget)

        val unallocatedWithBudget = assertThrows(LedgerInputViolation.NonBudgetPoolHasBudgetId::class.java) {
            Pool(id = "pool-u", kind = PoolKind.UNALLOCATED, budgetId = "b1")
        }
        assertEquals(LedgerInputViolation.NonBudgetPoolHasBudgetId("pool-u", "b1"), unallocatedWithBudget)
    }

    @Test
    fun poolUniquenessAndSingletonConstraints() {
        val budgetPool = P1.budgetPool(id = "pool-b", budgetId = "b1")
        val savings = P1.savingsPool(id = "pool-s")
        val unallocated = P1.unallocatedPool(id = "pool-u")
        LedgerInvariants.validatePools(listOf(budgetPool, savings, unallocated))

        val dupPool = assertThrows(LedgerInvariantViolation.DuplicatePool::class.java) {
            LedgerInvariants.validatePools(listOf(budgetPool, budgetPool))
        }
        assertEquals("pool-b", dupPool.poolId)

        val dupSavings = assertThrows(LedgerInvariantViolation.DuplicateSingletonPool::class.java) {
            LedgerInvariants.validatePools(listOf(P1.savingsPool("s1"), P1.savingsPool("s2")))
        }
        assertEquals(PoolKind.SAVINGS, dupSavings.kind)

        val dupUnallocated = assertThrows(LedgerInvariantViolation.DuplicateSingletonPool::class.java) {
            LedgerInvariants.validatePools(listOf(P1.unallocatedPool("u1"), P1.unallocatedPool("u2")))
        }
        assertEquals(PoolKind.UNALLOCATED, dupUnallocated.kind)
    }

    @Test
    fun postingDeltaAllowsZeroAndNegative() {
        val zero = P1.posting(id = "p0", poolId = "pool-b", delta = Money.ZERO, date = P1.date(2026, 9, 1))
        val negative = P1.posting(id = "p1", poolId = "pool-b", delta = Money(-500L), date = P1.date(2026, 9, 2))
        assertEquals(Money.ZERO, zero.delta)
        assertTrue(negative.delta.isNegative)
        assertEquals(Money(-500L), LedgerCalculator.poolBalance(poolId = "pool-b", postings = listOf(zero, negative)))
    }

    @Test
    fun lotOriginalAmountMustBePositive() {
        val ex = assertThrows(LedgerInvariantViolation.LotOriginalAmountNotPositive::class.java) {
            FundLot(
                id = "lot-1",
                poolId = "pool-b",
                originalAmount = Money.ZERO,
                originOperationId = "op-1",
                issuedOn = P1.date(2026, 9, 1),
            )
        }
        assertEquals(LedgerInvariantViolation.LotOriginalAmountNotPositive("lot-1", Money.ZERO), ex)
    }

    @Test
    fun lotMovementAndDeficitShapeValidation() {
        val noLot = assertThrows(LedgerInvariantViolation.LotMovementWithoutLot::class.java) {
            LotMovement(
                id = "m1",
                lotId = null,
                poolId = "pool-b",
                operationId = "op-1",
                kind = LotMovementKind.CONSUME,
                amount = Money(-100L),
                effectiveDate = P1.date(2026, 9, 1),
            )
        }
        assertEquals(LedgerInvariantViolation.LotMovementWithoutLot("m1", LotMovementKind.CONSUME), noLot)

        val deficitWithLot = assertThrows(LedgerInvariantViolation.DeficitMovementHasLot::class.java) {
            LotMovement(
                id = "m2",
                lotId = "lot-1",
                poolId = "pool-b",
                operationId = "op-1",
                kind = LotMovementKind.DEFICIT,
                amount = Money(100L),
                effectiveDate = P1.date(2026, 9, 1),
            )
        }
        assertEquals(LedgerInvariantViolation.DeficitMovementHasLot("m2", "lot-1"), deficitWithLot)

        val zeroMovement = assertThrows(LedgerInvariantViolation.ZeroAmountMovement::class.java) {
            LotMovement(
                id = "m3",
                lotId = "lot-1",
                poolId = "pool-b",
                operationId = "op-1",
                kind = LotMovementKind.ISSUE,
                amount = Money.ZERO,
                effectiveDate = P1.date(2026, 9, 1),
            )
        }
        assertEquals(LedgerInvariantViolation.ZeroAmountMovement("m3", LotMovementKind.ISSUE), zeroMovement)

        val deficit = LotMovement(
            id = "m4",
            lotId = null,
            poolId = "pool-b",
            operationId = "op-1",
            kind = LotMovementKind.DEFICIT,
            amount = Money(500L),
            effectiveDate = P1.date(2026, 9, 1),
        )
        assertNull(deficit.lotId)
        assertTrue(deficit.kind.isDeficit)
    }

    @Test
    fun derivedNegativeBalancesDetectedOnCorruptedData() {
        val budgetPool = P1.budgetPool(id = "pool-b", budgetId = "b1")
        val savings = P1.savingsPool(id = "pool-s")
        val unallocated = P1.unallocatedPool(id = "pool-u")
        val lots = listOf(
            FundLot(
                id = "lot-1",
                poolId = "pool-b",
                originalAmount = Money(1_000L),
                originOperationId = "op-1",
                issuedOn = P1.date(2026, 9, 1),
            ),
        )
        val overspentMovements = listOf(
            LotMovement(
                id = "m0",
                lotId = "lot-1",
                poolId = "pool-b",
                operationId = "op-1",
                kind = LotMovementKind.ISSUE,
                amount = Money(1_000L),
                effectiveDate = P1.date(2026, 9, 1),
            ),
            LotMovement(
                id = "m1",
                lotId = "lot-1",
                poolId = "pool-b",
                operationId = "op-2",
                kind = LotMovementKind.CONSUME,
                amount = Money(-1_500L),
                effectiveDate = P1.date(2026, 9, 2),
            ),
        )
        val lotNeg = assertThrows(LedgerInvariantViolation.LotRemainingNegative::class.java) {
            LedgerInvariants.validateDerivedBalances(
                pools = listOf(budgetPool),
                postings = emptyList(),
                lots = lots,
                movements = overspentMovements,
            )
        }
        assertEquals(LedgerInvariantViolation.LotRemainingNegative("lot-1", Money(-500L)), lotNeg)

        val negativeDeficit = listOf(
            LotMovement(
                id = "md",
                lotId = null,
                poolId = "pool-b",
                operationId = "op-d",
                kind = LotMovementKind.DEFICIT,
                amount = Money(-200L),
                effectiveDate = P1.date(2026, 9, 2),
            ),
        )
        val defNeg = assertThrows(LedgerInvariantViolation.OutstandingDeficitNegative::class.java) {
            LedgerInvariants.validateDerivedBalances(
                pools = listOf(budgetPool),
                postings = emptyList(),
                lots = emptyList(),
                movements = negativeDeficit,
            )
        }
        assertEquals(LedgerInvariantViolation.OutstandingDeficitNegative("pool-b", Money(-200L)), defNeg)

        val savingsNeg = assertThrows(LedgerInvariantViolation.SavingsPoolNegative::class.java) {
            LedgerInvariants.validateDerivedBalances(
                pools = listOf(savings),
                postings = listOf(P1.posting("ps", "pool-s", Money(-100L), P1.date(2026, 9, 2))),
                lots = emptyList(),
                movements = emptyList(),
            )
        }
        assertEquals(LedgerInvariantViolation.SavingsPoolNegative("pool-s", Money(-100L)), savingsNeg)

        val unallocatedNeg = assertThrows(LedgerInvariantViolation.UnallocatedPoolNegative::class.java) {
            LedgerInvariants.validateDerivedBalances(
                pools = listOf(unallocated),
                postings = listOf(P1.posting("pu", "pool-u", Money(-50L), P1.date(2026, 9, 2))),
                lots = emptyList(),
                movements = emptyList(),
            )
        }
        assertEquals(LedgerInvariantViolation.UnallocatedPoolNegative("pool-u", Money(-50L)), unallocatedNeg)
    }

    @Test
    fun budgetPoolMayGoNegative() {
        val budgetPool = P1.budgetPool(id = "pool-b", budgetId = "b1")
        val postings = listOf(
            P1.posting(id = "p1", poolId = "pool-b", delta = Money(-3_000L), date = P1.date(2026, 9, 2)),
        )
        LedgerInvariants.validateDerivedBalances(
            pools = listOf(budgetPool),
            postings = postings,
            lots = emptyList(),
            movements = emptyList(),
        )
    }

    @Test
    fun poolLotConsistencyDetectsDirtyState() {
        val budgetPool = P1.budgetPool(id = "pool-b", budgetId = "b1")
        val lot = FundLot(
            id = "lot-1",
            poolId = "pool-b",
            originalAmount = Money(1_000L),
            originOperationId = "op-1",
            issuedOn = P1.date(2026, 9, 1),
        )
        val issue = LotMovement(
            id = "m1",
            lotId = "lot-1",
            poolId = "pool-b",
            operationId = "op-1",
            kind = LotMovementKind.ISSUE,
            amount = Money(1_000L),
            effectiveDate = P1.date(2026, 9, 1),
        )
        val deficit = LotMovement(
            id = "m2",
            lotId = null,
            poolId = "pool-b",
            operationId = "op-2",
            kind = LotMovementKind.DEFICIT,
            amount = Money(400L),
            effectiveDate = P1.date(2026, 9, 2),
        )
        val consistentPostings = listOf(
            P1.posting(id = "p1", poolId = "pool-b", delta = Money(600L), date = P1.date(2026, 9, 1)),
        )
        LedgerInvariants.validatePoolLotConsistency(
            pools = listOf(budgetPool),
            postings = consistentPostings,
            lots = listOf(lot),
            movements = listOf(issue, deficit),
        )

        val inconsistentPostings = listOf(
            P1.posting(id = "p1", poolId = "pool-b", delta = Money(1_000L), date = P1.date(2026, 9, 1)),
        )
        val mismatch = assertThrows(LedgerInvariantViolation.PoolLotMismatch::class.java) {
            LedgerInvariants.validatePoolLotConsistency(
                pools = listOf(budgetPool),
                postings = inconsistentPostings,
                lots = listOf(lot),
                movements = listOf(issue, deficit),
            )
        }
        assertEquals(
            LedgerInvariantViolation.PoolLotMismatch(
                poolId = "pool-b",
                postingBalance = Money(1_000L),
                lotBalance = Money(1_000L),
                deficit = Money(400L),
            ),
            mismatch,
        )
    }

    @Test
    fun transferSourceMustStayNonNegative() {
        val savings = P1.savingsPool(id = "pool-s")
        LedgerInvariants.validateTransferSource(
            source = savings,
            currentBalance = Money(1_000L),
            amount = Money(1_000L),
        )

        val ex = assertThrows(LedgerInputViolation.InsufficientPoolBalance::class.java) {
            LedgerInvariants.validateTransferSource(
                source = savings,
                currentBalance = Money(1_000L),
                amount = Money(1_001L),
            )
        }
        assertEquals(
            LedgerInputViolation.InsufficientPoolBalance("pool-s", Money(1_000L), Money(1_001L)),
            ex,
        )
    }
}
