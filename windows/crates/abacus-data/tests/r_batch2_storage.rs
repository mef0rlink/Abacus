use std::collections::BTreeMap;
use std::path::PathBuf;

use abacus_core::application::{LedgerCommand, LedgerStore};
use abacus_core::codes;
use abacus_core::domain::{
    CreateBudgetInput, CreateCategoryInput, DateRange, LedgerDate, Money, RecordExpenseInput,
    RecurringCadence, RecurringExecutionMode, RecurringOccurrence, RecurringOccurrencePlanAction,
    RecurringOccurrenceStatus, RecurringRule, RecurringRuleTemplate, TransactionTimestamps,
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
fn r13_editing_recurring_template_does_not_rewrite_recorded_occurrence_display() {
    let (_dir, mut store) = setup_store("abacus-r13-store");
    let today = LedgerDate::parse("2026-09-22").unwrap();

    // Create custom category and budget
    let snap = store.load_snapshot().unwrap();
    let cat_plan = LedgerCommand::CreateCategory(CreateCategoryInput {
        operation_id: "op-c1".to_owned(),
        category_id: "cat-sub".to_owned(),
        name: "旧分类".to_owned(),
        recorded_at: NOW,
    })
    .plan_on(&snap)
    .unwrap();
    store
        .commit_plan(&cat_plan, "create_category", "k-c1", NOW)
        .unwrap();

    let snap = store.load_snapshot().unwrap();
    let b_plan = LedgerCommand::CreateBudget {
        input: CreateBudgetInput {
            operation_id: "op-b1".to_owned(),
            budget_id: "bdg-1".to_owned(),
            pool_id: "pool-b1".to_owned(),
            name: "旧预算".to_owned(),
            amount: Money::from_cents(20_000),
            range: DateRange::new(
                LedgerDate::parse("2026-09-01").unwrap(),
                LedgerDate::parse("2026-09-30").unwrap(),
            )
            .unwrap(),
            recorded_at: NOW,
        },
        today,
    }
    .plan_on(&snap)
    .unwrap();
    store
        .commit_plan(&b_plan, "create_budget", "k-b1", NOW)
        .unwrap();

    let mut rule = RecurringRule {
        id: "rec-1".to_owned(),
        name: "订阅".to_owned(),
        template: RecurringRuleTemplate {
            amount_cents: 1_000, // 10.00 yuan
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: today,
            category_id: Some("cat-sub".to_owned()),
            budget_ids: vec!["bdg-1".to_owned()],
            note: "旧备注".to_owned(),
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

    // Commit a recorded occurrence of 10 yuan atomically
    let snap = store.load_snapshot().unwrap();
    let mut plan = LedgerCommand::RecordExpense(RecordExpenseInput {
        operation_id: "op-rec-1".to_owned(),
        transaction_id: "tx-rec-1".to_owned(),
        amount: Money::from_cents(1_000),
        timestamps: TransactionTimestamps::new(NOW, today, NOW),
        category_id: Some("cat-sub".to_owned()),
        budget_ids: vec!["bdg-1".to_owned()],
        note: "旧备注".to_owned(),
    })
    .plan_on(&snap)
    .unwrap();
    plan.recurring_occurrence_action = Some(RecurringOccurrencePlanAction::InsertRecorded(
        RecurringOccurrence {
            id: "rocc-1".to_owned(),
            rule_id: "rec-1".to_owned(),
            occurrence_key: "2026-09-22".to_owned(),
            due_date: today,
            status: RecurringOccurrenceStatus::Recorded,
            transaction_id: Some("tx-rec-1".to_owned()),
            created_at: NOW,
        },
    ));
    store
        .commit_plan(&plan, "record_expense", "k-rec-1", NOW)
        .unwrap();

    // Now edit template to 50 yuan, uncategorized, no budgets, new note
    rule.template.amount_cents = 5_000;
    rule.template.category_id = None;
    rule.template.budget_ids = vec![];
    rule.template.note = "新备注".to_owned();
    store.update_recurring_rule(&rule).unwrap();

    let view = store.query_recurring_view(today, 30, 0).unwrap();
    assert_eq!(view.rules[0].amount_cents, 5_000);
    assert_eq!(view.recent_occurrences.len(), 1);
    let rec = &view.recent_occurrences[0];
    assert_eq!(rec.amount_cents, 1_000);
    assert_eq!(rec.category_name, "旧分类");
    assert_eq!(rec.budget_ids, vec!["bdg-1".to_owned()]);
    assert_eq!(rec.budget_names, vec!["旧预算".to_owned()]);
    assert_eq!(rec.note, "旧备注");
}

#[test]
fn r14_skip_and_confirm_are_atomic_and_rollback_on_occurrence_update_failure() {
    let (_dir, mut store) = setup_store("abacus-r14-store");
    let today = LedgerDate::parse("2026-09-22").unwrap();

    let rule = RecurringRule {
        id: "rec-1".to_owned(),
        name: "宽带".to_owned(),
        template: RecurringRuleTemplate {
            amount_cents: 9_900,
            cadence: RecurringCadence::Monthly { day_of_month: 22 },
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
            id: "rocc-skip".to_owned(),
            rule_id: "rec-1".to_owned(),
            occurrence_key: "2026-09-22".to_owned(),
            due_date: today,
            status: RecurringOccurrenceStatus::Pending,
            transaction_id: None,
            created_at: NOW,
        })
        .unwrap();

    // Build confirm plan while pending
    let snap = store.load_snapshot().unwrap();
    let mut confirm_plan = LedgerCommand::RecordExpense(RecordExpenseInput {
        operation_id: "op-conf-1".to_owned(),
        transaction_id: "tx-conf-1".to_owned(),
        amount: Money::from_cents(9_900),
        timestamps: TransactionTimestamps::new(NOW, today, NOW),
        category_id: None,
        budget_ids: vec![],
        note: "月费".to_owned(),
    })
    .plan_on(&snap)
    .unwrap();
    confirm_plan.recurring_occurrence_action =
        Some(RecurringOccurrencePlanAction::ConfirmPending {
            occurrence_id: "rocc-skip".to_owned(),
            transaction_id: "tx-conf-1".to_owned(),
            expected_rule_id: None,
            expected_rule_fingerprint: None,
        });

    // Skip exclusively
    store
        .skip_recurring_occurrence_if_pending("rocc-skip")
        .unwrap();
    // Second skip fails
    assert_eq!(
        store
            .skip_recurring_occurrence_if_pending("rocc-skip")
            .unwrap_err()
            .code(),
        codes::RECURRING_OCCURRENCE_ALREADY_PROCESSED
    );
    // Committing stale confirm plan MUST fail and write zero transactions
    let err = store
        .commit_plan(&confirm_plan, "record_expense", "k-conf-1", NOW)
        .unwrap_err();
    assert_eq!(err.code(), codes::RECURRING_OCCURRENCE_ALREADY_PROCESSED);
    let after = store.load_snapshot().unwrap();
    assert!(after.transactions.is_empty());
    assert_eq!(after.revision, 0);

    // Trigger failure on recurring_occurrences UPDATE must roll back the entire transaction
    store
        .insert_recurring_occurrence_if_absent(&RecurringOccurrence {
            id: "rocc-fail".to_owned(),
            rule_id: "rec-1".to_owned(),
            occurrence_key: "2026-09-21".to_owned(),
            due_date: LedgerDate::parse("2026-09-21").unwrap(),
            status: RecurringOccurrenceStatus::Pending,
            transaction_id: None,
            created_at: NOW,
        })
        .unwrap();
    store
        .database()
        .connection()
        .execute_batch(
            "CREATE TRIGGER fail_occ_update BEFORE UPDATE ON recurring_occurrences \
             BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;",
        )
        .unwrap();

    let mut fail_plan = LedgerCommand::RecordExpense(RecordExpenseInput {
        operation_id: "op-conf-2".to_owned(),
        transaction_id: "tx-conf-2".to_owned(),
        amount: Money::from_cents(9_900),
        timestamps: TransactionTimestamps::new(NOW, today, NOW),
        category_id: None,
        budget_ids: vec![],
        note: "月费".to_owned(),
    })
    .plan_on(&after)
    .unwrap();
    fail_plan.recurring_occurrence_action = Some(RecurringOccurrencePlanAction::ConfirmPending {
        occurrence_id: "rocc-fail".to_owned(),
        transaction_id: "tx-conf-2".to_owned(),
        expected_rule_id: None,
        expected_rule_fingerprint: None,
    });
    assert!(store
        .commit_plan(&fail_plan, "record_expense", "k-conf-2", NOW)
        .is_err());

    let after_fail = store.load_snapshot().unwrap();
    assert!(after_fail.transactions.is_empty());
    assert_eq!(after_fail.revision, 0);
    assert_eq!(
        store.find_recurring_occurrence("rocc-fail").unwrap().status,
        RecurringOccurrenceStatus::Pending
    );
}
