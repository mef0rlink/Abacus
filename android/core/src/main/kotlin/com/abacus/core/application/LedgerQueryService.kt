package com.abacus.core.application

import com.abacus.core.domain.AlternativeSource
import com.abacus.core.domain.Budget
import com.abacus.core.domain.BudgetStatus
import com.abacus.core.domain.CategoryDefinition
import com.abacus.core.domain.DetailedStatistics
import com.abacus.core.domain.ExpenseBudgetLink
import com.abacus.core.domain.HistoryQueries
import com.abacus.core.domain.IncomeAllocation
import com.abacus.core.domain.IncomeSourceCandidate
import com.abacus.core.domain.IncomeSourceResolver
import com.abacus.core.domain.LedgerCalculator
import com.abacus.core.domain.LedgerCommandKind
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerDateRange
import com.abacus.core.domain.LedgerEntryFilter
import com.abacus.core.domain.LedgerFilteredSummary
import com.abacus.core.domain.LedgerInputViolation
import com.abacus.core.domain.LedgerInvariantViolation
import com.abacus.core.domain.LedgerRevision
import com.abacus.core.domain.LedgerSnapshot
import com.abacus.core.domain.LedgerStatistics
import com.abacus.core.domain.LotMovementKind
import com.abacus.core.domain.MissingPeriodExpenseCandidate
import com.abacus.core.domain.Money
import com.abacus.core.domain.Pool
import com.abacus.core.domain.PoolKind
import com.abacus.core.domain.ProvenanceResolver
import com.abacus.core.domain.RecoverableCandidate
import com.abacus.core.domain.SettlementResolver
import com.abacus.core.domain.SettlementSourceCandidate
import com.abacus.core.domain.StatisticsPeriod
import com.abacus.core.domain.Transaction
import com.abacus.core.domain.TransactionType
import com.abacus.core.domain.TrashGroup
import com.abacus.core.domain.TrashMember
import java.time.Instant
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

typealias DailyExpense = com.abacus.core.domain.DailyExpense

/**
 * Narrow read surface consumed by [LedgerQueryService].
 */
interface LedgerReading {
    suspend fun ledgerSnapshot(): LedgerSnapshot
}

/**
 * Narrow write surface consumed by UI feature models via [LedgerCoordinator].
 */
interface LedgerWriting {
    suspend fun prepare(
        command: com.abacus.core.domain.LedgerCommand,
        idempotencyKey: String? = null,
    ): PreparedChange

    suspend fun commit(
        prepared: PreparedChange,
        confirmation: UserConfirmation = UserConfirmation.NOT_CONFIRMED,
    ): CommitResult
}

data class BudgetProgress(
    val budgetId: String,
    val name: String,
    val remaining: Money,
    val issued: Money,
    val overdraft: Money,
    val startDate: LedgerDate,
    val endDate: LedgerDate,
    val status: BudgetStatus,
    val lifecycleGeneration: Int = 1,
    val carriedAmount: Money = Money.ZERO,
) {
    val isActive: Boolean
        get() = status == BudgetStatus.ACTIVE

    val isOverBudget: Boolean
        get() = remaining.isNegative
}

data class RecentTransaction(
    val id: String,
    val type: TransactionType,
    val amount: Money,
    val accountingDate: LedgerDate,
    val categoryName: String,
    val budgetNames: List<String>,
    val note: String?,
)

data class OverviewSnapshot(
    val revision: LedgerRevision,
    val today: LedgerDate,
    val todayExpense: Money,
    val todayExpenseCount: Int,
    val monthExpense: Money,
    val savingsBalance: Money,
    val last7Days: List<DailyExpense>,
    val activeBudgets: List<BudgetProgress>,
    val recentTransactions: List<RecentTransaction>,
) {
    val isEmpty: Boolean
        get() = recentTransactions.isEmpty()
}

data class LedgerEntryRow(
    val id: String,
    val type: TransactionType,
    val amount: Money,
    val accountingDate: LedgerDate,
    val occurredAt: Instant,
    val categoryName: String,
    val budgetNames: List<String>,
    val note: String?,
    val originalExpenseId: String?,
    val refundedAmount: Money,
    val refundableAmount: Money,
)

data class CategoryRow(
    val id: String,
    val name: String,
    val icon: String?,
    val isDeleted: Boolean,
    val transactionCount: Int,
)

data class CategoryOption(
    val id: String,
    val name: String,
    val icon: String?,
)

data class BudgetOption(
    val id: String,
    val name: String,
    val remaining: Money,
    val issued: Money,
    val startDate: LedgerDate,
    val endDate: LedgerDate,
    val isActive: Boolean,
    val status: BudgetStatus = BudgetStatus.ACTIVE,
    val carriedAmount: Money = Money.ZERO,
) {
    fun contains(date: LedgerDate): Boolean =
        startDate <= date && date <= endDate
}

data class RefundableExpenseOption(
    val id: String,
    val amount: Money,
    val refundable: Money,
    val categoryName: String,
    val accountingDate: LedgerDate,
    val note: String?,
)

data class QuickEntryOptions(
    val categories: List<CategoryOption>,
    val budgets: List<BudgetOption>,
    val refundableExpenses: List<RefundableExpenseOption>,
)

data class FundPoolOption(
    val id: String,
    val kind: PoolKind,
    val name: String,
    val balance: Money,
) {
    val isPositive: Boolean
        get() = balance.isPositive
}

data class RecoveryOptions(
    val originalExpenseId: String,
    val expenseAmount: Money,
    val expenseDate: LedgerDate,
    val targetPoolId: String,
    val targetPoolName: String,
    val deficitId: String,
    val invalidSourceLotIds: List<String>,
    val unresolvedGap: Money,
    val candidates: List<RecoverableCandidate>,
    val alternativeSources: List<AlternativeSource>,
) {
    val key: String
        get() = "$originalExpenseId#$targetPoolId#$deficitId"
}

data class FundFlowRow(
    val id: String,
    val operationId: String,
    val kind: LedgerCommandKind,
    val effectiveDate: LedgerDate,
    val sourceLabel: String,
    val destinationLabel: String,
    val amount: Money,
)

data class SavingsOverview(
    val revision: LedgerRevision,
    val savings: FundPoolOption,
    val unallocated: FundPoolOption,
    val transferSources: List<FundPoolOption>,
    val transferDestinations: List<FundPoolOption>,
    val poolNames: Map<String, String>,
    val recoveryOptions: List<RecoveryOptions>,
    val fundFlows: List<FundFlowRow> = emptyList(),
)

data class SettlementRecoveryPreview(
    val budgetId: String,
    val budgetName: String,
    val lifecycleGeneration: Int,
    val targetAmount: Money,
    val carriedAmount: Money,
    val automaticCandidates: List<SettlementSourceCandidate>,
    val sameSourceCandidates: List<SettlementSourceCandidate>,
    val alternativeSources: List<SettlementSourceCandidate>,
)

data class TrashItemRow(
    val group: TrashGroup,
    val primary: TrashMember,
    val title: String,
) {
    val id: String
        get() = group.id
}

data class HistoryActionContext(
    val member: TrashMember,
    val transaction: Transaction?,
    val budget: Budget?,
    val category: CategoryDefinition?,
    val linkedBudgetIds: List<String>,
    val incomeAllocations: List<IncomeAllocation>,
    val categories: List<CategoryDefinition>,
    val budgets: List<Budget>,
    val poolNames: Map<String, String>,
    val incomeSources: List<IncomeSourceCandidate>,
    val settlementPreviews: List<SettlementRecoveryPreview>,
)

data class FilteredLedgerPage(
    val entries: List<LedgerEntryRow>,
    val summary: LedgerStatistics,
)

data class AggregationExecution(
    val name: String,
    val threadName: String,
    val ranOnMainThread: Boolean,
)

interface LedgerQuerying {
    suspend fun overview(): OverviewSnapshot
    suspend fun ledgerEntries(): List<LedgerEntryRow>
    suspend fun budgetSummaries(): List<BudgetProgress>
    suspend fun categoryRows(): List<CategoryRow>
    suspend fun quickEntryOptions(): QuickEntryOptions
    suspend fun savingsOverview(): SavingsOverview
}

interface LedgerSettlementQuerying {
    suspend fun settlementRecoveryPreview(budgetId: String): SettlementRecoveryPreview
    suspend fun missingPeriodExpenseCandidates(
        budgetId: String,
        period: LedgerDateRange,
    ): List<MissingPeriodExpenseCandidate>
}

interface LedgerHistoryQuerying {
    suspend fun filteredLedger(filter: LedgerEntryFilter): LedgerFilteredSummary
    suspend fun filteredLedgerPage(filter: LedgerEntryFilter): FilteredLedgerPage
    suspend fun detailedStatistics(period: StatisticsPeriod): DetailedStatistics
    suspend fun historyContext(member: TrashMember): HistoryActionContext
    suspend fun trashItems(): List<TrashItemRow>
}

/**
 * Off-main-thread pre-aggregation query service over committed [LedgerSnapshot] facts.
 * Never writes to storage and never computes optimistic balances.
 */
class LedgerQueryService(
    private val reader: LedgerReading,
    private val clock: LedgerClock = SystemLedgerClock,
    private val computeDispatcher: CoroutineDispatcher = Dispatchers.Default,
    private val isMainThread: () -> Boolean = { Thread.currentThread().name == "main" },
) : LedgerQuerying, LedgerSettlementQuerying, LedgerHistoryQuerying {

    private val aggregationExecutions = ArrayDeque<AggregationExecution>()

    @Synchronized
    fun aggregationEvidence(): List<AggregationExecution> = aggregationExecutions.toList()

    @Synchronized
    private fun recordAggregation(name: String) {
        val currentThread = Thread.currentThread()
        aggregationExecutions.addLast(
            AggregationExecution(
                name = name,
                threadName = currentThread.name,
                ranOnMainThread = isMainThread(),
            ),
        )
        while (aggregationExecutions.size > 32) {
            aggregationExecutions.removeFirst()
        }
    }

    override suspend fun overview(): OverviewSnapshot {
        val snapshot = reader.ledgerSnapshot()
        return withContext(computeDispatcher) {
            val today = LedgerDate.fromInstant(clock.now())
            val transactions = snapshot.transactions
            val monthRange = LedgerDateRange(start = today.startOfMonth(), end = today.endOfMonth())
            val monthStats = LedgerCalculator.statistics(range = monthRange, transactions = transactions)
            val todayStats = LedgerCalculator.statistics(range = dayRange(today), transactions = transactions)
            val todayExpenseCount = transactions.count {
                it.isLive && it.type == TransactionType.EXPENSE && it.accountingDate == today
            }

            val last7Days = ArrayList<DailyExpense>(7)
            for (offset in -6..0) {
                val day = today.plusDays(offset.toLong())
                val stats = LedgerCalculator.statistics(range = dayRange(day), transactions = transactions)
                last7Days.add(DailyExpense(date = day, amount = stats.expense))
            }

            val savingsBalance = savingsBalance(snapshot)
            val budgets = computeBudgetProgress(snapshot = snapshot, today = today)

            OverviewSnapshot(
                revision = snapshot.revision,
                today = today,
                todayExpense = todayStats.expense,
                todayExpenseCount = todayExpenseCount,
                monthExpense = monthStats.expense,
                savingsBalance = savingsBalance,
                last7Days = last7Days,
                activeBudgets = budgets.filter { it.isActive },
                recentTransactions = recentTransactions(snapshot = snapshot, limit = 5),
            )
        }
    }

    override suspend fun ledgerEntries(): List<LedgerEntryRow> {
        val snapshot = reader.ledgerSnapshot()
        return withContext(computeDispatcher) {
            computeLedgerEntries(snapshot)
        }
    }

    override suspend fun filteredLedger(filter: LedgerEntryFilter): LedgerFilteredSummary {
        val snapshot = reader.ledgerSnapshot()
        return withContext(computeDispatcher) {
            HistoryQueries.filtered(snapshot = snapshot, filter = filter)
        }
    }

    override suspend fun filteredLedgerPage(filter: LedgerEntryFilter): FilteredLedgerPage {
        val snapshot = reader.ledgerSnapshot()
        return withContext(computeDispatcher) {
            recordAggregation("FilteredLedger")
            val result = HistoryQueries.filtered(snapshot = snapshot, filter = filter)
            val rowsById = computeLedgerEntries(snapshot).associateBy { it.id }
            FilteredLedgerPage(
                entries = result.transactionIds.mapNotNull { rowsById[it] },
                summary = result.statistics,
            )
        }
    }

    override suspend fun detailedStatistics(period: StatisticsPeriod): DetailedStatistics {
        val snapshot = reader.ledgerSnapshot()
        return withContext(computeDispatcher) {
            recordAggregation("DetailedStatistics")
            HistoryQueries.statistics(snapshot = snapshot, period = period)
        }
    }

    override suspend fun historyContext(member: TrashMember): HistoryActionContext {
        val snapshot = reader.ledgerSnapshot()
        return withContext(computeDispatcher) {
            val transaction = snapshot.transactions.firstOrNull {
                member.kind == TrashMember.Kind.TRANSACTION && it.id == member.id
            }
            val budget = snapshot.budgets.firstOrNull {
                member.kind == TrashMember.Kind.BUDGET && it.id == member.id
            }
            val category = snapshot.categories.firstOrNull {
                member.kind == TrashMember.Kind.CATEGORY && it.id == member.id
            }
            if (transaction == null && budget == null && category == null) {
                throw LedgerInputViolation.UnknownExpense(member.id)
            }
            val linkExpenseId = transaction?.originalExpenseId ?: member.id
            val links = snapshot.expenseBudgetLinks
                .filter { it.expenseId == linkExpenseId }
                .map { it.budgetId }
            val affected = when {
                budget != null -> listOf(budget.id)
                transaction?.type == TransactionType.EXPENSE ->
                    snapshot.budgets.filter { it.status != BudgetStatus.DELETED || it.id in links }.map { it.id }
                else -> links
            }
            val previews = ArrayList<SettlementRecoveryPreview>()
            for (budgetId in affected) {
                val targetBudget = snapshot.budgets.firstOrNull { it.id == budgetId } ?: continue
                val settlement = SettlementResolver.settlement(
                    snapshot = snapshot,
                    budgetId = budgetId,
                    generation = targetBudget.lifecycleGeneration,
                ) ?: continue
                val automatic = SettlementResolver.autoSameSourceCandidates(snapshot, settlement)
                val same = SettlementResolver.sameSourceCandidates(snapshot, settlement)
                val alternatives = SettlementResolver.relatedAlternativeSources(
                    snapshot = snapshot,
                    settlement = settlement,
                    excludingLotIds = same.map { it.lotId },
                )
                previews.add(
                    SettlementRecoveryPreview(
                        budgetId = budgetId,
                        budgetName = targetBudget.name,
                        lifecycleGeneration = targetBudget.lifecycleGeneration,
                        targetAmount = settlement.targetAmount,
                        carriedAmount = SettlementResolver.netCarriedAmount(snapshot, settlement),
                        automaticCandidates = automatic,
                        sameSourceCandidates = same,
                        alternativeSources = alternatives,
                    ),
                )
            }

            val names = LinkedHashMap<String, String>()
            names[LedgerPoolIds.SAVINGS] = "储蓄"
            names[LedgerPoolIds.UNALLOCATED] = "未分配"
            for (b in snapshot.budgets) {
                names[b.poolId] = b.name
            }

            val incomeSources = if (transaction?.type == TransactionType.INCOME && transaction.isLive) {
                IncomeSourceResolver.candidates(snapshot = snapshot, incomeId = member.id)
            } else {
                emptyList()
            }

            HistoryActionContext(
                member = member,
                transaction = transaction,
                budget = budget,
                category = category,
                linkedBudgetIds = links,
                incomeAllocations = snapshot.incomeAllocations.filter { it.incomeId == member.id },
                categories = snapshot.categories.filter { !it.isDeleted },
                budgets = snapshot.budgets,
                poolNames = names,
                incomeSources = incomeSources,
                settlementPreviews = previews,
            )
        }
    }

    override suspend fun trashItems(): List<TrashItemRow> {
        val snapshot = reader.ledgerSnapshot()
        return withContext(computeDispatcher) {
            snapshot.trashGroups
                .map { group ->
                    val expense = group.members.firstOrNull { member ->
                        snapshot.transactions.any { it.id == member.id && it.type == TransactionType.EXPENSE }
                    }
                    val primary = expense ?: group.members[0]
                    val title = when (primary.kind) {
                        TrashMember.Kind.TRANSACTION -> {
                            val tx = snapshot.transactions.firstOrNull { it.id == primary.id }
                            tx?.note?.takeIf { it.isNotBlank() } ?: tx?.category?.displayName ?: "账目"
                        }
                        TrashMember.Kind.BUDGET ->
                            snapshot.budgets.firstOrNull { it.id == primary.id }?.name ?: "预算"
                        TrashMember.Kind.CATEGORY ->
                            snapshot.categories.firstOrNull { it.id == primary.id }?.name ?: "分类"
                    }
                    TrashItemRow(group = group, primary = primary, title = title)
                }
                .sortedByDescending { it.group.deletedAt }
        }
    }

    override suspend fun budgetSummaries(): List<BudgetProgress> {
        val snapshot = reader.ledgerSnapshot()
        return withContext(computeDispatcher) {
            val today = LedgerDate.fromInstant(clock.now())
            computeBudgetProgress(snapshot = snapshot, today = today)
        }
    }

    override suspend fun categoryRows(): List<CategoryRow> {
        val snapshot = reader.ledgerSnapshot()
        return withContext(computeDispatcher) {
            val counts = HashMap<String, Int>()
            for (transaction in snapshot.transactions) {
                if (!transaction.isLive) continue
                val id = transaction.category.categoryId ?: continue
                counts[id] = (counts[id] ?: 0) + 1
            }
            snapshot.categories
                .map { definition ->
                    CategoryRow(
                        id = definition.id,
                        name = definition.name,
                        icon = definition.icon,
                        isDeleted = definition.isDeleted,
                        transactionCount = counts[definition.id] ?: 0,
                    )
                }
                .sortedWith(
                    compareBy<CategoryRow> { LedgerPresetCategories.rank(it.id) }
                        .thenBy { it.name }
                        .thenBy { it.id },
                )
        }
    }

    override suspend fun quickEntryOptions(): QuickEntryOptions {
        val snapshot = reader.ledgerSnapshot()
        return withContext(computeDispatcher) {
            val today = LedgerDate.fromInstant(clock.now())
            val refunded = cumulativeRefunds(snapshot)

            val categories = snapshot.categories
                .filter { !it.isDeleted }
                .sortedWith(
                    compareBy<CategoryDefinition> { LedgerPresetCategories.rank(it.id) }
                        .thenBy { it.name }
                        .thenBy { it.id },
                )
                .map { CategoryOption(id = it.id, name = it.name, icon = it.icon) }

            val budgets = computeBudgetProgress(snapshot = snapshot, today = today)
                .map {
                    BudgetOption(
                        id = it.budgetId,
                        name = it.name,
                        remaining = it.remaining,
                        issued = it.issued,
                        startDate = it.startDate,
                        endDate = it.endDate,
                        isActive = it.isActive,
                        status = it.status,
                        carriedAmount = it.carriedAmount,
                    )
                }

            val refundables = snapshot.transactions
                .filter { it.isLive && it.type == TransactionType.EXPENSE }
                .mapNotNull { transaction ->
                    val used = refunded[transaction.id] ?: Money.ZERO
                    val refundable = refundableAmount(transaction = transaction, refunded = used)
                    if (!refundable.isPositive) {
                        null
                    } else {
                        RefundableExpenseOption(
                            id = transaction.id,
                            amount = transaction.amount,
                            refundable = refundable,
                            categoryName = transaction.category.displayName,
                            accountingDate = transaction.accountingDate,
                            note = transaction.note,
                        )
                    }
                }
                .sortedWith(
                    compareByDescending<RefundableExpenseOption> { it.accountingDate }
                        .thenByDescending { it.id },
                )

            QuickEntryOptions(
                categories = categories,
                budgets = budgets,
                refundableExpenses = refundables,
            )
        }
    }

    override suspend fun savingsOverview(): SavingsOverview {
        val snapshot = reader.ledgerSnapshot()
        return withContext(computeDispatcher) {
            computeSavingsOverview(snapshot)
        }
    }

    override suspend fun settlementRecoveryPreview(budgetId: String): SettlementRecoveryPreview {
        val snapshot = reader.ledgerSnapshot()
        return withContext(computeDispatcher) {
            val budget = snapshot.budgets.firstOrNull { it.id == budgetId }
                ?: throw LedgerInputViolation.UnknownBudget(budgetId)
            val settlement = SettlementResolver.settlement(
                snapshot = snapshot,
                budgetId = budget.id,
                generation = budget.lifecycleGeneration,
            ) ?: throw LedgerInputViolation.UnknownSettlement("settlement-${budget.id}-g${budget.lifecycleGeneration}")
            val automatic = SettlementResolver.autoSameSourceCandidates(snapshot, settlement)
            val sameSource = SettlementResolver.sameSourceCandidates(snapshot, settlement)
            val alternatives = SettlementResolver.relatedAlternativeSources(
                snapshot = snapshot,
                settlement = settlement,
                excludingLotIds = sameSource.map { it.lotId },
            )
            SettlementRecoveryPreview(
                budgetId = budget.id,
                budgetName = budget.name,
                lifecycleGeneration = budget.lifecycleGeneration,
                targetAmount = settlement.targetAmount,
                carriedAmount = SettlementResolver.netCarriedAmount(snapshot, settlement),
                automaticCandidates = automatic,
                sameSourceCandidates = sameSource,
                alternativeSources = alternatives,
            )
        }
    }

    override suspend fun missingPeriodExpenseCandidates(
        budgetId: String,
        period: LedgerDateRange,
    ): List<MissingPeriodExpenseCandidate> {
        val snapshot = reader.ledgerSnapshot()
        return withContext(computeDispatcher) {
            if (snapshot.budgets.none { it.id == budgetId }) {
                throw LedgerInputViolation.UnknownBudget(budgetId)
            }
            SettlementResolver.missingPeriodExpenseCandidates(
                snapshot = snapshot,
                budgetId = budgetId,
                period = period,
            )
        }
    }

    private fun computeSavingsOverview(snapshot: LedgerSnapshot): SavingsOverview {
        val names = budgetNamesById(snapshot)
        val deletedBudgetIds = snapshot.budgets
            .asSequence()
            .filter { it.status == BudgetStatus.DELETED }
            .map { it.id }
            .toSet()

        fun optionFor(pool: Pool): FundPoolOption {
            val balance = LedgerCalculator.poolBalance(poolId = pool.id, postings = snapshot.postings)
            val name = when (pool.kind) {
                PoolKind.SAVINGS -> "储蓄"
                PoolKind.UNALLOCATED -> "未分配资金"
                PoolKind.BUDGET -> pool.budgetId?.let { names[it] } ?: "预算"
            }
            return FundPoolOption(
                id = pool.id,
                kind = pool.kind,
                name = name,
                balance = balance,
            )
        }

        val savingsPool = snapshot.pools.firstOrNull { it.kind == PoolKind.SAVINGS }
        val unallocatedPool = snapshot.pools.firstOrNull { it.kind == PoolKind.UNALLOCATED }
        val savings = savingsPool?.let { optionFor(it) }
            ?: FundPoolOption(id = LedgerPoolIds.SAVINGS, kind = PoolKind.SAVINGS, name = "储蓄", balance = Money.ZERO)
        val unallocated = unallocatedPool?.let { optionFor(it) }
            ?: FundPoolOption(id = LedgerPoolIds.UNALLOCATED, kind = PoolKind.UNALLOCATED, name = "未分配资金", balance = Money.ZERO)

        val sources = ArrayList<FundPoolOption>()
        val destinations = ArrayList<FundPoolOption>()
        val poolNames = LinkedHashMap<String, String>()
        for (pool in snapshot.pools) {
            val opt = optionFor(pool)
            poolNames[pool.id] = opt.name
            if (pool.kind == PoolKind.BUDGET && pool.budgetId != null && pool.budgetId in deletedBudgetIds) {
                continue
            }
            destinations.add(opt)
            if (opt.isPositive) {
                sources.add(opt)
            }
        }
        val comparator = compareBy<FundPoolOption> { it.kind.wireName }
            .thenBy { it.name }
            .thenBy { it.id }
        sources.sortWith(comparator)
        destinations.sortWith(comparator)

        val recoveries = ArrayList<RecoveryOptions>()
        for (transaction in snapshot.transactions) {
            if (!transaction.isLive || transaction.type != TransactionType.EXPENSE) continue
            val gaps = ProvenanceResolver.unresolvedGaps(
                snapshot = snapshot,
                originalExpenseId = transaction.id,
            )
            for (gap in gaps) {
                val invalidSource = ProvenanceResolver.invalidSourceLotIds(
                    snapshot = snapshot,
                    originalExpenseId = transaction.id,
                    targetPoolId = gap.poolId,
                    deficitId = gap.deficitId,
                )
                val candidates = ProvenanceResolver.sameSourceCandidates(
                    snapshot = snapshot,
                    originalExpenseId = transaction.id,
                    targetPoolId = gap.poolId,
                    deficitId = gap.deficitId,
                )
                val alternatives = ProvenanceResolver.relatedAlternativeSources(
                    snapshot = snapshot,
                    invalidSourceLotIds = invalidSource,
                    targetPoolId = gap.poolId,
                    excludingLotIds = candidates.map { it.lotId },
                )
                recoveries.add(
                    RecoveryOptions(
                        originalExpenseId = transaction.id,
                        expenseAmount = transaction.amount,
                        expenseDate = transaction.accountingDate,
                        targetPoolId = gap.poolId,
                        targetPoolName = poolNames[gap.poolId] ?: "预算",
                        deficitId = gap.deficitId,
                        invalidSourceLotIds = invalidSource,
                        unresolvedGap = gap.unresolved,
                        candidates = candidates,
                        alternativeSources = alternatives,
                    ),
                )
            }
        }
        recoveries.sortBy { it.key }

        val fundFlows = computeFundFlows(snapshot = snapshot, poolNames = poolNames)

        return SavingsOverview(
            revision = snapshot.revision,
            savings = savings,
            unallocated = unallocated,
            transferSources = sources,
            transferDestinations = destinations,
            poolNames = poolNames,
            recoveryOptions = recoveries,
            fundFlows = fundFlows,
        )
    }

    private fun computeFundFlows(
        snapshot: LedgerSnapshot,
        poolNames: Map<String, String>,
    ): List<FundFlowRow> {
        val grouped = LinkedHashMap<String, MutableList<com.abacus.core.domain.Posting>>()
        for (posting in snapshot.postings) {
            grouped.getOrPut(posting.operationId) { mutableListOf() }.add(posting)
        }
        val rows = ArrayList<FundFlowRow>()
        for ((operationId, opPostings) in grouped) {
            val kind = snapshot.operationKinds[operationId] ?: continue
            when (kind) {
                LedgerCommandKind.TRANSFER,
                LedgerCommandKind.ARCHIVE_BUDGET,
                LedgerCommandKind.EXTEND_BUDGET,
                LedgerCommandKind.DELETE_BUDGET,
                LedgerCommandKind.RESTORE_BUDGET,
                -> {
                    val source = opPostings.firstOrNull { it.delta.isNegative }
                    val dest = opPostings.firstOrNull { it.delta.isPositive }
                    if (source != null && dest != null) {
                        rows.add(
                            FundFlowRow(
                                id = "flow-$operationId",
                                operationId = operationId,
                                kind = kind,
                                effectiveDate = dest.effectiveDate,
                                sourceLabel = poolNames[source.poolId] ?: "资金池",
                                destinationLabel = poolNames[dest.poolId] ?: "资金池",
                                amount = dest.delta,
                            ),
                        )
                    }
                }
                LedgerCommandKind.RECORD_INCOME -> {
                    for (posting in opPostings) {
                        if (!posting.delta.isPositive) continue
                        if (posting.poolId != LedgerPoolIds.SAVINGS && posting.poolId != LedgerPoolIds.UNALLOCATED) {
                            continue
                        }
                        rows.add(
                            FundFlowRow(
                                id = "flow-$operationId-${posting.id}",
                                operationId = operationId,
                                kind = kind,
                                effectiveDate = posting.effectiveDate,
                                sourceLabel = "收入分配",
                                destinationLabel = poolNames[posting.poolId] ?: "资金池",
                                amount = posting.delta,
                            ),
                        )
                    }
                }
                LedgerCommandKind.RECOVER -> {
                    val netByPool = LinkedHashMap<String, Money>()
                    var latestDate = opPostings.first().effectiveDate
                    for (posting in opPostings) {
                        netByPool[posting.poolId] = (netByPool[posting.poolId] ?: Money.ZERO).plusExact(posting.delta)
                        if (posting.effectiveDate > latestDate) latestDate = posting.effectiveDate
                    }
                    val destEntry = netByPool.entries.firstOrNull { it.value.isPositive }
                    val sourceEntries = netByPool.entries.filter { it.value.isNegative }
                    if (destEntry != null) {
                        val sourceLabel = if (sourceEntries.isEmpty()) {
                            "来源追回"
                        } else {
                            sourceEntries.joinToString("、") { poolNames[it.key] ?: "资金池" }
                        }
                        rows.add(
                            FundFlowRow(
                                id = "flow-$operationId",
                                operationId = operationId,
                                kind = kind,
                                effectiveDate = latestDate,
                                sourceLabel = sourceLabel,
                                destinationLabel = poolNames[destEntry.key] ?: "预算",
                                amount = destEntry.value,
                            ),
                        )
                    }
                }
                else -> Unit
            }
        }
        return rows.asReversed()
    }

    private fun budgetNamesById(snapshot: LedgerSnapshot): Map<String, String> {
        val result = HashMap<String, String>()
        for (budget in snapshot.budgets) {
            result.putIfAbsent(budget.id, budget.name)
        }
        return result
    }

    private fun computeLedgerEntries(snapshot: LedgerSnapshot): List<LedgerEntryRow> {
        val names = budgetNames(snapshot)
        val refunded = cumulativeRefunds(snapshot)
        return snapshot.transactions
            .filter { it.isLive }
            .sortedWith(
                compareByDescending<Transaction> { it.occurredAt }
                    .thenByDescending { it.id },
            )
            .map { transaction ->
                val refundedAmount = refunded[transaction.id] ?: Money.ZERO
                val refundable = refundableAmount(transaction = transaction, refunded = refundedAmount)
                LedgerEntryRow(
                    id = transaction.id,
                    type = transaction.type,
                    amount = transaction.amount,
                    accountingDate = transaction.accountingDate,
                    occurredAt = transaction.occurredAt,
                    categoryName = transaction.category.displayName,
                    budgetNames = names[transaction.id].orEmpty(),
                    note = transaction.note,
                    originalExpenseId = transaction.originalExpenseId,
                    refundedAmount = refundedAmount,
                    refundableAmount = refundable,
                )
            }
    }

    private fun computeBudgetProgress(
        snapshot: LedgerSnapshot,
        today: LedgerDate,
    ): List<BudgetProgress> {
        val refundCredits = refundCreditsByPool(snapshot)
        val editedFunding = snapshot.movements.filter {
            it.kind == LotMovementKind.ISSUE &&
                snapshot.operationKinds[it.operationId] == LedgerCommandKind.EDIT_TRANSACTION
        }
        val fundingKinds = setOf(
            LedgerCommandKind.CREATE_BUDGET,
            LedgerCommandKind.ADJUST_BUDGET,
            LedgerCommandKind.RECORD_INCOME,
            LedgerCommandKind.TRANSFER,
        )
        val allPostingsTyped = snapshot.postings.isNotEmpty() &&
            snapshot.postings.all { it.operationId in snapshot.operationKinds }
        val progress = snapshot.budgets
            .filter { it.status != BudgetStatus.DELETED }
            .map { budget ->
                val poolPostings = snapshot.postings.filter { it.poolId == budget.poolId }
                val remaining = Money.sum(poolPostings.map { it.delta })
                val positiveFunding = Money.sum(
                    poolPostings
                        .asSequence()
                        .filter { posting ->
                            if (!posting.delta.isPositive || posting.settlementId != null) {
                                return@filter false
                            }
                            val kind = snapshot.operationKinds[posting.operationId] ?: return@filter true
                            kind in fundingKinds
                        }
                        .map { it.delta }
                        .asIterable(),
                )
                val refundCredit = if (allPostingsTyped) Money.ZERO else (refundCredits[budget.poolId] ?: Money.ZERO)
                val editedIssuance = Money.sum(
                    editedFunding
                        .asSequence()
                        .filter { it.poolId == budget.poolId }
                        .map { it.amount }
                        .asIterable(),
                )
                val issued = positiveFunding.plusExact(editedIssuance).minusExact(refundCredit)
                if (issued.isNegative) {
                    throw LedgerInvariantViolation.RefundRestorationExceedsDeduction(
                        budgetId = budget.id,
                        restored = refundCredit,
                        deducted = positiveFunding,
                    )
                }
                val overdraft = LedgerCalculator.overdraftAmount(remaining)
                val status = BudgetStatus.resolve(today = today, start = budget.startDate, end = budget.endDate)
                val settlement = SettlementResolver.settlement(
                    snapshot = snapshot,
                    budgetId = budget.id,
                    generation = budget.lifecycleGeneration,
                )
                val carriedAmount = settlement?.let {
                    SettlementResolver.netCarriedAmount(snapshot, it)
                } ?: Money.ZERO
                BudgetProgress(
                    budgetId = budget.id,
                    name = budget.name,
                    remaining = remaining,
                    issued = issued,
                    overdraft = overdraft,
                    startDate = budget.startDate,
                    endDate = budget.endDate,
                    status = status,
                    lifecycleGeneration = budget.lifecycleGeneration,
                    carriedAmount = carriedAmount,
                )
            }

        return progress.sortedWith(
            compareByDescending<BudgetProgress> { it.isActive }
                .thenBy { it.startDate }
                .thenBy { it.budgetId },
        )
    }

    private fun recentTransactions(snapshot: LedgerSnapshot, limit: Int): List<RecentTransaction> {
        val names = budgetNames(snapshot)
        return snapshot.transactions
            .asSequence()
            .filter { it.isLive }
            .sortedWith(
                compareByDescending<Transaction> { it.occurredAt }
                    .thenByDescending { it.id },
            )
            .take(limit)
            .map { transaction ->
                RecentTransaction(
                    id = transaction.id,
                    type = transaction.type,
                    amount = transaction.amount,
                    accountingDate = transaction.accountingDate,
                    categoryName = transaction.category.displayName,
                    budgetNames = names[transaction.id].orEmpty(),
                    note = transaction.note,
                )
            }
            .toList()
    }

    private fun budgetNames(snapshot: LedgerSnapshot): Map<String, List<String>> {
        val nameById = HashMap<String, String>()
        for (budget in snapshot.budgets) {
            nameById.putIfAbsent(budget.id, budget.name)
        }
        val result = HashMap<String, MutableList<String>>()
        for (link in snapshot.expenseBudgetLinks) {
            val name = nameById[link.budgetId] ?: continue
            result.getOrPut(link.expenseId) { mutableListOf() }.add(name)
        }
        return result.mapValues { (_, list) -> list.sorted() }
    }

    private fun cumulativeRefunds(snapshot: LedgerSnapshot): Map<String, Money> {
        val result = HashMap<String, Money>()
        for (transaction in snapshot.transactions) {
            if (!transaction.isLive || transaction.type != TransactionType.REFUND) continue
            val originalId = transaction.originalExpenseId ?: continue
            val current = result[originalId] ?: Money.ZERO
            result[originalId] = current.plusExact(transaction.amount)
        }
        return result
    }

    private fun refundableAmount(
        transaction: Transaction,
        refunded: Money,
    ): Money {
        if (transaction.type != TransactionType.EXPENSE) return Money.ZERO
        if (refunded > transaction.amount) {
            throw LedgerInvariantViolation.RefundExceedsOriginal(
                refunded = refunded,
                original = transaction.amount,
            )
        }
        return transaction.amount.minusExact(refunded)
    }

    private fun refundCreditsByPool(snapshot: LedgerSnapshot): Map<String, Money> {
        val budgetPoolById = HashMap<String, String>()
        for (budget in snapshot.budgets) {
            budgetPoolById[budget.id] = budget.poolId
        }
        val linksByExpense = HashMap<String, MutableList<ExpenseBudgetLink>>()
        for (link in snapshot.expenseBudgetLinks) {
            linksByExpense.getOrPut(link.expenseId) { mutableListOf() }.add(link)
        }
        val credits = HashMap<String, Money>()
        for (transaction in snapshot.transactions) {
            if (!transaction.isLive || transaction.type != TransactionType.REFUND) continue
            val originalId = transaction.originalExpenseId ?: continue
            for (link in linksByExpense[originalId].orEmpty()) {
                val poolId = budgetPoolById[link.budgetId] ?: continue
                val current = credits[poolId] ?: Money.ZERO
                credits[poolId] = current.plusExact(transaction.amount)
            }
        }
        return credits
    }

    private fun savingsBalance(snapshot: LedgerSnapshot): Money {
        val savings = snapshot.pools.firstOrNull { it.kind == PoolKind.SAVINGS } ?: return Money.ZERO
        return LedgerCalculator.poolBalance(poolId = savings.id, postings = snapshot.postings)
    }

    private fun dayRange(date: LedgerDate): LedgerDateRange = LedgerDateRange(start = date, end = date)
}
