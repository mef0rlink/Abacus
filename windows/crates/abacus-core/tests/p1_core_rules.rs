use abacus_core::domain::{
    budgets_overlap, compute_lot_remaining, compute_period_summary, compute_pool_balance,
    compute_pool_deficit, derive_budget_status, fifo_sorted_available_lots,
    find_overlapping_budgets, Budget, BudgetStatus, Category, CreateBudgetInput, DateRange,
    ExpenseBudgetLink, FundLot, ImpactPlanner, IncomeAllocation, IncomeAllocationInput, LedgerDate,
    LedgerInvariants, LedgerSnapshot, LotMovement, LotMovementKind, Money, PlanWarning, Pool,
    PoolKind, Posting, RecordExpenseInput, RecordIncomeInput, RecordRefundInput, Transaction,
    TransactionKind, TransactionTimestamps, UpdateBudgetInput, UNCATEGORIZED_LABEL,
};
use abacus_core::errors::{codes, ErrorCode};
use abacus_core::EXPECTED_PRESET_CATEGORIES;

const FIXTURE_CLOCK_TS: i64 = 1_790_049_600; // 2026-09-22T12:00:00+08:00

fn date(s: &str) -> LedgerDate {
    LedgerDate::parse(s).expect("valid date")
}

fn yuan(s: &str) -> Money {
    Money::from_yuan_str(s).expect("valid yuan")
}

fn fixture_now() -> i64 {
    let day = date("2026-09-22").to_epoch_days();
    day * 86_400 + 4 * 3600 // 2026-09-22T04:00:00Z == 12:00:00+08:00
}

fn base_snapshot() -> LedgerSnapshot {
    let mut snap = LedgerSnapshot::new_empty("pool-savings", "pool-unallocated");
    for (idx, name) in EXPECTED_PRESET_CATEGORIES.iter().enumerate() {
        snap.categories.push(Category {
            id: format!("cat-{}", idx + 1),
            name: (*name).to_owned(),
            is_preset: true,
            deleted_at: None,
        });
    }
    snap
}

fn apply_valid(snap: &LedgerSnapshot, plan: &abacus_core::domain::ChangePlan) -> LedgerSnapshot {
    LedgerInvariants::validate_plan_on_snapshot(snap, plan).expect("plan must preserve invariants")
}

#[test]
fn scenario_a_quick_expense_category_snapshot_and_backfill() {
    let mut snap = base_snapshot();
    let now = fixture_now();
    assert_eq!(
        LedgerDate::from_unix_timestamp_shanghai(now).unwrap(),
        date("2026-09-22")
    );
    assert_eq!(now, FIXTURE_CLOCK_TS);

    // 1. Expense with preset category and no budget linked
    let exp_plan = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-exp-1".into(),
            transaction_id: "tx-exp-1".into(),
            amount: yuan("38.50"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
            category_id: Some("cat-1".into()),
            budget_ids: vec![],
            note: "工作午餐".into(),
        },
    )
    .unwrap();
    assert!(!exp_plan.requires_confirmation);
    assert!(exp_plan.warnings.is_empty());
    snap = apply_valid(&snap, &exp_plan);

    // 2. Expense without category falls back to "未分类"
    let uncat_plan = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-exp-2".into(),
            transaction_id: "tx-exp-2".into(),
            amount: yuan("12.00"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now - 86_400 * 40, now)
                .unwrap(),
            category_id: None,
            budget_ids: vec![],
            note: "历史补记".into(),
        },
    )
    .unwrap();
    snap = apply_valid(&snap, &uncat_plan);

    let tx1 = snap
        .transactions
        .iter()
        .find(|t| t.id == "tx-exp-1")
        .unwrap();
    let tx2 = snap
        .transactions
        .iter()
        .find(|t| t.id == "tx-exp-2")
        .unwrap();
    assert_eq!(tx1.category_name_snapshot, "餐饮");
    assert_eq!(tx2.category_name_snapshot, UNCATEGORIZED_LABEL);
    assert_eq!(tx2.accounting_date, date("2026-08-13"));
    assert_eq!(tx2.recorded_at, now);

    // 3. Rename & soft-delete category: historical snapshot stays untouched, new entry rejected
    snap.categories[0].name = "外食餐饮".into();
    snap.categories[0].deleted_at = Some(now + 10);
    assert_eq!(
        snap.transactions
            .iter()
            .find(|t| t.id == "tx-exp-1")
            .unwrap()
            .category_name_snapshot,
        "餐饮"
    );

    let err = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-exp-3".into(),
            transaction_id: "tx-exp-3".into(),
            amount: yuan("10.00"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
            category_id: Some("cat-1".into()),
            budget_ids: vec![],
            note: "应失败".into(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code(), codes::CATEGORY_DELETED);

    // 4. Non-positive expense amount rejected
    let err = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-exp-4".into(),
            transaction_id: "tx-exp-4".into(),
            amount: Money::ZERO,
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
            category_id: None,
            budget_ids: vec![],
            note: "零金额".into(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code(), codes::INVALID_AMOUNT);
}

#[test]
fn scenario_b_overlapping_budgets_full_deduction_and_append_only_history() {
    let mut snap = base_snapshot();
    let now = fixture_now();
    let today = date("2026-09-22");

    let sept_range = DateRange::new(date("2026-09-01"), date("2026-09-30")).unwrap();
    let trip_range = DateRange::new(date("2026-09-20"), date("2026-09-25")).unwrap();
    let future_range = DateRange::new(date("2026-10-01"), date("2026-10-31")).unwrap();
    let past_range = DateRange::new(date("2026-08-01"), date("2026-08-31")).unwrap();

    // Status precedence: deleted > future / active / archived
    assert_eq!(
        derive_budget_status(sept_range, today, false),
        BudgetStatus::Active
    );
    assert_eq!(
        derive_budget_status(future_range, today, false),
        BudgetStatus::Future
    );
    assert_eq!(
        derive_budget_status(past_range, today, false),
        BudgetStatus::Archived
    );
    assert_eq!(
        derive_budget_status(sept_range, today, true),
        BudgetStatus::Deleted
    );
    assert_eq!(
        derive_budget_status(future_range, today, true),
        BudgetStatus::Deleted
    );

    let b1_plan = ImpactPlanner::plan_create_budget(
        &snap,
        &CreateBudgetInput {
            operation_id: "op-b1".into(),
            budget_id: "b-sept".into(),
            pool_id: "pool-b-sept".into(),
            name: "九月日常预算".into(),
            amount: yuan("3000.00"),
            range: sept_range,
            recorded_at: now,
        },
        today,
    )
    .unwrap();
    snap = apply_valid(&snap, &b1_plan);

    let b2_plan = ImpactPlanner::plan_create_budget(
        &snap,
        &CreateBudgetInput {
            operation_id: "op-b2".into(),
            budget_id: "b-trip".into(),
            pool_id: "pool-b-trip".into(),
            name: "短途旅行".into(),
            amount: yuan("500.00"),
            range: trip_range,
            recorded_at: now,
        },
        today,
    )
    .unwrap();
    snap = apply_valid(&snap, &b2_plan);

    assert!(budgets_overlap(&snap.budgets[0], &snap.budgets[1]));
    assert_eq!(find_overlapping_budgets(&snap.budgets, today).len(), 2);
    assert_eq!(
        find_overlapping_budgets(&snap.budgets, date("2026-09-10")).len(),
        1
    );

    // Duplicate budget selection in one expense is rejected
    let dup_err = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-dup".into(),
            transaction_id: "tx-dup".into(),
            amount: yuan("100.00"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
            category_id: Some("cat-1".into()),
            budget_ids: vec!["b-sept".into(), "b-sept".into()],
            note: "重复勾选".into(),
        },
    )
    .unwrap_err();
    assert_eq!(dup_err.code(), codes::DUPLICATE_BUDGET_LINK);

    // Multi-budget expense deducts FULL amount from every linked budget (no proration)
    let exp_plan = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-exp-multi".into(),
            transaction_id: "tx-exp-multi".into(),
            amount: yuan("200.00"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
            category_id: Some("cat-8".into()),
            budget_ids: vec!["b-sept".into(), "b-trip".into()],
            note: "景点门票".into(),
        },
    )
    .unwrap();
    assert!(!exp_plan.requires_confirmation);
    snap = apply_valid(&snap, &exp_plan);

    assert_eq!(
        compute_pool_balance("pool-b-sept", &snap.postings).unwrap(),
        yuan("2800.00")
    );
    assert_eq!(
        compute_pool_balance("pool-b-trip", &snap.postings).unwrap(),
        yuan("300.00")
    );
    for link in &snap.expense_budget_links {
        assert_eq!(link.deducted_amount, yuan("200.00"));
    }

    // Budget updates append history without overwriting prior changes
    let upd1 = ImpactPlanner::plan_update_budget(
        &snap,
        &UpdateBudgetInput {
            operation_id: "op-upd-1".into(),
            budget_id: "b-trip".into(),
            name: "短途旅行-追加".into(),
            amount: yuan("700.00"),
            range: trip_range,
            unlink_out_of_range_expense_ids: vec![],
            confirm_keep_out_of_range_expenses: false,
            recorded_at: now + 60,
        },
        today,
    )
    .unwrap();
    snap = apply_valid(&snap, &upd1);
    assert_eq!(
        compute_pool_balance("pool-b-trip", &snap.postings).unwrap(),
        yuan("500.00")
    );

    let upd2 = ImpactPlanner::plan_update_budget(
        &snap,
        &UpdateBudgetInput {
            operation_id: "op-upd-2".into(),
            budget_id: "b-trip".into(),
            name: "短途旅行-缩减".into(),
            amount: yuan("600.00"),
            range: trip_range,
            unlink_out_of_range_expense_ids: vec![],
            confirm_keep_out_of_range_expenses: false,
            recorded_at: now + 120,
        },
        today,
    )
    .unwrap();
    snap = apply_valid(&snap, &upd2);
    assert_eq!(
        compute_pool_balance("pool-b-trip", &snap.postings).unwrap(),
        yuan("400.00")
    );
    assert_eq!(snap.budget_changes.len(), 2);
    assert_eq!(snap.budget_changes[0].old_amount, yuan("500.00"));
    assert_eq!(snap.budget_changes[0].new_amount, yuan("700.00"));
    assert_eq!(snap.budget_changes[1].old_amount, yuan("700.00"));
    assert_eq!(snap.budget_changes[1].new_amount, yuan("600.00"));
}

#[test]
fn scenario_c_budget_overdraft_warning_and_deficit_tracking() {
    let mut snap = base_snapshot();
    let now = fixture_now();
    let today = date("2026-09-22");
    let sept_range = DateRange::new(date("2026-09-01"), date("2026-09-30")).unwrap();

    let b_plan = ImpactPlanner::plan_create_budget(
        &snap,
        &CreateBudgetInput {
            operation_id: "op-b".into(),
            budget_id: "b-food".into(),
            pool_id: "pool-food".into(),
            name: "餐饮预算".into(),
            amount: yuan("100.00"),
            range: sept_range,
            recorded_at: now,
        },
        today,
    )
    .unwrap();
    snap = apply_valid(&snap, &b_plan);

    // Expense pushes budget to -35.00
    let exp1 = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-e1".into(),
            transaction_id: "tx-e1".into(),
            amount: yuan("135.00"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
            category_id: Some("cat-1".into()),
            budget_ids: vec!["b-food".into()],
            note: "聚餐".into(),
        },
    )
    .unwrap();
    assert!(exp1.requires_confirmation);
    assert_eq!(exp1.warnings.len(), 1);
    match &exp1.warnings[0] {
        PlanWarning::BudgetOverdraft(w) => {
            assert_eq!(w.budget_id, "b-food");
            assert_eq!(w.balance_before, yuan("100.00"));
            assert_eq!(w.deducted_amount, yuan("135.00"));
            assert_eq!(w.balance_after, yuan("-35.00"));
            assert_eq!(w.overdraft_amount, yuan("35.00"));
        }
    }
    snap = apply_valid(&snap, &exp1);
    assert_eq!(
        compute_pool_balance("pool-food", &snap.postings).unwrap(),
        yuan("-35.00")
    );
    assert_eq!(
        compute_pool_deficit("pool-food", &snap.lot_movements).unwrap(),
        yuan("35.00")
    );
    assert!(
        fifo_sorted_available_lots("pool-food", &snap.fund_lots, &snap.lot_movements)
            .unwrap()
            .is_empty()
    );

    // Subsequent expense compounds deficit cleanly
    let exp2 = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-e2".into(),
            transaction_id: "tx-e2".into(),
            amount: yuan("15.00"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now + 60, now + 60)
                .unwrap(),
            category_id: Some("cat-1".into()),
            budget_ids: vec!["b-food".into()],
            note: "奶茶".into(),
        },
    )
    .unwrap();
    assert!(exp2.requires_confirmation);
    snap = apply_valid(&snap, &exp2);
    assert_eq!(
        compute_pool_balance("pool-food", &snap.postings).unwrap(),
        yuan("-50.00")
    );
    assert_eq!(
        compute_pool_deficit("pool-food", &snap.lot_movements).unwrap(),
        yuan("50.00")
    );
}

#[test]
fn scenario_f_split_income_and_compensate_before_issue() {
    let mut snap = base_snapshot();
    let now = fixture_now();
    let today = date("2026-09-22");
    let sept_range = DateRange::new(date("2026-09-01"), date("2026-09-30")).unwrap();

    snap = apply_valid(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-b".into(),
                budget_id: "b-daily".into(),
                pool_id: "pool-daily".into(),
                name: "日常预算".into(),
                amount: yuan("100.00"),
                range: sept_range,
                recorded_at: now,
            },
            today,
        )
        .unwrap(),
    );

    // Overdraw budget by 40.00 so deficit = 40.00
    snap = apply_valid(
        &snap,
        &ImpactPlanner::plan_record_expense(
            &snap,
            &RecordExpenseInput {
                operation_id: "op-e".into(),
                transaction_id: "tx-e".into(),
                amount: yuan("140.00"),
                timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
                category_id: Some("cat-1".into()),
                budget_ids: vec!["b-daily".into()],
                note: "超支支出".into(),
            },
        )
        .unwrap(),
    );
    assert_eq!(
        compute_pool_deficit("pool-daily", &snap.lot_movements).unwrap(),
        yuan("40.00")
    );

    // 1. Plain income to unallocated does NOT increase any budget
    let plain_inc = ImpactPlanner::plan_record_income(
        &snap,
        &RecordIncomeInput {
            operation_id: "op-inc-plain".into(),
            transaction_id: "tx-inc-plain".into(),
            amount: yuan("1000.00"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
            category_id: None,
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-unallocated".into(),
                amount: yuan("1000.00"),
            }],
            note: "兼职收入".into(),
        },
    )
    .unwrap();
    snap = apply_valid(&snap, &plain_inc);
    assert_eq!(
        compute_pool_balance("pool-unallocated", &snap.postings).unwrap(),
        yuan("1000.00")
    );
    assert_eq!(
        compute_pool_balance("pool-daily", &snap.postings).unwrap(),
        yuan("-40.00")
    );

    // 2. Mismatched allocation total rejected
    let mismatch_err = ImpactPlanner::plan_record_income(
        &snap,
        &RecordIncomeInput {
            operation_id: "op-inc-bad".into(),
            transaction_id: "tx-inc-bad".into(),
            amount: yuan("500.00"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
            category_id: None,
            allocations: vec![
                IncomeAllocationInput {
                    target_pool_id: "pool-savings".into(),
                    amount: yuan("300.00"),
                },
                IncomeAllocationInput {
                    target_pool_id: "pool-unallocated".into(),
                    amount: yuan("199.99"),
                },
            ],
            note: "少一分".into(),
        },
    )
    .unwrap_err();
    assert_eq!(mismatch_err.code(), codes::INCOME_ALLOCATION_MISMATCH);

    // 3. Zero allocation rejected
    let zero_err = ImpactPlanner::plan_record_income(
        &snap,
        &RecordIncomeInput {
            operation_id: "op-inc-zero".into(),
            transaction_id: "tx-inc-zero".into(),
            amount: yuan("500.00"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
            category_id: None,
            allocations: vec![
                IncomeAllocationInput {
                    target_pool_id: "pool-savings".into(),
                    amount: yuan("500.00"),
                },
                IncomeAllocationInput {
                    target_pool_id: "pool-unallocated".into(),
                    amount: Money::ZERO,
                },
            ],
            note: "零份额".into(),
        },
    )
    .unwrap_err();
    assert_eq!(zero_err.code(), codes::INVALID_AMOUNT);

    // 4. Empty allocations rejected
    let empty_err = ImpactPlanner::plan_record_income(
        &snap,
        &RecordIncomeInput {
            operation_id: "op-inc-empty".into(),
            transaction_id: "tx-inc-empty".into(),
            amount: yuan("500.00"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
            category_id: None,
            allocations: vec![],
            note: "无拆分".into(),
        },
    )
    .unwrap_err();
    assert_eq!(empty_err.code(), codes::EMPTY_ALLOCATIONS);

    // 5. Split income across budget (twice, testing pending deficit!), savings, unallocated
    let split_inc = ImpactPlanner::plan_record_income(
        &snap,
        &RecordIncomeInput {
            operation_id: "op-inc-split".into(),
            transaction_id: "tx-inc-split".into(),
            amount: yuan("15000.00"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
            category_id: None,
            allocations: vec![
                IncomeAllocationInput {
                    target_pool_id: "pool-daily".into(),
                    amount: yuan("30.00"), // pays 30 of 40 deficit
                },
                IncomeAllocationInput {
                    target_pool_id: "pool-daily".into(),
                    amount: yuan("70.00"), // pays remaining 10 deficit + issues 60 lot
                },
                IncomeAllocationInput {
                    target_pool_id: "pool-savings".into(),
                    amount: yuan("10000.00"),
                },
                IncomeAllocationInput {
                    target_pool_id: "pool-unallocated".into(),
                    amount: yuan("4900.00"),
                },
            ],
            note: "月度工资".into(),
        },
    )
    .unwrap();
    snap = apply_valid(&snap, &split_inc);

    assert_eq!(
        compute_pool_balance("pool-daily", &snap.postings).unwrap(),
        yuan("60.00")
    );
    assert_eq!(
        compute_pool_deficit("pool-daily", &snap.lot_movements).unwrap(),
        Money::ZERO
    );
    assert_eq!(
        compute_pool_balance("pool-savings", &snap.postings).unwrap(),
        yuan("10000.00")
    );
    assert_eq!(
        compute_pool_balance("pool-unallocated", &snap.postings).unwrap(),
        yuan("5900.00")
    );
}

#[test]
fn scenario_g_cross_month_partial_refund_and_multi_budget_recovery() {
    let mut snap = base_snapshot();
    let today = date("2026-09-22");
    let aug_day = date("2026-08-25").to_epoch_days() * 86_400 + 4 * 3600;
    let sept_day = fixture_now();
    let span = DateRange::new(date("2026-08-01"), date("2026-09-30")).unwrap();

    // Two overlapping budgets: b1 has ample balance, b2 will go negative (deficit)
    snap = apply_valid(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-b1".into(),
                budget_id: "b1".into(),
                pool_id: "pool-b1".into(),
                name: "季度预算".into(),
                amount: yuan("500.00"),
                range: span,
                recorded_at: aug_day,
            },
            today,
        )
        .unwrap(),
    );
    snap = apply_valid(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-b2".into(),
                budget_id: "b2".into(),
                pool_id: "pool-b2".into(),
                name: "购物预算".into(),
                amount: yuan("150.00"),
                range: span,
                recorded_at: aug_day,
            },
            today,
        )
        .unwrap(),
    );

    // Expense of 200.00 on 2026-08-25 linked to both b1 and b2
    // b1: 500 -> 300 (no deficit)
    // b2: 150 -> -50 (deficit = 50)
    snap = apply_valid(
        &snap,
        &ImpactPlanner::plan_record_expense(
            &snap,
            &RecordExpenseInput {
                operation_id: "op-exp-aug".into(),
                transaction_id: "tx-exp-aug".into(),
                amount: yuan("200.00"),
                timestamps: TransactionTimestamps::from_occurred_and_recorded(aug_day, aug_day)
                    .unwrap(),
                category_id: Some("cat-3".into()), // 购物
                budget_ids: vec!["b1".into(), "b2".into()],
                note: "网购外套".into(),
            },
        )
        .unwrap(),
    );

    // Rename and soft-delete original expense category ("购物") BEFORE refund:
    // cross-month refund must still inherit frozen snapshot "购物".
    let cat3 = snap
        .categories
        .iter_mut()
        .find(|c| c.id == "cat-3")
        .unwrap();
    cat3.name = "已改名购物".into();
    cat3.deleted_at = Some(sept_day - 10);

    // Partial refund #1 in September: 80.00
    // b1: 300 -> 380 (issue 80 lot)
    // b2: -50 -> +30 (compensate 50 deficit, issue 30 lot)
    snap = apply_valid(
        &snap,
        &ImpactPlanner::plan_record_refund(
            &snap,
            &RecordRefundInput {
                operation_id: "op-ref-1".into(),
                transaction_id: "tx-ref-1".into(),
                original_expense_id: "tx-exp-aug".into(),
                amount: yuan("80.00"),
                timestamps: TransactionTimestamps::from_occurred_and_recorded(sept_day, sept_day)
                    .unwrap(),
                note: "退回部分商品".into(),
            },
        )
        .unwrap(),
    );
    assert_eq!(
        snap.transactions
            .iter()
            .find(|t| t.id == "tx-ref-1")
            .unwrap()
            .category_name_snapshot,
        "购物"
    );
    assert_eq!(
        compute_pool_balance("pool-b1", &snap.postings).unwrap(),
        yuan("380.00")
    );
    assert_eq!(
        compute_pool_balance("pool-b2", &snap.postings).unwrap(),
        yuan("30.00")
    );
    assert_eq!(
        compute_pool_deficit("pool-b2", &snap.lot_movements).unwrap(),
        Money::ZERO
    );

    // Refund #2 in September: 120.00 (reaches exact 200.00 limit)
    snap = apply_valid(
        &snap,
        &ImpactPlanner::plan_record_refund(
            &snap,
            &RecordRefundInput {
                operation_id: "op-ref-2".into(),
                transaction_id: "tx-ref-2".into(),
                original_expense_id: "tx-exp-aug".into(),
                amount: yuan("120.00"),
                timestamps: TransactionTimestamps::from_occurred_and_recorded(
                    sept_day + 60,
                    sept_day + 60,
                )
                .unwrap(),
                note: "剩余全退".into(),
            },
        )
        .unwrap(),
    );
    assert_eq!(
        compute_pool_balance("pool-b1", &snap.postings).unwrap(),
        yuan("500.00")
    );
    assert_eq!(
        compute_pool_balance("pool-b2", &snap.postings).unwrap(),
        yuan("150.00")
    );

    // Refund #3 (even 0.01) must fail with REFUND_EXCEEDS_EXPENSE
    let err = ImpactPlanner::plan_record_refund(
        &snap,
        &RecordRefundInput {
            operation_id: "op-ref-3".into(),
            transaction_id: "tx-ref-3".into(),
            original_expense_id: "tx-exp-aug".into(),
            amount: yuan("0.01"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(
                sept_day + 120,
                sept_day + 120,
            )
            .unwrap(),
            note: "超额退款".into(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code(), ErrorCode::RefundExceedsExpense.as_str());

    // Add a September income of 100.00 to verify refunds never pollute total_income
    snap = apply_valid(
        &snap,
        &ImpactPlanner::plan_record_income(
            &snap,
            &RecordIncomeInput {
                operation_id: "op-inc-sep".into(),
                transaction_id: "tx-inc-sep".into(),
                amount: yuan("100.00"),
                timestamps: TransactionTimestamps::from_occurred_and_recorded(sept_day, sept_day)
                    .unwrap(),
                category_id: None,
                allocations: vec![IncomeAllocationInput {
                    target_pool_id: "pool-unallocated".into(),
                    amount: yuan("100.00"),
                }],
                note: "零花钱".into(),
            },
        )
        .unwrap(),
    );

    // Check August summary: retroactive refund zeroes out August net expense
    let aug_summary = compute_period_summary(
        &snap.transactions,
        date("2026-08-15").month_range().unwrap(),
    )
    .unwrap();
    assert_eq!(aug_summary.gross_expense, yuan("200.00"));
    assert_eq!(aug_summary.retroactive_refunds, yuan("200.00"));
    assert_eq!(aug_summary.net_expense, Money::ZERO);
    assert_eq!(aug_summary.period_refund_arrivals, Money::ZERO);
    assert_eq!(aug_summary.category_breakdown.len(), 1);
    assert_eq!(aug_summary.category_breakdown[0].category_name, "购物");
    assert_eq!(aug_summary.category_breakdown[0].net_expense, Money::ZERO);

    // Check September summary: refunds appear ONLY in period_refund_arrivals, NOT total_income
    let sept_summary = compute_period_summary(
        &snap.transactions,
        date("2026-09-15").month_range().unwrap(),
    )
    .unwrap();
    assert_eq!(sept_summary.gross_expense, Money::ZERO);
    assert_eq!(sept_summary.retroactive_refunds, Money::ZERO);
    assert_eq!(sept_summary.net_expense, Money::ZERO);
    assert_eq!(sept_summary.total_income, yuan("100.00"));
    assert_eq!(sept_summary.net_cashflow, yuan("100.00"));
    assert_eq!(sept_summary.period_refund_arrivals, yuan("200.00"));
}

#[test]
fn fifo_lot_order_breaks_ties_by_id() {
    let lots = vec![
        FundLot {
            id: "lot-b".into(),
            pool_id: "p1".into(),
            origin_operation_id: "op1".into(),
            parent_lot_id: None,
            initial_amount: yuan("10.00"),
            created_order: 1,
            created_at: 100,
        },
        FundLot {
            id: "lot-a".into(),
            pool_id: "p1".into(),
            origin_operation_id: "op2".into(),
            parent_lot_id: None,
            initial_amount: yuan("20.00"),
            created_order: 1,
            created_at: 100,
        },
        FundLot {
            id: "lot-c".into(),
            pool_id: "p1".into(),
            origin_operation_id: "op3".into(),
            parent_lot_id: None,
            initial_amount: yuan("30.00"),
            created_order: 2,
            created_at: 101,
        },
    ];
    let movements = vec![
        LotMovement {
            id: "m1".into(),
            operation_id: "op1".into(),
            pool_id: "p1".into(),
            lot_id: Some("lot-b".into()),
            kind: LotMovementKind::Issue,
            amount: yuan("10.00"),
            source_movement_id: None,
            created_at: 100,
        },
        LotMovement {
            id: "m2".into(),
            operation_id: "op2".into(),
            pool_id: "p1".into(),
            lot_id: Some("lot-a".into()),
            kind: LotMovementKind::Issue,
            amount: yuan("20.00"),
            source_movement_id: None,
            created_at: 100,
        },
        LotMovement {
            id: "m3".into(),
            operation_id: "op3".into(),
            pool_id: "p1".into(),
            lot_id: Some("lot-c".into()),
            kind: LotMovementKind::Issue,
            amount: yuan("30.00"),
            source_movement_id: None,
            created_at: 101,
        },
        LotMovement {
            id: "m4".into(),
            operation_id: "op4".into(),
            pool_id: "p1".into(),
            lot_id: Some("lot-b".into()),
            kind: LotMovementKind::Consume,
            amount: yuan("10.00"),
            source_movement_id: None,
            created_at: 102,
        },
    ];

    assert_eq!(
        compute_lot_remaining(&lots[0], &movements).unwrap(),
        Money::ZERO
    );
    let ordered = fifo_sorted_available_lots("p1", &lots, &movements).unwrap();
    assert_eq!(ordered.len(), 2);
    assert_eq!(ordered[0].0.id, "lot-a");
    assert_eq!(ordered[0].1, yuan("20.00"));
    assert_eq!(ordered[1].0.id, "lot-c");
    assert_eq!(ordered[1].1, yuan("30.00"));
}

#[test]
fn stale_plan_revision_is_rejected() {
    let snap = base_snapshot();
    let now = fixture_now();
    let plan = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-1".into(),
            transaction_id: "tx-1".into(),
            amount: yuan("10.00"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
            category_id: None,
            budget_ids: vec![],
            note: "test".into(),
        },
    )
    .unwrap();
    let next = apply_valid(&snap, &plan);
    let err = LedgerInvariants::validate_plan_on_snapshot(&next, &plan).unwrap_err();
    assert_eq!(err.code(), ErrorCode::StalePlan.as_str());
}

#[test]
fn dirty_snapshots_are_strictly_rejected() {
    let today = date("2026-09-22");
    let now = fixture_now();
    let range = DateRange::new(date("2026-09-01"), date("2026-09-30")).unwrap();

    // 1. Duplicate savings pool
    let mut dirty = base_snapshot();
    dirty.pools.push(Pool {
        id: "pool-savings-2".into(),
        kind: PoolKind::Savings,
        budget_id: None,
    });
    assert!(LedgerInvariants::validate_snapshot(&dirty).is_err());

    // 2. Negative savings pool balance
    let mut dirty = base_snapshot();
    dirty.postings.push(Posting {
        id: "p1".into(),
        operation_id: "op1".into(),
        pool_id: "pool-savings".into(),
        delta: yuan("-1.00"),
        transaction_id: None,
        created_at: now,
    });
    dirty.lot_movements.push(LotMovement {
        id: "m1".into(),
        operation_id: "op1".into(),
        pool_id: "pool-savings".into(),
        lot_id: None,
        kind: LotMovementKind::Deficit,
        amount: yuan("1.00"),
        source_movement_id: None,
        created_at: now,
    });
    assert!(LedgerInvariants::validate_snapshot(&dirty).is_err());

    // 3. Zero transaction amount
    let mut dirty = base_snapshot();
    dirty.transactions.push(Transaction {
        id: "tx-zero".into(),
        kind: TransactionKind::Expense,
        amount: Money::ZERO,
        occurred_at: now,
        accounting_date: today,
        recorded_at: now,
        category_id: None,
        category_name_snapshot: UNCATEGORIZED_LABEL.into(),
        original_expense_id: None,
        note: "".into(),
        deleted_at: None,
    });
    assert_eq!(
        LedgerInvariants::validate_snapshot(&dirty)
            .unwrap_err()
            .code(),
        codes::INVALID_AMOUNT
    );

    // 4. Refund missing original_expense_id
    let mut dirty = base_snapshot();
    dirty.transactions.push(Transaction {
        id: "tx-ref".into(),
        kind: TransactionKind::Refund,
        amount: yuan("10.00"),
        occurred_at: now,
        accounting_date: today,
        recorded_at: now,
        category_id: None,
        category_name_snapshot: UNCATEGORIZED_LABEL.into(),
        original_expense_id: None,
        note: "".into(),
        deleted_at: None,
    });
    assert!(LedgerInvariants::validate_snapshot(&dirty).is_err());

    // 5. Refund pointing to an income transaction
    let mut dirty = base_snapshot();
    dirty.transactions.push(Transaction {
        id: "tx-inc".into(),
        kind: TransactionKind::Income,
        amount: yuan("100.00"),
        occurred_at: now,
        accounting_date: today,
        recorded_at: now,
        category_id: None,
        category_name_snapshot: UNCATEGORIZED_LABEL.into(),
        original_expense_id: None,
        note: "".into(),
        deleted_at: None,
    });
    dirty.transactions.push(Transaction {
        id: "tx-ref".into(),
        kind: TransactionKind::Refund,
        amount: yuan("10.00"),
        occurred_at: now,
        accounting_date: today,
        recorded_at: now,
        category_id: None,
        category_name_snapshot: UNCATEGORIZED_LABEL.into(),
        original_expense_id: Some("tx-inc".into()),
        note: "".into(),
        deleted_at: None,
    });
    assert_eq!(
        LedgerInvariants::validate_snapshot(&dirty)
            .unwrap_err()
            .code(),
        codes::ORIGINAL_NOT_EXPENSE
    );

    // 6. Cumulative refunds exceed original expense
    let mut dirty = base_snapshot();
    dirty.transactions.push(Transaction {
        id: "tx-exp".into(),
        kind: TransactionKind::Expense,
        amount: yuan("50.00"),
        occurred_at: now,
        accounting_date: today,
        recorded_at: now,
        category_id: None,
        category_name_snapshot: UNCATEGORIZED_LABEL.into(),
        original_expense_id: None,
        note: "".into(),
        deleted_at: None,
    });
    dirty.transactions.push(Transaction {
        id: "tx-r1".into(),
        kind: TransactionKind::Refund,
        amount: yuan("30.00"),
        occurred_at: now,
        accounting_date: today,
        recorded_at: now,
        category_id: None,
        category_name_snapshot: UNCATEGORIZED_LABEL.into(),
        original_expense_id: Some("tx-exp".into()),
        note: "".into(),
        deleted_at: None,
    });
    dirty.transactions.push(Transaction {
        id: "tx-r2".into(),
        kind: TransactionKind::Refund,
        amount: yuan("25.00"),
        occurred_at: now,
        accounting_date: today,
        recorded_at: now,
        category_id: None,
        category_name_snapshot: UNCATEGORIZED_LABEL.into(),
        original_expense_id: Some("tx-exp".into()),
        note: "".into(),
        deleted_at: None,
    });
    assert_eq!(
        LedgerInvariants::validate_snapshot(&dirty)
            .unwrap_err()
            .code(),
        ErrorCode::RefundExceedsExpense.as_str()
    );

    // 7. Prorated (non-full) budget deduction link rejected
    let mut dirty = base_snapshot();
    dirty.budgets.push(Budget {
        id: "b1".into(),
        pool_id: "pool-b1".into(),
        name: "B1".into(),
        amount: yuan("100.00"),
        range,
        status: BudgetStatus::Active,
        lifecycle_generation: 1,
    });
    dirty.pools.push(Pool {
        id: "pool-b1".into(),
        kind: PoolKind::Budget,
        budget_id: Some("b1".into()),
    });
    dirty.transactions.push(Transaction {
        id: "tx-e".into(),
        kind: TransactionKind::Expense,
        amount: yuan("80.00"),
        occurred_at: now,
        accounting_date: today,
        recorded_at: now,
        category_id: None,
        category_name_snapshot: UNCATEGORIZED_LABEL.into(),
        original_expense_id: None,
        note: "".into(),
        deleted_at: None,
    });
    dirty.expense_budget_links.push(ExpenseBudgetLink {
        expense_id: "tx-e".into(),
        budget_id: "b1".into(),
        deducted_amount: yuan("40.00"), // illegal proration!
    });
    assert!(LedgerInvariants::validate_snapshot(&dirty).is_err());

    // 8. Duplicate expense_budget_link rejected
    let mut dirty = base_snapshot();
    dirty.budgets.push(Budget {
        id: "b1".into(),
        pool_id: "pool-b1".into(),
        name: "B1".into(),
        amount: yuan("100.00"),
        range,
        status: BudgetStatus::Active,
        lifecycle_generation: 1,
    });
    dirty.pools.push(Pool {
        id: "pool-b1".into(),
        kind: PoolKind::Budget,
        budget_id: Some("b1".into()),
    });
    dirty.transactions.push(Transaction {
        id: "tx-e".into(),
        kind: TransactionKind::Expense,
        amount: yuan("80.00"),
        occurred_at: now,
        accounting_date: today,
        recorded_at: now,
        category_id: None,
        category_name_snapshot: UNCATEGORIZED_LABEL.into(),
        original_expense_id: None,
        note: "".into(),
        deleted_at: None,
    });
    let link = ExpenseBudgetLink {
        expense_id: "tx-e".into(),
        budget_id: "b1".into(),
        deducted_amount: yuan("80.00"),
    };
    dirty.expense_budget_links.push(link.clone());
    dirty.expense_budget_links.push(link);
    assert_eq!(
        LedgerInvariants::validate_snapshot(&dirty)
            .unwrap_err()
            .code(),
        codes::DUPLICATE_BUDGET_LINK
    );

    // 9. Income allocation sum mismatch rejected
    let mut dirty = base_snapshot();
    dirty.transactions.push(Transaction {
        id: "tx-inc".into(),
        kind: TransactionKind::Income,
        amount: yuan("100.00"),
        occurred_at: now,
        accounting_date: today,
        recorded_at: now,
        category_id: None,
        category_name_snapshot: UNCATEGORIZED_LABEL.into(),
        original_expense_id: None,
        note: "".into(),
        deleted_at: None,
    });
    dirty.income_allocations.push(IncomeAllocation {
        id: "a1".into(),
        income_id: "tx-inc".into(),
        target_pool_id: "pool-savings".into(),
        amount: yuan("60.00"),
    });
    assert_eq!(
        LedgerInvariants::validate_snapshot(&dirty)
            .unwrap_err()
            .code(),
        codes::INCOME_ALLOCATION_MISMATCH
    );

    // 10. Conservation broken (posting exists without lot/deficit)
    let mut dirty = base_snapshot();
    dirty.postings.push(Posting {
        id: "p1".into(),
        operation_id: "op1".into(),
        pool_id: "pool-savings".into(),
        delta: yuan("100.00"),
        transaction_id: None,
        created_at: now,
    });
    assert!(LedgerInvariants::validate_snapshot(&dirty).is_err());

    // 11. Lot over-consumed (remaining < 0)
    let mut dirty = base_snapshot();
    dirty.fund_lots.push(FundLot {
        id: "lot-1".into(),
        pool_id: "pool-savings".into(),
        origin_operation_id: "op1".into(),
        parent_lot_id: None,
        initial_amount: yuan("50.00"),
        created_order: 1,
        created_at: now,
    });
    dirty.lot_movements.push(LotMovement {
        id: "m1".into(),
        operation_id: "op1".into(),
        pool_id: "pool-savings".into(),
        lot_id: Some("lot-1".into()),
        kind: LotMovementKind::Issue,
        amount: yuan("50.00"),
        source_movement_id: None,
        created_at: now,
    });
    dirty.lot_movements.push(LotMovement {
        id: "m2".into(),
        operation_id: "op2".into(),
        pool_id: "pool-savings".into(),
        lot_id: Some("lot-1".into()),
        kind: LotMovementKind::Consume,
        amount: yuan("60.00"),
        source_movement_id: None,
        created_at: now + 1,
    });
    assert!(LedgerInvariants::validate_snapshot(&dirty).is_err());

    // 12. Active income with zero allocations rejected
    let mut dirty = base_snapshot();
    dirty.transactions.push(Transaction {
        id: "tx-inc-no-alloc".into(),
        kind: TransactionKind::Income,
        amount: yuan("100.00"),
        occurred_at: now,
        accounting_date: today,
        recorded_at: now,
        category_id: None,
        category_name_snapshot: UNCATEGORIZED_LABEL.into(),
        original_expense_id: None,
        note: "".into(),
        deleted_at: None,
    });
    assert_eq!(
        LedgerInvariants::validate_snapshot(&dirty)
            .unwrap_err()
            .code(),
        codes::INCOME_ALLOCATION_MISMATCH
    );

    // 13. Pool holding both positive lot_remaining and positive deficit rejected
    let mut dirty = base_snapshot();
    dirty.budgets.push(Budget {
        id: "b1".into(),
        pool_id: "pool-b1".into(),
        name: "B1".into(),
        amount: yuan("50.00"),
        range,
        status: BudgetStatus::Active,
        lifecycle_generation: 1,
    });
    dirty.pools.push(Pool {
        id: "pool-b1".into(),
        kind: PoolKind::Budget,
        budget_id: Some("b1".into()),
    });
    dirty.postings.push(Posting {
        id: "p-b1".into(),
        operation_id: "op1".into(),
        pool_id: "pool-b1".into(),
        delta: yuan("20.00"),
        transaction_id: None,
        created_at: now,
    });
    dirty.fund_lots.push(FundLot {
        id: "lot-b1".into(),
        pool_id: "pool-b1".into(),
        origin_operation_id: "op1".into(),
        parent_lot_id: None,
        initial_amount: yuan("30.00"),
        created_order: 1,
        created_at: now,
    });
    dirty.lot_movements.push(LotMovement {
        id: "m-b1-issue".into(),
        operation_id: "op1".into(),
        pool_id: "pool-b1".into(),
        lot_id: Some("lot-b1".into()),
        kind: LotMovementKind::Issue,
        amount: yuan("30.00"),
        source_movement_id: None,
        created_at: now,
    });
    dirty.lot_movements.push(LotMovement {
        id: "m-b1-def".into(),
        operation_id: "op2".into(),
        pool_id: "pool-b1".into(),
        lot_id: None,
        kind: LotMovementKind::Deficit,
        amount: yuan("10.00"),
        source_movement_id: None,
        created_at: now + 1,
    });
    assert_eq!(
        LedgerInvariants::validate_snapshot(&dirty)
            .unwrap_err()
            .code(),
        codes::INVARIANT_VIOLATION
    );

    // 14. snapshot.savings_pool_id mismatch rejected
    let mut dirty = base_snapshot();
    dirty.savings_pool_id = "wrong-savings-id".into();
    assert_eq!(
        LedgerInvariants::validate_snapshot(&dirty)
            .unwrap_err()
            .code(),
        codes::INVARIANT_VIOLATION
    );

    // 15. Duplicate posting id rejected
    let mut dirty = base_snapshot();
    let p = Posting {
        id: "dup-post".into(),
        operation_id: "op1".into(),
        pool_id: "pool-savings".into(),
        delta: yuan("10.00"),
        transaction_id: None,
        created_at: now,
    };
    dirty.postings.push(p.clone());
    dirty.postings.push(p);
    assert_eq!(
        LedgerInvariants::validate_snapshot(&dirty)
            .unwrap_err()
            .code(),
        codes::INVARIANT_VIOLATION
    );

    // 16. Active refund pointing to soft-deleted expense rejected
    let mut dirty = base_snapshot();
    dirty.transactions.push(Transaction {
        id: "tx-exp-del".into(),
        kind: TransactionKind::Expense,
        amount: yuan("50.00"),
        occurred_at: now,
        accounting_date: today,
        recorded_at: now,
        category_id: None,
        category_name_snapshot: UNCATEGORIZED_LABEL.into(),
        original_expense_id: None,
        note: "".into(),
        deleted_at: Some(now + 10),
    });
    dirty.transactions.push(Transaction {
        id: "tx-ref-active".into(),
        kind: TransactionKind::Refund,
        amount: yuan("10.00"),
        occurred_at: now,
        accounting_date: today,
        recorded_at: now,
        category_id: None,
        category_name_snapshot: UNCATEGORIZED_LABEL.into(),
        original_expense_id: Some("tx-exp-del".into()),
        note: "".into(),
        deleted_at: None,
    });
    assert_eq!(
        LedgerInvariants::validate_snapshot(&dirty)
            .unwrap_err()
            .code(),
        codes::INVARIANT_VIOLATION
    );
}

#[test]
fn duplicate_ids_rejected_and_income_fingerprint_distinguishes_splits() {
    let mut snap = base_snapshot();
    let now = fixture_now();
    let today = date("2026-09-22");
    let range = DateRange::new(date("2026-09-01"), date("2026-09-30")).unwrap();

    let b_plan = ImpactPlanner::plan_create_budget(
        &snap,
        &CreateBudgetInput {
            operation_id: "op-b".into(),
            budget_id: "b-1".into(),
            pool_id: "pool-b-1".into(),
            name: "测试预算".into(),
            amount: yuan("100.00"),
            range,
            recorded_at: now,
        },
        today,
    )
    .unwrap();
    assert!(b_plan.command_fingerprint.contains("pool-b-1"));
    snap = apply_valid(&snap, &b_plan);

    // Duplicate budget_id rejected
    let err = ImpactPlanner::plan_create_budget(
        &snap,
        &CreateBudgetInput {
            operation_id: "op-b-dup".into(),
            budget_id: "b-1".into(),
            pool_id: "pool-b-new".into(),
            name: "重复ID预算".into(),
            amount: yuan("100.00"),
            range,
            recorded_at: now,
        },
        today,
    )
    .unwrap_err();
    assert_eq!(err.code(), codes::DUPLICATE_ID);

    // Duplicate pool_id rejected
    let err = ImpactPlanner::plan_create_budget(
        &snap,
        &CreateBudgetInput {
            operation_id: "op-p-dup".into(),
            budget_id: "b-new".into(),
            pool_id: "pool-b-1".into(),
            name: "重复池ID预算".into(),
            amount: yuan("100.00"),
            range,
            recorded_at: now,
        },
        today,
    )
    .unwrap_err();
    assert_eq!(err.code(), codes::DUPLICATE_ID);

    // Record an expense then try duplicate transaction_id
    let e_plan = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-e".into(),
            transaction_id: "tx-1".into(),
            amount: yuan("10.00"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
            category_id: Some("cat-1".into()),
            budget_ids: vec![],
            note: "".into(),
        },
    )
    .unwrap();
    assert!(e_plan.command_fingerprint.contains("cat-1"));
    snap = apply_valid(&snap, &e_plan);

    let err = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-e-dup".into(),
            transaction_id: "tx-1".into(),
            amount: yuan("10.00"),
            timestamps: TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap(),
            category_id: None,
            budget_ids: vec![],
            note: "".into(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code(), codes::DUPLICATE_ID);

    // Different income splits with identical total & count must produce distinct fingerprints
    let ts = TransactionTimestamps::from_occurred_and_recorded(now, now).unwrap();
    let inc_a = ImpactPlanner::plan_record_income(
        &snap,
        &RecordIncomeInput {
            operation_id: "op-inc-a".into(),
            transaction_id: "tx-inc-new".into(),
            amount: yuan("100.00"),
            timestamps: ts,
            category_id: None,
            allocations: vec![
                IncomeAllocationInput {
                    target_pool_id: "pool-savings".into(),
                    amount: yuan("60.00"),
                },
                IncomeAllocationInput {
                    target_pool_id: "pool-unallocated".into(),
                    amount: yuan("40.00"),
                },
            ],
            note: "".into(),
        },
    )
    .unwrap();
    let inc_b = ImpactPlanner::plan_record_income(
        &snap,
        &RecordIncomeInput {
            operation_id: "op-inc-b".into(),
            transaction_id: "tx-inc-new".into(),
            amount: yuan("100.00"),
            timestamps: ts,
            category_id: None,
            allocations: vec![
                IncomeAllocationInput {
                    target_pool_id: "pool-savings".into(),
                    amount: yuan("40.00"),
                },
                IncomeAllocationInput {
                    target_pool_id: "pool-unallocated".into(),
                    amount: yuan("60.00"),
                },
            ],
            note: "".into(),
        },
    )
    .unwrap();
    assert_ne!(inc_a.command_fingerprint, inc_b.command_fingerprint);
}

#[test]
fn w11_w14_w15_w17_w26_w27_core_hardening() {
    let mut snap = base_snapshot();
    let now = fixture_now();
    let today = date("2026-09-22");
    let range = DateRange::new(date("2026-09-01"), date("2026-09-30")).unwrap();

    // W17: reserved category name rejected on create and rename
    let res_err = ImpactPlanner::plan_create_category(
        &snap,
        &abacus_core::domain::CreateCategoryInput {
            operation_id: "op-res".into(),
            category_id: "cat-res".into(),
            name: " 未分类 ".into(),
            recorded_at: now,
        },
    )
    .unwrap_err();
    assert_eq!(res_err.code(), codes::RESERVED_CATEGORY_NAME);

    let ren_err = ImpactPlanner::plan_rename_category(
        &snap,
        &abacus_core::domain::RenameCategoryInput {
            operation_id: "op-ren-res".into(),
            category_id: "cat-1".into(),
            new_name: UNCATEGORIZED_LABEL.into(),
            recorded_at: now,
        },
    )
    .unwrap_err();
    assert_eq!(ren_err.code(), codes::RESERVED_CATEGORY_NAME);

    // W17: period summary separates uncategorized (None) from a categorized item sharing the label
    let txs = vec![
        Transaction {
            id: "tx-u1".into(),
            kind: TransactionKind::Expense,
            amount: yuan("10.00"),
            occurred_at: now,
            accounting_date: today,
            recorded_at: now,
            category_id: None,
            category_name_snapshot: UNCATEGORIZED_LABEL.into(),
            original_expense_id: None,
            note: "".into(),
            deleted_at: None,
        },
        Transaction {
            id: "tx-u2".into(),
            kind: TransactionKind::Expense,
            amount: yuan("20.00"),
            occurred_at: now,
            accounting_date: today,
            recorded_at: now,
            category_id: Some("cat-legacy".into()),
            category_name_snapshot: UNCATEGORIZED_LABEL.into(),
            original_expense_id: None,
            note: "".into(),
            deleted_at: None,
        },
    ];
    let summary = compute_period_summary(&txs, range).unwrap();
    assert_eq!(summary.category_breakdown.len(), 2);

    // W14/W15: business max amount rejected in planner (budget, expense, income, transfer)
    let over_amt = Money::from_cents(Money::MAX_BUSINESS_AMOUNT_CENTS + 1);
    let err_b = ImpactPlanner::plan_create_budget(
        &snap,
        &CreateBudgetInput {
            operation_id: "op-big-b".into(),
            budget_id: "b-big".into(),
            pool_id: "pool-big".into(),
            name: "巨额".into(),
            amount: over_amt,
            range,
            recorded_at: now,
        },
        today,
    )
    .unwrap_err();
    assert_eq!(err_b.code(), codes::AMOUNT_OVERFLOW);

    let err_e = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-big-e".into(),
            transaction_id: "tx-big-e".into(),
            amount: over_amt,
            timestamps: TransactionTimestamps::new(now, today, now),
            category_id: None,
            budget_ids: vec![],
            note: "巨额支出".into(),
        },
    )
    .unwrap_err();
    assert_eq!(err_e.code(), codes::AMOUNT_OVERFLOW);

    let err_i = ImpactPlanner::plan_record_income(
        &snap,
        &RecordIncomeInput {
            operation_id: "op-big-i".into(),
            transaction_id: "tx-big-i".into(),
            amount: over_amt,
            timestamps: TransactionTimestamps::new(now, today, now),
            category_id: None,
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-savings".into(),
                amount: over_amt,
            }],
            note: "巨额收入".into(),
        },
    )
    .unwrap_err();
    assert_eq!(err_i.code(), codes::AMOUNT_OVERFLOW);

    let err_tr = ImpactPlanner::plan_transfer_funds(
        &snap,
        &abacus_core::domain::TransferFundsInput {
            operation_id: "op-big-tr".into(),
            from_pool_id: "pool-savings".into(),
            to_pool_id: "pool-unallocated".into(),
            amount: over_amt,
            recorded_at: now,
        },
    )
    .unwrap_err();
    assert_eq!(err_tr.code(), codes::AMOUNT_OVERFLOW);

    // Setup a normal budget for W11 / W26 / W27 tests
    snap = apply_valid(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-b1".into(),
                budget_id: "b1".into(),
                pool_id: "pool-b1".into(),
                name: "B1".into(),
                amount: yuan("100.00"),
                range,
                recorded_at: now,
            },
            today,
        )
        .unwrap(),
    );

    // W11: future expense rejected
    let fut_err = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-fut".into(),
            transaction_id: "tx-fut".into(),
            amount: yuan("10.00"),
            timestamps: TransactionTimestamps::new(now + 86_400, date("2026-09-23"), now),
            category_id: None,
            budget_ids: vec!["b1".into()],
            note: "未来".into(),
        },
    )
    .unwrap_err();
    assert_eq!(fut_err.code(), codes::INVALID_DATE);

    // W11: future income rejected
    let fut_inc_err = ImpactPlanner::plan_record_income(
        &snap,
        &RecordIncomeInput {
            operation_id: "op-fut-inc".into(),
            transaction_id: "tx-fut-inc".into(),
            amount: yuan("10.00"),
            timestamps: TransactionTimestamps::new(now + 86_400, date("2026-09-23"), now),
            category_id: None,
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-savings".into(),
                amount: yuan("10.00"),
            }],
            note: "未来收入".into(),
        },
    )
    .unwrap_err();
    assert_eq!(fut_inc_err.code(), codes::INVALID_DATE);

    // Valid expense on 2026-09-22
    let exp_plan = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-e-ok".into(),
            transaction_id: "tx-e-ok".into(),
            amount: yuan("30.00"),
            timestamps: TransactionTimestamps::new(now, date("2026-09-22"), now),
            category_id: Some("cat-1".into()),
            budget_ids: vec!["b1".into()],
            note: "正常".into(),
        },
    )
    .unwrap();

    // W26: tampered expense plan dropping its debit posting must be rejected
    let mut tampered_posting = exp_plan.clone();
    tampered_posting.postings_to_add.clear();
    assert_eq!(
        LedgerInvariants::validate_plan_on_snapshot(&snap, &tampered_posting)
            .unwrap_err()
            .code(),
        codes::INVARIANT_VIOLATION
    );

    snap = apply_valid(&snap, &exp_plan);

    // W11: refund earlier than original expense rejected (both planner and invariants)
    let early_ref = ImpactPlanner::plan_record_refund(
        &snap,
        &RecordRefundInput {
            operation_id: "op-r-early".into(),
            transaction_id: "tx-r-early".into(),
            original_expense_id: "tx-e-ok".into(),
            amount: yuan("10.00"),
            timestamps: TransactionTimestamps::new(now - 86_400, date("2026-09-21"), now),
            note: "早退".into(),
        },
    )
    .unwrap_err();
    assert_eq!(early_ref.code(), codes::INVALID_DATE);

    // W11: future refund rejected
    let future_ref = ImpactPlanner::plan_record_refund(
        &snap,
        &RecordRefundInput {
            operation_id: "op-r-future".into(),
            transaction_id: "tx-r-future".into(),
            original_expense_id: "tx-e-ok".into(),
            amount: yuan("10.00"),
            timestamps: TransactionTimestamps::new(now + 86_400, date("2026-09-23"), now),
            note: "未来退".into(),
        },
    )
    .unwrap_err();
    assert_eq!(future_ref.code(), codes::INVALID_DATE);

    // W11: dirty snapshot with refund earlier than original expense rejected by invariants
    let mut dirty_early_ref = snap.clone();
    dirty_early_ref.transactions.push(Transaction {
        id: "tx-r-dirty-early".into(),
        kind: TransactionKind::Refund,
        amount: yuan("10.00"),
        occurred_at: now - 86_400,
        accounting_date: date("2026-09-21"),
        recorded_at: now,
        category_id: Some("cat-1".into()),
        category_name_snapshot: "餐饮".into(),
        original_expense_id: Some("tx-e-ok".into()),
        note: "脏早退".into(),
        deleted_at: None,
    });
    assert_eq!(
        LedgerInvariants::validate_snapshot(&dirty_early_ref)
            .unwrap_err()
            .code(),
        codes::INVALID_DATE
    );

    // W26: tampered overdraft plan suppressing requires_confirmation must be rejected
    let mut od_plan = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-od".into(),
            transaction_id: "tx-od".into(),
            amount: yuan("120.00"),
            timestamps: TransactionTimestamps::new(now, date("2026-09-22"), now),
            category_id: None,
            budget_ids: vec!["b1".into()],
            note: "超支".into(),
        },
    )
    .unwrap();
    assert!(od_plan.requires_confirmation);
    od_plan.requires_confirmation = false;
    assert_eq!(
        LedgerInvariants::validate_plan_into_snapshot(snap.clone(), &od_plan)
            .unwrap_err()
            .code(),
        codes::CONFIRMATION_REQUIRED
    );

    // W27: delimiter injection and note/category differences yield distinct fingerprints
    let ts_now = TransactionTimestamps::new(now, date("2026-09-22"), now);
    let e_a = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-fp1".into(),
            transaction_id: "tx-fp".into(),
            amount: yuan("10.00"),
            timestamps: ts_now,
            category_id: Some("cat-1".into()),
            budget_ids: vec!["b1".into()],
            note: "a:b,c".into(),
        },
    )
    .unwrap();
    let e_b = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-fp2".into(),
            transaction_id: "tx-fp".into(),
            amount: yuan("10.00"),
            timestamps: ts_now,
            category_id: Some("cat-1".into()),
            budget_ids: vec!["b1".into()],
            note: "a|b:c".into(),
        },
    )
    .unwrap();
    assert_ne!(e_a.command_fingerprint, e_b.command_fingerprint);
}
