package com.abacus.data.storage

import com.abacus.core.application.LedgerAccessGate
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.domain.LedgerSnapshot
import java.io.File
import java.time.ZoneId
import java.time.format.DateTimeFormatter

object CsvExportService {
    private val UTF8_BOM: ByteArray = byteArrayOf(0xEF.toByte(), 0xBB.toByte(), 0xBF.toByte())
    private val SHANGHAI_ZONE: ZoneId = ZoneId.of("Asia/Shanghai")
    private val RFC3339_SHANGHAI: DateTimeFormatter = DateTimeFormatter.ISO_OFFSET_DATE_TIME
    private const val HEADER =
        "id,type,date,time with offset,amount,category snapshot,budget names,note,originalExpenseID"

    fun export(
        database: SqlCipherDatabase,
        access: LedgerAccessGate,
        destination: File,
    ) {
        val bytes = exportToBytes(database = database, access = access)
        DurableFile.writeAtomic(bytes = bytes, destination = destination)
    }

    fun exportToBytes(
        database: SqlCipherDatabase,
        access: LedgerAccessGate,
    ): ByteArray {
        val permit = access.beginMaintenance()
        return try {
            val snapshot = try {
                database.readConsistent {
                    SqlCipherLedgerStore.fetchSnapshot(this)
                }
            } catch (e: IllegalStateException) {
                if (e.message?.contains("closed", ignoreCase = true) == true) {
                    throw LedgerCoordinatorError.DatabaseLocked
                }
                throw e
            }
            encode(snapshot)
        } finally {
            permit.release()
        }
    }

    fun encode(snapshot: LedgerSnapshot): ByteArray {
        val budgetNames = snapshot.budgets.associate { it.id to it.name }
        val rows = ArrayList<String>(snapshot.transactions.size + 1)
        rows.add(HEADER)

        val liveTransactions = snapshot.transactions
            .filter { it.isLive }
            .sortedWith(compareBy({ it.occurredAt }, { it.id }))

        for (tx in liveTransactions) {
            val linkedBudgets = snapshot.expenseBudgetLinks
                .filter { it.expenseId == tx.id }
                .sortedBy { it.budgetId }
                .mapNotNull { budgetNames[it.budgetId] }
                .joinToString("; ")
            val cents = tx.amount.cents
            val amountText = "${cents / 100}.%02d".format(cents % 100)
            val timeWithOffset = RFC3339_SHANGHAI.format(tx.occurredAt.atZone(SHANGHAI_ZONE))
            val columns = listOf(
                tx.id,
                tx.type.wireName,
                tx.accountingDate.iso8601,
                timeWithOffset,
                amountText,
                tx.category.displayName,
                linkedBudgets,
                tx.note.orEmpty(),
                tx.originalExpenseId.orEmpty(),
            )
            rows.add(columns.joinToString(separator = ",") { field(it) })
        }

        val payloadBytes = (rows.joinToString(separator = "\r\n") + "\r\n").toByteArray(Charsets.UTF_8)
        return ByteArray(UTF8_BOM.size + payloadBytes.size).also { out ->
            System.arraycopy(UTF8_BOM, 0, out, 0, UTF8_BOM.size)
            System.arraycopy(payloadBytes, 0, out, UTF8_BOM.size, payloadBytes.size)
        }
    }

    fun field(value: String): String {
        val trimmedLeading = value.dropWhile { it.isWhitespace() }
        val firstNonWhitespace = trimmedLeading.firstOrNull()
        val needsGuard = value.startsWith('\t') ||
            value.startsWith('\r') ||
            firstNonWhitespace in FORMULA_TRIGGERS
        val safe = if (needsGuard) "'$value" else value
        return "\"${safe.replace("\"", "\"\"")}\""
    }

    private val FORMULA_TRIGGERS: Set<Char> = setOf('=', '+', '-', '@')
}
