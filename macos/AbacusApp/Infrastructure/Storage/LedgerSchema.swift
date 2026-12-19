import Foundation
import GRDB

/// The P2 core ledger schema and its migrations.
///
/// Design rules enforced here (architecture §4/§5/§6/§8):
/// * the complete core table set is created **once**, including the tables whose
///   write paths only arrive in P4 (`fund_lots`, `lot_movements`,
///   `budget_settlements`) so the migration can be finished now;
/// * **no table stores a writable balance**: `pools` has no balance column and
///   `fund_lots` has no `remaining` column; balances are `SUM(postings.delta)`;
/// * `ledger_meta` is a strict single row (`CHECK (id = 1)`);
/// * every ledger write shares one transaction and bumps `ledger_meta.revision`;
/// * migrations are re-entrant and compatible with a P0-created encrypted file
///   (the P0 probe only created `ledger_meta` + `p0_probe`, so `ledger_meta` is
///   created with `IF NOT EXISTS` and its row is upserted).
public enum LedgerSchema {
    /// Bumped whenever the core schema changes. Stored in `ledger_meta` and
    /// `PRAGMA user_version`.
    public static let currentVersion = 5
    /// The version produced by the `v2_core_ledger` migration alone. It is a fixed
    /// constant (never `currentVersion`): a v2 database must never be stamped with a
    /// later version by the older migration, otherwise a failed P4 backfill could
    /// leave it claiming to be fully migrated.
    public static let coreVersion = 2
    /// The version produced by the `v3_provenance_backfill` migration alone.
    public static let provenanceVersion = 3
    public static let settlementVersion = 4

    public static let savingsPoolID = "pool-savings"
    public static let unallocatedPoolID = "pool-unallocated"

    /// Migration identifiers are immutable: never rename or reorder them.
    public enum Migration {
        public static let coreLedger = "v2_core_ledger"
        /// P4: rebuild provenance for P0–P3 ledgers that only have postings.
        public static let provenanceBackfill = "v3_provenance_backfill"
        /// P5: persist each generation's net carryover and effective date.
        public static let budgetSettlements = "v4_budget_settlements"
        /// P7: optional recurring template data; no ledger or fund columns change.
        public static let recurringTemplates = "v5_recurring_templates"
    }

    /// A migrator with the P2 core migration registered. Re-running it is a no-op.
    public static func migrator() -> DatabaseMigrator {
        var migrator = DatabaseMigrator()
        migrator.registerMigration(Migration.coreLedger) { db in
            try db.execute(sql: "PRAGMA foreign_keys = ON")
            for statement in coreSchemaStatements {
                try db.execute(sql: statement)
            }
            // The core migration only claims its own version. The P4 backfill
            // migration below is what promotes the file to `currentVersion`, and the
            // whole migration transaction rolls back if it fails.
            try db.execute(
                sql: "UPDATE ledger_meta SET schema_version = ? WHERE id = 1",
                arguments: [coreVersion]
            )
            try db.execute(sql: "PRAGMA user_version = \(coreVersion)")
        }
        migrator.registerMigration(Migration.provenanceBackfill) { db in
            // Runs once per database (GRDB records applied migrations). It refuses
            // rather than guesses when a legacy ledger cannot be replayed, and the
            // whole migration rolls back on any failure.
            try ProvenanceMigration.run(db)
            try db.execute(
                sql: "UPDATE ledger_meta SET schema_version = ? WHERE id = 1",
                arguments: [provenanceVersion]
            )
            try db.execute(sql: "PRAGMA user_version = \(provenanceVersion)")
        }
        migrator.registerMigration(Migration.budgetSettlements) { db in
            // P2–P4 `budget_settlements` already stored the target amount; P5 adds
            // the net carried score and the effective ledger date. The columns are
            // added in place so already-shipped rows survive, and the whole
            // migration is transactional (GRDB) so a failure leaves the P4 file
            // untouched. A v3 database promoted here never rewrites postings or
            // movements.
            let columns = try String.fetchAll(
                db,
                sql: "SELECT name FROM pragma_table_info('budget_settlements')"
            )
            if !columns.contains("carried_amount_cents") {
                try db.execute(
                    sql: "ALTER TABLE budget_settlements ADD COLUMN carried_amount_cents INTEGER NOT NULL DEFAULT 0"
                )
            }
            if !columns.contains("effective_date") {
                try db.execute(
                    sql: "ALTER TABLE budget_settlements ADD COLUMN effective_date TEXT NOT NULL DEFAULT '1970-01-01'"
                )
            }
            try db.execute(
                sql: "UPDATE ledger_meta SET schema_version = ? WHERE id = 1",
                arguments: [settlementVersion]
            )
            try db.execute(sql: "PRAGMA user_version = \(settlementVersion)")
        }
        migrator.registerMigration(Migration.recurringTemplates) { db in
            let columns = try String.fetchAll(db, sql: "SELECT name FROM pragma_table_info('recurring_rules')")
            if !columns.contains("template_json") {
                try db.execute(sql: "ALTER TABLE recurring_rules ADD COLUMN template_json TEXT")
            }
            if !columns.contains("is_enabled") {
                try db.execute(sql: "ALTER TABLE recurring_rules ADD COLUMN is_enabled INTEGER NOT NULL DEFAULT 1")
            }
            try db.execute(sql: "UPDATE ledger_meta SET schema_version = ? WHERE id = 1", arguments: [currentVersion])
            try db.execute(sql: "PRAGMA user_version = \(currentVersion)")
        }
        return migrator
    }

    /// Applies every pending migration to an already-encrypted queue.
    public static func migrate(_ dbQueue: DatabaseQueue) throws {
        let version = try dbQueue.read { try Int.fetchOne($0, sql: "PRAGMA user_version") ?? 0 }
        guard version <= currentVersion else { throw SecurityServiceError.unsupportedSchema(version) }
        try migrator().migrate(dbQueue)
    }

    /// The full ordered DDL. Every statement is idempotent (`IF NOT EXISTS`), so a
    /// partially pre-existing P0 file migrates cleanly.
    public static let coreSchemaStatements: [String] = [
        // MARK: ledger_meta (single row)
        """
        CREATE TABLE IF NOT EXISTS ledger_meta (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            revision INTEGER NOT NULL,
            schema_version INTEGER NOT NULL
        );
        """,
        """
        INSERT OR IGNORE INTO ledger_meta (id, revision, schema_version)
        VALUES (1, 0, \(coreVersion));
        """,
        "UPDATE ledger_meta SET schema_version = \(coreVersion) WHERE id = 1;",

        // MARK: categories
        """
        CREATE TABLE IF NOT EXISTS categories (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            icon TEXT,
            deleted_at REAL,
            created_at REAL,
            updated_at REAL
        );
        """,
        "CREATE INDEX IF NOT EXISTS idx_categories_deleted_at ON categories(deleted_at);",

        // MARK: operations (idempotency + audit)
        """
        CREATE TABLE IF NOT EXISTS operations (
            id TEXT PRIMARY KEY NOT NULL,
            command_fingerprint TEXT NOT NULL,
            idempotency_key TEXT NOT NULL UNIQUE,
            command_kind TEXT NOT NULL,
            audit_summary TEXT,
            before_summary TEXT,
            after_summary TEXT,
            recorded_at REAL NOT NULL,
            result_revision INTEGER NOT NULL,
            result_summary TEXT NOT NULL
        );
        """,
        "CREATE INDEX IF NOT EXISTS idx_operations_recorded_at ON operations(recorded_at);",

        // MARK: budgets
        """
        CREATE TABLE IF NOT EXISTS budgets (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            pool_id TEXT NOT NULL REFERENCES pools(id) DEFERRABLE INITIALLY DEFERRED,
            start_date TEXT NOT NULL,
            end_date TEXT NOT NULL,
            status TEXT NOT NULL CHECK (status IN ('future', 'active', 'archived', 'deleted')),
            lifecycle_generation INTEGER NOT NULL DEFAULT 1,
            deleted_at REAL,
            created_at REAL,
            updated_at REAL,
            CHECK (start_date <= end_date)
        );
        """,
        "CREATE INDEX IF NOT EXISTS idx_budgets_dates ON budgets(start_date, end_date);",
        "CREATE INDEX IF NOT EXISTS idx_budgets_status ON budgets(status);",

        // MARK: pools (no writable balance column)
        """
        CREATE TABLE IF NOT EXISTS pools (
            id TEXT PRIMARY KEY NOT NULL,
            kind TEXT NOT NULL CHECK (kind IN ('budget', 'savings', 'unallocated')),
            budget_id TEXT REFERENCES budgets(id) DEFERRABLE INITIALLY DEFERRED,
            CHECK ((kind = 'budget') = (budget_id IS NOT NULL))
        );
        """,
        """
        CREATE UNIQUE INDEX IF NOT EXISTS idx_pools_singleton_kind
        ON pools(kind) WHERE kind IN ('savings', 'unallocated');
        """,
        """
        CREATE UNIQUE INDEX IF NOT EXISTS idx_pools_budget
        ON pools(budget_id) WHERE budget_id IS NOT NULL;
        """,
        """
        INSERT OR IGNORE INTO pools (id, kind, budget_id)
        VALUES ('\(savingsPoolID)', 'savings', NULL);
        """,
        """
        INSERT OR IGNORE INTO pools (id, kind, budget_id)
        VALUES ('\(unallocatedPoolID)', 'unallocated', NULL);
        """,

        // MARK: transactions (statistical facts)
        """
        CREATE TABLE IF NOT EXISTS transactions (
            id TEXT PRIMARY KEY NOT NULL,
            type TEXT NOT NULL CHECK (type IN ('expense', 'income', 'refund')),
            amount_cents INTEGER NOT NULL CHECK (amount_cents > 0),
            occurred_at REAL NOT NULL,
            accounting_date TEXT NOT NULL,
            recorded_at REAL NOT NULL,
            category_id TEXT,
            category_name_snapshot TEXT,
            original_expense_id TEXT REFERENCES transactions(id),
            note TEXT,
            revision INTEGER NOT NULL DEFAULT 1,
            deleted_at REAL,
            CHECK ((type = 'refund') = (original_expense_id IS NOT NULL))
        );
        """,
        "CREATE INDEX IF NOT EXISTS idx_transactions_accounting_date ON transactions(accounting_date);",
        "CREATE INDEX IF NOT EXISTS idx_transactions_original_expense ON transactions(original_expense_id);",
        "CREATE INDEX IF NOT EXISTS idx_transactions_deleted_at ON transactions(deleted_at);",

        // MARK: expense <-> budget links
        """
        CREATE TABLE IF NOT EXISTS expense_budget_links (
            expense_id TEXT NOT NULL REFERENCES transactions(id),
            budget_id TEXT NOT NULL REFERENCES budgets(id),
            deducted_amount_cents INTEGER NOT NULL CHECK (deducted_amount_cents > 0),
            operation_id TEXT NOT NULL REFERENCES operations(id),
            PRIMARY KEY (expense_id, budget_id)
        );
        """,
        "CREATE INDEX IF NOT EXISTS idx_expense_budget_links_budget ON expense_budget_links(budget_id);",

        // MARK: income allocations
        """
        CREATE TABLE IF NOT EXISTS income_allocations (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            income_id TEXT NOT NULL REFERENCES transactions(id),
            target_pool TEXT NOT NULL REFERENCES pools(id),
            amount_cents INTEGER NOT NULL CHECK (amount_cents > 0)
        );
        """,
        "CREATE INDEX IF NOT EXISTS idx_income_allocations_income ON income_allocations(income_id);",

        // MARK: postings (append-only balance facts)
        """
        CREATE TABLE IF NOT EXISTS postings (
            id TEXT PRIMARY KEY NOT NULL,
            operation_id TEXT NOT NULL REFERENCES operations(id),
            pool_id TEXT NOT NULL REFERENCES pools(id),
            delta_cents INTEGER NOT NULL,
            effective_date TEXT NOT NULL,
            reverses_posting_id TEXT REFERENCES postings(id),
            settlement_id TEXT,
            created_at REAL
        );
        """,
        "CREATE INDEX IF NOT EXISTS idx_postings_pool ON postings(pool_id);",
        "CREATE INDEX IF NOT EXISTS idx_postings_effective_date ON postings(effective_date);",
        "CREATE INDEX IF NOT EXISTS idx_postings_operation ON postings(operation_id);",

        // MARK: fund_lots (no writable remaining column)
        """
        CREATE TABLE IF NOT EXISTS fund_lots (
            id TEXT PRIMARY KEY NOT NULL,
            pool_id TEXT NOT NULL REFERENCES pools(id),
            original_amount_cents INTEGER NOT NULL CHECK (original_amount_cents > 0),
            origin_operation_id TEXT NOT NULL REFERENCES operations(id),
            parent_lot_id TEXT REFERENCES fund_lots(id),
            settlement_id TEXT,
            issued_on TEXT NOT NULL
        );
        """,
        "CREATE INDEX IF NOT EXISTS idx_fund_lots_pool ON fund_lots(pool_id);",
        "CREATE INDEX IF NOT EXISTS idx_fund_lots_parent ON fund_lots(parent_lot_id);",

        // MARK: lot_movements
        """
        CREATE TABLE IF NOT EXISTS lot_movements (
            id TEXT PRIMARY KEY NOT NULL,
            lot_id TEXT REFERENCES fund_lots(id),
            pool_id TEXT NOT NULL REFERENCES pools(id),
            operation_id TEXT NOT NULL REFERENCES operations(id),
            kind TEXT NOT NULL CHECK (
                kind IN ('issue', 'transferOut', 'transferIn', 'consume', 'release', 'compensate', 'deficit')
            ),
            amount_cents INTEGER NOT NULL CHECK (amount_cents <> 0),
            effective_date TEXT NOT NULL,
            posting_id TEXT REFERENCES postings(id),
            source_movement_id TEXT REFERENCES lot_movements(id),
            reverses_movement_id TEXT REFERENCES lot_movements(id),
            consumed_expense_id TEXT REFERENCES transactions(id),
            deficit_id TEXT,
            CHECK ((kind = 'deficit') = (lot_id IS NULL))
        );
        """,
        "CREATE INDEX IF NOT EXISTS idx_lot_movements_lot ON lot_movements(lot_id);",
        "CREATE INDEX IF NOT EXISTS idx_lot_movements_pool ON lot_movements(pool_id);",
        "CREATE INDEX IF NOT EXISTS idx_lot_movements_source ON lot_movements(source_movement_id);",
        "CREATE INDEX IF NOT EXISTS idx_lot_movements_reverses ON lot_movements(reverses_movement_id);",

        // MARK: budget settlements / history
        """
        CREATE TABLE IF NOT EXISTS budget_settlements (
            id TEXT PRIMARY KEY NOT NULL,
            budget_id TEXT NOT NULL REFERENCES budgets(id),
            lifecycle_generation INTEGER NOT NULL,
            target_amount_cents INTEGER NOT NULL,
            source_settlement_id TEXT REFERENCES budget_settlements(id),
            reverses_settlement_id TEXT REFERENCES budget_settlements(id),
            operation_id TEXT NOT NULL REFERENCES operations(id),
            created_at REAL NOT NULL,
            UNIQUE (budget_id, lifecycle_generation)
        );
        """,
        """
        CREATE TABLE IF NOT EXISTS budget_changes (
            id TEXT PRIMARY KEY NOT NULL,
            budget_id TEXT NOT NULL REFERENCES budgets(id),
            before_value TEXT,
            after_value TEXT,
            note TEXT,
            changed_at REAL NOT NULL,
            operation_id TEXT REFERENCES operations(id)
        );
        """,
        "CREATE INDEX IF NOT EXISTS idx_budget_changes_budget ON budget_changes(budget_id);",

        // MARK: recurring rules / occurrences
        """
        CREATE TABLE IF NOT EXISTS recurring_rules (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            cadence TEXT NOT NULL,
            next_run_at REAL
        );
        """,
        """
        CREATE TABLE IF NOT EXISTS recurring_occurrences (
            id TEXT PRIMARY KEY NOT NULL,
            rule_id TEXT NOT NULL REFERENCES recurring_rules(id),
            occurrence_key TEXT NOT NULL,
            due_local_date TEXT NOT NULL,
            confirmed_transaction_id TEXT REFERENCES transactions(id),
            status TEXT NOT NULL,
            UNIQUE (rule_id, occurrence_key)
        );
        """,

        // MARK: settings / trash groups
        """
        CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY NOT NULL,
            value TEXT,
            updated_at REAL NOT NULL
        );
        """,
        """
        CREATE TABLE IF NOT EXISTS trash_groups (
            group_id TEXT PRIMARY KEY NOT NULL,
            member_refs TEXT NOT NULL,
            deleted_at REAL NOT NULL,
            purge_after REAL NOT NULL
        );
        """,
    ]
}
