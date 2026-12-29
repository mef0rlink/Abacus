use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::{BiometricAvailability, ReminderKind, SecuritySettings, ThemeMode};
use abacus_core::codes;
use abacus_core::domain::{LedgerDate, RecurringCadence, RecurringExecutionMode};
use abacus_data::{MockSecurityPlatform, PBKDF2_MIN_ITERATIONS};
use abacus_desktop::composition::{
    AppComposition, CompleteOnboardingRequest, CreateBudgetRequest, ExpenseRequest,
    RecurringRuleRequest, RefundRequest, RestoreTrashGroupRequest, SoftDeleteBudgetRequest,
    SoftDeleteTransactionRequest, UpdateBudgetRequest, UpdateRecurringRuleRequest,
    UpdateTransactionPayloadRequest, UpdateTransactionRequest,
};
use abacus_desktop::reminder_scheduler::{RecordingToastNotifier, ReminderScheduler};
use abacus_desktop::windows_hooks::{
    should_minimize_to_tray_on_close, DesktopHooksHandle, DesktopHooksStatus,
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
        "abacus-r-batch2-ipc-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn setup_app(
    label: &str,
    clock_val: Arc<AtomicI64>,
    bio: BiometricAvailability,
) -> (PathBuf, AppComposition) {
    let dir = unique_dir(label);
    let clk = Arc::clone(&clock_val);
    let app = AppComposition::new_with_platform(
        dir.clone(),
        Arc::new(move || clk.load(Ordering::Acquire)),
        Box::new(MockSecurityPlatform::new(bio)),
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
fn r12_disable_and_reenable_does_not_backfill_paused_days_while_offline_does() {
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 10, 10, 0)));
    let (_dir, app) = setup_app(
        "r12",
        Arc::clone(&clock),
        BiometricAvailability::Unavailable,
    );

    // Create daily automatic rule starting Sep 10
    let rule = app
        .create_recurring_rule(RecurringRuleRequest {
            name: "午餐".into(),
            amount_yuan: "20.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-10".into(),
            category_id: None,
            budget_ids: vec![],
            note: "日常".into(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();

    // Sep 10 recorded
    assert_eq!(
        app.get_ledger_page(None, None, 30, 0).unwrap().total_count,
        1
    );

    // Disable on Sep 11
    clock.store(ts_shanghai(2026, 9, 11, 10, 0), Ordering::Release);
    app.toggle_recurring_rule(&rule.id, false).unwrap();

    // Advance 3 days while disabled -> re-enable on Sep 14
    clock.store(ts_shanghai(2026, 9, 14, 10, 0), Ordering::Release);
    app.toggle_recurring_rule(&rule.id, true).unwrap();

    // Paused days (Sep 11, 12, 13) MUST NOT be silently backfilled; only Sep 10 and Sep 14 exist.
    let ledger = app.get_ledger_page(None, None, 30, 0).unwrap();
    let dates: Vec<String> = ledger
        .items
        .iter()
        .map(|t| t.accounting_date.to_iso_string())
        .collect();
    assert_eq!(dates, vec!["2026-09-14", "2026-09-10"]);

    // Now simulate normal offline gap (rule stays enabled) to Sep 17
    clock.store(ts_shanghai(2026, 9, 17, 10, 0), Ordering::Release);
    app.run_maintenance().unwrap();
    let ledger2 = app.get_ledger_page(None, None, 30, 0).unwrap();
    let dates2: Vec<String> = ledger2
        .items
        .iter()
        .map(|t| t.accounting_date.to_iso_string())
        .collect();
    assert_eq!(
        dates2,
        vec![
            "2026-09-17",
            "2026-09-16",
            "2026-09-15",
            "2026-09-14",
            "2026-09-10"
        ]
    );
}

#[test]
fn r13_r14_r21_recurring_snapshot_atomic_skip_and_edit_enable_parity() {
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (_dir, app) = setup_app(
        "r13-14-21",
        Arc::clone(&clock),
        BiometricAvailability::Unavailable,
    );

    // R13: Create enabled automatic rule for 10 yuan, then edit to 50 yuan
    let auto_rule = app
        .create_recurring_rule(RecurringRuleRequest {
            name: "音乐订阅".into(),
            amount_yuan: "10.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "原备注".into(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();
    app.update_recurring_rule(UpdateRecurringRuleRequest {
        rule_id: auto_rule.id.clone(),
        name: "音乐订阅".into(),
        amount_yuan: "50.00".into(),
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: "2026-09-22".into(),
        category_id: None,
        budget_ids: vec![],
        note: "新备注".into(),
        is_enabled: true,
        backfill_past_due: false,
        confirmed_preview_digest: None,
    })
    .unwrap();
    let rec_view = app.get_recurring_view(None, None).unwrap();
    assert_eq!(rec_view.recent_occurrences.len(), 1);
    assert_eq!(rec_view.recent_occurrences[0].amount_cents, 1_000);
    assert_eq!(rec_view.recent_occurrences[0].note, "原备注");

    // R14: Prepare confirm plan, then skip occurrence, then stale confirm MUST fail with no tx added
    let conf_rule = app
        .create_recurring_rule(RecurringRuleRequest {
            name: "网盘".into(),
            amount_yuan: "30.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Confirmation,
            start_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "".into(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();
    let view = app.get_recurring_view(None, None).unwrap();
    let occ_id = view
        .pending_occurrences
        .iter()
        .find(|o| o.rule_id == conf_rule.id)
        .unwrap()
        .id
        .clone();
    let prepared = app
        .prepare_confirm_recurring_occurrence(
            abacus_desktop::composition::ConfirmRecurringOccurrenceRequest {
                occurrence_id: occ_id.clone(),
                budget_ids_override: None,
                expected_revision: None,
                expected_rule_fingerprint: None,
            },
        )
        .unwrap();
    app.skip_recurring_occurrence(&occ_id).unwrap();
    let err = app
        .commit_plan(&prepared.plan_token, "k-stale-occ", false)
        .unwrap_err();
    assert_eq!(err.code, codes::RECURRING_OCCURRENCE_ALREADY_PROCESSED);
    // Only the 10.00 auto-rule transaction exists
    assert_eq!(
        app.get_ledger_page(None, None, 30, 0).unwrap().total_count,
        1
    );

    // R21: Create two identical disabled rules due today; enable one via toggle_recurring_rule
    // and one via update_recurring_rule -> both produce identical recorded entries today.
    let toggle_rule = app
        .create_recurring_rule(RecurringRuleRequest {
            name: "报刊-列表启用".into(),
            amount_yuan: "15.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "报刊".into(),
            is_enabled: false,
            idempotency_key: None,
        })
        .unwrap();
    let edit_rule = app
        .create_recurring_rule(RecurringRuleRequest {
            name: "报刊-编辑启用".into(),
            amount_yuan: "15.00".into(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-22".into(),
            category_id: None,
            budget_ids: vec![],
            note: "报刊".into(),
            is_enabled: false,
            idempotency_key: None,
        })
        .unwrap();
    assert_eq!(
        app.get_ledger_page(None, None, 30, 0).unwrap().total_count,
        1
    );
    app.toggle_recurring_rule(&toggle_rule.id, true).unwrap();
    assert_eq!(
        app.get_ledger_page(None, None, 30, 0).unwrap().total_count,
        2
    );
    app.update_recurring_rule(UpdateRecurringRuleRequest {
        rule_id: edit_rule.id.clone(),
        name: "报刊-编辑启用".into(),
        amount_yuan: "15.00".into(),
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: "2026-09-22".into(),
        category_id: None,
        budget_ids: vec![],
        note: "报刊".into(),
        is_enabled: true,
        backfill_past_due: false,
        confirmed_preview_digest: None,
    })
    .unwrap();
    assert_eq!(
        app.get_ledger_page(None, None, 30, 0).unwrap().total_count,
        3
    );
    let rec_after = app.get_recurring_view(None, None).unwrap();
    let toggle_occ = rec_after
        .recent_occurrences
        .iter()
        .find(|o| o.rule_id == toggle_rule.id)
        .unwrap();
    let edit_occ = rec_after
        .recent_occurrences
        .iter()
        .find(|o| o.rule_id == edit_rule.id)
        .unwrap();
    assert_eq!(toggle_occ.status, edit_occ.status);
    assert_eq!(toggle_occ.amount_cents, edit_occ.amount_cents);
    assert_eq!(toggle_occ.due_date, edit_occ.due_date);
}

#[test]
fn r17_auto_backup_retries_within_same_unlock_after_directory_recovery() {
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 22, 15)));
    let (dir, app) = setup_app(
        "r17",
        Arc::clone(&clock),
        BiometricAvailability::Unavailable,
    );
    let backup_dir = dir.join("missing-backups");

    app.configure_backup_password("backup-pw-123").unwrap();
    let mut settings = app.get_security_settings().unwrap().settings;
    settings.automatic_backup = true;
    settings.backup_directory = Some(backup_dir.to_string_lossy().into_owned());
    settings.backup_hour = 22;
    settings.backup_minute = 0;
    // Enabled before 22:00 so 22:15 is due immediately
    settings.automatic_backup_enabled_at = Some(ts_shanghai(2026, 9, 22, 9, 0));
    app.update_security_settings(settings).unwrap();

    // Run maintenance while directory does NOT exist
    app.run_maintenance().unwrap();
    let sec1 = app.get_security_settings().unwrap();
    assert!(sec1.auto_backup_pending_retry);
    assert!(sec1.auto_backup_last_error.is_some());
    assert!(sec1.settings.last_backup_at.is_none());

    // Restore directory inside the SAME unlock session and refresh foreground view
    fs::create_dir_all(&backup_dir).unwrap();
    let _ = app.get_overview().unwrap();

    let sec2 = app.get_security_settings().unwrap();
    assert!(!sec2.auto_backup_pending_retry);
    assert!(sec2.auto_backup_last_error.is_none());
    assert!(sec2.settings.last_backup_at.is_some());
    assert_eq!(
        app.list_directory_backups(&backup_dir.to_string_lossy())
            .unwrap()
            .len(),
        1
    );

    // Another refresh does NOT create a duplicate backup
    let _ = app.get_overview().unwrap();
    assert_eq!(
        app.list_directory_backups(&backup_dir.to_string_lossy())
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn r18_locked_scheduler_crossing_midnight_resets_has_record_today() {
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 20, 0)));
    let notifier = Arc::new(RecordingToastNotifier::default());
    let clk_clone = Arc::clone(&clock);
    let scheduler = ReminderScheduler::new(
        notifier.clone(),
        Arc::new(move || clk_clone.load(Ordering::Acquire)),
    );

    let settings = SecuritySettings {
        empty_day_reminder_enabled: true,
        reminder_hour: 21,
        reminder_minute: 0,
        ..SecuritySettings::default()
    };
    // Recorded on Sep 22
    scheduler.sync_from_ledger(settings, true);
    assert!(scheduler.status().has_record_today);

    // Advance clock to Sep 23 21:01 while locked (no DB sync)
    clock.store(ts_shanghai(2026, 9, 23, 21, 1), Ordering::Release);
    assert!(!scheduler.status().has_record_today);
    let due = scheduler.evaluate_due_now();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].kind, ReminderKind::EmptyDayOnly);
    assert_eq!(notifier.events().len(), 1);
}

#[test]
fn r19_expired_budget_settles_immediately_after_same_day_maintenance() {
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (_dir, app) = setup_app(
        "r19",
        Arc::clone(&clock),
        BiometricAvailability::Unavailable,
    );

    // Daily maintenance has already run for 2026-09-22
    app.run_maintenance().unwrap();
    assert_eq!(app.get_funds_view().unwrap().savings_balance_cents, 0);

    // Case A: create already-expired budget (100 yuan) -> immediately settles to savings
    let p_create = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "过期预算".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-09-01".into(),
            end_date: "2026-09-10".into(),
        })
        .unwrap();
    app.commit_plan(&p_create.plan_token, "k-b-exp", false)
        .unwrap();
    assert_eq!(app.get_funds_view().unwrap().savings_balance_cents, 10_000);

    // Case B: update active budget end_date into the past -> immediately settles to savings
    let p_active = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "活动预算".into(),
            amount_yuan: "50.00".into(),
            start_date: "2026-09-01".into(),
            end_date: "2026-09-30".into(),
        })
        .unwrap();
    app.commit_plan(&p_active.plan_token, "k-b-act", false)
        .unwrap();
    let active_id = app
        .get_budgets_view()
        .unwrap()
        .budgets
        .into_iter()
        .find(|b| b.summary.name == "活动预算")
        .unwrap()
        .summary
        .id;
    let p_upd = app
        .prepare_update_budget(UpdateBudgetRequest {
            budget_id: active_id,
            name: "活动预算".into(),
            amount_yuan: "50.00".into(),
            start_date: "2026-09-01".into(),
            end_date: "2026-09-15".into(),
            unlink_out_of_range_expense_ids: vec![],
            confirm_keep_out_of_range_expenses: false,
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&p_upd.plan_token, "k-b-upd-exp", false)
        .unwrap();
    assert_eq!(app.get_funds_view().unwrap().savings_balance_cents, 15_000);

    // Case C: restore deleted expired budget (with 0 remaining balance, never settled before expiry)
    // -> immediately archives & settles, and subsequent 30 yuan refund immediately carries to savings.
    clock.store(ts_shanghai(2026, 9, 10, 12, 0), Ordering::Release);
    let p_spent_b = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "删前未结算预算".into(),
            amount_yuan: "100.00".into(),
            start_date: "2026-09-01".into(),
            end_date: "2026-09-20".into(),
        })
        .unwrap();
    app.commit_plan(&p_spent_b.plan_token, "k-b-spent", false)
        .unwrap();
    let spent_bid = app
        .get_budgets_view()
        .unwrap()
        .budgets
        .into_iter()
        .find(|b| b.summary.name == "删前未结算预算")
        .unwrap()
        .summary
        .id;
    let p_full_exp = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "100.00".into(),
            accounting_date: "2026-09-10".into(),
            category_id: None,
            budget_ids: vec![spent_bid.clone()],
            note: "全额消费".into(),
        })
        .unwrap();
    app.commit_plan(&p_full_exp.plan_token, "k-full-exp", false)
        .unwrap();
    let full_exp_id = app.get_ledger_page(None, None, 30, 0).unwrap().items[0]
        .id
        .clone();
    let p_del_spent = app
        .prepare_soft_delete_budget(SoftDeleteBudgetRequest {
            budget_id: spent_bid.clone(),
            expected_revision: None,
            evacuate_to_pool_id: None,
        })
        .unwrap();
    app.commit_plan(&p_del_spent.plan_token, "k-b-del-spent", false)
        .unwrap();

    // Advance clock to Sep 22 and run maintenance BEFORE restoring the expired budget
    clock.store(ts_shanghai(2026, 9, 22, 12, 0), Ordering::Release);
    app.run_maintenance().unwrap();
    let grp_id = app.get_trash_view().unwrap().groups[0].group_id.clone();
    let p_rest = app
        .prepare_restore_trash_group(RestoreTrashGroupRequest {
            group_id: grp_id,
            replacement_selections: vec![],
            expected_revision: None,
            unlink_deleted_budgets: false,
        })
        .unwrap();
    app.commit_plan(&p_rest.plan_token, "k-b-rest", false)
        .unwrap();
    let restored_b = app
        .get_budgets_view()
        .unwrap()
        .budgets
        .into_iter()
        .find(|b| b.summary.id == spent_bid)
        .unwrap();
    assert_eq!(
        restored_b.summary.status,
        abacus_core::domain::BudgetStatus::Archived
    );

    // Subsequent refund of 30 yuan carries immediately into savings (150 + 30 = 180 yuan)
    let p_rf = app
        .prepare_refund(RefundRequest {
            original_expense_id: full_exp_id,
            amount_yuan: "30.00".into(),
            accounting_date: "2026-09-12".into(),
            note: "部分退款".into(),
        })
        .unwrap();
    app.commit_plan(&p_rf.plan_token, "k-rf-restored", false)
        .unwrap();
    assert_eq!(app.get_funds_view().unwrap().savings_balance_cents, 18_000);

    // Re-running maintenance never double-settles
    app.run_maintenance().unwrap();
    assert_eq!(app.get_funds_view().unwrap().savings_balance_cents, 18_000);
}

#[test]
fn r20_e2e_preview_restore_refund_blocks_date_order_and_cap() {
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (_dir, app) = setup_app(
        "r20",
        Arc::clone(&clock),
        BiometricAvailability::Unavailable,
    );

    let p_exp = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "100.00".into(),
            accounting_date: "2026-09-10".into(),
            category_id: None,
            budget_ids: vec![],
            note: "原支出".into(),
        })
        .unwrap();
    app.commit_plan(&p_exp.plan_token, "k-e", false).unwrap();
    let exp_id = app.get_ledger_page(None, None, 30, 0).unwrap().items[0]
        .id
        .clone();

    let p_ref = app
        .prepare_refund(RefundRequest {
            original_expense_id: exp_id.clone(),
            amount_yuan: "60.00".into(),
            accounting_date: "2026-09-12".into(),
            note: "退款".into(),
        })
        .unwrap();
    app.commit_plan(&p_ref.plan_token, "k-r1", false).unwrap();
    let ref_id = app
        .get_ledger_page(None, None, 30, 0)
        .unwrap()
        .items
        .into_iter()
        .find(|t| t.kind == abacus_core::domain::TransactionKind::Refund)
        .unwrap()
        .id;

    let p_del = app
        .prepare_soft_delete_transaction(SoftDeleteTransactionRequest {
            transaction_id: ref_id,
            replacement_selections: vec![],
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&p_del.plan_token, "k-del-r", false)
        .unwrap();
    let grp_id = app.get_trash_view().unwrap().groups[0].group_id.clone();

    // Date violation
    let p_upd = app
        .prepare_update_transaction(UpdateTransactionRequest {
            transaction_id: exp_id.clone(),
            payload: UpdateTransactionPayloadRequest::Expense {
                amount_yuan: "100.00".into(),
                accounting_date: "2026-09-15".into(),
                category_id: None,
                budget_ids: vec![],
                note: "原支出".into(),
            },
            replacement_selections: vec![],
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&p_upd.plan_token, "k-upd-e", false)
        .unwrap();
    assert!(
        !app.preview_restore_trash_group(grp_id.clone())
            .unwrap()
            .is_feasible
    );

    // Move original expense back to Sep 10, then exhaust cap with a new 80 yuan refund
    let p_upd_back = app
        .prepare_update_transaction(UpdateTransactionRequest {
            transaction_id: exp_id.clone(),
            payload: UpdateTransactionPayloadRequest::Expense {
                amount_yuan: "100.00".into(),
                accounting_date: "2026-09-10".into(),
                category_id: None,
                budget_ids: vec![],
                note: "原支出".into(),
            },
            replacement_selections: vec![],
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&p_upd_back.plan_token, "k-upd-back", false)
        .unwrap();
    let p_ref2 = app
        .prepare_refund(RefundRequest {
            original_expense_id: exp_id,
            amount_yuan: "80.00".into(),
            accounting_date: "2026-09-14".into(),
            note: "新退款".into(),
        })
        .unwrap();
    app.commit_plan(&p_ref2.plan_token, "k-r2", false).unwrap();
    assert!(!app.preview_restore_trash_group(grp_id).unwrap().is_feasible);
}

#[test]
fn r25_restore_aligns_windows_hello_setting_with_local_credential() {
    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let dir_src = unique_dir("r25-src");
    let backup_path = dir_src.join("src.abacusbackup");

    // Source ledger has Windows Hello ENABLED
    let src_app = AppComposition::new_with_platform(
        dir_src.clone(),
        {
            let c = Arc::clone(&clock);
            Arc::new(move || c.load(Ordering::Acquire))
        },
        Box::new(MockSecurityPlatform::new(BiometricAvailability::Available)),
        PBKDF2_MIN_ITERATIONS,
    );
    let rk = src_app.generate_onboarding_recovery_key();
    src_app
        .complete_onboarding(CompleteOnboardingRequest {
            password: "master-password-123".into(),
            recovery_key: rk,
            enable_windows_hello: true,
            theme: ThemeMode::System,
            daily_reminder_enabled: false,
            empty_day_reminder_enabled: false,
            reminder_hour: 21,
            reminder_minute: 0,
            first_budget: None,
        })
        .unwrap();
    assert!(
        src_app
            .get_security_settings()
            .unwrap()
            .settings
            .windows_hello_enabled
    );
    src_app
        .create_manual_backup(&backup_path.to_string_lossy(), Some("backup-pw-123".into()))
        .unwrap();

    // Case 1: Backup ON, Restore with enable_windows_hello = false -> setting becomes false
    let dir_off = unique_dir("r25-off");
    let app_off = AppComposition::new_with_platform(
        dir_off.clone(),
        {
            let c = Arc::clone(&clock);
            Arc::new(move || c.load(Ordering::Acquire))
        },
        Box::new(MockSecurityPlatform::new(BiometricAvailability::Available)),
        PBKDF2_MIN_ITERATIONS,
    );
    let res_off = app_off
        .restore_from_backup(
            &backup_path.to_string_lossy(),
            "backup-pw-123",
            "new-master-123",
            false,
        )
        .unwrap();
    assert!(
        !app_off
            .get_security_settings()
            .unwrap()
            .settings
            .windows_hello_enabled
    );
    assert!(!res_off.bootstrap.unlock_flow.biometric_enabled);
    app_off.lock_session().unwrap();
    assert!(!app_off.bootstrap().unwrap().unlock_flow.biometric_enabled);
    assert!(
        app_off
            .unlock_with_password("new-master-123")
            .unwrap()
            .unlocked
    );
    assert!(
        !app_off
            .get_security_settings()
            .unwrap()
            .settings
            .windows_hello_enabled
    );

    // Case 2: Backup ON, Restore on device with biometric UNAVAILABLE -> setting becomes false
    let dir_unavail = unique_dir("r25-unavail");
    let app_unavail = AppComposition::new_with_platform(
        dir_unavail,
        {
            let c = Arc::clone(&clock);
            Arc::new(move || c.load(Ordering::Acquire))
        },
        Box::new(MockSecurityPlatform::new(
            BiometricAvailability::Unavailable,
        )),
        PBKDF2_MIN_ITERATIONS,
    );
    let res_unavail = app_unavail
        .restore_from_backup(
            &backup_path.to_string_lossy(),
            "backup-pw-123",
            "new-master-123",
            true,
        )
        .unwrap();
    assert!(
        !app_unavail
            .get_security_settings()
            .unwrap()
            .settings
            .windows_hello_enabled
    );
    assert!(!res_unavail.bootstrap.unlock_flow.biometric_enabled);
    app_unavail.lock_session().unwrap();
    assert!(
        !app_unavail
            .bootstrap()
            .unwrap()
            .unlock_flow
            .biometric_enabled
    );
    assert!(
        app_unavail
            .unlock_with_password("new-master-123")
            .unwrap()
            .unlocked
    );
    assert!(
        !app_unavail
            .get_security_settings()
            .unwrap()
            .settings
            .windows_hello_enabled
    );

    // Case 3: Restore with Hello OFF backup and enable_windows_hello = true on capable device -> setting becomes true
    let backup_off_path = dir_off.join("off.abacusbackup");
    app_off
        .create_manual_backup(
            &backup_off_path.to_string_lossy(),
            Some("backup-pw-123".into()),
        )
        .unwrap();
    let dir_on = unique_dir("r25-on");
    let app_on = AppComposition::new_with_platform(
        dir_on.clone(),
        {
            let c = Arc::clone(&clock);
            Arc::new(move || c.load(Ordering::Acquire))
        },
        Box::new(MockSecurityPlatform::new(BiometricAvailability::Available)),
        PBKDF2_MIN_ITERATIONS,
    );
    let res_on = app_on
        .restore_from_backup(
            &backup_off_path.to_string_lossy(),
            "backup-pw-123",
            "new-master-123",
            true,
        )
        .unwrap();
    assert!(
        app_on
            .get_security_settings()
            .unwrap()
            .settings
            .windows_hello_enabled
    );
    assert!(res_on.bootstrap.unlock_flow.biometric_enabled);
    app_on.lock_session().unwrap();
    assert!(app_on.bootstrap().unwrap().unlock_flow.biometric_enabled);
    assert!(
        app_on
            .unlock_with_password("new-master-123")
            .unwrap()
            .unlocked
    );
    assert!(
        app_on
            .get_security_settings()
            .unwrap()
            .settings
            .windows_hello_enabled
    );
}

#[test]
fn r29_r30_tray_status_guard_and_cold_start_hotkey_deferred() {
    assert!(!should_minimize_to_tray_on_close(
        true,
        &DesktopHooksStatus {
            supported: true,
            tray_active: false,
            hotkey_active: false,
            session_lock_listener_active: true,
            tray_error: Some("tray failed".into()),
            hotkey_error: None,
            session_lock_error: None,
        }
    ));
    assert!(should_minimize_to_tray_on_close(
        true,
        &DesktopHooksStatus {
            supported: true,
            tray_active: true,
            hotkey_active: false,
            session_lock_listener_active: true,
            tray_error: None,
            hotkey_error: None,
            session_lock_error: None,
        }
    ));

    let clock = Arc::new(AtomicI64::new(ts_shanghai(2026, 9, 22, 12, 0)));
    let (dir, app) = setup_app(
        "r30",
        Arc::clone(&clock),
        BiometricAvailability::Unavailable,
    );
    let mut s = app.get_security_settings().unwrap().settings;
    s.global_hotkey_enabled = false;
    app.update_security_settings(s).unwrap();
    drop(app);

    // Cold start before unlock: effective_hotkey_enabled() MUST be false
    let cold = AppComposition::new_with_platform(
        dir,
        {
            let c = Arc::clone(&clock);
            Arc::new(move || c.load(Ordering::Acquire))
        },
        Box::new(MockSecurityPlatform::new(
            BiometricAvailability::Unavailable,
        )),
        PBKDF2_MIN_ITERATIONS,
    );
    cold.set_desktop_hooks(DesktopHooksHandle::new_with_status(DesktopHooksStatus {
        supported: true,
        tray_active: false,
        hotkey_active: false,
        session_lock_listener_active: false,
        tray_error: Some("unavailable".into()),
        hotkey_error: None,
        session_lock_error: None,
    }));
    assert!(!cold.effective_hotkey_enabled());
    assert!(!cold.should_minimize_to_tray_on_close());

    // After unlock: stays false because user disabled it
    let res = cold.unlock_with_password("master-password-123").unwrap();
    assert!(res.unlocked);
    assert!(!cold.effective_hotkey_enabled());

    // Positive control: re-enable hotkey -> cold start stays false while locked, becomes true after unlock
    let mut s2 = cold.get_security_settings().unwrap().settings;
    s2.global_hotkey_enabled = true;
    cold.update_security_settings(s2).unwrap();
    let cold_dir = cold.data_dir().to_path_buf();
    drop(cold);

    let cold_on = AppComposition::new_with_platform(
        cold_dir,
        {
            let c = Arc::clone(&clock);
            Arc::new(move || c.load(Ordering::Acquire))
        },
        Box::new(MockSecurityPlatform::new(
            BiometricAvailability::Unavailable,
        )),
        PBKDF2_MIN_ITERATIONS,
    );
    assert!(!cold_on.effective_hotkey_enabled());
    let res_on = cold_on.unlock_with_password("master-password-123").unwrap();
    assert!(res_on.unlocked);
    assert!(cold_on.effective_hotkey_enabled());
}
