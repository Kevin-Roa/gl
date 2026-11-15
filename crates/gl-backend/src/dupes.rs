//! Duplicate handling: merging two library entries, splitting a copy back out, and the "possible
//! duplicate" suggestions that sync records from fuzzy title matches.
//!
//! The store keeps the decisions as merge overrides, so a later sync does not undo them; see
//! `ProfileDb::merge_games` and `ProfileDb::split_source`.

use crate::{Ctx, util::se};
use gl_core::{Error, GameId, Result, SourceId, stable_hash};
use gl_ui::backend::DuplicateInfo;
use serde_json::Value;
use std::collections::HashSet;

/// Written by sync: `[{game, candidate, score, ..}]`.
const SUGGESTIONS: &str = "merge.suggestions";
/// Pairs the user said are different games: `[[a, b], ..]` with each pair sorted.
const DISMISSED: &str = "merge.dismissed";

fn sorted_pair(a: &GameId, b: &GameId) -> [String; 2] {
    let (a, b) = (a.as_str().to_string(), b.as_str().to_string());
    if a <= b { [a, b] } else { [b, a] }
}

fn dismissed(ctx: &Ctx) -> HashSet<[String; 2]> {
    let list: Vec<[String; 2]> = ctx
        .db
        .lock()
        .ok()
        .and_then(|db| db.get_setting::<Vec<[String; 2]>>(DISMISSED).ok().flatten())
        .unwrap_or_default();
    list.into_iter().collect()
}

/// Entries that look like `id`, best match first. Pairs the user dismissed and entries that no longer
/// exist (merged away since the last sync) are left out.
pub(crate) fn suggestions(ctx: &Ctx, id: &GameId) -> Vec<DuplicateInfo> {
    let Some(raw) = ctx.db.lock().ok().and_then(|db| db.get_setting::<Vec<Value>>(SUGGESTIONS).ok().flatten()) else {
        return Vec::new();
    };
    let skip = dismissed(ctx);
    let mut best: Vec<(GameId, f32)> = Vec::new();
    for s in &raw {
        let field = |k: &str| s.get(k).and_then(Value::as_str).map(GameId::new);
        let (Some(game), Some(candidate)) = (field("game"), field("candidate")) else { continue };
        let other = if game == *id {
            candidate
        } else if candidate == *id {
            game
        } else {
            continue;
        };
        if skip.contains(&sorted_pair(id, &other)) {
            continue;
        }
        let score = s.get("score").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        match best.iter_mut().find(|(g, _)| *g == other) {
            Some(e) => e.1 = e.1.max(score),
            None => best.push((other, score)),
        }
    }
    best.sort_by(|a, b| b.1.total_cmp(&a.1));
    let db = ctx.db.lock().unwrap();
    best.into_iter()
        .filter_map(|(other, score)| {
            let g = db.get_game_with_sources(&other).ok().flatten()?;
            let mut providers: Vec<String> = Vec::new();
            for s in &g.sources {
                if !providers.iter().any(|p| p == s.provider.as_str()) {
                    providers.push(s.provider.as_str().to_string());
                }
            }
            Some(DuplicateInfo { id: other, title: g.game.title, providers, score })
        })
        .collect()
}

pub(crate) fn dismiss(ctx: &Ctx, a: &GameId, b: &GameId) -> Result<()> {
    let mut list: Vec<[String; 2]> = dismissed(ctx).into_iter().collect();
    let p = sorted_pair(a, b);
    if !list.contains(&p) {
        list.push(p);
    }
    list.sort();
    ctx.db.lock().unwrap().set_setting(DISMISSED, &list).map_err(se)
}

/// Fold `from` into `into`. The notes of the entry that goes away are kept: they become the target's
/// notes, or are appended when it has some.
pub(crate) fn merge(ctx: &Ctx, from: &GameId, into: &GameId) -> Result<usize> {
    let from_notes = crate::meta::load_notes(ctx, from);
    let moved = ctx.db.lock().unwrap().merge_games(from, into).map_err(|e| match e {
        gl_store::Error::NotFound(what) => Error::NotFound(what),
        e => se(e),
    })?;
    if !from_notes.trim().is_empty() {
        let own = crate::meta::load_notes(ctx, into);
        let joined = if own.trim().is_empty() { from_notes } else { format!("{own}\n\n{from_notes}") };
        crate::meta::save_notes(ctx, into, &joined)?;
    }
    tracing::info!(from = %from, into = %into, moved, "games merged");
    Ok(moved)
}

/// Move one copy of `game` into a new entry that starts as a copy of the game's details.
pub(crate) fn split(ctx: &Ctx, game: &GameId, source: &SourceId) -> Result<GameId> {
    let mut db = ctx.db.lock().unwrap();
    let Some(current) = db.get_game_with_sources(game).map_err(se)? else {
        return Err(Error::NotFound(format!("game {game}")));
    };
    if current.sources.len() < 2 {
        return Err(Error::Other("This is the only copy of the game, so there is nothing to split.".into()));
    }
    let Some(src) = current.sources.iter().find(|s| &s.id == source) else {
        return Err(Error::NotFound(format!("copy {source}")));
    };
    // The id gl-merge gives a game's first copy is the game's own id, so pick one that is free.
    let mut n = 0u32;
    let id = loop {
        let seed = format!("split|{}|{}:{}|{n}", current.game.title, src.provider, src.external_id);
        let id = GameId(format!("g{:016x}", stable_hash(&seed)));
        if db.get_game(&id).map_err(se)?.is_none() {
            break id;
        }
        n += 1;
    };
    let fresh = gl_core::Game { id: id.clone(), tags: Vec::new(), ..current.game.clone() };
    db.split_source(source, &fresh).map_err(se)?;
    tracing::info!(game = %game, source = %source, new_game = %id, "copy split into its own game");
    Ok(id)
}
