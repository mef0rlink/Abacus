use abacus_core::{codes, CoreError};
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::crypto::hkdf::hkdf_sha256_derive_key;
use crate::error::DataError;

const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const KEY_BYTES: usize = 32;
const CHECKSUM_BYTES: usize = 4;
const PAYLOAD_BYTES: usize = KEY_BYTES + CHECKSUM_BYTES;
const ENCODED_CHARS: usize = 58;
const RECOVERY_DEK_INFO: &[u8] = b"Abacus recovery DEK v1";

/// 256-bit recovery key with 4-byte SHA-256 checksum encoded as 58-char RFC 4648 Base32
/// grouped in 5-char chunks, byte-for-byte compatible with macOS & Android `RecoveryKey`.
pub struct RecoveryKey(Zeroizing<[u8; KEY_BYTES]>);

impl RecoveryKey {
    pub fn generate() -> Self {
        let mut bytes = Zeroizing::new([0u8; KEY_BYTES]);
        OsRng.fill_bytes(bytes.as_mut());
        Self(bytes)
    }

    pub fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; KEY_BYTES] {
        &self.0
    }

    pub fn formatted(&self) -> String {
        let mut input = Zeroizing::new([0u8; PAYLOAD_BYTES]);
        input[..KEY_BYTES].copy_from_slice(self.0.as_slice());
        let checksum = sha256_prefix4(self.0.as_slice());
        input[KEY_BYTES..].copy_from_slice(&checksum);

        let mut chars = String::with_capacity(ENCODED_CHARS);
        let mut acc: u32 = 0;
        let mut bits: u32 = 0;
        for &b in input.iter() {
            acc = (acc << 8) | u32::from(b);
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                let idx = ((acc >> bits) & 0x1F) as usize;
                chars.push(ALPHABET[idx] as char);
            }
        }
        if bits > 0 {
            let idx = ((acc << (5 - bits)) & 0x1F) as usize;
            chars.push(ALPHABET[idx] as char);
        }

        let mut grouped = String::with_capacity(ENCODED_CHARS + 12);
        for (i, ch) in chars.chars().enumerate() {
            if i > 0 && i % 5 == 0 {
                grouped.push('-');
            }
            grouped.push(ch);
        }
        grouped
    }

    pub fn parse(formatted: &str) -> Result<Self, DataError> {
        let mut raw = Zeroizing::new(String::with_capacity(ENCODED_CHARS));
        for ch in formatted.chars() {
            if !ch.is_whitespace() && ch != '-' {
                raw.push(ch.to_ascii_uppercase());
            }
        }
        if raw.len() != ENCODED_CHARS {
            return Err(DataError::Core(CoreError::validation(
                codes::INVALID_RECOVERY_KEY,
                "恢复密钥长度不正确（应为 58 位字符）",
            )));
        }

        let mut decoded = Zeroizing::new([0u8; PAYLOAD_BYTES]);
        let mut out_idx = 0usize;
        let mut acc: u32 = 0;
        let mut bits: u32 = 0;
        for byte in raw.bytes() {
            let val = decode_base32_char(byte).ok_or_else(|| {
                DataError::Core(CoreError::validation(
                    codes::INVALID_RECOVERY_KEY,
                    "恢复密钥包含非法字符",
                ))
            })?;
            acc = (acc << 5) | u32::from(val);
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                if out_idx >= PAYLOAD_BYTES {
                    return Err(DataError::Core(CoreError::validation(
                        codes::INVALID_RECOVERY_KEY,
                        "恢复密钥格式无效",
                    )));
                }
                decoded[out_idx] = ((acc >> bits) & 0xFF) as u8;
                out_idx += 1;
            }
        }
        let trailing_mask = (1u32 << bits) - 1;
        if out_idx != PAYLOAD_BYTES || (acc & trailing_mask) != 0 {
            return Err(DataError::Core(CoreError::validation(
                codes::INVALID_RECOVERY_KEY,
                "恢复密钥校验位无效",
            )));
        }

        let mut key = Zeroizing::new([0u8; KEY_BYTES]);
        key.copy_from_slice(&decoded[..KEY_BYTES]);
        let expected_checksum = sha256_prefix4(key.as_slice());
        let actual_checksum = &decoded[KEY_BYTES..];
        if !ct_eq(&expected_checksum, actual_checksum) {
            return Err(DataError::Core(CoreError::validation(
                codes::INVALID_RECOVERY_KEY,
                "恢复密钥校验失败，请检查输入",
            )));
        }
        Ok(Self(key))
    }

    pub fn wrapping_key(&self, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>, DataError> {
        hkdf_sha256_derive_key(self.0.as_slice(), Some(salt), RECOVERY_DEK_INFO)
    }
}

impl PartialEq for RecoveryKey {
    fn eq(&self, other: &Self) -> bool {
        ct_eq(self.0.as_slice(), other.0.as_slice())
    }
}

impl Eq for RecoveryKey {}

fn sha256_prefix4(data: &[u8]) -> [u8; CHECKSUM_BYTES] {
    let digest = Sha256::digest(data);
    let mut out = [0u8; CHECKSUM_BYTES];
    out.copy_from_slice(&digest[..CHECKSUM_BYTES]);
    out
}

fn decode_base32_char(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'2'..=b'7' => Some(byte - b'2' + 26),
        _ => None,
    }
}

pub(crate) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
