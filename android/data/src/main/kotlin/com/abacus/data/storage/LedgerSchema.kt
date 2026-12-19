package com.abacus.data.storage

import com.abacus.core.application.LedgerPoolIds

/**
 * Full v5 core ledger DDL (17 tables) aligned with macOS `LedgerSchema.swift` and architecture §4.2.
 *
 * Design invariants enforced at the SQL layer:
 * - No table stores a writable balance or remaining column (`pools`, `fund_lots`, `budgets`).
 * - `ledger_meta` is strictly single-row (`CHECK (id = 1)`).
 * - Singleton pools `pool-savings` and `pool-unallocated` are seeded idempotently.
 * - `migrate` is re-entrant and preserves pre-existing P0 data (`p0_probe`).
 */
object LedgerSchema {
    const val CURRENT_VERSION: Int = 5

    object Migration {
        const val CORE_LEDGER: String = "v2_core_ledger"
        const val PROVENANCE_BACKFILL: String = "v3_provenance_backfill"
        const val BUDGET_SETTLEMENTS: String = "v4_budget_settlements"
        const val RECURRING_TEMPLATES: String = "v5_recurring_templates"

        val ALL: Set<String> = setOf(
            CORE_LEDGER,
            PROVENANCE_BACKFILL,
            BUDGET_SETTLEMENTS,
            RECURRING_TEMPLATES,
        )
    }

    val ALL_TABLES: List<String> = listOf(
        "budget_changes",
        "budget_settlements",
        "budgets",
        "categories",
        "expense_budget_links",
        "fund_lots",
        "income_allocations",
        "ledger_meta",
        "lot_movements",
        "operations",
        "pools",
        "postings",
        "recurring_occurrences",
        "recurring_rules",
        "settings",
        "transactions",
        "trash_groups",
    )

    val coreSchemaStatements: List<String> = listOf(
        // 1. ledger_meta (single row)
        """
        CREATE TABLE IF NOT EXISTS ledger_meta (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            revision INTEGER NOT NULL,
            schema_version INTEGER NOT NULL
        );
        """.trimIndent(),
        """
        INSERT OR IGNORE INTO ledger_meta (id, revision, schema_version)
        VALUES (1, 0, $CURRENT_VERSION);
        """.trimIndent(),

        // 2. categories
        """
        CREATE TABLE IF NOT EXISTS categories (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            icon TEXT,
            deleted_at REAL,
            created_at REAL,
            updated_at REAL
        );
        """.trimIndent(),
        "CREATE INDEX IF NOT EXISTS idx_categories_deleted_at ON categories(deleted_at);",

        // 3. operations (idempotency + audit)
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
        """.trimIndent(),
        "CREATE INDEX IF NOT EXISTS idx_operations_recorded_at ON operations(recorded_at);",

        // 4. budgets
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
        """.trimIndent(),
        "CREATE INDEX IF NOT EXISTS idx_budgets_dates ON budgets(start_date, end_date);",
        "CREATE INDEX IF NOT EXISTS idx_budgets_status ON budgets(status);",

        // 5. pools (no writable balance column)
        """
        CREATE TABLE IF NOT EXISTS pools (
            id TEXT PRIMARY KEY NOT NULL,
            kind TEXT NOT NULL CHECK (kind IN ('budget', 'savings', 'unallocated')),
            budget_id TEXT REFERENCES budgets(id) DEFERRABLE INITIALLY DEFERRED,
            CHECK ((kind = 'budget') = (budget_id IS NOT NULL))
        );
        """.trimIndent(),
        """
        CREATE UNIQUE INDEX IF NOT EXISTS idx_pools_singleton_kind
        ON pools(kind) WHERE kind IN ('savings', 'unallocated');
        """.trimIndent(),
        """
        CREATE UNIQUE INDEX IF NOT EXISTS idx_pools_budget
        ON pools(budget_id) WHERE budget_id IS NOT NULL;
        """.trimIndent(),
        """
        INSERT OR IGNORE INTO pools (id, kind, budget_id)
        VALUES ('${LedgerPoolIds.SAVINGS}', 'savings', NULL);
        """.trimIndent(),
        """
        INSERT OR IGNORE INTO pools (id, kind, budget_id)
        VALUES ('${LedgerPoolIds.UNALLOCATED}', 'unallocated', NULL);
        """.trimIndent(),

        // 6. transactions (statistical facts)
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
        """.trimIndent(),
        "CREATE INDEX IF NOT EXISTS idx_transactions_accounting_date ON transactions(accounting_date);",
        "CREATE INDEX IF NOT EXISTS idx_transactions_original_expense ON transactions(original_expense_id);",
        "CREATE INDEX IF NOT EXISTS idx_transactions_deleted_at ON transactions(deleted_at);",

        // 7. expense_budget_links
        """
        CREATE TABLE IF NOT EXISTS expense_budget_links (
            expense_id TEXT NOT NULL REFERENCES transactions(id),
            budget_id TEXT NOT NULL REFERENCES budgets(id),
            deducted_amount_cents INTEGER NOT NULL CHECK (deducted_amount_cents > 0),
            operation_id TEXT NOT NULL REFERENCES operations(id),
            PRIMARY KEY (expense_id, budget_id)
        );
        """.trimIndent(),
        "CREATE INDEX IF NOT EXISTS idx_expense_budget_links_budget ON expense_budget_links(budget_id);",

        // 8. income_allocations
        """
        CREATE TABLE IF NOT EXISTS income_allocations (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            income_id TEXT NOT NULL REFERENCES transactions(id),
            target_pool TEXT NOT NULL REFERENCES pools(id),
            amount_cents INTEGER NOT NULL CHECK (amount_cents > 0)
        );
        """.trimIndent(),
        "CREATE INDEX IF NOT EXISTS idx_income_allocations_income ON income_allocations(income_id);",

        // 9. postings (append-only balance facts)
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
        """.trimIndent(),
        "CREATE INDEX IF NOT EXISTS idx_postings_pool ON postings(pool_id);",
        "CREATE INDEX IF NOT EXISTS idx_postings_effective_date ON postings(effective_date);",
        "CREATE INDEX IF NOT EXISTS idx_postings_operation ON postings(operation_id);",

        // 10. fund_lots (no writable remaining column)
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
        """.trimIndent(),
        "CREATE INDEX IF NOT EXISTS idx_fund_lots_pool ON fund_lots(pool_id);",
        "CREATE INDEX IF NOT EXISTS idx_fund_lots_parent ON fund_lots(parent_lot_id);",

        // 11. lot_movements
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
        """.trimIndent(),
        "CREATE INDEX IF NOT EXISTS idx_lot_movements_lot ON lot_movements(lot_id);",
        "CREATE INDEX IF NOT EXISTS idx_lot_movements_pool ON lot_movements(pool_id);",
        "CREATE INDEX IF NOT EXISTS idx_lot_movements_source ON lot_movements(source_movement_id);",
        "CREATE INDEX IF NOT EXISTS idx_lot_movements_reverses ON lot_movements(reverses_movement_id);",

        // 12. budget_settlements
        """
        CREATE TABLE IF NOT EXISTS budget_settlements (
            id TEXT PRIMARY KEY NOT NULL,
            budget_id TEXT NOT NULL REFERENCES budgets(id),
            lifecycle_generation INTEGER NOT NULL,
            target_amount_cents INTEGER NOT NULL,
            carried_amount_cents INTEGER NOT NULL DEFAULT 0,
            source_settlement_id TEXT REFERENCES budget_settlements(id),
            reverses_settlement_id TEXT REFERENCES budget_settlements(id),
            operation_id TEXT NOT NULL REFERENCES operations(id),
            created_at REAL NOT NULL,
            effective_date TEXT NOT NULL DEFAULT '1970-01-01',
            UNIQUE (budget_id, lifecycle_generation)
        );
        """.trimIndent(),

        // 13. budget_changes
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
        """.trimIndent(),
        "CREATE INDEX IF NOT EXISTS idx_budget_changes_budget ON budget_changes(budget_id);",

        // 14. recurring_rules
        """
        CREATE TABLE IF NOT EXISTS recurring_rules (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            cadence TEXT NOT NULL,
            next_run_at REAL,
            template_json TEXT,
            is_enabled INTEGER NOT NULL DEFAULT 1
        );
        """.trimIndent(),

        // 15. recurring_occurrences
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
        """.trimIndent(),

        // 16. settings
        """
        CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY NOT NULL,
            value TEXT,
            updated_at REAL NOT NULL
        );
        """.trimIndent(),

        // 17. trash_groups
        """
        CREATE TABLE IF NOT EXISTS trash_groups (
            group_id TEXT PRIMARY KEY NOT NULL,
            member_refs TEXT NOT NULL,
            deleted_at REAL NOT NULL,
            purge_after REAL NOT NULL
        );
        """.trimIndent(),
    )

    fun migrate(db: SqlCipherDatabase) {
        val existingVersion = db.userVersion
        if (existingVersion > CURRENT_VERSION) {
            throw UnsupportedSchemaVersionException(
                foundVersion = existingVersion,
                supportedVersion = CURRENT_VERSION,
            )
        }

        db.immediateTransaction {
            if (foreignKeys() != 1) {
                throw LedgerDataCorruptException("PRAGMA foreign_keys must be enabled before schema migration")
            }
            for (statement in coreSchemaStatements) {
                execute(statement)
            }

            // Upgrade pre-v4 budget_settlements / pre-v5 recurring_rules tables if present.
            val settlementColumns = tableColumns(this, "budget_settlements")
            if ("carried_amount_cents" !in settlementColumns) {
                execute(
                    "ALTER TABLE budget_settlements ADD COLUMN carried_amount_cents INTEGER NOT NULL DEFAULT 0",
                )
            }
            if ("effective_date" !in settlementColumns) {
                execute(
                    "ALTER TABLE budget_settlements ADD COLUMN effective_date TEXT NOT NULL DEFAULT '1970-01-01'",
                )
            }

            val recurringColumns = tableColumns(this, "recurring_rules")
            if ("template_json" !in recurringColumns) {
                execute("ALTER TABLE recurring_rules ADD COLUMN template_json TEXT")
            }
            if ("is_enabled" !in recurringColumns) {
                execute("ALTER TABLE recurring_rules ADD COLUMN is_enabled INTEGER NOT NULL DEFAULT 1")
            }

            ProvenanceMigration.run(this)

            execute(
                "CREATE TABLE IF NOT EXISTS grdb_migrations (identifier TEXT NOT NULL PRIMARY KEY)",
            )
            for (migrationId in Migration.ALL) {
                execute(
                    "INSERT OR IGNORE INTO grdb_migrations (identifier) VALUES (?)",
                    arrayOf(migrationId),
                )
            }

            execute(
                "UPDATE ledger_meta SET schema_version = ? WHERE id = 1",
                arrayOf(CURRENT_VERSION),
            )
            userVersion = CURRENT_VERSION
        }
    }

    private fun tableColumns(db: SqlCipherDatabase, tableName: String): Set<String> =
        db.query("PRAGMA table_info($tableName)") { cursor ->
            val columns = LinkedHashSet<String>()
            val nameIdx = cursor.getColumnIndexOrThrow("name")
            while (cursor.moveToNext()) {
                columns += cursor.getString(nameIdx)
            }
            columns
        }
}
