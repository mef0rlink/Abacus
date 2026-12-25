use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::codes;
use abacus_core::domain::LedgerDate;
use abacus_desktop::composition::{
    AppComposition, CreateBudgetRequest, ExpenseRequest, IncomeAllocationRequest, IncomeRequest,
    PreviewRecoveryRequest, RecoverFundsRequest, ReplacementSelectionRequest, TransferFundsRequest,
};

fn fixed_clock() -> i64 {
    LedgerDate::new(2026, 9, 22).unwrap().to_epoch_days() * 86_400 + 4 * 3600
}

fn unique_temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "abacus-p4-ipc-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn p4_ipc_transfer_multi_hop_recovery_stale_guard_and_lock() {
    let dir = unique_temp_dir("flow");
    let app = AppComposition::open_unlocked(dir.clone(), std::sync::Arc::new(fixed_clock)).unwrap();
    assert_eq!(app.bootstrap().unwrap().stage, "P7");

    // Create budget A (100) and budget B (0 -> create 10)
    let pb1 = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "旅行A".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-09-01".into(),
            end_date: "2026-09-30".into(),
        })
        .unwrap();
    app.commit_plan(&pb1.plan_token, "k-b1", false).unwrap();

    let pb2 = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "日常B".into(),
            amount_yuan: "10.00".into(),
            start_date: "2026-09-01".into(),
            end_date: "2026-09-30".into(),
        })
        .unwrap();
    app.commit_plan(&pb2.plan_token, "k-b2", false).unwrap();

    let bv = app.get_budgets_view().unwrap();
    let pool_a = bv
        .budgets
        .iter()
        .find(|b| b.summary.name == "旅行A")
        .unwrap()
        .summary
        .pool_id
        .clone();
    let budget_b = bv
        .budgets
        .iter()
        .find(|b| b.summary.name == "日常B")
        .unwrap()
        .summary
        .clone();
    let savings_id = bv.savings_pool_id.clone();
    let unallocated_id = bv.unallocated_pool_id.clone();

    // Seed unallocated income 50
    let pi = app
        .prepare_income(IncomeRequest {
            amount_yuan: "50.00".into(),
            accounting_date: "2026-09-22".into(),
            category_id: None,
            allocations: vec![IncomeAllocationRequest {
                target_pool_id: unallocated_id.clone(),
                amount_yuan: "50.00".into(),
            }],
            note: "备用".into(),
        })
        .unwrap();
    app.commit_plan(&pi.plan_token, "k-inc", false).unwrap();

    // A -> savings (100) -> B (60) -> spend 30 in B (10 orig + 20 from A) -> B -> savings (25)
    let pt1 = app
        .prepare_transfer_funds(TransferFundsRequest {
            from_pool_id: pool_a.clone(),
            to_pool_id: savings_id.clone(),
            amount_yuan: "100.00".into(),
        })
        .unwrap();
    let op_a_sav = app
        .commit_plan(&pt1.plan_token, "k-t1", false)
        .unwrap()
        .operation_id;

    let pt2 = app
        .prepare_transfer_funds(TransferFundsRequest {
            from_pool_id: savings_id.clone(),
            to_pool_id: budget_b.pool_id.clone(),
            amount_yuan: "60.00".into(),
        })
        .unwrap();
    app.commit_plan(&pt2.plan_token, "k-t2", false).unwrap();

    let pe = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "30.00".into(),
            accounting_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![budget_b.id.clone()],
            note: "午餐".into(),
        })
        .unwrap();
    app.commit_plan(&pe.plan_token, "k-e", false).unwrap();

    let pt3 = app
        .prepare_transfer_funds(TransferFundsRequest {
            from_pool_id: budget_b.pool_id.clone(),
            to_pool_id: savings_id.clone(),
            amount_yuan: "25.00".into(),
        })
        .unwrap();
    app.commit_plan(&pt3.plan_token, "k-t3", false).unwrap();

    // Overview totals strictly unaffected by transfers
    let ov_before = app.get_overview().unwrap();
    assert_eq!(ov_before.month_totals.total_income_cents, 5_000);
    assert_eq!(ov_before.month_totals.net_expense_cents, 3_000);

    // Preview recovery of A -> savings (100): same-origin 80 (40+15+25), shortfall 20
    let preview = app
        .preview_fund_recovery(PreviewRecoveryRequest {
            target_pool_id: pool_a.clone(),
            transfer_operation_id: op_a_sav.clone(),
            requested_amount_yuan: None,
        })
        .unwrap();
    assert_eq!(preview.shortfall_amount_cents, 2_000);
    assert!(preview.requires_replacement_selection);
    let repl_lot = preview
        .replacement_candidates
        .iter()
        .find(|c| c.pool_id == unallocated_id)
        .unwrap()
        .lot_id
        .clone();

    // Stale expected_revision rejected
    let stale_err = app
        .prepare_recover_funds(RecoverFundsRequest {
            target_pool_id: pool_a.clone(),
            transfer_operation_id: op_a_sav.clone(),
            requested_amount_yuan: Some("100.00".into()),
            replacement_selections: vec![ReplacementSelectionRequest {
                lot_id: repl_lot.clone(),
                amount_yuan: "20.00".into(),
            }],
            expected_revision: Some(preview.revision.saturating_sub(1)),
        })
        .unwrap_err();
    assert_eq!(stale_err.code, codes::STALE_PLAN);

    // Recover with exact preview revision & explicit replacement lot
    let pr = app
        .prepare_recover_funds(RecoverFundsRequest {
            target_pool_id: pool_a.clone(),
            transfer_operation_id: op_a_sav,
            requested_amount_yuan: Some("100.00".into()),
            replacement_selections: vec![ReplacementSelectionRequest {
                lot_id: repl_lot,
                amount_yuan: "20.00".into(),
            }],
            expected_revision: Some(preview.revision),
        })
        .unwrap();
    app.commit_plan(&pr.plan_token, "k-rec", false).unwrap();

    let fv = app.get_funds_view().unwrap();
    let pool_a_after = fv.pools.iter().find(|p| p.id == pool_a).unwrap();
    assert_eq!(pool_a_after.balance_cents, 10_000);
    assert_eq!(fv.savings_balance_cents, 0);
    assert_eq!(fv.unallocated_balance_cents, 3_000);

    // W10: after multi-hop transfer & recovery, spent_cents stays exact net spent
    let bv_after = app.get_budgets_view().unwrap();
    let ba_summary = &bv_after
        .budgets
        .iter()
        .find(|b| b.summary.name == "旅行A")
        .unwrap()
        .summary;
    assert_eq!(ba_summary.spent_cents, 0);
    assert_eq!(ba_summary.total_funded_cents, 10_000);
    let bb_summary = &bv_after
        .budgets
        .iter()
        .find(|b| b.summary.name == "日常B")
        .unwrap()
        .summary;
    assert_eq!(bb_summary.spent_cents, 3_000);
    assert_eq!(bb_summary.total_funded_cents, 3_000);

    // Overview income/expense still untouched after recovery
    let ov_after = app.get_overview().unwrap();
    assert_eq!(ov_after.month_totals.total_income_cents, 5_000);
    assert_eq!(ov_after.month_totals.net_expense_cents, 3_000);

    // Locked state rejects all P4 commands
    app.lock_session().unwrap();
    assert_eq!(
        app.get_funds_view().unwrap_err().code,
        codes::DATABASE_LOCKED
    );
    assert_eq!(
        app.preview_fund_recovery(PreviewRecoveryRequest {
            target_pool_id: pool_a,
            transfer_operation_id: "x".into(),
            requested_amount_yuan: None,
        })
        .unwrap_err()
        .code,
        codes::DATABASE_LOCKED
    );

    let _ = std::fs::remove_dir_all(&dir);
}
