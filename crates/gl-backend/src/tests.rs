use super::*;
use gl_core::{Capability, DiscoveredGame, LaunchSpec, Provider, ProviderConfig, ScanOptions};
use gl_launch::ProcessHandle;
use gl_metadata::{ArtOptions, GameMetadata, LookupQuery};
use gl_platform::SpawnSpec;
use gl_store::MemoryKeyStore;
use std::{io, sync::atomic::AtomicUsize};

// ---- fakes ---------------------------------------------------------------------------------

struct FakeProvider {
    installed: Mutex<Vec<DiscoveredGame>>,
    owned: Mutex<Vec<DiscoveredGame>>,
}

fn dg(id: &str, title: &str, installed: bool, launch: LaunchSpec) -> DiscoveredGame {
    DiscoveredGame {
        external_id: id.into(),
        title: title.into(),
        install_path: None,
        installed,
        launch,
        playtime_secs: None,
        last_played: None,
        size_bytes: None,
        art_url: Some(format!("https://img.example/{id}.png")),
        xrefs: vec![("steam".into(), id.into())],
    }
}

fn exe() -> LaunchSpec {
    LaunchSpec::Exe { path: "C:/fake/alpha.exe".into(), args: vec![], cwd: None, env: Default::default() }
}

impl FakeProvider {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            installed: Mutex::new(vec![
                dg("1", "Alpha Quest", true, exe()),
                dg("2", "Beta Run", true, LaunchSpec::Uri("steam://rungameid/2".into())),
            ]),
            owned: Mutex::new(vec![{
                let mut o = dg("3", "Gamma Garden", false, LaunchSpec::Uri("steam://rungameid/3".into()));
                o.playtime_secs = Some(7200);
                o
            }]),
        })
    }
}

impl Provider for FakeProvider {
    fn id(&self) -> ProviderId {
        ProviderId::new("steam")
    }
    fn name(&self) -> &'static str {
        "Steam"
    }
    fn capabilities(&self) -> Vec<Capability> {
        vec![Capability::ScanInstalled, Capability::ListOwned]
    }
    fn scan_installed(&self, _: &ScanOptions) -> Result<Vec<DiscoveredGame>> {
        Ok(self.installed.lock().unwrap().clone())
    }
    fn list_owned(&self, cfg: &ProviderConfig) -> Result<Vec<DiscoveredGame>> {
        if cfg.api_key.as_deref() != Some("KEY") {
            return Err(Error::Auth("key required".into()));
        }
        Ok(self.owned.lock().unwrap().clone())
    }
}

#[derive(Default)]
struct FakeMeta {
    offline: AtomicBool,
    fetches: AtomicUsize,
    png: Vec<u8>,
}

fn png_bytes() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 40, 40, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

impl MetadataSource for FakeMeta {
    fn lookup(&self, q: &[LookupQuery]) -> Result<Vec<Option<GameMetadata>>> {
        if self.offline.load(Ordering::SeqCst) {
            return Err(Error::Io("offline".into()));
        }
        Ok(q.iter()
            .map(|q| {
                Some(GameMetadata {
                    igdb_id: 100 + q.title.len() as u64,
                    name: q.title.clone(),
                    summary: Some(format!("About {}", q.title)),
                    genres: vec!["RPG".into()],
                    release_year: Some(2020),
                    rating: Some(88.0),
                    ..Default::default()
                })
            })
            .collect())
    }
    fn art(&self, _: u64) -> Result<ArtOptions> {
        Ok(ArtOptions { heroes: vec!["https://img.example/hero.png".into()], grids: vec!["https://img.example/grid.png".into()], ..Default::default() })
    }
    fn fetch_image(&self, _url: &str) -> Result<Vec<u8>> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        if self.offline.load(Ordering::SeqCst) {
            return Err(Error::Io("offline".into()));
        }
        Ok(self.png.clone())
    }
}

struct FakeProc(Arc<AtomicBool>);

impl ProcessHandle for FakeProc {
    fn is_running(&mut self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
    fn request_close(&mut self) -> io::Result<bool> {
        self.0.store(false, Ordering::SeqCst);
        Ok(true)
    }
    fn kill_tree(&mut self) -> io::Result<()> {
        self.0.store(false, Ordering::SeqCst);
        Ok(())
    }
    fn exit_code(&mut self) -> Option<i32> {
        Some(0)
    }
}

#[derive(Default)]
struct FakeSpawner {
    alive: Arc<AtomicBool>,
    uris: Mutex<Vec<String>>,
    specs: Mutex<Vec<SpawnSpec>>,
}

impl Spawner for FakeSpawner {
    fn spawn(&self, spec: &SpawnSpec) -> io::Result<Box<dyn ProcessHandle>> {
        self.specs.lock().unwrap().push(spec.clone());
        self.alive.store(true, Ordering::SeqCst);
        Ok(Box::new(FakeProc(self.alive.clone())))
    }
    fn open_uri(&self, uri: &str) -> Result<()> {
        self.uris.lock().unwrap().push(uri.into());
        Ok(())
    }
}

/// Serves a one-release GitHub list and a zip with a matching checksum; counts every request.
struct FakeReleases {
    hits: AtomicUsize,
}

impl gl_metadata::Http for FakeReleases {
    fn send(&self, req: &gl_metadata::HttpRequest) -> Result<gl_metadata::HttpResponse> {
        self.hits.fetch_add(1, Ordering::SeqCst);
        let u = req.url.as_str();
        let ok = |b: Vec<u8>| Ok(gl_metadata::HttpResponse::new(200, b));
        if u.starts_with("https://api.github.com/repos/acme/gl/releases") {
            let name = format!("gl-v9.0.0-{}-x86_64.zip", std::env::consts::OS);
            return ok(json!([{"tag_name":"v9.0.0","html_url":"https://example/rel","prerelease":false,"draft":false,"body":"n",
                "assets":[{"name":name,"browser_download_url":"https://dl/a.zip","size":3},
                          {"name":format!("{name}.sha256"),"browser_download_url":"https://dl/a.sha256","size":64}]}]).to_string().into_bytes());
        }
        if u == "https://dl/a.zip" {
            return ok(b"zip".to_vec());
        }
        if u == "https://dl/a.sha256" {
            return ok(update::sha256_hex(b"zip").into_bytes());
        }
        Err(Error::Io(format!("unexpected {u}")))
    }
}

struct Rig {
    http: Arc<FakeReleases>,
    be: RealBackend,
    provider: Arc<FakeProvider>,
    meta: Arc<FakeMeta>,
    spawner: Arc<FakeSpawner>,
    secrets: Arc<MemorySecrets>,
    _dir: tempfile::TempDir,
}

fn rig_with(meta: bool) -> Rig {
    rig_full(meta, None, None)
}

fn rig_with_extra(meta: bool, extra: Option<Arc<dyn Provider>>) -> Rig {
    rig_full(meta, None, extra)
}

fn rig_full(meta: bool, steam: Option<Arc<dyn gl_metadata::Http>>, extra: Option<Arc<dyn Provider>>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let provider = FakeProvider::new();
    let mut registry = ProviderRegistry::new();
    registry.register(provider.clone());
    if let Some(p) = extra {
        registry.register(p);
    }
    let fm = Arc::new(FakeMeta { png: png_bytes(), ..Default::default() });
    let spawner = Arc::new(FakeSpawner::default());
    let secrets = Arc::new(MemorySecrets::new());
    let http = Arc::new(FakeReleases { hits: AtomicUsize::new(0) });
    let cfg = BackendConfig {
        keys: Arc::new(MemoryKeyStore::new()),
        secrets: secrets.clone(),
        registry,
        spawner: spawner.clone(),
        timings: Timings::default(),
        poll_interval: Duration::from_millis(20),
        metadata: meta.then(|| fm.clone() as Arc<dyn MetadataSource>),
        default_proxy_url: None,
        kdf: Some(KdfParams::insecure_fast()),
        auto_sync: false,
        http: Some(http.clone()),
        steam_info: steam,
    };
    let be = RealBackend::with_config(dir.path(), cfg).unwrap();
    Rig { http, be, provider, meta: fm, spawner, secrets, _dir: dir }
}

fn unlocked(meta: bool) -> Rig {
    let r = rig_with(meta);
    let p = r.be.create_profile("Kev", 120.0).unwrap();
    r.be.unlock_profile(&p.id, None).unwrap();
    // Local scans are opt-in per profile.
    r.be.setting_set("stores.steam.enabled", json!(true)).unwrap();
    r
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let end = std::time::Instant::now() + Duration::from_secs(8);
    while !f() {
        assert!(std::time::Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn sync_now(r: &Rig) {
    r.be.sync();
    assert!(r.be.wait_idle(Duration::from_secs(10)));
}

fn titles(r: &Rig) -> Vec<String> {
    r.be.list_games(&GameFilter::default()).into_iter().map(|g| g.title).collect()
}

// ---- tests ---------------------------------------------------------------------------------

#[test]
fn first_run_has_no_profiles_then_create_and_unlock() {
    let r = rig_with(false);
    assert!(r.be.list_profiles().is_empty());
    assert!(r.be.active_profile().is_none());
    assert!(r.be.create_profile("  ", 0.0).is_err());
    let p = r.be.create_profile("Kev", 200.0).unwrap();
    assert_eq!(r.be.list_profiles().len(), 1);
    r.be.unlock_profile(&p.id, None).unwrap();
    assert_eq!(r.be.active_profile().unwrap().name, "Kev");
    r.be.lock_profile();
    assert!(r.be.active_profile().is_none());
    assert!(r.be.list_games(&GameFilter::default()).is_empty());
    r.be.delete_profile(&p.id).unwrap();
    assert!(r.be.list_profiles().is_empty());
}

#[test]
fn wrong_pin_is_a_readable_error() {
    let r = rig_with(false);
    let (p, recovery) = r.be.create_profile_with_pin("Locked", 10.0, "4321").unwrap();
    assert!(recovery.is_some());
    assert!(p.has_pin);
    let e = r.be.unlock_profile(&p.id, Some("0000")).unwrap_err().to_string();
    assert_eq!(e, "Incorrect PIN");
    let e = r.be.unlock_profile(&p.id, None).unwrap_err().to_string();
    assert!(e.contains("PIN"), "{e}");
    assert!(r.be.active_profile().is_none());
    r.be.unlock_profile(&p.id, Some("4321")).unwrap();
    assert!(r.be.active_profile().unwrap().has_pin);
}

#[test]
fn settings_persist_and_secrets_go_to_the_keychain() {
    let r = unlocked(false);
    r.be.setting_set("theme.mode", json!("light")).unwrap();
    r.be.setting_set("library.folders", json!(["C:/Games"])).unwrap();
    r.be.setting_set("stores.steam.api_key", json!("KEY")).unwrap();
    assert!(r.be.setting_get("stores.steam.api_key").is_none());
    assert!(r.be.has_secret("stores.steam.api_key"));
    assert!(!r.be.settings_all().contains_key("stores.steam.api_key"));
    let id = r.be.active_profile().unwrap().id;
    r.be.lock_profile();
    assert!(r.be.setting_get("theme.mode").is_none());
    r.be.unlock_profile(&id, None).unwrap();
    assert_eq!(r.be.setting_get("theme.mode"), Some(json!("light")));
    assert_eq!(r.be.settings_all().len(), 3);
    assert_eq!(r.secrets.get(&format!("{id}/stores.steam.api_key")).as_deref(), Some("KEY"));
}

#[test]
fn sync_merges_marks_missing_and_reports_status() {
    let r = unlocked(false);
    r.be.set_account_connected("steam", true).unwrap();
    r.be.setting_set("stores.steam.api_key", json!("KEY")).unwrap();
    let before = r.be.change_counter();
    r.be.sync();
    assert!(r.be.wait_idle(Duration::from_secs(10)));
    assert!(r.be.sync_status().is_none());
    assert!(r.be.change_counter() > before);
    assert_eq!(titles(&r), ["Alpha Quest", "Beta Run", "Gamma Garden"]);

    let rows = r.be.list_games(&GameFilter::default());
    let gamma = rows.iter().find(|g| g.title == "Gamma Garden").unwrap();
    assert!(!gamma.installed);
    assert_eq!(gamma.playtime_secs, 7200);
    assert!(rows.iter().find(|g| g.title == "Alpha Quest").unwrap().installed);

    // Re-sync is idempotent; an uninstalled game stays in the library but is no longer installed.
    r.provider.installed.lock().unwrap().remove(0);
    sync_now(&r);
    let rows = r.be.list_games(&GameFilter::default());
    assert_eq!(rows.len(), 3);
    assert!(!rows.iter().find(|g| g.title == "Alpha Quest").unwrap().installed);
    let inst = r.be.list_games(&GameFilter { installed: InstalledFilter::Installed, ..Default::default() });
    assert_eq!(inst.len(), 1);

    let accounts = r.be.accounts();
    assert_eq!(accounts.len(), 1);
    assert!(accounts[0].connected);
    assert_eq!(accounts[0].games, 3);
    assert!(r.be.stats().total_secs >= 7200);
}

#[test]
fn owned_listing_needs_a_connected_account_and_failures_are_tolerated() {
    let r = unlocked(false);
    sync_now(&r);
    assert_eq!(r.be.list_games(&GameFilter::default()).len(), 2);
    // Connected but the key is missing: the provider says Auth; local games still sync.
    r.be.set_account_connected("steam", true).unwrap();
    sync_now(&r);
    assert_eq!(r.be.list_games(&GameFilter::default()).len(), 2);
    assert!(r.be.sync_notes().iter().any(|n| n.contains("key required")));
}

#[test]
fn library_folders_are_scanned_as_manual() {
    let r = unlocked(false);
    let games = tempfile::tempdir().unwrap();
    let g = games.path().join("Cool Game");
    std::fs::create_dir_all(&g).unwrap();
    std::fs::write(g.join("cool.exe"), vec![0u8; 2048]).unwrap();
    r.be.setting_set("library.folders", json!([games.path().to_string_lossy()])).unwrap();
    sync_now(&r);
    let rows = r.be.list_games(&GameFilter::default());
    let cool = rows.iter().find(|g| g.title == "Cool Game").expect("manual game");
    assert_eq!(cool.providers, ["manual"]);
    // Removing the folder from disk marks it not installed on the next sync.
    std::fs::remove_dir_all(&g).unwrap();
    sync_now(&r);
    let rows = r.be.list_games(&GameFilter::default());
    assert!(!rows.iter().find(|g| g.title == "Cool Game").unwrap().installed);
}

#[test]
fn filters_sorting_hidden_and_tags() {
    let r = unlocked(false);
    sync_now(&r);
    let all = r.be.list_games(&GameFilter::default());
    let alpha = all.iter().find(|g| g.title == "Alpha Quest").unwrap().id.clone();
    r.be.set_hidden(&alpha, true).unwrap();
    assert_eq!(r.be.list_games(&GameFilter::default()).len(), 1);
    assert_eq!(r.be.list_games(&GameFilter { include_hidden: true, ..Default::default() }).len(), 2);
    let q = r.be.list_games(&GameFilter { query: "beta".into(), ..Default::default() });
    assert_eq!(q.len(), 1);
    let desc = r.be.list_games(&GameFilter { include_hidden: true, descending: true, ..Default::default() });
    assert_eq!(desc[0].title, "Beta Run");
    assert!(r.be.providers().iter().any(|(id, _)| id == "steam"));
    assert!(r.be.all_tags().is_empty());
}

#[test]
fn metadata_enrichment_fills_games() {
    let r = unlocked(true);
    sync_now(&r);
    let id = r.be.list_games(&GameFilter::default())[0].id.clone();
    let d = r.be.game_detail(&id).unwrap();
    assert!(d.game.igdb_id.is_some());
    assert_eq!(d.game.genres, ["RPG"]);
    assert_eq!(d.game.release_year, Some(2020));
    assert!(d.game.summary.unwrap().starts_with("About"));
}

#[test]
fn offline_metadata_degrades_quietly() {
    let r = unlocked(true);
    r.meta.offline.store(true, Ordering::SeqCst);
    sync_now(&r);
    assert_eq!(r.be.list_games(&GameFilter::default()).len(), 2);
    let id = r.be.list_games(&GameFilter::default())[0].id.clone();
    assert!(r.be.art_image(&id, ArtKind::Hero).is_none());
    std::thread::sleep(Duration::from_millis(200));
    assert!(r.be.art_image(&id, ArtKind::Hero).is_none());
}

#[test]
fn art_never_blocks_arrives_later_and_persists_in_the_blob_store() {
    let r = unlocked(true);
    sync_now(&r);
    let id = r.be.list_games(&GameFilter::default())[0].id.clone();
    let before = r.be.art_counter();
    assert!(r.be.art_image(&id, ArtKind::Hero).is_none(), "first call must not block or return data");
    wait_for("art", || r.be.art_image(&id, ArtKind::Hero).is_some());
    assert!(r.be.art_counter() > before);
    let img = r.be.art_image(&id, ArtKind::Hero).unwrap();
    assert_eq!((img.w, img.h), (64, 32));
    assert_eq!(img.luma.len(), 64 * 32);
    assert!(img.hue.0 < 30.0 || img.hue.0 > 330.0, "red art hue was {}", img.hue.0);
    // The row now carries the art hue.
    let row = r.be.list_games(&GameFilter::default()).into_iter().find(|g| g.id == id).unwrap();
    assert_eq!(row.hue, img.hue.0);

    // After a restart-like lock/unlock the decoded image comes from the blob store, not the network.
    let fetches = r.meta.fetches.load(Ordering::SeqCst);
    let pid = r.be.active_profile().unwrap().id;
    r.be.lock_profile();
    r.meta.offline.store(true, Ordering::SeqCst);
    r.be.unlock_profile(&pid, None).unwrap();
    assert!(r.be.art_image(&id, ArtKind::Hero).is_none());
    wait_for("cached art", || r.be.art_image(&id, ArtKind::Hero).is_some());
    assert_eq!(r.meta.fetches.load(Ordering::SeqCst), fetches);
}

#[test]
fn custom_art_wins() {
    let r = unlocked(false);
    sync_now(&r);
    let id = r.be.list_games(&GameFilter::default())[0].id.clone();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mine.png");
    std::fs::write(&path, png_bytes()).unwrap();
    {
        let ctx = r.be.inner.ctx().unwrap();
        ctx.db
            .lock()
            .unwrap()
            .set_override(&id, &gl_store::GameOverride { custom_art: Some(path), ..Default::default() })
            .unwrap();
    }
    wait_for("custom art", || r.be.art_image(&id, ArtKind::Cover).is_some());
}

#[test]
fn launch_tracks_session_playtime_and_limit_warning() {
    let r = unlocked(false);
    sync_now(&r);
    let alpha = r.be.list_games(&GameFilter::default()).into_iter().find(|g| g.title == "Alpha Quest").unwrap().id;
    r.be.setting_set("limits.playtime_warn_minutes", json!(0.01)).unwrap();
    r.be
        .set_launch_options(&alpha, LaunchOptions { args: "-windowed \"a b\"".into(), compat_layer: "Default".into(), on_play: "Minimize".into() })
        .unwrap();
    assert_eq!(r.be.on_play(Some(&alpha)), OnPlay::Minimize);
    assert_eq!(r.be.on_play(None), OnPlay::StayOpen);

    r.be.launch(&alpha, None).unwrap();
    assert_eq!(r.be.running(), Some(alpha.clone()));
    assert!(r.be.launch(&alpha, None).is_err(), "only one game at a time");
    assert_eq!(r.spawner.specs.lock().unwrap()[0].args, vec!["-windowed", "a b"]);

    wait_for("limit warning", || r.be.inner.warning.lock().unwrap().is_some());
    let w = r.be.take_warning().unwrap();
    assert!(w.contains("Alpha Quest"), "{w}");
    assert!(r.be.take_warning().is_none());

    r.be.stop(&alpha).unwrap();
    wait_for("session end", || r.be.running().is_none());
    let d = r.be.game_detail(&alpha).unwrap();
    assert!(d.playtime_secs() >= 1, "playtime {}", d.playtime_secs());
    assert!(d.last_played().is_some());
    assert_eq!(d.launch_options.on_play, "Minimize");
    let st = r.be.stats();
    assert!(st.total_secs >= 1);
    assert_eq!(st.weekly_hours.len(), 12);
    assert!(r.be.recent(5).iter().any(|g| g.id == alpha));
}

#[test]
fn uri_launch_goes_through_the_spawner_and_uninstalled_is_rejected() {
    let r = unlocked(false);
    r.be.set_account_connected("steam", true).unwrap();
    r.be.setting_set("stores.steam.api_key", json!("KEY")).unwrap();
    sync_now(&r);
    let rows = r.be.list_games(&GameFilter::default());
    let gamma = rows.iter().find(|g| g.title == "Gamma Garden").unwrap().id.clone();
    let e = r.be.launch(&gamma, None).unwrap_err().to_string();
    assert!(e.contains("not installed"), "{e}");
    let beta = rows.iter().find(|g| g.title == "Beta Run").unwrap().id.clone();
    r.be.launch(&beta, None).unwrap();
    assert_eq!(r.spawner.uris.lock().unwrap()[0], "steam://rungameid/2");
    r.be.stop(&beta).unwrap();
}

#[test]
fn on_play_global_setting_and_check_updates() {
    let r = unlocked(false);
    r.be.setting_set("general.on_play", json!("close")).unwrap();
    assert_eq!(r.be.on_play(None), OnPlay::Close);
    r.be.setting_set("launch.on_play", json!("minimize")).unwrap();
    assert_eq!(r.be.on_play(None), OnPlay::Minimize);
    // Without the setting, the repository this build was made from is used.
    // The fake transport only serves acme/gl, so the error names the URL that was asked for.
    let err = r.be.check_updates().unwrap_err().to_string();
    assert!(err.contains("repos/Kevin-Roa/gl/releases"), "{err}");
    r.be.setting_set("updates.repo", json!("https://github.com/acme/gl")).unwrap();
    let m = r.be.check_updates().unwrap();
    assert!(m.contains("Update available: v9.0.0") && m.contains("https://example/rel") && m.contains("https://dl/a.zip"), "{m}");
    assert!(r.be.setting_set("updates.repo", json!("nonsense")).is_ok());
    assert!(r.be.check_updates().is_err());
}

#[test]
fn stage_update_downloads_verifies_and_asks_for_restart() {
    let r = unlocked(false);
    r.be.setting_set("updates.repo", json!("acme/gl")).unwrap();
    let m = r.be.stage_update().unwrap();
    assert!(m.contains("SHA-256 verified") && m.contains("Close gl"), "{m}");
    let staged = r._dir.path().join("updates").join("9.0.0");
    assert_eq!(std::fs::read_dir(staged).unwrap().count(), 1);
}

#[test]
fn offline_mode_skips_all_network_and_says_so() {
    let r = unlocked(true);
    r.be.setting_set("updates.repo", json!("acme/gl")).unwrap();
    r.be.setting_set("stores.steam.api_key", json!("KEY")).unwrap();
    r.be.set_account_connected("steam", true).unwrap();
    r.be.setting_set("general.offline", json!(true)).unwrap();
    assert_eq!(r.be.sync_status().as_deref(), Some("Offline mode"));
    sync_now(&r);
    // Owned game 3 (needs the API) and metadata are skipped; local games still sync.
    assert_eq!(r.be.list_games(&GameFilter::default()).len(), 2);
    assert!(r.be.list_games(&GameFilter::default()).iter().all(|g| g.title != "Gamma Garden"));
    let id = r.be.list_games(&GameFilter::default())[0].id.clone();
    assert!(r.be.game_detail(&id).unwrap().game.igdb_id.is_none());
    assert!(r.be.sync_notes().iter().any(|n| n.contains("Offline mode")));
    // Art: nothing fetched.
    assert!(r.be.art_image(&id, ArtKind::Hero).is_none());
    std::thread::sleep(Duration::from_millis(200));
    assert!(r.be.art_image(&id, ArtKind::Hero).is_none());
    assert_eq!(r.meta.fetches.load(Ordering::SeqCst), 0);
    // Updates: no request.
    assert!(r.be.check_updates().unwrap().contains("Offline mode"));
    assert!(r.be.stage_update().unwrap().contains("Offline mode"));
    assert_eq!(r.http.hits.load(Ordering::SeqCst), 0);

    // Back online: everything works again.
    r.be.setting_set("general.offline", json!(false)).unwrap();
    assert!(r.be.sync_status().is_none());
    sync_now(&r);
    assert_eq!(r.be.list_games(&GameFilter::default()).len(), 3);
    assert!(r.be.check_updates().unwrap().contains("v9.0.0"));
}

#[test]
fn offline_mode_still_serves_cached_art() {
    let r = unlocked(true);
    sync_now(&r);
    let id = r.be.list_games(&GameFilter::default())[0].id.clone();
    r.be.art_image(&id, ArtKind::Hero);
    wait_for("art", || r.be.art_image(&id, ArtKind::Hero).is_some());
    let fetched = r.meta.fetches.load(Ordering::SeqCst);
    r.be.setting_set("general.offline", json!(true)).unwrap();
    let pid = r.be.active_profile().unwrap().id;
    r.be.lock_profile();
    r.be.unlock_profile(&pid, None).unwrap(); // fresh in-memory cache, blobs persist
    r.be.art_image(&id, ArtKind::Hero);
    wait_for("cached art", || r.be.art_image(&id, ArtKind::Hero).is_some());
    assert_eq!(r.meta.fetches.load(Ordering::SeqCst), fetched);
}


#[test]
fn wizard_create_with_pin_returns_a_recovery_key_that_unlocks() {
    let r = rig_with(false);
    // No PIN: no recovery key, unlocks without one.
    let (open, none) = r.be.create_profile_full("  Open  ", 40.0, None).unwrap();
    assert_eq!(open.name, "Open");
    assert!(none.is_none() && !open.has_pin);
    assert!(r.be.create_profile_full("   ", 0.0, Some("1234")).is_err());

    // PIN: a key comes back once, the PIN unlocks, and the key unlocks and can reset the PIN.
    let (p, key) = r.be.create_profile_full("Kev", 200.0, Some("2468")).unwrap();
    let key = key.expect("recovery key");
    assert!(p.has_pin && r.be.list_profiles().iter().any(|x| x.id == p.id && x.has_pin));
    assert!(r.be.unlock_profile(&p.id, None).is_err());
    r.be.unlock_profile(&p.id, Some("2468")).unwrap();
    r.be.lock_profile();
    assert!(r.be.inner.mgr.unlock_with_recovery(&p.id, &key).is_ok());
    assert!(r.be.inner.mgr.unlock_with_recovery(&p.id, "AAAA-BBBB").is_err());
    let fresh = r.be.inner.mgr.reset_pin_with_recovery(&p.id, &key, "1357").unwrap();
    assert_ne!(fresh, key);
    r.be.unlock_profile(&p.id, Some("1357")).unwrap();
}

#[test]
fn sync_requested_during_a_sync_runs_again() {
    let r = unlocked(false);
    r.be.sync();
    r.be.setting_set("library.folders", json!([])).unwrap();
    r.be.sync(); // coalesced into a follow-up run, never dropped
    assert!(r.be.wait_idle(Duration::from_secs(10)));
}

#[test]
fn profile_edit_renames_recolours_and_changes_pin() {
    let r = rig_with(false);
    let (a, _) = r.be.create_profile_full("Ann", 10.0, None).unwrap();
    let (b, _) = r.be.create_profile_full("Bob", 20.0, None).unwrap();
    let up = r.be.update_profile(&a.id, "  Anna ", 370.0).unwrap();
    assert_eq!((up.name.as_str(), up.hue), ("Anna", 10.0));
    assert!(r.be.update_profile(&a.id, "bob", 0.0).is_err());
    assert!(r.be.update_profile(&a.id, "  ", 0.0).is_err());
    assert!(r.be.list_profiles().iter().any(|p| p.id == a.id && p.name == "Anna"));
    // Keeping its own name is fine.
    r.be.update_profile(&b.id, "Bob", 99.0).unwrap();

    assert!(r.be.set_profile_pin(&a.id, None, "2468").unwrap().is_some());
    assert!(r.be.list_profiles().iter().any(|p| p.id == a.id && p.has_pin));
    assert!(r.be.set_profile_pin(&a.id, Some("0000"), "1357").is_err());
    r.be.set_profile_pin(&a.id, Some("2468"), "1357").unwrap();
    assert!(r.be.remove_profile_pin(&a.id, "2468").is_err());
    r.be.remove_profile_pin(&a.id, "1357").unwrap();
    r.be.unlock_profile(&a.id, None).unwrap();
}

include!("link_tests.inc.rs");

#[test]
fn emulator_roms_scan_and_launch_with_overrides() {
    let r = rig_with_extra(false, Some(Arc::new(gl_providers::EmulatorProvider::new())));
    let p = r.be.create_profile("Kev", 120.0).unwrap();
    r.be.unlock_profile(&p.id, None).unwrap();
    let roms = tempfile::tempdir().unwrap();
    std::fs::write(roms.path().join("Chrono Trigger (USA).sfc"), "x").unwrap();
    let emu = |id: &str| gl_providers::Emulator {
        id: id.into(),
        name: id.into(),
        exe: format!("/emus/{id}").into(),
        args: "--fs {rom}".into(),
        systems: vec!["snes".into()],
        ..Default::default()
    };
    let cfg = gl_providers::EmuConfig {
        emulators: vec![emu("alpha"), emu("beta")],
        folders: vec![gl_providers::RomFolder { path: roms.path().to_path_buf(), system: "snes".into(), ..Default::default() }],
        ..Default::default()
    };
    r.be.emu_set_config(&cfg).unwrap();
    assert_eq!(r.be.emu_config(), cfg);
    sync_now(&r);
    assert!(titles(&r).contains(&"Chrono Trigger".to_string()));
    let games = r.be.emu_games();
    assert_eq!(games.len(), 1);
    assert_eq!(games[0].external_id, "snes:Chrono Trigger (USA).sfc");

    r.be.launch(&games[0].id, None).unwrap();
    wait_for("spawn", || !r.spawner.specs.lock().unwrap().is_empty());
    assert_eq!(r.spawner.specs.lock().unwrap()[0].program, std::path::PathBuf::from("/emus/alpha"));
    r.be.stop(&games[0].id).unwrap();
    wait_for("exit", || r.be.running().is_none());

    // An override applies on the next launch without a rescan.
    let mut cfg = r.be.emu_config();
    cfg.overrides.insert(games[0].external_id.clone(), "beta".into());
    r.be.emu_set_config(&cfg).unwrap();
    r.be.launch(&games[0].id, None).unwrap();
    wait_for("second spawn", || r.spawner.specs.lock().unwrap().len() == 2);
    let spec = r.spawner.specs.lock().unwrap()[1].clone();
    assert_eq!(spec.program, std::path::PathBuf::from("/emus/beta"));
    assert_eq!(spec.args[0], "--fs");
    assert!(spec.args[1].ends_with("Chrono Trigger (USA).sfc"));
}

// ---- game page data ------------------------------------------------------------------------

struct FakeSteam {
    hits: AtomicUsize,
}

impl gl_metadata::Http for FakeSteam {
    fn send(&self, req: &gl_metadata::HttpRequest) -> Result<gl_metadata::HttpResponse> {
        self.hits.fetch_add(1, Ordering::SeqCst);
        assert!(req.url.contains("store.steampowered.com/api/appdetails"), "{}", req.url);
        let appid = req.url.split("appids=").nth(1).unwrap().split('&').next().unwrap().to_string();
        let body = json!({ appid.clone(): {"success": true, "data": {
            "short_description": format!("Steam text for {appid}"),
            "genres": [{"description": "Adventure"}],
            "developers": ["Dev Co"], "publishers": ["Pub Co"],
            "release_date": {"coming_soon": false, "date": "Nov 8, 2023"},
        }}});
        Ok(gl_metadata::HttpResponse::new(200, body.to_string().into_bytes()))
    }
}

#[test]
fn details_populate_from_steam_store_without_a_metadata_service() {
    let steam = Arc::new(FakeSteam { hits: AtomicUsize::new(0) });
    let r = rig_full(false, Some(steam.clone()), None);
    let p = r.be.create_profile("Kev", 120.0).unwrap();
    r.be.unlock_profile(&p.id, None).unwrap();
    r.be.setting_set("stores.steam.enabled", json!(true)).unwrap();
    sync_now(&r);
    let id = r.be.list_games(&GameFilter::default())[0].id.clone();
    let d = r.be.game_detail(&id).unwrap();
    assert!(d.game.summary.as_deref().unwrap().starts_with("Steam text for"));
    assert_eq!(d.game.genres, vec!["Adventure"]);
    assert_eq!(d.game.developers, vec!["Dev Co"]);
    assert_eq!(d.game.release_year, Some(2023));
    assert_eq!(d.release_date.as_deref(), Some("Nov 8, 2023"));
    assert!(d.metadata_note.is_none());
    assert!(steam.hits.load(Ordering::SeqCst) >= 2);
    r.be.refresh_metadata(&id).unwrap();
}

#[test]
fn refresh_explains_when_nothing_can_be_fetched() {
    let r = unlocked(false);
    sync_now(&r);
    let id = r.be.list_games(&GameFilter::default())[0].id.clone();
    let d = r.be.game_detail(&id).unwrap();
    assert!(d.game.summary.is_none());
    assert!(d.metadata_note.is_some());
    assert!(r.be.refresh_metadata(&id).is_err());
    r.be.setting_set("general.offline", json!(true)).unwrap();
    assert!(r.be.game_detail(&id).unwrap().metadata_note.unwrap().contains("Offline"));
}

#[test]
fn user_data_survives_resync_and_edits_layer_over_fetched() {
    let r = unlocked(true);
    sync_now(&r);
    let id = r.be.list_games(&GameFilter::default())[0].id.clone();
    let fetched = r.be.game_detail(&id).unwrap();
    assert!(fetched.game.summary.is_some());

    r.be.set_notes(&id, "remember the secret door").unwrap();
    r.be.set_tags(&id, vec!["Favorite".into(), "Co-op".into()]).unwrap();
    let c = r.be.create_collection("Weekend").unwrap();
    assert_eq!(r.be.create_collection("weekend").unwrap(), c);
    r.be.set_in_collection(&id, c, true).unwrap();
    r.be.set_game_edit(&id, gl_ui::backend::GameEdit { title: Some("Renamed".into()), developers: Some(vec!["Me".into()]), ..Default::default() }).unwrap();

    sync_now(&r);
    let d = r.be.game_detail(&id).unwrap();
    assert_eq!(d.notes, "remember the secret door");
    assert!(d.favorite() && d.game.tags.contains(&"Co-op".to_string()));
    assert_eq!(d.collections, vec![c]);
    assert_eq!(d.game.title, "Renamed");
    assert_eq!(d.game.developers, vec!["Me"]);
    assert_eq!(d.game.summary, fetched.game.summary);
    assert_eq!(r.be.collections().len(), 1);

    // Clearing the edit restores the fetched title.
    r.be.set_game_edit(&id, gl_ui::backend::GameEdit::default()).unwrap();
    assert_eq!(r.be.game_detail(&id).unwrap().game.title, fetched.game.title);
    r.be.set_notes(&id, "  ").unwrap();
    assert_eq!(r.be.game_detail(&id).unwrap().notes, "");
}

#[test]
fn smart_collections_and_memberships_persist() {
    use gl_ui::rules::{Field, Mode, Node, Op, Rule, RuleSet, SmartCollection};
    let r = unlocked(true);
    sync_now(&r);
    let id = r.be.list_games(&GameFilter::default())[0].id.clone();
    let c = r.be.create_collection("Backlog").unwrap();
    r.be.set_in_collection(&id, c, true).unwrap();
    assert_eq!(r.be.collection_memberships().get(&id), Some(&vec![c]));

    assert!(r.be.smart_collections().is_empty());
    let mut rule = Rule::new(Field::Collection);
    rule.op = Op::AnyOf;
    rule.value = c.to_string();
    let sc = SmartCollection { id: 1000, name: "Backlog games".into(), rules: RuleSet { mode: Mode::All, nodes: vec![Node::Rule(rule)] }, icon: None };
    r.be.set_smart_collections(std::slice::from_ref(&sc)).unwrap();
    assert_eq!(r.be.smart_collections(), vec![sc]);

    r.be.rename_collection(c, "Later").unwrap();
    assert_eq!(r.be.collections()[0].name, "Later");
    r.be.delete_collection(c).unwrap();
    assert!(r.be.collections().is_empty() && r.be.collection_memberships().is_empty());
}

#[test]
fn cover_and_hero_art_are_overridden_independently_and_survive_resync() {
    let r = unlocked(true);
    sync_now(&r);
    let id = r.be.list_games(&GameFilter::default())[0].id.clone();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("mine.png");
    std::fs::write(&file, png_bytes()).unwrap();

    r.be.set_art(&id, ArtKind::Cover, gl_ui::backend::ArtChoice::File(file.clone())).unwrap();
    let d = r.be.game_detail(&id).unwrap();
    assert!(d.cover_custom && !d.hero_custom);

    r.be.set_art(&id, ArtKind::Hero, gl_ui::backend::ArtChoice::Url("https://img.example/pick.png".into())).unwrap();
    let d = r.be.game_detail(&id).unwrap();
    assert!(d.cover_custom && d.hero_custom);

    // Not an image: rejected and nothing changes.
    let bad = dir.path().join("bad.png");
    std::fs::write(&bad, b"nope").unwrap();
    assert!(r.be.set_art(&id, ArtKind::Cover, gl_ui::backend::ArtChoice::File(bad)).is_err());

    sync_now(&r);
    let d = r.be.game_detail(&id).unwrap();
    assert!(d.cover_custom && d.hero_custom);
    wait_for("cover art", || r.be.art_image(&id, ArtKind::Cover).is_some());

    r.be.set_art(&id, ArtKind::Cover, gl_ui::backend::ArtChoice::Reset).unwrap();
    let d = r.be.game_detail(&id).unwrap();
    assert!(!d.cover_custom && d.hero_custom);

    let cands = r.be.art_candidates(&id, ArtKind::Hero);
    assert!(cands.iter().any(|c| c.url.contains("img.example")), "{cands:?}");
}

#[test]
fn candidate_list_dedupes_and_orders() {
    let src = |p: &str, id: &str, art: Option<&str>| Source {
        id: SourceId::new(format!("{p}:{id}")),
        game_id: GameId::new("g"),
        provider: ProviderId::new(p),
        account: None,
        external_id: id.into(),
        install_path: None,
        installed: true,
        launch: LaunchSpec::Provider,
        playtime_secs: 0,
        last_played: None,
        size_bytes: None,
        art_url: art.map(str::to_string),
    };
    let opts = ArtOptions { heroes: vec!["https://x/h1".into(), "https://x/h2".into()], grids: vec!["https://x/g1".into()], ..Default::default() };
    let sources = [src("steam", "220", Some("https://x/h1")), src("itch", "abc", None)];
    let hero = art::candidate_list(Some(&opts), &sources, ArtKind::Hero);
    assert_eq!(hero[0].url, "https://x/h1");
    assert_eq!(hero.iter().filter(|c| c.url == "https://x/h1").count(), 1);
    assert!(hero.iter().any(|c| c.url.ends_with("/220/library_hero.jpg")));
    let cover = art::candidate_list(Some(&opts), &sources, ArtKind::Cover);
    assert_eq!(cover[0].url, "https://x/g1");
    assert!(art::candidate_list(None, &[], ArtKind::Cover).is_empty());
}

#[test]
fn a_new_profile_sees_no_games_until_it_connects_something() {
    let r = rig_with(false);
    let a = r.be.create_profile("Alice", 10.0).unwrap();
    let b = r.be.create_profile("Bob", 200.0).unwrap();

    // Alice connects the store and builds up her own data.
    r.be.unlock_profile(&a.id, None).unwrap();
    r.be.set_account_connected("steam", true).unwrap();
    sync_now(&r);
    assert_eq!(titles(&r).len(), 2);
    let gid = r.be.list_games(&GameFilter::default())[0].id.clone();
    r.be.set_tags(&gid, vec!["mine".into()]).unwrap();
    let c = r.be.create_collection("Alice picks").unwrap();
    r.be.set_in_collection(&gid, c, true).unwrap();
    r.be.lock_profile();

    // Bob has connected nothing: syncing finds nothing, and none of Alice's data is visible.
    r.be.unlock_profile(&b.id, None).unwrap();
    sync_now(&r);
    assert!(r.be.list_games(&GameFilter { include_hidden: true, ..Default::default() }).is_empty());
    assert!(r.be.recent(10).is_empty());
    assert!(r.be.all_tags().is_empty());
    assert!(r.be.collections().is_empty());
    assert!(r.be.collection_memberships().is_empty());
    assert!(r.be.accounts().iter().all(|a| !a.connected));
    assert!(r.be.game_detail(&gid).is_none());

    // Disabling a store explicitly stops its scan even when it is connected.
    r.be.set_account_connected("steam", true).unwrap();
    r.be.setting_set("stores.steam.enabled", json!(false)).unwrap();
    sync_now(&r);
    assert!(r.be.list_games(&GameFilter::default()).is_empty());

    // Opting in to the local scan (without an account) brings the installed games, still only for Bob.
    r.be.setting_set("stores.steam.enabled", json!(true)).unwrap();
    sync_now(&r);
    assert_eq!(titles(&r).len(), 2);
    r.be.lock_profile();
    r.be.unlock_profile(&a.id, None).unwrap();
    assert!(r.be.collections().iter().any(|c| c.name == "Alice picks"));
}

#[test]
fn duplicates_are_suggested_dismissed_merged_split_and_survive_resync() {
    let r = unlocked(false);
    r.provider.installed.lock().unwrap().push(dg("9", "Alpha Quest Deluxe", true, exe()));
    sync_now(&r);
    let dupes_of = |r: &Rig, id: &GameId| r.be.game_detail(id).unwrap().duplicates;
    let id_of = |t: &str| r.be.list_games(&GameFilter::default()).into_iter().find(|g| g.title == t).unwrap().id;
    let (alpha, deluxe) = (id_of("Alpha Quest"), id_of("Alpha Quest Deluxe"));

    // Fuzzy matches are only suggestions, and show from either side.
    assert_eq!(dupes_of(&r, &alpha).iter().map(|d| d.id.clone()).collect::<Vec<_>>(), [deluxe.clone()]);
    assert_eq!(dupes_of(&r, &deluxe)[0].id, alpha);
    assert_eq!(dupes_of(&r, &alpha)[0].providers, ["steam"]);
    assert_eq!(titles(&r).len(), 3, "nothing merged on its own");

    // Dismissing hides it for both, and a new sync does not bring it back.
    r.be.dismiss_duplicate(&alpha, &deluxe).unwrap();
    assert!(dupes_of(&r, &alpha).is_empty() && dupes_of(&r, &deluxe).is_empty());
    sync_now(&r);
    assert!(dupes_of(&r, &alpha).is_empty());

    // Merge: one entry with both copies, and a sync keeps it that way.
    r.be.set_notes(&deluxe, "remember the shortcut").unwrap();
    r.be.set_tags(&deluxe, vec!["coop".into()]).unwrap();
    assert_eq!(r.be.merge_games(&deluxe, &alpha).unwrap(), 1);
    assert_eq!(titles(&r).len(), 2);
    let d = r.be.game_detail(&alpha).unwrap();
    assert_eq!(d.sources.len(), 2);
    assert_eq!(d.notes, "remember the shortcut");
    assert_eq!(d.game.tags, ["coop"]);
    assert!(r.be.game_detail(&deluxe).is_none());
    sync_now(&r);
    assert_eq!(titles(&r).len(), 2, "a re-sync must not recreate the merged entry");
    assert_eq!(r.be.game_detail(&alpha).unwrap().sources.len(), 2);
    assert!(r.be.merge_games(&alpha, &alpha).is_err());

    // Split one copy back out; the other stays put, and a sync keeps them apart.
    let copy = r.be.game_detail(&alpha).unwrap().sources.into_iter().find(|s| s.external_id == "9").unwrap().id;
    let only = r.be.game_detail(&alpha).unwrap().sources.into_iter().find(|s| s.external_id == "1").unwrap().id;
    assert!(r.be.split_source(&alpha, &SourceId::new("nope")).is_err());
    let fresh = r.be.split_source(&alpha, &copy).unwrap();
    assert_ne!(fresh, alpha);
    assert_eq!(titles(&r).len(), 3);
    assert_eq!(r.be.game_detail(&fresh).unwrap().sources[0].id, copy);
    sync_now(&r);
    assert_eq!(titles(&r).len(), 3);
    assert_eq!(r.be.game_detail(&alpha).unwrap().sources.iter().map(|s| s.id.clone()).collect::<Vec<_>>(), [only.clone()]);
    // A lone copy cannot be split from its own game.
    assert!(r.be.split_source(&alpha, &only).is_err());
}
