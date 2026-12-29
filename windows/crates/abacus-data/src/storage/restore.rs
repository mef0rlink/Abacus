use std::fs;
use std::path::{Path, PathBuf};

use abacus_core::application::BackupSummary;
use abacus_core::{codes, CoreError};

use crate::crypto::{generate_uuid_v4, Dek, RecoveryKey, SecurityEnvelope};
use crate::error::DataError;
use crate::storage::backup::{
    BackupRetention, EncryptedBackupService, PreparedBackup, DEFAULT_SAFETY_BACKUP_KEEP,
};
use crate::storage::database::{SqlCipherDatabase, SqlCipherKeyMode};
use crate::storage::generation::{
    write_file_atomic, write_file_create_new, ActiveGenerationPointer, DirectoryLock,
    GenerationFaultPoint, GenerationStore, DB_FILE_NAME, ENVELOPE_FILE_NAME,
};
use crate::storage::grdb_interop::{
    detect_schema_dialect, import_grdb_to_windows_encrypted_with_report, SchemaDialect,
};
use crate::storage::validation::{file_sha256_hex, validate_windows_database};

/// Metadata for a safety backup created by the host prior to releasing the live database handle (N1).
pub struct ExternalSafetyBackup<'a> {
    pub path: &'a Path,
    pub password: &'a str,
    pub expected_sha256: &'a str,
    pub expected_summary: &'a BackupSummary,
    pub backed_up_generation_id: &'a str,
}

struct CandidateSafetyBackup {
    path: PathBuf,
    file_name: Option<String>,
    password: String,
    expected_sha256: String,
    expected_summary: BackupSummary,
    backed_up_generation_id: String,
}

fn summaries_match(a: &BackupSummary, b: &BackupSummary) -> bool {
    a.schema_version == b.schema_version
        && a.transaction_count == b.transaction_count
        && a.budget_count == b.budget_count
        && a.category_count == b.category_count
        && a.revision == b.revision
}

fn verify_safety_backup_on_disk(
    candidate: &CandidateSafetyBackup,
    temp_dir: &Path,
) -> Result<(), DataError> {
    if !candidate.path.is_file() {
        return Err(DataError::Core(CoreError::validation(
            codes::INVALID_BACKUP,
            "safety backup file is missing after pruning",
        )));
    }
    let meta = fs::metadata(&candidate.path)?;
    if meta.len() == 0 {
        return Err(DataError::Core(CoreError::validation(
            codes::INVALID_BACKUP,
            "safety backup file is empty",
        )));
    }
    let actual_sha = file_sha256_hex(&candidate.path)?;
    if !actual_sha.eq_ignore_ascii_case(&candidate.expected_sha256) {
        return Err(DataError::Core(CoreError::validation(
            codes::INVALID_BACKUP,
            "safety backup SHA-256 mismatch",
        )));
    }
    let prepared = EncryptedBackupService::prepare(&candidate.path, &candidate.password, temp_dir)?;
    if !summaries_match(&prepared.summary, &candidate.expected_summary) {
        return Err(DataError::Core(CoreError::validation(
            codes::INVALID_BACKUP,
            "safety backup summary does not match pre-restore ledger",
        )));
    }
    Ok(())
}

pub struct RestoredGeneration {
    pub pointer: ActiveGenerationPointer,
    pub envelope: SecurityEnvelope,
    pub dek: Dek,
    pub safety_backup_path: Option<String>,
    pub preserved_generation_path: Option<String>,
    pub import_warnings: Vec<String>,
}

pub struct GenerationRestoreService;

impl GenerationRestoreService {
    /// Atomically restores a verified `PreparedBackup` into a brand-new generation:
    /// 1. Acquires the exclusive directory lock.
    /// 2. Creates a verified safety backup of the current live database (when provided).
    /// 3. Builds & validates the new encrypted generation under a fresh local `DEK`.
    /// 4. Prunes old safety backups while excluding the current restore's safety backup, then
    ///    re-verifies the safety backup on disk (N1).
    /// 5. Stages preservation directory & `.preserve-pending` markers BEFORE switching pointer (H8).
    /// 6. Atomically switches `active_generation.json`.
    /// 7. Commits preservation (or rolls back pointer on move failure), then deletes ONLY the
    ///    explicitly verified replaceable generation.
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
        Self::restore_with_external_safety(
            backup,
            current_db,
            store_meta,
            safety_backup_password,
            application_password,
            recovery,
            now_unix,
            iterations,
            None,
            fault,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn restore_with_external_safety<F>(
        backup: &PreparedBackup,
        current_db: Option<&SqlCipherDatabase>,
        store_meta: &GenerationStore,
        safety_backup_password: Option<&str>,
        application_password: &str,
        recovery: &RecoveryKey,
        now_unix: i64,
        iterations: u32,
        external_safety: Option<ExternalSafetyBackup<'_>>,
        fault: F,
    ) -> Result<RestoredGeneration, DataError>
    where
        F: Fn(GenerationFaultPoint) -> Result<(), DataError>,
    {
        let _lock = DirectoryLock::acquire(store_meta.root_dir())?;
        fs::create_dir_all(store_meta.generations_dir())?;
        fs::create_dir_all(store_meta.safety_backups_dir())?;
        fs::create_dir_all(store_meta.temp_dir())?;

        let old_pointer_bytes = fs::read(store_meta.pointer_path()).ok();
        let old_active_gen_id = old_pointer_bytes
            .as_deref()
            .and_then(|bytes| serde_json::from_slice::<ActiveGenerationPointer>(bytes).ok())
            .map(|p| p.generation_id);

        // 1. Capture or create candidate safety backup of the live database before switching.
        let mut candidate_safety: Option<CandidateSafetyBackup> = None;
        if let Some(ext) = external_safety {
            candidate_safety = Some(CandidateSafetyBackup {
                path: ext.path.to_path_buf(),
                file_name: ext
                    .path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_owned),
                password: ext.password.to_owned(),
                expected_sha256: ext.expected_sha256.to_owned(),
                expected_summary: ext.expected_summary.clone(),
                backed_up_generation_id: ext.backed_up_generation_id.to_owned(),
            });
        } else if let (Some(curr), Some(bpw)) = (current_db, safety_backup_password) {
            let live_summary = validate_windows_database(curr, now_unix)?;
            let safety_name = BackupRetention::safety_file_name(now_unix, &generate_uuid_v4());
            let safety_dest = store_meta.safety_backups_dir().join(&safety_name);
            let created_summary = EncryptedBackupService::create(
                curr,
                bpw,
                &safety_dest,
                &store_meta.temp_dir(),
                now_unix,
                iterations,
                |_| Ok(()),
            )?;
            if !summaries_match(&created_summary, &live_summary) {
                return Err(DataError::Core(CoreError::validation(
                    codes::INVALID_BACKUP,
                    "created safety backup summary does not match live database",
                )));
            }
            let expected_sha256 = file_sha256_hex(&safety_dest)?;
            if let Some(ref gen_id) = old_active_gen_id {
                candidate_safety = Some(CandidateSafetyBackup {
                    path: safety_dest,
                    file_name: Some(safety_name),
                    password: bpw.to_owned(),
                    expected_sha256,
                    expected_summary: live_summary,
                    backed_up_generation_id: gen_id.clone(),
                });
            }
        }
        fault(GenerationFaultPoint::SafetyBackupCreated)?;

        // 2. Build isolated new generation with fresh local DEK.
        let new_gen_id = generate_uuid_v4();
        let new_gen_dir = store_meta.generation_dir(&new_gen_id);
        fs::create_dir_all(&new_gen_dir)?;
        let new_db_path = store_meta.database_file(&new_gen_id);
        let new_env_path = store_meta.envelope_file(&new_gen_id);
        let new_dek = Dek::generate();

        let prepare_res = (|| -> Result<(SecurityEnvelope, Vec<String>), DataError> {
            let src_db = SqlCipherDatabase::open_with_options(
                &backup.database_file,
                &backup.dek,
                backup.key_mode,
                false,
                true,
                false,
            )?;
            let import_warnings = match detect_schema_dialect(src_db.connection())? {
                SchemaDialect::GrdbV5 => {
                    let report = import_grdb_to_windows_encrypted_with_report(
                        &src_db,
                        &new_db_path,
                        &new_dek,
                        now_unix,
                    )?;
                    report.import_warnings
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
                    Vec::new()
                }
            };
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
            Ok((new_env, import_warnings))
        })();

        let (new_env, import_warnings) = match prepare_res {
            Ok(pair) => pair,
            Err(err) => {
                let _ = fs::remove_dir_all(&new_gen_dir);
                return Err(err);
            }
        };

        // 4. Prune old safety backups while excluding this restore's safety backup, then re-verify
        // on disk. Any failure falls back to preserving the old generation (N1).
        let mut verified_safety_path: Option<String> = None;
        let mut deletable_gen_id: Option<String> = None;
        if let Some(ref cand) = candidate_safety {
            BackupRetention::prune_safety_backups_keeping(
                &store_meta.safety_backups_dir(),
                DEFAULT_SAFETY_BACKUP_KEEP,
                cand.file_name.as_deref(),
            );
            if verify_safety_backup_on_disk(cand, &store_meta.temp_dir()).is_ok()
                && old_active_gen_id.as_deref() == Some(cand.backed_up_generation_id.as_str())
                && !store_meta.is_generation_preserve_protected(&cand.backed_up_generation_id)
            {
                verified_safety_path = Some(cand.path.to_string_lossy().into_owned());
                deletable_gen_id = Some(cand.backed_up_generation_id.clone());
            }
        }

        // 5. Inventory all sibling generation dirs & legacy root files BEFORE switching pointer (H8).
        let mut dirs_to_preserve: Vec<(String, PathBuf)> = Vec::new();
        if let Ok(entries) = fs::read_dir(store_meta.generations_dir()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if name == new_gen_id {
                    continue;
                }
                if deletable_gen_id.as_deref() == Some(name)
                    && !store_meta.is_generation_preserve_protected(name)
                {
                    continue;
                }
                dirs_to_preserve.push((name.to_owned(), path));
            }
        }
        dirs_to_preserve.sort_by(|a, b| a.0.cmp(&b.0));
        let has_legacy = store_meta.root_dir().join(DB_FILE_NAME).exists()
            || store_meta.root_dir().join(ENVELOPE_FILE_NAME).exists();
        let preserve_pointer_bytes = if !dirs_to_preserve.is_empty()
            || has_legacy
            || (verified_safety_path.is_none() && old_pointer_bytes.is_some())
        {
            old_pointer_bytes.as_deref()
        } else {
            None
        };

        let staged_preservation = match store_meta.stage_preservation(
            dirs_to_preserve,
            has_legacy,
            preserve_pointer_bytes,
            now_unix,
        ) {
            Ok(s) => s,
            Err(err) => {
                let _ = fs::remove_dir_all(&new_gen_dir);
                return Err(DataError::Core(CoreError::Storage(format!(
                    "旧账本保全目录不可用，恢复已取消且原活动账本未变更：{err}"
                ))));
            }
        };

        // 6. Atomically switch active pointer.
        let ptr = match store_meta.write_pointer(&new_gen_id, &new_env_path, now_unix, false) {
            Ok(p) => p,
            Err(err) => {
                if let Some(ref staged) = staged_preservation {
                    store_meta.abort_staged_preservation(staged);
                }
                let _ = fs::remove_dir_all(&new_gen_dir);
                return Err(err);
            }
        };
        // Pointer already points to `new_gen_id`: keep `new_gen_dir` and keep `.preserve-pending`
        // markers so any subsequent restore preserves the unpreserved generation(s).
        fault(GenerationFaultPoint::PointerSwitched)?;

        // 7. Finalize staged preservation; on failure, roll back pointer to original state (H8).
        let preserved_generation_path = if let Some(ref staged) = staged_preservation {
            match store_meta.commit_staged_preservation(staged, &fault) {
                Ok(root) => Some(root.to_string_lossy().into_owned()),
                Err(move_err) => {
                    let rollback_ok = match old_pointer_bytes.as_deref() {
                        Some(bytes) => write_file_atomic(&store_meta.pointer_path(), bytes).is_ok(),
                        None => fs::remove_file(store_meta.pointer_path()).is_ok(),
                    };
                    if rollback_ok {
                        store_meta.abort_staged_preservation(staged);
                        let _ = fs::remove_dir_all(&new_gen_dir);
                        return Err(DataError::Core(CoreError::Storage(format!(
                            "旧账本保全未完成，已自动回退到原活动账本：{move_err}"
                        ))));
                    }
                    return Err(DataError::Core(CoreError::Storage(format!(
                        "旧账本保全未完成且指针回退失败，当前活动代次为 {new_gen_id}，原代次目录已加保护标记并保留在 generations/：{move_err}"
                    ))));
                }
            }
        } else {
            None
        };

        // 8. Delete ONLY the single generation explicitly covered by the verified safety backup.
        if let Some(ref del_id) = deletable_gen_id {
            store_meta.cleanup_verified_generation(del_id, &new_gen_id);
        }

        Ok(RestoredGeneration {
            pointer: ptr,
            envelope: new_env,
            dek: new_dek,
            safety_backup_path: verified_safety_path,
            preserved_generation_path,
            import_warnings,
        })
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
