use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::{LedgerCommand, LedgerStore};
use abacus_core::codes;
use abacus_core::domain::{
    recurring_rule_state_fingerprint, ArchiveBudgetInput, CreateBudgetInput, DateRange,
    IncomeAllocationInput, LedgerDate, Money, RecordExpenseInput, RecordIncomeInput,
    RecordRefundInput, RecurringCadence, RecurringExecutionMode, RecurringHistorySegment,
    RecurringOccurrence, RecurringOccurrencePlanAction, RecurringOccurrenceStatus, RecurringRule,
    RecurringRuleTemplate, RecurringTemplateSnapshot, TransactionTimestamps, TransferFundsInput,
};
use abacus_data::{
    export_windows_to_grdb_encrypted, import_grdb_to_windows_encrypted, Dek, LedgerSchema,
    SqlCipherDatabase, SqlCipherKeyMode, SqlCipherLedgerStore,
};

const NOW: i64 = 1_790_049_600; // 2026-09-22 12:00:00 +08:00

fn unique_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "abacus-stage3-data-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn setup_store(label: &str) -> (PathBuf, SqlCipherLedgerStore) {
    let dir = unique_dir(label);
    let dek = Dek::from_bytes([0x31; 32]);
    let store = SqlCipherLedgerStore::open_and_migrate(&dir.join("ledger.db"), &dek, NOW).unwrap();
    (dir, store)
}

#[test]
fn h3_budget_summary_dto_matches_across_all_views_after_income_expense_refund_transfer_and_archive()
{
    let (dir, mut store) = setup_store("h3-summary-parity");
    let d_sep = LedgerDate::parse("2026-09-10").unwrap();
    let d_oct = LedgerDate::parse("2026-10-05").unwrap();

    let exec = |store: &mut SqlCipherLedgerStore, cmd: LedgerCommand, key: &str| {
        store.execute_command(&cmd, key, false).unwrap();
    };

    // Budget 1 (active in Sep): initial 100 yuan, allocate income 50 yuan, spend 20 yuan,
    // refund 5 yuan, transfer 10 yuan out to savings.
    exec(
        &mut store,
        LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-b1".to_owned(),
                budget_id: "b-sep".to_owned(),
                pool_id: "pool-b-sep".to_owned(),
                name: "九月餐饮".to_owned(),
                amount: Money::from_cents(10_000),
                range: DateRange::new(
                    LedgerDate::parse("2026-09-01").unwrap(),
                    LedgerDate::parse("2026-09-30").unwrap(),
                )
                .unwrap(),
                recorded_at: NOW,
            },
            today: d_sep,
        },
        "k-b1",
    );
    exec(
        &mut store,
        LedgerCommand::RecordIncome(RecordIncomeInput {
            operation_id: "op-inc-1".to_owned(),
            transaction_id: "tx-inc-1".to_owned(),
            amount: Money::from_cents(5_000),
            timestamps: TransactionTimestamps::new(NOW, d_sep, NOW),
            category_id: None,
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-b-sep".to_owned(),
                amount: Money::from_cents(5_000),
            }],
            note: "奖金".to_owned(),
        }),
        "k-inc-1",
    );
    exec(
        &mut store,
        LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-exp-1".to_owned(),
            transaction_id: "tx-exp-1".to_owned(),
            amount: Money::from_cents(2_000),
            timestamps: TransactionTimestamps::new(NOW, d_sep, NOW),
            category_id: None,
            budget_ids: vec!["b-sep".to_owned()],
            note: "午餐".to_owned(),
        }),
        "k-exp-1",
    );
    exec(
        &mut store,
        LedgerCommand::RecordRefund(RecordRefundInput {
            operation_id: "op-ref-1".to_owned(),
            transaction_id: "tx-ref-1".to_owned(),
            original_expense_id: "tx-exp-1".to_owned(),
            amount: Money::from_cents(500),
            timestamps: TransactionTimestamps::new(NOW, d_sep, NOW),
            note: "退菜".to_owned(),
        }),
        "k-ref-1",
    );
    exec(
        &mut store,
        LedgerCommand::TransferFunds(TransferFundsInput {
            operation_id: "op-tr-1".to_owned(),
            from_pool_id: "pool-b-sep".to_owned(),
            to_pool_id: "pool-savings".to_owned(),
            amount: Money::from_cents(1_000),
            recorded_at: NOW,
        }),
        "k-tr-1",
    );

    // Check parity while active (balance 125.00, net spent 15.00, total funded 140.00).
    let ov = store.query_overview(d_sep).unwrap();
    let bv = store.query_budgets_view(d_sep).unwrap();
    let qe = store.query_quick_entry_meta(d_sep, None).unwrap();
    let rv = store.query_recurring_view(d_sep, 30, 0).unwrap();

    let s_ov = ov.active_budgets.iter().find(|b| b.id == "b-sep").unwrap();
    let s_bv = &bv
        .budgets
        .iter()
        .find(|b| b.summary.id == "b-sep")
        .unwrap()
        .summary;
    let s_qe = qe.budgets.iter().find(|b| b.id == "b-sep").unwrap();
    let s_rv = rv.budgets.iter().find(|b| b.id == "b-sep").unwrap();

    assert_eq!(s_rv, s_qe);
    assert_eq!(s_rv, s_bv);
    assert_eq!(s_rv, s_ov);
    assert_eq!(s_rv.amount_cents, 10_000);
    assert_eq!(s_rv.spent_cents, 1_500);
    assert_eq!(s_rv.balance_cents, 12_500);
    assert_eq!(s_rv.total_funded_cents, 14_000);
    assert_eq!(s_rv.settled_carried_cents, 0);

    // Archive on Oct 5 and verify `settled_carried_cents` parity as well.
    exec(
        &mut store,
        LedgerCommand::ArchiveBudget(ArchiveBudgetInput {
            operation_id: "op-arch-1".to_owned(),
            budget_id: "b-sep".to_owned(),
            today: d_oct,
            recorded_at: NOW + 100,
        }),
        "k-arch-1",
    );
    let bv2 = store.query_budgets_view(d_oct).unwrap();
    let qe2 = store.query_quick_entry_meta(d_oct, None).unwrap();
    let rv2 = store.query_recurring_view(d_oct, 30, 0).unwrap();
    let a_bv = &bv2
        .budgets
        .iter()
        .find(|b| b.summary.id == "b-sep")
        .unwrap()
        .summary;
    let a_qe = qe2.budgets.iter().find(|b| b.id == "b-sep").unwrap();
    let a_rv = rv2.budgets.iter().find(|b| b.id == "b-sep").unwrap();
    assert_eq!(a_rv, a_qe);
    assert_eq!(a_rv, a_bv);
    assert_eq!(a_rv.settled_carried_cents, 12_500);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn n4_confirm_pending_rejects_with_stale_plan_after_rule_mutation_zero_writes() {
    let (dir, mut store) = setup_store("n4-stale-rule-fp");
    let today = LedgerDate::parse("2026-09-22").unwrap();

    let mut rule = RecurringRule {
        id: "rec-n4".to_owned(),
        name: "云盘".to_owned(),
        template: RecurringRuleTemplate {
            amount_cents: 1_000,
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Confirmation,
            start_date: today,
            category_id: None,
            budget_ids: vec![],
            note: "月费".to_owned(),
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
    store
        .insert_recurring_occurrence_if_absent(&RecurringOccurrence {
            id: "rocc-n4".to_owned(),
            rule_id: rule.id.clone(),
            occurrence_key: "2026-09-22".to_owned(),
            due_date: today,
            status: RecurringOccurrenceStatus::Pending,
            transaction_id: None,
            created_at: NOW,
        })
        .unwrap();

    let old_fp = recurring_rule_state_fingerprint(&rule);
    let snap = store.load_snapshot().unwrap();
    let mut plan = LedgerCommand::RecordExpense(RecordExpenseInput {
        operation_id: "op-n4-1".to_owned(),
        transaction_id: "tx-n4-1".to_owned(),
        amount: Money::from_cents(1_000),
        timestamps: TransactionTimestamps::new(NOW, today, NOW),
        category_id: None,
        budget_ids: vec![],
        note: "月费".to_owned(),
    })
    .plan_on(&snap)
    .unwrap();
    plan.recurring_occurrence_action = Some(RecurringOccurrencePlanAction::ConfirmPending {
        occurrence_id: "rocc-n4".to_owned(),
        transaction_id: "tx-n4-1".to_owned(),
        expected_rule_id: Some(rule.id.clone()),
        expected_rule_fingerprint: Some(old_fp),
    });

    // Mutate rule amount at the exact same timestamp `NOW`.
    rule.template.amount_cents = 5_000;
    store.update_recurring_rule(&rule).unwrap();

    let err = store
        .commit_plan(&plan, "record_expense", "k-n4-1", NOW)
        .unwrap_err();
    assert_eq!(err.code(), codes::STALE_PLAN);

    let after = store.load_snapshot().unwrap();
    assert_eq!(after.revision, 0);
    assert!(after.transactions.is_empty());
    assert!(after.postings.is_empty());
    assert_eq!(
        store.find_recurring_occurrence("rocc-n4").unwrap().status,
        RecurringOccurrenceStatus::Pending
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn n3_schedule_effective_from_roundtrips_through_grdb_interop() {
    let dir = unique_dir("n3-interop");
    let src_dek = Dek::from_bytes([0x42; 32]);
    let mut src_db = SqlCipherDatabase::open(&dir.join("src.db"), &src_dek).unwrap();
    LedgerSchema::migrate(&mut src_db, NOW).unwrap();
    let mut store = SqlCipherLedgerStore::from_database(src_db).unwrap();
    let effective = LedgerDate::parse("2026-09-23").unwrap();
    let rule = RecurringRule {
        id: "rec-eff".to_owned(),
        name: "宽带".to_owned(),
        template: RecurringRuleTemplate {
            amount_cents: 9_900,
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: LedgerDate::parse("2026-09-01").unwrap(),
            category_id: None,
            budget_ids: vec![],
            note: "未来生效".to_owned(),
            paused_intervals: vec![],
            schedule_effective_from: Some(effective),
            history_segments: vec![],
            pending_snapshots: BTreeMap::new(),
        },
        is_enabled: true,
        created_at: NOW,
        updated_at: NOW,
    };
    store.create_recurring_rule(&rule).unwrap();

    let grdb_path = dir.join("grdb.db");
    let grdb_dek = Dek::generate();
    export_windows_to_grdb_encrypted(store.database(), &grdb_path, &grdb_dek, NOW).unwrap();

    let grdb_db = SqlCipherDatabase::open_with_options(
        &grdb_path,
        &grdb_dek,
        SqlCipherKeyMode::HexPassphrase,
        false,
        false,
        false,
    )
    .unwrap();
    let dest_db_path = dir.join("dst.db");
    let dst_dek = Dek::generate();
    import_grdb_to_windows_encrypted(&grdb_db, &dest_db_path, &dst_dek, NOW).unwrap();
    let dst_db = SqlCipherDatabase::open(&dest_db_path, &dst_dek).unwrap();
    let dst_store = SqlCipherLedgerStore::from_database(dst_db).unwrap();
    let loaded = dst_store.find_recurring_rule("rec-eff").unwrap();
    assert_eq!(loaded.template.schedule_effective_from, Some(effective));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn f01_create_recurring_rule_idempotent_atomic_and_conflict() {
    let (dir, mut store) = setup_store("f01-create-idem");
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let rule = RecurringRule {
        id: "rec-idem-1".to_owned(),
        name: "房租".to_owned(),
        template: RecurringRuleTemplate {
            amount_cents: 300_000,
            cadence: RecurringCadence::Monthly { day_of_month: 1 },
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: today,
            category_id: None,
            budget_ids: vec![],
            note: "月付".to_owned(),
            paused_intervals: vec![],
            schedule_effective_from: None,
            history_segments: vec![],
            pending_snapshots: BTreeMap::new(),
        },
        is_enabled: true,
        created_at: NOW,
        updated_at: NOW,
    };

    let err_empty = store
        .create_recurring_rule_idempotent(&rule, "op-1", "   ", "fp-1", NOW)
        .unwrap_err();
    assert_eq!(err_empty.code(), codes::EMPTY_IDEMPOTENCY_KEY);

    let first = store
        .create_recurring_rule_idempotent(&rule, "op-1", "k-rec-1", "fp-1", NOW)
        .unwrap();
    assert!(!first.idempotent_replay);
    assert_eq!(first.rule_id, "rec-idem-1");
    assert_eq!(store.load_snapshot().unwrap().revision, 1);

    let replay = store
        .create_recurring_rule_idempotent(&rule, "op-1", "k-rec-1", "fp-1", NOW)
        .unwrap();
    assert!(replay.idempotent_replay);
    assert_eq!(replay.rule_id, "rec-idem-1");
    assert_eq!(store.load_snapshot().unwrap().revision, 1);
    assert_eq!(store.list_recurring_rules().unwrap().len(), 1);

    let conflict = store
        .create_recurring_rule_idempotent(&rule, "op-2", "k-rec-1", "fp-different", NOW)
        .unwrap_err();
    assert_eq!(conflict.code(), codes::IDEMPOTENCY_CONFLICT);
    assert_eq!(store.list_recurring_rules().unwrap().len(), 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn f03_history_segments_and_pending_snapshots_roundtrip_grdb_interop() {
    let dir = unique_dir("f03-interop");
    let src_dek = Dek::from_bytes([0x55; 32]);
    let mut src_db = SqlCipherDatabase::open(&dir.join("src.db"), &src_dek).unwrap();
    LedgerSchema::migrate(&mut src_db, NOW).unwrap();
    let mut store = SqlCipherLedgerStore::from_database(src_db).unwrap();
    let start_401 = LedgerDate::parse("2025-08-17").unwrap();
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let tomorrow = today.next_day().unwrap();

    let mut pending_snapshots = BTreeMap::new();
    pending_snapshots.insert(
        "2026-09-22".to_owned(),
        RecurringTemplateSnapshot {
            amount_cents: 1_000,
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Confirmation,
            category_id: None,
            budget_ids: vec![],
            note: "frozen-old".to_owned(),
        },
    );
    let rule = RecurringRule {
        id: "rec-f03".to_owned(),
        name: "订阅".to_owned(),
        template: RecurringRuleTemplate {
            amount_cents: 5_000,
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Confirmation,
            start_date: start_401,
            category_id: None,
            budget_ids: vec![],
            note: "new".to_owned(),
            paused_intervals: vec![],
            schedule_effective_from: Some(tomorrow),
            history_segments: vec![RecurringHistorySegment {
                from_date: start_401,
                to_date: today,
                amount_cents: 1_000,
                cadence: RecurringCadence::Daily,
                execution_mode: RecurringExecutionMode::Confirmation,
                category_id: None,
                budget_ids: vec![],
                note: "old".to_owned(),
            }],
            pending_snapshots,
        },
        is_enabled: true,
        created_at: NOW,
        updated_at: NOW,
    };
    store.create_recurring_rule(&rule).unwrap();
    store
        .insert_recurring_occurrence_if_absent(&RecurringOccurrence {
            id: "rocc-f03-22".to_owned(),
            rule_id: "rec-f03".to_owned(),
            occurrence_key: "2026-09-22".to_owned(),
            due_date: today,
            status: RecurringOccurrenceStatus::Pending,
            transaction_id: None,
            created_at: NOW,
        })
        .unwrap();

    let grdb_path = dir.join("grdb.db");
    let grdb_dek = Dek::generate();
    export_windows_to_grdb_encrypted(store.database(), &grdb_path, &grdb_dek, NOW).unwrap();
    let grdb_db = SqlCipherDatabase::open_with_options(
        &grdb_path,
        &grdb_dek,
        SqlCipherKeyMode::HexPassphrase,
        false,
        false,
        false,
    )
    .unwrap();
    let dest_db_path = dir.join("dst.db");
    let dst_dek = Dek::generate();
    import_grdb_to_windows_encrypted(&grdb_db, &dest_db_path, &dst_dek, NOW).unwrap();
    let dst_db = SqlCipherDatabase::open(&dest_db_path, &dst_dek).unwrap();
    let dst_store = SqlCipherLedgerStore::from_database(dst_db).unwrap();
    let view = dst_store.query_recurring_view(today, 30, 0).unwrap();
    assert_eq!(view.pending_occurrences[0].amount_cents, 1_000);
    assert_eq!(view.pending_occurrences[0].note, "frozen-old");
    assert_eq!(view.rules[0].skipped_before_window_count, 35);

    let _ = fs::remove_dir_all(&dir);
}
