use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::StatisticsGranularity;
use abacus_core::codes;
use abacus_core::domain::{BudgetStatus, LedgerDate, DEFAULT_TRASH_RETENTION_SECONDS};
use abacus_desktop::composition::{
    AppComposition, AttachExpensesRequest, CreateBudgetRequest, ExpenseRequest,
    ExtendBudgetRequest, IncomeAllocationRequest, IncomeRequest, LedgerFilterRequest,
    PoolReplacementsRequest, PreviewExtendBudgetRequest, PreviewUpdateTransactionRequest,
    ReplacementSelectionRequest, RetroactiveExpenseRequest, SoftDeleteTransactionRequest,
    StatisticsRequest, TransferFundsRequest, UpdateTransactionPayloadRequest,
    UpdateTransactionRequest,
};

fn base_clock_sep_22() -> i64 {
    LedgerDate::new(2026, 9, 22).unwrap().to_epoch_days() * 86_400 + 4 * 3600
}

fn unique_temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "abacus-p5-ipc-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn p5_auto_archive_scenarios_d_e_trash_filter_stats_and_lock() {
    let dir = unique_temp_dir("flow");
    let now_ref = Arc::new(AtomicI64::new(base_clock_sep_22()));
    let clock_clone = Arc::clone(&now_ref);
    let app = AppComposition::open_unlocked(
        dir.clone(),
        Arc::new(move || clock_clone.load(Ordering::Relaxed)),
    )
    .unwrap();
    assert_eq!(app.bootstrap().unwrap().stage, "P7");

    // 1. Create Sep budget A (100) and Oct budget B (20)
    let pb_a = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "九月预算A".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-09-01".into(),
            end_date: "2026-09-30".into(),
        })
        .unwrap();
    app.commit_plan(&pb_a.plan_token, "k-ba", false).unwrap();

    let pb_b = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "十月预算B".into(),
            amount_yuan: "20.00".into(),
            start_date: "2026-10-01".into(),
            end_date: "2026-10-31".into(),
        })
        .unwrap();
    app.commit_plan(&pb_b.plan_token, "k-bb", false).unwrap();

    let bv0 = app.get_budgets_view().unwrap();
    let b_a_id = bv0
        .budgets
        .iter()
        .find(|b| b.summary.name == "九月预算A")
        .unwrap()
        .summary
        .id
        .clone();
    let b_b = bv0
        .budgets
        .iter()
        .find(|b| b.summary.name == "十月预算B")
        .unwrap()
        .summary
        .clone();
    let savings_id = bv0.savings_pool_id.clone();
    let unallocated_id = bv0.unallocated_pool_id.clone();

    // Seed an intentionally unlinked expense inside b_a's original range (2026-09-10)
    let exp_orig = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "9.00".into(),
            accounting_date: "2026-09-10".into(),
            category_id: Some("cat-preset-02".into()),
            budget_ids: vec![],
            note: "原周期刻意未关联".into(),
        })
        .unwrap();
    app.commit_plan(&exp_orig.plan_token, "k-exp-orig", false)
        .unwrap();

    // Advance clock to 2026-10-05 -> real auto-archive fires lazily on unlock/view!
    now_ref.store(base_clock_sep_22() + 13 * 86_400, Ordering::Relaxed);
    let rep = app.run_maintenance().unwrap();
    assert_eq!(rep.archived_budget_ids, vec![b_a_id.clone()]);
    // Idempotent second maintenance run produces zero additional archives
    let rep2 = app.run_maintenance().unwrap();
    assert!(rep2.archived_budget_ids.is_empty());

    let bv1 = app.get_budgets_view().unwrap();
    let b_a_arch = &bv1
        .budgets
        .iter()
        .find(|b| b.summary.id == b_a_id)
        .unwrap()
        .summary;
    assert_eq!(b_a_arch.status, BudgetStatus::Archived);
    assert_eq!(b_a_arch.settled_carried_cents, 10_000);
    assert_eq!(app.get_funds_view().unwrap().savings_balance_cents, 10_000);

    // Move 60 from savings -> budget B, spend 40 on 2026-10-03
    let tr = app
        .prepare_transfer_funds(TransferFundsRequest {
            from_pool_id: savings_id.clone(),
            to_pool_id: b_b.pool_id.clone(),
            amount_yuan: "60.00".into(),
        })
        .unwrap();
    app.commit_plan(&tr.plan_token, "k-tr", false).unwrap();

    let exp_b = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "40.00".into(),
            accounting_date: "2026-10-03".into(),
            category_id: Some("cat-preset-01".into()),
            budget_ids: vec![b_b.id.clone()],
            note: "国庆聚餐_关键词".into(),
        })
        .unwrap();
    app.commit_plan(&exp_b.plan_token, "k-exp-b", false)
        .unwrap();

    // Unallocated income (50) as replacement candidate
    let inc = app
        .prepare_income(IncomeRequest {
            amount_yuan: "50.00".into(),
            accounting_date: "2026-10-04".into(),
            category_id: None,
            allocations: vec![IncomeAllocationRequest {
                target_pool_id: unallocated_id.clone(),
                amount_yuan: "50.00".into(),
            }],
            note: "兼职".into(),
        })
        .unwrap();
    app.commit_plan(&inc.plan_token, "k-inc", false).unwrap();

    // Scenario E: backfill Sep expense (15) into archived b_a -> claws back 15 from savings
    let retro_prev = app
        .preview_expense_retroactive(ExpenseRequest {
            amount_yuan: "15.00".into(),
            accounting_date: "2026-09-25".into(),
            category_id: None,
            budget_ids: vec![b_a_id.clone()],
            note: "九月补记".into(),
        })
        .unwrap();
    assert!(retro_prev.is_feasible);
    assert!(!retro_prev.requires_replacement_selection);
    let retro_prep = app
        .prepare_expense_retroactive(RetroactiveExpenseRequest {
            expense: ExpenseRequest {
                amount_yuan: "15.00".into(),
                accounting_date: "2026-09-25".into(),
                category_id: None,
                budget_ids: vec![b_a_id.clone()],
                note: "九月补记".into(),
            },
            replacement_selections: vec![],
            expected_revision: Some(retro_prev.revision),
        })
        .unwrap();
    app.commit_plan(&retro_prep.plan_token, "k-retro", false)
        .unwrap();

    // Scenario D: re-extend b_a to 2026-10-31 (needs 85; same-origin savings=25 + B=40 = 65; shortfall=20)
    let ext_prev = app
        .preview_extend_budget(PreviewExtendBudgetRequest {
            budget_id: b_a_id.clone(),
            new_end_date: "2026-10-31".into(),
        })
        .unwrap();
    assert!(ext_prev.is_feasible);
    assert!(ext_prev.requires_replacement_selection);
    assert_eq!(ext_prev.recovery_previews[0].shortfall_amount_cents, 2_000);
    let unal_lot = ext_prev.recovery_previews[0]
        .replacement_candidates
        .iter()
        .find(|c| c.pool_id == unallocated_id)
        .unwrap()
        .lot_id
        .clone();

    let ext_prep = app
        .prepare_extend_budget(ExtendBudgetRequest {
            budget_id: b_a_id.clone(),
            new_end_date: "2026-10-31".into(),
            replacement_selections: vec![ReplacementSelectionRequest {
                lot_id: unal_lot,
                amount_yuan: "20.00".into(),
            }],
            expected_revision: Some(ext_prev.revision),
        })
        .unwrap();
    app.commit_plan(&ext_prep.plan_token, "k-ext", false)
        .unwrap();

    // Manually attach missed expense strictly within [2026-10-01, 2026-10-05]
    // (must NOT include the 2026-09-10 expense intentionally left unlinked in original cycle).
    let missed = app
        .get_missed_expenses_for_budget(
            b_a_id.clone(),
            Some("2026-10-01".into()),
            Some("2026-10-05".into()),
            None,
            None,
        )
        .unwrap();
    assert_eq!(missed.items.len(), 1);
    assert_eq!(missed.items[0].note, "国庆聚餐_关键词");
    let exp_b_id = missed.items[0].id.clone();
    let att_prep = app
        .prepare_attach_expenses_to_budget(AttachExpensesRequest {
            budget_id: b_a_id.clone(),
            expense_ids: vec![exp_b_id.clone()],
            expected_revision: Some(missed.revision),
        })
        .unwrap();
    app.commit_plan(&att_prep.plan_token, "k-att", false)
        .unwrap();

    // Edit expense note & amount (40 -> 45): budget B balance was 0 after clawback, so +5 triggers overdraft confirm!
    let upd_prev = app
        .preview_update_transaction(PreviewUpdateTransactionRequest {
            transaction_id: exp_b_id.clone(),
            payload: UpdateTransactionPayloadRequest::Expense {
                amount_yuan: "45.00".into(),
                accounting_date: "2026-10-03".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![b_b.id.clone(), b_a_id.clone()],
                note: "国庆聚餐_已编辑".into(),
            },
        })
        .unwrap();
    assert!(upd_prev.is_feasible);
    assert!(!upd_prev.overdraft_warnings.is_empty());
    let upd_prep = app
        .prepare_update_transaction(UpdateTransactionRequest {
            transaction_id: exp_b_id.clone(),
            payload: UpdateTransactionPayloadRequest::Expense {
                amount_yuan: "45.00".into(),
                accounting_date: "2026-10-03".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![b_b.id.clone(), b_a_id.clone()],
                note: "国庆聚餐_已编辑".into(),
            },
            replacement_selections: Vec::<PoolReplacementsRequest>::new(),
            expected_revision: Some(upd_prev.revision),
        })
        .unwrap();
    assert!(upd_prep.requires_confirmation);
    assert_eq!(
        app.commit_plan(&upd_prep.plan_token, "k-upd", false)
            .unwrap_err()
            .code,
        codes::CONFIRMATION_REQUIRED
    );
    app.commit_plan(&upd_prep.plan_token, "k-upd", true)
        .unwrap();

    // Multi-condition ledger filter by keyword
    let filtered = app
        .get_ledger_page(
            None,
            Some(LedgerFilterRequest {
                keyword: Some("已编辑".into()),
                ..LedgerFilterRequest::default()
            }),
            20,
            0,
        )
        .unwrap();
    assert_eq!(filtered.total_count, 1);
    assert_eq!(filtered.items[0].amount_cents, 4_500);

    // Statistics view (October)
    let stats = app
        .get_statistics_view(StatisticsRequest {
            granularity: StatisticsGranularity::Month,
            anchor_date: "2026-10-05".into(),
            custom_start: None,
            custom_end: None,
        })
        .unwrap();
    assert_eq!(stats.totals.net_expense_cents, 4_500);
    assert_eq!(stats.totals.total_income_cents, 5_000);
    assert_eq!(stats.category_breakdown[0].category_name, "餐饮");

    // Soft-delete -> advance 30 days -> auto-purge on maintenance!
    let del_prep = app
        .prepare_soft_delete_transaction(SoftDeleteTransactionRequest {
            transaction_id: exp_b_id,
            replacement_selections: vec![],
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&del_prep.plan_token, "k-del", false)
        .unwrap();
    assert_eq!(app.get_trash_view().unwrap().groups.len(), 1);

    now_ref.store(
        base_clock_sep_22() + 13 * 86_400 + DEFAULT_TRASH_RETENTION_SECONDS + 10,
        Ordering::Relaxed,
    );
    let purge_rep = app.run_maintenance().unwrap();
    assert_eq!(purge_rep.purged_trash_group_ids.len(), 1);
    assert!(app.get_trash_view().unwrap().groups.is_empty());

    // Lock rejects all P5 commands
    app.lock_session().unwrap();
    assert_eq!(
        app.get_statistics_view(StatisticsRequest {
            granularity: StatisticsGranularity::Month,
            anchor_date: "2026-10-05".into(),
            custom_start: None,
            custom_end: None,
        })
        .unwrap_err()
        .code,
        codes::DATABASE_LOCKED
    );
    assert_eq!(
        app.get_trash_view().unwrap_err().code,
        codes::DATABASE_LOCKED
    );
    assert_eq!(
        app.run_maintenance().unwrap_err().code,
        codes::DATABASE_LOCKED
    );

    let _ = std::fs::remove_dir_all(&dir);
}
