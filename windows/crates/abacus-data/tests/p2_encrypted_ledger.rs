use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

use abacus_core::application::{LedgerCommand, LedgerCoordinator, LedgerStore};
use abacus_core::domain::{
    compute_period_summary, compute_pool_balance, compute_pool_deficit, ChangePlan,
    CreateBudgetInput, CreateCategoryInput, DateRange, DeleteCategoryInput, IncomeAllocationInput,
    LedgerDate, LedgerInvariants, Money, Posting, RecordExpenseInput, RecordIncomeInput,
    RecordRefundInput, RenameCategoryInput, TransactionTimestamps, UpdateBudgetInput,
    UNCATEGORIZED_LABEL,
};
use abacus_core::{codes, EXPECTED_PRESET_CATEGORIES};
use abacus_data::{
    DataError, Dek, LedgerSchema, SqlCipherDatabase, SqlCipherLedgerStore, ALL_TABLE_NAMES,
    SAVINGS_POOL_ID, SCHEMA_VERSION, UNALLOCATED_POOL_ID,
};

// Fixed fixture clock: 2026-09-22T12:00:00+08:00 == 2026-09-22T04:00:00Z
const FIXTURE_CLOCK_TS: i64 = 1_790_049_600;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("abacus-p2-{label}-{}-{id}", std::process::id()));
        if path.exists() {
            let _ = fs::remove_dir_all(&path);
        }
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn utf16le_bytes(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 2);
    for unit in s.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

fn assert_no_plaintext_in_dir(dir: &Path, markers: &[&str]) {
    let mut scanned = 0usize;
    for entry in fs::read_dir(dir).expect("read temp dir") {
        let path = entry.expect("dir entry").path();
        if !path.is_file() {
            continue;
        }
        let bytes = fs::read(&path).expect("read file bytes");
        scanned += 1;
        for marker in markers {
            assert!(
                !contains_subslice(&bytes, marker.as_bytes()),
                "UTF-8 marker '{marker}' leaked in {}",
                path.display()
            );
            let utf16 = utf16le_bytes(marker);
            assert!(
                !contains_subslice(&bytes, &utf16),
                "UTF-16LE marker '{marker}' leaked in {}",
                path.display()
            );
        }
    }
    assert!(scanned > 0, "expected at least one encrypted db file");
}

fn ts(date: &str, recorded_at: i64) -> TransactionTimestamps {
    let d = LedgerDate::parse(date).unwrap();
    TransactionTimestamps::new(recorded_at, d, recorded_at)
}

fn date_range(start: &str, end: &str) -> DateRange {
    DateRange::new(
        LedgerDate::parse(start).unwrap(),
        LedgerDate::parse(end).unwrap(),
    )
    .unwrap()
}

fn verify_invariants_and_counts(store: &mut SqlCipherLedgerStore) {
    let snap = store.load_snapshot().expect("load snapshot");
    LedgerInvariants::validate_snapshot(&snap).expect("snapshot invariants must hold");
}

#[test]
fn schema_v5_17_tables_indexes_idempotent_migration_and_downgrade_guard() {
    let dir = TempDir::new("schema-v5");
    let db_path = dir.path().join("ledger.db");
    let dek = Dek::generate();

    let mut db = SqlCipherDatabase::open(&db_path, &dek).expect("open encrypted db");
    let cipher_ver = db.cipher_version().expect("cipher_version");
    assert!(!cipher_ver.trim().is_empty());

    let foreign_keys: i64 = db
        .connection()
        .query_row("PRAGMA foreign_keys;", [], |r| r.get(0))
        .unwrap();
    let temp_store: i64 = db
        .connection()
        .query_row("PRAGMA temp_store;", [], |r| r.get(0))
        .unwrap();
    let journal_mode: String = db
        .connection()
        .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
        .unwrap();
    assert_eq!(foreign_keys, 1);
    assert_eq!(temp_store, 2); // MEMORY
    assert_eq!(journal_mode.to_lowercase(), "wal");

    LedgerSchema::migrate(&mut db, FIXTURE_CLOCK_TS).expect("initial migrate");
    assert_eq!(db.user_version().unwrap(), SCHEMA_VERSION);

    // Verify exact 17 table names exist
    let tables: BTreeSet<String> = {
        let mut stmt = db
            .connection()
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            )
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<BTreeSet<_>, _>>()
            .unwrap()
    };
    let expected_tables: BTreeSet<String> =
        ALL_TABLE_NAMES.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(tables, expected_tables);
    assert_eq!(tables.len(), 17);

    // Verify covering and singleton indexes exist
    let indexes: BTreeSet<String> = {
        let mut stmt = db
            .connection()
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'index' AND name NOT LIKE 'sqlite_%'",
            )
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<BTreeSet<_>, _>>()
            .unwrap()
    };
    for required_idx in [
        "idx_categories_active_name",
        "idx_pools_singleton_savings",
        "idx_pools_singleton_unallocated",
        "idx_transactions_accounting_date_type",
        "idx_transactions_original_expense_id",
        "idx_postings_pool_id",
        "idx_lot_movements_lot_id",
        "idx_lot_movements_source_movement_id",
        "idx_lot_movements_pool_id",
        "idx_expense_budget_links_budget_id",
        "idx_trash_groups_purge_after",
        "idx_fund_lots_pool_order",
        "idx_income_allocations_income_id",
        "idx_budget_changes_budget_id",
    ] {
        assert!(
            indexes.contains(required_idx),
            "missing required index {required_idx}"
        );
    }

    // Verify singleton pools & 10 preset categories
    let pool_count: i64 = db
        .connection()
        .query_row("SELECT count(*) FROM pools", [], |r| r.get(0))
        .unwrap();
    assert_eq!(pool_count, 2);

    let preset_names: Vec<String> = {
        let mut stmt = db
            .connection()
            .prepare("SELECT name FROM categories ORDER BY sort_order ASC")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(
        preset_names,
        EXPECTED_PRESET_CATEGORIES
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<Vec<_>>()
    );

    // Database-level CHECK / UNIQUE constraint enforcement
    assert!(db
        .connection()
        .execute(
            "INSERT INTO categories (id, name, is_preset, sort_order, created_at, deleted_at) \
             VALUES ('dup-cat-name', '餐饮', 0, 11, 1, NULL)",
            [],
        )
        .is_err());
    assert!(db
        .connection()
        .execute(
            "INSERT INTO pools (id, kind, budget_id) VALUES ('dup-sav', 'savings', NULL)",
            [],
        )
        .is_err());
    assert!(db
        .connection()
        .execute(
            "INSERT INTO budgets (id, pool_id, name, amount_cents, start_date, end_date, status, lifecycle_generation, created_at, updated_at) \
             VALUES ('bad-b', 'bad-p', '坏区间', 100, '2026-09-30', '2026-09-01', 'active', 1, 1, 1)",
            [],
        )
        .is_err());
    assert!(db
        .connection()
        .execute(
            "INSERT INTO transactions (id, type, amount_cents, occurred_at, accounting_date, recorded_at, category_id, category_name_snapshot, original_expense_id, note, deleted_at) \
             VALUES ('bad-tx', 'expense', 0, 1, '2026-09-22', 1, NULL, '未分类', NULL, '', NULL)",
            [],
        )
        .is_err());
    assert!(db
        .connection()
        .execute(
            "INSERT INTO transactions (id, type, amount_cents, occurred_at, accounting_date, recorded_at, category_id, category_name_snapshot, original_expense_id, note, deleted_at) \
             VALUES ('bad-ref', 'refund', 100, 1, '2026-09-22', 1, NULL, '未分类', NULL, '', NULL)",
            [],
        )
        .is_err());

    // Advance revision and verify re-entrant migration preserves revision and rows
    db.connection()
        .execute("UPDATE ledger_meta SET revision = 42 WHERE id = 1", [])
        .unwrap();
    LedgerSchema::migrate(&mut db, FIXTURE_CLOCK_TS + 100).expect("re-entrant migrate");
    let rev_after: i64 = db
        .connection()
        .query_row("SELECT revision FROM ledger_meta WHERE id = 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(rev_after, 42);

    // Schema downgrade guard: user_version = 6 must be rejected with BACKUP_INCOMPATIBLE
    db.set_user_version(6).expect("bump user_version to 6");
    let err = LedgerSchema::migrate(&mut db, FIXTURE_CLOCK_TS + 200).unwrap_err();
    match err {
        DataError::Core(core_err) => assert_eq!(core_err.code(), codes::BACKUP_INCOMPATIBLE),
        other => panic!("expected BACKUP_INCOMPATIBLE, got {other}"),
    }
    let from_db_err = match SqlCipherLedgerStore::from_database(db) {
        Ok(_) => panic!("from_database must reject newer schema"),
        Err(e) => e,
    };
    match from_db_err {
        DataError::Core(core_err) => assert_eq!(core_err.code(), codes::BACKUP_INCOMPATIBLE),
        other => panic!("expected BACKUP_INCOMPATIBLE, got {other}"),
    }
}

#[test]
fn scenarios_a_b_c_f_g_persisted_reopened_and_zero_plaintext() {
    let dir = TempDir::new("scenarios-abcfg");
    let db_path = dir.path().join("ledger.db");
    let dek = Dek::generate();
    let wrong_dek = Dek::generate();
    let today = LedgerDate::parse("2026-09-22").unwrap();

    let markers = [
        "私房菜聚餐备注_9821",
        "年度旅行基金_7731",
        "定制咖啡分类_6654",
        "跨月退货单号_5512",
        "工资拆分奖金_4409",
    ];

    {
        let store = SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_CLOCK_TS)
            .expect("open and migrate");
        let coord = LedgerCoordinator::new_unlocked(store);

        // Scenario A: Custom category + uncategorized expense + backfilled expense
        coord
            .execute(
                &LedgerCommand::CreateCategory(CreateCategoryInput {
                    operation_id: "op-cat-1".to_owned(),
                    category_id: "cat-coffee".to_owned(),
                    name: markers[2].to_owned(),
                    recorded_at: FIXTURE_CLOCK_TS + 1,
                }),
                "k-cat-1",
                false,
            )
            .unwrap();

        coord
            .execute(
                &LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: "op-exp-uncat".to_owned(),
                    transaction_id: "tx-uncat".to_owned(),
                    amount: Money::from_cents(1_500),
                    timestamps: ts("2026-09-20", FIXTURE_CLOCK_TS + 2),
                    category_id: None,
                    budget_ids: vec![],
                    note: "临时便利店".to_owned(),
                }),
                "k-exp-uncat",
                false,
            )
            .unwrap();

        // Scenario B: Overlapping budgets with full deduction (never prorated) + append-only update history
        coord
            .execute(
                &LedgerCommand::CreateBudget {
                    input: CreateBudgetInput {
                        operation_id: "op-b1".to_owned(),
                        budget_id: "b-month".to_owned(),
                        pool_id: "pool-b-month".to_owned(),
                        name: "九月生活".to_owned(),
                        amount: Money::from_cents(10_000),
                        range: date_range("2026-09-01", "2026-09-30"),
                        recorded_at: FIXTURE_CLOCK_TS + 3,
                    },
                    today,
                },
                "k-b1",
                false,
            )
            .unwrap();

        coord
            .execute(
                &LedgerCommand::CreateBudget {
                    input: CreateBudgetInput {
                        operation_id: "op-b2".to_owned(),
                        budget_id: "b-trip".to_owned(),
                        pool_id: "pool-b-trip".to_owned(),
                        name: markers[1].to_owned(),
                        amount: Money::from_cents(8_000),
                        range: date_range("2026-09-10", "2026-10-10"),
                        recorded_at: FIXTURE_CLOCK_TS + 4,
                    },
                    today,
                },
                "k-b2",
                false,
            )
            .unwrap();

        coord
            .execute(
                &LedgerCommand::UpdateBudget {
                    input: UpdateBudgetInput {
                        operation_id: "op-b1-upd".to_owned(),
                        budget_id: "b-month".to_owned(),
                        name: "九月生活费".to_owned(),
                        amount: Money::from_cents(12_000),
                        range: date_range("2026-09-01", "2026-09-30"),
                        unlink_out_of_range_expense_ids: vec![],
                        confirm_keep_out_of_range_expenses: false,
                        recorded_at: FIXTURE_CLOCK_TS + 5,
                    },
                    today,
                },
                "k-b1-upd",
                false,
            )
            .unwrap();

        // August expense linked to both budgets (full deduction from each)
        coord
            .execute(
                &LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: "op-exp-aug".to_owned(),
                    transaction_id: "tx-exp-aug".to_owned(),
                    amount: Money::from_cents(9_000),
                    timestamps: TransactionTimestamps::new(
                        FIXTURE_CLOCK_TS - 25 * 86_400,
                        LedgerDate::parse("2026-08-28").unwrap(),
                        FIXTURE_CLOCK_TS + 6,
                    ),
                    category_id: Some("cat-coffee".to_owned()),
                    budget_ids: vec!["b-month".to_owned(), "b-trip".to_owned()],
                    note: markers[0].to_owned(),
                }),
                "k-exp-aug",
                true, // b-trip overdrafts: 8000 - 9000 = -1000
            )
            .unwrap();

        // Scenario C: Verify unconfirmed overdraft is rejected before committing
        let overdraft_cmd = LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-exp-od".to_owned(),
            transaction_id: "tx-exp-od".to_owned(),
            amount: Money::from_cents(5_000),
            timestamps: ts("2026-09-22", FIXTURE_CLOCK_TS + 7),
            category_id: Some("cat-preset-01".to_owned()),
            budget_ids: vec!["b-month".to_owned()],
            note: "超支测试".to_owned(),
        });
        let rev_before = coord.current_revision().unwrap();
        let prep_od = coord.prepare(&overdraft_cmd).unwrap();
        assert!(prep_od.requires_confirmation());
        assert_eq!(
            coord.commit(&prep_od, "k-od", false).unwrap_err().code(),
            codes::CONFIRMATION_REQUIRED
        );
        assert_eq!(coord.current_revision().unwrap(), rev_before);
        coord.commit(&prep_od, "k-od", true).unwrap();

        // Scenario F: Split income prioritizes compensating deficit in b-month (-2000) & b-trip (-1000)
        coord
            .execute(
                &LedgerCommand::RecordIncome(RecordIncomeInput {
                    operation_id: "op-inc-1".to_owned(),
                    transaction_id: "tx-inc-1".to_owned(),
                    amount: Money::from_cents(10_000),
                    timestamps: ts("2026-09-22", FIXTURE_CLOCK_TS + 8),
                    category_id: None,
                    allocations: vec![
                        IncomeAllocationInput {
                            target_pool_id: "pool-b-month".to_owned(),
                            amount: Money::from_cents(3_000),
                        },
                        IncomeAllocationInput {
                            target_pool_id: "pool-b-trip".to_owned(),
                            amount: Money::from_cents(2_000),
                        },
                        IncomeAllocationInput {
                            target_pool_id: SAVINGS_POOL_ID.to_owned(),
                            amount: Money::from_cents(3_500),
                        },
                        IncomeAllocationInput {
                            target_pool_id: UNALLOCATED_POOL_ID.to_owned(),
                            amount: Money::from_cents(1_500),
                        },
                    ],
                    note: markers[4].to_owned(),
                }),
                "k-inc-1",
                false,
            )
            .unwrap();

        // Rename and soft-delete custom category BEFORE refunding the August expense
        coord
            .execute(
                &LedgerCommand::RenameCategory(RenameCategoryInput {
                    operation_id: "op-cat-ren".to_owned(),
                    category_id: "cat-coffee".to_owned(),
                    new_name: "已改名饮品".to_owned(),
                    recorded_at: FIXTURE_CLOCK_TS + 9,
                }),
                "k-cat-ren",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::DeleteCategory(DeleteCategoryInput {
                    operation_id: "op-cat-del".to_owned(),
                    category_id: "cat-coffee".to_owned(),
                    deleted_at: FIXTURE_CLOCK_TS + 10,
                }),
                "k-cat-del",
                false,
            )
            .unwrap();

        // Scenario G: Cross-month partial refund inherits original category snapshot & restores both budgets
        coord
            .execute(
                &LedgerCommand::RecordRefund(RecordRefundInput {
                    operation_id: "op-ref-1".to_owned(),
                    transaction_id: "tx-ref-1".to_owned(),
                    original_expense_id: "tx-exp-aug".to_owned(),
                    amount: Money::from_cents(4_000),
                    timestamps: ts("2026-09-22", FIXTURE_CLOCK_TS + 11),
                    note: markers[3].to_owned(),
                }),
                "k-ref-1",
                false,
            )
            .unwrap();

        // Over-refund must be rejected
        let bad_refund = LedgerCommand::RecordRefund(RecordRefundInput {
            operation_id: "op-ref-bad".to_owned(),
            transaction_id: "tx-ref-bad".to_owned(),
            original_expense_id: "tx-exp-aug".to_owned(),
            amount: Money::from_cents(5_001),
            timestamps: ts("2026-09-22", FIXTURE_CLOCK_TS + 12),
            note: "超额退款".to_owned(),
        });
        assert_eq!(
            coord
                .execute(&bad_refund, "k-ref-bad", false)
                .unwrap_err()
                .code(),
            codes::REFUND_EXCEEDS_EXPENSE
        );

        // Scan while DB + WAL/SHM are open
        assert_no_plaintext_in_dir(dir.path(), &markers);

        // Verify sanitized operations.summary contains no sensitive text
        let snap = coord.snapshot().unwrap();
        assert_eq!(snap.revision, 11);
        LedgerInvariants::validate_snapshot(&snap).expect("live snapshot valid");

        drop(coord);
    }

    // Wrong key must be rejected
    assert!(matches!(
        SqlCipherLedgerStore::open_and_migrate(&db_path, &wrong_dek, FIXTURE_CLOCK_TS),
        Err(DataError::InvalidKeyOrCorrupt)
    ));

    // Reopen with valid DEK and verify persisted facts, stats, and snapshots
    let mut reopened = SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_CLOCK_TS)
        .expect("reopen with valid dek");
    let snap = reopened.load_snapshot().expect("load reopened snapshot");
    assert_eq!(snap.revision, 11);
    LedgerInvariants::validate_snapshot(&snap).expect("reopened snapshot valid");

    // Check sanitized operations summaries & hashed command_fingerprint directly in DB
    {
        let mut stmt = reopened
            .database()
            .connection()
            .prepare("SELECT summary, command_fingerprint FROM operations")
            .unwrap();
        let rows: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(!rows.is_empty());
        for (summary, fp) in &rows {
            assert_eq!(
                fp.len(),
                64,
                "command_fingerprint must be 64-char SHA-256 hex"
            );
            assert!(
                fp.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
                "command_fingerprint must be lowercase hex"
            );
            assert!(
                !fp.contains(':'),
                "command_fingerprint must be hashed, not raw"
            );
            for marker in &markers {
                assert!(
                    !summary.contains(marker),
                    "operations.summary leaked marker '{marker}'"
                );
                assert!(
                    !fp.contains(marker),
                    "operations.command_fingerprint leaked marker '{marker}'"
                );
            }
        }
    }

    // Verify custom category sorts strictly after the 10 preset categories even after rename
    assert_eq!(snap.categories.len(), EXPECTED_PRESET_CATEGORIES.len() + 1);
    for (idx, preset_name) in EXPECTED_PRESET_CATEGORIES.iter().enumerate() {
        assert_eq!(snap.categories[idx].name, *preset_name);
    }
    assert_eq!(
        snap.categories[EXPECTED_PRESET_CATEGORIES.len()].id,
        "cat-coffee"
    );
    assert_eq!(
        snap.categories[EXPECTED_PRESET_CATEGORIES.len()].name,
        "已改名饮品"
    );

    // Verify uncategorized & category snapshots
    let uncat = snap
        .transactions
        .iter()
        .find(|t| t.id == "tx-uncat")
        .unwrap();
    assert_eq!(uncat.category_name_snapshot, UNCATEGORIZED_LABEL);
    let aug_exp = snap
        .transactions
        .iter()
        .find(|t| t.id == "tx-exp-aug")
        .unwrap();
    assert_eq!(aug_exp.category_name_snapshot, markers[2]);
    let refund = snap
        .transactions
        .iter()
        .find(|t| t.id == "tx-ref-1")
        .unwrap();
    assert_eq!(refund.category_name_snapshot, markers[2]);

    // Verify append-only budget change history
    assert_eq!(snap.budget_changes.len(), 1);
    assert_eq!(snap.budget_changes[0].old_amount, Money::from_cents(10_000));
    assert_eq!(snap.budget_changes[0].new_amount, Money::from_cents(12_000));

    // Verify pool balances & zero remaining deficit after income + refund
    // b-month: 12000 - 9000 - 5000 + 3000 + 4000 = 5000
    // b-trip:  8000 - 9000 + 2000 + 4000 = 5000
    assert_eq!(
        compute_pool_balance("pool-b-month", &snap.postings).unwrap(),
        Money::from_cents(5_000)
    );
    assert_eq!(
        compute_pool_balance("pool-b-trip", &snap.postings).unwrap(),
        Money::from_cents(5_000)
    );
    assert_eq!(
        compute_pool_deficit("pool-b-month", &snap.lot_movements).unwrap(),
        Money::ZERO
    );
    assert_eq!(
        compute_pool_deficit("pool-b-trip", &snap.lot_movements).unwrap(),
        Money::ZERO
    );
    assert_eq!(
        compute_pool_balance(SAVINGS_POOL_ID, &snap.postings).unwrap(),
        Money::from_cents(3_500)
    );
    assert_eq!(
        compute_pool_balance(UNALLOCATED_POOL_ID, &snap.postings).unwrap(),
        Money::from_cents(1_500)
    );

    // Cross-month retroactive refund stats check
    let aug =
        compute_period_summary(&snap.transactions, date_range("2026-08-01", "2026-08-31")).unwrap();
    assert_eq!(aug.gross_expense, Money::from_cents(9_000));
    assert_eq!(aug.retroactive_refunds, Money::from_cents(4_000));
    assert_eq!(aug.net_expense, Money::from_cents(5_000));
    assert_eq!(aug.period_refund_arrivals, Money::ZERO);

    let sep =
        compute_period_summary(&snap.transactions, date_range("2026-09-01", "2026-09-30")).unwrap();
    assert_eq!(sep.gross_expense, Money::from_cents(6_500)); // 1500 + 5000
    assert_eq!(sep.retroactive_refunds, Money::ZERO);
    assert_eq!(sep.net_expense, Money::from_cents(6_500));
    assert_eq!(sep.total_income, Money::from_cents(10_000));
    assert_eq!(sep.period_refund_arrivals, Money::from_cents(4_000));

    drop(reopened);
    // Final scan after close
    assert_no_plaintext_in_dir(dir.path(), &markers);
}

#[test]
fn idempotency_replay_and_conflict_zero_write() {
    let dir = TempDir::new("idempotency");
    let db_path = dir.path().join("ledger.db");
    let dek = Dek::generate();

    let mut store =
        SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_CLOCK_TS).unwrap();
    let cmd1 = LedgerCommand::CreateCategory(CreateCategoryInput {
        operation_id: "op-1".to_owned(),
        category_id: "cat-x".to_owned(),
        name: "宠物".to_owned(),
        recorded_at: FIXTURE_CLOCK_TS + 1,
    });
    let snap0 = store.load_snapshot().unwrap();
    let plan1 = cmd1.plan_on(&snap0).unwrap();

    let first = store
        .commit_plan(
            &plan1,
            cmd1.command_kind(),
            "idem-key-1",
            FIXTURE_CLOCK_TS + 1,
        )
        .unwrap();
    assert_eq!(first.revision, 1);
    assert!(!first.idempotent_replay);

    let counts_after_first = store.table_row_counts().unwrap();

    // Exact replay (same key, same fingerprint)
    let replay = store
        .commit_plan(
            &plan1,
            cmd1.command_kind(),
            "idem-key-1",
            FIXTURE_CLOCK_TS + 2,
        )
        .unwrap();
    assert_eq!(replay.operation_id, first.operation_id);
    assert_eq!(replay.revision, 1);
    assert!(replay.idempotent_replay);
    assert_eq!(store.table_row_counts().unwrap(), counts_after_first);

    // Same key, different command fingerprint -> IDEMPOTENCY_CONFLICT + zero write
    let cmd2 = LedgerCommand::CreateCategory(CreateCategoryInput {
        operation_id: "op-2".to_owned(),
        category_id: "cat-y".to_owned(),
        name: "家居".to_owned(),
        recorded_at: FIXTURE_CLOCK_TS + 3,
    });
    let snap1 = store.load_snapshot().unwrap();
    let plan2 = cmd2.plan_on(&snap1).unwrap();
    let err = store
        .commit_plan(
            &plan2,
            cmd2.command_kind(),
            "idem-key-1",
            FIXTURE_CLOCK_TS + 3,
        )
        .unwrap_err();
    assert_eq!(err.code(), codes::IDEMPOTENCY_CONFLICT);
    assert_eq!(store.current_revision().unwrap(), 1);
    assert_eq!(store.table_row_counts().unwrap(), counts_after_first);

    // W27: execute() path checks idempotency before DUPLICATE_ID and detects note/category conflict
    let coord = LedgerCoordinator::new_unlocked(store);
    let exp_cmd = LedgerCommand::RecordExpense(RecordExpenseInput {
        operation_id: "op-e-idem".to_owned(),
        transaction_id: "tx-e-idem".to_owned(),
        amount: Money::from_cents(1_200),
        timestamps: ts("2026-09-22", FIXTURE_CLOCK_TS + 4),
        category_id: Some("cat-preset-01".to_owned()),
        budget_ids: vec![],
        note: "早茶".to_owned(),
    });
    let e_first = coord.execute(&exp_cmd, "idem-exp-key", false).unwrap();
    let counts_after_exp = coord
        .with_store(|s| Ok(s.table_row_counts().unwrap()))
        .unwrap();
    let e_replay = coord.execute(&exp_cmd, "idem-exp-key", false).unwrap();
    assert!(e_replay.idempotent_replay);
    assert_eq!(e_replay.revision, e_first.revision);
    assert_eq!(
        coord
            .with_store(|s| Ok(s.table_row_counts().unwrap()))
            .unwrap(),
        counts_after_exp
    );
    let exp_diff_note = LedgerCommand::RecordExpense(RecordExpenseInput {
        operation_id: "op-e-idem".to_owned(),
        transaction_id: "tx-e-idem".to_owned(),
        amount: Money::from_cents(1_200),
        timestamps: ts("2026-09-22", FIXTURE_CLOCK_TS + 4),
        category_id: Some("cat-preset-01".to_owned()),
        budget_ids: vec![],
        note: "午茶".to_owned(),
    });
    assert_eq!(
        coord
            .execute(&exp_diff_note, "idem-exp-key", false)
            .unwrap_err()
            .code(),
        codes::IDEMPOTENCY_CONFLICT
    );
    assert_eq!(
        coord
            .with_store(|s| Ok(s.table_row_counts().unwrap()))
            .unwrap(),
        counts_after_exp
    );
}

#[test]
fn failed_transaction_zero_write_across_all_17_tables() {
    let dir = TempDir::new("zero-write");
    let db_path = dir.path().join("ledger.db");
    let dek = Dek::generate();

    let mut store =
        SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_CLOCK_TS).unwrap();
    let baseline_counts = store.table_row_counts().unwrap();
    assert_eq!(baseline_counts.len(), 17);
    assert_eq!(store.current_revision().unwrap(), 0);

    // 1. Tampered plan that breaks invariants (posting referencing missing pool)
    let mut bad_plan = ChangePlan::empty("op-bad-inv", 0, "bad_inv_fp");
    bad_plan.postings_to_add.push(Posting {
        id: "post-bad".to_owned(),
        operation_id: "op-bad-inv".to_owned(),
        pool_id: "non-existent-pool".to_owned(),
        delta: Money::from_cents(100),
        transaction_id: None,
        created_at: FIXTURE_CLOCK_TS,
    });
    assert_eq!(
        store
            .commit_plan(&bad_plan, "tampered", "k-bad-1", FIXTURE_CLOCK_TS)
            .unwrap_err()
            .code(),
        codes::POOL_NOT_FOUND
    );
    assert_eq!(store.table_row_counts().unwrap(), baseline_counts);
    assert_eq!(store.current_revision().unwrap(), 0);

    // 2. Plan that passes nothing except DB FK constraint violation (posting with unknown operation_id)
    //    Build a valid budget plan then mutate posting.operation_id to a non-existent op ID.
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let snap0 = store.load_snapshot().unwrap();
    let mut fk_plan = LedgerCommand::CreateBudget {
        input: CreateBudgetInput {
            operation_id: "op-fk-real".to_owned(),
            budget_id: "b-fk".to_owned(),
            pool_id: "pool-fk".to_owned(),
            name: "外键回滚测试".to_owned(),
            amount: Money::from_cents(1_000),
            range: date_range("2026-09-01", "2026-09-30"),
            recorded_at: FIXTURE_CLOCK_TS,
        },
        today,
    }
    .plan_on(&snap0)
    .unwrap();
    fk_plan.postings_to_add[0].operation_id = "op-missing-fk".to_owned();
    let fk_err = store
        .commit_plan(&fk_plan, "create_budget", "k-bad-fk", FIXTURE_CLOCK_TS)
        .unwrap_err();
    assert_eq!(fk_err.code(), codes::STORAGE_ERROR);
    // Entire transaction including operations, budgets, pools must have rolled back!
    assert_eq!(store.table_row_counts().unwrap(), baseline_counts);
    assert_eq!(store.current_revision().unwrap(), 0);

    // 3. Invalid category reference and unconfirmed overdraft via coordinator
    let coord = LedgerCoordinator::new_unlocked(store);
    let bad_cat_cmd = LedgerCommand::RecordExpense(RecordExpenseInput {
        operation_id: "op-bad-cat".to_owned(),
        transaction_id: "tx-bad-cat".to_owned(),
        amount: Money::from_cents(500),
        timestamps: ts("2026-09-22", FIXTURE_CLOCK_TS),
        category_id: Some("missing-cat".to_owned()),
        budget_ids: vec![],
        note: "不存在分类".to_owned(),
    });
    assert_eq!(
        coord
            .execute(&bad_cat_cmd, "k-bad-cat", false)
            .unwrap_err()
            .code(),
        codes::CATEGORY_NOT_FOUND
    );
    assert_eq!(coord.current_revision().unwrap(), 0);

    // W26: tampered plan omitting expense debit posting & suppressing overdraft confirmation -> zero write
    let snap_w26 = coord.snapshot().unwrap();
    let b_plan = LedgerCommand::CreateBudget {
        input: CreateBudgetInput {
            operation_id: "op-w26-b".to_owned(),
            budget_id: "b-w26".to_owned(),
            pool_id: "pool-w26".to_owned(),
            name: "测试W26".to_owned(),
            amount: Money::from_cents(1_000),
            range: date_range("2026-09-01", "2026-09-30"),
            recorded_at: FIXTURE_CLOCK_TS,
        },
        today,
    }
    .plan_on(&snap_w26)
    .unwrap();
    coord
        .with_store(|s| s.commit_plan(&b_plan, "create_budget", "k-w26-b", FIXTURE_CLOCK_TS))
        .unwrap();
    let counts_after_b = coord
        .with_store(|s| Ok(s.table_row_counts().unwrap()))
        .unwrap();
    let snap_with_b = coord.snapshot().unwrap();
    let mut bad_od = LedgerCommand::RecordExpense(RecordExpenseInput {
        operation_id: "op-w26-od".to_owned(),
        transaction_id: "tx-w26-od".to_owned(),
        amount: Money::from_cents(2_000),
        timestamps: ts("2026-09-22", FIXTURE_CLOCK_TS + 1),
        category_id: None,
        budget_ids: vec!["b-w26".to_owned()],
        note: "超支篡改".to_owned(),
    })
    .plan_on(&snap_with_b)
    .unwrap();
    bad_od.requires_confirmation = false;
    assert_eq!(
        coord
            .with_store(|s| s.commit_plan(
                &bad_od,
                "record_expense",
                "k-w26-od",
                FIXTURE_CLOCK_TS + 1
            ))
            .unwrap_err()
            .code(),
        codes::CONFIRMATION_REQUIRED
    );
    let mut missing_post = bad_od.clone();
    missing_post.requires_confirmation = true;
    missing_post.postings_to_add.clear();
    assert_eq!(
        coord
            .with_store(|s| {
                s.commit_plan(
                    &missing_post,
                    "record_expense",
                    "k-w26-mp",
                    FIXTURE_CLOCK_TS + 2,
                )
            })
            .unwrap_err()
            .code(),
        codes::INVARIANT_VIOLATION
    );
    assert_eq!(
        coord
            .with_store(|s| Ok(s.table_row_counts().unwrap()))
            .unwrap(),
        counts_after_b
    );

    // Verify invariants still hold and table counts untouched via fresh open
    drop(coord);
    let mut reopened =
        SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_CLOCK_TS).unwrap();
    assert_eq!(reopened.table_row_counts().unwrap(), counts_after_b);
    verify_invariants_and_counts(&mut reopened);
}

#[test]
fn concurrent_stale_plan_multithread_and_two_connections() {
    let dir = TempDir::new("concurrency");
    let db_path = dir.path().join("ledger.db");
    let dek = Dek::generate();
    let today = LedgerDate::parse("2026-09-22").unwrap();

    // Seed an initial budget at revision 1
    let mut seed_store =
        SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_CLOCK_TS).unwrap();
    let seed_snap = seed_store.load_snapshot().unwrap();
    let seed_plan = LedgerCommand::CreateBudget {
        input: CreateBudgetInput {
            operation_id: "op-seed".to_owned(),
            budget_id: "b-main".to_owned(),
            pool_id: "pool-b-main".to_owned(),
            name: "主预算".to_owned(),
            amount: Money::from_cents(50_000),
            range: date_range("2026-09-01", "2026-09-30"),
            recorded_at: FIXTURE_CLOCK_TS,
        },
        today,
    }
    .plan_on(&seed_snap)
    .unwrap();
    seed_store
        .commit_plan(&seed_plan, "create_budget", "k-seed", FIXTURE_CLOCK_TS)
        .unwrap();

    // 1. Two independent connections racing at revision 1
    let mut conn_b =
        SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_CLOCK_TS).unwrap();
    let snap_a = seed_store.load_snapshot().unwrap();
    let snap_b = conn_b.load_snapshot().unwrap();
    assert_eq!(snap_a.revision, 1);
    assert_eq!(snap_b.revision, 1);

    let plan_a = LedgerCommand::RecordExpense(RecordExpenseInput {
        operation_id: "op-conn-a".to_owned(),
        transaction_id: "tx-conn-a".to_owned(),
        amount: Money::from_cents(1_000),
        timestamps: ts("2026-09-22", FIXTURE_CLOCK_TS + 1),
        category_id: Some("cat-preset-01".to_owned()),
        budget_ids: vec!["b-main".to_owned()],
        note: "连接A".to_owned(),
    })
    .plan_on(&snap_a)
    .unwrap();

    let plan_b = LedgerCommand::RecordExpense(RecordExpenseInput {
        operation_id: "op-conn-b".to_owned(),
        transaction_id: "tx-conn-b".to_owned(),
        amount: Money::from_cents(2_000),
        timestamps: ts("2026-09-22", FIXTURE_CLOCK_TS + 2),
        category_id: Some("cat-preset-01".to_owned()),
        budget_ids: vec!["b-main".to_owned()],
        note: "连接B".to_owned(),
    })
    .plan_on(&snap_b)
    .unwrap();

    let res_a = seed_store
        .commit_plan(&plan_a, "record_expense", "k-conn-a", FIXTURE_CLOCK_TS + 1)
        .unwrap();
    assert_eq!(res_a.revision, 2);
    let counts_at_rev2 = seed_store.table_row_counts().unwrap();

    let err_b = conn_b
        .commit_plan(&plan_b, "record_expense", "k-conn-b", FIXTURE_CLOCK_TS + 2)
        .unwrap_err();
    assert_eq!(err_b.code(), codes::STALE_PLAN);
    assert_eq!(conn_b.table_row_counts().unwrap(), counts_at_rev2);
    drop(conn_b);

    // 2. Multi-threaded race on shared Coordinator: same stale revision -> exactly 1 winner
    let coord = Arc::new(LedgerCoordinator::new_unlocked(seed_store));
    let worker_count = 6usize;
    let prepared_list: Vec<_> = (0..worker_count)
        .map(|i| {
            coord
                .prepare(&LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: format!("op-race-{i}"),
                    transaction_id: format!("tx-race-{i}"),
                    amount: Money::from_cents(500),
                    timestamps: ts("2026-09-22", FIXTURE_CLOCK_TS + 10 + i as i64),
                    category_id: Some("cat-preset-01".to_owned()),
                    budget_ids: vec!["b-main".to_owned()],
                    note: format!("竞态-{i}"),
                }))
                .unwrap()
        })
        .collect();

    let barrier = Arc::new(Barrier::new(worker_count));
    let mut handles = Vec::new();
    for (i, prepared) in prepared_list.into_iter().enumerate() {
        let c = Arc::clone(&coord);
        let b = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            b.wait();
            c.commit(&prepared, &format!("k-race-{i}"), false)
        }));
    }

    let mut wins = 0usize;
    let mut stales = 0usize;
    for h in handles {
        match h.join().unwrap() {
            Ok(res) => {
                assert_eq!(res.revision, 3);
                wins += 1;
            }
            Err(err) => {
                assert_eq!(err.code(), codes::STALE_PLAN);
                stales += 1;
            }
        }
    }
    assert_eq!(wins, 1);
    assert_eq!(stales, worker_count - 1);

    // 3. Multi-threaded serialized execute(): all 6 succeed with strictly contiguous revisions 4..=9
    let barrier2 = Arc::new(Barrier::new(worker_count));
    let mut handles2 = Vec::new();
    for i in 0..worker_count {
        let c = Arc::clone(&coord);
        let b = Arc::clone(&barrier2);
        handles2.push(thread::spawn(move || {
            b.wait();
            c.execute(
                &LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: format!("op-ser-{i}"),
                    transaction_id: format!("tx-ser-{i}"),
                    amount: Money::from_cents(300),
                    timestamps: ts("2026-09-22", FIXTURE_CLOCK_TS + 50 + i as i64),
                    category_id: Some("cat-preset-02".to_owned()),
                    budget_ids: vec!["b-main".to_owned()],
                    note: format!("串行-{i}"),
                }),
                &format!("k-ser-{i}"),
                false,
            )
            .unwrap()
            .revision
        }));
    }

    let mut revisions: Vec<u64> = handles2.into_iter().map(|h| h.join().unwrap()).collect();
    revisions.sort();
    assert_eq!(revisions, vec![4, 5, 6, 7, 8, 9]);

    let final_snap = coord.snapshot().unwrap();
    LedgerInvariants::validate_snapshot(&final_snap).expect("final concurrent snapshot valid");
    // 50000 - 1000 - 500 - 6*300 = 46700
    assert_eq!(
        compute_pool_balance("pool-b-main", &final_snap.postings).unwrap(),
        Money::from_cents(46_700)
    );
}

#[test]
fn lock_drops_connection_and_rejects_until_unlocked() {
    let dir = TempDir::new("lock-flow");
    let db_path = dir.path().join("ledger.db");
    let dek = Dek::generate();

    let store = SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_CLOCK_TS).unwrap();
    let coord = LedgerCoordinator::new_unlocked(store);
    let cmd = LedgerCommand::CreateCategory(CreateCategoryInput {
        operation_id: "op-lock-1".to_owned(),
        category_id: "cat-lock".to_owned(),
        name: "解锁测试".to_owned(),
        recorded_at: FIXTURE_CLOCK_TS,
    });
    let prepared = coord.prepare(&cmd).unwrap();

    coord.lock().unwrap();
    assert!(!coord.is_unlocked().unwrap());
    assert_eq!(coord.snapshot().unwrap_err().code(), codes::DATABASE_LOCKED);
    assert_eq!(
        coord.current_revision().unwrap_err().code(),
        codes::DATABASE_LOCKED
    );
    assert_eq!(
        coord.prepare(&cmd).unwrap_err().code(),
        codes::DATABASE_LOCKED
    );
    assert_eq!(
        coord.commit(&prepared, "k-lock", false).unwrap_err().code(),
        codes::DATABASE_LOCKED
    );
    assert_eq!(
        coord.execute(&cmd, "k-lock", false).unwrap_err().code(),
        codes::DATABASE_LOCKED
    );

    let reopened =
        SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_CLOCK_TS).unwrap();
    coord.unlock(reopened).unwrap();
    assert!(coord.is_unlocked().unwrap());
    let committed = coord.commit(&prepared, "k-lock", false).unwrap();
    assert_eq!(committed.revision, 1);
}
