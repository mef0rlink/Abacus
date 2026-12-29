use std::collections::BTreeMap;

use abacus_core::codes;
use abacus_core::domain::{
    due_dates_in_range, CreateBudgetInput, DateRange, ImpactPlanner, LedgerDate, LedgerSnapshot,
    Money, RecordExpenseInput, RecordRefundInput, RecurringCadence, RecurringExecutionMode,
    RecurringRuleTemplate, RestoreTrashGroupInput, SoftDeleteTransactionInput,
    TransactionTimestamps, UpdateTransactionInput, UpdateTransactionPayload,
};

const BASE_TS: i64 = 1_790_049_600; // 2026-09-22T12:00:00+08:00

fn ts(date: &str, recorded_at: i64) -> TransactionTimestamps {
    let d = LedgerDate::parse(date).unwrap();
    TransactionTimestamps::new(recorded_at, d, recorded_at)
}

#[test]
fn r12_due_dates_skip_paused_intervals_and_preserve_offline_gaps() {
    let mut tpl = RecurringRuleTemplate {
        amount_cents: 1_500,
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: LedgerDate::parse("2026-09-01").unwrap(),
        category_id: None,
        budget_ids: vec![],
        note: "咖啡".to_owned(),
        paused_intervals: vec![],
        schedule_effective_from: None,
        history_segments: vec![],
        pending_snapshots: BTreeMap::new(),
    };

    // Pause from Sep 3 (inclusive) until Sep 6 (exclusive) => skips Sep 3, 4, 5
    tpl.record_disabled_on(LedgerDate::parse("2026-09-03").unwrap());
    // Re-calling disable while already paused is a no-op
    tpl.record_disabled_on(LedgerDate::parse("2026-09-04").unwrap());
    tpl.record_enabled_on(LedgerDate::parse("2026-09-06").unwrap());

    // Same-day disable + enable cancels out (empty interval)
    tpl.record_disabled_on(LedgerDate::parse("2026-09-08").unwrap());
    tpl.record_enabled_on(LedgerDate::parse("2026-09-08").unwrap());

    let dates = due_dates_in_range(
        &tpl,
        LedgerDate::parse("2026-09-01").unwrap(),
        LedgerDate::parse("2026-09-10").unwrap(),
    )
    .unwrap();
    let iso: Vec<String> = dates.into_iter().map(|d| d.to_iso_string()).collect();
    assert_eq!(
        iso,
        vec![
            "2026-09-01",
            "2026-09-02",
            "2026-09-06",
            "2026-09-07",
            "2026-09-08",
            "2026-09-09",
            "2026-09-10",
        ]
    );

    // Still-paused rule skips everything from paused_from onward
    tpl.record_disabled_on(LedgerDate::parse("2026-09-11").unwrap());
    let dates2 = due_dates_in_range(
        &tpl,
        LedgerDate::parse("2026-09-10").unwrap(),
        LedgerDate::parse("2026-09-14").unwrap(),
    )
    .unwrap();
    assert_eq!(dates2, vec![LedgerDate::parse("2026-09-10").unwrap()]);
}

#[test]
fn r20_standalone_refund_restore_preview_checks_date_order_and_cumulative_cap() {
    let mut snap = LedgerSnapshot::new_empty("pool-savings", "pool-unallocated");
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let range = DateRange::new(
        LedgerDate::parse("2026-09-01").unwrap(),
        LedgerDate::parse("2026-09-30").unwrap(),
    )
    .unwrap();

    // Create budget (100 yuan) + expense (100 yuan on Sep 10) + refund (60 yuan on Sep 12)
    let p_b = ImpactPlanner::plan_create_budget(
        &snap,
        &CreateBudgetInput {
            operation_id: "op-b1".to_owned(),
            budget_id: "b1".to_owned(),
            pool_id: "pool-b1".to_owned(),
            name: "餐饮".to_owned(),
            amount: Money::from_cents(10_000),
            range,
            recorded_at: BASE_TS,
        },
        today,
    )
    .unwrap();
    snap = snap.apply_plan(&p_b).unwrap();

    let p_e = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-e1".to_owned(),
            transaction_id: "tx-e1".to_owned(),
            amount: Money::from_cents(10_000),
            timestamps: ts("2026-09-10", BASE_TS + 1),
            category_id: None,
            budget_ids: vec!["b1".to_owned()],
            note: "聚餐".to_owned(),
        },
    )
    .unwrap();
    snap = snap.apply_plan(&p_e).unwrap();

    let p_r1 = ImpactPlanner::plan_record_refund(
        &snap,
        &RecordRefundInput {
            operation_id: "op-r1".to_owned(),
            transaction_id: "tx-r1".to_owned(),
            original_expense_id: "tx-e1".to_owned(),
            amount: Money::from_cents(6_000),
            timestamps: ts("2026-09-12", BASE_TS + 2),
            note: "部分退款".to_owned(),
        },
    )
    .unwrap();
    snap = snap.apply_plan(&p_r1).unwrap();

    // Delete refund into trash
    let p_del = ImpactPlanner::plan_soft_delete_transaction(
        &snap,
        &SoftDeleteTransactionInput {
            operation_id: "op-del-r1".to_owned(),
            group_id: "grp-r1".to_owned(),
            transaction_id: "tx-r1".to_owned(),
            replacement_selections: BTreeMap::new(),
            deleted_at: BASE_TS + 3,
        },
    )
    .unwrap();
    snap = snap.apply_plan(&p_del).unwrap();

    // Case A: move original expense date AFTER the deleted refund date (Sep 15 > Sep 12)
    let mut snap_date = snap.clone();
    let p_upd = ImpactPlanner::plan_update_transaction(
        &snap_date,
        &UpdateTransactionInput {
            operation_id: "op-upd-e1".to_owned(),
            transaction_id: "tx-e1".to_owned(),
            payload: UpdateTransactionPayload::Expense {
                amount: Money::from_cents(10_000),
                timestamps: ts("2026-09-15", BASE_TS + 4),
                category_id: None,
                budget_ids: vec!["b1".to_owned()],
                note: "聚餐".to_owned(),
            },
            replacement_selections: BTreeMap::new(),
            recorded_at: BASE_TS + 4,
        },
    )
    .unwrap();
    snap_date = snap_date.apply_plan(&p_upd).unwrap();

    let prev_date = ImpactPlanner::preview_restore_trash_group(&snap_date, "grp-r1").unwrap();
    assert!(!prev_date.is_feasible);
    assert!(prev_date
        .blocking_reason
        .as_deref()
        .is_some_and(|m| m.contains("早于原支出")));
    let err_date = ImpactPlanner::plan_restore_trash_group(
        &snap_date,
        &RestoreTrashGroupInput {
            operation_id: "op-rest-date".to_owned(),
            group_id: "grp-r1".to_owned(),
            today,
            replacement_selections: BTreeMap::new(),
            unlink_deleted_budgets: false,
            recorded_at: BASE_TS + 5,
        },
    )
    .unwrap_err();
    assert_eq!(err_date.code(), codes::INVALID_DATE);

    // Case B: add a new refund occupying 80 yuan so restoring the 60 yuan refund exceeds 100 yuan
    let mut snap_cap = snap;
    let p_r2 = ImpactPlanner::plan_record_refund(
        &snap_cap,
        &RecordRefundInput {
            operation_id: "op-r2".to_owned(),
            transaction_id: "tx-r2".to_owned(),
            original_expense_id: "tx-e1".to_owned(),
            amount: Money::from_cents(8_000),
            timestamps: ts("2026-09-14", BASE_TS + 4),
            note: "新退款".to_owned(),
        },
    )
    .unwrap();
    snap_cap = snap_cap.apply_plan(&p_r2).unwrap();

    let prev_cap = ImpactPlanner::preview_restore_trash_group(&snap_cap, "grp-r1").unwrap();
    assert!(!prev_cap.is_feasible);
    assert!(prev_cap
        .blocking_reason
        .as_deref()
        .is_some_and(|m| m.contains("超过原支出金额")));
    let err_cap = ImpactPlanner::plan_restore_trash_group(
        &snap_cap,
        &RestoreTrashGroupInput {
            operation_id: "op-rest-cap".to_owned(),
            group_id: "grp-r1".to_owned(),
            today,
            replacement_selections: BTreeMap::new(),
            unlink_deleted_budgets: false,
            recorded_at: BASE_TS + 5,
        },
    )
    .unwrap_err();
    assert_eq!(err_cap.code(), codes::REFUND_EXCEEDS_EXPENSE);
}
