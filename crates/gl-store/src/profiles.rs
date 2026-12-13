use crate::{
    crypto::{self, KdfParams, Key, hex_decode, hex_encode},
    db::ProfileDb,
    error::{Error, Result},
    keystore::KeyStore,
};
use gl_core::{Profile, ProfileId};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const REGISTRY_FILE: &str = "profiles.json";
const REGISTRY_VERSION: u32 = 1;
const AAD_PIN: &[u8] = b"gl-pin";
const AAD_RECOVERY: &[u8] = b"gl-recovery";

#[derive(Serialize, Deserialize)]
struct Registry {
    version: u32,
    profiles: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    id: String,
    name: String,
    hue: f32,
    pin: Option<PinMeta>,
    /// Hex of the data key sealed under the recovery key.
    recovery: Option<String>,
}

/// The data key sealed under a key derived from the PIN. Wrong PIN fails authentication.
#[derive(Serialize, Deserialize)]
struct PinMeta {
    salt: String,
    kdf: KdfParams,
    wrapped: String,
}

impl Entry {
    fn profile(&self) -> Profile {
        Profile {
            id: ProfileId::new(&self.id),
            name: self.name.clone(),
            hue: self.hue,
            has_pin: self.pin.is_some(),
        }
    }
}

/// Result of creating a profile. `recovery_key` is shown once and never stored in plaintext.
#[derive(Debug)]
pub struct CreatedProfile {
    pub profile: Profile,
    pub recovery_key: Option<String>,
}

pub struct ProfileManager {
    root: PathBuf,
    keys: Arc<dyn KeyStore>,
    kdf: KdfParams,
    lock: Mutex<()>,
}

impl ProfileManager {
    pub fn new(data_dir: impl Into<PathBuf>, keys: Arc<dyn KeyStore>) -> Result<Self> {
        let root = data_dir.into();
        fs::create_dir_all(root.join("profiles"))?;
        Ok(Self {
            root,
            keys,
            kdf: KdfParams::default(),
            lock: Mutex::new(()),
        })
    }

    pub fn with_kdf_params(mut self, kdf: KdfParams) -> Self {
        self.kdf = kdf;
        self
    }

    pub fn profile_dir(&self, id: &ProfileId) -> PathBuf {
        self.root.join("profiles").join(id.as_str())
    }

    pub fn list(&self) -> Result<Vec<Profile>> {
        let _g = self.lock.lock().unwrap();
        Ok(self.load()?.profiles.iter().map(Entry::profile).collect())
    }

    /// Creates a profile and its empty database. With a PIN, also returns a one-time recovery key.
    pub fn create(&self, name: &str, hue: f32, pin: Option<&str>) -> Result<CreatedProfile> {
        check_pin(pin)?;
        let _g = self.lock.lock().unwrap();
        let mut reg = self.load()?;
        let id = ProfileId::new(format!("p{}", hex_encode(&crypto::random_bytes::<6>())));
        let dek = Key::random();
        let mut entry = Entry {
            id: id.0.clone(),
            name: name.trim().to_string(),
            hue,
            pin: None,
            recovery: None,
        };

        let recovery_key = match pin {
            Some(pin) => Some(self.protect(&mut entry, &dek, pin)?),
            None => {
                self.keys.set(&id, dek.as_bytes())?;
                None
            }
        };

        let dir = self.profile_dir(&id);
        let setup = fs::create_dir_all(&dir)
            .map_err(Error::from)
            .and_then(|_| ProfileDb::open(&dir, &dek).map(drop));
        if let Err(e) = setup {
            let _ = fs::remove_dir_all(&dir);
            let _ = self.keys.delete(&id);
            return Err(e);
        }

        let profile = entry.profile();
        reg.profiles.push(entry);
        self.save(&reg)?;
        Ok(CreatedProfile {
            profile,
            recovery_key,
        })
    }

    /// Renames a profile and/or changes its hue. Names are unique case-insensitively.
    pub fn update(&self, id: &ProfileId, name: &str, hue: f32) -> Result<Profile> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Other("profile name is empty".into()));
        }
        let _g = self.lock.lock().unwrap();
        let mut reg = self.load()?;
        if reg
            .profiles
            .iter()
            .any(|p| p.id != id.0 && p.name.trim().to_lowercase() == name.to_lowercase())
        {
            return Err(Error::Other(format!(
                "a profile named \"{name}\" already exists"
            )));
        }
        let entry = find_mut(&mut reg, id)?;
        entry.name = name.to_string();
        entry.hue = hue.rem_euclid(360.0);
        let p = entry.profile();
        self.save(&reg)?;
        Ok(p)
    }

    pub fn delete(&self, id: &ProfileId) -> Result<()> {
        let _g = self.lock.lock().unwrap();
        let mut reg = self.load()?;
        let before = reg.profiles.len();
        reg.profiles.retain(|p| p.id != id.0);
        if reg.profiles.len() == before {
            return Err(Error::NotFound(format!("profile {id}")));
        }
        self.save(&reg)?;
        self.keys.delete(id)?;
        let dir = self.profile_dir(id);
        if dir.exists() {
            fs::remove_dir_all(dir)?;
        }
        Ok(())
    }

    /// Opens the profile database. `pin` is required iff the profile has one.
    pub fn unlock(&self, id: &ProfileId, pin: Option<&str>) -> Result<ProfileDb> {
        let dek = {
            let _g = self.lock.lock().unwrap();
            let reg = self.load()?;
            self.data_key(find(&reg, id)?, pin)?
        };
        ProfileDb::open(&self.profile_dir(id), &dek)
    }

    pub fn unlock_with_recovery(&self, id: &ProfileId, recovery_key: &str) -> Result<ProfileDb> {
        let dek = {
            let _g = self.lock.lock().unwrap();
            let reg = self.load()?;
            recovery_data_key(find(&reg, id)?, recovery_key)?
        };
        ProfileDb::open(&self.profile_dir(id), &dek)
    }

    /// Sets or changes the PIN. `current` must be given when the profile already has one.
    /// Returns a fresh recovery key; the previous one stops working.
    pub fn set_pin(&self, id: &ProfileId, current: Option<&str>, new_pin: &str) -> Result<String> {
        check_pin(Some(new_pin))?;
        let _g = self.lock.lock().unwrap();
        let mut reg = self.load()?;
        let entry = find_mut(&mut reg, id)?;
        let dek = self.data_key(entry, current)?;
        let recovery = self.protect(entry, &dek, new_pin)?;
        self.save(&reg)?;
        self.keys.delete(id)?;
        Ok(recovery)
    }

    /// Sets a new PIN using the recovery key, for a forgotten PIN. Returns a fresh recovery key.
    pub fn reset_pin_with_recovery(
        &self,
        id: &ProfileId,
        recovery_key: &str,
        new_pin: &str,
    ) -> Result<String> {
        check_pin(Some(new_pin))?;
        let _g = self.lock.lock().unwrap();
        let mut reg = self.load()?;
        let entry = find_mut(&mut reg, id)?;
        let dek = recovery_data_key(entry, recovery_key)?;
        let recovery = self.protect(entry, &dek, new_pin)?;
        self.save(&reg)?;
        Ok(recovery)
    }

    /// Removes the PIN; the data key moves to the OS keychain.
    pub fn remove_pin(&self, id: &ProfileId, current: &str) -> Result<()> {
        let _g = self.lock.lock().unwrap();
        let mut reg = self.load()?;
        let entry = find_mut(&mut reg, id)?;
        if entry.pin.is_none() {
            return Err(Error::NoPin);
        }
        let dek = self.data_key(entry, Some(current))?;
        self.keys.set(id, dek.as_bytes())?;
        entry.pin = None;
        entry.recovery = None;
        self.save(&reg)
    }

    fn data_key(&self, entry: &Entry, pin: Option<&str>) -> Result<Key> {
        match &entry.pin {
            Some(meta) => {
                let pin = pin.ok_or(Error::PinRequired)?;
                let kek = crypto::derive_pin_key(pin, &hex_decode(&meta.salt)?, meta.kdf)?;
                let sealed = hex_decode(&meta.wrapped)?;
                let raw = crypto::open(&kek, &aad(AAD_PIN, &entry.id), &sealed)
                    .map_err(|_| Error::WrongPin)?;
                Key::from_slice(&raw)
            }
            None => {
                let id = ProfileId::new(&entry.id);
                let raw = self.keys.get(&id)?.ok_or_else(|| {
                    Error::KeyStore(format!("no key for profile {} in the key store", entry.id))
                })?;
                Key::from_slice(&raw)
            }
        }
    }

    /// Wraps `dek` under `pin` and a new recovery key, updating `entry`. Returns the recovery key.
    fn protect(&self, entry: &mut Entry, dek: &Key, pin: &str) -> Result<String> {
        let salt: [u8; 16] = crypto::random_bytes();
        let kek = crypto::derive_pin_key(pin, &salt, self.kdf)?;
        let wrapped = crypto::seal(&kek, &aad(AAD_PIN, &entry.id), dek.as_bytes())?;
        let recovery = Key::random();
        let recovery_wrapped =
            crypto::seal(&recovery, &aad(AAD_RECOVERY, &entry.id), dek.as_bytes())?;
        entry.pin = Some(PinMeta {
            salt: hex_encode(&salt),
            kdf: self.kdf,
            wrapped: hex_encode(&wrapped),
        });
        entry.recovery = Some(hex_encode(&recovery_wrapped));
        Ok(format_recovery_key(&recovery))
    }

    fn load(&self) -> Result<Registry> {
        match fs::read(self.root.join(REGISTRY_FILE)) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Registry {
                version: REGISTRY_VERSION,
                profiles: vec![],
            }),
            Err(e) => Err(e.into()),
        }
    }

    fn save(&self, reg: &Registry) -> Result<()> {
        write_atomic(
            &self.root.join(REGISTRY_FILE),
            &serde_json::to_vec_pretty(reg)?,
        )
    }
}

fn recovery_data_key(entry: &Entry, recovery_key: &str) -> Result<Key> {
    let sealed = entry.recovery.as_deref().ok_or(Error::NoPin)?;
    let kek = parse_recovery_key(recovery_key).ok_or(Error::WrongRecoveryKey)?;
    let raw = crypto::open(&kek, &aad(AAD_RECOVERY, &entry.id), &hex_decode(sealed)?)
        .map_err(|_| Error::WrongRecoveryKey)?;
    Key::from_slice(&raw)
}

fn aad(kind: &[u8], id: &str) -> Vec<u8> {
    [kind, b":", id.as_bytes()].concat()
}

fn check_pin(pin: Option<&str>) -> Result<()> {
    match pin {
        Some("") => Err(Error::Other("PIN must not be empty".into())),
        _ => Ok(()),
    }
}

fn find<'a>(reg: &'a Registry, id: &ProfileId) -> Result<&'a Entry> {
    reg.profiles
        .iter()
        .find(|p| p.id == id.0)
        .ok_or_else(|| Error::NotFound(format!("profile {id}")))
}

fn find_mut<'a>(reg: &'a mut Registry, id: &ProfileId) -> Result<&'a mut Entry> {
    reg.profiles
        .iter_mut()
        .find(|p| p.id == id.0)
        .ok_or_else(|| Error::NotFound(format!("profile {id}")))
}

const B32: base32::Alphabet = base32::Alphabet::Rfc4648 { padding: false };

/// Base32 in groups of four, e.g. `ABCD-EFGH-...`.
fn format_recovery_key(key: &Key) -> String {
    let s = base32::encode(B32, key.as_bytes());
    s.as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect::<Vec<_>>()
        .join("-")
}

fn parse_recovery_key(s: &str) -> Option<Key> {
    let clean: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_uppercase();
    Key::from_slice(&base32::decode(B32, &clean)?).ok()
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keystore::MemoryKeyStore;
    use gl_core::{Game, GameId};

    fn manager(dir: &Path) -> ProfileManager {
        ProfileManager::new(dir, Arc::new(MemoryKeyStore::new()))
            .unwrap()
            .with_kdf_params(KdfParams::insecure_fast())
    }

    fn game(id: &str) -> Game {
        Game {
            id: GameId::new(id),
            title: id.into(),
            ..Default::default()
        }
    }

    #[test]
    fn create_list_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let m = manager(tmp.path());
        let a = m.create("Alice", 10.0, None).unwrap();
        let b = m.create("Bob", 200.0, Some("1234")).unwrap();
        assert!(a.recovery_key.is_none());
        assert!(b.recovery_key.is_some());
        let list = m.list().unwrap();
        assert_eq!(list.len(), 2);
        assert!(!list[0].has_pin && list[1].has_pin);

        assert!(m.profile_dir(&a.profile.id).join("library.db").exists());
        m.delete(&a.profile.id).unwrap();
        assert!(!m.profile_dir(&a.profile.id).exists());
        assert_eq!(m.list().unwrap().len(), 1);
        assert!(matches!(m.delete(&a.profile.id), Err(Error::NotFound(_))));
    }

    #[test]
    fn keychain_profile_persists_across_unlocks() {
        let tmp = tempfile::tempdir().unwrap();
        let m = manager(tmp.path());
        let p = m.create("Alice", 0.0, None).unwrap().profile;
        m.unlock(&p.id, None)
            .unwrap()
            .upsert_game(&game("g1"))
            .unwrap();
        let db = m.unlock(&p.id, None).unwrap();
        assert_eq!(db.list_games(&Default::default()).unwrap().len(), 1);
    }

    #[test]
    fn pin_flow() {
        let tmp = tempfile::tempdir().unwrap();
        let m = manager(tmp.path());
        let p = m.create("Bob", 0.0, Some("1234")).unwrap().profile;
        m.unlock(&p.id, Some("1234"))
            .unwrap()
            .upsert_game(&game("g1"))
            .unwrap();

        assert!(matches!(
            m.unlock(&p.id, Some("0000")),
            Err(Error::WrongPin)
        ));
        assert!(matches!(m.unlock(&p.id, None), Err(Error::PinRequired)));

        let rec = m.set_pin(&p.id, Some("1234"), "9999").unwrap();
        assert!(matches!(
            m.unlock(&p.id, Some("1234")),
            Err(Error::WrongPin)
        ));
        let db = m.unlock(&p.id, Some("9999")).unwrap();
        assert_eq!(db.list_games(&Default::default()).unwrap().len(), 1);
        drop(db);

        m.remove_pin(&p.id, "9999").unwrap();
        assert!(!m.list().unwrap()[0].has_pin);
        assert_eq!(
            m.unlock(&p.id, None)
                .unwrap()
                .list_games(&Default::default())
                .unwrap()
                .len(),
            1
        );
        assert!(matches!(
            m.unlock_with_recovery(&p.id, &rec),
            Err(Error::NoPin)
        ));

        m.set_pin(&p.id, None, "5555").unwrap();
        assert!(m.list().unwrap()[0].has_pin);
        assert!(matches!(m.remove_pin(&p.id, "bad"), Err(Error::WrongPin)));
    }

    #[test]
    fn recovery_key_unlocks_and_resets() {
        let tmp = tempfile::tempdir().unwrap();
        let m = manager(tmp.path());
        let c = m.create("Bob", 0.0, Some("1234")).unwrap();
        let rec = c.recovery_key.unwrap();
        let id = c.profile.id;
        m.unlock(&id, Some("1234"))
            .unwrap()
            .upsert_game(&game("g1"))
            .unwrap();

        let db = m
            .unlock_with_recovery(&id, &rec.to_lowercase().replace('-', " "))
            .unwrap();
        assert_eq!(db.list_games(&Default::default()).unwrap().len(), 1);
        drop(db);
        assert!(matches!(
            m.unlock_with_recovery(&id, "AAAA-BBBB"),
            Err(Error::WrongRecoveryKey)
        ));

        let new_rec = m.reset_pin_with_recovery(&id, &rec, "4321").unwrap();
        assert_ne!(new_rec, rec);
        assert!(m.unlock(&id, Some("4321")).is_ok());
        assert!(matches!(
            m.unlock_with_recovery(&id, &rec),
            Err(Error::WrongRecoveryKey)
        ));
        assert!(m.unlock_with_recovery(&id, &new_rec).is_ok());
    }

    #[test]
    fn registry_holds_no_plaintext_key() {
        let tmp = tempfile::tempdir().unwrap();
        let keys = Arc::new(MemoryKeyStore::new());
        let m = ProfileManager::new(tmp.path(), keys.clone())
            .unwrap()
            .with_kdf_params(KdfParams::insecure_fast());
        let p = m.create("Alice", 0.0, None).unwrap().profile;
        let secret = hex_encode(&keys.get(&p.id).unwrap().unwrap());
        let json = fs::read_to_string(tmp.path().join(REGISTRY_FILE)).unwrap();
        assert!(!json.contains(&secret));
    }

    #[test]
    fn missing_keychain_entry_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let keys = Arc::new(MemoryKeyStore::new());
        let m = ProfileManager::new(tmp.path(), keys.clone()).unwrap();
        let p = m.create("Alice", 0.0, None).unwrap().profile;
        keys.delete(&p.id).unwrap();
        assert!(matches!(m.unlock(&p.id, None), Err(Error::KeyStore(_))));
    }
}
