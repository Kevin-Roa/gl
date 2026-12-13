//! itch.io: installed games from the itch app's `butler.db` (best effort, the schema is internal to the
//! app) and owned games through the itch.io API when the user supplies an API key.

use crate::{
    sanitize_text,
    scanner::{find_best_exe, is_skipped_exe},
    sqlite,
};
use gl_core::{
    Capability, DiscoveredGame, Error, LaunchSpec, Provider, ProviderConfig, ProviderId, Result,
    ScanOptions,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

pub const ITCH_ID: &str = "itch";
const OWNED_KEYS_URL: &str = "https://api.itch.io/profile/owned-keys";
const MAX_PAGES: u32 = 100;

pub fn itch_uri(game_id: &str) -> String {
    format!("itch://games/{game_id}")
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit())
}

fn safe_rel(rel: &str) -> Option<PathBuf> {
    let rel = rel.replace('\\', "/");
    (!rel.is_empty()
        && !rel.starts_with('/')
        && !rel.contains(':')
        && !rel.split('/').any(|c| c == ".."))
    .then(|| PathBuf::from(rel))
}

/// A row of the `caves` table joined with `games` and `install_locations`.
#[derive(Clone, Debug, Default)]
pub struct Cave {
    pub game_id: String,
    pub title: Option<String>,
    pub cover_url: Option<String>,
    /// JSON from `caves.verdict`.
    pub verdict: Option<String>,
    pub install_folder_name: Option<String>,
    pub location_path: Option<String>,
    pub seconds_run: Option<u64>,
    pub installed_size: Option<u64>,
}

/// Choose the launch executable: verdict candidates first (largest plausible one), else scan the folder.
pub fn pick_exe(base: &Path, verdict: Option<&str>) -> Option<(PathBuf, Option<u64>)> {
    if let Some(v) = verdict.and_then(|j| serde_json::from_str::<Value>(j).ok()) {
        let mut cands: Vec<(PathBuf, u64)> = v
            .get("candidates")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let rel = safe_rel(c.get("path")?.as_str()?)?;
                let name = rel.file_name()?.to_string_lossy().into_owned();
                let flavor = c.get("flavor").and_then(Value::as_str).unwrap_or("");
                let ok_flavor = if cfg!(windows) {
                    flavor == "windows" || flavor == "script" || flavor.is_empty()
                } else {
                    true
                };
                (ok_flavor && !is_skipped_exe(&name)).then(|| {
                    (
                        base.join(rel),
                        c.get("size").and_then(Value::as_u64).unwrap_or(0),
                    )
                })
            })
            .collect();
        cands.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        if let Some((p, s)) = cands.into_iter().next() {
            return Some((p, Some(s)));
        }
    }
    find_best_exe(base, 3).map(|(p, s)| (p, Some(s)))
}

/// Pure conversion of a cave row. `exists` lets tests (and real code) check folders without hardcoding I/O.
pub fn cave_game(c: &Cave, folder_exists: &dyn Fn(&Path) -> bool) -> Option<DiscoveredGame> {
    if !valid_id(&c.game_id) {
        return None;
    }
    let verdict: Option<Value> = c
        .verdict
        .as_deref()
        .and_then(|j| serde_json::from_str(j).ok());
    let base = verdict
        .as_ref()
        .and_then(|v| v.get("basePath")?.as_str().map(PathBuf::from))
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| {
            let loc = c.location_path.as_deref().filter(|s| !s.is_empty())?;
            let name = safe_rel(c.install_folder_name.as_deref()?)?;
            Some(Path::new(loc).join(name))
        })?;
    if !folder_exists(&base) {
        return None;
    }
    let title = c
        .title
        .as_deref()
        .map(|t| sanitize_text(t, 256))
        .filter(|t| !t.is_empty())
        .or_else(|| {
            base.file_name()
                .map(|n| sanitize_text(&n.to_string_lossy(), 256))
        })?;
    let (launch, exe_size) = match pick_exe(&base, c.verdict.as_deref()) {
        Some((exe, size)) => (
            LaunchSpec::Exe {
                cwd: exe.parent().map(Path::to_path_buf),
                path: exe,
                args: Vec::new(),
                env: BTreeMap::new(),
            },
            size,
        ),
        None => (LaunchSpec::Uri(itch_uri(&c.game_id)), None),
    };
    Some(DiscoveredGame {
        external_id: c.game_id.clone(),
        title,
        install_path: Some(base),
        installed: true,
        launch,
        playtime_secs: c.seconds_run,
        last_played: None,
        size_bytes: c.installed_size.or(exe_size),
        art_url: c.cover_url.clone().filter(|u| u.starts_with("https://")),
        xrefs: vec![
            (ITCH_ID.into(), c.game_id.clone()),
            ("itch_uri".into(), itch_uri(&c.game_id)),
        ],
    })
}

/// Extract the message from an itch `{"errors":[...]}` body, if any.
fn itch_errors(v: &Value) -> Option<String> {
    let e = v.get("errors")?;
    let msg = match e {
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("; "),
        Value::String(s) => s.clone(),
        _ => String::new(),
    };
    Some(if msg.is_empty() {
        "unknown error".into()
    } else {
        msg
    })
}

/// Parse one `owned-keys` page. Returns the games and whether more pages may follow.
///
/// The API omits `owned_keys` (or sends `null`) when an account owns nothing or a page is past
/// the end, so a missing array is an empty page, not a failure. Error-shaped bodies map to
/// `Error::Auth` for key problems and `Error::Other` (with the API's message) otherwise.
pub fn parse_owned_keys(body: &str) -> Result<(Vec<DiscoveredGame>, bool)> {
    parse_game_list(body, "owned_keys")
}

/// Parse one `/collections/:id/collection-games` page.
pub fn parse_collection_games(body: &str) -> Result<(Vec<DiscoveredGame>, bool)> {
    parse_game_list(body, "collection_games")
}

/// Parse `/profile/collections` into collection ids.
pub fn parse_collections(body: &str) -> Result<Vec<u64>> {
    let v: Value =
        serde_json::from_str(body).map_err(|e| Error::Other(format!("itch api: bad json: {e}")))?;
    if let Some(m) = itch_errors(&v) {
        return Err(Error::Other(format!("itch api: {m}")));
    }
    Ok(v.get("collections")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|c| c.get("id").and_then(Value::as_u64))
                .collect()
        })
        .unwrap_or_default())
}

fn parse_game_list(body: &str, field: &str) -> Result<(Vec<DiscoveredGame>, bool)> {
    let v: Value =
        serde_json::from_str(body).map_err(|e| Error::Other(format!("itch api: bad json: {e}")))?;
    if let Some(m) = itch_errors(&v) {
        let l = m.to_lowercase();
        return Err(
            if l.contains("key")
                || l.contains("credential")
                || l.contains("unauthor")
                || l.contains("forbidden")
            {
                Error::Auth(format!(
                    "itch.io rejected the API key ({m}). Create a new key at itch.io > Settings > API keys."
                ))
            } else {
                Error::Other(format!("itch api: {m}"))
            },
        );
    }
    let empty = Vec::new();
    let keys = match v.get(field) {
        Some(Value::Array(a)) => a,
        None | Some(Value::Null) => &empty,
        Some(_) => return Err(Error::Other(format!("itch api: unexpected {field} shape"))),
    };
    let mut out = Vec::new();
    for k in keys {
        let Some(g) = k.get("game") else { continue };
        if let Some(class) = g.get("classification").and_then(Value::as_str)
            && class != "game"
        {
            continue;
        }
        let Some(id) = g.get("id").and_then(Value::as_u64).map(|n| n.to_string()) else {
            continue;
        };
        let title = sanitize_text(g.get("title").and_then(Value::as_str).unwrap_or(""), 256);
        if title.is_empty() {
            continue;
        }
        let art = ["cover_url", "still_cover_url"]
            .iter()
            .find_map(|f| g.get(*f).and_then(Value::as_str))
            .filter(|u| u.starts_with("https://"))
            .map(str::to_string);
        out.push(DiscoveredGame {
            xrefs: vec![
                (ITCH_ID.into(), id.clone()),
                ("itch_uri".into(), itch_uri(&id)),
            ],
            launch: LaunchSpec::Uri(itch_uri(&id)),
            external_id: id,
            title,
            install_path: None,
            installed: false,
            playtime_secs: None,
            last_played: None,
            size_bytes: None,
            art_url: art,
        });
    }
    Ok((out, !keys.is_empty()))
}

/// HTTP GET abstraction so the API path is testable.
pub trait ItchHttp: Send + Sync {
    /// Returns the response body; 401/403 must map to `Error::Auth`.
    fn get(&self, url: &str, api_key: &str) -> Result<String>;
}

#[derive(Default)]
pub struct UreqItchHttp;

impl ItchHttp for UreqItchHttp {
    fn get(&self, url: &str, api_key: &str) -> Result<String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into();
        let t0 = std::time::Instant::now();
        let mut resp = agent
            .get(url)
            .header("Authorization", format!("Bearer {api_key}"))
            .call()
            .inspect(|r| tracing::debug!(url, status = r.status().as_u16(), elapsed_ms = t0.elapsed().as_millis() as u64, "itch request"))
            .inspect_err(|e| tracing::warn!(url, error = %e, elapsed_ms = t0.elapsed().as_millis() as u64, "itch request failed"))
            .map_err(|e| match e {
                ureq::Error::StatusCode(401 | 403) => {
                    Error::Auth("itch api rejected the key".into())
                }
                ureq::Error::StatusCode(c) => Error::Other(format!("itch api status {c}")),
                _ => Error::Other("itch api request failed".into()),
            })?;
        resp.body_mut()
            .with_config()
            .limit(32 * 1024 * 1024)
            .read_to_string()
            .map_err(|_| Error::Other("itch api: failed to read response".into()))
    }
}

pub struct ItchProvider {
    db_path: Option<PathBuf>,
    http: Box<dyn ItchHttp>,
    api_url: String,
}

impl Default for ItchProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl ItchProvider {
    /// Fallback listing: games in the user's collections.
    fn collection_games(&self, base: &str, key: &str) -> Result<Vec<DiscoveredGame>> {
        let ids = parse_collections(&self.http.get(&format!("{base}/profile/collections"), key)?)?;
        let mut out = Vec::new();
        for id in ids.into_iter().take(50) {
            for page in 1..=MAX_PAGES {
                let url = format!("{base}/collections/{id}/collection-games?page={page}");
                let (games, more) = parse_collection_games(&self.http.get(&url, key)?)?;
                out.extend(games);
                if !more {
                    break;
                }
            }
        }
        Ok(out)
    }

    pub fn new() -> Self {
        let db = std::env::var_os("APPDATA")
            .map(|a| PathBuf::from(a).join("itch").join("db").join("butler.db"))
            .filter(|_| cfg!(windows));
        Self {
            db_path: db,
            http: Box::new(UreqItchHttp),
            api_url: OWNED_KEYS_URL.into(),
        }
    }

    pub fn with_db_path(mut self, p: Option<PathBuf>) -> Self {
        self.db_path = p;
        self
    }

    pub fn with_http(mut self, h: Box<dyn ItchHttp>) -> Self {
        self.http = h;
        self
    }

    pub fn with_api_url(mut self, u: impl Into<String>) -> Self {
        self.api_url = u.into();
        self
    }

    fn read_caves(path: &Path) -> Result<Vec<Cave>> {
        let copy = sqlite::open_copy(path, "itch")?;
        let conn = &copy.conn;
        let err = |e: rusqlite::Error| Error::Other(format!("itch db: {e}"));
        let caves = sqlite::table_columns(conn, "caves");
        if caves.is_empty() {
            return Err(Error::Other("itch db: no caves table".into()));
        }
        let games = sqlite::table_columns(conn, "games");
        let locs = sqlite::table_columns(conn, "install_locations");
        // Select a column if it exists, else NULL; names are compile-time constants.
        let col = |cols: &[String], t: &str, c: &str| {
            if cols.iter().any(|x| x == c) {
                format!("{t}.{c}")
            } else {
                "NULL".to_string()
            }
        };
        let join_games = if games.iter().any(|c| c == "id") && caves.iter().any(|c| c == "game_id")
        {
            "LEFT JOIN games g ON g.id = c.game_id"
        } else {
            ""
        };
        let join_locs = if locs.iter().any(|c| c == "id" || c == "path")
            && caves.iter().any(|c| c == "install_location_id")
        {
            "LEFT JOIN install_locations l ON l.id = c.install_location_id"
        } else {
            ""
        };
        let g = |c: &str| {
            if join_games.is_empty() {
                "NULL".into()
            } else {
                col(&games, "g", c)
            }
        };
        let l = |c: &str| {
            if join_locs.is_empty() {
                "NULL".into()
            } else {
                col(&locs, "l", c)
            }
        };
        let sql = format!(
            "SELECT {gid}, {title}, {cover}, {verdict}, {folder}, {lpath}, {secs}, {size} FROM caves c {join_games} {join_locs}",
            gid = col(&caves, "c", "game_id"),
            title = g("title"),
            cover = g("cover_url"),
            verdict = col(&caves, "c", "verdict"),
            folder = col(&caves, "c", "install_folder_name"),
            lpath = l("path"),
            secs = col(&caves, "c", "seconds_run"),
            size = col(&caves, "c", "installed_size"),
        );
        let mut st = conn.prepare(&sql).map_err(err)?;
        let rows = st
            .query_map([], |r| {
                // Integer columns may arrive as text or ints depending on app version; read loosely.
                let text = |i: usize| -> Option<String> {
                    r.get_ref(i).ok().and_then(|v| match v {
                        rusqlite::types::ValueRef::Text(t) => {
                            Some(String::from_utf8_lossy(t).into_owned())
                        }
                        rusqlite::types::ValueRef::Integer(n) => Some(n.to_string()),
                        _ => None,
                    })
                };
                let num = |i: usize| -> Option<u64> {
                    r.get_ref(i).ok().and_then(|v| match v {
                        rusqlite::types::ValueRef::Integer(n) => u64::try_from(n).ok(),
                        rusqlite::types::ValueRef::Real(f) if f >= 0.0 => Some(f as u64),
                        _ => None,
                    })
                };
                Ok(Cave {
                    game_id: text(0).unwrap_or_default(),
                    title: text(1),
                    cover_url: text(2),
                    verdict: text(3),
                    install_folder_name: text(4),
                    location_path: text(5),
                    seconds_run: num(6),
                    installed_size: num(7),
                })
            })
            .map_err(err)?;
        Ok(rows.flatten().collect())
    }
}

impl Provider for ItchProvider {
    fn id(&self) -> ProviderId {
        ProviderId::new(ITCH_ID)
    }

    fn name(&self) -> &'static str {
        "itch.io"
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![
            Capability::ScanInstalled,
            Capability::ListOwned,
            Capability::Playtime,
            Capability::Launch,
        ]
    }

    /// Caves from `butler.db`. `opts.extra_dirs` are scanned as plain game folders for itch games
    /// installed outside the app (one game per subfolder).
    fn scan_installed(&self, opts: &ScanOptions) -> Result<Vec<DiscoveredGame>> {
        let mut out: Vec<DiscoveredGame> = Vec::new();
        if let Some(db) = &self.db_path
            && db.is_file()
        {
            let caves = Self::read_caves(db)?;
            let mut by_game: BTreeMap<String, DiscoveredGame> = BTreeMap::new();
            for c in &caves {
                if let Some(g) = cave_game(c, &|p| p.is_dir()) {
                    by_game.entry(g.external_id.clone()).or_insert(g);
                }
            }
            out.extend(by_game.into_values());
        }
        if !opts.extra_dirs.is_empty() {
            let known: std::collections::HashSet<_> =
                out.iter().filter_map(|g| g.install_path.clone()).collect();
            for mut g in
                crate::scanner::scan_for_executables(&opts.extra_dirs, opts.max_depth.unwrap_or(3))
            {
                if g.install_path.as_ref().is_some_and(|p| known.contains(p)) {
                    continue;
                }
                g.xrefs.clear();
                g.external_id = format!("dir:{}", g.external_id);
                out.push(g);
            }
        }
        Ok(out)
    }

    fn list_owned(&self, cfg: &ProviderConfig) -> Result<Vec<DiscoveredGame>> {
        let key = cfg
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .ok_or_else(|| Error::Unsupported("itch.io API key not set".into()))?;
        let mut all = Vec::new();
        for page in 1..=MAX_PAGES {
            let body = self
                .http
                .get(&format!("{}?page={page}", self.api_url), key)?;
            let (games, more) = parse_owned_keys(&body)?;
            all.extend(games);
            if !more {
                break;
            }
        }
        if all.is_empty()
            && let Some(base) = self.api_url.strip_suffix("/profile/owned-keys")
        {
            // Accounts with no purchased keys may still hold games in collections.
            all = self.collection_games(base, key).unwrap_or_default();
        }
        let mut seen = std::collections::HashSet::new();
        all.retain(|g| seen.insert(g.external_id.clone()));
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::Mutex};

    fn write(p: &Path, n: usize) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, vec![0u8; n]).unwrap();
    }

    #[test]
    fn verdict_candidates_win_and_skip_helpers() {
        let tmp = tempfile::tempdir().unwrap();
        let verdict = r#"{"basePath":"x","candidates":[
            {"path":"unins000.exe","flavor":"windows","size":9999},
            {"path":"bin/game.exe","flavor":"windows","size":500},
            {"path":"../escape.exe","flavor":"windows","size":99999},
            {"path":"small.exe","flavor":"windows","size":10}]}"#;
        let (p, _) = pick_exe(tmp.path(), Some(verdict)).unwrap();
        assert_eq!(p, tmp.path().join("bin/game.exe"));
    }

    #[test]
    fn falls_back_to_folder_scan() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join("Real.exe"), 50);
        write(&tmp.path().join("setup.exe"), 500);
        let (p, _) = pick_exe(tmp.path(), Some("not json")).unwrap();
        assert_eq!(p, tmp.path().join("Real.exe"));
    }

    fn make_db(path: &Path, base: &Path, other: &Path) {
        let c = rusqlite::Connection::open(path).unwrap();
        c.execute_batch(
            "CREATE TABLE games(id INTEGER PRIMARY KEY, title TEXT, cover_url TEXT);
             CREATE TABLE install_locations(id TEXT PRIMARY KEY, path TEXT);
             CREATE TABLE caves(id TEXT PRIMARY KEY, game_id INTEGER, verdict TEXT, install_folder_name TEXT,
                                install_location_id TEXT, seconds_run INTEGER, installed_size INTEGER);",
        )
        .unwrap();
        c.execute(
            "INSERT INTO games VALUES (1,'Tiny Quest','https://img/1.png')",
            [],
        )
        .unwrap();
        c.execute("INSERT INTO games VALUES (2,'Ghost Game',NULL)", [])
            .unwrap();
        c.execute("INSERT INTO games VALUES (3,'Folder Game',NULL)", [])
            .unwrap();
        c.execute(
            "INSERT INTO install_locations VALUES ('loc1', ?1)",
            [other.to_string_lossy().as_ref()],
        )
        .unwrap();
        let v1 = serde_json::json!({"basePath": base.to_string_lossy(), "candidates":[{"path":"quest.exe","flavor":"windows","size":42}]});
        c.execute(
            "INSERT INTO caves VALUES ('a',1,?1,'tiny-quest','loc1',3600,1234)",
            [v1.to_string()],
        )
        .unwrap();
        let v2 = serde_json::json!({"basePath": "/definitely/missing/ghost"});
        c.execute(
            "INSERT INTO caves VALUES ('b',2,?1,'ghost','loc1',0,0)",
            [v2.to_string()],
        )
        .unwrap();
        c.execute(
            "INSERT INTO caves VALUES ('c',3,NULL,'folder-game','loc1',NULL,NULL)",
            [],
        )
        .unwrap();
    }

    #[test]
    fn reads_butler_db_caves() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("apps/tiny-quest");
        write(&base.join("quest.exe"), 42);
        let loc = tmp.path().join("apps");
        write(&loc.join("folder-game/play.exe"), 7);
        let db = tmp.path().join("butler.db");
        make_db(&db, &base, &loc);
        let p = ItchProvider::new().with_db_path(Some(db));
        let games = p.scan_installed(&ScanOptions::default()).unwrap();
        let titles: Vec<_> = games.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(titles, ["Tiny Quest", "Folder Game"]);
        assert_eq!(games[0].playtime_secs, Some(3600));
        assert_eq!(games[0].size_bytes, Some(1234));
        assert_eq!(games[0].art_url.as_deref(), Some("https://img/1.png"));
        assert!(
            matches!(&games[0].launch, LaunchSpec::Exe { path, .. } if path.ends_with("quest.exe"))
        );
        assert!(
            matches!(&games[1].launch, LaunchSpec::Exe { path, .. } if path.ends_with("play.exe"))
        );
    }

    #[test]
    fn tolerates_missing_tables_and_columns() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("butler.db");
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE caves(id TEXT, game_id INTEGER, verdict TEXT);")
            .unwrap();
        let base = tmp.path().join("g");
        write(&base.join("g.exe"), 3);
        let v = serde_json::json!({"basePath": base.to_string_lossy()});
        c.execute("INSERT INTO caves VALUES ('a',9,?1)", [v.to_string()])
            .unwrap();
        drop(c);
        let p = ItchProvider::new().with_db_path(Some(db));
        let games = p.scan_installed(&ScanOptions::default()).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].title, "g");

        let empty = tmp.path().join("empty.db");
        rusqlite::Connection::open(&empty)
            .unwrap()
            .execute_batch("CREATE TABLE x(a);")
            .unwrap();
        let p = ItchProvider::new().with_db_path(Some(empty));
        assert!(p.scan_installed(&ScanOptions::default()).is_err());
        let p = ItchProvider::new().with_db_path(Some(tmp.path().join("nope.db")));
        assert!(
            p.scan_installed(&ScanOptions::default())
                .unwrap()
                .is_empty()
        );
    }

    const PAGE1: &str = r#"{"owned_keys":[
        {"id":1,"game":{"id":10,"title":"Alpha","classification":"game","cover_url":"https://c/a.png"}},
        {"id":2,"game":{"id":11,"title":"Some Tool","classification":"tool"}},
        {"id":3,"game":{"id":12,"title":"Beta"}}]}"#;

    struct FakeHttp(Mutex<Vec<(String, String)>>);
    impl ItchHttp for FakeHttp {
        fn get(&self, url: &str, key: &str) -> Result<String> {
            self.0.lock().unwrap().push((url.into(), key.into()));
            Ok(if url.ends_with("page=1") {
                PAGE1
            } else {
                r#"{"owned_keys":[]}"#
            }
            .into())
        }
    }

    #[test]
    fn owned_keys_paginate_and_filter() {
        let p = ItchProvider::new()
            .with_db_path(None)
            .with_api_url("http://x/keys")
            .with_http(Box::new(FakeHttp(Mutex::new(vec![]))));
        let cfg = ProviderConfig {
            api_key: Some(" secret ".into()),
            ..Default::default()
        };
        let owned = p.list_owned(&cfg).unwrap();
        let titles: Vec<_> = owned.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(titles, ["Alpha", "Beta"]);
        assert!(!owned[0].installed);
        assert_eq!(owned[0].external_id, "10");
        assert!(matches!(
            p.list_owned(&ProviderConfig::default()),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn owned_keys_errors() {
        assert!(matches!(
            parse_owned_keys(r#"{"errors":["invalid key"]}"#),
            Err(Error::Auth(_))
        ));
        assert!(matches!(
            parse_owned_keys(r#"{"errors":["something broke"]}"#),
            Err(Error::Other(_))
        ));
        assert!(parse_owned_keys("junk").is_err());
        assert!(parse_owned_keys(r#"{"owned_keys":"x"}"#).is_err());
    }

    #[test]
    fn missing_or_null_owned_keys_is_empty() {
        for b in [
            "{}",
            r#"{"owned_keys":null}"#,
            r#"{"owned_keys":[],"page":1}"#,
        ] {
            let (g, more) = parse_owned_keys(b).unwrap();
            assert!(g.is_empty() && !more, "{b}");
        }
    }

    struct CollHttp;
    impl ItchHttp for CollHttp {
        fn get(&self, url: &str, _: &str) -> Result<String> {
            Ok(if url.ends_with("/profile/collections") {
                r#"{"collections":[{"id":7}]}"#.into()
            } else if url.ends_with("collection-games?page=1") {
                r#"{"collection_games":[{"game":{"id":99,"title":"Gamma"}}]}"#.into()
            } else {
                "{}".into()
            })
        }
    }

    #[test]
    fn empty_keys_fall_back_to_collections() {
        let p = ItchProvider::new()
            .with_db_path(None)
            .with_api_url("http://x/profile/owned-keys")
            .with_http(Box::new(CollHttp));
        let cfg = ProviderConfig {
            api_key: Some("k".into()),
            ..Default::default()
        };
        let owned = p.list_owned(&cfg).unwrap();
        assert_eq!(owned.len(), 1);
        assert_eq!(owned[0].title, "Gamma");
    }
}
