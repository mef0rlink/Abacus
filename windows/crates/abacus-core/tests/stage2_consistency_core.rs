use std::collections::BTreeMap;

use abacus_core::codes;
use abacus_core::domain::{
    Category, ChangePlan, CreateBudgetInput, DateRange, ImpactPlanner, IncomeAllocationInput,
    LedgerDate, LedgerInvariants, LedgerSnapshot, Money, RecordExpenseInput, RecordIncomeInput,
    RecordRefundInput, TransactionTimestamps, UpdateBudgetInput, UpdateTransactionInput,
    UpdateTransactionPayload,
};

fn empty_snapshot() -> LedgerSnapshot {
    let mut snap = LedgerSnapshot::new_empty("pool-savings", "pool-unallocated");
    snap.categories.push(Category {
        id: "cat-food".into(),
        name: "餐饮".into(),
        is_preset: true,
        deleted_at: None,
    });
    snap
}

fn apply(snap: LedgerSnapshot, plan: &ChangePlan) -> LedgerSnapshot {
    LedgerInvariants::validate_plan_into_snapshot(snap, plan).expect("plan invariants valid")
}

#[test]
fn h9_archived_out_of_range_kept_link_allows_note_and_amount_edit_on_same_date() {
    let d = |y, m, day| LedgerDate::new(y, m, day).unwrap();
    let mut snap = empty_snapshot();

    let sep1 = d(2026, 9, 1);
    let sep2 = d(2026, 9, 2);
    let sep5 = d(2026, 9, 5);
    let sep10 = d(2026, 9, 10);
    let sep30 = d(2026, 9, 30);
    let oct1 = d(2026, 10, 1);

    let t_sep2: i64 = 1_788_321_600; // 2026-09-02T12:00:00+08:00
    let t_sep5: i64 = t_sep2 + 3 * 86_400;
    let t_oct1: i64 = 1_790_827_200; // 2026-10-01T12:00:00+08:00

    let p_b = ImpactPlanner::plan_create_budget(
        &snap,
        &CreateBudgetInput {
            operation_id: "op-b".into(),
            budget_id: "b-sep".into(),
            pool_id: "pool-b-sep".into(),
            name: "九月预算".into(),
            amount: Money::from_cents(10_000),
            range: DateRange::new(sep1, sep30).unwrap(),
            recorded_at: t_sep2,
        },
        sep2,
    )
    .unwrap();
    snap = apply(snap, &p_b);

    let p_b2 = ImpactPlanner::plan_create_budget(
        &snap,
        &CreateBudgetInput {
            operation_id: "op-b2".into(),
            budget_id: "b-other".into(),
            pool_id: "pool-b-other".into(),
            name: "其他归档预算".into(),
            amount: Money::from_cents(5_000),
            range: DateRange::new(sep10, sep30).unwrap(),
            recorded_at: t_sep2,
        },
        sep2,
    )
    .unwrap();
    snap = apply(snap, &p_b2);

    let p_exp = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-exp".into(),
            transaction_id: "tx-exp".into(),
            amount: Money::from_cents(3_000),
            timestamps: TransactionTimestamps::new(t_sep2 + 900, sep2, t_sep2 + 900),
            category_id: Some("cat-food".into()),
            budget_ids: vec!["b-sep".into()],
            note: "orig".into(),
        },
    )
    .unwrap();
    snap = apply(snap, &p_exp);

    // Move b-sep start to sep10 while explicitly keeping out-of-range tx-exp (R27)
    let p_upd_b = ImpactPlanner::plan_update_budget(
        &snap,
        &UpdateBudgetInput {
            operation_id: "op-upd-b".into(),
            budget_id: "b-sep".into(),
            name: "九月预算".into(),
            amount: Money::from_cents(10_000),
            range: DateRange::new(sep10, sep30).unwrap(),
            unlink_out_of_range_expense_ids: vec![],
            confirm_keep_out_of_range_expenses: true,
            recorded_at: t_sep2 + 1_200,
        },
        sep2,
    )
    .unwrap();
    snap = apply(snap, &p_upd_b);

    // Archive both budgets on Oct 1
    let p_arch1 = ImpactPlanner::plan_archive_budget(
        &snap,
        &abacus_core::domain::ArchiveBudgetInput {
            operation_id: "op-arch-1".into(),
            budget_id: "b-sep".into(),
            today: oct1,
            recorded_at: t_oct1,
        },
    )
    .unwrap();
    snap = apply(snap, &p_arch1);

    let p_arch2 = ImpactPlanner::plan_archive_budget(
        &snap,
        &abacus_core::domain::ArchiveBudgetInput {
            operation_id: "op-arch-2".into(),
            budget_id: "b-other".into(),
            today: oct1,
            recorded_at: t_oct1 + 1,
        },
    )
    .unwrap();
    snap = apply(snap, &p_arch2);

    // 1. Note-only edit keeping existing archived out-of-range link on SAME date succeeds
    let note_payload = UpdateTransactionPayload::Expense {
        amount: Money::from_cents(3_000),
        timestamps: TransactionTimestamps::new(t_oct1, sep2, t_oct1),
        category_id: Some("cat-food".into()),
        budget_ids: vec!["b-sep".into()],
        note: "updated-note".into(),
    };
    let prev =
        ImpactPlanner::preview_update_transaction(&snap, "tx-exp", &note_payload, t_oct1).unwrap();
    assert!(
        prev.is_feasible,
        "expected feasible: {:?}",
        prev.blocking_reason
    );

    let p_note = ImpactPlanner::plan_update_transaction(
        &snap,
        &UpdateTransactionInput {
            operation_id: "op-note".into(),
            transaction_id: "tx-exp".into(),
            payload: note_payload,
            replacement_selections: BTreeMap::new(),
            recorded_at: t_oct1,
        },
    )
    .unwrap();
    assert!(p_note.postings_to_add.is_empty());
    let snap_after_note = apply(snap.clone(), &p_note);
    let tx_after = snap_after_note
        .transactions
        .iter()
        .find(|t| t.id == "tx-exp")
        .unwrap();
    assert_eq!(tx_after.note, "updated-note");
    assert_eq!(tx_after.occurred_at, t_sep2 + 900);

    // 2. Moving date to sep5 while keeping out-of-range archived link is rejected
    let move_payload = UpdateTransactionPayload::Expense {
        amount: Money::from_cents(3_000),
        timestamps: TransactionTimestamps::new(t_sep5, sep5, t_oct1),
        category_id: Some("cat-food".into()),
        budget_ids: vec!["b-sep".into()],
        note: "moved".into(),
    };
    let prev_move =
        ImpactPlanner::preview_update_transaction(&snap, "tx-exp", &move_payload, t_oct1).unwrap();
    assert!(!prev_move.is_feasible);
    let err_move = ImpactPlanner::plan_update_transaction(
        &snap,
        &UpdateTransactionInput {
            operation_id: "op-move".into(),
            transaction_id: "tx-exp".into(),
            payload: move_payload,
            replacement_selections: BTreeMap::new(),
            recorded_at: t_oct1,
        },
    )
    .unwrap_err();
    assert_eq!(err_move.code(), codes::BUDGET_ARCHIVED_OUT_OF_RANGE);

    // 3. Adding a NEW link to another out-of-range archived budget is rejected
    let add_new_payload = UpdateTransactionPayload::Expense {
        amount: Money::from_cents(3_000),
        timestamps: TransactionTimestamps::new(t_oct1, sep2, t_oct1),
        category_id: Some("cat-food".into()),
        budget_ids: vec!["b-sep".into(), "b-other".into()],
        note: "new-link".into(),
    };
    let prev_new =
        ImpactPlanner::preview_update_transaction(&snap, "tx-exp", &add_new_payload, t_oct1)
            .unwrap();
    assert!(!prev_new.is_feasible);
    let err_new = ImpactPlanner::plan_update_transaction(
        &snap,
        &UpdateTransactionInput {
            operation_id: "op-new".into(),
            transaction_id: "tx-exp".into(),
            payload: add_new_payload,
            replacement_selections: BTreeMap::new(),
            recorded_at: t_oct1,
        },
    )
    .unwrap_err();
    assert_eq!(err_new.code(), codes::BUDGET_ARCHIVED_OUT_OF_RANGE);
}

#[test]
fn n2_same_date_edit_preserves_occurred_at_for_expense_income_and_refund() {
    let d = |y, m, day| LedgerDate::new(y, m, day).unwrap();
    let sep22 = d(2026, 9, 22);
    let sep20 = d(2026, 9, 20);
    let t_exp: i64 = 1_790_054_100; // 2026-09-22T13:15:00+08:00
    let t_inc: i64 = t_exp + 120;
    let t_ref: i64 = t_exp + 240;
    let t_next_day: i64 = t_exp + 86_400;
    let t_moved: i64 = 1_789_876_800; // 2026-09-20T12:00:00+08:00

    let mut snap = empty_snapshot();
    snap = apply(
        snap.clone(),
        &ImpactPlanner::plan_record_expense(
            &snap,
            &RecordExpenseInput {
                operation_id: "op-e".into(),
                transaction_id: "tx-e".into(),
                amount: Money::from_cents(123),
                timestamps: TransactionTimestamps::new(t_exp, sep22, t_exp),
                category_id: Some("cat-food".into()),
                budget_ids: vec![],
                note: "e0".into(),
            },
        )
        .unwrap(),
    );
    snap = apply(
        snap.clone(),
        &ImpactPlanner::plan_record_income(
            &snap,
            &RecordIncomeInput {
                operation_id: "op-i".into(),
                transaction_id: "tx-i".into(),
                amount: Money::from_cents(500),
                timestamps: TransactionTimestamps::new(t_inc, sep22, t_inc),
                category_id: None,
                allocations: vec![IncomeAllocationInput {
                    target_pool_id: "pool-savings".into(),
                    amount: Money::from_cents(500),
                }],
                note: "i0".into(),
            },
        )
        .unwrap(),
    );
    snap = apply(
        snap.clone(),
        &ImpactPlanner::plan_record_refund(
            &snap,
            &RecordRefundInput {
                operation_id: "op-r".into(),
                transaction_id: "tx-r".into(),
                original_expense_id: "tx-e".into(),
                amount: Money::from_cents(23),
                timestamps: TransactionTimestamps::new(t_ref, sep22, t_ref),
                note: "r0".into(),
            },
        )
        .unwrap(),
    );

    // Same-date edits next day preserve original occurred_at & recorded_at
    snap = apply(
        snap.clone(),
        &ImpactPlanner::plan_update_transaction(
            &snap,
            &UpdateTransactionInput {
                operation_id: "op-ue".into(),
                transaction_id: "tx-e".into(),
                payload: UpdateTransactionPayload::Expense {
                    amount: Money::from_cents(123),
                    timestamps: TransactionTimestamps::new(t_next_day, sep22, t_next_day),
                    category_id: Some("cat-food".into()),
                    budget_ids: vec![],
                    note: "e1".into(),
                },
                replacement_selections: BTreeMap::new(),
                recorded_at: t_next_day,
            },
        )
        .unwrap(),
    );
    snap = apply(
        snap.clone(),
        &ImpactPlanner::plan_update_transaction(
            &snap,
            &UpdateTransactionInput {
                operation_id: "op-ui".into(),
                transaction_id: "tx-i".into(),
                payload: UpdateTransactionPayload::Income {
                    amount: Money::from_cents(500),
                    timestamps: TransactionTimestamps::new(t_next_day, sep22, t_next_day),
                    category_id: None,
                    allocations: vec![IncomeAllocationInput {
                        target_pool_id: "pool-savings".into(),
                        amount: Money::from_cents(500),
                    }],
                    note: "i1".into(),
                },
                replacement_selections: BTreeMap::new(),
                recorded_at: t_next_day,
            },
        )
        .unwrap(),
    );
    snap = apply(
        snap.clone(),
        &ImpactPlanner::plan_update_transaction(
            &snap,
            &UpdateTransactionInput {
                operation_id: "op-ur".into(),
                transaction_id: "tx-r".into(),
                payload: UpdateTransactionPayload::Refund {
                    amount: Money::from_cents(23),
                    timestamps: TransactionTimestamps::new(t_next_day, sep22, t_next_day),
                    note: "r1".into(),
                },
                replacement_selections: BTreeMap::new(),
                recorded_at: t_next_day,
            },
        )
        .unwrap(),
    );

    let te = snap.transactions.iter().find(|t| t.id == "tx-e").unwrap();
    let ti = snap.transactions.iter().find(|t| t.id == "tx-i").unwrap();
    let tr = snap.transactions.iter().find(|t| t.id == "tx-r").unwrap();
    assert_eq!(te.occurred_at, t_exp);
    assert_eq!(te.recorded_at, t_exp);
    assert_eq!(ti.occurred_at, t_inc);
    assert_eq!(tr.occurred_at, t_ref);

    // Explicit date change updates occurred_at deterministically
    let snap_moved = apply(
        snap.clone(),
        &ImpactPlanner::plan_update_transaction(
            &snap,
            &UpdateTransactionInput {
                operation_id: "op-ue-move".into(),
                transaction_id: "tx-e".into(),
                payload: UpdateTransactionPayload::Expense {
                    amount: Money::from_cents(123),
                    timestamps: TransactionTimestamps::new(t_moved, sep20, t_next_day),
                    category_id: Some("cat-food".into()),
                    budget_ids: vec![],
                    note: "e2".into(),
                },
                replacement_selections: BTreeMap::new(),
                recorded_at: t_next_day,
            },
        )
        .unwrap(),
    );
    let te_moved = snap_moved
        .transactions
        .iter()
        .find(|t| t.id == "tx-e")
        .unwrap();
    assert_eq!(te_moved.accounting_date, sep20);
    assert_eq!(te_moved.occurred_at, t_moved);
    assert_eq!(te_moved.recorded_at, t_exp);
}
