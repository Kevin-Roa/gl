//! The real [`gl_ui::backend::Backend`]: encrypted profiles, provider sync, metadata, art and launching.
//!
//! - Methods are blocking but cheap: reads hit an in-memory settings cache or a short `Mutex` on the
//!   profile database; sync, metadata, art fetching and session supervision run on background threads.
//! - Background work bumps [`Backend::change_counter`] so the UI refreshes.
//! - Secrets (API keys, client secrets) go to the OS keychain through [`SecretStore`]. Setting keys that
//!   look secret (`*api_key`, `*secret`, `*sgdb_key`, `*token`) are routed there by `setting_set` and are
//!   never returned by `setting_get`/`settings_all`.
//! - Network and process side effects are injectable through [`BackendConfig`] for tests.

mod art;
mod blobcache;
mod cachectl;
mod dupes;
mod linking;
mod legendary;
mod emu;
mod extras;
mod meta;
mod net;
mod play;
mod secrets;
mod steaminfo;
mod sync;
mod update;
mod util;

use art::ArtState;
use gl_core::{Error, Game, GameId, Profile, ProfileId, ProviderId, Result, Source, SourceId};
use gl_launch::{OnPlay, Spawner, SystemSpawner, Timings};
use gl_metadata::{Http, MetadataSource};
use gl_platform::AppDirs;
use gl_providers::ProviderRegistry;
use gl_store::{BlobStore, GameSort, HiddenFilter, KdfParams, KeyStore, OsKeyStore, ProfileDb, ProfileManager};
use gl_ui::backend::{
    AccountInfo, ArtImage, ArtKind, Backend, GameDetail, GameFilter, GameRow, InstalledFilter, LaunchOptions, LinkMethod,
    LinkedAccountInfo, ProfileStats,
    SortKey, now_unix,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use util::{as_bool, default_hue, se};

pub use play::RegistryProviders;
pub use update::{Staged, UpdateCheck, UpdateInfo, Updater, Version};
pub use secrets::{KeyringSecrets, MemorySecrets, SecretStore, is_secret_key};

const BLOB_BUDGET: u64 = 256 * 1024 * 1024;

/// Everything environment-specific, replaceable in tests.
pub struct BackendConfig {
    pub keys: Arc<dyn KeyStore>,
    pub secrets: Arc<dyn SecretStore>,
    pub registry: ProviderRegistry,
    pub spawner: Arc<dyn Spawner>,
    pub timings: Timings,
    /// How often running sessions are polled.
    pub poll_interval: Duration,
    /// Replaces the metadata/art client entirely (tests, custom builds).
    pub metadata: Option<Arc<dyn MetadataSource>>,
    /// Used when the profile has no `metadata.proxy_url` setting.
    pub default_proxy_url: Option<String>,
    /// Argon2 cost for new PINs; `None` keeps the secure default.
    pub kdf: Option<KdfParams>,
    /// Start a background sync after each unlock (unless the profile sets `stores.auto_sync` to false).
    pub auto_sync: bool,
    /// Replaces the HTTP transport for update checks and downloads (tests).
    pub http: Option<Arc<dyn Http>>,
    /// Transport for the public Steam store API, used to fill in descriptions, genres, developers and
    /// release dates when no metadata service is configured. `None` disables it (tests).
    pub steam_info: Option<Arc<dyn Http>>,
}

impl Default for BackendConfig {
    fn default() -> Self {
        Self {
            keys: Arc::new(OsKeyStore::default()),
            secrets: Arc::new(KeyringSecrets::default()),
            registry: gl_providers::default_registry(),
            spawner: Arc::new(SystemSpawner),
            timings: Timings::default(),
            poll_interval: play::DEFAULT_POLL,
            metadata: None,
            default_proxy_url: None,
            kdf: None,
            auto_sync: false,
            http: None,
            steam_info: Some(gl_metadata::UreqHttp::shared()),
        }
    }
}

/// State of the unlocked profile. Background threads hold an `Arc` (or `Weak`) to it.
pub(crate) struct Ctx {
    pub profile: Profile,
    pub db: Mutex<ProfileDb>,
    pub blobs: Arc<Mutex<BlobStore>>,
    pub closed: AtomicBool,
    pub settings: RwLock<BTreeMap<String, Value>>,
    pub hues: Mutex<HashMap<String, (f32, f32)>>,
    pub hues_dirty: AtomicBool,
    pub art: ArtState,
    pub net: Mutex<Option<(String, Arc<net::Net>)>>,
}

impl Ctx {
    pub fn setting(&self, key: &str) -> Option<Value> {
        self.settings.read().ok()?.get(key).cloned()
    }

    pub fn setting_str(&self, key: &str) -> Option<String> {
        match self.setting(key)? {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn offline(&self) -> bool {
        self.setting("general.offline").and_then(|v| as_bool(&v)).unwrap_or(false)
    }

    pub fn secret_name(&self, key: &str) -> String {
        format!("{}/{}", self.profile.id, key)
    }
}

pub(crate) struct Inner {
    pub cfg: BackendConfig,
    pub data_dir: PathBuf,
    pub secrets: Arc<dyn SecretStore>,
    pub mgr: ProfileManager,
    pub counter: AtomicU64,
    /// Bumped when art arrives; polled separately so scrolling does not refresh the library.
    pub art_counter: AtomicU64,
    /// The profile context most recently locked; background jobs may briefly outlive it.
    pub released: Mutex<Option<std::sync::Weak<Ctx>>>,
    pub ctx: RwLock<Option<Arc<Ctx>>>,
    pub status: Mutex<Option<String>>,
    pub syncing: AtomicBool,
    /// A sync was requested while one was running: run once more when it ends.
    pub resync: AtomicBool,
    pub sync_notes: Mutex<Vec<String>>,
    pub warning: Mutex<Option<String>>,
    pub active: Mutex<Option<play::Active>>,
    /// Version string of the newest update the last check found.
    pub found_update: Mutex<Option<String>>,
    /// Store account clients (replaceable in tests).
    pub linkers: RwLock<Arc<gl_providers::link::LinkerRegistry>>,
    /// Opens URIs and web pages (replaceable in tests).
    pub opener: RwLock<UriOpener>,
    /// App-managed legendary install state.
    pub(crate) legendary: legendary::LegendaryState,
}

pub type UriOpener = Arc<dyn Fn(&str) -> Result<()> + Send + Sync>;

impl Inner {
    pub(crate) fn linkers(&self) -> Arc<gl_providers::link::LinkerRegistry> {
        self.linkers.read().unwrap().clone()
    }

    pub(crate) fn opener(&self) -> UriOpener {
        self.opener.read().unwrap().clone()
    }

    /// The readable result, plus the updater and release when one is available.
    pub(crate) fn check_updates(&self) -> Result<(String, Option<(Updater, UpdateInfo)>)> {
        let ctx = self.ctx();
        if ctx.as_ref().is_some_and(|c| c.offline()) {
            return Ok(("Offline mode is on, so gl did not check for updates. Turn it off in General settings.".into(), None));
        }
        let setting = ctx.as_ref().and_then(|c| c.setting_str("updates.repo")).filter(|s| !s.trim().is_empty());
        let raw = setting.unwrap_or_else(|| update::default_repo().to_string());
        if raw.trim().is_empty() {
            return Ok(("Update checking is not set up: this build has no release repository. Set `updates.repo` to owner/name.".into(), None));
        }
        let repo = update::normalize_repo(&raw).ok_or_else(|| Error::Other(format!("`{raw}` is not a GitHub repository (use owner/name)")))?;
        let channel = ctx.as_ref().and_then(|c| c.setting_str("updates.channel")).unwrap_or_default();
        let prerelease_ok = matches!(channel.as_str(), "beta" | "prerelease" | "pre-release");
        let http = self.cfg.http.clone().unwrap_or_else(update::UpdateHttp::shared);
        let updater = Updater::new(http, repo, prerelease_ok);
        let check = updater.check()?;
        let msg = check.message();
        Ok(match check {
            UpdateCheck::Available(info) => {
                *self.found_update.lock().unwrap() = Some(info.version.to_string());
                (msg, Some((updater, info)))
            }
            UpdateCheck::UpToDate { .. } => {
                *self.found_update.lock().unwrap() = None;
                (msg, None)
            }
        })
    }

    pub fn bump(&self) {
        self.counter.fetch_add(1, Ordering::Relaxed);
    }

    pub fn bump_art(&self) {
        self.art_counter.fetch_add(1, Ordering::Relaxed);
    }

    pub fn ctx(&self) -> Option<Arc<Ctx>> {
        self.ctx.read().ok()?.clone()
    }

    /// `general.offline`: no metadata, owned-games API, update or uncached art traffic.
    pub fn is_offline(&self) -> bool {
        self.ctx().is_some_and(|c| c.offline())
    }
}

pub struct RealBackend {
    inner: Arc<Inner>,
}

impl RealBackend {
    /// Production wiring: OS keychain, default providers, data under `dirs.data`.
    pub fn new(dirs: &AppDirs) -> Result<Self> {
        Self::with_config(dirs.data.clone(), BackendConfig::default())
    }

    pub fn with_config(data_dir: impl Into<PathBuf>, cfg: BackendConfig) -> Result<Self> {
        let data_dir = data_dir.into();
        let mut mgr = ProfileManager::new(data_dir.clone(), cfg.keys.clone()).map_err(se)?;
        if let Some(k) = cfg.kdf {
            mgr = mgr.with_kdf_params(k);
        }
        let inner = Inner {
            secrets: cfg.secrets.clone(),
            data_dir,
            cfg,
            mgr,
            counter: AtomicU64::new(0),
            art_counter: AtomicU64::new(0),
            released: Mutex::new(None),
            ctx: RwLock::new(None),
            status: Mutex::new(None),
            syncing: AtomicBool::new(false),
            resync: AtomicBool::new(false),
            sync_notes: Mutex::new(Vec::new()),
            warning: Mutex::new(None),
            active: Mutex::new(None),
            found_update: Mutex::new(None),
            linkers: RwLock::new(Arc::new(Default::default())),
            opener: RwLock::new(Arc::new(|u: &str| gl_platform::open_uri(u))),
            legendary: Default::default(),
        };
        Ok(Self { inner: Arc::new(inner) })
    }

    /// Replace the store account clients (tests, custom builds).
    pub fn set_linkers(&self, l: gl_providers::link::LinkerRegistry) {
        *self.inner.linkers.write().unwrap() = Arc::new(l);
    }

    /// Replace how URIs and web pages are opened (tests).
    pub fn set_uri_opener(&self, f: UriOpener) {
        *self.inner.opener.write().unwrap() = f;
    }

    // ---- extras beyond the trait -------------------------------------------------------

    /// Takes the pending playtime-limit reminder, if any. Poll this alongside `change_counter`.
    pub fn take_warning(&self) -> Option<String> {
        self.inner.warning.lock().unwrap().take()
    }

    /// Checks for an update, then downloads and stages it in `<data>/updates` (SHA-256 verified when the
    /// release publishes a checksum). Never replaces the running executable; tells the user to restart.
    pub fn stage_update(&self) -> Result<String> {
        let (msg, found) = self.inner.check_updates()?;
        let Some((updater, info)) = found else { return Ok(msg) };
        let staged = updater.stage(&info, &self.inner.data_dir.join("updates"))?;
        Ok(staged.message())
    }

    /// Whether a library sync is in progress.
    pub fn is_syncing(&self) -> bool {
        self.inner.syncing.load(Ordering::SeqCst)
    }

    /// Problems from the last sync (a provider was unreachable, a key was rejected, ...).
    pub fn sync_notes(&self) -> Vec<String> {
        self.inner.sync_notes.lock().unwrap().clone()
    }

    /// What the window should do when this game starts: per-game override, else `general.on_play`
    /// (or `launch.on_play`), else stay open.
    pub fn on_play(&self, game: Option<&GameId>) -> OnPlay {
        let Some(ctx) = self.inner.ctx() else { return OnPlay::StayOpen };
        let per_game = game.and_then(|g| play::parse_on_play(&play::load_options(&ctx, g).on_play));
        let global = ["launch.on_play", "general.on_play"]
            .iter()
            .find_map(|k| ctx.setting_str(k).and_then(|s| play::parse_on_play(&s)))
            .unwrap_or_default();
        OnPlay::resolve(global, per_game)
    }

    /// Stores a secret for the active profile in the keychain (same as `setting_set` on a secret key).
    pub fn set_secret(&self, key: &str, value: &str) -> Result<()> {
        let ctx = self.require_ctx()?;
        let name = ctx.secret_name(key);
        if value.is_empty() {
            self.inner.secrets.delete(&name)
        } else {
            self.inner.secrets.set(&name, value)
        }
        .map_err(|e| Error::Other(format!("Could not update the keychain: {e}")))?;
        *ctx.net.lock().unwrap() = None;
        Ok(())
    }

    pub fn has_secret(&self, key: &str) -> bool {
        self.inner.ctx().is_some_and(|c| self.inner.secrets.get(&c.secret_name(key)).is_some())
    }

    /// Creates a PIN-protected profile; returns it with its one-time recovery key.
    pub fn create_profile_with_pin(&self, name: &str, hue: f32, pin: &str) -> Result<(Profile, Option<String>)> {
        let c = self.inner.mgr.create(name, hue, Some(pin)).map_err(se)?;
        self.inner.bump();
        Ok((c.profile, c.recovery_key))
    }

    /// Sets or changes a PIN; returns a fresh recovery key.
    pub fn set_pin(&self, id: &ProfileId, current: Option<&str>, new_pin: &str) -> Result<String> {
        let k = self.inner.mgr.set_pin(id, current, new_pin).map_err(se)?;
        self.inner.bump();
        Ok(k)
    }

    pub fn remove_pin(&self, id: &ProfileId, current: &str) -> Result<()> {
        self.inner.mgr.remove_pin(id, current).map_err(se)?;
        self.inner.bump();
        Ok(())
    }

    /// Blocks until no sync is running or `timeout` passes. Mostly for tests and shutdown.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let end = std::time::Instant::now() + timeout;
        while self.is_syncing() {
            if std::time::Instant::now() > end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    fn require_ctx(&self) -> Result<Arc<Ctx>> {
        self.inner.ctx().ok_or_else(|| Error::Auth("No profile is unlocked".into()))
    }

    fn rows(&self, ctx: &Ctx, f: &GameFilter) -> Vec<GameRow> {
        let infos = extras::all_infos(ctx);
        let (games, sources) = {
            let db = ctx.db.lock().unwrap();
            let g = db.list_games(&gl_store::GameFilter {
                hidden: if f.include_hidden { HiddenFilter::Include } else { HiddenFilter::Exclude },
                sort: GameSort::Title,
                ..Default::default()
            });
            (g.unwrap_or_default(), db.all_sources().unwrap_or_default())
        };
        let mut by_game: HashMap<&str, Vec<&Source>> = HashMap::new();
        for s in &sources {
            by_game.entry(s.game_id.as_str()).or_default().push(s);
        }
        let hues = ctx.hues.lock().unwrap();
        let q = f.query.to_lowercase();
        let mut rows: Vec<GameRow> = games
            .iter()
            .filter(|g| q.is_empty() || g.title.to_lowercase().contains(&q) || g.genres.iter().any(|x| x.to_lowercase().contains(&q)))
            .filter(|g| f.tag.as_ref().is_none_or(|t| g.tags.contains(t)))
            .map(|g| {
                let srcs = by_game.get(g.id.as_str()).map(Vec::as_slice).unwrap_or(&[]);
                let (hue, sat) = hues.get(g.id.as_str()).copied().unwrap_or_else(|| default_hue(&g.id));
                GameRow {
                    id: g.id.clone(),
                    title: g.title.clone(),
                    installed: srcs.iter().any(|s| s.installed),
                    providers: {
                        let mut p: Vec<String> = srcs.iter().map(|s| s.provider.0.clone()).collect();
                        p.dedup();
                        p
                    },
                    playtime_secs: srcs.iter().map(|s| s.playtime_secs).sum(),
                    last_played: srcs.iter().filter_map(|s| s.last_played).max(),
                    tags: g.tags.clone(),
                    genres: g.genres.clone(),
                    hidden: g.hidden,
                    rating: g.rating,
                    year: g.release_year,
                    hue,
                    sat,
                    extra: extras::row_extra(g, srcs, infos.get(g.id.as_str())),
                }
            })
            .filter(|r| f.providers.is_empty() || r.providers.iter().any(|p| f.providers.contains(p)))
            .filter(|r| match f.installed {
                InstalledFilter::Any => true,
                InstalledFilter::Installed => r.installed,
                InstalledFilter::NotInstalled => !r.installed,
            })
            .collect();
        match f.sort {
            SortKey::Title => rows.sort_by_cached_key(|r| r.title.to_lowercase()),
            SortKey::LastPlayed => rows.sort_by_key(|r| std::cmp::Reverse(r.last_played.unwrap_or(0))),
            SortKey::Playtime => rows.sort_by_key(|r| std::cmp::Reverse(r.playtime_secs)),
            SortKey::Rating => rows.sort_by(|a, b| b.rating.unwrap_or(0.0).total_cmp(&a.rating.unwrap_or(0.0))),
            SortKey::Year => rows.sort_by_key(|r| std::cmp::Reverse(r.year.unwrap_or(0))),
        }
        if f.descending {
            rows.reverse();
        }
        rows
    }
}

fn provider_note(id: &str) -> &'static str {
    match id {
        "steam" => "Local scan is always on. Owned games need a SteamID and Web API key.",
        "epic" => "Uses the legendary sidecar for sign-in and library.",
        "gog" => "Installed games come from the registry; the owned list reads the GOG Galaxy database.",
        "itch" => "Installed games come from the itch app. Add an itch.io API key for owned games.",
        "xbox" => "Scans XboxGames folders for installed Game Pass and Store games (Windows).",
        "humble" => "Owned DRM-free games come from your Humble Bundle account. Link it with your session cookie.",
        "amazon" => "Scans the Amazon Games launcher's install database for installed games (Windows).",
        "ea" => "Reads EA app installs from the registry and the EA Games folders (Windows).",
        "battlenet" => "Reads Blizzard game installs from the Windows uninstall registry (Windows).",
        "ubisoft" => "Reads installed games from the Ubisoft Connect registry entries (Windows).",
        "emu" => "Set up emulators and ROM folders in Settings > Emulators; ROMs become games.",
        _ => "",
    }
}

impl Backend for RealBackend {
    fn change_counter(&self) -> u64 {
        self.inner.counter.load(Ordering::Relaxed)
    }

    fn art_counter(&self) -> u64 {
        self.inner.art_counter.load(Ordering::Relaxed)
    }

    fn cache_usage(&self) -> gl_ui::backend::CacheUsage {
        match self.inner.ctx() {
            Some(ctx) => cachectl::usage(&self.inner.data_dir, &ctx),
            None => Default::default(),
        }
    }

    fn cache_clear(&self, kind: gl_ui::backend::CacheKind) -> Result<u64> {
        let ctx = self.inner.ctx().ok_or_else(|| Error::Other("No profile is unlocked".into()))?;
        let freed = cachectl::clear(&self.inner.data_dir, &ctx, kind);
        // Art decodes again on demand; the UI refreshes when this ticks.
        self.inner.art_counter.fetch_add(1, Ordering::Relaxed);
        Ok(freed)
    }

    fn cache_prune(&self, policy: gl_ui::backend::CachePolicy) -> u64 {
        self.inner.ctx().map_or(0, |ctx| cachectl::prune(&self.inner.data_dir, &ctx, policy))
    }

    fn art_cache_dir(&self) -> Option<std::path::PathBuf> {
        let ctx = self.inner.ctx()?;
        Some(self.inner.data_dir.join("cache").join("grids").join(ctx.profile.id.to_string()))
    }

    fn art_image(&self, id: &GameId, kind: ArtKind) -> Option<Arc<ArtImage>> {
        self.inner.ctx()?.art.get_or_schedule(id, kind)
    }

    fn sync(&self) {
        let Some(ctx) = self.inner.ctx() else { return };
        if self.inner.syncing.swap(true, Ordering::SeqCst) {
            // Settings may have changed since the running sync read them (first-run setup).
            self.inner.resync.store(true, Ordering::SeqCst);
            return;
        }
        self.inner.set_status(Some("Syncing...".into()));
        let inner = self.inner.clone();
        tracing::debug!("sync requested");
        let spawned = std::thread::Builder::new().name("gl-sync".into()).spawn(move || {
            loop {
                inner.run_sync(&ctx);
                if !inner.resync.swap(false, Ordering::SeqCst) || ctx.closed.load(Ordering::Relaxed) {
                    break;
                }
            }
            inner.syncing.store(false, Ordering::SeqCst);
        });
        if let Err(e) = &spawned {
            tracing::error!(error = %e, "could not start the sync thread");
        }
        if spawned.is_err() {
            self.inner.syncing.store(false, Ordering::SeqCst);
            self.inner.set_status(None);
        }
    }

    fn sync_status(&self) -> Option<String> {
        let s = self.inner.status.lock().unwrap().clone();
        s.or_else(|| self.inner.is_offline().then(|| "Offline mode".to_string()))
    }

    fn list_games(&self, filter: &GameFilter) -> Vec<GameRow> {
        match self.inner.ctx() {
            Some(ctx) => self.rows(&ctx, filter),
            None => Vec::new(),
        }
    }

    fn game_detail(&self, id: &GameId) -> Option<GameDetail> {
        let ctx = self.inner.ctx()?;
        let gws = ctx.db.lock().unwrap().get_game_with_sources(id).ok()??;
        let (hue, sat) = ctx.hues.lock().unwrap().get(id.as_str()).copied().unwrap_or_else(|| default_hue(id));
        let edit = meta::load_edit(&ctx, id);
        let mut game = gws.game;
        edit.apply(&mut game);
        let info = meta::load_info(&ctx, id);
        let (collections, sessions) = {
            let db = ctx.db.lock().unwrap();
            (
                db.collections_for_game(id).unwrap_or_default(),
                db.sessions_for_game(id).unwrap_or_default().into_iter().map(|s| (s.started_at, s.ended_at)).collect::<Vec<_>>(),
            )
        };
        let metadata_note = (game.summary.is_none() || game.genres.is_empty() || game.developers.is_empty()).then(|| {
            if ctx.offline() {
                "Offline mode is on, so details were not fetched.".to_string()
            } else if self.inner.cfg.metadata.is_none() && !self.inner.net(&ctx).has_meta && !gws.sources.iter().any(|s| s.provider.as_str() == ProviderId::STEAM) {
                "No metadata service is set up for this game's store. Add a proxy or keys in Settings, or edit the details yourself.".to_string()
            } else {
                "Some details have not been fetched yet. Use Refresh details to try now.".to_string()
            }
        });
        Some(GameDetail {
            launch_options: play::load_options(&ctx, id),
            release_date: info.get("release_date").and_then(Value::as_str).map(str::to_string),
            notes: meta::load_notes(&ctx, id),
            collections,
            play: gl_ui::backend::PlayStats::from_sessions(&sessions, now_unix()),
            edit,
            cover_custom: art::get_override(&ctx, id, ArtKind::Cover).is_some(),
            hero_custom: art::get_override(&ctx, id, ArtKind::Hero).is_some(),
            achievements: None,
            metadata_note,
            duplicates: dupes::suggestions(&ctx, id),
            game,
            sources: gws.sources,
            hue,
            sat,
            how_long_to_beat: None,
            protondb: None,
            screenshots: 0,
            chapter: None,
        })
    }

    fn set_tags(&self, id: &GameId, tags: Vec<String>) -> Result<()> {
        let ctx = self.require_ctx()?;
        ctx.db.lock().unwrap().set_tags(id, &tags).map_err(se)?;
        self.inner.bump();
        Ok(())
    }

    fn set_notes(&self, id: &GameId, notes: &str) -> Result<()> {
        let ctx = self.require_ctx()?;
        meta::save_notes(&ctx, id, notes)?;
        self.inner.bump();
        Ok(())
    }

    fn collections(&self) -> Vec<gl_ui::backend::CollectionInfo> {
        let Some(ctx) = self.inner.ctx() else { return Vec::new() };
        let list = ctx.db.lock().unwrap().list_collections().unwrap_or_default();
        list.into_iter().map(|c| gl_ui::backend::CollectionInfo { id: c.id, name: c.name }).collect()
    }

    fn create_collection(&self, name: &str) -> Result<i64> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Other("Enter a collection name".into()));
        }
        let ctx = self.require_ctx()?;
        let db = ctx.db.lock().unwrap();
        if let Some(c) = db.list_collections().map_err(se)?.into_iter().find(|c| c.name.eq_ignore_ascii_case(name)) {
            return Ok(c.id);
        }
        let id = db.create_collection(name).map_err(se)?;
        drop(db);
        self.inner.bump();
        Ok(id)
    }

    fn set_in_collection(&self, id: &GameId, collection: i64, member: bool) -> Result<()> {
        let ctx = self.require_ctx()?;
        {
            let db = ctx.db.lock().unwrap();
            if member { db.add_to_collection(collection, id) } else { db.remove_from_collection(collection, id) }.map_err(se)?;
        }
        self.inner.bump();
        Ok(())
    }

    fn rename_collection(&self, id: i64, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Other("Enter a collection name".into()));
        }
        let ctx = self.require_ctx()?;
        ctx.db.lock().unwrap().rename_collection(id, name).map_err(se)?;
        self.inner.bump();
        Ok(())
    }

    fn delete_collection(&self, id: i64) -> Result<()> {
        let ctx = self.require_ctx()?;
        ctx.db.lock().unwrap().delete_collection(id).map_err(se)?;
        self.inner.bump();
        Ok(())
    }

    fn collection_memberships(&self) -> std::collections::BTreeMap<GameId, Vec<i64>> {
        let mut out: std::collections::BTreeMap<GameId, Vec<i64>> = Default::default();
        if let Some(ctx) = self.inner.ctx() {
            for (c, g) in ctx.db.lock().unwrap().collection_memberships().unwrap_or_default() {
                out.entry(g).or_default().push(c);
            }
        }
        out
    }

    fn set_game_edit(&self, id: &GameId, edit: gl_ui::backend::GameEdit) -> Result<()> {
        let ctx = self.require_ctx()?;
        meta::save_edit(&ctx, id, &edit)?;
        self.inner.bump();
        Ok(())
    }

    fn refresh_metadata(&self, id: &GameId) -> Result<String> {
        let ctx = self.require_ctx()?;
        self.inner.refresh_game(&ctx, id)
    }

    fn art_candidates(&self, id: &GameId, kind: ArtKind) -> Vec<gl_ui::backend::ArtCandidate> {
        match self.inner.ctx() {
            Some(ctx) => art::candidates(&self.inner, &ctx, id, kind),
            None => Vec::new(),
        }
    }

    fn art_preview(&self, url: &str, kind: ArtKind) -> Option<Arc<ArtImage>> {
        let ctx = self.inner.ctx()?;
        art::preview(&self.inner, &ctx, url, kind).map(Arc::new)
    }

    fn art_choice_url(&self, id: &GameId, kind: ArtKind) -> Option<String> {
        let ctx = self.inner.ctx()?;
        art::choice_url(&ctx, id, kind)
    }

    fn set_art(&self, id: &GameId, kind: ArtKind, choice: gl_ui::backend::ArtChoice) -> Result<()> {
        let ctx = self.require_ctx()?;
        art::set_art(&self.inner, &ctx, id, kind, choice)
    }

    fn merge_games(&self, from: &GameId, into: &GameId) -> Result<usize> {
        let ctx = self.require_ctx()?;
        let moved = dupes::merge(&ctx, from, into)?;
        self.inner.bump();
        Ok(moved)
    }

    fn split_source(&self, game: &GameId, source: &SourceId) -> Result<GameId> {
        let ctx = self.require_ctx()?;
        let id = dupes::split(&ctx, game, source)?;
        self.inner.bump();
        Ok(id)
    }

    fn dismiss_duplicate(&self, a: &GameId, b: &GameId) -> Result<()> {
        let ctx = self.require_ctx()?;
        dupes::dismiss(&ctx, a, b)
    }

    fn recent(&self, limit: usize) -> Vec<GameRow> {
        let mut rows = self.list_games(&GameFilter { sort: SortKey::LastPlayed, ..Default::default() });
        rows.retain(|r| r.last_played.is_some());
        rows.truncate(limit);
        rows
    }

    fn all_tags(&self) -> Vec<String> {
        let Some(ctx) = self.inner.ctx() else { return Vec::new() };
        let mut t: Vec<String> = ctx.db.lock().unwrap().all_tags().unwrap_or_default().into_iter().map(|(n, _)| n).collect();
        t.sort();
        t
    }

    fn providers(&self) -> Vec<(String, String)> {
        self.inner.cfg.registry.all().iter().map(|p| (p.id().0, p.name().to_string())).collect()
    }

    fn set_hidden(&self, id: &GameId, hidden: bool) -> Result<()> {
        let ctx = self.require_ctx()?;
        ctx.db.lock().unwrap().set_hidden(id, hidden).map_err(se)?;
        self.inner.bump();
        Ok(())
    }

    fn set_launch_options(&self, id: &GameId, opts: LaunchOptions) -> Result<()> {
        let ctx = self.require_ctx()?;
        play::save_options(&ctx, id, &opts)?;
        self.inner.bump();
        Ok(())
    }

    fn launch(&self, id: &GameId, source: Option<&SourceId>) -> Result<()> {
        let ctx = self.require_ctx()?;
        self.inner.launch(&ctx, id, source)
    }

    fn stop(&self, id: &GameId) -> Result<()> {
        self.inner.stop(id)
    }

    fn running(&self) -> Option<GameId> {
        self.inner.active.lock().unwrap().as_ref().map(|a| a.game.clone())
    }

    fn setting_get(&self, key: &str) -> Option<Value> {
        if is_secret_key(key) {
            return None;
        }
        // Read-only, derived from the build: whether the profile database is SQLCipher-encrypted.
        if key == "profile.encrypted" {
            self.inner.ctx()?;
            return Some(Value::Bool(gl_store::ProfileDb::is_encrypted()));
        }
        self.inner.ctx()?.setting(key)
    }

    fn setting_set(&self, key: &str, value: Value) -> Result<()> {
        if key == "profile.encrypted" {
            return Ok(()); // derived, read-only
        }
        if is_secret_key(key) {
            let s = match &value {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            return self.set_secret(key, &s);
        }
        let ctx = self.require_ctx()?;
        {
            let db = ctx.db.lock().unwrap();
            db.set_setting(key, &value).map_err(se)?;
            let mut cache = ctx.settings.write().unwrap();
            if cache.insert(key.to_string(), value).is_none() {
                let keys: Vec<&String> = cache.keys().collect();
                db.set_setting("_index", &keys).map_err(se)?;
            }
        }
        Ok(())
    }

    fn settings_all(&self) -> BTreeMap<String, Value> {
        self.inner.ctx().map(|c| c.settings.read().unwrap().clone()).unwrap_or_default()
    }

    fn list_profiles(&self) -> Vec<Profile> {
        self.inner.mgr.list().unwrap_or_default()
    }

    fn active_profile(&self) -> Option<Profile> {
        let ctx = self.inner.ctx()?;
        // Re-read so PIN changes show up.
        self.inner.mgr.list().ok()?.into_iter().find(|p| p.id == ctx.profile.id).or_else(|| Some(ctx.profile.clone()))
    }

    fn unlock_profile(&self, id: &ProfileId, pin: Option<&str>) -> Result<()> {
        let t0 = std::time::Instant::now();
        let db = self.inner.mgr.unlock(id, pin).map_err(|e| {
            tracing::warn!(profile = %id, pin_given = pin.is_some(), error = %e, "profile unlock failed");
            se(e)
        })?;
        let blobs = db.blob_store(BLOB_BUDGET).map_err(se)?;
        let profile = self
            .inner
            .mgr
            .list()
            .map_err(se)?
            .into_iter()
            .find(|p| &p.id == id)
            .ok_or_else(|| Error::NotFound(format!("profile {id}")))?;

        let mut settings = BTreeMap::new();
        for k in db.get_setting::<Vec<String>>("_index").ok().flatten().unwrap_or_default() {
            if let Ok(Some(v)) = db.get_setting::<Value>(&k) {
                settings.insert(k, v);
            }
        }
        let hues = db.get_setting::<HashMap<String, (f32, f32)>>("art.hues").ok().flatten().unwrap_or_default();

        let ctx = Arc::new(Ctx {
            profile,
            db: Mutex::new(db),
            blobs: Arc::new(Mutex::new(blobs)),
            closed: AtomicBool::new(false),
            settings: RwLock::new(settings),
            hues: Mutex::new(hues),
            hues_dirty: AtomicBool::new(false),
            art: ArtState::new(),
            net: Mutex::new(None),
        });
        art::spawn_worker(self.inner.clone(), Arc::downgrade(&ctx), ctx.art.shared());
        // Warm the art cache for the whole library right away (cached rows paint first).
        ctx.art.request_preload();
        self.lock_profile();
        *self.inner.ctx.write().unwrap() = Some(ctx);
        tracing::info!(profile = %id, elapsed_ms = t0.elapsed().as_millis() as u64, "profile opened");
        self.inner.bump();
        let auto = self.inner.cfg.auto_sync && self.setting_get("stores.auto_sync").and_then(|v| as_bool(&v)).unwrap_or(true);
        if auto {
            self.sync();
        }
        Ok(())
    }

    fn lock_profile(&self) {
        let old = self.inner.ctx.write().unwrap().take();
        if let Some(c) = old {
            tracing::info!(profile = %c.profile.id, "profile locked");
            *self.inner.released.lock().unwrap() = Some(Arc::downgrade(&c));
            c.closed.store(true, Ordering::Relaxed);
            c.art.close();
            if c.hues_dirty.swap(false, Ordering::Relaxed) {
                let hues = c.hues.lock().unwrap().clone();
                let _ = c.db.lock().unwrap().set_setting("art.hues", &hues);
            }
        }
        self.inner.set_status(None);
        self.inner.bump();
    }

    fn create_profile(&self, name: &str, hue: f32) -> Result<Profile> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Other("Enter a profile name".into()));
        }
        let c = self.inner.mgr.create(name, hue, None).map_err(se)?;
        self.inner.bump();
        Ok(c.profile)
    }

    fn create_profile_full(&self, name: &str, hue: f32, pin: Option<&str>) -> Result<(Profile, Option<String>)> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Other("Enter a profile name".into()));
        }
        let pin = pin.filter(|p| !p.is_empty());
        let c = self.inner.mgr.create(name, hue, pin).map_err(se)?;
        self.inner.bump();
        Ok((c.profile, c.recovery_key))
    }

    fn update_profile(&self, id: &ProfileId, name: &str, hue: f32) -> Result<Profile> {
        let p = self.inner.mgr.update(id, name, hue).map_err(se)?;
        self.inner.bump();
        Ok(p)
    }

    fn set_profile_pin(&self, id: &ProfileId, current: Option<&str>, new_pin: &str) -> Result<Option<String>> {
        self.set_pin(id, current, new_pin).map(Some)
    }

    fn remove_profile_pin(&self, id: &ProfileId, current: &str) -> Result<()> {
        self.remove_pin(id, current)
    }

    fn delete_profile(&self, id: &ProfileId) -> Result<()> {
        if self.inner.ctx().is_some_and(|c| &c.profile.id == id) {
            self.lock_profile();
        }
        // A background art job may still hold the database for a moment after locking.
        let released = self.inner.released.lock().unwrap().take();
        if let Some(w) = released {
            for _ in 0..80 {
                if w.strong_count() == 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
        if let Err(e) = self.inner.mgr.delete(id) {
            // The registry entry goes first; if only removing the (briefly locked) folder
            // failed, finish that part with a few retries instead of leaving it behind.
            let gone = self.inner.mgr.list().is_ok_and(|l| l.iter().all(|p| &p.id != id));
            if !gone {
                return Err(se(e));
            }
            let dir = self.inner.mgr.profile_dir(id);
            let mut last = None;
            for _ in 0..40 {
                match std::fs::remove_dir_all(&dir) {
                    Ok(()) => {
                        last = None;
                        break;
                    }
                    Err(e) if !dir.exists() => {
                        let _ = e;
                        last = None;
                        break;
                    }
                    Err(e) => last = Some(e),
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            if let Some(e) = last {
                return Err(Error::Other(format!("io: {e}")));
            }
        }
        let _ = std::fs::remove_dir_all(self.inner.data_dir.join("cache").join("art").join(id.to_string()));
        let _ = std::fs::remove_dir_all(self.inner.data_dir.join("cache").join("grids").join(id.to_string()));
        self.inner.bump();
        Ok(())
    }

    fn stats(&self) -> ProfileStats {
        let Some(ctx) = self.inner.ctx() else { return ProfileStats::default() };
        let now = now_unix();
        let show_hidden = ctx.setting("library.hidden_in_search").and_then(|v| as_bool(&v)).unwrap_or(false);
        let (games, sources) = {
            let db = ctx.db.lock().unwrap();
            (
                db.list_games(&gl_store::GameFilter { hidden: HiddenFilter::Include, ..Default::default() }).unwrap_or_default(),
                db.all_sources().unwrap_or_default(),
            )
        };
        let mut by_game: HashMap<&str, Vec<&Source>> = HashMap::new();
        for s in &sources {
            by_game.entry(s.game_id.as_str()).or_default().push(s);
        }
        let mut out = ProfileStats::default();
        let mut by_prov: BTreeMap<String, (usize, u64)> = BTreeMap::new();
        let mut by_genre: BTreeMap<String, u64> = BTreeMap::new();
        let mut recent_games: Vec<&Game> = Vec::new();
        let mut top = Vec::new();
        for g in &games {
            out.games += 1;
            if g.hidden {
                out.hidden += 1;
            }
            let srcs = by_game.get(g.id.as_str()).map(Vec::as_slice).unwrap_or(&[]);
            if srcs.iter().any(|s| s.installed) {
                out.installed += 1;
            }
            if g.hidden && !show_hidden {
                continue;
            }
            let t: u64 = srcs.iter().map(|s| s.playtime_secs).sum();
            out.total_secs += t;
            for s in srcs {
                let e = by_prov.entry(s.provider.0.clone()).or_default();
                e.0 += 1;
                e.1 += s.playtime_secs;
            }
            for gn in &g.genres {
                *by_genre.entry(gn.clone()).or_default() += t;
            }
            if t > 0 {
                top.push((g.id.clone(), g.title.clone(), t));
            }
            if srcs.iter().filter_map(|s| s.last_played).any(|lp| now - lp < 31 * 86_400) {
                recent_games.push(g);
            }
        }
        top.sort_by_key(|x| std::cmp::Reverse(x.2));
        top.truncate(6);
        out.top = top;

        let names: HashMap<String, String> =
            self.inner.cfg.registry.all().iter().map(|p| (p.id().0, p.name().to_string())).collect();
        out.by_provider = by_prov
            .into_iter()
            .map(|(k, v)| (names.get(&k).cloned().unwrap_or(k), v.0, v.1))
            .collect();
        out.by_provider.sort_by_key(|x| std::cmp::Reverse(x.2));
        let mut gv: Vec<_> = by_genre.into_iter().filter(|(_, t)| *t > 0).collect();
        gv.sort_by_key(|x| std::cmp::Reverse(x.1));
        gv.truncate(6);
        out.by_genre = gv;

        let cutoff = now - 30 * 86_400;
        {
            let db = ctx.db.lock().unwrap();
            for g in recent_games {
                for s in db.sessions_for_game(&g.id).unwrap_or_default() {
                    let end = s.ended_at.unwrap_or(now).min(now);
                    let start = s.started_at.max(cutoff);
                    if end > start {
                        out.last_30_days_secs += (end - start) as u64;
                    }
                }
            }
            let week = 604_800;
            let cur = now / week * week;
            let stats = db.stats().unwrap_or_default();
            out.weekly_hours = (0..12)
                .map(|i| {
                    let w = cur - (11 - i) * week;
                    stats.by_week.iter().find(|b| b.week_start == w).map(|b| b.secs as f32 / 3600.0).unwrap_or(0.0)
                })
                .collect();
        }
        out
    }

    fn accounts(&self) -> Vec<AccountInfo> {
        let ctx = self.inner.ctx();
        let (rows, sources) = match &ctx {
            Some(c) => {
                let db = c.db.lock().unwrap();
                (db.list_accounts().unwrap_or_default(), db.all_sources().unwrap_or_default())
            }
            None => (Vec::new(), Vec::new()),
        };
        self.inner
            .cfg
            .registry
            .all()
            .into_iter()
            .filter(|p| p.id().as_str() != ProviderId::MANUAL)
            .map(|p| {
                let pid = p.id();
                let row = rows.iter().find(|a| a.provider == pid && !linking::is_linked(a));
                let connected = row.is_some_and(|a| a.config.get("connected").and_then(Value::as_bool) != Some(false));
                let account = row.and_then(|a| {
                    ctx.as_ref()
                        .and_then(|c| c.setting_str(&format!("stores.{pid}.account")))
                        .filter(|s| !s.is_empty())
                        .or_else(|| a.config.get("account").and_then(Value::as_str).map(str::to_string))
                        .or_else(|| Some(a.name.clone()).filter(|n| n != "default"))
                });
                AccountInfo {
                    provider: pid.0.clone(),
                    name: p.name().to_string(),
                    connected,
                    account,
                    games: sources.iter().filter(|s| s.provider == pid).count(),
                    note: provider_note(pid.as_str()).to_string(),
                }
            })
            .collect()
    }

    fn set_account_connected(&self, provider: &str, connected: bool) -> Result<()> {
        let ctx = self.require_ctx()?;
        let pid = ProviderId::new(provider);
        if self.inner.cfg.registry.get(&pid).is_none() {
            return Err(Error::NotFound(format!("provider {provider}")));
        }
        let db = ctx.db.lock().unwrap();
        let existing = db.list_accounts().map_err(se)?.into_iter().find(|a| a.provider == pid && !linking::is_linked(a));
        let name = existing
            .as_ref()
            .map(|a| a.name.clone())
            .or_else(|| ctx.setting_str(&format!("stores.{provider}.account")).filter(|s| !s.is_empty()))
            .unwrap_or_else(|| "default".into());
        let mut config = existing.map(|a| a.config).filter(Value::is_object).unwrap_or_else(|| json!({}));
        config["connected"] = json!(connected);
        db.upsert_account(&gl_store::Account { provider: pid, name, config }).map_err(se)?;
        drop(db);
        self.inner.bump();
        Ok(())
    }

    fn link_methods(&self) -> Vec<LinkMethod> {
        self.inner.link_methods()
    }

    fn linked_accounts(&self) -> Vec<LinkedAccountInfo> {
        let Some(ctx) = self.inner.ctx() else { return Vec::new() };
        self.inner.linked_rows(&ctx).iter().map(linking::info).collect()
    }

    fn link_account(&self, provider: &str, fields: BTreeMap<String, String>) -> Result<LinkedAccountInfo> {
        let ctx = self.require_ctx()?;
        let info = self.inner.link_account(&ctx, provider, fields)?;
        Backend::sync(self);
        Ok(info)
    }

    fn legendary_status(&self) -> gl_ui::backend::HelperStatus {
        self.inner.legendary_status()
    }

    fn install_legendary(&self) -> Result<String> {
        let offline = self.inner.ctx().is_some_and(|c| c.offline());
        self.inner.install_legendary(offline)
    }

    fn link_account_browser(&self, provider: &str) -> Result<LinkedAccountInfo> {
        let ctx = self.require_ctx()?;
        let info = self.inner.link_account_browser(&ctx, provider)?;
        Backend::sync(self);
        Ok(info)
    }

    fn unlink_account(&self, provider: &str, id: &str) -> Result<()> {
        let ctx = self.require_ctx()?;
        self.inner.unlink_account(&ctx, provider, id)
    }

    fn open_url(&self, url: &str) -> Result<()> {
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(Error::Unsupported("only web addresses can be opened".into()));
        }
        (self.inner.opener())(url)
    }

    fn install_game(&self, id: &GameId, source: Option<&SourceId>) -> Result<String> {
        let ctx = self.require_ctx()?;
        self.inner.install_game(&ctx, id, source)
    }

    fn check_updates(&self) -> Result<String> {
        self.inner.check_updates().map(|(m, _)| m)
    }

    fn stage_update(&self) -> Result<String> {
        RealBackend::stage_update(self)
    }

    fn emu_config(&self) -> gl_providers::EmuConfig {
        self.inner.ctx().and_then(|c| emu::load_config(&c).ok()).unwrap_or_default()
    }

    fn emu_games(&self) -> Vec<gl_ui::backend::EmuGame> {
        let Some(ctx) = self.inner.ctx() else { return Vec::new() };
        let db = ctx.db.lock().unwrap();
        let titles: HashMap<GameId, String> = db
            .list_games(&gl_store::GameFilter { hidden: gl_store::HiddenFilter::Include, ..Default::default() })
            .unwrap_or_default()
            .into_iter()
            .map(|g| (g.id, g.title))
            .collect();
        let mut out: Vec<_> = db
            .all_sources()
            .unwrap_or_default()
            .into_iter()
            .filter(|s| s.provider.as_str() == gl_providers::EMU_ID && s.installed)
            .map(|s| gl_ui::backend::EmuGame {
                title: titles.get(&s.game_id).cloned().unwrap_or_default(),
                system: gl_providers::emulator::system_of(&s.external_id).to_string(),
                external_id: s.external_id,
                id: s.game_id,
            })
            .collect();
        out.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
        out
    }

    fn update_available(&self) -> Option<String> {
        self.inner.found_update.lock().unwrap().clone()
    }
}

#[cfg(test)]
mod tests;
