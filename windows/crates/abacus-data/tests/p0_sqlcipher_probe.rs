use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use abacus_data::{
    calibrate_pbkdf2_iterations, Dek, KeyEnvelope, SqlCipherDatabase, PBKDF2_MAX_ITERATIONS,
    PBKDF2_MIN_ITERATIONS,
};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("abacus-p0-{label}-{}-{id}", std::process::id()));
        if path.exists() {
            let _ = fs::remove_dir_all(&path);
        }
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn utf16le_bytes(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 2);
    for unit in s.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

fn assert_no_plaintext_in_dir(dir: &Path, markers: &[&str]) {
    let mut scanned_files = 0usize;
    for entry in fs::read_dir(dir).expect("read temp dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let bytes = fs::read(&path).expect("read file bytes");
        scanned_files += 1;
        for marker in markers {
            assert!(
                !contains_subslice(&bytes, marker.as_bytes()),
                "UTF-8 marker '{}' leaked in {}",
                marker,
                path.display()
            );
            let utf16 = utf16le_bytes(marker);
            assert!(
                !contains_subslice(&bytes, &utf16),
                "UTF-16LE marker '{}' leaked in {}",
                marker,
                path.display()
            );
        }
    }
    assert!(scanned_files > 0, "expected at least one file to scan");
}

#[test]
fn test_cipher_version_non_empty() {
    let dir = TempDir::new("cipher-ver");
    let db_path = dir.path().join("probe.db");
    let dek = Dek::generate();
    let db = SqlCipherDatabase::open(&db_path, &dek).expect("open encrypted db");
    let version = db.cipher_version().expect("query cipher_version");
    println!("SQLCipher cipher_version = {version}");
    assert!(!version.trim().is_empty());
}

#[test]
fn test_wrong_key_rejected() {
    let dir = TempDir::new("wrong-key");
    let db_path = dir.path().join("probe.db");
    let dek_a = Dek::generate();
    let dek_b = Dek::generate();

    {
        let db = SqlCipherDatabase::open(&db_path, &dek_a).expect("create db with dek_a");
        db.connection()
            .execute_batch(
                "CREATE TABLE probe (id INTEGER PRIMARY KEY, note TEXT NOT NULL);\n\
                 INSERT INTO probe (note) VALUES ('secret-value');",
            )
            .expect("write probe row");
    }

    let err = match SqlCipherDatabase::open(&db_path, &dek_b) {
        Ok(_) => panic!("opening with wrong key must fail"),
        Err(e) => e,
    };
    assert!(
        matches!(err, abacus_data::DataError::InvalidKeyOrCorrupt),
        "expected InvalidKeyOrCorrupt, got {err}"
    );
}

#[test]
fn test_plaintext_scan_zero_hits() {
    let dir = TempDir::new("plaintext-scan");
    let db_path = dir.path().join("probe.db");
    let dek = Dek::generate();
    let markers = ["ABACUS_P0_SECRET_MARKER_8F3A9C", "机密账目测试备注_9921"];

    let db = SqlCipherDatabase::open(&db_path, &dek).expect("open encrypted db");
    db.connection()
        .execute(
            "CREATE TABLE probe (id INTEGER PRIMARY KEY, note TEXT NOT NULL)",
            [],
        )
        .expect("create probe table");
    db.connection()
        .execute("INSERT INTO probe (note) VALUES (?1)", [markers[0]])
        .expect("insert marker 0");
    db.connection()
        .execute("INSERT INTO probe (note) VALUES (?1)", [markers[1]])
        .expect("insert marker 1");

    // Scan while connection is still open (WAL / SHM active)
    assert_no_plaintext_in_dir(dir.path(), &markers);

    drop(db);
    // Scan again after closing
    assert_no_plaintext_in_dir(dir.path(), &markers);
}

#[test]
fn test_key_envelope_and_pbkdf2_calibration() {
    let iterations = calibrate_pbkdf2_iterations();
    println!("PBKDF2 calibrated iterations (~300ms target) = {iterations}");
    assert!(
        (PBKDF2_MIN_ITERATIONS..=PBKDF2_MAX_ITERATIONS).contains(&iterations),
        "calibrated iterations out of range: {iterations}"
    );

    let dek = Dek::generate();
    let envelope = KeyEnvelope::seal_with_password(&dek, "correct-horse-battery", iterations)
        .expect("seal dek");
    let json = envelope.to_json().expect("serialize envelope");
    let parsed = KeyEnvelope::from_json(&json).expect("deserialize envelope");

    let wrong = parsed.unseal_with_password("wrong-password");
    assert!(matches!(
        wrong,
        Err(abacus_data::DataError::InvalidKeyOrCorrupt)
    ));

    let restored = parsed
        .unseal_with_password("correct-horse-battery")
        .expect("unseal dek with correct password");
    assert_eq!(restored.as_bytes(), dek.as_bytes());
}

#[test]
fn test_sqlcipher_export_roundtrip() {
    let src_dir = TempDir::new("export-src");
    let dst_dir = TempDir::new("export-dst");
    let src_path = src_dir.path().join("source.db");
    let dst_path = dst_dir.path().join("exported.db");

    let src_dek = Dek::generate();
    let backup_dek = Dek::generate();
    let backup_password = "backup-passphrase-p0";
    let marker = "ABACUS_EXPORT_ROUNDTRIP_TOKEN_7741";

    let backup_envelope =
        KeyEnvelope::seal_with_password(&backup_dek, backup_password, PBKDF2_MIN_ITERATIONS)
            .expect("seal backup dek");

    {
        let db = SqlCipherDatabase::open(&src_path, &src_dek).expect("open source db");
        db.set_user_version(5).expect("set user_version");
        db.connection()
            .execute_batch("CREATE TABLE probe (id INTEGER PRIMARY KEY, note TEXT NOT NULL);")
            .expect("create probe table");
        db.connection()
            .execute("INSERT INTO probe (note) VALUES (?1)", [marker])
            .expect("insert marker");
        db.export_encrypted(&dst_path, &backup_dek)
            .expect("export encrypted db");
    }

    // Wrong key (source DEK) must be rejected on exported db
    assert!(matches!(
        SqlCipherDatabase::open(&dst_path, &src_dek),
        Err(abacus_data::DataError::InvalidKeyOrCorrupt)
    ));

    // Wrong backup password must be rejected
    assert!(matches!(
        backup_envelope.unseal_with_password("wrong-backup-pass"),
        Err(abacus_data::DataError::InvalidKeyOrCorrupt)
    ));

    // Correct backup password restores and validates user_version and content
    let unwrapped_dek = backup_envelope
        .unseal_with_password(backup_password)
        .expect("unseal backup dek");
    {
        let restored = SqlCipherDatabase::open(&dst_path, &unwrapped_dek)
            .expect("open exported db with unwrapped backup dek");
        assert_eq!(restored.user_version().expect("read user_version"), 5);
        let note: String = restored
            .connection()
            .query_row("SELECT note FROM probe WHERE id = 1", [], |r| r.get(0))
            .expect("read probe row");
        assert_eq!(note, marker);
    }

    assert_no_plaintext_in_dir(dst_dir.path(), &[marker]);
}
