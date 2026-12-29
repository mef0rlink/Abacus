use std::collections::{BTreeMap, HashMap};

use abacus_core::application::LedgerCommand;
use abacus_core::domain::{
    compute_period_summary, compute_pool_balance, compute_settlement_delta, ArchiveBudgetInput,
    AttachExpensesToBudgetInput, BudgetStatus, Category, CreateBudgetInput, DateRange,
    ExtendBudgetInput, ImpactPlanner, IncomeAllocationInput, LedgerDate, LedgerInvariants,
    LedgerSnapshot, Money, PurgeTrashGroupInput, RecordExpenseInput, RecordIncomeInput,
    RecordRefundInput, ReplacementSelection, RestoreTrashGroupInput, RetroactiveExpenseInput,
    SoftDeleteBudgetInput, SoftDeleteTransactionInput, TransactionTimestamps, TransferFundsInput,
    UpdateBudgetInput, UpdateTransactionInput, UpdateTransactionPayload,
    DEFAULT_TRASH_RETENTION_SECONDS, PURGED_BUDGET_PLACEHOLDER, PURGED_CATEGORY_PLACEHOLDER,
};
use abacus_core::{codes, ErrorCode, EXPECTED_PRESET_CATEGORIES};

const BASE_TS: i64 = 1_790_049_600; // 2026-09-22T12:00:00+08:00

fn date(s: &str) -> LedgerDate {
    LedgerDate::parse(s).unwrap()
}

fn yuan(s: &str) -> Money {
    Money::from_yuan_str(s).unwrap()
}

fn ts(d: &str, t: i64) -> TransactionTimestamps {
    TransactionTimestamps::new(t, date(d), t)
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

fn apply(snap: LedgerSnapshot, cmd: &LedgerCommand) -> LedgerSnapshot {
    let plan = cmd.plan_on(&snap).expect("plan_on should succeed");
    LedgerInvariants::validate_plan_into_snapshot(snap, &plan)
        .expect("plan must preserve all invariants")
}

#[test]
fn archive_settlement_delta_and_idempotency() {
    let mut snap = base_snapshot();
    let today_aug = date("2026-08-20");
    let aug_range = DateRange::new(date("2026-08-01"), date("2026-08-31")).unwrap();

    // Budget A: positive surplus (100 - 30 = 70)
    snap = apply(
        snap,
        &LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-ba".into(),
                budget_id: "b-a".into(),
                pool_id: "pool-a".into(),
                name: "八月A".into(),
                amount: yuan("100.00"),
                range: aug_range,
                recorded_at: BASE_TS - 40 * 86_400,
            },
            today: today_aug,
        },
    );
    snap = apply(
        snap,
        &LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-ea".into(),
            transaction_id: "tx-ea".into(),
            amount: yuan("30.00"),
            timestamps: ts("2026-08-15", BASE_TS - 35 * 86_400),
            category_id: Some("cat-1".into()),
            budget_ids: vec!["b-a".into()],
            note: "午餐".into(),
        }),
    );

    // Budget B: zero remaining (50 - 50 = 0)
    snap = apply(
        snap,
        &LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-bb".into(),
                budget_id: "b-b".into(),
                pool_id: "pool-b".into(),
                name: "八月B".into(),
                amount: yuan("50.00"),
                range: aug_range,
                recorded_at: BASE_TS - 40 * 86_400,
            },
            today: today_aug,
        },
    );
    snap = apply(
        snap,
        &LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-eb".into(),
            transaction_id: "tx-eb".into(),
            amount: yuan("50.00"),
            timestamps: ts("2026-08-16", BASE_TS - 34 * 86_400),
            category_id: Some("cat-2".into()),
            budget_ids: vec!["b-b".into()],
            note: "交通".into(),
        }),
    );

    // Budget C: overdraft (40 - 65 = -25)
    snap = apply(
        snap,
        &LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-bc".into(),
                budget_id: "b-c".into(),
                pool_id: "pool-c".into(),
                name: "八月C".into(),
                amount: yuan("40.00"),
                range: aug_range,
                recorded_at: BASE_TS - 40 * 86_400,
            },
            today: today_aug,
        },
    );
    snap = apply(
        snap,
        &LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-ec".into(),
            transaction_id: "tx-ec".into(),
            amount: yuan("65.00"),
            timestamps: ts("2026-08-17", BASE_TS - 33 * 86_400),
            category_id: Some("cat-3".into()),
            budget_ids: vec!["b-c".into()],
            note: "超支".into(),
        }),
    );

    let sep_today = date("2026-09-22");
    for (op, bid) in [
        ("op-arch-a", "b-a"),
        ("op-arch-b", "b-b"),
        ("op-arch-c", "b-c"),
    ] {
        snap = apply(
            snap,
            &LedgerCommand::ArchiveBudget(ArchiveBudgetInput {
                operation_id: op.into(),
                budget_id: bid.into(),
                today: sep_today,
                recorded_at: BASE_TS,
            }),
        );
    }

    assert_eq!(
        compute_pool_balance("pool-savings", &snap.postings).unwrap(),
        yuan("70.00")
    );
    assert_eq!(
        compute_pool_balance("pool-a", &snap.postings).unwrap(),
        Money::ZERO
    );
    assert_eq!(
        compute_pool_balance("pool-b", &snap.postings).unwrap(),
        Money::ZERO
    );
    assert_eq!(
        compute_pool_balance("pool-c", &snap.postings).unwrap(),
        yuan("-25.00")
    );

    // Repeat archive returns SETTLEMENT_CONFLICT (no-op)
    let err = ImpactPlanner::plan_archive_budget(
        &snap,
        &ArchiveBudgetInput {
            operation_id: "op-arch-a-dup".into(),
            budget_id: "b-a".into(),
            today: sep_today,
            recorded_at: BASE_TS + 1,
        },
    )
    .unwrap_err();
    assert_eq!(err.code(), codes::SETTLEMENT_CONFLICT);

    let sd = compute_settlement_delta(yuan("-25.00"), Money::ZERO).unwrap();
    assert_eq!(sd.target_t, Money::ZERO);
    assert_eq!(sd.delta, Money::ZERO);
}

#[test]
fn scenario_d_reextend_with_replacement_and_manual_missed_expense_attach() {
    let mut snap = base_snapshot();
    let sep_today = date("2026-09-22");
    let aug_range = DateRange::new(date("2026-08-01"), date("2026-08-31")).unwrap();
    let sep_range = DateRange::new(date("2026-09-01"), date("2026-09-30")).unwrap();

    // Budget A (Aug): 100 -> archived carrying 100 to savings
    snap = apply(
        snap,
        &LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-ba".into(),
                budget_id: "b-a".into(),
                pool_id: "pool-a".into(),
                name: "八月旅行".into(),
                amount: yuan("100.00"),
                range: aug_range,
                recorded_at: BASE_TS - 40 * 86_400,
            },
            today: date("2026-08-10"),
        },
    );
    snap = apply(
        snap,
        &LedgerCommand::ArchiveBudget(ArchiveBudgetInput {
            operation_id: "op-arch-a".into(),
            budget_id: "b-a".into(),
            today: sep_today,
            recorded_at: BASE_TS - 10,
        }),
    );

    // Budget B (Sep): 20; receives 70 from savings and spends 40 (consumes 20 orig + 20 from A)
    snap = apply(
        snap,
        &LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-bb".into(),
                budget_id: "b-b".into(),
                pool_id: "pool-b".into(),
                name: "九月日常".into(),
                amount: yuan("20.00"),
                range: sep_range,
                recorded_at: BASE_TS - 9,
            },
            today: sep_today,
        },
    );
    snap = apply(
        snap,
        &LedgerCommand::TransferFunds(TransferFundsInput {
            operation_id: "op-sav-b".into(),
            from_pool_id: "pool-savings".into(),
            to_pool_id: "pool-b".into(),
            amount: yuan("70.00"),
            recorded_at: BASE_TS - 8,
        }),
    );
    snap = apply(
        snap,
        &LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-eb".into(),
            transaction_id: "tx-eb".into(),
            amount: yuan("40.00"),
            timestamps: ts("2026-09-10", BASE_TS - 7),
            category_id: Some("cat-1".into()),
            budget_ids: vec!["b-b".into()],
            note: "聚餐".into(),
        }),
    );

    // Missed-period expense on 2026-09-12 (not linked yet) with partial refund
    snap = apply(
        snap,
        &LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-missed".into(),
            transaction_id: "tx-missed".into(),
            amount: yuan("35.00"),
            timestamps: ts("2026-09-12", BASE_TS - 6),
            category_id: Some("cat-8".into()),
            budget_ids: vec![],
            note: "门票".into(),
        }),
    );
    snap = apply(
        snap,
        &LedgerCommand::RecordRefund(RecordRefundInput {
            operation_id: "op-missed-rf".into(),
            transaction_id: "tx-missed-rf".into(),
            original_expense_id: "tx-missed".into(),
            amount: yuan("10.00"),
            timestamps: ts("2026-09-13", BASE_TS - 5),
            note: "改签差价".into(),
        }),
    );

    // External income to unallocated (50) as replacement candidate
    snap = apply(
        snap,
        &LedgerCommand::RecordIncome(RecordIncomeInput {
            operation_id: "op-inc".into(),
            transaction_id: "tx-inc".into(),
            amount: yuan("50.00"),
            timestamps: ts("2026-09-15", BASE_TS - 4),
            category_id: None,
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-unallocated".into(),
                amount: yuan("50.00"),
            }],
            note: "备用".into(),
        }),
    );

    // Preview re-extend A to 2026-09-30: shortfall = 20
    let preview =
        ImpactPlanner::preview_extend_budget(&snap, "b-a", date("2026-09-30"), sep_today).unwrap();
    assert!(preview.is_feasible);
    assert!(preview.requires_replacement_selection);
    assert_eq!(preview.recovery_analyses[0].shortfall_amount, yuan("20.00"));

    // Without replacement selection must fail
    let missing_err = ImpactPlanner::plan_extend_budget(
        &snap,
        &ExtendBudgetInput {
            operation_id: "op-ext-fail".into(),
            budget_id: "b-a".into(),
            new_end_date: date("2026-09-30"),
            today: sep_today,
            replacement_selections: vec![],
            recorded_at: BASE_TS,
        },
    )
    .unwrap_err();
    assert_eq!(missing_err.code(), codes::REPLACEMENT_SELECTION_REQUIRED);

    // Re-extend with explicit replacement selection
    snap = apply(
        snap,
        &LedgerCommand::ExtendBudget(ExtendBudgetInput {
            operation_id: "op-ext-ok".into(),
            budget_id: "b-a".into(),
            new_end_date: date("2026-09-30"),
            today: sep_today,
            replacement_selections: vec![ReplacementSelection {
                lot_id: "op-inc:lot:1".into(),
                amount: yuan("20.00"),
            }],
            recorded_at: BASE_TS,
        }),
    );

    let ba = snap.budgets.iter().find(|b| b.id == "b-a").unwrap();
    assert_eq!(ba.status, BudgetStatus::Active);
    assert_eq!(ba.lifecycle_generation, 2);
    assert_eq!(
        compute_pool_balance("pool-a", &snap.postings).unwrap(),
        yuan("100.00")
    );
    assert_eq!(
        compute_pool_balance("pool-unallocated", &snap.postings).unwrap(),
        yuan("30.00")
    );
    // Old settlement retained target_amount=100 for audit, carried_amount=0
    let s1 = snap
        .budget_settlements
        .iter()
        .find(|s| s.budget_id == "b-a" && s.lifecycle_generation == 1)
        .unwrap();
    assert_eq!(s1.target_amount, yuan("100.00"));
    assert_eq!(s1.carried_amount, Money::ZERO);
    // Missed expense was NOT auto-attached
    assert!(!snap
        .expense_budget_links
        .iter()
        .any(|l| l.expense_id == "tx-missed" && l.budget_id == "b-a"));

    // Manually attach missed expense (35 - 10 refund = 25 net debit)
    snap = apply(
        snap,
        &LedgerCommand::AttachExpensesToBudget(AttachExpensesToBudgetInput {
            operation_id: "op-attach".into(),
            budget_id: "b-a".into(),
            expense_ids: vec!["tx-missed".into()],
            today: sep_today,
            recorded_at: BASE_TS + 1,
        }),
    );
    assert_eq!(
        compute_pool_balance("pool-a", &snap.postings).unwrap(),
        yuan("75.00")
    );

    // Archive again on Oct 1 starts generation 2 cleanly
    snap = apply(
        snap,
        &LedgerCommand::ArchiveBudget(ArchiveBudgetInput {
            operation_id: "op-arch-a-g2".into(),
            budget_id: "b-a".into(),
            today: date("2026-10-01"),
            recorded_at: BASE_TS + 10 * 86_400,
        }),
    );
    assert_eq!(
        compute_pool_balance("pool-savings", &snap.postings).unwrap(),
        yuan("75.00")
    );
    let s2 = snap
        .budget_settlements
        .iter()
        .find(|s| s.budget_id == "b-a" && s.lifecycle_generation == 2)
        .unwrap();
    assert_eq!(s2.carried_amount, yuan("75.00"));
}

#[test]
fn scenario_e_retroactive_expense_clawback_and_w16_archived_guards() {
    let mut snap = base_snapshot();
    let sep_today = date("2026-09-22");
    let aug_range = DateRange::new(date("2026-08-01"), date("2026-08-31")).unwrap();

    snap = apply(
        snap,
        &LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-ba".into(),
                budget_id: "b-a".into(),
                pool_id: "pool-a".into(),
                name: "八月餐饮".into(),
                amount: yuan("50.00"),
                range: aug_range,
                recorded_at: BASE_TS - 40 * 86_400,
            },
            today: date("2026-08-10"),
        },
    );
    snap = apply(
        snap,
        &LedgerCommand::ArchiveBudget(ArchiveBudgetInput {
            operation_id: "op-arch".into(),
            budget_id: "b-a".into(),
            today: sep_today,
            recorded_at: BASE_TS - 20,
        }),
    );

    // W16: income allocation to archived budget rejected
    let inc_err = ImpactPlanner::plan_record_income(
        &snap,
        &RecordIncomeInput {
            operation_id: "op-inc-bad".into(),
            transaction_id: "tx-inc-bad".into(),
            amount: yuan("20.00"),
            timestamps: ts("2026-09-22", BASE_TS),
            category_id: None,
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-a".into(),
                amount: yuan("20.00"),
            }],
            note: "违规".into(),
        },
    )
    .unwrap_err();
    assert_eq!(inc_err.code(), codes::BUDGET_ARCHIVED);

    // W16: transfer targeting archived budget rejected
    let tr_err = ImpactPlanner::plan_transfer_funds(
        &snap,
        &TransferFundsInput {
            operation_id: "op-tr-bad".into(),
            from_pool_id: "pool-savings".into(),
            to_pool_id: "pool-a".into(),
            amount: yuan("10.00"),
            recorded_at: BASE_TS,
        },
    )
    .unwrap_err();
    assert_eq!(tr_err.code(), codes::BUDGET_ARCHIVED);

    // W16: update_budget cannot sneakily reopen archived budget
    let upd_err = ImpactPlanner::plan_update_budget(
        &snap,
        &UpdateBudgetInput {
            operation_id: "op-upd-bad".into(),
            budget_id: "b-a".into(),
            name: "八月餐饮".into(),
            amount: yuan("50.00"),
            range: DateRange::new(date("2026-08-01"), date("2026-09-30")).unwrap(),
            unlink_out_of_range_expense_ids: vec![],
            confirm_keep_out_of_range_expenses: false,
            recorded_at: BASE_TS,
        },
        sep_today,
    )
    .unwrap_err();
    assert_eq!(upd_err.code(), codes::BUDGET_ARCHIVED);

    // W16: out-of-range expense linked to archived budget rejected
    let oor_err = ImpactPlanner::plan_record_expense(
        &snap,
        &RecordExpenseInput {
            operation_id: "op-oor".into(),
            transaction_id: "tx-oor".into(),
            amount: yuan("10.00"),
            timestamps: ts("2026-09-10", BASE_TS),
            category_id: Some("cat-1".into()),
            budget_ids: vec!["b-a".into()],
            note: "跨期".into(),
        },
    )
    .unwrap_err();
    assert_eq!(oor_err.code(), codes::BUDGET_ARCHIVED_OUT_OF_RANGE);

    // Backfill expense of 30 within August: claws back 30 from savings, leaves carried=20, bal=0
    snap = apply(
        snap,
        &LedgerCommand::RecordExpenseRetroactive(RetroactiveExpenseInput {
            expense: RecordExpenseInput {
                operation_id: "op-retro-1".into(),
                transaction_id: "tx-retro-1".into(),
                amount: yuan("30.00"),
                timestamps: ts("2026-08-20", BASE_TS),
                category_id: Some("cat-1".into()),
                budget_ids: vec!["b-a".into()],
                note: "补记".into(),
            },
            replacement_selections: BTreeMap::new(),
        }),
    );
    assert_eq!(
        compute_pool_balance("pool-savings", &snap.postings).unwrap(),
        yuan("20.00")
    );
    assert_eq!(
        compute_pool_balance("pool-a", &snap.postings).unwrap(),
        Money::ZERO
    );

    // Backfill expense of 35 exceeding remaining carried 20: claws back 20, leaves pool at -15 with overdraft warning
    let plan2 = ImpactPlanner::plan_record_expense_retroactive(
        &snap,
        &RetroactiveExpenseInput {
            expense: RecordExpenseInput {
                operation_id: "op-retro-2".into(),
                transaction_id: "tx-retro-2".into(),
                amount: yuan("35.00"),
                timestamps: ts("2026-08-25", BASE_TS + 1),
                category_id: Some("cat-1".into()),
                budget_ids: vec!["b-a".into()],
                note: "超额补记".into(),
            },
            replacement_selections: BTreeMap::new(),
        },
    )
    .unwrap();
    assert!(plan2.requires_confirmation);
    snap = LedgerInvariants::validate_plan_into_snapshot(snap, &plan2).unwrap();
    assert_eq!(
        compute_pool_balance("pool-savings", &snap.postings).unwrap(),
        Money::ZERO
    );
    assert_eq!(
        compute_pool_balance("pool-a", &snap.postings).unwrap(),
        yuan("-15.00")
    );

    // Soft-delete tx-retro-2 -> compensates 15 deficit & re-carries 20 surplus back to savings!
    snap = apply(
        snap,
        &LedgerCommand::SoftDeleteTransaction(SoftDeleteTransactionInput {
            operation_id: "op-del-r2".into(),
            group_id: "grp-r2".into(),
            transaction_id: "tx-retro-2".into(),
            replacement_selections: BTreeMap::new(),
            deleted_at: BASE_TS + 10,
        }),
    );
    assert_eq!(
        compute_pool_balance("pool-savings", &snap.postings).unwrap(),
        yuan("20.00")
    );
    assert_eq!(
        compute_pool_balance("pool-a", &snap.postings).unwrap(),
        Money::ZERO
    );
}

#[test]
fn edit_soft_delete_restore_and_deidentified_purge() {
    let mut snap = base_snapshot();
    let sep_today = date("2026-09-22");
    let sep_range = DateRange::new(date("2026-09-01"), date("2026-09-30")).unwrap();

    snap = apply(
        snap,
        &LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-b".into(),
                budget_id: "b1".into(),
                pool_id: "pool-b1".into(),
                name: "九月预算".into(),
                amount: yuan("200.00"),
                range: sep_range,
                recorded_at: BASE_TS - 10,
            },
            today: sep_today,
        },
    );
    snap = apply(
        snap,
        &LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-e1".into(),
            transaction_id: "tx-e1".into(),
            amount: yuan("100.00"),
            timestamps: ts("2026-09-10", BASE_TS - 5),
            category_id: Some("cat-1".into()),
            budget_ids: vec!["b1".into()],
            note: "秘密聚餐备注".into(),
        }),
    );
    snap = apply(
        snap,
        &LedgerCommand::RecordRefund(RecordRefundInput {
            operation_id: "op-r1".into(),
            transaction_id: "tx-r1".into(),
            original_expense_id: "tx-e1".into(),
            amount: yuan("25.00"),
            timestamps: ts("2026-09-12", BASE_TS - 4),
            note: "秘密退款备注".into(),
        }),
    );

    // Edit expense amount 100 -> 120
    snap = apply(
        snap,
        &LedgerCommand::UpdateTransaction(UpdateTransactionInput {
            operation_id: "op-upd-e1".into(),
            transaction_id: "tx-e1".into(),
            payload: UpdateTransactionPayload::Expense {
                amount: yuan("120.00"),
                timestamps: ts("2026-09-10", BASE_TS),
                category_id: Some("cat-1".into()),
                budget_ids: vec!["b1".into()],
                note: "秘密聚餐备注改".into(),
            },
            replacement_selections: BTreeMap::new(),
            recorded_at: BASE_TS,
        }),
    );
    assert_eq!(
        compute_pool_balance("pool-b1", &snap.postings).unwrap(),
        yuan("105.00")
    );

    // Soft delete bundles tx-e1 and tx-r1 atomically
    let preview = ImpactPlanner::preview_soft_delete_transaction(&snap, "tx-e1").unwrap();
    assert_eq!(preview.bundled_refund_ids, vec!["tx-r1"]);

    snap = apply(
        snap,
        &LedgerCommand::SoftDeleteTransaction(SoftDeleteTransactionInput {
            operation_id: "op-del-e1".into(),
            group_id: "grp-e1".into(),
            transaction_id: "tx-e1".into(),
            replacement_selections: BTreeMap::new(),
            deleted_at: BASE_TS + 10,
        }),
    );
    assert_eq!(
        compute_pool_balance("pool-b1", &snap.postings).unwrap(),
        yuan("200.00")
    );
    assert_eq!(snap.trash_groups.len(), 1);
    assert_eq!(
        snap.trash_groups[0].purge_after,
        BASE_TS + 10 + DEFAULT_TRASH_RETENTION_SECONDS
    );

    // Restore atomically
    snap = apply(
        snap,
        &LedgerCommand::RestoreTrashGroup(RestoreTrashGroupInput {
            operation_id: "op-rest-e1".into(),
            group_id: "grp-e1".into(),
            today: sep_today,
            replacement_selections: BTreeMap::new(),
            unlink_deleted_budgets: false,
            recorded_at: BASE_TS + 20,
        }),
    );
    assert_eq!(
        compute_pool_balance("pool-b1", &snap.postings).unwrap(),
        yuan("105.00")
    );
    assert!(snap.trash_groups.is_empty());

    // Delete again and purge -> scrubs recoverable payloads
    snap = apply(
        snap,
        &LedgerCommand::SoftDeleteTransaction(SoftDeleteTransactionInput {
            operation_id: "op-del-e1-2".into(),
            group_id: "grp-e1-2".into(),
            transaction_id: "tx-e1".into(),
            replacement_selections: BTreeMap::new(),
            deleted_at: BASE_TS + 30,
        }),
    );
    snap = apply(
        snap,
        &LedgerCommand::PurgeTrashGroup(PurgeTrashGroupInput {
            operation_id: "op-purge-e1".into(),
            group_id: "grp-e1-2".into(),
            evacuate_to_pool_id: None,
            purged_at: BASE_TS + 40,
        }),
    );
    for tid in ["tx-e1", "tx-r1"] {
        let tx = snap.transactions.iter().find(|t| t.id == tid).unwrap();
        assert!(tx.note.is_empty());
        assert!(tx.category_id.is_none());
        assert_eq!(tx.category_name_snapshot, PURGED_CATEGORY_PLACEHOLDER);
    }

    // Soft-delete & purge budget (also scrub budget_changes old/new names)
    snap = apply(
        snap,
        &LedgerCommand::UpdateBudget {
            input: UpdateBudgetInput {
                operation_id: "op-rename-b".into(),
                budget_id: "b1".into(),
                name: "绝密九月预算新名".into(),
                amount: yuan("200.00"),
                range: sep_range,
                unlink_out_of_range_expense_ids: vec![],
                confirm_keep_out_of_range_expenses: false,
                recorded_at: BASE_TS + 45,
            },
            today: sep_today,
        },
    );
    snap = apply(
        snap,
        &LedgerCommand::SoftDeleteBudget(SoftDeleteBudgetInput {
            operation_id: "op-del-b".into(),
            group_id: "grp-b".into(),
            budget_id: "b1".into(),
            evacuate_to_pool_id: Some("pool-unallocated".into()),
            deleted_at: BASE_TS + 50,
        }),
    );
    assert_eq!(
        compute_pool_balance("pool-b1", &snap.postings).unwrap(),
        Money::ZERO
    );
    assert_eq!(
        compute_pool_balance("pool-unallocated", &snap.postings).unwrap(),
        yuan("200.00")
    );
    snap = apply(
        snap,
        &LedgerCommand::PurgeTrashGroup(PurgeTrashGroupInput {
            operation_id: "op-purge-b".into(),
            group_id: "grp-b".into(),
            evacuate_to_pool_id: None,
            purged_at: BASE_TS + 60,
        }),
    );
    assert_eq!(
        snap.budgets.iter().find(|b| b.id == "b1").unwrap().name,
        PURGED_BUDGET_PLACEHOLDER
    );
    for chg in snap.budget_changes.iter().filter(|c| c.budget_id == "b1") {
        assert_eq!(chg.old_name, PURGED_BUDGET_PLACEHOLDER);
        assert_eq!(chg.new_name, PURGED_BUDGET_PLACEHOLDER);
    }
}

#[test]
fn review_guards_expired_unarchived_transfer_recover_and_preview_income_validation() {
    let mut snap = base_snapshot();
    let aug_range = DateRange::new(date("2026-08-01"), date("2026-08-31")).unwrap();
    let sep_today = date("2026-09-22");

    // Expired budget NOT yet auto-archived
    snap = apply(
        snap,
        &LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-exp-b".into(),
                budget_id: "b-exp".into(),
                pool_id: "pool-exp".into(),
                name: "过期未归档".into(),
                amount: yuan("80.00"),
                range: aug_range,
                recorded_at: BASE_TS - 40 * 86_400,
            },
            today: date("2026-08-10"),
        },
    );
    // Transfer from/to expired unarchived budget rejected with BUDGET_ARCHIVED
    let tr_err = ImpactPlanner::plan_transfer_funds(
        &snap,
        &TransferFundsInput {
            operation_id: "op-tr-exp".into(),
            from_pool_id: "pool-exp".into(),
            to_pool_id: "pool-savings".into(),
            amount: yuan("10.00"),
            recorded_at: BASE_TS,
        },
    )
    .unwrap_err();
    assert_eq!(tr_err.code(), codes::BUDGET_ARCHIVED);

    // Recover funds into expired unarchived budget rejected with BUDGET_ARCHIVED
    let rec_err = ImpactPlanner::plan_recover_funds(
        &snap,
        &abacus_core::domain::RecoverFundsInput {
            operation_id: "op-rec-exp".into(),
            request: abacus_core::domain::RecoveryRequest {
                target_pool_id: "pool-exp".into(),
                scope: abacus_core::domain::RecoveryScope::TransferOperation {
                    operation_id: "op-nonexistent".into(),
                },
                requested_amount: Some(yuan("10.00")),
            },
            replacement_selections: vec![],
            recorded_at: BASE_TS,
        },
    )
    .unwrap_err();
    assert_eq!(rec_err.code(), codes::BUDGET_ARCHIVED);

    // Record an income then verify preview_update_transaction validates cleanly without panic
    snap = apply(
        snap,
        &LedgerCommand::RecordIncome(RecordIncomeInput {
            operation_id: "op-i1".into(),
            transaction_id: "tx-i1".into(),
            amount: yuan("50.00"),
            timestamps: ts("2026-09-20", BASE_TS - 5),
            category_id: None,
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-unallocated".into(),
                amount: yuan("50.00"),
            }],
            note: "收入".into(),
        }),
    );
    let empty_prev = ImpactPlanner::preview_update_transaction(
        &snap,
        "tx-i1",
        &UpdateTransactionPayload::Income {
            amount: yuan("50.00"),
            timestamps: ts("2026-09-20", BASE_TS),
            category_id: None,
            allocations: vec![],
            note: "空拆分".into(),
        },
        BASE_TS,
    )
    .unwrap();
    assert!(!empty_prev.is_feasible);

    let arch_prev = ImpactPlanner::preview_update_transaction(
        &snap,
        "tx-i1",
        &UpdateTransactionPayload::Income {
            amount: yuan("50.00"),
            timestamps: ts("2026-09-20", BASE_TS),
            category_id: None,
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-exp".into(),
                amount: yuan("50.00"),
            }],
            note: "指向已过期预算".into(),
        },
        BASE_TS,
    )
    .unwrap();
    assert!(!arch_prev.is_feasible);

    let missing_pool_err = ImpactPlanner::preview_update_transaction(
        &snap,
        "tx-i1",
        &UpdateTransactionPayload::Income {
            amount: yuan("50.00"),
            timestamps: ts("2026-09-20", BASE_TS),
            category_id: None,
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-missing".into(),
                amount: yuan("50.00"),
            }],
            note: "不存在池".into(),
        },
        BASE_TS,
    )
    .unwrap_err();
    assert_eq!(missing_pool_err.code(), codes::POOL_NOT_FOUND);
    let _ = sep_today;
}

#[test]
fn randomized_sequence_full_recomputation_consistency_property() {
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn range(&mut self, max: usize) -> usize {
            (self.next() as usize) % max
        }
    }

    let mut rng = Rng(0xA8AC_0520_2612_2405);
    let mut snap = base_snapshot();
    let sep_today = date("2026-09-22");
    let mut now = BASE_TS;
    let mut seq = 1usize;

    // Seed 2 active budgets & 1 expired budget
    for (bid, pid, start, end, amt) in [
        ("b-1", "pool-b-1", "2026-09-01", "2026-09-30", "1000.00"),
        ("b-2", "pool-b-2", "2026-09-10", "2026-09-28", "500.00"),
        ("b-old", "pool-b-old", "2026-08-01", "2026-08-31", "300.00"),
    ] {
        let cmd = LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: format!("op-seed-{seq}"),
                budget_id: bid.into(),
                pool_id: pid.into(),
                name: format!("预算-{bid}"),
                amount: yuan(amt),
                range: DateRange::new(date(start), date(end)).unwrap(),
                recorded_at: now,
            },
            today: date("2026-08-15"),
        };
        snap = apply(snap, &cmd);
        seq += 1;
        now += 1;
    }

    let sep_month = DateRange::new(date("2026-09-01"), date("2026-09-30")).unwrap();
    let aug_month = DateRange::new(date("2026-08-01"), date("2026-08-31")).unwrap();
    let mut accepted = 0usize;

    for _step in 0..220 {
        seq += 1;
        now += 1;
        let op_id = format!("op-rng-{seq}");
        let action = rng.range(10);
        let cmd_opt: Option<LedgerCommand> = match action {
            // Record expense (possibly backfilled or multi-budget)
            0..=2 => {
                let day_num = 1 + rng.range(22);
                let month = if rng.range(3) == 0 { 8 } else { 9 };
                let d_str = format!("2026-{month:02}-{day_num:02}");
                let amt = Money::from_cents((100 + rng.range(15_000)) as i64);
                let mut bids = Vec::new();
                if rng.range(2) == 0 {
                    bids.push("b-1".to_owned());
                }
                if rng.range(3) == 0 {
                    bids.push("b-2".to_owned());
                }
                let cat = if rng.range(4) == 0 {
                    None
                } else {
                    Some(format!("cat-{}", 1 + rng.range(10)))
                };
                Some(LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: op_id,
                    transaction_id: format!("tx-{seq}"),
                    amount: amt,
                    timestamps: ts(&d_str, now),
                    category_id: cat,
                    budget_ids: bids,
                    note: format!("r-{seq}"),
                }))
            }
            // Record income
            3 => {
                let amt = Money::from_cents((500 + rng.range(10_000)) as i64);
                let target = match rng.range(3) {
                    0 => "pool-savings",
                    1 => "pool-unallocated",
                    _ => "pool-b-1",
                };
                Some(LedgerCommand::RecordIncome(RecordIncomeInput {
                    operation_id: op_id,
                    transaction_id: format!("tx-{seq}"),
                    amount: amt,
                    timestamps: ts("2026-09-20", now),
                    category_id: None,
                    allocations: vec![IncomeAllocationInput {
                        target_pool_id: target.to_owned(),
                        amount: amt,
                    }],
                    note: format!("inc-{seq}"),
                }))
            }
            // Partial refund on random active expense
            4 => {
                let exps: Vec<_> = snap
                    .transactions
                    .iter()
                    .filter(|t| {
                        t.deleted_at.is_none()
                            && t.kind == abacus_core::domain::TransactionKind::Expense
                    })
                    .collect();
                exps.get(rng.range(exps.len().max(1))).map(|e| {
                    LedgerCommand::RecordRefund(RecordRefundInput {
                        operation_id: op_id,
                        transaction_id: format!("tx-{seq}"),
                        original_expense_id: e.id.clone(),
                        amount: Money::from_cents((100 + rng.range(2_000)) as i64),
                        timestamps: ts("2026-09-22", now),
                        note: format!("rf-{seq}"),
                    })
                })
            }
            // Transfer between non-archived pools
            5 => {
                let pools = ["pool-savings", "pool-unallocated", "pool-b-1", "pool-b-2"];
                let from = pools[rng.range(pools.len())];
                let to = pools[rng.range(pools.len())];
                Some(LedgerCommand::TransferFunds(TransferFundsInput {
                    operation_id: op_id,
                    from_pool_id: from.to_owned(),
                    to_pool_id: to.to_owned(),
                    amount: Money::from_cents((100 + rng.range(3_000)) as i64),
                    recorded_at: now,
                }))
            }
            // Archive old budget
            6 => Some(LedgerCommand::ArchiveBudget(ArchiveBudgetInput {
                operation_id: op_id,
                budget_id: "b-old".to_owned(),
                today: sep_today,
                recorded_at: now,
            })),
            // Soft delete random active transaction
            7 => {
                let active: Vec<_> = snap
                    .transactions
                    .iter()
                    .filter(|t| t.deleted_at.is_none())
                    .collect();
                active.get(rng.range(active.len().max(1))).map(|t| {
                    LedgerCommand::SoftDeleteTransaction(SoftDeleteTransactionInput {
                        operation_id: op_id,
                        group_id: format!("grp-{seq}"),
                        transaction_id: t.id.clone(),
                        replacement_selections: BTreeMap::new(),
                        deleted_at: now,
                    })
                })
            }
            // Restore random trash group
            8 => snap
                .trash_groups
                .get(rng.range(snap.trash_groups.len().max(1)))
                .map(|g| {
                    LedgerCommand::RestoreTrashGroup(RestoreTrashGroupInput {
                        operation_id: op_id,
                        group_id: g.group_id.clone(),
                        today: sep_today,
                        replacement_selections: BTreeMap::new(),
                        unlink_deleted_budgets: false,
                        recorded_at: now,
                    })
                }),
            // Edit random active expense note/amount
            _ => {
                let exps: Vec<_> = snap
                    .transactions
                    .iter()
                    .filter(|t| {
                        t.deleted_at.is_none()
                            && t.kind == abacus_core::domain::TransactionKind::Expense
                    })
                    .collect();
                exps.get(rng.range(exps.len().max(1))).map(|e| {
                    let old_bids: Vec<String> = snap
                        .expense_budget_links
                        .iter()
                        .filter(|l| l.expense_id == e.id)
                        .map(|l| l.budget_id.clone())
                        .collect();
                    LedgerCommand::UpdateTransaction(UpdateTransactionInput {
                        operation_id: op_id,
                        transaction_id: e.id.clone(),
                        payload: UpdateTransactionPayload::Expense {
                            amount: Money::from_cents((200 + rng.range(8_000)) as i64),
                            timestamps: ts(&e.accounting_date.to_iso_string(), now),
                            category_id: e.category_id.clone(),
                            budget_ids: old_bids,
                            note: format!("edit-{seq}"),
                        },
                        replacement_selections: BTreeMap::new(),
                        recorded_at: now,
                    })
                })
            }
        };

        if let Some(cmd) = cmd_opt {
            if let Ok(plan) = cmd.plan_on(&snap) {
                let next = LedgerInvariants::validate_plan_into_snapshot(snap.clone(), &plan)
                    .expect("every accepted random plan must preserve invariants");
                snap = next;
                accepted += 1;

                // Full independent recomputation of pool balances and period summaries
                let mut recomputed_balances: HashMap<&str, i64> = HashMap::new();
                for p in &snap.postings {
                    *recomputed_balances.entry(p.pool_id.as_str()).or_insert(0) += p.delta.cents();
                }
                for pool in &snap.pools {
                    let expected = *recomputed_balances.get(pool.id.as_str()).unwrap_or(&0);
                    assert_eq!(
                        compute_pool_balance(&pool.id, &snap.postings)
                            .unwrap()
                            .cents(),
                        expected
                    );
                }
                let s_sep = compute_period_summary(&snap.transactions, sep_month).unwrap();
                assert_eq!(
                    s_sep.net_expense,
                    s_sep
                        .gross_expense
                        .checked_sub(s_sep.retroactive_refunds)
                        .unwrap()
                );
                let s_aug = compute_period_summary(&snap.transactions, aug_month).unwrap();
                assert_eq!(
                    s_aug.net_expense,
                    s_aug
                        .gross_expense
                        .checked_sub(s_aug.retroactive_refunds)
                        .unwrap()
                );
            }
        }
    }

    assert!(
        accepted >= 80,
        "expected >= 80 accepted random ops, got {accepted}"
    );
    let _ = ErrorCode::InsufficientRecoverableFunds;
}
