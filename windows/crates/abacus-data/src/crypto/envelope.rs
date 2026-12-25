use std::time::Instant;

use abacus_core::{codes, CoreError};
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use pbkdf2::pbkdf2_hmac;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::crypto::{base64, hex, RecoveryKey};
use crate::error::DataError;

pub const ENVELOPE_FORMAT_VERSION: u32 = 1;
pub const SECURITY_ENVELOPE_FORMAT_VERSION: u32 = 2;
pub const MINIMUM_PASSWORD_LENGTH: usize = 8;
pub const KDF_PBKDF2_HMAC_SHA256: &str = "pbkdf2-hmac-sha256";
pub const WIRE_KDF_PBKDF2_HMAC_SHA256: &str = "PBKDF2-HMAC-SHA256";
pub const PBKDF2_MIN_ITERATIONS: u32 = 100_000;
pub const PBKDF2_MAX_ITERATIONS: u32 = 2_000_000;
pub const PBKDF2_TARGET_MS: u128 = 300;
const ENVELOPE_AAD: &[u8] = b"abacus-envelope-v1";
const RECOVERY_ENVELOPE_AAD: &[u8] = b"Abacus recovery envelope v1";
const SALT_LEN: usize = 16;
const RECOVERY_SALT_LEN: usize = 32;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const KEY_LEN: usize = 32;

pub struct Dek(Zeroizing<[u8; KEY_LEN]>);

impl Dek {
    pub fn generate() -> Self {
        let mut bytes = Zeroizing::new([0u8; KEY_LEN]);
        OsRng.fill_bytes(bytes.as_mut());
        Self(bytes)
    }

    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }

    pub fn to_sqlcipher_raw_key(&self) -> Zeroizing<String> {
        let mut key = Zeroizing::new(String::with_capacity(3 + KEY_LEN * 2));
        key.push_str("x'");
        hex::encode_lower_into(self.as_bytes(), &mut key);
        key.push('\'');
        key
    }

    /// 64-char lowercase hex ASCII passphrase matching macOS & Android `hexPassphrase`.
    pub fn to_sqlcipher_hex_passphrase(&self) -> Zeroizing<String> {
        let mut key = Zeroizing::new(String::with_capacity(KEY_LEN * 2));
        hex::encode_lower_into(self.as_bytes(), &mut key);
        key
    }
}

pub fn calibrate_pbkdf2_iterations() -> u32 {
    const SAMPLE_ITERATIONS: u32 = 10_000;
    let sample_password = b"abacus-calibration-sample";
    let sample_salt = [0x5au8; SALT_LEN];
    let mut out = Zeroizing::new([0u8; KEY_LEN]);

    let start = Instant::now();
    pbkdf2_hmac::<Sha256>(
        sample_password,
        &sample_salt,
        SAMPLE_ITERATIONS,
        out.as_mut(),
    );
    let elapsed_us = start.elapsed().as_micros().max(1);

    let target_us = PBKDF2_TARGET_MS.saturating_mul(1_000);
    let estimated = u128::from(SAMPLE_ITERATIONS)
        .saturating_mul(target_us)
        .saturating_div(elapsed_us);
    estimated.clamp(
        u128::from(PBKDF2_MIN_ITERATIONS),
        u128::from(PBKDF2_MAX_ITERATIONS),
    ) as u32
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyEnvelope {
    pub format_version: u32,
    pub kdf: String,
    pub iterations: u32,
    pub salt_hex: String,
    pub nonce_hex: String,
    pub wrapped_dek_hex: String,
}

impl KeyEnvelope {
    pub fn to_json(&self) -> Result<String, DataError> {
        serde_json::to_string(self)
            .map_err(|e| DataError::InvalidEnvelope(format!("serialize envelope failed: {e}")))
    }

    pub fn from_json(json: &str) -> Result<Self, DataError> {
        serde_json::from_str(json)
            .map_err(|e| DataError::InvalidEnvelope(format!("parse envelope failed: {e}")))
    }

    pub fn seal_with_password(
        dek: &Dek,
        password: &str,
        iterations: u32,
    ) -> Result<Self, DataError> {
        if password.is_empty() {
            return Err(DataError::InvalidInput(
                "password must not be empty".to_owned(),
            ));
        }
        validate_iterations(iterations)?;

        let mut salt = [0u8; SALT_LEN];
        OsRng.fill_bytes(&mut salt);
        let mut nonce_bytes = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce_bytes);

        let kek = derive_kek(password, &salt, iterations);
        let cipher = Aes256Gcm::new_from_slice(kek.as_slice())
            .map_err(|_| DataError::Crypto("failed to initialize AES-256-GCM".to_owned()))?;
        let nonce = Nonce::from_slice(&nonce_bytes);
        let wrapped = cipher
            .encrypt(
                nonce,
                Payload {
                    msg: dek.as_bytes().as_slice(),
                    aad: ENVELOPE_AAD,
                },
            )
            .map_err(|_| DataError::Crypto("failed to wrap DEK".to_owned()))?;

        Ok(Self {
            format_version: ENVELOPE_FORMAT_VERSION,
            kdf: KDF_PBKDF2_HMAC_SHA256.to_owned(),
            iterations,
            salt_hex: hex::encode_lower(&salt),
            nonce_hex: hex::encode_lower(&nonce_bytes),
            wrapped_dek_hex: hex::encode_lower(&wrapped),
        })
    }

    pub fn unseal_with_password(&self, password: &str) -> Result<Dek, DataError> {
        if self.format_version != ENVELOPE_FORMAT_VERSION {
            return Err(DataError::InvalidEnvelope(format!(
                "unsupported format_version: {}",
                self.format_version
            )));
        }
        if self.kdf != KDF_PBKDF2_HMAC_SHA256 {
            return Err(DataError::InvalidEnvelope(format!(
                "unsupported kdf: {}",
                self.kdf
            )));
        }
        validate_iterations(self.iterations)?;

        let salt = hex::decode(&self.salt_hex)?;
        if salt.len() != SALT_LEN {
            return Err(DataError::InvalidEnvelope(format!(
                "salt must be {SALT_LEN} bytes"
            )));
        }
        let nonce_bytes = hex::decode(&self.nonce_hex)?;
        if nonce_bytes.len() != NONCE_LEN {
            return Err(DataError::InvalidEnvelope(format!(
                "nonce must be {NONCE_LEN} bytes"
            )));
        }
        let wrapped = hex::decode(&self.wrapped_dek_hex)?;

        let kek = derive_kek(password, &salt, self.iterations);
        let cipher = Aes256Gcm::new_from_slice(kek.as_slice())
            .map_err(|_| DataError::Crypto("failed to initialize AES-256-GCM".to_owned()))?;
        let nonce = Nonce::from_slice(&nonce_bytes);
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(
                    nonce,
                    Payload {
                        msg: &wrapped,
                        aad: ENVELOPE_AAD,
                    },
                )
                .map_err(|_| DataError::InvalidKeyOrCorrupt)?,
        );
        let dek_bytes: [u8; KEY_LEN] = plaintext
            .as_slice()
            .try_into()
            .map_err(|_| DataError::InvalidEnvelope("unwrapped DEK must be 32 bytes".to_owned()))?;
        Ok(Dek::from_bytes(dek_bytes))
    }
}

fn validate_iterations(iterations: u32) -> Result<(), DataError> {
    if !(PBKDF2_MIN_ITERATIONS..=PBKDF2_MAX_ITERATIONS).contains(&iterations) {
        return Err(DataError::InvalidEnvelope(format!(
            "iterations {iterations} out of range [{PBKDF2_MIN_ITERATIONS}, {PBKDF2_MAX_ITERATIONS}]"
        )));
    }
    Ok(())
}

fn derive_kek(password: &str, salt: &[u8], iterations: u32) -> Zeroizing<[u8; KEY_LEN]> {
    let mut kek = Zeroizing::new([0u8; KEY_LEN]);
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, iterations, kek.as_mut());
    kek
}

/// Cross-platform v1 password key envelope matching macOS & Android `KeyEnvelope` JSON
/// (AES-256-GCM without AAD, base64 fields).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WirePbkdf2Parameters {
    pub algorithm: String,
    pub iterations: u32,
    pub salt: String,
    pub key_length: u32,
}

impl WirePbkdf2Parameters {
    pub fn validate(&self) -> Result<(), DataError> {
        if self.algorithm != WIRE_KDF_PBKDF2_HMAC_SHA256 {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                format!("unsupported wire KDF algorithm '{}'", self.algorithm),
            )));
        }
        validate_iterations(self.iterations)?;
        let salt_bytes = base64::decode(&self.salt)?;
        if salt_bytes.len() < SALT_LEN {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "wire envelope salt too short",
            )));
        }
        if usize::try_from(self.key_length).ok() != Some(KEY_LEN) {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "wire envelope keyLength must be 32",
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireAesGcmWrappedKey {
    pub nonce: String,
    pub ciphertext: String,
    pub tag: String,
}

impl WireAesGcmWrappedKey {
    pub fn validate(&self) -> Result<(), DataError> {
        if base64::decode(&self.nonce)?.len() != NONCE_LEN {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "wire envelope nonce must be 12 bytes",
            )));
        }
        if base64::decode(&self.ciphertext)?.len() != KEY_LEN {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "wire envelope ciphertext must be 32 bytes",
            )));
        }
        if base64::decode(&self.tag)?.len() != TAG_LEN {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "wire envelope tag must be 16 bytes",
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireKeyEnvelope {
    #[serde(rename = "formatVersion")]
    pub format_version: u32,
    pub kdf: WirePbkdf2Parameters,
    #[serde(rename = "wrappedDEK")]
    pub wrapped_dek: WireAesGcmWrappedKey,
    #[serde(rename = "createdAtEpochSeconds")]
    pub created_at_epoch_seconds: i64,
}

impl WireKeyEnvelope {
    pub fn validate(&self) -> Result<(), DataError> {
        if self.format_version != ENVELOPE_FORMAT_VERSION {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                format!(
                    "unsupported wire envelope formatVersion {}",
                    self.format_version
                ),
            )));
        }
        self.kdf.validate()?;
        self.wrapped_dek.validate()?;
        Ok(())
    }

    pub fn seal_with_password(
        dek: &Dek,
        password: &str,
        iterations: u32,
        created_at_epoch_seconds: i64,
    ) -> Result<Self, DataError> {
        if password.is_empty() {
            return Err(DataError::Core(CoreError::validation(
                codes::PASSWORD_TOO_SHORT,
                "password must not be empty",
            )));
        }
        validate_iterations(iterations)?;
        let mut salt = [0u8; SALT_LEN];
        OsRng.fill_bytes(&mut salt);
        let mut nonce_bytes = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce_bytes);

        let kek = derive_kek(password, &salt, iterations);
        let cipher = Aes256Gcm::new_from_slice(kek.as_slice())
            .map_err(|_| DataError::Crypto("failed to initialize AES-256-GCM".to_owned()))?;
        let nonce = Nonce::from_slice(&nonce_bytes);
        let sealed = cipher
            .encrypt(nonce, dek.as_bytes().as_slice())
            .map_err(|_| DataError::Crypto("failed to wrap wire DEK".to_owned()))?;
        if sealed.len() != KEY_LEN + TAG_LEN {
            return Err(DataError::Crypto(
                "unexpected AES-GCM output length".to_owned(),
            ));
        }
        let (ct, tag) = sealed.split_at(KEY_LEN);

        let env = Self {
            format_version: ENVELOPE_FORMAT_VERSION,
            kdf: WirePbkdf2Parameters {
                algorithm: WIRE_KDF_PBKDF2_HMAC_SHA256.to_owned(),
                iterations,
                salt: base64::encode(&salt),
                key_length: KEY_LEN as u32,
            },
            wrapped_dek: WireAesGcmWrappedKey {
                nonce: base64::encode(&nonce_bytes),
                ciphertext: base64::encode(ct),
                tag: base64::encode(tag),
            },
            created_at_epoch_seconds,
        };
        env.validate()?;
        Ok(env)
    }

    pub fn unseal_with_password(&self, password: &str) -> Result<Dek, DataError> {
        self.validate()?;
        if password.is_empty() {
            return Err(DataError::Core(CoreError::validation(
                codes::INVALID_CREDENTIALS,
                "password must not be empty",
            )));
        }
        let salt = base64::decode(&self.kdf.salt)?;
        let nonce_bytes = base64::decode(&self.wrapped_dek.nonce)?;
        let ct = base64::decode(&self.wrapped_dek.ciphertext)?;
        let tag = base64::decode(&self.wrapped_dek.tag)?;
        let mut combined = Zeroizing::new(Vec::with_capacity(ct.len() + tag.len()));
        combined.extend_from_slice(&ct);
        combined.extend_from_slice(&tag);

        let kek = derive_kek(password, &salt, self.kdf.iterations);
        let cipher = Aes256Gcm::new_from_slice(kek.as_slice())
            .map_err(|_| DataError::Crypto("failed to initialize AES-256-GCM".to_owned()))?;
        let nonce = Nonce::from_slice(&nonce_bytes);
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(nonce, combined.as_slice())
                .map_err(|_| DataError::InvalidKeyOrCorrupt)?,
        );
        let dek_bytes: [u8; KEY_LEN] = plaintext.as_slice().try_into().map_err(|_| {
            DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "unwrapped wire DEK must be 32 bytes",
            ))
        })?;
        Ok(Dek::from_bytes(dek_bytes))
    }
}

/// Multi-path security envelope (format v2) protecting a generation's DEK via:
/// 1. Application password (`WireKeyEnvelope`)
/// 2. 256-bit Base32 recovery key (`HKDF-SHA256` + AES-256-GCM with AAD)
/// 3. Optional Windows Hello + DPAPI credential identifier
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityEnvelope {
    #[serde(rename = "formatVersion")]
    pub format_version: u32,
    #[serde(rename = "generationID")]
    pub generation_id: String,
    pub password: WireKeyEnvelope,
    #[serde(rename = "recoverySalt")]
    pub recovery_salt: String,
    #[serde(rename = "recoveryWrappedDEK")]
    pub recovery_wrapped_dek: String,
    #[serde(
        rename = "windowsHelloCredentialId",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub windows_hello_credential_id: Option<String>,
}

impl SecurityEnvelope {
    pub fn create(
        dek: &Dek,
        password: &str,
        recovery: &RecoveryKey,
        generation_id: &str,
        iterations: u32,
        now_unix: i64,
        windows_hello_credential_id: Option<String>,
    ) -> Result<Self, DataError> {
        if password.chars().count() < MINIMUM_PASSWORD_LENGTH {
            return Err(DataError::Core(CoreError::validation(
                codes::PASSWORD_TOO_SHORT,
                format!("主密码长度至少需要 {MINIMUM_PASSWORD_LENGTH} 个字符"),
            )));
        }
        let password_env =
            WireKeyEnvelope::seal_with_password(dek, password, iterations, now_unix)?;
        let (recovery_salt, recovery_wrapped_dek) = seal_recovery_slot(dek, recovery)?;
        let env = Self {
            format_version: SECURITY_ENVELOPE_FORMAT_VERSION,
            generation_id: generation_id.to_owned(),
            password: password_env,
            recovery_salt,
            recovery_wrapped_dek,
            windows_hello_credential_id,
        };
        env.validate()?;
        Ok(env)
    }

    pub fn validate(&self) -> Result<(), DataError> {
        if self.format_version != SECURITY_ENVELOPE_FORMAT_VERSION {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                format!(
                    "unsupported security envelope formatVersion {}",
                    self.format_version
                ),
            )));
        }
        if !is_valid_uuid_format(&self.generation_id) {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "invalid generationID UUID format",
            )));
        }
        self.password.validate()?;
        let salt = base64::decode(&self.recovery_salt)?;
        let wrapped = base64::decode(&self.recovery_wrapped_dek)?;
        if salt.len() != RECOVERY_SALT_LEN || wrapped.len() != NONCE_LEN + KEY_LEN + TAG_LEN {
            return Err(DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "invalid recovery envelope slot length",
            )));
        }
        Ok(())
    }

    pub fn unwrap_with_password(&self, password: &str) -> Result<Dek, DataError> {
        self.validate()?;
        self.password.unseal_with_password(password).map_err(|_| {
            DataError::Core(CoreError::validation(
                codes::INVALID_CREDENTIALS,
                "主密码不正确",
            ))
        })
    }

    pub fn unwrap_with_recovery(&self, recovery: &RecoveryKey) -> Result<Dek, DataError> {
        self.validate()?;
        let salt = base64::decode(&self.recovery_salt)?;
        let combined = base64::decode(&self.recovery_wrapped_dek)?;
        let (nonce_bytes, ct_and_tag) = combined.split_at(NONCE_LEN);
        let kek = recovery.wrapping_key(&salt)?;
        let cipher = Aes256Gcm::new_from_slice(kek.as_slice())
            .map_err(|_| DataError::Crypto("failed to initialize AES-256-GCM".to_owned()))?;
        let nonce = Nonce::from_slice(nonce_bytes);
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(
                    nonce,
                    Payload {
                        msg: ct_and_tag,
                        aad: RECOVERY_ENVELOPE_AAD,
                    },
                )
                .map_err(|_| {
                    DataError::Core(CoreError::validation(
                        codes::INVALID_RECOVERY_KEY,
                        "恢复密钥与当前账本不匹配",
                    ))
                })?,
        );
        let dek_bytes: [u8; KEY_LEN] = plaintext.as_slice().try_into().map_err(|_| {
            DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                "unwrapped recovery DEK must be 32 bytes",
            ))
        })?;
        Ok(Dek::from_bytes(dek_bytes))
    }

    pub fn rekey_password(
        &self,
        dek: &Dek,
        new_password: &str,
        iterations: u32,
        now_unix: i64,
    ) -> Result<Self, DataError> {
        if new_password.chars().count() < MINIMUM_PASSWORD_LENGTH {
            return Err(DataError::Core(CoreError::validation(
                codes::PASSWORD_TOO_SHORT,
                format!("主密码长度至少需要 {MINIMUM_PASSWORD_LENGTH} 个字符"),
            )));
        }
        let mut next = self.clone();
        next.password =
            WireKeyEnvelope::seal_with_password(dek, new_password, iterations, now_unix)?;
        next.validate()?;
        Ok(next)
    }

    pub fn rotate_recovery(
        &self,
        dek: &Dek,
        new_recovery: &RecoveryKey,
    ) -> Result<Self, DataError> {
        let (recovery_salt, recovery_wrapped_dek) = seal_recovery_slot(dek, new_recovery)?;
        let mut next = self.clone();
        next.recovery_salt = recovery_salt;
        next.recovery_wrapped_dek = recovery_wrapped_dek;
        next.validate()?;
        Ok(next)
    }

    pub fn reassigned(&self, new_generation_id: &str) -> Result<Self, DataError> {
        let mut next = self.clone();
        next.generation_id = new_generation_id.to_owned();
        next.validate()?;
        Ok(next)
    }

    pub fn to_json_pretty(&self) -> Result<String, DataError> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|e| {
            DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                format!("serialize security envelope failed: {e}"),
            ))
        })
    }

    pub fn from_json(json: &str) -> Result<Self, DataError> {
        let env: Self = serde_json::from_str(json).map_err(|e| {
            DataError::Core(CoreError::validation(
                codes::UNSUPPORTED_ENVELOPE,
                format!("parse security envelope failed: {e}"),
            ))
        })?;
        env.validate()?;
        Ok(env)
    }
}

fn seal_recovery_slot(dek: &Dek, recovery: &RecoveryKey) -> Result<(String, String), DataError> {
    let mut salt = [0u8; RECOVERY_SALT_LEN];
    OsRng.fill_bytes(&mut salt);
    let mut nonce_bytes = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce_bytes);
    let kek = recovery.wrapping_key(&salt)?;
    let cipher = Aes256Gcm::new_from_slice(kek.as_slice())
        .map_err(|_| DataError::Crypto("failed to initialize AES-256-GCM".to_owned()))?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let sealed = cipher
        .encrypt(
            nonce,
            Payload {
                msg: dek.as_bytes().as_slice(),
                aad: RECOVERY_ENVELOPE_AAD,
            },
        )
        .map_err(|_| DataError::Crypto("failed to wrap DEK with recovery key".to_owned()))?;
    let mut combined = Vec::with_capacity(NONCE_LEN + sealed.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&sealed);
    Ok((base64::encode(&salt), base64::encode(&combined)))
}

fn is_valid_uuid_format(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (i, &ch) in b.iter().enumerate() {
        match i {
            8 | 13 | 18 | 23 => {
                if ch != b'-' {
                    return false;
                }
            }
            _ => {
                if !ch.is_ascii_hexdigit() {
                    return false;
                }
            }
        }
    }
    true
}
