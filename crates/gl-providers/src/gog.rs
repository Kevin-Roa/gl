//! GOG: installed games from the Windows registry or `goggame-*.info` files, owned games from the local
//! GOG Galaxy database (best effort, the schema is not documented).

use crate::{emulator::split_args, sanitize_text, sqlite};
use gl_core::{
    Capability, DiscoveredGame, Error, LaunchSpec, Provider, ProviderConfig, ProviderId, Result,
    ScanOptions,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

pub const GOG_ID: &str = "gog";

/// One game under `HKLM\SOFTWARE\WOW6432Node\GOG.com\Games`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GogRegistryEntry {
    pub game_id: String,
    pub game_name: String,
    pub path: String,
    pub exe: String,
    pub launch_command: String,
    pub working_dir: String,
}

/// Reads the registry; abstracted for tests and non-Windows hosts.
pub trait GogRegistryReader: Send + Sync {
    fn entries(&self) -> Vec<GogRegistryEntry>;
}

#[derive(Default)]
pub struct SystemGogRegistry;

impl GogRegistryReader for SystemGogRegistry {
    #[cfg(windows)]
    fn entries(&self) -> Vec<GogRegistryEntry> {
        use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
        let Ok(games) =
            RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\WOW6432Node\GOG.com\Games")
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for name in games.enum_keys().flatten() {
            let Ok(k) = games.open_subkey(&name) else {
                continue;
            };
            let s = |v: &str| k.get_value::<String, _>(v).unwrap_or_default();
            let id = s("gameID");
            out.push(GogRegistryEntry {
                game_id: if id.is_empty() { name.clone() } else { id },
                game_name: s("gameName"),
                path: s("path"),
                exe: s("exe"),
                launch_command: s("launchCommand"),
                working_dir: s("workingDir"),
            });
        }
        out
    }

    #[cfg(not(windows))]
    fn entries(&self) -> Vec<GogRegistryEntry> {
        Vec::new()
    }
}

/// Default Galaxy database location for `os` (Galaxy does not exist on Linux).
pub(crate) fn galaxy_db_for(os: crate::HostOs, program_data: Option<&Path>) -> Option<PathBuf> {
    use crate::HostOs;
    match os {
        HostOs::Windows => program_data.map(|p| p.join(r"GOG.com\Galaxy\storage\galaxy-2.0.db")),
        HostOs::MacOs => Some(PathBuf::from(
            "/Users/Shared/GOG.com/Galaxy/Storage/galaxy-2.0.db",
        )),
        HostOs::Linux => None,
    }
}

pub fn galaxy_uri(game_id: &str) -> String {
    format!("goggalaxy://openGameView/{game_id}")
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_digit())
}

fn exe_spec(exe: PathBuf, args: Vec<String>, cwd: Option<PathBuf>) -> LaunchSpec {
    LaunchSpec::Exe {
        cwd: cwd.or_else(|| exe.parent().map(Path::to_path_buf)),
        path: exe,
        args,
        env: BTreeMap::new(),
    }
}

fn xrefs(id: &str) -> Vec<(String, String)> {
    vec![
        (GOG_ID.into(), id.into()),
        ("gog_launch_uri".into(), galaxy_uri(id)),
    ]
}

/// Convert a registry entry. Entries without a plausible id or name are dropped. The registry has no
/// structured arguments, so the bare exe is launched; `launchCommand` is only used when `exe` is empty
/// and then only its first quoted token.
pub fn registry_game(e: &GogRegistryEntry) -> Option<DiscoveredGame> {
    if !valid_id(&e.game_id) {
        return None;
    }
    let title = sanitize_text(&e.game_name, 256);
    if title.is_empty() {
        return None;
    }
    let root = (!e.path.is_empty()).then(|| PathBuf::from(&e.path));
    let exe_text = if e.exe.is_empty() {
        split_args(&e.launch_command)
            .into_iter()
            .next()
            .unwrap_or_default()
    } else {
        e.exe.clone()
    };
    let exe = if exe_text.is_empty() {
        None
    } else if Path::new(&exe_text).is_absolute() {
        Some(PathBuf::from(&exe_text))
    } else {
        root.as_ref().map(|r| r.join(&exe_text))
    };
    let launch = match exe {
        Some(exe) => exe_spec(
            exe,
            Vec::new(),
            (!e.working_dir.is_empty()).then(|| PathBuf::from(&e.working_dir)),
        ),
        None => LaunchSpec::Uri(galaxy_uri(&e.game_id)),
    };
    Some(DiscoveredGame {
        external_id: e.game_id.clone(),
        title,
        install_path: root,
        installed: true,
        launch,
        playtime_secs: None,
        last_played: None,
        size_bytes: None,
        art_url: None,
        xrefs: xrefs(&e.game_id),
    })
}

/// Parse a `goggame-<id>.info` file located in `dir`. DLC (`rootGameId` differing from `gameId`) is skipped.
pub fn parse_info(text: &str, dir: &Path) -> Option<DiscoveredGame> {
    let v: Value = serde_json::from_str(text).ok()?;
    let as_id = |k: &str| match v.get(k)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    let id = as_id("gameId")?;
    if !valid_id(&id) {
        return None;
    }
    if let Some(root) = as_id("rootGameId")
        && root != id
    {
        return None;
    }
    let title = sanitize_text(v.get("name")?.as_str()?, 256);
    if title.is_empty() {
        return None;
    }
    let tasks = v.get("playTasks").and_then(Value::as_array);
    let is_game = |t: &&Value| {
        t.get("type").and_then(Value::as_str) == Some("FileTask")
            && t.get("category").and_then(Value::as_str).unwrap_or("game") == "game"
    };
    let task = tasks.and_then(|ts| {
        ts.iter()
            .filter(is_game)
            .find(|t| t.get("isPrimary").and_then(Value::as_bool) == Some(true))
            .or_else(|| ts.iter().find(is_game))
    });
    let launch = task
        .and_then(|t| {
            let rel = t.get("path")?.as_str()?.replace('\\', "/");
            if rel.is_empty() || rel.starts_with('/') || rel.split('/').any(|c| c == "..") {
                return None;
            }
            let args = t
                .get("arguments")
                .and_then(Value::as_str)
                .map(split_args)
                .unwrap_or_default();
            let cwd = t
                .get("workingDir")
                .and_then(Value::as_str)
                .map(|w| w.replace('\\', "/"))
                .filter(|w| {
                    !w.is_empty() && !w.starts_with('/') && !w.split('/').any(|c| c == "..")
                })
                .map(|w| dir.join(w));
            Some(exe_spec(dir.join(rel), args, cwd))
        })
        .unwrap_or_else(|| LaunchSpec::Uri(galaxy_uri(&id)));
    Some(DiscoveredGame {
        external_id: id.clone(),
        title,
        install_path: Some(dir.to_path_buf()),
        installed: true,
        launch,
        playtime_secs: None,
        last_played: None,
        size_bytes: None,
        art_url: None,
        xrefs: xrefs(&id),
    })
}

fn scan_info_dir(dir: &Path, out: &mut Vec<DiscoveredGame>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                let n = n.to_lowercase();
                n.starts_with("goggame-") && n.ends_with(".info")
            })
        })
        .collect();
    files.sort();
    for f in files {
        if let Ok(text) = std::fs::read_to_string(&f)
            && let Some(g) = parse_info(&text, dir)
        {
            out.push(g);
        }
    }
}

/// Build an owned (not installed) game from a Galaxy release key and its piece JSON blobs.
pub fn galaxy_game(
    release_key: &str,
    title_json: Option<&str>,
    images_json: Option<&str>,
) -> Option<DiscoveredGame> {
    let id = release_key.strip_prefix("gog_")?;
    if !valid_id(id) {
        return None;
    }
    let title = title_json
        .and_then(|j| serde_json::from_str::<Value>(j).ok())
        .and_then(|v| v.get("title").and_then(Value::as_str).map(str::to_string))
        .map(|t| sanitize_text(&t, 256))
        .filter(|t| !t.is_empty())?;
    let art = images_json
        .and_then(|j| serde_json::from_str::<Value>(j).ok())
        .and_then(|v| {
            ["verticalCover", "squareIcon", "background"]
                .iter()
                .find_map(|k| v.get(k).and_then(Value::as_str).map(str::to_string))
        })
        .filter(|u| u.starts_with("https://"));
    Some(DiscoveredGame {
        external_id: id.to_string(),
        title,
        install_path: None,
        installed: false,
        launch: LaunchSpec::Uri(galaxy_uri(id)),
        playtime_secs: None,
        last_played: None,
        size_bytes: None,
        art_url: art,
        xrefs: xrefs(id),
    })
}

pub struct GogProvider {
    registry: Box<dyn GogRegistryReader>,
    galaxy_db: Option<PathBuf>,
}

impl Default for GogProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl GogProvider {
    pub fn new() -> Self {
        let program_data = std::env::var_os("ProgramData").map(PathBuf::from);
        Self {
            registry: Box::new(SystemGogRegistry),
            galaxy_db: galaxy_db_for(crate::HostOs::current(), program_data.as_deref()),
        }
    }

    pub fn with_registry(mut self, r: Box<dyn GogRegistryReader>) -> Self {
        self.registry = r;
        self
    }

    pub fn with_galaxy_db(mut self, p: Option<PathBuf>) -> Self {
        self.galaxy_db = p;
        self
    }

    fn read_galaxy(path: &Path) -> Result<Vec<DiscoveredGame>> {
        let copy = sqlite::open_copy(path, "gog")?;
        let err = |e: rusqlite::Error| Error::Other(format!("gog galaxy db: {e}"));
        let mut st = copy
            .conn
            .prepare(
                "SELECT gp.releaseKey, t.type, gp.value FROM GamePieces gp \
                 JOIN GamePieceTypes t ON t.id = gp.gamePieceTypeId \
                 WHERE t.type IN ('originalTitle','title','originalImages') \
                 AND gp.releaseKey IN (SELECT releaseKey FROM OwnedGames) \
                 AND gp.releaseKey LIKE 'gog\\_%' ESCAPE '\\'",
            )
            .map_err(err)?;
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(err)?;
        // key -> [originalTitle, title, images]
        let mut by_key: BTreeMap<String, [Option<String>; 3]> = BTreeMap::new();
        for (key, ty, val) in rows.flatten() {
            let slot = match ty.as_str() {
                "originalTitle" => 0,
                "title" => 1,
                _ => 2,
            };
            by_key.entry(key).or_default()[slot] = val;
        }
        Ok(by_key
            .into_iter()
            .filter_map(|(k, [orig, title, imgs])| {
                galaxy_game(&k, orig.as_deref().or(title.as_deref()), imgs.as_deref())
            })
            .collect())
    }
}

impl Provider for GogProvider {
    fn id(&self) -> ProviderId {
        ProviderId::new(GOG_ID)
    }

    fn name(&self) -> &'static str {
        "GOG"
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![
            Capability::ScanInstalled,
            Capability::ListOwned,
            Capability::Launch,
        ]
    }

    fn scan_installed(&self, opts: &ScanOptions) -> Result<Vec<DiscoveredGame>> {
        let mut out: Vec<DiscoveredGame> = self
            .registry
            .entries()
            .iter()
            .filter_map(registry_game)
            .collect();
        for dir in &opts.extra_dirs {
            scan_info_dir(dir, &mut out);
            if let Ok(rd) = std::fs::read_dir(dir) {
                let mut subs: Vec<PathBuf> = rd
                    .flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .map(|e| e.path())
                    .collect();
                subs.sort();
                for s in subs {
                    scan_info_dir(&s, &mut out);
                }
            }
        }
        let mut seen = HashSet::new();
        out.retain(|g| seen.insert(g.external_id.clone()));
        Ok(out)
    }

    fn list_owned(&self, _cfg: &ProviderConfig) -> Result<Vec<DiscoveredGame>> {
        match &self.galaxy_db {
            Some(p) => Self::read_galaxy(p),
            None => Err(Error::Unsupported(
                "GOG Galaxy database not available".into(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn galaxy_db_per_os() {
        use crate::HostOs;
        let w = galaxy_db_for(HostOs::Windows, Some(Path::new(r"C:\PD"))).unwrap();
        assert!(w.ends_with("galaxy-2.0.db"));
        assert!(galaxy_db_for(HostOs::Windows, None).is_none());
        assert!(galaxy_db_for(HostOs::Linux, Some(Path::new("/x"))).is_none());
        assert!(galaxy_db_for(HostOs::MacOs, None).is_some());
    }

    struct FakeReg(Vec<GogRegistryEntry>);
    impl GogRegistryReader for FakeReg {
        fn entries(&self) -> Vec<GogRegistryEntry> {
            self.0.clone()
        }
    }

    fn entry(id: &str, name: &str) -> GogRegistryEntry {
        GogRegistryEntry {
            game_id: id.into(),
            game_name: name.into(),
            path: "/g/Witcher".into(),
            exe: "/g/Witcher/witcher3.exe".into(),
            ..Default::default()
        }
    }

    #[test]
    fn registry_entry_becomes_exe_launch_with_uri_xref() {
        let g = registry_game(&entry("1207664643", "The Witcher 3")).unwrap();
        assert_eq!(g.external_id, "1207664643");
        assert!(
            matches!(&g.launch, LaunchSpec::Exe { path, .. } if path.ends_with("witcher3.exe"))
        );
        assert!(g.xrefs.contains(&(
            "gog_launch_uri".into(),
            "goggalaxy://openGameView/1207664643".into()
        )));
    }

    #[test]
    fn registry_without_exe_falls_back_to_uri_and_bad_ids_dropped() {
        let mut e = entry("42", "X");
        e.exe.clear();
        assert!(matches!(
            registry_game(&e).unwrap().launch,
            LaunchSpec::Uri(_)
        ));
        assert!(registry_game(&entry("abc", "X")).is_none());
        assert!(registry_game(&entry("42", "  ")).is_none());
    }

    const INFO: &str = r#"{"gameId":"1207658924","rootGameId":"1207658924","name":"Stardew Valley",
        "playTasks":[{"category":"document","type":"URLTask","link":"x"},
        {"isPrimary":true,"category":"game","path":"Stardew Valley.exe","type":"FileTask","arguments":"--fast \"a b\""}]}"#;

    #[test]
    fn info_file_parses_and_skips_dlc() {
        let dir = Path::new("/games/SV");
        let g = parse_info(INFO, dir).unwrap();
        assert_eq!(g.title, "Stardew Valley");
        match g.launch {
            LaunchSpec::Exe { path, args, .. } => {
                assert_eq!(path, dir.join("Stardew Valley.exe"));
                assert_eq!(args, ["--fast", "a b"]);
            }
            o => panic!("{o:?}"),
        }
        let dlc = INFO.replace("\"rootGameId\":\"1207658924\"", "\"rootGameId\":\"999\"");
        assert!(parse_info(&dlc, dir).is_none());
        assert!(parse_info("nope", dir).is_none());
        let traversal = INFO.replace("Stardew Valley.exe", "../evil.exe");
        assert!(matches!(
            parse_info(&traversal, dir).unwrap().launch,
            LaunchSpec::Uri(_)
        ));
    }

    #[test]
    fn scan_merges_registry_and_info_dirs_and_dedupes() {
        let tmp = tempfile::tempdir().unwrap();
        let sv = tmp.path().join("Stardew Valley");
        std::fs::create_dir_all(&sv).unwrap();
        std::fs::write(sv.join("goggame-1207658924.info"), INFO).unwrap();
        let p = GogProvider::new()
            .with_registry(Box::new(FakeReg(vec![
                entry("1207658924", "Dup"),
                entry("5", "Other"),
            ])))
            .with_galaxy_db(None);
        let opts = ScanOptions {
            extra_dirs: vec![tmp.path().to_path_buf()],
            max_depth: None,
        };
        let games = p.scan_installed(&opts).unwrap();
        let ids: Vec<_> = games.iter().map(|g| g.external_id.as_str()).collect();
        assert_eq!(ids, ["1207658924", "5"]);
        assert_eq!(games[0].title, "Dup");
        assert!(matches!(
            p.list_owned(&Default::default()),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn galaxy_db_lists_owned_games() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("galaxy-2.0.db");
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE GamePieceTypes(id INTEGER PRIMARY KEY, type TEXT);
             CREATE TABLE GamePieces(releaseKey TEXT, gamePieceTypeId INTEGER, value TEXT);
             CREATE TABLE OwnedGames(releaseKey TEXT);
             INSERT INTO GamePieceTypes VALUES (1,'originalTitle'),(2,'originalImages'),(3,'allGameReleases');
             INSERT INTO GamePieces VALUES
              ('gog_100',1,'{\"title\":\"Game One\"}'),
              ('gog_100',2,'{\"verticalCover\":\"https://x/y.jpg\"}'),
              ('gog_200',1,'{\"title\":\"Not Owned\"}'),
              ('steam_5',1,'{\"title\":\"Steam Thing\"}'),
              ('gog_300',3,'{}');
             INSERT INTO OwnedGames VALUES ('gog_100'),('steam_5'),('gog_300');",
        )
        .unwrap();
        drop(c);
        let p = GogProvider::new()
            .with_registry(Box::new(FakeReg(vec![])))
            .with_galaxy_db(Some(db));
        let owned = p.list_owned(&Default::default()).unwrap();
        assert_eq!(owned.len(), 1);
        assert_eq!(owned[0].title, "Game One");
        assert_eq!(owned[0].art_url.as_deref(), Some("https://x/y.jpg"));
        assert!(!owned[0].installed);
    }

    #[test]
    fn missing_galaxy_db_is_unsupported() {
        let p = GogProvider::new().with_galaxy_db(Some(PathBuf::from("/no/such.db")));
        assert!(matches!(
            p.list_owned(&Default::default()),
            Err(Error::Unsupported(_))
        ));
    }
}
