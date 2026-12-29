use abacus_core::{CoreError, ErrorCode, EXPECTED_PRESET_CATEGORIES};
use rusqlite::params;

use crate::error::DataError;
use crate::storage::database::SqlCipherDatabase;

pub const SCHEMA_VERSION: i32 = 5;
pub const SAVINGS_POOL_ID: &str = "pool-savings";
pub const UNALLOCATED_POOL_ID: &str = "pool-unallocated";

pub const ALL_TABLE_NAMES: [&str; 17] = [
    "ledger_meta",
    "categories",
    "operations",
    "budgets",
    "pools",
    "transactions",
    "expense_budget_links",
    "income_allocations",
    "postings",
    "fund_lots",
    "lot_movements",
    "budget_settlements",
    "budget_changes",
    "recurring_rules",
    "recurring_occurrences",
    "settings",
    "trash_groups",
];

const SCHEMA_V5_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS ledger_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    schema_version INTEGER NOT NULL CHECK (schema_version = 5),
    revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS categories (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    is_preset INTEGER NOT NULL DEFAULT 0 CHECK (is_preset IN (0, 1)),
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    deleted_at INTEGER
);

CREATE TABLE IF NOT EXISTS operations (
    id TEXT PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    command_kind TEXT NOT NULL,
    command_fingerprint TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    result_revision INTEGER NOT NULL CHECK (result_revision > 0),
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS budgets (
    id TEXT PRIMARY KEY,
    pool_id TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    amount_cents INTEGER NOT NULL CHECK (amount_cents > 0),
    start_date TEXT NOT NULL,
    end_date TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('future','active','archived','deleted')),
    lifecycle_generation INTEGER NOT NULL DEFAULT 1 CHECK (lifecycle_generation >= 1),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    CHECK (start_date <= end_date)
);

CREATE TABLE IF NOT EXISTS pools (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('budget','savings','unallocated')),
    budget_id TEXT UNIQUE REFERENCES budgets(id),
    CHECK ((kind = 'budget' AND budget_id IS NOT NULL) OR (kind IN ('savings','unallocated') AND budget_id IS NULL))
);

CREATE TABLE IF NOT EXISTS transactions (
    id TEXT PRIMARY KEY,
    type TEXT NOT NULL CHECK (type IN ('expense','income','refund')),
    amount_cents INTEGER NOT NULL CHECK (amount_cents > 0),
    occurred_at INTEGER NOT NULL,
    accounting_date TEXT NOT NULL,
    recorded_at INTEGER NOT NULL,
    category_id TEXT REFERENCES categories(id),
    category_name_snapshot TEXT NOT NULL CHECK (length(trim(category_name_snapshot)) > 0),
    original_expense_id TEXT REFERENCES transactions(id),
    note TEXT NOT NULL DEFAULT '',
    deleted_at INTEGER,
    CHECK ((type = 'refund') = (original_expense_id IS NOT NULL))
);

CREATE TABLE IF NOT EXISTS expense_budget_links (
    expense_id TEXT NOT NULL REFERENCES transactions(id),
    budget_id TEXT NOT NULL REFERENCES budgets(id),
    deducted_amount_cents INTEGER NOT NULL CHECK (deducted_amount_cents > 0),
    PRIMARY KEY (expense_id, budget_id)
);

CREATE TABLE IF NOT EXISTS income_allocations (
    id TEXT PRIMARY KEY,
    income_id TEXT NOT NULL REFERENCES transactions(id),
    target_pool_id TEXT NOT NULL REFERENCES pools(id),
    amount_cents INTEGER NOT NULL CHECK (amount_cents > 0)
);

CREATE TABLE IF NOT EXISTS postings (
    id TEXT PRIMARY KEY,
    operation_id TEXT NOT NULL REFERENCES operations(id),
    pool_id TEXT NOT NULL REFERENCES pools(id),
    delta_cents INTEGER NOT NULL CHECK (delta_cents != 0),
    transaction_id TEXT REFERENCES transactions(id),
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS fund_lots (
    id TEXT PRIMARY KEY,
    pool_id TEXT NOT NULL REFERENCES pools(id),
    origin_operation_id TEXT NOT NULL REFERENCES operations(id),
    parent_lot_id TEXT REFERENCES fund_lots(id),
    initial_amount_cents INTEGER NOT NULL CHECK (initial_amount_cents > 0),
    created_order INTEGER NOT NULL CHECK (created_order >= 1),
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS lot_movements (
    id TEXT PRIMARY KEY,
    operation_id TEXT NOT NULL REFERENCES operations(id),
    pool_id TEXT NOT NULL REFERENCES pools(id),
    lot_id TEXT REFERENCES fund_lots(id),
    kind TEXT NOT NULL CHECK (kind IN ('issue','transferOut','transferIn','consume','release','compensate','deficit')),
    amount_cents INTEGER NOT NULL CHECK (amount_cents > 0),
    source_movement_id TEXT REFERENCES lot_movements(id),
    created_at INTEGER NOT NULL,
    CHECK ((kind IN ('deficit','compensate') AND lot_id IS NULL) OR (kind NOT IN ('deficit','compensate') AND lot_id IS NOT NULL))
);

CREATE TABLE IF NOT EXISTS budget_settlements (
    id TEXT PRIMARY KEY,
    budget_id TEXT NOT NULL REFERENCES budgets(id),
    lifecycle_generation INTEGER NOT NULL CHECK (lifecycle_generation >= 1),
    operation_id TEXT NOT NULL REFERENCES operations(id),
    target_amount_cents INTEGER NOT NULL CHECK (target_amount_cents >= 0),
    carried_amount_cents INTEGER NOT NULL CHECK (carried_amount_cents >= 0),
    settled_at INTEGER NOT NULL,
    UNIQUE (budget_id, lifecycle_generation)
);

CREATE TABLE IF NOT EXISTS budget_changes (
    id TEXT PRIMARY KEY,
    budget_id TEXT NOT NULL REFERENCES budgets(id),
    operation_id TEXT NOT NULL REFERENCES operations(id),
    old_name TEXT NOT NULL,
    new_name TEXT NOT NULL,
    old_amount_cents INTEGER NOT NULL CHECK (old_amount_cents > 0),
    new_amount_cents INTEGER NOT NULL CHECK (new_amount_cents > 0),
    old_start_date TEXT NOT NULL,
    old_end_date TEXT NOT NULL,
    new_start_date TEXT NOT NULL,
    new_end_date TEXT NOT NULL,
    changed_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS recurring_rules (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    template_json TEXT NOT NULL,
    is_enabled INTEGER NOT NULL DEFAULT 1 CHECK (is_enabled IN (0, 1)),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS recurring_occurrences (
    id TEXT PRIMARY KEY,
    rule_id TEXT NOT NULL REFERENCES recurring_rules(id),
    occurrence_key TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pending','recorded','skipped','failed')),
    transaction_id TEXT REFERENCES transactions(id),
    created_at INTEGER NOT NULL,
    UNIQUE (rule_id, occurrence_key)
);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS trash_groups (
    group_id TEXT PRIMARY KEY,
    member_refs TEXT NOT NULL,
    deleted_at INTEGER NOT NULL,
    purge_after INTEGER NOT NULL,
    CHECK (purge_after >= deleted_at)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_categories_active_name
    ON categories(name) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_pools_singleton_savings
    ON pools(kind) WHERE kind = 'savings';
CREATE UNIQUE INDEX IF NOT EXISTS idx_pools_singleton_unallocated
    ON pools(kind) WHERE kind = 'unallocated';
CREATE INDEX IF NOT EXISTS idx_transactions_accounting_date_type
    ON transactions(accounting_date, type);
CREATE INDEX IF NOT EXISTS idx_transactions_original_expense_id
    ON transactions(original_expense_id);
CREATE INDEX IF NOT EXISTS idx_postings_pool_id
    ON postings(pool_id);
CREATE INDEX IF NOT EXISTS idx_lot_movements_lot_id
    ON lot_movements(lot_id);
CREATE INDEX IF NOT EXISTS idx_lot_movements_source_movement_id
    ON lot_movements(source_movement_id);
CREATE INDEX IF NOT EXISTS idx_lot_movements_pool_id
    ON lot_movements(pool_id);
CREATE INDEX IF NOT EXISTS idx_expense_budget_links_budget_id
    ON expense_budget_links(budget_id);
CREATE INDEX IF NOT EXISTS idx_trash_groups_purge_after
    ON trash_groups(purge_after);
CREATE INDEX IF NOT EXISTS idx_fund_lots_pool_order
    ON fund_lots(pool_id, created_order, id);
CREATE INDEX IF NOT EXISTS idx_income_allocations_income_id
    ON income_allocations(income_id);
CREATE INDEX IF NOT EXISTS idx_budget_changes_budget_id
    ON budget_changes(budget_id);
CREATE INDEX IF NOT EXISTS idx_lot_movements_operation_id
    ON lot_movements(operation_id);
CREATE INDEX IF NOT EXISTS idx_postings_operation_id
    ON postings(operation_id);
CREATE INDEX IF NOT EXISTS idx_transactions_active_order
    ON transactions(accounting_date DESC, recorded_at DESC, id DESC) WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_transactions_active_type_order
    ON transactions(type, accounting_date DESC, recorded_at DESC, id DESC) WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_transactions_active_cat_order
    ON transactions(category_id, accounting_date DESC, recorded_at DESC, id DESC) WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_transactions_active_refund_orig
    ON transactions(original_expense_id, amount_cents) WHERE type = 'refund' AND deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_budget_changes_budget_op
    ON budget_changes(budget_id, operation_id);
CREATE INDEX IF NOT EXISTS idx_postings_pool_created
    ON postings(pool_id, created_at);
CREATE INDEX IF NOT EXISTS idx_budgets_active_end
    ON budgets(status, start_date, end_date, id) WHERE status != 'deleted';
CREATE INDEX IF NOT EXISTS idx_categories_active_order
    ON categories(sort_order ASC, id ASC) WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_recurring_rules_order
    ON recurring_rules(created_at DESC, id ASC);
CREATE INDEX IF NOT EXISTS idx_recurring_occurrences_status_rule
    ON recurring_occurrences(status, rule_id);
CREATE INDEX IF NOT EXISTS idx_recurring_occurrences_key_status
    ON recurring_occurrences(occurrence_key, status);
"#;

/// W28: Required columns for all 17 Windows v5 tables. Older schemas missing core columns
/// must never be silently stamped as `user_version = 5`.
pub const REQUIRED_V5_COLUMNS: &[(&str, &[&str])] = &[
    (
        "ledger_meta",
        &[
            "id",
            "schema_version",
            "revision",
            "created_at",
            "updated_at",
        ],
    ),
    (
        "categories",
        &[
            "id",
            "name",
            "is_preset",
            "sort_order",
            "created_at",
            "deleted_at",
        ],
    ),
    (
        "operations",
        &[
            "id",
            "idempotency_key",
            "command_kind",
            "command_fingerprint",
            "summary",
            "result_revision",
            "created_at",
        ],
    ),
    (
        "budgets",
        &[
            "id",
            "pool_id",
            "name",
            "amount_cents",
            "start_date",
            "end_date",
            "status",
            "lifecycle_generation",
            "created_at",
            "updated_at",
        ],
    ),
    ("pools", &["id", "kind", "budget_id"]),
    (
        "transactions",
        &[
            "id",
            "type",
            "amount_cents",
            "occurred_at",
            "accounting_date",
            "recorded_at",
            "category_id",
            "category_name_snapshot",
            "original_expense_id",
            "note",
            "deleted_at",
        ],
    ),
    (
        "expense_budget_links",
        &["expense_id", "budget_id", "deducted_amount_cents"],
    ),
    (
        "income_allocations",
        &["id", "income_id", "target_pool_id", "amount_cents"],
    ),
    (
        "postings",
        &[
            "id",
            "operation_id",
            "pool_id",
            "delta_cents",
            "transaction_id",
            "created_at",
        ],
    ),
    (
        "fund_lots",
        &[
            "id",
            "pool_id",
            "origin_operation_id",
            "parent_lot_id",
            "initial_amount_cents",
            "created_order",
            "created_at",
        ],
    ),
    (
        "lot_movements",
        &[
            "id",
            "operation_id",
            "pool_id",
            "lot_id",
            "kind",
            "amount_cents",
            "source_movement_id",
            "created_at",
        ],
    ),
    (
        "budget_settlements",
        &[
            "id",
            "budget_id",
            "lifecycle_generation",
            "operation_id",
            "target_amount_cents",
            "carried_amount_cents",
            "settled_at",
        ],
    ),
    (
        "budget_changes",
        &[
            "id",
            "budget_id",
            "operation_id",
            "old_name",
            "new_name",
            "old_amount_cents",
            "new_amount_cents",
            "old_start_date",
            "old_end_date",
            "new_start_date",
            "new_end_date",
            "changed_at",
        ],
    ),
    (
        "recurring_rules",
        &[
            "id",
            "name",
            "template_json",
            "is_enabled",
            "created_at",
            "updated_at",
        ],
    ),
    (
        "recurring_occurrences",
        &[
            "id",
            "rule_id",
            "occurrence_key",
            "status",
            "transaction_id",
            "created_at",
        ],
    ),
    ("settings", &["key", "value", "updated_at"]),
    (
        "trash_groups",
        &["group_id", "member_refs", "deleted_at", "purge_after"],
    ),
];

/// Re-entrant schema initializer and migrator targeting `user_version = 5`.
pub struct LedgerSchema;

impl LedgerSchema {
    /// Initializes a brand-new empty encrypted database at `SCHEMA_VERSION`.
    /// Rejects non-empty databases whose `user_version` is still `0` (H2).
    pub fn initialize_new(db: &mut SqlCipherDatabase, now: i64) -> Result<(), DataError> {
        let current_version = db.user_version()?;
        if current_version != 0 {
            return Err(DataError::Core(CoreError::validation(
                abacus_core::codes::CORRUPT_DATABASE,
                format!("cannot initialize database with existing user_version {current_version}"),
            )));
        }

        let tx = db.begin_immediate()?;
        let existing_tables: i64 = tx.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            [],
            |r| r.get(0),
        )?;
        if existing_tables > 0 {
            return Err(DataError::Core(CoreError::validation(
                abacus_core::codes::CORRUPT_DATABASE,
                "数据库版本号为 0 但已存在数据表，疑似损坏，已拒绝作为新账本初始化",
            )));
        }

        tx.execute_batch(SCHEMA_V5_DDL)?;
        verify_required_v5_columns(&tx)?;

        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO ledger_meta (id, schema_version, revision, created_at, updated_at) \
                 VALUES (1, ?1, 0, ?2, ?2)",
            )?;
            stmt.execute(params![SCHEMA_VERSION, now])?;
        }

        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO pools (id, kind, budget_id) VALUES (?1, ?2, NULL)",
            )?;
            stmt.execute(params![SAVINGS_POOL_ID, "savings"])?;
            stmt.execute(params![UNALLOCATED_POOL_ID, "unallocated"])?;
        }

        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO categories (id, name, is_preset, sort_order, created_at, deleted_at) \
                 VALUES (?1, ?2, 1, ?3, ?4, NULL)",
            )?;
            for (idx, name) in EXPECTED_PRESET_CATEGORIES.iter().enumerate() {
                let order = i64::try_from(idx + 1).map_err(|_| {
                    DataError::InvalidInput("preset category index overflow".to_owned())
                })?;
                let id = format!("cat-preset-{order:02}");
                stmt.execute(params![id, name, order, now])?;
            }
        }

        let meta_ver: i32 = tx
            .query_row(
                "SELECT schema_version FROM ledger_meta WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .map_err(|_| {
                DataError::Core(CoreError::validation(
                    abacus_core::codes::SCHEMA_MIGRATION_FAILED,
                    "ledger_meta row missing after initialization",
                ))
            })?;
        if meta_ver != SCHEMA_VERSION {
            return Err(DataError::Core(CoreError::validation(
                abacus_core::codes::SCHEMA_MIGRATION_FAILED,
                format!("ledger_meta.schema_version is {meta_ver}, expected {SCHEMA_VERSION}"),
            )));
        }

        tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
        tx.commit()?;
        Ok(())
    }

    /// Upgrades or verifies an already-initialized database (`1 <= user_version <= SCHEMA_VERSION`).
    /// Never initializes a `user_version == 0` database or an empty shell database (H2).
    pub fn upgrade_existing(db: &mut SqlCipherDatabase, now: i64) -> Result<(), DataError> {
        let current_version = db.user_version()?;
        if current_version <= 0 {
            return Err(DataError::Core(CoreError::validation(
                abacus_core::codes::CORRUPT_DATABASE,
                "已初始化账本的数据库版本为 0，已拒绝将其作为新账本初始化",
            )));
        }
        if current_version > SCHEMA_VERSION {
            return Err(DataError::Core(CoreError::coded(
                ErrorCode::BackupIncompatible,
                format!(
                    "database schema version {current_version} is newer than supported {SCHEMA_VERSION}"
                ),
            )));
        }

        let tx = db.begin_immediate()?;
        for core_table in ["ledger_meta", "transactions", "budgets", "pools"] {
            if table_columns(&tx, core_table)?.is_empty() {
                return Err(DataError::Core(CoreError::validation(
                    abacus_core::codes::SCHEMA_MIGRATION_FAILED,
                    format!("required existing table '{core_table}' is missing"),
                )));
            }
        }

        tx.execute_batch(SCHEMA_V5_DDL)?;

        // W28: Upgrade known additive columns on pre-v5 tables before verifying completeness.
        if current_version < SCHEMA_VERSION {
            upgrade_known_additive_columns(&tx)?;
        }

        verify_required_v5_columns(&tx)?;

        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO pools (id, kind, budget_id) VALUES (?1, ?2, NULL)",
            )?;
            stmt.execute(params![SAVINGS_POOL_ID, "savings"])?;
            stmt.execute(params![UNALLOCATED_POOL_ID, "unallocated"])?;
        }

        if current_version < SCHEMA_VERSION {
            {
                let mut stmt = tx.prepare_cached(
                    "UPDATE ledger_meta SET schema_version = ?1, updated_at = ?2 \
                     WHERE id = 1 AND schema_version < ?1",
                )?;
                stmt.execute(params![SCHEMA_VERSION, now])?;
            }
            backfill_baseline_lots_if_empty(&tx, now)?;
        }

        let meta_ver: i32 = tx
            .query_row(
                "SELECT schema_version FROM ledger_meta WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .map_err(|_| {
                DataError::Core(CoreError::validation(
                    abacus_core::codes::SCHEMA_MIGRATION_FAILED,
                    "ledger_meta row missing after migration",
                ))
            })?;
        if meta_ver != SCHEMA_VERSION {
            return Err(DataError::Core(CoreError::validation(
                abacus_core::codes::SCHEMA_MIGRATION_FAILED,
                format!("ledger_meta.schema_version is {meta_ver}, expected {SCHEMA_VERSION}"),
            )));
        }

        tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
        tx.commit()?;
        Ok(())
    }

    pub fn migrate(db: &mut SqlCipherDatabase, now: i64) -> Result<(), DataError> {
        if db.user_version()? == 0 {
            Self::initialize_new(db, now)
        } else {
            Self::upgrade_existing(db, now)
        }
    }

    pub fn verify_v5_columns(conn: &rusqlite::Connection) -> Result<(), DataError> {
        verify_required_v5_columns(conn)
    }
}

fn table_columns(
    conn: &rusqlite::Connection,
    table: &str,
) -> Result<std::collections::HashSet<String>, DataError> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table});"))?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
    let mut cols = std::collections::HashSet::new();
    for row in rows {
        cols.insert(row?);
    }
    Ok(cols)
}

fn upgrade_known_additive_columns(tx: &rusqlite::Transaction<'_>) -> Result<(), DataError> {
    let settlement_cols = table_columns(tx, "budget_settlements")?;
    if !settlement_cols.contains("carried_amount_cents") {
        tx.execute_batch(
            "ALTER TABLE budget_settlements ADD COLUMN carried_amount_cents INTEGER NOT NULL DEFAULT 0;",
        )?;
    }

    let budget_cols = table_columns(tx, "budgets")?;
    if !budget_cols.contains("lifecycle_generation") {
        tx.execute_batch(
            "ALTER TABLE budgets ADD COLUMN lifecycle_generation INTEGER NOT NULL DEFAULT 1;",
        )?;
    }

    let recurring_cols = table_columns(tx, "recurring_rules")?;
    if !recurring_cols.contains("template_json") {
        tx.execute_batch(
            "ALTER TABLE recurring_rules ADD COLUMN template_json TEXT NOT NULL DEFAULT '{}';",
        )?;
    }
    if !recurring_cols.contains("is_enabled") {
        tx.execute_batch(
            "ALTER TABLE recurring_rules ADD COLUMN is_enabled INTEGER NOT NULL DEFAULT 1;",
        )?;
    }
    Ok(())
}

fn verify_required_v5_columns(conn: &rusqlite::Connection) -> Result<(), DataError> {
    for &(table, required) in REQUIRED_V5_COLUMNS {
        let cols = table_columns(conn, table)?;
        if cols.is_empty() {
            return Err(DataError::Core(CoreError::validation(
                abacus_core::codes::SCHEMA_MIGRATION_FAILED,
                format!("required table '{table}' is missing"),
            )));
        }
        for &col in required {
            if !cols.contains(col) {
                return Err(DataError::Core(CoreError::validation(
                    abacus_core::codes::SCHEMA_MIGRATION_FAILED,
                    format!("table '{table}' is missing required column '{col}'"),
                )));
            }
        }
    }
    Ok(())
}

/// For upgraded pre-v5 databases that have `postings` but no `fund_lots`/`lot_movements`,
/// synthesize baseline lots and deficits matching each pool's posting sum.
fn backfill_baseline_lots_if_empty(
    tx: &rusqlite::Transaction<'_>,
    now: i64,
) -> Result<(), DataError> {
    let lot_count: i64 = {
        let mut stmt = tx.prepare_cached("SELECT COUNT(*) FROM fund_lots")?;
        stmt.query_row([], |r| r.get(0))?
    };
    let mv_count: i64 = {
        let mut stmt = tx.prepare_cached("SELECT COUNT(*) FROM lot_movements")?;
        stmt.query_row([], |r| r.get(0))?
    };
    let posting_count: i64 = {
        let mut stmt = tx.prepare_cached("SELECT COUNT(*) FROM postings")?;
        stmt.query_row([], |r| r.get(0))?
    };
    if lot_count > 0 || mv_count > 0 || posting_count == 0 {
        return Ok(());
    }

    let pool_rows: Vec<(String, String, i64)> = {
        let mut stmt = tx.prepare_cached(
            "SELECT p.id, p.kind, COALESCE(SUM(po.delta_cents), 0) \
             FROM pools p \
             LEFT JOIN postings po ON po.pool_id = p.id \
             GROUP BY p.id, p.kind \
             ORDER BY p.id ASC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let has_nonzero = pool_rows.iter().any(|(_, _, bal)| *bal != 0);
    if !has_nonzero {
        return Ok(());
    }

    let current_rev: i64 = {
        let mut stmt = tx.prepare_cached("SELECT revision FROM ledger_meta WHERE id = 1")?;
        stmt.query_row([], |r| r.get(0))?
    };
    let op_rev = if current_rev > 0 { current_rev } else { 1 };
    let op_id = "op-migrate-v5-lots";

    for (pool_id, kind, bal) in &pool_rows {
        if (*kind == "savings" || *kind == "unallocated") && *bal < 0 {
            return Err(DataError::Core(CoreError::invariant(
                abacus_core::codes::INVARIANT_VIOLATION,
                format!("cannot migrate {kind} pool '{pool_id}' with negative balance {bal}"),
            )));
        }
    }

    {
        let mut stmt = tx.prepare_cached(
            "INSERT OR IGNORE INTO operations \
             (id, idempotency_key, command_kind, command_fingerprint, summary, result_revision, created_at) \
             VALUES (?1, ?2, 'migrate_v5_lots', 'migrate_v5_lots', 'migrate_v5_lots', ?3, ?4)",
        )?;
        stmt.execute(params![op_id, op_id, op_rev, now])?;
    }

    let mut lot_order: i64 = 1;
    let mut seq: usize = 1;
    for (pool_id, _kind, bal) in pool_rows {
        if bal > 0 {
            let lot_id = format!("{op_id}:lot:{seq}");
            let mv_id = format!("{op_id}:mv:{seq}:issue");
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT INTO fund_lots \
                     (id, pool_id, origin_operation_id, parent_lot_id, initial_amount_cents, created_order, created_at) \
                     VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6)",
                )?;
                stmt.execute(params![lot_id, pool_id, op_id, bal, lot_order, now])?;
            }
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT INTO lot_movements \
                     (id, operation_id, pool_id, lot_id, kind, amount_cents, source_movement_id, created_at) \
                     VALUES (?1, ?2, ?3, ?4, 'issue', ?5, NULL, ?6)",
                )?;
                stmt.execute(params![mv_id, op_id, pool_id, lot_id, bal, now])?;
            }
            lot_order += 1;
            seq += 1;
        } else if bal < 0 {
            let deficit_amt = bal.checked_neg().ok_or_else(|| {
                DataError::Core(CoreError::coded(
                    ErrorCode::AmountOverflow,
                    "deficit overflow during migration",
                ))
            })?;
            let mv_id = format!("{op_id}:mv:{seq}:def");
            let mut stmt = tx.prepare_cached(
                "INSERT INTO lot_movements \
                 (id, operation_id, pool_id, lot_id, kind, amount_cents, source_movement_id, created_at) \
                 VALUES (?1, ?2, ?3, NULL, 'deficit', ?4, NULL, ?5)",
            )?;
            stmt.execute(params![mv_id, op_id, pool_id, deficit_amt, now])?;
            seq += 1;
        }
    }

    Ok(())
}
