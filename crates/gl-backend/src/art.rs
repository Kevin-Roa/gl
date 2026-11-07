//! Decoded art: an in-memory LRU of luma images fed by a background worker.
//! `art_image` never blocks; the worker reads the profile blob store first, then the network.

use crate::{Ctx, Inner, util::se};
use gl_core::{Error, Game, GameId, Result, Source};
use gl_metadata::ArtOptions;
use gl_ui::backend::{ArtCandidate, ArtChoice, ArtImage, ArtKind};
use serde_json::json;
use std::{
    path::PathBuf,
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc, Mutex, Weak,
        atomic::Ordering,
        mpsc::{Receiver, Sender},
    },
    time::{Duration, Instant},
};

const LRU_BUDGET_BYTES: usize = 96 * 1024 * 1024;
const FAILED_RETRY: Duration = Duration::from_secs(300);

type Key = (String, ArtKind);

struct Lru {
    budget: usize,
    map: HashMap<Key, Arc<ArtImage>>,
    order: VecDeque<Key>,
    bytes: usize,
}

impl Lru {
    fn new(budget: usize) -> Self {
        Self { budget, map: HashMap::new(), order: VecDeque::new(), bytes: 0 }
    }

    fn get(&mut self, k: &Key) -> Option<Arc<ArtImage>> {
        let v = self.map.get(k)?.clone();
        if self.order.back() != Some(k) {
            self.order.retain(|x| x != k);
            self.order.push_back(k.clone());
        }
        Some(v)
    }

    fn remove(&mut self, k: &Key) {
        if let Some(old) = self.map.remove(k) {
            self.bytes -= old.luma.len();
            self.order.retain(|x| x != k);
        }
    }

    fn insert(&mut self, k: Key, v: Arc<ArtImage>) {
        if let Some(old) = self.map.insert(k.clone(), v.clone()) {
            self.bytes -= old.luma.len();
            self.order.retain(|x| *x != k);
        }
        self.bytes += v.luma.len();
        self.order.push_back(k);
        while self.bytes > self.budget && self.order.len() > 1 {
            if let Some(old) = self.order.pop_front()
                && let Some(img) = self.map.remove(&old)
            {
                self.bytes -= img.luma.len();
            }
        }
    }
}

pub(crate) struct ArtState {
    lru: Mutex<Lru>,
    pending: Mutex<HashSet<Key>>,
    failed: Mutex<HashMap<Key, Instant>>,
    tx: Mutex<Option<Sender<(GameId, ArtKind)>>>,
}

impl ArtState {
    pub fn new(tx: Sender<(GameId, ArtKind)>) -> Self {
        Self {
            lru: Mutex::new(Lru::new(LRU_BUDGET_BYTES)),
            pending: Mutex::default(),
            failed: Mutex::default(),
            tx: Mutex::new(Some(tx)),
        }
    }

    pub fn get_or_schedule(&self, id: &GameId, kind: ArtKind) -> Option<Arc<ArtImage>> {
        let key = (id.0.clone(), kind);
        if let Some(img) = self.lru.lock().ok()?.get(&key) {
            return Some(img);
        }
        if let Some(t) = self.failed.lock().ok()?.get(&key)
            && t.elapsed() < FAILED_RETRY
        {
            return None;
        }
        if self.pending.lock().ok()?.insert(key)
            && let Some(tx) = self.tx.lock().ok()?.as_ref()
        {
            let _ = tx.send((id.clone(), kind));
        }
        None
    }

    pub fn close(&self) {
        *self.tx.lock().unwrap() = None;
    }

    /// Drop everything cached for this art so the next request reloads it (after an override changes).
    pub fn forget(&self, id: &GameId, kind: ArtKind) {
        let key = (id.0.clone(), kind);
        if let Ok(mut l) = self.lru.lock() {
            l.remove(&key);
        }
        if let Ok(mut f) = self.failed.lock() {
            f.remove(&key);
        }
        if let Ok(mut p) = self.pending.lock() {
            p.remove(&key);
        }
    }
}

/// A user-chosen image for one art kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ArtOverride {
    File(PathBuf),
    Url(String),
}

fn override_setting(id: &GameId, kind: ArtKind) -> String {
    format!("game.{id}.art.{}", kind_name(kind))
}

fn override_blob(id: &GameId, kind: ArtKind) -> String {
    format!("art-override/{id}/{}", kind_name(kind))
}

pub(crate) fn get_override(ctx: &Ctx, id: &GameId, kind: ArtKind) -> Option<ArtOverride> {
    let v: serde_json::Value = ctx.db.lock().ok()?.get_setting(&override_setting(id, kind)).ok().flatten()?;
    match v.get("kind")?.as_str()? {
        "file" => Some(ArtOverride::File(PathBuf::from(v.get("path")?.as_str()?))),
        "url" => Some(ArtOverride::Url(v.get("url")?.as_str()?.to_string())),
        _ => None,
    }
}

fn save_override(ctx: &Ctx, id: &GameId, kind: ArtKind, o: Option<&ArtOverride>) -> Result<()> {
    let key = override_setting(id, kind);
    let db = ctx.db.lock().unwrap();
    match o {
        None => db.delete_setting(&key).map(|_| ()).map_err(se),
        Some(ArtOverride::File(p)) => db.set_setting(&key, &json!({"kind": "file", "path": p.display().to_string()})).map_err(se),
        Some(ArtOverride::Url(u)) => db.set_setting(&key, &json!({"kind": "url", "url": u})).map_err(se),
    }
}

/// Apply a user choice for cover or hero art. Downloads and validates before saving anything.
pub(crate) fn set_art(inner: &Inner, ctx: &Ctx, id: &GameId, kind: ArtKind, choice: ArtChoice) -> Result<()> {
    match choice {
        ArtChoice::Reset => {
            save_override(ctx, id, kind, None)?;
            if let Ok(mut b) = ctx.blobs.lock() {
                let _ = b.remove(&override_blob(id, kind));
            }
        }
        ArtChoice::File(p) => {
            let bytes = std::fs::read(&p).map_err(|e| Error::Io(format!("Could not read {}: {e}", p.display())))?;
            if decode_art(&bytes, kind).is_none() {
                return Err(Error::Other("That file is not an image gl can read (use PNG, JPEG or WebP)".into()));
            }
            save_override(ctx, id, kind, Some(&ArtOverride::File(p)))?;
        }
        ArtChoice::Url(u) => {
            if ctx.offline() {
                return Err(Error::Other("Offline mode is on, so the image cannot be downloaded".into()));
            }
            let net = inner.net(ctx);
            let bytes = net.raw.fetch_image(&u).map_err(|e| Error::Other(format!("Could not download that image: {e}")))?;
            if decode_art(&bytes, kind).is_none() {
                return Err(Error::Other("That download is not an image gl can read".into()));
            }
            if let Ok(mut b) = ctx.blobs.lock() {
                let _ = b.put(&override_blob(id, kind), &bytes);
            }
            save_override(ctx, id, kind, Some(&ArtOverride::Url(u)))?;
        }
    }
    ctx.art.forget(id, kind);
    inner.bump();
    Ok(())
}

/// Fixed Steam CDN art for a Steam copy; works without any metadata service.
pub(crate) fn steam_art_urls(sources: &[Source], kind: ArtKind) -> Vec<(String, String)> {
    const CDN: &str = "https://cdn.cloudflare.steamstatic.com/steam/apps";
    let mut out = Vec::new();
    for s in sources.iter().filter(|s| s.provider.as_str() == gl_core::ProviderId::STEAM) {
        let a = &s.external_id;
        if a.is_empty() || !a.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let names: &[(&str, &str)] = match kind {
            ArtKind::Hero => &[("library_hero.jpg", "Steam library hero"), ("page_bg_raw.jpg", "Steam page background"), ("header.jpg", "Steam header")],
            ArtKind::Cover => &[("library_600x900_2x.jpg", "Steam library cover"), ("library_600x900.jpg", "Steam cover (small)"), ("header.jpg", "Steam header")],
        };
        out.extend(names.iter().map(|(f, l)| (format!("{CDN}/{a}/{f}"), l.to_string())));
    }
    out
}

/// Every art option for `kind`, best first, without duplicates.
pub(crate) fn candidate_list(opts: Option<&ArtOptions>, sources: &[Source], kind: ArtKind) -> Vec<ArtCandidate> {
    let mut out: Vec<ArtCandidate> = Vec::new();
    let mut push = |url: String, label: String| {
        if !url.is_empty() && !out.iter().any(|c| c.url == url) {
            out.push(ArtCandidate { url, label });
        }
    };
    if let Some(o) = opts {
        let lists: [(&[String], &str); 2] = match kind {
            ArtKind::Hero => [(&o.heroes, "Hero"), (&o.screenshots, "Screenshot")],
            ArtKind::Cover => [(&o.grids, "Cover"), (&o.heroes, "Hero")],
        };
        for (list, name) in lists {
            for (i, u) in list.iter().take(8).enumerate() {
                push(u.clone(), format!("{name} {}", i + 1));
            }
        }
    }
    for (u, l) in steam_art_urls(sources, kind) {
        push(u, l);
    }
    for s in sources {
        if let Some(u) = &s.art_url {
            push(u.clone(), format!("{} art", s.provider.as_str()));
        }
    }
    out
}

pub(crate) fn candidates(inner: &Inner, ctx: &Ctx, id: &GameId, kind: ArtKind) -> Vec<ArtCandidate> {
    let Some((game, sources)) = ctx.db.lock().ok().and_then(|db| db.get_game_with_sources(id).ok().flatten()).map(|g| (g.game, g.sources)) else {
        return Vec::new();
    };
    let opts = if ctx.offline() {
        None
    } else {
        let net = inner.net(ctx);
        game.igdb_id.filter(|_| net.has_meta).and_then(|igdb| net.meta.art(igdb).ok())
    };
    candidate_list(opts.as_ref(), &sources, kind)
}

/// Decode, downscale to a sane working size and compute luma plus dominant hue.
pub(crate) fn decode_art(bytes: &[u8], kind: ArtKind) -> Option<ArtImage> {
    let img = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.decode().ok()?;
    let (mw, mh) = match kind {
        ArtKind::Hero => (1920, 1080),
        ArtKind::Cover => (640, 960),
    };
    let img = if img.width() > mw || img.height() > mh { img.thumbnail(mw, mh) } else { img };
    if img.width() == 0 || img.height() == 0 {
        return None;
    }
    let small = img.thumbnail(128, 128).to_rgba8();
    let hue = gl_art::dominant_hue(small.as_raw());
    let luma = img.to_luma8();
    Some(ArtImage { w: luma.width() as usize, h: luma.height() as usize, luma: luma.into_raw(), hue })
}

fn kind_name(k: ArtKind) -> &'static str {
    match k {
        ArtKind::Hero => "hero",
        ArtKind::Cover => "cover",
    }
}

pub(crate) fn spawn_worker(inner: Arc<Inner>, ctx: Weak<Ctx>, rx: Receiver<(GameId, ArtKind)>) {
    let _ = std::thread::Builder::new().name("gl-art".into()).spawn(move || {
        while let Ok((id, kind)) = rx.recv() {
            let Some(ctx) = ctx.upgrade() else { break };
            if ctx.closed.load(Ordering::Relaxed) {
                break;
            }
            let key = (id.0.clone(), kind);
            match load(&inner, &ctx, &id, kind) {
                Some(img) => {
                    ctx.art.failed.lock().unwrap().remove(&key);
                    {
                        let mut hues = ctx.hues.lock().unwrap();
                        if kind == ArtKind::Hero || !hues.contains_key(&id.0) {
                            hues.insert(id.0.clone(), img.hue);
                            ctx.hues_dirty.store(true, Ordering::Relaxed);
                        }
                    }
                    ctx.art.lru.lock().unwrap().insert(key.clone(), Arc::new(img));
                    ctx.art.pending.lock().unwrap().remove(&key);
                    inner.bump();
                }
                None => {
                    ctx.art.failed.lock().unwrap().insert(key.clone(), Instant::now());
                    ctx.art.pending.lock().unwrap().remove(&key);
                }
            }
            if ctx.hues_dirty.swap(false, Ordering::Relaxed) {
                let hues = ctx.hues.lock().unwrap().clone();
                let _ = ctx.db.lock().unwrap().set_setting("art.hues", &hues);
            }
        }
    });
}

fn load(inner: &Inner, ctx: &Ctx, id: &GameId, kind: ArtKind) -> Option<ArtImage> {
    let (game, sources): (Game, Vec<Source>) = {
        let db = ctx.db.lock().ok()?;
        let g = db.get_game_with_sources(id).ok()??;
        (g.game, g.sources)
    };
    // 1. The user's choice for this specific kind (cover and hero are independent).
    match get_override(ctx, id, kind) {
        Some(ArtOverride::File(p)) => {
            if let Ok(bytes) = std::fs::read(&p)
                && let Some(img) = decode_art(&bytes, kind)
            {
                return Some(img);
            }
        }
        Some(ArtOverride::Url(u)) => {
            let blob = override_blob(id, kind);
            let stored = ctx.blobs.lock().ok()?.get(&blob).ok().flatten();
            if let Some(img) = stored.and_then(|b| decode_art(&b, kind)) {
                return Some(img);
            }
            // The cached copy was evicted: fetch it again.
            if !ctx.offline()
                && let Ok(bytes) = inner.net(ctx).raw.fetch_image(&u)
                && let Some(img) = decode_art(&bytes, kind)
            {
                if let Ok(mut b) = ctx.blobs.lock() {
                    let _ = b.put(&blob, &bytes);
                }
                return Some(img);
            }
        }
        None => {}
    }
    // 2. Legacy single custom image (applies to both kinds).
    if let Some(p) = &game.custom_art
        && let Ok(bytes) = std::fs::read(p)
        && let Some(img) = decode_art(&bytes, kind)
    {
        return Some(img);
    }
    let blob_key = format!("art/{}/{}", id, kind_name(kind));
    let stored = ctx.blobs.lock().ok()?.get(&blob_key).ok().flatten();
    if let Some(bytes) = stored {
        if let Some(img) = decode_art(&bytes, kind) {
            return Some(img);
        }
        let _ = ctx.blobs.lock().ok()?.remove(&blob_key);
    }
    // Network (offline-tolerant: every failure just yields None). Offline mode serves the cache only.
    if ctx.offline() {
        return None;
    }
    let net = inner.net(ctx);
    let mut urls: Vec<String> = Vec::new();
    if net.has_meta
        && let Some(igdb) = game.igdb_id
        && let Ok(opts) = net.meta.art(igdb)
    {
        let list = match kind {
            ArtKind::Hero => [&opts.heroes, &opts.screenshots],
            ArtKind::Cover => [&opts.grids, &opts.heroes],
        };
        for l in list {
            urls.extend(l.iter().take(1).cloned());
        }
    }
    urls.extend(steam_art_urls(&sources, kind).into_iter().map(|(u, _)| u));
    urls.extend(sources.iter().filter_map(|s| s.art_url.clone()));
    urls.dedup();
    for url in urls.into_iter().take(5) {
        let Ok(bytes) = net.raw.fetch_image(&url) else { continue };
        if let Some(img) = decode_art(&bytes, kind) {
            if let Ok(mut b) = ctx.blobs.lock() {
                let _ = b.put(&blob_key, &bytes);
            }
            return Some(img);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(n: usize) -> Arc<ArtImage> {
        Arc::new(ArtImage { w: n, h: 1, luma: vec![0; n], hue: (0.0, 0.0) })
    }

    #[test]
    fn lru_evicts_least_recently_used_by_bytes() {
        let mut l = Lru::new(100);
        let k = |s: &str| (s.to_string(), ArtKind::Hero);
        l.insert(k("a"), img(40));
        l.insert(k("b"), img(40));
        assert!(l.get(&k("a")).is_some());
        l.insert(k("c"), img(40));
        assert!(l.get(&k("b")).is_none());
        assert!(l.get(&k("a")).is_some() && l.get(&k("c")).is_some());
        assert_eq!(l.bytes, 80);
    }

    #[test]
    fn decode_rejects_garbage() {
        assert!(decode_art(b"not an image", ArtKind::Cover).is_none());
    }
}
