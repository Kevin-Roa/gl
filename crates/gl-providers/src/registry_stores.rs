//! EA app and Battle.net: neither launcher has a documented local library, so installed games are
//! found from registry entries (and, for EA, the default `EA Games` folders) and launched through
//! their largest plausible executable. Windows only; elsewhere the registry readers return nothing.

use crate::{sanitize_text, scanner::find_best_exe};
use gl_core::{Capability, DiscoveredGame, LaunchSpec, Provider, ProviderId, Result, ScanOptions};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

pub const EA_ID: &str = "ea";
pub const BATTLENET_ID: &str = "battlenet";
const EXE_DEPTH: usize = 3;

/// A game folder reported by a launcher's registry keys.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstallEntry {
    /// Display name when the registry has one; otherwise the folder name is used.
    pub name: String,
    pub dir: String,
}

/// Reads the registry; abstracted for tests and non-Windows hosts.
pub trait InstallReader: Send + Sync {
    fn entries(&self) -> Vec<InstallEntry>;
}

/// Stable id from a title: lowercase alphanumerics joined by `-`.
fn slug(title: &str) -> String {
    title
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// Build a game from an install folder; `None` when there is no usable title or executable.
pub fn game_from_install(provider: &str, name: &str, dir: &Path) -> Option<DiscoveredGame> {
    let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned());
    let title = [name.to_string(), folder.unwrap_or_default()]
        .into_iter()
        .map(|t| sanitize_text(&t, 256))
        .find(|t| !t.is_empty())?;
    let id = slug(&title);
    if id.is_empty() {
        return None;
    }
    let (exe, size) = find_best_exe(dir, EXE_DEPTH)?;
    Some(DiscoveredGame {
        external_id: id.clone(),
        title,
        install_path: Some(dir.to_path_buf()),
        installed: true,
        launch: LaunchSpec::Exe {
            cwd: exe.parent().map(Path::to_path_buf),
            path: exe,
            args: Vec::new(),
            env: BTreeMap::new(),
        },
        playtime_secs: None,
        last_played: None,
        size_bytes: Some(size),
        art_url: None,
        xrefs: vec![(provider.to_string(), id)],
    })
}

fn collect(provider: &str, entries: &[InstallEntry], roots: &[PathBuf]) -> Vec<DiscoveredGame> {
    let mut found: Vec<(String, PathBuf)> = entries
        .iter()
        .filter(|e| !e.dir.is_empty())
        .map(|e| (e.name.clone(), PathBuf::from(e.dir.replace('\\', "/"))))
        .collect();
    for r in roots {
        if let Ok(rd) = std::fs::read_dir(r) {
            found.extend(
                rd.flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .map(|e| (String::new(), e.path())),
            );
        }
    }
    let mut seen = HashSet::new();
    let mut out: Vec<DiscoveredGame> = found
        .iter()
        .filter_map(|(n, d)| game_from_install(provider, n, d))
        .filter(|g| seen.insert(g.external_id.clone()))
        .collect();
    out.sort_by(|a, b| a.external_id.cmp(&b.external_id));
    out
}

#[cfg(windows)]
mod sys {
    use super::InstallEntry;
    use winreg::{
        RegKey,
        enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY},
    };

    /// `HKLM\SOFTWARE\WOW6432Node\EA Games\<title>` with an `Install Dir` value.
    pub fn ea() -> Vec<InstallEntry> {
        let Ok(games) =
            RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\WOW6432Node\EA Games")
        else {
            return Vec::new();
        };
        games
            .enum_keys()
            .flatten()
            .filter_map(|name| {
                let dir: String = games
                    .open_subkey(&name)
                    .ok()?
                    .get_value("Install Dir")
                    .ok()?;
                Some(InstallEntry { name, dir })
            })
            .collect()
    }

    /// Uninstall entries published by Blizzard, excluding the Battle.net client itself.
    pub fn battlenet() -> Vec<InstallEntry> {
        let mut out = Vec::new();
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let Ok(un) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
                KEY_READ | view,
            ) else {
                continue;
            };
            for k in un.enum_keys().flatten() {
                let Ok(sk) = un.open_subkey(&k) else { continue };
                let s = |v: &str| sk.get_value::<String, _>(v).unwrap_or_default();
                let (name, publisher) = (s("DisplayName"), s("Publisher"));
                if publisher.contains("Blizzard Entertainment") && !name.starts_with("Battle.net") {
                    out.push(InstallEntry {
                        name,
                        dir: s("InstallLocation"),
                    });
                }
            }
        }
        out
    }
}

#[derive(Default)]
pub struct SystemEaRegistry;
impl InstallReader for SystemEaRegistry {
    fn entries(&self) -> Vec<InstallEntry> {
        #[cfg(windows)]
        return sys::ea();
        #[cfg(not(windows))]
        Vec::new()
    }
}

#[derive(Default)]
pub struct SystemBattlenetRegistry;
impl InstallReader for SystemBattlenetRegistry {
    fn entries(&self) -> Vec<InstallEntry> {
        #[cfg(windows)]
        return sys::battlenet();
        #[cfg(not(windows))]
        Vec::new()
    }
}

pub struct EaProvider {
    registry: Box<dyn InstallReader>,
    roots: Vec<PathBuf>,
}

impl Default for EaProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl EaProvider {
    pub fn new() -> Self {
        let roots = if cfg!(windows) {
            ["ProgramFiles", "ProgramFiles(x86)"]
                .iter()
                .filter_map(std::env::var_os)
                .map(|p| PathBuf::from(p).join("EA Games"))
                .collect()
        } else {
            Vec::new()
        };
        Self {
            registry: Box::new(SystemEaRegistry),
            roots,
        }
    }

    pub fn with_registry(mut self, r: Box<dyn InstallReader>) -> Self {
        self.registry = r;
        self
    }

    pub fn with_roots(mut self, roots: Vec<PathBuf>) -> Self {
        self.roots = roots;
        self
    }
}

impl Provider for EaProvider {
    fn id(&self) -> ProviderId {
        ProviderId::new(EA_ID)
    }

    fn name(&self) -> &'static str {
        "EA app"
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![Capability::ScanInstalled, Capability::Launch]
    }

    fn scan_installed(&self, opts: &ScanOptions) -> Result<Vec<DiscoveredGame>> {
        let mut roots = self.roots.clone();
        roots.extend(opts.extra_dirs.iter().cloned());
        Ok(collect(EA_ID, &self.registry.entries(), &roots))
    }
}

pub struct BattlenetProvider {
    registry: Box<dyn InstallReader>,
}

impl Default for BattlenetProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl BattlenetProvider {
    pub fn new() -> Self {
        Self {
            registry: Box::new(SystemBattlenetRegistry),
        }
    }

    pub fn with_registry(mut self, r: Box<dyn InstallReader>) -> Self {
        self.registry = r;
        self
    }
}

impl Provider for BattlenetProvider {
    fn id(&self) -> ProviderId {
        ProviderId::new(BATTLENET_ID)
    }

    fn name(&self) -> &'static str {
        "Battle.net"
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![Capability::ScanInstalled, Capability::Launch]
    }

    fn scan_installed(&self, opts: &ScanOptions) -> Result<Vec<DiscoveredGame>> {
        Ok(collect(
            BATTLENET_ID,
            &self.registry.entries(),
            &opts.extra_dirs,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fake(Vec<InstallEntry>);
    impl InstallReader for Fake {
        fn entries(&self) -> Vec<InstallEntry> {
            self.0.clone()
        }
    }

    fn game_dir(root: &Path, name: &str, exe: &str) -> PathBuf {
        let d = root.join(name);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join(exe), vec![0u8; 64]).unwrap();
        d
    }

    #[test]
    fn slug_ids_are_stable() {
        assert_eq!(slug("Mass Effect™ Legendary"), "mass-effect-legendary");
        assert_eq!(slug("!!"), "");
    }

    #[test]
    fn ea_merges_registry_and_roots_and_dedupes() {
        let tmp = tempfile::tempdir().unwrap();
        let roots = tmp.path().join("EA Games");
        let reg_dir = game_dir(tmp.path(), "Anywhere", "fifa.exe");
        game_dir(&roots, "Apex", "apex.exe");
        game_dir(&roots, "Dup", "dup.exe");
        fs::create_dir_all(roots.join("Empty")).unwrap();
        let p = EaProvider::new()
            .with_roots(vec![roots])
            .with_registry(Box::new(Fake(vec![
                InstallEntry {
                    name: "FIFA 24".into(),
                    dir: reg_dir.to_string_lossy().into(),
                },
                InstallEntry {
                    name: "Dup".into(),
                    dir: String::new(),
                },
            ])));
        let games = p.scan_installed(&ScanOptions::default()).unwrap();
        let ids: Vec<_> = games.iter().map(|g| g.external_id.as_str()).collect();
        assert_eq!(ids, ["apex", "dup", "fifa-24"]);
        assert!(
            matches!(&games[0].launch, LaunchSpec::Exe { path, .. } if path.ends_with("apex.exe"))
        );
        assert_eq!(games[2].title, "FIFA 24");
    }

    #[test]
    fn battlenet_uses_registry_entries_only_and_skips_empty_installs() {
        let tmp = tempfile::tempdir().unwrap();
        let d = game_dir(tmp.path(), "Overwatch", "Overwatch.exe");
        let p = BattlenetProvider::new().with_registry(Box::new(Fake(vec![
            InstallEntry {
                name: "Overwatch 2".into(),
                dir: d.to_string_lossy().into(),
            },
            InstallEntry {
                name: "Gone".into(),
                dir: "/no/such/dir".into(),
            },
        ])));
        let games = p.scan_installed(&ScanOptions::default()).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].external_id, "overwatch-2");
        assert_eq!(
            games[0].xrefs,
            [("battlenet".to_string(), "overwatch-2".to_string())]
        );
    }
}
