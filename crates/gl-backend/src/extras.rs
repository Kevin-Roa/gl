//! Extra per-game facts that smart-collection rules test (series, themes, features, platforms,
//! age rating, exact release date, date added).
//!
//! They live in the existing `game.<id>.info` JSON setting next to the fetched release date, so
//! no schema migration is needed and older profiles simply have no values yet. Fetched values
//! only fill gaps (`fill_info`), so a later fetch never overwrites an earlier one.

use crate::{Ctx, meta::load_info, steaminfo::SteamInfo, util::se};
use gl_core::{Game, GameId, Result, Source};
use gl_metadata::GameMetadata;
use gl_ui::backend::RowExtra;
use serde_json::{Value, json};
use std::collections::HashMap;

/// Marker set once a Steam store fetch has been tried for the extras.
pub(crate) const EXTRAS_KEY: &str = "extras";

pub(crate) fn info_key(id: &GameId) -> String {
    format!("game.{id}.info")
}

fn is_empty(v: &Value) -> bool {
    v.is_null() || v.as_array().is_some_and(Vec::is_empty) || v.as_str().is_some_and(|s| s.trim().is_empty())
}

/// Merge `fields` into the game's info JSON, keeping any value already there. Returns whether
/// anything was added.
pub(crate) fn fill_info(ctx: &Ctx, id: &GameId, fields: Vec<(&'static str, Value)>) -> bool {
    let mut info = load_info(ctx, id);
    if !info.is_object() {
        info = json!({});
    }
    let mut changed = false;
    for (k, v) in fields {
        if !is_empty(&v) && info.get(k).is_none_or(is_empty) {
            info[k] = v;
            changed = true;
        }
    }
    if changed {
        let _ = ctx.db.lock().unwrap().set_setting(&info_key(id), &info);
    }
    changed
}

/// Give every game without a "date added" the current time. New games get it on the sync that
/// first sees them; games from before this field existed get the first sync after the upgrade.
pub(crate) fn stamp_added(ctx: &Ctx, now: i64) {
    let db = ctx.db.lock().unwrap();
    let Ok(games) = db.list_games(&gl_store::GameFilter { hidden: gl_store::HiddenFilter::Include, ..Default::default() }) else {
        return;
    };
    let infos: HashMap<String, Value> = db.settings_like("game.%.info").unwrap_or_default().into_iter().collect();
    for g in games {
        let key = info_key(&g.id);
        let mut info = infos.get(&key).cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
        if info.get("added_at").is_none() {
            info["added_at"] = json!(now);
            let _ = db.set_setting(&key, &info);
        }
    }
}

/// All stored info objects by game id, for building rows without a query per game.
pub(crate) fn all_infos(ctx: &Ctx) -> HashMap<String, Value> {
    let db = ctx.db.lock().unwrap();
    db.settings_like("game.%.info")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, v)| Some((k.strip_prefix("game.")?.strip_suffix(".info")?.to_string(), v)))
        .collect()
}

pub(crate) fn from_igdb(m: &GameMetadata) -> Vec<(&'static str, Value)> {
    let features: Vec<String> = m.features.iter().map(|f| normalize_feature(f)).collect();
    let platforms: Vec<String> = m.platforms.iter().map(|p| normalize_platform(p)).collect();
    vec![
        ("series", json!(m.series)),
        ("themes", json!(m.themes)),
        ("features", json!(features)),
        ("platforms", json!(platforms)),
        ("age_rating", json!(m.age_rating.as_deref().and_then(normalize_age))),
        ("release_ts", json!(m.release_ts)),
    ]
}

pub(crate) fn from_steam(i: &SteamInfo) -> Vec<(&'static str, Value)> {
    vec![
        ("features", json!(i.features)),
        ("platforms", json!(i.platforms)),
        ("age_rating", json!(i.age_rating)),
        ("release_ts", json!(i.release_ts)),
        (EXTRAS_KEY, json!(true)),
    ]
}

/// Map a service's age rating onto the five labels rules offer.
pub(crate) fn normalize_age(raw: &str) -> Option<&'static str> {
    let up = raw.trim().to_uppercase();
    if let Some(r) = up.strip_prefix("ESRB") {
        return match r.trim() {
            "E" | "EC" => Some("Everyone"),
            "E10+" => Some("Everyone 10+"),
            "T" => Some("Teen"),
            "M" => Some("Mature 17+"),
            "AO" => Some("Adults Only 18+"),
            _ => None,
        };
    }
    let years = up.strip_prefix("PEGI")?.trim().parse::<u32>().ok()?;
    match years {
        0..=7 => Some("Everyone"),
        8..=12 => Some("Teen"),
        13..=16 => Some("Mature 17+"),
        _ => Some("Adults Only 18+"),
    }
}

/// Map a minimum age in years (Steam's `required_age`) onto the rule labels; 0 means unrated.
pub(crate) fn age_from_years(years: u32) -> Option<&'static str> {
    match years {
        0 => None,
        1..=9 => Some("Everyone"),
        10..=12 => Some("Everyone 10+"),
        13..=16 => Some("Teen"),
        17 => Some("Mature 17+"),
        _ => Some("Adults Only 18+"),
    }
}

pub(crate) fn normalize_platform(name: &str) -> String {
    let n = name.to_lowercase();
    if n.contains("windows") {
        "Windows".into()
    } else if n == "mac" || n.contains("macos") {
        "macOS".into()
    } else if n.contains("linux") {
        "Linux".into()
    } else {
        name.to_string()
    }
}

fn normalize_feature(name: &str) -> String {
    match name.to_lowercase().as_str() {
        "single player" => "Single-player".into(),
        "multiplayer" => "Multiplayer".into(),
        "co-operative" => "Co-op".into(),
        "split screen" => "Split screen".into(),
        "massively multiplayer online (mmo)" => "MMO".into(),
        _ => name.to_string(),
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

/// Everything a rule can test beyond the basic row, from the game, its sources and its info JSON.
pub(crate) fn row_extra(g: &Game, srcs: &[&Source], info: Option<&Value>) -> RowExtra {
    let get = |k: &str| info.and_then(|i| i.get(k));
    let mut platforms = strings(get("platforms"));
    if platforms.is_empty() {
        // Nothing fetched: say where the owned copies run. ROMs name their system.
        for s in srcs {
            let p = if s.provider.as_str() == gl_providers::EMU_ID {
                let sys = s.external_id.split(':').next().unwrap_or("");
                gl_providers::emulator::systems::system(sys).map(|x| x.name.to_string()).unwrap_or_else(|| "Emulated".into())
            } else {
                "PC".into()
            };
            if !platforms.contains(&p) {
                platforms.push(p);
            }
        }
    }
    RowExtra {
        developers: g.developers.clone(),
        publishers: g.publishers.clone(),
        platforms,
        series: get("series").and_then(Value::as_str).map(str::to_string).filter(|s| !s.is_empty()),
        themes: strings(get("themes")),
        features: strings(get("features")),
        age_rating: get("age_rating").and_then(Value::as_str).map(str::to_string).filter(|s| !s.is_empty()),
        release_ts: get("release_ts").and_then(Value::as_i64),
        added_at: get("added_at").and_then(Value::as_i64),
        size_bytes: srcs.iter().filter_map(|s| s.size_bytes).reduce(|a, b| a + b),
    }
}

/// Save the Steam tried-marker even when the store had nothing for the game.
pub(crate) fn mark_tried(ctx: &Ctx, id: &GameId) -> Result<()> {
    let mut info = load_info(ctx, id);
    if !info.is_object() {
        info = json!({});
    }
    info[EXTRAS_KEY] = json!(true);
    ctx.db.lock().unwrap().set_setting(&info_key(id), &info).map_err(se)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn age_labels() {
        assert_eq!(normalize_age("ESRB T"), Some("Teen"));
        assert_eq!(normalize_age("ESRB E10+"), Some("Everyone 10+"));
        assert_eq!(normalize_age("ESRB RP"), None);
        assert_eq!(normalize_age("PEGI 3"), Some("Everyone"));
        assert_eq!(normalize_age("PEGI 16"), Some("Mature 17+"));
        assert_eq!(normalize_age("PEGI 18"), Some("Adults Only 18+"));
        assert_eq!(normalize_age("USK 12"), None);
        assert_eq!(age_from_years(0), None);
        assert_eq!(age_from_years(18), Some("Adults Only 18+"));
        for l in [normalize_age("ESRB AO"), age_from_years(13), age_from_years(17)] {
            assert!(gl_ui::rules::AGE_RATINGS.contains(&l.unwrap()));
        }
    }

    #[test]
    fn platform_and_feature_names() {
        assert_eq!(normalize_platform("PC (Microsoft Windows)"), "Windows");
        assert_eq!(normalize_platform("Mac"), "macOS");
        assert_eq!(normalize_platform("Nintendo Switch"), "Nintendo Switch");
        assert_eq!(normalize_feature("Co-operative"), "Co-op");
        assert_eq!(normalize_feature("Battle Royale"), "Battle Royale");
    }

    #[test]
    fn rows_fall_back_to_where_the_game_runs() {
        let g = Game::default();
        let info = json!({"series": "Zelda", "features": ["Co-op"], "release_ts": 100, "added_at": 5, "age_rating": ""});
        let x = row_extra(&g, &[], Some(&info));
        assert_eq!(x.series.as_deref(), Some("Zelda"));
        assert_eq!(x.features, vec!["Co-op"]);
        assert_eq!((x.release_ts, x.added_at, x.age_rating), (Some(100), Some(5), None));
        assert!(x.platforms.is_empty() && x.size_bytes.is_none());
        let info = json!({"platforms": ["Linux"]});
        assert_eq!(row_extra(&g, &[], Some(&info)).platforms, vec!["Linux"]);
    }
}
