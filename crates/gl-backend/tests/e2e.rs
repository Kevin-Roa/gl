//! End-to-end through the public `Backend` API with the real database (SQLCipher by default),
//! real Steam manifest parsing, real folder scanning and the real process spawner. Only the OS
//! keychain, the network and Steam itself are faked.

mod common;

use gl_backend::{BackendConfig, MemorySecrets, RealBackend};
use gl_launch::{SystemSpawner, Timings};
use gl_providers::{ManualProvider, ProviderRegistry, SteamProvider};
use gl_store::{KdfParams, MemoryKeyStore, ProfileDb};
use gl_ui::backend::{Backend, GameFilter, LaunchOptions};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn walk(p: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            let path = e.path();
            if path.is_dir() {
                out.extend(walk(&path));
            } else {
                out.push(path);
            }
        }
    }
    out
}

fn config(missing_steam: PathBuf, keys: Arc<MemoryKeyStore>) -> BackendConfig {
    let mut registry = ProviderRegistry::new();
    registry.register(Arc::new(SteamProvider::new().with_root(missing_steam)));
    registry.register(Arc::new(ManualProvider));
    BackendConfig {
        keys,
        secrets: Arc::new(MemorySecrets::new()),
        registry,
        spawner: Arc::new(SystemSpawner),
        timings: Timings::default(),
        poll_interval: Duration::from_millis(50),
        metadata: None,
        default_proxy_url: None,
        kdf: Some(KdfParams::insecure_fast()),
        auto_sync: false,
        http: None,
        steam_info: None,
    }
}

#[test]
fn empty_dir_to_synced_launched_library() {
    let tmp = tempfile::tempdir().unwrap();
    let fx = common::build(&tmp.path().join("fixtures"));
    let data = tmp.path().join("data");
    let keys = Arc::new(MemoryKeyStore::new());
    let no_steam = tmp.path().join("no-steam-here");

    let be = RealBackend::with_config(&data, config(no_steam.clone(), keys.clone())).unwrap();

    // Empty start, then a PIN-protected profile.
    assert!(be.list_profiles().is_empty());
    let (profile, recovery) = be.create_profile_with_pin("Kevin", 210.0, "4821").unwrap();
    assert!(recovery.is_some_and(|r| !r.is_empty()), "a recovery key is offered");
    assert!(be.list_profiles()[0].has_pin);

    // Wrong PIN rejected, missing PIN rejected, right PIN accepted; locking really locks.
    assert!(be.unlock_profile(&profile.id, Some("0000")).is_err());
    assert!(be.unlock_profile(&profile.id, None).is_err());
    assert!(be.active_profile().is_none());
    be.unlock_profile(&profile.id, Some("4821")).unwrap();
    assert_eq!(be.active_profile().unwrap().name, "Kevin");
    assert_eq!(be.setting_get("profile.encrypted"), Some(json!(ProfileDb::is_encrypted())));
    be.lock_profile();
    assert!(be.active_profile().is_none());
    assert!(be.list_games(&GameFilter::default()).is_empty());
    be.unlock_profile(&profile.id, Some("4821")).unwrap();

    // On disk the database is not plain SQLite (SQLCipher is the default build).
    if ProfileDb::is_encrypted() {
        let dbs: Vec<_> = walk(&data)
            .into_iter()
            .filter(|p| p.file_name().is_some_and(|n| n == "library.db"))
            .collect();
        assert!(!dbs.is_empty());
        for f in dbs {
            let bytes = std::fs::read(&f).unwrap();
            assert!(!bytes.starts_with(b"SQLite format 3"), "{} is plain sqlite", f.display());
        }
    }

    // Point providers at the fixtures and sync.
    be.setting_set("stores.steam.folders", json!([fx.steam.to_string_lossy()])).unwrap();
    be.setting_set("library.folders", json!([fx.games.to_string_lossy()])).unwrap();
    be.sync();
    assert!(be.wait_idle(Duration::from_secs(30)));

    let rows = be.list_games(&GameFilter::default());
    let mut titles: Vec<_> = rows.iter().map(|g| g.title.as_str()).collect();
    titles.sort();
    assert_eq!(
        titles,
        ["Celeste", "Hades", "Hollow Knight", "Ping Quest", "Portal 2", "Tiny Tactics"],
        "{:?}",
        be.sync_notes()
    );
    // Hades is both a Steam install and a folder game: one merged entry with two sources.
    let hades = rows.iter().find(|g| g.title == "Hades").unwrap();
    let d = be.game_detail(&hades.id).unwrap();
    assert_eq!(d.sources.len(), 2, "{:?}", d.sources);
    assert!(
        hades.providers.iter().any(|p| p == "steam") && hades.providers.iter().any(|p| p == "manual"),
        "{:?}",
        hades.providers
    );
    // A second sync changes nothing.
    be.sync();
    assert!(be.wait_idle(Duration::from_secs(30)));
    assert_eq!(be.list_games(&GameFilter::default()).len(), 6);

    // Launch the fake game for real and check playtime.
    let ping = rows.iter().find(|g| g.title == "Ping Quest").unwrap().id.clone();
    be.set_launch_options(
        &ping,
        LaunchOptions {
            args: common::fake_exe_args().into(),
            compat_layer: "Default".into(),
            on_play: "Stay open".into(),
        },
    )
    .unwrap();
    be.launch(&ping, None).unwrap();
    assert_eq!(be.running(), Some(ping.clone()));
    wait_for("fake game to exit", 30, || be.running().is_none());
    let d = be.game_detail(&ping).unwrap();
    assert!(d.playtime_secs() >= 1, "playtime {}", d.playtime_secs());
    assert!(d.last_played().is_some());
    assert!(be.stats().total_secs >= 1);
    be.lock_profile();
    drop(be);

    // Restart: same directory, library and playtime are still there after the PIN unlock.
    let be = RealBackend::with_config(&data, config(no_steam, keys)).unwrap();
    be.unlock_profile(&profile.id, Some("4821")).unwrap();
    assert_eq!(be.list_games(&GameFilter::default()).len(), 6);
    assert!(be.game_detail(&ping).unwrap().playtime_secs() >= 1);
}
