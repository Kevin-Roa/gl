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
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LaunchOptions {
    pub args: String,
    pub compat_layer: String,
    pub on_play: String,
}

#[derive(Clone, Debug, PartialEq)]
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArtKind {
    Hero,
    Cover,
}

pub trait Backend: Send + Sync {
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
    fn unlink_account(&self, _provider: &str, _id: &str) -> Result<()> {
        Err(gl_core::Error::Unsupported("account linking is not available in this build".into()))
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
