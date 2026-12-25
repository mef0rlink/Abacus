pub mod base64;
pub mod envelope;
pub mod hex;
pub mod hkdf;
pub mod recovery_key;

use rand::rngs::OsRng;
use rand::RngCore;

pub use envelope::{
    calibrate_pbkdf2_iterations, Dek, KeyEnvelope, SecurityEnvelope, WireAesGcmWrappedKey,
    WireKeyEnvelope, WirePbkdf2Parameters, MINIMUM_PASSWORD_LENGTH, PBKDF2_MAX_ITERATIONS,
    PBKDF2_MIN_ITERATIONS, PBKDF2_TARGET_MS, SECURITY_ENVELOPE_FORMAT_VERSION,
};
pub use hkdf::{hkdf_sha256_derive_key, hkdf_sha256_expand, hkdf_sha256_extract};
pub use recovery_key::RecoveryKey;

/// Generate a cryptographically random opaque identifier using `OsRng`.
pub fn generate_id(prefix: &str) -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    format!("{prefix}-{}", hex::encode_lower(&bytes))
}

/// Generate a standard lowercase RFC 4122 UUID v4 string using `OsRng`.
pub fn generate_uuid_v4() -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    let h = hex::encode_lower(&bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}
