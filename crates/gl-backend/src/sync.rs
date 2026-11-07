//! Library sync: scan providers, merge, apply, then enrich with metadata.

use crate::{
    Ctx, Inner,
    util::{as_bool, as_f64, as_paths},
};
use gl_core::{DiscoveredGame, Game, ProviderConfig, ProviderId, ScanOptions, Source, SourceId};
use gl_merge::{DiscoveredBatch, MergeConfig, Overrides, SourceKey};
use gl_metadata::{LookupQuery, PlatformId, apply_metadata};
use gl_store::{GameFilter, HiddenFilter, MergeKind};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::Ordering},
};

const LOOKUP_BATCH: usize = 20;

impl Inner {
    pub(crate) fn set_status(&self, s: Option<String>) {
        *self.status.lock().unwrap() = s;
    }

    pub(crate) fn run_sync(self: &Arc<Self>, ctx: &Arc<Ctx>) {
        let mut notes: Vec<String> = Vec::new();
        let started = std::time::Instant::now();
        let _span = tracing::info_span!("sync", profile = %ctx.profile.id).entered();
        tracing::info!("sync started");
        self.scan_and_merge(ctx, &mut notes);
        if !ctx.closed.load(Ordering::Relaxed) {
            self.enrich(ctx, &mut notes);
        }
        for n in &notes {
            tracing::warn!(note = %n, "sync note");
        }
        tracing::info!(notes = notes.len(), elapsed_ms = started.elapsed().as_millis() as u64, "sync finished");
        *self.sync_notes.lock().unwrap() = notes;
        ctx.art.request_preload();
        self.set_status(None);
        self.bump();
    }

    fn scan_and_merge(&self, ctx: &Arc<Ctx>, notes: &mut Vec<String>) {
        let depth = ctx.setting("library.scan_depth").and_then(|v| as_f64(&v)).map(|d| d as usize).unwrap_or(3);
        let offline = ctx.offline();
        if offline {
            notes.push("Offline mode: owned-game lists and metadata were skipped".into());
        }
        let mut batches: Vec<DiscoveredBatch> = Vec::new();
        let mut scanned_ok: HashSet<ProviderId> = HashSet::new();
        let mut account_batches: Vec<DiscoveredBatch> = Vec::new();
        // (provider, external id) listed by a linked account and not known locally.
        let mut account_keys: HashSet<(ProviderId, String)> = HashSet::new();
        // (provider, external id) listed by a linked account that is also known locally.
        let mut absorbed: HashSet<(ProviderId, String)> = HashSet::new();

        let linked_providers: HashSet<String> =
            self.linked_rows(ctx).into_iter().map(|a| a.provider.as_str().to_string()).collect();
        for p in self.cfg.registry.all() {
            if ctx.closed.load(Ordering::Relaxed) {
                return;
            }
            let pid = p.id();
            if pid.as_str() == ProviderId::MANUAL {
                continue;
            }
            let is_emu = pid.as_str() == gl_providers::EMU_ID;
            let explicit = ctx.setting(&format!("stores.{pid}.enabled")).and_then(|v| as_bool(&v));
            if explicit == Some(false) {
                continue;
            }
            // Profiles are a hard isolation boundary: a store is only scanned (locally or by account) when
            // this profile connected it or opted in to its local scan. Emulators follow their own config.
            let has_folders = ctx
                .setting(&format!("stores.{pid}.folders"))
                .map(|v| !as_paths(&v).is_empty())
                .unwrap_or(false);
            let local_ok = is_emu || explicit == Some(true) || has_folders || self.store_connected(ctx, &pid);
            let has_linked = linked_providers.contains(pid.as_str());
            if !local_ok && !has_linked {
                continue;
            }
            // Emulator config lives in the profile settings (`emu.config`; legacy `stores.emu.profiles`).
            let p: std::sync::Arc<dyn gl_core::Provider> = if pid.as_str() == gl_providers::EMU_ID {
                match crate::emu::load_config(ctx) {
                    Ok(cfg) => std::sync::Arc::new(gl_providers::EmulatorProvider::with_config(cfg)),
                    Err(e) => {
                        notes.push(format!("{}: {e}", p.name()));
                        p
                    }
                }
            } else {
                p
            };
            self.set_status(Some(format!("Syncing {}...", p.name())));
            let opts = ScanOptions {
                extra_dirs: ctx.setting(&format!("stores.{pid}.folders")).map(|v| as_paths(&v)).unwrap_or_default(),
                max_depth: Some(depth),
            };
            let t0 = std::time::Instant::now();
            let mut items = if !local_ok {
                Vec::new()
            } else {
                match p.scan_installed(&opts) {
                    Ok(v) => {
                        tracing::info!(provider = %pid, found = v.len(), elapsed_ms = t0.elapsed().as_millis() as u64, "provider scan");
                        scanned_ok.insert(pid.clone());
                        v
                    }
                    Err(e) => {
                        tracing::error!(provider = %pid, error = %e, elapsed_ms = t0.elapsed().as_millis() as u64, "provider scan failed");
                        notes.push(format!("{}: {e}", p.name()));
                        Vec::new()
                    }
                }
            };
            let cfg = if offline { None } else { self.provider_config(ctx, &pid) };
            if let Some(cfg) = cfg {
                let t1 = std::time::Instant::now();
                match p.list_owned(&cfg) {
                    Ok(owned) => {
                        tracing::info!(provider = %pid, owned = owned.len(), elapsed_ms = t1.elapsed().as_millis() as u64, "provider owned-games list");
                        items = combine(items, owned)
                    }
                    Err(gl_core::Error::Unsupported(_)) => {}
                    Err(e) => {
                        tracing::error!(provider = %pid, error = %e, "provider owned-games list failed");
                        notes.push(format!("{} library: {e}", p.name()))
                    }
                }
            }
            // Linked accounts: owned games per account. A game already known from the local scan (or the
            // legacy key) only enriches that entry, so one install never shows up as two copies.
            if !offline {
                for (acct_id, res) in self.fetch_linked_owned(ctx, pid.as_str()) {
                    match &res {
                        Ok(v) => tracing::info!(provider = %pid, account = %acct_id, owned = v.len(), "linked account sync"),
                        Err(e) => tracing::error!(provider = %pid, account = %acct_id, error = %e, "linked account sync failed"),
                    }
                    self.record_account_sync(ctx, pid.as_str(), &acct_id, &res.as_ref().map(Vec::len).map_err(clone_err));
                    match res {
                        Ok(owned) => {
                            let known: HashSet<&str> = items.iter().map(|g| g.external_id.as_str()).collect();
                            let (dup, fresh): (Vec<_>, Vec<_>) = owned.into_iter().partition(|o| known.contains(o.external_id.as_str()));
                            for d in &dup {
                                absorbed.insert((pid.clone(), d.external_id.clone()));
                            }
                            items = combine(items, dup);
                            let fresh = dedupe(fresh);
                            for f in &fresh {
                                account_keys.insert((pid.clone(), f.external_id.clone()));
                            }
                            account_batches.push(DiscoveredBatch { provider: pid.clone(), account: Some(acct_id), items: fresh });
                        }
                        Err(e) => notes.push(format!("{} account: {}", p.name(), crate::linking::describe_error(&e))),
                    }
                }
            }
            batches.push(DiscoveredBatch { provider: pid, account: None, items: dedupe(items) });
        }
        batches.extend(account_batches);

        // User library folders: one game per subfolder.
        let folders = ctx.setting("library.folders").map(|v| as_paths(&v)).unwrap_or_default();
        let manual = ProviderId::new(ProviderId::MANUAL);
        if !folders.is_empty() {
            self.set_status(Some("Scanning library folders...".into()));
            let items = gl_providers::scan_for_executables(&folders, depth);
            scanned_ok.insert(manual.clone());
            batches.push(DiscoveredBatch { provider: manual, account: None, items: dedupe(items) });
        } else if self.cfg.registry.get(&manual).is_some() {
            // No folders configured: manual entries stay as they are.
        }

        self.set_status(Some("Merging library...".into()));
        let snapshot = {
            let db = ctx.db.lock().unwrap();
            let games = db.list_games(&GameFilter { hidden: HiddenFilter::Include, ..Default::default() });
            let sources = db.all_sources();
            let mo = db.list_merge_overrides();
            match (games, sources, mo) {
                (Ok(g), Ok(s), Ok(m)) => Some((g, s, m)),
                _ => None,
            }
        };
        let Some((games, sources, merge_rows)) = snapshot else {
            notes.push("Could not read the library".into());
            return;
        };

        let mut overrides = Overrides::default();
        let by_id: HashMap<&SourceId, &Source> = sources.iter().map(|s| (&s.id, s)).collect();
        for m in &merge_rows {
            let (Some(a), Some(b)) = (by_id.get(&m.a), by_id.get(&m.b)) else { continue };
            match m.kind {
                MergeKind::Split => {
                    overrides.split.push(SourceKey::of(a));
                    overrides.split.push(SourceKey::of(b));
                }
                MergeKind::Merge => overrides.merge(SourceKey::of(b), a.game_id.clone()),
            }
        }

        let plan = gl_merge::plan(&games, &sources, &batches, &overrides, &MergeConfig::default());

        let existing: HashMap<SourceKey, &Source> = sources.iter().map(|s| (SourceKey::of(s), s)).collect();
        let new_games: Vec<Game> = plan
            .new_games
            .iter()
            .map(|n| Game {
                id: n.game_id.clone(),
                title: n.title.clone(),
                release_year: n.release_year,
                igdb_id: n.igdb_id,
                ..Default::default()
            })
            .collect();
        let mut seen: HashSet<SourceKey> = HashSet::new();
        let mut upserts: Vec<Source> = Vec::with_capacity(plan.attachments.len());
        for a in &plan.attachments {
            let d = &a.discovered;
            let old = existing.get(&a.key);
            seen.insert(a.key.clone());
            upserts.push(Source {
                id: old.map(|o| o.id.clone()).unwrap_or_else(|| gl_merge::source_id_for(&a.key)),
                game_id: a.game_id.clone(),
                provider: a.key.provider.clone(),
                account: a.key.account.clone(),
                external_id: a.key.external_id.clone(),
                install_path: d.install_path.clone().or_else(|| old.and_then(|o| o.install_path.clone())),
                installed: d.installed,
                launch: d.launch.clone(),
                playtime_secs: d.playtime_secs.unwrap_or(old.map(|o| o.playtime_secs).unwrap_or(0)),
                last_played: d.last_played.or(old.and_then(|o| o.last_played)),
                size_bytes: d.size_bytes.or(old.and_then(|o| o.size_bytes)),
                art_url: d.art_url.clone().or_else(|| old.and_then(|o| o.art_url.clone())),
            });
        }
        // Installed sources that a successful scan no longer reports are marked not installed. When a linked
        // account lists the same game, its account copy represents it instead, so the local row is dropped.
        let mut deletes: Vec<SourceId> = Vec::new();
        for s in &sources {
            let pk = (s.provider.clone(), s.external_id.clone());
            if s.installed && scanned_ok.contains(&s.provider) && !seen.contains(&SourceKey::of(s)) {
                if s.account.is_none() && account_keys.contains(&pk) {
                    deletes.push(s.id.clone());
                } else {
                    let mut gone = s.clone();
                    gone.installed = false;
                    upserts.push(gone);
                }
            } else if !s.installed && s.account.is_none() && account_keys.contains(&pk) {
                deletes.push(s.id.clone());
            } else if !s.installed && s.account.is_some() && absorbed.contains(&pk) {
                // Now installed locally: the uninstalled account copy is redundant.
                deletes.push(s.id.clone());
            }
        }

        let applied = {
            let mut db = ctx.db.lock().unwrap();
            let upserted: HashSet<&SourceId> = upserts.iter().map(|u| &u.id).collect();
            deletes.retain(|d| !upserted.contains(d));
            db.upsert_games(&new_games).and_then(|_| db.upsert_sources(&upserts)).and_then(|_| {
                for d in &deletes {
                    db.delete_source(d)?;
                }
                Ok(())
            })
        };
        match &applied {
            Ok(_) => tracing::info!(new_games = new_games.len(), upserted_sources = upserts.len(), removed_sources = deletes.len(), "library merged"),
            Err(e) => tracing::error!(error = %e, "could not save the library"),
        }
        if let Err(e) = applied {
            notes.push(format!("Could not save the library: {e}"));
            return;
        }
        crate::extras::stamp_added(ctx, gl_ui::backend::now_unix());

        // Fuzzy matches are only suggestions.
        let sugg: Vec<_> = plan
            .suggestions
            .iter()
            .map(|s| {
                json!({
                    "game": s.game_id.as_str(), "title": s.title,
                    "candidate": s.candidate.as_str(), "candidate_title": s.candidate_title,
                    "score": s.score,
                })
            })
            .collect();
        let _ = ctx.db.lock().unwrap().set_setting("merge.suggestions", &sugg);
        self.bump();
    }

    /// True when this profile has a connected (not unlinked) account row for the store.
    fn store_connected(&self, ctx: &Ctx, pid: &ProviderId) -> bool {
        let db = ctx.db.lock().unwrap();
        db.list_accounts().unwrap_or_default().iter().any(|a| {
            a.provider == *pid
                && !crate::linking::is_linked(a)
                && a.config.get("connected").and_then(|v| v.as_bool()) != Some(false)
        })
    }

    /// Account configuration for owned-game listing, only when the user connected the provider.
    fn provider_config(&self, ctx: &Ctx, pid: &ProviderId) -> Option<ProviderConfig> {
        let acct = {
            let db = ctx.db.lock().unwrap();
            db.list_accounts().ok()?.into_iter().find(|a| a.provider == *pid && !crate::linking::is_linked(a))?
        };
        if acct.config.get("connected").and_then(|v| v.as_bool()) == Some(false) {
            return None;
        }
        let account = ctx
            .setting_str(&format!("stores.{pid}.account"))
            .filter(|s| !s.is_empty())
            .or_else(|| acct.config.get("account").and_then(|v| v.as_str()).map(str::to_string))
            .or(Some(acct.name.clone()).filter(|n| n != "default"));
        let api_key = self.secrets.get(&ctx.secret_name(&format!("stores.{pid}.api_key"))).filter(|s| !s.is_empty());
        let mut options = std::collections::BTreeMap::new();
        if let Some(p) = ctx.setting_str(&format!("stores.{pid}.legendary_path")).filter(|s| !s.is_empty()) {
            options.insert("legendary_path".to_string(), p);
        } else if let Some(p) = self.managed_legendary().filter(|_| pid.as_str() == "epic") {
            options.insert("legendary_path".to_string(), p.to_string_lossy().into_owned());
        }
        Some(ProviderConfig { account, api_key, options })
    }

    fn enrich(&self, ctx: &Arc<Ctx>, notes: &mut Vec<String>) {
        self.enrich_igdb(ctx, notes);
        if !ctx.closed.load(Ordering::Relaxed) {
            self.enrich_steam(ctx, notes);
        }
    }

    fn enrich_igdb(&self, ctx: &Arc<Ctx>, notes: &mut Vec<String>) {
        let net = self.net(ctx);
        if !net.has_meta {
            return;
        }
        let pending: Vec<(Game, Vec<Source>)> = {
            let db = ctx.db.lock().unwrap();
            let Ok(games) = db.list_games(&GameFilter { hidden: HiddenFilter::Include, ..Default::default() }) else {
                return;
            };
            let Ok(sources) = db.all_sources() else { return };
            let mut by_game: HashMap<String, Vec<Source>> = HashMap::new();
            for s in sources {
                by_game.entry(s.game_id.0.clone()).or_default().push(s);
            }
            games
                .into_iter()
                .filter(|g| g.igdb_id.is_none())
                .map(|g| {
                    let s = by_game.remove(&g.id.0).unwrap_or_default();
                    (g, s)
                })
                .collect()
        };
        for chunk in pending.chunks(LOOKUP_BATCH) {
            if ctx.closed.load(Ordering::Relaxed) {
                return;
            }
            self.set_status(Some("Fetching game info...".into()));
            let queries: Vec<LookupQuery> = chunk
                .iter()
                .map(|(g, srcs)| LookupQuery {
                    title: g.title.clone(),
                    year: g.release_year,
                    platform_ids: srcs
                        .iter()
                        .filter(|s| s.provider.as_str() == ProviderId::STEAM)
                        .map(|s| PlatformId { provider: "steam".into(), id: s.external_id.clone() })
                        .chain(srcs.iter().filter_map(|s| crate::emu::platform_hint(s)))
                        .collect(),
                })
                .collect();
            let results = match net.meta.lookup(&queries) {
                Ok(r) if r.len() == chunk.len() => r,
                Ok(_) => continue,
                Err(e) => {
                    tracing::error!(error = %e, "metadata lookup failed");
                    notes.push(format!("Metadata: {e}"));
                    return;
                }
            };
            tracing::debug!(games = chunk.len(), hits = results.iter().flatten().count(), "metadata lookup batch");
            let mut changed = false;
            let mut extras = Vec::new();
            {
                let db = ctx.db.lock().unwrap();
                for ((game, _), meta) in chunk.iter().zip(results) {
                    let Some(meta) = meta else { continue };
                    let mut g = game.clone();
                    apply_metadata(&mut g, &meta);
                    extras.push((game.id.clone(), crate::extras::from_igdb(&meta)));
                    if g != *game && db.fill_game_details(&g).is_ok() {
                        changed = true;
                    }
                }
            }
            // (After the lock is released: filling takes it again.)
            for (id, fields) in extras {
                changed |= crate::extras::fill_info(ctx, &id, fields);
            }
            if changed {
                self.bump();
            }
        }
    }
}

/// Merge an owned-games listing into installed results: installed entries win, playtime takes the max.
pub(crate) fn combine(installed: Vec<DiscoveredGame>, owned: Vec<DiscoveredGame>) -> Vec<DiscoveredGame> {
    let mut out = installed;
    let index: HashMap<String, usize> = out.iter().enumerate().map(|(i, g)| (g.external_id.clone(), i)).collect();
    for o in owned {
        match index.get(&o.external_id) {
            Some(&i) => {
                let g = &mut out[i];
                g.playtime_secs = g.playtime_secs.max(o.playtime_secs);
                g.last_played = g.last_played.max(o.last_played);
                if g.art_url.is_none() {
                    g.art_url = o.art_url;
                }
                for x in o.xrefs {
                    if !g.xrefs.contains(&x) {
                        g.xrefs.push(x);
                    }
                }
            }
            None => out.push(o),
        }
    }
    out
}

fn clone_err(e: &gl_core::Error) -> gl_core::Error {
    use gl_core::Error as E;
    match e {
        E::NotFound(m) => E::NotFound(m.clone()),
        E::Unsupported(m) => E::Unsupported(m.clone()),
        E::Auth(m) => E::Auth(m.clone()),
        E::Io(m) => E::Io(m.clone()),
        E::Other(m) => E::Other(m.clone()),
    }
}

fn dedupe(items: Vec<DiscoveredGame>) -> Vec<DiscoveredGame> {
    let mut seen = HashSet::new();
    items.into_iter().filter(|g| seen.insert(g.external_id.clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gl_core::LaunchSpec;

    fn dg(id: &str, installed: bool, play: Option<u64>) -> DiscoveredGame {
        DiscoveredGame {
            external_id: id.into(),
            title: id.into(),
            install_path: None,
            installed,
            launch: LaunchSpec::Uri(format!("x://{id}")),
            playtime_secs: play,
            last_played: None,
            size_bytes: None,
            art_url: None,
            xrefs: vec![],
        }
    }

    #[test]
    fn combine_prefers_installed_and_max_playtime() {
        let out = combine(vec![dg("1", true, None)], vec![dg("1", false, Some(50)), dg("2", false, Some(5))]);
        assert_eq!(out.len(), 2);
        assert!(out[0].installed);
        assert_eq!(out[0].playtime_secs, Some(50));
        assert!(!out[1].installed);
    }
}
