use std::fs;
use std::path::Path;

use crate::crypto::{generate_uuid_v4, Dek, RecoveryKey, SecurityEnvelope};
use crate::error::DataError;
use crate::storage::backup::{
    BackupRetention, EncryptedBackupService, PreparedBackup, DEFAULT_SAFETY_BACKUP_KEEP,
};
use crate::storage::database::{SqlCipherDatabase, SqlCipherKeyMode};
use crate::storage::generation::{
    write_file_create_new, ActiveGenerationPointer, DirectoryLock, GenerationFaultPoint,
    GenerationStore,
};
use crate::storage::grdb_interop::{
    detect_schema_dialect, import_grdb_to_windows_encrypted, SchemaDialect,
};
use crate::storage::validation::validate_windows_database;

pub struct RestoredGeneration {
    pub pointer: ActiveGenerationPointer,
    pub envelope: SecurityEnvelope,
    pub dek: Dek,
    pub safety_backup_path: Option<String>,
}

pub struct GenerationRestoreService;

impl GenerationRestoreService {
    /// Atomically restores a verified `PreparedBackup` into a brand-new generation:
    /// 1. Acquires the exclusive directory lock.
    /// 2. Creates a safety backup of the current live database (when provided).
    /// 3. Builds & validates the new encrypted generation under a fresh local `DEK`.
    /// 4. Wraps the new `DEK` in a fresh `SecurityEnvelope` v2.
    /// 5. Atomically switches `active_generation.json`.
    /// 6. Cleans up old generations and prunes safety backups only after switch succeeds.
    #[allow(clippy::too_many_arguments)]
    pub fn restore<F>(
        backup: &PreparedBackup,
        current_db: Option<&SqlCipherDatabase>,
        store_meta: &GenerationStore,
        safety_backup_password: Option<&str>,
        application_password: &str,
        recovery: &RecoveryKey,
        now_unix: i64,
        iterations: u32,
        fault: F,
    ) -> Result<RestoredGeneration, DataError>
    where
        F: Fn(GenerationFaultPoint) -> Result<(), DataError>,
    {
        let _lock = DirectoryLock::acquire(store_meta.root_dir())?;
        fs::create_dir_all(store_meta.generations_dir())?;
        fs::create_dir_all(store_meta.safety_backups_dir())?;
        fs::create_dir_all(store_meta.temp_dir())?;

        // 1. Safety backup of current database before switching.
        let mut safety_backup_path: Option<String> = None;
        if let (Some(curr), Some(bpw)) = (current_db, safety_backup_password) {
            let safety_name = BackupRetention::safety_file_name(now_unix, &generate_uuid_v4());
            let safety_dest = store_meta.safety_backups_dir().join(safety_name);
            EncryptedBackupService::create(
                curr,
                bpw,
                &safety_dest,
                &store_meta.temp_dir(),
                now_unix,
                iterations,
                |_| Ok(()),
            )?;
            safety_backup_path = Some(safety_dest.to_string_lossy().into_owned());
        }
        fault(GenerationFaultPoint::SafetyBackupCreated)?;

        // 2. Build isolated new generation with fresh local DEK.
        let new_gen_id = generate_uuid_v4();
        let new_gen_dir = store_meta.generation_dir(&new_gen_id);
        fs::create_dir_all(&new_gen_dir)?;
        let new_db_path = store_meta.database_file(&new_gen_id);
        let new_env_path = store_meta.envelope_file(&new_gen_id);
        let new_dek = Dek::generate();

        let build_res = (|| -> Result<(ActiveGenerationPointer, SecurityEnvelope), DataError> {
            let src_db = SqlCipherDatabase::open_with_options(
                &backup.database_file,
                &backup.dek,
                backup.key_mode,
                false,
                true,
                false,
            )?;
            match detect_schema_dialect(src_db.connection())? {
                SchemaDialect::GrdbV5 => {
                    let _ = import_grdb_to_windows_encrypted(
                        &src_db,
                        &new_db_path,
                        &new_dek,
                        now_unix,
                    )?;
                }
                SchemaDialect::WindowsV5 => {
                    drop(
                        fs::OpenOptions::new()
                            .create_new(true)
                            .write(true)
                            .open(&new_db_path)?,
                    );
                    src_db.export_encrypted_with_mode(
                        &new_db_path,
                        &new_dek,
                        SqlCipherKeyMode::RawHex,
                    )?;
                    drop(src_db);
                    let check_db = SqlCipherDatabase::open_with_options(
                        &new_db_path,
                        &new_dek,
                        SqlCipherKeyMode::RawHex,
                        false,
                        true,
                        false,
                    )?;
                    let _ = validate_windows_database(&check_db, now_unix)?;
                }
            }
            fault(GenerationFaultPoint::NewGenerationPrepared)?;

            // 3. Re-wrap the new local DEK with the user's application password & new recovery key.
            let new_env = SecurityEnvelope::create(
                &new_dek,
                application_password,
                recovery,
                &new_gen_id,
                iterations,
                now_unix,
                None,
            )?;
            write_file_create_new(&new_env_path, new_env.to_json_pretty()?.as_bytes())?;
            fault(GenerationFaultPoint::EnvelopeWritten)?;

            // 4. Atomically switch active pointer.
            let ptr = store_meta.write_pointer(&new_gen_id, &new_env_path, now_unix, false)?;
            fault(GenerationFaultPoint::PointerSwitched)?;
            Ok((ptr, new_env))
        })();

        match build_res {
            Ok((pointer, envelope)) => {
                store_meta.cleanup_stale_generations(&new_gen_id);
                BackupRetention::prune_safety_backups(
                    &store_meta.safety_backups_dir(),
                    DEFAULT_SAFETY_BACKUP_KEEP,
                );
                Ok(RestoredGeneration {
                    pointer,
                    envelope,
                    dek: new_dek,
                    safety_backup_path,
                })
            }
            Err(err) => {
                let active_id = store_meta
                    .read_active_pointer()
                    .ok()
                    .map(|p| p.generation_id);
                if active_id.as_deref() != Some(new_gen_id.as_str()) {
                    let _ = fs::remove_dir_all(&new_gen_dir);
                }
                Err(err)
            }
        }
    }
}

/// Convenience helper for restoring directly from a backup file path.
#[allow(clippy::too_many_arguments)]
pub fn restore_from_file<F>(
    backup_file: &Path,
    backup_password: &str,
    current_db: Option<&SqlCipherDatabase>,
    store_meta: &GenerationStore,
    application_password: &str,
    recovery: &RecoveryKey,
    now_unix: i64,
    iterations: u32,
    fault: F,
) -> Result<(RestoredGeneration, abacus_core::application::BackupSummary), DataError>
where
    F: Fn(GenerationFaultPoint) -> Result<(), DataError>,
{
    let prepared =
        EncryptedBackupService::prepare(backup_file, backup_password, &store_meta.temp_dir())?;
    let summary = prepared.summary.clone();
    let restored = GenerationRestoreService::restore(
        &prepared,
        current_db,
        store_meta,
        Some(backup_password),
        application_password,
        recovery,
        now_unix,
        iterations,
        fault,
    )?;
    Ok((restored, summary))
}
