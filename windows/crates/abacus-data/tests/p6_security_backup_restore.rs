use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

use abacus_core::application::{
    AutoLockInterval, BiometricAvailability, BiometricOutcome, LedgerCommand, LedgerCoordinator,
};
use abacus_core::codes;
use abacus_core::domain::{
    compute_pool_balance, CreateBudgetInput, DateRange, IncomeAllocationInput, LedgerDate, Money,
    RecordExpenseInput, RecordIncomeInput, RecordRefundInput, TransactionTimestamps,
    TransferFundsInput,
};
use abacus_data::crypto::{base64, hex};
use abacus_data::storage::backup::BACKUP_MAGIC;
use abacus_data::{
    generate_uuid_v4, hkdf_sha256_derive_key, store_windows_hello_dek, unlock_windows_hello_dek,
    validate_grdb_database, BackupRetention, CsvExportService, DataError, Dek,
    EncryptedBackupService, GenerationFaultPoint, GenerationRestoreService, GenerationStatus,
    GenerationStore, LedgerSchema, MockSecurityPlatform, RecoveryKey, SecureLedgerOpener,
    SecurityEnvelope, SecuritySettingsStore, SqlCipherDatabase, SqlCipherLedgerStore,
    PBKDF2_MIN_ITERATIONS, SAVINGS_POOL_ID, UNALLOCATED_POOL_ID,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static CTR: AtomicU64 = AtomicU64::new(0);
        let id = CTR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "abacus-p6-data-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixed_now() -> i64 {
    LedgerDate::new(2026, 10, 9).unwrap().to_epoch_days() * 86_400 + 4 * 3_600
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn hkdf_kat_base64_recovery_key_and_three_path_envelope() {
    // RFC 5869 Test Case 1 (SHA-256)
    let ikm = [0x0bu8; 22];
    let salt: [u8; 13] = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c,
    ];
    let info: [u8; 10] = [0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9];
    let okm = hkdf_sha256_derive_key(&ikm, Some(&salt), &info).unwrap();
    assert_eq!(
        hex::encode_lower(okm.as_slice()),
        "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf"
    );

    // Base64 strict round-trip & invalid rejection
    assert_eq!(base64::encode(b"Abacus"), "QWJhY3Vz");
    assert_eq!(base64::decode("QWJhY3Vz").unwrap(), b"Abacus");
    assert!(base64::decode("not!base64").is_err());

    // 58-char Base32 recovery key format, whitespace/dash/case tolerance, and tamper rejection
    let rk = RecoveryKey::generate();
    let formatted = rk.formatted();
    let compact: String = formatted.chars().filter(|c| *c != '-').collect();
    assert_eq!(compact.len(), 58);
    assert!(RecoveryKey::parse(&formatted.to_lowercase()).unwrap() == rk);
    assert!(RecoveryKey::parse(&format!("  {compact}  ")).unwrap() == rk);

    let mut tampered = compact.clone();
    let last = tampered.pop().unwrap();
    tampered.push(if last == 'A' { 'B' } else { 'A' });
    let err = RecoveryKey::parse(&tampered).err().unwrap();
    assert!(err.to_string().contains(codes::INVALID_RECOVERY_KEY));

    // SecurityEnvelope v2: password + recovery key + Windows Hello (must verify consent first!)
    let dek = Dek::generate();
    let gen_id = generate_uuid_v4();
    let platform = MockSecurityPlatform::new(BiometricAvailability::Available);
    let cred_id = store_windows_hello_dek(&platform, &gen_id, &dek).unwrap();
    let env = SecurityEnvelope::create(
        &dek,
        "strong-pass-123",
        &rk,
        &gen_id,
        PBKDF2_MIN_ITERATIONS,
        fixed_now(),
        Some(cred_id),
    )
    .unwrap();

    // Password path
    assert_eq!(
        env.unwrap_with_password("strong-pass-123")
            .unwrap()
            .as_bytes(),
        dek.as_bytes()
    );
    assert!(env.unwrap_with_password("wrong-pass-123").is_err());

    // Recovery path
    assert_eq!(
        env.unwrap_with_recovery(&rk).unwrap().as_bytes(),
        dek.as_bytes()
    );
    assert!(env.unwrap_with_recovery(&RecoveryKey::generate()).is_err());

    // Windows Hello refused BEFORE unprotect when consent fails
    platform.push_outcomes([BiometricOutcome::Cancelled]);
    assert!(unlock_windows_hello_dek(&platform, &gen_id).is_err());
    assert_eq!(platform.consent_call_count(), 1);
    assert_eq!(platform.unprotect_call_count(), 0);

    // Verified consent allows DPAPI unprotect
    platform.push_outcomes([BiometricOutcome::Verified]);
    let bio_dek = unlock_windows_hello_dek(&platform, &gen_id).unwrap();
    assert_eq!(bio_dek.as_bytes(), dek.as_bytes());
    assert_eq!(platform.unprotect_call_count(), 1);
}

#[test]
fn real_macos_backup_sample_restores_and_validates_on_windows() {
    let dir = TempDir::new("macos-interop");
    let sample_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("macos-sample.abacusbackup");
    assert!(
        sample_path.exists(),
        "macos-sample.abacusbackup fixture missing"
    );

    let prepared = EncryptedBackupService::prepare(
        &sample_path,
        "backup-test-password",
        &dir.path().join("tmp"),
    )
    .expect("prepare macOS ABACUSB1 backup");
    assert_eq!(prepared.summary.schema_version, 5);
    assert_eq!(prepared.summary.transaction_count, 3);
    assert_eq!(prepared.summary.budget_count, 1);

    // Wrong password rejected
    assert!(EncryptedBackupService::prepare(
        &sample_path,
        "wrong-backup-password",
        &dir.path().join("tmp"),
    )
    .is_err());

    // Restore into a fresh GenerationStore
    let gen_store = GenerationStore::new(dir.path().join("ledger"));
    let new_rk = RecoveryKey::generate();
    let restored = GenerationRestoreService::restore(
        &prepared,
        None,
        &gen_store,
        None,
        "restored-win-pw",
        &new_rk,
        fixed_now(),
        PBKDF2_MIN_ITERATIONS,
        |_| Ok(()),
    )
    .expect("atomic restore from macOS sample");
    drop(prepared);

    let mut opened =
        SecureLedgerOpener::open_generation(&gen_store, &restored.dek, fixed_now(), |_| Ok(()))
            .expect("reopen restored generation");

    let snap = abacus_core::application::LedgerStore::load_snapshot(&mut opened.store).unwrap();
    let live_txs: Vec<_> = snap
        .transactions
        .iter()
        .filter(|t| t.deleted_at.is_none())
        .collect();
    assert_eq!(live_txs.len(), 3);
    let canary_tx = live_txs.iter().find(|t| t.id == "income-h").unwrap();
    assert_eq!(canary_tx.note, "P6-secret-canary");
    assert!(snap.budgets.iter().any(|b| b.id == "budget-h"));
    assert_eq!(
        compute_pool_balance(&snap.savings_pool_id, &snap.postings).unwrap(),
        Money::from_cents(15_000)
    );
    assert_eq!(
        compute_pool_balance(&snap.unallocated_pool_id, &snap.postings).unwrap(),
        Money::from_cents(35_000)
    );

    // N8: Verify budget original quota, spent, balance, total_funded, and explicit import warning
    let budgets_view = opened
        .store
        .query_budgets_view(LedgerDate::new(2026, 10, 9).unwrap())
        .unwrap();
    let bh = budgets_view
        .budgets
        .iter()
        .find(|b| b.summary.id == "budget-h")
        .expect("budget-h present in budgets view");
    assert_eq!(bh.summary.amount_cents, 10_000);
    assert_eq!(bh.summary.spent_cents, 800);
    assert_eq!(bh.summary.balance_cents, 9_200);
    assert_eq!(bh.summary.total_funded_cents, 10_000);
    assert!(
        !restored.import_warnings.is_empty(),
        "expected explicit warning when folding GRDB creation snapshot into initial quota"
    );

    let settings = SecuritySettingsStore::load(&opened.store).unwrap();
    assert_eq!(settings.auto_lock, AutoLockInterval::FifteenMinutes);

    // Zero plaintext canary on disk
    let db_bytes = fs::read(gen_store.database_file(&restored.pointer.generation_id)).unwrap();
    assert!(!contains_bytes(&db_bytes, b"P6-secret-canary"));
}

#[test]
fn windows_roundtrip_backup_grdb_interop_fault_injection_and_downgrade_reject() {
    let dir = TempDir::new("win-roundtrip");
    let now = fixed_now();
    let day = LedgerDate::new(2026, 10, 9).unwrap();
    let gen_store = GenerationStore::new(dir.path().join("ledger"));
    let dek = Dek::generate();
    let rk = RecoveryKey::generate();
    let gen_id = generate_uuid_v4();
    let env = SecurityEnvelope::create(
        &dek,
        "local-pw-1234",
        &rk,
        &gen_id,
        PBKDF2_MIN_ITERATIONS,
        now,
        None,
    )
    .unwrap();
    let opened = SecureLedgerOpener::create_generation(&gen_store, &dek, &env, now).unwrap();

    let coord = LedgerCoordinator::new_unlocked(opened.store);
    let ts = TransactionTimestamps::new(now, day, now);
    coord
        .execute(
            &LedgerCommand::CreateBudget {
                input: CreateBudgetInput {
                    operation_id: "op-b1".into(),
                    budget_id: "b1".into(),
                    pool_id: "pool-b1".into(),
                    name: "十月预算".into(),
                    amount: Money::from_cents(50_000),
                    range: DateRange::new(
                        LedgerDate::new(2026, 10, 1).unwrap(),
                        LedgerDate::new(2026, 10, 31).unwrap(),
                    )
                    .unwrap(),
                    recorded_at: now,
                },
                today: day,
            },
            "k-b1",
            false,
        )
        .unwrap();
    coord
        .execute(
            &LedgerCommand::RecordIncome(RecordIncomeInput {
                operation_id: "op-i1".into(),
                transaction_id: "tx-i1".into(),
                amount: Money::from_cents(80_000),
                timestamps: ts,
                category_id: None,
                allocations: vec![IncomeAllocationInput {
                    target_pool_id: UNALLOCATED_POOL_ID.into(),
                    amount: Money::from_cents(80_000),
                }],
                note: "WIN_SECRET_CANARY_42".into(),
            }),
            "k-i1",
            false,
        )
        .unwrap();
    coord
        .execute(
            &LedgerCommand::RecordExpense(RecordExpenseInput {
                operation_id: "op-e1".into(),
                transaction_id: "tx-e1".into(),
                amount: Money::from_cents(10_000),
                timestamps: ts,
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec!["b1".into()],
                note: "=SUM(1,2) formula".into(),
            }),
            "k-e1",
            false,
        )
        .unwrap();
    coord
        .execute(
            &LedgerCommand::RecordRefund(RecordRefundInput {
                operation_id: "op-r1".into(),
                transaction_id: "tx-r1".into(),
                original_expense_id: "tx-e1".into(),
                amount: Money::from_cents(2_500),
                timestamps: ts,
                note: "退款备注".into(),
            }),
            "k-r1",
            false,
        )
        .unwrap();
    coord
        .execute(
            &LedgerCommand::TransferFunds(TransferFundsInput {
                operation_id: "op-tr1".into(),
                from_pool_id: UNALLOCATED_POOL_ID.into(),
                to_pool_id: SAVINGS_POOL_ID.into(),
                amount: Money::from_cents(20_000),
                recorded_at: now,
            }),
            "k-tr1",
            false,
        )
        .unwrap();

    // CSV export check (BOM + formula injection + Shanghai offset + CRLF)
    let csv_path = dir.path().join("export.csv");
    let count = coord
        .with_store(|s| {
            CsvExportService::export_to_file(s, &csv_path)
                .map_err(|e| abacus_core::CoreError::Storage(e.to_string()))
        })
        .unwrap();
    assert_eq!(count, 3);
    let csv_bytes = fs::read(&csv_path).unwrap();
    assert!(csv_bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
    let csv_text = String::from_utf8(csv_bytes[3..].to_vec()).unwrap();
    assert!(csv_text.contains("\r\n"));
    assert!(csv_text.contains("\"'=SUM(1,2) formula\""));
    assert!(csv_text.contains("+08:00"));

    // Create ABACUSB1 backup
    let backup_path = dir.path().join("win.abacusbackup");
    let summary = coord
        .with_store(|s| {
            EncryptedBackupService::create(
                s.database(),
                "backup-pw-5678",
                &backup_path,
                &gen_store.temp_dir(),
                now,
                PBKDF2_MIN_ITERATIONS,
                |_| Ok(()),
            )
            .map_err(|e| abacus_core::CoreError::Storage(e.to_string()))
        })
        .unwrap();
    assert_eq!(summary.transaction_count, 3);
    let raw_backup = fs::read(&backup_path).unwrap();
    assert!(raw_backup.starts_with(BACKUP_MAGIC));
    assert!(!contains_bytes(&raw_backup, b"WIN_SECRET_CANARY_42"));

    // Verify GRDB v5 compatibility on the extracted payload
    let prep =
        EncryptedBackupService::prepare(&backup_path, "backup-pw-5678", &gen_store.temp_dir())
            .unwrap();
    let grdb_db = prep.open_payload_readonly().unwrap();
    let grdb_sum = validate_grdb_database(&grdb_db).unwrap();
    assert_eq!(grdb_sum.transaction_count, 3);
    assert_eq!(grdb_sum.budget_count, 1);
    drop(grdb_db);

    // Fault injection before pointer switch must keep old pointer & bytes intact
    let old_ptr_bytes = fs::read(gen_store.pointer_path()).unwrap();
    for fp in [
        GenerationFaultPoint::SafetyBackupCreated,
        GenerationFaultPoint::NewGenerationPrepared,
        GenerationFaultPoint::EnvelopeWritten,
    ] {
        let res = coord.with_store(|s| {
            GenerationRestoreService::restore(
                &prep,
                Some(s.database()),
                &gen_store,
                Some("backup-pw-5678"),
                "new-local-pw",
                &RecoveryKey::generate(),
                now,
                PBKDF2_MIN_ITERATIONS,
                |p| {
                    if p == fp {
                        Err(DataError::Core(abacus_core::CoreError::validation(
                            codes::OPERATION_CANCELLED,
                            "injected",
                        )))
                    } else {
                        Ok(())
                    }
                },
            )
            .map_err(|e| abacus_core::CoreError::Storage(e.to_string()))
        });
        assert!(res.is_err());
        assert_eq!(fs::read(gen_store.pointer_path()).unwrap(), old_ptr_bytes);
    }

    // Successful restore switches generation and creates a safety backup
    let restored = coord
        .with_store(|s| {
            GenerationRestoreService::restore(
                &prep,
                Some(s.database()),
                &gen_store,
                Some("backup-pw-5678"),
                "new-local-pw",
                &RecoveryKey::generate(),
                now,
                PBKDF2_MIN_ITERATIONS,
                |_| Ok(()),
            )
            .map_err(|e| abacus_core::CoreError::Storage(e.to_string()))
        })
        .unwrap();
    assert!(restored.safety_backup_path.is_some());
    assert_ne!(restored.pointer.generation_id, gen_id);

    // Trailing byte tampering rejected
    let mut tampered = raw_backup.clone();
    tampered.push(0x00);
    let tampered_path = dir.path().join("tampered.abacusbackup");
    fs::write(&tampered_path, tampered).unwrap();
    assert!(EncryptedBackupService::prepare(
        &tampered_path,
        "backup-pw-5678",
        &gen_store.temp_dir(),
    )
    .is_err());

    // Schema downgrade rejected (`user_version = 6`)
    let future_dir = TempDir::new("future-schema");
    let f_store = GenerationStore::new(future_dir.path().to_path_buf());
    let f_dek = Dek::generate();
    let f_id = generate_uuid_v4();
    let f_env = SecurityEnvelope::create(
        &f_dek,
        "pw-12345678",
        &RecoveryKey::generate(),
        &f_id,
        PBKDF2_MIN_ITERATIONS,
        now,
        None,
    )
    .unwrap();
    let f_open = SecureLedgerOpener::create_generation(&f_store, &f_dek, &f_env, now).unwrap();
    f_open.store.database().set_user_version(6).unwrap();
    drop(f_open);
    let downgrade_err = SecureLedgerOpener::open_generation(&f_store, &f_dek, now, |_| Ok(()));
    assert!(downgrade_err
        .err()
        .unwrap()
        .to_string()
        .contains(codes::BACKUP_INCOMPATIBLE));
}

#[test]
fn backup_retention_keeps_7_daily_4_weekly_and_3_safety() {
    let base_day = LedgerDate::new(2026, 10, 20).unwrap().to_epoch_days() * 86_400 + 14 * 3_600;
    let mut entries = Vec::new();
    for d in 0..35 {
        let ts = base_day - d * 86_400;
        let name = BackupRetention::auto_file_name(ts, &format!("00000000-0000-4000-8000-{d:012}"));
        entries.push((d, name));
    }
    let deleted = BackupRetention::items_to_delete_auto(&entries);
    let kept = entries.len() - deleted.len();
    assert!((7..=10).contains(&kept));

    let safety: Vec<(i64, String)> = (0..6)
        .map(|i| {
            (
                i,
                BackupRetention::safety_file_name(
                    base_day - i * 3_600,
                    &format!("00000000-0000-4000-8000-{i:012}"),
                ),
            )
        })
        .collect();
    assert_eq!(BackupRetention::items_to_delete_safety(&safety, 3).len(), 3);
}

#[test]
fn w01_concurrent_init_w07_missing_db_and_w28_schema_and_custom_pool_ids() {
    // W01: 4 threads race to initialize the same empty directory; exactly 1 succeeds.
    let w01_dir = TempDir::new("w01-race");
    let barrier = Arc::new(Barrier::new(4));
    let root = w01_dir.path().to_path_buf();
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let b = Arc::clone(&barrier);
            let r = root.clone();
            thread::spawn(move || {
                let store = GenerationStore::new(r);
                let dek = Dek::generate();
                let gid = generate_uuid_v4();
                let env = SecurityEnvelope::create(
                    &dek,
                    "race-pass-123",
                    &RecoveryKey::generate(),
                    &gid,
                    PBKDF2_MIN_ITERATIONS,
                    fixed_now(),
                    None,
                )
                .unwrap();
                b.wait();
                SecureLedgerOpener::create_generation(&store, &dek, &env, fixed_now()).is_ok()
            })
        })
        .collect();
    let successes = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .filter(|ok| *ok)
        .count();
    assert_eq!(
        successes, 1,
        "exactly one racer must initialize the directory"
    );

    // W07: deleting ledger.db while keeping pointer/envelope returns MISSING_DATABASE and does NOT recreate empty DB
    let w07_dir = TempDir::new("w07-missing");
    let gs = GenerationStore::new(w07_dir.path().to_path_buf());
    let dek = Dek::generate();
    let gid = generate_uuid_v4();
    let env = SecurityEnvelope::create(
        &dek,
        "w07-pass-123",
        &RecoveryKey::generate(),
        &gid,
        PBKDF2_MIN_ITERATIONS,
        fixed_now(),
        None,
    )
    .unwrap();
    let opened = SecureLedgerOpener::create_generation(&gs, &dek, &env, fixed_now()).unwrap();
    drop(opened);
    let db_path = gs.database_file(&gid);
    fs::remove_file(&db_path).unwrap();
    assert!(matches!(
        gs.inspect(),
        GenerationStatus::MissingDatabase { .. }
    ));
    let open_err = SecureLedgerOpener::open_generation(&gs, &dek, fixed_now(), |_| Ok(()));
    assert!(open_err
        .err()
        .unwrap()
        .to_string()
        .contains(codes::MISSING_DATABASE));
    assert!(
        !db_path.exists(),
        "must never silently recreate an empty ledger.db"
    );

    // W28: corrupt v4 DB missing required column must fail migration (never stamped as v5)
    let w28_dir = TempDir::new("w28-migrate");
    let corrupt_path = w28_dir.path().join("corrupt-v4.db");
    let mut db = SqlCipherDatabase::open(&corrupt_path, &dek).unwrap();
    db.connection()
        .execute_batch(
            "CREATE TABLE transactions (id TEXT PRIMARY KEY, type TEXT, amount_cents INTEGER); \
             PRAGMA user_version = 4;",
        )
        .unwrap();
    let mig_err = LedgerSchema::migrate(&mut db, fixed_now());
    assert!(mig_err.is_err());
    assert_eq!(
        db.user_version().unwrap(),
        4,
        "must NOT stamp corrupt v4 as v5"
    );

    // W28: non-default savings & unallocated pool IDs work across queries
    let custom_dir = TempDir::new("w28-pools");
    let custom_path = custom_dir.path().join("custom.db");
    let store = SqlCipherLedgerStore::open_and_migrate(&custom_path, &dek, fixed_now()).unwrap();
    let conn = store.database().connection();
    conn.execute_batch(
        "PRAGMA foreign_keys = OFF; \
         UPDATE pools SET id = 'custom-sav-99' WHERE kind = 'savings'; \
         UPDATE pools SET id = 'custom-una-88' WHERE kind = 'unallocated'; \
         PRAGMA foreign_keys = ON;",
    )
    .unwrap();
    let day = LedgerDate::new(2026, 10, 9).unwrap();
    let overview = store.query_overview(day).unwrap();
    assert_eq!(overview.savings_balance_cents, 0);
    let budgets = store.query_budgets_view(day).unwrap();
    assert_eq!(budgets.savings_pool_id, "custom-sav-99");
    assert_eq!(budgets.unallocated_pool_id, "custom-una-88");
}

#[test]
fn encrypted_clone_migration_v4_to_v5_fault_injection_and_success() {
    let dir = TempDir::new("clone-mig-v4-v5");
    let gs = GenerationStore::new(dir.path().to_path_buf());
    let dek = Dek::generate();
    let gid = generate_uuid_v4();
    let now = fixed_now();
    let env = SecurityEnvelope::create(
        &dek,
        "mig-pass-1234",
        &RecoveryKey::generate(),
        &gid,
        PBKDF2_MIN_ITERATIONS,
        now,
        None,
    )
    .unwrap();
    let opened = SecureLedgerOpener::create_generation(&gs, &dek, &env, now).unwrap();
    // Seed a category row and mark schema down to v4 (valid v5 columns, older version stamp).
    opened
        .store
        .database()
        .connection()
        .execute(
            "INSERT INTO categories (id, name, is_preset, sort_order, created_at, deleted_at) \
             VALUES ('cat-mig-1', '迁移测试', 0, 99, ?1, NULL)",
            [now],
        )
        .unwrap();
    opened
        .store
        .database()
        .connection()
        .execute_batch("PRAGMA user_version = 4;")
        .unwrap();
    opened.store.database().wal_checkpoint_truncate().unwrap();
    drop(opened);

    let orig_db_bytes = fs::read(gs.database_file(&gid)).unwrap();
    let orig_ptr_bytes = fs::read(gs.pointer_path()).unwrap();

    // 1. Fault injected after clone validation: original bytes & pointer untouched, clone cleaned up.
    let err = SecureLedgerOpener::open_generation(&gs, &dek, now + 10, |pt| {
        if pt == GenerationFaultPoint::MigrationCloneValidated {
            Err(DataError::Core(abacus_core::CoreError::validation(
                codes::OPERATION_CANCELLED,
                "injected clone migration fault",
            )))
        } else {
            Ok(())
        }
    });
    assert!(err.is_err());
    assert_eq!(fs::read(gs.database_file(&gid)).unwrap(), orig_db_bytes);
    assert_eq!(fs::read(gs.pointer_path()).unwrap(), orig_ptr_bytes);
    let gen_dirs_after_fail = fs::read_dir(gs.generations_dir()).unwrap().count();
    assert_eq!(
        gen_dirs_after_fail, 1,
        "failed clone dir must be cleaned up"
    );

    // 2. Clean reopen upgrades into a brand-new generation UUID at v5 with data intact.
    let migrated = SecureLedgerOpener::open_generation(&gs, &dek, now + 20, |_| Ok(())).unwrap();
    assert_ne!(migrated.pointer.generation_id, gid);
    assert_eq!(migrated.store.database().user_version().unwrap(), 5);
    let meta_ver: i32 = migrated
        .store
        .database()
        .connection()
        .query_row(
            "SELECT schema_version FROM ledger_meta WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(meta_ver, 5);
    let cat_name: String = migrated
        .store
        .database()
        .connection()
        .query_row(
            "SELECT name FROM categories WHERE id = 'cat-mig-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(cat_name, "迁移测试");
}
