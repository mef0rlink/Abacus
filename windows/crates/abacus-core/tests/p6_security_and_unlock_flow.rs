use abacus_core::application::{
    AutoLockInterval, BackupFrequency, BiometricOutcome, SecuritySettings, UnlockFlowState,
    UnlockMethod, MAX_BIOMETRIC_FAILURES,
};
use abacus_core::domain::LedgerDate;

fn shanghai_ts(year: i32, month: u8, day: u8, hour: i64, minute: i64) -> i64 {
    LedgerDate::new(year, month, day).unwrap().to_epoch_days() * 86_400 + hour * 3_600 + minute * 60
        - 8 * 3_600
}

#[test]
fn security_settings_validation_and_backup_due_schedule() {
    let mut s = SecuritySettings::default();
    assert!(s.require_authentication_at_launch);
    assert_eq!(s.auto_lock, AutoLockInterval::FiveMinutes);
    assert_eq!(s.backup_hour, 22);
    assert_eq!(s.reminder_hour, 21);
    assert!(!s.daily_reminder_enabled);
    assert!(!s.empty_day_reminder_enabled);
    assert!(s.validate().is_ok());

    // Invalid hour/minute rejected
    s.backup_hour = 24;
    assert!(s.validate().is_err());
    s.backup_hour = 22;
    s.reminder_minute = 60;
    assert!(s.validate().is_err());
    s.reminder_minute = 0;

    // Disabled or missing directory -> never due
    let t_23 = shanghai_ts(2026, 10, 9, 23, 0);
    assert!(!s.backup_is_due(t_23).unwrap());
    s.automatic_backup = true;
    assert!(!s.backup_is_due(t_23).unwrap());
    s.backup_directory = Some("C:\\AbacusBackups".to_owned());

    // No baseline yet: due once today's 22:00 slot arrives
    assert!(!s.backup_is_due(shanghai_ts(2026, 10, 9, 21, 59)).unwrap());
    assert!(s.backup_is_due(shanghai_ts(2026, 10, 9, 22, 0)).unwrap());

    // Baseline after most recent slot -> not due until next slot
    s.automatic_backup_enabled_at = Some(shanghai_ts(2026, 10, 9, 22, 5));
    assert!(!s.backup_is_due(shanghai_ts(2026, 10, 9, 23, 59)).unwrap());
    assert!(!s.backup_is_due(shanghai_ts(2026, 10, 10, 21, 59)).unwrap());
    assert!(s.backup_is_due(shanghai_ts(2026, 10, 10, 22, 0)).unwrap());

    // Weekly schedule uses Monday as start of week (2026-10-05 is Monday)
    s.backup_frequency = BackupFrequency::Weekly;
    s.last_backup_at = Some(shanghai_ts(2026, 10, 5, 22, 1));
    assert!(!s.backup_is_due(shanghai_ts(2026, 10, 11, 23, 59)).unwrap());
    assert!(!s.backup_is_due(shanghai_ts(2026, 10, 12, 21, 59)).unwrap());
    assert!(s.backup_is_due(shanghai_ts(2026, 10, 12, 22, 0)).unwrap());
}

#[test]
fn unlock_flow_auto_prompts_falls_back_after_three_failures_and_drops_stale_tokens() {
    let mut flow = UnlockFlowState::new(true, true);
    assert!(flow.should_auto_prompt_biometric);
    assert!(!flow.focus_password_input);

    // 3 consecutive failures trigger fallback & focus password field
    for expected_failures in 1..=MAX_BIOMETRIC_FAILURES {
        let tok = flow.begin_biometric_attempt().unwrap();
        assert!(flow.handle_biometric_outcome(tok, BiometricOutcome::Failed));
        assert_eq!(flow.consecutive_biometric_failures, expected_failures);
        // Duplicate / late callback for the same token is ignored
        assert!(!flow.handle_biometric_outcome(tok, BiometricOutcome::Verified));
    }
    assert!(flow.biometric_fallback_active);
    assert_eq!(flow.active_method, UnlockMethod::Password);
    assert!(flow.focus_password_input);
    assert!(flow.last_notice.is_some());
    assert!(flow.begin_biometric_attempt().is_none());

    // Relock resets failure counter & re-enables auto-prompt
    flow.reset_for_relock(true, true);
    assert_eq!(flow.consecutive_biometric_failures, 0);
    assert!(!flow.biometric_fallback_active);
    assert!(flow.should_auto_prompt_biometric);

    // Cancel immediately falls back & focuses password field
    let tok = flow.begin_biometric_attempt().unwrap();
    assert!(flow.handle_biometric_outcome(tok, BiometricOutcome::Cancelled));
    assert!(flow.biometric_fallback_active);
    assert!(flow.focus_password_input);

    // Switching method while in-flight invalidates the token
    flow.reset_for_relock(true, true);
    let in_flight_tok = flow.begin_biometric_attempt().unwrap();
    flow.switch_method(UnlockMethod::RecoveryKey);
    assert_eq!(flow.active_method, UnlockMethod::RecoveryKey);
    assert!(!flow.handle_biometric_outcome(in_flight_tok, BiometricOutcome::Verified));
}
