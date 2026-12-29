use std::path::PathBuf;

use abacus_core::application::{ExecuteOrPrepareResult, LedgerCommand, LedgerCoordinator};
use abacus_core::codes;
use abacus_core::domain::{
    CreateBudgetInput, DateRange, IncomeAllocationInput, LedgerDate, Money, RecordExpenseInput,
    RecordIncomeInput, TransactionTimestamps,
};
use abacus_data::{Dek, LedgerSchema, SqlCipherDatabase, SqlCipherLedgerStore};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("{prefix}-{}", abacus_data::generate_uuid_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const NOW: i64 = 1_790_049_600; // 2026-09-22T12:00:00+08:00

fn setup_store(prefix: &str) -> (TempDir, SqlCipherLedgerStore) {
    let dir = TempDir::new(prefix);
    let db_path = dir.0.join("ledger.db");
    let dek = Dek::generate();
    let mut db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
    LedgerSchema::migrate(&mut db, NOW).unwrap();
    let store = SqlCipherLedgerStore::from_database(db).unwrap();
    (dir, store)
}

#[test]
fn h5_single_snapshot_path_loads_once_vs_two_step_loads_twice() {
    let (_dir, store) = setup_store("h5-snapshot-counts");
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let coord = LedgerCoordinator::new_unlocked(store);

    // 1. Single-step commit loads snapshot EXACTLY ONCE.
    let before = coord.with_store(|s| Ok(s.snapshot_load_count())).unwrap();
    let inc1 = LedgerCommand::RecordIncome(RecordIncomeInput {
        operation_id: "op-s1".into(),
        transaction_id: "tx-s1".into(),
        amount: Money::from_cents(2_000),
        timestamps: TransactionTimestamps::new(NOW, today, NOW),
        category_id: None,
        allocations: vec![IncomeAllocationInput {
            target_pool_id: "pool-unallocated".into(),
            amount: Money::from_cents(2_000),
        }],
        note: "单步".into(),
    });
    let out1 = coord.execute_or_prepare(&inc1, "k-s1").unwrap();
    assert!(matches!(out1, ExecuteOrPrepareResult::Committed(_)));
    let after_single = coord.with_store(|s| Ok(s.snapshot_load_count())).unwrap();
    assert_eq!(after_single - before, 1);

    // 2. Idempotent replay loads snapshot ZERO times.
    let replay = coord.execute_or_prepare(&inc1, "k-s1").unwrap();
    assert!(matches!(
        replay,
        ExecuteOrPrepareResult::Committed(r) if r.idempotent_replay
    ));
    let after_replay = coord.with_store(|s| Ok(s.snapshot_load_count())).unwrap();
    assert_eq!(after_replay, after_single);

    // 3. Stale expected_revision rejects early with ZERO snapshot loads & ZERO writes across all 17 tables.
    let counts_before_stale = coord
        .with_store(|s| {
            s.table_row_counts()
                .map_err(|e| abacus_core::CoreError::Storage(e.to_string()))
        })
        .unwrap();
    let stale_err = coord
        .execute_or_prepare_at_revision(&inc1, "k-stale-new", Some(99))
        .unwrap_err();
    assert_eq!(stale_err.code(), codes::STALE_PLAN);
    let after_stale = coord.with_store(|s| Ok(s.snapshot_load_count())).unwrap();
    assert_eq!(after_stale, after_replay);
    let counts_after_stale = coord
        .with_store(|s| {
            s.table_row_counts()
                .map_err(|e| abacus_core::CoreError::Storage(e.to_string()))
        })
        .unwrap();
    assert_eq!(counts_after_stale, counts_before_stale);

    // 4. Two-step prepare + commit loads snapshot TWICE.
    let inc2 = LedgerCommand::RecordIncome(RecordIncomeInput {
        operation_id: "op-s2".into(),
        transaction_id: "tx-s2".into(),
        amount: Money::from_cents(3_000),
        timestamps: TransactionTimestamps::new(NOW + 1, today, NOW + 1),
        category_id: None,
        allocations: vec![IncomeAllocationInput {
            target_pool_id: "pool-unallocated".into(),
            amount: Money::from_cents(3_000),
        }],
        note: "两步".into(),
    });
    let prepared = coord.prepare(&inc2).unwrap();
    coord.commit(&prepared, "k-s2", false).unwrap();
    let after_two_step = coord.with_store(|s| Ok(s.snapshot_load_count())).unwrap();
    assert_eq!(after_two_step - after_stale, 2);

    // 5. Overdraft NeedsConfirmation loads snapshot ONCE and leaves all 17 tables untouched.
    let b_cmd = LedgerCommand::CreateBudget {
        input: CreateBudgetInput {
            operation_id: "op-b1".into(),
            budget_id: "b1".into(),
            pool_id: "pool-b1".into(),
            name: "小额预算".into(),
            amount: Money::from_cents(500),
            range: DateRange::new(today, today).unwrap(),
            recorded_at: NOW,
        },
        today,
    };
    coord.execute_or_prepare(&b_cmd, "k-b1").unwrap();
    let loads_before_ov = coord.with_store(|s| Ok(s.snapshot_load_count())).unwrap();
    let rows_before_ov = coord
        .with_store(|s| {
            s.table_row_counts()
                .map_err(|e| abacus_core::CoreError::Storage(e.to_string()))
        })
        .unwrap();

    let exp_ov = LedgerCommand::RecordExpense(RecordExpenseInput {
        operation_id: "op-exp-ov".into(),
        transaction_id: "tx-exp-ov".into(),
        amount: Money::from_cents(900),
        timestamps: TransactionTimestamps::new(NOW + 2, today, NOW + 2),
        category_id: None,
        budget_ids: vec!["b1".into()],
        note: "超支".into(),
    });
    let ov_out = coord.execute_or_prepare(&exp_ov, "k-exp-ov").unwrap();
    assert!(matches!(
        ov_out,
        ExecuteOrPrepareResult::NeedsConfirmation(_)
    ));
    let loads_after_ov = coord.with_store(|s| Ok(s.snapshot_load_count())).unwrap();
    let rows_after_ov = coord
        .with_store(|s| {
            s.table_row_counts()
                .map_err(|e| abacus_core::CoreError::Storage(e.to_string()))
        })
        .unwrap();
    assert_eq!(loads_after_ov - loads_before_ov, 1);
    assert_eq!(rows_after_ov, rows_before_ov);
}
