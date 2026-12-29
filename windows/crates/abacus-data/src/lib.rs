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
    has_auto_unlock_dek, has_backup_password, hello_credential_id, load_auto_unlock_dek,
    load_backup_password, store_auto_unlock_dek, store_backup_password, store_windows_hello_dek,
    unlock_windows_hello_dek, SecurityPlatformPort, BACKUP_PASSWORD_CRED_ID,
};
pub use storage::{
    detect_schema_dialect, escape_csv_field, export_windows_to_grdb_encrypted, file_sha256,
    file_sha256_hex, format_rfc3339_shanghai, hash_command_fingerprint,
    import_grdb_to_windows_encrypted, import_grdb_to_windows_encrypted_with_report,
    inspect_grdb_import_warnings, raw_schema_statements, restore_from_file, schema_digest,
    validate_grdb_database, validate_windows_database, write_file_atomic, write_file_create_new,
    ActiveGenerationPointer, BackupFileEntry, BackupRetention, CreateRecurringRuleOutcome,
    CsvExportService, DirectoryLock, EncryptedBackupService, ExternalSafetyBackup,
    GenerationFaultPoint, GenerationRestoreService, GenerationStatus, GenerationStore,
    GrdbImportReport, LedgerSchema, OpenedGeneration, PreparedBackup, RecurringAutoBatchItem,
    RestoredGeneration, SchemaDialect, SecureLedgerOpener, SecuritySettingsStore,
    SqlCipherDatabase, SqlCipherKeyMode, SqlCipherLedgerStore, StagedPreservation,
    ACTIVE_POINTER_FILE, ALL_TABLE_NAMES, APPLE_REFERENCE_EPOCH_OFFSET, BACKUP_FORMAT_VERSION,
    BACKUP_MAGIC, DB_FILE_NAME, DEFAULT_SAFETY_BACKUP_KEEP, ENVELOPE_FILE_NAME, GENERATIONS_DIR,
    GRDB_MIGRATIONS, OPTION_PAGE_DEFAULT_LIMIT, POINTER_FORMAT_VERSION, PRESERVED_GENERATIONS_DIR,
    PRESERVE_PENDING_MARKER, REQUIRED_V5_COLUMNS, SAFETY_BACKUPS_DIR, SAVINGS_POOL_ID,
    SCHEMA_VERSION, SECURITY_SETTINGS_KEY, THEME_SETTING_KEY, TMP_DIR, TRASH_PAGE_DEFAULT_LIMIT,
    UNALLOCATED_POOL_ID, UNCATEGORIZED_FILTER_KEY, WINDOWS_META_SETTING_KEY,
};
