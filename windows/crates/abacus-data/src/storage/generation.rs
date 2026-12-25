use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use abacus_core::{codes, CoreError, ErrorCode};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};

use crate::crypto::{generate_uuid_v4, hex, Dek, SecurityEnvelope};
use crate::error::DataError;
use crate::storage::database::{SqlCipherDatabase, SqlCipherKeyMode};
use crate::storage::schema::{LedgerSchema, SCHEMA_VERSION};
use crate::storage::store::SqlCipherLedgerStore;
use crate::storage::validation::{file_sha256_hex, validate_windows_database};

pub const ACTIVE_POINTER_FILE: &str = "active_generation.json";
pub const GENERATIONS_DIR: &str = "generations";
pub const SAFETY_BACKUPS_DIR: &str = "safety-backups";
pub const TMP_DIR: &str = "tmp";
pub const LOCK_FILE_NAME: &str = ".abacus.lock";
pub const DB_FILE_NAME: &str = "ledger.db";
pub const ENVELOPE_FILE_NAME: &str = "envelope.json";
pub const POINTER_FORMAT_VERSION: u32 = 1;

/// Process- and thread-safe exclusive directory lock (`Drop` releases automatically).
/// Prevents concurrent first-time initialization (W01) and generation switch races.
pub struct DirectoryLock {
    _file: File,
}

impl DirectoryLock {
    pub fn acquire(root_dir: &Path) -> Result<Self, DataError> {
        fs::create_dir_all(root_dir)?;
        let lock_path = root_dir.join(LOCK_FILE_NAME);
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)?;
        file.lock().map_err(|e| {
            DataError::Core(CoreError::coded(
                ErrorCode::DatabaseLocked,
                format!("failed to lock data directory: {e}"),
            ))
        })?;
        Ok(Self { _file: file })
    }
}

/// Atomically writes `bytes` to `target` via a unique PID + random temporary file,
/// `sync_all()`, private permissions (`0o600` on Unix), and atomic rename (W01).
pub fn write_file_atomic(target: &Path, bytes: &[u8]) -> Result<(), DataError> {
    let parent = target.parent().ok_or_else(|| {
        DataError::InvalidInput(format!("target has no parent: {}", target.display()))
    })?;
    fs::create_dir_all(parent)?;
    let mut rnd = [0u8; 8];
    OsRng.fill_bytes(&mut rnd);
    let file_name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let tmp_path = parent.join(format!(
        ".{file_name}.tmp.{}.{}",
        std::process::id(),
        hex::encode_lower(&rnd)
    ));

    let write_res = (|| -> Result<(), DataError> {
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = f.set_permissions(fs::Permissions::from_mode(0o600));
        }
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, target)?;
        sync_dir_best_effort(parent);
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

/// Writes a brand-new file exclusively (`create_new`), failing if `target` already exists.
/// Used together with `DirectoryLock` for first-time initialization safety (W01).
pub fn write_file_create_new(target: &Path, bytes: &[u8]) -> Result<(), DataError> {
    let parent = target.parent().ok_or_else(|| {
        DataError::InvalidInput(format!("target has no parent: {}", target.display()))
    })?;
    fs::create_dir_all(parent)?;
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(target)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = f.set_permissions(fs::Permissions::from_mode(0o600));
    }
    f.write_all(bytes)?;
    f.sync_all()?;
    sync_dir_best_effort(parent);
    Ok(())
}

fn sync_dir_best_effort(dir: &Path) {
    #[cfg(unix)]
    {
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveGenerationPointer {
    pub format_version: u32,
    pub generation_id: String,
    pub envelope_sha256: String,
    pub updated_at: i64,
}

impl ActiveGenerationPointer {
    pub fn validate(&self) -> Result<(), DataError> {
        if self.format_version != POINTER_FORMAT_VERSION {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                format!("unsupported pointer formatVersion {}", self.format_version),
            )));
        }
        if self.generation_id.is_empty()
            || !self
                .generation_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "invalid generation_id in active pointer",
            )));
        }
        if self.envelope_sha256.len() != 64
            || !self.envelope_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "invalid envelope_sha256 in active pointer",
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerationStatus {
    Uninitialized,
    Active(ActiveGenerationPointer),
    LegacyOrphan,
    MissingDatabase { generation_id: String },
    CorruptPointer(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenerationFaultPoint {
    SafetyBackupCreated,
    NewGenerationPrepared,
    EnvelopeWritten,
    PointerSwitched,
    MigrationCloneValidated,
}

#[derive(Debug, Clone)]
pub struct GenerationStore {
    root_dir: PathBuf,
}

impl GenerationStore {
    pub fn new(root_dir: PathBuf) -> Self {
        Self { root_dir }
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub fn pointer_path(&self) -> PathBuf {
        self.root_dir.join(ACTIVE_POINTER_FILE)
    }

    pub fn generations_dir(&self) -> PathBuf {
        self.root_dir.join(GENERATIONS_DIR)
    }

    pub fn generation_dir(&self, generation_id: &str) -> PathBuf {
        self.generations_dir().join(generation_id)
    }

    pub fn database_file(&self, generation_id: &str) -> PathBuf {
        self.generation_dir(generation_id).join(DB_FILE_NAME)
    }

    pub fn envelope_file(&self, generation_id: &str) -> PathBuf {
        self.generation_dir(generation_id).join(ENVELOPE_FILE_NAME)
    }

    pub fn safety_backups_dir(&self) -> PathBuf {
        self.root_dir.join(SAFETY_BACKUPS_DIR)
    }

    pub fn temp_dir(&self) -> PathBuf {
        self.root_dir.join(TMP_DIR)
    }

    pub fn inspect(&self) -> GenerationStatus {
        let ptr_path = self.pointer_path();
        if ptr_path.exists() {
            let raw = match fs::read_to_string(&ptr_path) {
                Ok(s) => s,
                Err(e) => {
                    return GenerationStatus::CorruptPointer(format!(
                        "failed to read active pointer: {e}"
                    ));
                }
            };
            let ptr: ActiveGenerationPointer = match serde_json::from_str(&raw) {
                Ok(p) => p,
                Err(e) => {
                    return GenerationStatus::CorruptPointer(format!(
                        "invalid active pointer JSON: {e}"
                    ));
                }
            };
            if let Err(e) = ptr.validate() {
                return GenerationStatus::CorruptPointer(e.to_string());
            }
            if !self.database_file(&ptr.generation_id).exists() {
                return GenerationStatus::MissingDatabase {
                    generation_id: ptr.generation_id,
                };
            }
            if !self.envelope_file(&ptr.generation_id).exists() {
                return GenerationStatus::CorruptPointer(format!(
                    "envelope.json missing for generation '{}'",
                    ptr.generation_id
                ));
            }
            return GenerationStatus::Active(ptr);
        }

        // W07/W08: detect orphaned root-level ledger.db or envelope.json without active pointer.
        if self.root_dir.join(DB_FILE_NAME).exists()
            || self.root_dir.join(ENVELOPE_FILE_NAME).exists()
        {
            return GenerationStatus::LegacyOrphan;
        }
        GenerationStatus::Uninitialized
    }

    pub fn read_active_pointer(&self) -> Result<ActiveGenerationPointer, DataError> {
        match self.inspect() {
            GenerationStatus::Active(ptr) => Ok(ptr),
            GenerationStatus::Uninitialized => Err(DataError::Core(CoreError::validation(
                codes::NOT_INITIALIZED,
                "账本尚未初始化",
            ))),
            GenerationStatus::MissingDatabase { generation_id } => {
                Err(DataError::Core(CoreError::validation(
                    codes::MISSING_DATABASE,
                    format!("代次 '{generation_id}' 的主数据库文件缺失，请从加密备份恢复"),
                )))
            }
            GenerationStatus::LegacyOrphan => Err(DataError::Core(CoreError::validation(
                codes::MISSING_DATABASE,
                "检测到未受管的遗留数据库或信封文件，已拒绝自动覆盖",
            ))),
            GenerationStatus::CorruptPointer(msg) => Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                msg,
            ))),
        }
    }

    pub fn read_active_envelope(
        &self,
    ) -> Result<(ActiveGenerationPointer, SecurityEnvelope), DataError> {
        let ptr = self.read_active_pointer()?;
        let env_path = self.envelope_file(&ptr.generation_id);
        let actual_sha = file_sha256_hex(&env_path)?;
        if !actual_sha.eq_ignore_ascii_case(&ptr.envelope_sha256) {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "envelope.json SHA-256 mismatch with active pointer",
            )));
        }
        let raw = fs::read_to_string(&env_path)?;
        let env = SecurityEnvelope::from_json(&raw)?;
        if env.generation_id != ptr.generation_id {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "envelope generationID does not match active pointer",
            )));
        }
        Ok((ptr, env))
    }

    pub fn write_pointer(
        &self,
        generation_id: &str,
        envelope_path: &Path,
        updated_at: i64,
        create_only: bool,
    ) -> Result<ActiveGenerationPointer, DataError> {
        let envelope_sha256 = file_sha256_hex(envelope_path)?;
        let ptr = ActiveGenerationPointer {
            format_version: POINTER_FORMAT_VERSION,
            generation_id: generation_id.to_owned(),
            envelope_sha256,
            updated_at,
        };
        ptr.validate()?;
        let json = serde_json::to_string_pretty(&ptr).map_err(|e| {
            DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                format!("serialize active pointer failed: {e}"),
            ))
        })?;
        let path = self.pointer_path();
        if create_only {
            write_file_create_new(&path, json.as_bytes())?;
        } else {
            write_file_atomic(&path, json.as_bytes())?;
        }
        Ok(ptr)
    }

    pub fn update_active_envelope(
        &self,
        env: &SecurityEnvelope,
        updated_at: i64,
    ) -> Result<ActiveGenerationPointer, DataError> {
        let _lock = DirectoryLock::acquire(&self.root_dir)?;
        let ptr = self.read_active_pointer()?;
        if env.generation_id != ptr.generation_id {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "envelope generationID mismatch",
            )));
        }
        let env_path = self.envelope_file(&ptr.generation_id);
        write_file_atomic(&env_path, env.to_json_pretty()?.as_bytes())?;
        self.write_pointer(&ptr.generation_id, &env_path, updated_at, false)
    }

    pub fn cleanup_stale_generations(&self, keep_generation_id: &str) {
        let Ok(entries) = fs::read_dir(self.generations_dir()) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name != keep_generation_id {
                        let _ = fs::remove_dir_all(&path);
                    }
                }
            }
        }
    }
}

pub struct OpenedGeneration {
    pub pointer: ActiveGenerationPointer,
    pub envelope: SecurityEnvelope,
    pub store: SqlCipherLedgerStore,
}

pub struct SecureLedgerOpener;

impl SecureLedgerOpener {
    /// Initializes a brand-new encrypted generation under an exclusive directory lock (W01).
    pub fn create_generation(
        store_meta: &GenerationStore,
        dek: &Dek,
        envelope: &SecurityEnvelope,
        now_unix: i64,
    ) -> Result<OpenedGeneration, DataError> {
        let _lock = DirectoryLock::acquire(store_meta.root_dir())?;
        match store_meta.inspect() {
            GenerationStatus::Uninitialized => {}
            _ => {
                return Err(DataError::Core(CoreError::validation(
                    codes::ALREADY_INITIALIZED,
                    "数据目录已存在账本，拒绝覆盖",
                )));
            }
        }

        let gen_id = envelope.generation_id.clone();
        let gen_dir = store_meta.generation_dir(&gen_id);
        fs::create_dir_all(&gen_dir)?;
        let db_path = store_meta.database_file(&gen_id);
        let env_path = store_meta.envelope_file(&gen_id);

        let create_res =
            (|| -> Result<(ActiveGenerationPointer, SqlCipherLedgerStore), DataError> {
                let mut db = SqlCipherDatabase::open_with_options(
                    &db_path,
                    dek,
                    SqlCipherKeyMode::RawHex,
                    true,
                    false,
                    true,
                )?;
                LedgerSchema::migrate(&mut db, now_unix)?;
                write_file_create_new(&env_path, envelope.to_json_pretty()?.as_bytes())?;
                let ptr = store_meta.write_pointer(&gen_id, &env_path, now_unix, true)?;
                let ledger = SqlCipherLedgerStore::from_database(db)?;
                Ok((ptr, ledger))
            })();

        match create_res {
            Ok((pointer, store)) => Ok(OpenedGeneration {
                pointer,
                envelope: envelope.clone(),
                store,
            }),
            Err(err) => {
                let _ = fs::remove_dir_all(&gen_dir);
                Err(err)
            }
        }
    }

    /// Opens the active generation with `create = false` (W07).
    /// - Rejects schema downgrade (`user_version > 5`).
    /// - Migrates `1 <= user_version < 5` via an isolated encrypted clone so any failure leaves
    ///   the original generation bytes and active pointer untouched.
    pub fn open_generation<F>(
        store_meta: &GenerationStore,
        dek: &Dek,
        now_unix: i64,
        fault: F,
    ) -> Result<OpenedGeneration, DataError>
    where
        F: Fn(GenerationFaultPoint) -> Result<(), DataError>,
    {
        let (ptr, env) = store_meta.read_active_envelope()?;
        let db_path = store_meta.database_file(&ptr.generation_id);
        if !db_path.exists() {
            return Err(DataError::Core(CoreError::validation(
                codes::MISSING_DATABASE,
                format!("主数据库文件不存在: {}", db_path.display()),
            )));
        }

        let db = SqlCipherDatabase::open_with_options(
            &db_path,
            dek,
            SqlCipherKeyMode::RawHex,
            false,
            false,
            true,
        )?;
        let version = db.user_version()?;
        if version > SCHEMA_VERSION {
            return Err(DataError::Core(CoreError::coded(
                ErrorCode::BackupIncompatible,
                format!(
                    "数据库版本 {version} 高于当前应用支持的版本 {SCHEMA_VERSION}，已拒绝降级打开"
                ),
            )));
        }

        if version == SCHEMA_VERSION {
            LedgerSchema::verify_v5_columns(db.connection())?;
            let meta_ver: i32 = db
                .connection()
                .query_row(
                    "SELECT schema_version FROM ledger_meta WHERE id = 1",
                    [],
                    |r| r.get(0),
                )
                .map_err(|_| {
                    DataError::Core(CoreError::validation(
                        codes::SCHEMA_MIGRATION_FAILED,
                        "ledger_meta row missing",
                    ))
                })?;
            if meta_ver != SCHEMA_VERSION {
                return Err(DataError::Core(CoreError::validation(
                    codes::SCHEMA_MIGRATION_FAILED,
                    format!("ledger_meta.schema_version {meta_ver} != {SCHEMA_VERSION}"),
                )));
            }
            let ledger = SqlCipherLedgerStore::from_database(db)?;
            return Ok(OpenedGeneration {
                pointer: ptr,
                envelope: env,
                store: ledger,
            });
        }

        // Encrypted clone migration for 0 <= version < SCHEMA_VERSION
        let _lock = DirectoryLock::acquire(store_meta.root_dir())?;
        let new_gen_id = generate_uuid_v4();
        let new_gen_dir = store_meta.generation_dir(&new_gen_id);
        fs::create_dir_all(&new_gen_dir)?;
        let clone_db_path = store_meta.database_file(&new_gen_id);
        let clone_env_path = store_meta.envelope_file(&new_gen_id);

        let migrate_res = (|| -> Result<OpenedGeneration, DataError> {
            // ATTACH inherits the primary connection's open flags (create=false), so pre-create
            // the target file exclusively before calling sqlcipher_export.
            drop(
                OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&clone_db_path)?,
            );
            db.export_encrypted_with_mode(&clone_db_path, dek, SqlCipherKeyMode::RawHex)?;
            drop(db);

            let mut clone_db = SqlCipherDatabase::open_with_options(
                &clone_db_path,
                dek,
                SqlCipherKeyMode::RawHex,
                false,
                false,
                true,
            )?;
            LedgerSchema::migrate(&mut clone_db, now_unix)?;
            let _ = validate_windows_database(&clone_db, now_unix)?;
            fault(GenerationFaultPoint::MigrationCloneValidated)?;

            let new_env = env.reassigned(&new_gen_id)?;
            write_file_create_new(&clone_env_path, new_env.to_json_pretty()?.as_bytes())?;
            fault(GenerationFaultPoint::EnvelopeWritten)?;

            let new_ptr =
                store_meta.write_pointer(&new_gen_id, &clone_env_path, now_unix, false)?;
            fault(GenerationFaultPoint::PointerSwitched)?;

            let ledger = SqlCipherLedgerStore::from_database(clone_db)?;
            store_meta.cleanup_stale_generations(&new_gen_id);
            Ok(OpenedGeneration {
                pointer: new_ptr,
                envelope: new_env,
                store: ledger,
            })
        })();

        if migrate_res.is_err() {
            // Only remove the new clone if the pointer was not switched to it.
            let active_id = store_meta
                .read_active_pointer()
                .ok()
                .map(|p| p.generation_id);
            if active_id.as_deref() != Some(new_gen_id.as_str()) {
                let _ = fs::remove_dir_all(&new_gen_dir);
            }
        }
        migrate_res
    }
}
