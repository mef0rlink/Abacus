use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use abacus_core::application::{BiometricAvailability, BiometricOutcome, ThemeMode};
use abacus_core::codes;
use abacus_core::domain::LedgerDate;
use abacus_data::{MockSecurityPlatform, PBKDF2_MIN_ITERATIONS};
use abacus_desktop::composition::{AppComposition, CompleteOnboardingRequest, ExpenseRequest};

fn fixed_clock() -> i64 {
    LedgerDate::new(2026, 10, 9).unwrap().to_epoch_days() * 86_400 + 4 * 3_600
}

fn unique_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "abacus-p6-ipc-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn p6_onboarding_three_path_unlock_backup_restore_csv_and_win_l_lock() {
    let dir = unique_dir("flow");
    let platform = Box::new(MockSecurityPlatform::new(BiometricAvailability::Available));
    let app = AppComposition::new_with_platform(
        dir.clone(),
        std::sync::Arc::new(fixed_clock),
        platform,
        PBKDF2_MIN_ITERATIONS,
    );

    // 1. Fresh dir -> needs onboarding
    let b0 = app.bootstrap().unwrap();
    assert!(!b0.initialized);
    assert!(!b0.unlocked);
    assert!(!b0.recovery_needed);
    assert_eq!(b0.stage, "P7");

    // 2. Complete onboarding with password + recovery key + Windows Hello
    let rec_key = app.generate_onboarding_recovery_key();
    let b1 = app
        .complete_onboarding(CompleteOnboardingRequest {
            password: "my-master-password".into(),
            recovery_key: rec_key.clone(),
            enable_windows_hello: true,
            theme: ThemeMode::Warm,
            daily_reminder_enabled: false,
            empty_day_reminder_enabled: false,
            reminder_hour: 21,
            reminder_minute: 0,
            first_budget: None,
        })
        .unwrap();
    assert!(b1.initialized && b1.unlocked);

    // Record one expense
    let p_exp = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "42.50".into(),
            accounting_date: "2026-10-09".into(),
            category_id: Some("cat-preset-01".into()),
            budget_ids: vec![],
            note: "P6-IPC-NOTE".into(),
        })
        .unwrap();
    app.commit_plan(&p_exp.plan_token, "k-exp-p6", false)
        .unwrap();

    // 3. Configure backup password, create encrypted backup & export CSV
    app.configure_backup_password("my-backup-password").unwrap();
    let backup_file = dir.join("ipc.abacusbackup");
    let sum = app
        .create_manual_backup(backup_file.to_str().unwrap(), None)
        .unwrap();
    assert_eq!(sum.transaction_count, 1);
    let csv_file = dir.join("ipc.csv");
    assert_eq!(app.export_csv(csv_file.to_str().unwrap()).unwrap(), 1);

    // 4. System lock (`Win+L`) releases DB and blocks CSV export, manual backup & settings changes
    app.handle_system_session_lock().unwrap();
    assert!(!app.bootstrap().unwrap().unlocked);
    let csv_locked = app.export_csv(dir.join("locked.csv").to_str().unwrap());
    assert_eq!(csv_locked.unwrap_err().code, codes::DATABASE_LOCKED);
    let backup_locked =
        app.create_manual_backup(dir.join("locked.abacusbackup").to_str().unwrap(), None);
    assert_eq!(backup_locked.unwrap_err().code, codes::DATABASE_LOCKED);
    let disabled_hello = abacus_core::application::SecuritySettings {
        windows_hello_enabled: false,
        ..Default::default()
    };
    let upd_locked = app.update_security_settings(disabled_hello);
    assert_eq!(upd_locked.unwrap_err().code, codes::DATABASE_LOCKED);
    // Windows Hello credential must remain intact after the rejected locked update.
    assert!(app.begin_windows_hello_unlock().unwrap().unlocked);
    app.lock_session().unwrap();

    // 5. Unlock with recovery key works
    let r_ok = app.unlock_with_recovery_key(&rec_key).unwrap();
    assert!(r_ok.unlocked);

    // 6. Change master password & rotate recovery key
    app.change_master_password("my-master-password", "new-master-password")
        .unwrap();
    let new_rec = app.rotate_recovery_key("new-master-password").unwrap();
    assert_ne!(new_rec, rec_key);
    app.lock_session().unwrap();
    assert!(
        !app.unlock_with_password("my-master-password")
            .unwrap()
            .unlocked
    );
    assert!(!app.unlock_with_recovery_key(&rec_key).unwrap().unlocked);
    assert!(
        app.unlock_with_password("new-master-password")
            .unwrap()
            .unlocked
    );

    // 7. Restore from backup atomically
    let restored = app
        .restore_from_backup(
            backup_file.to_str().unwrap(),
            "my-backup-password",
            "after-restore-pw",
            false,
        )
        .unwrap();
    assert_eq!(restored.summary.transaction_count, 1);
    assert!(restored.bootstrap.unlocked);
    assert!(restored.safety_backup_path.is_some());
}

#[test]
fn w08_orphan_database_never_panics_and_reports_recovery_needed() {
    let dir = unique_dir("w08-orphan");
    fs::write(dir.join("ledger.db"), b"orphan-db-bytes").unwrap();
    let app = AppComposition::new_with_platform(
        dir,
        std::sync::Arc::new(fixed_clock),
        Box::new(MockSecurityPlatform::new(
            BiometricAvailability::Unavailable,
        )),
        PBKDF2_MIN_ITERATIONS,
    );
    let boot = app.bootstrap().unwrap();
    assert!(boot.recovery_needed);
    assert!(!boot.unlocked);
    assert!(boot.recovery_message.is_some());
}

#[test]
fn w25_concurrent_lock_overrides_in_flight_slow_unlock() {
    let dir = unique_dir("w25-race");
    let platform = Box::new(MockSecurityPlatform::new(
        BiometricAvailability::Unavailable,
    ));
    // Use higher iterations so unlock runs noticeably while lock_session fires concurrently.
    let app = Arc::new(AppComposition::new_with_platform(
        dir,
        std::sync::Arc::new(fixed_clock),
        platform,
        400_000,
    ));
    let rec = app.generate_onboarding_recovery_key();
    app.complete_onboarding(CompleteOnboardingRequest {
        password: "race-password-123".into(),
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
    app.lock_session().unwrap();

    let barrier = Arc::new(Barrier::new(2));
    let a1 = Arc::clone(&app);
    let b1 = Arc::clone(&barrier);
    let unlock_thread = thread::spawn(move || {
        b1.wait();
        a1.unlock_with_password("race-password-123")
    });

    barrier.wait();
    thread::sleep(Duration::from_millis(20));
    app.lock_session().unwrap();
    let res = unlock_thread.join().unwrap();

    // Regardless of exact scheduling, either the late unlock was rejected with DATABASE_LOCKED
    // or completed strictly before lock_session; final state MUST be locked.
    if let Err(err) = res {
        assert_eq!(err.code, codes::DATABASE_LOCKED);
    }
    assert!(!app.bootstrap().unwrap().unlocked);
}

#[test]
fn imp002_imp005_three_biometric_failures_fall_back_to_password() {
    let inner = MockSecurityPlatform::new(BiometricAvailability::Available);
    inner.push_outcomes([
        BiometricOutcome::Failed,
        BiometricOutcome::Failed,
        BiometricOutcome::Failed,
    ]);
    let app2 = AppComposition::new_with_platform(
        unique_dir("bio-fallback"),
        std::sync::Arc::new(fixed_clock),
        Box::new(inner),
        PBKDF2_MIN_ITERATIONS,
    );
    let rec = app2.generate_onboarding_recovery_key();
    app2.complete_onboarding(CompleteOnboardingRequest {
        password: "bio-password-123".into(),
        recovery_key: rec,
        enable_windows_hello: true,
        theme: ThemeMode::System,
        daily_reminder_enabled: false,
        empty_day_reminder_enabled: false,
        reminder_hour: 21,
        reminder_minute: 0,
        first_budget: None,
    })
    .unwrap();
    app2.lock_session().unwrap();

    for i in 1..=3 {
        let r = app2.begin_windows_hello_unlock().unwrap();
        assert!(!r.unlocked);
        assert_eq!(r.bootstrap.unlock_flow.consecutive_biometric_failures, i);
    }
    let b = app2.bootstrap().unwrap();
    assert!(b.unlock_flow.biometric_fallback_active);
    assert!(b.unlock_flow.focus_password_input);
    assert!(
        app2.unlock_with_password("bio-password-123")
            .unwrap()
            .unlocked
    );
}

#[test]
fn automatic_backup_triggers_on_maintenance_after_scheduled_slot() {
    use std::sync::atomic::{AtomicI64, Ordering};
    let dir = unique_dir("auto-backup");
    let backup_dir = dir.join("backups");
    fs::create_dir_all(&backup_dir).unwrap();

    // Start at 2026-10-09 21:00+08:00 (before 22:00 slot)
    let base_ts = LedgerDate::new(2026, 10, 9).unwrap().to_epoch_days() * 86_400 + 13 * 3_600;
    let clock_val = Arc::new(AtomicI64::new(base_ts));
    let clock_ref = Arc::clone(&clock_val);
    let app = AppComposition::new_with_platform(
        dir.clone(),
        std::sync::Arc::new(move || clock_ref.load(Ordering::Relaxed)),
        Box::new(MockSecurityPlatform::new(
            BiometricAvailability::Unavailable,
        )),
        PBKDF2_MIN_ITERATIONS,
    );

    let rec = app.generate_onboarding_recovery_key();
    app.complete_onboarding(CompleteOnboardingRequest {
        password: "auto-backup-pw-123".into(),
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
    app.configure_backup_password("backup-pass-1234").unwrap();

    let mut s = app.get_security_settings().unwrap().settings;
    s.automatic_backup = true;
    s.backup_directory = Some(backup_dir.to_string_lossy().into_owned());
    app.update_security_settings(s).unwrap();

    // Before 22:00 -> no backup created
    app.run_maintenance().unwrap();
    assert_eq!(
        app.list_directory_backups(backup_dir.to_str().unwrap())
            .unwrap()
            .len(),
        0
    );

    // Advance past 22:00 (22:05+08:00) -> automatic backup fires and updates last_backup_at
    clock_val.store(base_ts + 65 * 60, Ordering::Relaxed);
    app.run_maintenance().unwrap();
    let entries = app
        .list_directory_backups(backup_dir.to_str().unwrap())
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].file_name.starts_with("abacus-auto-"));
    let updated = app.get_security_settings().unwrap().settings;
    assert_eq!(updated.last_backup_at, Some(base_ts + 65 * 60));
}
