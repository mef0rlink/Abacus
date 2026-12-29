use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::view_state::InteractiveSaveOutcomeDto;
use abacus_core::application::ThemeMode;
use abacus_core::codes;
use abacus_data::{DevSecurityPlatform, PBKDF2_MIN_ITERATIONS};
use abacus_desktop::composition::{
    AppComposition, CompleteOnboardingRequest, CreateBudgetRequest, DeleteCategoryRequest,
    ExpenseRequest, ExtendBudgetRequest, IncomeAllocationRequest, IncomeRequest,
    LedgerFilterRequest, PoolReplacementsRequest, PreviewUpdateBudgetRequest,
    PreviewUpdateTransactionRequest, RefundRequest, RenameCategoryRequest,
    ReplacementSelectionRequest, RetroactiveExpenseRequest, UpdateBudgetRequest,
    UpdateTransactionPayloadRequest, UpdateTransactionRequest,
};

const SEP2: i64 = 1_788_321_600; // 2026-09-02T12:00:00+08:00
const SEP22_1315: i64 = 1_790_054_100; // 2026-09-22T13:15:00+08:00
const OCT1: i64 = 1_790_827_200; // 2026-10-01T12:00:00+08:00

fn unique_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "abacus-stage2-ipc-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn setup_app(dir: &Path, clock_val: Arc<AtomicI64>) -> AppComposition {
    let c = Arc::clone(&clock_val);
    let app = AppComposition::new_with_platform(
        dir.to_path_buf(),
        Arc::new(move || c.load(Ordering::Acquire)),
        Box::new(DevSecurityPlatform::new(dir.join(".dev-creds"))),
        PBKDF2_MIN_ITERATIONS,
    );
    let rk = app.generate_onboarding_recovery_key();
    app.complete_onboarding(CompleteOnboardingRequest {
        password: "master-password-123".into(),
        recovery_key: rk,
        enable_windows_hello: false,
        theme: ThemeMode::System,
        daily_reminder_enabled: false,
        empty_day_reminder_enabled: false,
        reminder_hour: 21,
        reminder_minute: 0,
        first_budget: None,
    })
    .unwrap();
    app.configure_backup_password("backup-password-123")
        .unwrap();
    app
}

#[test]
fn h1_archived_retroactive_expense_replay_survives_lost_receipt_and_cache_eviction() {
    let dir = unique_dir("h1-retro-replay");
    let clock = Arc::new(AtomicI64::new(SEP22_1315));
    let app = setup_app(&dir, Arc::clone(&clock));

    let p_b = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "八月预算".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-08-01".into(),
            end_date: "2026-08-31".into(),
        })
        .unwrap();
    app.commit_plan(&p_b.plan_token, "k-create-aug", false)
        .unwrap();
    let _ = app.run_maintenance().unwrap();
    let budgets = app.get_budgets_view().unwrap();
    let aug = budgets
        .budgets
        .iter()
        .find(|b| b.summary.name == "八月预算")
        .unwrap();
    assert_eq!(aug.summary.status.as_str(), "archived");

    let exp_req = ExpenseRequest {
        amount_yuan: "9.99".into(),
        accounting_date: "2026-08-18".into(),
        category_id: Some("cat-preset-01".into()),
        budget_ids: vec![aug.summary.id.clone()],
        note: "补记 9.99".into(),
    };
    let prev = app.preview_expense_retroactive(exp_req.clone()).unwrap();
    assert!(prev.is_feasible);
    let prepared = app
        .prepare_expense_retroactive(RetroactiveExpenseRequest {
            expense: exp_req,
            replacement_selections: vec![],
            expected_revision: Some(prev.revision),
        })
        .unwrap();

    let first = app
        .commit_plan(&prepared.plan_token, "qe-retro-h1-key", false)
        .unwrap();
    assert!(!first.idempotent_replay);

    // Immediate retry with same token & key replays idempotently
    let second = app
        .commit_plan(&prepared.plan_token, "qe-retro-h1-key", false)
        .unwrap();
    assert!(second.idempotent_replay);
    assert_eq!(second.revision, first.revision);

    // Evict plan_token from the 16-entry pending_plans cache (R15) and replay again
    for i in 0..20 {
        let _ = app
            .prepare_expense(ExpenseRequest {
                amount_yuan: "1.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![],
                note: format!("evict-{i}"),
            })
            .unwrap();
    }
    let third = app
        .commit_plan(&prepared.plan_token, "qe-retro-h1-key", false)
        .unwrap();
    assert!(third.idempotent_replay);
    assert_eq!(third.revision, first.revision);

    let ledger = app
        .get_ledger_page(None, Some(LedgerFilterRequest::default()), 30, 0)
        .unwrap();
    assert_eq!(ledger.total_count, 1);
    assert_eq!(ledger.items[0].amount_cents, 999);
}

#[test]
fn h1_retroactive_expense_with_replacement_selection_replays_once() {
    let dir = unique_dir("h1-retro-repl");
    let clock = Arc::new(AtomicI64::new(SEP22_1315));
    let app = setup_app(&dir, Arc::clone(&clock));

    let p_b = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "八月预算".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-08-01".into(),
            end_date: "2026-08-31".into(),
        })
        .unwrap();
    app.commit_plan(&p_b.plan_token, "k-aug", false).unwrap();
    let _ = app.run_maintenance().unwrap();
    let aug = app
        .get_budgets_view()
        .unwrap()
        .budgets
        .into_iter()
        .find(|b| b.summary.name == "八月预算")
        .unwrap();

    // Move the settled same-origin funds into a second budget and consume them so savings has
    // no same-origin lot left; then add an unrelated income into savings as replacement candidate.
    let p_b2 = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "九月预算".into(),
            amount_yuan: "1.00".into(),
            start_date: "2026-09-01".into(),
            end_date: "2026-09-30".into(),
        })
        .unwrap();
    app.commit_plan(&p_b2.plan_token, "k-b2", false).unwrap();
    let sep_b = app
        .get_budgets_view()
        .unwrap()
        .budgets
        .into_iter()
        .find(|b| b.summary.name == "九月预算")
        .unwrap();
    let funds = app.get_funds_view().unwrap();
    let p_t = app
        .prepare_transfer_funds(abacus_desktop::composition::TransferFundsRequest {
            from_pool_id: funds.savings_pool_id.clone(),
            to_pool_id: sep_b.summary.pool_id.clone(),
            amount_yuan: "100.00".into(),
        })
        .unwrap();
    app.commit_plan(&p_t.plan_token, "k-tr-out", false).unwrap();
    let p_consume = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "101.00".into(),
            accounting_date: "2026-09-22".into(),
            category_id: Some("cat-preset-01".into()),
            budget_ids: vec![sep_b.summary.id.clone()],
            note: "consume-same-origin".into(),
        })
        .unwrap();
    app.commit_plan(&p_consume.plan_token, "k-consume", false)
        .unwrap();
    let p_repl = app
        .prepare_income(IncomeRequest {
            amount_yuan: "50.00".into(),
            accounting_date: "2026-09-22".into(),
            category_id: None,
            allocations: vec![IncomeAllocationRequest {
                target_pool_id: funds.savings_pool_id.clone(),
                amount_yuan: "50.00".into(),
            }],
            note: "unrelated-repl".into(),
        })
        .unwrap();
    app.commit_plan(&p_repl.plan_token, "k-repl-inc", false)
        .unwrap();

    let exp_req = ExpenseRequest {
        amount_yuan: "9.99".into(),
        accounting_date: "2026-08-18".into(),
        category_id: Some("cat-preset-01".into()),
        budget_ids: vec![aug.summary.id.clone()],
        note: "补记替代".into(),
    };
    let prev = app.preview_expense_retroactive(exp_req.clone()).unwrap();
    assert!(prev.is_feasible);
    assert!(prev.requires_replacement_selection);
    let rp = &prev.recovery_previews[0];
    let repl_lot = &rp.replacement_candidates[0];
    let repls = vec![PoolReplacementsRequest {
        pool_id: rp.target_pool_id.clone(),
        selections: vec![ReplacementSelectionRequest {
            lot_id: repl_lot.lot_id.clone(),
            amount_yuan: "9.99".into(),
        }],
    }];
    let prepared = app
        .prepare_expense_retroactive(RetroactiveExpenseRequest {
            expense: exp_req,
            replacement_selections: repls,
            expected_revision: Some(prev.revision),
        })
        .unwrap();
    let c1 = app
        .commit_plan(&prepared.plan_token, "qe-retro-repl-1", false)
        .unwrap();
    let c2 = app
        .commit_plan(&prepared.plan_token, "qe-retro-repl-1", false)
        .unwrap();
    assert!(!c1.idempotent_replay);
    assert!(c2.idempotent_replay);
    assert_eq!(c1.revision, c2.revision);
    assert_eq!(
        app.get_ledger_page(None, Some(LedgerFilterRequest::default()), 30, 0)
            .unwrap()
            .total_count,
        3
    );
}

#[test]
fn h9_ipc_archived_kept_link_allows_note_edit_and_rejects_date_move() {
    let dir = unique_dir("h9-ipc");
    let clock = Arc::new(AtomicI64::new(SEP2));
    let app = setup_app(&dir, Arc::clone(&clock));

    let p_b = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "九月预算".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-09-01".into(),
            end_date: "2026-09-30".into(),
        })
        .unwrap();
    app.commit_plan(&p_b.plan_token, "k-b", false).unwrap();
    let b = app.get_budgets_view().unwrap().budgets[0].summary.clone();

    let p_e = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "30.00".into(),
            accounting_date: "2026-09-02".into(),
            category_id: Some("cat-preset-01".into()),
            budget_ids: vec![b.id.clone()],
            note: "orig".into(),
        })
        .unwrap();
    app.commit_plan(&p_e.plan_token, "k-e", false).unwrap();
    let tx_id = app
        .get_ledger_page(None, Some(LedgerFilterRequest::default()), 10, 0)
        .unwrap()
        .items[0]
        .id
        .clone();

    // Move budget start to Sep 10 keeping out-of-range link
    let p_ub = app
        .prepare_update_budget(UpdateBudgetRequest {
            budget_id: b.id.clone(),
            name: "九月预算".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-09-10".into(),
            end_date: "2026-09-30".into(),
            unlink_out_of_range_expense_ids: vec![],
            confirm_keep_out_of_range_expenses: true,
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&p_ub.plan_token, "k-ub", false).unwrap();

    // Refund 7.50 then 12.50, then archive on Oct 1
    let p_r1 = app
        .prepare_refund(RefundRequest {
            original_expense_id: tx_id.clone(),
            amount_yuan: "7.50".into(),
            accounting_date: "2026-09-02".into(),
            note: "r1".into(),
        })
        .unwrap();
    app.commit_plan(&p_r1.plan_token, "k-r1", false).unwrap();
    let p_r2 = app
        .prepare_refund(RefundRequest {
            original_expense_id: tx_id.clone(),
            amount_yuan: "12.50".into(),
            accounting_date: "2026-09-02".into(),
            note: "r2".into(),
        })
        .unwrap();
    app.commit_plan(&p_r2.plan_token, "k-r2", false).unwrap();

    clock.store(OCT1, Ordering::Release);
    let _ = app.run_maintenance().unwrap();
    let savings_before = app.get_funds_view().unwrap().savings_balance_cents;
    assert_eq!(savings_before, 9_000);

    // Note-only edit keeping the archived link succeeds and leaves savings untouched
    let note_payload = UpdateTransactionPayloadRequest::Expense {
        amount_yuan: "30.00".into(),
        accounting_date: "2026-09-02".into(),
        category_id: Some("cat-preset-01".into()),
        budget_ids: vec![b.id.clone()],
        note: "仅改备注".into(),
    };
    let prev = app
        .preview_update_transaction(PreviewUpdateTransactionRequest {
            transaction_id: tx_id.clone(),
            payload: note_payload.clone(),
        })
        .unwrap();
    assert!(prev.is_feasible);
    let p_note = app
        .prepare_update_transaction(UpdateTransactionRequest {
            transaction_id: tx_id.clone(),
            payload: note_payload,
            replacement_selections: vec![],
            expected_revision: Some(prev.revision),
        })
        .unwrap();
    app.commit_plan(&p_note.plan_token, "k-note", false)
        .unwrap();
    assert_eq!(
        app.get_funds_view().unwrap().savings_balance_cents,
        savings_before
    );

    // Moving date to Sep 1 (before the Sep 2 refunds, still outside Sep 10..30) while keeping
    // the out-of-range archived link must be rejected with BUDGET_ARCHIVED_OUT_OF_RANGE.
    let move_payload = UpdateTransactionPayloadRequest::Expense {
        amount_yuan: "30.00".into(),
        accounting_date: "2026-09-01".into(),
        category_id: Some("cat-preset-01".into()),
        budget_ids: vec![b.id.clone()],
        note: "改期".into(),
    };
    let err = app
        .prepare_update_transaction(UpdateTransactionRequest {
            transaction_id: tx_id,
            payload: move_payload,
            replacement_selections: vec![],
            expected_revision: None,
        })
        .unwrap_err();
    assert_eq!(err.code, codes::BUDGET_ARCHIVED_OUT_OF_RANGE);
}

#[test]
fn n2_ipc_note_only_edit_preserves_occurred_at_and_csv_order() {
    let dir = unique_dir("n2-ipc");
    let clock = Arc::new(AtomicI64::new(SEP22_1315));
    let app = setup_app(&dir, Arc::clone(&clock));

    let p_e1 = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "1.23".into(),
            accounting_date: "2026-09-22".into(),
            category_id: Some("cat-preset-01".into()),
            budget_ids: vec![],
            note: "first-orig".into(),
        })
        .unwrap();
    app.commit_plan(&p_e1.plan_token, "k-e1", false).unwrap();

    clock.store(SEP22_1315 + 60, Ordering::Release);
    let p_e2 = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "2.00".into(),
            accounting_date: "2026-09-22".into(),
            category_id: Some("cat-preset-01".into()),
            budget_ids: vec![],
            note: "second".into(),
        })
        .unwrap();
    app.commit_plan(&p_e2.plan_token, "k-e2", false).unwrap();

    // Also add an income to ensure all 3 kinds work through IPC
    let funds = app.get_funds_view().unwrap();
    clock.store(SEP22_1315 + 120, Ordering::Release);
    let p_inc = app
        .prepare_income(IncomeRequest {
            amount_yuan: "5.00".into(),
            accounting_date: "2026-09-22".into(),
            category_id: None,
            allocations: vec![IncomeAllocationRequest {
                target_pool_id: funds.savings_pool_id,
                amount_yuan: "5.00".into(),
            }],
            note: "inc-orig".into(),
        })
        .unwrap();
    app.commit_plan(&p_inc.plan_token, "k-inc", false).unwrap();

    let items = app
        .get_ledger_page(None, Some(LedgerFilterRequest::default()), 10, 0)
        .unwrap()
        .items;
    let e1 = items
        .iter()
        .find(|t| t.note == "first-orig")
        .unwrap()
        .clone();
    let e2 = items.iter().find(|t| t.note == "second").unwrap().clone();
    assert_eq!(e1.occurred_at, SEP22_1315);

    // Same-day note edit (+5060s)
    clock.store(SEP22_1315 + 5_060, Ordering::Release);
    let p_u1 = app
        .prepare_update_transaction(UpdateTransactionRequest {
            transaction_id: e1.id.clone(),
            payload: UpdateTransactionPayloadRequest::Expense {
                amount_yuan: "1.23".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![],
                note: "first-same-day".into(),
            },
            replacement_selections: vec![],
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&p_u1.plan_token, "k-u1", false).unwrap();

    // Next-day note edit
    clock.store(SEP22_1315 + 86_400, Ordering::Release);
    let p_u2 = app
        .prepare_update_transaction(UpdateTransactionRequest {
            transaction_id: e1.id.clone(),
            payload: UpdateTransactionPayloadRequest::Expense {
                amount_yuan: "1.23".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![],
                note: "first-next-day".into(),
            },
            replacement_selections: vec![],
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&p_u2.plan_token, "k-u2", false).unwrap();

    // Cross-year note edit (2027-01-15)
    clock.store(1_799_985_600, Ordering::Release);
    let p_u3 = app
        .prepare_update_transaction(UpdateTransactionRequest {
            transaction_id: e1.id.clone(),
            payload: UpdateTransactionPayloadRequest::Expense {
                amount_yuan: "1.23".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![],
                note: "first-cross-year".into(),
            },
            replacement_selections: vec![],
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&p_u3.plan_token, "k-u3", false).unwrap();

    let after = app
        .get_ledger_page(None, Some(LedgerFilterRequest::default()), 10, 0)
        .unwrap()
        .items;
    let e1_after = after.iter().find(|t| t.id == e1.id).unwrap();
    assert_eq!(e1_after.occurred_at, SEP22_1315);
    assert_eq!(e1_after.recorded_at, SEP22_1315);
    assert_eq!(e1_after.note, "first-cross-year");

    // Verify CSV preserves chronological order and original RFC3339 timestamp
    let csv_path = dir.join("export.csv");
    app.export_csv(csv_path.to_str().unwrap()).unwrap();
    let csv = fs::read_to_string(&csv_path).unwrap();
    let e1_pos = csv.find(&e1.id).expect("e1 in csv");
    let e2_pos = csv.find(&e2.id).expect("e2 in csv");
    assert!(e1_pos < e2_pos, "e1 must remain before e2 in CSV export");
    assert!(csv.contains("2026-09-22T13:15:00+08:00"));
}

#[test]
fn n8_ipc_preview_and_restore_macos_sample_surface_warnings_and_exact_quota() {
    let dir = unique_dir("n8-ipc-sample");
    let clock = Arc::new(AtomicI64::new(1_791_518_400));
    let app = AppComposition::new_with_platform(
        dir.clone(),
        Arc::new(move || clock.load(Ordering::Acquire)),
        Box::new(DevSecurityPlatform::new(dir.join(".dev-creds"))),
        PBKDF2_MIN_ITERATIONS,
    );
    let sample_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("crates")
        .join("abacus-data")
        .join("tests")
        .join("fixtures")
        .join("macos-sample.abacusbackup");

    let preview = app
        .preview_backup(sample_path.to_str().unwrap(), "backup-test-password")
        .unwrap();
    assert!(!preview.import_warnings.is_empty());

    let restored = app
        .restore_from_backup_with_options(
            sample_path.to_str().unwrap(),
            "backup-test-password",
            "new-master-pw-123",
            false,
            Some(&preview.file_sha256),
            false,
        )
        .unwrap();
    assert_eq!(restored.import_warnings, preview.import_warnings);

    let budgets = app.get_budgets_view().unwrap();
    let bh = budgets
        .budgets
        .iter()
        .find(|b| b.summary.id == "budget-h")
        .expect("budget-h exists");
    assert_eq!(bh.summary.amount_cents, 10_000);
    assert_eq!(bh.summary.spent_cents, 800);
    assert_eq!(bh.summary.balance_cents, 9_200);
    assert_eq!(bh.summary.total_funded_cents, 10_000);
}

#[test]
fn h1_overdraft_confirmed_archived_retroactive_expense_replays_once() {
    let dir = unique_dir("h1-retro-overdraft");
    let clock = Arc::new(AtomicI64::new(SEP22_1315));
    let app = setup_app(&dir, Arc::clone(&clock));

    let p_b = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "八月预算".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-08-01".into(),
            end_date: "2026-08-31".into(),
        })
        .unwrap();
    app.commit_plan(&p_b.plan_token, "k-aug", false).unwrap();
    let _ = app.run_maintenance().unwrap();
    let aug = app
        .get_budgets_view()
        .unwrap()
        .budgets
        .into_iter()
        .find(|b| b.summary.name == "八月预算")
        .unwrap();

    // Spend 150.00 against the 100.00 archived budget -> requires overdraft confirmation.
    let exp_req = ExpenseRequest {
        amount_yuan: "150.00".into(),
        accounting_date: "2026-08-18".into(),
        category_id: Some("cat-preset-01".into()),
        budget_ids: vec![aug.summary.id.clone()],
        note: "超支补记".into(),
    };
    let prev = app.preview_expense_retroactive(exp_req.clone()).unwrap();
    assert!(prev.is_feasible);
    let prepared = app
        .prepare_expense_retroactive(RetroactiveExpenseRequest {
            expense: exp_req,
            replacement_selections: vec![],
            expected_revision: Some(prev.revision),
        })
        .unwrap();
    assert!(prepared.requires_confirmation);

    let first = app
        .commit_plan(&prepared.plan_token, "qe-retro-overdraft-key", true)
        .unwrap();
    assert!(!first.idempotent_replay);

    let second = app
        .commit_plan(&prepared.plan_token, "qe-retro-overdraft-key", true)
        .unwrap();
    assert!(second.idempotent_replay);
    assert_eq!(second.revision, first.revision);

    let ledger = app
        .get_ledger_page(None, Some(LedgerFilterRequest::default()), 30, 0)
        .unwrap();
    assert_eq!(ledger.total_count, 1);
    assert_eq!(ledger.items[0].amount_cents, 15_000);
}

#[test]
fn f11_frozen_budget_base_revision_blocks_all_four_paths_across_three_interferences() {
    for scenario in ["extend", "concurrent_amount", "other_expense"] {
        let dir = unique_dir(&format!("f11-{scenario}"));
        let clock = Arc::new(AtomicI64::new(SEP22_1315));
        let app = setup_app(&dir, Arc::clone(&clock));

        let b_prep = app
            .prepare_create_budget(CreateBudgetRequest {
                name: "原预算".into(),
                amount_yuan: "100.00".into(),
                start_date: "2026-09-01".into(),
                end_date: "2026-09-30".into(),
            })
            .unwrap();
        app.commit_plan(&b_prep.plan_token, "f11-b", false).unwrap();
        let orig_budget = app.get_budgets_view().unwrap().budgets[0].summary.clone();

        for (i, date) in ["2026-09-10", "2026-09-20"].iter().enumerate() {
            let e_prep = app
                .prepare_expense(ExpenseRequest {
                    amount_yuan: "10.00".into(),
                    accounting_date: (*date).into(),
                    category_id: Some("cat-preset-01".into()),
                    budget_ids: vec![orig_budget.id.clone()],
                    note: format!("exp-{i}"),
                })
                .unwrap();
            app.commit_plan(&e_prep.plan_token, &format!("f11-e-{i}"), false)
                .unwrap();
        }

        let ledger_before = app
            .get_ledger_page(None, Some(LedgerFilterRequest::default()), 30, 0)
            .unwrap();
        let base_rev = ledger_before.revision;
        let out_of_range_exp_id = ledger_before
            .items
            .iter()
            .find(|t| t.accounting_date.to_iso_string() == "2026-09-20")
            .unwrap()
            .id
            .clone();

        // Trigger concurrent interference.
        let (expected_end, expected_amount) = match scenario {
            "extend" => {
                let ext = app
                    .prepare_extend_budget(ExtendBudgetRequest {
                        budget_id: orig_budget.id.clone(),
                        new_end_date: "2026-10-31".into(),
                        replacement_selections: vec![],
                        expected_revision: Some(base_rev),
                    })
                    .unwrap();
                app.commit_plan(&ext.plan_token, "f11-ext", false).unwrap();
                ("2026-10-31", 10_000)
            }
            "concurrent_amount" => {
                let upd = app
                    .save_update_budget(
                        UpdateBudgetRequest {
                            budget_id: orig_budget.id.clone(),
                            name: "原预算".into(),
                            amount_yuan: "250.00".into(),
                            start_date: "2026-09-01".into(),
                            end_date: "2026-09-30".into(),
                            unlink_out_of_range_expense_ids: vec![],
                            confirm_keep_out_of_range_expenses: false,
                            expected_revision: Some(base_rev),
                        },
                        "f11-amt",
                    )
                    .unwrap();
                assert!(matches!(upd, InteractiveSaveOutcomeDto::Committed { .. }));
                ("2026-09-30", 25_000)
            }
            _ => {
                let oe = app
                    .save_expense(
                        ExpenseRequest {
                            amount_yuan: "5.00".into(),
                            accounting_date: "2026-09-22".into(),
                            category_id: Some("cat-preset-01".into()),
                            budget_ids: vec![orig_budget.id.clone()],
                            note: "other-expense".into(),
                        },
                        "f11-other-exp",
                    )
                    .unwrap();
                assert!(matches!(oe, InteractiveSaveOutcomeDto::Committed { .. }));
                ("2026-09-30", 10_000)
            }
        };

        let preview = app
            .preview_update_budget(PreviewUpdateBudgetRequest {
                budget_id: orig_budget.id.clone(),
                start_date: "2026-09-01".into(),
                end_date: "2026-09-15".into(),
            })
            .unwrap();
        assert!(preview.revision > base_rev);
        let expected_oor = if scenario == "other_expense" { 2 } else { 1 };
        assert_eq!(
            preview.out_of_range_expenses.len(),
            expected_oor,
            "{scenario}"
        );

        // Four paths with frozen base_rev must all be rejected with STALE_PLAN.
        let paths: Vec<(&str, UpdateBudgetRequest)> = vec![
            (
                "esc_rename",
                UpdateBudgetRequest {
                    budget_id: orig_budget.id.clone(),
                    name: "旧表单改名Esc".into(),
                    amount_yuan: "100.00".into(),
                    start_date: "2026-09-01".into(),
                    end_date: "2026-09-30".into(),
                    unlink_out_of_range_expense_ids: vec![],
                    confirm_keep_out_of_range_expenses: false,
                    expected_revision: Some(base_rev),
                },
            ),
            (
                "cancel_rename",
                UpdateBudgetRequest {
                    budget_id: orig_budget.id.clone(),
                    name: "旧表单改名Cancel".into(),
                    amount_yuan: "100.00".into(),
                    start_date: "2026-09-01".into(),
                    end_date: "2026-09-30".into(),
                    unlink_out_of_range_expense_ids: vec![],
                    confirm_keep_out_of_range_expenses: false,
                    expected_revision: Some(base_rev),
                },
            ),
            (
                "keep_all",
                UpdateBudgetRequest {
                    budget_id: orig_budget.id.clone(),
                    name: "原预算".into(),
                    amount_yuan: "100.00".into(),
                    start_date: "2026-09-01".into(),
                    end_date: "2026-09-15".into(),
                    unlink_out_of_range_expense_ids: vec![],
                    confirm_keep_out_of_range_expenses: true,
                    expected_revision: Some(base_rev),
                },
            ),
            (
                "unlink_partial",
                UpdateBudgetRequest {
                    budget_id: orig_budget.id.clone(),
                    name: "原预算".into(),
                    amount_yuan: "100.00".into(),
                    start_date: "2026-09-01".into(),
                    end_date: "2026-09-15".into(),
                    unlink_out_of_range_expense_ids: vec![out_of_range_exp_id],
                    confirm_keep_out_of_range_expenses: false,
                    expected_revision: Some(base_rev),
                },
            ),
        ];
        for (label, req) in paths {
            let err = app
                .save_update_budget(req, &format!("f11-{scenario}-{label}"))
                .unwrap_err();
            assert_eq!(err.code, codes::STALE_PLAN, "{scenario}/{label}");
        }

        let persisted = app.get_budgets_view().unwrap().budgets[0].summary.clone();
        assert_eq!(persisted.name, "原预算", "{scenario}");
        assert_eq!(
            persisted.end_date.to_iso_string(),
            expected_end,
            "{scenario}"
        );
        assert_eq!(persisted.amount_cents, expected_amount, "{scenario}");
    }
}

#[test]
fn x3_frozen_revisions_block_stale_transaction_edit_and_category_mutations() {
    let dir = unique_dir("x3-frozen-rev");
    let clock = Arc::new(AtomicI64::new(SEP22_1315));
    let app = setup_app(&dir, Arc::clone(&clock));

    let e_out = app
        .save_expense(
            ExpenseRequest {
                amount_yuan: "12.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![],
                note: "orig-note".into(),
            },
            "x3-exp",
        )
        .unwrap();
    assert!(matches!(e_out, InteractiveSaveOutcomeDto::Committed { .. }));
    let tx_id = app
        .get_ledger_page(None, Some(LedgerFilterRequest::default()), 30, 0)
        .unwrap()
        .items[0]
        .id
        .clone();
    let base_rev = app.get_categories_view().unwrap().revision;

    // Concurrent mutation in another window advances revision.
    let other_out = app
        .save_expense(
            ExpenseRequest {
                amount_yuan: "1.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![],
                note: "other-win".into(),
            },
            "x3-other",
        )
        .unwrap();
    assert!(matches!(
        other_out,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));

    let tx_err = app
        .prepare_update_transaction(UpdateTransactionRequest {
            transaction_id: tx_id.clone(),
            payload: UpdateTransactionPayloadRequest::Expense {
                amount_yuan: "99.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![],
                note: "stale-edit".into(),
            },
            replacement_selections: vec![],
            expected_revision: Some(base_rev),
        })
        .unwrap_err();
    assert_eq!(tx_err.code, codes::STALE_PLAN);

    let rename_err = app
        .save_rename_category(
            RenameCategoryRequest {
                category_id: "cat-preset-01".into(),
                new_name: "过期改名".into(),
                expected_revision: Some(base_rev),
            },
            "x3-cat-rename",
        )
        .unwrap_err();
    assert_eq!(rename_err.code, codes::STALE_PLAN);

    let del_err = app
        .save_delete_category(
            DeleteCategoryRequest {
                category_id: "cat-preset-01".into(),
                expected_revision: Some(base_rev),
            },
            "x3-cat-del",
        )
        .unwrap_err();
    assert_eq!(del_err.code, codes::STALE_PLAN);

    // Persisted state unchanged.
    let ledger = app
        .get_ledger_page(None, Some(LedgerFilterRequest::default()), 30, 0)
        .unwrap();
    let orig_tx = ledger.items.iter().find(|t| t.id == tx_id).unwrap();
    assert_eq!(orig_tx.amount_cents, 1_200);
    assert_eq!(orig_tx.note, "orig-note");
    let cat = app
        .get_categories_view()
        .unwrap()
        .categories
        .into_iter()
        .find(|c| c.id == "cat-preset-01")
        .unwrap();
    assert_ne!(cat.name, "过期改名");
}
