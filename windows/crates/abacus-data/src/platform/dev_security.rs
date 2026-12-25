use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use abacus_core::application::{BiometricAvailability, BiometricOutcome};
use abacus_core::{codes, CoreError};
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use rand::rngs::OsRng;
use rand::RngCore;
use zeroize::Zeroizing;

use crate::error::DataError;
use crate::platform::SecurityPlatformPort;
use crate::storage::generation::write_file_atomic;

const KEY_FILE_NAME: &str = ".dev-seal-key";
const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;

/// Non-Windows local development adapter encrypting DPAPI-equivalent credential blobs with a
/// local 256-bit key so tests never persist plaintext DEKs or backup passwords on disk.
pub struct DevSecurityPlatform {
    cred_dir: PathBuf,
    master_key: Mutex<Option<Zeroizing<[u8; KEY_LEN]>>>,
}

impl DevSecurityPlatform {
    pub fn new(cred_dir: PathBuf) -> Self {
        Self {
            cred_dir,
            master_key: Mutex::new(None),
        }
    }

    fn ensure_key(&self) -> Result<Zeroizing<[u8; KEY_LEN]>, DataError> {
        let mut guard = self
            .master_key
            .lock()
            .map_err(|_| DataError::Crypto("dev security lock poisoned".to_owned()))?;
        if let Some(ref k) = *guard {
            return Ok(Zeroizing::new(**k));
        }
        fs::create_dir_all(&self.cred_dir)?;
        let key_path = self.cred_dir.join(KEY_FILE_NAME);
        let key = if key_path.exists() {
            let raw = fs::read(&key_path)?;
            let arr: [u8; KEY_LEN] = raw
                .as_slice()
                .try_into()
                .map_err(|_| DataError::Crypto("dev seal key file corrupted".to_owned()))?;
            Zeroizing::new(arr)
        } else {
            let mut arr = Zeroizing::new([0u8; KEY_LEN]);
            OsRng.fill_bytes(arr.as_mut());
            write_file_atomic(&key_path, arr.as_slice())?;
            arr
        };
        *guard = Some(Zeroizing::new(*key));
        Ok(key)
    }

    fn cred_path(&self, id: &str) -> Result<PathBuf, DataError> {
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "invalid credential identifier",
            )));
        }
        Ok(self.cred_dir.join(format!("{id}.sealed")))
    }
}

impl SecurityPlatformPort for DevSecurityPlatform {
    fn biometric_availability(&self) -> BiometricAvailability {
        BiometricAvailability::Unavailable
    }

    fn verify_user_consent(&self, _message: &str) -> BiometricOutcome {
        BiometricOutcome::Unavailable
    }

    fn protect_secret(&self, plaintext: &[u8], purpose: &str) -> Result<Vec<u8>, DataError> {
        let key = self.ensure_key()?;
        let cipher = Aes256Gcm::new_from_slice(key.as_slice())
            .map_err(|_| DataError::Crypto("dev seal cipher init failed".to_owned()))?;
        let mut nonce_bytes = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce_bytes);
        let aad = format!("abacus-dev-dpapi-v1:{purpose}");
        let ct = cipher
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: plaintext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| DataError::Crypto("dev seal encrypt failed".to_owned()))?;
        let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    fn unprotect_secret(
        &self,
        ciphertext: &[u8],
        purpose: &str,
    ) -> Result<Zeroizing<Vec<u8>>, DataError> {
        if ciphertext.len() <= NONCE_LEN {
            return Err(DataError::InvalidKeyOrCorrupt);
        }
        let key = self.ensure_key()?;
        let cipher = Aes256Gcm::new_from_slice(key.as_slice())
            .map_err(|_| DataError::Crypto("dev seal cipher init failed".to_owned()))?;
        let (nonce_bytes, ct) = ciphertext.split_at(NONCE_LEN);
        let aad = format!("abacus-dev-dpapi-v1:{purpose}");
        let plain = cipher
            .decrypt(
                Nonce::from_slice(nonce_bytes),
                Payload {
                    msg: ct,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| DataError::InvalidKeyOrCorrupt)?;
        Ok(Zeroizing::new(plain))
    }

    fn store_credential_blob(&self, id: &str, blob: &[u8]) -> Result<(), DataError> {
        fs::create_dir_all(&self.cred_dir)?;
        let path = self.cred_path(id)?;
        write_file_atomic(&path, blob)
    }

    fn load_credential_blob(&self, id: &str) -> Result<Option<Vec<u8>>, DataError> {
        let path = self.cred_path(id)?;
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(fs::read(path)?))
    }

    fn delete_credential_blob(&self, id: &str) -> Result<(), DataError> {
        let path = self.cred_path(id)?;
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

/// Deterministic mock platform port for unit/integration testing of Windows Hello & DPAPI flows.
pub struct MockSecurityPlatform {
    availability: Mutex<BiometricAvailability>,
    outcomes: Mutex<VecDeque<BiometricOutcome>>,
    blobs: Mutex<HashMap<String, Vec<u8>>>,
    consent_calls: AtomicUsize,
    unprotect_calls: AtomicUsize,
}

impl MockSecurityPlatform {
    pub fn new(availability: BiometricAvailability) -> Self {
        Self {
            availability: Mutex::new(availability),
            outcomes: Mutex::new(VecDeque::new()),
            blobs: Mutex::new(HashMap::new()),
            consent_calls: AtomicUsize::new(0),
            unprotect_calls: AtomicUsize::new(0),
        }
    }

    pub fn set_availability(&self, availability: BiometricAvailability) {
        if let Ok(mut g) = self.availability.lock() {
            *g = availability;
        }
    }

    pub fn push_outcomes(&self, items: impl IntoIterator<Item = BiometricOutcome>) {
        if let Ok(mut g) = self.outcomes.lock() {
            g.extend(items);
        }
    }

    pub fn consent_call_count(&self) -> usize {
        self.consent_calls.load(Ordering::Relaxed)
    }

    pub fn unprotect_call_count(&self) -> usize {
        self.unprotect_calls.load(Ordering::Relaxed)
    }
}

impl SecurityPlatformPort for MockSecurityPlatform {
    fn biometric_availability(&self) -> BiometricAvailability {
        self.availability
            .lock()
            .map(|g| *g)
            .unwrap_or(BiometricAvailability::Unavailable)
    }

    fn verify_user_consent(&self, _message: &str) -> BiometricOutcome {
        self.consent_calls.fetch_add(1, Ordering::Relaxed);
        self.outcomes
            .lock()
            .ok()
            .and_then(|mut q| q.pop_front())
            .unwrap_or(BiometricOutcome::Verified)
    }

    fn protect_secret(&self, plaintext: &[u8], purpose: &str) -> Result<Vec<u8>, DataError> {
        let mut out = Vec::with_capacity(purpose.len() + 1 + plaintext.len());
        out.extend_from_slice(purpose.as_bytes());
        out.push(0xFF);
        out.extend_from_slice(&plaintext.iter().map(|b| b ^ 0xA5).collect::<Vec<u8>>());
        Ok(out)
    }

    fn unprotect_secret(
        &self,
        ciphertext: &[u8],
        purpose: &str,
    ) -> Result<Zeroizing<Vec<u8>>, DataError> {
        self.unprotect_calls.fetch_add(1, Ordering::Relaxed);
        let prefix = purpose.as_bytes();
        if ciphertext.len() < prefix.len() + 1
            || &ciphertext[..prefix.len()] != prefix
            || ciphertext[prefix.len()] != 0xFF
        {
            return Err(DataError::InvalidKeyOrCorrupt);
        }
        let plain = ciphertext[prefix.len() + 1..]
            .iter()
            .map(|b| b ^ 0xA5)
            .collect::<Vec<u8>>();
        Ok(Zeroizing::new(plain))
    }

    fn store_credential_blob(&self, id: &str, blob: &[u8]) -> Result<(), DataError> {
        self.blobs
            .lock()
            .map_err(|_| DataError::Crypto("mock lock poisoned".to_owned()))?
            .insert(id.to_owned(), blob.to_vec());
        Ok(())
    }

    fn load_credential_blob(&self, id: &str) -> Result<Option<Vec<u8>>, DataError> {
        Ok(self
            .blobs
            .lock()
            .map_err(|_| DataError::Crypto("mock lock poisoned".to_owned()))?
            .get(id)
            .cloned())
    }

    fn delete_credential_blob(&self, id: &str) -> Result<(), DataError> {
        self.blobs
            .lock()
            .map_err(|_| DataError::Crypto("mock lock poisoned".to_owned()))?
            .remove(id);
        Ok(())
    }
}
