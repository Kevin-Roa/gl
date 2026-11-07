use crate::error::{Error, Result};
use gl_core::ProfileId;
use std::{collections::HashMap, sync::Mutex};

/// Where PIN-less profiles keep their data key.
pub trait KeyStore: Send + Sync {
    fn get(&self, profile: &ProfileId) -> Result<Option<Vec<u8>>>;
    fn set(&self, profile: &ProfileId, secret: &[u8]) -> Result<()>;
    fn delete(&self, profile: &ProfileId) -> Result<()>;
}

#[derive(Default)]
pub struct MemoryKeyStore(Mutex<HashMap<String, Vec<u8>>>);

impl MemoryKeyStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl KeyStore for MemoryKeyStore {
    fn get(&self, profile: &ProfileId) -> Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().get(profile.as_str()).cloned())
    }
    fn set(&self, profile: &ProfileId, secret: &[u8]) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .insert(profile.0.clone(), secret.to_vec());
        Ok(())
    }
    fn delete(&self, profile: &ProfileId) -> Result<()> {
        self.0.lock().unwrap().remove(profile.as_str());
        Ok(())
    }
}

/// The operating system credential store (Windows Credential Manager, macOS Keychain, Secret Service).
pub struct OsKeyStore {
    service: String,
}

impl OsKeyStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self, profile: &ProfileId) -> Result<keyring::Entry> {
        keyring::Entry::new(&self.service, profile.as_str()).map_err(ks_err)
    }
}

impl Default for OsKeyStore {
    fn default() -> Self {
        Self::new("gl.profile-key")
    }
}

fn ks_err(e: keyring::Error) -> Error {
    Error::KeyStore(e.to_string())
}

impl KeyStore for OsKeyStore {
    fn get(&self, profile: &ProfileId) -> Result<Option<Vec<u8>>> {
        match self.entry(profile)?.get_secret() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(ks_err(e)),
        }
    }
    fn set(&self, profile: &ProfileId, secret: &[u8]) -> Result<()> {
        self.entry(profile)?.set_secret(secret).map_err(ks_err)
    }
    fn delete(&self, profile: &ProfileId) -> Result<()> {
        match self.entry(profile)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(ks_err(e)),
        }
    }
}
