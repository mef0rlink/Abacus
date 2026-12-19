package com.abacus.data.storage

import com.abacus.core.application.BackupSummary
import com.abacus.core.application.SecurityServiceException
import com.abacus.core.domain.BudgetStatus
import com.abacus.core.domain.LedgerInvariants
import com.abacus.core.domain.Money
import com.abacus.core.domain.ProvenanceResolver
import com.abacus.core.domain.SettlementResolver
import com.abacus.core.domain.TransactionType
import java.io.File
import java.io.FileInputStream
import java.security.MessageDigest
import java.time.Instant
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

object LedgerValidation {
    fun validate(
        database: SqlCipherDatabase,
        now: Instant = Instant.now(),
    ): BackupSummary {
        return database.readConsistent {
            val version = userVersion
            if (version != LedgerSchema.CURRENT_VERSION) {
                throw SecurityServiceException(SecurityServiceException.Reason.UNSUPPORTED_SCHEMA)
            }
            val migrations = queryStrings("SELECT identifier FROM grdb_migrations").toSet()
            if (migrations != LedgerSchema.Migration.ALL) {
                throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
            }
            val integrity = queryStrings("PRAGMA integrity_check")
            if (integrity != listOf("ok")) {
                throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
            }
            val fkFailures = query("PRAGMA foreign_key_check") { cursor -> cursor.moveToFirst() }
            if (fkFailures) {
                throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
            }
            val cipherIntegrity = queryStrings("PRAGMA cipher_integrity_check")
            if (cipherIntegrity.isNotEmpty()) {
                throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
            }
            val metaVersion = queryScalarInt("SELECT schema_version FROM ledger_meta WHERE id = 1")
            if (metaVersion != version) {
                throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
            }

            val snapshot = SqlCipherLedgerStore.fetchSnapshot(this)
            try {
                LedgerInvariants.validatePools(snapshot.pools)
                LedgerInvariants.validateDerivedBalances(
                    pools = snapshot.pools,
                    postings = snapshot.postings,
                    lots = snapshot.lots,
                    movements = snapshot.movements,
                )
                LedgerInvariants.validatePoolLotConsistency(
                    pools = snapshot.pools,
                    postings = snapshot.postings,
                    lots = snapshot.lots,
                    movements = snapshot.movements,
                )
                ProvenanceResolver.descendantLotIds(
                    snapshot = snapshot,
                    fromRoots = snapshot.lots.map { it.id },
                )
                for (settlement in snapshot.settlements) {
                    SettlementResolver.netCarriedAmount(snapshot = snapshot, settlement = settlement)
                }
                for (transaction in snapshot.transactions) {
                    if (!transaction.isLive) continue
                    LedgerInvariants.validateTransactionAmount(transaction.amount)
                    if (transaction.type == TransactionType.INCOME) {
                        LedgerInvariants.validateAllocations(
                            income = transaction.amount,
                            allocations = snapshot.incomeAllocations.filter { it.incomeId == transaction.id },
                            pools = snapshot.pools,
                        )
                    }
                    if (transaction.type == TransactionType.REFUND) {
                        val original = snapshot.transactions.firstOrNull {
                            it.id == transaction.originalExpenseId
                        } ?: throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
                        if (!original.isLive || original.type != TransactionType.EXPENSE) {
                            throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
                        }
                        val total = Money.sum(
                            snapshot.transactions
                                .filter {
                                    it.isLive &&
                                        it.type == TransactionType.REFUND &&
                                        it.originalExpenseId == original.id
                                }
                                .map { it.amount },
                        )
                        LedgerInvariants.validateCumulativeRefund(refunded = total, original = original.amount)
                    }
                }
            } catch (e: SecurityServiceException) {
                throw e
            } catch (t: Throwable) {
                throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED, cause = t)
            }

            BackupSummary(
                createdAt = now,
                schemaVersion = version,
                transactionCount = snapshot.transactions.count { it.isLive },
                budgetCount = snapshot.budgets.count { it.status != BudgetStatus.DELETED },
                categoryCount = snapshot.categories.count { it.deletedAt == null },
                revision = snapshot.revision.value,
            )
        }
    }

    fun schemaDigest(database: SqlCipherDatabase): ByteArray {
        val statements = database.rawSchemaStatements()
        // Swift JSONEncoder escapes "/" as "\/" in JSON string literals.
        val encoded = Json.encodeToString(statements).replace("/", "\\/")
        return MessageDigest.getInstance("SHA-256").digest(encoded.toByteArray(Charsets.UTF_8))
    }

    fun fileDigest(file: File): ByteArray {
        val digest = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(1024 * 1024)
        FileInputStream(file).use { input ->
            while (true) {
                val read = input.read(buffer)
                if (read <= 0) break
                digest.update(buffer, 0, read)
            }
        }
        return digest.digest()
    }
}
