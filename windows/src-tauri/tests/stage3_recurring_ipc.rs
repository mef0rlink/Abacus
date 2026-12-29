use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::{BiometricAvailability, StatisticsGranularity, ThemeMode};
use abacus_core::codes;
use abacus_core::domain::{
    recurring_rule_create_fingerprint_preimage, LedgerDate, RecurringCadence,
    RecurringExecutionMode, RecurringRule, RecurringRuleTemplate,
};
use abacus_data::{
    hash_command_fingerprint, GenerationStore, MockSecurityPlatform, SqlCipherDatabase,
    SqlCipherLedgerStore, DB_FILE_NAME, GENERATIONS_DIR, PBKDF2_MIN_ITERATIONS,
};
use abacus_desktop::composition::{
    AppComposition, CompleteOnboardingRequest, ConfirmRecurringOccurrenceRequest,
    CreateBudgetRequest, CreateCategoryRequest, ExpenseRequest, IncomeAllocationRequest,
    IncomeRequest, PreviewUpdateRecurringRuleRequest, RecurringRuleRequest, RefundRequest,
    StatisticsRequest, TransferFundsRequest, UpdateRecurringRuleRequest,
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
        "abacus-stage3-ipc-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn setup_app(label: &str, clock_val: Arc<AtomicI64>) -> (PathBuf, AppComposition) {
    let dir = unique_dir(label);
    let clk = Arc::clone(&clock_val);
    let app = AppComposition::new_with_platform(
        dir.clone(),
        Arc::new(move || clk.load(Ordering::Acquire)),
        Box::new(MockSecurityPlatform::new(
            BiometricAvailability::Unavailable,
        )),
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
    (dir, app)
}

#[test]
fn n3_edit_recurring_rule_defaults_future_only_and_requires_preview_digest_for_backfill() {
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (dir, app) = setup_app("n3-future-backfill", Arc::clone(&clock));

    // Create monthly day-1 rule starting 2026-09-01 (10.00 yuan) -> 1 tx on 2026-09-01.
    let rule = app
        .create_recurring_rule(RecurringRuleRequest {
            name: "云存储".into(),
            amount_yuan: "10.00".into(),
            cadence: RecurringCadence::Monthly { day_of_month: 1 },
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-01".into(),
            category_id: None,
            budget_ids: vec![],
            note: "月付".into(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();
    assert_eq!(
        app.get_ledger_page(None, None, 50, 0).unwrap().total_count,
        1
    );

    // Edit to Daily 50.00 keeping start_date 2026-09-01 with default (future-only).
    let updated = app
        .update_recurring_rule(UpdateRecurringRuleRequest {
            rule_id: rule.id.clone(),
            name: "云存储".into(),
            amount_yuan: "50.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-01".into(),
            category_id: None,
            budget_ids: vec![],
            note: "改日付".into(),
            is_enabled: true,
            backfill_past_due: false,
            confirmed_preview_digest: None,
        })
        .unwrap();
    assert_eq!(
        updated.schedule_effective_from,
        Some(LedgerDate::parse("2026-09-23").unwrap())
    );
    assert_eq!(
        updated.next_due_date,
        Some(LedgerDate::parse("2026-09-23").unwrap())
    );
    // Still ONLY 1 tx (2026-09-01 ¥10). Running maintenance on Sep 22 must NOT backfill Sep 2..22.
    assert_eq!(
        app.get_ledger_page(None, None, 50, 0).unwrap().total_count,
        1
    );
    let m_same_day = app.run_maintenance().unwrap();
    assert_eq!(m_same_day.recurring_recorded_count, 0);
    assert_eq!(
        app.get_ledger_page(None, None, 50, 0).unwrap().total_count,
        1
    );

    // Preview explicit backfill: 21 candidates (Sep 2..Sep 22), total 1050.00 yuan (105_000 cents).
    let preview_req = PreviewUpdateRecurringRuleRequest {
        rule_id: rule.id.clone(),
        name: "云存储".into(),
        amount_yuan: "50.00".into(),
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: "2026-09-01".into(),
        category_id: None,
        budget_ids: vec![],
        note: "补记确认".into(),
        is_enabled: true,
    };
    let preview = app.preview_update_recurring_rule(preview_req).unwrap();
    assert_eq!(preview.backfill_candidate_count, 21);
    assert_eq!(preview.backfill_total_amount_cents, 105_000);
    assert_eq!(
        preview.backfill_first_date,
        Some(LedgerDate::parse("2026-09-02").unwrap())
    );
    assert_eq!(
        preview.backfill_last_date,
        Some(LedgerDate::parse("2026-09-22").unwrap())
    );
    assert_eq!(preview.backfill_sample_dates.len(), 12);
    // Preview is strictly read-only.
    assert_eq!(
        app.get_ledger_page(None, None, 50, 0).unwrap().total_count,
        1
    );

    // Backfill without confirmed digest -> CONFIRMATION_REQUIRED.
    let err_no_digest = app
        .update_recurring_rule(UpdateRecurringRuleRequest {
            rule_id: rule.id.clone(),
            name: "云存储".into(),
            amount_yuan: "50.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-01".into(),
            category_id: None,
            budget_ids: vec![],
            note: "补记确认".into(),
            is_enabled: true,
            backfill_past_due: true,
            confirmed_preview_digest: None,
        })
        .unwrap_err();
    assert_eq!(err_no_digest.code, codes::CONFIRMATION_REQUIRED);

    // Backfill with stale/wrong digest -> STALE_PLAN.
    let err_stale = app
        .update_recurring_rule(UpdateRecurringRuleRequest {
            rule_id: rule.id.clone(),
            name: "云存储".into(),
            amount_yuan: "50.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-01".into(),
            category_id: None,
            budget_ids: vec![],
            note: "补记确认".into(),
            is_enabled: true,
            backfill_past_due: true,
            confirmed_preview_digest: Some("deadbeef".into()),
        })
        .unwrap_err();
    assert_eq!(err_stale.code, codes::STALE_PLAN);
    assert_eq!(
        app.get_ledger_page(None, None, 50, 0).unwrap().total_count,
        1
    );

    // Backfill with matching digest -> adds exact 21 txs (22 total, 1060.00 yuan).
    app.update_recurring_rule(UpdateRecurringRuleRequest {
        rule_id: rule.id.clone(),
        name: "云存储".into(),
        amount_yuan: "50.00".into(),
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: "2026-09-01".into(),
        category_id: None,
        budget_ids: vec![],
        note: "补记确认".into(),
        is_enabled: true,
        backfill_past_due: true,
        confirmed_preview_digest: Some(preview.preview_digest),
    })
    .unwrap();
    let ledger = app.get_ledger_page(None, None, 50, 0).unwrap();
    assert_eq!(ledger.total_count, 22);
    assert_eq!(ledger.totals.gross_expense_cents, 106_000);

    // Advance to Sep 25 -> records Sep 23, 24, 25 only (25 total).
    clock.store(ts_shanghai(2026, 9, 25, 10, 0), Ordering::Release);
    let m_later = app.run_maintenance().unwrap();
    assert_eq!(m_later.recurring_recorded_count, 3);
    assert_eq!(
        app.get_ledger_page(None, None, 50, 0).unwrap().total_count,
        25
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn n3_future_only_edit_runs_from_tomorrow_onward_and_noop_save_does_not_backfill() {
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (dir, app) = setup_app("n3-tomorrow-noop", Arc::clone(&clock));

    let rule = app
        .create_recurring_rule(RecurringRuleRequest {
            name: "视频会员".into(),
            amount_yuan: "10.00".into(),
            cadence: RecurringCadence::Monthly { day_of_month: 1 },
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-01".into(),
            category_id: None,
            budget_ids: vec![],
            note: "".into(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();

    // Edit to Daily 20.00 (future-only) -> effective 2026-09-23.
    app.update_recurring_rule(UpdateRecurringRuleRequest {
        rule_id: rule.id.clone(),
        name: "视频会员".into(),
        amount_yuan: "20.00".into(),
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: "2026-09-01".into(),
        category_id: None,
        budget_ids: vec![],
        note: "".into(),
        is_enabled: true,
        backfill_past_due: false,
        confirmed_preview_digest: None,
    })
    .unwrap();

    // Rename only (no template change) -> zero backfill.
    app.update_recurring_rule(UpdateRecurringRuleRequest {
        rule_id: rule.id.clone(),
        name: "视频VIP".into(),
        amount_yuan: "20.00".into(),
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: "2026-09-01".into(),
        category_id: None,
        budget_ids: vec![],
        note: "".into(),
        is_enabled: true,
        backfill_past_due: false,
        confirmed_preview_digest: None,
    })
    .unwrap();
    assert_eq!(
        app.get_ledger_page(None, None, 50, 0).unwrap().total_count,
        1
    );

    // Advance to Sep 24 -> records ONLY Sep 23 and Sep 24 (total 3 txs, 50.00 yuan).
    clock.store(ts_shanghai(2026, 9, 24, 9, 0), Ordering::Release);
    let rep = app.run_maintenance().unwrap();
    assert_eq!(rep.recurring_recorded_count, 2);
    let ledger = app.get_ledger_page(None, None, 50, 0).unwrap();
    assert_eq!(ledger.total_count, 3);
    assert_eq!(ledger.totals.gross_expense_cents, 5_000);

    // Weekly -> Monthly future-only edit on 2026-09-24 (Thursday) must not backfill earlier Sep days.
    let weekly = app
        .create_recurring_rule(RecurringRuleRequest {
            name: "周报订阅".into(),
            amount_yuan: "8.00".into(),
            cadence: RecurringCadence::Weekly { weekday_iso: 1 },
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-01".into(),
            category_id: None,
            budget_ids: vec![],
            note: "周付".into(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();
    let count_before_wm = app.get_ledger_page(None, None, 50, 0).unwrap().total_count;
    let wm_updated = app
        .update_recurring_rule(UpdateRecurringRuleRequest {
            rule_id: weekly.id.clone(),
            name: "周报订阅".into(),
            amount_yuan: "30.00".into(),
            cadence: RecurringCadence::Monthly { day_of_month: 25 },
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-01".into(),
            category_id: None,
            budget_ids: vec![],
            note: "改月付".into(),
            is_enabled: true,
            backfill_past_due: false,
            confirmed_preview_digest: None,
        })
        .unwrap();
    assert_eq!(
        wm_updated.next_due_date,
        Some(LedgerDate::parse("2026-09-25").unwrap())
    );
    assert_eq!(
        app.get_ledger_page(None, None, 50, 0).unwrap().total_count,
        count_before_wm
    );

    // Price-only adjustment on the monthly rule keeps historical recorded amount (R13)
    // and applies 35.00 only when 2026-09-25 arrives.
    app.update_recurring_rule(UpdateRecurringRuleRequest {
        rule_id: weekly.id.clone(),
        name: "周报订阅".into(),
        amount_yuan: "35.00".into(),
        cadence: RecurringCadence::Monthly { day_of_month: 25 },
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: "2026-09-01".into(),
        category_id: None,
        budget_ids: vec![],
        note: "调价".into(),
        is_enabled: true,
        backfill_past_due: false,
        confirmed_preview_digest: None,
    })
    .unwrap();
    clock.store(ts_shanghai(2026, 9, 25, 9, 0), Ordering::Release);
    let rep_wm = app.run_maintenance().unwrap();
    assert_eq!(rep_wm.recurring_recorded_count, 2); // 1 video + 1 monthly 35.00
    let rec_view = app.get_recurring_view(None, None).unwrap();
    let newest_weekly = rec_view
        .recent_occurrences
        .iter()
        .find(|o| o.rule_id == weekly.id && o.due_date == LedgerDate::parse("2026-09-25").unwrap())
        .unwrap();
    assert_eq!(newest_weekly.amount_cents, 3_500);
    let older_weekly = rec_view
        .recent_occurrences
        .iter()
        .find(|o| o.rule_id == weekly.id && o.due_date == LedgerDate::parse("2026-09-07").unwrap())
        .unwrap();
    assert_eq!(older_weekly.amount_cents, 800);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn n4_pending_confirmation_invalidates_on_amount_budget_start_and_disable_mutations() {
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (dir, app) = setup_app("n4-stale-confirm", Arc::clone(&clock));

    let bp = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "九月预算".into(),
            amount_yuan: "200.00".into(),
            start_date: "2026-09-01".into(),
            end_date: "2026-09-30".into(),
        })
        .unwrap();
    app.commit_plan(&bp.plan_token, "k-n4-b", false).unwrap();
    let b_id = app.get_budgets_view().unwrap().budgets[0]
        .summary
        .id
        .clone();

    let rule = app
        .create_recurring_rule(RecurringRuleRequest {
            name: "电费".into(),
            amount_yuan: "10.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Confirmation,
            start_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "待确认".into(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();
    let view0 = app.get_recurring_view(None, None).unwrap();
    let occ0 = &view0.pending_occurrences[0];
    let rev_before = view0.revision;

    // 1. Amount mutation invalidates old prepared plan.
    let prep1 = app
        .prepare_confirm_recurring_occurrence(ConfirmRecurringOccurrenceRequest {
            occurrence_id: occ0.id.clone(),
            budget_ids_override: None,
            expected_revision: Some(view0.revision),
            expected_rule_fingerprint: Some(occ0.rule_fingerprint.clone()),
        })
        .unwrap();
    app.update_recurring_rule(UpdateRecurringRuleRequest {
        rule_id: rule.id.clone(),
        name: "电费".into(),
        amount_yuan: "50.00".into(),
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Confirmation,
        start_date: "2026-09-22".into(),
        category_id: None,
        budget_ids: vec![],
        note: "涨价".into(),
        is_enabled: true,
        backfill_past_due: false,
        confirmed_preview_digest: None,
    })
    .unwrap();
    let err1 = app
        .commit_plan(&prep1.plan_token, "k-n4-commit-1", false)
        .unwrap_err();
    assert_eq!(err1.code, codes::STALE_PLAN);
    assert_eq!(
        app.get_ledger_page(None, None, 20, 0).unwrap().total_count,
        0
    );
    assert_eq!(
        app.get_recurring_view(None, None).unwrap().revision,
        rev_before
    );

    // 2. Stale fingerprint rejected at prepare time.
    let err_prep_stale = app
        .prepare_confirm_recurring_occurrence(ConfirmRecurringOccurrenceRequest {
            occurrence_id: occ0.id.clone(),
            budget_ids_override: None,
            expected_revision: Some(rev_before),
            expected_rule_fingerprint: Some(occ0.rule_fingerprint.clone()),
        })
        .unwrap_err();
    assert_eq!(err_prep_stale.code, codes::STALE_PLAN);

    // 3. Budget mutation invalidates old prepared plan.
    let view1 = app.get_recurring_view(None, None).unwrap();
    let occ1 = &view1.pending_occurrences[0];
    let prep2 = app
        .prepare_confirm_recurring_occurrence(ConfirmRecurringOccurrenceRequest {
            occurrence_id: occ1.id.clone(),
            budget_ids_override: None,
            expected_revision: Some(view1.revision),
            expected_rule_fingerprint: Some(occ1.rule_fingerprint.clone()),
        })
        .unwrap();
    app.update_recurring_rule(UpdateRecurringRuleRequest {
        rule_id: rule.id.clone(),
        name: "电费".into(),
        amount_yuan: "50.00".into(),
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Confirmation,
        start_date: "2026-09-22".into(),
        category_id: None,
        budget_ids: vec![b_id.clone()],
        note: "绑预算".into(),
        is_enabled: true,
        backfill_past_due: false,
        confirmed_preview_digest: None,
    })
    .unwrap();
    assert_eq!(
        app.commit_plan(&prep2.plan_token, "k-n4-commit-2", false)
            .unwrap_err()
            .code,
        codes::STALE_PLAN
    );

    // 4. Start date / cadence mutation invalidates old prepared plan.
    let view2 = app.get_recurring_view(None, None).unwrap();
    let occ2 = &view2.pending_occurrences[0];
    let prep2b = app
        .prepare_confirm_recurring_occurrence(ConfirmRecurringOccurrenceRequest {
            occurrence_id: occ2.id.clone(),
            budget_ids_override: None,
            expected_revision: Some(view2.revision),
            expected_rule_fingerprint: Some(occ2.rule_fingerprint.clone()),
        })
        .unwrap();
    app.update_recurring_rule(UpdateRecurringRuleRequest {
        rule_id: rule.id.clone(),
        name: "电费".into(),
        amount_yuan: "50.00".into(),
        cadence: RecurringCadence::Weekly { weekday_iso: 2 },
        execution_mode: RecurringExecutionMode::Confirmation,
        start_date: "2026-09-21".into(),
        category_id: None,
        budget_ids: vec![b_id.clone()],
        note: "改期".into(),
        is_enabled: true,
        backfill_past_due: false,
        confirmed_preview_digest: None,
    })
    .unwrap();
    assert_eq!(
        app.commit_plan(&prep2b.plan_token, "k-n4-commit-2b", false)
            .unwrap_err()
            .code,
        codes::STALE_PLAN
    );

    // 5. Disable mutation invalidates old prepared plan.
    let view2c = app.get_recurring_view(None, None).unwrap();
    let occ2c = &view2c.pending_occurrences[0];
    let prep3 = app
        .prepare_confirm_recurring_occurrence(ConfirmRecurringOccurrenceRequest {
            occurrence_id: occ2c.id.clone(),
            budget_ids_override: None,
            expected_revision: Some(view2c.revision),
            expected_rule_fingerprint: Some(occ2c.rule_fingerprint.clone()),
        })
        .unwrap();
    app.toggle_recurring_rule(&rule.id, false).unwrap();
    assert_eq!(
        app.commit_plan(&prep3.plan_token, "k-n4-commit-3", false)
            .unwrap_err()
            .code,
        codes::STALE_PLAN
    );
    assert_eq!(
        app.get_ledger_page(None, None, 20, 0).unwrap().total_count,
        0
    );

    // Refreshing & re-preparing with current rule fingerprint preserves the frozen Sep 22 snapshot (F03 Option A).
    let view3 = app.get_recurring_view(None, None).unwrap();
    let occ3 = &view3.pending_occurrences[0];
    assert_eq!(occ3.amount_cents, 1_000);
    let prep_ok = app
        .prepare_confirm_recurring_occurrence(ConfirmRecurringOccurrenceRequest {
            occurrence_id: occ3.id.clone(),
            budget_ids_override: None,
            expected_revision: Some(view3.revision),
            expected_rule_fingerprint: Some(occ3.rule_fingerprint.clone()),
        })
        .unwrap();
    app.commit_plan(&prep_ok.plan_token, "k-n4-commit-ok", false)
        .unwrap();
    let ledger = app.get_ledger_page(None, None, 20, 0).unwrap();
    assert_eq!(ledger.total_count, 1);
    assert_eq!(ledger.items[0].amount_cents, 1_000);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn h7_cross_day_cross_month_cross_year_maintenance_runs_consistently_from_any_entry() {
    for (entry_name, y1, m1, d1, y2, m2, d2) in [
        ("funds", 2026, 9, 22, 2026, 9, 23),
        ("ledger", 2026, 9, 30, 2026, 10, 1),
        ("stats", 2026, 12, 31, 2027, 1, 1),
        ("quick_entry", 2026, 9, 22, 2026, 9, 23),
    ] {
        let clock = Arc::new(AtomicI64::new(ts_shanghai(y1, m1, d1, 23, 59)));
        let (dir, app) = setup_app(&format!("h7-{entry_name}"), Arc::clone(&clock));
        let end_iso = format!("{y1:04}-{m1:02}-{d1:02}");
        let next_iso = format!("{y2:04}-{m2:02}-{d2:02}");

        let bp = app
            .prepare_create_budget(CreateBudgetRequest {
                name: "到期预算".into(),
                amount_yuan: "100.00".into(),
                start_date: end_iso.clone(),
                end_date: end_iso.clone(),
            })
            .unwrap();
        app.commit_plan(&bp.plan_token, "k-h7-b", false).unwrap();
        let pool_id = app.get_budgets_view().unwrap().budgets[0]
            .summary
            .pool_id
            .clone();
        let inc = app
            .prepare_income(IncomeRequest {
                amount_yuan: "50.00".into(),
                accounting_date: end_iso.clone(),
                category_id: None,
                allocations: vec![IncomeAllocationRequest {
                    target_pool_id: pool_id.clone(),
                    amount_yuan: "50.00".into(),
                }],
                note: "加餐".into(),
            })
            .unwrap();
        app.commit_plan(&inc.plan_token, "k-h7-inc", false).unwrap();
        app.create_recurring_rule(RecurringRuleRequest {
            name: "次日自动".into(),
            amount_yuan: "11.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: next_iso.clone(),
            category_id: None,
            budget_ids: vec![],
            note: "".into(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();

        // Warm same-day maintenance at 23:59.
        app.run_maintenance().unwrap();
        // Advance 2 minutes past midnight to 00:01 of next day/month/year.
        clock.store(ts_shanghai(y2, m2, d2, 0, 1), Ordering::Release);

        match entry_name {
            "funds" => {
                let fv = app.get_funds_view().unwrap();
                assert_eq!(fv.savings_balance_cents, 15_000);
            }
            "ledger" => {
                let lv = app.get_ledger_page(None, None, 20, 0).unwrap();
                assert_eq!(lv.total_count, 2);
            }
            "stats" => {
                let sv = app
                    .get_statistics_view(StatisticsRequest {
                        granularity: StatisticsGranularity::Month,
                        anchor_date: next_iso.clone(),
                        custom_start: None,
                        custom_end: None,
                    })
                    .unwrap();
                assert_eq!(sv.totals.gross_expense_cents, 1_100);
            }
            "quick_entry" => {
                let qe = app.get_quick_entry_meta(None).unwrap();
                assert_eq!(qe.budgets[0].balance_cents, 0);
            }
            _ => unreachable!(),
        }

        // Verify ALL views agree immediately after the single first read.
        let funds = app.get_funds_view().unwrap();
        let ledger = app.get_ledger_page(None, None, 20, 0).unwrap();
        let budgets = app.get_budgets_view().unwrap();
        assert_eq!(funds.savings_balance_cents, 15_000);
        assert_eq!(budgets.budgets[0].summary.balance_cents, 0);
        assert_eq!(budgets.budgets[0].summary.settled_carried_cents, 15_000);
        assert_eq!(ledger.total_count, 2);

        // Repeat refresh is strictly idempotent.
        let again = app.run_maintenance().unwrap();
        assert_eq!(again.recurring_recorded_count, 0);
        assert!(again.archived_budget_ids.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn h7_concurrent_post_midnight_reads_settle_and_catchup_once() {
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 23, 59)));
    let (dir, app) = setup_app("h7-concurrent", Arc::clone(&clock));
    let app = Arc::new(app);
    let bp = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "并发预算".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-09-22".into(),
            end_date: "2026-09-22".into(),
        })
        .unwrap();
    app.commit_plan(&bp.plan_token, "k-c-b", false).unwrap();
    app.create_recurring_rule(RecurringRuleRequest {
        name: "并发自动".into(),
        amount_yuan: "11.00".into(),
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: "2026-09-23".into(),
        category_id: None,
        budget_ids: vec![],
        note: "".into(),
        is_enabled: true,
        idempotency_key: None,
    })
    .unwrap();
    app.run_maintenance().unwrap();
    clock.store(ts_shanghai(2026, 9, 23, 0, 1), Ordering::Release);

    let mut handles = Vec::new();
    for i in 0..4 {
        let a = Arc::clone(&app);
        handles.push(thread::spawn(move || match i {
            0 => {
                a.get_funds_view().unwrap();
            }
            1 => {
                a.get_ledger_page(None, None, 20, 0).unwrap();
            }
            2 => {
                a.get_overview().unwrap();
            }
            _ => {
                a.get_recurring_view(None, None).unwrap();
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    assert_eq!(app.get_funds_view().unwrap().savings_balance_cents, 10_000);
    assert_eq!(
        app.get_ledger_page(None, None, 20, 0).unwrap().total_count,
        1
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn h3_ipc_budget_summaries_consistent_across_overview_budgets_quick_entry_and_recurring() {
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 15, 12, 0)));
    let (dir, app) = setup_app("h3-ipc-parity", Arc::clone(&clock));

    let bp = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "统一口径".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-09-01".into(),
            end_date: "2026-09-30".into(),
        })
        .unwrap();
    app.commit_plan(&bp.plan_token, "k-h3-b", false).unwrap();
    let b_sum = app.get_budgets_view().unwrap().budgets[0].summary.clone();

    let inc = app
        .prepare_income(IncomeRequest {
            amount_yuan: "50.00".into(),
            accounting_date: "2026-09-15".into(),
            category_id: None,
            allocations: vec![IncomeAllocationRequest {
                target_pool_id: b_sum.pool_id.clone(),
                amount_yuan: "50.00".into(),
            }],
            note: "追加".into(),
        })
        .unwrap();
    app.commit_plan(&inc.plan_token, "k-h3-inc", false).unwrap();

    let exp = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "20.00".into(),
            accounting_date: "2026-09-15".into(),
            category_id: None,
            budget_ids: vec![b_sum.id.clone()],
            note: "支出".into(),
        })
        .unwrap();
    app.commit_plan(&exp.plan_token, "k-h3-exp", false).unwrap();
    let exp_id = app
        .get_ledger_page(Some("expense".into()), None, 10, 0)
        .unwrap()
        .items[0]
        .id
        .clone();

    let rf = app
        .prepare_refund(RefundRequest {
            original_expense_id: exp_id,
            amount_yuan: "5.00".into(),
            accounting_date: "2026-09-15".into(),
            note: "退款".into(),
        })
        .unwrap();
    app.commit_plan(&rf.plan_token, "k-h3-ref", false).unwrap();

    let funds = app.get_funds_view().unwrap();
    let tr = app
        .prepare_transfer_funds(TransferFundsRequest {
            from_pool_id: b_sum.pool_id.clone(),
            to_pool_id: funds.savings_pool_id,
            amount_yuan: "10.00".into(),
        })
        .unwrap();
    app.commit_plan(&tr.plan_token, "k-h3-tr", false).unwrap();

    let ov = app.get_overview().unwrap();
    let bv = app.get_budgets_view().unwrap();
    let qe = app.get_quick_entry_meta(None).unwrap();
    let rv = app.get_recurring_view(None, None).unwrap();

    assert_eq!(rv.budgets[0], qe.budgets[0]);
    assert_eq!(rv.budgets[0], bv.budgets[0].summary);
    assert_eq!(rv.budgets[0], ov.active_budgets[0]);
    assert_eq!(rv.budgets[0].total_funded_cents, 14_000);
    assert_eq!(rv.budgets[0].spent_cents, 1_500);
    assert_eq!(rv.budgets[0].balance_cents, 12_500);

    let _ = fs::remove_dir_all(&dir);
}

fn reopen_app(dir: &Path, clock_val: Arc<AtomicI64>) -> AppComposition {
    let clk = Arc::clone(&clock_val);
    let app = AppComposition::new_with_platform(
        dir.to_path_buf(),
        Arc::new(move || clk.load(Ordering::Acquire)),
        Box::new(MockSecurityPlatform::new(
            BiometricAvailability::Unavailable,
        )),
        PBKDF2_MIN_ITERATIONS,
    );
    app.unlock_with_password("master-password-123").unwrap();
    app
}

#[test]
fn f01_create_recurring_rule_idempotency_auto_and_confirmation_e2e() {
    for mode in [
        RecurringExecutionMode::Automatic,
        RecurringExecutionMode::Confirmation,
    ] {
        let label = match mode {
            RecurringExecutionMode::Automatic => "f01-auto",
            RecurringExecutionMode::Confirmation => "f01-confirm",
        };
        let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
        let (dir, app) = setup_app(label, Arc::clone(&clock));

        let req = RecurringRuleRequest {
            name: "幂等订阅".into(),
            amount_yuan: "30.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: mode,
            start_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "idem".into(),
            is_enabled: true,
            idempotency_key: Some("k-f01-intent-1".into()),
        };
        let r1 = app.create_recurring_rule(req.clone()).unwrap();
        let r2 = app.create_recurring_rule(req.clone()).unwrap();
        assert_eq!(r1.id, r2.id);

        // Same key with different payload -> IDEMPOTENCY_CONFLICT.
        let mut diff = req.clone();
        diff.amount_yuan = "50.00".into();
        let err = app.create_recurring_rule(diff).unwrap_err();
        assert_eq!(err.code, codes::IDEMPOTENCY_CONFLICT);

        // Advance to Day 3 and reopen persisted ledger.
        clock.store(ts_shanghai(2026, 9, 24, 10, 0), Ordering::Release);
        drop(app);
        let app2 = reopen_app(&dir, Arc::clone(&clock));
        let view = app2.get_recurring_view(None, None).unwrap();
        assert_eq!(view.rules.len(), 1);
        if mode == RecurringExecutionMode::Automatic {
            let ledger = app2.get_ledger_page(None, None, 20, 0).unwrap();
            assert_eq!(ledger.total_count, 3);
            assert_eq!(ledger.totals.gross_expense_cents, 9_000);
        } else {
            assert_eq!(view.pending_total_count, 3);
        }

        // New key (closed & reopened create modal) allows creating a second identical rule.
        let mut req_new = req;
        req_new.idempotency_key = Some("k-f01-intent-2".into());
        let r3 = app2.create_recurring_rule(req_new).unwrap();
        assert_ne!(r3.id, r1.id);
        assert_eq!(app2.get_recurring_view(None, None).unwrap().rules.len(), 2);

        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn f01_create_recurring_rule_interrupted_after_db_commit_resumes_catchup() {
    for mode in [
        RecurringExecutionMode::Automatic,
        RecurringExecutionMode::Confirmation,
    ] {
        let label = match mode {
            RecurringExecutionMode::Automatic => "f01-interrupt-auto",
            RecurringExecutionMode::Confirmation => "f01-interrupt-confirm",
        };
        let now = ts_shanghai(2026, 9, 22, 12, 0);
        let clock = Arc::new(AtomicI64::new(now));
        let (dir, app) = setup_app(label, Arc::clone(&clock));
        drop(app);

        // Simulate crash strictly after `operations + recurring_rules` committed,
        // before `after_recurring_rule_saved` ran (0 occurrences, 0 transactions).
        let idem_key = "k-f01-crash-resume";
        let rule_id = format!(
            "rec-{}",
            &hash_command_fingerprint(&format!("rec:{idem_key}"))[..32]
        );
        let op_id = format!(
            "op-{}",
            &hash_command_fingerprint(&format!("op:{idem_key}"))[..32]
        );
        let template = RecurringRuleTemplate {
            amount_cents: 2_500,
            cadence: RecurringCadence::Daily,
            execution_mode: mode,
            start_date: LedgerDate::parse("2026-09-22").unwrap(),
            category_id: None,
            budget_ids: vec![],
            note: "resume".into(),
            paused_intervals: vec![],
            schedule_effective_from: None,
            history_segments: vec![],
            pending_snapshots: BTreeMap::new(),
        };
        let fp = hash_command_fingerprint(&recurring_rule_create_fingerprint_preimage(
            "崩溃续做",
            &template,
            true,
        ));
        let rule = RecurringRule {
            id: rule_id.clone(),
            name: "崩溃续做".into(),
            template,
            is_enabled: true,
            created_at: now,
            updated_at: now,
        };
        {
            let gen_store = GenerationStore::new(dir.clone());
            let (ptr, env) = gen_store.read_active_envelope().unwrap();
            let dek = env.unwrap_with_password("master-password-123").unwrap();
            let db_path = dir
                .join(GENERATIONS_DIR)
                .join(&ptr.generation_id)
                .join(DB_FILE_NAME);
            let db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
            let mut store = SqlCipherLedgerStore::from_database(db).unwrap();
            let outcome = store
                .create_recurring_rule_idempotent(&rule, &op_id, idem_key, &fp, now)
                .unwrap();
            assert!(!outcome.idempotent_replay);
            assert!(store
                .list_occurrence_keys_for_rule(&rule_id)
                .unwrap()
                .is_empty());
        }

        // Reopen AppComposition and retry with the exact same idempotency_key & payload.
        let app2 = reopen_app(&dir, Arc::clone(&clock));
        let retried = app2
            .create_recurring_rule(RecurringRuleRequest {
                name: "崩溃续做".into(),
                amount_yuan: "25.00".into(),
                cadence: RecurringCadence::Daily,
                execution_mode: mode,
                start_date: "2026-09-22".into(),
                category_id: None,
                budget_ids: vec![],
                note: "resume".into(),
                is_enabled: true,
                idempotency_key: Some(idem_key.into()),
            })
            .unwrap();
        assert_eq!(retried.id, rule_id);
        let view1 = app2.get_recurring_view(None, None).unwrap();
        assert_eq!(view1.rules.len(), 1);
        if mode == RecurringExecutionMode::Automatic {
            let l1 = app2.get_ledger_page(None, None, 20, 0).unwrap();
            assert_eq!(l1.total_count, 1);
            assert_eq!(l1.totals.gross_expense_cents, 2_500);
        } else {
            assert_eq!(view1.pending_total_count, 1);
        }

        // Advance to Day 3 -> total 3 entries/pending for the single rule.
        clock.store(ts_shanghai(2026, 9, 24, 10, 0), Ordering::Release);
        app2.run_maintenance().unwrap();
        let view3 = app2.get_recurring_view(None, None).unwrap();
        assert_eq!(view3.rules.len(), 1);
        if mode == RecurringExecutionMode::Automatic {
            let l3 = app2.get_ledger_page(None, None, 20, 0).unwrap();
            assert_eq!(l3.total_count, 3);
            assert_eq!(l3.totals.gross_expense_cents, 7_500);
        } else {
            assert_eq!(view3.pending_total_count, 3);
        }

        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn f02_x1_presettlement_and_history_segments_e2e() {
    // 1. Cross-midnight, cross-month, cross-year, and offline 3 days:
    //    compare direct edit-before-read vs read-funds-then-edit.
    let run_gap = |label: &str, start_ts: i64, end_ts: i64, start_date: &str, read_first: bool| {
        let clock = Arc::new(AtomicI64::new(start_ts));
        let (dir, app) = setup_app(label, Arc::clone(&clock));
        let rule = app
            .create_recurring_rule(RecurringRuleRequest {
                name: "日咖啡".into(),
                amount_yuan: "10.00".into(),
                cadence: RecurringCadence::Daily,
                execution_mode: RecurringExecutionMode::Automatic,
                start_date: start_date.into(),
                category_id: None,
                budget_ids: vec![],
                note: "old".into(),
                is_enabled: true,
                idempotency_key: Some("k-off".into()),
            })
            .unwrap();
        clock.store(end_ts, Ordering::Release);
        if read_first {
            let _ = app.get_funds_view().unwrap();
        }
        app.update_recurring_rule(UpdateRecurringRuleRequest {
            rule_id: rule.id,
            name: "日咖啡".into(),
            amount_yuan: "20.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: start_date.into(),
            category_id: None,
            budget_ids: vec![],
            note: "new".into(),
            is_enabled: true,
            backfill_past_due: false,
            confirmed_preview_digest: None,
        })
        .unwrap();
        drop(app);
        let app2 = reopen_app(&dir, Arc::clone(&clock));
        app2.run_maintenance().unwrap();
        let ledger = app2.get_ledger_page(None, None, 20, 0).unwrap();
        let mut rows: Vec<(String, i64, String)> = ledger
            .items
            .into_iter()
            .map(|t| (t.accounting_date.to_iso_string(), t.amount_cents, t.note))
            .collect();
        rows.sort();
        let _ = fs::remove_dir_all(&dir);
        rows
    };

    for (name, t1, t2, sdate, expected_len) in [
        (
            "midnight",
            ts_shanghai(2026, 9, 22, 23, 59),
            ts_shanghai(2026, 9, 23, 0, 1),
            "2026-09-22",
            2usize,
        ),
        (
            "month",
            ts_shanghai(2026, 9, 30, 23, 59),
            ts_shanghai(2026, 10, 1, 0, 1),
            "2026-09-30",
            2usize,
        ),
        (
            "year",
            ts_shanghai(2026, 12, 31, 23, 59),
            ts_shanghai(2027, 1, 1, 0, 1),
            "2026-12-31",
            2usize,
        ),
        (
            "offline3d",
            ts_shanghai(2026, 9, 22, 12, 0),
            ts_shanghai(2026, 9, 25, 9, 0),
            "2026-09-22",
            4usize,
        ),
    ] {
        let direct = run_gap(&format!("f02-{name}-direct"), t1, t2, sdate, false);
        let after_read = run_gap(&format!("f02-{name}-read"), t1, t2, sdate, true);
        assert_eq!(direct.len(), expected_len, "case {name}");
        assert_eq!(direct, after_read, "case {name}");
    }

    // 2. X1: Both `toggle_recurring_rule(false)` and edit-modal disable settle `< today` active day.
    for via_edit in [false, true] {
        let label = if via_edit { "x1-edit" } else { "x1-toggle" };
        let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
        let (dir, app) = setup_app(label, Arc::clone(&clock));
        let rule = app
            .create_recurring_rule(RecurringRuleRequest {
                name: "日停用".into(),
                amount_yuan: "3.00".into(),
                cadence: RecurringCadence::Daily,
                execution_mode: RecurringExecutionMode::Automatic,
                start_date: "2026-09-22".into(),
                category_id: None,
                budget_ids: vec![],
                note: "".into(),
                is_enabled: true,
                idempotency_key: None,
            })
            .unwrap();
        clock.store(ts_shanghai(2026, 9, 24, 9, 0), Ordering::Release);
        if via_edit {
            app.update_recurring_rule(UpdateRecurringRuleRequest {
                rule_id: rule.id.clone(),
                name: "日停用".into(),
                amount_yuan: "3.00".into(),
                cadence: RecurringCadence::Daily,
                execution_mode: RecurringExecutionMode::Automatic,
                start_date: "2026-09-22".into(),
                category_id: None,
                budget_ids: vec![],
                note: "".into(),
                is_enabled: false,
                backfill_past_due: false,
                confirmed_preview_digest: None,
            })
            .unwrap();
        } else {
            app.toggle_recurring_rule(&rule.id, false).unwrap();
        }
        drop(app);
        let app2 = reopen_app(&dir, Arc::clone(&clock));
        app2.run_maintenance().unwrap();
        let ledger = app2.get_ledger_page(None, None, 20, 0).unwrap();
        let mut dates: Vec<String> = ledger
            .items
            .into_iter()
            .map(|t| t.accounting_date.to_iso_string())
            .collect();
        dates.sort();
        assert_eq!(dates, vec!["2026-09-22", "2026-09-23"], "case {label}");
        let _ = fs::remove_dir_all(&dir);
    }

    // 3. 401-day rule: editing note preserves 35 out-of-window truncated dates & snapshot catchup.
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (dir, app) = setup_app("f02-401d", Arc::clone(&clock));
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let start_401 = today.add_days(-401).unwrap().to_iso_string();
    let rule = app
        .create_recurring_rule(RecurringRuleRequest {
            name: "超长确认".into(),
            amount_yuan: "10.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Confirmation,
            start_date: start_401.clone(),
            category_id: None,
            budget_ids: vec![],
            note: "old-401".into(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();
    let preview = app
        .preview_update_recurring_rule(PreviewUpdateRecurringRuleRequest {
            rule_id: rule.id.clone(),
            name: "超长确认".into(),
            amount_yuan: "10.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Confirmation,
            start_date: start_401.clone(),
            category_id: None,
            budget_ids: vec![],
            note: "new-401".into(),
            is_enabled: true,
        })
        .unwrap();
    assert_eq!(preview.backfill_candidate_count, 0);
    assert_eq!(preview.backfill_truncated_before_window_count, 35);
    app.update_recurring_rule(UpdateRecurringRuleRequest {
        rule_id: rule.id.clone(),
        name: "超长确认".into(),
        amount_yuan: "10.00".into(),
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Confirmation,
        start_date: start_401,
        category_id: None,
        budget_ids: vec![],
        note: "new-401".into(),
        is_enabled: true,
        backfill_past_due: false,
        confirmed_preview_digest: None,
    })
    .unwrap();
    let before_catchup = app.get_recurring_view(Some(30), Some(0)).unwrap();
    assert_eq!(before_catchup.rules[0].skipped_before_window_count, 35);
    let rep = app.catchup_recurring_rule_history(&rule.id).unwrap();
    assert_eq!(rep.recurring_pending_count, 35);
    drop(app);
    let app2 = reopen_app(&dir, Arc::clone(&clock));
    let after_catchup = app2.get_recurring_view(Some(30), Some(0)).unwrap();
    assert_eq!(after_catchup.pending_total_count, 402);
    assert_eq!(after_catchup.rules[0].skipped_before_window_count, 0);
    assert_eq!(after_catchup.pending_occurrences[0].note, "old-401");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn f03_frozen_pending_occurrence_snapshots_e2e_and_abacusb1_roundtrip() {
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (dir, app) = setup_app("f03-frozen", Arc::clone(&clock));

    let b1 = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "旧预算".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-09-01".into(),
            end_date: "2026-09-30".into(),
        })
        .unwrap();
    app.commit_plan(&b1.plan_token, "k-f03-b1", false).unwrap();
    let b2 = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "覆盖预算".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-09-01".into(),
            end_date: "2026-09-30".into(),
        })
        .unwrap();
    app.commit_plan(&b2.plan_token, "k-f03-b2", false).unwrap();
    let b_list = app.get_budgets_view().unwrap().budgets;
    let b_old_id = b_list
        .iter()
        .find(|b| b.summary.name == "旧预算")
        .unwrap()
        .summary
        .id
        .clone();
    let b_override_id = b_list
        .iter()
        .find(|b| b.summary.name == "覆盖预算")
        .unwrap()
        .summary
        .id
        .clone();

    let c_old = app
        .prepare_create_category(CreateCategoryRequest {
            name: "旧分类".into(),
        })
        .unwrap();
    app.commit_plan(&c_old.plan_token, "k-f03-cat-old", false)
        .unwrap();
    let c_new = app
        .prepare_create_category(CreateCategoryRequest {
            name: "新分类".into(),
        })
        .unwrap();
    app.commit_plan(&c_new.plan_token, "k-f03-cat-new", false)
        .unwrap();
    let cats = app.get_categories_view().unwrap().categories;
    let cat_old_id = cats.iter().find(|c| c.name == "旧分类").unwrap().id.clone();
    let cat_new_id = cats.iter().find(|c| c.name == "新分类").unwrap().id.clone();

    let rule = app
        .create_recurring_rule(RecurringRuleRequest {
            name: "云盘".into(),
            amount_yuan: "10.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Confirmation,
            start_date: "2026-09-20".into(),
            category_id: Some(cat_old_id.clone()),
            budget_ids: vec![b_old_id.clone()],
            note: "old".into(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();

    // Confirm Sep 21 before editing (mixed confirmed + pending state).
    let v0 = app.get_recurring_view(None, None).unwrap();
    assert_eq!(v0.pending_total_count, 3);
    let occ_21 = v0
        .pending_occurrences
        .iter()
        .find(|o| o.due_date == LedgerDate::parse("2026-09-21").unwrap())
        .unwrap();
    let p_21 = app
        .prepare_confirm_recurring_occurrence(ConfirmRecurringOccurrenceRequest {
            occurrence_id: occ_21.id.clone(),
            budget_ids_override: None,
            expected_revision: Some(v0.revision),
            expected_rule_fingerprint: Some(occ_21.rule_fingerprint.clone()),
        })
        .unwrap();
    app.commit_plan(&p_21.plan_token, "k-f03-c21", false)
        .unwrap();

    // Prepare Sep 20 before edit to verify N4 stale plan guard still fires.
    let v1 = app.get_recurring_view(None, None).unwrap();
    let occ_20 = v1
        .pending_occurrences
        .iter()
        .find(|o| o.due_date == LedgerDate::parse("2026-09-20").unwrap())
        .unwrap();
    let stale_prep = app
        .prepare_confirm_recurring_occurrence(ConfirmRecurringOccurrenceRequest {
            occurrence_id: occ_20.id.clone(),
            budget_ids_override: None,
            expected_revision: Some(v1.revision),
            expected_rule_fingerprint: Some(occ_20.rule_fingerprint.clone()),
        })
        .unwrap();

    // Edit rule to 50.00 / cat_new / "new" (effective Sep 23).
    app.update_recurring_rule(UpdateRecurringRuleRequest {
        rule_id: rule.id.clone(),
        name: "云盘".into(),
        amount_yuan: "50.00".into(),
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Confirmation,
        start_date: "2026-09-20".into(),
        category_id: Some(cat_new_id.clone()),
        budget_ids: vec![],
        note: "new".into(),
        is_enabled: true,
        backfill_past_due: false,
        confirmed_preview_digest: None,
    })
    .unwrap();

    let err_stale = app
        .commit_plan(&stale_prep.plan_token, "k-f03-stale", false)
        .unwrap_err();
    assert_eq!(err_stale.code, codes::STALE_PLAN);

    // Real ABACUSB1 backup & restore roundtrip.
    app.configure_backup_password("backup-pass-123").unwrap();
    let bkp_path = dir.join("f03.abacusbackup");
    app.create_manual_backup(bkp_path.to_str().unwrap(), None)
        .unwrap();
    let restore_dir = unique_dir("f03-restored");
    let app_restored = AppComposition::new_with_platform(
        restore_dir.clone(),
        Arc::new({
            let clk = Arc::clone(&clock);
            move || clk.load(Ordering::Acquire)
        }),
        Box::new(MockSecurityPlatform::new(
            BiometricAvailability::Unavailable,
        )),
        PBKDF2_MIN_ITERATIONS,
    );
    app_restored
        .restore_from_backup(
            bkp_path.to_str().unwrap(),
            "backup-pass-123",
            "master-password-123",
            false,
        )
        .unwrap();

    let vr = app_restored.get_recurring_view(None, None).unwrap();
    let p20 = vr
        .pending_occurrences
        .iter()
        .find(|o| o.due_date == LedgerDate::parse("2026-09-20").unwrap())
        .unwrap();
    assert_eq!(p20.amount_cents, 1_000);
    assert_eq!(p20.note, "old");
    assert_eq!(p20.category_id.as_deref(), Some(cat_old_id.as_str()));
    assert_eq!(p20.budget_ids, vec![b_old_id.clone()]);

    let p22 = vr
        .pending_occurrences
        .iter()
        .find(|o| o.due_date == LedgerDate::parse("2026-09-22").unwrap())
        .unwrap();
    assert_eq!(p22.amount_cents, 1_000);
    assert_eq!(p22.note, "old");
    assert_eq!(p22.category_id.as_deref(), Some(cat_old_id.as_str()));
    assert_eq!(p22.budget_ids, vec![b_old_id]);

    let r21 = vr
        .recent_occurrences
        .iter()
        .find(|o| o.due_date == LedgerDate::parse("2026-09-21").unwrap())
        .unwrap();
    assert_eq!(r21.amount_cents, 1_000);
    assert_eq!(r21.note, "old");
    assert_eq!(r21.category_id.as_deref(), Some(cat_old_id.as_str()));

    // Confirm Sep 20 with budget override -> records frozen 1,000 cents / cat_old / "old" against override budget.
    let prep_20 = app_restored
        .prepare_confirm_recurring_occurrence(ConfirmRecurringOccurrenceRequest {
            occurrence_id: p20.id.clone(),
            budget_ids_override: Some(vec![b_override_id.clone()]),
            expected_revision: Some(vr.revision),
            expected_rule_fingerprint: Some(p20.rule_fingerprint.clone()),
        })
        .unwrap();
    app_restored
        .commit_plan(&prep_20.plan_token, "k-f03-c20", false)
        .unwrap();
    let b_override_after = app_restored
        .get_budgets_view()
        .unwrap()
        .budgets
        .into_iter()
        .find(|b| b.summary.id == b_override_id)
        .unwrap()
        .summary;
    assert_eq!(b_override_after.spent_cents, 1_000);

    // Advance to Sep 23 -> new occurrence uses 5,000 cents / cat_new / "new".
    clock.store(ts_shanghai(2026, 9, 23, 9, 0), Ordering::Release);
    app_restored.run_maintenance().unwrap();
    let v_next = app_restored.get_recurring_view(None, None).unwrap();
    let p23 = v_next
        .pending_occurrences
        .iter()
        .find(|o| o.due_date == LedgerDate::parse("2026-09-23").unwrap())
        .unwrap();
    assert_eq!(p23.amount_cents, 5_000);
    assert_eq!(p23.note, "new");
    assert_eq!(p23.category_id.as_deref(), Some(cat_new_id.as_str()));

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&restore_dir);
}

#[test]
fn f04_unified_evaluator_reenable_and_preview_parity_e2e() {
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (dir, app) = setup_app("f04-parity", Arc::clone(&clock));

    let make_paused = |name: &str| {
        app.create_recurring_rule(RecurringRuleRequest {
            name: name.into(),
            amount_yuan: "10.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "p".into(),
            is_enabled: false,
            idempotency_key: None,
        })
        .unwrap()
    };
    let r_edit = make_paused("编辑启用");
    let r_toggle = make_paused("列表启用");

    // Edit both while paused: 10 -> 15 yuan.
    for r in [&r_edit, &r_toggle] {
        app.update_recurring_rule(UpdateRecurringRuleRequest {
            rule_id: r.id.clone(),
            name: r.name.clone(),
            amount_yuan: "15.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "p2".into(),
            is_enabled: false,
            backfill_past_due: false,
            confirmed_preview_digest: None,
        })
        .unwrap();
    }

    // Preview re-enable on edit page matches actual save & list toggle behavior (today 09-22).
    let prev = app
        .preview_update_recurring_rule(PreviewUpdateRecurringRuleRequest {
            rule_id: r_edit.id.clone(),
            name: r_edit.name.clone(),
            amount_yuan: "15.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "p2".into(),
            is_enabled: true,
        })
        .unwrap();
    assert_eq!(
        prev.default_effective_from,
        Some(LedgerDate::parse("2026-09-22").unwrap())
    );
    assert_eq!(
        prev.next_due_date_future_only,
        Some(LedgerDate::parse("2026-09-22").unwrap())
    );

    app.update_recurring_rule(UpdateRecurringRuleRequest {
        rule_id: r_edit.id.clone(),
        name: r_edit.name.clone(),
        amount_yuan: "15.00".into(),
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: "2026-09-22".into(),
        category_id: None,
        budget_ids: vec![],
        note: "p2".into(),
        is_enabled: true,
        backfill_past_due: false,
        confirmed_preview_digest: None,
    })
    .unwrap();
    app.toggle_recurring_rule(&r_toggle.id, true).unwrap();

    let ledger_today = app.get_ledger_page(None, None, 20, 0).unwrap();
    assert_eq!(ledger_today.total_count, 2);
    assert_eq!(ledger_today.totals.gross_expense_cents, 3_000);

    // R33: no-op preview matches card `next_due_date` (tomorrow 2026-09-23).
    let view = app.get_recurring_view(None, None).unwrap();
    let card_next = view
        .rules
        .iter()
        .find(|r| r.id == r_edit.id)
        .unwrap()
        .next_due_date;
    assert_eq!(card_next, Some(LedgerDate::parse("2026-09-23").unwrap()));
    let noop_prev = app
        .preview_update_recurring_rule(PreviewUpdateRecurringRuleRequest {
            rule_id: r_edit.id.clone(),
            name: r_edit.name.clone(),
            amount_yuan: "15.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "p2".into(),
            is_enabled: true,
        })
        .unwrap();
    assert_eq!(noop_prev.next_due_date_future_only, card_next);

    // Advance to next day -> 4 txs total (6,000 cents).
    clock.store(ts_shanghai(2026, 9, 23, 9, 0), Ordering::Release);
    app.run_maintenance().unwrap();
    let ledger_next = app.get_ledger_page(None, None, 20, 0).unwrap();
    assert_eq!(ledger_next.total_count, 4);
    assert_eq!(ledger_next.totals.gross_expense_cents, 6_000);

    // Next-day re-enable after paused edit (Sep 22 edit -> Sep 23 enable): Sep 22 NOT backfilled.
    clock.store(ts_shanghai(2026, 9, 22, 12, 0), Ordering::Release);
    let r_nd_edit = make_paused("隔日编辑启用");
    let r_nd_toggle = make_paused("隔日列表启用");
    for r in [&r_nd_edit, &r_nd_toggle] {
        app.update_recurring_rule(UpdateRecurringRuleRequest {
            rule_id: r.id.clone(),
            name: r.name.clone(),
            amount_yuan: "15.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "nd".into(),
            is_enabled: false,
            backfill_past_due: false,
            confirmed_preview_digest: None,
        })
        .unwrap();
    }
    clock.store(ts_shanghai(2026, 9, 23, 12, 0), Ordering::Release);
    let nd_prev = app
        .preview_update_recurring_rule(PreviewUpdateRecurringRuleRequest {
            rule_id: r_nd_edit.id.clone(),
            name: r_nd_edit.name.clone(),
            amount_yuan: "15.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "nd".into(),
            is_enabled: true,
        })
        .unwrap();
    assert_eq!(
        nd_prev.default_effective_from,
        Some(LedgerDate::parse("2026-09-23").unwrap())
    );
    assert_eq!(
        nd_prev.next_due_date_future_only,
        Some(LedgerDate::parse("2026-09-23").unwrap())
    );
    app.update_recurring_rule(UpdateRecurringRuleRequest {
        rule_id: r_nd_edit.id.clone(),
        name: r_nd_edit.name.clone(),
        amount_yuan: "15.00".into(),
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: "2026-09-22".into(),
        category_id: None,
        budget_ids: vec![],
        note: "nd".into(),
        is_enabled: true,
        backfill_past_due: false,
        confirmed_preview_digest: None,
    })
    .unwrap();
    app.toggle_recurring_rule(&r_nd_toggle.id, true).unwrap();
    let ledger_nd = app.get_ledger_page(None, None, 20, 0).unwrap();
    assert_eq!(ledger_nd.total_count, 6);
    assert_eq!(ledger_nd.totals.gross_expense_cents, 9_000);

    // Future start_date (> today) re-enable after paused edit.
    let r_future = app
        .create_recurring_rule(RecurringRuleRequest {
            name: "未来规则".into(),
            amount_yuan: "10.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-28".into(),
            category_id: None,
            budget_ids: vec![],
            note: "f".into(),
            is_enabled: false,
            idempotency_key: None,
        })
        .unwrap();
    let f_prev = app
        .preview_update_recurring_rule(PreviewUpdateRecurringRuleRequest {
            rule_id: r_future.id.clone(),
            name: "未来规则".into(),
            amount_yuan: "15.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-28".into(),
            category_id: None,
            budget_ids: vec![],
            note: "f2".into(),
            is_enabled: true,
        })
        .unwrap();
    assert_eq!(
        f_prev.default_effective_from,
        Some(LedgerDate::parse("2026-09-28").unwrap())
    );
    assert_eq!(
        f_prev.next_due_date_future_only,
        Some(LedgerDate::parse("2026-09-28").unwrap())
    );
    let f_saved = app
        .update_recurring_rule(UpdateRecurringRuleRequest {
            rule_id: r_future.id.clone(),
            name: "未来规则".into(),
            amount_yuan: "15.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-28".into(),
            category_id: None,
            budget_ids: vec![],
            note: "f2".into(),
            is_enabled: true,
            backfill_past_due: false,
            confirmed_preview_digest: None,
        })
        .unwrap();
    assert_eq!(
        f_saved.next_due_date,
        Some(LedgerDate::parse("2026-09-28").unwrap())
    );
    assert_eq!(
        app.get_ledger_page(None, None, 20, 0).unwrap().total_count,
        6
    );

    // Today pending vs today skipped: preview matches card `next_due_date`.
    let r_conf = app
        .create_recurring_rule(RecurringRuleRequest {
            name: "当日确认预览".into(),
            amount_yuan: "12.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Confirmation,
            start_date: "2026-09-23".into(),
            category_id: None,
            budget_ids: vec![],
            note: "c".into(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();
    let v_pend = app.get_recurring_view(None, None).unwrap();
    let pend_card_next = v_pend
        .rules
        .iter()
        .find(|r| r.id == r_conf.id)
        .unwrap()
        .next_due_date;
    assert_eq!(
        pend_card_next,
        Some(LedgerDate::parse("2026-09-23").unwrap())
    );
    let pend_prev = app
        .preview_update_recurring_rule(PreviewUpdateRecurringRuleRequest {
            rule_id: r_conf.id.clone(),
            name: "当日确认预览".into(),
            amount_yuan: "12.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Confirmation,
            start_date: "2026-09-23".into(),
            category_id: None,
            budget_ids: vec![],
            note: "c".into(),
            is_enabled: true,
        })
        .unwrap();
    assert_eq!(pend_prev.next_due_date_future_only, pend_card_next);

    let occ_id = v_pend
        .pending_occurrences
        .iter()
        .find(|o| o.rule_id == r_conf.id)
        .unwrap()
        .id
        .clone();
    app.skip_recurring_occurrence(&occ_id).unwrap();
    let v_skip = app.get_recurring_view(None, None).unwrap();
    let skip_card_next = v_skip
        .rules
        .iter()
        .find(|r| r.id == r_conf.id)
        .unwrap()
        .next_due_date;
    assert_eq!(
        skip_card_next,
        Some(LedgerDate::parse("2026-09-24").unwrap())
    );
    let skip_prev = app
        .preview_update_recurring_rule(PreviewUpdateRecurringRuleRequest {
            rule_id: r_conf.id,
            name: "当日确认预览".into(),
            amount_yuan: "12.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Confirmation,
            start_date: "2026-09-23".into(),
            category_id: None,
            budget_ids: vec![],
            note: "c".into(),
            is_enabled: true,
        })
        .unwrap();
    assert_eq!(skip_prev.next_due_date_future_only, skip_card_next);

    let _ = fs::remove_dir_all(&dir);
}
