package com.abacus.data

import com.abacus.core.application.FixedLedgerClock
import com.abacus.core.application.LedgerAccessGate
import com.abacus.core.application.LedgerCoordinator
import com.abacus.core.domain.AdjustBudgetCommand
import com.abacus.core.domain.CategorySnapshot
import com.abacus.core.domain.CreateBudgetCommand
import com.abacus.core.domain.CreateCategoryCommand
import com.abacus.core.domain.DeleteCategoryCommand
import com.abacus.core.domain.ExpenseCommand
import com.abacus.core.domain.IncomeAllocationTarget
import com.abacus.core.domain.IncomeCommand
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerDateRange
import com.abacus.core.domain.LedgerTimeZone
import com.abacus.core.domain.Money
import com.abacus.core.domain.RefundCommand
import com.abacus.core.domain.RenameCategoryCommand
import com.abacus.core.domain.TransferCommand
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.crypto.wipe
import com.abacus.data.storage.SqlCipherDatabase
import com.abacus.data.storage.SqlCipherLedgerStore
import java.io.Closeable
import java.io.File
import java.time.Instant
import java.time.ZonedDateTime
import java.util.UUID
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.runBlocking

internal object P2 {
    fun date(year: Int, month: Int, day: Int): LedgerDate = LedgerDate(year, month, day)

    fun instant(on: LedgerDate, hour: Int = 12, minute: Int = 0): Instant =
        ZonedDateTime.of(on.year, on.month, on.day, hour, minute, 0, 0, LedgerTimeZone.ID).toInstant()

    fun dayRange(on: LedgerDate): LedgerDateRange = LedgerDateRange(start = on, end = on)

    fun range(start: LedgerDate, end: LedgerDate): LedgerDateRange = LedgerDateRange(start = start, end = end)

    fun createBudget(
        id: String,
        name: String,
        cents: Long,
        start: LedgerDate,
        end: LedgerDate,
        on: LedgerDate,
    ): LedgerCommand = LedgerCommand.CreateBudget(
        CreateBudgetCommand(
            id = id,
            name = name,
            amount = Money(cents),
            startDate = start,
            endDate = end,
            occurredAt = instant(on),
            recordedAt = instant(on),
        ),
    )

    fun adjustBudget(
        id: String,
        budgetId: String,
        on: LedgerDate,
        newName: String? = null,
        newEndDate: LedgerDate? = null,
        amountDelta: Long = 0L,
        note: String? = null,
    ): LedgerCommand = LedgerCommand.AdjustBudget(
        AdjustBudgetCommand(
            id = id,
            budgetId = budgetId,
            newName = newName,
            newEndDate = newEndDate,
            amountDelta = Money(amountDelta),
            occurredAt = instant(on),
            recordedAt = instant(on),
            note = note,
        ),
    )

    fun createCategory(
        id: String,
        name: String,
        icon: String? = null,
        on: LedgerDate,
    ): LedgerCommand = LedgerCommand.CreateCategory(
        CreateCategoryCommand(
            id = id,
            name = name,
            icon = icon,
            occurredAt = instant(on),
            recordedAt = instant(on),
        ),
    )

    fun renameCategory(
        id: String,
        categoryId: String,
        newName: String,
        on: LedgerDate,
    ): LedgerCommand = LedgerCommand.RenameCategory(
        RenameCategoryCommand(
            id = id,
            categoryId = categoryId,
            newName = newName,
            occurredAt = instant(on),
            recordedAt = instant(on),
        ),
    )

    fun deleteCategory(
        id: String,
        categoryId: String,
        on: LedgerDate,
    ): LedgerCommand = LedgerCommand.DeleteCategory(
        DeleteCategoryCommand(
            id = id,
            categoryId = categoryId,
            occurredAt = instant(on),
            recordedAt = instant(on),
        ),
    )

    fun expense(
        id: String,
        cents: Long,
        on: LedgerDate,
        budgetIds: List<String> = emptyList(),
        category: CategorySnapshot = CategorySnapshot.UNCATEGORIZED,
        note: String? = null,
    ): LedgerCommand = LedgerCommand.RecordExpense(
        ExpenseCommand(
            id = id,
            amount = Money(cents),
            occurredAt = instant(on),
            recordedAt = instant(on),
            category = category,
            budgetIds = budgetIds,
            note = note,
        ),
    )

    fun income(
        id: String,
        cents: Long,
        on: LedgerDate,
        allocations: List<Pair<String, Long>>,
        category: CategorySnapshot = CategorySnapshot.UNCATEGORIZED,
        note: String? = null,
    ): LedgerCommand = LedgerCommand.RecordIncome(
        IncomeCommand(
            id = id,
            amount = Money(cents),
            occurredAt = instant(on),
            recordedAt = instant(on),
            category = category,
            allocations = allocations.map { (poolId, sliceCents) ->
                IncomeAllocationTarget(poolId = poolId, amount = Money(sliceCents))
            },
            note = note,
        ),
    )

    fun refund(
        id: String,
        cents: Long,
        on: LedgerDate,
        originalExpenseId: String,
        category: CategorySnapshot = CategorySnapshot.UNCATEGORIZED,
        note: String? = null,
    ): LedgerCommand = LedgerCommand.RecordRefund(
        RefundCommand(
            id = id,
            amount = Money(cents),
            occurredAt = instant(on),
            recordedAt = instant(on),
            originalExpenseId = originalExpenseId,
            category = category,
            note = note,
        ),
    )

    fun transfer(
        id: String,
        cents: Long,
        on: LedgerDate,
        from: String,
        to: String,
        note: String? = null,
    ): LedgerCommand = LedgerCommand.Transfer(
        TransferCommand(
            id = id,
            amount = Money(cents),
            occurredAt = instant(on),
            recordedAt = instant(on),
            sourcePoolId = from,
            destinationPoolId = to,
            note = note,
        ),
    )
}

internal class P2Harness private constructor(
    val directory: File,
    val dbFile: File,
    private val passphrase: ByteArray,
    val store: SqlCipherLedgerStore,
    val access: LedgerAccessGate,
    val coordinator: LedgerCoordinator,
) : Closeable {

    val database: SqlCipherDatabase
        get() = store.database

    fun reopenDatabase(passphraseOverride: ByteArray? = null): SqlCipherDatabase =
        SqlCipherDatabase.open(
            file = dbFile,
            passphrase = passphraseOverride ?: passphrase,
            create = false,
            enableWal = true,
        )

    fun tableNames(): Set<String> =
        database.query("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'") { cursor ->
            val names = LinkedHashSet<String>()
            while (cursor.moveToNext()) {
                names += cursor.getString(0)
            }
            names
        }

    fun indexNames(): Set<String> =
        database.query("SELECT name FROM sqlite_master WHERE type = 'index' AND name NOT LIKE 'sqlite_%'") { cursor ->
            val names = LinkedHashSet<String>()
            while (cursor.moveToNext()) {
                names += cursor.getString(0)
            }
            names
        }

    fun columns(table: String): Set<String> =
        database.query("PRAGMA table_info($table)") { cursor ->
            val cols = LinkedHashSet<String>()
            val idx = cursor.getColumnIndexOrThrow("name")
            while (cursor.moveToNext()) {
                cols += cursor.getString(idx)
            }
            cols
        }

    fun scalarInt(sql: String): Int =
        database.query(sql) { cursor ->
            require(cursor.moveToFirst()) { "Query returned no rows: $sql" }
            cursor.getInt(0)
        }

    override fun close() {
        runCatching { store.close() }
        passphrase.wipe()
    }

    companion object {
        fun withHarness(
            name: String,
            locked: Boolean = false,
            block: suspend (P2Harness) -> Unit,
        ) {
            P0TestSupport.withTempDir { dir ->
                val dbFile = File(dir, "$name.db")
                val dek = ByteArray(32) { idx -> (idx + 71).toByte() }
                val passphrase = hexPassphrase(dek)
                dek.wipe()
                val store = SqlCipherLedgerStore.open(dbFile, passphrase, create = true, enableWal = true)
                val access = LedgerAccessGate(locked = locked)
                val opCounter = AtomicInteger(0)
                val coordinator = LedgerCoordinator(
                    store = store,
                    access = access,
                    clock = FixedLedgerClock(P2.instant(P2.date(2026, 9, 22))),
                    idGenerator = { "${opCounter.incrementAndGet()}-${UUID.randomUUID().toString().take(8)}" },
                )
                val harness = P2Harness(
                    directory = dir,
                    dbFile = dbFile,
                    passphrase = passphrase,
                    store = store,
                    access = access,
                    coordinator = coordinator,
                )
                try {
                    runBlocking {
                        block(harness)
                    }
                } finally {
                    harness.close()
                }
            }
        }
    }
}
