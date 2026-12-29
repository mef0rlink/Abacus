use std::collections::BTreeMap;

use abacus_core::application::{LedgerCommand, LedgerCoordinator, LedgerStore};
use abacus_core::domain::{
    compute_pool_balance, BudgetStatus, CreateBudgetInput, CreateCategoryInput, DateRange,
    ImpactPlanner, IncomeAllocationInput, LedgerDate, LedgerInvariants, LedgerSnapshot, Money,
    PurgeTrashGroupInput, RecordExpenseInput, RecordIncomeInput, RecordRefundInput,
    RestoreTrashGroupInput, SoftDeleteBudgetInput, SoftDeleteTransactionInput,
    TransactionTimestamps, TransferFundsInput, UpdateTransactionInput, UpdateTransactionPayload,
};
use abacus_core::{codes, CoreError};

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

fn apply(snap: LedgerSnapshot, cmd: &LedgerCommand) -> LedgerSnapshot {
    let plan = cmd.plan_on(&snap).expect("plan_on should succeed");
    let next = LedgerInvariants::validate_plan_on_snapshot(&snap, &plan)
        .expect("invariants must hold after plan");
    assert!(LedgerInvariants::check_snapshot(&next).is_empty());
    next
}

fn base_snapshot() -> LedgerSnapshot {
    let snap = LedgerSnapshot::new_empty("pool-savings", "pool-unallocated");
    apply(
        snap,
        &LedgerCommand::CreateCategory(CreateCategoryInput {
            operation_id: "op-cat".into(),
            category_id: "cat-food".into(),
            name: "餐饮".into(),
            recorded_at: BASE_TS,
        }),
    )
}

#[test]
fn r09_budget_with_allocated_income_and_transfer_blocks_direct_delete_and_evacuates_atomically() {
    let sep = DateRange::new(date("2026-09-01"), date("2026-09-30")).unwrap();
    let today = date("2026-09-22");
    let mut snap = base_snapshot();

    // Create 100 yuan budget + 40 yuan income allocation + 25 yuan external transfer from savings
    snap = apply(
        snap,
        &LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-b1".into(),
                budget_id: "b1".into(),
                pool_id: "pool-b1".into(),
                name: "餐饮".into(),
                amount: yuan("100.00"),
                range: sep,
                recorded_at: BASE_TS + 1,
            },
            today,
        },
    );
    snap = apply(
        snap,
        &LedgerCommand::RecordIncome(RecordIncomeInput {
            operation_id: "op-i1".into(),
            transaction_id: "tx-i1".into(),
            amount: yuan("40.00"),
            timestamps: ts("2026-09-22", BASE_TS + 2),
            category_id: None,
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-b1".into(),
                amount: yuan("40.00"),
            }],
            note: "补贴".into(),
        }),
    );
    snap = apply(
        snap,
        &LedgerCommand::RecordIncome(RecordIncomeInput {
            operation_id: "op-i2".into(),
            transaction_id: "tx-i2".into(),
            amount: yuan("25.00"),
            timestamps: ts("2026-09-22", BASE_TS + 3),
            category_id: None,
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-savings".into(),
                amount: yuan("25.00"),
            }],
            note: "储蓄".into(),
        }),
    );
    snap = apply(
        snap,
        &LedgerCommand::TransferFunds(TransferFundsInput {
            operation_id: "op-tr".into(),
            from_pool_id: "pool-savings".into(),
            to_pool_id: "pool-b1".into(),
            amount: yuan("25.00"),
            recorded_at: BASE_TS + 4,
        }),
    );

    // Preview detects total 165 yuan and 65 yuan external-funded portion (40 income + 25 transfer)
    let del_prev = ImpactPlanner::preview_soft_delete_budget(&snap, "b1").unwrap();
    assert!(del_prev.requires_evacuation);
    assert_eq!(del_prev.remaining_balance, yuan("165.00"));
    assert_eq!(del_prev.external_funded_remaining, yuan("65.00"));

    // Direct soft-delete without evacuation target is blocked
    let blocked = LedgerCommand::SoftDeleteBudget(SoftDeleteBudgetInput {
        operation_id: "op-del-blocked".into(),
        group_id: "grp-b1".into(),
        budget_id: "b1".into(),
        evacuate_to_pool_id: None,
        deleted_at: BASE_TS + 10,
    })
    .plan_on(&snap);
    assert_eq!(
        blocked.unwrap_err().code(),
        codes::BUDGET_HAS_POSITIVE_BALANCE
    );

    // Evacuating to unallocated pool succeeds atomically with full provenance
    snap = apply(
        snap,
        &LedgerCommand::SoftDeleteBudget(SoftDeleteBudgetInput {
            operation_id: "op-del-ok".into(),
            group_id: "grp-b1".into(),
            budget_id: "b1".into(),
            evacuate_to_pool_id: Some("pool-unallocated".into()),
            deleted_at: BASE_TS + 10,
        }),
    );
    assert_eq!(
        compute_pool_balance("pool-b1", &snap.postings).unwrap(),
        Money::ZERO
    );
    assert_eq!(
        compute_pool_balance("pool-unallocated", &snap.postings).unwrap(),
        yuan("165.00")
    );
    assert_eq!(
        snap.budgets.iter().find(|b| b.id == "b1").unwrap().status,
        BudgetStatus::Deleted
    );

    // Purge succeeds cleanly since balance is already zero
    snap = apply(
        snap,
        &LedgerCommand::PurgeTrashGroup(PurgeTrashGroupInput {
            operation_id: "op-purge-b1".into(),
            group_id: "grp-b1".into(),
            evacuate_to_pool_id: None,
            purged_at: BASE_TS + 20,
        }),
    );
    assert_eq!(
        compute_pool_balance("pool-unallocated", &snap.postings).unwrap(),
        yuan("165.00")
    );

    // Also test legacy already-soft-deleted budget with positive balance blocked at purge until evacuated
    snap = apply(
        snap,
        &LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-b2".into(),
                budget_id: "b2".into(),
                pool_id: "pool-b2".into(),
                name: "遗留正余额".into(),
                amount: yuan("50.00"),
                range: sep,
                recorded_at: BASE_TS + 30,
            },
            today,
        },
    );
    // Simulate a legacy soft-deleted state before R09
    snap.budgets
        .iter_mut()
        .find(|b| b.id == "b2")
        .unwrap()
        .status = BudgetStatus::Deleted;
    snap.trash_groups.push(abacus_core::domain::TrashGroup {
        group_id: "grp-legacy-b2".into(),
        members: vec![abacus_core::domain::TrashMemberRef {
            kind: abacus_core::domain::TrashMemberKind::Budget,
            id: "b2".into(),
        }],
        deleted_at: BASE_TS + 31,
        purge_after: BASE_TS + 100_000,
    });
    let purge_prev = ImpactPlanner::preview_purge_trash_group(&snap, "grp-legacy-b2").unwrap();
    assert!(purge_prev.requires_evacuation);
    assert_eq!(purge_prev.remaining_balance, yuan("50.00"));
    assert_eq!(
        LedgerCommand::PurgeTrashGroup(PurgeTrashGroupInput {
            operation_id: "op-purge-blocked".into(),
            group_id: "grp-legacy-b2".into(),
            evacuate_to_pool_id: None,
            purged_at: BASE_TS + 32,
        })
        .plan_on(&snap)
        .unwrap_err()
        .code(),
        codes::BUDGET_HAS_POSITIVE_BALANCE
    );
    snap = apply(
        snap,
        &LedgerCommand::PurgeTrashGroup(PurgeTrashGroupInput {
            operation_id: "op-purge-evac".into(),
            group_id: "grp-legacy-b2".into(),
            evacuate_to_pool_id: Some("pool-savings".into()),
            purged_at: BASE_TS + 33,
        }),
    );
    assert_eq!(
        compute_pool_balance("pool-b2", &snap.postings).unwrap(),
        Money::ZERO
    );
    assert_eq!(
        compute_pool_balance("pool-savings", &snap.postings).unwrap(),
        yuan("50.00")
    );
}

#[test]
fn r10_deleted_budget_allows_edit_unlink_restore_expense_refund_and_income() {
    let sep = DateRange::new(date("2026-09-01"), date("2026-09-30")).unwrap();
    let today = date("2026-09-22");
    let mut snap = base_snapshot();

    snap = apply(
        snap,
        &LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-b1".into(),
                budget_id: "b1".into(),
                pool_id: "pool-b1".into(),
                name: "待删除预算".into(),
                amount: yuan("100.00"),
                range: sep,
                recorded_at: BASE_TS + 1,
            },
            today,
        },
    );
    snap = apply(
        snap,
        &LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-b2".into(),
                budget_id: "b2".into(),
                pool_id: "pool-b2".into(),
                name: "保留预算".into(),
                amount: yuan("100.00"),
                range: sep,
                recorded_at: BASE_TS + 2,
            },
            today,
        },
    );
    // Expense e1 linked to b1 and b2
    snap = apply(
        snap,
        &LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-e1".into(),
            transaction_id: "tx-e1".into(),
            amount: yuan("30.00"),
            timestamps: ts("2026-09-22", BASE_TS + 3),
            category_id: Some("cat-food".into()),
            budget_ids: vec!["b1".into(), "b2".into()],
            note: "原备注".into(),
        }),
    );
    // Trashed expense e2 linked to b1
    snap = apply(
        snap,
        &LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-e2".into(),
            transaction_id: "tx-e2".into(),
            amount: yuan("20.00"),
            timestamps: ts("2026-09-22", BASE_TS + 4),
            category_id: Some("cat-food".into()),
            budget_ids: vec!["b1".into(), "b2".into()],
            note: "回收站支出".into(),
        }),
    );
    snap = apply(
        snap,
        &LedgerCommand::SoftDeleteTransaction(SoftDeleteTransactionInput {
            operation_id: "op-del-e2".into(),
            group_id: "grp-e2".into(),
            transaction_id: "tx-e2".into(),
            replacement_selections: BTreeMap::new(),
            deleted_at: BASE_TS + 5,
        }),
    );
    // Soft-delete & purge b1 (remaining 70 -> unallocated)
    let del_prev = ImpactPlanner::preview_soft_delete_budget(&snap, "b1").unwrap();
    assert_eq!(del_prev.active_linked_expense_count, 1);
    assert_eq!(del_prev.trashed_linked_expense_group_count, 1);
    snap = apply(
        snap,
        &LedgerCommand::SoftDeleteBudget(SoftDeleteBudgetInput {
            operation_id: "op-del-b1".into(),
            group_id: "grp-b1".into(),
            budget_id: "b1".into(),
            evacuate_to_pool_id: Some("pool-unallocated".into()),
            deleted_at: BASE_TS + 6,
        }),
    );
    let purge_prev = ImpactPlanner::preview_purge_trash_group(&snap, "grp-b1").unwrap();
    assert_eq!(purge_prev.active_linked_expense_count, 1);
    assert_eq!(purge_prev.trashed_linked_expense_group_count, 1);
    snap = apply(
        snap,
        &LedgerCommand::PurgeTrashGroup(PurgeTrashGroupInput {
            operation_id: "op-purge-b1".into(),
            group_id: "grp-b1".into(),
            evacuate_to_pool_id: None,
            purged_at: BASE_TS + 7,
        }),
    );

    // 1. Editing e1 note while keeping deleted b1 link succeeds
    snap = apply(
        snap,
        &LedgerCommand::UpdateTransaction(UpdateTransactionInput {
            operation_id: "op-upd-e1-note".into(),
            transaction_id: "tx-e1".into(),
            payload: UpdateTransactionPayload::Expense {
                amount: yuan("30.00"),
                timestamps: ts("2026-09-22", BASE_TS + 8),
                category_id: Some("cat-food".into()),
                budget_ids: vec!["b1".into(), "b2".into()],
                note: "仅改备注".into(),
            },
            replacement_selections: BTreeMap::new(),
            recorded_at: BASE_TS + 8,
        }),
    );
    assert_eq!(
        snap.transactions
            .iter()
            .find(|t| t.id == "tx-e1")
            .unwrap()
            .note,
        "仅改备注"
    );

    // 2. Unlinking deleted b1 from e1 succeeds cleanly and releases funds back to pool-b1
    snap = apply(
        snap,
        &LedgerCommand::UpdateTransaction(UpdateTransactionInput {
            operation_id: "op-upd-e1-unlink".into(),
            transaction_id: "tx-e1".into(),
            payload: UpdateTransactionPayload::Expense {
                amount: yuan("30.00"),
                timestamps: ts("2026-09-22", BASE_TS + 9),
                category_id: Some("cat-food".into()),
                budget_ids: vec!["b2".into()],
                note: "解绑后".into(),
            },
            replacement_selections: BTreeMap::new(),
            recorded_at: BASE_TS + 9,
        }),
    );
    assert!(!snap
        .expense_budget_links
        .iter()
        .any(|l| l.expense_id == "tx-e1" && l.budget_id == "b1"));

    // 3. Adding a new link to deleted b1 is still rejected
    let add_del_err = LedgerCommand::UpdateTransaction(UpdateTransactionInput {
        operation_id: "op-upd-e1-relink".into(),
        transaction_id: "tx-e1".into(),
        payload: UpdateTransactionPayload::Expense {
            amount: yuan("30.00"),
            timestamps: ts("2026-09-22", BASE_TS + 10),
            category_id: Some("cat-food".into()),
            budget_ids: vec!["b1".into(), "b2".into()],
            note: "拒绝".into(),
        },
        replacement_selections: BTreeMap::new(),
        recorded_at: BASE_TS + 10,
    })
    .plan_on(&snap);
    assert_eq!(add_del_err.unwrap_err().code(), codes::BUDGET_DELETED);

    // 4. Preview restore of trashed e2 reports invalid_linked_budgets & stays feasible
    let rest_prev = ImpactPlanner::preview_restore_trash_group(&snap, "grp-e2").unwrap();
    assert!(rest_prev.is_feasible);
    assert_eq!(rest_prev.invalid_linked_budgets.len(), 1);
    assert_eq!(rest_prev.invalid_linked_budgets[0].0, "b1");

    // Restoring without unlink flag still rejects; restoring WITH unlink succeeds
    assert_eq!(
        LedgerCommand::RestoreTrashGroup(RestoreTrashGroupInput {
            operation_id: "op-rest-e2-fail".into(),
            group_id: "grp-e2".into(),
            today,
            replacement_selections: BTreeMap::new(),
            unlink_deleted_budgets: false,
            recorded_at: BASE_TS + 11,
        })
        .plan_on(&snap)
        .unwrap_err()
        .code(),
        codes::BUDGET_DELETED
    );
    snap = apply(
        snap,
        &LedgerCommand::RestoreTrashGroup(RestoreTrashGroupInput {
            operation_id: "op-rest-e2-ok".into(),
            group_id: "grp-e2".into(),
            today,
            replacement_selections: BTreeMap::new(),
            unlink_deleted_budgets: true,
            recorded_at: BASE_TS + 12,
        }),
    );
    assert_eq!(
        compute_pool_balance("pool-b2", &snap.postings).unwrap(),
        yuan("50.00")
    );
    assert!(!snap
        .expense_budget_links
        .iter()
        .any(|l| l.expense_id == "tx-e2" && l.budget_id == "b1"));

    // 5. Restoring a standalone refund whose original expense linked a purged budget succeeds
    snap = apply(
        snap,
        &LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-b3".into(),
                budget_id: "b3".into(),
                pool_id: "pool-b3".into(),
                name: "退款预算".into(),
                amount: yuan("50.00"),
                range: sep,
                recorded_at: BASE_TS + 13,
            },
            today,
        },
    );
    snap = apply(
        snap,
        &LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-e3".into(),
            transaction_id: "tx-e3".into(),
            amount: yuan("50.00"),
            timestamps: ts("2026-09-22", BASE_TS + 14),
            category_id: Some("cat-food".into()),
            budget_ids: vec!["b3".into()],
            note: "待退款支出".into(),
        }),
    );
    snap = apply(
        snap,
        &LedgerCommand::RecordRefund(RecordRefundInput {
            operation_id: "op-r3".into(),
            transaction_id: "tx-r3".into(),
            original_expense_id: "tx-e3".into(),
            amount: yuan("10.00"),
            timestamps: ts("2026-09-22", BASE_TS + 15),
            note: "退款".into(),
        }),
    );
    snap = apply(
        snap,
        &LedgerCommand::SoftDeleteTransaction(SoftDeleteTransactionInput {
            operation_id: "op-del-r3".into(),
            group_id: "grp-r3".into(),
            transaction_id: "tx-r3".into(),
            replacement_selections: BTreeMap::new(),
            deleted_at: BASE_TS + 16,
        }),
    );
    snap = apply(
        snap,
        &LedgerCommand::SoftDeleteBudget(SoftDeleteBudgetInput {
            operation_id: "op-del-b3".into(),
            group_id: "grp-b3".into(),
            budget_id: "b3".into(),
            evacuate_to_pool_id: None,
            deleted_at: BASE_TS + 17,
        }),
    );
    snap = apply(
        snap,
        &LedgerCommand::RestoreTrashGroup(RestoreTrashGroupInput {
            operation_id: "op-rest-r3".into(),
            group_id: "grp-r3".into(),
            today,
            replacement_selections: BTreeMap::new(),
            unlink_deleted_budgets: true,
            recorded_at: BASE_TS + 18,
        }),
    );
    assert!(snap
        .transactions
        .iter()
        .find(|t| t.id == "tx-r3")
        .unwrap()
        .deleted_at
        .is_none());

    // 6. Income allocated to a deleted budget redirects to unallocated pool on restore with unlink flag
    snap = apply(
        snap,
        &LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-b4".into(),
                budget_id: "b4".into(),
                pool_id: "pool-b4".into(),
                name: "收入预算".into(),
                amount: yuan("10.00"),
                range: sep,
                recorded_at: BASE_TS + 20,
            },
            today,
        },
    );
    snap = apply(
        snap,
        &LedgerCommand::RecordIncome(RecordIncomeInput {
            operation_id: "op-i4".into(),
            transaction_id: "tx-i4".into(),
            amount: yuan("15.00"),
            timestamps: ts("2026-09-22", BASE_TS + 21),
            category_id: None,
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-b4".into(),
                amount: yuan("15.00"),
            }],
            note: "奖金".into(),
        }),
    );
    snap = apply(
        snap,
        &LedgerCommand::SoftDeleteTransaction(SoftDeleteTransactionInput {
            operation_id: "op-del-i4".into(),
            group_id: "grp-i4".into(),
            transaction_id: "tx-i4".into(),
            replacement_selections: BTreeMap::new(),
            deleted_at: BASE_TS + 22,
        }),
    );
    snap = apply(
        snap,
        &LedgerCommand::SoftDeleteBudget(SoftDeleteBudgetInput {
            operation_id: "op-del-b4".into(),
            group_id: "grp-b4".into(),
            budget_id: "b4".into(),
            evacuate_to_pool_id: Some("pool-unallocated".into()),
            deleted_at: BASE_TS + 23,
        }),
    );
    let inc_prev = ImpactPlanner::preview_restore_trash_group(&snap, "grp-i4").unwrap();
    assert!(inc_prev.is_feasible);
    assert_eq!(inc_prev.invalid_linked_budgets.len(), 1);
    snap = apply(
        snap,
        &LedgerCommand::RestoreTrashGroup(RestoreTrashGroupInput {
            operation_id: "op-rest-i4".into(),
            group_id: "grp-i4".into(),
            today,
            replacement_selections: BTreeMap::new(),
            unlink_deleted_budgets: true,
            recorded_at: BASE_TS + 24,
        }),
    );
    assert_eq!(
        compute_pool_balance("pool-unallocated", &snap.postings).unwrap(),
        yuan("95.00")
    );
    assert!(LedgerInvariants::check_snapshot(&snap).is_empty());

    // Quick compile check for Coordinator::into_inner (R07 helper)
    struct DummyStore;
    impl LedgerStore for DummyStore {
        fn load_snapshot(&mut self) -> Result<LedgerSnapshot, CoreError> {
            Ok(LedgerSnapshot::new_empty("s", "u"))
        }
        fn current_revision(&mut self) -> Result<u64, CoreError> {
            Ok(0)
        }
        fn check_idempotency(
            &mut self,
            _idempotency_key: &str,
            _command_fingerprint: &str,
        ) -> Result<Option<abacus_core::application::CommitResult>, CoreError> {
            Ok(None)
        }
        fn commit_plan(
            &mut self,
            _plan: &abacus_core::domain::ChangePlan,
            _command_kind: &str,
            _idempotency_key: &str,
            _recorded_at: i64,
        ) -> Result<abacus_core::application::CommitResult, CoreError> {
            unreachable!()
        }
    }
    let coord = LedgerCoordinator::new_unlocked(DummyStore);
    assert!(coord.into_inner().unwrap().is_some());
}
