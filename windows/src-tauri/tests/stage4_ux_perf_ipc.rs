use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use abacus_core::application::view_state::InteractiveSaveOutcomeDto;
use abacus_core::application::ThemeMode;
use abacus_core::codes;
use abacus_data::{
    clear_auto_unlock_dek, DevSecurityPlatform, GenerationStore, SqlCipherDatabase,
    PBKDF2_MIN_ITERATIONS,
};
use abacus_desktop::composition::{
    AppComposition, CompleteOnboardingRequest, CreateBudgetRequest, CreateCategoryRequest,
    DeleteCategoryRequest, ExpenseRequest, IncomeAllocationRequest, IncomeRequest,
    LedgerFilterRequest, RefundRequest, RenameCategoryRequest, RetroactiveExpenseRequest,
    SoftDeleteTransactionRequest, TransferFundsRequest, UpdateBudgetRequest,
};

const SEP22: i64 = 1_790_054_100; // 2026-09-22T13:15:00+08:00

fn unique_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "abacus-stage4-ipc-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn new_app_instance(dir: &Path, clock_val: Arc<AtomicI64>) -> AppComposition {
    let c = Arc::clone(&clock_val);
    AppComposition::new_with_platform(
        dir.to_path_buf(),
        Arc::new(move || c.load(Ordering::Acquire)),
        Box::new(DevSecurityPlatform::new(dir.join(".dev-creds"))),
        PBKDF2_MIN_ITERATIONS,
    )
}

fn setup_app(dir: &Path, clock_val: Arc<AtomicI64>) -> AppComposition {
    let app = new_app_instance(dir, clock_val);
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
fn n6_restore_from_auto_unlock_backup_resets_launch_auth_to_required_and_matches_relaunch() {
    let dir = unique_dir("n6-restore-false");
    let clock = Arc::new(AtomicI64::new(SEP22));
    let app = setup_app(&dir, Arc::clone(&clock));

    // Disable require_authentication_at_launch and verify cold launch auto-unlocks.
    let mut s = app.get_security_settings().unwrap().settings;
    s.require_authentication_at_launch = false;
    let saved = app.update_security_settings(s).unwrap();
    assert!(!saved.settings.require_authentication_at_launch);

    let relaunch_before = new_app_instance(&dir, Arc::clone(&clock));
    assert!(relaunch_before.bootstrap().unwrap().unlocked);

    // Backup while require_authentication_at_launch == false.
    let backup_path = dir.join("launch-false.abacusbackup");
    app.create_manual_backup(backup_path.to_str().unwrap(), None)
        .unwrap();

    // Restore into a fresh directory.
    let dst_dir = unique_dir("n6-restore-false-dst");
    let dst_app = new_app_instance(&dst_dir, Arc::clone(&clock));
    let preview = dst_app
        .preview_backup(backup_path.to_str().unwrap(), "backup-password-123")
        .unwrap();
    let restored = dst_app
        .restore_from_backup_with_options(
            backup_path.to_str().unwrap(),
            "backup-password-123",
            "new-master-password-456",
            false,
            Some(&preview.file_sha256),
            false,
        )
        .unwrap();

    assert!(restored.launch_auth_reset_to_required);
    assert!(
        dst_app
            .get_security_settings()
            .unwrap()
            .settings
            .require_authentication_at_launch
    );

    // Next cold launch matches displayed state: requires unlock.
    let relaunch_after = new_app_instance(&dst_dir, Arc::clone(&clock));
    assert!(!relaunch_after.bootstrap().unwrap().unlocked);

    // User explicitly opts into require_authentication_at_launch = false again -> UI & next launch match.
    let unlocked = relaunch_after
        .unlock_with_password("new-master-password-456")
        .unwrap();
    assert!(unlocked.unlocked);
    let mut s2 = relaunch_after.get_security_settings().unwrap().settings;
    assert!(s2.require_authentication_at_launch);
    s2.require_authentication_at_launch = false;
    let updated = relaunch_after.update_security_settings(s2).unwrap();
    assert!(!updated.settings.require_authentication_at_launch);

    let relaunch_opt_in = new_app_instance(&dst_dir, Arc::clone(&clock));
    assert!(relaunch_opt_in.bootstrap().unwrap().unlocked);
}

#[test]
fn n6_restore_from_required_auth_backup_keeps_required_without_reset_notice() {
    let dir = unique_dir("n6-restore-true");
    let clock = Arc::new(AtomicI64::new(SEP22));
    let app = setup_app(&dir, Arc::clone(&clock));

    assert!(
        app.get_security_settings()
            .unwrap()
            .settings
            .require_authentication_at_launch
    );
    let backup_path = dir.join("launch-true.abacusbackup");
    app.create_manual_backup(backup_path.to_str().unwrap(), None)
        .unwrap();

    let dst_dir = unique_dir("n6-restore-true-dst");
    let dst_app = new_app_instance(&dst_dir, Arc::clone(&clock));
    let preview = dst_app
        .preview_backup(backup_path.to_str().unwrap(), "backup-password-123")
        .unwrap();
    let restored = dst_app
        .restore_from_backup_with_options(
            backup_path.to_str().unwrap(),
            "backup-password-123",
            "new-master-password-456",
            false,
            Some(&preview.file_sha256),
            false,
        )
        .unwrap();

    assert!(!restored.launch_auth_reset_to_required);
    assert!(
        dst_app
            .get_security_settings()
            .unwrap()
            .settings
            .require_authentication_at_launch
    );
    let relaunch = new_app_instance(&dst_dir, Arc::clone(&clock));
    assert!(!relaunch.bootstrap().unwrap().unlocked);
}

#[test]
fn n6_get_security_settings_reports_true_when_auto_unlock_blob_is_absent() {
    let dir = unique_dir("n6-missing-blob");
    let clock = Arc::new(AtomicI64::new(SEP22));
    let app = setup_app(&dir, Arc::clone(&clock));

    let mut s = app.get_security_settings().unwrap().settings;
    s.require_authentication_at_launch = false;
    assert!(
        !app.update_security_settings(s)
            .unwrap()
            .settings
            .require_authentication_at_launch
    );

    // Simulate missing local auto-unlock entry without changing DB preference.
    let gen_store = GenerationStore::new(dir.clone());
    let ptr = gen_store.read_active_pointer().unwrap();
    let platform = DevSecurityPlatform::new(dir.join(".dev-creds"));
    clear_auto_unlock_dek(&platform, &ptr.generation_id).unwrap();

    // Displayed switch must report effective state (true = auth required) matching cold launch.
    assert!(
        app.get_security_settings()
            .unwrap()
            .settings
            .require_authentication_at_launch
    );
    let relaunch = new_app_instance(&dir, Arc::clone(&clock));
    assert!(!relaunch.bootstrap().unwrap().unlocked);
}

#[test]
fn h5_single_step_save_commands_cover_all_flows_replay_conflicts_and_overdraft() {
    let dir = unique_dir("h5-all-save");
    let clock = Arc::new(AtomicI64::new(SEP22));
    let app = setup_app(&dir, Arc::clone(&clock));

    // Helper closure to assert snapshot loads consumed by an operation.
    let loads = |a: &AppComposition| a.snapshot_load_count().unwrap();

    // 1. save_create_category (1 load) + replay (0 loads) + conflict
    let l0 = loads(&app);
    let cat_out = app
        .save_create_category(
            CreateCategoryRequest {
                name: "测试分类".into(),
            },
            "k-cat-1",
        )
        .unwrap();
    assert!(matches!(
        cat_out,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));
    assert_eq!(loads(&app) - l0, 1);

    let l1 = loads(&app);
    let cat_replay = app
        .save_create_category(
            CreateCategoryRequest {
                name: "测试分类".into(),
            },
            "k-cat-1",
        )
        .unwrap();
    assert!(matches!(
        cat_replay,
        InteractiveSaveOutcomeDto::Committed { result } if result.idempotent_replay
    ));
    assert_eq!(loads(&app) - l1, 0);

    let cat_conflict = app
        .save_create_category(
            CreateCategoryRequest {
                name: "不同分类".into(),
            },
            "k-cat-1",
        )
        .unwrap_err();
    assert_eq!(cat_conflict.code, codes::IDEMPOTENCY_CONFLICT);

    let cats = app.get_categories_view().unwrap();
    let custom_cat = cats
        .categories
        .iter()
        .find(|c| c.name == "测试分类")
        .unwrap();

    // 2. save_rename_category (1 load) & stale revision (0 loads)
    let l2 = loads(&app);
    let ren_out = app
        .save_rename_category(
            RenameCategoryRequest {
                category_id: custom_cat.id.clone(),
                new_name: "测试分类2".into(),
                expected_revision: Some(cats.revision),
            },
            "k-cat-ren",
        )
        .unwrap();
    assert!(matches!(
        ren_out,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));
    assert_eq!(loads(&app) - l2, 1);

    let l3 = loads(&app);
    let stale_err = app
        .save_delete_category(
            DeleteCategoryRequest {
                category_id: custom_cat.id.clone(),
                expected_revision: Some(cats.revision),
            },
            "k-cat-del-stale",
        )
        .unwrap_err();
    assert_eq!(stale_err.code, codes::STALE_PLAN);
    assert_eq!(loads(&app) - l3, 0);

    // 3. save_create_budget (1 load) + R19 expired budget immediate settlement
    let l4 = loads(&app);
    let b_out = app
        .save_create_budget(
            CreateBudgetRequest {
                name: "九月预算".into(),
                amount_yuan: "50.00".into(),
                start_date: "2026-09-01".into(),
                end_date: "2026-09-30".into(),
            },
            "k-bdg-sep",
        )
        .unwrap();
    assert!(matches!(b_out, InteractiveSaveOutcomeDto::Committed { .. }));
    assert_eq!(loads(&app) - l4, 1);

    let b_aug_out = app
        .save_create_budget(
            CreateBudgetRequest {
                name: "八月预算".into(),
                amount_yuan: "100.00".into(),
                start_date: "2026-08-01".into(),
                end_date: "2026-08-31".into(),
            },
            "k-bdg-aug",
        )
        .unwrap();
    assert!(matches!(
        b_aug_out,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));
    let budgets = app.get_budgets_view().unwrap();
    let sep_b = budgets
        .budgets
        .iter()
        .find(|b| b.summary.name == "九月预算")
        .unwrap();
    let aug_b = budgets
        .budgets
        .iter()
        .find(|b| b.summary.name == "八月预算")
        .unwrap();
    assert_eq!(aug_b.summary.status.as_str(), "archived");

    // 4. save_update_budget (1 load)
    let l5 = loads(&app);
    let upd_out = app
        .save_update_budget(
            UpdateBudgetRequest {
                budget_id: sep_b.summary.id.clone(),
                name: "九月预算改".into(),
                amount_yuan: "50.00".into(),
                start_date: "2026-09-01".into(),
                end_date: "2026-09-30".into(),
                unlink_out_of_range_expense_ids: vec![],
                confirm_keep_out_of_range_expenses: false,
                expected_revision: Some(budgets.revision),
            },
            "k-bdg-upd",
        )
        .unwrap();
    assert!(matches!(
        upd_out,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));
    assert_eq!(loads(&app) - l5, 1);

    // 5. save_income (1 load)
    let l6 = loads(&app);
    let inc_out = app
        .save_income(
            IncomeRequest {
                amount_yuan: "80.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some(custom_cat.id.clone()),
                allocations: vec![IncomeAllocationRequest {
                    target_pool_id: budgets.unallocated_pool_id.clone(),
                    amount_yuan: "80.00".into(),
                }],
                note: "收入".into(),
            },
            "k-inc-1",
        )
        .unwrap();
    assert!(matches!(
        inc_out,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));
    assert_eq!(loads(&app) - l6, 1);

    // 6. save_transfer_funds (1 load)
    let l7 = loads(&app);
    let tr_out = app
        .save_transfer_funds(
            TransferFundsRequest {
                from_pool_id: budgets.unallocated_pool_id.clone(),
                to_pool_id: budgets.savings_pool_id.clone(),
                amount_yuan: "20.00".into(),
            },
            "k-tr-1",
        )
        .unwrap();
    assert!(matches!(
        tr_out,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));
    assert_eq!(loads(&app) - l7, 1);

    // 7. save_expense normal (1 load) + replay (0 loads)
    let l8 = loads(&app);
    let exp_out = app
        .save_expense(
            ExpenseRequest {
                amount_yuan: "10.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some(custom_cat.id.clone()),
                budget_ids: vec![sep_b.summary.id.clone()],
                note: "普通支出".into(),
            },
            "k-exp-1",
        )
        .unwrap();
    assert!(matches!(
        exp_out,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));
    assert_eq!(loads(&app) - l8, 1);

    let l9 = loads(&app);
    let exp_replay = app
        .save_expense(
            ExpenseRequest {
                amount_yuan: "10.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some(custom_cat.id.clone()),
                budget_ids: vec![sep_b.summary.id.clone()],
                note: "普通支出".into(),
            },
            "k-exp-1",
        )
        .unwrap();
    assert!(matches!(
        exp_replay,
        InteractiveSaveOutcomeDto::Committed { result } if result.idempotent_replay
    ));
    assert_eq!(loads(&app) - l9, 0);

    // 8. save_refund (1 load)
    let ledger = app
        .get_ledger_page(None, Some(LedgerFilterRequest::default()), 30, 0)
        .unwrap();
    let exp_id = ledger
        .items
        .iter()
        .find(|t| t.note == "普通支出")
        .unwrap()
        .id
        .clone();
    let l10 = loads(&app);
    let ref_out = app
        .save_refund(
            RefundRequest {
                original_expense_id: exp_id,
                amount_yuan: "2.50".into(),
                accounting_date: "2026-09-22".into(),
                note: "退款".into(),
            },
            "k-ref-1",
        )
        .unwrap();
    assert!(matches!(
        ref_out,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));
    assert_eq!(loads(&app) - l10, 1);

    // 9. save_expense overdraft returns NeedsConfirmation (1 load, zero writes), then commit_plan(confirmed=true)
    let rev_before_ov = app
        .get_ledger_page(None, Some(LedgerFilterRequest::default()), 10, 0)
        .unwrap()
        .revision;
    let l11 = loads(&app);
    let ov_out = app
        .save_expense(
            ExpenseRequest {
                amount_yuan: "200.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some(custom_cat.id.clone()),
                budget_ids: vec![sep_b.summary.id.clone()],
                note: "超支支出".into(),
            },
            "k-exp-ov",
        )
        .unwrap();
    assert_eq!(loads(&app) - l11, 1);
    let prepared = match ov_out {
        InteractiveSaveOutcomeDto::NeedsConfirmation { prepared } => prepared,
        InteractiveSaveOutcomeDto::Committed { .. } => panic!("expected NeedsConfirmation"),
    };
    assert_eq!(
        app.get_ledger_page(None, Some(LedgerFilterRequest::default()), 10, 0)
            .unwrap()
            .revision,
        rev_before_ov
    );
    let committed = app
        .commit_plan(&prepared.plan_token, "k-exp-ov", true)
        .unwrap();
    assert!(!committed.idempotent_replay);

    // 10. save_expense_retroactive (1 load) + replay (0 loads)
    let retro_req = ExpenseRequest {
        amount_yuan: "9.99".into(),
        accounting_date: "2026-08-18".into(),
        category_id: Some(custom_cat.id.clone()),
        budget_ids: vec![aug_b.summary.id.clone()],
        note: "补记".into(),
    };
    let prev = app.preview_expense_retroactive(retro_req.clone()).unwrap();
    let l12 = loads(&app);
    let retro_out = app
        .save_expense_retroactive(
            RetroactiveExpenseRequest {
                expense: retro_req.clone(),
                replacement_selections: vec![],
                expected_revision: Some(prev.revision),
            },
            "k-retro-1",
        )
        .unwrap();
    assert!(matches!(
        retro_out,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));
    assert_eq!(loads(&app) - l12, 1);

    let l13 = loads(&app);
    let retro_replay = app
        .save_expense_retroactive(
            RetroactiveExpenseRequest {
                expense: retro_req,
                replacement_selections: vec![],
                expected_revision: Some(prev.revision),
            },
            "k-retro-1",
        )
        .unwrap();
    assert!(matches!(
        retro_replay,
        InteractiveSaveOutcomeDto::Committed { result } if result.idempotent_replay
    ));
    assert_eq!(loads(&app) - l13, 0);

    // 11. save_delete_category (1 load)
    let cats_after = app.get_categories_view().unwrap();
    let l14 = loads(&app);
    let del_out = app
        .save_delete_category(
            DeleteCategoryRequest {
                category_id: custom_cat.id.clone(),
                expected_revision: Some(cats_after.revision),
            },
            "k-cat-del",
        )
        .unwrap();
    assert!(matches!(
        del_out,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));
    assert_eq!(loads(&app) - l14, 1);

    // 12. Two-step prepare_expense + commit_plan still works and uses 2 loads.
    let l15 = loads(&app);
    let p_two = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "1.00".into(),
            accounting_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "两步对照".into(),
        })
        .unwrap();
    app.commit_plan(&p_two.plan_token, "k-exp-two", false)
        .unwrap();
    assert_eq!(loads(&app) - l15, 2);

    // Benchmark sanity through real AppComposition path.
    let t_single = Instant::now();
    let l_bench1 = loads(&app);
    app.save_income(
        IncomeRequest {
            amount_yuan: "1.00".into(),
            accounting_date: "2026-09-22".into(),
            category_id: None,
            allocations: vec![IncomeAllocationRequest {
                target_pool_id: budgets.unallocated_pool_id.clone(),
                amount_yuan: "1.00".into(),
            }],
            note: "bench-single".into(),
        },
        "k-bench-single",
    )
    .unwrap();
    let single_us = t_single.elapsed().as_micros();
    assert_eq!(loads(&app) - l_bench1, 1);

    let t_two = Instant::now();
    let l_bench2 = loads(&app);
    let p_b = app
        .prepare_income(IncomeRequest {
            amount_yuan: "1.00".into(),
            accounting_date: "2026-09-22".into(),
            category_id: None,
            allocations: vec![IncomeAllocationRequest {
                target_pool_id: budgets.unallocated_pool_id,
                amount_yuan: "1.00".into(),
            }],
            note: "bench-two".into(),
        })
        .unwrap();
    app.commit_plan(&p_b.plan_token, "k-bench-two", false)
        .unwrap();
    let two_us = t_two.elapsed().as_micros();
    assert_eq!(loads(&app) - l_bench2, 2);
    let _ = (single_us, two_us);
}

#[test]
fn n5_quick_entry_meta_reflects_new_expense_full_refund_and_delete() {
    let dir = unique_dir("n5-meta-sync");
    let clock = Arc::new(AtomicI64::new(SEP22));
    let app = setup_app(&dir, Arc::clone(&clock));

    let meta0 = app.get_quick_entry_meta(None).unwrap();
    assert!(meta0.refundable_expenses.is_empty());

    // Add first expense -> immediately visible in quick entry metadata.
    app.save_expense(
        ExpenseRequest {
            amount_yuan: "12.34".into(),
            accounting_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "主窗支出1".into(),
        },
        "k-n5-e1",
    )
    .unwrap();
    let meta1 = app.get_quick_entry_meta(None).unwrap();
    assert_eq!(meta1.refundable_expenses.len(), 1);
    let e1_id = meta1.refundable_expenses[0].id.clone();

    // Fully refund e1 -> excluded even when explicitly passed as selected_expense_id.
    app.save_refund(
        RefundRequest {
            original_expense_id: e1_id.clone(),
            amount_yuan: "12.34".into(),
            accounting_date: "2026-09-22".into(),
            note: "全额退款".into(),
        },
        "k-n5-r1",
    )
    .unwrap();
    let meta2 = app.get_quick_entry_meta(Some(e1_id)).unwrap();
    assert!(meta2.refundable_expenses.is_empty());

    // Add second expense then soft-delete -> excluded even when passed as selected_expense_id.
    app.save_expense(
        ExpenseRequest {
            amount_yuan: "5.00".into(),
            accounting_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "主窗支出2".into(),
        },
        "k-n5-e2",
    )
    .unwrap();
    let meta3 = app.get_quick_entry_meta(None).unwrap();
    assert_eq!(meta3.refundable_expenses.len(), 1);
    let e2_id = meta3.refundable_expenses[0].id.clone();

    let p_del = app
        .prepare_soft_delete_transaction(SoftDeleteTransactionRequest {
            transaction_id: e2_id.clone(),
            replacement_selections: vec![],
            expected_revision: Some(meta3.revision),
        })
        .unwrap();
    app.commit_plan(&p_del.plan_token, "k-n5-del-e2", false)
        .unwrap();
    let meta4 = app.get_quick_entry_meta(Some(e2_id)).unwrap();
    assert!(meta4.refundable_expenses.is_empty());
}

#[test]
fn h5_10k_lots_real_entry_single_vs_two_step_snapshot_and_latency() {
    let dir = unique_dir("h5-10k-lots");
    let clock = Arc::new(AtomicI64::new(SEP22));
    {
        let app = setup_app(&dir, Arc::clone(&clock));
        app.lock_session().unwrap();
    }

    // Seed 10,000 fund lots directly into the active encrypted generation DB before reopening.
    let gen_store = GenerationStore::new(dir.clone());
    let (ptr, env) = gen_store.read_active_envelope().unwrap();
    let dek = env.unwrap_with_password("master-password-123").unwrap();
    let db_path = gen_store
        .generation_dir(&ptr.generation_id)
        .join(abacus_data::DB_FILE_NAME);
    {
        let mut seed_db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
        let tx = seed_db.begin_immediate().unwrap();
        tx.execute(
            "INSERT INTO operations (id, idempotency_key, command_kind, command_fingerprint, summary, result_revision, created_at) \
             VALUES ('op-seed', 'k-seed', 'record_income', 'fp-seed', 'seed', 1, ?1)",
            [SEP22],
        )
        .unwrap();
        let mut post_stmt = tx
            .prepare_cached(
                "INSERT INTO postings (id, operation_id, pool_id, delta_cents, transaction_id, created_at) \
                 VALUES (?1, 'op-seed', 'pool-unallocated', 100, NULL, ?2)",
            )
            .unwrap();
        let mut lot_stmt = tx
            .prepare_cached(
                "INSERT INTO fund_lots (id, pool_id, origin_operation_id, parent_lot_id, initial_amount_cents, created_order, created_at) \
                 VALUES (?1, 'pool-unallocated', 'op-seed', NULL, 100, ?2, ?3)",
            )
            .unwrap();
        let mut mv_stmt = tx
            .prepare_cached(
                "INSERT INTO lot_movements (id, operation_id, pool_id, lot_id, kind, amount_cents, source_movement_id, created_at) \
                 VALUES (?1, 'op-seed', 'pool-unallocated', ?2, 'issue', 100, NULL, ?3)",
            )
            .unwrap();
        for i in 1..=10_000_i64 {
            let post_id = format!("post-seed-{i}");
            let lot_id = format!("lot-seed-{i}");
            let mv_id = format!("mv-seed-{i}");
            let i_str = i.to_string();
            let now_str = SEP22.to_string();
            post_stmt
                .execute([post_id.as_str(), now_str.as_str()])
                .unwrap();
            lot_stmt
                .execute([lot_id.as_str(), i_str.as_str(), now_str.as_str()])
                .unwrap();
            mv_stmt
                .execute([mv_id.as_str(), lot_id.as_str(), now_str.as_str()])
                .unwrap();
        }
        tx.execute(
            "UPDATE ledger_meta SET revision = 1, updated_at = ?1 WHERE id = 1",
            [SEP22],
        )
        .unwrap();
        drop(post_stmt);
        drop(lot_stmt);
        drop(mv_stmt);
        tx.commit().unwrap();
    }

    let app = new_app_instance(&dir, Arc::clone(&clock));
    assert!(
        app.unlock_with_password("master-password-123")
            .unwrap()
            .unlocked
    );
    let funds_before = app.get_funds_view().unwrap();
    let unalloc_id = funds_before.unallocated_pool_id;
    let initial_balance = funds_before.unallocated_balance_cents;

    let mut single_times_us = Vec::with_capacity(5);
    let mut two_step_times_us = Vec::with_capacity(5);
    for i in 0..5_u32 {
        let req_single = IncomeRequest {
            amount_yuan: "1.00".into(),
            accounting_date: "2026-09-22".into(),
            category_id: None,
            allocations: vec![IncomeAllocationRequest {
                target_pool_id: unalloc_id.clone(),
                amount_yuan: "1.00".into(),
            }],
            note: format!("single-{i}"),
        };
        let l0 = app.snapshot_load_count().unwrap();
        let t0 = Instant::now();
        let out = app
            .save_income(req_single, &format!("k-10k-single-{i}"))
            .unwrap();
        single_times_us.push(t0.elapsed().as_micros());
        assert!(matches!(out, InteractiveSaveOutcomeDto::Committed { .. }));
        assert_eq!(app.snapshot_load_count().unwrap() - l0, 1);

        let req_two = IncomeRequest {
            amount_yuan: "1.00".into(),
            accounting_date: "2026-09-22".into(),
            category_id: None,
            allocations: vec![IncomeAllocationRequest {
                target_pool_id: unalloc_id.clone(),
                amount_yuan: "1.00".into(),
            }],
            note: format!("two-{i}"),
        };
        let l1 = app.snapshot_load_count().unwrap();
        let t1 = Instant::now();
        let prepared = app.prepare_income(req_two).unwrap();
        app.commit_plan(&prepared.plan_token, &format!("k-10k-two-{i}"), false)
            .unwrap();
        two_step_times_us.push(t1.elapsed().as_micros());
        assert_eq!(app.snapshot_load_count().unwrap() - l1, 2);
    }

    single_times_us.sort_unstable();
    two_step_times_us.sort_unstable();
    let single_median_us = single_times_us[2];
    let two_median_us = two_step_times_us[2];
    println!(
        "H5 10k-lots (debug): single_step_us={single_times_us:?} (median={single_median_us} us), two_step_us={two_step_times_us:?} (median={two_median_us} us)"
    );

    let funds_after = app.get_funds_view().unwrap();
    assert_eq!(funds_after.revision, funds_before.revision + 10);
    assert_eq!(
        funds_after.unallocated_balance_cents,
        initial_balance + 1_000
    );
}
