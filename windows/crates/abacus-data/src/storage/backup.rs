use std::cmp::Reverse;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use abacus_core::application::BackupSummary;
use abacus_core::domain::LedgerDate;
use abacus_core::{codes, CoreError, ErrorCode};
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::crypto::{
    base64, generate_uuid_v4, hkdf_sha256_derive_key, recovery_key::ct_eq, Dek, WireKeyEnvelope,
    MINIMUM_PASSWORD_LENGTH,
};
use crate::error::DataError;
use crate::storage::database::{SqlCipherDatabase, SqlCipherKeyMode};
use crate::storage::generation::GenerationFaultPoint;
use crate::storage::grdb_interop::{
    detect_schema_dialect, export_windows_to_grdb_encrypted, inspect_grdb_import_warnings,
    validate_grdb_database, SchemaDialect,
};
use crate::storage::schema::SCHEMA_VERSION;
use crate::storage::security_settings_store::{json_number_to_i64, APPLE_REFERENCE_EPOCH_OFFSET};
use crate::storage::validation::{file_sha256, schema_digest, validate_windows_database};

pub const BACKUP_MAGIC: &[u8; 8] = b"ABACUSB1";
pub const BACKUP_FORMAT_VERSION: u32 = 1;
const MANIFEST_HKDF_INFO: &[u8] = b"Abacus authenticated backup manifest v1";
const MAX_HEADER_BYTES: usize = 1024 * 1024;
const MAX_DATABASE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const COPY_BUF_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeaderWire {
    format_version: u32,
    envelope: WireKeyEnvelope,
    encrypted_manifest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupSummaryWire {
    created_at: serde_json::Value,
    schema_version: i32,
    transaction_count: u64,
    budget_count: u64,
    category_count: u64,
    revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestWire {
    summary: BackupSummaryWire,
    database_digest: String,
    schema_digest: String,
    database_byte_count: u64,
}

pub struct PreparedBackup {
    pub summary: BackupSummary,
    pub import_warnings: Vec<String>,
    pub directory: PathBuf,
    pub database_file: PathBuf,
    pub key_mode: SqlCipherKeyMode,
    pub(crate) dek: Dek,
}

impl PreparedBackup {
    pub fn open_payload_readonly(&self) -> Result<SqlCipherDatabase, DataError> {
        SqlCipherDatabase::open_with_options(
            &self.database_file,
            &self.dek,
            self.key_mode,
            false,
            true,
            false,
        )
    }
}

impl Drop for PreparedBackup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

pub struct EncryptedBackupService;

impl EncryptedBackupService {
    /// Creates a cross-platform `ABACUSB1` encrypted backup compatible with macOS, Android, and Windows.
    pub fn create<F>(
        source_db: &SqlCipherDatabase,
        backup_password: &str,
        destination: &Path,
        temp_root: &Path,
        now_unix: i64,
        iterations: u32,
        fault: F,
    ) -> Result<BackupSummary, DataError>
    where
        F: Fn(GenerationFaultPoint) -> Result<(), DataError>,
    {
        if backup_password.chars().count() < MINIMUM_PASSWORD_LENGTH {
            return Err(DataError::Core(CoreError::validation(
                codes::PASSWORD_TOO_SHORT,
                format!("备份密码长度至少需要 {MINIMUM_PASSWORD_LENGTH} 个字符"),
            )));
        }
        let dest_parent = destination.parent().ok_or_else(|| {
            DataError::Core(CoreError::validation(
                codes::BACKUP_DIRECTORY_UNAVAILABLE,
                "备份目标目录无效",
            ))
        })?;
        fs::create_dir_all(dest_parent).map_err(|_| {
            DataError::Core(CoreError::validation(
                codes::BACKUP_DIRECTORY_UNAVAILABLE,
                "无法创建或访问备份目录",
            ))
        })?;

        let work_dir = temp_root.join(format!("backup-{}", generate_uuid_v4()));
        fs::create_dir_all(&work_dir)?;
        let exported_path = work_dir.join("ledger.db");
        let pending_path = dest_parent.join(format!(".abacus-pending-{}", generate_uuid_v4()));

        let backup_dek = Dek::generate();
        let envelope = WireKeyEnvelope::seal_with_password(
            &backup_dek,
            backup_password,
            iterations,
            now_unix,
        )?;

        let result = (|| -> Result<BackupSummary, DataError> {
            let summary =
                export_windows_to_grdb_encrypted(source_db, &exported_path, &backup_dek, now_unix)?;
            fault(GenerationFaultPoint::NewGenerationPrepared)?;

            let exp_db = SqlCipherDatabase::open_with_options(
                &exported_path,
                &backup_dek,
                SqlCipherKeyMode::HexPassphrase,
                false,
                true,
                false,
            )?;
            let sch_digest = schema_digest(&exp_db)?;
            drop(exp_db);

            let db_size = fs::metadata(&exported_path)?.len();
            if db_size == 0 || db_size > MAX_DATABASE_BYTES {
                return Err(DataError::Core(CoreError::validation(
                    codes::INVALID_BACKUP,
                    "exported database size out of range",
                )));
            }
            let db_digest = file_sha256(&exported_path)?;

            let manifest = ManifestWire {
                summary: BackupSummaryWire {
                    created_at: serde_json::Value::from(
                        now_unix.saturating_sub(APPLE_REFERENCE_EPOCH_OFFSET),
                    ),
                    schema_version: summary.schema_version,
                    transaction_count: summary.transaction_count,
                    budget_count: summary.budget_count,
                    category_count: summary.category_count,
                    revision: summary.revision,
                },
                database_digest: base64::encode(&db_digest),
                schema_digest: base64::encode(&sch_digest),
                database_byte_count: db_size,
            };
            let manifest_bytes = serde_json::to_string(&manifest)
                .map_err(|e| DataError::Crypto(format!("serialize manifest failed: {e}")))?
                .replace('/', "\\/")
                .into_bytes();

            let encrypted_manifest = seal_manifest(&manifest_bytes, &backup_dek)?;
            let header = HeaderWire {
                format_version: BACKUP_FORMAT_VERSION,
                envelope,
                encrypted_manifest: base64::encode(&encrypted_manifest),
            };
            let header_bytes = serde_json::to_vec(&header)
                .map_err(|e| DataError::Crypto(format!("serialize header failed: {e}")))?;
            if header_bytes.len() > MAX_HEADER_BYTES {
                return Err(DataError::Core(CoreError::validation(
                    codes::INVALID_BACKUP,
                    "backup header exceeds maximum size",
                )));
            }

            {
                let mut out = OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&pending_path)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = out.set_permissions(fs::Permissions::from_mode(0o600));
                }
                out.write_all(BACKUP_MAGIC)?;
                let hlen = u32::try_from(header_bytes.len())
                    .map_err(|_| DataError::InvalidInput("header too large".to_owned()))?;
                out.write_all(&hlen.to_be_bytes())?;
                out.write_all(&header_bytes)?;
                let mut src = File::open(&exported_path)?;
                let mut buf = [0u8; COPY_BUF_BYTES];
                loop {
                    let n = src.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    out.write_all(&buf[..n])?;
                }
                out.sync_all()?;
            }

            // Self-authenticate the written container before publishing atomically.
            let verified = Self::prepare(&pending_path, backup_password, temp_root)?;
            drop(verified);

            let expected_size = fs::metadata(&pending_path)?.len();
            let expected_digest = file_sha256(&pending_path)?;
            fs::rename(&pending_path, destination)?;
            if !destination.exists()
                || fs::metadata(destination)?.len() != expected_size
                || !ct_eq(&file_sha256(destination)?, &expected_digest)
            {
                return Err(DataError::Core(CoreError::validation(
                    codes::INVALID_BACKUP,
                    "backup publication integrity verification failed",
                )));
            }
            Ok(summary)
        })();

        let _ = fs::remove_dir_all(&work_dir);
        if pending_path.exists() {
            let _ = fs::remove_file(&pending_path);
        }
        result
    }

    /// Parses, decrypts, authenticates, and validates an `ABACUSB1` backup container.
    /// Rejects wrong passwords, tampering, trailing bytes, and newer schema versions (`> 5`).
    pub fn prepare(
        file_path: &Path,
        backup_password: &str,
        temp_root: &Path,
    ) -> Result<PreparedBackup, DataError> {
        if !file_path.exists() {
            return Err(DataError::Core(CoreError::validation(
                codes::INVALID_BACKUP,
                "备份文件不存在",
            )));
        }

        let work_dir = temp_root.join(format!("restore-{}", generate_uuid_v4()));
        fs::create_dir_all(&work_dir)?;
        let db_file = work_dir.join("ledger.db");

        let res = (|| -> Result<PreparedBackup, DataError> {
            let mut input = File::open(file_path)?;
            let mut magic = [0u8; 8];
            input
                .read_exact(&mut magic)
                .map_err(|_| invalid_backup("备份文件格式无效（魔数读取失败）"))?;
            if !ct_eq(&magic, BACKUP_MAGIC) {
                return Err(invalid_backup("不是有效的 Abacus 加密备份文件"));
            }

            let mut len_bytes = [0u8; 4];
            input
                .read_exact(&mut len_bytes)
                .map_err(|_| invalid_backup("备份文件头长度读取失败"))?;
            let header_len = u32::from_be_bytes(len_bytes) as usize;
            if header_len == 0 || header_len > MAX_HEADER_BYTES {
                return Err(invalid_backup("备份文件头长度异常"));
            }

            let mut header_buf = vec![0u8; header_len];
            input
                .read_exact(&mut header_buf)
                .map_err(|_| invalid_backup("备份文件头损坏"))?;
            let header: HeaderWire = serde_json::from_slice(&header_buf)
                .map_err(|_| invalid_backup("备份文件头 JSON 无效"))?;
            if header.format_version != BACKUP_FORMAT_VERSION {
                return Err(DataError::Core(CoreError::coded(
                    ErrorCode::BackupIncompatible,
                    format!("不支持的备份容器版本: {}", header.format_version),
                )));
            }

            let dek = header
                .envelope
                .unseal_with_password(backup_password)
                .map_err(|_| {
                    DataError::Core(CoreError::validation(
                        codes::INVALID_CREDENTIALS,
                        "备份密码不正确",
                    ))
                })?;

            let encrypted_manifest = base64::decode(&header.encrypted_manifest)
                .map_err(|_| invalid_backup("备份清单编码无效"))?;
            let manifest_bytes = open_manifest(&encrypted_manifest, &dek)?;
            let manifest: ManifestWire = serde_json::from_slice(&manifest_bytes)
                .map_err(|_| invalid_backup("备份清单内容损坏"))?;

            let schema_version = manifest.summary.schema_version;
            if schema_version <= 0 || schema_version > SCHEMA_VERSION {
                return Err(DataError::Core(CoreError::coded(
                    ErrorCode::BackupIncompatible,
                    format!(
                        "备份数据结构版本 {schema_version} 与当前应用 ({SCHEMA_VERSION}) 不兼容"
                    ),
                )));
            }
            if manifest.database_byte_count == 0
                || manifest.database_byte_count > MAX_DATABASE_BYTES
            {
                return Err(invalid_backup("备份数据库体积异常"));
            }

            {
                let mut output = OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&db_file)?;
                copy_exact(&mut input, &mut output, manifest.database_byte_count)?;
                output.sync_all()?;
            }

            // Reject trailing corrupted bytes beyond declared payload length.
            let mut extra = [0u8; 1];
            if input.read(&mut extra)? != 0 {
                return Err(invalid_backup("备份文件尾部存在未授权数据"));
            }

            let expected_digest = base64::decode(&manifest.database_digest)
                .map_err(|_| invalid_backup("备份摘要编码无效"))?;
            if !ct_eq(&file_sha256(&db_file)?, &expected_digest) {
                return Err(invalid_backup(
                    "备份载荷 SHA-256 校验失败，文件可能已损坏或被篡改",
                ));
            }

            let expected_schema_digest = base64::decode(&manifest.schema_digest)
                .map_err(|_| invalid_backup("备份结构摘要编码无效"))?;
            let created_at = json_number_to_i64(&manifest.summary.created_at)
                .and_then(|v| v.checked_add(APPLE_REFERENCE_EPOCH_OFFSET))
                .unwrap_or(0);

            let db = SqlCipherDatabase::open_with_options(
                &db_file,
                &dek,
                SqlCipherKeyMode::HexPassphrase,
                false,
                true,
                false,
            )
            .map_err(|_| invalid_backup("无法解密备份数据库载荷"))?;

            if db.user_version()? != schema_version {
                return Err(DataError::Core(CoreError::coded(
                    ErrorCode::BackupIncompatible,
                    "备份数据库版本与清单声明不一致",
                )));
            }
            if !ct_eq(&schema_digest(&db)?, &expected_schema_digest) {
                return Err(invalid_backup("备份数据库结构摘要校验失败"));
            }

            let (actual, import_warnings) = match detect_schema_dialect(db.connection())? {
                SchemaDialect::GrdbV5 => {
                    let sum = validate_grdb_database(&db)?;
                    let warnings = inspect_grdb_import_warnings(&db)?;
                    (sum, warnings)
                }
                SchemaDialect::WindowsV5 => {
                    (validate_windows_database(&db, created_at)?, Vec::new())
                }
            };
            drop(db);

            if actual.transaction_count != manifest.summary.transaction_count
                || actual.budget_count != manifest.summary.budget_count
                || actual.category_count != manifest.summary.category_count
                || actual.revision != manifest.summary.revision
            {
                return Err(invalid_backup("备份数据计数与认证清单不一致"));
            }

            let summary = BackupSummary {
                created_at,
                schema_version,
                transaction_count: actual.transaction_count,
                budget_count: actual.budget_count,
                category_count: actual.category_count,
                revision: actual.revision,
            };

            Ok(PreparedBackup {
                summary,
                import_warnings,
                directory: work_dir.clone(),
                database_file: db_file,
                key_mode: SqlCipherKeyMode::HexPassphrase,
                dek,
            })
        })();

        if res.is_err() {
            let _ = fs::remove_dir_all(&work_dir);
        }
        res
    }
}

fn invalid_backup(msg: &str) -> DataError {
    DataError::Core(CoreError::validation(codes::INVALID_BACKUP, msg))
}

fn seal_manifest(manifest_bytes: &[u8], backup_dek: &Dek) -> Result<Vec<u8>, DataError> {
    let key = hkdf_sha256_derive_key(
        backup_dek.as_bytes().as_slice(),
        Some(BACKUP_MAGIC),
        MANIFEST_HKDF_INFO,
    )?;
    let cipher = Aes256Gcm::new_from_slice(key.as_slice())
        .map_err(|_| DataError::Crypto("manifest cipher init failed".to_owned()))?;
    let mut nonce_bytes = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce_bytes);
    let ct = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: manifest_bytes,
                aad: BACKUP_MAGIC,
            },
        )
        .map_err(|_| DataError::Crypto("manifest encrypt failed".to_owned()))?;
    let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);
    Ok(out)
}

fn open_manifest(encrypted: &[u8], backup_dek: &Dek) -> Result<Zeroizing<Vec<u8>>, DataError> {
    if encrypted.len() <= NONCE_LEN + TAG_LEN {
        return Err(invalid_backup("备份清单长度无效"));
    }
    let key = hkdf_sha256_derive_key(
        backup_dek.as_bytes().as_slice(),
        Some(BACKUP_MAGIC),
        MANIFEST_HKDF_INFO,
    )?;
    let cipher = Aes256Gcm::new_from_slice(key.as_slice())
        .map_err(|_| DataError::Crypto("manifest cipher init failed".to_owned()))?;
    let (nonce_bytes, ct) = encrypted.split_at(NONCE_LEN);
    let plain = cipher
        .decrypt(
            Nonce::from_slice(nonce_bytes),
            Payload {
                msg: ct,
                aad: BACKUP_MAGIC,
            },
        )
        .map_err(|_| invalid_backup("备份清单认证失败"))?;
    Ok(Zeroizing::new(plain))
}

fn copy_exact(input: &mut File, output: &mut File, byte_count: u64) -> Result<(), DataError> {
    let mut buf = [0u8; COPY_BUF_BYTES];
    let mut remaining = byte_count;
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        let n = input.read(&mut buf[..to_read])?;
        if n == 0 {
            return Err(invalid_backup("备份文件载荷不完整"));
        }
        output.write_all(&buf[..n])?;
        remaining -= n as u64;
    }
    Ok(())
}

/// Backup file naming & retention policy: keeps up to 7 daily + 4 weekly automatic backups
/// (Asia/Shanghai calendar) and up to 3 safety backups.
pub struct BackupRetention;

pub const DEFAULT_SAFETY_BACKUP_KEEP: usize = 3;
const AUTO_PREFIX: &str = "abacus-auto-";
const SAFETY_PREFIX: &str = "abacus-safety-";
const BACKUP_SUFFIX: &str = ".abacusbackup";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupFileEntry {
    pub file_name: String,
    pub path: String,
    pub size_bytes: u64,
    pub is_safety: bool,
    pub created_at: i64,
}

impl BackupRetention {
    pub fn auto_file_name(unix_secs: i64, uuid: &str) -> String {
        format!(
            "{AUTO_PREFIX}{}-{uuid}{BACKUP_SUFFIX}",
            format_utc_compact(unix_secs)
        )
    }

    pub fn safety_file_name(unix_secs: i64, uuid: &str) -> String {
        format!(
            "{SAFETY_PREFIX}{}-{uuid}{BACKUP_SUFFIX}",
            format_utc_compact(unix_secs)
        )
    }

    pub fn items_to_delete_auto<T: Clone>(entries: &[(T, String)]) -> Vec<T> {
        let mut parsed: Vec<(i64, T)> = entries
            .iter()
            .filter_map(|(handle, name)| {
                parse_backup_timestamp(name, AUTO_PREFIX).map(|ts| (ts, handle.clone()))
            })
            .collect();
        parsed.sort_by_key(|(ts, _)| Reverse(*ts));

        let mut kept_days: HashSet<LedgerDate> = HashSet::new();
        let mut kept_weeks: HashSet<LedgerDate> = HashSet::new();
        let mut to_delete = Vec::new();

        for (ts, handle) in parsed {
            let Ok(date) = LedgerDate::from_unix_timestamp_shanghai(ts) else {
                continue;
            };
            let mut keep = false;
            if kept_days.len() < 7 && kept_days.insert(date) {
                keep = true;
            }
            if let Ok(week_range) = date.week_range() {
                if kept_weeks.len() < 4 && kept_weeks.insert(week_range.start()) {
                    keep = true;
                }
            }
            if !keep {
                to_delete.push(handle);
            }
        }
        to_delete
    }

    pub fn items_to_delete_safety<T: Clone>(entries: &[(T, String)], max_keep: usize) -> Vec<T> {
        Self::items_to_delete_safety_excluding(entries, max_keep, None)
    }

    /// Selects outdated safety backups for removal while unconditionally keeping
    /// `protected_file_name` (e.g., the safety backup created for the current restore),
    /// even when the system clock was rolled back or shares a timestamp (N1).
    pub fn items_to_delete_safety_excluding<T: Clone>(
        entries: &[(T, String)],
        max_keep: usize,
        protected_file_name: Option<&str>,
    ) -> Vec<T> {
        let keep_limit = max_keep.max(1);
        let mut protected_count = 0usize;
        let mut non_protected: Vec<(i64, String, T)> = Vec::new();
        for (handle, name) in entries {
            let Some(ts) = parse_backup_timestamp(name, SAFETY_PREFIX) else {
                continue;
            };
            if protected_file_name.is_some_and(|p| p == name) {
                protected_count += 1;
            } else {
                non_protected.push((ts, name.clone(), handle.clone()));
            }
        }
        non_protected.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        let remaining_slots = keep_limit.saturating_sub(protected_count);
        if non_protected.len() <= remaining_slots {
            return Vec::new();
        }
        non_protected
            .into_iter()
            .skip(remaining_slots)
            .map(|(_, _, h)| h)
            .collect()
    }

    pub fn prune_auto_backups(dir: &Path) -> usize {
        let Ok(read_dir) = fs::read_dir(dir) else {
            return 0;
        };
        let entries: Vec<(PathBuf, String)> = read_dir
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.is_file() {
                    let name = p.file_name()?.to_str()?.to_owned();
                    Some((p, name))
                } else {
                    None
                }
            })
            .collect();
        let mut deleted = 0usize;
        for victim in Self::items_to_delete_auto(&entries) {
            if fs::remove_file(victim).is_ok() {
                deleted += 1;
            }
        }
        deleted
    }

    pub fn prune_safety_backups(dir: &Path, max_keep: usize) -> usize {
        Self::prune_safety_backups_keeping(dir, max_keep, None)
    }

    pub fn prune_safety_backups_keeping(
        dir: &Path,
        max_keep: usize,
        protected_file_name: Option<&str>,
    ) -> usize {
        let Ok(read_dir) = fs::read_dir(dir) else {
            return 0;
        };
        let entries: Vec<(PathBuf, String)> = read_dir
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.is_file() {
                    let name = p.file_name()?.to_str()?.to_owned();
                    Some((p, name))
                } else {
                    None
                }
            })
            .collect();
        let mut deleted = 0usize;
        for victim in
            Self::items_to_delete_safety_excluding(&entries, max_keep, protected_file_name)
        {
            if protected_file_name
                .is_some_and(|p| victim.file_name().and_then(|s| s.to_str()) == Some(p))
            {
                continue;
            }
            if fs::remove_file(victim).is_ok() {
                deleted += 1;
            }
        }
        deleted
    }

    pub fn list_backups(dir: &Path) -> Vec<BackupFileEntry> {
        let Ok(read_dir) = fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in read_dir.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !name.ends_with(BACKUP_SUFFIX) {
                continue;
            }
            let is_safety = name.starts_with(SAFETY_PREFIX);
            let created_at = parse_backup_timestamp(name, AUTO_PREFIX)
                .or_else(|| parse_backup_timestamp(name, SAFETY_PREFIX))
                .unwrap_or(0);
            let size_bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            out.push(BackupFileEntry {
                file_name: name.to_owned(),
                path: path.to_string_lossy().into_owned(),
                size_bytes,
                is_safety,
                created_at,
            });
        }
        out.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.file_name.cmp(&a.file_name))
        });
        out
    }
}

fn format_utc_compact(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let sec_of_day = unix_secs.rem_euclid(86_400);
    let hour = sec_of_day / 3_600;
    let minute = (sec_of_day % 3_600) / 60;
    let second = sec_of_day % 60;
    let d = LedgerDate::from_epoch_days(days)
        .unwrap_or_else(|_| LedgerDate::new(1970, 1, 1).expect("epoch date"));
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        d.year(),
        d.month(),
        d.day(),
        hour,
        minute,
        second
    )
}

fn parse_backup_timestamp(name: &str, prefix: &str) -> Option<i64> {
    if !name.starts_with(prefix) || !name.ends_with(BACKUP_SUFFIX) {
        return None;
    }
    let inner = &name[prefix.len()..name.len() - BACKUP_SUFFIX.len()];
    // Expect `YYYYMMDDTHHMMSSZ-<36-char-uuid>`
    if inner.len() != 16 + 1 + 36 || inner.as_bytes()[16] != b'-' {
        return None;
    }
    let stamp = &inner[..16];
    let sb = stamp.as_bytes();
    if sb[8] != b'T' || sb[15] != b'Z' {
        return None;
    }
    let year: i32 = stamp[0..4].parse().ok()?;
    let month: u8 = stamp[4..6].parse().ok()?;
    let day: u8 = stamp[6..8].parse().ok()?;
    let hour: i64 = stamp[9..11].parse().ok()?;
    let minute: i64 = stamp[11..13].parse().ok()?;
    let second: i64 = stamp[13..15].parse().ok()?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let date = LedgerDate::new(year, month, day).ok()?;
    Some(date.to_epoch_days() * 86_400 + hour * 3_600 + minute * 60 + second)
}
