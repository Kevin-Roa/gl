//! Ubisoft Connect: installed games from `HKLM\SOFTWARE\WOW6432Node\Ubisoft\Launcher\Installs`. The
//! registry holds only the install directory, so the title comes from the folder name and games launch
//! through the `uplay://` protocol. Windows only; elsewhere nothing is scanned.

use crate::sanitize_text;
use gl_core::{Capability, DiscoveredGame, LaunchSpec, Provider, ProviderId, Result, ScanOptions};
use std::path::PathBuf;

pub const UBISOFT_ID: &str = "ubisoft";

/// One game under `...\Ubisoft\Launcher\Installs`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UbisoftEntry {
    pub game_id: String,
    pub install_dir: String,
}

/// Reads the registry; abstracted for tests and non-Windows hosts.
pub trait UbisoftRegistryReader: Send + Sync {
    fn entries(&self) -> Vec<UbisoftEntry>;
}

#[derive(Default)]
pub struct SystemUbisoftRegistry;

impl UbisoftRegistryReader for SystemUbisoftRegistry {
    #[cfg(windows)]
    fn entries(&self) -> Vec<UbisoftEntry> {
        use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
        let Ok(installs) = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(r"SOFTWARE\WOW6432Node\Ubisoft\Launcher\Installs")
        else {
            return Vec::new();
        };
        installs
            .enum_keys()
            .flatten()
            .filter_map(|id| {
                let dir = installs
                    .open_subkey(&id)
                    .ok()?
                    .get_value::<String, _>("InstallDir")
                    .ok()?;
                Some(UbisoftEntry {
                    game_id: id,
                    install_dir: dir,
                })
            })
            .collect()
    }

    #[cfg(not(windows))]
    fn entries(&self) -> Vec<UbisoftEntry> {
        Vec::new()
    }
}

pub fn launch_uri(game_id: &str) -> String {
    format!("uplay://launch/{game_id}/0")
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16 && s.bytes().all(|b| b.is_ascii_digit())
}

/// Convert a registry entry. The title is the install folder's name; entries with a bad id or no
/// usable folder name are dropped.
pub fn entry_game(e: &UbisoftEntry) -> Option<DiscoveredGame> {
    if !valid_id(&e.game_id) {
        return None;
    }
    let dir = PathBuf::from(e.install_dir.replace('\\', "/"));
    let title = sanitize_text(&dir.file_name()?.to_string_lossy(), 256);
    if title.is_empty() {
        return None;
    }
    Some(DiscoveredGame {
        external_id: e.game_id.clone(),
        title,
        install_path: Some(dir),
        installed: true,
        launch: LaunchSpec::Uri(launch_uri(&e.game_id)),
        playtime_secs: None,
        last_played: None,
        size_bytes: None,
        art_url: None,
        xrefs: vec![(UBISOFT_ID.into(), e.game_id.clone())],
    })
}

pub struct UbisoftProvider {
    registry: Box<dyn UbisoftRegistryReader>,
}

impl Default for UbisoftProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl UbisoftProvider {
    pub fn new() -> Self {
        Self {
            registry: Box::new(SystemUbisoftRegistry),
        }
    }

    pub fn with_registry(mut self, r: Box<dyn UbisoftRegistryReader>) -> Self {
        self.registry = r;
        self
    }
}

impl Provider for UbisoftProvider {
    fn id(&self) -> ProviderId {
        ProviderId::new(UBISOFT_ID)
    }

    fn name(&self) -> &'static str {
        "Ubisoft Connect"
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![Capability::ScanInstalled, Capability::Launch]
    }

    fn scan_installed(&self, _opts: &ScanOptions) -> Result<Vec<DiscoveredGame>> {
        let mut out: Vec<DiscoveredGame> = self
            .registry
            .entries()
            .iter()
            .filter_map(entry_game)
            .collect();
        out.sort_by(|a, b| a.external_id.cmp(&b.external_id));
        out.dedup_by(|a, b| a.external_id == b.external_id);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(Vec<UbisoftEntry>);
    impl UbisoftRegistryReader for Fake {
        fn entries(&self) -> Vec<UbisoftEntry> {
            self.0.clone()
        }
    }

    fn e(id: &str, dir: &str) -> UbisoftEntry {
        UbisoftEntry {
            game_id: id.into(),
            install_dir: dir.into(),
        }
    }

    #[test]
    fn folder_name_becomes_title_and_launch_is_uplay() {
        let g = entry_game(&e("720", r"C:\Games\Far Cry 6\")).unwrap();
        assert_eq!(g.title, "Far Cry 6");
        assert!(matches!(&g.launch, LaunchSpec::Uri(u) if u == "uplay://launch/720/0"));
        assert!(entry_game(&e("x1", "C:/G/A")).is_none());
        assert!(entry_game(&e("5", "")).is_none());
    }

    #[test]
    fn scan_dedupes_and_drops_bad_entries() {
        let p = UbisoftProvider::new().with_registry(Box::new(Fake(vec![
            e("9", "C:/G/B"),
            e("3", "C:/G/A"),
            e("3", "C:/G/A2"),
            e("bad", "C:/G/C"),
        ])));
        let ids: Vec<_> = p
            .scan_installed(&ScanOptions::default())
            .unwrap()
            .into_iter()
            .map(|g| g.external_id)
            .collect();
        assert_eq!(ids, ["3", "9"]);
    }
}
