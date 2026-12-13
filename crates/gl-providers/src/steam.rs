//! Steam: local library scan (libraryfolders.vdf + appmanifest_*.acf), Web API ownership, running detection.

use crate::{sanitize_text, vdf};
use gl_core::{
    Capability, DiscoveredGame, Error, LaunchSpec, Provider, ProviderConfig, ProviderId, Result,
    ScanOptions,
};
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
    time::Duration,
};

const CDN: &str = "https://cdn.cloudflare.steamstatic.com/steam/apps";
const API_BASE: &str = "https://api.steampowered.com";
const STATE_FULLY_INSTALLED: u64 = 4;

/// App ids that are tooling rather than games.
const NON_GAME_IDS: &[u64] = &[
    228980, 1070560, 1391110, 1628350, 1493710, 1826330, 2180100, 250820, 431960,
];
const NON_GAME_PREFIXES: &[&str] = &[
    "steamworks common redistributables",
    "steam linux runtime",
    "proton",
    "steam controller configs",
    "steamvr",
    "wallpaper engine",
];

/// Source of the currently running Steam app id (injectable for tests).
pub trait RunningAppReader: Send + Sync {
    /// Returns 0 when no game is running.
    fn running_app_id(&self) -> Result<u32>;
}

#[derive(Default)]
pub struct RegistryRunningApp;

impl RunningAppReader for RegistryRunningApp {
    #[cfg(windows)]
    fn running_app_id(&self) -> Result<u32> {
        use winreg::{RegKey, enums::HKEY_CURRENT_USER};
        let key = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey("Software\\Valve\\Steam")
            .map_err(|e| Error::NotFound(format!("steam registry key: {e}")))?;
        key.get_value::<u32, _>("RunningAppID")
            .map_err(|e| Error::Other(format!("RunningAppID: {e}")))
    }

    #[cfg(not(windows))]
    fn running_app_id(&self) -> Result<u32> {
        Err(Error::Unsupported(
            "steam running detection is Windows-only".into(),
        ))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AppManifest {
    pub appid: u64,
    pub name: String,
    pub installdir: String,
    pub size_on_disk: Option<u64>,
    pub last_played: Option<i64>,
    pub state_flags: u64,
}

pub fn parse_app_manifest(text: &str) -> Option<AppManifest> {
    let doc = vdf::parse(text).ok()?;
    let app = doc.get("AppState")?;
    let appid = app.get_str("appid")?.trim().parse().ok()?;
    let name = sanitize_text(app.get_str("name").unwrap_or(""), 256);
    let installdir = app.get_str("installdir")?.to_string();
    let num = |k: &str| app.get_str(k).and_then(|s| s.trim().parse::<u64>().ok());
    Some(AppManifest {
        appid,
        name: if name.is_empty() {
            format!("App {appid}")
        } else {
            name
        },
        installdir,
        size_on_disk: num("SizeOnDisk"),
        last_played: num("LastPlayed")
            .filter(|&t| t > 0)
            .and_then(|t| i64::try_from(t).ok()),
        state_flags: num("StateFlags").unwrap_or(0),
    })
}

/// Library root directories (those containing `steamapps`) listed in libraryfolders.vdf.
pub fn parse_library_folders(text: &str) -> Vec<PathBuf> {
    let Ok(doc) = vdf::parse(text) else {
        return Vec::new();
    };
    let Some(root) = doc.get("libraryfolders") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, val) in root.entries() {
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let path = match val {
            vdf::Value::Str(p) => Some(p.as_str()),
            obj => obj.get_str("path"),
        };
        if let Some(p) = path.filter(|p| !p.is_empty()) {
            out.push(PathBuf::from(p));
        }
    }
    out
}

pub fn is_non_game(appid: u64, name: &str) -> bool {
    if NON_GAME_IDS.contains(&appid) {
        return true;
    }
    let lower = name.to_lowercase();
    NON_GAME_PREFIXES.iter().any(|p| lower.starts_with(p))
}

pub fn header_art_url(appid: u64) -> String {
    format!("{CDN}/{appid}/header.jpg")
}

pub(crate) fn launch_uri(appid: u64) -> LaunchSpec {
    LaunchSpec::Uri(format!("steam://rungameid/{appid}"))
}

fn safe_relative(p: &str) -> bool {
    !p.is_empty()
        && Path::new(p)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

pub fn find_steam_root() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use winreg::{RegKey, enums::HKEY_CURRENT_USER};
        if let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey("Software\\Valve\\Steam")
            && let Ok(p) = key.get_value::<String, _>("SteamPath")
        {
            let p = PathBuf::from(p);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    default_steam_paths().into_iter().find(|p| p.is_dir())
}

fn default_steam_paths() -> Vec<PathBuf> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    steam_path_candidates(
        crate::HostOs::current(),
        env("HOME").as_deref(),
        env("ProgramFiles(x86)").as_deref(),
    )
}

/// Default Steam install locations for `os` (pure; existence is checked by the caller).
pub(crate) fn steam_path_candidates(
    os: crate::HostOs,
    home: Option<&Path>,
    program_files_x86: Option<&Path>,
) -> Vec<PathBuf> {
    use crate::HostOs;
    let mut v = Vec::new();
    match os {
        HostOs::Windows => {
            if let Some(p) = program_files_x86 {
                v.push(p.join("Steam"));
            }
            v.push(PathBuf::from(r"C:\Program Files (x86)\Steam"));
            v.push(PathBuf::from(r"C:\Program Files\Steam"));
        }
        HostOs::MacOs => {
            if let Some(h) = home {
                v.push(h.join("Library/Application Support/Steam"));
            }
        }
        HostOs::Linux => {
            if let Some(h) = home {
                v.push(h.join(".steam/steam"));
                v.push(h.join(".local/share/Steam"));
                v.push(h.join(".steam/root"));
                v.push(h.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"));
                v.push(h.join("snap/steam/common/.local/share/Steam"));
            }
        }
    }
    v
}

pub struct SteamProvider {
    root: Option<PathBuf>,
    running: Box<dyn RunningAppReader>,
    api_base: String,
}

impl Default for SteamProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl SteamProvider {
    pub fn new() -> Self {
        Self {
            root: None,
            running: Box::new(RegistryRunningApp),
            api_base: API_BASE.to_string(),
        }
    }

    /// Use a fixed Steam install directory instead of auto-detecting.
    pub fn with_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.root = Some(root.into());
        self
    }

    pub fn with_running_reader(mut self, r: Box<dyn RunningAppReader>) -> Self {
        self.running = r;
        self
    }

    pub fn with_api_base(mut self, base: impl Into<String>) -> Self {
        self.api_base = base.into();
        self
    }

    /// Every `steamapps` directory to scan, deduplicated.
    fn steamapps_dirs(&self, opts: &ScanOptions) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(root) = self.root.clone().or_else(find_steam_root) {
            let apps = root.join("steamapps");
            if let Ok(text) = std::fs::read_to_string(apps.join("libraryfolders.vdf")) {
                for lib in parse_library_folders(&text) {
                    dirs.push(lib.join("steamapps"));
                }
            }
            dirs.insert(0, apps);
        }
        for extra in &opts.extra_dirs {
            let apps = extra.join("steamapps");
            dirs.push(if apps.is_dir() { apps } else { extra.clone() });
        }
        let mut seen = HashSet::new();
        dirs.retain(|d| seen.insert(d.canonicalize().unwrap_or_else(|_| d.clone())));
        dirs.retain(|d| d.is_dir());
        dirs
    }

    fn scan_dir(dir: &Path, seen: &mut HashSet<u64>, out: &mut Vec<DiscoveredGame>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("appmanifest_") && n.ends_with(".acf"))
            })
            .collect();
        files.sort();
        for f in files {
            let Ok(text) = std::fs::read_to_string(&f) else {
                continue;
            };
            let Some(m) = parse_app_manifest(&text) else {
                continue;
            };
            if m.state_flags & STATE_FULLY_INSTALLED == 0
                || is_non_game(m.appid, &m.name)
                || !seen.insert(m.appid)
            {
                continue;
            }
            let install =
                safe_relative(&m.installdir).then(|| dir.join("common").join(&m.installdir));
            out.push(DiscoveredGame {
                external_id: m.appid.to_string(),
                title: m.name,
                install_path: install,
                installed: true,
                launch: launch_uri(m.appid),
                playtime_secs: None,
                last_played: m.last_played,
                size_bytes: m.size_on_disk,
                art_url: Some(header_art_url(m.appid)),
                xrefs: vec![("steam".into(), m.appid.to_string())],
            });
        }
    }
}

/// User-facing explanation when Steam hides the game list.
pub const PRIVATE_HELP: &str = "Steam game details are private (or the Steam ID is wrong). In Steam open Profile > Edit Profile > Privacy Settings, set \"Game details\" to Public and untick \"Always keep my total playtime private\", then sync again.";

/// Parse a GetOwnedGames response body. Missing `games` with no `game_count` means a private profile.
pub fn parse_owned_games(body: &str) -> Result<Vec<DiscoveredGame>> {
    let json: serde_json::Value = serde_json::from_str(body).map_err(|_| {
        Error::Other(
            "Steam returned a web page instead of a games list. Check the Web API key and try again."
                .into(),
        )
    })?;
    let resp = json.get("response").ok_or_else(|| {
        Error::Other(
            "Steam returned an unexpected reply (no \"response\"); try again later.".into(),
        )
    })?;
    let Some(games) = resp.get("games").and_then(|g| g.as_array()) else {
        return if resp.get("game_count").and_then(|c| c.as_u64()) == Some(0) {
            Ok(Vec::new())
        } else {
            Err(Error::Auth(PRIVATE_HELP.into()))
        };
    };
    let mut out = Vec::new();
    for g in games {
        let Some(appid) = g.get("appid").and_then(|v| v.as_u64()) else {
            continue;
        };
        if is_non_game(appid, "") {
            continue;
        }
        let name = sanitize_text(g.get("name").and_then(|v| v.as_str()).unwrap_or(""), 256);
        let name = if name.is_empty() {
            format!("App {appid}")
        } else {
            name
        };
        if is_non_game(appid, &name) {
            continue;
        }
        let minutes = g
            .get("playtime_forever")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let last = g
            .get("rtime_last_played")
            .and_then(|v| v.as_i64())
            .filter(|&t| t > 0);
        out.push(DiscoveredGame {
            external_id: appid.to_string(),
            title: name,
            install_path: None,
            installed: false,
            launch: launch_uri(appid),
            playtime_secs: Some(minutes.saturating_mul(60)),
            last_played: last,
            size_bytes: None,
            art_url: Some(header_art_url(appid)),
            xrefs: vec![("steam".into(), appid.to_string())],
        });
    }
    Ok(out)
}

impl Provider for SteamProvider {
    fn id(&self) -> ProviderId {
        ProviderId::new(ProviderId::STEAM)
    }

    fn name(&self) -> &'static str {
        "Steam"
    }

    fn capabilities(&self) -> Vec<Capability> {
        let mut caps = vec![
            Capability::ScanInstalled,
            Capability::ListOwned,
            Capability::Playtime,
            Capability::Launch,
        ];
        if cfg!(windows) {
            caps.push(Capability::RunningDetection);
        }
        caps
    }

    fn scan_installed(&self, opts: &ScanOptions) -> Result<Vec<DiscoveredGame>> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for dir in self.steamapps_dirs(opts) {
            Self::scan_dir(&dir, &mut seen, &mut out);
        }
        Ok(out)
    }

    fn list_owned(&self, cfg: &ProviderConfig) -> Result<Vec<DiscoveredGame>> {
        let steamid = cfg.account.as_deref().filter(|s| !s.is_empty());
        let key = cfg.api_key.as_deref().filter(|s| !s.is_empty());
        let (Some(steamid), Some(key)) = (steamid, key) else {
            return Err(Error::Auth(
                "steam account id and web api key are required".into(),
            ));
        };
        let url = format!(
            "{}/IPlayerService/GetOwnedGames/v1/",
            self.api_base.trim_end_matches('/')
        );
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into();
        let t0 = std::time::Instant::now();
        let mut resp = agent
            .get(&url)
            .query("key", key)
            .query("steamid", steamid)
            .query("include_appinfo", "1")
            .query("include_played_free_games", "1")
            .query("format", "json")
            .call()
            .map_err(|e| {
                tracing::warn!(url = %url, error = %e, elapsed_ms = t0.elapsed().as_millis() as u64, "steam GetOwnedGames failed");
                e
            })
            .map_err(|e| match e {
                ureq::Error::StatusCode(401 | 403) => {
                    Error::Auth("steam api rejected the key".into())
                }
                ureq::Error::StatusCode(c) => Error::Other(format!("steam api status {c}")),
                _ => Error::Other("steam api request failed".into()),
            })?;
        tracing::debug!(url = %url, status = resp.status().as_u16(), elapsed_ms = t0.elapsed().as_millis() as u64, "steam GetOwnedGames");
        let body = resp
            .body_mut()
            .with_config()
            .limit(32 * 1024 * 1024)
            .read_to_string()
            .map_err(|_| Error::Other("steam api: failed to read response".into()))?;
        let mut owned = parse_owned_games(&body)?;

        let installed = self
            .scan_installed(&ScanOptions::default())
            .unwrap_or_default();
        for g in &mut owned {
            if let Some(i) = installed.iter().find(|i| i.external_id == g.external_id) {
                g.installed = true;
                g.install_path = i.install_path.clone();
                g.size_bytes = i.size_bytes;
                g.last_played = g.last_played.or(i.last_played);
            }
        }
        Ok(owned)
    }

    fn is_running(&self, external_id: &str) -> Result<bool> {
        let want: u32 = external_id
            .trim()
            .parse()
            .map_err(|_| Error::NotFound(format!("bad steam appid {external_id}")))?;
        Ok(want != 0 && self.running.running_app_id()? == want)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn steam_candidates_per_os() {
        use crate::HostOs;
        let home = Path::new("/home/u");
        let linux = steam_path_candidates(HostOs::Linux, Some(home), None);
        assert!(linux.contains(&home.join(".steam/steam")));
        assert!(linux.contains(&home.join(".local/share/Steam")));
        assert!(linux.contains(&home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam")));
        let mac = steam_path_candidates(HostOs::MacOs, Some(Path::new("/Users/u")), None);
        assert_eq!(
            mac,
            vec![Path::new("/Users/u").join("Library/Application Support/Steam")]
        );
        assert!(steam_path_candidates(HostOs::Linux, None, None).is_empty());
        let win = steam_path_candidates(HostOs::Windows, None, Some(Path::new(r"D:\PF")));
        assert_eq!(win[0], Path::new(r"D:\PF").join("Steam"));
        assert_eq!(win.len(), 3);
    }

    struct Fake(u32);
    impl RunningAppReader for Fake {
        fn running_app_id(&self) -> Result<u32> {
            Ok(self.0)
        }
    }

    fn acf(id: u64, name: &str, dir: &str, flags: u32) -> String {
        format!(
            "\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"{name}\"\n\t\"StateFlags\"\t\t\"{flags}\"\n\t\"installdir\"\t\t\"{dir}\"\n\t\"LastPlayed\"\t\t\"1700000000\"\n\t\"SizeOnDisk\"\t\t\"12345\"\n}}\n"
        )
    }

    #[test]
    fn manifest_parses() {
        let m = parse_app_manifest(&acf(220, "Half-Life 2", "Half-Life 2", 4)).unwrap();
        assert_eq!(m.appid, 220);
        assert_eq!(m.name, "Half-Life 2");
        assert_eq!(m.size_on_disk, Some(12345));
        assert_eq!(m.last_played, Some(1_700_000_000));
        assert!(parse_app_manifest("garbage {").is_none());
        assert!(parse_app_manifest("\"AppState\" { \"name\" \"x\" }").is_none());
    }

    #[test]
    fn library_folders_new_and_old_format() {
        let new = "\"libraryfolders\"\n{\n\"0\"\n{\n\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\"apps\" { \"220\" \"1\" }\n}\n\"1\" { \"path\" \"D:\\\\SteamLibrary\" }\n}";
        assert_eq!(
            parse_library_folders(new),
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"D:\SteamLibrary")
            ]
        );
        let old = "\"LibraryFolders\"\n{\n\"TimeNextStatsReport\" \"1\"\n\"1\" \"E:\\\\Games\"\n}";
        assert_eq!(parse_library_folders(old), vec![PathBuf::from(r"E:\Games")]);
    }

    #[test]
    fn filters_non_games() {
        assert!(is_non_game(228980, "Steamworks Common Redistributables"));
        assert!(is_non_game(1, "Proton 9.0"));
        assert!(is_non_game(1, "Steam Linux Runtime 3.0 (sniper)"));
        assert!(!is_non_game(220, "Half-Life 2"));
    }

    #[test]
    fn scans_multiple_libraries_and_extra_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Steam");
        let lib2 = tmp.path().join("Lib2");
        let extra = tmp.path().join("Extra");
        for d in [&root, &lib2, &extra] {
            fs::create_dir_all(d.join("steamapps")).unwrap();
        }
        let vdf = format!(
            "\"libraryfolders\" {{ \"0\" {{ \"path\" \"{}\" }} \"1\" {{ \"path\" \"{}\" }} }}",
            root.to_string_lossy().replace('\\', "\\\\"),
            lib2.to_string_lossy().replace('\\', "\\\\")
        );
        fs::write(root.join("steamapps/libraryfolders.vdf"), vdf).unwrap();
        fs::write(
            root.join("steamapps/appmanifest_220.acf"),
            acf(220, "Half-Life 2", "Half-Life 2", 4),
        )
        .unwrap();
        fs::write(
            root.join("steamapps/appmanifest_228980.acf"),
            acf(228980, "Steamworks Common Redistributables", "x", 4),
        )
        .unwrap();
        fs::write(
            lib2.join("steamapps/appmanifest_400.acf"),
            acf(400, "Portal", "Portal", 4),
        )
        .unwrap();
        fs::write(
            lib2.join("steamapps/appmanifest_500.acf"),
            acf(500, "Downloading", "D", 1026),
        )
        .unwrap();
        fs::write(
            lib2.join("steamapps/appmanifest_600.acf"),
            acf(600, "Evil", "../../x", 4),
        )
        .unwrap();
        fs::write(
            extra.join("steamapps/appmanifest_700.acf"),
            acf(700, "Extra Game", "Extra", 4),
        )
        .unwrap();
        fs::write(
            extra.join("steamapps/appmanifest_220.acf"),
            acf(220, "Dup", "Dup", 4),
        )
        .unwrap();

        let p = SteamProvider::new().with_root(&root);
        let opts = ScanOptions {
            extra_dirs: vec![extra.clone()],
            max_depth: None,
        };
        let mut games = p.scan_installed(&opts).unwrap();
        games.sort_by(|a, b| a.external_id.cmp(&b.external_id));
        let ids: Vec<_> = games.iter().map(|g| g.external_id.as_str()).collect();
        assert_eq!(ids, ["220", "400", "600", "700"]);
        let hl2 = &games[0];
        assert_eq!(hl2.title, "Half-Life 2");
        assert!(hl2.installed);
        assert_eq!(hl2.launch, LaunchSpec::Uri("steam://rungameid/220".into()));
        assert_eq!(
            hl2.install_path,
            Some(root.join("steamapps/common/Half-Life 2"))
        );
        assert_eq!(hl2.xrefs, vec![("steam".to_string(), "220".to_string())]);
        assert!(hl2.art_url.as_deref().unwrap().contains("/220/"));
        assert_eq!(games[2].install_path, None);
    }

    #[test]
    fn missing_steam_is_empty_not_error() {
        let tmp = tempfile::tempdir().unwrap();
        let p = SteamProvider::new().with_root(tmp.path().join("nope"));
        assert!(
            p.scan_installed(&ScanOptions::default())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn owned_games_parse() {
        let body = r#"{"response":{"game_count":3,"games":[
            {"appid":220,"name":"Half-Life 2","playtime_forever":90,"rtime_last_played":1700000000},
            {"appid":228980,"name":"Steamworks Common Redistributables","playtime_forever":0},
            {"appid":10,"playtime_forever":0}]}}"#;
        let g = parse_owned_games(body).unwrap();
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].playtime_secs, Some(5400));
        assert_eq!(g[0].last_played, Some(1_700_000_000));
        assert!(!g[0].installed);
        assert_eq!(g[1].title, "App 10");
        assert_eq!(g[1].last_played, None);
    }

    #[test]
    fn private_profile_is_auth_error() {
        assert!(matches!(
            parse_owned_games(r#"{"response":{}}"#),
            Err(Error::Auth(_))
        ));
        assert!(
            parse_owned_games(r#"{"response":{"game_count":0}}"#)
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            parse_owned_games("not json"),
            Err(Error::Other(_))
        ));
    }

    #[test]
    fn list_owned_requires_credentials() {
        let p = SteamProvider::new();
        assert!(matches!(
            p.list_owned(&ProviderConfig::default()),
            Err(Error::Auth(_))
        ));
    }

    #[test]
    fn running_detection_uses_reader() {
        let p = SteamProvider::new().with_running_reader(Box::new(Fake(220)));
        assert!(p.is_running("220").unwrap());
        assert!(!p.is_running("400").unwrap());
        assert!(p.is_running("abc").is_err());
        let idle = SteamProvider::new().with_running_reader(Box::new(Fake(0)));
        assert!(!idle.is_running("0").unwrap());
    }

    #[test]
    fn capabilities_listed() {
        let caps = SteamProvider::new().capabilities();
        assert!(caps.contains(&Capability::ListOwned) && caps.contains(&Capability::Playtime));
    }
}
