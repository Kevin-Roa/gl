use gl_core::{Game, ProviderId, Source, SourceId};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HiddenFilter {
    /// Only visible games (default).
    #[default]
    Exclude,
    Include,
    Only,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GameSort {
    #[default]
    Title,
    /// Most recent `last_played` across sources; never-played games last.
    LastPlayed,
    /// Sum of source playtime.
    Playtime,
    ReleaseYear,
    Rating,
}

#[derive(Clone, Debug, Default)]
pub struct GameFilter {
    /// Case-insensitive substring of the (normalized or overridden) title.
    pub text: Option<String>,
    /// Games with at least one source from this provider.
    pub provider: Option<ProviderId>,
    /// `Some(true)`: has an installed source. `Some(false)`: has none.
    pub installed: Option<bool>,
    pub tag: Option<String>,
    pub collection: Option<i64>,
    pub hidden: HiddenFilter,
    /// Only games that have been played at least once.
    pub only_played: bool,
    pub sort: GameSort,
    /// Reverses the natural direction (A-Z, most recent, most played, newest, best).
    pub reverse: bool,
    pub limit: Option<usize>,
    pub offset: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GameWithSources {
    pub game: Game,
    pub sources: Vec<Source>,
}

/// User edits layered over fetched metadata; a re-sync never touches these.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GameOverride {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub custom_art: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collection {
    pub id: i64,
    pub name: String,
    pub game_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub provider: ProviderId,
    pub name: String,
    /// Non-secret configuration; secrets belong in the keychain.
    pub config: serde_json::Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeKind {
    /// The two sources are the same game.
    Merge,
    /// The two sources must never be merged automatically.
    Split,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeOverride {
    pub a: SourceId,
    pub b: SourceId,
    pub kind: MergeKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WeekStat {
    /// Unix seconds of the start of a 7-day bucket (`started_at / 604800 * 604800`).
    pub week_start: i64,
    pub secs: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub total_playtime_secs: u64,
    pub by_provider: Vec<(ProviderId, u64)>,
    /// Finished play sessions, ascending by week.
    pub by_week: Vec<WeekStat>,
}
