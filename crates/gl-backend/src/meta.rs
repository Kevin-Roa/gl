//! Per-game user data (notes, metadata edits) and on-demand metadata fetching.
//!
//! Everything the user sets lives in profile settings keyed `game.<id>.*` or in the store's override
//! table, never in the fetched rows, so a re-sync or re-fetch cannot clobber it.

use crate::{Ctx, Inner, steaminfo, util::se};
use gl_core::{Error, Game, GameId, ProviderId, Result, Source};
use gl_metadata::{LookupQuery, PlatformId, apply_metadata};
use gl_store::GameOverride;
use gl_ui::backend::GameEdit;
use serde_json::{Value, json};
use std::sync::Arc;

/// A game that failed to fetch is not retried for this long (a manual refresh ignores it).
pub(crate) const RETRY_SECS: i64 = 7 * 86_400;

fn key(id: &GameId, what: &str) -> String {
    format!("game.{id}.{what}")
}

fn get(ctx: &Ctx, id: &GameId, what: &str) -> Option<Value> {
    ctx.db.lock().ok()?.get_setting::<Value>(&key(id, what)).ok().flatten()
}

fn put(ctx: &Ctx, id: &GameId, what: &str, v: &Value) -> Result<()> {
    ctx.db.lock().unwrap().set_setting(&key(id, what), v).map_err(se)
}

pub(crate) fn load_edit(ctx: &Ctx, id: &GameId) -> GameEdit {
    get(ctx, id, "edit").and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

/// Drops blank values, saves the edit, and mirrors title and summary into the store's override
/// row so search and sorting see them.
pub(crate) fn save_edit(ctx: &Ctx, id: &GameId, edit: &GameEdit) -> Result<()> {
    let blank = |s: &Option<String>| s.as_ref().is_none_or(|t| t.trim().is_empty());
    let mut e = edit.clone();
    if blank(&e.title) {
        e.title = None;
    }
    if blank(&e.summary) {
        e.summary = None;
    }
    for v in [&mut e.developers, &mut e.publishers, &mut e.genres] {
        if v.as_ref().is_some_and(Vec::is_empty) {
            *v = None;
        }
    }
    {
        let db = ctx.db.lock().unwrap();
        let mut o = db.get_override(id).map_err(se)?;
        o = GameOverride { title: e.title.clone(), summary: e.summary.clone(), custom_art: o.custom_art };
        db.set_override(id, &o).map_err(se)?;
    }
    if e.is_empty() {
        ctx.db.lock().unwrap().delete_setting(&key(id, "edit")).map_err(se)?;
        Ok(())
    } else {
        put(ctx, id, "edit", &serde_json::to_value(&e).unwrap_or(Value::Null))
    }
}

pub(crate) fn load_notes(ctx: &Ctx, id: &GameId) -> String {
    get(ctx, id, "notes").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

pub(crate) fn save_notes(ctx: &Ctx, id: &GameId, notes: &str) -> Result<()> {
    if notes.trim().is_empty() {
        ctx.db.lock().unwrap().delete_setting(&key(id, "notes")).map_err(se)?;
        Ok(())
    } else {
        put(ctx, id, "notes", &json!(notes))
    }
}

/// Fetched extras that have no column: `{ "release_date": "...", "tried_at": <unix> }`.
pub(crate) fn load_info(ctx: &Ctx, id: &GameId) -> Value {
    get(ctx, id, "info").unwrap_or_else(|| json!({}))
}

fn save_info(ctx: &Ctx, id: &GameId, f: impl FnOnce(&mut Value)) {
    let mut v = load_info(ctx, id);
    if !v.is_object() {
        v = json!({});
    }
    f(&mut v);
    let _ = put(ctx, id, "info", &v);
}

pub(crate) fn needs_details(g: &Game) -> bool {
    g.summary.as_deref().is_none_or(str::is_empty) || g.genres.is_empty() || g.developers.is_empty()
}

fn fill_empty(game: &mut Game, info: &steaminfo::SteamInfo) {
    if game.summary.as_deref().is_none_or(str::is_empty) {
        game.summary = info.summary.clone();
    }
    if game.genres.is_empty() {
        game.genres = info.genres.clone();
    }
    if game.developers.is_empty() {
        game.developers = info.developers.clone();
    }
    if game.publishers.is_empty() {
        game.publishers = info.publishers.clone();
    }
    if game.release_year.is_none() {
        game.release_year = info.release_year;
    }
    if game.rating.is_none() {
        game.rating = info.rating;
    }
}

impl Inner {
    /// The Steam store client when it may be used (online, enabled, not replaced by a test source).
    fn steam_http(&self, ctx: &Ctx) -> Option<Arc<dyn gl_metadata::Http>> {
        if ctx.offline() || self.cfg.metadata.is_some() {
            return None;
        }
        let enabled = ctx.setting("metadata.enabled").and_then(|v| crate::util::as_bool(&v)).unwrap_or(true);
        if !enabled {
            return None;
        }
        self.cfg.steam_info.clone()
    }

    /// Fill gaps in `game` from the Steam store page of its Steam copy. Returns whether anything changed.
    pub(crate) fn steam_fill(&self, ctx: &Ctx, game: &mut Game, sources: &[Source]) -> Result<bool> {
        let Some(http) = self.steam_http(ctx) else { return Ok(false) };
        let Some(src) = sources.iter().find(|s| s.provider.as_str() == ProviderId::STEAM) else { return Ok(false) };
        let Some(info) = steaminfo::fetch(&*http, &src.external_id)? else { return Ok(false) };
        let before = game.clone();
        fill_empty(game, &info);
        let mut changed = *game != before;
        if let Some(d) = &info.release_date
            && load_info(ctx, &game.id).get("release_date").and_then(Value::as_str) != Some(d)
        {
            save_info(ctx, &game.id, |v| v["release_date"] = json!(d));
            changed = true;
        }
        changed |= crate::extras::fill_info(ctx, &game.id, crate::extras::from_steam(&info));
        Ok(changed)
    }

    /// Fetch details for every game that still lacks them and has a Steam copy. Bounded per sync.
    pub(crate) fn enrich_steam(&self, ctx: &Arc<Ctx>, notes: &mut Vec<String>) {
        if self.steam_http(ctx).is_none() {
            return;
        }
        let now = gl_ui::backend::now_unix();
        let pending: Vec<(Game, Vec<Source>)> = {
            let db = ctx.db.lock().unwrap();
            let Ok(games) = db.list_games(&gl_store::GameFilter { hidden: gl_store::HiddenFilter::Include, ..Default::default() }) else {
                return;
            };
            let Ok(sources) = db.all_sources() else { return };
            games
                .into_iter()
                .filter_map(|g| {
                    let s: Vec<Source> = sources.iter().filter(|s| s.game_id == g.id).cloned().collect();
                    s.iter().any(|x| x.provider.as_str() == ProviderId::STEAM).then_some((g, s))
                })
                .collect()
        };
        // (The database lock is released: load_info takes it again.) Games that are complete but
        // were never asked for the rule extras (series, features, ...) get one pass too.
        let pending: Vec<(Game, Vec<Source>)> = pending
            .into_iter()
            .filter(|(g, _)| {
                let info = load_info(ctx, &g.id);
                (needs_details(g) || info.get(crate::extras::EXTRAS_KEY).is_none())
                    && now - info.get("tried_at").and_then(Value::as_i64).unwrap_or(0) > RETRY_SECS
            })
            .take(40)
            .collect();
        let mut failures = 0;
        for (mut g, srcs) in pending {
            if ctx.closed.load(std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            self.set_status(Some("Fetching game info...".into()));
            match self.steam_fill(ctx, &mut g, &srcs) {
                Ok(changed) => {
                    if changed {
                        let _ = ctx.db.lock().unwrap().fill_game_details(&g);
                        self.bump();
                    }
                    let _ = crate::extras::mark_tried(ctx, &g.id);
                    save_info(ctx, &g.id, |v| v["tried_at"] = json!(now));
                }
                Err(e) => {
                    failures += 1;
                    if failures == 1 {
                        notes.push(format!("Steam store: {e}"));
                    }
                    if failures >= 3 {
                        return;
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(if cfg!(test) { 0 } else { 250 }));
        }
    }

    /// Fetch whatever is still missing for one game, from IGDB (when configured) and Steam.
    pub(crate) fn refresh_game(&self, ctx: &Arc<Ctx>, id: &GameId) -> Result<String> {
        if ctx.offline() {
            return Err(Error::Other("Offline mode is on, so nothing was fetched".into()));
        }
        let gws = ctx
            .db
            .lock()
            .unwrap()
            .get_game_with_sources(id)
            .map_err(se)?
            .ok_or_else(|| Error::NotFound(id.to_string()))?;
        let mut game = gws.game.clone();
        let mut from: Vec<&str> = Vec::new();
        let mut err: Option<Error> = None;
        let mut extras = Vec::new();

        let net = self.net(ctx);
        if net.has_meta && game.igdb_id.is_none() {
            let q = LookupQuery {
                title: game.title.clone(),
                year: game.release_year,
                platform_ids: gws
                    .sources
                    .iter()
                    .filter(|s| s.provider.as_str() == ProviderId::STEAM)
                    .map(|s| PlatformId { provider: "steam".into(), id: s.external_id.clone() })
                    .collect(),
            };
            match net.meta.lookup(&[q]) {
                Ok(mut r) => {
                    if let Some(m) = r.pop().flatten() {
                        apply_metadata(&mut game, &m);
                        extras = crate::extras::from_igdb(&m);
                        from.push("IGDB");
                    }
                }
                Err(e) => err = Some(e),
            }
        }
        crate::extras::fill_info(ctx, id, extras);
        if needs_details(&game) || load_info(ctx, id).get("release_date").is_none() {
            match self.steam_fill(ctx, &mut game, &gws.sources) {
                Ok(true) => from.push("Steam"),
                Ok(false) => {}
                Err(e) => err = Some(e),
            }
        }
        if game != gws.game {
            ctx.db.lock().unwrap().fill_game_details(&game).map_err(se)?;
        }
        let now = gl_ui::backend::now_unix();
        save_info(ctx, id, |v| v["tried_at"] = json!(now));
        self.bump();
        if !from.is_empty() {
            return Ok(format!("Updated details from {}", from.join(" and ")));
        }
        match err {
            Some(e) => Err(Error::Other(format!("Could not fetch details: {e}"))),
            None if !net.has_meta && self.steam_http(ctx).is_none() => {
                Err(Error::Unsupported("No metadata service is set up. Add a proxy or keys in Settings, or edit the details yourself.".into()))
            }
            None => Ok("No details found for this game. You can edit them yourself.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_details_checks_the_core_fields() {
        let mut g = Game { summary: Some("x".into()), genres: vec!["a".into()], developers: vec!["d".into()], ..Default::default() };
        assert!(!needs_details(&g));
        g.developers.clear();
        assert!(needs_details(&g));
    }

    #[test]
    fn fill_empty_never_replaces() {
        let info = steaminfo::SteamInfo {
            summary: Some("theirs".into()),
            genres: vec!["G".into()],
            developers: vec!["D".into()],
            release_year: Some(2000),
            ..Default::default()
        };
        let mut g = Game { summary: Some("mine".into()), ..Default::default() };
        fill_empty(&mut g, &info);
        assert_eq!(g.summary.as_deref(), Some("mine"));
        assert_eq!(g.genres, vec!["G"]);
        assert_eq!(g.release_year, Some(2000));
    }
}
