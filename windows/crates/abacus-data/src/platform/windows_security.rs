use std::fs;
use std::path::PathBuf;
use std::ptr;

use abacus_core::application::{BiometricAvailability, BiometricOutcome};
use abacus_core::{codes, CoreError};
use windows::core::{HSTRING, PCWSTR};
use windows::Security::Credentials::UI::{
    UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
};
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};
use zeroize::Zeroizing;

use crate::error::DataError;
use crate::platform::SecurityPlatformPort;
use crate::storage::generation::write_file_atomic;

pub struct WindowsSecurityPlatform {
    cred_dir: PathBuf,
}

impl WindowsSecurityPlatform {
    pub fn new(cred_dir: PathBuf) -> Self {
        Self { cred_dir }
    }

    fn cred_path(&self, id: &str) -> Result<PathBuf, DataError> {
        let safe = sanitize_cred_id(id)?;
        Ok(self.cred_dir.join(format!("{safe}.dpapi")))
    }
}

impl SecurityPlatformPort for WindowsSecurityPlatform {
    fn biometric_availability(&self) -> BiometricAvailability {
        let Ok(op) = UserConsentVerifier::CheckAvailabilityAsync() else {
            return BiometricAvailability::Unavailable;
        };
        match op.join() {
            Ok(UserConsentVerifierAvailability::Available) => BiometricAvailability::Available,
            Ok(UserConsentVerifierAvailability::DisabledByPolicy) => {
                BiometricAvailability::Disabled
            }
            _ => BiometricAvailability::Unavailable,
        }
    }

    fn verify_user_consent(&self, message: &str) -> BiometricOutcome {
        let msg = HSTRING::from(message);
        let Ok(op) = UserConsentVerifier::RequestVerificationAsync(&msg) else {
            return BiometricOutcome::Unavailable;
        };
        match op.join() {
            Ok(UserConsentVerificationResult::Verified) => BiometricOutcome::Verified,
            Ok(UserConsentVerificationResult::Canceled) => BiometricOutcome::Cancelled,
            Ok(UserConsentVerificationResult::RetriesExhausted) => BiometricOutcome::LockedOut,
            Ok(UserConsentVerificationResult::DeviceNotPresent)
            | Ok(UserConsentVerificationResult::NotConfiguredForUser)
            | Ok(UserConsentVerificationResult::DisabledByPolicy) => BiometricOutcome::Unavailable,
            _ => BiometricOutcome::Failed,
        }
    }

    fn protect_secret(&self, plaintext: &[u8], purpose: &str) -> Result<Vec<u8>, DataError> {
        let mut entropy_bytes = format!("abacus-dpapi-v1:{purpose}").into_bytes();
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(plaintext.len())
                .map_err(|_| DataError::Crypto("DPAPI input too large".to_owned()))?,
            pbData: plaintext.as_ptr() as *mut u8,
        };
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(entropy_bytes.len())
                .map_err(|_| DataError::Crypto("DPAPI entropy too large".to_owned()))?,
            pbData: entropy_bytes.as_mut_ptr(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        let res = unsafe {
            CryptProtectData(
                &in_blob,
                PCWSTR::null(),
                Some(&entropy_blob),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        res.map_err(|e| DataError::Crypto(format!("DPAPI protect failed: {e}")))?;
        let slice =
            unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
        let out = slice.to_vec();
        unsafe {
            let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
        }
        Ok(out)
    }

    fn unprotect_secret(
        &self,
        ciphertext: &[u8],
        purpose: &str,
    ) -> Result<Zeroizing<Vec<u8>>, DataError> {
        let mut entropy_bytes = format!("abacus-dpapi-v1:{purpose}").into_bytes();
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(ciphertext.len())
                .map_err(|_| DataError::Crypto("DPAPI ciphertext too large".to_owned()))?,
            pbData: ciphertext.as_ptr() as *mut u8,
        };
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(entropy_bytes.len())
                .map_err(|_| DataError::Crypto("DPAPI entropy too large".to_owned()))?,
            pbData: entropy_bytes.as_mut_ptr(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        let res = unsafe {
            CryptUnprotectData(
                &in_blob,
                None,
                Some(&entropy_blob),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        res.map_err(|e| DataError::Crypto(format!("DPAPI unprotect failed: {e}")))?;
        let slice =
            unsafe { std::slice::from_raw_parts_mut(out_blob.pbData, out_blob.cbData as usize) };
        let out = Zeroizing::new(slice.to_vec());
        for b in slice {
            *b = 0;
        }
        unsafe {
            let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
        }
        Ok(out)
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

fn sanitize_cred_id(id: &str) -> Result<String, DataError> {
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
    Ok(id.to_owned())
}
