use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::{BiometricAvailability, ThemeMode};
use abacus_core::codes;
use abacus_core::domain::LedgerDate;
use abacus_data::{
    BackupRetention, DevSecurityPlatform, EncryptedBackupService, GenerationStore,
    MockSecurityPlatform, SqlCipherDatabase, SqlCipherKeyMode, PBKDF2_MIN_ITERATIONS,
};
use abacus_desktop::composition::{
    AppComposition, CompleteOnboardingRequest, ExpenseRequest, RestoreStageHook,
};

const BASE_NOW: i64 = 1_790_049_600; // 2026-09-22T12:00:00+08:00
const FUTURE_NOW: i64 = BASE_NOW + 7 * 86_400; // 2026-09-29T12:00:00+08:00

fn unique_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "abacus-stage1-ipc-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn setup_app(dir: &Path, clock_val: Arc<AtomicI64>, kdf_iters: u32) -> AppComposition {
    let c = Arc::clone(&clock_val);
    let app = AppComposition::new_with_platform(
        dir.to_path_buf(),
        Arc::new(move || c.load(Ordering::Acquire)),
        Box::new(DevSecurityPlatform::new(dir.join(".dev-creds"))),
        kdf_iters,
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
    app.configure_backup_password("backup-password-123")
        .unwrap();
    app
}

fn record_expense(app: &AppComposition, amount_yuan: &str, note: &str, key: &str) {
    let today = LedgerDate::from_unix_timestamp_shanghai(BASE_NOW)
        .unwrap()
        .to_string();
    let p = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: amount_yuan.into(),
            accounting_date: today,
            category_id: Some("cat-preset-01".into()),
            budget_ids: vec![],
            note: note.into(),
        })
        .unwrap();
    app.commit_plan(&p.plan_token, key, false).unwrap();
}

#[test]
fn h2_ipc_zero_byte_database_enters_recovery_needed_without_recreating_empty_ledger() {
    let dir = unique_dir("h2-zero-byte");
    let clock = Arc::new(AtomicI64::new(BASE_NOW));
    let app = setup_app(&dir, Arc::clone(&clock), PBKDF2_MIN_ITERATIONS);

    // Save a clean backup for later recovery.
    record_expense(&app, "15.00", "before-zero", "k-15");
    let backup = dir.join("good.abacusbackup");
    app.create_manual_backup(backup.to_str().unwrap(), None)
        .unwrap();
    let gs = GenerationStore::new(dir.clone());
    let orig_gen_id = gs.read_active_pointer().unwrap().generation_id;
    let orig_ptr_bytes = fs::read(gs.pointer_path()).unwrap();
    app.lock_session().unwrap();
    drop(app);

    // Truncate active ledger.db to 0 bytes.
    let db_path = gs.database_file(&orig_gen_id);
    let _ = fs::remove_file(db_path.with_extension("db-wal"));
    let _ = fs::remove_file(db_path.with_extension("db-shm"));
    fs::write(&db_path, []).unwrap();

    let app2 = AppComposition::new_with_platform(
        dir.clone(),
        Arc::new(move || clock.load(Ordering::Acquire)),
        Box::new(MockSecurityPlatform::new(
            BiometricAvailability::Unavailable,
        )),
        PBKDF2_MIN_ITERATIONS,
    );
    let boot = app2.bootstrap().unwrap();
    assert!(boot.initialized);
    assert!(!boot.unlocked);
    assert!(boot.recovery_needed);
    assert!(boot
        .recovery_message
        .as_deref()
        .unwrap_or("")
        .contains("为空"));
    assert_eq!(fs::read(gs.pointer_path()).unwrap(), orig_ptr_bytes);
    assert_eq!(fs::metadata(&db_path).unwrap().len(), 0);

    // Recovery from backup succeeds and preserves the corrupt generation.
    let restored = app2
        .restore_from_backup(
            backup.to_str().unwrap(),
            "backup-password-123",
            "recovered-password-123",
            false,
        )
        .unwrap();
    assert!(restored.bootstrap.unlocked);
    assert!(restored.preserved_generation_path.is_some());
    assert_eq!(restored.summary.transaction_count, 1);
}

#[test]
fn h2_ipc_zero_version_database_with_auto_unlock_enters_recovery_needed() {
    let dir = unique_dir("h2-zero-version-auto");
    let clock = Arc::new(AtomicI64::new(BASE_NOW));
    let app = setup_app(&dir, Arc::clone(&clock), PBKDF2_MIN_ITERATIONS);

    // Disable launch authentication so cold-start auto-unlock attempts to open the DB.
    let mut sec = app.get_security_settings().unwrap().settings;
    sec.require_authentication_at_launch = false;
    app.update_security_settings(sec).unwrap();

    let gs = GenerationStore::new(dir.clone());
    let (ptr, env) = gs.read_active_envelope().unwrap();
    let dek = env.unwrap_with_password("master-password-123").unwrap();
    let orig_ptr_bytes = fs::read(gs.pointer_path()).unwrap();
    let db_path = gs.database_file(&ptr.generation_id);
    app.lock_session().unwrap();
    drop(app);

    // Replace active ledger.db with a non-zero-byte valid encrypted SQLCipher DB at user_version = 0.
    let _ = fs::remove_file(db_path.with_extension("db-wal"));
    let _ = fs::remove_file(db_path.with_extension("db-shm"));
    fs::remove_file(&db_path).unwrap();
    let empty_v0 = SqlCipherDatabase::open_with_options(
        &db_path,
        &dek,
        SqlCipherKeyMode::RawHex,
        true,
        false,
        true,
    )
    .unwrap();
    assert_eq!(empty_v0.user_version().unwrap(), 0);
    empty_v0.wal_checkpoint_truncate().unwrap();
    drop(empty_v0);
    assert!(fs::metadata(&db_path).unwrap().len() > 0);

    let app2 = AppComposition::new_with_platform(
        dir.clone(),
        Arc::new(move || clock.load(Ordering::Acquire)),
        Box::new(DevSecurityPlatform::new(dir.join(".dev-creds"))),
        PBKDF2_MIN_ITERATIONS,
    );
    let boot = app2.bootstrap().unwrap();
    assert!(boot.initialized);
    assert!(!boot.unlocked);
    assert!(boot.recovery_needed);
    assert!(boot
        .recovery_message
        .as_deref()
        .unwrap_or("")
        .contains("版本为 0"));
    assert_eq!(fs::read(gs.pointer_path()).unwrap(), orig_ptr_bytes);
    assert_eq!(
        fs::read_dir(gs.generations_dir()).unwrap().count(),
        1,
        "must not silently clone-migrate user_version=0 DB on auto-unlock"
    );
}

#[test]
fn n1_ipc_clock_rollback_restore_keeps_verified_16666_safety_backup() {
    let dir = unique_dir("n1-rollback");
    let clock = Arc::new(AtomicI64::new(BASE_NOW));
    let app = setup_app(&dir, Arc::clone(&clock), PBKDF2_MIN_ITERATIONS);

    // Create an empty 0-tx backup.
    let empty_backup = dir.join("empty.abacusbackup");
    app.create_manual_backup(empty_backup.to_str().unwrap(), None)
        .unwrap();

    // Pre-seed 3 future-dated safety backups.
    let gs = GenerationStore::new(dir.clone());
    fs::create_dir_all(gs.safety_backups_dir()).unwrap();
    for i in 0..3 {
        let name = BackupRetention::safety_file_name(
            FUTURE_NOW + i * 3_600,
            &format!("bbbbbbbb-0000-4000-8000-{i:012}"),
        );
        fs::write(gs.safety_backups_dir().join(name), b"future-safety").unwrap();
    }

    // Record the sole 166.66 yuan expense at BASE_NOW.
    record_expense(&app, "166.66", "sole-record", "k-16666");

    // Restore empty 0-tx backup while clock is earlier than existing safety backups.
    let res = app
        .restore_from_backup(
            empty_backup.to_str().unwrap(),
            "backup-password-123",
            "new-master-pw-123",
            false,
        )
        .unwrap();
    assert!(res.bootstrap.unlocked);
    assert_eq!(app.get_overview().unwrap().recent_transactions.len(), 0);

    let safety_path = PathBuf::from(
        res.safety_backup_path
            .expect("safety backup path must be preserved and returned"),
    );
    assert!(safety_path.exists());
    let prep = EncryptedBackupService::prepare(
        &safety_path,
        "backup-password-123",
        &dir.join("tmp-verify"),
    )
    .unwrap();
    assert_eq!(prep.summary.transaction_count, 1);
}

#[test]
fn h8_ipc_blocked_preservation_keeps_original_ledger_active_until_retry() {
    let dir = unique_dir("h8-blocked");
    let clock = Arc::new(AtomicI64::new(BASE_NOW));
    let app = setup_app(&dir, Arc::clone(&clock), PBKDF2_MIN_ITERATIONS);

    let empty_backup = dir.join("empty.abacusbackup");
    app.create_manual_backup(empty_backup.to_str().unwrap(), None)
        .unwrap();
    record_expense(&app, "13.00", "keep-13", "k-13");
    let gs = GenerationStore::new(dir.clone());
    let orig_gen_id = gs.read_active_pointer().unwrap().generation_id;
    app.lock_session().unwrap();

    // Block preserved_generations path.
    fs::write(gs.preserved_generations_dir(), b"blocked").unwrap();
    let err = app
        .restore_from_backup(
            empty_backup.to_str().unwrap(),
            "backup-password-123",
            "new-master-pw-123",
            false,
        )
        .unwrap_err();
    assert!(err.message.contains("原活动账本未变更"));
    assert_eq!(gs.read_active_pointer().unwrap().generation_id, orig_gen_id);
    assert!(
        app.unlock_with_password("master-password-123")
            .unwrap()
            .unlocked
    );
    assert_eq!(app.get_overview().unwrap().recent_transactions.len(), 1);

    // Unblock and retry locked restore -> succeeds and preserves 13.00 yuan generation.
    app.lock_session().unwrap();
    fs::remove_file(gs.preserved_generations_dir()).unwrap();
    let ok = app
        .restore_from_backup(
            empty_backup.to_str().unwrap(),
            "backup-password-123",
            "new-master-pw-123",
            false,
        )
        .unwrap();
    assert!(ok.bootstrap.unlocked);
    let preserved = PathBuf::from(ok.preserved_generation_path.unwrap());
    assert!(preserved
        .join("generations")
        .join(&orig_gen_id)
        .join("ledger.db")
        .exists());
}

#[test]
fn h4_ipc_restore_respects_late_lock_at_every_stage_and_concurrent_thread() {
    for hook_target in [
        RestoreStageHook::AfterPrepare,
        RestoreStageHook::AfterSafetyBackup,
        RestoreStageHook::BeforeInstallSession,
    ] {
        let dir = unique_dir("h4-hook");
        let clock = Arc::new(AtomicI64::new(BASE_NOW));
        let app = setup_app(&dir, Arc::clone(&clock), PBKDF2_MIN_ITERATIONS);
        let backup = dir.join("snap.abacusbackup");
        record_expense(&app, "25.00", "snap-tx", "k-25");
        app.create_manual_backup(backup.to_str().unwrap(), None)
            .unwrap();

        let res = app
            .restore_from_backup_with_options_and_hook(
                backup.to_str().unwrap(),
                "backup-password-123",
                "new-master-pw-123",
                false,
                None,
                false,
                |stage| {
                    if stage == hook_target {
                        app.lock_session().unwrap();
                    }
                },
            )
            .unwrap();

        assert!(
            !res.bootstrap.unlocked,
            "stage {hook_target:?} must stay locked"
        );
        assert!(!app.is_unlocked(), "stage {hook_target:?} must stay locked");
        assert!(!app.bootstrap().unwrap().unlocked);
        assert_eq!(app.get_overview().unwrap_err().code, codes::DATABASE_LOCKED);
        assert!(!res.new_recovery_key.is_empty());

        // Unlocking with the new password opens the restored ledger cleanly.
        assert!(
            app.unlock_with_password("new-master-pw-123")
                .unwrap()
                .unlocked
        );
        assert_eq!(app.get_overview().unwrap().recent_transactions.len(), 1);
    }

    // Multithreaded concurrent lock during restore.
    let dir = unique_dir("h4-thread");
    let clock = Arc::new(AtomicI64::new(BASE_NOW));
    let app = Arc::new(setup_app(&dir, Arc::clone(&clock), 120_000));
    let backup = dir.join("snap.abacusbackup");
    record_expense(&app, "30.00", "thread-tx", "k-30");
    app.create_manual_backup(backup.to_str().unwrap(), None)
        .unwrap();

    let barrier = Arc::new(Barrier::new(2));
    let a1 = Arc::clone(&app);
    let b1 = Arc::clone(&barrier);
    let bpath = backup.to_str().unwrap().to_owned();
    let restore_thread = thread::spawn(move || {
        a1.restore_from_backup_with_options_and_hook(
            &bpath,
            "backup-password-123",
            "new-master-pw-123",
            false,
            None,
            false,
            |stage| {
                if stage == RestoreStageHook::BeforeInstallSession {
                    b1.wait();
                    thread::sleep(std::time::Duration::from_millis(20));
                }
            },
        )
    });

    barrier.wait();
    app.lock_session().unwrap();
    let res = restore_thread.join().unwrap().unwrap();
    assert!(!res.bootstrap.unlocked);
    assert!(!app.is_unlocked());
    assert!(!app.bootstrap().unwrap().unlocked);
    assert!(
        app.unlock_with_password("new-master-pw-123")
            .unwrap()
            .unlocked
    );
}
