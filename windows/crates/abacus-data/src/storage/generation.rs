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
pub const PRESERVED_GENERATIONS_DIR: &str = "preserved_generations";
pub const SAFETY_BACKUPS_DIR: &str = "safety-backups";
pub const TMP_DIR: &str = "tmp";
pub const LOCK_FILE_NAME: &str = ".abacus.lock";
pub const PRESERVE_PENDING_MARKER: &str = ".preserve-pending";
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub envelope_file: Option<String>,
    pub updated_at: i64,
}

impl ActiveGenerationPointer {
    pub fn envelope_file_name(&self) -> &str {
        self.envelope_file.as_deref().unwrap_or(ENVELOPE_FILE_NAME)
    }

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
        if let Some(ref fname) = self.envelope_file {
            if fname.is_empty()
                || !fname.starts_with("envelope")
                || !fname.ends_with(".json")
                || fname.contains("..")
                || !fname
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            {
                return Err(DataError::Core(CoreError::validation(
                    codes::UNSUPPORTED_ENVELOPE,
                    "invalid envelope_file in active pointer",
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerationStatus {
    Uninitialized,
    Active(ActiveGenerationPointer),
    OrphanedGenerations {
        generation_ids: Vec<String>,
    },
    LegacyOrphan,
    MissingDatabase {
        generation_id: String,
    },
    CorruptDatabase {
        generation_id: String,
        reason: String,
    },
    CorruptPointer(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenerationFaultPoint {
    SafetyBackupCreated,
    NewGenerationPrepared,
    BeforeEnvelopeWrite,
    EnvelopeWritten,
    PointerSwitched,
    BeforePreserveMove,
    MigrationCloneValidated,
}

#[derive(Debug, Clone)]
pub struct GenerationStore {
    root_dir: PathBuf,
}

/// Tracks a pre-created preservation directory and `.preserve-pending` markers
/// staged BEFORE `active_generation.json` is switched to a new generation (H8).
#[derive(Debug, Clone)]
pub struct StagedPreservation {
    pub preserved_root: PathBuf,
    pub dirs_to_preserve: Vec<(String, PathBuf)>,
    pub has_legacy: bool,
    pub newly_marked_dirs: Vec<PathBuf>,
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

    pub fn envelope_file_for_pointer(&self, ptr: &ActiveGenerationPointer) -> PathBuf {
        self.generation_dir(&ptr.generation_id)
            .join(ptr.envelope_file_name())
    }

    pub fn preserved_generations_dir(&self) -> PathBuf {
        self.root_dir.join(PRESERVED_GENERATIONS_DIR)
    }

    pub fn safety_backups_dir(&self) -> PathBuf {
        self.root_dir.join(SAFETY_BACKUPS_DIR)
    }

    pub fn temp_dir(&self) -> PathBuf {
        self.root_dir.join(TMP_DIR)
    }

    fn scan_orphaned_generations(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.generations_dir()) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let has_db = path.join(DB_FILE_NAME).exists();
            let has_env = fs::read_dir(&path)
                .ok()
                .map(|sub| {
                    sub.flatten().any(|f| {
                        f.file_name().to_str().is_some_and(|name| {
                            name.starts_with("envelope") && name.ends_with(".json")
                        })
                    })
                })
                .unwrap_or(false);
            if has_db || has_env {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    found.push(name.to_owned());
                }
            }
        }
        found.sort();
        found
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
            let db_path = self.database_file(&ptr.generation_id);
            if !db_path.exists() {
                return GenerationStatus::MissingDatabase {
                    generation_id: ptr.generation_id,
                };
            }
            match fs::metadata(&db_path) {
                Err(e) => {
                    return GenerationStatus::CorruptDatabase {
                        generation_id: ptr.generation_id,
                        reason: format!("无法读取主数据库文件状态：{e}"),
                    };
                }
                Ok(meta) if !meta.is_file() => {
                    return GenerationStatus::CorruptDatabase {
                        generation_id: ptr.generation_id,
                        reason: "主数据库路径不是常规文件".to_owned(),
                    };
                }
                Ok(meta) if meta.len() == 0 => {
                    return GenerationStatus::CorruptDatabase {
                        generation_id: ptr.generation_id,
                        reason: "主数据库文件为空（0 字节）".to_owned(),
                    };
                }
                Ok(_) => {}
            }
            let env_path = self.envelope_file_for_pointer(&ptr);
            if !env_path.exists() {
                return GenerationStatus::CorruptPointer(format!(
                    "{} missing for generation '{}'",
                    ptr.envelope_file_name(),
                    ptr.generation_id
                ));
            }
            // R02: Verify envelope digest & generation binding during inspect() so corruption enters recovery.
            let actual_sha = match file_sha256_hex(&env_path) {
                Ok(s) => s,
                Err(e) => {
                    return GenerationStatus::CorruptPointer(format!(
                        "failed to hash {}: {e}",
                        ptr.envelope_file_name()
                    ));
                }
            };
            if !actual_sha.eq_ignore_ascii_case(&ptr.envelope_sha256) {
                return GenerationStatus::CorruptPointer(format!(
                    "{} SHA-256 mismatch with active pointer",
                    ptr.envelope_file_name()
                ));
            }
            let env_raw = match fs::read_to_string(&env_path) {
                Ok(s) => s,
                Err(e) => {
                    return GenerationStatus::CorruptPointer(format!(
                        "failed to read {}: {e}",
                        ptr.envelope_file_name()
                    ));
                }
            };
            match SecurityEnvelope::from_json(&env_raw) {
                Ok(env) if env.generation_id == ptr.generation_id => {}
                Ok(_) => {
                    return GenerationStatus::CorruptPointer(format!(
                        "{} generationID does not match active pointer",
                        ptr.envelope_file_name()
                    ));
                }
                Err(e) => {
                    return GenerationStatus::CorruptPointer(format!(
                        "invalid {}: {e}",
                        ptr.envelope_file_name()
                    ));
                }
            }
            return GenerationStatus::Active(ptr);
        }

        // R06: Detect managed generations/ subdirectories when active_generation.json is missing.
        let orphans = self.scan_orphaned_generations();
        if !orphans.is_empty() {
            return GenerationStatus::OrphanedGenerations {
                generation_ids: orphans,
            };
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
            GenerationStatus::CorruptDatabase {
                generation_id,
                reason,
            } => Err(DataError::Core(CoreError::validation(
                codes::CORRUPT_DATABASE,
                format!(
                    "代次 '{generation_id}' 的主数据库文件异常（{reason}），已拒绝自动新建或覆盖，原目录已保留，请从加密备份恢复"
                ),
            ))),
            GenerationStatus::OrphanedGenerations { generation_ids } => {
                Err(DataError::Core(CoreError::validation(
                    codes::MISSING_DATABASE,
                    format!(
                        "检测到丢失指针文件的遗留账本代次（{}），已拒绝自动新建或覆盖",
                        generation_ids.join("、")
                    ),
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
        let env_path = self.envelope_file_for_pointer(&ptr);
        let actual_sha = file_sha256_hex(&env_path)?;
        if !actual_sha.eq_ignore_ascii_case(&ptr.envelope_sha256) {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                format!(
                    "{} SHA-256 mismatch with active pointer",
                    ptr.envelope_file_name()
                ),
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
        let file_name = envelope_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(ENVELOPE_FILE_NAME);
        let envelope_file = if file_name == ENVELOPE_FILE_NAME {
            None
        } else {
            Some(file_name.to_owned())
        };
        let ptr = ActiveGenerationPointer {
            format_version: POINTER_FORMAT_VERSION,
            generation_id: generation_id.to_owned(),
            envelope_sha256,
            envelope_file,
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
        self.update_active_envelope_with_fault(env, updated_at, |_| Ok(()))
    }

    /// R02: Writes a brand-new versioned envelope file and switches `active_generation.json`
    /// atomically so an interruption at any point leaves either the old or new pair completely valid.
    pub fn update_active_envelope_with_fault<F>(
        &self,
        env: &SecurityEnvelope,
        updated_at: i64,
        fault: F,
    ) -> Result<ActiveGenerationPointer, DataError>
    where
        F: Fn(GenerationFaultPoint) -> Result<(), DataError>,
    {
        let _lock = DirectoryLock::acquire(&self.root_dir)?;
        let ptr = self.read_active_pointer()?;
        if env.generation_id != ptr.generation_id {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "envelope generationID mismatch",
            )));
        }
        let gen_dir = self.generation_dir(&ptr.generation_id);
        let new_env_name = format!("envelope.{}.json", generate_uuid_v4());
        let new_env_path = gen_dir.join(&new_env_name);
        let serialized = env.to_json_pretty()?;

        fault(GenerationFaultPoint::BeforeEnvelopeWrite)?;
        write_file_create_new(&new_env_path, serialized.as_bytes())?;

        let switch_res = (|| -> Result<ActiveGenerationPointer, DataError> {
            fault(GenerationFaultPoint::EnvelopeWritten)?;
            self.write_pointer(&ptr.generation_id, &new_env_path, updated_at, false)
        })();
        let new_ptr = match switch_res {
            Ok(p) => p,
            Err(err) => {
                let _ = fs::remove_file(&new_env_path);
                return Err(err);
            }
        };

        fault(GenerationFaultPoint::PointerSwitched)?;
        if let Ok(entries) = fs::read_dir(&gen_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if name.starts_with("envelope")
                            && name.ends_with(".json")
                            && name != new_env_name
                        {
                            let _ = fs::remove_file(&path);
                        }
                    }
                }
            }
        }
        Ok(new_ptr)
    }

    /// Returns `true` when `generation_id` carries `.preserve-pending` from an interrupted or
    /// failed preservation attempt and must NEVER be deleted automatically (H8).
    pub fn is_generation_preserve_protected(&self, generation_id: &str) -> bool {
        self.generation_dir(generation_id)
            .join(PRESERVE_PENDING_MARKER)
            .exists()
    }

    /// Stages the preservation directory, old pointer copy, and `.preserve-pending` markers
    /// BEFORE switching `active_generation.json` so failures leave the original ledger active (H8).
    pub fn stage_preservation(
        &self,
        dirs_to_preserve: Vec<(String, PathBuf)>,
        has_legacy: bool,
        old_pointer_bytes: Option<&[u8]>,
        now_unix: i64,
    ) -> Result<Option<StagedPreservation>, DataError> {
        if dirs_to_preserve.is_empty() && !has_legacy && old_pointer_bytes.is_none() {
            return Ok(None);
        }

        let preserved_root = self
            .preserved_generations_dir()
            .join(format!("preserved-{now_unix}-{}", generate_uuid_v4()));
        let mut newly_marked_dirs = Vec::new();

        let stage_res = (|| -> Result<(), DataError> {
            fs::create_dir_all(&preserved_root)?;
            if !dirs_to_preserve.is_empty() {
                fs::create_dir_all(preserved_root.join(GENERATIONS_DIR))?;
            }
            if has_legacy {
                fs::create_dir_all(preserved_root.join("legacy"))?;
            }
            if let Some(bytes) = old_pointer_bytes {
                write_file_create_new(&preserved_root.join(ACTIVE_POINTER_FILE), bytes)?;
            }
            for (_, src) in &dirs_to_preserve {
                let marker = src.join(PRESERVE_PENDING_MARKER);
                if !marker.exists() {
                    write_file_create_new(&marker, b"preserve-pending\n")?;
                    newly_marked_dirs.push(src.clone());
                }
            }
            sync_dir_best_effort(&preserved_root);
            Ok(())
        })();

        if let Err(err) = stage_res {
            for dir in &newly_marked_dirs {
                let _ = fs::remove_file(dir.join(PRESERVE_PENDING_MARKER));
            }
            let _ = fs::remove_dir_all(&preserved_root);
            return Err(err);
        }

        Ok(Some(StagedPreservation {
            preserved_root,
            dirs_to_preserve,
            has_legacy,
            newly_marked_dirs,
        }))
    }

    /// Cleans up newly placed markers and the staged preservation directory after a rollback.
    pub fn abort_staged_preservation(&self, staged: &StagedPreservation) {
        for dir in &staged.newly_marked_dirs {
            let _ = fs::remove_file(dir.join(PRESERVE_PENDING_MARKER));
        }
        let _ = fs::remove_dir_all(&staged.preserved_root);
    }

    /// Moves all staged generation directories and legacy files into `preserved_root`.
    /// On any move failure, rolls back every already-moved item to its original path (H8).
    pub fn commit_staged_preservation<F>(
        &self,
        staged: &StagedPreservation,
        fault: &F,
    ) -> Result<PathBuf, DataError>
    where
        F: Fn(GenerationFaultPoint) -> Result<(), DataError>,
    {
        fault(GenerationFaultPoint::BeforePreserveMove)?;

        let mut moved_items: Vec<(PathBuf, PathBuf)> = Vec::new();
        let move_res = (|| -> Result<(), DataError> {
            if !staged.dirs_to_preserve.is_empty() {
                let gen_dest = staged.preserved_root.join(GENERATIONS_DIR);
                for (name, src) in &staged.dirs_to_preserve {
                    if !src.exists() {
                        continue;
                    }
                    let dst = gen_dest.join(name);
                    fs::rename(src, &dst)?;
                    moved_items.push((src.clone(), dst));
                }
            }
            if staged.has_legacy {
                let legacy_dest = staged.preserved_root.join("legacy");
                for file_name in [DB_FILE_NAME, ENVELOPE_FILE_NAME] {
                    let src = self.root_dir.join(file_name);
                    if src.exists() {
                        let dst = legacy_dest.join(file_name);
                        fs::rename(&src, &dst)?;
                        moved_items.push((src, dst));
                    }
                }
            }
            Ok(())
        })();

        if let Err(err) = move_res {
            for (src, dst) in moved_items.into_iter().rev() {
                let _ = fs::rename(&dst, &src);
            }
            return Err(err);
        }

        // Only clear markers on destination copies after all moves succeeded.
        for (_, dst) in &moved_items {
            if dst.is_dir() {
                let _ = fs::remove_file(dst.join(PRESERVE_PENDING_MARKER));
            }
        }
        sync_dir_best_effort(&staged.preserved_root);
        Ok(staged.preserved_root.clone())
    }

    /// Removes ONLY `target_generation_id` when it is verified replaceable, not the active
    /// generation, and not protected by `.preserve-pending` (H8).
    pub fn cleanup_verified_generation(
        &self,
        target_generation_id: &str,
        keep_generation_id: &str,
    ) {
        if target_generation_id == keep_generation_id {
            return;
        }
        if self.is_generation_preserve_protected(target_generation_id) {
            return;
        }
        let path = self.generation_dir(target_generation_id);
        if path.is_dir() {
            let _ = fs::remove_dir_all(&path);
        }
    }

    /// R01: Preserves stale generations and orphaned root-level ledger files into
    /// `preserved_generations/preserved-<ts>-<uuid>/` without deleting any original bytes.
    pub fn preserve_stale_generations(
        &self,
        keep_generation_id: &str,
        old_pointer_bytes: Option<&[u8]>,
        now_unix: i64,
    ) -> Result<Option<PathBuf>, DataError> {
        let mut stale_dirs = Vec::new();
        if let Ok(entries) = fs::read_dir(self.generations_dir()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if name != keep_generation_id {
                            stale_dirs.push((name.to_owned(), path));
                        }
                    }
                }
            }
        }
        let legacy_db = self.root_dir.join(DB_FILE_NAME);
        let legacy_env = self.root_dir.join(ENVELOPE_FILE_NAME);
        let has_legacy = legacy_db.exists() || legacy_env.exists();

        let Some(staged) =
            self.stage_preservation(stale_dirs, has_legacy, old_pointer_bytes, now_unix)?
        else {
            return Ok(None);
        };
        match self.commit_staged_preservation(&staged, &|_| Ok(())) {
            Ok(root) => Ok(Some(root)),
            Err(err) => {
                self.abort_staged_preservation(&staged);
                Err(err)
            }
        }
    }

    pub fn cleanup_stale_generations(&self, keep_generation_id: &str) {
        let Ok(entries) = fs::read_dir(self.generations_dir()) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name != keep_generation_id && !self.is_generation_preserve_protected(name) {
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
                LedgerSchema::initialize_new(&mut db, now_unix)?;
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
        let db_meta = fs::metadata(&db_path).map_err(|e| {
            DataError::Core(CoreError::validation(
                codes::CORRUPT_DATABASE,
                format!("无法读取主数据库文件状态: {} ({e})", db_path.display()),
            ))
        })?;
        if !db_meta.is_file() || db_meta.len() == 0 {
            return Err(DataError::Core(CoreError::validation(
                codes::CORRUPT_DATABASE,
                "已初始化账本的主数据库文件为空或无效，已拒绝自动重建空账并保留现场，请从加密备份恢复",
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
        if version <= 0 {
            return Err(DataError::Core(CoreError::validation(
                codes::CORRUPT_DATABASE,
                "已初始化账本的数据库版本为 0，疑似损坏或未完成初始化，已拒绝自动重建空账并保留现场，请从加密备份恢复",
            )));
        }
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
            LedgerSchema::upgrade_existing(&mut clone_db, now_unix)?;
            let _ = validate_windows_database(&clone_db, now_unix)?;
            fault(GenerationFaultPoint::MigrationCloneValidated)?;

            let new_env = env.reassigned(&new_gen_id)?;
            write_file_create_new(&clone_env_path, new_env.to_json_pretty()?.as_bytes())?;
            fault(GenerationFaultPoint::EnvelopeWritten)?;

            let new_ptr =
                store_meta.write_pointer(&new_gen_id, &clone_env_path, now_unix, false)?;
            fault(GenerationFaultPoint::PointerSwitched)?;

            let ledger = SqlCipherLedgerStore::from_database(clone_db)?;
            store_meta.cleanup_verified_generation(&ptr.generation_id, &new_gen_id);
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
