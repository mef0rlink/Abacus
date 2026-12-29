use std::collections::BTreeMap;

use abacus_core::application::{
    compute_next_reminder, due_reminders_now, ReminderKind, SecuritySettings, DAILY_REMINDER_BODY,
    DAILY_REMINDER_TITLE, EMPTY_DAY_REMINDER_BODY, EMPTY_DAY_REMINDER_TITLE,
};
use abacus_core::codes;
use abacus_core::domain::{
    due_dates_in_range, monthly_due_date, next_due_date_on_or_after, validate_recurring_rule,
    LedgerDate, RecurringCadence, RecurringExecutionMode, RecurringRuleTemplate,
};

fn ts_shanghai(date: &str, hour: i64, minute: i64) -> i64 {
    let d = LedgerDate::parse(date).unwrap();
    d.to_epoch_days() * 86_400 + hour * 3_600 + minute * 60 - 8 * 3_600
}

#[test]
fn imp001_monthly_short_month_clamping_preserves_configured_day() {
    // Configured day 31: Jan 31 -> Feb 28 (non-leap) -> Mar 31 -> Apr 30 -> May 31
    let tpl = RecurringRuleTemplate {
        amount_cents: 300_000,
        cadence: RecurringCadence::Monthly { day_of_month: 31 },
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: LedgerDate::parse("2026-01-31").unwrap(),
        category_id: None,
        budget_ids: vec![],
        note: "房租".to_owned(),
        paused_intervals: vec![],
        schedule_effective_from: None,
        history_segments: vec![],
        pending_snapshots: BTreeMap::new(),
    };
    validate_recurring_rule("房租", &tpl).unwrap();

    let dates = due_dates_in_range(
        &tpl,
        LedgerDate::parse("2026-01-01").unwrap(),
        LedgerDate::parse("2026-05-31").unwrap(),
    )
    .unwrap();
    assert_eq!(
        dates,
        vec![
            LedgerDate::parse("2026-01-31").unwrap(),
            LedgerDate::parse("2026-02-28").unwrap(),
            LedgerDate::parse("2026-03-31").unwrap(),
            LedgerDate::parse("2026-04-30").unwrap(),
            LedgerDate::parse("2026-05-31").unwrap(),
        ]
    );

    // Leap year 2024: day 30/31 clamp to Feb 29, then resume Mar 30/31
    assert_eq!(
        monthly_due_date(2024, 2, 31).unwrap(),
        LedgerDate::parse("2024-02-29").unwrap()
    );
    assert_eq!(
        monthly_due_date(2024, 2, 29).unwrap(),
        LedgerDate::parse("2024-02-29").unwrap()
    );
    assert_eq!(
        monthly_due_date(2026, 2, 29).unwrap(),
        LedgerDate::parse("2026-02-28").unwrap()
    );
    assert_eq!(
        monthly_due_date(2024, 3, 31).unwrap(),
        LedgerDate::parse("2024-03-31").unwrap()
    );
}

#[test]
fn daily_weekly_due_dates_and_validation() {
    let daily = RecurringRuleTemplate {
        amount_cents: 1_500,
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: LedgerDate::parse("2026-09-20").unwrap(),
        category_id: None,
        budget_ids: vec![],
        note: "早餐".to_owned(),
        paused_intervals: vec![],
        schedule_effective_from: None,
        history_segments: vec![],
        pending_snapshots: BTreeMap::new(),
    };
    let dates = due_dates_in_range(
        &daily,
        LedgerDate::parse("2026-09-18").unwrap(),
        LedgerDate::parse("2026-09-22").unwrap(),
    )
    .unwrap();
    assert_eq!(dates.len(), 3);
    assert_eq!(dates[0], LedgerDate::parse("2026-09-20").unwrap());
    assert_eq!(dates[2], LedgerDate::parse("2026-09-22").unwrap());

    let weekly = RecurringRuleTemplate {
        amount_cents: 5_000,
        cadence: RecurringCadence::Weekly { weekday_iso: 1 }, // Monday
        execution_mode: RecurringExecutionMode::Confirmation,
        start_date: LedgerDate::parse("2026-09-01").unwrap(),
        category_id: None,
        budget_ids: vec![],
        note: String::new(),
        paused_intervals: vec![],
        schedule_effective_from: None,
        history_segments: vec![],
        pending_snapshots: BTreeMap::new(),
    };
    let w_dates = due_dates_in_range(
        &weekly,
        LedgerDate::parse("2026-09-01").unwrap(),
        LedgerDate::parse("2026-09-30").unwrap(),
    )
    .unwrap();
    // Mondays in Sep 2026: 7, 14, 21, 28
    assert_eq!(
        w_dates,
        vec![
            LedgerDate::parse("2026-09-07").unwrap(),
            LedgerDate::parse("2026-09-14").unwrap(),
            LedgerDate::parse("2026-09-21").unwrap(),
            LedgerDate::parse("2026-09-28").unwrap(),
        ]
    );
    assert_eq!(
        next_due_date_on_or_after(&weekly, LedgerDate::parse("2026-09-22").unwrap()).unwrap(),
        LedgerDate::parse("2026-09-28").unwrap()
    );

    // Invalid amount / day / duplicate budget
    let mut bad = daily.clone();
    bad.amount_cents = 0;
    assert_eq!(
        validate_recurring_rule("x", &bad).unwrap_err().code(),
        codes::INVALID_AMOUNT
    );

    bad = daily.clone();
    bad.cadence = RecurringCadence::Monthly { day_of_month: 32 };
    assert_eq!(
        validate_recurring_rule("x", &bad).unwrap_err().code(),
        codes::INVALID_RECURRING_RULE
    );

    bad = daily;
    bad.budget_ids = vec!["b1".to_owned(), "b1".to_owned()];
    assert_eq!(
        validate_recurring_rule("x", &bad).unwrap_err().code(),
        codes::DUPLICATE_BUDGET_LINK
    );
}

#[test]
fn reminder_dual_switches_default_off_and_zero_amount_copy() {
    let defaults = SecuritySettings::default();
    assert!(!defaults.daily_reminder_enabled);
    assert!(!defaults.empty_day_reminder_enabled);
    assert_eq!(defaults.reminder_hour, 21);
    assert_eq!(defaults.reminder_minute, 0);

    let now_before = ts_shanghai("2026-09-22", 20, 0);
    assert!(
        compute_next_reminder(&defaults, now_before, false, None, None)
            .unwrap()
            .is_none()
    );

    // Generic copy must never contain currency symbols or digits.
    for text in [
        DAILY_REMINDER_TITLE,
        DAILY_REMINDER_BODY,
        EMPTY_DAY_REMINDER_TITLE,
        EMPTY_DAY_REMINDER_BODY,
    ] {
        assert!(!text.contains('¥'));
        assert!(!text.contains("CNY"));
        assert!(!text.chars().any(|c| c.is_ascii_digit()));
    }

    // Empty-day only: fires if no record today, skips to tomorrow if already recorded.
    let mut settings = defaults;
    settings.empty_day_reminder_enabled = true;
    let next_empty = compute_next_reminder(&settings, now_before, false, None, None)
        .unwrap()
        .unwrap();
    assert_eq!(next_empty.kind, ReminderKind::EmptyDayOnly);
    assert_eq!(
        next_empty.target_date,
        LedgerDate::parse("2026-09-22").unwrap()
    );

    let next_skipped = compute_next_reminder(&settings, now_before, true, None, None)
        .unwrap()
        .unwrap();
    assert_eq!(next_skipped.kind, ReminderKind::EmptyDayOnly);
    assert_eq!(
        next_skipped.target_date,
        LedgerDate::parse("2026-09-23").unwrap()
    );

    // Daily fixed switch is independent: still fires today even if a record exists.
    settings.daily_reminder_enabled = true;
    let at_slot = ts_shanghai("2026-09-22", 21, 0);
    let due_with_record = due_reminders_now(&settings, at_slot, true, None, None).unwrap();
    assert_eq!(due_with_record.len(), 1);
    assert_eq!(due_with_record[0].kind, ReminderKind::DailyFixed);

    // Without a record, both independent switches fire once today.
    let due_without_record = due_reminders_now(&settings, at_slot, false, None, None).unwrap();
    assert_eq!(due_without_record.len(), 2);
}
