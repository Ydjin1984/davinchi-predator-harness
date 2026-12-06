//! Secret storage. On Windows secrets are encrypted with DPAPI scoped to the
//! current user; the database only ever holds ciphertext.

use crate::error::{HarnessError, Result};
use crate::store::Store;
use base64::Engine;

#[derive(Clone)]
pub struct SecretVault {
    store: Store,
}

impl SecretVault {
    pub fn new(store: Store) -> Self {
        Self { store }
    }

    pub fn set(&self, name: &str, plaintext: &str) -> Result<()> {
        let blob = protect(plaintext.as_bytes())?;
        self.store.set_secret(name, &blob)
    }

    pub fn get(&self, name: &str) -> Result<Option<String>> {
        let Some(blob) = self.store.get_secret(name)? else {
            return Ok(None);
        };
        let bytes = unprotect(&blob)?;
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|e| HarnessError::Storage(format!("secret is not UTF-8: {e}")))
    }

    pub fn delete(&self, name: &str) -> Result<()> {
        self.store.delete_secret(name)
    }

    pub fn masked(&self, name: &str) -> Result<Option<String>> {
        Ok(self.get(name)?.map(|v| mask_secret(&v)))
    }
}

pub fn mask_secret(value: &str) -> String {
    let n = value.chars().count();
    if n <= 8 {
        "********".into()
    } else {
        let head: String = value.chars().take(4).collect();
        let tail: String = value.chars().skip(n.saturating_sub(4)).collect();
        format!("{head}…{tail}")
    }
}

#[cfg(windows)]
fn protect(data: &[u8]) -> Result<Vec<u8>> {
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            .map_err(|e| HarnessError::Storage(format!("DPAPI protect failed: {e}")))?;
        if output.pbData.is_null() {
            return Err(HarnessError::Storage("DPAPI returned empty blob".into()));
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(output.pbData as *mut _)));
        Ok(bytes)
    }
}

#[cfg(windows)]
fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            .map_err(|e| HarnessError::Storage(format!("DPAPI unprotect failed: {e}")))?;
        if output.pbData.is_null() {
            return Err(HarnessError::Storage("DPAPI returned empty blob".into()));
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(output.pbData as *mut _)));
        Ok(bytes)
    }
}

#[cfg(not(windows))]
fn protect(data: &[u8]) -> Result<Vec<u8>> {
    // Development fallback only. The shipped target is Windows and uses DPAPI.
    Ok(format!("PLAIN:{}", base64::engine::general_purpose::STANDARD.encode(data)).into_bytes())
}

#[cfg(not(windows))]
fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    let s = String::from_utf8_lossy(data);
    let b = s.strip_prefix("PLAIN:").ok_or_else(|| HarnessError::Storage("unknown secret format".into()))?;
    base64::engine::general_purpose::STANDARD
        .decode(b)
        .map_err(|e| HarnessError::Storage(e.to_string()))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    #[test]
    fn dpapi_roundtrip() {
        let store = Store::open_in_memory().unwrap();
        let vault = SecretVault::new(store);
        vault.set("demo_key", "sk-test-value-1234567890").unwrap();
        assert_eq!(vault.get("demo_key").unwrap().as_deref(), Some("sk-test-value-1234567890"));
        let masked = vault.masked("demo_key").unwrap().unwrap();
        assert!(masked.contains('…'));
        assert_ne!(masked, "sk-test-value-1234567890");
        vault.delete("demo_key").unwrap();
        assert!(vault.get("demo_key").unwrap().is_none());
    }
}
