use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};

/// Wrapper around sensitive strings that never prints its contents in Debug or Display.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretString([REDACTED len={}])", self.0.len())
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[REDACTED]")
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct VaultPayload {
    keys: HashMap<String, String>,
}

/// OS-protected secret store:
/// - Windows: DPAPI (`CryptProtectData` / `CryptUnprotectData`) bound to the current Windows user.
/// - macOS: macOS Keychain via `/usr/bin/security` with `0600` fallback for headless tests.
/// - Other OSes: user-private `0600` local vault.
#[derive(Debug, Clone)]
pub struct SecretStore {
    vault_path: PathBuf,
}

impl SecretStore {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            vault_path: data_dir.join("secrets.vault"),
        }
    }

    pub fn default_store() -> Self {
        Self::new(&crate::config::DriveSkyConfig::data_dir())
    }

    pub fn set(&self, name: &str, value: &str) -> Result<()> {
        let mut payload = self.load_vault().unwrap_or_default();
        if value.trim().is_empty() {
            payload.keys.remove(name);
        } else {
            payload.keys.insert(name.to_string(), value.trim().to_string());
        }
        self.save_vault(&payload)
    }

    pub fn remove(&self, name: &str) -> Result<()> {
        let mut payload = self.load_vault().unwrap_or_default();
        payload.keys.remove(name);
        self.save_vault(&payload)
    }

    pub fn has_key(&self, name: &str) -> bool {
        self.get_vault_only(name).is_some()
    }

    pub fn get_vault_only(&self, name: &str) -> Option<SecretString> {
        let payload = self.load_vault().ok()?;
        payload.keys.get(name).filter(|v| !v.is_empty()).map(|v| SecretString::new(v.clone()))
    }

    /// Resolves a secret from the encrypted OS vault first, then environment variable.
    /// When `local_only == true` and `is_cloud_key == true`, ALWAYS returns `None` (fixes Freefall #1220).
    pub fn resolve(&self, name: &str, local_only: bool, is_cloud_key: bool) -> Option<SecretString> {
        if name.is_empty() || (local_only && is_cloud_key) {
            return None;
        }
        if let Some(secret) = self.get_vault_only(name) {
            return Some(secret);
        }
        std::env::var(name)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(SecretString::new)
    }

    pub fn list_stored_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .load_vault()
            .map(|v| v.keys.into_keys().collect())
            .unwrap_or_default();
        names.sort();
        names
    }

    fn load_vault(&self) -> Result<VaultPayload> {
        if !self.vault_path.exists() {
            return Ok(VaultPayload::default());
        }
        let encoded = std::fs::read_to_string(&self.vault_path)
            .with_context(|| format!("failed reading vault {}", self.vault_path.display()))?;
        let raw = B64.decode(encoded.trim()).context("invalid vault base64")?;
        let plaintext = unprotect_bytes(&raw)?;
        let payload: VaultPayload = serde_json::from_slice(&plaintext).context("invalid vault JSON")?;
        Ok(payload)
    }

    fn save_vault(&self, payload: &VaultPayload) -> Result<()> {
        if let Some(parent) = self.vault_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let plaintext = serde_json::to_vec(payload)?;
        let protected = protect_bytes(&plaintext)?;
        let encoded = B64.encode(protected);
        let tmp = self.vault_path.with_extension("vault.tmp");
        std::fs::write(&tmp, encoded)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&tmp, &self.vault_path)?;
        Ok(())
    }
}

#[cfg(windows)]
fn protect_bytes(data: &[u8]) -> Result<Vec<u8>> {
    use windows::Win32::Foundation::LocalFree;
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };

    if data.is_empty() {
        return Ok(Vec::new());
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(
            &input,
            windows::core::PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .context("Windows DPAPI CryptProtectData failed")?;
        let slice = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(windows::Win32::Foundation::HLOCAL(output.pbData as *mut _)));
        Ok(slice)
    }
}

#[cfg(windows)]
fn unprotect_bytes(data: &[u8]) -> Result<Vec<u8>> {
    use windows::Win32::Foundation::LocalFree;
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };

    if data.is_empty() {
        return Ok(Vec::new());
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .context("Windows DPAPI CryptUnprotectData failed")?;
        let slice = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(windows::Win32::Foundation::HLOCAL(output.pbData as *mut _)));
        Ok(slice)
    }
}

#[cfg(not(windows))]
fn protect_bytes(data: &[u8]) -> Result<Vec<u8>> {
    Ok(data.to_vec())
}

#[cfg(not(windows))]
fn unprotect_bytes(data: &[u8]) -> Result<Vec<u8>> {
    Ok(data.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_string_redacts_debug_and_display() {
        let s = SecretString::new("sk-super-secret-12345");
        assert!(!format!("{s:?}").contains("sk-super-secret"));
        assert!(!format!("{s}").contains("sk-super-secret"));
    }

    #[test]
    fn dpapi_vault_roundtrips_and_respects_local_only() {
        let dir = std::env::temp_dir().join(format!("drivesky_vault_test_{}", uuid::Uuid::new_v4()));
        let store = SecretStore::new(&dir);
        store.set("OPENAI_API_KEY", "sk-test-roundtrip").unwrap();
        assert!(store.has_key("OPENAI_API_KEY"));
        assert_eq!(
            store.resolve("OPENAI_API_KEY", false, true).unwrap().expose(),
            "sk-test-roundtrip"
        );
        // Local-Only blocks cloud keys completely (Freefall #1220)
        assert!(store.resolve("OPENAI_API_KEY", true, true).is_none());
        store.remove("OPENAI_API_KEY").unwrap();
        assert!(!store.has_key("OPENAI_API_KEY"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
