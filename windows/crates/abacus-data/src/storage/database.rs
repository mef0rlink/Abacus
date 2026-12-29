use std::path::Path;

use abacus_core::{codes, CoreError};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use zeroize::Zeroizing;

use crate::crypto::Dek;
use crate::error::DataError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlCipherKeyMode {
    /// SQLCipher raw 256-bit key (`PRAGMA key = "x'...'"`).
    RawHex,
    /// 64-char lowercase hex ASCII passphrase (matches macOS & Android `hexPassphrase`).
    HexPassphrase,
}

pub struct SqlCipherDatabase {
    conn: Connection,
}

impl SqlCipherDatabase {
    pub fn open(path: &Path, dek: &Dek) -> Result<Self, DataError> {
        Self::open_with_options(path, dek, SqlCipherKeyMode::RawHex, true, false, true)
    }

    /// Opens a SQLCipher database with explicit key format, creation semantics (W07),
    /// read-only flag, and WAL toggle.
    pub fn open_with_options(
        path: &Path,
        dek: &Dek,
        key_mode: SqlCipherKeyMode,
        create: bool,
        read_only: bool,
        enable_wal: bool,
    ) -> Result<Self, DataError> {
        if !create || read_only {
            if !path.exists() {
                return Err(DataError::Core(CoreError::validation(
                    codes::MISSING_DATABASE,
                    format!("database file does not exist: {}", path.display()),
                )));
            }
            let meta = std::fs::metadata(path).map_err(|e| {
                DataError::Core(CoreError::validation(
                    codes::CORRUPT_DATABASE,
                    format!("database file is unreadable: {} ({e})", path.display()),
                ))
            })?;
            if !meta.is_file() || meta.len() == 0 {
                return Err(DataError::Core(CoreError::validation(
                    codes::CORRUPT_DATABASE,
                    format!("database file is empty or invalid: {}", path.display()),
                )));
            }
        }

        let flags = if read_only {
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX
        } else if create {
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
        } else {
            // W07: never silently create a fresh empty database when opening an existing ledger.
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX
        };

        let conn = Connection::open_with_flags(path, flags)?;
        let key_value = match key_mode {
            SqlCipherKeyMode::RawHex => dek.to_sqlcipher_raw_key(),
            SqlCipherKeyMode::HexPassphrase => dek.to_sqlcipher_hex_passphrase(),
        };
        let pragma_key = Zeroizing::new(format!("PRAGMA key = \"{}\";", key_value.as_str()));
        conn.execute_batch(pragma_key.as_str())?;

        let pragmas = if read_only {
            "PRAGMA foreign_keys = ON;\nPRAGMA temp_store = MEMORY;\nPRAGMA busy_timeout = 5000;"
        } else if enable_wal {
            "PRAGMA foreign_keys = ON;\n\
             PRAGMA temp_store = MEMORY;\n\
             PRAGMA journal_mode = WAL;\n\
             PRAGMA busy_timeout = 5000;"
        } else {
            "PRAGMA foreign_keys = ON;\n\
             PRAGMA temp_store = MEMORY;\n\
             PRAGMA journal_mode = DELETE;\n\
             PRAGMA busy_timeout = 5000;"
        };
        conn.execute_batch(pragmas)
            .map_err(|_| DataError::InvalidKeyOrCorrupt)?;

        // Force SQLCipher to read page 1 immediately so wrong keys fail fast.
        conn.query_row("SELECT count(*) FROM sqlite_master;", [], |row| {
            row.get::<_, i64>(0)
        })
        .map_err(|_| DataError::InvalidKeyOrCorrupt)?;

        Ok(Self { conn })
    }

    pub fn cipher_version(&self) -> Result<String, DataError> {
        let version: String = self
            .conn
            .query_row("PRAGMA cipher_version;", [], |row| row.get(0))?;
        if version.trim().is_empty() {
            return Err(DataError::Crypto(
                "PRAGMA cipher_version returned empty".to_owned(),
            ));
        }
        Ok(version)
    }

    pub fn user_version(&self) -> Result<i32, DataError> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version;", [], |row| row.get(0))?)
    }

    pub fn set_user_version(&self, version: i32) -> Result<(), DataError> {
        if version < 0 {
            return Err(DataError::InvalidInput(
                "user_version must be >= 0".to_owned(),
            ));
        }
        self.conn
            .execute_batch(&format!("PRAGMA user_version = {version};"))?;
        Ok(())
    }

    pub fn wal_checkpoint_truncate(&self) -> Result<(), DataError> {
        self.conn
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn connection_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    pub fn begin_immediate(&mut self) -> Result<Transaction<'_>, DataError> {
        Ok(self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?)
    }

    pub fn begin_read(&self) -> Result<ReadTransactionGuard<'_>, DataError> {
        ReadTransactionGuard::begin(&self.conn)
    }

    pub fn export_encrypted(&self, dest_path: &Path, export_dek: &Dek) -> Result<(), DataError> {
        self.export_encrypted_with_mode(dest_path, export_dek, SqlCipherKeyMode::RawHex)
    }

    pub fn export_encrypted_with_mode(
        &self,
        dest_path: &Path,
        export_dek: &Dek,
        key_mode: SqlCipherKeyMode,
    ) -> Result<(), DataError> {
        if dest_path.exists() {
            let len = std::fs::metadata(dest_path).map(|m| m.len()).unwrap_or(1);
            if len > 0 {
                return Err(DataError::InvalidInput(format!(
                    "export destination already exists: {}",
                    dest_path.display()
                )));
            }
        }

        let dest_str = dest_path
            .to_str()
            .ok_or_else(|| DataError::InvalidInput("export path must be valid UTF-8".to_owned()))?;
        let escaped_path = dest_str.replace('\'', "''");
        let current_user_version = self.user_version()?;
        let key_value = match key_mode {
            SqlCipherKeyMode::RawHex => export_dek.to_sqlcipher_raw_key(),
            SqlCipherKeyMode::HexPassphrase => export_dek.to_sqlcipher_hex_passphrase(),
        };
        let attach_sql = Zeroizing::new(format!(
            "ATTACH DATABASE '{escaped_path}' AS export_db KEY \"{}\";",
            key_value.as_str()
        ));

        self.conn.execute_batch(attach_sql.as_str())?;
        let export_result = (|| -> Result<(), DataError> {
            self.conn
                .query_row("SELECT sqlcipher_export('export_db');", [], |_| Ok(()))?;
            self.conn.execute_batch(&format!(
                "PRAGMA export_db.user_version = {current_user_version};"
            ))?;
            Ok(())
        })();
        let detach_result = self.conn.execute_batch("DETACH DATABASE export_db;");

        export_result?;
        detach_result?;
        Ok(())
    }
}

/// Scoped SQLite `DEFERRED` read transaction guaranteeing a single consistent snapshot
/// across multiple SELECT statements under WAL mode (W09).
pub struct ReadTransactionGuard<'a> {
    conn: &'a Connection,
    finished: bool,
}

impl<'a> ReadTransactionGuard<'a> {
    pub fn begin(conn: &'a Connection) -> Result<Self, DataError> {
        conn.execute_batch("BEGIN DEFERRED;")?;
        Ok(Self {
            conn,
            finished: false,
        })
    }

    pub fn connection(&self) -> &Connection {
        self.conn
    }

    pub fn finish(mut self) -> Result<(), DataError> {
        self.finished = true;
        self.conn.execute_batch("COMMIT;")?;
        Ok(())
    }
}

impl Drop for ReadTransactionGuard<'_> {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.conn.execute_batch("ROLLBACK;");
        }
    }
}
