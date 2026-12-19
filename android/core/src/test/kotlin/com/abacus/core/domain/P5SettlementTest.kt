package com.abacus.core.domain

import com.abacus.core.application.LedgerPoolIds
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

internal fun applyPlanForTest(snapshot: LedgerSnapshot, plan: ChangePlan): LedgerSnapshot {
    val pools = snapshot.pools.toMutableList()
    val budgets = snapshot.budgets.toMutableList()
    val categories = snapshot.categories.toMutableList()
    val txns = snapshot.transactions.toMutableList()
    val links = snapshot.expenseBudgetLinks.toMutableList()
    val postings = snapshot.postings.toMutableList()
    val lots = snapshot.lots.toMutableList()
    val movements = snapshot.movements.toMutableList()
    val settlements = snapshot.settlements.toMutableList()
    val incomeAllocs = snapshot.incomeAllocations.toMutableList()
    val txnOps = snapshot.transactionOperationIds.toMutableMap()
    val incomeOps = snapshot.incomeOperationIds.toMutableMap()
    val opKinds = snapshot.operationKinds.toMutableMap()
    val trash = snapshot.trashGroups.toMutableList()
    val states = plan.transactionStates.associateBy { it.id }

    opKinds[plan.command.commandId] = plan.command.kind
    plan.budgetCreations.forEach {
        pools.add(it.pool)
        budgets.add(it.budget)
    }
    plan.budgetAdjustments.forEach { adj ->
        val idx = budgets.indexOfFirst { it.id == adj.budgetId }
        budgets[idx] = budgets[idx].copy(name = adj.newName, endDate = adj.newEndDate)
    }
    plan.budgetLifecycles.forEach { life ->
        val idx = budgets.indexOfFirst { it.id == life.budgetId }
        budgets[idx] = budgets[idx].copy(
            name = life.newName,
            endDate = life.newEndDate,
            status = life.status,
            lifecycleGeneration = life.lifecycleGeneration,
        )
    }
    plan.categoryCreations.forEach { categories.add(it) }
    plan.categoryUpdates.forEach { upd ->
        val idx = categories.indexOfFirst { it.id == upd.id }
        categories[idx] = upd
    }
    plan.transactions.forEach {
        txns.add(it)
        txnOps[it.id] = plan.command.commandId
        if (it.type == TransactionType.INCOME) {
            incomeOps[it.id] = listOf(plan.command.commandId)
        }
    }
    plan.transactionEdits.forEach { upd ->
        val idx = txns.indexOfFirst { it.id == upd.id }
        txns[idx] = upd
        if (upd.type == TransactionType.INCOME) {
            incomeOps[upd.id] = (incomeOps[upd.id].orEmpty() + plan.command.commandId).distinct()
        }
    }
    if (states.isNotEmpty()) {
        for (i in txns.indices) {
            states[txns[i].id]?.let { st ->
                txns[i] = txns[i].copy(deletedAt = st.deletedAt)
            }
        }
    }
    links.addAll(plan.expenseBudgetLinks)
    plan.expenseLinksReplacements.forEach { rep ->
        links.removeAll { it.expenseId == rep.expenseId }
        links.addAll(rep.links)
    }
    incomeAllocs.addAll(plan.incomeAllocations)
    plan.incomeAllocationReplacements.forEach { rep ->
        incomeAllocs.removeAll { it.incomeId == rep.incomeId }
        incomeAllocs.addAll(rep.allocations)
    }
    settlements.addAll(
        plan.settlementCreations.map { st ->
            BudgetSettlement(
                id = st.id,
                budgetId = st.budgetId,
                lifecycleGeneration = st.lifecycleGeneration,
                targetAmount = st.targetAmount,
                carriedAmount = st.carriedAmount,
                sourceSettlementId = st.sourceSettlementId,
                reversesSettlementId = st.reversesSettlementId,
                operationId = plan.command.commandId,
                effectiveDate = st.effectiveDate,
            )
        },
    )
    plan.settlementUpdates.forEach { upd ->
        val idx = settlements.indexOfFirst { it.id == upd.id }
        settlements[idx] = settlements[idx].copy(
            targetAmount = upd.targetAmount,
            carriedAmount = upd.carriedAmount,
        )
    }
    plan.postings.forEachIndexed { idx, p ->
        postings.add(
            Posting(
                id = "${plan.command.commandId}-p$idx",
                operationId = plan.command.commandId,
                poolId = p.poolId,
                delta = p.delta,
                effectiveDate = p.effectiveDate,
                settlementId = p.settlementId,
            ),
        )
    }
    val lotIds = mutableListOf<String>()
    plan.lotCreations.forEachIndexed { idx, l ->
        val lid = "${plan.command.commandId}-l$idx"
        val parent = when (val ref = l.parentLot) {
            null -> null
            is LotRef.Existing -> ref.id
            is LotRef.Planned -> lotIds[ref.index]
        }
        lots.add(
            FundLot(
                id = lid,
                poolId = l.poolId,
                originalAmount = l.originalAmount,
                originOperationId = l.inheritOriginOperationId ?: plan.command.commandId,
                parentLotId = parent,
                settlementId = l.settlementId,
                issuedOn = l.issuedOn,
            ),
        )
        lotIds.add(lid)
    }
    val mvIds = mutableListOf<String>()
    plan.movements.forEachIndexed { idx, m ->
        val mid = "${plan.command.commandId}-m$idx"
        val lid = when (val ref = m.lot) {
            null -> null
            is LotRef.Existing -> ref.id
            is LotRef.Planned -> lotIds[ref.index]
        }
        val src = when (val ref = m.sourceMovement) {
            null -> null
            is MovementRef.Existing -> ref.id
            is MovementRef.Planned -> mvIds[ref.index]
        }
        val rev = when (val ref = m.reversesMovement) {
            null -> null
            is MovementRef.Existing -> ref.id
            is MovementRef.Planned -> mvIds[ref.index]
        }
        movements.add(
            LotMovement(
                id = mid,
                lotId = lid,
                poolId = m.poolId,
                operationId = plan.command.commandId,
                kind = m.kind,
                amount = m.amount,
                effectiveDate = m.effectiveDate,
                sourceMovementId = src,
                reversesMovementId = rev,
                consumedExpenseId = m.consumedExpenseId,
                deficitId = m.deficitId,
            ),
        )
        mvIds.add(mid)
    }
    trash.addAll(plan.trashGroupCreations)
    trash.removeAll { it.id in plan.trashGroupDeletions }
    return snapshot.copy(
        revision = plan.expectedRevision.next(),
        pools = pools,
        budgets = budgets,
        categories = categories,
        transactions = txns,
        expenseBudgetLinks = links,
        incomeAllocations = incomeAllocs,
        postings = postings,
        lots = lots,
        movements = movements,
        settlements = settlements,
        trashGroups = trash,
        transactionOperationIds = txnOps,
        incomeOperationIds = incomeOps,
        operationKinds = opKinds,
    )
}

class P5SettlementTest {
    private val sep1 = P1.date(2026, 9, 1)
    private val sep10 = P1.date(2026, 9, 10)
    private val sep20 = P1.date(2026, 9, 20)
    private val sep25 = P1.date(2026, 9, 25)
    private val oct1 = P1.date(2026, 10, 1)
    private val oct5 = P1.date(2026, 10, 5)
    private val oct8 = P1.date(2026, 10, 8)

    private fun emptySnapshot(): LedgerSnapshot = LedgerSnapshot(
        revision = LedgerRevision.INITIAL,
        pools = listOf(
            P1.savingsPool(LedgerPoolIds.SAVINGS),
            P1.unallocatedPool(LedgerPoolIds.UNALLOCATED),
        ),
    )

    private fun run(snapshot: LedgerSnapshot, command: LedgerCommand): Pair<LedgerSnapshot, ChangePlan> {
        val plan = ImpactPlanner.prepare(command, snapshot)
        return applyPlanForTest(snapshot, plan) to plan
    }

    @Test
    fun scenarioDArchiveBackdateAutoUnwindAlternativeAndIdempotency() {
        var s = emptySnapshot()
        s = run(
            s,
            LedgerCommand.CreateBudget(
                CreateBudgetCommand("b1", "餐饮", Money(20_000L), sep1, P1.date(2026, 9, 30), P1.instant(sep1), P1.instant(sep1)),
            ),
        ).first
        s = run(
            s,
            LedgerCommand.RecordExpense(
                ExpenseCommand("e1", Money(10_000L), P1.instant(sep10), P1.instant(sep10), budgetIds = listOf("b1")),
            ),
        ).first

        // Archive: carries 100.00 to savings, generation 1 settled once
        val (archived, archivePlan) = run(
            s,
            LedgerCommand.ArchiveBudget(ArchiveBudgetCommand("arch-1", "b1", P1.instant(oct1), P1.instant(oct1))),
        )
        s = archived
        assertEquals(1, archivePlan.settlementCreations.size)
        assertEquals(Money(10_000L), LedgerCalculator.poolBalance(LedgerPoolIds.SAVINGS, s.postings))
        assertEquals(Money.ZERO, LedgerCalculator.poolBalance("pool-budget-b1", s.postings))

        // Re-archive same generation is a clean idempotent no-op
        val (rearchived, noopPlan) = run(
            s,
            LedgerCommand.ArchiveBudget(ArchiveBudgetCommand("arch-dup", "b1", P1.instant(oct1), P1.instant(oct1))),
        )
        assertTrue(noopPlan.postings.isEmpty())
        assertTrue(noopPlan.settlementCreations.isEmpty())
        assertEquals(rearchived.postings.size, s.postings.size)

        // Backdate expense 1: 40.00 -> automatically returns 40.00 from carried savings!
        s = run(
            s,
            LedgerCommand.RecordExpense(
                ExpenseCommand("e2-back", Money(4_000L), P1.instant(sep20), P1.instant(oct5), budgetIds = listOf("b1")),
            ),
        ).first
        assertEquals(Money(6_000L), LedgerCalculator.poolBalance(LedgerPoolIds.SAVINGS, s.postings))
        val settlement = SettlementResolver.settlement(s, "b1", 1)!!
        assertEquals(Money(6_000L), SettlementResolver.netCarriedAmount(s, settlement))

        // Spend savings (remaining 60.00) out to a new active budget b2
        s = run(
            s,
            LedgerCommand.CreateBudget(
                CreateBudgetCommand("b2", "出行", Money(1_000L), oct1, P1.date(2026, 10, 31), P1.instant(oct1), P1.instant(oct1)),
            ),
        ).first
        s = run(
            s,
            LedgerCommand.Transfer(
                TransferCommand("tr-spend-sav", Money(6_000L), P1.instant(oct5), P1.instant(oct5), LedgerPoolIds.SAVINGS, "pool-budget-b2"),
            ),
        ).first
        // Stale cache injection (e.g. carriedAmount = 50.00 != posting-derived 60.00) must be ignored
        val corruptedCacheSnapshot = s.copy(
            settlements = s.settlements.map { it.copy(carriedAmount = Money(5_000L)) },
        )

        // Backdate another 50.00 on b1 without selections -> rejected because auto-same-source stops when spent beyond direct savings
        assertThrows(LedgerInvariantViolation.SettlementRecoveryInsufficient::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.RecordExpense(
                    ExpenseCommand("e3-back", Money(5_000L), P1.instant(sep25), P1.instant(oct8), budgetIds = listOf("b1")),
                ),
                corruptedCacheSnapshot,
            )
        }

        // Provide explicit same-source fragment now residing in b2
        val sameSource = SettlementResolver.sameSourceCandidates(corruptedCacheSnapshot, settlement)
        assertEquals(1, sameSource.size)
        assertEquals("pool-budget-b2", sameSource.single().poolId)
        s = run(
            s,
            LedgerCommand.RecordExpense(
                ExpenseCommand(
                    id = "e3-back",
                    amount = Money(5_000L),
                    occurredAt = P1.instant(sep25),
                    recordedAt = P1.instant(oct8),
                    budgetIds = listOf("b1"),
                    settlementRecoverySelections = listOf(
                        SettlementRecoverySelection(
                            settlementId = settlement.id,
                            rootLotId = sameSource.single().rootLotId,
                            poolId = sameSource.single().poolId,
                            lotId = sameSource.single().lotId,
                            amount = Money(5_000L),
                            isAlternative = false,
                        ),
                    ),
                ),
            ),
        ).first
        assertEquals(Money(1_000L), SettlementResolver.netCarriedAmount(s, settlement))
        assertEquals(Money(2_000L), LedgerCalculator.poolBalance("pool-budget-b2", s.postings))
    }

    @Test
    fun scenarioEExtendForgottenExpensesManualLinkAndSecondArchive() {
        var s = emptySnapshot()
        s = run(
            s,
            LedgerCommand.CreateBudget(
                CreateBudgetCommand("b1", "购物", Money(10_000L), sep1, P1.date(2026, 9, 30), P1.instant(sep1), P1.instant(sep1)),
            ),
        ).first
        s = run(
            s,
            LedgerCommand.ArchiveBudget(ArchiveBudgetCommand("arch-1", "b1", P1.instant(oct1), P1.instant(oct1))),
        ).first
        // Forgotten-period expense on Oct 5 (while budget ended Sep 30)
        s = run(
            s,
            LedgerCommand.RecordExpense(
                ExpenseCommand("e-oct5", Money(2_500L), P1.instant(oct5), P1.instant(oct5)),
            ),
        ).first

        // Extend budget to Oct 31 -> carries back 100.00, generation bumps to 2, does NOT auto-link e-oct5
        s = run(
            s,
            LedgerCommand.ExtendBudget(
                ExtendBudgetCommand("ext-1", "b1", P1.date(2026, 10, 31), P1.instant(oct8), P1.instant(oct8)),
            ),
        ).first
        val b1 = s.budgets.single { it.id == "b1" }
        assertEquals(2, b1.lifecycleGeneration)
        assertEquals(Money(10_000L), LedgerCalculator.poolBalance("pool-budget-b1", s.postings))
        assertTrue(s.expenseBudgetLinks.none { it.expenseId == "e-oct5" })

        // Forgotten-period candidates expose e-oct5 for manual linking
        val candidates = SettlementResolver.missingPeriodExpenseCandidates(
            snapshot = s,
            budgetId = "b1",
            period = LedgerDateRange(oct1, oct8),
        )
        assertEquals(listOf("e-oct5"), candidates.map { it.expenseId })

        // User manually checks & links e-oct5
        s = run(
            s,
            LedgerCommand.LinkExpenseBudget(
                LinkExpenseBudgetCommand("link-1", "e-oct5", "b1", P1.instant(oct8), P1.instant(oct8)),
            ),
        ).first
        assertEquals(Money(7_500L), LedgerCalculator.poolBalance("pool-budget-b1", s.postings))

        // Archive generation 2 -> carries 75.00 to savings
        s = run(
            s,
            LedgerCommand.ArchiveBudget(ArchiveBudgetCommand("arch-2", "b1", P1.instant(P1.date(2026, 11, 1)), P1.instant(P1.date(2026, 11, 1)))),
        ).first
        assertEquals(Money(7_500L), LedgerCalculator.poolBalance(LedgerPoolIds.SAVINGS, s.postings))
    }

    @Test
    fun negativeRemainingBudgetCarriesZeroOnArchive() {
        var s = emptySnapshot()
        s = run(
            s,
            LedgerCommand.CreateBudget(
                CreateBudgetCommand("b1", "日用", Money(3_000L), sep1, P1.date(2026, 9, 30), P1.instant(sep1), P1.instant(sep1)),
            ),
        ).first
        s = run(
            s,
            LedgerCommand.RecordExpense(
                ExpenseCommand("e1", Money(5_000L), P1.instant(sep10), P1.instant(sep10), budgetIds = listOf("b1")),
            ),
        ).first
        val (archived, _) = run(
            s,
            LedgerCommand.ArchiveBudget(ArchiveBudgetCommand("arch-neg", "b1", P1.instant(oct1), P1.instant(oct1))),
        )
        val st = SettlementResolver.settlement(archived, "b1", 1)!!
        assertEquals(Money.ZERO, st.targetAmount)
        assertEquals(Money.ZERO, st.carriedAmount)
        assertEquals(Money(-2_000L), LedgerCalculator.poolBalance("pool-budget-b1", archived.postings))
    }
}
