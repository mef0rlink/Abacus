use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use abacus_core::application::ThemeMode;
use abacus_core::codes;
use abacus_core::domain::{LedgerDate, RecurringCadence, RecurringExecutionMode};
use abacus_data::{generate_uuid_v4, MockSecurityPlatform, PBKDF2_MIN_ITERATIONS};
use abacus_desktop::composition::{
    AppComposition, CompleteOnboardingRequest, ConfirmRecurringOccurrenceRequest,
    CreateBudgetRequest, ExpenseRequest, IncomeAllocationRequest, IncomeRequest,
    RecurringRuleRequest, RefundRequest, UpdateBudgetRequest,
};
use abacus_desktop::reminder_scheduler::RecordingToastNotifier;
use abacus_desktop::theme_icons::render_theme_rgba;
use abacus_desktop::windows_hooks::SingleInstanceGuard;

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", generate_uuid_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ts_shanghai(date: &str, hour: i64, minute: i64) -> i64 {
    let d = LedgerDate::parse(date).unwrap();
    d.to_epoch_days() * 86_400 + hour * 3_600 + minute * 60 - 8 * 3_600
}

fn make_comp_with_clock_and_notifier(
    dir: &TempDir,
    clock_val: &Arc<AtomicI64>,
    notifier: Arc<RecordingToastNotifier>,
) -> AppComposition {
    let cv = Arc::clone(clock_val);
    let clock = Arc::new(move || cv.load(Ordering::Acquire));
    let platform = Box::new(MockSecurityPlatform::new(
        abacus_core::application::BiometricAvailability::Available,
    ));
    let comp = AppComposition::new_with_platform_and_notifier(
        dir.0.clone(),
        clock,
        platform,
        PBKDF2_MIN_ITERATIONS,
        notifier,
    );
    let rec = comp.generate_onboarding_recovery_key();
    comp.complete_onboarding(CompleteOnboardingRequest {
        password: "StrongPassword123!".to_owned(),
        recovery_key: rec,
        enable_windows_hello: false,
        theme: ThemeMode::System,
        daily_reminder_enabled: false,
        empty_day_reminder_enabled: false,
        reminder_hour: 21,
        reminder_minute: 0,
        first_budget: None,
    })
    .unwrap();
    comp
}

#[test]
fn imp001_recurring_catchup_idempotency_and_overdraft_pending() {
    let dir = TempDir::new("abacus-p7-rec-e2e");
    let clock_val = Arc::new(AtomicI64::new(ts_shanghai("2026-09-22", 12, 0)));
    let notifier = Arc::new(RecordingToastNotifier::default());
    let comp = make_comp_with_clock_and_notifier(&dir, &clock_val, notifier);

    // Create a tight budget of 50 yuan covering Sep 2026.
    let bp = comp
        .prepare_create_budget(CreateBudgetRequest {
            name: "咖啡预算".to_owned(),
            amount_yuan: "50.00".to_owned(),
            start_date: "2026-09-01".to_owned(),
            end_date: "2026-09-30".to_owned(),
        })
        .unwrap();
    comp.commit_plan(&bp.plan_token, "k-b1", false).unwrap();
    let b_id = comp.get_budgets_view().unwrap().budgets[0]
        .summary
        .id
        .clone();

    // Auto-record daily 30 yuan expense starting 2026-09-20 (3 due dates: 20, 21, 22).
    // Day 20 (50 -> 20) auto-records; Days 21 & 22 would overdraft -> become pending!
    let _rule = comp
        .create_recurring_rule(RecurringRuleRequest {
            name: "每日咖啡".to_owned(),
            amount_yuan: "30.00".to_owned(),
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: "2026-09-20".to_owned(),
            category_id: None,
            budget_ids: vec![b_id.clone()],
            note: "美式".to_owned(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();

    let view1 = comp.get_recurring_view(None, None).unwrap();
    assert_eq!(view1.recent_occurrences.len(), 1);
    assert_eq!(view1.pending_occurrences.len(), 2);
    assert!(view1.pending_occurrences[0]
        .attention_reason
        .as_deref()
        .unwrap_or("")
        .contains("超支"));

    // Running maintenance again is strictly idempotent (zero duplicate entries).
    let report = comp.run_maintenance().unwrap();
    assert_eq!(report.recurring_recorded_count, 0);
    assert_eq!(report.recurring_pending_count, 0);
    let ledger = comp.get_ledger_page(None, None, 20, 0).unwrap();
    assert_eq!(ledger.total_count, 1);

    // Confirm one pending overdraft occurrence via coordinator -> requires confirmation.
    let occ_id = view1.pending_occurrences[0].id.clone();
    let prep = comp
        .prepare_confirm_recurring_occurrence(ConfirmRecurringOccurrenceRequest {
            occurrence_id: occ_id.clone(),
            budget_ids_override: None,
            expected_revision: None,
            expected_rule_fingerprint: None,
        })
        .unwrap();
    assert!(prep.requires_confirmation);
    comp.commit_plan(&prep.plan_token, "k-confirm-occ", true)
        .unwrap();

    // Skip the second pending occurrence.
    comp.skip_recurring_occurrence(&view1.pending_occurrences[1].id)
        .unwrap();

    let view2 = comp.get_recurring_view(None, None).unwrap();
    assert!(view2.pending_occurrences.is_empty());
    assert_eq!(view2.recent_occurrences.len(), 3);
}

#[test]
fn reminder_scheduler_dual_switches_lock_safety_and_zero_amount_copy() {
    let dir = TempDir::new("abacus-p7-reminder");
    let clock_val = Arc::new(AtomicI64::new(ts_shanghai("2026-09-22", 20, 0)));
    let notifier = Arc::new(RecordingToastNotifier::default());
    let comp = make_comp_with_clock_and_notifier(&dir, &clock_val, Arc::clone(&notifier));

    let mut sec = comp.get_security_settings().unwrap().settings;
    sec.empty_day_reminder_enabled = true;
    sec.daily_reminder_enabled = false;
    sec.reminder_hour = 21;
    sec.reminder_minute = 0;
    comp.update_security_settings(sec.clone()).unwrap();
    comp.refresh_reminder_scheduler();

    // Lock the database; firing reminders must NOT access the DB.
    comp.lock_session().unwrap();
    clock_val.store(ts_shanghai("2026-09-22", 21, 0), Ordering::Release);
    let fired = comp.reminder_scheduler().evaluate_due_now();
    assert_eq!(fired.len(), 1);
    let events = notifier.events();
    assert_eq!(events.len(), 1);
    assert!(!events[0].1.contains('¥'));
    assert!(!events[0].1.chars().any(|c| c.is_ascii_digit()));

    // Unlock, record an expense today, and verify next empty-day reminder skips to tomorrow.
    comp.unlock_with_password("StrongPassword123!").unwrap();
    let exp = comp
        .prepare_expense(ExpenseRequest {
            amount_yuan: "18.00".to_owned(),
            accounting_date: "2026-09-22".to_owned(),
            category_id: None,
            budget_ids: vec![],
            note: "午餐".to_owned(),
        })
        .unwrap();
    comp.commit_plan(&exp.plan_token, "k-rem-exp", false)
        .unwrap();

    let status = comp.get_reminder_status().unwrap();
    assert!(status.has_record_today);
    assert_eq!(
        status.next_fire_at_unix,
        Some(ts_shanghai("2026-09-23", 21, 0))
    );

    // Deleting today's only expense on a fresh day (not yet fired today) reschedules
    // the empty-day reminder back to today's slot.
    clock_val.store(ts_shanghai("2026-09-23", 20, 0), Ordering::Release);
    let exp2 = comp
        .prepare_expense(ExpenseRequest {
            amount_yuan: "12.00".to_owned(),
            accounting_date: "2026-09-23".to_owned(),
            category_id: None,
            budget_ids: vec![],
            note: "晚餐".to_owned(),
        })
        .unwrap();
    comp.commit_plan(&exp2.plan_token, "k-rem-exp-2", false)
        .unwrap();
    let status_with_exp2 = comp.get_reminder_status().unwrap();
    assert!(status_with_exp2.has_record_today);
    assert_eq!(
        status_with_exp2.next_fire_at_unix,
        Some(ts_shanghai("2026-09-24", 21, 0))
    );

    let exp2_id = comp
        .get_ledger_page(Some("expense".to_owned()), None, 10, 0)
        .unwrap()
        .items
        .into_iter()
        .find(|tx| tx.accounting_date == LedgerDate::parse("2026-09-23").unwrap())
        .unwrap()
        .id;
    let del_prep = comp
        .prepare_soft_delete_transaction(
            abacus_desktop::composition::SoftDeleteTransactionRequest {
                transaction_id: exp2_id,
                replacement_selections: vec![],
                expected_revision: None,
            },
        )
        .unwrap();
    comp.commit_plan(&del_prep.plan_token, "k-rem-del", false)
        .unwrap();

    let status_after_delete = comp.get_reminder_status().unwrap();
    assert!(!status_after_delete.has_record_today);
    assert_eq!(
        status_after_delete.next_fire_at_unix,
        Some(ts_shanghai("2026-09-23", 21, 0))
    );
}

#[test]
fn w03_lost_receipt_retry_and_w04_optimistic_budget_edit_conflict() {
    let dir = TempDir::new("abacus-p7-w03-w04");
    let clock_val = Arc::new(AtomicI64::new(ts_shanghai("2026-09-22", 12, 0)));
    let notifier = Arc::new(RecordingToastNotifier::default());
    let comp = make_comp_with_clock_and_notifier(&dir, &clock_val, notifier);

    // W03: Retry commit with same plan_token + idempotency_key replays cleanly (only 1 record).
    let exp = comp
        .prepare_expense(ExpenseRequest {
            amount_yuan: "42.50".to_owned(),
            accounting_date: "2026-09-22".to_owned(),
            category_id: None,
            budget_ids: vec![],
            note: "书本".to_owned(),
        })
        .unwrap();
    let r1 = comp
        .commit_plan(&exp.plan_token, "k-w03-same", false)
        .unwrap();
    assert!(!r1.idempotent_replay);
    let r2 = comp
        .commit_plan(&exp.plan_token, "k-w03-same", false)
        .unwrap();
    assert!(r2.idempotent_replay);
    assert_eq!(r1.revision, r2.revision);
    assert_eq!(
        comp.get_ledger_page(None, None, 20, 0).unwrap().total_count,
        1
    );

    // W04: Create budget at rev 2, open editor B at rev 2, editor A updates to 200 yuan (rev 3),
    // editor B submits rename with expected_revision = Some(2) -> STALE_PLAN, amount stays 200.
    let bp = comp
        .prepare_create_budget(CreateBudgetRequest {
            name: "日用".to_owned(),
            amount_yuan: "100.00".to_owned(),
            start_date: "2026-09-01".to_owned(),
            end_date: "2026-09-30".to_owned(),
        })
        .unwrap();
    comp.commit_plan(&bp.plan_token, "k-w04-create", false)
        .unwrap();
    let bv = comp.get_budgets_view().unwrap();
    let rev_b = bv.revision;
    let b_id = bv.budgets[0].summary.id.clone();

    let upd_a = comp
        .prepare_update_budget(UpdateBudgetRequest {
            budget_id: b_id.clone(),
            name: "日用".to_owned(),
            amount_yuan: "200.00".to_owned(),
            start_date: "2026-09-01".to_owned(),
            end_date: "2026-09-30".to_owned(),
            unlink_out_of_range_expense_ids: vec![],
            confirm_keep_out_of_range_expenses: false,
            expected_revision: Some(rev_b),
        })
        .unwrap();
    comp.commit_plan(&upd_a.plan_token, "k-w04-a", false)
        .unwrap();

    let err = comp
        .prepare_update_budget(UpdateBudgetRequest {
            budget_id: b_id,
            name: "日用重命名".to_owned(),
            amount_yuan: "100.00".to_owned(),
            start_date: "2026-09-01".to_owned(),
            end_date: "2026-09-30".to_owned(),
            unlink_out_of_range_expense_ids: vec![],
            confirm_keep_out_of_range_expenses: false,
            expected_revision: Some(rev_b),
        })
        .unwrap_err();
    assert_eq!(err.code, codes::STALE_PLAN);

    let after = comp.get_budgets_view().unwrap();
    assert_eq!(after.budgets[0].summary.amount_cents, 20_000);
    assert_eq!(after.budgets[0].summary.name, "日用");
}

#[test]
fn single_instance_guard_and_three_theme_icons() {
    let dir = TempDir::new("abacus-p7-desktop");
    let g1 = SingleInstanceGuard::acquire(&dir.0);
    assert!(g1.is_some());
    let g2 = SingleInstanceGuard::acquire(&dir.0);
    assert!(g2.is_none());
    drop(g1);
    let g3 = SingleInstanceGuard::acquire(&dir.0);
    assert!(g3.is_some());

    let sys = render_theme_rgba(ThemeMode::System, 32);
    let warm = render_theme_rgba(ThemeMode::Warm, 32);
    let dark = render_theme_rgba(ThemeMode::Dark, 32);
    assert_eq!(sys.len(), 32 * 32 * 4);
    assert_eq!(warm.len(), 32 * 32 * 4);
    assert_eq!(dark.len(), 32 * 32 * 4);
    assert_ne!(sys, warm);
    assert_ne!(sys, dark);
    assert_ne!(warm, dark);
}

#[test]
fn full_regression_scenarios_a_through_i() {
    let dir = TempDir::new("abacus-p7-full-ai");
    let clock_val = Arc::new(AtomicI64::new(ts_shanghai("2026-09-22", 12, 0)));
    let notifier = Arc::new(RecordingToastNotifier::default());
    let comp = make_comp_with_clock_and_notifier(&dir, &clock_val, notifier);

    // B: Overlapping budgets
    let b1 = comp
        .prepare_create_budget(CreateBudgetRequest {
            name: "月度餐饮".to_owned(),
            amount_yuan: "100.00".to_owned(),
            start_date: "2026-09-01".to_owned(),
            end_date: "2026-09-30".to_owned(),
        })
        .unwrap();
    comp.commit_plan(&b1.plan_token, "k-b1", false).unwrap();
    let b2 = comp
        .prepare_create_budget(CreateBudgetRequest {
            name: "秋季聚餐".to_owned(),
            amount_yuan: "80.00".to_owned(),
            start_date: "2026-09-15".to_owned(),
            end_date: "2026-10-15".to_owned(),
        })
        .unwrap();
    comp.commit_plan(&b2.plan_token, "k-b2", false).unwrap();
    let budgets = comp.get_budgets_view().unwrap().budgets;
    let id1 = budgets
        .iter()
        .find(|b| b.summary.name == "月度餐饮")
        .unwrap()
        .summary
        .id
        .clone();
    let id2 = budgets
        .iter()
        .find(|b| b.summary.name == "秋季聚餐")
        .unwrap()
        .summary
        .id
        .clone();

    // A + C: Multi-budget full deduction + overdraft warning confirmed
    let exp = comp
        .prepare_expense(ExpenseRequest {
            amount_yuan: "90.00".to_owned(),
            accounting_date: "2026-09-20".to_owned(),
            category_id: None,
            budget_ids: vec![id1.clone(), id2.clone()],
            note: "火锅".to_owned(),
        })
        .unwrap();
    assert!(exp.requires_confirmation);
    comp.commit_plan(&exp.plan_token, "k-exp1", true).unwrap();

    // F: Split income
    let meta = comp.get_quick_entry_meta(None).unwrap();
    let inc = comp
        .prepare_income(IncomeRequest {
            amount_yuan: "500.00".to_owned(),
            accounting_date: "2026-09-21".to_owned(),
            category_id: None,
            allocations: vec![
                IncomeAllocationRequest {
                    target_pool_id: meta.savings_pool_id.clone(),
                    amount_yuan: "300.00".to_owned(),
                },
                IncomeAllocationRequest {
                    target_pool_id: meta.unallocated_pool_id.clone(),
                    amount_yuan: "200.00".to_owned(),
                },
            ],
            note: "津贴".to_owned(),
        })
        .unwrap();
    comp.commit_plan(&inc.plan_token, "k-inc1", false).unwrap();

    // G: Partial refund restores both linked budgets independently
    let exp_id = comp
        .get_ledger_page(Some("expense".to_owned()), None, 10, 0)
        .unwrap()
        .items[0]
        .id
        .clone();
    let rf = comp
        .prepare_refund(RefundRequest {
            original_expense_id: exp_id,
            amount_yuan: "20.00".to_owned(),
            accounting_date: "2026-09-22".to_owned(),
            note: "退菜".to_owned(),
        })
        .unwrap();
    comp.commit_plan(&rf.plan_token, "k-ref1", false).unwrap();

    let after_b = comp.get_budgets_view().unwrap().budgets;
    assert_eq!(
        after_b
            .iter()
            .find(|b| b.summary.id == id1)
            .unwrap()
            .summary
            .balance_cents,
        3_000
    );
    assert_eq!(
        after_b
            .iter()
            .find(|b| b.summary.id == id2)
            .unwrap()
            .summary
            .balance_cents,
        1_000
    );

    // H: Backup & CSV export
    let backup_path = dir.0.join("full.abacusbackup");
    let summary = comp
        .create_manual_backup(
            backup_path.to_str().unwrap(),
            Some("BackupSecret123!".to_owned()),
        )
        .unwrap();
    assert_eq!(summary.transaction_count, 3);
    let csv_path = dir.0.join("export.csv");
    assert_eq!(comp.export_csv(csv_path.to_str().unwrap()).unwrap(), 3);

    // I: Theme switch + recurring rule creation
    assert_eq!(comp.set_theme(ThemeMode::Dark).unwrap(), ThemeMode::Dark);
    let _rec = comp
        .create_recurring_rule(RecurringRuleRequest {
            name: "宽带".to_owned(),
            amount_yuan: "99.00".to_owned(),
            cadence: RecurringCadence::Monthly { day_of_month: 22 },
            execution_mode: RecurringExecutionMode::Confirmation,
            start_date: "2026-09-22".to_owned(),
            category_id: None,
            budget_ids: vec![],
            note: "固定宽带".to_owned(),
            is_enabled: true,
            idempotency_key: None,
        })
        .unwrap();
    assert_eq!(
        comp.get_recurring_view(None, None)
            .unwrap()
            .pending_occurrences
            .len(),
        1
    );
}
