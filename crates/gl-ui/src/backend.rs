//! The UI talks to the rest of the system only through [`Backend`].
//!
//! Methods are blocking, mirroring the other gl crates. The demo UI calls them on the
//! UI thread because the demo is in-memory; a real backend should be wrapped so slow
//! calls (sync, DB unlock, launch) run on a background executor. Nothing here is GPUI
//! specific, so a backend can live in a different crate.

use std::collections::BTreeMap;

use gl_core::{Game, GameId, Profile, ProfileId, Result, Source, SourceId};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum SortKey {
    #[default]
    Title,
    LastPlayed,
    Playtime,
    Rating,
    Year,
}

impl SortKey {
    pub const ALL: [SortKey; 5] = [SortKey::Title, SortKey::LastPlayed, SortKey::Playtime, SortKey::Rating, SortKey::Year];

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Title => "Title",
            SortKey::LastPlayed => "Last played",
            SortKey::Playtime => "Playtime",
            SortKey::Rating => "Rating",
            SortKey::Year => "Year",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "last_played" => SortKey::LastPlayed,
            "playtime" => SortKey::Playtime,
            "rating" => SortKey::Rating,
            "year" => SortKey::Year,
            _ => SortKey::Title,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum InstalledFilter {
    #[default]
    Any,
    Installed,
    NotInstalled,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GameFilter {
    pub query: String,
    /// Empty means all providers.
    pub providers: Vec<String>,
    pub installed: InstalledFilter,
    pub tag: Option<String>,
    pub include_hidden: bool,
    pub sort: SortKey,
    pub descending: bool,
}

/// Lightweight row for lists, grids and the palette.
#[derive(Clone, Debug, PartialEq)]
pub struct GameRow {
    pub id: GameId,
    pub title: String,
    pub installed: bool,
    pub providers: Vec<String>,
    pub playtime_secs: u64,
    pub last_played: Option<i64>,
    pub tags: Vec<String>,
    pub genres: Vec<String>,
    pub hidden: bool,
    pub rating: Option<f32>,
    pub year: Option<i32>,
    /// Art hue (degrees) and saturation used to tint the UI for this game.
    pub hue: f32,
    pub sat: f32,
    /// Less common facts that smart-collection rules can test.
    pub extra: RowExtra,
}

/// Row facts beyond what lists and grids need. All optional so older data still loads.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowExtra {
    pub developers: Vec<String>,
    pub publishers: Vec<String>,
    /// Systems the game runs on ("Windows", "Switch", ...).
    pub platforms: Vec<String>,
    pub series: Option<String>,
    pub themes: Vec<String>,
    /// Gameplay features ("Co-op", "Controller support", ...).
    pub features: Vec<String>,
    /// One of `rules::AGE_RATINGS`.
    pub age_rating: Option<String>,
    /// Exact release date (unix seconds) when known; rules fall back to `GameRow::year`.
    pub release_ts: Option<i64>,
    /// When the game first appeared in this library (unix seconds).
    pub added_at: Option<i64>,
    /// Total size of the owned copies.
    pub size_bytes: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LaunchOptions {
    pub args: String,
    pub compat_layer: String,
    pub on_play: String,
}

/// Profile setting that holds the user's smart collections.
pub const SMART_SETTING: &str = "library.smart";

/// The tag that marks a favourite (stored as an ordinary user tag, so it survives re-syncs).
pub const FAVORITE_TAG: &str = "Favorite";

/// User edits layered over fetched metadata. `None` means "use the fetched value".
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GameEdit {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub developers: Option<Vec<String>>,
    pub publishers: Option<Vec<String>>,
    pub genres: Option<Vec<String>>,
    pub release_year: Option<i32>,
}

impl GameEdit {
    pub fn is_empty(&self) -> bool {
        *self == GameEdit::default()
    }

    /// Layer the edits over fetched metadata.
    pub fn apply(&self, g: &mut Game) {
        if let Some(t) = self.title.as_ref().filter(|t| !t.trim().is_empty()) {
            g.title = t.clone();
        }
        if let Some(s) = &self.summary {
            g.summary = Some(s.clone()).filter(|s| !s.trim().is_empty());
        }
        if let Some(v) = &self.developers {
            g.developers = v.clone();
        }
        if let Some(v) = &self.publishers {
            g.publishers = v.clone();
        }
        if let Some(v) = &self.genres {
            g.genres = v.clone();
        }
        if self.release_year.is_some() {
            g.release_year = self.release_year;
        }
    }
}

/// The text fields of the metadata editor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditForm {
    pub title: String,
    pub summary: String,
    pub developers: String,
    pub publishers: String,
    pub genres: String,
    pub year: String,
}

impl EditForm {
    /// Prefill from the game as shown.
    pub fn of(g: &Game) -> Self {
        Self {
            title: g.title.clone(),
            summary: g.summary.clone().unwrap_or_default(),
            developers: g.developers.join(", "),
            publishers: g.publishers.join(", "),
            genres: g.genres.join(", "),
            year: g.release_year.map(|y| y.to_string()).unwrap_or_default(),
        }
    }
}

impl GameEdit {
    /// Turn the editor's fields into an edit. A field that still matches what is shown keeps its
    /// previous setting (so saving does not freeze fetched values), and an empty field goes back
    /// to the fetched value.
    pub fn from_form(prev: &GameEdit, shown: &Game, f: &EditForm) -> GameEdit {
        fn text(prev: &Option<String>, shown: &str, new: &str) -> Option<String> {
            let new = new.trim();
            if new.is_empty() {
                None
            } else if new == shown.trim() {
                prev.clone()
            } else {
                Some(new.to_string())
            }
        }
        fn list(prev: &Option<Vec<String>>, shown: &[String], new: &str) -> Option<Vec<String>> {
            let new = split_list(new);
            if new.is_empty() {
                None
            } else if new == shown {
                prev.clone()
            } else {
                Some(new)
            }
        }
        let year = f.year.trim().parse::<i32>().ok().filter(|y| (1950..=2100).contains(y));
        GameEdit {
            title: text(&prev.title, &shown.title, &f.title),
            summary: text(&prev.summary, shown.summary.as_deref().unwrap_or(""), &f.summary),
            developers: list(&prev.developers, &shown.developers, &f.developers),
            publishers: list(&prev.publishers, &shown.publishers, &f.publishers),
            genres: list(&prev.genres, &shown.genres, &f.genres),
            release_year: match year {
                Some(y) if Some(y) == shown.release_year => prev.release_year,
                other => other,
            },
        }
    }
}

/// Split "a, b ; c" into trimmed, non-empty items.
pub fn split_list(s: &str) -> Vec<String> {
    s.split([',', ';']).map(str::trim).filter(|x| !x.is_empty()).map(str::to_string).collect()
}

/// One finished or running play session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    pub started_at: i64,
    pub secs: u64,
}

/// Per-game play statistics derived from recorded sessions.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayStats {
    pub sessions: usize,
    pub longest_secs: u64,
    pub average_secs: u64,
    pub last_7_days_secs: u64,
    pub last_30_days_secs: u64,
    /// Newest first, at most 5.
    pub recent: Vec<SessionInfo>,
}

impl PlayStats {
    /// `sessions` are (started_at, ended_at); an open session counts up to `now`.
    pub fn from_sessions(sessions: &[(i64, Option<i64>)], now: i64) -> PlayStats {
        let mut all: Vec<SessionInfo> = sessions
            .iter()
            .map(|(s, e)| SessionInfo { started_at: *s, secs: (e.unwrap_or(now).min(now) - s).max(0) as u64 })
            .collect();
        all.sort_by_key(|s| std::cmp::Reverse(s.started_at));
        let total: u64 = all.iter().map(|s| s.secs).sum();
        let within = |days: i64| all.iter().filter(|s| now - s.started_at < days * 86_400).map(|s| s.secs).sum();
        PlayStats {
            sessions: all.len(),
            longest_secs: all.iter().map(|s| s.secs).max().unwrap_or(0),
            average_secs: if all.is_empty() { 0 } else { total / all.len() as u64 },
            last_7_days_secs: within(7),
            last_30_days_secs: within(30),
            recent: all.into_iter().take(5).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionInfo {
    pub id: i64,
    pub name: String,
}

/// A fetched art option the user can pick for a cover or hero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtCandidate {
    pub url: String,
    pub label: String,
}

/// What to do with a game's cover or hero art.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArtChoice {
    /// A fetched candidate (downloaded and kept locally).
    Url(String),
    /// A local image file.
    File(std::path::PathBuf),
    /// Drop the override and go back to fetched or generated art.
    Reset,
}

/// Another library entry that is probably the same game as the one being viewed.
#[derive(Clone, Debug, PartialEq)]
pub struct DuplicateInfo {
    pub id: GameId,
    pub title: String,
    /// Store ids of the copies it holds (`steam`, `gog`, ...).
    pub providers: Vec<String>,
    /// Title similarity, 0..=1.
    pub score: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GameDetail {
    pub game: Game,
    pub sources: Vec<Source>,
    pub hue: f32,
    pub sat: f32,
    /// (main story, completionist) hours.
    pub how_long_to_beat: Option<(f32, f32)>,
    pub protondb: Option<String>,
    pub screenshots: u32,
    pub launch_options: LaunchOptions,
    pub chapter: Option<String>,
    /// Full release date text when the source gave one (otherwise the UI shows the year).
    pub release_date: Option<String>,
    pub notes: String,
    /// Collection ids this game belongs to.
    pub collections: Vec<i64>,
    pub play: PlayStats,
    /// Current user edits (already applied to `game`).
    pub edit: GameEdit,
    pub cover_custom: bool,
    pub hero_custom: bool,
    /// (unlocked, total) when the source reports achievements.
    pub achievements: Option<(u32, u32)>,
    /// Why details may be missing, e.g. "Offline mode is on".
    pub metadata_note: Option<String>,
    /// Other entries that look like the same game and have not been dismissed, best match first.
    pub duplicates: Vec<DuplicateInfo>,
}

impl GameDetail {
    pub fn playtime_secs(&self) -> u64 {
        self.sources.iter().map(|s| s.playtime_secs).sum()
    }

    pub fn last_played(&self) -> Option<i64> {
        self.sources.iter().filter_map(|s| s.last_played).max()
    }

    pub fn installed(&self) -> bool {
        self.sources.iter().any(|s| s.installed)
    }

    pub fn favorite(&self) -> bool {
        self.game.tags.iter().any(|t| t.eq_ignore_ascii_case(FAVORITE_TAG))
    }

    /// Full date when known, else the year, else a dash.
    pub fn release_label(&self) -> String {
        self.release_date.clone().or_else(|| self.game.release_year.map(|y| y.to_string())).unwrap_or_else(|| "\u{2014}".into())
    }
}

/// Comma-join or a fallback when empty.
pub fn list_or(v: &[String], fallback: &str) -> String {
    if v.is_empty() { fallback.to_string() } else { v.join(", ") }
}

#[derive(Clone, Debug, Default)]
pub struct ProfileStats {
    pub games: usize,
    pub installed: usize,
    pub hidden: usize,
    pub total_secs: u64,
    pub last_30_days_secs: u64,
    pub top: Vec<(GameId, String, u64)>,
    /// (provider, games, seconds)
    pub by_provider: Vec<(String, usize, u64)>,
    /// (genre, seconds)
    pub by_genre: Vec<(String, u64)>,
    /// Hours per week for the last 12 weeks, oldest first.
    pub weekly_hours: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct AccountInfo {
    pub provider: String,
    pub name: String,
    pub connected: bool,
    pub account: Option<String>,
    pub games: usize,
    pub note: String,
}

/// One input of an account-linking form.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkFieldInfo {
    pub key: String,
    pub label: String,
    /// Mask the input.
    pub secret: bool,
    pub help: String,
}

/// How a store's accounts are linked: the form fields and an optional page to open first.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkMethod {
    pub provider: String,
    pub fields: Vec<LinkFieldInfo>,
    pub instructions: String,
    pub auth_url: Option<String>,
    /// The store can sign in through the system browser (no key to paste).
    pub browser_sign_in: bool,
}

/// State of a helper program the app installs itself (Legendary for Epic).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HelperStatus {
    /// The app can install it on this system.
    pub supported: bool,
    pub installed: bool,
    pub version: Option<String>,
    /// Download in progress: bytes received and total when known.
    pub installing: Option<(u64, Option<u64>)>,
    /// Why the last install failed, in plain words.
    pub error: Option<String>,
}

/// A store account linked to the active profile.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkedAccountInfo {
    pub provider: String,
    /// Stable id within the provider; pass back to `unlink_account`.
    pub id: String,
    pub label: String,
    /// Unix seconds of the last successful owned-game sync.
    pub last_sync: Option<i64>,
    /// Owned games found by the last sync.
    pub games: usize,
    /// Why the last sync failed, in plain words.
    pub error: Option<String>,
}

/// A decoded image for the dithering pipeline (8-bit luma plus dominant hue).
#[derive(Clone, Debug)]
pub struct ArtImage {
    pub w: usize,
    pub h: usize,
    pub luma: Vec<u8>,
    /// (hue degrees, saturation) from `gl_art::dominant_hue`.
    pub hue: (f32, f32),
    /// Small RGB copy for the "original colours" art mode; absent for images cached before it
    /// existed (the tinted look never needs it).
    pub chroma: Option<gl_art::Chroma>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArtKind {
    Hero,
    Cover,
}

/// How much disk the local caches use (active profile), in bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CacheUsage {
    /// Decoded art images.
    pub art: u64,
    /// Processed (dithered) art grids.
    pub grids: u64,
    /// Cached store/metadata responses.
    pub metadata: u64,
    /// Downloaded images (covers, screenshots) kept in the blob store.
    pub blobs: u64,
    /// Folder holding the file caches, when there is one.
    pub location: Option<std::path::PathBuf>,
}

impl CacheUsage {
    pub fn total(&self) -> u64 {
        self.art + self.grids + self.metadata + self.blobs
    }
}

/// Which cache to clear. Everything cached is rebuilt on demand; user data is never touched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheKind {
    Art,
    Grids,
    Metadata,
    Blobs,
    All,
}

/// Auto-prune limits. A zero field means "no limit".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CachePolicy {
    pub max_bytes: u64,
    pub max_age_days: u32,
}

pub trait Backend: Send + Sync {
    /// Disk used by each local cache for the active profile.
    fn cache_usage(&self) -> CacheUsage {
        CacheUsage::default()
    }
    /// Delete one cache (or all). Returns the number of bytes freed.
    fn cache_clear(&self, _kind: CacheKind) -> Result<u64> {
        Ok(0)
    }
    /// Enforce size and age limits, oldest first. Returns the number of bytes freed.
    fn cache_prune(&self, _policy: CachePolicy) -> u64 {
        0
    }

    /// Increments whenever library data changes in the background (sync finished, playtime
    /// updated, metadata arrived, ...). The UI polls this cheaply and refreshes when it moves.
    fn change_counter(&self) -> u64 {
        0
    }
    /// Increments whenever art finishes loading in the background. Polling this is cheaper
    /// than `change_counter` because it does not imply the library changed.
    fn art_counter(&self) -> u64 {
        0
    }
    /// Directory (per profile) where the UI may persist processed art such as dithered grids.
    fn art_cache_dir(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// Real art for a game if any is cached locally (never blocks on the network).
    /// `None` means the UI should use the generated landscape.
    fn art_image(&self, _id: &GameId, _kind: ArtKind) -> Option<std::sync::Arc<ArtImage>> {
        None
    }
    /// Start a library sync in the background. Returns immediately.
    fn sync(&self) {}
    /// Human-readable sync state for the UI, e.g. "Syncing Steam..." or `None` when idle.
    fn sync_status(&self) -> Option<String> {
        None
    }
    // Library
    fn list_games(&self, filter: &GameFilter) -> Vec<GameRow>;
    fn game_detail(&self, id: &GameId) -> Option<GameDetail>;
    fn recent(&self, limit: usize) -> Vec<GameRow>;
    fn all_tags(&self) -> Vec<String>;
    /// (provider id, display name)
    fn providers(&self) -> Vec<(String, String)>;
    fn set_hidden(&self, id: &GameId, hidden: bool) -> Result<()>;
    fn set_launch_options(&self, id: &GameId, opts: LaunchOptions) -> Result<()>;

    // Per-game user data. Defaults are no-ops so small backends keep compiling.
    /// Replace the user's tags for a game (the favourite flag is the [`FAVORITE_TAG`] tag).
    fn set_tags(&self, _id: &GameId, _tags: Vec<String>) -> Result<()> {
        Err(gl_core::Error::Unsupported("tags".into()))
    }
    fn set_notes(&self, _id: &GameId, _notes: &str) -> Result<()> {
        Err(gl_core::Error::Unsupported("notes".into()))
    }
    fn collections(&self) -> Vec<CollectionInfo> {
        Vec::new()
    }
    fn create_collection(&self, _name: &str) -> Result<i64> {
        Err(gl_core::Error::Unsupported("collections".into()))
    }
    fn set_in_collection(&self, _id: &GameId, _collection: i64, _member: bool) -> Result<()> {
        Err(gl_core::Error::Unsupported("collections".into()))
    }
    fn rename_collection(&self, _id: i64, _name: &str) -> Result<()> {
        Err(gl_core::Error::Unsupported("collections".into()))
    }
    fn delete_collection(&self, _id: i64) -> Result<()> {
        Err(gl_core::Error::Unsupported("collections".into()))
    }
    /// Collection ids per game, for every game that is in at least one collection.
    fn collection_memberships(&self) -> BTreeMap<GameId, Vec<i64>> {
        BTreeMap::new()
    }
    /// The user's smart collections (built-ins are added by the UI). Stored as the
    /// `library.smart` profile setting.
    fn smart_collections(&self) -> Vec<crate::rules::SmartCollection> {
        self.setting_get(SMART_SETTING).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
    }
    fn set_smart_collections(&self, list: &[crate::rules::SmartCollection]) -> Result<()> {
        self.setting_set(SMART_SETTING, serde_json::to_value(list).unwrap_or(Value::Null))
    }
    /// Save (or clear, when empty) the user's metadata edits.
    fn set_game_edit(&self, _id: &GameId, _edit: GameEdit) -> Result<()> {
        Err(gl_core::Error::Unsupported("metadata editing".into()))
    }
    /// Fetch missing details (description, genres, developer, release date) now. Blocking.
    /// Returns a short human message.
    fn refresh_metadata(&self, _id: &GameId) -> Result<String> {
        Ok("Metadata refresh is not available in this build.".into())
    }
    /// Art options that could be used for `kind`. May hit the network; call off the UI thread.
    fn art_candidates(&self, _id: &GameId, _kind: ArtKind) -> Vec<ArtCandidate> {
        Vec::new()
    }
    /// A decoded preview of one art option, cached on disk. May hit the network; call off the UI thread.
    fn art_preview(&self, _url: &str, _kind: ArtKind) -> Option<std::sync::Arc<ArtImage>> {
        None
    }
    /// The fetched option the user picked for `kind`, if the current art came from one.
    fn art_choice_url(&self, _id: &GameId, _kind: ArtKind) -> Option<String> {
        None
    }
    /// Set, replace or clear the cover or hero art independently. Overrides survive re-syncs.
    fn set_art(&self, _id: &GameId, _kind: ArtKind, _choice: ArtChoice) -> Result<()> {
        Err(gl_core::Error::Unsupported("custom art".into()))
    }

    // Duplicates. Merges and splits are remembered, so later syncs keep them, and each undoes the other.
    /// Fold `from` into `into`: its copies, playtime, tags and collections move over and the entry
    /// goes away. Returns how many copies moved.
    fn merge_games(&self, _from: &GameId, _into: &GameId) -> Result<usize> {
        Err(gl_core::Error::Unsupported("merging games".into()))
    }
    /// Detach one copy of `game` into an entry of its own. Returns the new entry's id.
    fn split_source(&self, _game: &GameId, _source: &SourceId) -> Result<GameId> {
        Err(gl_core::Error::Unsupported("splitting games".into()))
    }
    /// Stop suggesting that `a` and `b` are the same game.
    fn dismiss_duplicate(&self, _a: &GameId, _b: &GameId) -> Result<()> {
        Err(gl_core::Error::Unsupported("merging games".into()))
    }

    // Launching
    fn launch(&self, id: &GameId, source: Option<&SourceId>) -> Result<()>;
    fn stop(&self, id: &GameId) -> Result<()>;
    fn running(&self) -> Option<GameId>;

    // Settings (JSON values keyed by schema key, per profile)
    fn setting_get(&self, key: &str) -> Option<Value>;
    fn setting_set(&self, key: &str, value: Value) -> Result<()>;
    fn settings_all(&self) -> BTreeMap<String, Value>;

    // Profiles
    fn list_profiles(&self) -> Vec<Profile>;
    fn active_profile(&self) -> Option<Profile>;
    /// Unlock and activate a profile. `pin` is required when `has_pin`.
    fn unlock_profile(&self, id: &ProfileId, pin: Option<&str>) -> Result<()>;
    fn lock_profile(&self);
    fn create_profile(&self, name: &str, hue: f32) -> Result<Profile>;
    /// Create a profile with an optional PIN. A PIN encrypts the profile and also yields a
    /// one-time recovery key (shown once by the first-run wizard). The default ignores the PIN
    /// support question and delegates to [`create_profile`](Self::create_profile).
    fn create_profile_full(&self, name: &str, hue: f32, pin: Option<&str>) -> Result<(Profile, Option<String>)> {
        let _ = pin;
        self.create_profile(name, hue).map(|p| (p, None))
    }
    fn delete_profile(&self, id: &ProfileId) -> Result<()>;
    /// Rename a profile and/or change its hue. Returns the updated profile.
    fn update_profile(&self, id: &ProfileId, name: &str, hue: f32) -> Result<Profile>;
    /// Set or change a profile's PIN (`current` required when it has one). Returns a fresh
    /// recovery key where the backend supports one.
    fn set_profile_pin(&self, id: &ProfileId, current: Option<&str>, new_pin: &str) -> Result<Option<String>>;
    /// Remove a profile's PIN; `current` must be the existing PIN.
    fn remove_profile_pin(&self, id: &ProfileId, current: &str) -> Result<()>;
    fn stats(&self) -> ProfileStats;

    // Stores and maintenance
    fn accounts(&self) -> Vec<AccountInfo>;
    fn set_account_connected(&self, provider: &str, connected: bool) -> Result<()>;
    // Linked store accounts (per active profile; several per store are allowed)
    /// Stores that can link accounts, with their forms. Empty when unsupported.
    fn link_methods(&self) -> Vec<LinkMethod> {
        Vec::new()
    }
    fn linked_accounts(&self) -> Vec<LinkedAccountInfo> {
        Vec::new()
    }
    /// Validate the fields against the store, save the account and start a sync. Blocking (network).
    fn link_account(&self, _provider: &str, _fields: BTreeMap<String, String>) -> Result<LinkedAccountInfo> {
        Err(gl_core::Error::Unsupported("account linking is not available in this build".into()))
    }
    /// Sign in through the system browser and link the account. Blocks until done; run in the background.
    fn link_account_browser(&self, _provider: &str) -> Result<LinkedAccountInfo> {
        Err(gl_core::Error::Unsupported("browser sign-in is not available in this build".into()))
    }
    fn unlink_account(&self, _provider: &str, _id: &str) -> Result<()> {
        Err(gl_core::Error::Unsupported("account linking is not available in this build".into()))
    }
    /// Whether the Legendary helper (Epic) is installed, installing or failed.
    fn legendary_status(&self) -> HelperStatus {
        HelperStatus::default()
    }
    /// Download and install Legendary. Blocks; run in the background and poll `legendary_status`.
    fn install_legendary(&self) -> Result<String> {
        Err(gl_core::Error::Unsupported("installing Legendary is not available in this build".into()))
    }
    /// Open a web page (account sign-in) in the system browser.
    fn open_url(&self, _url: &str) -> Result<()> {
        Err(gl_core::Error::Unsupported("cannot open a browser here".into()))
    }
    /// Open the store client's install prompt for an owned, uninstalled game. Returns a short message.
    fn install_game(&self, _id: &GameId, _source: Option<&SourceId>) -> Result<String> {
        Err(gl_core::Error::Unsupported("Installing is not available; use the store client".into()))
    }

    fn check_updates(&self) -> Result<String>;
    /// Download and stage the update found by the last check. Blocking; call off the UI thread.
    fn stage_update(&self) -> Result<String> {
        Ok("Updates are not available in this build.".into())
    }
    /// Version of the update the last `check_updates` found, if any.
    fn update_available(&self) -> Option<String> {
        None
    }

    // Emulators (see docs/EMULATORS.md). The config is one JSON setting, so the defaults work for any
    // backend that stores settings.
    fn emu_config(&self) -> gl_providers::EmuConfig {
        gl_providers::EmuConfig::from_settings(&|k| self.setting_get(k)).unwrap_or_default()
    }
    /// Save the emulator config. Callers follow up with [`sync`](Self::sync) to rescan.
    fn emu_set_config(&self, cfg: &gl_providers::EmuConfig) -> Result<()> {
        self.setting_set(gl_providers::emulator::CONFIG_KEY, cfg.to_value())
    }
    /// Emulators found on this computer. Probes the file system; call off the UI thread.
    fn emu_detect(&self) -> Vec<gl_providers::emulator::detect::Detected> {
        gl_providers::emulator::detect::detect_installed()
    }
    /// Library games that come from emulator ROMs.
    fn emu_games(&self) -> Vec<EmuGame> {
        Vec::new()
    }
}

/// A ROM game in the library, for the Emulators settings page.
#[derive(Clone, Debug, PartialEq)]
pub struct EmuGame {
    pub id: GameId,
    pub title: String,
    /// `system:relative/path`, the key for per-game overrides.
    pub external_id: String,
    pub system: String,
}

/// Format seconds as "38.2 h" / "42 min" / "-".
pub fn fmt_hours(secs: u64) -> String {
    if secs == 0 {
        "\u{2014}".to_string()
    } else if secs < 3600 {
        format!("{} min", (secs / 60).max(1))
    } else {
        format!("{:.1} h", secs as f64 / 3600.0)
    }
}

/// Human relative time for a unix timestamp.
pub fn fmt_ago(ts: Option<i64>, now: i64) -> String {
    let Some(ts) = ts else { return "Never".into() };
    let d = (now - ts).max(0);
    match d {
        0..=119 => "Just now".into(),
        120..=3599 => format!("{} min ago", d / 60),
        3600..=86_399 => format!("{} h ago", d / 3600),
        86_400..=172_799 => "Yesterday".into(),
        172_800..=1_209_599 => format!("{} days ago", d / 86_400),
        1_209_600..=5_183_999 => format!("{} weeks ago", d / 604_800),
        _ => format!("{} months ago", d / 2_592_000),
    }
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_stats_summarize_sessions() {
        let now = 1_000_000;
        let s = PlayStats::from_sessions(&[(now - 900_000, Some(now - 899_000)), (now - 3600, Some(now - 1800)), (now - 600, None)], now);
        assert_eq!(s.sessions, 3);
        assert_eq!(s.longest_secs, 1800);
        assert_eq!(s.average_secs, (1000 + 1800 + 600) / 3);
        assert_eq!(s.last_7_days_secs, 1800 + 600);
        assert_eq!(s.recent[0].started_at, now - 600);
        assert_eq!(PlayStats::from_sessions(&[], now), PlayStats::default());
    }

    #[test]
    fn edits_layer_over_fetched_metadata() {
        let mut g = Game { title: "Old".into(), developers: vec!["A".into()], ..Default::default() };
        let e = GameEdit { title: Some("New".into()), summary: Some("  ".into()), genres: Some(split_list("RPG, Indie ;")), ..Default::default() };
        e.apply(&mut g);
        assert_eq!(g.title, "New");
        assert_eq!(g.summary, None);
        assert_eq!(g.genres, vec!["RPG", "Indie"]);
        assert_eq!(g.developers, vec!["A"]);
        assert!(GameEdit::default().is_empty());
    }

    #[test]
    fn saving_the_editor_only_overrides_what_changed() {
        let shown = Game { title: "Fetched".into(), developers: vec!["A".into()], genres: vec!["RPG".into()], release_year: Some(2020), ..Default::default() };
        let prev = GameEdit::default();
        // Untouched form: nothing becomes an override.
        assert!(GameEdit::from_form(&prev, &shown, &EditForm::of(&shown)).is_empty());
        // Changed fields become overrides; a previous override stays while its text is unchanged.
        let mut f = EditForm::of(&shown);
        f.title = "Mine".into();
        f.genres = "RPG, Indie".into();
        let e = GameEdit::from_form(&prev, &shown, &f);
        assert_eq!(e.title.as_deref(), Some("Mine"));
        assert_eq!(e.genres, Some(vec!["RPG".to_string(), "Indie".to_string()]));
        assert_eq!(e.developers, None);
        let mut shown2 = shown.clone();
        e.apply(&mut shown2);
        let again = GameEdit::from_form(&e, &shown2, &EditForm::of(&shown2));
        assert_eq!(again, e);
        // Emptying a field reverts it; a bad year is ignored.
        f = EditForm::of(&shown2);
        f.title.clear();
        f.year = "soon".into();
        let e2 = GameEdit::from_form(&e, &shown2, &f);
        assert_eq!(e2.title, None);
        assert_eq!(e2.release_year, None);
    }

    #[test]
    fn release_label_falls_back() {
        let mut d = GameDetail::default();
        assert_eq!(d.release_label(), "\u{2014}");
        d.game.release_year = Some(2020);
        assert_eq!(d.release_label(), "2020");
        d.release_date = Some("Nov 8, 2020".into());
        assert_eq!(d.release_label(), "Nov 8, 2020");
    }
}
