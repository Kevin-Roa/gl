//! Blocking metadata client: IGDB + SteamGridDB, through our proxy or with user-supplied keys.

mod cache;
mod direct;
mod http;
pub mod igdb;
mod proxy;

use gl_core::{Game, Result};
use serde::{Deserialize, Serialize};

pub use cache::{Cache, CacheEntry, CachedSource, MemoryCache, Ttls};
pub use direct::DirectSource;
pub use http::{Http, HttpRequest, HttpResponse, UreqHttp};
pub use proxy::ProxySource;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformId {
    pub provider: String,
    pub id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookupQuery {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub platform_ids: Vec<PlatformId>,
}

impl LookupQuery {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GameMetadata {
    pub igdb_id: u64,
    pub name: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub developers: Vec<String>,
    #[serde(default)]
    pub publishers: Vec<String>,
    #[serde(default)]
    pub release_year: Option<i32>,
    /// 0..=100
    #[serde(default)]
    pub rating: Option<f32>,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub hero_url: Option<String>,
    #[serde(default)]
    pub screenshots: Vec<String>,
    /// Series / franchise name.
    #[serde(default)]
    pub series: Option<String>,
    #[serde(default)]
    pub themes: Vec<String>,
    /// Game modes ("Single player", "Co-operative", ...).
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    /// ESRB or PEGI label as the service reports it ("ESRB T", "PEGI 16").
    #[serde(default)]
    pub age_rating: Option<String>,
    /// Exact first release date, unix seconds.
    #[serde(default)]
    pub release_ts: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtOptions {
    #[serde(default)]
    pub heroes: Vec<String>,
    #[serde(default)]
    pub logos: Vec<String>,
    #[serde(default)]
    pub grids: Vec<String>,
    #[serde(default)]
    pub screenshots: Vec<String>,
}

pub trait MetadataSource: Send + Sync {
    /// One result per query, same order. `None` means no confident match.
    fn lookup(&self, queries: &[LookupQuery]) -> Result<Vec<Option<GameMetadata>>>;
    fn art(&self, igdb_id: u64) -> Result<ArtOptions>;
    fn fetch_image(&self, url: &str) -> Result<Vec<u8>>;
}

pub enum MetadataClient {
    Proxy(ProxySource),
    Direct(DirectSource),
}

impl MetadataClient {
    pub fn proxy(base_url: impl Into<String>) -> Self {
        Self::Proxy(ProxySource::new(base_url, UreqHttp::shared()))
    }

    pub fn direct(
        twitch_client_id: impl Into<String>,
        twitch_secret: impl Into<String>,
        sgdb_key: impl Into<String>,
    ) -> Self {
        Self::Direct(DirectSource::new(
            twitch_client_id,
            twitch_secret,
            sgdb_key,
            UreqHttp::shared(),
        ))
    }

    fn inner(&self) -> &dyn MetadataSource {
        match self {
            Self::Proxy(p) => p,
            Self::Direct(d) => d,
        }
    }
}

impl MetadataSource for MetadataClient {
    fn lookup(&self, queries: &[LookupQuery]) -> Result<Vec<Option<GameMetadata>>> {
        self.inner().lookup(queries)
    }
    fn art(&self, igdb_id: u64) -> Result<ArtOptions> {
        self.inner().art(igdb_id)
    }
    fn fetch_image(&self, url: &str) -> Result<Vec<u8>> {
        self.inner().fetch_image(url)
    }
}

/// Fill only the fields that are still empty; never touches title, tags, hidden or custom art.
pub fn apply_metadata(game: &mut Game, meta: &GameMetadata) {
    if game.igdb_id.is_none() {
        game.igdb_id = Some(meta.igdb_id);
    }
    if game.summary.as_deref().is_none_or(str::is_empty) {
        game.summary = meta.summary.clone().filter(|s| !s.is_empty());
    }
    if game.genres.is_empty() {
        game.genres = meta.genres.clone();
    }
    if game.developers.is_empty() {
        game.developers = meta.developers.clone();
    }
    if game.publishers.is_empty() {
        game.publishers = meta.publishers.clone();
    }
    if game.release_year.is_none() {
        game.release_year = meta.release_year;
    }
    if game.rating.is_none() {
        game.rating = meta.rating;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_fills_only_empty() {
        let mut g = Game {
            title: "Hades".into(),
            summary: Some("mine".into()),
            developers: vec!["Me".into()],
            ..Default::default()
        };
        let m = GameMetadata {
            igdb_id: 7,
            name: "Hades".into(),
            summary: Some("theirs".into()),
            genres: vec!["Roguelike".into()],
            developers: vec!["Supergiant".into()],
            release_year: Some(2020),
            rating: Some(93.0),
            ..Default::default()
        };
        apply_metadata(&mut g, &m);
        assert_eq!(g.summary.as_deref(), Some("mine"));
        assert_eq!(g.developers, vec!["Me"]);
        assert_eq!(g.genres, vec!["Roguelike"]);
        assert_eq!(g.igdb_id, Some(7));
        assert_eq!(g.release_year, Some(2020));
        assert_eq!(g.title, "Hades");
    }

    #[test]
    fn query_json_omits_empty() {
        let j = serde_json::to_string(&LookupQuery::new("Hades")).unwrap();
        assert_eq!(j, r#"{"title":"Hades"}"#);
    }
}
