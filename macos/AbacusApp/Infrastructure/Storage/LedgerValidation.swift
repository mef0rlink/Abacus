import AbacusCore
import CryptoKit
import Foundation
import GRDB

public enum LedgerValidation {
    public static func validate(_ database: SQLCipherDatabase, now: Date = Date()) throws -> BackupSummary {
        try database.read { db in
            let version = try Int.fetchOne(db, sql: "PRAGMA user_version") ?? 0
            guard version == LedgerSchema.currentVersion else { throw SecurityServiceError.unsupportedSchema(version) }
            let migrations = try Set(String.fetchAll(db, sql: "SELECT identifier FROM grdb_migrations"))
            guard migrations == Set([LedgerSchema.Migration.coreLedger, LedgerSchema.Migration.provenanceBackfill,
                                     LedgerSchema.Migration.budgetSettlements,
                                     LedgerSchema.Migration.recurringTemplates]) else { throw SecurityServiceError.validationFailed }
            guard try String.fetchAll(db, sql: "PRAGMA integrity_check") == ["ok"],
                  try Row.fetchAll(db, sql: "PRAGMA foreign_key_check").isEmpty,
                  try String.fetchAll(db, sql: "PRAGMA cipher_integrity_check").isEmpty,
                  try Int.fetchOne(db, sql: "SELECT schema_version FROM ledger_meta WHERE id = 1") == version
            else { throw SecurityServiceError.validationFailed }
            let snapshot = try GRDBLedgerStore.snapshot(in: db)
            try LedgerInvariants.validatePools(snapshot.pools)
            try LedgerInvariants.validateDerivedBalances(pools: snapshot.pools, postings: snapshot.postings,
                                                        lots: snapshot.lots, movements: snapshot.movements)
            try LedgerInvariants.validatePoolLotConsistency(pools: snapshot.pools, postings: snapshot.postings,
                                                           lots: snapshot.lots, movements: snapshot.movements)
            _ = try ProvenanceResolver.descendantLotIDs(snapshot: snapshot, from: snapshot.lots.map(\.id))
            for settlement in snapshot.settlements {
                _ = try SettlementResolver.netCarriedAmount(snapshot: snapshot, settlement: settlement)
            }
            for transaction in snapshot.transactions where transaction.isLive {
                try LedgerInvariants.validateTransactionAmount(transaction.amount)
                if transaction.type == .income {
                    try LedgerInvariants.validateAllocations(income: transaction.amount,
                        allocations: snapshot.incomeAllocations.filter { $0.incomeID == transaction.id }, pools: snapshot.pools)
                }
                if transaction.type == .refund {
                    guard let original = snapshot.transactions.first(where: { $0.id == transaction.originalExpenseID }),
                          original.isLive, original.type == .expense else { throw SecurityServiceError.validationFailed }
                    let total = try Money.sum(snapshot.transactions.filter {
                        $0.isLive && $0.type == .refund && $0.originalExpenseID == original.id
                    }.map(\.amount))
                    try LedgerInvariants.validateCumulativeRefund(refunded: total, original: original.amount)
                }
            }
            return BackupSummary(createdAt: now, schemaVersion: version,
                transactionCount: snapshot.transactions.filter(\.isLive).count,
                budgetCount: snapshot.budgets.filter { $0.status != .deleted }.count,
                categoryCount: snapshot.categories.filter { $0.deletedAt == nil }.count, revision: snapshot.revision.value)
        }
    }

    public static func schemaDigest(_ database: SQLCipherDatabase) throws -> Data {
        Data(SHA256.hash(data: try JSONEncoder().encode(database.schemaStatements())))
    }

    static func fileDigest(_ url: URL) throws -> Data {
        let input = try FileHandle(forReadingFrom: url)
        defer { try? input.close() }
        var hasher = SHA256()
        while let chunk = try input.read(upToCount: 1024 * 1024), !chunk.isEmpty { hasher.update(data: chunk) }
        return Data(hasher.finalize())
    }
}
