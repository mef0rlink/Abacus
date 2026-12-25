pub mod crypto;
pub mod error;
pub mod platform;
pub mod storage;

pub use crypto::{
    calibrate_pbkdf2_iterations, generate_id, generate_uuid_v4, hkdf_sha256_derive_key,
    hkdf_sha256_expand, hkdf_sha256_extract, Dek, KeyEnvelope, RecoveryKey, SecurityEnvelope,
    WireAesGcmWrappedKey, WireKeyEnvelope, WirePbkdf2Parameters, MINIMUM_PASSWORD_LENGTH,
    PBKDF2_MAX_ITERATIONS, PBKDF2_MIN_ITERATIONS, PBKDF2_TARGET_MS,
    SECURITY_ENVELOPE_FORMAT_VERSION,
};
pub use error::DataError;
pub use platform::{
    auto_unlock_credential_id, clear_auto_unlock_dek, clear_windows_hello_dek,
    create_default_platform, dev_security::DevSecurityPlatform, dev_security::MockSecurityPlatform,
    has_backup_password, hello_credential_id, load_auto_unlock_dek, load_backup_password,
    store_auto_unlock_dek, store_backup_password, store_windows_hello_dek,
    unlock_windows_hello_dek, SecurityPlatformPort, BACKUP_PASSWORD_CRED_ID,
};
pub use storage::{
    detect_schema_dialect, escape_csv_field, export_windows_to_grdb_encrypted, file_sha256,
    file_sha256_hex, format_rfc3339_shanghai, import_grdb_to_windows_encrypted,
    raw_schema_statements, restore_from_file, schema_digest, validate_grdb_database,
    validate_windows_database, write_file_atomic, write_file_create_new, ActiveGenerationPointer,
    BackupFileEntry, BackupRetention, CsvExportService, DirectoryLock, EncryptedBackupService,
    GenerationFaultPoint, GenerationRestoreService, GenerationStatus, GenerationStore,
    LedgerSchema, OpenedGeneration, PreparedBackup, RestoredGeneration, SchemaDialect,
    SecureLedgerOpener, SecuritySettingsStore, SqlCipherDatabase, SqlCipherKeyMode,
    SqlCipherLedgerStore, ACTIVE_POINTER_FILE, ALL_TABLE_NAMES, APPLE_REFERENCE_EPOCH_OFFSET,
    BACKUP_FORMAT_VERSION, BACKUP_MAGIC, DB_FILE_NAME, DEFAULT_SAFETY_BACKUP_KEEP,
    ENVELOPE_FILE_NAME, GENERATIONS_DIR, GRDB_MIGRATIONS, POINTER_FORMAT_VERSION,
    REQUIRED_V5_COLUMNS, SAFETY_BACKUPS_DIR, SAVINGS_POOL_ID, SCHEMA_VERSION,
    SECURITY_SETTINGS_KEY, THEME_SETTING_KEY, TMP_DIR, UNALLOCATED_POOL_ID,
    UNCATEGORIZED_FILTER_KEY, WINDOWS_META_SETTING_KEY,
};
