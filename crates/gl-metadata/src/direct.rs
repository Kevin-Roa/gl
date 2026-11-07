//! Direct mode: talks to Twitch/IGDB and SteamGridDB with user-supplied keys.

use crate::http::{Http, HttpRequest, encode};
use crate::{ArtOptions, GameMetadata, LookupQuery, MetadataSource, igdb};
use gl_core::{Error, Result};
use serde_json::Value;
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const IGDB_URL: &str = "https://api.igdb.com/v4";
const SGDB_URL: &str = "https://www.steamgriddb.com/api/v2";
const TOKEN_URL: &str = "https://id.twitch.tv/oauth2/token";
/// IGDB allows 4 requests per second.
const MIN_INTERVAL: Duration = Duration::from_millis(260);
const TOKEN_MARGIN: Duration = Duration::from_secs(300);
const ART_LIMIT: usize = 12;

struct Token {
    value: String,
    expires: Instant,
}

pub struct DirectSource {
    client_id: String,
    secret: String,
    sgdb_key: String,
    http: Arc<dyn Http>,
    token: Mutex<Option<Token>>,
    next_slot: Mutex<Instant>,
    min_interval: Duration,
}

impl DirectSource {
    pub fn new(
        client_id: impl Into<String>,
        secret: impl Into<String>,
        sgdb_key: impl Into<String>,
        http: Arc<dyn Http>,
    ) -> Self {
        Self {
            client_id: client_id.into(),
            secret: secret.into(),
            sgdb_key: sgdb_key.into(),
            http,
            token: Mutex::new(None),
            next_slot: Mutex::new(Instant::now()),
            min_interval: MIN_INTERVAL,
        }
    }

    fn throttle(&self) {
        let wait = {
            let mut next = self.next_slot.lock().unwrap();
            let now = Instant::now();
            let at = (*next).max(now);
            *next = at + self.min_interval;
            at - now
        };
        if !wait.is_zero() {
            thread::sleep(wait);
        }
    }

    fn token(&self, force_refresh: bool) -> Result<String> {
        let mut guard = self.token.lock().unwrap();
        if !force_refresh && let Some(t) = guard.as_ref().filter(|t| t.expires > Instant::now()) {
            return Ok(t.value.clone());
        }
        let url = format!(
            "{TOKEN_URL}?client_id={}&client_secret={}&grant_type=client_credentials",
            encode(&self.client_id),
            encode(&self.secret)
        );
        let resp = self.http.send(&HttpRequest::post(url, Vec::new()))?;
        let body = match resp.status {
            400 | 401 | 403 => {
                return Err(Error::Auth("twitch rejected the client id/secret".into()));
            }
            _ => resp.check("twitch token")?.json()?,
        };
        let value = body["access_token"]
            .as_str()
            .ok_or_else(|| Error::Other("twitch: no access_token".into()))?
            .to_string();
        let life = Duration::from_secs(body["expires_in"].as_u64().unwrap_or(3600));
        *guard = Some(Token {
            value: value.clone(),
            expires: Instant::now() + life.saturating_sub(TOKEN_MARGIN),
        });
        Ok(value)
    }

    fn igdb_post(&self, endpoint: &str, body: &str) -> Result<Value> {
        for attempt in 0..2 {
            let token = self.token(attempt == 1)?;
            self.throttle();
            let req = HttpRequest::post(format!("{IGDB_URL}/{endpoint}"), body.as_bytes())
                .header("Client-ID", &self.client_id)
                .header("Authorization", format!("Bearer {token}"))
                .header("Accept", "application/json");
            let resp = self.http.send(&req)?;
            if resp.status == 401 && attempt == 0 {
                continue;
            }
            return resp.check("igdb")?.json();
        }
        Err(Error::Auth("igdb rejected the token".into()))
    }

    fn sgdb_get(&self, path: &str) -> Result<Value> {
        let req = HttpRequest::get(format!("{SGDB_URL}/{path}"))
            .header("Authorization", format!("Bearer {}", self.sgdb_key));
        self.http.send(&req)?.check("steamgriddb")?.json()
    }

    fn sgdb_game_id(&self, steam_uid: Option<&str>, name: &str) -> Result<Option<u64>> {
        if let Some(uid) = steam_uid {
            match self.sgdb_get(&format!("games/steam/{uid}")) {
                Ok(v) => {
                    if let Some(id) = v["data"]["id"].as_u64() {
                        return Ok(Some(id));
                    }
                }
                Err(Error::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        match self.sgdb_get(&format!("search/autocomplete/{}", encode(name))) {
            Ok(v) => Ok(v["data"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(|g| g["id"].as_u64())),
            Err(Error::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn sgdb_urls(&self, kind: &str, game: u64) -> Result<Vec<String>> {
        match self.sgdb_get(&format!("{kind}/game/{game}")) {
            Ok(v) => Ok(v["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x["url"].as_str())
                .take(ART_LIMIT)
                .map(String::from)
                .collect()),
            Err(Error::NotFound(_)) => Ok(vec![]),
            Err(e) => Err(e),
        }
    }
}

impl MetadataSource for DirectSource {
    fn lookup(&self, queries: &[LookupQuery]) -> Result<Vec<Option<GameMetadata>>> {
        igdb::run_lookup(queries, &mut |qs| {
            let v = self.igdb_post("multiquery", &igdb::build_multiquery(qs))?;
            igdb::parse_multiquery(&v, qs.len())
        })
    }

    fn art(&self, igdb_id: u64) -> Result<ArtOptions> {
        let v = self.igdb_post("games", &igdb::id_query(igdb_id))?;
        let Some(game) = v.as_array().and_then(|a| a.first()) else {
            return Err(Error::NotFound(format!("igdb game {igdb_id}")));
        };
        let screenshots = game["screenshots"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["image_id"].as_str())
            .take(ART_LIMIT)
            .map(|id| igdb::image_url("screenshot_big", id))
            .collect();
        let steam_uid = game["external_games"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|e| e["external_game_source"].as_u64() == Some(u64::from(igdb::STEAM_SOURCE)))
            .and_then(|e| e["uid"].as_str());
        let mut art = ArtOptions {
            screenshots,
            ..Default::default()
        };
        if self.sgdb_key.is_empty() {
            return Ok(art);
        }
        if let Some(gid) =
            self.sgdb_game_id(steam_uid, game["name"].as_str().unwrap_or_default())?
        {
            art.heroes = self.sgdb_urls("heroes", gid)?;
            art.logos = self.sgdb_urls("logos", gid)?;
            art.grids = self.sgdb_urls("grids", gid)?;
        }
        Ok(art)
    }

    fn fetch_image(&self, url: &str) -> Result<Vec<u8>> {
        if !url.starts_with("https://") {
            return Err(Error::Unsupported("only https image urls".into()));
        }
        Ok(self.http.send(&HttpRequest::get(url))?.check("image")?.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::HttpResponse;
    use crate::http::fake::FakeHttp;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn source(http: Arc<FakeHttp>) -> DirectSource {
        let mut s = DirectSource::new("cid", "sec", "sgkey", http);
        s.min_interval = Duration::ZERO;
        s
    }

    fn ok(v: Value) -> Result<HttpResponse> {
        Ok(HttpResponse::new(200, v.to_string()))
    }

    #[test]
    fn lookup_fetches_token_once_and_batches() {
        let http = FakeHttp::new(|r| {
            if r.url.starts_with(TOKEN_URL) {
                ok(json!({"access_token":"tok","expires_in":5_000_000}))
            } else {
                let body = String::from_utf8(r.body.clone().unwrap()).unwrap();
                assert!(body.contains("query games \"q0\"") && body.contains("query games \"q1\""));
                ok(json!([
                    {"name":"q0","result":[{"id":1,"name":"Hades"}]},
                    {"name":"q1","result":[]}
                ]))
            }
        });
        let s = source(http.clone());
        let qs = [LookupQuery::new("Hades"), LookupQuery::new("Nothing Here")];
        let out = s.lookup(&qs).unwrap();
        assert_eq!(out[0].as_ref().unwrap().igdb_id, 1);
        assert!(out[1].is_none());
        s.lookup(&qs).unwrap();
        let reqs = http.requests();
        assert_eq!(
            reqs.iter().filter(|r| r.url.starts_with(TOKEN_URL)).count(),
            1
        );
        let igdb_req = reqs
            .iter()
            .find(|r| r.url.ends_with("/multiquery"))
            .unwrap();
        assert!(
            igdb_req
                .headers
                .contains(&("Client-ID".into(), "cid".into()))
        );
        assert!(
            igdb_req
                .headers
                .contains(&("Authorization".into(), "Bearer tok".into()))
        );
    }

    #[test]
    fn refreshes_token_after_401() {
        let tokens = AtomicUsize::new(0);
        let http = FakeHttp::new(move |r| {
            if r.url.starts_with(TOKEN_URL) {
                let n = tokens.fetch_add(1, Ordering::SeqCst);
                ok(json!({"access_token": format!("t{n}"), "expires_in": 5_000_000}))
            } else if r.headers.iter().any(|(_, v)| v == "Bearer t0") {
                Ok(HttpResponse::new(401, "{}"))
            } else {
                ok(json!([{"name":"q0","result":[{"id":9,"name":"Hades"}]}]))
            }
        });
        let out = source(http).lookup(&[LookupQuery::new("Hades")]).unwrap();
        assert_eq!(out[0].as_ref().unwrap().igdb_id, 9);
    }

    #[test]
    fn bad_credentials_are_auth_errors() {
        let http = FakeHttp::new(|_| Ok(HttpResponse::new(403, "{}")));
        assert!(matches!(
            source(http).lookup(&[LookupQuery::new("x")]),
            Err(Error::Auth(_))
        ));
    }

    #[test]
    fn art_combines_igdb_and_sgdb() {
        let http = FakeHttp::new(|r| {
            let u = r.url.as_str();
            if u.starts_with(TOKEN_URL) {
                ok(json!({"access_token":"tok","expires_in":5_000_000}))
            } else if u.ends_with("/games") {
                ok(
                    json!([{"id":5,"name":"Portal","screenshots":[{"image_id":"s1"}],
                           "external_games":[{"uid":"400","external_game_source":1}]}]),
                )
            } else if u.ends_with("/games/steam/400") {
                ok(json!({"data":{"id":77}}))
            } else if u.ends_with("/heroes/game/77") {
                ok(json!({"data":[{"url":"https://cdn/h1.png"}]}))
            } else if u.ends_with("/logos/game/77") {
                Ok(HttpResponse::new(404, "{}"))
            } else if u.ends_with("/grids/game/77") {
                ok(json!({"data":[{"url":"https://cdn/g1.png"},{"url":"https://cdn/g2.png"}]}))
            } else {
                panic!("unexpected {u}")
            }
        });
        let art = source(http.clone()).art(5).unwrap();
        assert_eq!(art.heroes, vec!["https://cdn/h1.png"]);
        assert!(art.logos.is_empty());
        assert_eq!(art.grids.len(), 2);
        assert_eq!(art.screenshots.len(), 1);
        let sg = http
            .requests()
            .into_iter()
            .find(|r| r.url.contains("steamgriddb"))
            .unwrap();
        assert!(
            sg.headers
                .contains(&("Authorization".into(), "Bearer sgkey".into()))
        );
    }

    #[test]
    fn rejects_non_https_images() {
        let s = source(FakeHttp::new(|_| ok(json!({}))));
        assert!(matches!(
            s.fetch_image("http://x/y.png"),
            Err(Error::Unsupported(_))
        ));
    }
}
