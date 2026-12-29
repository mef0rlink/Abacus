use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::{BiometricAvailability, SecuritySettings, ThemeMode};
use abacus_core::codes;
use abacus_core::domain::LedgerDate;
use abacus_data::{
    DevSecurityPlatform, EncryptedBackupService, GenerationStatus, GenerationStore,
    MockSecurityPlatform, PBKDF2_MIN_ITERATIONS,
};
use abacus_desktop::commands::execute_lock_with_effects;
use abacus_desktop::composition::{
    AppComposition, CompleteOnboardingRequest, CreateBudgetRequest, ExpenseRequest,
    LedgerFilterRequest, PurgeTrashGroupRequest, RestoreTrashGroupRequest, SoftDeleteBudgetRequest,
    SoftDeleteTransactionRequest, UpdateTransactionPayloadRequest, UpdateTransactionRequest,
};

fn fixed_clock() -> i64 {
    LedgerDate::new(2026, 10, 9).unwrap().to_epoch_days() * 86_400 + 4 * 3_600
}

fn unique_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "abacus-r-batch1-ipc-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn setup_basic_app(label: &str) -> (PathBuf, AppComposition) {
    let dir = unique_dir(label);
    let app = AppComposition::new_with_platform(
        dir.clone(),
        Arc::new(fixed_clock),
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
fn r03_r04_disabled_launch_auth_stays_locked_and_broadcasts_protection() {
    let dir = unique_dir("r03-r04");
    let app = AppComposition::new_with_platform(
        dir.clone(),
        Arc::new(fixed_clock),
        Box::new(DevSecurityPlatform::new(dir.join(".dev-creds"))),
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
    let mut sec = app.get_security_settings().unwrap().settings;
    sec.require_authentication_at_launch = false;
    app.update_security_settings(sec).unwrap();
    drop(app);

    // Cold start auto-unlocks once (shares persisted DevSecurityPlatform blob)
    let app2 = AppComposition::new_with_platform(
        dir.clone(),
        Arc::new(fixed_clock),
        Box::new(DevSecurityPlatform::new(dir.join(".dev-creds"))),
        PBKDF2_MIN_ITERATIONS,
    );
    assert!(app2.bootstrap().unwrap().unlocked);

    // Manual/idle lock re-enables protection on both windows and emits session-locked
    let mut protected = Vec::new();
    let mut events = Vec::new();
    execute_lock_with_effects(
        &app2,
        false,
        |label, flag| protected.push((label.to_owned(), flag)),
        |ev| events.push(ev.to_owned()),
    )
    .unwrap();
    assert_eq!(
        protected,
        vec![("main".to_owned(), true), ("quick-entry".to_owned(), true)]
    );
    assert_eq!(events, vec!["abacus://session-locked".to_owned()]);

    // Repeated bootstrap() calls MUST NOT undo the lock
    assert!(!app2.bootstrap().unwrap().unlocked);
    assert!(!app2.bootstrap().unwrap().unlocked);
    assert_eq!(
        app2.get_overview().unwrap_err().code,
        codes::DATABASE_LOCKED
    );

    // Unlock and verify system lock path also stays locked across bootstrap()
    assert!(
        app2.unlock_with_password("master-password-123")
            .unwrap()
            .unlocked
    );
    execute_lock_with_effects(&app2, true, |_, _| {}, |_| {}).unwrap();
    assert!(!app2.bootstrap().unwrap().unlocked);
    assert_eq!(
        app2.get_overview().unwrap_err().code,
        codes::DATABASE_LOCKED
    );
}

#[test]
fn r02_ipc_password_recovery_and_hello_toggle_reopen() {
    let dir = unique_dir("r02-ipc");
    let app = AppComposition::new_with_platform(
        dir.clone(),
        Arc::new(fixed_clock),
        Box::new(MockSecurityPlatform::new(BiometricAvailability::Available)),
        PBKDF2_MIN_ITERATIONS,
    );
    let rk1 = app.generate_onboarding_recovery_key();
    app.complete_onboarding(CompleteOnboardingRequest {
        password: "pw-initial-1234".into(),
        recovery_key: rk1.clone(),
        enable_windows_hello: false,
        theme: ThemeMode::System,
        daily_reminder_enabled: false,
        empty_day_reminder_enabled: false,
        reminder_hour: 21,
        reminder_minute: 0,
        first_budget: None,
    })
    .unwrap();

    // Change master password
    app.change_master_password("pw-initial-1234", "pw-changed-5678")
        .unwrap();
    // Rotate recovery key
    let rk2 = app.rotate_recovery_key("pw-changed-5678").unwrap();
    assert_ne!(rk2, rk1);
    // Toggle Windows Hello ON then OFF then ON
    let mut sec = app.get_security_settings().unwrap().settings;
    sec.windows_hello_enabled = true;
    app.update_security_settings(sec.clone()).unwrap();
    sec.windows_hello_enabled = false;
    app.update_security_settings(sec.clone()).unwrap();
    sec.windows_hello_enabled = true;
    app.update_security_settings(sec).unwrap();

    app.lock_session().unwrap();
    assert!(
        !app.unlock_with_password("pw-initial-1234")
            .unwrap()
            .unlocked
    );
    assert!(!app.unlock_with_recovery_key(&rk1).unwrap().unlocked);
    assert!(
        app.unlock_with_password("pw-changed-5678")
            .unwrap()
            .unlocked
    );
    app.lock_session().unwrap();
    assert!(app.unlock_with_recovery_key(&rk2).unwrap().unlocked);
    app.lock_session().unwrap();
    assert!(app.begin_windows_hello_unlock().unwrap().unlocked);
}

#[test]
fn r07_onboarding_bad_first_budget_or_date_leaves_directory_uninitialized() {
    let dir = unique_dir("r07");
    let app = AppComposition::new_with_platform(
        dir.clone(),
        Arc::new(fixed_clock),
        Box::new(MockSecurityPlatform::new(BiometricAvailability::Available)),
        PBKDF2_MIN_ITERATIONS,
    );
    let rk = app.generate_onboarding_recovery_key();
    // Case 1: amount 0
    let bad_amount = app.complete_onboarding(CompleteOnboardingRequest {
        password: "master-password-123".into(),
        recovery_key: rk.clone(),
        enable_windows_hello: true,
        theme: ThemeMode::Warm,
        daily_reminder_enabled: false,
        empty_day_reminder_enabled: false,
        reminder_hour: 21,
        reminder_minute: 0,
        first_budget: Some(CreateBudgetRequest {
            name: "测试预算".into(),
            amount_yuan: "0".into(),
            start_date: "2026-10-01".into(),
            end_date: "2026-10-31".into(),
        }),
    });
    assert!(bad_amount.is_err());
    assert!(!app.is_unlocked());
    assert_eq!(
        GenerationStore::new(dir.clone()).inspect(),
        GenerationStatus::Uninitialized
    );

    // Case 2: invalid date range (start > end)
    let bad_range = app.complete_onboarding(CompleteOnboardingRequest {
        password: "master-password-123".into(),
        recovery_key: rk.clone(),
        enable_windows_hello: true,
        theme: ThemeMode::Warm,
        daily_reminder_enabled: false,
        empty_day_reminder_enabled: false,
        reminder_hour: 21,
        reminder_minute: 0,
        first_budget: Some(CreateBudgetRequest {
            name: "测试预算".into(),
            amount_yuan: "10".into(),
            start_date: "2026-10-31".into(),
            end_date: "2026-10-01".into(),
        }),
    });
    assert!(bad_range.is_err());
    assert!(!app.is_unlocked());
    assert_eq!(
        GenerationStore::new(dir.clone()).inspect(),
        GenerationStatus::Uninitialized
    );

    // Retry with valid 10 yuan succeeds immediately
    let ok = app
        .complete_onboarding(CompleteOnboardingRequest {
            password: "master-password-123".into(),
            recovery_key: rk,
            enable_windows_hello: true,
            theme: ThemeMode::Warm,
            daily_reminder_enabled: false,
            empty_day_reminder_enabled: false,
            reminder_hour: 21,
            reminder_minute: 0,
            first_budget: Some(CreateBudgetRequest {
                name: "测试预算".into(),
                amount_yuan: "10".into(),
                start_date: "2026-10-01".into(),
                end_date: "2026-10-31".into(),
            }),
        })
        .unwrap();
    assert!(ok.initialized && ok.unlocked);
    assert_eq!(app.get_budgets_view().unwrap().budgets.len(), 1);
}

#[test]
fn r01_r05_r06_r08_backup_preview_digest_password_preservation_and_four_restore_paths() {
    let dir = unique_dir("r05-r08");
    let creds_dir = dir.join(".dev-creds");
    let app = AppComposition::new_with_platform(
        dir.clone(),
        Arc::new(fixed_clock),
        Box::new(DevSecurityPlatform::new(creds_dir.clone())),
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
    app.configure_backup_password("local-default-P1").unwrap();

    // Missing backup file returns INVALID_BACKUP (not STORAGE_ERROR)
    let missing_err = app
        .preview_backup(
            dir.join("missing.abacusbackup").to_str().unwrap(),
            "old-backup-P2",
        )
        .unwrap_err();
    assert_eq!(missing_err.code, codes::INVALID_BACKUP);

    // Backup A (1 tx, password P2)
    let p_e1 = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "12.00".into(),
            accounting_date: "2026-10-09".into(),
            category_id: Some("cat-preset-01".into()),
            budget_ids: vec![],
            note: "A1".into(),
        })
        .unwrap();
    app.commit_plan(&p_e1.plan_token, "k-e1", false).unwrap();
    let backup_a = dir.join("a.abacusbackup");
    app.create_manual_backup(backup_a.to_str().unwrap(), Some("old-backup-P2".into()))
        .unwrap();

    // Backup B (2 txs, password P2)
    let p_e2 = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "20.00".into(),
            accounting_date: "2026-10-09".into(),
            category_id: Some("cat-preset-01".into()),
            budget_ids: vec![],
            note: "B2".into(),
        })
        .unwrap();
    app.commit_plan(&p_e2.plan_token, "k-e2", false).unwrap();
    let backup_b = dir.join("b.abacusbackup");
    app.create_manual_backup(backup_b.to_str().unwrap(), Some("old-backup-P2".into()))
        .unwrap();

    // R01 Entry 1: Fresh device restore -> no preserved directory needed
    let fresh_dir = unique_dir("r01-fresh");
    let fresh_app = AppComposition::new_with_platform(
        fresh_dir.clone(),
        Arc::new(fixed_clock),
        Box::new(DevSecurityPlatform::new(fresh_dir.join(".dev-creds"))),
        PBKDF2_MIN_ITERATIONS,
    );
    let fresh_restored = fresh_app
        .restore_from_backup(
            backup_b.to_str().unwrap(),
            "old-backup-P2",
            "fresh-master-pw",
            false,
        )
        .unwrap();
    assert!(fresh_restored.preserved_generation_path.is_none());
    assert!(fresh_restored.safety_backup_path.is_none());
    assert!(fresh_restored.bootstrap.unlocked);

    // R05: Preview A, replace file at path A with B -> restore MUST reject with BACKUP_FILE_CHANGED
    let preview_a = app
        .preview_backup(backup_a.to_str().unwrap(), "old-backup-P2")
        .unwrap();
    assert_eq!(preview_a.summary.transaction_count, 1);
    fs::copy(&backup_b, &backup_a).unwrap();
    let changed_err = app
        .restore_from_backup_with_options(
            backup_a.to_str().unwrap(),
            "old-backup-P2",
            "new-master-pw-1",
            false,
            Some(&preview_a.file_sha256),
            false,
        )
        .unwrap_err();
    assert_eq!(changed_err.code, codes::BACKUP_FILE_CHANGED);

    // R01 Entry 2 + R08: Re-preview and restore while unlocked (preserve P1!)
    let preview_a2 = app
        .preview_backup(backup_a.to_str().unwrap(), "old-backup-P2")
        .unwrap();
    assert_eq!(preview_a2.summary.transaction_count, 2);
    let restored = app
        .restore_from_backup_with_options(
            backup_a.to_str().unwrap(),
            "old-backup-P2",
            "new-master-pw-1",
            false,
            Some(&preview_a2.file_sha256),
            false,
        )
        .unwrap();
    assert!(!restored.safety_backup_used_import_password);
    let safety_path = PathBuf::from(restored.safety_backup_path.unwrap());
    assert!(EncryptedBackupService::prepare(
        &safety_path,
        "local-default-P1",
        &dir.join("tmp-check"),
    )
    .is_ok());
    assert!(
        EncryptedBackupService::prepare(&safety_path, "old-backup-P2", &dir.join("tmp-check"),)
            .is_err()
    );

    // Subsequent manual backup with default password MUST still use P1
    let manual_after = dir.join("after.abacusbackup");
    app.create_manual_backup(manual_after.to_str().unwrap(), None)
        .unwrap();
    assert!(EncryptedBackupService::prepare(
        &manual_after,
        "local-default-P1",
        &dir.join("tmp-check"),
    )
    .is_ok());
    assert!(EncryptedBackupService::prepare(
        &manual_after,
        "old-backup-P2",
        &dir.join("tmp-check"),
    )
    .is_err());

    // R08: Opt-in replace_default_backup_password=true updates default password to P2
    let restored_replace = app
        .restore_from_backup_with_options(
            backup_b.to_str().unwrap(),
            "old-backup-P2",
            "replaced-pw-123",
            false,
            None,
            true,
        )
        .unwrap();
    assert!(!restored_replace.safety_backup_used_import_password);
    let manual_p2 = dir.join("after-p2.abacusbackup");
    app.create_manual_backup(manual_p2.to_str().unwrap(), None)
        .unwrap();
    assert!(
        EncryptedBackupService::prepare(&manual_p2, "old-backup-P2", &dir.join("tmp-check"),)
            .is_ok()
    );

    // R08: Unlocked restore when NO local default backup password is configured uses import password
    let no_bpw_dir = unique_dir("r08-nobpw");
    let no_bpw_app = AppComposition::new_with_platform(
        no_bpw_dir.clone(),
        Arc::new(fixed_clock),
        Box::new(DevSecurityPlatform::new(no_bpw_dir.join(".dev-creds"))),
        PBKDF2_MIN_ITERATIONS,
    );
    let no_bpw_rk = no_bpw_app.generate_onboarding_recovery_key();
    no_bpw_app
        .complete_onboarding(CompleteOnboardingRequest {
            password: "master-password-123".into(),
            recovery_key: no_bpw_rk,
            enable_windows_hello: false,
            theme: ThemeMode::System,
            daily_reminder_enabled: false,
            empty_day_reminder_enabled: false,
            reminder_hour: 21,
            reminder_minute: 0,
            first_budget: None,
        })
        .unwrap();
    let res_no_bpw = no_bpw_app
        .restore_from_backup(
            backup_b.to_str().unwrap(),
            "old-backup-P2",
            "new-master-pw-no-bpw",
            false,
        )
        .unwrap();
    assert!(res_no_bpw.safety_backup_used_import_password);
    let no_bpw_safety = PathBuf::from(res_no_bpw.safety_backup_path.unwrap());
    assert!(EncryptedBackupService::prepare(
        &no_bpw_safety,
        "old-backup-P2",
        &no_bpw_dir.join("tmp-check"),
    )
    .is_ok());

    // R01 Entry 3: Locked restore preserves old generation directory AND old auto-unlock DPAPI blob
    let mut sec = app.get_security_settings().unwrap().settings;
    sec.require_authentication_at_launch = false;
    app.update_security_settings(sec).unwrap();
    let old_gen_id = GenerationStore::new(dir.clone())
        .read_active_pointer()
        .unwrap()
        .generation_id;
    let old_auto_blob = creds_dir.join(format!("auto-{old_gen_id}.sealed"));
    assert!(old_auto_blob.exists());
    app.lock_session().unwrap();
    let locked_restored = app
        .restore_from_backup(
            backup_b.to_str().unwrap(),
            "old-backup-P2",
            "locked-restore-pw",
            false,
        )
        .unwrap();
    let preserved = PathBuf::from(
        locked_restored
            .preserved_generation_path
            .expect("locked restore must preserve old generation"),
    );
    assert!(preserved
        .join("generations")
        .join(&old_gen_id)
        .join("ledger.db")
        .exists());
    assert!(old_auto_blob.exists());
    assert!(locked_restored.bootstrap.unlocked);

    // R01 Entry 4 + R06: Remove active_generation.json -> bootstrap() enters recovery_needed;
    // restoring from recovery_needed preserves the orphaned generation directory.
    app.lock_session().unwrap();
    drop(app);
    let gen_store = GenerationStore::new(dir.clone());
    let orphan_gen_id = gen_store.read_active_pointer().unwrap().generation_id;
    fs::remove_file(gen_store.pointer_path()).unwrap();
    let app_orphan = AppComposition::new_with_platform(
        dir.clone(),
        Arc::new(fixed_clock),
        Box::new(DevSecurityPlatform::new(creds_dir)),
        PBKDF2_MIN_ITERATIONS,
    );
    let boot_orphan = app_orphan.bootstrap().unwrap();
    assert!(boot_orphan.initialized);
    assert!(boot_orphan.recovery_needed);
    assert!(!boot_orphan.unlocked);
    assert!(boot_orphan
        .recovery_message
        .as_deref()
        .unwrap_or("")
        .contains("遗留代次"));
    let orphan_restored = app_orphan
        .restore_from_backup(
            backup_b.to_str().unwrap(),
            "old-backup-P2",
            "recovered-master-pw",
            false,
        )
        .unwrap();
    let orphan_preserved = PathBuf::from(
        orphan_restored
            .preserved_generation_path
            .expect("corrupt/orphan restore must preserve old generation"),
    );
    assert!(orphan_preserved
        .join("generations")
        .join(&orphan_gen_id)
        .join("ledger.db")
        .exists());
    assert!(orphan_restored.bootstrap.unlocked);
}

#[test]
fn r09_r10_ipc_budget_evacuation_dependency_preview_and_deleted_link_lifecycle() {
    let (_dir, app) = setup_basic_app("r09-r10");
    let p_b = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "IPC待迁出预算".into(),
            amount_yuan: "100".into(),
            start_date: "2026-10-01".into(),
            end_date: "2026-10-31".into(),
        })
        .unwrap();
    app.commit_plan(&p_b.plan_token, "k-b", false).unwrap();
    let budgets_view = app.get_budgets_view().unwrap();
    let bid = budgets_view.budgets[0].summary.id.clone();
    let unallocated_pool_id = budgets_view.unallocated_pool_id.clone();

    // Active expense e1 & trashed expense e2 linked to budget
    let p_e1 = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "20.00".into(),
            accounting_date: "2026-10-09".into(),
            category_id: Some("cat-preset-01".into()),
            budget_ids: vec![bid.clone()],
            note: "活动支出".into(),
        })
        .unwrap();
    app.commit_plan(&p_e1.plan_token, "k-e1", false).unwrap();
    let p_e2 = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "10.00".into(),
            accounting_date: "2026-10-09".into(),
            category_id: Some("cat-preset-01".into()),
            budget_ids: vec![bid.clone()],
            note: "待删支出".into(),
        })
        .unwrap();
    app.commit_plan(&p_e2.plan_token, "k-e2", false).unwrap();
    let page = app.get_ledger_page(None, None, 30, 0).unwrap();
    let e1_id = page
        .items
        .iter()
        .find(|t| t.note == "活动支出")
        .unwrap()
        .id
        .clone();
    let e2_id = page
        .items
        .iter()
        .find(|t| t.note == "待删支出")
        .unwrap()
        .id
        .clone();

    let p_del_e2 = app
        .prepare_soft_delete_transaction(SoftDeleteTransactionRequest {
            transaction_id: e2_id,
            replacement_selections: vec![],
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&p_del_e2.plan_token, "k-del-e2", false)
        .unwrap();

    // R09: preview shows 80 yuan remaining, 1 active + 1 trashed dependency; direct delete rejected
    let del_prev = app.preview_soft_delete_budget(&bid).unwrap();
    assert!(del_prev.requires_evacuation);
    assert_eq!(del_prev.remaining_balance_cents, 8_000);
    assert_eq!(del_prev.active_linked_expense_count, 1);
    assert_eq!(del_prev.trashed_linked_expense_group_count, 1);
    assert_eq!(
        app.prepare_soft_delete_budget(SoftDeleteBudgetRequest {
            budget_id: bid.clone(),
            expected_revision: Some(del_prev.revision),
            evacuate_to_pool_id: None,
        })
        .unwrap_err()
        .code,
        codes::BUDGET_HAS_POSITIVE_BALANCE
    );

    // Evacuate 80 yuan to unallocated pool atomically & verify in get_funds_view
    let p_del_b = app
        .prepare_soft_delete_budget(SoftDeleteBudgetRequest {
            budget_id: bid.clone(),
            expected_revision: Some(del_prev.revision),
            evacuate_to_pool_id: Some(unallocated_pool_id),
        })
        .unwrap();
    app.commit_plan(&p_del_b.plan_token, "k-del-b", false)
        .unwrap();
    let funds = app.get_funds_view().unwrap();
    assert_eq!(funds.unallocated_balance_cents, 8_000);
    assert!(funds
        .recent_transfers
        .iter()
        .any(|t| t.command_kind == "soft_delete_budget" && t.amount_cents == 8_000));

    // R10: Purge preview reports active + trashed dependencies; purge succeeds
    let trash = app.get_trash_view().unwrap();
    let b_grp_id = trash
        .groups
        .iter()
        .find(|g| g.primary_kind == "budget")
        .unwrap()
        .group_id
        .clone();
    let e2_grp_id = trash
        .groups
        .iter()
        .find(|g| g.primary_kind == "expense")
        .unwrap()
        .group_id
        .clone();
    let purge_prev = app.preview_purge_trash_group(&b_grp_id).unwrap();
    assert_eq!(purge_prev.active_linked_expense_count, 1);
    assert_eq!(purge_prev.trashed_linked_expense_group_count, 1);
    let p_purge = app
        .prepare_purge_trash_group(PurgeTrashGroupRequest {
            group_id: b_grp_id,
            evacuate_to_pool_id: None,
        })
        .unwrap();
    app.commit_plan(&p_purge.plan_token, "k-purge-b", false)
        .unwrap();

    // Ledger reports is_deleted=true on the purged budget link
    let ledger_after = app.get_ledger_page(None, None, 30, 0).unwrap();
    let e1_after = ledger_after.items.iter().find(|t| t.id == e1_id).unwrap();
    assert_eq!(e1_after.linked_budgets.len(), 1);
    assert!(e1_after.linked_budgets[0].is_deleted);

    // Edit note while keeping deleted link succeeds; then unlink succeeds
    let p_note = app
        .prepare_update_transaction(UpdateTransactionRequest {
            transaction_id: e1_id.clone(),
            payload: UpdateTransactionPayloadRequest::Expense {
                amount_yuan: "20.00".into(),
                accounting_date: "2026-10-09".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![bid],
                note: "保留失效关联改备注".into(),
            },
            replacement_selections: vec![],
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&p_note.plan_token, "k-note", false)
        .unwrap();
    let p_unlink = app
        .prepare_update_transaction(UpdateTransactionRequest {
            transaction_id: e1_id,
            payload: UpdateTransactionPayloadRequest::Expense {
                amount_yuan: "20.00".into(),
                accounting_date: "2026-10-09".into(),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![],
                note: "解绑完成".into(),
            },
            replacement_selections: vec![],
            expected_revision: None,
        })
        .unwrap();
    app.commit_plan(&p_unlink.plan_token, "k-unlink", false)
        .unwrap();

    // Trashed expense preview reports invalid_linked_budgets & restores cleanly when unlinked
    let rest_prev = app.preview_restore_trash_group(e2_grp_id.clone()).unwrap();
    assert!(rest_prev.is_feasible);
    assert_eq!(rest_prev.invalid_linked_budgets.len(), 1);
    let p_rest = app
        .prepare_restore_trash_group(RestoreTrashGroupRequest {
            group_id: e2_grp_id,
            replacement_selections: vec![],
            expected_revision: Some(rest_prev.revision),
            unlink_deleted_budgets: true,
        })
        .unwrap();
    app.commit_plan(&p_rest.plan_token, "k-rest-e2", false)
        .unwrap();
}

#[test]
fn r11_and_r28_ipc_filter_and_theme_preservation() {
    let (_dir, app) = setup_basic_app("r11-r28");
    let p_b = app
        .prepare_create_budget(CreateBudgetRequest {
            name: "IPC预算".into(),
            amount_yuan: "100".into(),
            start_date: "2026-10-01".into(),
            end_date: "2026-10-31".into(),
        })
        .unwrap();
    app.commit_plan(&p_b.plan_token, "k-b", false).unwrap();
    let bid = app.get_budgets_view().unwrap().budgets[0]
        .summary
        .id
        .clone();

    let p_e = app
        .prepare_expense(ExpenseRequest {
            amount_yuan: "15.00".into(),
            accounting_date: "2026-10-09".into(),
            category_id: Some("cat-preset-01".into()),
            budget_ids: vec![bid.clone()],
            note: "午饭".into(),
        })
        .unwrap();
    app.commit_plan(&p_e.plan_token, "k-e", false).unwrap();

    let page = app
        .get_ledger_page(
            None,
            Some(LedgerFilterRequest {
                budget_id: Some(bid),
                ..Default::default()
            }),
            30,
            0,
        )
        .unwrap();
    assert_eq!(page.total_count, 1);
    assert_eq!(page.totals.gross_expense_cents, 1_500);

    // R28: set_theme updates SecuritySettings.appearance_theme consistently across lock/unlock
    app.set_theme(ThemeMode::Dark).unwrap();
    let view = app.get_security_settings().unwrap();
    assert_eq!(view.settings.appearance_theme, ThemeMode::Dark);
    let updated = SecuritySettings {
        auto_lock: abacus_core::application::AutoLockInterval::FifteenMinutes,
        ..view.settings
    };
    let after = app.update_security_settings(updated).unwrap();
    assert_eq!(after.settings.appearance_theme, ThemeMode::Dark);
    app.lock_session().unwrap();
    assert!(
        app.unlock_with_password("master-password-123")
            .unwrap()
            .unlocked
    );
    assert_eq!(app.bootstrap().unwrap().theme, ThemeMode::Dark);
}
