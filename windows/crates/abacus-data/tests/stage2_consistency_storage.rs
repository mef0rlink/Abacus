use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::domain::LedgerDate;
use abacus_data::{
    import_grdb_to_windows_encrypted_with_report, inspect_grdb_import_warnings, Dek,
    EncryptedBackupService, SqlCipherDatabase, SqlCipherKeyMode, SqlCipherLedgerStore,
    GRDB_MIGRATIONS, PBKDF2_MIN_ITERATIONS, SCHEMA_VERSION,
};

const NOW: i64 = 1_791_518_400; // 2026-10-09T12:00:00+08:00

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "abacus-stage2-data-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const GRDB_FIXTURE_DDL: &str = r#"
CREATE TABLE ledger_meta (id INTEGER PRIMARY KEY CHECK (id = 1), revision INTEGER NOT NULL, schema_version INTEGER NOT NULL);
CREATE TABLE categories (id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, icon TEXT, deleted_at REAL, created_at REAL, updated_at REAL);
CREATE TABLE operations (id TEXT PRIMARY KEY NOT NULL, command_fingerprint TEXT NOT NULL, idempotency_key TEXT NOT NULL UNIQUE, command_kind TEXT NOT NULL, audit_summary TEXT, before_summary TEXT, after_summary TEXT, recorded_at REAL NOT NULL, result_revision INTEGER NOT NULL, result_summary TEXT NOT NULL);
CREATE TABLE budgets (id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, pool_id TEXT NOT NULL REFERENCES pools(id) DEFERRABLE INITIALLY DEFERRED, start_date TEXT NOT NULL, end_date TEXT NOT NULL, status TEXT NOT NULL, lifecycle_generation INTEGER NOT NULL DEFAULT 1, deleted_at REAL, created_at REAL, updated_at REAL);
CREATE TABLE pools (id TEXT PRIMARY KEY NOT NULL, kind TEXT NOT NULL, budget_id TEXT REFERENCES budgets(id) DEFERRABLE INITIALLY DEFERRED);
CREATE TABLE transactions (id TEXT PRIMARY KEY NOT NULL, type TEXT NOT NULL, amount_cents INTEGER NOT NULL, occurred_at REAL NOT NULL, accounting_date TEXT NOT NULL, recorded_at REAL NOT NULL, category_id TEXT, category_name_snapshot TEXT, original_expense_id TEXT REFERENCES transactions(id), note TEXT, revision INTEGER NOT NULL DEFAULT 1, deleted_at REAL);
CREATE TABLE expense_budget_links (expense_id TEXT NOT NULL REFERENCES transactions(id), budget_id TEXT NOT NULL REFERENCES budgets(id), deducted_amount_cents INTEGER NOT NULL, operation_id TEXT NOT NULL REFERENCES operations(id), PRIMARY KEY (expense_id, budget_id));
CREATE TABLE income_allocations (id INTEGER PRIMARY KEY AUTOINCREMENT, income_id TEXT NOT NULL REFERENCES transactions(id), target_pool TEXT NOT NULL REFERENCES pools(id), amount_cents INTEGER NOT NULL);
CREATE TABLE postings (id TEXT PRIMARY KEY NOT NULL, operation_id TEXT NOT NULL REFERENCES operations(id), pool_id TEXT NOT NULL REFERENCES pools(id), delta_cents INTEGER NOT NULL, effective_date TEXT NOT NULL, reverses_posting_id TEXT REFERENCES postings(id), settlement_id TEXT, created_at REAL);
CREATE TABLE fund_lots (id TEXT PRIMARY KEY NOT NULL, pool_id TEXT NOT NULL REFERENCES pools(id), original_amount_cents INTEGER NOT NULL, origin_operation_id TEXT NOT NULL REFERENCES operations(id), parent_lot_id TEXT REFERENCES fund_lots(id), settlement_id TEXT, issued_on TEXT NOT NULL);
CREATE TABLE lot_movements (id TEXT PRIMARY KEY NOT NULL, lot_id TEXT REFERENCES fund_lots(id), pool_id TEXT NOT NULL REFERENCES pools(id), operation_id TEXT NOT NULL REFERENCES operations(id), kind TEXT NOT NULL, amount_cents INTEGER NOT NULL, effective_date TEXT NOT NULL, posting_id TEXT REFERENCES postings(id), source_movement_id TEXT REFERENCES lot_movements(id), reverses_movement_id TEXT REFERENCES lot_movements(id), consumed_expense_id TEXT REFERENCES transactions(id), deficit_id TEXT);
CREATE TABLE budget_settlements (id TEXT PRIMARY KEY NOT NULL, budget_id TEXT NOT NULL REFERENCES budgets(id), lifecycle_generation INTEGER NOT NULL, target_amount_cents INTEGER NOT NULL, carried_amount_cents INTEGER NOT NULL DEFAULT 0, source_settlement_id TEXT REFERENCES budget_settlements(id), reverses_settlement_id TEXT REFERENCES budget_settlements(id), operation_id TEXT NOT NULL REFERENCES operations(id), created_at REAL NOT NULL, effective_date TEXT NOT NULL DEFAULT '1970-01-01', UNIQUE (budget_id, lifecycle_generation));
CREATE TABLE budget_changes (id TEXT PRIMARY KEY NOT NULL, budget_id TEXT NOT NULL REFERENCES budgets(id), before_value TEXT, after_value TEXT, note TEXT, changed_at REAL NOT NULL, operation_id TEXT REFERENCES operations(id));
CREATE TABLE recurring_rules (id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, cadence TEXT NOT NULL, next_run_at REAL, template_json TEXT, is_enabled INTEGER NOT NULL DEFAULT 1);
CREATE TABLE recurring_occurrences (id TEXT PRIMARY KEY NOT NULL, rule_id TEXT NOT NULL REFERENCES recurring_rules(id), occurrence_key TEXT NOT NULL, due_local_date TEXT NOT NULL, confirmed_transaction_id TEXT REFERENCES transactions(id), status TEXT NOT NULL, UNIQUE (rule_id, occurrence_key));
CREATE TABLE settings (key TEXT PRIMARY KEY NOT NULL, value TEXT, updated_at REAL NOT NULL);
CREATE TABLE trash_groups (group_id TEXT PRIMARY KEY NOT NULL, member_refs TEXT NOT NULL, deleted_at REAL NOT NULL, purge_after REAL NOT NULL);
CREATE TABLE grdb_migrations (identifier TEXT NOT NULL PRIMARY KEY);
"#;

fn create_synthetic_grdb(path: &std::path::Path, dek: &Dek) -> SqlCipherDatabase {
    let mut db = SqlCipherDatabase::open_with_options(
        path,
        dek,
        SqlCipherKeyMode::HexPassphrase,
        true,
        false,
        false,
    )
    .unwrap();
    let tx = db.begin_immediate().unwrap();
    tx.execute_batch(GRDB_FIXTURE_DDL).unwrap();
    for m in GRDB_MIGRATIONS {
        tx.execute("INSERT INTO grdb_migrations (identifier) VALUES (?1)", [m])
            .unwrap();
    }
    tx.execute(
        "INSERT INTO ledger_meta (id, revision, schema_version) VALUES (1, 7, ?1)",
        [SCHEMA_VERSION],
    )
    .unwrap();
    tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))
        .unwrap();
    tx.commit().unwrap();
    db
}

#[test]
fn n8_synthetic_grdb_excludes_refund_income_transfer_from_quota_and_roundtrips() {
    let dir = TempDir::new("n8-synthetic");
    let grdb_path = dir.0.join("src.db");
    let grdb_dek = Dek::generate();
    let mut grdb = create_synthetic_grdb(&grdb_path, &grdb_dek);
    let tx = grdb.begin_immediate().unwrap();

    // Pools + budget
    tx.execute_batch(
        "INSERT INTO pools (id, kind, budget_id) VALUES
            ('pool-savings', 'savings', NULL),
            ('pool-unallocated', 'unallocated', NULL),
            ('pool-b1', 'budget', 'b1');
         INSERT INTO budgets (id, name, pool_id, start_date, end_date, status, lifecycle_generation, created_at, updated_at) VALUES
            ('b1', '旅行预算', 'pool-b1', '2026-10-01', '2026-10-31', 'active', 1, 1791518400, 1791518500);
         INSERT INTO operations (id, command_fingerprint, idempotency_key, command_kind, recorded_at, result_revision, result_summary) VALUES
            ('op-1', 'fp1', 'k1', 'createBudget', 1791518400, 1, '{\"createdTransactionIDs\":[]}'),
            ('op-2', 'fp2', 'k2', 'updateBudget', 1791518410, 2, '{\"createdTransactionIDs\":[]}'),
            ('op-3', 'fp3', 'k3', 'recordIncome', 1791518420, 3, '{\"createdTransactionIDs\":[\"inc-1\"]}'),
            ('op-4', 'fp4', 'k4', 'transfer', 1791518430, 4, '{\"createdTransactionIDs\":[]}'),
            ('op-5', 'fp5', 'k5', 'transfer', 1791518440, 5, '{\"createdTransactionIDs\":[]}'),
            ('op-6', 'fp6', 'k6', 'recordExpense', 1791518450, 6, '{\"createdTransactionIDs\":[\"exp-1\"]}'),
            ('op-7', 'fp7', 'k7', 'recordRefund', 1791518460, 7, '{\"createdTransactionIDs\":[\"ref-1\"]}');
         INSERT INTO transactions (id, type, amount_cents, occurred_at, accounting_date, recorded_at, category_name_snapshot, original_expense_id, note) VALUES
            ('inc-1', 'income', 5000, 1791518420, '2026-10-09', 1791518420, '未分类', NULL, '奖金'),
            ('exp-1', 'expense', 4000, 1791518450, '2026-10-09', 1791518450, '未分类', NULL, '门票'),
            ('ref-1', 'refund', 500, 1791518460, '2026-10-09', 1791518460, '未分类', 'exp-1', '退差价');
         INSERT INTO expense_budget_links (expense_id, budget_id, deducted_amount_cents, operation_id) VALUES
            ('exp-1', 'b1', 4000, 'op-6');
         INSERT INTO income_allocations (income_id, target_pool, amount_cents) VALUES
            ('inc-1', 'pool-b1', 5000);
         INSERT INTO postings (id, operation_id, pool_id, delta_cents, effective_date, created_at) VALUES
            ('p1', 'op-1', 'pool-b1', 10000, '2026-10-09', 1791518400),
            ('p2', 'op-2', 'pool-b1', 5000, '2026-10-09', 1791518410),
            ('p3', 'op-3', 'pool-b1', 5000, '2026-10-09', 1791518420),
            ('p4s', 'op-4', 'pool-savings', -3000, '2026-10-09', 1791518430),
            ('p4b', 'op-4', 'pool-b1', 3000, '2026-10-09', 1791518430),
            ('p4seed', 'op-4', 'pool-savings', 3000, '2026-10-09', 1791518430),
            ('p5b', 'op-5', 'pool-b1', -1000, '2026-10-09', 1791518440),
            ('p5u', 'op-5', 'pool-unallocated', 1000, '2026-10-09', 1791518440),
            ('p6', 'op-6', 'pool-b1', -4000, '2026-10-09', 1791518450),
            ('p7', 'op-7', 'pool-b1', 500, '2026-10-09', 1791518460);
         INSERT INTO fund_lots (id, pool_id, original_amount_cents, origin_operation_id, parent_lot_id, issued_on) VALUES
            ('lot-1', 'pool-b1', 10000, 'op-1', NULL, '2026-10-09'),
            ('lot-2', 'pool-b1', 5000, 'op-2', NULL, '2026-10-09'),
            ('lot-3', 'pool-b1', 5000, 'op-3', NULL, '2026-10-09'),
            ('lot-s', 'pool-savings', 3000, 'op-4', NULL, '2026-10-09'),
            ('lot-4', 'pool-b1', 3000, 'op-4', 'lot-s', '2026-10-09'),
            ('lot-5', 'pool-unallocated', 1000, 'op-5', 'lot-1', '2026-10-09');
         INSERT INTO lot_movements (id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date, source_movement_id) VALUES
            ('m1', 'lot-1', 'pool-b1', 'op-1', 'issue', 10000, '2026-10-09', NULL),
            ('m2', 'lot-2', 'pool-b1', 'op-2', 'issue', 5000, '2026-10-09', NULL),
            ('m3', 'lot-3', 'pool-b1', 'op-3', 'issue', 5000, '2026-10-09', NULL),
            ('ms', 'lot-s', 'pool-savings', 'op-4', 'issue', 3000, '2026-10-09', NULL),
            ('m4o', 'lot-s', 'pool-savings', 'op-4', 'transferOut', -3000, '2026-10-09', NULL),
            ('m4i', 'lot-4', 'pool-b1', 'op-4', 'transferIn', 3000, '2026-10-09', 'm4o'),
            ('m5o', 'lot-1', 'pool-b1', 'op-5', 'transferOut', -1000, '2026-10-09', NULL),
            ('m5i', 'lot-5', 'pool-unallocated', 'op-5', 'transferIn', 1000, '2026-10-09', 'm5o'),
            ('m6', 'lot-1', 'pool-b1', 'op-6', 'consume', -4000, '2026-10-09', NULL),
            ('m7', 'lot-1', 'pool-b1', 'op-7', 'release', 500, '2026-10-09', 'm6');
         INSERT INTO budget_changes (id, budget_id, before_value, after_value, note, changed_at, operation_id) VALUES
            ('chg-create', 'b1', NULL, '{\"name\":\"初始旅行\",\"amountDelta\":10000,\"startDate\":\"2026-10-01\",\"endDate\":\"2026-10-20\"}', 'create', 1791518400, 'op-1'),
            ('chg-update', 'b1', '{\"name\":\"初始旅行\",\"amountCents\":10000,\"startDate\":\"2026-10-01\",\"endDate\":\"2026-10-20\"}', '{\"name\":\"旅行预算\",\"amountDelta\":5000,\"startDate\":\"2026-10-01\",\"endDate\":\"2026-10-31\"}', 'edit', 1791518410, 'op-2');",
    )
    .unwrap();
    tx.commit().unwrap();

    let preview_warnings = inspect_grdb_import_warnings(&grdb).unwrap();
    let dst_path = dir.0.join("win.db");
    let dst_dek = Dek::generate();
    let report =
        import_grdb_to_windows_encrypted_with_report(&grdb, &dst_path, &dst_dek, NOW).unwrap();
    assert_eq!(report.import_warnings, preview_warnings);

    let win_db = SqlCipherDatabase::open_with_options(
        &dst_path,
        &dst_dek,
        SqlCipherKeyMode::RawHex,
        false,
        false,
        true,
    )
    .unwrap();
    let store = SqlCipherLedgerStore::from_database(win_db).unwrap();
    let view = store
        .query_budgets_view(LedgerDate::new(2026, 10, 9).unwrap())
        .unwrap();
    let b1 = view.budgets.iter().find(|b| b.summary.id == "b1").unwrap();
    assert_eq!(b1.summary.amount_cents, 15_000);
    assert_eq!(b1.summary.spent_cents, 3_500);
    assert_eq!(b1.summary.balance_cents, 18_500);
    assert_eq!(b1.summary.total_funded_cents, 22_000);

    let changes = store.query_budget_changes("b1", 10, 0).unwrap();
    assert_eq!(changes.total_count, 1);
    assert_eq!(changes.items[0].old_name, "初始旅行");
    assert_eq!(changes.items[0].new_name, "旅行预算");
    assert_eq!(changes.items[0].old_amount_cents, 10_000);
    assert_eq!(changes.items[0].new_amount_cents, 15_000);
    assert_eq!(changes.items[0].old_end_date.to_iso_string(), "2026-10-20");
    assert_eq!(changes.items[0].new_end_date.to_iso_string(), "2026-10-31");

    // Re-export to ABACUSB1 and re-import: must be 100% lossless with zero warnings
    let bkp_path = dir.0.join("reexport.abacusbackup");
    EncryptedBackupService::create(
        store.database(),
        "bkp-pw-1234",
        &bkp_path,
        &dir.0.join("tmp"),
        NOW,
        PBKDF2_MIN_ITERATIONS,
        |_| Ok(()),
    )
    .unwrap();
    let prepared =
        EncryptedBackupService::prepare(&bkp_path, "bkp-pw-1234", &dir.0.join("tmp2")).unwrap();
    assert!(
        prepared.import_warnings.is_empty(),
        "Windows roundtrip must have zero warnings, got {:?}",
        prepared.import_warnings
    );
    let grdb2 = prepared.open_payload_readonly().unwrap();
    let dst2_path = dir.0.join("win2.db");
    let dst2_dek = Dek::generate();
    let report2 =
        import_grdb_to_windows_encrypted_with_report(&grdb2, &dst2_path, &dst2_dek, NOW).unwrap();
    assert!(report2.import_warnings.is_empty());
    assert_eq!(report2.summary.revision, 7);
}

#[test]
fn n8_missing_and_unconvertible_budget_changes_report_explicit_warnings() {
    let dir = TempDir::new("n8-warnings");
    let grdb_path = dir.0.join("src.db");
    let grdb_dek = Dek::generate();
    let mut grdb = create_synthetic_grdb(&grdb_path, &grdb_dek);
    let tx = grdb.begin_immediate().unwrap();
    tx.execute_batch(
        "INSERT INTO pools (id, kind, budget_id) VALUES
            ('pool-savings', 'savings', NULL),
            ('pool-unallocated', 'unallocated', NULL),
            ('pool-b1', 'budget', 'b1');
         INSERT INTO budgets (id, name, pool_id, start_date, end_date, status, lifecycle_generation, created_at, updated_at) VALUES
            ('b1', '历史残缺预算', 'pool-b1', '2026-10-01', '2026-10-31', 'active', 1, 1791518400, 1791518400);
         INSERT INTO operations (id, command_fingerprint, idempotency_key, command_kind, recorded_at, result_revision, result_summary) VALUES
            ('op-1', 'fp1', 'k1', 'createBudget', 1791518400, 1, '{\"createdTransactionIDs\":[]}'),
            ('op-2', 'fp2', 'k2', 'updateBudget', 1791518410, 2, '{\"createdTransactionIDs\":[]}');
         INSERT INTO postings (id, operation_id, pool_id, delta_cents, effective_date, created_at) VALUES
            ('p1', 'op-1', 'pool-b1', 8000, '2026-10-09', 1791518400),
            ('p2', 'op-2', 'pool-b1', 2000, '2026-10-09', 1791518410);
         INSERT INTO fund_lots (id, pool_id, original_amount_cents, origin_operation_id, parent_lot_id, issued_on) VALUES
            ('lot-1', 'pool-b1', 8000, 'op-1', NULL, '2026-10-09'),
            ('lot-2', 'pool-b1', 2000, 'op-2', NULL, '2026-10-09');
         INSERT INTO lot_movements (id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date) VALUES
            ('m1', 'lot-1', 'pool-b1', 'op-1', 'issue', 8000, '2026-10-09'),
            ('m2', 'lot-2', 'pool-b1', 'op-2', 'issue', 2000, '2026-10-09');
         INSERT INTO budget_changes (id, budget_id, before_value, after_value, note, changed_at, operation_id) VALUES
            ('chg-corrupt', 'b1', '{bad-json', '{\"amountCents\":10000}', 'edit', 1791518410, NULL);",
    )
    .unwrap();
    tx.commit().unwrap();

    let dst_path = dir.0.join("win.db");
    let dst_dek = Dek::generate();
    let report =
        import_grdb_to_windows_encrypted_with_report(&grdb, &dst_path, &dst_dek, NOW).unwrap();
    assert!(!report.import_warnings.is_empty());
    assert!(report
        .import_warnings
        .iter()
        .any(|w| w.contains("无法无损转换")));

    let win_db = SqlCipherDatabase::open_with_options(
        &dst_path,
        &dst_dek,
        SqlCipherKeyMode::RawHex,
        false,
        false,
        true,
    )
    .unwrap();
    let store = SqlCipherLedgerStore::from_database(win_db).unwrap();
    let view = store
        .query_budgets_view(LedgerDate::new(2026, 10, 9).unwrap())
        .unwrap();
    let b1 = view.budgets.iter().find(|b| b.summary.id == "b1").unwrap();
    assert_eq!(b1.summary.amount_cents, 10_000);
}

#[test]
fn n8_delta_only_update_row_and_uncovered_quota_posting_reconciliation() {
    let dir = TempDir::new("n8-delta-uncovered");
    let grdb_path = dir.0.join("src.db");
    let grdb_dek = Dek::generate();
    let mut grdb = create_synthetic_grdb(&grdb_path, &grdb_dek);
    let tx = grdb.begin_immediate().unwrap();
    tx.execute_batch(
        "INSERT INTO pools (id, kind, budget_id) VALUES
            ('pool-savings', 'savings', NULL),
            ('pool-unallocated', 'unallocated', NULL),
            ('pool-b1', 'budget', 'b1'),
            ('pool-b2', 'budget', 'b2');
         INSERT INTO budgets (id, name, pool_id, start_date, end_date, status, lifecycle_generation, created_at, updated_at) VALUES
            ('b1', '增量调整预算', 'pool-b1', '2026-10-01', '2026-10-31', 'active', 1, 1791518400, 1791518410),
            ('b2', '漏记历史预算', 'pool-b2', '2026-10-01', '2026-10-31', 'active', 1, 1791518400, 1791518420);
         INSERT INTO operations (id, command_fingerprint, idempotency_key, command_kind, recorded_at, result_revision, result_summary) VALUES
            ('op-1', 'fp1', 'k1', 'createBudget', 1791518400, 1, '{\"createdTransactionIDs\":[]}'),
            ('op-2', 'fp2', 'k2', 'updateBudget', 1791518410, 2, '{\"createdTransactionIDs\":[]}'),
            ('op-3', 'fp3', 'k3', 'createBudget', 1791518400, 3, '{\"createdTransactionIDs\":[]}'),
            ('op-4', 'fp4', 'k4', 'updateBudget', 1791518420, 4, '{\"createdTransactionIDs\":[]}');
         INSERT INTO postings (id, operation_id, pool_id, delta_cents, effective_date, created_at) VALUES
            ('p1', 'op-1', 'pool-b1', 10000, '2026-10-09', 1791518400),
            ('p2', 'op-2', 'pool-b1', 2500, '2026-10-09', 1791518410),
            ('p3', 'op-3', 'pool-b2', 10000, '2026-10-09', 1791518400),
            ('p4', 'op-4', 'pool-b2', 3000, '2026-10-09', 1791518420);
         INSERT INTO fund_lots (id, pool_id, original_amount_cents, origin_operation_id, parent_lot_id, issued_on) VALUES
            ('lot-1', 'pool-b1', 10000, 'op-1', NULL, '2026-10-09'),
            ('lot-2', 'pool-b1', 2500, 'op-2', NULL, '2026-10-09'),
            ('lot-3', 'pool-b2', 10000, 'op-3', NULL, '2026-10-09'),
            ('lot-4', 'pool-b2', 3000, 'op-4', NULL, '2026-10-09');
         INSERT INTO lot_movements (id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date) VALUES
            ('m1', 'lot-1', 'pool-b1', 'op-1', 'issue', 10000, '2026-10-09'),
            ('m2', 'lot-2', 'pool-b1', 'op-2', 'issue', 2500, '2026-10-09'),
            ('m3', 'lot-3', 'pool-b2', 'op-3', 'issue', 10000, '2026-10-09'),
            ('m4', 'lot-4', 'pool-b2', 'op-4', 'issue', 3000, '2026-10-09');
         INSERT INTO budget_changes (id, budget_id, before_value, after_value, note, changed_at, operation_id) VALUES
            ('chg-b1-create', 'b1', NULL, '{\"amountDelta\":10000}', 'create', 1791518400, 'op-1'),
            ('chg-b1-delta', 'b1', NULL, '{\"amountDelta\":2500}', 'adjust', 1791518410, 'op-2'),
            ('chg-b2-create', 'b2', NULL, '{\"amountDelta\":10000}', 'create', 1791518400, 'op-3');",
    )
    .unwrap();
    tx.commit().unwrap();

    let dst_path = dir.0.join("win.db");
    let dst_dek = Dek::generate();
    let report =
        import_grdb_to_windows_encrypted_with_report(&grdb, &dst_path, &dst_dek, NOW).unwrap();
    assert!(report
        .import_warnings
        .iter()
        .any(|w| w.contains("漏记历史预算") && w.contains("部分历史明细缺失")));

    let win_db = SqlCipherDatabase::open_with_options(
        &dst_path,
        &dst_dek,
        SqlCipherKeyMode::RawHex,
        false,
        false,
        true,
    )
    .unwrap();
    let store = SqlCipherLedgerStore::from_database(win_db).unwrap();
    let view = store
        .query_budgets_view(LedgerDate::new(2026, 10, 9).unwrap())
        .unwrap();
    let b1 = view.budgets.iter().find(|b| b.summary.id == "b1").unwrap();
    let b2 = view.budgets.iter().find(|b| b.summary.id == "b2").unwrap();
    assert_eq!(b1.summary.amount_cents, 12_500);
    assert_eq!(b2.summary.amount_cents, 13_000);

    let b1_changes = store.query_budget_changes("b1", 10, 0).unwrap();
    assert_eq!(b1_changes.total_count, 1);
    assert_eq!(b1_changes.items[0].old_amount_cents, 10_000);
    assert_eq!(b1_changes.items[0].new_amount_cents, 12_500);
}
