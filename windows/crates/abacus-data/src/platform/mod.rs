pub mod dev_security;
#[cfg(target_os = "windows")]
pub mod windows_security;

use abacus_core::application::{BiometricAvailability, BiometricOutcome};
use abacus_core::{codes, CoreError};
use zeroize::Zeroizing;

use crate::crypto::Dek;
use crate::error::DataError;

pub const HELLO_CRED_PREFIX: &str = "hello-";
pub const AUTO_UNLOCK_CRED_PREFIX: &str = "auto-";
pub const BACKUP_PASSWORD_CRED_ID: &str = "backup-password";

/// Platform security boundary isolating Windows Hello (`UserConsentVerifier`) and DPAPI
/// (`CryptProtectData` / `CryptUnprotectData`) from non-Windows dev/test environments.
pub trait SecurityPlatformPort: Send + Sync {
    fn biometric_availability(&self) -> BiometricAvailability;
    fn verify_user_consent(&self, message: &str) -> BiometricOutcome;
    fn protect_secret(&self, plaintext: &[u8], purpose: &str) -> Result<Vec<u8>, DataError>;
    fn unprotect_secret(
        &self,
        ciphertext: &[u8],
        purpose: &str,
    ) -> Result<Zeroizing<Vec<u8>>, DataError>;
    fn store_credential_blob(&self, id: &str, blob: &[u8]) -> Result<(), DataError>;
    fn load_credential_blob(&self, id: &str) -> Result<Option<Vec<u8>>, DataError>;
    fn delete_credential_blob(&self, id: &str) -> Result<(), DataError>;
}

pub fn hello_credential_id(generation_id: &str) -> String {
    format!("{HELLO_CRED_PREFIX}{generation_id}")
}

pub fn auto_unlock_credential_id(generation_id: &str) -> String {
    format!("{AUTO_UNLOCK_CRED_PREFIX}{generation_id}")
}

pub fn store_windows_hello_dek(
    port: &dyn SecurityPlatformPort,
    generation_id: &str,
    dek: &Dek,
) -> Result<String, DataError> {
    let cred_id = hello_credential_id(generation_id);
    let protected = port.protect_secret(dek.as_bytes().as_slice(), &cred_id)?;
    port.store_credential_blob(&cred_id, &protected)?;
    Ok(cred_id)
}

/// Strictly verifies Windows Hello user consent BEFORE reading or unprotecting the DPAPI-wrapped DEK.
pub fn unlock_windows_hello_dek(
    port: &dyn SecurityPlatformPort,
    generation_id: &str,
) -> Result<Dek, DataError> {
    let outcome = port.verify_user_consent("请验证身份以解锁 Abacus 加密账本");
    match outcome {
        BiometricOutcome::Verified => {}
        BiometricOutcome::Cancelled => {
            return Err(DataError::Core(CoreError::validation(
                codes::BIOMETRIC_CANCELLED,
                "已取消 Windows Hello 验证",
            )));
        }
        BiometricOutcome::Unavailable => {
            return Err(DataError::Core(CoreError::validation(
                codes::BIOMETRIC_UNAVAILABLE,
                "Windows Hello 当前不可用",
            )));
        }
        BiometricOutcome::LockedOut => {
            return Err(DataError::Core(CoreError::validation(
                codes::BIOMETRIC_LOCKED_OUT,
                "Windows Hello 已暂时锁定",
            )));
        }
        BiometricOutcome::KeyInvalidated | BiometricOutcome::Failed => {
            return Err(DataError::Core(CoreError::validation(
                codes::BIOMETRIC_FAILED,
                "Windows Hello 验证失败",
            )));
        }
    }

    let cred_id = hello_credential_id(generation_id);
    let blob = port.load_credential_blob(&cred_id)?.ok_or_else(|| {
        DataError::Core(CoreError::validation(
            codes::BIOMETRIC_UNAVAILABLE,
            "未找到当前账本的 Windows Hello 凭据",
        ))
    })?;
    let plain = port.unprotect_secret(&blob, &cred_id)?;
    let dek_bytes: [u8; 32] = plain.as_slice().try_into().map_err(|_| {
        DataError::Core(CoreError::validation(
            codes::BIOMETRIC_UNAVAILABLE,
            "Windows Hello 凭据数据已损坏",
        ))
    })?;
    Ok(Dek::from_bytes(dek_bytes))
}

pub fn clear_windows_hello_dek(
    port: &dyn SecurityPlatformPort,
    generation_id: &str,
) -> Result<(), DataError> {
    port.delete_credential_blob(&hello_credential_id(generation_id))
}

pub fn store_auto_unlock_dek(
    port: &dyn SecurityPlatformPort,
    generation_id: &str,
    dek: &Dek,
) -> Result<(), DataError> {
    let cred_id = auto_unlock_credential_id(generation_id);
    let protected = port.protect_secret(dek.as_bytes().as_slice(), &cred_id)?;
    port.store_credential_blob(&cred_id, &protected)
}

pub fn load_auto_unlock_dek(
    port: &dyn SecurityPlatformPort,
    generation_id: &str,
) -> Result<Option<Dek>, DataError> {
    let cred_id = auto_unlock_credential_id(generation_id);
    let Some(blob) = port.load_credential_blob(&cred_id)? else {
        return Ok(None);
    };
    let plain = port.unprotect_secret(&blob, &cred_id)?;
    let dek_bytes: [u8; 32] = plain.as_slice().try_into().map_err(|_| {
        DataError::Core(CoreError::validation(
            codes::UNSUPPORTED_ENVELOPE,
            "auto-unlock credential length invalid",
        ))
    })?;
    Ok(Some(Dek::from_bytes(dek_bytes)))
}

pub fn has_auto_unlock_dek(
    port: &dyn SecurityPlatformPort,
    generation_id: &str,
) -> Result<bool, DataError> {
    Ok(port
        .load_credential_blob(&auto_unlock_credential_id(generation_id))?
        .is_some())
}

pub fn clear_auto_unlock_dek(
    port: &dyn SecurityPlatformPort,
    generation_id: &str,
) -> Result<(), DataError> {
    port.delete_credential_blob(&auto_unlock_credential_id(generation_id))
}

pub fn store_backup_password(
    port: &dyn SecurityPlatformPort,
    password: &str,
) -> Result<(), DataError> {
    let protected = port.protect_secret(password.as_bytes(), BACKUP_PASSWORD_CRED_ID)?;
    port.store_credential_blob(BACKUP_PASSWORD_CRED_ID, &protected)
}

pub fn load_backup_password(
    port: &dyn SecurityPlatformPort,
) -> Result<Option<Zeroizing<String>>, DataError> {
    let Some(blob) = port.load_credential_blob(BACKUP_PASSWORD_CRED_ID)? else {
        return Ok(None);
    };
    let plain = port.unprotect_secret(&blob, BACKUP_PASSWORD_CRED_ID)?;
    let s = String::from_utf8(plain.to_vec()).map_err(|_| {
        DataError::Core(CoreError::validation(
            codes::INVALID_BACKUP,
            "stored backup password is invalid UTF-8",
        ))
    })?;
    Ok(Some(Zeroizing::new(s)))
}

pub fn has_backup_password(port: &dyn SecurityPlatformPort) -> Result<bool, DataError> {
    Ok(port
        .load_credential_blob(BACKUP_PASSWORD_CRED_ID)?
        .is_some())
}

pub fn create_default_platform(root_dir: &std::path::Path) -> Box<dyn SecurityPlatformPort> {
    #[cfg(target_os = "windows")]
    {
        Box::new(windows_security::WindowsSecurityPlatform::new(
            root_dir.join("credentials"),
        ))
    }
    #[cfg(not(target_os = "windows"))]
    {
        Box::new(dev_security::DevSecurityPlatform::new(
            root_dir.join("credentials"),
        ))
    }
}
