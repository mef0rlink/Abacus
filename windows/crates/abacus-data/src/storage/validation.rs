use std::fs::File;
use std::io::Read;
use std::path::Path;

use abacus_core::application::BackupSummary;
use abacus_core::domain::{BudgetStatus, LedgerInvariants};
use abacus_core::{codes, CoreError, ErrorCode};
use sha2::{Digest, Sha256};

use crate::crypto::hex;
use crate::error::DataError;
use crate::storage::database::SqlCipherDatabase;
use crate::storage::schema::{LedgerSchema, SCHEMA_VERSION};
use crate::storage::store::load_snapshot_from_conn;

pub fn file_sha256(path: &Path) -> Result<[u8; 32], DataError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Ok(out)
}

pub fn file_sha256_hex(path: &Path) -> Result<String, DataError> {
    Ok(hex::encode_lower(&file_sha256(path)?))
}

pub fn raw_schema_statements(db: &SqlCipherDatabase) -> Result<Vec<String>, DataError> {
    let mut stmt = db
        .connection()
        .prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY type, name")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Computes the cross-platform `schemaDigest` matching macOS/Android byte-for-byte:
/// JSON-encode sorted `sqlite_master.sql` statements with `/` escaped as `\/`, then SHA-256.
pub fn schema_digest(db: &SqlCipherDatabase) -> Result<[u8; 32], DataError> {
    let stmts = raw_schema_statements(db)?;
    let encoded = serde_json::to_string(&stmts)
        .map_err(|e| DataError::Crypto(format!("serialize schema statements failed: {e}")))?
        .replace('/', "\\/");
    let digest = Sha256::digest(encoded.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Ok(out)
}

pub fn validate_windows_database(
    db: &SqlCipherDatabase,
    now_unix: i64,
) -> Result<BackupSummary, DataError> {
    let version = db.user_version()?;
    if version != SCHEMA_VERSION {
        return Err(DataError::Core(CoreError::coded(
            ErrorCode::BackupIncompatible,
            format!("unsupported schema version {version}, expected {SCHEMA_VERSION}"),
        )));
    }

    let read_tx = db.begin_read()?;
    let conn = read_tx.connection();

    LedgerSchema::verify_v5_columns(conn)?;

    let integrity = query_strings(conn, "PRAGMA integrity_check;")?;
    if integrity != vec!["ok".to_owned()] {
        return Err(DataError::Core(CoreError::validation(
            codes::INVALID_BACKUP,
            "SQLite integrity_check failed",
        )));
    }

    let has_fk_error = conn.prepare("PRAGMA foreign_key_check;")?.exists([])?;
    if has_fk_error {
        return Err(DataError::Core(CoreError::validation(
            codes::INVALID_BACKUP,
            "SQLite foreign_key_check failed",
        )));
    }

    let cipher_issues = query_strings(conn, "PRAGMA cipher_integrity_check;")?;
    if !cipher_issues.is_empty() {
        return Err(DataError::Core(CoreError::validation(
            codes::INVALID_BACKUP,
            "SQLCipher cipher_integrity_check failed",
        )));
    }

    let meta_version: i32 = conn
        .query_row(
            "SELECT schema_version FROM ledger_meta WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .map_err(|_| {
            DataError::Core(CoreError::validation(
                codes::INVALID_BACKUP,
                "ledger_meta row missing",
            ))
        })?;
    if meta_version != version {
        return Err(DataError::Core(CoreError::validation(
            codes::INVALID_BACKUP,
            "ledger_meta.schema_version does not match PRAGMA user_version",
        )));
    }

    let snapshot = load_snapshot_from_conn(conn)?;
    let violations = LedgerInvariants::check_snapshot(&snapshot);
    if !violations.is_empty() {
        return Err(DataError::Core(CoreError::invariant(
            codes::INVARIANT_VIOLATION,
            format!("ledger invariant violations: {:?}", violations[0]),
        )));
    }

    let summary = BackupSummary {
        created_at: now_unix,
        schema_version: version,
        transaction_count: snapshot
            .transactions
            .iter()
            .filter(|t| t.deleted_at.is_none())
            .count() as u64,
        budget_count: snapshot
            .budgets
            .iter()
            .filter(|b| b.status != BudgetStatus::Deleted)
            .count() as u64,
        category_count: snapshot
            .categories
            .iter()
            .filter(|c| c.deleted_at.is_none())
            .count() as u64,
        revision: snapshot.revision,
    };
    read_tx.finish()?;
    Ok(summary)
}

pub(crate) fn query_strings(
    conn: &rusqlite::Connection,
    sql: &str,
) -> Result<Vec<String>, DataError> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |row| row.get::<_, Option<String>>(0))?;
    let mut out = Vec::new();
    for row in rows {
        if let Some(s) = row? {
            out.push(s);
        }
    }
    Ok(out)
}
