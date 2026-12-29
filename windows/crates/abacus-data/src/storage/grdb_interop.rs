use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use abacus_core::domain::{
    BudgetChange, BudgetStatus, DateRange, IncomeAllocation, LedgerDate, LedgerInvariants,
    LotMovement, LotMovementKind, Money, TransactionKind, TrashMemberKind, TrashMemberRef,
};
use abacus_core::{codes, CoreError, ErrorCode};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::crypto::Dek;
use crate::error::DataError;
use crate::storage::database::{SqlCipherDatabase, SqlCipherKeyMode};
use crate::storage::schema::{LedgerSchema, SCHEMA_VERSION};
use crate::storage::security_settings_store::{SecuritySettingsStore, SECURITY_SETTINGS_KEY};
use crate::storage::store::load_snapshot_from_conn;
use crate::storage::validation::{query_strings, validate_windows_database};

pub const WINDOWS_META_SETTING_KEY: &str = "abacus.windows.meta.v1";

pub const GRDB_MIGRATIONS: [&str; 4] = [
    "v2_core_ledger",
    "v3_provenance_backfill",
    "v4_budget_settlements",
    "v5_recurring_templates",
];

const GRDB_V5_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS ledger_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    revision INTEGER NOT NULL,
    schema_version INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS categories (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    icon TEXT,
    deleted_at REAL,
    created_at REAL,
    updated_at REAL
);
CREATE INDEX IF NOT EXISTS idx_categories_deleted_at ON categories(deleted_at);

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
CREATE INDEX IF NOT EXISTS idx_operations_recorded_at ON operations(recorded_at);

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
CREATE INDEX IF NOT EXISTS idx_budgets_dates ON budgets(start_date, end_date);
CREATE INDEX IF NOT EXISTS idx_budgets_status ON budgets(status);

CREATE TABLE IF NOT EXISTS pools (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('budget', 'savings', 'unallocated')),
    budget_id TEXT REFERENCES budgets(id) DEFERRABLE INITIALLY DEFERRED,
    CHECK ((kind = 'budget') = (budget_id IS NOT NULL))
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_pools_singleton_kind
ON pools(kind) WHERE kind IN ('savings', 'unallocated');
CREATE UNIQUE INDEX IF NOT EXISTS idx_pools_budget
ON pools(budget_id) WHERE budget_id IS NOT NULL;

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
CREATE INDEX IF NOT EXISTS idx_transactions_accounting_date ON transactions(accounting_date);
CREATE INDEX IF NOT EXISTS idx_transactions_original_expense ON transactions(original_expense_id);
CREATE INDEX IF NOT EXISTS idx_transactions_deleted_at ON transactions(deleted_at);

CREATE TABLE IF NOT EXISTS expense_budget_links (
    expense_id TEXT NOT NULL REFERENCES transactions(id),
    budget_id TEXT NOT NULL REFERENCES budgets(id),
    deducted_amount_cents INTEGER NOT NULL CHECK (deducted_amount_cents > 0),
    operation_id TEXT NOT NULL REFERENCES operations(id),
    PRIMARY KEY (expense_id, budget_id)
);
CREATE INDEX IF NOT EXISTS idx_expense_budget_links_budget ON expense_budget_links(budget_id);

CREATE TABLE IF NOT EXISTS income_allocations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    income_id TEXT NOT NULL REFERENCES transactions(id),
    target_pool TEXT NOT NULL REFERENCES pools(id),
    amount_cents INTEGER NOT NULL CHECK (amount_cents > 0)
);
CREATE INDEX IF NOT EXISTS idx_income_allocations_income ON income_allocations(income_id);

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
CREATE INDEX IF NOT EXISTS idx_postings_pool ON postings(pool_id);
CREATE INDEX IF NOT EXISTS idx_postings_effective_date ON postings(effective_date);
CREATE INDEX IF NOT EXISTS idx_postings_operation ON postings(operation_id);

CREATE TABLE IF NOT EXISTS fund_lots (
    id TEXT PRIMARY KEY NOT NULL,
    pool_id TEXT NOT NULL REFERENCES pools(id),
    original_amount_cents INTEGER NOT NULL CHECK (original_amount_cents > 0),
    origin_operation_id TEXT NOT NULL REFERENCES operations(id),
    parent_lot_id TEXT REFERENCES fund_lots(id),
    settlement_id TEXT,
    issued_on TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_fund_lots_pool ON fund_lots(pool_id);
CREATE INDEX IF NOT EXISTS idx_fund_lots_parent ON fund_lots(parent_lot_id);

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
CREATE INDEX IF NOT EXISTS idx_lot_movements_lot ON lot_movements(lot_id);
CREATE INDEX IF NOT EXISTS idx_lot_movements_pool ON lot_movements(pool_id);
CREATE INDEX IF NOT EXISTS idx_lot_movements_source ON lot_movements(source_movement_id);
CREATE INDEX IF NOT EXISTS idx_lot_movements_reverses ON lot_movements(reverses_movement_id);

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

CREATE TABLE IF NOT EXISTS budget_changes (
    id TEXT PRIMARY KEY NOT NULL,
    budget_id TEXT NOT NULL REFERENCES budgets(id),
    before_value TEXT,
    after_value TEXT,
    note TEXT,
    changed_at REAL NOT NULL,
    operation_id TEXT REFERENCES operations(id)
);
CREATE INDEX IF NOT EXISTS idx_budget_changes_budget ON budget_changes(budget_id);

CREATE TABLE IF NOT EXISTS recurring_rules (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    cadence TEXT NOT NULL,
    next_run_at REAL,
    template_json TEXT,
    is_enabled INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS recurring_occurrences (
    id TEXT PRIMARY KEY NOT NULL,
    rule_id TEXT NOT NULL REFERENCES recurring_rules(id),
    occurrence_key TEXT NOT NULL,
    due_local_date TEXT NOT NULL,
    confirmed_transaction_id TEXT REFERENCES transactions(id),
    status TEXT NOT NULL,
    UNIQUE (rule_id, occurrence_key)
);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT,
    updated_at REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS trash_groups (
    group_id TEXT PRIMARY KEY NOT NULL,
    member_refs TEXT NOT NULL,
    deleted_at REAL NOT NULL,
    purge_after REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS grdb_migrations (
    identifier TEXT NOT NULL PRIMARY KEY
);
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaDialect {
    WindowsV5,
    GrdbV5,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WindowsBackupMeta {
    version: u32,
    meta_created_at: i64,
    meta_updated_at: i64,
    budget_amounts: BTreeMap<String, i64>,
    category_meta: BTreeMap<String, (bool, i64)>,
    budget_timestamps: BTreeMap<String, (i64, i64)>,
    lot_orders: BTreeMap<String, i64>,
    lot_created_at: BTreeMap<String, i64>,
    movement_created_at: BTreeMap<String, i64>,
    #[serde(default)]
    posting_tx_ids: BTreeMap<String, String>,
    budget_changes: Vec<BudgetChange>,
    income_allocations: Vec<IncomeAllocation>,
    lot_movements: Vec<LotMovement>,
    operations_raw: Vec<RawOperationRow>,
    #[serde(default)]
    recurring_rule_timestamps: BTreeMap<String, (i64, i64)>,
    #[serde(default)]
    recurring_occurrence_created_at: BTreeMap<String, i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RawOperationRow {
    id: String,
    idempotency_key: String,
    command_kind: String,
    command_fingerprint: String,
    summary: String,
    result_revision: i64,
    created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GrdbOperationResultSummary {
    #[serde(rename = "createdTransactionIDs", default)]
    created_transaction_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GrdbTrashMemberWire {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    id: String,
}

type GrdbBudgetRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    Option<i64>,
    Option<i64>,
);
type GrdbOpRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    i64,
    i64,
    String,
);
type GrdbTxRow = (
    String,
    String,
    i64,
    i64,
    String,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
);
type GrdbMovementRow = (
    String,
    Option<String>,
    String,
    String,
    String,
    i64,
    String,
    Option<String>,
);
type GrdbRecurringRuleRow = (String, String, Option<String>, i64, Option<i64>);
type GrdbRecurringOccurrenceRow = (String, String, String, String, Option<String>, String);

pub fn detect_schema_dialect(conn: &Connection) -> Result<SchemaDialect, DataError> {
    let has_grdb: bool = conn
        .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'grdb_migrations'")?
        .exists([])?;
    if has_grdb {
        Ok(SchemaDialect::GrdbV5)
    } else {
        Ok(SchemaDialect::WindowsV5)
    }
}

pub fn validate_grdb_database(
    db: &SqlCipherDatabase,
) -> Result<abacus_core::application::BackupSummary, DataError> {
    let version = db.user_version()?;
    if version != SCHEMA_VERSION {
        return Err(DataError::Core(CoreError::coded(
            ErrorCode::BackupIncompatible,
            format!("unsupported GRDB schema version {version}, expected {SCHEMA_VERSION}"),
        )));
    }
    let read_tx = db.begin_read()?;
    let conn = read_tx.connection();

    let migrations: HashSet<String> =
        query_strings(conn, "SELECT identifier FROM grdb_migrations;")?
            .into_iter()
            .collect();
    let expected: HashSet<String> = GRDB_MIGRATIONS.iter().map(|s| (*s).to_owned()).collect();
    if migrations != expected {
        return Err(DataError::Core(CoreError::validation(
            codes::INVALID_BACKUP,
            "grdb_migrations table does not match expected v5 migrations",
        )));
    }

    let integrity = query_strings(conn, "PRAGMA integrity_check;")?;
    if integrity != vec!["ok".to_owned()] {
        return Err(DataError::Core(CoreError::validation(
            codes::INVALID_BACKUP,
            "GRDB integrity_check failed",
        )));
    }

    let has_fk_error = conn.prepare("PRAGMA foreign_key_check;")?.exists([])?;
    if has_fk_error {
        return Err(DataError::Core(CoreError::validation(
            codes::INVALID_BACKUP,
            "GRDB foreign_key_check failed",
        )));
    }

    let cipher_issues = query_strings(conn, "PRAGMA cipher_integrity_check;")?;
    if !cipher_issues.is_empty() {
        return Err(DataError::Core(CoreError::validation(
            codes::INVALID_BACKUP,
            "GRDB cipher_integrity_check failed",
        )));
    }

    let meta_version: i32 = conn
        .query_row(
            "SELECT schema_version FROM ledger_meta WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .map_err(|_| {
            DataError::Core(CoreError::validation(
                codes::INVALID_BACKUP,
                "GRDB ledger_meta row missing",
            ))
        })?;
    if meta_version != version {
        return Err(DataError::Core(CoreError::validation(
            codes::INVALID_BACKUP,
            "GRDB ledger_meta.schema_version mismatch",
        )));
    }

    let revision: i64 =
        conn.query_row("SELECT revision FROM ledger_meta WHERE id = 1", [], |r| {
            r.get(0)
        })?;
    let tx_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM transactions WHERE deleted_at IS NULL",
        [],
        |r| r.get(0),
    )?;
    let budget_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM budgets WHERE status != 'deleted'",
        [],
        |r| r.get(0),
    )?;
    let category_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM categories WHERE deleted_at IS NULL",
        [],
        |r| r.get(0),
    )?;

    read_tx.finish()?;
    Ok(abacus_core::application::BackupSummary {
        created_at: 0,
        schema_version: version,
        transaction_count: u64::try_from(tx_count).unwrap_or(0),
        budget_count: u64::try_from(budget_count).unwrap_or(0),
        category_count: u64::try_from(category_count).unwrap_or(0),
        revision: u64::try_from(revision).unwrap_or(0),
    })
}

/// Exports a Windows v5 encrypted database into a cross-platform GRDB v5 SQLCipher database
/// encrypted with `HexPassphrase(backup_dek)` (non-WAL), fully compatible with macOS & Android.
pub fn export_windows_to_grdb_encrypted(
    source_db: &SqlCipherDatabase,
    dest_path: &Path,
    backup_dek: &Dek,
    now_unix: i64,
) -> Result<abacus_core::application::BackupSummary, DataError> {
    if dest_path.exists() {
        return Err(DataError::InvalidInput(format!(
            "GRDB export destination already exists: {}",
            dest_path.display()
        )));
    }

    let read_tx = source_db.begin_read()?;
    let src = read_tx.connection();
    let snapshot = load_snapshot_from_conn(src)?;
    let violations = LedgerInvariants::check_snapshot(&snapshot);
    if !violations.is_empty() {
        return Err(DataError::Core(CoreError::invariant(
            codes::INVARIANT_VIOLATION,
            format!("ledger invariant violations: {:?}", violations[0]),
        )));
    }

    let (meta_created_at, meta_updated_at): (i64, i64) = src.query_row(
        "SELECT created_at, updated_at FROM ledger_meta WHERE id = 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;

    let operations_raw: Vec<RawOperationRow> = {
        let mut stmt = src.prepare(
            "SELECT id, idempotency_key, command_kind, command_fingerprint, summary, result_revision, created_at \
             FROM operations ORDER BY result_revision ASC, id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(RawOperationRow {
                id: r.get(0)?,
                idempotency_key: r.get(1)?,
                command_kind: r.get(2)?,
                command_fingerprint: r.get(3)?,
                summary: r.get(4)?,
                result_revision: r.get(5)?,
                created_at: r.get(6)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let category_meta: BTreeMap<String, (bool, i64)> = {
        let mut stmt = src.prepare("SELECT id, is_preset, sort_order FROM categories")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)? != 0,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut m = BTreeMap::new();
        for row in rows {
            let (id, is_preset, sort_order) = row?;
            m.insert(id, (is_preset, sort_order));
        }
        m
    };

    let budget_timestamps: BTreeMap<String, (i64, i64)> = {
        let mut stmt = src.prepare("SELECT id, created_at, updated_at FROM budgets")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut m = BTreeMap::new();
        for row in rows {
            let (id, c, u) = row?;
            m.insert(id, (c, u));
        }
        m
    };

    let settings_raw: Vec<(String, String, i64)> = {
        let mut stmt =
            src.prepare("SELECT key, value, updated_at FROM settings ORDER BY key ASC")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let recurring_rules_raw: Vec<(String, String, String, i64, i64, i64)> = {
        let mut stmt = src.prepare(
            "SELECT id, name, template_json, is_enabled, created_at, updated_at FROM recurring_rules ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let recurring_occ_raw: Vec<(String, String, String, String, Option<String>, i64)> = {
        let mut stmt = src.prepare(
            "SELECT id, rule_id, occurrence_key, status, transaction_id, created_at FROM recurring_occurrences ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    read_tx.finish()?;

    // Capture lossless Windows metadata for exact round-trips.
    let mut budget_amounts = BTreeMap::new();
    for b in &snapshot.budgets {
        budget_amounts.insert(b.id.clone(), b.amount.cents());
    }
    let mut lot_orders = BTreeMap::new();
    let mut lot_created_at = BTreeMap::new();
    for l in &snapshot.fund_lots {
        lot_orders.insert(l.id.clone(), l.created_order);
        lot_created_at.insert(l.id.clone(), l.created_at);
    }
    let mut movement_created_at = BTreeMap::new();
    for m in &snapshot.lot_movements {
        movement_created_at.insert(m.id.clone(), m.created_at);
    }
    let mut posting_tx_ids = BTreeMap::new();
    for p in &snapshot.postings {
        if let Some(ref tid) = p.transaction_id {
            posting_tx_ids.insert(p.id.clone(), tid.clone());
        }
    }
    let mut recurring_rule_timestamps = BTreeMap::new();
    for (id, _, _, _, created_at, updated_at) in &recurring_rules_raw {
        recurring_rule_timestamps.insert(id.clone(), (*created_at, *updated_at));
    }
    let mut recurring_occurrence_created_at = BTreeMap::new();
    for (id, _, _, _, _, created_at) in &recurring_occ_raw {
        recurring_occurrence_created_at.insert(id.clone(), *created_at);
    }
    let win_meta = WindowsBackupMeta {
        version: 1,
        meta_created_at,
        meta_updated_at,
        budget_amounts,
        category_meta,
        budget_timestamps,
        lot_orders,
        lot_created_at,
        movement_created_at,
        posting_tx_ids,
        budget_changes: snapshot.budget_changes.clone(),
        income_allocations: snapshot.income_allocations.clone(),
        lot_movements: snapshot.lot_movements.clone(),
        operations_raw: operations_raw.clone(),
        recurring_rule_timestamps,
        recurring_occurrence_created_at,
    };
    let win_meta_json = serde_json::to_string(&win_meta)
        .map_err(|e| DataError::Crypto(format!("serialize windows backup meta failed: {e}")))?;

    let mut grdb = SqlCipherDatabase::open_with_options(
        dest_path,
        backup_dek,
        SqlCipherKeyMode::HexPassphrase,
        true,
        false,
        false,
    )?;
    let tx = grdb.begin_immediate()?;
    tx.execute_batch(GRDB_V5_DDL)?;

    for mig in GRDB_MIGRATIONS {
        tx.execute(
            "INSERT INTO grdb_migrations (identifier) VALUES (?1)",
            params![mig],
        )?;
    }

    tx.execute(
        "INSERT INTO ledger_meta (id, revision, schema_version) VALUES (1, ?1, ?2)",
        params![
            i64::try_from(snapshot.revision).unwrap_or(0),
            SCHEMA_VERSION
        ],
    )?;

    for cat in &snapshot.categories {
        tx.execute(
            "INSERT INTO categories (id, name, icon, deleted_at, created_at, updated_at) \
             VALUES (?1, ?2, NULL, ?3, ?4, ?4)",
            params![cat.id, cat.name, cat.deleted_at, now_unix],
        )?;
    }

    for op in &operations_raw {
        let result_summary = serde_json::json!({ "createdTransactionIDs": [] }).to_string();
        tx.execute(
            "INSERT INTO operations \
             (id, command_fingerprint, idempotency_key, command_kind, audit_summary, \
              before_summary, after_summary, recorded_at, result_revision, result_summary) \
             VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, ?6, ?7, ?8)",
            params![
                op.id,
                op.command_fingerprint,
                op.idempotency_key,
                op.command_kind,
                op.summary,
                op.created_at,
                op.result_revision,
                result_summary,
            ],
        )?;
    }

    for pool in &snapshot.pools {
        tx.execute(
            "INSERT INTO pools (id, kind, budget_id) VALUES (?1, ?2, ?3)",
            params![pool.id, pool.kind.as_str(), pool.budget_id],
        )?;
    }

    for b in &snapshot.budgets {
        let (created_at, updated_at) = win_meta
            .budget_timestamps
            .get(&b.id)
            .copied()
            .unwrap_or((now_unix, now_unix));
        let deleted_at = if b.status == BudgetStatus::Deleted {
            Some(updated_at)
        } else {
            None
        };
        tx.execute(
            "INSERT INTO budgets \
             (id, name, pool_id, start_date, end_date, status, lifecycle_generation, deleted_at, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                b.id,
                b.name,
                b.pool_id,
                b.range.start().to_iso_string(),
                b.range.end_inclusive().to_iso_string(),
                b.status.as_str(),
                i64::from(b.lifecycle_generation),
                deleted_at,
                created_at,
                updated_at,
            ],
        )?;
    }

    for is_refund in [false, true] {
        for t in snapshot
            .transactions
            .iter()
            .filter(|t| (t.kind == TransactionKind::Refund) == is_refund)
        {
            tx.execute(
                "INSERT INTO transactions \
                 (id, type, amount_cents, occurred_at, accounting_date, recorded_at, \
                  category_id, category_name_snapshot, original_expense_id, note, revision, deleted_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1, ?11)",
                params![
                    t.id,
                    t.kind.as_str(),
                    t.amount.cents(),
                    t.occurred_at,
                    t.accounting_date.to_iso_string(),
                    t.recorded_at,
                    t.category_id,
                    t.category_name_snapshot,
                    t.original_expense_id,
                    t.note,
                    t.deleted_at,
                ],
            )?;
        }
    }

    let op_for_tx: HashMap<&str, &str> = snapshot
        .postings
        .iter()
        .filter_map(|p| {
            p.transaction_id
                .as_deref()
                .map(|tid| (tid, p.operation_id.as_str()))
        })
        .collect();
    let fallback_op_id = operations_raw
        .first()
        .map(|o| o.id.as_str())
        .unwrap_or("op-export-fallback");
    if operations_raw.is_empty() && !snapshot.expense_budget_links.is_empty() {
        tx.execute(
            "INSERT INTO operations \
             (id, command_fingerprint, idempotency_key, command_kind, recorded_at, result_revision, result_summary) \
             VALUES (?1, 'export', ?1, 'export', ?2, 1, '{\"createdTransactionIDs\":[]}')",
            params![fallback_op_id, now_unix],
        )?;
    }

    for link in &snapshot.expense_budget_links {
        let op_id = op_for_tx
            .get(link.expense_id.as_str())
            .copied()
            .unwrap_or(fallback_op_id);
        tx.execute(
            "INSERT INTO expense_budget_links (expense_id, budget_id, deducted_amount_cents, operation_id) \
             VALUES (?1, ?2, ?3, ?4)",
            params![link.expense_id, link.budget_id, link.deducted_amount.cents(), op_id],
        )?;
    }

    for alloc in &snapshot.income_allocations {
        tx.execute(
            "INSERT INTO income_allocations (income_id, target_pool, amount_cents) \
             VALUES (?1, ?2, ?3)",
            params![alloc.income_id, alloc.target_pool_id, alloc.amount.cents()],
        )?;
    }

    let tx_date_map: HashMap<&str, String> = snapshot
        .transactions
        .iter()
        .map(|t| (t.id.as_str(), t.accounting_date.to_iso_string()))
        .collect();

    for p in &snapshot.postings {
        let eff_date = p
            .transaction_id
            .as_deref()
            .and_then(|tid| tx_date_map.get(tid).cloned())
            .unwrap_or_else(|| {
                LedgerDate::from_unix_timestamp_shanghai(p.created_at)
                    .map(|d| d.to_iso_string())
                    .unwrap_or_else(|_| "1970-01-01".to_owned())
            });
        tx.execute(
            "INSERT INTO postings (id, operation_id, pool_id, delta_cents, effective_date, reverses_posting_id, settlement_id, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, ?6)",
            params![p.id, p.operation_id, p.pool_id, p.delta.cents(), eff_date, p.created_at],
        )?;
    }

    let mut first_lot_by_pool: HashMap<&str, &str> = HashMap::new();
    for l in &snapshot.fund_lots {
        first_lot_by_pool
            .entry(l.pool_id.as_str())
            .or_insert(l.id.as_str());
        let issued_on = LedgerDate::from_unix_timestamp_shanghai(l.created_at)
            .map(|d| d.to_iso_string())
            .unwrap_or_else(|_| "1970-01-01".to_owned());
        tx.execute(
            "INSERT INTO fund_lots (id, pool_id, original_amount_cents, origin_operation_id, parent_lot_id, settlement_id, issued_on) \
             VALUES (?1, ?2, ?3, ?4, NULL, NULL, ?5)",
            params![
                l.id,
                l.pool_id,
                l.initial_amount.cents(),
                l.origin_operation_id,
                issued_on
            ],
        )?;
    }
    for l in &snapshot.fund_lots {
        if let Some(ref parent_id) = l.parent_lot_id {
            tx.execute(
                "UPDATE fund_lots SET parent_lot_id = ?2 WHERE id = ?1",
                params![l.id, parent_id],
            )?;
        }
    }

    let mut comp_lot_by_pool: HashMap<String, String> = HashMap::new();
    let existing_mv_ids: HashSet<&str> = snapshot
        .lot_movements
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    let mut deferred_source_links: Vec<(&str, &str)> = Vec::new();
    for mv in &snapshot.lot_movements {
        let eff_date = LedgerDate::from_unix_timestamp_shanghai(mv.created_at)
            .map(|d| d.to_iso_string())
            .unwrap_or_else(|_| "1970-01-01".to_owned());
        // GRDB enforces CHECK ((kind = 'deficit') = (lot_id IS NULL)).
        // Windows stores `compensate` with lot_id = NULL, so attach a pool anchor lot on GRDB export.
        // The exact Windows representation is preserved losslessly in `abacus.windows.meta.v1`.
        let grdb_lot_id: Option<String> = match mv.kind {
            LotMovementKind::Deficit => None,
            LotMovementKind::Compensate => {
                if let Some(&lot_id) = first_lot_by_pool.get(mv.pool_id.as_str()) {
                    Some(lot_id.to_owned())
                } else {
                    let entry = comp_lot_by_pool.entry(mv.pool_id.clone()).or_insert_with(|| {
                        let synth_id = format!("lot-comp-anchor-{}", mv.pool_id);
                        let _ = tx.execute(
                            "INSERT OR IGNORE INTO fund_lots \
                             (id, pool_id, original_amount_cents, origin_operation_id, parent_lot_id, settlement_id, issued_on) \
                             VALUES (?1, ?2, ?3, ?4, NULL, NULL, ?5)",
                            params![synth_id, mv.pool_id, mv.amount.cents(), mv.operation_id, eff_date],
                        );
                        synth_id
                    });
                    Some(entry.clone())
                }
            }
            _ => mv.lot_id.clone(),
        };
        if let Some(src_mv_id) = mv
            .source_movement_id
            .as_deref()
            .filter(|id| existing_mv_ids.contains(id))
        {
            deferred_source_links.push((mv.id.as_str(), src_mv_id));
        }
        tx.execute(
            "INSERT INTO lot_movements \
             (id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date, posting_id, source_movement_id, reverses_movement_id, consumed_expense_id, deficit_id) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, NULL, NULL, NULL, NULL)",
            params![
                mv.id,
                grdb_lot_id,
                mv.pool_id,
                mv.operation_id,
                mv.kind.as_str(),
                mv.amount.cents(),
                eff_date,
            ],
        )?;
    }
    for (mv_id, src_mv_id) in deferred_source_links {
        tx.execute(
            "UPDATE lot_movements SET source_movement_id = ?2 WHERE id = ?1",
            params![mv_id, src_mv_id],
        )?;
    }

    for s in &snapshot.budget_settlements {
        let eff_date = LedgerDate::from_unix_timestamp_shanghai(s.settled_at)
            .map(|d| d.to_iso_string())
            .unwrap_or_else(|_| "1970-01-01".to_owned());
        tx.execute(
            "INSERT INTO budget_settlements \
             (id, budget_id, lifecycle_generation, target_amount_cents, carried_amount_cents, \
              source_settlement_id, reverses_settlement_id, operation_id, created_at, effective_date) \
             VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, ?6, ?7, ?8)",
            params![
                s.id,
                s.budget_id,
                i64::from(s.lifecycle_generation),
                s.target_amount.cents(),
                s.carried_amount.cents(),
                s.operation_id,
                s.settled_at,
                eff_date,
            ],
        )?;
    }

    for ch in &snapshot.budget_changes {
        let before = serde_json::json!({
            "name": ch.old_name,
            "amountCents": ch.old_amount.cents(),
            "startDate": ch.old_range.start().to_iso_string(),
            "endDate": ch.old_range.end_inclusive().to_iso_string(),
        })
        .to_string();
        let after = serde_json::json!({
            "name": ch.new_name,
            "amountCents": ch.new_amount.cents(),
            "startDate": ch.new_range.start().to_iso_string(),
            "endDate": ch.new_range.end_inclusive().to_iso_string(),
        })
        .to_string();
        tx.execute(
            "INSERT INTO budget_changes (id, budget_id, before_value, after_value, note, changed_at, operation_id) \
             VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6)",
            params![ch.id, ch.budget_id, before, after, ch.changed_at, ch.operation_id],
        )?;
    }

    for (id, name, template_json, is_enabled, created_at, _updated_at) in &recurring_rules_raw {
        let cadence = serde_json::from_str::<serde_json::Value>(template_json)
            .ok()
            .and_then(|v| {
                v.get("cadence")
                    .and_then(|c| c.get("kind"))
                    .and_then(|k| k.as_str())
                    .map(str::to_owned)
            })
            .filter(|k| matches!(k.as_str(), "daily" | "weekly" | "monthly"))
            .unwrap_or_else(|| "custom".to_owned());
        tx.execute(
            "INSERT INTO recurring_rules (id, name, cadence, next_run_at, template_json, is_enabled) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, name, cadence, created_at, template_json, is_enabled],
        )?;
    }
    for (id, rule_id, occ_key, status, tx_id, created_at) in &recurring_occ_raw {
        let due_date = LedgerDate::parse(occ_key)
            .or_else(|_| LedgerDate::from_unix_timestamp_shanghai(*created_at))
            .map(|d| d.to_iso_string())
            .unwrap_or_else(|_| "1970-01-01".to_owned());
        tx.execute(
            "INSERT INTO recurring_occurrences (id, rule_id, occurrence_key, due_local_date, confirmed_transaction_id, status) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, rule_id, occ_key, due_date, tx_id, status],
        )?;
    }

    for (k, v, u) in &settings_raw {
        tx.execute(
            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![k, v, u],
        )?;
    }
    tx.execute(
        "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![WINDOWS_META_SETTING_KEY, win_meta_json, now_unix],
    )?;

    for g in &snapshot.trash_groups {
        let members_json = serde_json::to_string(&g.members)
            .map_err(|e| DataError::Crypto(format!("serialize trash group failed: {e}")))?;
        tx.execute(
            "INSERT INTO trash_groups (group_id, member_refs, deleted_at, purge_after) \
             VALUES (?1, ?2, ?3, ?4)",
            params![g.group_id, members_json, g.deleted_at, g.purge_after],
        )?;
    }

    tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
    tx.commit()?;

    let mut summary = validate_grdb_database(&grdb)?;
    summary.created_at = now_unix;
    Ok(summary)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrdbImportReport {
    pub summary: abacus_core::application::BackupSummary,
    pub import_warnings: Vec<String>,
}

type GrdbBudgetChangeRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
    Option<String>,
);
type GrdbPostingRow = (
    String,
    String,
    String,
    i64,
    Option<i64>,
    String,
    Option<String>,
);
type GrdbLinkRow = (String, String, i64, String);

#[derive(Debug, Default)]
struct ParsedBudgetSnapshot {
    name: Option<String>,
    amount_cents: Option<i128>,
    amount_delta: Option<i128>,
    start_date: Option<String>,
    end_date: Option<String>,
}

fn json_value_to_i128(v: &serde_json::Value) -> Option<i128> {
    if let Some(i) = v.as_i64() {
        Some(i128::from(i))
    } else if let Some(u) = v.as_u64() {
        Some(i128::from(u))
    } else if let Some(s) = v.as_str() {
        s.trim().parse::<i128>().ok()
    } else {
        None
    }
}

fn parse_budget_snapshot_json(raw: Option<&str>) -> Result<ParsedBudgetSnapshot, ()> {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(ParsedBudgetSnapshot::default());
    };
    let val: serde_json::Value = serde_json::from_str(text).map_err(|_| ())?;
    let Some(obj) = val.as_object() else {
        return Err(());
    };
    let name = obj
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let amount_cents = [
        "amountCents",
        "amount_cents",
        "quotaCents",
        "quota_cents",
        "targetAmountCents",
        "target_amount_cents",
        "amount",
    ]
    .iter()
    .find_map(|k| obj.get(*k).and_then(json_value_to_i128));
    let amount_delta = ["amountDelta", "amount_delta", "deltaCents", "delta_cents"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(json_value_to_i128));
    let start_date = ["startDate", "start_date"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let end_date = ["endDate", "end_date"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Ok(ParsedBudgetSnapshot {
        name,
        amount_cents,
        amount_delta,
        start_date,
        end_date,
    })
}

fn normalize_command_kind(raw: &str) -> String {
    raw.chars()
        .filter(|c| *c != '_' && *c != '-' && !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpPoolRole {
    QuotaCreate,
    QuotaModify,
    NonQuota,
    Unknown,
}

fn classify_op_for_budget_pool(
    op_id: &str,
    command_kind: Option<&str>,
    has_settlement_id: bool,
    tx_op_ids: &HashSet<&str>,
    settlement_op_ids: &HashSet<&str>,
    transfer_or_tx_movement_ops: &HashSet<(&str, &str)>,
    pool_id: &str,
) -> OpPoolRole {
    if has_settlement_id
        || tx_op_ids.contains(op_id)
        || settlement_op_ids.contains(op_id)
        || transfer_or_tx_movement_ops.contains(&(op_id, pool_id))
    {
        return OpPoolRole::NonQuota;
    }
    let Some(raw_kind) = command_kind else {
        return OpPoolRole::Unknown;
    };
    let norm = normalize_command_kind(raw_kind);
    if norm.contains("expense")
        || norm.contains("refund")
        || norm.contains("income")
        || norm.contains("recurring")
        || norm.contains("transfer")
        || norm.contains("recover")
        || norm.contains("settle")
        || norm.contains("archive")
        || norm.contains("extend")
        || norm.contains("delete")
        || norm.contains("restore")
        || norm.contains("purge")
        || norm.contains("attach")
    {
        return OpPoolRole::NonQuota;
    }
    if matches!(norm.as_str(), "createbudget" | "budgetcreate") {
        OpPoolRole::QuotaCreate
    } else if matches!(
        norm.as_str(),
        "updatebudget"
            | "adjustbudget"
            | "editbudget"
            | "modifybudget"
            | "budgetupdate"
            | "budgetadjust"
    ) {
        OpPoolRole::QuotaModify
    } else {
        OpPoolRole::Unknown
    }
}

struct ReconstructedBudgetData {
    amounts: HashMap<String, i64>,
    changes: Vec<BudgetChange>,
    import_warnings: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
fn reconstruct_grdb_budgets_and_changes(
    budgets_raw: &[GrdbBudgetRow],
    ops_raw: &[GrdbOpRow],
    links_raw: &[GrdbLinkRow],
    postings_raw: &[GrdbPostingRow],
    movements_raw: &[GrdbMovementRow],
    settlements_raw: &[(String, String, i64, i64, i64, String, i64)],
    budget_changes_raw: &[GrdbBudgetChangeRow],
    tx_for_op: &HashMap<String, String>,
) -> ReconstructedBudgetData {
    let mut op_kind_by_id: HashMap<&str, &str> = HashMap::with_capacity(ops_raw.len());
    let mut valid_op_ids: HashSet<&str> = HashSet::with_capacity(ops_raw.len());
    for (op_id, _, cmd_kind, ..) in ops_raw {
        op_kind_by_id.insert(op_id.as_str(), cmd_kind.as_str());
        valid_op_ids.insert(op_id.as_str());
    }

    let mut tx_op_ids: HashSet<&str> = HashSet::new();
    for op_id in tx_for_op.keys() {
        tx_op_ids.insert(op_id.as_str());
    }
    for (_, _, _, op_id) in links_raw {
        tx_op_ids.insert(op_id.as_str());
    }

    let mut settlement_op_ids: HashSet<&str> = HashSet::new();
    for (_, _, _, _, _, op_id, _) in settlements_raw {
        settlement_op_ids.insert(op_id.as_str());
    }

    let mut transfer_or_tx_movement_ops: HashSet<(&str, &str)> = HashSet::new();
    for (_, _, pool_id, op_id, kind_s, _, _, _) in movements_raw {
        if matches!(
            kind_s.as_str(),
            "transferIn" | "transferOut" | "consume" | "release"
        ) {
            transfer_or_tx_movement_ops.insert((op_id.as_str(), pool_id.as_str()));
        }
    }

    let mut postings_by_pool: HashMap<&str, Vec<&GrdbPostingRow>> = HashMap::new();
    let mut posting_delta_by_pool_op: HashMap<(&str, &str), i128> = HashMap::new();
    for p in postings_raw {
        postings_by_pool.entry(p.2.as_str()).or_default().push(p);
        let entry = posting_delta_by_pool_op
            .entry((p.2.as_str(), p.1.as_str()))
            .or_insert(0);
        *entry = entry.saturating_add(i128::from(p.3));
    }

    let mut changes_by_budget: HashMap<&str, Vec<&GrdbBudgetChangeRow>> = HashMap::new();
    for ch in budget_changes_raw {
        changes_by_budget.entry(ch.1.as_str()).or_default().push(ch);
    }

    let max_business = i128::from(Money::MAX_BUSINESS_AMOUNT.cents());
    let mut amounts: HashMap<String, i64> = HashMap::with_capacity(budgets_raw.len());
    let mut changes: Vec<BudgetChange> = Vec::new();
    let mut seen_change_ids: HashSet<String> = HashSet::new();
    let mut import_warnings: Vec<String> = Vec::new();

    for (bid, bname, pool_id, start_s, end_s, _, _, _, _) in budgets_raw {
        let fallback_range = LedgerDate::parse(start_s)
            .ok()
            .zip(LedgerDate::parse(end_s).ok())
            .and_then(|(s, e)| DateRange::new(s, e).ok())
            .unwrap_or_else(|| {
                let d = LedgerDate::new(1970, 1, 1).expect("epoch date valid");
                DateRange::new(d, d).expect("epoch range valid")
            });

        let pool_postings = postings_by_pool
            .get(pool_id.as_str())
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        // Classify postings for this budget pool.
        let mut quota_posting_sum: i128 = 0;
        let mut quota_posting_ops: HashSet<&str> = HashSet::new();
        let mut quota_create_sum: i128 = 0;
        let mut unknown_posting_sum: i128 = 0;
        let mut saw_unknown_op = false;

        for (_, op_id, _, delta, _, _, settle_id) in pool_postings {
            let role = classify_op_for_budget_pool(
                op_id.as_str(),
                op_kind_by_id.get(op_id.as_str()).copied(),
                settle_id.is_some(),
                &tx_op_ids,
                &settlement_op_ids,
                &transfer_or_tx_movement_ops,
                pool_id.as_str(),
            );
            match role {
                OpPoolRole::QuotaCreate => {
                    quota_posting_sum = quota_posting_sum.saturating_add(i128::from(*delta));
                    quota_create_sum = quota_create_sum.saturating_add(i128::from(*delta));
                    quota_posting_ops.insert(op_id.as_str());
                }
                OpPoolRole::QuotaModify => {
                    quota_posting_sum = quota_posting_sum.saturating_add(i128::from(*delta));
                    quota_posting_ops.insert(op_id.as_str());
                }
                OpPoolRole::NonQuota => {}
                OpPoolRole::Unknown => {
                    saw_unknown_op = true;
                    unknown_posting_sum = unknown_posting_sum.saturating_add(i128::from(*delta));
                }
            }
        }

        let b_changes = changes_by_budget
            .get(bid.as_str())
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let mut running_amount: Option<i128> = None;
        let mut running_name = bname.clone();
        let mut running_range = fallback_range;
        let mut covered_quota_ops: HashSet<&str> = HashSet::new();
        let mut omitted_creation_count: usize = 0;
        let mut unconvertible_change_count: usize = 0;
        let mut inferred_field_count: usize = 0;

        for (cid, _, before_raw, after_raw, note_raw, changed_at, op_id_opt) in b_changes {
            let before = match parse_budget_snapshot_json(before_raw.as_deref()) {
                Ok(b) => b,
                Err(()) => {
                    unconvertible_change_count += 1;
                    continue;
                }
            };
            let after = match parse_budget_snapshot_json(after_raw.as_deref()) {
                Ok(a) => a,
                Err(()) => {
                    unconvertible_change_count += 1;
                    continue;
                }
            };
            let op_role = op_id_opt
                .as_deref()
                .and_then(|oid| op_kind_by_id.get(oid).copied())
                .map(|kind| {
                    let norm = normalize_command_kind(kind);
                    if matches!(norm.as_str(), "createbudget" | "budgetcreate") {
                        OpPoolRole::QuotaCreate
                    } else {
                        OpPoolRole::QuotaModify
                    }
                });
            let before_is_empty = before_raw
                .as_deref()
                .map(str::trim)
                .is_none_or(|s| s.is_empty());
            let note_is_create = note_raw
                .as_deref()
                .is_some_and(|n| n.trim().eq_ignore_ascii_case("create"));
            let is_creation_row = op_role == Some(OpPoolRole::QuotaCreate)
                || note_is_create
                || (before_is_empty
                    && running_amount.is_none()
                    && op_role != Some(OpPoolRole::QuotaModify));

            if is_creation_row {
                if let Some(oid) = op_id_opt.as_deref() {
                    covered_quota_ops.insert(oid);
                }
                let op_posting_delta = op_id_opt.as_deref().and_then(|oid| {
                    posting_delta_by_pool_op
                        .get(&(pool_id.as_str(), oid))
                        .copied()
                });
                let created_amt = after
                    .amount_cents
                    .or(after.amount_delta)
                    .or(op_posting_delta);
                if let Some(a) = created_amt {
                    if a > 0 && a <= max_business {
                        running_amount = Some(a);
                    }
                }
                if let Some(n) = after.name {
                    running_name = n;
                }
                if after.start_date.is_some() || after.end_date.is_some() {
                    let s = after
                        .start_date
                        .as_deref()
                        .and_then(|x| LedgerDate::parse(x).ok())
                        .unwrap_or_else(|| running_range.start());
                    let e = after
                        .end_date
                        .as_deref()
                        .and_then(|x| LedgerDate::parse(x).ok())
                        .unwrap_or_else(|| running_range.end_inclusive());
                    if let Ok(r) = DateRange::new(s, e) {
                        running_range = r;
                    }
                }
                omitted_creation_count += 1;
                continue;
            }

            // Modification row: requires valid operation_id and positive old/new amounts.
            let Some(op_id) = op_id_opt.as_deref().filter(|id| valid_op_ids.contains(id)) else {
                unconvertible_change_count += 1;
                continue;
            };
            let op_posting_delta = posting_delta_by_pool_op
                .get(&(pool_id.as_str(), op_id))
                .copied();
            let old_amt = before.amount_cents.or(running_amount).or(
                if quota_create_sum > 0 && quota_create_sum <= max_business {
                    Some(quota_create_sum)
                } else {
                    None
                },
            );
            let Some(old_amt_v) = old_amt else {
                unconvertible_change_count += 1;
                continue;
            };
            let new_amt_v = after
                .amount_cents
                .or_else(|| after.amount_delta.map(|d| old_amt_v.saturating_add(d)))
                .or_else(|| {
                    if matches!(
                        classify_op_for_budget_pool(
                            op_id,
                            op_kind_by_id.get(op_id).copied(),
                            false,
                            &tx_op_ids,
                            &settlement_op_ids,
                            &transfer_or_tx_movement_ops,
                            pool_id.as_str(),
                        ),
                        OpPoolRole::QuotaCreate | OpPoolRole::QuotaModify
                    ) {
                        op_posting_delta.map(|d| old_amt_v.saturating_add(d))
                    } else {
                        None
                    }
                })
                .unwrap_or(old_amt_v);

            if old_amt_v <= 0
                || new_amt_v <= 0
                || old_amt_v > max_business
                || new_amt_v > max_business
            {
                unconvertible_change_count += 1;
                continue;
            }

            let mut inferred_here = false;
            let old_name = before.name.unwrap_or_else(|| {
                inferred_here = true;
                running_name.clone()
            });
            let new_name = after.name.unwrap_or_else(|| {
                inferred_here = true;
                old_name.clone()
            });
            let old_start = before
                .start_date
                .as_deref()
                .and_then(|x| LedgerDate::parse(x).ok())
                .unwrap_or_else(|| {
                    inferred_here = true;
                    running_range.start()
                });
            let old_end = before
                .end_date
                .as_deref()
                .and_then(|x| LedgerDate::parse(x).ok())
                .unwrap_or_else(|| {
                    inferred_here = true;
                    running_range.end_inclusive()
                });
            let new_start = after
                .start_date
                .as_deref()
                .and_then(|x| LedgerDate::parse(x).ok())
                .unwrap_or_else(|| {
                    inferred_here = true;
                    old_start
                });
            let new_end = after
                .end_date
                .as_deref()
                .and_then(|x| LedgerDate::parse(x).ok())
                .unwrap_or_else(|| {
                    inferred_here = true;
                    old_end
                });

            let (Ok(old_range), Ok(new_range)) = (
                DateRange::new(old_start, old_end),
                DateRange::new(new_start, new_end),
            ) else {
                unconvertible_change_count += 1;
                continue;
            };

            if seen_change_ids.contains(cid) {
                unconvertible_change_count += 1;
                continue;
            }
            seen_change_ids.insert(cid.clone());
            covered_quota_ops.insert(op_id);
            if inferred_here {
                inferred_field_count += 1;
            }
            changes.push(BudgetChange {
                id: cid.clone(),
                budget_id: bid.clone(),
                operation_id: op_id.to_owned(),
                old_name: old_name.clone(),
                new_name: new_name.clone(),
                old_amount: Money::from_cents(old_amt_v as i64),
                new_amount: Money::from_cents(new_amt_v as i64),
                old_range,
                new_range,
                changed_at: *changed_at,
            });
            running_amount = Some(new_amt_v);
            running_name = new_name;
            running_range = new_range;
        }

        // Priority 1: derived from budget_changes chain (reconciled against uncovered quota postings).
        // Priority 2: quota-only postings sum (never refunds, income, transfers, or settlements).
        // Priority 3: unknown non-tx/non-transfer/non-settlement postings sum.
        let has_uncovered_quota_ops = quota_posting_ops
            .iter()
            .any(|oid| !covered_quota_ops.contains(oid));
        let resolved_amount: i64 = if let Some(a) =
            running_amount.filter(|v| *v > 0 && *v <= max_business)
        {
            if has_uncovered_quota_ops
                && quota_posting_sum > 0
                && quota_posting_sum <= max_business
                && running_amount != Some(quota_posting_sum)
            {
                import_warnings.push(format!(
                        "预算「{bname}」存在缺少或无法转换变更记录的额度调整操作，已按预算额度分录恢复最终额度，部分历史明细缺失。"
                    ));
                quota_posting_sum as i64
            } else {
                a as i64
            }
        } else if quota_posting_sum > 0 && quota_posting_sum <= max_business {
            if quota_posting_ops.len() > 1 && b_changes.is_empty() {
                import_warnings.push(format!(
                    "预算「{bname}」在源备份中缺少变更历史记录，已按预算额度分录恢复最终额度，历史明细无法完整还原。"
                ));
            }
            quota_posting_sum as i64
        } else if saw_unknown_op && unknown_posting_sum > 0 && unknown_posting_sum <= max_business {
            import_warnings.push(format!(
                "预算「{bname}」缺少明确额度变更记录，已排除交易/退款/转账/结转后估算初始额度，请核对。"
            ));
            unknown_posting_sum as i64
        } else {
            import_warnings.push(format!(
                "预算「{bname}」在源备份中缺少可恢复的原始额度数据，已暂设为 0.01 元，请在核对后手动调整。"
            ));
            1
        };

        if omitted_creation_count > 0 {
            import_warnings.push(format!(
                "预算「{bname}」的 {omitted_creation_count} 条创建快照已折算为原始额度（Windows 变更历史仅记录创建后的修改）。"
            ));
        }
        if unconvertible_change_count > 0 {
            import_warnings.push(format!(
                "预算「{bname}」有 {unconvertible_change_count} 条源端变更记录缺少必要字段或无法无损转换，未写入变更历史。"
            ));
        }
        if inferred_field_count > 0 {
            import_warnings.push(format!(
                "预算「{bname}」有 {inferred_field_count} 条变更记录缺少部分名称或起止日期，已按上下文推断补齐。"
            ));
        }

        amounts.insert(bid.clone(), resolved_amount);
    }

    ReconstructedBudgetData {
        amounts,
        changes,
        import_warnings,
    }
}

fn build_tx_for_op_map(
    ops_raw: &[GrdbOpRow],
    links_raw: &[GrdbLinkRow],
) -> HashMap<String, String> {
    let mut tx_for_op: HashMap<String, String> = HashMap::new();
    for (op_id, _, _, _, _, _, _, res_json) in ops_raw {
        if let Ok(parsed) = serde_json::from_str::<GrdbOperationResultSummary>(res_json) {
            if parsed.created_transaction_ids.len() == 1 {
                tx_for_op.insert(op_id.clone(), parsed.created_transaction_ids[0].clone());
            }
        }
    }
    let mut unique_link_by_op: HashMap<&str, Option<&str>> = HashMap::new();
    for (expense_id, _, _, op_id) in links_raw {
        unique_link_by_op
            .entry(op_id.as_str())
            .and_modify(|cur| {
                if *cur != Some(expense_id.as_str()) {
                    *cur = None;
                }
            })
            .or_insert(Some(expense_id.as_str()));
    }
    for (op_id, exp_opt) in unique_link_by_op {
        if let Some(exp_id) = exp_opt {
            tx_for_op
                .entry(op_id.to_owned())
                .or_insert_with(|| exp_id.to_owned());
        }
    }
    tx_for_op
}

/// Inspects a verified GRDB v5 database read-only and returns any non-lossless import warnings
/// (matching `import_grdb_to_windows_encrypted_with_report` verbatim).
pub fn inspect_grdb_import_warnings(grdb_db: &SqlCipherDatabase) -> Result<Vec<String>, DataError> {
    let read_tx = grdb_db.begin_read()?;
    let src = read_tx.connection();
    let has_win_meta: bool = src
        .query_row(
            "SELECT 1 FROM settings WHERE key = ?1",
            params![WINDOWS_META_SETTING_KEY],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if has_win_meta {
        read_tx.finish()?;
        return Ok(Vec::new());
    }

    let budgets_raw: Vec<GrdbBudgetRow> = {
        let mut stmt = src.prepare(
            "SELECT id, name, pool_id, start_date, end_date, status, lifecycle_generation, \
                    CAST(created_at AS INTEGER), CAST(updated_at AS INTEGER) \
             FROM budgets ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let ops_raw: Vec<GrdbOpRow> = {
        let mut stmt = src.prepare(
            "SELECT id, idempotency_key, command_kind, command_fingerprint, audit_summary, \
                    result_revision, CAST(recorded_at AS INTEGER), result_summary \
             FROM operations ORDER BY result_revision ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let links_raw: Vec<GrdbLinkRow> = {
        let mut stmt = src.prepare(
            "SELECT expense_id, budget_id, deducted_amount_cents, operation_id \
             FROM expense_budget_links ORDER BY expense_id ASC, budget_id ASC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let postings_raw: Vec<GrdbPostingRow> = {
        let mut stmt = src.prepare(
            "SELECT id, operation_id, pool_id, delta_cents, CAST(created_at AS INTEGER), effective_date, settlement_id \
             FROM postings ORDER BY rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let movements_raw: Vec<GrdbMovementRow> = {
        let mut stmt = src.prepare(
            "SELECT id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date, source_movement_id \
             FROM lot_movements ORDER BY rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let settlements_raw: Vec<(String, String, i64, i64, i64, String, i64)> = {
        let mut stmt = src.prepare(
            "SELECT id, budget_id, lifecycle_generation, target_amount_cents, carried_amount_cents, \
                    operation_id, CAST(created_at AS INTEGER) \
             FROM budget_settlements ORDER BY rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let budget_changes_raw: Vec<GrdbBudgetChangeRow> = {
        let mut stmt = src.prepare(
            "SELECT bc.id, bc.budget_id, bc.before_value, bc.after_value, bc.note, \
                    CAST(bc.changed_at AS INTEGER), bc.operation_id \
             FROM budget_changes bc \
             LEFT JOIN operations o ON o.id = bc.operation_id \
             ORDER BY COALESCE(o.result_revision, 0) ASC, CAST(bc.changed_at AS INTEGER) ASC, bc.rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    read_tx.finish()?;

    let tx_for_op = build_tx_for_op_map(&ops_raw, &links_raw);
    let reconstructed = reconstruct_grdb_budgets_and_changes(
        &budgets_raw,
        &ops_raw,
        &links_raw,
        &postings_raw,
        &movements_raw,
        &settlements_raw,
        &budget_changes_raw,
        &tx_for_op,
    );
    Ok(reconstructed.import_warnings)
}

/// Imports a verified GRDB v5 (macOS/Android or Windows-exported) encrypted database into a
/// Windows v5 SQLCipher database encrypted with `RawHex(target_dek)`.
pub fn import_grdb_to_windows_encrypted(
    grdb_db: &SqlCipherDatabase,
    dest_path: &Path,
    target_dek: &Dek,
    now_unix: i64,
) -> Result<abacus_core::application::BackupSummary, DataError> {
    import_grdb_to_windows_encrypted_with_report(grdb_db, dest_path, target_dek, now_unix)
        .map(|r| r.summary)
}

/// Imports a verified GRDB v5 encrypted database and returns both the backup summary and any
/// explicit warnings for non-lossless or missing source history (N8).
pub fn import_grdb_to_windows_encrypted_with_report(
    grdb_db: &SqlCipherDatabase,
    dest_path: &Path,
    target_dek: &Dek,
    now_unix: i64,
) -> Result<GrdbImportReport, DataError> {
    let _ = validate_grdb_database(grdb_db)?;
    if dest_path.exists() {
        return Err(DataError::InvalidInput(format!(
            "Windows restore destination already exists: {}",
            dest_path.display()
        )));
    }

    let read_tx = grdb_db.begin_read()?;
    let src = read_tx.connection();

    let win_meta_raw: Option<String> = src
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            params![WINDOWS_META_SETTING_KEY],
            |r| r.get(0),
        )
        .optional()?;
    let win_meta: Option<WindowsBackupMeta> = win_meta_raw
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|e| {
            DataError::Core(CoreError::validation(
                codes::INVALID_BACKUP,
                format!("corrupt windows metadata in backup: {e}"),
            ))
        })?;

    let revision: i64 =
        src.query_row("SELECT revision FROM ledger_meta WHERE id = 1", [], |r| {
            r.get(0)
        })?;

    let categories_raw: Vec<(String, String, Option<i64>, Option<i64>)> = {
        let mut stmt = src.prepare(
            "SELECT id, name, CAST(deleted_at AS INTEGER), CAST(created_at AS INTEGER) \
             FROM categories ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let pools_raw: Vec<(String, String, Option<String>)> = {
        let mut stmt = src.prepare("SELECT id, kind, budget_id FROM pools ORDER BY id ASC")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let budgets_raw: Vec<GrdbBudgetRow> = {
        let mut stmt = src.prepare(
            "SELECT id, name, pool_id, start_date, end_date, status, lifecycle_generation, \
                    CAST(created_at AS INTEGER), CAST(updated_at AS INTEGER) \
             FROM budgets ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let ops_raw: Vec<GrdbOpRow> = {
        let mut stmt = src.prepare(
            "SELECT id, idempotency_key, command_kind, command_fingerprint, audit_summary, \
                    result_revision, CAST(recorded_at AS INTEGER), result_summary \
             FROM operations ORDER BY result_revision ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let txs_raw: Vec<GrdbTxRow> = {
        let mut stmt = src.prepare(
            "SELECT id, type, amount_cents, CAST(occurred_at AS INTEGER), accounting_date, \
                    CAST(recorded_at AS INTEGER), category_id, category_name_snapshot, \
                    original_expense_id, note, CAST(deleted_at AS INTEGER) \
             FROM transactions ORDER BY recorded_at ASC, id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
                r.get(10)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let links_raw: Vec<GrdbLinkRow> = {
        let mut stmt = src.prepare(
            "SELECT expense_id, budget_id, deducted_amount_cents, operation_id \
             FROM expense_budget_links ORDER BY expense_id ASC, budget_id ASC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let allocs_raw: Vec<(i64, String, String, i64)> = {
        let mut stmt = src.prepare(
            "SELECT id, income_id, target_pool, amount_cents \
             FROM income_allocations ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let postings_raw: Vec<GrdbPostingRow> = {
        let mut stmt = src.prepare(
            "SELECT id, operation_id, pool_id, delta_cents, CAST(created_at AS INTEGER), effective_date, settlement_id \
             FROM postings ORDER BY rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let lots_raw: Vec<(String, String, i64, String, Option<String>, String)> = {
        let mut stmt = src.prepare(
            "SELECT id, pool_id, original_amount_cents, origin_operation_id, parent_lot_id, issued_on \
             FROM fund_lots ORDER BY rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let movements_raw: Vec<GrdbMovementRow> = {
        let mut stmt = src.prepare(
            "SELECT id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date, source_movement_id \
             FROM lot_movements ORDER BY rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let settlements_raw: Vec<(String, String, i64, i64, i64, String, i64)> = {
        let mut stmt = src.prepare(
            "SELECT id, budget_id, lifecycle_generation, target_amount_cents, carried_amount_cents, \
                    operation_id, CAST(created_at AS INTEGER) \
             FROM budget_settlements ORDER BY rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let budget_changes_raw: Vec<GrdbBudgetChangeRow> = {
        let mut stmt = src.prepare(
            "SELECT bc.id, bc.budget_id, bc.before_value, bc.after_value, bc.note, \
                    CAST(bc.changed_at AS INTEGER), bc.operation_id \
             FROM budget_changes bc \
             LEFT JOIN operations o ON o.id = bc.operation_id \
             ORDER BY COALESCE(o.result_revision, 0) ASC, CAST(bc.changed_at AS INTEGER) ASC, bc.rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let settings_raw: Vec<(String, Option<String>, i64)> = {
        let mut stmt = src.prepare(
            "SELECT key, value, CAST(updated_at AS INTEGER) FROM settings ORDER BY key ASC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let recurring_rules_raw: Vec<GrdbRecurringRuleRow> = {
        let mut stmt = src.prepare(
            "SELECT id, name, template_json, is_enabled, CAST(next_run_at AS INTEGER) \
             FROM recurring_rules ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let recurring_occ_raw: Vec<GrdbRecurringOccurrenceRow> = {
        let mut stmt = src.prepare(
            "SELECT id, rule_id, occurrence_key, due_local_date, confirmed_transaction_id, status \
             FROM recurring_occurrences ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let trash_raw: Vec<(String, String, i64, i64)> = {
        let mut stmt = src.prepare(
            "SELECT group_id, member_refs, CAST(deleted_at AS INTEGER), CAST(purge_after AS INTEGER) \
             FROM trash_groups ORDER BY deleted_at ASC, group_id ASC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    read_tx.finish()?;

    // Build posting -> transaction_id map from GRDB operations.result_summary (with link fallback)
    let tx_for_op = build_tx_for_op_map(&ops_raw, &links_raw);

    // N8: Reconstruct budgets.amount_cents & budget_changes semantically when importing
    // pure macOS/Android backups (never count refunds, income allocations, transfers, or settlements).
    let reconstructed_budgets = if win_meta.is_none() {
        Some(reconstruct_grdb_budgets_and_changes(
            &budgets_raw,
            &ops_raw,
            &links_raw,
            &postings_raw,
            &movements_raw,
            &settlements_raw,
            &budget_changes_raw,
            &tx_for_op,
        ))
    } else {
        None
    };
    let import_warnings: Vec<String> = reconstructed_budgets
        .as_ref()
        .map(|r| r.import_warnings.clone())
        .unwrap_or_default();

    let mut dst_db = SqlCipherDatabase::open_with_options(
        dest_path,
        target_dek,
        SqlCipherKeyMode::RawHex,
        true,
        false,
        true,
    )?;
    LedgerSchema::migrate(&mut dst_db, now_unix)?;

    let tx = dst_db.begin_immediate()?;
    // Clear seeded preset categories & singleton pools before inserting backup's exact rows.
    tx.execute_batch("DELETE FROM categories; DELETE FROM pools;")?;

    let (meta_created, meta_updated) = win_meta
        .as_ref()
        .map(|m| (m.meta_created_at, m.meta_updated_at))
        .unwrap_or((now_unix, now_unix));
    tx.execute(
        "UPDATE ledger_meta SET revision = ?1, schema_version = ?2, created_at = ?3, updated_at = ?4 WHERE id = 1",
        params![revision, SCHEMA_VERSION, meta_created, meta_updated],
    )?;

    for (idx, (id, name, deleted_at, created_at)) in categories_raw.iter().enumerate() {
        let (is_preset, sort_order) = win_meta
            .as_ref()
            .and_then(|m| m.category_meta.get(id).copied())
            .unwrap_or((false, (idx + 1) as i64));
        tx.execute(
            "INSERT INTO categories (id, name, is_preset, sort_order, created_at, deleted_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id,
                name,
                if is_preset { 1i64 } else { 0i64 },
                sort_order,
                created_at.unwrap_or(now_unix),
                deleted_at,
            ],
        )?;
    }

    let ops_to_insert: Vec<RawOperationRow> = if let Some(ref m) = win_meta {
        m.operations_raw.clone()
    } else {
        ops_raw
            .into_iter()
            .map(
                |(
                    id,
                    idempotency_key,
                    command_kind,
                    command_fingerprint,
                    summary,
                    res_rev,
                    rec_at,
                    _,
                )| {
                    RawOperationRow {
                        id,
                        idempotency_key,
                        command_kind,
                        command_fingerprint,
                        summary: summary.unwrap_or_default(),
                        result_revision: res_rev.max(1),
                        created_at: rec_at,
                    }
                },
            )
            .collect()
    };
    for op in &ops_to_insert {
        tx.execute(
            "INSERT INTO operations \
             (id, idempotency_key, command_kind, command_fingerprint, summary, result_revision, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                op.id,
                op.idempotency_key,
                op.command_kind,
                op.command_fingerprint,
                op.summary,
                op.result_revision,
                op.created_at,
            ],
        )?;
    }

    for (id, name, pool_id, start_s, end_s, status, gen_i64, created_at, updated_at) in &budgets_raw
    {
        let amount_cents = win_meta
            .as_ref()
            .and_then(|m| m.budget_amounts.get(id).copied())
            .or_else(|| {
                reconstructed_budgets
                    .as_ref()
                    .and_then(|r| r.amounts.get(id).copied())
            })
            .unwrap_or(1)
            .max(1);
        let (c_at, u_at) = win_meta
            .as_ref()
            .and_then(|m| m.budget_timestamps.get(id).copied())
            .unwrap_or((
                created_at.unwrap_or(now_unix),
                updated_at.unwrap_or(now_unix),
            ));
        tx.execute(
            "INSERT INTO budgets \
             (id, pool_id, name, amount_cents, start_date, end_date, status, lifecycle_generation, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![id, pool_id, name, amount_cents, start_s, end_s, status, (*gen_i64).max(1), c_at, u_at],
        )?;
    }

    for (id, kind, budget_id) in &pools_raw {
        tx.execute(
            "INSERT INTO pools (id, kind, budget_id) VALUES (?1, ?2, ?3)",
            params![id, kind, budget_id],
        )?;
    }

    let valid_cat_ids: BTreeSet<&str> = categories_raw.iter().map(|(id, ..)| id.as_str()).collect();
    for is_refund in [false, true] {
        for (id, kind, amt, occ_at, acc_date, rec_at, cat_id, cat_snap, orig_exp, note, del_at) in
            txs_raw
                .iter()
                .filter(|row| (row.1 == "refund") == is_refund)
        {
            let safe_cat_id = cat_id.as_deref().filter(|cid| valid_cat_ids.contains(cid));
            let safe_cat_snap = cat_snap
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(abacus_core::domain::UNCATEGORIZED_LABEL);
            tx.execute(
                "INSERT INTO transactions \
                 (id, type, amount_cents, occurred_at, accounting_date, recorded_at, \
                  category_id, category_name_snapshot, original_expense_id, note, deleted_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    id,
                    kind,
                    amt,
                    occ_at,
                    acc_date,
                    rec_at,
                    safe_cat_id,
                    safe_cat_snap,
                    orig_exp,
                    note.as_deref().unwrap_or(""),
                    del_at,
                ],
            )?;
        }
    }

    for (expense_id, budget_id, deducted, _) in &links_raw {
        tx.execute(
            "INSERT INTO expense_budget_links (expense_id, budget_id, deducted_amount_cents) \
             VALUES (?1, ?2, ?3)",
            params![expense_id, budget_id, deducted],
        )?;
    }

    if let Some(ref m) = win_meta {
        for alloc in &m.income_allocations {
            tx.execute(
                "INSERT INTO income_allocations (id, income_id, target_pool_id, amount_cents) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    alloc.id,
                    alloc.income_id,
                    alloc.target_pool_id,
                    alloc.amount.cents()
                ],
            )?;
        }
    } else {
        for (id, income_id, target_pool, amount_cents) in &allocs_raw {
            tx.execute(
                "INSERT INTO income_allocations (id, income_id, target_pool_id, amount_cents) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    format!("alloc-grdb-{id}"),
                    income_id,
                    target_pool,
                    amount_cents
                ],
            )?;
        }
    }

    for (id, op_id, pool_id, delta_cents, created_at, eff_date, _) in &postings_raw {
        if *delta_cents == 0 {
            continue;
        }
        let tx_id = win_meta
            .as_ref()
            .and_then(|m| m.posting_tx_ids.get(id).map(String::as_str))
            .or_else(|| tx_for_op.get(op_id).map(String::as_str));
        let c_at = created_at.unwrap_or_else(|| {
            LedgerDate::parse(eff_date)
                .map(|d| d.to_epoch_days() * 86_400 + 4 * 3600)
                .unwrap_or(now_unix)
        });
        tx.execute(
            "INSERT INTO postings (id, operation_id, pool_id, delta_cents, transaction_id, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, op_id, pool_id, delta_cents, tx_id, c_at],
        )?;
    }

    for (idx, (id, pool_id, initial_amt, origin_op_id, _parent_lot_id, issued_on)) in
        lots_raw.iter().enumerate()
    {
        let created_order = win_meta
            .as_ref()
            .and_then(|m| m.lot_orders.get(id).copied())
            .unwrap_or((idx + 1) as i64);
        let created_at = win_meta
            .as_ref()
            .and_then(|m| m.lot_created_at.get(id).copied())
            .unwrap_or_else(|| {
                LedgerDate::parse(issued_on)
                    .map(|d| d.to_epoch_days() * 86_400 + 4 * 3600)
                    .unwrap_or(now_unix)
            });
        tx.execute(
            "INSERT INTO fund_lots \
             (id, pool_id, origin_operation_id, parent_lot_id, initial_amount_cents, created_order, created_at) \
             VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6)",
            params![id, pool_id, origin_op_id, initial_amt, created_order, created_at],
        )?;
    }
    for (id, _, _, _, parent_lot_id, _) in &lots_raw {
        if let Some(ref pid) = parent_lot_id {
            tx.execute(
                "UPDATE fund_lots SET parent_lot_id = ?2 WHERE id = ?1",
                params![id, pid],
            )?;
        }
    }

    if let Some(ref m) = win_meta {
        for mv in &m.lot_movements {
            tx.execute(
                "INSERT INTO lot_movements \
                 (id, operation_id, pool_id, lot_id, kind, amount_cents, source_movement_id, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7)",
                params![
                    mv.id,
                    mv.operation_id,
                    mv.pool_id,
                    mv.lot_id,
                    mv.kind.as_str(),
                    mv.amount.cents(),
                    mv.created_at,
                ],
            )?;
        }
        for mv in &m.lot_movements {
            if let Some(ref src_id) = mv.source_movement_id {
                tx.execute(
                    "UPDATE lot_movements SET source_movement_id = ?2 WHERE id = ?1",
                    params![mv.id, src_id],
                )?;
            }
        }
        for ch in &m.budget_changes {
            tx.execute(
                "INSERT INTO budget_changes \
                 (id, budget_id, operation_id, old_name, new_name, \
                  old_amount_cents, new_amount_cents, \
                  old_start_date, old_end_date, new_start_date, new_end_date, changed_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    ch.id,
                    ch.budget_id,
                    ch.operation_id,
                    ch.old_name,
                    ch.new_name,
                    ch.old_amount.cents(),
                    ch.new_amount.cents(),
                    ch.old_range.start().to_iso_string(),
                    ch.old_range.end_inclusive().to_iso_string(),
                    ch.new_range.start().to_iso_string(),
                    ch.new_range.end_inclusive().to_iso_string(),
                    ch.changed_at,
                ],
            )?;
        }
    } else {
        let valid_mv_ids: HashSet<&str> =
            movements_raw.iter().map(|(id, ..)| id.as_str()).collect();
        let mut deferred_mv_links: Vec<(&str, &str)> = Vec::new();
        for (id, lot_id, pool_id, op_id, kind_s, amt_cents, eff_date, src_mv_id) in &movements_raw {
            let safe_lot_id = if kind_s == "deficit" || kind_s == "compensate" {
                None
            } else {
                lot_id.as_deref()
            };
            let abs_amt = amt_cents.checked_abs().unwrap_or(*amt_cents).max(1);
            if let Some(s) = src_mv_id.as_deref().filter(|s| valid_mv_ids.contains(s)) {
                deferred_mv_links.push((id.as_str(), s));
            }
            let c_at = LedgerDate::parse(eff_date)
                .map(|d| d.to_epoch_days() * 86_400 + 4 * 3600)
                .unwrap_or(now_unix);
            tx.execute(
                "INSERT INTO lot_movements \
                 (id, operation_id, pool_id, lot_id, kind, amount_cents, source_movement_id, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7)",
                params![id, op_id, pool_id, safe_lot_id, kind_s, abs_amt, c_at],
            )?;
        }
        for (mv_id, src_id) in deferred_mv_links {
            tx.execute(
                "UPDATE lot_movements SET source_movement_id = ?2 WHERE id = ?1",
                params![mv_id, src_id],
            )?;
        }
        if let Some(ref r) = reconstructed_budgets {
            for ch in &r.changes {
                tx.execute(
                    "INSERT INTO budget_changes \
                     (id, budget_id, operation_id, old_name, new_name, \
                      old_amount_cents, new_amount_cents, \
                      old_start_date, old_end_date, new_start_date, new_end_date, changed_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![
                        ch.id,
                        ch.budget_id,
                        ch.operation_id,
                        ch.old_name,
                        ch.new_name,
                        ch.old_amount.cents(),
                        ch.new_amount.cents(),
                        ch.old_range.start().to_iso_string(),
                        ch.old_range.end_inclusive().to_iso_string(),
                        ch.new_range.start().to_iso_string(),
                        ch.new_range.end_inclusive().to_iso_string(),
                        ch.changed_at,
                    ],
                )?;
            }
        }
    }

    for (id, budget_id, gen_i64, target_c, carried_c, op_id, settled_at) in &settlements_raw {
        tx.execute(
            "INSERT INTO budget_settlements \
             (id, budget_id, lifecycle_generation, operation_id, target_amount_cents, carried_amount_cents, settled_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, budget_id, (*gen_i64).max(1), op_id, (*target_c).max(0), (*carried_c).max(0), settled_at],
        )?;
    }

    let valid_rule_ids: HashSet<&str> = recurring_rules_raw
        .iter()
        .map(|(id, ..)| id.as_str())
        .collect();
    let valid_tx_ids: HashSet<&str> = txs_raw.iter().map(|row| row.0.as_str()).collect();
    for (id, name, template_json, is_enabled, next_run_at) in &recurring_rules_raw {
        let fallback_ts = next_run_at.unwrap_or(now_unix);
        let (created_at, updated_at) = win_meta
            .as_ref()
            .and_then(|m| m.recurring_rule_timestamps.get(id).copied())
            .unwrap_or((fallback_ts, fallback_ts));
        let safe_tpl = template_json.as_deref().unwrap_or("{}");
        tx.execute(
            "INSERT INTO recurring_rules \
             (id, name, template_json, is_enabled, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id,
                name,
                safe_tpl,
                i64::from(*is_enabled != 0),
                created_at,
                updated_at
            ],
        )?;
    }
    for (id, rule_id, occ_key, due_local_date, confirmed_tx_id, status_raw) in &recurring_occ_raw {
        if !valid_rule_ids.contains(rule_id.as_str()) {
            continue;
        }
        let safe_status = match status_raw.trim() {
            "pending" | "recorded" | "skipped" | "failed" => status_raw.trim(),
            _ => "pending",
        };
        let safe_tx_id = confirmed_tx_id
            .as_deref()
            .filter(|tid| valid_tx_ids.contains(tid));
        let created_at = win_meta
            .as_ref()
            .and_then(|m| m.recurring_occurrence_created_at.get(id).copied())
            .unwrap_or_else(|| {
                LedgerDate::parse(due_local_date)
                    .map(|d| d.to_epoch_days() * 86_400 + 4 * 3600)
                    .unwrap_or(now_unix)
            });
        tx.execute(
            "INSERT OR IGNORE INTO recurring_occurrences \
             (id, rule_id, occurrence_key, status, transaction_id, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, rule_id, occ_key, safe_status, safe_tx_id, created_at],
        )?;
    }

    for (k, v, u) in &settings_raw {
        if k == WINDOWS_META_SETTING_KEY {
            continue;
        }
        if let Some(val) = v {
            tx.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![k, val, u],
            )?;
            if k == SECURITY_SETTINGS_KEY {
                if let Ok(parsed) = SecuritySettingsStore::decode_wire_json(val) {
                    let _ = SecuritySettingsStore::save_to_conn(&tx, &parsed, *u);
                }
            }
        }
    }

    for (gid, member_refs, del_at, purge_after) in &trash_raw {
        let converted = if win_meta.is_some() {
            member_refs.clone()
        } else {
            let parsed: Vec<GrdbTrashMemberWire> =
                serde_json::from_str(member_refs).unwrap_or_default();
            let mapped: Vec<TrashMemberRef> = parsed
                .into_iter()
                .filter_map(|m| {
                    let kind = match m.kind.as_str() {
                        "transaction" => TrashMemberKind::Transaction,
                        "budget" => TrashMemberKind::Budget,
                        _ => return None,
                    };
                    Some(TrashMemberRef { kind, id: m.id })
                })
                .collect();
            serde_json::to_string(&mapped).unwrap_or_else(|_| "[]".to_owned())
        };
        if converted != "[]" {
            tx.execute(
                "INSERT INTO trash_groups (group_id, member_refs, deleted_at, purge_after) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![gid, converted, del_at, purge_after],
            )?;
        }
    }

    tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
    tx.commit()?;

    let summary = validate_windows_database(&dst_db, now_unix)?;
    Ok(GrdbImportReport {
        summary,
        import_warnings,
    })
}
