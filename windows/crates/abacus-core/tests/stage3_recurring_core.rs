use std::collections::{BTreeMap, HashSet};

use abacus_core::domain::{
    catchup_due_dates_before_lookback, compute_lookback_truncation, compute_next_due_date,
    due_dates_in_explicit_range, due_dates_in_range, evaluate_recurring_rule_transition,
    next_due_date_on_or_after, recurring_rule_state_fingerprint, LedgerDate, RecurringCadence,
    RecurringExecutionMode, RecurringHistorySegment, RecurringRule, RecurringRuleDraft,
    RecurringRuleTemplate,
};

fn base_rule() -> RecurringRule {
    RecurringRule {
        id: "rec-1".to_owned(),
        name: "订阅".to_owned(),
        template: RecurringRuleTemplate {
            amount_cents: 1_000,
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: LedgerDate::parse("2025-01-01").unwrap(),
            category_id: Some("cat-1".to_owned()),
            budget_ids: vec!["b-1".to_owned()],
            note: "日常".to_owned(),
            paused_intervals: Vec::new(),
            schedule_effective_from: None,
            history_segments: Vec::new(),
            pending_snapshots: BTreeMap::new(),
        },
        is_enabled: true,
        created_at: 1_700_000_000,
        updated_at: 1_700_000_000,
    }
}

#[test]
fn n3_schedule_effective_from_bounds_due_dates_and_lookback_truncation() {
    let mut rule = base_rule();
    let today = LedgerDate::parse("2026-09-22").unwrap();
    rule.template.schedule_effective_from = Some(LedgerDate::parse("2026-09-23").unwrap());

    assert_eq!(
        rule.template.effective_start_date(),
        LedgerDate::parse("2026-09-23").unwrap()
    );
    assert!(
        due_dates_in_range(&rule.template, rule.template.start_date, today)
            .unwrap()
            .is_empty()
    );
    assert!(
        due_dates_in_explicit_range(&rule.template, rule.template.start_date, today, 100)
            .unwrap()
            .is_empty()
    );
    assert!(
        compute_lookback_truncation(&rule.template, today, &HashSet::new())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        next_due_date_on_or_after(&rule.template, today).unwrap(),
        LedgerDate::parse("2026-09-23").unwrap()
    );

    // Offline catchup strictly AFTER schedule_effective_from still works normally.
    let later = LedgerDate::parse("2026-09-25").unwrap();
    let caught = due_dates_in_range(&rule.template, rule.template.start_date, later).unwrap();
    assert_eq!(
        caught,
        vec![
            LedgerDate::parse("2026-09-23").unwrap(),
            LedgerDate::parse("2026-09-24").unwrap(),
            LedgerDate::parse("2026-09-25").unwrap(),
        ]
    );
}

#[test]
fn n3_schedule_effective_from_respects_pause_intervals() {
    let mut rule = base_rule();
    rule.template.start_date = LedgerDate::parse("2026-09-01").unwrap();
    rule.template.schedule_effective_from = Some(LedgerDate::parse("2026-09-10").unwrap());
    rule.template
        .record_disabled_on(LedgerDate::parse("2026-09-11").unwrap());
    rule.template
        .record_enabled_on(LedgerDate::parse("2026-09-13").unwrap());

    let dates = due_dates_in_range(
        &rule.template,
        LedgerDate::parse("2026-09-01").unwrap(),
        LedgerDate::parse("2026-09-14").unwrap(),
    )
    .unwrap();
    assert_eq!(
        dates,
        vec![
            LedgerDate::parse("2026-09-10").unwrap(),
            LedgerDate::parse("2026-09-13").unwrap(),
            LedgerDate::parse("2026-09-14").unwrap(),
        ]
    );
}

#[test]
fn n4_rule_state_fingerprint_changes_on_every_semantic_mutation_same_second() {
    let base = base_rule();
    let base_fp = recurring_rule_state_fingerprint(&base);
    assert_eq!(base_fp, recurring_rule_state_fingerprint(&base));

    let mut mutated = base.clone();
    mutated.template.amount_cents = 5_000;
    assert_ne!(base_fp, recurring_rule_state_fingerprint(&mutated));

    let mut mutated = base.clone();
    mutated.template.cadence = RecurringCadence::Weekly { weekday_iso: 3 };
    assert_ne!(base_fp, recurring_rule_state_fingerprint(&mutated));

    let mut mutated = base.clone();
    mutated.template.execution_mode = RecurringExecutionMode::Confirmation;
    assert_ne!(base_fp, recurring_rule_state_fingerprint(&mutated));

    let mut mutated = base.clone();
    mutated.template.start_date = LedgerDate::parse("2025-02-01").unwrap();
    assert_ne!(base_fp, recurring_rule_state_fingerprint(&mutated));

    let mut mutated = base.clone();
    mutated.template.schedule_effective_from = Some(LedgerDate::parse("2026-09-23").unwrap());
    assert_ne!(base_fp, recurring_rule_state_fingerprint(&mutated));

    let mut mutated = base.clone();
    mutated.template.category_id = None;
    assert_ne!(base_fp, recurring_rule_state_fingerprint(&mutated));

    let mut mutated = base.clone();
    mutated.template.budget_ids = vec!["b-2".to_owned()];
    assert_ne!(base_fp, recurring_rule_state_fingerprint(&mutated));

    let mut mutated = base.clone();
    mutated.template.note = "变更备注".to_owned();
    assert_ne!(base_fp, recurring_rule_state_fingerprint(&mutated));

    let mut mutated = base.clone();
    mutated.name = "新名称".to_owned();
    assert_ne!(base_fp, recurring_rule_state_fingerprint(&mutated));

    let mut mutated = base.clone();
    mutated.is_enabled = false;
    assert_ne!(base_fp, recurring_rule_state_fingerprint(&mutated));

    let mut mutated = base.clone();
    mutated
        .template
        .record_disabled_on(LedgerDate::parse("2026-09-20").unwrap());
    assert_ne!(base_fp, recurring_rule_state_fingerprint(&mutated));
}

#[test]
fn f02_history_segments_preserve_lookback_truncation_and_snapshot_catchup() {
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let start_401 = today.add_days(-401).unwrap();
    let mut rule = base_rule();
    rule.template.start_date = start_401;
    rule.template.schedule_effective_from = Some(today.next_day().unwrap());
    rule.template.amount_cents = 5_000;
    rule.template.note = "new".to_owned();
    rule.template
        .history_segments
        .push(RecurringHistorySegment {
            from_date: start_401,
            to_date: today,
            amount_cents: 1_000,
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Confirmation,
            category_id: Some("cat-old".to_owned()),
            budget_ids: vec!["b-old".to_owned()],
            note: "old".to_owned(),
        });

    assert_eq!(rule.template.earliest_active_start_date(), start_401);
    let trunc = compute_lookback_truncation(&rule.template, today, &HashSet::new())
        .unwrap()
        .unwrap();
    assert_eq!(trunc.skipped_count, 35);
    assert_eq!(trunc.skipped_start_date, start_401);
    assert_eq!(trunc.skipped_end_date, today.add_days(-367).unwrap());

    let caught =
        catchup_due_dates_before_lookback(&rule.template, today, &HashSet::new(), 100).unwrap();
    assert_eq!(caught.len(), 35);
    assert_eq!(caught[0].due_date, start_401);
    assert_eq!(caught[0].snapshot.amount_cents, 1_000);
    assert_eq!(caught[0].snapshot.note, "old");

    let old_resolved = rule.template.resolve_occurrence_snapshot(today);
    assert_eq!(old_resolved.amount_cents, 1_000);
    assert_eq!(old_resolved.note, "old");
    let future_resolved = rule
        .template
        .resolve_occurrence_snapshot(today.next_day().unwrap());
    assert_eq!(future_resolved.amount_cents, 5_000);
    assert_eq!(future_resolved.note, "new");
}

#[test]
fn f04_unified_evaluator_handles_paused_edit_reenable_and_processed_today() {
    let sep22 = LedgerDate::parse("2026-09-22").unwrap();
    let sep23 = LedgerDate::parse("2026-09-23").unwrap();
    let mut rule = base_rule();
    rule.is_enabled = false;
    rule.template.start_date = sep22;
    rule.template.record_disabled_on(sep22);

    // Edit while paused: MUST NOT lock schedule_effective_from to tomorrow.
    let draft_paused_edit = RecurringRuleDraft {
        name: rule.name.clone(),
        amount_cents: 1_500,
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: sep22,
        category_id: None,
        budget_ids: vec![],
        note: "updated".to_owned(),
        is_enabled: false,
    };
    let paused_plan = evaluate_recurring_rule_transition(
        &rule,
        &draft_paused_edit,
        sep22,
        &HashSet::new(),
        false,
    )
    .unwrap();
    assert_eq!(paused_plan.pre_settle_old_through, None);
    assert_eq!(
        paused_plan.default_template.schedule_effective_from,
        Some(sep22)
    );
    assert_eq!(paused_plan.next_due_date_future_only, None);

    // Re-enable same day after paused edit: effective today and catches up today.
    rule.template = paused_plan.default_template;
    let draft_reenable = RecurringRuleDraft {
        is_enabled: true,
        ..draft_paused_edit
    };
    let reenable_plan =
        evaluate_recurring_rule_transition(&rule, &draft_reenable, sep22, &HashSet::new(), false)
            .unwrap();
    assert_eq!(reenable_plan.default_effective_from, Some(sep22));
    assert_eq!(reenable_plan.next_due_date_future_only, Some(sep22));
    assert!(reenable_plan.default_catchup_new_rule);

    // Processed today skips today for next due date.
    assert_eq!(
        compute_next_due_date(&reenable_plan.default_template, true, sep22, true).unwrap(),
        Some(sep23)
    );
    assert_eq!(
        compute_next_due_date(&reenable_plan.default_template, true, sep22, false).unwrap(),
        Some(sep22)
    );

    // Edit template AND enable in one shot while paused: today is executed automatically by
    // default_catchup_new_rule, so `backfill_candidates` must NOT include `today`.
    let mut paused_edited = base_rule();
    paused_edited.is_enabled = false;
    paused_edited.template.start_date = sep22.add_days(-2).unwrap();
    paused_edited
        .template
        .record_disabled_on(sep22.add_days(-2).unwrap());
    let combo_draft = RecurringRuleDraft {
        name: paused_edited.name.clone(),
        amount_cents: 2_500,
        cadence: RecurringCadence::Daily,
        execution_mode: RecurringExecutionMode::Automatic,
        start_date: sep22.add_days(-2).unwrap(),
        category_id: None,
        budget_ids: vec![],
        note: "combo".to_owned(),
        is_enabled: true,
    };
    let combo_plan = evaluate_recurring_rule_transition(
        &paused_edited,
        &combo_draft,
        sep22,
        &HashSet::new(),
        false,
    )
    .unwrap();
    assert!(combo_plan.default_catchup_new_rule);
    assert!(!combo_plan.backfill_candidates.contains(&sep22));
}
