//! Domain types and traits shared by all gl crates. No I/O lives here.

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("auth required: {0}")]
    Auth(String),
    #[error("io: {0}")]
    Io(String),
    #[error("{0}")]
    Other(String),
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}

macro_rules! id {
    ($name:ident) => {
        #[derive(
            Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default,
        )]
        pub struct $name(pub String);
        impl $name {
            pub fn new(s: impl Into<String>) -> Self {
                Self(s.into())
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}
id!(GameId);
id!(SourceId);
id!(ProfileId);
// Stable provider key, e.g. "steam", "epic", "manual", "emu".
id!(ProviderId);

impl ProviderId {
    pub const STEAM: &'static str = "steam";
    pub const EPIC: &'static str = "epic";
    pub const MANUAL: &'static str = "manual";
}

/// A canonical game (possibly owned via several [`Source`]s).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Game {
    pub id: GameId,
    pub title: String,
    pub summary: Option<String>,
    pub genres: Vec<String>,
    pub developers: Vec<String>,
    pub publishers: Vec<String>,
    pub release_year: Option<i32>,
    /// 0..=100
    pub rating: Option<f32>,
    pub igdb_id: Option<u64>,
    pub hidden: bool,
    pub tags: Vec<String>,
    /// Art override: local path to a user-supplied image. `None` means fetched or generated.
    pub custom_art: Option<PathBuf>,
}

/// How to start a game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum LaunchSpec {
    /// Open a URI handled by a store client (e.g. `steam://rungameid/220`).
    Uri(String),
    Exe {
        path: PathBuf,
        args: Vec<String>,
        cwd: Option<PathBuf>,
        env: BTreeMap<String, String>,
    },
    /// Delegate to a provider (e.g. legendary): provider decides, given the external id.
    Provider,
}

/// One owned/installed copy of a game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub id: SourceId,
    pub game_id: GameId,
    pub provider: ProviderId,
    /// Provider account this copy belongs to (None for local-only sources).
    pub account: Option<String>,
    pub external_id: String,
    pub install_path: Option<PathBuf>,
    pub installed: bool,
    pub launch: LaunchSpec,
    /// Playtime reported by the provider or tracked locally, in seconds.
    pub playtime_secs: u64,
    /// Unix seconds.
    pub last_played: Option<i64>,
    pub size_bytes: Option<u64>,
    /// Remote art URL if the provider supplied one.
    pub art_url: Option<String>,
}

/// What a provider returns before merging into the library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DiscoveredGame {
    pub external_id: String,
    pub title: String,
    pub install_path: Option<PathBuf>,
    pub installed: bool,
    pub launch: LaunchSpec,
    pub playtime_secs: Option<u64>,
    pub last_played: Option<i64>,
    pub size_bytes: Option<u64>,
    pub art_url: Option<String>,
    /// Cross-reference ids useful for merging, e.g. ("steam", "220").
    pub xrefs: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaySession {
    pub game_id: GameId,
    pub source_id: SourceId,
    pub started_at: i64,
    pub ended_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    /// Avatar tint, degrees.
    pub hue: f32,
    pub has_pin: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Capability {
    ListOwned,
    ScanInstalled,
    Playtime,
    RunningDetection,
    Launch,
}

/// Where a provider is allowed to look. Settings supply these.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ScanOptions {
    pub extra_dirs: Vec<PathBuf>,
    pub max_depth: Option<usize>,
}

/// Credentials/config a provider reads from the profile settings (secrets come from the keychain).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub account: Option<String>,
    pub api_key: Option<String>,
    pub options: BTreeMap<String, String>,
}

/// A store/emulator integration. Blocking API; callers run it off the UI thread.
pub trait Provider: Send + Sync {
    fn id(&self) -> ProviderId;
    fn name(&self) -> &'static str;
    fn capabilities(&self) -> Vec<Capability>;
    /// Games installed locally (always works offline). Highest-trust data.
    fn scan_installed(&self, opts: &ScanOptions) -> Result<Vec<DiscoveredGame>>;
    /// Owned games via the provider's account API. May return `Error::Auth`/`Unsupported`.
    fn list_owned(&self, _cfg: &ProviderConfig) -> Result<Vec<DiscoveredGame>> {
        Err(Error::Unsupported("list_owned".into()))
    }
    /// Whether the given external id is running right now.
    fn is_running(&self, _external_id: &str) -> Result<bool> {
        Err(Error::Unsupported("is_running".into()))
    }
}

/// Stable 64-bit FNV-1a hash used to derive generated-art parameters from ids.
pub fn stable_hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Normalize a title for matching: lowercase alphanumerics, roman numerals untouched,
/// trademark symbols and edition noise removed.
pub fn normalize_title(title: &str) -> String {
    let lower = title.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    for c in lower.chars() {
        if c.is_alphanumeric() {
            out.push(c);
        } else if (c.is_whitespace() || c == '-' || c == ':')
            && !out.ends_with(' ')
            && !out.is_empty()
        {
            out.push(' ');
        }
    }
    for noise in [
        " game of the year edition",
        " goty edition",
        " definitive edition",
        " deluxe edition",
        " complete edition",
        " enhanced edition",
    ] {
        if let Some(stripped) = out.strip_suffix(noise) {
            out = stripped.to_string();
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_stable() {
        assert_eq!(stable_hash("hollow"), stable_hash("hollow"));
        assert_ne!(stable_hash("a"), stable_hash("b"));
    }

    #[test]
    fn normalizes_titles() {
        assert_eq!(
            normalize_title("The Witcher 3: Wild Hunt - Definitive Edition"),
            "the witcher 3 wild hunt"
        );
        assert_eq!(normalize_title("  Half-Life™ 2 "), "half life 2");
    }
}
