//! Pure IGDB helpers: Apicalypse query building, response mapping, title matching.

use crate::{GameMetadata, LookupQuery};
use gl_core::{Error, Result, normalize_title};
use serde_json::Value;
use std::collections::HashSet;

pub const GAME_FIELDS: &str = "name,summary,genres.name,involved_companies.developer,involved_companies.publisher,\
involved_companies.company.name,first_release_date,total_rating,cover.image_id,artworks.image_id,screenshots.image_id,themes.name,game_modes.name,collection.name,platforms.name,age_ratings.category,age_ratings.rating";
/// IGDB `external_game_source` value for Steam.
pub const STEAM_SOURCE: u32 = 1;
/// IGDB multiquery accepts at most 10 sub-queries.
pub const MULTIQUERY_MAX: usize = 10;
const MIN_SCORE: f32 = 0.75;

pub fn escape(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .flat_map(|c| {
            if c == '"' || c == '\\' {
                vec!['\\', c]
            } else {
                vec![c]
            }
        })
        .collect()
}

pub fn steam_id(q: &LookupQuery) -> Option<&str> {
    q.platform_ids
        .iter()
        .find(|p| {
            p.provider == "steam" && !p.id.is_empty() && p.id.bytes().all(|b| b.is_ascii_digit())
        })
        .map(|p| p.id.as_str())
}

/// IGDB platform id hint (`igdb_platform` provider), set by emulator games to scope the title search.
pub fn platform_hint(q: &LookupQuery) -> Option<u32> {
    q.platform_ids
        .iter()
        .find(|p| p.provider == "igdb_platform")
        .and_then(|p| p.id.parse::<u32>().ok())
        .filter(|&n| n > 0)
}

pub fn title_query(title: &str) -> String {
    format!(
        "search \"{}\"; fields {GAME_FIELDS}; limit 8;",
        escape(title)
    )
}

pub fn build_game_query(q: &LookupQuery) -> String {
    match steam_id(q) {
        Some(uid) => format!(
            "fields {GAME_FIELDS}; where external_games.uid = \"{uid}\" & external_games.external_game_source = {STEAM_SOURCE}; limit 1;"
        ),
        None => match platform_hint(q) {
            Some(plat) => format!(
                "search \"{}\"; fields {GAME_FIELDS}; where platforms = ({plat}); limit 8;",
                escape(&q.title)
            ),
            None => title_query(&q.title),
        },
    }
}

pub fn id_query(igdb_id: u64) -> String {
    format!(
        "fields name,screenshots.image_id,external_games.uid,external_games.external_game_source; where id = {igdb_id}; limit 1;"
    )
}

pub fn build_multiquery(queries: &[String]) -> String {
    queries
        .iter()
        .enumerate()
        .map(|(i, q)| format!("query games \"q{i}\" {{ {q} }};"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Returns the `result` arrays ordered by sub-query index; missing ones become empty.
pub fn parse_multiquery(body: &Value, n: usize) -> Result<Vec<Vec<Value>>> {
    let arr = body
        .as_array()
        .ok_or_else(|| Error::Other("multiquery: expected array".into()))?;
    let mut out = vec![Vec::new(); n];
    for item in arr {
        let idx = item["name"]
            .as_str()
            .and_then(|s| s.strip_prefix('q'))
            .and_then(|s| s.parse::<usize>().ok());
        if let (Some(i), Some(res)) = (idx, item["result"].as_array())
            && i < n
        {
            out[i] = res.clone();
        }
    }
    Ok(out)
}

pub fn image_url(size: &str, image_id: &str) -> String {
    format!("https://images.igdb.com/igdb/image/upload/t_{size}/{image_id}.jpg")
}

pub fn year_from_unix(secs: i64) -> i32 {
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2)) as i32
}

fn names(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| g["name"].as_str())
        .map(String::from)
        .collect()
}

fn image_ids(v: &Value) -> impl Iterator<Item = &str> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x["image_id"].as_str())
}

pub fn map_game(v: &Value) -> Option<GameMetadata> {
    let igdb_id = v["id"].as_u64()?;
    let name = v["name"].as_str()?.to_string();
    let companies = |flag: &str| -> Vec<String> {
        let mut seen = HashSet::new();
        v["involved_companies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c[flag].as_bool() == Some(true))
            .filter_map(|c| c["company"]["name"].as_str())
            .filter(|n| seen.insert(*n))
            .map(String::from)
            .collect()
    };
    Some(GameMetadata {
        igdb_id,
        name,
        summary: v["summary"].as_str().map(String::from),
        genres: names(&v["genres"]),
        developers: companies("developer"),
        publishers: companies("publisher"),
        release_year: v["first_release_date"].as_i64().map(year_from_unix),
        rating: v["total_rating"].as_f64().map(|r| r.round() as f32),
        cover_url: v["cover"]["image_id"]
            .as_str()
            .map(|id| image_url("cover_big", id)),
        hero_url: image_ids(&v["artworks"])
            .next()
            .map(|id| image_url("1080p", id)),
        screenshots: image_ids(&v["screenshots"])
            .take(8)
            .map(|id| image_url("screenshot_big", id))
            .collect(),
        series: v["collection"]["name"].as_str().map(String::from),
        themes: names(&v["themes"]),
        features: names(&v["game_modes"]),
        platforms: names(&v["platforms"]),
        age_rating: age_rating(&v["age_ratings"]),
        release_ts: v["first_release_date"].as_i64(),
    })
}

/// IGDB age rating enums: category 1 is ESRB (ratings 6..=12), 2 is PEGI (1..=5).
/// ESRB wins when both exist.
fn age_rating(v: &Value) -> Option<String> {
    let list = v.as_array()?;
    let find = |cat: u64| {
        list.iter()
            .find(|r| r["category"].as_u64() == Some(cat))
            .and_then(|r| r["rating"].as_u64())
    };
    if let Some(r) = find(1) {
        return ["RP", "EC", "E", "E10+", "T", "M", "AO"]
            .get((r as usize).checked_sub(6)?)
            .map(|l| format!("ESRB {l}"));
    }
    find(2).and_then(|r| {
        ["3", "7", "12", "16", "18"]
            .get((r as usize).checked_sub(1)?)
            .map(|l| format!("PEGI {l}"))
    })
}

fn token_set(s: &str) -> HashSet<String> {
    normalize_title(s)
        .split(' ')
        .filter(|t| !t.is_empty())
        .map(String::from)
        .collect()
}

fn score(q: &LookupQuery, c: &GameMetadata) -> f32 {
    let (a, b) = (normalize_title(&q.title), normalize_title(&c.name));
    let mut s = if a == b {
        1.0
    } else {
        let (ta, tb) = (token_set(&q.title), token_set(&c.name));
        let inter = ta.intersection(&tb).count() as f32;
        let union = ta.union(&tb).count() as f32;
        if union == 0.0 { 0.0 } else { inter / union }
    };
    if let (Some(y), Some(cy)) = (q.year, c.release_year) {
        if (y - cy).abs() <= 1 {
            s += 0.05
        } else {
            s -= 0.2
        }
    }
    s
}

/// Candidates are in IGDB relevance order; ties keep the earlier one.
pub fn pick_best(q: &LookupQuery, candidates: Vec<GameMetadata>) -> Option<GameMetadata> {
    let mut best: Option<(f32, GameMetadata)> = None;
    for c in candidates {
        let s = score(q, &c);
        if s >= MIN_SCORE && best.as_ref().is_none_or(|(b, _)| s > *b) {
            best = Some((s, c));
        }
    }
    best.map(|(_, c)| c)
}

type ExecFn<'a> = dyn FnMut(&[String]) -> Result<Vec<Vec<Value>>> + 'a;

/// Shared lookup flow: id queries first, then title fallback for id misses.
/// `exec` receives at most `MULTIQUERY_MAX` sub-queries and returns one result list per sub-query.
pub fn run_lookup(
    queries: &[LookupQuery],
    exec: &mut ExecFn<'_>,
) -> Result<Vec<Option<GameMetadata>>> {
    let mut run = |qs: Vec<String>| -> Result<Vec<Vec<Value>>> {
        let mut all = Vec::with_capacity(qs.len());
        for chunk in qs.chunks(MULTIQUERY_MAX) {
            all.extend(exec(chunk)?);
        }
        Ok(all)
    };
    let mapped = |q: &LookupQuery, raw: &[Value], by_id: bool| -> Option<GameMetadata> {
        let games: Vec<_> = raw.iter().filter_map(map_game).collect();
        if by_id {
            games.into_iter().next()
        } else {
            pick_best(q, games)
        }
    };

    let valid: Vec<usize> = (0..queries.len())
        .filter(|&i| !queries[i].title.trim().is_empty() || steam_id(&queries[i]).is_some())
        .collect();
    let raw = run(valid
        .iter()
        .map(|&i| build_game_query(&queries[i]))
        .collect())?;
    let mut out = vec![None; queries.len()];
    let mut retry = Vec::new();
    for (&i, r) in valid.iter().zip(&raw) {
        let by_id = steam_id(&queries[i]).is_some();
        out[i] = mapped(&queries[i], r, by_id);
        let scoped = platform_hint(&queries[i]).is_some();
        if out[i].is_none() && (by_id || scoped) && !queries[i].title.trim().is_empty() {
            retry.push(i);
        }
    }
    if !retry.is_empty() {
        let raw = run(retry
            .iter()
            .map(|&i| title_query(&queries[i].title))
            .collect())?;
        for (&i, r) in retry.iter().zip(&raw) {
            out[i] = mapped(&queries[i], r, false);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PlatformId;
    use serde_json::json;

    fn q(title: &str) -> LookupQuery {
        LookupQuery::new(title)
    }

    #[test]
    fn escapes_quotes() {
        assert_eq!(escape("a \"b\" \\ c\n"), "a \\\"b\\\" \\\\ c");
        assert!(title_query("Say \"hi\"").starts_with("search \"Say \\\"hi\\\"\";"));
    }

    #[test]
    fn steam_id_query_and_validation() {
        let mut query = q("Portal");
        query.platform_ids = vec![PlatformId {
            provider: "steam".into(),
            id: "400".into(),
        }];
        assert!(build_game_query(&query).contains("external_games.uid = \"400\""));
        query.platform_ids[0].id = "4\"00".into();
        assert!(build_game_query(&query).starts_with("search"));
    }

    #[test]
    fn platform_hint_scopes_title_search() {
        let mut query = q("Chrono Trigger");
        query.platform_ids = vec![PlatformId {
            provider: "igdb_platform".into(),
            id: "19".into(),
        }];
        let text = build_game_query(&query);
        assert!(
            text.starts_with("search \"Chrono Trigger\";")
                && text.contains("where platforms = (19);")
        );
        query.platform_ids[0].id = "19) | (1".into();
        assert!(!build_game_query(&query).contains("where"));
    }

    #[test]
    fn multiquery_roundtrip() {
        let text = build_multiquery(&["search \"a\"; fields name;".into(), "search \"b\";".into()]);
        assert!(text.contains("query games \"q1\" { search \"b\"; };"));
        let body = json!([{"name":"q1","result":[{"id":2}]},{"name":"q0","result":[{"id":1}]}]);
        let r = parse_multiquery(&body, 3).unwrap();
        assert_eq!(r[0][0]["id"], 1);
        assert_eq!(r[1][0]["id"], 2);
        assert!(r[2].is_empty());
    }

    #[test]
    fn year_conversion() {
        assert_eq!(year_from_unix(1_592_179_200), 2020);
        assert_eq!(year_from_unix(0), 1970);
        assert_eq!(year_from_unix(946_684_799), 1999);
        assert_eq!(year_from_unix(946_684_800), 2000);
    }

    fn sample() -> Value {
        json!({
            "id": 113112, "name": "Hades", "summary": "Escape.",
            "genres": [{"name":"Roguelike"},{"name":"Indie"}],
            "involved_companies": [
                {"developer":true,"publisher":false,"company":{"name":"Supergiant Games"}},
                {"developer":true,"publisher":true,"company":{"name":"Supergiant Games"}}],
            "first_release_date": 1_600_300_800, "total_rating": 92.6,
            "cover": {"image_id":"co1"}, "artworks":[{"image_id":"ar1"}],
            "screenshots":[{"image_id":"sc1"},{"image_id":"sc2"}]
        })
    }

    #[test]
    fn maps_extras() {
        let mut v = sample();
        v["collection"] = json!({"name": "Underworld"});
        v["themes"] = json!([{"name":"Fantasy"}]);
        v["game_modes"] = json!([{"name":"Single player"}]);
        v["platforms"] = json!([{"name":"PC (Microsoft Windows)"},{"name":"Nintendo Switch"}]);
        v["age_ratings"] = json!([{"category":2,"rating":4},{"category":1,"rating":10}]);
        let m = map_game(&v).unwrap();
        assert_eq!(m.series.as_deref(), Some("Underworld"));
        assert_eq!(m.themes, vec!["Fantasy"]);
        assert_eq!(m.features, vec!["Single player"]);
        assert_eq!(m.platforms.len(), 2);
        assert_eq!(m.age_rating.as_deref(), Some("ESRB T"));
        assert_eq!(m.release_ts, Some(1_600_300_800));
        v["age_ratings"] = json!([{"category":2,"rating":4}]);
        assert_eq!(map_game(&v).unwrap().age_rating.as_deref(), Some("PEGI 16"));
        assert_eq!(map_game(&sample()).unwrap().age_rating, None);
    }

    #[test]
    fn maps_game() {
        let m = map_game(&sample()).unwrap();
        assert_eq!(m.igdb_id, 113112);
        assert_eq!(m.developers, vec!["Supergiant Games"]);
        assert_eq!(m.publishers, vec!["Supergiant Games"]);
        assert_eq!(m.release_year, Some(2020));
        assert_eq!(m.rating, Some(93.0));
        assert_eq!(
            m.cover_url.as_deref(),
            Some("https://images.igdb.com/igdb/image/upload/t_cover_big/co1.jpg")
        );
        assert!(m.hero_url.unwrap().contains("t_1080p/ar1"));
        assert_eq!(m.screenshots.len(), 2);
        assert!(map_game(&json!({"name":"no id"})).is_none());
    }

    fn cand(id: u64, name: &str, year: Option<i32>) -> GameMetadata {
        GameMetadata {
            igdb_id: id,
            name: name.into(),
            release_year: year,
            ..Default::default()
        }
    }

    #[test]
    fn picks_exact_over_relevance_order() {
        let c = vec![
            cand(1, "The Witcher 3: Wild Hunt - Blood and Wine", None),
            cand(2, "The Witcher 3: Wild Hunt", None),
        ];
        let best = pick_best(&q("The Witcher 3: Wild Hunt - Definitive Edition"), c).unwrap();
        assert_eq!(best.igdb_id, 2);
    }

    #[test]
    fn rejects_weak_matches_and_uses_year() {
        assert!(pick_best(&q("Doom"), vec![cand(1, "Doom Eternal", None)]).is_none());
        let c = vec![cand(1, "Doom", Some(2016)), cand(2, "Doom", Some(1993))];
        let mut query = q("DOOM");
        query.year = Some(1993);
        assert_eq!(pick_best(&query, c).unwrap().igdb_id, 2);
    }

    #[test]
    fn lookup_falls_back_to_title_when_id_misses() {
        let mut with_id = q("Hades");
        with_id.platform_ids = vec![PlatformId {
            provider: "steam".into(),
            id: "1145360".into(),
        }];
        let queries = vec![with_id, q(""), q("Hades")];
        let mut calls = Vec::new();
        let mut exec = |qs: &[String]| -> Result<Vec<Vec<Value>>> {
            calls.push(qs.to_vec());
            Ok(qs
                .iter()
                .map(|s| {
                    if s.starts_with("search") {
                        vec![sample()]
                    } else {
                        vec![]
                    }
                })
                .collect())
        };
        let out = run_lookup(&queries, &mut exec).unwrap();
        assert_eq!(out[0].as_ref().unwrap().igdb_id, 113112);
        assert!(out[1].is_none());
        assert!(out[2].is_some());
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].len(), 2);
        assert_eq!(calls[1].len(), 1);
    }
}
