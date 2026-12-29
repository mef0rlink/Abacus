use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::view_state::InteractiveSaveOutcomeDto;
use abacus_core::application::ThemeMode;
use abacus_core::codes;
use abacus_data::{DevSecurityPlatform, GenerationStore, SqlCipherDatabase, PBKDF2_MIN_ITERATIONS};
use abacus_desktop::composition::{
    AppComposition, CompleteOnboardingRequest, CreateBudgetRequest, ExpenseRequest,
    IncomeAllocationRequest, IncomeRequest, LedgerFilterRequest, PoolReplacementsRequest,
    ReplacementSelectionRequest, RetroactiveExpenseRequest, SoftDeleteBudgetRequest,
    TransferFundsRequest,
};

const SEP22: i64 = 1_790_054_100; // 2026-09-22T13:15:00+08:00

fn unique_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "abacus-stage5-h6-ipc-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn new_app(dir: &Path, clock_val: Arc<AtomicI64>) -> AppComposition {
    let c = Arc::clone(&clock_val);
    AppComposition::new_with_platform(
        dir.to_path_buf(),
        Arc::new(move || c.load(Ordering::Acquire)),
        Box::new(DevSecurityPlatform::new(dir.join(".dev-creds"))),
        PBKDF2_MIN_ITERATIONS,
    )
}

#[test]
fn h6_ipc_bounded_options_search_pagination_and_selected_hydration() {
    let dir = unique_dir("options");
    let clock = Arc::new(AtomicI64::new(SEP22));
    {
        let app = new_app(&dir, Arc::clone(&clock));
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
        app.lock_session().unwrap();
    }

    // Seed 500 categories & 500 budgets directly into the encrypted DB.
    let gen_store = GenerationStore::new(dir.clone());
    let (ptr, env) = gen_store.read_active_envelope().unwrap();
    let dek = env.unwrap_with_password("master-password-123").unwrap();
    let db_path = gen_store
        .generation_dir(&ptr.generation_id)
        .join(abacus_data::DB_FILE_NAME);
    {
        let mut db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
        let tx = db.begin_immediate().unwrap();
        let now_s = SEP22.to_string();
        for i in 0..500_i64 {
            let cid = format!("cat-ipc-{i:04}");
            let cname = format!("IPC分类{i:04}");
            let sort_s = (i + 100).to_string();
            tx.execute(
                "INSERT INTO categories (id, name, is_preset, sort_order, created_at, deleted_at) \
                 VALUES (?1, ?2, 0, ?3, ?4, NULL)",
                [
                    cid.as_str(),
                    cname.as_str(),
                    sort_s.as_str(),
                    now_s.as_str(),
                ],
            )
            .unwrap();
            let bid = format!("bdg-ipc-{i:04}");
            let pid = format!("pool-ipc-{i:04}");
            let bname = format!("IPC预算{i:04}");
            tx.execute(
                "INSERT INTO budgets (id, pool_id, name, amount_cents, start_date, end_date, status, lifecycle_generation, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, 10000, '2026-09-01', '2026-09-30', 'active', 1, ?4, ?4)",
                [bid.as_str(), pid.as_str(), bname.as_str(), now_s.as_str()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO pools (id, kind, budget_id) VALUES (?1, 'budget', ?2)",
                [pid.as_str(), bid.as_str()],
            )
            .unwrap();
        }
        tx.execute(
            "UPDATE categories SET deleted_at = ?1 WHERE id = 'cat-ipc-0498'",
            [SEP22],
        )
        .unwrap();
        tx.commit().unwrap();
    }

    let app = new_app(&dir, Arc::clone(&clock));
    assert!(
        app.unlock_with_password("master-password-123")
            .unwrap()
            .unlocked
    );

    let meta = app
        .get_quick_entry_meta_with_selected(
            None,
            Some("cat-ipc-0499".into()),
            vec!["bdg-ipc-0499".into()],
            vec!["pool-ipc-0497".into()],
        )
        .unwrap();
    assert!(meta.categories.len() <= 51);
    assert!(meta.budgets.len() <= 52);
    assert_eq!(meta.categories_total_count, 509);
    assert_eq!(meta.budgets_total_count, 500);
    assert!(meta.categories_has_more);
    assert!(meta.budgets_has_more);
    assert!(meta.categories.iter().any(|c| c.id == "cat-ipc-0499"));
    assert!(meta.budgets.iter().any(|b| b.id == "bdg-ipc-0499"));
    assert!(meta.budgets.iter().any(|b| b.id == "bdg-ipc-0497"));

    // Deleted category is NOT hydrated (preserves N5 invalid-selection detection).
    let meta_deleted = app
        .get_quick_entry_meta_with_selected(None, Some("cat-ipc-0498".into()), vec![], vec![])
        .unwrap();
    assert!(!meta_deleted
        .categories
        .iter()
        .any(|c| c.id == "cat-ipc-0498"));

    let cat_search = app
        .get_category_options(Some("049".into()), Some(20), Some(0), None)
        .unwrap();
    // Matches 0049 + 0490..0499 excluding deleted 0498 = 10 items.
    assert_eq!(cat_search.total_count, 10);
    assert!(!cat_search.has_more);

    let bdg_search = app
        .get_budget_options(
            Some("049".into()),
            Some(true),
            Some(5),
            Some(5),
            Some(vec!["bdg-ipc-0001".into()]),
            None,
        )
        .unwrap();
    // Matches 0049 + 0490..0499 = 11 items.
    assert_eq!(bdg_search.total_count, 11);
    assert_eq!(bdg_search.offset, 5);
    assert_eq!(bdg_search.items.len(), 5);
    assert!(bdg_search.has_more);
    assert_eq!(bdg_search.selected_items[0].id, "bdg-ipc-0001");

    let rec = app.get_recurring_view(Some(30), Some(0)).unwrap();
    assert!(rec.categories.len() <= 50);
    assert!(rec.budgets.len() <= 50);
    assert_eq!(rec.categories_total_count, 509);
    assert_eq!(rec.budgets_total_count, 500);
}

#[test]
fn f05_ipc_205_selected_budgets_refresh_persist_and_detect_real_deletion() {
    let dir = unique_dir("f05-205");
    let clock = Arc::new(AtomicI64::new(SEP22));
    {
        let app = new_app(&dir, Arc::clone(&clock));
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
        app.lock_session().unwrap();
    }

    let gen_store = GenerationStore::new(dir.clone());
    let (ptr, env) = gen_store.read_active_envelope().unwrap();
    let dek = env.unwrap_with_password("master-password-123").unwrap();
    let db_path = gen_store
        .generation_dir(&ptr.generation_id)
        .join(abacus_data::DB_FILE_NAME);
    {
        let mut db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
        let tx = db.begin_immediate().unwrap();
        let now_s = SEP22.to_string();
        for i in 0..205_i64 {
            let bid = format!("bdg-f05-{i:03}");
            let pid = format!("pool-f05-{i:03}");
            let bname = format!("F05预算{i:03}");
            tx.execute(
                "INSERT INTO budgets (id, pool_id, name, amount_cents, start_date, end_date, status, lifecycle_generation, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, 10000, '2026-09-01', '2026-09-30', 'active', 1, ?4, ?4)",
                [bid.as_str(), pid.as_str(), bname.as_str(), now_s.as_str()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO pools (id, kind, budget_id) VALUES (?1, 'budget', ?2)",
                [pid.as_str(), bid.as_str()],
            )
            .unwrap();
            let post_id = format!("post-seed-{i:03}");
            let op_id = format!("op-seed-{i:03}");
            let lot_id = format!("lot-seed-{i:03}");
            let mov_id = format!("mov-seed-{i:03}");
            let order_s = (i + 1).to_string();
            tx.execute(
                "INSERT INTO operations (id, idempotency_key, command_kind, command_fingerprint, summary, result_revision, created_at) \
                 VALUES (?1, ?2, 'seed_budget', 'seed', 'seed', 1, ?3)",
                [op_id.as_str(), post_id.as_str(), now_s.as_str()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO postings (id, operation_id, pool_id, delta_cents, transaction_id, created_at) \
                 VALUES (?1, ?2, ?3, 10000, NULL, ?4)",
                [post_id.as_str(), op_id.as_str(), pid.as_str(), now_s.as_str()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO fund_lots (id, pool_id, origin_operation_id, parent_lot_id, initial_amount_cents, created_order, created_at) \
                 VALUES (?1, ?2, ?3, NULL, 10000, ?4, ?5)",
                [
                    lot_id.as_str(),
                    pid.as_str(),
                    op_id.as_str(),
                    order_s.as_str(),
                    now_s.as_str(),
                ],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO lot_movements (id, operation_id, pool_id, lot_id, kind, amount_cents, source_movement_id, created_at) \
                 VALUES (?1, ?2, ?3, ?4, 'issue', 10000, NULL, ?5)",
                [
                    mov_id.as_str(),
                    op_id.as_str(),
                    pid.as_str(),
                    lot_id.as_str(),
                    now_s.as_str(),
                ],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }

    let app = new_app(&dir, Arc::clone(&clock));
    assert!(
        app.unlock_with_password("master-password-123")
            .unwrap()
            .unlocked
    );

    let all_205: Vec<String> = (0..205).map(|i| format!("bdg-f05-{i:03}")).collect();

    // Simulate another window recording an expense while all 205 are selected.
    let other_out = app
        .save_expense(
            ExpenseRequest {
                amount_yuan: "1.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![],
                note: "other-win".into(),
            },
            "f05-other-win",
        )
        .unwrap();
    assert!(matches!(
        other_out,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));

    let refreshed = app
        .get_quick_entry_meta_with_selected(None, None, all_205.clone(), vec![])
        .unwrap();
    assert!(!refreshed.selected_ids_truncated);
    assert!(refreshed.missing_selected_budget_ids.is_empty());
    assert_eq!(refreshed.budgets.len(), 205);

    let save_out = app
        .save_expense(
            ExpenseRequest {
                amount_yuan: "5.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: all_205.clone(),
                note: "205-budgets".into(),
            },
            "f05-save-205",
        )
        .unwrap();
    assert!(matches!(
        save_out,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));

    // Re-read persisted DB and confirm exactly 205 expense_budget_links and accurate balances.
    let db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
    let link_count: i64 = db
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM expense_budget_links l \
             JOIN transactions t ON t.id = l.expense_id \
             WHERE t.note = '205-budgets'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(link_count, 205);

    let refreshed_after_save = app
        .get_quick_entry_meta_with_selected(None, None, all_205.clone(), vec![])
        .unwrap();
    assert_eq!(refreshed_after_save.budgets.len(), 205);
    for b in &refreshed_after_save.budgets {
        assert_eq!(b.balance_cents, 9_500);
    }

    // Delete 1 budget and confirm only that 1 ID is reported missing while 204 remain.
    let del_prev = app.preview_soft_delete_budget("bdg-f05-204").unwrap();
    let funds = app.get_funds_view().unwrap();
    let del_prep = app
        .prepare_soft_delete_budget(SoftDeleteBudgetRequest {
            budget_id: "bdg-f05-204".into(),
            expected_revision: Some(del_prev.revision),
            evacuate_to_pool_id: Some(funds.unallocated_pool_id),
        })
        .unwrap();
    app.commit_plan(&del_prep.plan_token, "f05-del-204", false)
        .unwrap();

    let after_del = app
        .get_quick_entry_meta_with_selected(None, None, all_205, vec![])
        .unwrap();
    assert_eq!(after_del.missing_selected_budget_ids, vec!["bdg-f05-204"]);
    assert_eq!(after_del.budgets.len(), 204);
}

#[test]
fn f06_ipc_off_page_archived_budget_retroactive_clawback_and_h1_retry() {
    let dir = unique_dir("f06-off-page-arch");
    let clock = Arc::new(AtomicI64::new(SEP22));
    let app = new_app(&dir, Arc::clone(&clock));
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

    // Create 55 active budgets so the August archived budget is pushed off page 1 (limit 50).
    for i in 0..55_usize {
        let out = app
            .save_create_budget(
                CreateBudgetRequest {
                    name: format!("活跃预算{i:02}"),
                    amount_yuan: "1.00".into(),
                    start_date: "2026-09-01".into(),
                    end_date: "2026-09-30".into(),
                },
                &format!("f06-act-{i:02}"),
            )
            .unwrap();
        assert!(matches!(out, InteractiveSaveOutcomeDto::Committed { .. }));
    }

    // Create archived OLD-AUG (100.00 settled & consumed, plus 50.00 unrelated savings income).
    let aug_out = app
        .save_create_budget(
            CreateBudgetRequest {
                name: "OLD-AUG".into(),
                amount_yuan: "100.00".into(),
                start_date: "2026-08-01".into(),
                end_date: "2026-08-31".into(),
            },
            "f06-old-aug",
        )
        .unwrap();
    assert!(matches!(
        aug_out,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));
    let _ = app.run_maintenance().unwrap();
    let old_aug = app
        .get_budget_options(
            Some("OLD-AUG".into()),
            Some(true),
            Some(20),
            Some(0),
            None,
            None,
        )
        .unwrap()
        .items
        .into_iter()
        .next()
        .expect("OLD-AUG searchable");
    assert_eq!(old_aug.status.as_str(), "archived");

    let page1 = app.get_quick_entry_meta(None).unwrap();
    assert!(!page1.budgets.iter().any(|b| b.id == old_aug.id));

    let sep0 = app
        .get_budget_options(
            Some("活跃预算00".into()),
            Some(true),
            Some(5),
            Some(0),
            None,
            None,
        )
        .unwrap()
        .items
        .into_iter()
        .next()
        .unwrap();
    let funds = app.get_funds_view().unwrap();
    let tr = app
        .prepare_transfer_funds(TransferFundsRequest {
            from_pool_id: funds.savings_pool_id.clone(),
            to_pool_id: sep0.pool_id,
            amount_yuan: "100.00".into(),
        })
        .unwrap();
    app.commit_plan(&tr.plan_token, "f06-tr-consume", false)
        .unwrap();
    let consume = app
        .save_expense(
            ExpenseRequest {
                amount_yuan: "101.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![sep0.id],
                note: "consume-carried".into(),
            },
            "f06-consume",
        )
        .unwrap();
    assert!(matches!(
        consume,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));
    let repl_inc = app
        .save_income(
            IncomeRequest {
                amount_yuan: "50.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: None,
                allocations: vec![IncomeAllocationRequest {
                    target_pool_id: funds.savings_pool_id.clone(),
                    amount_yuan: "50.00".into(),
                }],
                note: "repl-savings".into(),
            },
            "f06-repl-inc",
        )
        .unwrap();
    assert!(matches!(
        repl_inc,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));

    let exp_req = ExpenseRequest {
        amount_yuan: "9.99".into(),
        accounting_date: "2026-08-18".into(),
        category_id: Some("cat-preset-01".into()),
        budget_ids: vec![old_aug.id.clone()],
        note: "f06-retro-999".into(),
    };

    // Direct save_expense rejects with REPLACEMENT_SELECTION_REQUIRED and leaves 0 persisted rows.
    let direct_err = app.save_expense(exp_req.clone(), "f06-direct").unwrap_err();
    assert_eq!(direct_err.code, codes::REPLACEMENT_SELECTION_REQUIRED);
    let ledger_before = app
        .get_ledger_page(None, Some(LedgerFilterRequest::default()), 30, 0)
        .unwrap();
    assert_eq!(ledger_before.total_count, 2); // consume-carried + repl-savings

    // Fallback to preview_expense_retroactive -> pick 9.99 replacement lot -> save twice (H1 retry).
    let prev = app.preview_expense_retroactive(exp_req.clone()).unwrap();
    assert!(prev.is_feasible);
    assert!(prev.requires_replacement_selection);
    let rp = &prev.recovery_previews[0];
    let lot_id = rp
        .replacement_candidates
        .iter()
        .find(|c| c.available_amount_cents >= 999)
        .expect("replacement lot with >= 9.99 available")
        .lot_id
        .clone();
    let retro_req = RetroactiveExpenseRequest {
        expense: exp_req,
        replacement_selections: vec![PoolReplacementsRequest {
            pool_id: rp.target_pool_id.clone(),
            selections: vec![ReplacementSelectionRequest {
                lot_id,
                amount_yuan: "9.99".into(),
            }],
        }],
        expected_revision: Some(prev.revision),
    };

    let c1 = app
        .save_expense_retroactive(retro_req.clone(), "f06-retro-idem")
        .unwrap();
    let c2 = app
        .save_expense_retroactive(retro_req, "f06-retro-idem")
        .unwrap();
    match (c1, c2) {
        (
            InteractiveSaveOutcomeDto::Committed { result: r1 },
            InteractiveSaveOutcomeDto::Committed { result: r2 },
        ) => {
            assert!(!r1.idempotent_replay);
            assert!(r2.idempotent_replay);
            assert_eq!(r1.revision, r2.revision);
        }
        other => panic!("expected committed + replay, got {other:?}"),
    }

    // Re-read persisted state.
    let ledger_after = app
        .get_ledger_page(None, Some(LedgerFilterRequest::default()), 30, 0)
        .unwrap();
    assert_eq!(ledger_after.total_count, 3);
    let retro_tx = ledger_after
        .items
        .iter()
        .find(|t| t.note == "f06-retro-999")
        .unwrap();
    assert_eq!(retro_tx.amount_cents, 999);
    let funds_after = app.get_funds_view().unwrap();
    assert_eq!(funds_after.savings_balance_cents, 4_001);
    let old_aug_after = app
        .get_budget_options(
            Some("OLD-AUG".into()),
            Some(true),
            Some(5),
            Some(0),
            None,
            None,
        )
        .unwrap()
        .items
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(old_aug_after.spent_cents, 999);
    assert_eq!(old_aug_after.balance_cents, 0);
}

#[test]
fn f07_ipc_61_budgets_search_not_found_clear_and_cross_page_income_create_edit() {
    let dir = unique_dir("f07-61-income");
    let clock = Arc::new(AtomicI64::new(SEP22));
    let app = new_app(&dir, Arc::clone(&clock));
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

    for i in 0..61_usize {
        let out = app
            .save_create_budget(
                CreateBudgetRequest {
                    name: format!("B{i:03}"),
                    amount_yuan: "10.00".into(),
                    start_date: "2026-09-01".into(),
                    end_date: "2026-09-30".into(),
                },
                &format!("f07-create-{i:03}"),
            )
            .unwrap();
        assert!(matches!(out, InteractiveSaveOutcomeDto::Committed { .. }));
    }

    // Initial page 1: 50 items out of 61.
    let p1 = app
        .get_budget_options(None, Some(false), Some(50), Some(0), None, None)
        .unwrap();
    assert_eq!(p1.total_count, 61);
    assert_eq!(p1.items.len(), 50);
    assert!(p1.has_more);

    // Search B014 -> 1 match; search zzz-not-found -> 0 matches; clear -> 50 matches.
    let hit_14 = app
        .get_budget_options(
            Some("B014".into()),
            Some(false),
            Some(50),
            Some(0),
            None,
            None,
        )
        .unwrap();
    assert_eq!(hit_14.items.len(), 1);
    assert_eq!(hit_14.items[0].name, "B014");

    let miss = app
        .get_budget_options(
            Some("zzz-not-found".into()),
            Some(false),
            Some(50),
            Some(0),
            None,
            Some(vec![hit_14.items[0].pool_id.clone()]),
        )
        .unwrap();
    assert_eq!(miss.total_count, 0);
    assert!(miss.items.is_empty());
    assert_eq!(miss.selected_items.len(), 1);
    assert_eq!(miss.selected_items[0].name, "B014");

    let hit_60 = app
        .get_budget_options(
            Some("B060".into()),
            Some(false),
            Some(50),
            Some(0),
            None,
            None,
        )
        .unwrap();
    assert_eq!(hit_60.items.len(), 1);
    assert_eq!(hit_60.items[0].name, "B060");

    let cleared = app
        .get_budget_options(None, Some(false), Some(50), Some(0), None, None)
        .unwrap();
    assert_eq!(cleared.items.len(), 50);

    // Save multi-row cross-page income split (B014 + B060).
    let save_inc = app
        .save_income(
            IncomeRequest {
                amount_yuan: "30.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some("cat-preset-01".into()),
                allocations: vec![
                    IncomeAllocationRequest {
                        target_pool_id: hit_14.items[0].pool_id.clone(),
                        amount_yuan: "12.00".into(),
                    },
                    IncomeAllocationRequest {
                        target_pool_id: hit_60.items[0].pool_id.clone(),
                        amount_yuan: "18.00".into(),
                    },
                ],
                note: "f07-cross-page-inc".into(),
            },
            "f07-inc-save-1",
        )
        .unwrap();
    assert!(matches!(
        save_inc,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));

    let ledger = app
        .get_ledger_page(None, Some(LedgerFilterRequest::default()), 30, 0)
        .unwrap();
    let inc_tx = ledger
        .items
        .iter()
        .find(|t| t.note == "f07-cross-page-inc")
        .unwrap();
    assert_eq!(inc_tx.income_allocations.len(), 2);

    // Edit the income to reallocate cross-page (B014 + B055).
    let hit_55 = app
        .get_budget_options(
            Some("B055".into()),
            Some(false),
            Some(50),
            Some(0),
            None,
            None,
        )
        .unwrap();
    let upd_prev = app
        .preview_update_transaction(
            abacus_desktop::composition::PreviewUpdateTransactionRequest {
                transaction_id: inc_tx.id.clone(),
                payload: abacus_desktop::composition::UpdateTransactionPayloadRequest::Income {
                    amount_yuan: "30.00".into(),
                    accounting_date: "2026-09-22".into(),
                    category_id: Some("cat-preset-01".into()),
                    allocations: vec![
                        IncomeAllocationRequest {
                            target_pool_id: hit_14.items[0].pool_id.clone(),
                            amount_yuan: "10.00".into(),
                        },
                        IncomeAllocationRequest {
                            target_pool_id: hit_55.items[0].pool_id.clone(),
                            amount_yuan: "20.00".into(),
                        },
                    ],
                    note: "f07-cross-page-inc-edited".into(),
                },
            },
        )
        .unwrap();
    assert!(upd_prev.is_feasible);
    let upd_prep = app
        .prepare_update_transaction(abacus_desktop::composition::UpdateTransactionRequest {
            transaction_id: inc_tx.id.clone(),
            payload: abacus_desktop::composition::UpdateTransactionPayloadRequest::Income {
                amount_yuan: "30.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some("cat-preset-01".into()),
                allocations: vec![
                    IncomeAllocationRequest {
                        target_pool_id: hit_14.items[0].pool_id.clone(),
                        amount_yuan: "10.00".into(),
                    },
                    IncomeAllocationRequest {
                        target_pool_id: hit_55.items[0].pool_id.clone(),
                        amount_yuan: "20.00".into(),
                    },
                ],
                note: "f07-cross-page-inc-edited".into(),
            },
            replacement_selections: vec![],
            expected_revision: Some(upd_prev.revision),
        })
        .unwrap();
    app.commit_plan(&upd_prep.plan_token, "f07-inc-edit-1", false)
        .unwrap();

    // Verify persisted allocations & budget balances (initial 10.00 + allocation).
    let ledger_after = app
        .get_ledger_page(None, Some(LedgerFilterRequest::default()), 30, 0)
        .unwrap();
    let edited = ledger_after
        .items
        .iter()
        .find(|t| t.note == "f07-cross-page-inc-edited")
        .unwrap();
    assert_eq!(edited.income_allocations.len(), 2);
    let b14_after = app
        .get_budget_options(
            Some("B014".into()),
            Some(false),
            Some(5),
            Some(0),
            None,
            None,
        )
        .unwrap();
    let b55_after = app
        .get_budget_options(
            Some("B055".into()),
            Some(false),
            Some(5),
            Some(0),
            None,
            None,
        )
        .unwrap();
    let b60_after = app
        .get_budget_options(
            Some("B060".into()),
            Some(false),
            Some(5),
            Some(0),
            None,
            None,
        )
        .unwrap();
    assert_eq!(b14_after.items[0].balance_cents, 2_000);
    assert_eq!(b55_after.items[0].balance_cents, 3_000);
    assert_eq!(b60_after.items[0].balance_cents, 1_000);
}

#[test]
fn f08_ipc_500_pools_transfer_to_pool_499_and_cross_page_rule_crud_with_h3_parity() {
    let dir = unique_dir("f08-500-pools");
    let clock = Arc::new(AtomicI64::new(SEP22));
    {
        let app = new_app(&dir, Arc::clone(&clock));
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
        app.lock_session().unwrap();
    }

    let gen_store = GenerationStore::new(dir.clone());
    let (ptr, env) = gen_store.read_active_envelope().unwrap();
    let dek = env.unwrap_with_password("master-password-123").unwrap();
    let db_path = gen_store
        .generation_dir(&ptr.generation_id)
        .join(abacus_data::DB_FILE_NAME);
    {
        let mut db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
        let tx = db.begin_immediate().unwrap();
        let now_s = SEP22.to_string();
        for i in 0..500_i64 {
            let bid = format!("bdg-p-{i:04}");
            let pid = format!("pool-p-{i:04}");
            let bname = format!("池预算{i:04}");
            tx.execute(
                "INSERT INTO budgets (id, pool_id, name, amount_cents, start_date, end_date, status, lifecycle_generation, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, 10000, '2026-09-01', '2026-09-30', 'active', 1, ?4, ?4)",
                [bid.as_str(), pid.as_str(), bname.as_str(), now_s.as_str()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO pools (id, kind, budget_id) VALUES (?1, 'budget', ?2)",
                [pid.as_str(), bid.as_str()],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }

    let app = new_app(&dir, Arc::clone(&clock));
    assert!(
        app.unlock_with_password("master-password-123")
            .unwrap()
            .unlocked
    );

    // Search pool #499 and transfer 25.00 from unallocated into pool #499.
    let funds = app.get_funds_view().unwrap();
    assert_eq!(funds.pools.len(), 50);
    assert_eq!(funds.pools_total_count, 502);
    assert_eq!(funds.singleton_pools.len(), 2);

    let inc = app
        .save_income(
            IncomeRequest {
                amount_yuan: "50.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: None,
                allocations: vec![IncomeAllocationRequest {
                    target_pool_id: funds.unallocated_pool_id.clone(),
                    amount_yuan: "50.00".into(),
                }],
                note: "seed-unallocated".into(),
            },
            "f08-seed-inc",
        )
        .unwrap();
    assert!(matches!(inc, InteractiveSaveOutcomeDto::Committed { .. }));

    let p499 = app
        .get_pool_options(Some("0499".into()), Some(false), Some(50), Some(0), None)
        .unwrap();
    assert_eq!(p499.items.len(), 1);
    assert_eq!(p499.items[0].id, "pool-p-0499");

    let tr = app
        .save_transfer_funds(
            TransferFundsRequest {
                from_pool_id: funds.unallocated_pool_id.clone(),
                to_pool_id: "pool-p-0499".into(),
                amount_yuan: "25.00".into(),
            },
            "f08-tr-499",
        )
        .unwrap();
    assert!(matches!(tr, InteractiveSaveOutcomeDto::Committed { .. }));

    let p499_after = app
        .get_pool_options(Some("0499".into()), Some(false), Some(50), Some(0), None)
        .unwrap();
    assert_eq!(p499_after.items[0].balance_cents, 2_500);

    // H3 four-view parity for page-1 active budget bdg-p-0000 after transfer + expense.
    let tr0 = app
        .save_transfer_funds(
            TransferFundsRequest {
                from_pool_id: funds.unallocated_pool_id,
                to_pool_id: "pool-p-0000".into(),
                amount_yuan: "20.00".into(),
            },
            "f08-tr-0000",
        )
        .unwrap();
    assert!(matches!(tr0, InteractiveSaveOutcomeDto::Committed { .. }));
    let exp = app
        .save_expense(
            ExpenseRequest {
                amount_yuan: "10.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec!["bdg-p-0000".into()],
                note: "h3-check".into(),
            },
            "f08-h3-exp",
        )
        .unwrap();
    assert!(matches!(exp, InteractiveSaveOutcomeDto::Committed { .. }));

    let ov = app.get_overview().unwrap();
    let bv = app.get_budgets_view_paged(None, Some(50), Some(0)).unwrap();
    let qe = app.get_quick_entry_meta(None).unwrap();
    let rv = app
        .get_recurring_view_paged(Some(30), Some(0), None, Some(50), Some(0))
        .unwrap();
    assert_eq!(ov.active_budgets.len(), 20);
    assert_eq!(ov.active_budgets_total_count, 500);
    let s_ov = ov
        .active_budgets
        .iter()
        .find(|b| b.id == "bdg-p-0000")
        .unwrap();
    let s_bv = &bv
        .budgets
        .iter()
        .find(|b| b.summary.id == "bdg-p-0000")
        .unwrap()
        .summary;
    let s_qe = qe.budgets.iter().find(|b| b.id == "bdg-p-0000").unwrap();
    let s_rv = rv.budgets.iter().find(|b| b.id == "bdg-p-0000").unwrap();
    assert_eq!(s_ov, s_bv);
    assert_eq!(s_ov, s_qe);
    assert_eq!(s_ov, s_rv);

    // Create 51 recurring rules and verify toggle on rule #1 (off page 1) works cleanly.
    let mut first_rule_id = String::new();
    for i in 0..51_usize {
        let dto = app
            .create_recurring_rule(abacus_desktop::composition::RecurringRuleRequest {
                name: format!("规则{i:02}"),
                amount_yuan: "5.00".into(),
                cadence: abacus_core::domain::RecurringCadence::Monthly { day_of_month: 28 },
                execution_mode: abacus_core::domain::RecurringExecutionMode::Automatic,
                start_date: "2026-09-28".into(),
                category_id: None,
                budget_ids: vec![],
                note: format!("r-{i:02}"),
                is_enabled: true,
                idempotency_key: Some(format!("f08-rule-{i:02}")),
            })
            .unwrap();
        if i == 0 {
            first_rule_id = dto.id;
        }
    }
    let toggled = app.toggle_recurring_rule(&first_rule_id, false).unwrap();
    assert!(!toggled.is_enabled);
    let rv_rules = app
        .get_recurring_view_paged(Some(30), Some(0), None, Some(50), Some(0))
        .unwrap();
    assert_eq!(rv_rules.rules_total_count, 51);
    assert_eq!(rv_rules.enabled_rules_count, 50);
    // Delete the sole rule on page 2 and verify R23 auto-clamps offset to 0.
    app.delete_recurring_rule(&first_rule_id).unwrap();
    let after_del = app
        .get_recurring_view_paged(Some(30), Some(0), None, Some(50), Some(50))
        .unwrap();
    assert_eq!(after_del.rules_total_count, 50);
    assert_eq!(after_del.rules_offset, 0);
    assert_eq!(after_del.rules.len(), 50);

    // Cross-page category create/rename/delete + R23 clamp (10 preset + 41 custom = 51 total).
    for i in 0..41_usize {
        let out = app
            .save_create_category(
                abacus_desktop::composition::CreateCategoryRequest {
                    name: format!("自定义类{i:02}"),
                },
                &format!("f08-cat-c-{i:02}"),
            )
            .unwrap();
        assert!(matches!(out, InteractiveSaveOutcomeDto::Committed { .. }));
    }
    let cat_p2 = app
        .get_categories_view_paged(None, Some(50), Some(50))
        .unwrap();
    assert_eq!(cat_p2.total_count, 51);
    assert_eq!(cat_p2.offset, 50);
    assert_eq!(cat_p2.categories.len(), 1);
    let cat_last_id = cat_p2.categories[0].id.clone();
    let ren = app
        .save_rename_category(
            abacus_desktop::composition::RenameCategoryRequest {
                category_id: cat_last_id.clone(),
                new_name: "末页改名分类".into(),
                expected_revision: Some(cat_p2.revision),
            },
            "f08-cat-ren-last",
        )
        .unwrap();
    assert!(matches!(ren, InteractiveSaveOutcomeDto::Committed { .. }));
    let cat_p2_ren = app
        .get_categories_view_paged(None, Some(50), Some(50))
        .unwrap();
    assert_eq!(cat_p2_ren.categories[0].name, "末页改名分类");
    let del_cat = app
        .save_delete_category(
            abacus_desktop::composition::DeleteCategoryRequest {
                category_id: cat_last_id,
                expected_revision: Some(cat_p2_ren.revision),
            },
            "f08-cat-del-last",
        )
        .unwrap();
    assert!(matches!(
        del_cat,
        InteractiveSaveOutcomeDto::Committed { .. }
    ));
    let cat_after_del = app
        .get_categories_view_paged(None, Some(50), Some(50))
        .unwrap();
    assert_eq!(cat_after_del.total_count, 50);
    assert_eq!(cat_after_del.offset, 0);
    assert_eq!(cat_after_del.categories.len(), 50);

    // Cross-page budget create (#501) -> delete sole item on page 11 -> R23 clamp to offset 450.
    let b501 = app
        .save_create_budget(
            CreateBudgetRequest {
                name: "末页预算501".into(),
                amount_yuan: "1.00".into(),
                start_date: "2026-09-01".into(),
                end_date: "2026-10-31".into(),
            },
            "f08-bdg-501",
        )
        .unwrap();
    assert!(matches!(b501, InteractiveSaveOutcomeDto::Committed { .. }));
    let b_last_page = app
        .get_budgets_view_paged(None, Some(50), Some(500))
        .unwrap();
    assert_eq!(b_last_page.total_count, 501);
    assert_eq!(b_last_page.offset, 500);
    assert_eq!(b_last_page.budgets.len(), 1);
    assert_eq!(b_last_page.budgets[0].summary.name, "末页预算501");
    let b_last_id = b_last_page.budgets[0].summary.id.clone();
    let del_prev = app.preview_soft_delete_budget(&b_last_id).unwrap();
    let del_prep = app
        .prepare_soft_delete_budget(SoftDeleteBudgetRequest {
            budget_id: b_last_id,
            expected_revision: Some(del_prev.revision),
            evacuate_to_pool_id: Some(del_prev.unallocated_pool_id),
        })
        .unwrap();
    app.commit_plan(&del_prep.plan_token, "f08-bdg-del-501", false)
        .unwrap();
    let b_after_del = app
        .get_budgets_view_paged(None, Some(50), Some(500))
        .unwrap();
    assert_eq!(b_after_del.total_count, 500);
    assert_eq!(b_after_del.offset, 450);
    assert_eq!(b_after_del.budgets.len(), 50);
}
