use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use abacus_core::application::view_state::{OverviewView, PeriodTotalsDto};
use abacus_core::application::{LedgerCommand, LedgerCoordinator, LedgerStore};
use abacus_core::domain::{
    CreateBudgetInput, DateRange, IncomeAllocationInput, LedgerDate, LedgerInvariants, Money,
    RecordExpenseInput, RecordIncomeInput, RecurringCadence, RecurringExecutionMode,
    RecurringOccurrence, RecurringOccurrenceStatus, RecurringRule, RecurringRuleTemplate,
    TransactionTimestamps,
};
use abacus_data::{
    export_windows_to_grdb_encrypted, import_grdb_to_windows_encrypted, Dek, LedgerSchema,
    RecurringAutoBatchItem, SqlCipherDatabase, SqlCipherLedgerStore,
};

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

fn setup_store(prefix: &str) -> (TempDir, PathBuf, Dek, SqlCipherLedgerStore) {
    let dir = TempDir::new(prefix);
    let db_path = dir.0.join("ledger.db");
    let dek = Dek::generate();
    let mut db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
    LedgerSchema::migrate(&mut db, NOW).unwrap();
    let store = SqlCipherLedgerStore::from_database(db).unwrap();
    (dir, db_path, dek, store)
}

#[test]
fn r31_missed_expenses_and_pending_recurring_are_paginated() {
    let (_dir, _db_path, _dek, mut store) = setup_store("r31-storage");
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let range = DateRange::new(
        LedgerDate::parse("2026-07-01").unwrap(),
        LedgerDate::parse("2026-09-30").unwrap(),
    )
    .unwrap();

    store
        .execute_command(
            &LedgerCommand::CreateBudget {
                input: CreateBudgetInput {
                    operation_id: "op-b1".into(),
                    budget_id: "b1".into(),
                    pool_id: "pool-b1".into(),
                    name: "大额测试预算".into(),
                    amount: Money::from_cents(100_000),
                    range,
                    recorded_at: NOW,
                },
                today,
            },
            "k-b1",
            false,
        )
        .unwrap();

    for i in 0..45 {
        let d = LedgerDate::parse("2026-08-01")
            .unwrap()
            .add_days(i)
            .unwrap();
        let ts = TransactionTimestamps::new(NOW + i, d, NOW + i);
        store
            .execute_command(
                &LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: format!("op-m-{i}"),
                    transaction_id: format!("tx-m-{i}"),
                    amount: Money::from_cents(100),
                    timestamps: ts,
                    category_id: None,
                    budget_ids: vec![],
                    note: format!("missed-{i}"),
                }),
                &format!("k-m-{i}"),
                false,
            )
            .unwrap();
    }

    let p1 = store
        .query_missed_expenses_for_budget("b1", None, None, 20, 0)
        .unwrap();
    assert_eq!(p1.total_count, 45);
    assert_eq!(p1.limit, 20);
    assert_eq!(p1.offset, 0);
    assert!(p1.has_more);
    assert_eq!(p1.items.len(), 20);

    let p3 = store
        .query_missed_expenses_for_budget("b1", None, None, 20, 40)
        .unwrap();
    assert_eq!(p3.total_count, 45);
    assert_eq!(p3.offset, 40);
    assert!(!p3.has_more);
    assert_eq!(p3.items.len(), 5);
}

#[test]
fn r32_execute_command_single_snapshot_and_10k_lots_benchmark() {
    let (_dir, _db_path, _dek, store) = setup_store("r32-10k-lots");
    let today = LedgerDate::parse("2026-09-22").unwrap();

    // Seed 10,000 fund lots in a single raw transaction for realistic scale testing.
    {
        let mut seed_db = SqlCipherDatabase::open(&_db_path, &_dek).unwrap();
        let tx = seed_db.begin_immediate().unwrap();
        tx.execute(
            "INSERT INTO operations (id, idempotency_key, command_kind, command_fingerprint, summary, result_revision, created_at) \
             VALUES ('op-seed', 'k-seed', 'record_income', 'fp-seed', 'seed', 1, ?1)",
            [NOW],
        )
        .unwrap();
        let mut post_stmt = tx
            .prepare_cached(
                "INSERT INTO postings (id, operation_id, pool_id, delta_cents, transaction_id, created_at) \
                 VALUES (?1, 'op-seed', 'pool-unallocated', 100, NULL, ?2)",
            )
            .unwrap();
        let mut lot_stmt = tx
            .prepare_cached(
                "INSERT INTO fund_lots (id, pool_id, origin_operation_id, parent_lot_id, initial_amount_cents, created_order, created_at) \
                 VALUES (?1, 'pool-unallocated', 'op-seed', NULL, 100, ?2, ?3)",
            )
            .unwrap();
        let mut mv_stmt = tx
            .prepare_cached(
                "INSERT INTO lot_movements (id, operation_id, pool_id, lot_id, kind, amount_cents, source_movement_id, created_at) \
                 VALUES (?1, 'op-seed', 'pool-unallocated', ?2, 'issue', 100, NULL, ?3)",
            )
            .unwrap();
        for i in 1..=10_000_i64 {
            post_stmt
                .execute(rusqlite::params![format!("post-seed-{i}"), NOW])
                .unwrap();
            let lot_id = format!("lot-seed-{i}");
            lot_stmt.execute(rusqlite::params![lot_id, i, NOW]).unwrap();
            mv_stmt
                .execute(rusqlite::params![format!("mv-seed-{i}"), lot_id, NOW])
                .unwrap();
        }
        tx.execute(
            "UPDATE ledger_meta SET revision = 1, updated_at = ?1 WHERE id = 1",
            [NOW],
        )
        .unwrap();
        drop(post_stmt);
        drop(lot_stmt);
        drop(mv_stmt);
        tx.commit().unwrap();
    }

    let coord = LedgerCoordinator::new_unlocked(store);
    let started = Instant::now();
    let res = coord
        .execute(
            &LedgerCommand::RecordIncome(RecordIncomeInput {
                operation_id: "op-bench-1".into(),
                transaction_id: "tx-bench-1".into(),
                amount: Money::from_cents(500),
                timestamps: TransactionTimestamps::new(NOW + 1, today, NOW + 1),
                category_id: None,
                allocations: vec![IncomeAllocationInput {
                    target_pool_id: "pool-savings".into(),
                    amount: Money::from_cents(500),
                }],
                note: "10k-lots-single-commit".into(),
            }),
            "k-bench-1",
            false,
        )
        .unwrap();
    let elapsed_ms = started.elapsed().as_millis();
    assert_eq!(res.revision, 2);
    assert!(!res.idempotent_replay);
    println!("R32 BENCHMARK: 10,000 fund_lots single execute() commit = {elapsed_ms} ms");

    let snap = coord.snapshot().unwrap();
    assert_eq!(snap.fund_lots.len(), 10_001);
    LedgerInvariants::validate_snapshot(&snap).unwrap();
}

#[test]
fn r32_recurring_3x301_batch_catchup_benchmark() {
    let (_dir, _db_path, _dek, mut store) = setup_store("r32-3x301");
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let start_date = today.add_days(-300).unwrap();

    let mut batch = Vec::with_capacity(903);
    for r_idx in 1..=3_u32 {
        let rule_id = format!("rec-bench-{r_idx}");
        let rule = RecurringRule {
            id: rule_id.clone(),
            name: format!("每日订阅{r_idx}"),
            template: RecurringRuleTemplate {
                amount_cents: 100,
                cadence: RecurringCadence::Daily,
                execution_mode: RecurringExecutionMode::Automatic,
                start_date,
                category_id: None,
                budget_ids: vec![],
                note: "batch".into(),
                paused_intervals: vec![],
                schedule_effective_from: None,
                history_segments: vec![],
                pending_snapshots: BTreeMap::new(),
            },
            is_enabled: true,
            created_at: NOW,
            updated_at: NOW,
        };
        store.create_recurring_rule(&rule).unwrap();

        for d_off in 0..=300_i64 {
            let due_date = start_date.add_days(d_off).unwrap();
            let occ_key = due_date.to_iso_string();
            let tx_id = format!("tx-rec-{rule_id}-{occ_key}");
            let op_id = format!("op-rec-{rule_id}-{occ_key}");
            batch.push(RecurringAutoBatchItem {
                command: LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: op_id,
                    transaction_id: tx_id.clone(),
                    amount: Money::from_cents(100),
                    timestamps: TransactionTimestamps::new(NOW, due_date, NOW),
                    category_id: None,
                    budget_ids: vec![],
                    note: "batch".into(),
                }),
                idempotency_key: format!("recurring:{rule_id}:{occ_key}"),
                occurrence: RecurringOccurrence {
                    id: format!("occ-{rule_id}-{occ_key}"),
                    rule_id: rule_id.clone(),
                    occurrence_key: occ_key,
                    due_date,
                    status: RecurringOccurrenceStatus::Recorded,
                    transaction_id: Some(tx_id),
                    created_at: NOW,
                },
            });
        }
    }

    assert_eq!(batch.len(), 903);
    let started = Instant::now();
    let (recorded, pending) = store.execute_recurring_auto_batch(&batch).unwrap();
    let elapsed_ms = started.elapsed().as_millis();
    assert_eq!(recorded, 903);
    assert_eq!(pending, 0);
    println!("R32 BENCHMARK: 3x301 (903) automatic recurring batch catch-up = {elapsed_ms} ms");

    let snap = store.load_snapshot().unwrap();
    assert_eq!(snap.transactions.len(), 903);
    LedgerInvariants::validate_snapshot(&snap).unwrap();
}

#[test]
fn r33_next_due_date_skips_today_when_recorded_or_skipped() {
    let (_dir, _db_path, _dek, mut store) = setup_store("r33-next-due");
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let tomorrow = today.next_day().unwrap();

    for (id, status) in [
        ("rec-pending", RecurringOccurrenceStatus::Pending),
        ("rec-recorded", RecurringOccurrenceStatus::Recorded),
        ("rec-skipped", RecurringOccurrenceStatus::Skipped),
    ] {
        store
            .create_recurring_rule(&RecurringRule {
                id: id.into(),
                name: id.into(),
                template: RecurringRuleTemplate {
                    amount_cents: 500,
                    cadence: RecurringCadence::Daily,
                    execution_mode: RecurringExecutionMode::Confirmation,
                    start_date: today,
                    category_id: None,
                    budget_ids: vec![],
                    note: String::new(),
                    paused_intervals: vec![],
                    schedule_effective_from: None,
                    history_segments: vec![],
                    pending_snapshots: BTreeMap::new(),
                },
                is_enabled: true,
                created_at: NOW,
                updated_at: NOW,
            })
            .unwrap();
        store
            .insert_recurring_occurrence_if_absent(&RecurringOccurrence {
                id: format!("occ-{id}"),
                rule_id: id.into(),
                occurrence_key: today.to_iso_string(),
                due_date: today,
                status,
                transaction_id: None,
                created_at: NOW,
            })
            .unwrap();
    }

    let view = store.query_recurring_view(today, 30, 0).unwrap();
    let find_next = |rid: &str| {
        view.rules
            .iter()
            .find(|r| r.id == rid)
            .unwrap()
            .next_due_date
    };
    assert_eq!(find_next("rec-pending"), Some(today));
    assert_eq!(find_next("rec-recorded"), Some(tomorrow));
    assert_eq!(find_next("rec-skipped"), Some(tomorrow));
}

#[test]
fn r34_abacusb1_roundtrip_preserves_recurring_timestamps() {
    let dir = TempDir::new("r34-timestamps");
    let src_path = dir.0.join("src.db");
    let grdb_path = dir.0.join("export.db");
    let dst_path = dir.0.join("dst.db");
    let src_dek = Dek::generate();
    let bkp_dek = Dek::generate();
    let dst_dek = Dek::generate();

    let mut store = SqlCipherLedgerStore::open_and_migrate(&src_path, &src_dek, NOW).unwrap();
    let rule_created = NOW - 10_000;
    let rule_updated = NOW - 123;
    let occ_created = NOW - 456;
    let due_date = LedgerDate::parse("2026-09-20").unwrap();

    store
        .create_recurring_rule(&RecurringRule {
            id: "rec-ts-1".into(),
            name: "时间戳测试".into(),
            template: RecurringRuleTemplate {
                amount_cents: 1_500,
                cadence: RecurringCadence::Daily,
                execution_mode: RecurringExecutionMode::Confirmation,
                start_date: due_date,
                category_id: None,
                budget_ids: vec![],
                note: "ts".into(),
                paused_intervals: vec![],
                schedule_effective_from: None,
                history_segments: vec![],
                pending_snapshots: BTreeMap::new(),
            },
            is_enabled: true,
            created_at: rule_created,
            updated_at: rule_updated,
        })
        .unwrap();
    store
        .insert_recurring_occurrence_if_absent(&RecurringOccurrence {
            id: "occ-ts-1".into(),
            rule_id: "rec-ts-1".into(),
            occurrence_key: due_date.to_iso_string(),
            due_date,
            status: RecurringOccurrenceStatus::Pending,
            transaction_id: None,
            created_at: occ_created,
        })
        .unwrap();
    drop(store);

    let src_db = SqlCipherDatabase::open(&src_path, &src_dek).unwrap();
    export_windows_to_grdb_encrypted(&src_db, &grdb_path, &bkp_dek, NOW).unwrap();
    drop(src_db);
    let grdb_db = SqlCipherDatabase::open_with_options(
        &grdb_path,
        &bkp_dek,
        abacus_data::SqlCipherKeyMode::HexPassphrase,
        false,
        true,
        false,
    )
    .unwrap();
    import_grdb_to_windows_encrypted(&grdb_db, &dst_path, &dst_dek, NOW + 999).unwrap();
    drop(grdb_db);

    let dst_db = SqlCipherDatabase::open(&dst_path, &dst_dek).unwrap();
    let dst_store = SqlCipherLedgerStore::from_database(dst_db).unwrap();
    let rule_after = dst_store.find_recurring_rule("rec-ts-1").unwrap();
    let occ_after = dst_store.find_recurring_occurrence("occ-ts-1").unwrap();
    assert_eq!(rule_after.created_at, rule_created);
    assert_eq!(rule_after.updated_at, rule_updated);
    assert_eq!(occ_after.created_at, occ_created);
}

#[test]
fn r35_summary_totals_serialize_as_exact_decimal_strings() {
    let huge = 9_007_199_254_740_993_i64; // 2^53 + 1 (JS Number rounds this to ...992)
    let totals = PeriodTotalsDto {
        gross_expense_cents: huge,
        retroactive_refunds_cents: 0,
        net_expense_cents: huge,
        total_income_cents: 0,
        net_cashflow_cents: -huge,
        period_refund_arrivals_cents: 0,
    };
    let json = serde_json::to_string(&totals).unwrap();
    assert!(json.contains("\"gross_expense_cents\":\"9007199254740993\""));
    assert!(json.contains("\"net_cashflow_cents\":\"-9007199254740993\""));

    let roundtrip: PeriodTotalsDto = serde_json::from_str(&json).unwrap();
    assert_eq!(roundtrip, totals);

    let ov = OverviewView {
        revision: 1,
        today: LedgerDate::parse("2026-09-22").unwrap(),
        month_start: LedgerDate::parse("2026-09-01").unwrap(),
        month_end: LedgerDate::parse("2026-09-30").unwrap(),
        month_totals: totals,
        savings_balance_cents: huge,
        unallocated_balance_cents: i64::MAX,
        last_7_days: vec![],
        active_budgets: vec![],
        active_budgets_total_count: 0,
        recent_transactions: vec![],
        is_empty: false,
    };
    let ov_json = serde_json::to_string(&ov).unwrap();
    assert!(ov_json.contains("\"savings_balance_cents\":\"9007199254740993\""));
    assert!(ov_json.contains(&format!("\"unallocated_balance_cents\":\"{}\"", i64::MAX)));
    let ov_rt: OverviewView = serde_json::from_str(&ov_json).unwrap();
    assert_eq!(ov_rt.savings_balance_cents, huge);
    assert_eq!(ov_rt.unallocated_balance_cents, i64::MAX);
}
