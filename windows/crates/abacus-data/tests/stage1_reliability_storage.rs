use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::{LedgerCommand, LedgerCoordinator};
use abacus_core::codes;
use abacus_core::domain::{LedgerDate, Money, RecordExpenseInput, TransactionTimestamps};
use abacus_data::{
    generate_uuid_v4, validate_windows_database, ActiveGenerationPointer, BackupRetention,
    DataError, Dek, EncryptedBackupService, ExternalSafetyBackup, GenerationFaultPoint,
    GenerationRestoreService, GenerationStatus, GenerationStore, RecoveryKey, SecureLedgerOpener,
    SecurityEnvelope, SqlCipherDatabase, SqlCipherKeyMode, PBKDF2_MIN_ITERATIONS,
    PRESERVE_PENDING_MARKER,
};

const BASE_NOW: i64 = 1_790_049_600; // 2026-09-22T12:00:00+08:00
const FUTURE_NOW: i64 = BASE_NOW + 7 * 86_400; // 2026-09-29T12:00:00+08:00

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "abacus-stage1-data-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn create_generation_with_expense(
    store_meta: &GenerationStore,
    app_pw: &str,
    amount_cents: i64,
    note: &str,
    now: i64,
) -> (String, Dek) {
    let dek = Dek::generate();
    let gen_id = generate_uuid_v4();
    let env = SecurityEnvelope::create(
        &dek,
        app_pw,
        &RecoveryKey::generate(),
        &gen_id,
        PBKDF2_MIN_ITERATIONS,
        now,
        None,
    )
    .unwrap();
    let opened = SecureLedgerOpener::create_generation(store_meta, &dek, &env, now).unwrap();
    if amount_cents > 0 {
        let coord = LedgerCoordinator::new_unlocked(opened.store);
        let today = LedgerDate::from_unix_timestamp_shanghai(now).unwrap();
        coord
            .execute(
                &LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: format!("op-{note}"),
                    transaction_id: format!("tx-{note}"),
                    amount: Money::from_cents(amount_cents),
                    timestamps: TransactionTimestamps::new(now, today, now),
                    category_id: Some("cat-preset-01".into()),
                    budget_ids: vec![],
                    note: note.into(),
                }),
                &format!("k-{note}"),
                false,
            )
            .unwrap();
        let store = coord.into_inner().unwrap().unwrap();
        store.database().wal_checkpoint_truncate().unwrap();
        drop(store);
    } else {
        opened.store.database().wal_checkpoint_truncate().unwrap();
        drop(opened);
    }
    (gen_id, dek)
}

#[test]
fn h2_distinguishes_uninitialized_from_zero_byte_and_zero_version_databases() {
    let dir = TempDir::new("h2-corrupt");
    let gs = GenerationStore::new(dir.0.join("ledger"));

    // 1. Brand-new empty directory initializes cleanly.
    assert_eq!(gs.inspect(), GenerationStatus::Uninitialized);
    let (gen_id, dek) = create_generation_with_expense(&gs, "pw-12345678", 1_300, "init", BASE_NOW);
    assert!(matches!(gs.inspect(), GenerationStatus::Active(_)));

    let orig_ptr_bytes = fs::read(gs.pointer_path()).unwrap();
    let db_path = gs.database_file(&gen_id);
    let wal_path = db_path.with_extension("db-wal");
    let shm_path = db_path.with_extension("db-shm");

    // 2. Replace active ledger.db with a 0-byte file; remove WAL/SHM to verify open does not touch it.
    let _ = fs::remove_file(&wal_path);
    let _ = fs::remove_file(&shm_path);
    fs::write(&db_path, []).unwrap();

    assert!(matches!(
        gs.inspect(),
        GenerationStatus::CorruptDatabase { ref generation_id, .. } if generation_id == &gen_id
    ));
    let open_err = SecureLedgerOpener::open_generation(&gs, &dek, BASE_NOW + 10, |_| Ok(()));
    assert!(matches!(
        open_err,
        Err(DataError::Core(ref c)) if c.code() == codes::CORRUPT_DATABASE
    ));
    assert_eq!(fs::metadata(&db_path).unwrap().len(), 0);
    assert!(!wal_path.exists());
    assert!(!shm_path.exists());
    assert_eq!(fs::read(gs.pointer_path()).unwrap(), orig_ptr_bytes);

    let env = gs.read_active_envelope();
    assert!(matches!(
        env,
        Err(DataError::Core(ref c)) if c.code() == codes::CORRUPT_DATABASE
    ));
    let reject_create = SecureLedgerOpener::create_generation(
        &gs,
        &dek,
        &SecurityEnvelope::create(
            &dek,
            "pw-12345678",
            &RecoveryKey::generate(),
            &generate_uuid_v4(),
            PBKDF2_MIN_ITERATIONS,
            BASE_NOW + 11,
            None,
        )
        .unwrap(),
        BASE_NOW + 11,
    );
    assert!(matches!(
        reject_create,
        Err(DataError::Core(ref c)) if c.code() == codes::ALREADY_INITIALIZED
    ));

    // 3. Non-zero-byte valid SQLCipher database with user_version = 0 must NOT be clone-migrated.
    fs::remove_file(&db_path).unwrap();
    let fresh_empty = SqlCipherDatabase::open_with_options(
        &db_path,
        &dek,
        SqlCipherKeyMode::RawHex,
        true,
        false,
        true,
    )
    .unwrap();
    assert_eq!(fresh_empty.user_version().unwrap(), 0);
    fresh_empty.wal_checkpoint_truncate().unwrap();
    drop(fresh_empty);
    assert!(fs::metadata(&db_path).unwrap().len() > 0);
    assert!(matches!(gs.inspect(), GenerationStatus::Active(_)));

    let open_v0 = SecureLedgerOpener::open_generation(&gs, &dek, BASE_NOW + 20, |_| Ok(()));
    assert!(matches!(
        open_v0,
        Err(DataError::Core(ref c)) if c.code() == codes::CORRUPT_DATABASE
    ));
    assert_eq!(fs::read(gs.pointer_path()).unwrap(), orig_ptr_bytes);
    let gen_dirs = fs::read_dir(gs.generations_dir()).unwrap().count();
    assert_eq!(gen_dirs, 1, "must not clone-migrate user_version=0 DB");
}

#[test]
fn n1_safety_backup_retention_excludes_current_restore_under_clock_rollback_and_tie() {
    // Normal ascending timestamps: keep newest 3 including protected.
    let asc: Vec<(usize, String)> = (0..5)
        .map(|i| {
            (
                i,
                BackupRetention::safety_file_name(
                    BASE_NOW + i as i64 * 60,
                    &format!("00000000-0000-4000-8000-{i:012}"),
                ),
            )
        })
        .collect();
    let del_asc = BackupRetention::items_to_delete_safety_excluding(&asc, 3, Some(&asc[4].1));
    assert_eq!(del_asc, vec![1, 0]);

    // Clock rollback: 3 future backups + 1 earlier protected backup -> protected survives.
    let mut rollback: Vec<(usize, String)> = (0..3)
        .map(|i| {
            (
                i,
                BackupRetention::safety_file_name(
                    FUTURE_NOW + i as i64 * 60,
                    &format!("00000000-0000-4000-8000-{i:012}"),
                ),
            )
        })
        .collect();
    let protected_name =
        BackupRetention::safety_file_name(BASE_NOW, "00000000-0000-4000-8000-000000000099");
    rollback.push((99, protected_name.clone()));
    let del_rb =
        BackupRetention::items_to_delete_safety_excluding(&rollback, 3, Some(&protected_name));
    assert_eq!(
        del_rb,
        vec![0],
        "oldest non-protected must be pruned, never protected"
    );

    // Identical timestamp: 3 higher-UUID backups + 1 lower-UUID protected backup -> protected survives.
    let mut tie: Vec<(usize, String)> = (10..13)
        .map(|i| {
            (
                i,
                BackupRetention::safety_file_name(
                    BASE_NOW,
                    &format!("ffffffff-0000-4000-8000-{i:012}"),
                ),
            )
        })
        .collect();
    let low_uuid_name =
        BackupRetention::safety_file_name(BASE_NOW, "00000000-0000-4000-8000-000000000001");
    tie.push((1, low_uuid_name.clone()));
    let del_tie = BackupRetention::items_to_delete_safety_excluding(&tie, 3, Some(&low_uuid_name));
    assert_eq!(del_tie, vec![10], "protected tie entry must survive");
}

#[test]
fn n1_restore_under_clock_rollback_keeps_verified_safety_backup_and_falls_back_when_unverified() {
    let dir = TempDir::new("n1-restore");
    let gs = GenerationStore::new(dir.0.join("ledger"));

    // Create 0-tx backup first.
    let (empty_gen, empty_dek) =
        create_generation_with_expense(&gs, "pw-12345678", 0, "", BASE_NOW);
    let empty_backup = dir.0.join("empty.abacusbackup");
    let opened_empty =
        SecureLedgerOpener::open_generation(&gs, &empty_dek, BASE_NOW, |_| Ok(())).unwrap();
    EncryptedBackupService::create(
        opened_empty.store.database(),
        "bpw-12345678",
        &empty_backup,
        &gs.temp_dir(),
        BASE_NOW,
        PBKDF2_MIN_ITERATIONS,
        |_| Ok(()),
    )
    .unwrap();
    drop(opened_empty);

    // Pre-seed 3 future-dated safety backups (simulating a previously forward clock).
    fs::create_dir_all(gs.safety_backups_dir()).unwrap();
    for i in 0..3 {
        let name = BackupRetention::safety_file_name(
            FUTURE_NOW + i * 3_600,
            &format!("aaaaaaaa-0000-4000-8000-{i:012}"),
        );
        fs::write(
            gs.safety_backups_dir().join(name),
            b"future-safety-placeholder",
        )
        .unwrap();
    }

    // Add the sole 166.66 yuan expense at BASE_NOW (earlier than FUTURE_NOW).
    let opened =
        SecureLedgerOpener::open_generation(&gs, &empty_dek, BASE_NOW, |_| Ok(())).unwrap();
    let coord = LedgerCoordinator::new_unlocked(opened.store);
    let today = LedgerDate::from_unix_timestamp_shanghai(BASE_NOW).unwrap();
    coord
        .execute(
            &LedgerCommand::RecordExpense(RecordExpenseInput {
                operation_id: "op-sole".into(),
                transaction_id: "tx-sole".into(),
                amount: Money::from_cents(16_666),
                timestamps: TransactionTimestamps::new(BASE_NOW, today, BASE_NOW),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![],
                note: "sole-166.66".into(),
            }),
            "k-sole",
            false,
        )
        .unwrap();
    let live_store = coord.into_inner().unwrap().unwrap();

    // Restore older 0-tx backup at BASE_NOW with clock rolled back relative to future safety backups.
    let prep =
        EncryptedBackupService::prepare(&empty_backup, "bpw-12345678", &gs.temp_dir()).unwrap();
    let restored = GenerationRestoreService::restore(
        &prep,
        Some(live_store.database()),
        &gs,
        Some("bpw-12345678"),
        "new-pw-12345678",
        &RecoveryKey::generate(),
        BASE_NOW,
        PBKDF2_MIN_ITERATIONS,
        |_| Ok(()),
    )
    .unwrap();
    drop(live_store);
    drop(prep);

    let safety_path = PathBuf::from(
        restored
            .safety_backup_path
            .expect("verified safety backup path must be returned"),
    );
    assert!(safety_path.exists(), "safety backup must NOT be pruned");
    assert_eq!(
        fs::read_dir(gs.safety_backups_dir()).unwrap().count(),
        3,
        "retention keeps 3 files including the new protected safety backup"
    );
    let verified_safety =
        EncryptedBackupService::prepare(&safety_path, "bpw-12345678", &gs.temp_dir()).unwrap();
    assert_eq!(verified_safety.summary.transaction_count, 1);
    let _ = empty_gen;

    // Missing/unverified external safety backup must fall back to preserving old generation.
    let curr_gen_id = restored.pointer.generation_id.clone();
    let missing_path = dir.0.join("missing-safety.abacusbackup");
    let fake_summary = verified_safety.summary.clone();
    let prep2 =
        EncryptedBackupService::prepare(&empty_backup, "bpw-12345678", &gs.temp_dir()).unwrap();
    let restored2 = GenerationRestoreService::restore_with_external_safety(
        &prep2,
        None,
        &gs,
        None,
        "new-pw-23456789",
        &RecoveryKey::generate(),
        BASE_NOW + 30,
        PBKDF2_MIN_ITERATIONS,
        Some(ExternalSafetyBackup {
            path: &missing_path,
            password: "bpw-12345678",
            expected_sha256: "0000000000000000000000000000000000000000000000000000000000000000",
            expected_summary: &fake_summary,
            backed_up_generation_id: &curr_gen_id,
        }),
        |_| Ok(()),
    )
    .unwrap();
    assert!(restored2.safety_backup_path.is_none());
    let preserved = PathBuf::from(
        restored2
            .preserved_generation_path
            .expect("old generation must be preserved when safety backup cannot be verified"),
    );
    assert!(preserved
        .join("generations")
        .join(&curr_gen_id)
        .join("ledger.db")
        .exists());
}

#[test]
fn h8_staged_preservation_prevents_pointer_switch_on_failure_and_protects_interrupted_generations()
{
    let dir = TempDir::new("h8-preservation");
    let gs = GenerationStore::new(dir.0.join("ledger"));

    // Create source 0-tx backup.
    let (_, src_dek) = create_generation_with_expense(&gs, "pw-12345678", 0, "", BASE_NOW);
    let empty_backup = dir.0.join("empty.abacusbackup");
    let opened_src =
        SecureLedgerOpener::open_generation(&gs, &src_dek, BASE_NOW, |_| Ok(())).unwrap();
    EncryptedBackupService::create(
        opened_src.store.database(),
        "bpw-12345678",
        &empty_backup,
        &gs.temp_dir(),
        BASE_NOW,
        PBKDF2_MIN_ITERATIONS,
        |_| Ok(()),
    )
    .unwrap();
    drop(opened_src);

    // Record a 13.00 yuan expense in G1.
    let g1_id = gs.read_active_pointer().unwrap().generation_id;
    let opened_g1 =
        SecureLedgerOpener::open_generation(&gs, &src_dek, BASE_NOW, |_| Ok(())).unwrap();
    let coord = LedgerCoordinator::new_unlocked(opened_g1.store);
    let today = LedgerDate::from_unix_timestamp_shanghai(BASE_NOW).unwrap();
    coord
        .execute(
            &LedgerCommand::RecordExpense(RecordExpenseInput {
                operation_id: "op-13".into(),
                transaction_id: "tx-13".into(),
                amount: Money::from_cents(1_300),
                timestamps: TransactionTimestamps::new(BASE_NOW, today, BASE_NOW),
                category_id: Some("cat-preset-01".into()),
                budget_ids: vec![],
                note: "keep-13".into(),
            }),
            "k-13",
            false,
        )
        .unwrap();
    let g1_store = coord.into_inner().unwrap().unwrap();
    g1_store.database().wal_checkpoint_truncate().unwrap();
    drop(g1_store);

    // 1. Block `preserved_generations` with a regular file -> restore fails BEFORE switching pointer.
    fs::write(gs.preserved_generations_dir(), b"blocker").unwrap();
    let prep =
        EncryptedBackupService::prepare(&empty_backup, "bpw-12345678", &gs.temp_dir()).unwrap();
    let err_blocked = GenerationRestoreService::restore(
        &prep,
        None,
        &gs,
        None,
        "new-pw-12345678",
        &RecoveryKey::generate(),
        BASE_NOW + 10,
        PBKDF2_MIN_ITERATIONS,
        |_| Ok(()),
    );
    assert!(err_blocked.is_err());
    assert_eq!(gs.read_active_pointer().unwrap().generation_id, g1_id);
    assert_eq!(fs::read_dir(gs.generations_dir()).unwrap().count(), 1);
    assert!(!gs.is_generation_preserve_protected(&g1_id));
    fs::remove_file(gs.preserved_generations_dir()).unwrap();

    // 2. Inject failure right before moving preserved dirs -> pointer rolls back to G1 cleanly.
    let err_move = GenerationRestoreService::restore(
        &prep,
        None,
        &gs,
        None,
        "new-pw-12345678",
        &RecoveryKey::generate(),
        BASE_NOW + 20,
        PBKDF2_MIN_ITERATIONS,
        |pt| {
            if pt == GenerationFaultPoint::BeforePreserveMove {
                Err(DataError::InvalidInput("injected move fault".into()))
            } else {
                Ok(())
            }
        },
    );
    assert!(err_move.is_err());
    assert_eq!(gs.read_active_pointer().unwrap().generation_id, g1_id);
    assert_eq!(fs::read_dir(gs.generations_dir()).unwrap().count(), 1);
    assert!(!gs.is_generation_preserve_protected(&g1_id));

    // 3. Inject failure right after PointerSwitched -> G1 stays marked `.preserve-pending` while G2 is active.
    let err_post_switch = GenerationRestoreService::restore(
        &prep,
        None,
        &gs,
        None,
        "g2-pw-12345678",
        &RecoveryKey::generate(),
        BASE_NOW + 30,
        PBKDF2_MIN_ITERATIONS,
        |pt| {
            if pt == GenerationFaultPoint::PointerSwitched {
                Err(DataError::InvalidInput("post-switch interruption".into()))
            } else {
                Ok(())
            }
        },
    );
    assert!(err_post_switch.is_err());
    let g2_id = gs.read_active_pointer().unwrap().generation_id;
    assert_ne!(g2_id, g1_id);
    assert!(gs
        .generation_dir(&g1_id)
        .join(PRESERVE_PENDING_MARKER)
        .exists());

    // 4. Subsequent restore WITH a verified safety backup of G2 must STILL preserve G1 (13 yuan).
    let (_, g2_env) = gs.read_active_envelope().unwrap();
    let g2_dek = g2_env.unwrap_with_password("g2-pw-12345678").unwrap();
    let g2_opened =
        SecureLedgerOpener::open_generation(&gs, &g2_dek, BASE_NOW + 35, |_| Ok(())).unwrap();
    let g2_summary = validate_windows_database(g2_opened.store.database(), BASE_NOW + 35).unwrap();
    let g3_restored = GenerationRestoreService::restore(
        &prep,
        Some(g2_opened.store.database()),
        &gs,
        Some("bpw-12345678"),
        "g3-pw-12345678",
        &RecoveryKey::generate(),
        BASE_NOW + 40,
        PBKDF2_MIN_ITERATIONS,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(g2_summary.transaction_count, 0);
    assert!(g3_restored.safety_backup_path.is_some());
    let preserved_root = PathBuf::from(
        g3_restored
            .preserved_generation_path
            .expect("G1 with .preserve-pending must be preserved on subsequent restore"),
    );
    let preserved_g1_dir = preserved_root.join("generations").join(&g1_id);
    assert!(preserved_g1_dir.join("ledger.db").exists());
    let preserved_ptr: ActiveGenerationPointer = serde_json::from_str(
        &fs::read_to_string(preserved_root.join("active_generation.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(preserved_ptr.generation_id, g2_id);

    // Re-read G1's 13.00 yuan transaction directly from preserved copy.
    let g1_check_db = SqlCipherDatabase::open_with_options(
        &preserved_g1_dir.join("ledger.db"),
        &src_dek,
        SqlCipherKeyMode::RawHex,
        false,
        true,
        false,
    )
    .unwrap();
    let g1_summary = validate_windows_database(&g1_check_db, BASE_NOW + 45).unwrap();
    assert_eq!(g1_summary.transaction_count, 1);
}
