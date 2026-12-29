use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use abacus_core::application::{BiometricAvailability, ThemeMode};
use abacus_core::codes;
use abacus_core::domain::{LedgerDate, RecurringCadence, RecurringExecutionMode};
use abacus_data::{MockSecurityPlatform, PBKDF2_MIN_ITERATIONS};
use abacus_desktop::composition::{
    AppComposition, CompleteOnboardingRequest, ConfirmRecurringOccurrenceRequest,
    CreateBudgetRequest, ExpenseRequest, PreviewUpdateBudgetRequest, RecurringRuleRequest,
    RefundRequest, UpdateBudgetRequest,
};

fn ts_shanghai(y: i32, m: u8, d: u8, hour: i64, minute: i64) -> i64 {
    LedgerDate::new(y, m, d).unwrap().to_epoch_days() * 86_400 + hour * 3_600 + minute * 60
        - 8 * 3_600
}

fn unique_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "abacus-r-batch3-ipc-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn setup_app(label: &str, clock_val: Arc<AtomicI64>) -> (PathBuf, AppComposition) {
    let dir = unique_dir(label);
    let platform = Box::new(MockSecurityPlatform::new(
        BiometricAvailability::Unavailable,
    ));
    let clock: Arc<dyn Fn() -> i64 + Send + Sync> =
        Arc::new(move || clock_val.load(Ordering::Acquire));
    let app =
        AppComposition::new_with_platform(dir.clone(), clock, platform, PBKDF2_MIN_ITERATIONS);
    let rk = app.generate_onboarding_recovery_key();
    app.complete_onboarding(CompleteOnboardingRequest {
        password: "MasterPassword123!".into(),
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
    (dir, app)
}

#[test]
fn r15_lost_receipt_after_16_evictions_replays_idempotently() {
    let clock_val = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (dir, app) = setup_app("r15-evict", clock_val);

    let target_plan = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "42.50".into(),
            accounting_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "回执丢失测试".into(),
        })
        .unwrap();
    let first = app
        .commit_plan(&target_plan.plan_token, "k-lost-4250", false)
        .unwrap();
    assert!(!first.idempotent_replay);

    // Prepare 16 brand new uncommitted plans to completely evict `target_plan` from the LRU cache.
    let mut other_token = String::new();
    for i in 0..16 {
        let p = app
            .prepare_expense(ExpenseRequest {
                amount_yuan: format!("{}.00", i + 1),
                accounting_date: "2026-09-22".into(),
                category_id: None,
                budget_ids: vec![],
                note: format!("evict-{i}"),
            })
            .unwrap();
        other_token = p.plan_token;
    }

    // Retrying the evicted original token + key must replay idempotently without duplicating.
    let replay = app
        .commit_plan(&target_plan.plan_token, "k-lost-4250", false)
        .unwrap();
    assert!(replay.idempotent_replay);
    assert_eq!(replay.operation_id, first.operation_id);
    assert_eq!(replay.revision, first.revision);

    // Evicted DIFFERENT command token reusing the same idempotency key must conflict.
    let evicted_other = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "99.00".into(),
            accounting_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "different".into(),
        })
        .unwrap();
    let _ = other_token;
    // Evict `evicted_other` with 16 more plans.
    for i in 0..16 {
        let _ = app
            .prepare_expense(ExpenseRequest {
                amount_yuan: "1.00".into(),
                accounting_date: "2026-09-22".into(),
                category_id: None,
                budget_ids: vec![],
                note: format!("evict2-{i}"),
            })
            .unwrap();
    }
    let conflict = app
        .commit_plan(&evicted_other.plan_token, "k-lost-4250", false)
        .unwrap_err();
    assert_eq!(conflict.code, codes::IDEMPOTENCY_CONFLICT);

    // Evicted uncommitted token with unused key must return STALE_PLAN.
    let stale = app
        .commit_plan(&evicted_other.plan_token, "k-never-used", false)
        .unwrap_err();
    assert_eq!(stale.code, codes::STALE_PLAN);

    let ledger = app.get_ledger_page(None, None, 30, 0).unwrap();
    assert_eq!(ledger.total_count, 1);
    assert_eq!(ledger.items[0].amount_cents, 4_250);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn r22_and_r31_long_lookback_truncation_warning_and_batched_catchup_plus_pagination() {
    let clock_val = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (dir, app) = setup_app("r22-r31", clock_val);
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let start_401 = today.add_days(-401).unwrap();

    let rule = app
        .create_recurring_rule(RecurringRuleRequest {
            name: "超长回看确认规则".into(),
            amount_yuan: "10.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Confirmation,
            start_date: start_401.to_iso_string(),
            category_id: None,
            budget_ids: vec![],
            note: "401d".into(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();

    // Window is 366 days lookback + today = 367 pending items; 35 earlier days skipped explicitly.
    let view1 = app.get_recurring_view(Some(30), Some(0)).unwrap();
    assert_eq!(view1.pending_total_count, 367);
    assert_eq!(view1.pending_occurrences.len(), 30);
    assert!(view1.pending_has_more);
    assert_eq!(view1.rules[0].skipped_before_window_count, 35);
    assert_eq!(view1.rules[0].skipped_before_window_start, Some(start_401));
    assert_eq!(
        view1.rules[0].skipped_before_window_end,
        Some(today.add_days(-367).unwrap())
    );

    // Page 2 works cleanly.
    let view_p2 = app.get_recurring_view(Some(30), Some(30)).unwrap();
    assert_eq!(view_p2.pending_offset, 30);
    assert_eq!(view_p2.pending_occurrences.len(), 30);
    assert_ne!(
        view_p2.pending_occurrences[0].id,
        view1.pending_occurrences[0].id
    );

    // Explicit catch-up fills the 35 older days cleanly.
    let report = app.catchup_recurring_rule_history(&rule.id).unwrap();
    assert_eq!(report.recurring_pending_count, 35);
    let view_after = app.get_recurring_view(Some(30), Some(0)).unwrap();
    assert_eq!(view_after.pending_total_count, 402);
    assert_eq!(view_after.rules[0].skipped_before_window_count, 0);
    assert_eq!(view_after.rules[0].skipped_before_window_start, None);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn r27_plan_a_budget_date_change_lists_out_of_range_and_supports_unlink_or_keep() {
    let clock_val = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (dir, app) = setup_app("r27-plan-a", clock_val);

    let bp = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "九月预算".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-09-01".into(),
            end_date: "2026-09-30".into(),
        })
        .unwrap();
    app.commit_plan(&bp.plan_token, "k-b1", false).unwrap();
    let b_id = app.get_budgets_view().unwrap().budgets[0]
        .summary
        .id
        .clone();

    // E1 on 09-02 (30 yuan, refunded 10 yuan -> net 20 yuan)
    let e1 = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "30.00".into(),
            accounting_date: "2026-09-02".into(),
            category_id: None,
            budget_ids: vec![b_id.clone()],
            note: "月初支出".into(),
        })
        .unwrap();
    app.commit_plan(&e1.plan_token, "k-e1", false).unwrap();
    let e1_id = app.get_ledger_page(None, None, 10, 0).unwrap().items[0]
        .id
        .clone();
    let rf1 = app
        .prepare_refund(RefundRequest {
            original_expense_id: e1_id.clone(),
            amount_yuan: "10.00".into(),
            accounting_date: "2026-09-03".into(),
            note: "部分退款".into(),
        })
        .unwrap();
    app.commit_plan(&rf1.plan_token, "k-rf1", false).unwrap();

    // E2 on 09-15 (20 yuan, inside new range)
    let e2 = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "20.00".into(),
            accounting_date: "2026-09-15".into(),
            category_id: None,
            budget_ids: vec![b_id.clone()],
            note: "月中支出".into(),
        })
        .unwrap();
    app.commit_plan(&e2.plan_token, "k-e2", false).unwrap();

    // Preview shrinking to [09-10, 09-30] -> lists strictly E1 (net 20 yuan).
    let prev = app
        .preview_update_budget(PreviewUpdateBudgetRequest {
            budget_id: b_id.clone(),
            start_date: "2026-09-10".into(),
            end_date: "2026-09-30".into(),
        })
        .unwrap();
    assert_eq!(prev.out_of_range_expenses.len(), 1);
    assert_eq!(prev.out_of_range_expenses[0].expense_id, e1_id);
    assert_eq!(prev.out_of_range_expenses[0].net_expense_cents, 2_000);

    // Updating without unlink or explicit keep confirmation must be rejected.
    let err = app
        .prepare_update_budget(UpdateBudgetRequest {
            budget_id: b_id.clone(),
            name: "九月预算".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-09-10".into(),
            end_date: "2026-09-30".into(),
            unlink_out_of_range_expense_ids: vec![],
            confirm_keep_out_of_range_expenses: false,
            expected_revision: None,
        })
        .unwrap_err();
    assert_eq!(err.code, codes::BUDGET_OUT_OF_RANGE_EXPENSES);

    // Unlinking E1 succeeds and restores 20 yuan net balance (balance: 60 -> 80).
    let upd_unlink = app
        .prepare_update_budget(UpdateBudgetRequest {
            budget_id: b_id.clone(),
            name: "九月预算".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-09-10".into(),
            end_date: "2026-09-30".into(),
            unlink_out_of_range_expense_ids: vec![e1_id],
            confirm_keep_out_of_range_expenses: false,
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&upd_unlink.plan_token, "k-upd-unlink", false)
        .unwrap();
    let b_after = &app.get_budgets_view().unwrap().budgets[0].summary;
    assert_eq!(b_after.balance_cents, 8_000);
    assert_eq!(b_after.spent_cents, 2_000);

    // Option 2: Shrinking past E2 (09-15) with `confirm_keep_out_of_range_expenses = true` keeps E2 linked.
    let upd_keep = app
        .prepare_update_budget(UpdateBudgetRequest {
            budget_id: b_id,
            name: "九月预算".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-09-20".into(),
            end_date: "2026-09-30".into(),
            unlink_out_of_range_expense_ids: vec![],
            confirm_keep_out_of_range_expenses: true,
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&upd_keep.plan_token, "k-upd-keep", false)
        .unwrap();
    let b_kept = &app.get_budgets_view().unwrap().budgets[0].summary;
    assert_eq!(b_kept.balance_cents, 8_000);
    assert_eq!(b_kept.spent_cents, 2_000);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn r31_three_400_day_rules_pagination_and_cross_page_confirm_skip() {
    let clock_val = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (dir, app) = setup_app("r31-3x400", clock_val);
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let start_400 = today.add_days(-400).unwrap().to_iso_string();

    for i in 1..=3_u32 {
        app.create_recurring_rule(RecurringRuleRequest {
            name: format!("确认规则{i}"),
            amount_yuan: "5.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Confirmation,
            start_date: start_400.clone(),
            category_id: None,
            budget_ids: vec![],
            note: format!("r{i}"),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();
    }

    let p1 = app.get_recurring_view(Some(30), Some(0)).unwrap();
    assert_eq!(p1.pending_occurrences.len(), 30);
    assert_eq!(p1.pending_total_count, 1101);
    assert!(p1.pending_has_more);

    let p2 = app.get_recurring_view(Some(30), Some(30)).unwrap();
    assert_eq!(p2.pending_offset, 30);
    assert_eq!(p2.pending_occurrences.len(), 30);

    let confirm_occ = &p2.pending_occurrences[0];
    let prep = app
        .prepare_confirm_recurring_occurrence(ConfirmRecurringOccurrenceRequest {
            occurrence_id: confirm_occ.id.clone(),
            budget_ids_override: None,
            expected_revision: None,
            expected_rule_fingerprint: None,
        })
        .unwrap();
    app.commit_plan(&prep.plan_token, "k-r31-confirm-p2", false)
        .unwrap();

    let skip_occ = &p2.pending_occurrences[1];
    app.skip_recurring_occurrence(&skip_occ.id).unwrap();

    let after = app.get_recurring_view(Some(30), Some(30)).unwrap();
    assert_eq!(after.pending_total_count, 1099);
    let ledger = app.get_ledger_page(None, None, 30, 0).unwrap();
    assert_eq!(ledger.total_count, 1);
    assert_eq!(ledger.items[0].amount_cents, 500);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn r32_app_composition_3x301_auto_catchup_benchmark() {
    let clock_val = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (dir, app) = setup_app("r32-ipc-3x301", clock_val);
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let start_301 = today.add_days(-300).unwrap().to_iso_string();

    let started = Instant::now();
    for i in 1..=3_u32 {
        app.create_recurring_rule(RecurringRuleRequest {
            name: format!("自动规则{i}"),
            amount_yuan: "1.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: start_301.clone(),
            category_id: None,
            budget_ids: vec![],
            note: "ipc-batch".into(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();
    }
    let elapsed_ms = started.elapsed().as_millis();
    let ledger = app.get_ledger_page(None, None, 30, 0).unwrap();
    assert_eq!(ledger.total_count, 903);
    println!("R32 IPC BENCHMARK: AppComposition 3x301 (903) auto catch-up = {elapsed_ms} ms");

    let _ = fs::remove_dir_all(&dir);
}
