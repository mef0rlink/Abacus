use hmac::{Hmac, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::error::DataError;

type HmacSha256 = Hmac<Sha256>;
const HASH_LEN: usize = 32;

pub fn hkdf_sha256_extract(
    salt: Option<&[u8]>,
    ikm: &[u8],
) -> Result<Zeroizing<[u8; HASH_LEN]>, DataError> {
    let default_salt = [0u8; HASH_LEN];
    let actual_salt = match salt {
        Some(s) if !s.is_empty() => s,
        _ => &default_salt,
    };
    let mut mac = HmacSha256::new_from_slice(actual_salt)
        .map_err(|_| DataError::Crypto("HKDF extract init failed".to_owned()))?;
    mac.update(ikm);
    let result = mac.finalize().into_bytes();
    let mut prk = Zeroizing::new([0u8; HASH_LEN]);
    prk.copy_from_slice(&result);
    Ok(prk)
}

pub fn hkdf_sha256_expand(
    prk: &[u8; HASH_LEN],
    info: &[u8],
    out: &mut [u8],
) -> Result<(), DataError> {
    if out.is_empty() || out.len() > 255 * HASH_LEN {
        return Err(DataError::InvalidInput(format!(
            "HKDF output length {} out of range 1..={}",
            out.len(),
            255 * HASH_LEN
        )));
    }
    let mut t = Zeroizing::new(Vec::<u8>::new());
    let mut offset = 0usize;
    let mut counter: u8 = 1;
    while offset < out.len() {
        let mut mac = HmacSha256::new_from_slice(prk)
            .map_err(|_| DataError::Crypto("HKDF expand init failed".to_owned()))?;
        if !t.is_empty() {
            mac.update(&t);
        }
        if !info.is_empty() {
            mac.update(info);
        }
        mac.update(&[counter]);
        let block = mac.finalize().into_bytes();
        t.clear();
        t.extend_from_slice(&block);
        let to_copy = (out.len() - offset).min(HASH_LEN);
        out[offset..offset + to_copy].copy_from_slice(&block[..to_copy]);
        offset += to_copy;
        counter = counter.wrapping_add(1);
    }
    Ok(())
}

pub fn hkdf_sha256_derive_key(
    ikm: &[u8],
    salt: Option<&[u8]>,
    info: &[u8],
) -> Result<Zeroizing<[u8; HASH_LEN]>, DataError> {
    let prk = hkdf_sha256_extract(salt, ikm)?;
    let mut out = Zeroizing::new([0u8; HASH_LEN]);
    hkdf_sha256_expand(&prk, info, out.as_mut())?;
    Ok(out)
}
