use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::view_state::ThemeMode;
use abacus_core::codes;
use abacus_core::domain::LedgerDate;
use abacus_desktop::composition::{
    AppComposition, CreateBudgetRequest, CreateCategoryRequest, DeleteCategoryRequest,
    ExpenseRequest, IncomeAllocationRequest, IncomeRequest, RefundRequest, RenameCategoryRequest,
    UpdateBudgetRequest,
};

/// Fixed clock: 2026-09-22T12:00:00+08:00 == 2026-09-22T04:00:00Z
fn fixed_clock_2026_09_22() -> i64 {
    LedgerDate::new(2026, 9, 22).unwrap().to_epoch_days() * 86_400 + 4 * 3600
}

fn unique_temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "abacus-p3-e2e-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn p3_end_to_end_scenarios_a_b_c_f_g_lock_theme_and_idempotency() {
    let dir = unique_temp_dir("scenarios");
    let app =
        AppComposition::open_unlocked(dir.clone(), std::sync::Arc::new(fixed_clock_2026_09_22))
            .unwrap();

    // Bootstrap & initial empty state
    let boot = app.bootstrap().unwrap();
    assert!(boot.unlocked);
    assert_eq!(boot.theme, ThemeMode::System);
    assert_eq!(boot.today, Some(LedgerDate::parse("2026-09-22").unwrap()));
    assert!(app.get_overview().unwrap().is_empty);

    // Scenario B: create two overlapping budgets & update one (append-only history)
    let prep_b1 = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "九月生活费".to_owned(),
            amount_yuan: "500.00".to_owned(),
            start_date: "2026-09-01".to_owned(),
            end_date: "2026-09-30".to_owned(),
        })
        .unwrap();
    app.commit_plan(&prep_b1.plan_token, "key-b1", false)
        .unwrap();

    let prep_b2 = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "中秋出行".to_owned(),
            amount_yuan: "200.00".to_owned(),
            start_date: "2026-09-20".to_owned(),
            end_date: "2026-09-25".to_owned(),
        })
        .unwrap();
    app.commit_plan(&prep_b2.plan_token, "key-b2", false)
        .unwrap();

    let budgets_after_create = app.get_budgets_view().unwrap();
    assert_eq!(budgets_after_create.budgets.len(), 2);
    let b1 = budgets_after_create
        .budgets
        .iter()
        .find(|b| b.summary.name == "九月生活费")
        .unwrap();
    let b2 = budgets_after_create
        .budgets
        .iter()
        .find(|b| b.summary.name == "中秋出行")
        .unwrap();
    let b1_id = b1.summary.id.clone();
    let b2_id = b2.summary.id.clone();
    let b1_pool_id = b1.summary.pool_id.clone();

    let prep_b2_upd = app
        .prepare_update_budget(UpdateBudgetRequest {
            budget_id: b2_id.clone(),
            name: "中秋短途".to_owned(),
            amount_yuan: "250.00".to_owned(),
            start_date: "2026-09-20".to_owned(),
            end_date: "2026-09-26".to_owned(),
            unlink_out_of_range_expense_ids: vec![],
            confirm_keep_out_of_range_expenses: false,
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&prep_b2_upd.plan_token, "key-b2-upd", false)
        .unwrap();

    let budgets_upd = app.get_budgets_view().unwrap();
    let b2_upd = budgets_upd
        .budgets
        .iter()
        .find(|b| b.summary.id == b2_id)
        .unwrap();
    assert_eq!(b2_upd.summary.name, "中秋短途");
    assert_eq!(b2_upd.change_count, 1);

    // Custom category create -> use -> rename -> delete keeps snapshot
    let prep_cat = app
        .prepare_create_category(CreateCategoryRequest {
            name: "咖啡".to_owned(),
        })
        .unwrap();
    app.commit_plan(&prep_cat.plan_token, "key-cat-1", false)
        .unwrap();
    let custom_cat_id = app
        .get_categories_view()
        .unwrap()
        .categories
        .into_iter()
        .find(|c| c.name == "咖啡")
        .unwrap()
        .id;

    // Scenario A + B: quick expense linked to both overlapping budgets (full deduction each)
    let prep_e1 = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "100.00".to_owned(),
            accounting_date: "2026-09-22".to_owned(),
            category_id: Some(custom_cat_id.clone()),
            budget_ids: vec![b1_id.clone(), b2_id.clone()],
            note: "手冲咖啡".to_owned(),
        })
        .unwrap();
    assert!(!prep_e1.requires_confirmation);
    let r_e1 = app
        .commit_plan(&prep_e1.plan_token, "key-e1", false)
        .unwrap();
    assert!(!r_e1.idempotent_replay);
    // Idempotent replay with same token & key
    let r_e1_replay = app
        .commit_plan(&prep_e1.plan_token, "key-e1", false)
        .unwrap();
    assert!(r_e1_replay.idempotent_replay);
    assert_eq!(r_e1_replay.revision, r_e1.revision);

    // Scenario A: uncategorized backfilled August expense linked to b1
    let prep_e_aug = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "80.00".to_owned(),
            accounting_date: "2026-08-25".to_owned(),
            category_id: None,
            budget_ids: vec![b1_id.clone()],
            note: "历史补记".to_owned(),
        })
        .unwrap();
    app.commit_plan(&prep_e_aug.plan_token, "key-e-aug", false)
        .unwrap();

    // Scenario C: overdraft warning -> reject unconfirmed -> confirm and keep negative balance
    let prep_overdraft = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "200.00".to_owned(),
            accounting_date: "2026-09-22".to_owned(),
            category_id: None,
            budget_ids: vec![b2_id.clone()],
            note: "酒店差价".to_owned(),
        })
        .unwrap();
    assert!(prep_overdraft.requires_confirmation);
    assert_eq!(prep_overdraft.warnings.len(), 1);
    assert_eq!(prep_overdraft.warnings[0].balance_after_cents, -5_000);
    assert_eq!(
        app.commit_plan(&prep_overdraft.plan_token, "key-od", false)
            .unwrap_err()
            .code,
        codes::CONFIRMATION_REQUIRED
    );
    app.commit_plan(&prep_overdraft.plan_token, "key-od", true)
        .unwrap();

    // Rename and delete custom category
    let prep_ren = app
        .prepare_rename_category(RenameCategoryRequest {
            category_id: custom_cat_id.clone(),
            new_name: "饮品".to_owned(),
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&prep_ren.plan_token, "key-cat-ren", false)
        .unwrap();
    let prep_del = app
        .prepare_delete_category(DeleteCategoryRequest {
            category_id: custom_cat_id,
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&prep_del.plan_token, "key-cat-del", false)
        .unwrap();

    // Scenario F: split income mismatch rejected, balanced split accepted
    let bad_income = app
        .prepare_income(IncomeRequest {
            amount_yuan: "1000.00".to_owned(),
            accounting_date: "2026-09-20".to_owned(),
            category_id: None,
            allocations: vec![IncomeAllocationRequest {
                target_pool_id: budgets_upd.savings_pool_id.clone(),
                amount_yuan: "900.00".to_owned(),
            }],
            note: "工资".to_owned(),
        })
        .unwrap_err();
    assert_eq!(bad_income.code, codes::INCOME_ALLOCATION_MISMATCH);

    let prep_income = app
        .prepare_income(IncomeRequest {
            amount_yuan: "1000.00".to_owned(),
            accounting_date: "2026-09-20".to_owned(),
            category_id: None,
            allocations: vec![
                IncomeAllocationRequest {
                    target_pool_id: b1_pool_id,
                    amount_yuan: "200.00".to_owned(),
                },
                IncomeAllocationRequest {
                    target_pool_id: budgets_upd.savings_pool_id.clone(),
                    amount_yuan: "500.00".to_owned(),
                },
                IncomeAllocationRequest {
                    target_pool_id: budgets_upd.unallocated_pool_id.clone(),
                    amount_yuan: "300.00".to_owned(),
                },
            ],
            note: "工资".to_owned(),
        })
        .unwrap();
    app.commit_plan(&prep_income.plan_token, "key-inc", false)
        .unwrap();

    // Scenario G: cross-month partial refund & over-refund rejection
    let meta = app.get_quick_entry_meta(None).unwrap();
    let e1_id = meta
        .refundable_expenses
        .iter()
        .find(|x| x.note == "手冲咖啡")
        .unwrap()
        .id
        .clone();
    let e_aug_id = meta
        .refundable_expenses
        .iter()
        .find(|x| x.note == "历史补记")
        .unwrap()
        .id
        .clone();

    let prep_ref_aug = app
        .prepare_refund(RefundRequest {
            original_expense_id: e_aug_id.clone(),
            amount_yuan: "30.00".to_owned(),
            accounting_date: "2026-09-21".to_owned(),
            note: "跨月退款".to_owned(),
        })
        .unwrap();
    app.commit_plan(&prep_ref_aug.plan_token, "key-ref-aug", false)
        .unwrap();

    let over_ref = app
        .prepare_refund(RefundRequest {
            original_expense_id: e_aug_id,
            amount_yuan: "60.00".to_owned(),
            accounting_date: "2026-09-22".to_owned(),
            note: "超额".to_owned(),
        })
        .unwrap_err();
    assert_eq!(over_ref.code, codes::REFUND_EXCEEDS_EXPENSE);

    // Multi-budget expense refund restores both budgets independently
    let prep_ref_e1 = app
        .prepare_refund(RefundRequest {
            original_expense_id: e1_id,
            amount_yuan: "40.00".to_owned(),
            accounting_date: "2026-09-22".to_owned(),
            note: "部分退".to_owned(),
        })
        .unwrap();
    app.commit_plan(&prep_ref_e1.plan_token, "key-ref-e1", false)
        .unwrap();

    let ov = app.get_overview().unwrap();
    // Sept gross expense: 100 + 200 = 300; retroactive refund (only e1): 40 -> net 260
    assert_eq!(ov.month_totals.gross_expense_cents, 30_000);
    assert_eq!(ov.month_totals.retroactive_refunds_cents, 4_000);
    assert_eq!(ov.month_totals.net_expense_cents, 26_000);
    assert_eq!(ov.month_totals.total_income_cents, 100_000);
    assert_eq!(ov.month_totals.period_refund_arrivals_cents, 7_000);
    assert_eq!(ov.savings_balance_cents, 50_000);
    assert_eq!(ov.unallocated_balance_cents, 30_000);

    // b1: 500 - 100 (e1) - 80 (e_aug) + 200 (income) + 30 (ref_aug) + 40 (ref_e1) = 590
    //     net spent = (100 - 40) + (80 - 30) = 110; total funded = 500 + 200 = 700
    // b2: 250 - 100 (e1) - 200 (od) + 40 (ref_e1) = -10 (still negative, warning kept)
    //     net spent = (100 - 40) + 200 = 260; total funded = 250
    let b1_now = ov.active_budgets.iter().find(|b| b.id == b1_id).unwrap();
    let b2_now = ov.active_budgets.iter().find(|b| b.id == b2_id).unwrap();
    assert_eq!(b1_now.balance_cents, 59_000);
    assert_eq!(b1_now.spent_cents, 11_000);
    assert_eq!(b1_now.total_funded_cents, 70_000);
    assert_eq!(b2_now.balance_cents, -1_000);
    assert_eq!(b2_now.spent_cents, 26_000);
    assert_eq!(b2_now.total_funded_cents, 25_000);
    assert!(b2_now.is_overdraft);

    // Category snapshot kept on renamed/deleted category transaction
    let e1_row = ov
        .recent_transactions
        .iter()
        .find(|t| t.note == "手冲咖啡")
        .unwrap();
    assert_eq!(e1_row.category_name_snapshot, "咖啡");

    // Theme setting persists across lock/unlock/reopen
    app.set_theme(ThemeMode::Dark).unwrap();

    // Lock clears pending plans and rejects all reads/writes with DATABASE_LOCKED
    let stale_prep = app
        .prepare_create_category(CreateCategoryRequest {
            name: "测试".to_owned(),
        })
        .unwrap();
    app.lock_session().unwrap();
    assert!(!app.bootstrap().unwrap().unlocked);
    assert_eq!(app.get_overview().unwrap_err().code, codes::DATABASE_LOCKED);
    assert_eq!(
        app.commit_plan(&stale_prep.plan_token, "k-after-lock", false)
            .unwrap_err()
            .code,
        codes::DATABASE_LOCKED
    );

    // Unlock restores data and invalidates pre-lock cached plan token
    let re_boot = app.unlock_session().unwrap();
    assert!(re_boot.unlocked);
    assert_eq!(re_boot.theme, ThemeMode::Dark);
    assert_eq!(
        app.commit_plan(&stale_prep.plan_token, "k-after-unlock", false)
            .unwrap_err()
            .code,
        codes::STALE_PLAN
    );
    drop(app);

    // Reopen brand new AppComposition against same directory verifies encrypted persistence
    let reopened =
        AppComposition::open_unlocked(dir.clone(), std::sync::Arc::new(fixed_clock_2026_09_22))
            .unwrap();
    assert_eq!(reopened.bootstrap().unwrap().theme, ThemeMode::Dark);
    assert_eq!(
        reopened
            .get_overview()
            .unwrap()
            .month_totals
            .net_expense_cents,
        26_000
    );

    // Encrypted DB file must not contain plaintext note strings
    let gen_store = abacus_data::GenerationStore::new(dir.clone());
    let ptr = gen_store.read_active_pointer().unwrap();
    let db_bytes = std::fs::read(gen_store.database_file(&ptr.generation_id)).unwrap();
    let needle = "手冲咖啡".as_bytes();
    assert!(!db_bytes.windows(needle.len()).any(|w| w == needle));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn overlapping_prepare_returns_stale_plan_and_orphan_db_refused() {
    let dir = unique_temp_dir("stale-and-orphan");
    let app =
        AppComposition::open_unlocked(dir.clone(), std::sync::Arc::new(fixed_clock_2026_09_22))
            .unwrap();

    // Two plans prepared at the exact same revision
    let prep_a = app
        .prepare_create_category(CreateCategoryRequest {
            name: "甜品".to_owned(),
        })
        .unwrap();
    let prep_b = app
        .prepare_create_category(CreateCategoryRequest {
            name: "烘焙".to_owned(),
        })
        .unwrap();
    assert_eq!(prep_a.expected_revision, prep_b.expected_revision);

    // Committing plan A advances revision; plan B with fresh key must return STALE_PLAN
    app.commit_plan(&prep_a.plan_token, "k-overlap-a", false)
        .unwrap();
    let err = app
        .commit_plan(&prep_b.plan_token, "k-overlap-b", false)
        .unwrap_err();
    assert_eq!(err.code, codes::STALE_PLAN);
    drop(app);

    let _ = std::fs::remove_dir_all(&dir);

    // Orphan ledger.db without envelope.json must be refused (never overwritten)
    let orphan_dir = unique_temp_dir("orphan-db");
    let sentinel = b"existing-encrypted-db-sentinel";
    std::fs::write(orphan_dir.join("ledger.db"), sentinel).unwrap();
    let open_err = match AppComposition::open_unlocked(
        orphan_dir.clone(),
        std::sync::Arc::new(fixed_clock_2026_09_22),
    ) {
        Ok(_) => panic!(
            "expected MISSING_DATABASE when envelope.json / active_generation.json is missing"
        ),
        Err(err) => err,
    };
    assert_eq!(open_err.code, codes::MISSING_DATABASE);
    assert_eq!(
        std::fs::read(orphan_dir.join("ledger.db")).unwrap(),
        sentinel
    );
    assert!(!orphan_dir.join("envelope.json").exists());

    let _ = std::fs::remove_dir_all(&orphan_dir);
}

#[test]
fn w11_w12_w14_w15_w17_ipc_hardening() {
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;

    let dir = unique_temp_dir("ipc-hardening");
    let now_ref = Arc::new(AtomicI64::new(fixed_clock_2026_09_22()));
    let clock_clone = Arc::clone(&now_ref);
    let app = AppComposition::open_unlocked(
        dir.clone(),
        std::sync::Arc::new(move || clock_clone.load(Ordering::Relaxed)),
    )
    .unwrap();

    // W17: reserved category name "未分类" rejected
    let res_err = app
        .prepare_create_category(CreateCategoryRequest {
            name: "未分类".to_owned(),
        })
        .unwrap_err();
    assert_eq!(res_err.code, codes::RESERVED_CATEGORY_NAME);

    // W11: future expense rejected
    let fut_err = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "10.00".to_owned(),
            accounting_date: "2026-09-23".to_owned(),
            category_id: None,
            budget_ids: vec![],
            note: "未来".to_owned(),
        })
        .unwrap_err();
    assert_eq!(fut_err.code, codes::INVALID_DATE);

    // W14/W15: oversized amounts rejected
    for raw in ["90071992547409.93", "92233720368547758.07"] {
        let err = app
            .prepare_create_budget(CreateBudgetRequest {
                name: "超限".to_owned(),
                amount_yuan: raw.to_owned(),
                start_date: "2026-09-01".to_owned(),
                end_date: "2026-09-30".to_owned(),
            })
            .unwrap_err();
        assert_eq!(err.code, codes::AMOUNT_OVERFLOW);
    }

    // W14: max allowed business amount roundtrips without losing 1 fen on rename
    let max_prep = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "上限预算".to_owned(),
            amount_yuan: "100000000000.00".to_owned(),
            start_date: "2026-09-01".to_owned(),
            end_date: "2026-09-30".to_owned(),
        })
        .unwrap();
    app.commit_plan(&max_prep.plan_token, "k-max-b", false)
        .unwrap();
    let max_id = app.get_budgets_view().unwrap().budgets[0]
        .summary
        .id
        .clone();
    let ren_prep = app
        .prepare_update_budget(UpdateBudgetRequest {
            budget_id: max_id,
            name: "上限预算改名".to_owned(),
            amount_yuan: "100000000000.00".to_owned(),
            start_date: "2026-09-01".to_owned(),
            end_date: "2026-09-30".to_owned(),
            unlink_out_of_range_expense_ids: vec![],
            confirm_keep_out_of_range_expenses: false,
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&ren_prep.plan_token, "k-max-b-ren", false)
        .unwrap();
    assert_eq!(
        app.get_budgets_view().unwrap().budgets[0]
            .summary
            .amount_cents,
        10_000_000_000_000
    );

    // W11: refund earlier than original expense rejected
    let exp_prep = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "20.00".to_owned(),
            accounting_date: "2026-09-22".to_owned(),
            category_id: None,
            budget_ids: vec![],
            note: "基线".to_owned(),
        })
        .unwrap();
    app.commit_plan(&exp_prep.plan_token, "k-exp-base", false)
        .unwrap();
    let exp_id = app.get_quick_entry_meta(None).unwrap().refundable_expenses[0]
        .id
        .clone();
    let early_ref_err = app
        .prepare_refund(RefundRequest {
            original_expense_id: exp_id,
            amount_yuan: "5.00".to_owned(),
            accounting_date: "2026-09-21".to_owned(),
            note: "早于支出".to_owned(),
        })
        .unwrap_err();
    assert_eq!(early_ref_err.code, codes::INVALID_DATE);

    // W12: crossing Shanghai midnight updates quick entry meta `today`
    now_ref.store(fixed_clock_2026_09_22() + 86_400, Ordering::Relaxed);
    let next_meta = app.get_quick_entry_meta(None).unwrap();
    assert_eq!(next_meta.today, LedgerDate::parse("2026-09-23").unwrap());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn w13_ipc_refundable_beyond_50_and_trimmed_dedup() {
    let dir = unique_temp_dir("w13-ipc");
    let app =
        AppComposition::open_unlocked(dir.clone(), std::sync::Arc::new(fixed_clock_2026_09_22))
            .unwrap();

    for i in 1..=55 {
        let accounting_date = if i == 1 {
            "2026-08-01".to_owned()
        } else {
            "2026-09-22".to_owned()
        };
        let prep = app
            .prepare_expense(ExpenseRequest {
                amount_yuan: format!("{i}.00"),
                accounting_date,
                category_id: None,
                budget_ids: vec![],
                note: format!("可退{i}"),
            })
            .unwrap();
        app.commit_plan(&prep.plan_token, &format!("k-w13-{i}"), false)
            .unwrap();
    }

    let page_all = app.get_ledger_page(None, None, 100, 0).unwrap();
    assert_eq!(page_all.total_count, 55);
    let oldest_id = page_all
        .items
        .iter()
        .find(|t| t.note == "可退1")
        .unwrap()
        .id
        .clone();
    let newest_id = page_all.items[0].id.clone();

    let meta_default = app.get_quick_entry_meta(None).unwrap();
    assert_eq!(meta_default.refundable_expenses.len(), 50);
    assert!(!meta_default
        .refundable_expenses
        .iter()
        .any(|x| x.id == oldest_id));

    let meta_oldest = app.get_quick_entry_meta(Some(oldest_id.clone())).unwrap();
    assert_eq!(meta_oldest.refundable_expenses.len(), 51);
    assert_eq!(
        meta_oldest
            .refundable_expenses
            .iter()
            .filter(|x| x.id == oldest_id)
            .count(),
        1
    );

    // Passing whitespace-padded ID of an existing top-50 option must not duplicate it
    let meta_padded = app
        .get_quick_entry_meta(Some(format!("  {newest_id}  ")))
        .unwrap();
    assert_eq!(meta_padded.refundable_expenses.len(), 50);
    assert_eq!(
        meta_padded
            .refundable_expenses
            .iter()
            .filter(|x| x.id == newest_id)
            .count(),
        1
    );

    let _ = std::fs::remove_dir_all(&dir);
}
