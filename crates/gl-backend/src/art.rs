//! Decoded art: an in-memory LRU of luma images fed by a background worker, backed by a
//! persistent on-disk cache of the decoded images and a library-wide preloader.
//!
//! - `art_image` never blocks. Visible requests go to a high-priority queue (newest first, so
//!   what is on screen after a fast scroll wins); the preloader feeds a low-priority queue.
//! - The worker reads the profile blob store (or custom art), then the network. Decoded luma
//!   is stored under `<data>/cache/art/<profile>/`, keyed by game id, kind and a hash of the
//!   source bytes, so the next start skips decoding entirely.
//! - The preloader warms the disk cache for the whole library after load and after syncs.

use crate::{Ctx, Inner, util::se};
use gl_core::{Error, Game, GameId, Result, Source};
use gl_metadata::ArtOptions;
use gl_ui::backend::{ArtCandidate, ArtChoice, ArtImage, ArtKind};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::Ordering,
    },
    time::{Duration, Instant},
};

const LRU_BUDGET_BYTES: usize = 96 * 1024 * 1024;
const FAILED_RETRY: Duration = Duration::from_secs(300);
/// Upper bound for the on-disk cache; the oldest files go first.
const DISK_BUDGET_BYTES: u64 = 768 * 1024 * 1024;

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

    fn contains(&self, k: &Key) -> bool {
        self.map.contains_key(k)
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

#[derive(Default)]
struct Queues {
    /// Requested by the UI (visible). Newest first.
    high: VecDeque<(GameId, ArtKind)>,
    /// Preloader work.
    low: VecDeque<(GameId, ArtKind)>,
    preload: bool,
    closed: bool,
}

/// Queue shared with the worker thread (so the worker does not keep the profile alive).
#[derive(Default)]
pub(crate) struct Shared {
    q: Mutex<Queues>,
    cv: Condvar,
}

pub(crate) struct ArtState {
    lru: Mutex<Lru>,
    pending: Mutex<HashSet<Key>>,
    failed: Mutex<HashMap<Key, Instant>>,
    shared: Arc<Shared>,
}

impl ArtState {
    pub fn new() -> Self {
        Self {
            lru: Mutex::new(Lru::new(LRU_BUDGET_BYTES)),
            pending: Mutex::default(),
            failed: Mutex::default(),
            shared: Arc::new(Shared::default()),
        }
    }

    pub fn shared(&self) -> Arc<Shared> {
        self.shared.clone()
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
        if self.pending.lock().ok()?.insert(key) {
            let mut q = self.shared.q.lock().ok()?;
            if !q.closed {
                q.high.push_front((id.clone(), kind));
                self.shared.cv.notify_one();
            }
        }
        None
    }

    /// Ask the worker to warm the cache for the whole library (idempotent while queued).
    pub fn request_preload(&self) {
        if let Ok(mut q) = self.shared.q.lock() {
            q.preload = true;
            self.shared.cv.notify_one();
        }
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

    /// Forget every decoded image held in memory (after the disk cache was cleared).
    pub fn forget_all(&self) {
        if let Ok(mut l) = self.lru.lock() {
            *l = Lru::new(LRU_BUDGET_BYTES);
        }
        if let Ok(mut f) = self.failed.lock() {
            f.clear();
        }
        if let Ok(mut p) = self.pending.lock() {
            p.clear();
        }
    }

    pub fn close(&self) {
        if let Ok(mut q) = self.shared.q.lock() {
            q.closed = true;
            q.high.clear();
            q.low.clear();
        }
        self.shared.cv.notify_all();
    }
}

enum Job {
    Show(GameId, ArtKind),
    Warm(GameId, ArtKind),
    Preload,
}

fn next_job(sh: &Shared) -> Option<Job> {
    let mut q = sh.q.lock().ok()?;
    loop {
        if q.closed {
            return None;
        }
        if let Some((id, k)) = q.high.pop_front() {
            return Some(Job::Show(id, k));
        }
        if q.preload {
            q.preload = false;
            return Some(Job::Preload);
        }
        if let Some((id, k)) = q.low.pop_front() {
            return Some(Job::Warm(id, k));
        }
        q = sh.cv.wait(q).ok()?;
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
    let mut out = candidate_list(opts.as_ref(), &sources, kind);
    if !ctx.offline() {
        // One option per kind of libretro image: the ROM-name and title-name URLs are fallbacks
        // for the same picture, which the picker would otherwise list twice.
        for (url, label) in crate::emu::libretro_art_urls(&sources, &game.title, kind == ArtKind::Hero) {
            if !out.iter().any(|c| c.url == url || c.label == label) {
                out.push(ArtCandidate { url, label });
            }
        }
    }
    out
}

/// The fetched option the user chose for `kind`, if the current override is one.
pub(crate) fn choice_url(ctx: &Ctx, id: &GameId, kind: ArtKind) -> Option<String> {
    match get_override(ctx, id, kind)? {
        ArtOverride::Url(u) => Some(u),
        ArtOverride::File(_) => None,
    }
}

/// Decoded preview of one art option for the picker: the disk cache first, then a download.
pub(crate) fn preview(inner: &Inner, ctx: &Ctx, url: &str, kind: ArtKind) -> Option<ArtImage> {
    let dir = cache_dir(inner, ctx);
    let path = cache_file(&dir, &format!("preview:{url}"), kind);
    let s = sig(url.as_bytes());
    if let Some(img) = disk_read(&path, s) {
        return Some(img);
    }
    if ctx.offline() {
        return None;
    }
    let bytes = inner.net(ctx).raw.fetch_image(url).ok()?;
    let img = decode_art(&bytes, kind)?;
    disk_write(&path, s, &img);
    Some(img)
}

/// Decode, downscale to a sane working size and compute luma plus dominant hue.
pub(crate) fn decode_art(bytes: &[u8], kind: ArtKind) -> Option<ArtImage> {
    let img = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.decode().ok()?;
    let (mw, mh) = max_size(kind);
    let img = if img.width() > mw || img.height() > mh { img.thumbnail(mw, mh) } else { img };
    if img.width() == 0 || img.height() == 0 {
        return None;
    }
    let small = img.thumbnail(128, 128).to_rgba8();
    let hue = gl_art::dominant_hue(small.as_raw());
    // A slightly larger colour copy than the hue sample: enough for smooth colour washes.
    let col = img.thumbnail(CHROMA_MAX, CHROMA_MAX).to_rgb8();
    let chroma = gl_art::Chroma { w: col.width() as usize, h: col.height() as usize, rgb: col.into_raw() };
    let luma = img.to_luma8();
    Some(ArtImage { w: luma.width() as usize, h: luma.height() as usize, luma: luma.into_raw(), hue, chroma: Some(chroma) })
}

/// Longest side of the colour copy kept for original-colour art.
const CHROMA_MAX: u32 = 192;

fn max_size(kind: ArtKind) -> (u32, u32) {
    match kind {
        ArtKind::Hero => (1920, 1080),
        ArtKind::Cover => (480, 720),
    }
}

fn kind_name(k: ArtKind) -> &'static str {
    match k {
        ArtKind::Hero => "hero",
        ArtKind::Cover => "cover",
    }
}

// ----- disk cache ------------------------------------------------------------------------------

const MAGIC: &[u8; 4] = b"GLA2";
const HEADER: usize = 4 + 4 + 4 + 4 + 4 + 8;

/// FNV-1a over the source bytes (plus length): a cheap content signature.
pub(crate) fn sig(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h ^ (bytes.len() as u64).rotate_left(32)
}

pub(crate) fn cache_file(dir: &Path, id: &str, kind: ArtKind) -> PathBuf {
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(48).collect();
    dir.join(format!("{safe}-{:016x}-{}.ga", sig(id.as_bytes()), kind_name(kind)))
}

pub(crate) fn disk_write(path: &Path, sig: u64, img: &ArtImage) {
    let mut buf = Vec::with_capacity(HEADER + img.luma.len());
    buf.extend_from_slice(MAGIC);
    buf.extend_from_slice(&(img.w as u32).to_le_bytes());
    buf.extend_from_slice(&(img.h as u32).to_le_bytes());
    buf.extend_from_slice(&img.hue.0.to_le_bytes());
    buf.extend_from_slice(&img.hue.1.to_le_bytes());
    buf.extend_from_slice(&sig.to_le_bytes());
    buf.extend_from_slice(&img.luma);
    // Colour copy: width, height (0 when absent), then RGB bytes.
    let c = img.chroma.as_ref().filter(|c| c.is_valid());
    buf.extend_from_slice(&(c.map_or(0, |c| c.w) as u32).to_le_bytes());
    buf.extend_from_slice(&(c.map_or(0, |c| c.h) as u32).to_le_bytes());
    if let Some(c) = c {
        buf.extend_from_slice(&c.rgb);
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, &buf).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Header-only check: does a file exist for this signature?
pub(crate) fn disk_valid(path: &Path, want: u64) -> bool {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut h = [0u8; HEADER];
    f.read_exact(&mut h).is_ok() && &h[..4] == MAGIC && u64::from_le_bytes(h[20..28].try_into().unwrap()) == want
}

pub(crate) fn disk_read(path: &Path, want: u64) -> Option<ArtImage> {
    let b = std::fs::read(path).ok()?;
    if b.len() < HEADER || &b[..4] != MAGIC || u64::from_le_bytes(b[20..28].try_into().ok()?) != want {
        return None;
    }
    let w = u32::from_le_bytes(b[4..8].try_into().ok()?) as usize;
    let h = u32::from_le_bytes(b[8..12].try_into().ok()?) as usize;
    let hue = (f32::from_le_bytes(b[12..16].try_into().ok()?), f32::from_le_bytes(b[16..20].try_into().ok()?));
    let luma_end = HEADER.checked_add(w.checked_mul(h)?)?;
    let tail = b.get(luma_end..)?;
    let (cw, ch) = (u32::from_le_bytes(tail.get(0..4)?.try_into().ok()?) as usize, u32::from_le_bytes(tail.get(4..8)?.try_into().ok()?) as usize);
    let rgb = tail.get(8..)?;
    if w == 0 || h == 0 || rgb.len() != cw.checked_mul(ch)?.checked_mul(3)? {
        return None;
    }
    let chroma = (cw > 0 && ch > 0).then(|| gl_art::Chroma { w: cw, h: ch, rgb: rgb.to_vec() });
    Some(ArtImage { w, h, luma: b[HEADER..luma_end].to_vec(), hue, chroma })
}

/// Delete the oldest cache files until the directory fits `budget` bytes.
pub(crate) fn prune(dir: &Path, budget: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.0);
    for (_, len, p) in files {
        if total <= budget {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= len;
        }
    }
}

/// Decode `bytes`, or read the already-decoded copy from the disk cache.
fn decode_cached(dir: &Path, id: &str, kind: ArtKind, bytes: &[u8]) -> Option<ArtImage> {
    let path = cache_file(dir, id, kind);
    let s = sig(bytes);
    if let Some(img) = disk_read(&path, s) {
        return Some(img);
    }
    let img = decode_art(bytes, kind)?;
    disk_write(&path, s, &img);
    Some(img)
}

// ----- worker ----------------------------------------------------------------------------------

pub(crate) fn spawn_worker(inner: Arc<Inner>, ctx: Weak<Ctx>, shared: Arc<Shared>) {
    let _ = std::thread::Builder::new().name("gl-art".into()).spawn(move || {
        let mut pruned = false;
        while let Some(job) = next_job(&shared) {
            let Some(ctx) = ctx.upgrade() else { break };
            if ctx.closed.load(Ordering::Relaxed) {
                break;
            }
            let dir = cache_dir(&inner, &ctx);
            if !pruned {
                pruned = true;
                prune(&dir, DISK_BUDGET_BYTES);
            }
            match job {
                Job::Preload => preload(&ctx, &shared),
                Job::Warm(id, kind) => warm(&inner, &ctx, &dir, &id, kind),
                Job::Show(id, kind) => show(&inner, &ctx, &dir, &id, kind),
            }
            if ctx.hues_dirty.swap(false, Ordering::Relaxed) {
                let hues = ctx.hues.lock().unwrap().clone();
                let _ = ctx.db.lock().unwrap().set_setting("art.hues", &hues);
            }
        }
    });
}

pub(crate) fn cache_dir(inner: &Inner, ctx: &Ctx) -> PathBuf {
    inner.data_dir.join("cache").join("art").join(ctx.profile.id.to_string())
}

fn show(inner: &Inner, ctx: &Ctx, dir: &Path, id: &GameId, kind: ArtKind) {
    let key = (id.0.clone(), kind);
    let cached = ctx.art.lru.lock().unwrap().get(&key);
    let loaded = match cached {
        Some(img) => Some(img),
        None => load(inner, ctx, dir, id, kind).map(|i| {
            record_hue(ctx, id, kind, i.hue);
            Arc::new(i)
        }),
    };
    match loaded {
        Some(img) => {
            ctx.art.failed.lock().unwrap().remove(&key);
            ctx.art.lru.lock().unwrap().insert(key.clone(), img);
            ctx.art.pending.lock().unwrap().remove(&key);
            inner.bump_art();
        }
        None => {
            ctx.art.failed.lock().unwrap().insert(key.clone(), Instant::now());
            ctx.art.pending.lock().unwrap().remove(&key);
        }
    }
}

/// Learn the game's tint from its art. Only a changed hue bumps the library counter.
fn record_hue(ctx: &Ctx, id: &GameId, kind: ArtKind, hue: (f32, f32)) {
    let mut hues = ctx.hues.lock().unwrap();
    if (kind == ArtKind::Hero || !hues.contains_key(&id.0)) && hues.get(&id.0) != Some(&hue) {
        hues.insert(id.0.clone(), hue);
        ctx.hues_dirty.store(true, Ordering::Relaxed);
    }
}

/// Preloader step: make sure the decoded copy exists on disk (local sources only). Keeps the
/// result in memory only while the LRU is less than half full, so it never evicts what the
/// user is looking at.
fn warm(inner: &Inner, ctx: &Ctx, dir: &Path, id: &GameId, kind: ArtKind) {
    let key = (id.0.clone(), kind);
    {
        let lru = ctx.art.lru.lock().unwrap();
        if lru.contains(&key) {
            return;
        }
    }
    let Some(bytes) = local_bytes(ctx, id, kind) else { return };
    let path = cache_file(dir, &id.0, kind);
    let s = sig(&bytes);
    let hue_known = ctx.hues.lock().unwrap().contains_key(&id.0);
    if disk_valid(&path, s) && hue_known {
        return;
    }
    let Some(img) = decode_cached(dir, &id.0, kind, &bytes) else { return };
    let changed_hue = {
        let before = ctx.hues.lock().unwrap().get(&id.0).copied();
        record_hue(ctx, id, kind, img.hue);
        before != ctx.hues.lock().unwrap().get(&id.0).copied()
    };
    {
        let mut lru = ctx.art.lru.lock().unwrap();
        if lru.bytes < lru.budget / 2 {
            lru.insert(key, Arc::new(img));
        }
    }
    if changed_hue {
        inner.bump();
    }
}

/// Every game, covers first, queued for warming at low priority.
fn preload(ctx: &Ctx, shared: &Shared) {
    let ids: Vec<GameId> = {
        let db = ctx.db.lock().unwrap();
        db.list_games(&gl_store::GameFilter { hidden: gl_store::HiddenFilter::Include, sort: gl_store::GameSort::LastPlayed, ..Default::default() })
            .unwrap_or_default()
            .into_iter()
            .map(|g| g.id)
            .collect()
    };
    let mut q = shared.q.lock().unwrap();
    if q.closed {
        return;
    }
    q.low.clear();
    q.low.extend(ids.iter().map(|id| (id.clone(), ArtKind::Cover)));
    q.low.extend(ids.into_iter().map(|id| (id, ArtKind::Hero)));
}

/// Raw source bytes without touching the network: custom art, then the blob store.
fn local_bytes(ctx: &Ctx, id: &GameId, kind: ArtKind) -> Option<Vec<u8>> {
    let custom = ctx.db.lock().ok()?.get_game_with_sources(id).ok()??.game.custom_art;
    if let Some(p) = custom
        && let Ok(b) = std::fs::read(p)
    {
        return Some(b);
    }
    let key = format!("art/{}/{}", id, kind_name(kind));
    ctx.blobs.lock().ok()?.get(&key).ok().flatten()
}

fn load(inner: &Inner, ctx: &Ctx, dir: &Path, id: &GameId, kind: ArtKind) -> Option<ArtImage> {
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
        && let Some(img) = decode_cached(dir, &id.0, kind, &bytes)
    {
        return Some(img);
    }
    let blob_key = format!("art/{}/{}", id, kind_name(kind));
    let stored = ctx.blobs.lock().ok()?.get(&blob_key).ok().flatten();
    if let Some(bytes) = stored {
        if let Some(img) = decode_cached(dir, &id.0, kind, &bytes) {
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
    // ROMs: libretro-thumbnails by system + file name / cleaned title, not crowded out by the rest.
    let n = urls.len().min(5);
    urls.extend(crate::emu::libretro_art_urls(&sources, &game.title, kind == ArtKind::Hero).into_iter().map(|(u, _)| u));
    urls.dedup();
    if urls.is_empty() {
        tracing::debug!(game = %id, kind = kind_name(kind), "no art sources for game");
    }
    for url in urls.into_iter().take(n + 4) {
        let t0 = std::time::Instant::now();
        let bytes = match net.raw.fetch_image(&url) {
            Ok(b) => b,
            Err(e) => {
                tracing::debug!(game = %id, kind = kind_name(kind), url = %url, error = %e, "art fetch failed");
                continue;
            }
        };
        tracing::debug!(game = %id, kind = kind_name(kind), url = %url, bytes = bytes.len(), elapsed_ms = t0.elapsed().as_millis() as u64, "art fetched");
        if let Some(img) = decode_cached(dir, &id.0, kind, &bytes) {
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
        Arc::new(ArtImage { w: n, h: 1, luma: vec![0; n], hue: (0.0, 0.0), chroma: None })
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

    fn png(w: u32, h: u32) -> Vec<u8> {
        let im = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 7) as u8, (y * 5) as u8, 90]));
        let mut out = Vec::new();
        im.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn disk_cache_round_trips_and_checks_signature() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = png(30, 40);
        let first = decode_cached(dir.path(), "game:1", ArtKind::Cover, &bytes).unwrap();
        let path = cache_file(dir.path(), "game:1", ArtKind::Cover);
        assert!(disk_valid(&path, sig(&bytes)));
        let second = disk_read(&path, sig(&bytes)).unwrap();
        assert_eq!((first.w, first.h, &first.luma), (second.w, second.h, &second.luma));
        assert_eq!(first.hue, second.hue);
        // Different source content invalidates it.
        assert!(!disk_valid(&path, sig(&png(31, 40))));
        assert!(disk_read(&path, sig(b"other")).is_none());
        // Kinds do not collide.
        assert_ne!(path, cache_file(dir.path(), "game:1", ArtKind::Hero));
    }

    #[test]
    fn prune_removes_oldest_first() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..4 {
            std::fs::write(dir.path().join(format!("f{i}")), vec![0u8; 100]).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        prune(dir.path(), 250);
        assert!(!dir.path().join("f0").exists() && !dir.path().join("f1").exists());
        assert!(dir.path().join("f3").exists());
    }

    #[test]
    fn visible_requests_run_before_preload_newest_first() {
        let st = ArtState::new();
        {
            let mut q = st.shared.q.lock().unwrap();
            q.low.push_back((GameId::new("low"), ArtKind::Cover));
        }
        assert!(st.get_or_schedule(&GameId::new("a"), ArtKind::Cover).is_none());
        assert!(st.get_or_schedule(&GameId::new("b"), ArtKind::Cover).is_none());
        let sh = st.shared();
        let name = |j: Option<Job>| match j {
            Some(Job::Show(i, _)) => format!("show:{}", i.0),
            Some(Job::Warm(i, _)) => format!("warm:{}", i.0),
            Some(Job::Preload) => "preload".into(),
            None => "none".into(),
        };
        assert_eq!(name(next_job(&sh)), "show:b");
        assert_eq!(name(next_job(&sh)), "show:a");
        assert_eq!(name(next_job(&sh)), "warm:low");
        st.close();
        assert_eq!(name(next_job(&sh)), "none");
    }
}
