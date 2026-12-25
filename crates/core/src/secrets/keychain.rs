use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::error::{CoreError, CoreResult};

/// Fixed macOS Keychain service scope belonging strictly to `Knote.app`.
pub const KEYCHAIN_SERVICE: &str = "dev.knote.app";

pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> CoreResult<Option<String>>;
    fn set(&self, key: &str, val: &str) -> CoreResult<()>;
    fn delete(&self, key: &str) -> CoreResult<()>;
}

fn validate_key(key: &str) -> CoreResult<&str> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput("secret key must not be empty".into()));
    }
    Ok(trimmed)
}

/// macOS Keychain-backed secret store strictly scoped to `dev.knote.app`.
/// Error messages never include secret values.
#[derive(Debug, Clone, Default)]
pub struct KeychainSecretStore;

impl KeychainSecretStore {
    pub fn new() -> Self {
        Self
    }

    pub fn service(&self) -> &'static str {
        KEYCHAIN_SERVICE
    }
}

#[cfg(target_os = "macos")]
impl SecretStore for KeychainSecretStore {
    fn get(&self, key: &str) -> CoreResult<Option<String>> {
        use security_framework::passwords::{generic_password, PasswordOptions};

        const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
        let key = validate_key(key)?;
        let options = PasswordOptions::new_generic_password(KEYCHAIN_SERVICE, key);
        match generic_password(options) {
            Ok(bytes) => {
                let text = String::from_utf8(bytes).map_err(|_| {
                    CoreError::Internal(format!(
                        "keychain secret for key '{key}' is not valid UTF-8"
                    ))
                })?;
                Ok(Some(text))
            }
            Err(err) if err.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(err) => Err(CoreError::Internal(format!(
                "keychain get failed for key '{key}' (osstatus {})",
                err.code()
            ))),
        }
    }

    fn set(&self, key: &str, val: &str) -> CoreResult<()> {
        use security_framework::passwords::set_generic_password;

        let key = validate_key(key)?;
        set_generic_password(KEYCHAIN_SERVICE, key, val.as_bytes()).map_err(|err| {
            CoreError::Internal(format!(
                "keychain set failed for key '{key}' (osstatus {})",
                err.code()
            ))
        })
    }

    fn delete(&self, key: &str) -> CoreResult<()> {
        use security_framework::passwords::delete_generic_password;

        const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
        let key = validate_key(key)?;
        match delete_generic_password(KEYCHAIN_SERVICE, key) {
            Ok(()) => Ok(()),
            Err(err) if err.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
            Err(err) => Err(CoreError::Internal(format!(
                "keychain delete failed for key '{key}' (osstatus {})",
                err.code()
            ))),
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl SecretStore for KeychainSecretStore {
    fn get(&self, key: &str) -> CoreResult<Option<String>> {
        let _ = validate_key(key)?;
        Err(CoreError::Internal(
            "macOS Keychain is unavailable on this platform".into(),
        ))
    }

    fn set(&self, key: &str, _val: &str) -> CoreResult<()> {
        let _ = validate_key(key)?;
        Err(CoreError::Internal(
            "macOS Keychain is unavailable on this platform".into(),
        ))
    }

    fn delete(&self, key: &str) -> CoreResult<()> {
        let _ = validate_key(key)?;
        Err(CoreError::Internal(
            "macOS Keychain is unavailable on this platform".into(),
        ))
    }
}

/// In-memory secret store for tests; never accesses the user's macOS Keychain.
#[derive(Debug, Clone, Default)]
pub struct MemorySecretStore {
    entries: Arc<Mutex<HashMap<String, String>>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemorySecretStore {
    fn get(&self, key: &str) -> CoreResult<Option<String>> {
        let key = validate_key(key)?;
        let guard = self
            .entries
            .lock()
            .map_err(|_| CoreError::Internal("memory secret store lock poisoned".into()))?;
        Ok(guard.get(key).cloned())
    }

    fn set(&self, key: &str, val: &str) -> CoreResult<()> {
        let key = validate_key(key)?;
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| CoreError::Internal("memory secret store lock poisoned".into()))?;
        guard.insert(key.to_string(), val.to_string());
        Ok(())
    }

    fn delete(&self, key: &str) -> CoreResult<()> {
        let key = validate_key(key)?;
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| CoreError::Internal("memory secret store lock poisoned".into()))?;
        guard.remove(key);
        Ok(())
    }
}
