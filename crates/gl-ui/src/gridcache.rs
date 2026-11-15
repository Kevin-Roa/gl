//! Cache of processed (quantized/dithered) art grids, so covers are never decoded, cropped or
//! dithered on the UI thread while scrolling, and survive restarts and profile switches.
//!
//! - `get` is non-blocking: an in-memory LRU lookup. A miss queues work for a background
//!   thread and returns `None`; `done()` ticks when something finished so the UI can repaint.
//! - Grids are persisted per profile under the backend's art cache dir, keyed by game id,
//!   variant, grid size, mask and light/dark. Real-art grids carry a content signature of the
//!   source image: a grid read from disk is shown immediately and verified in the background
//!   once the real image arrives (recomputed only when the art changed).
//! - After `set_dir`, the directory is read back into memory in the background, so the
//!   previous session's covers are on screen from the first frame.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use gl_art::{Dither, GenParams, Generator, LevelGrid, Mask, Quant};

use crate::{
    art::{fit_for, real_grid},
    backend::ArtImage,
};

const MEM_ENTRIES: usize = 6000;
const PREFETCH_BYTES: usize = 48 * 1024 * 1024;
const DISK_BUDGET: u64 = 256 * 1024 * 1024;
const MAGIC: &[u8; 4] = b"GLG2";

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct GridKey {
    pub id: String,
    pub variant: u32,
    pub gw: u32,
    pub gh: u32,
    pub mask: Mask,
    /// Light theme inverts luma for real art.
    pub light: bool,
    /// Real art (true) or the generated landscape (false).
    pub real: bool,
    /// Dither pattern and tone count (`Dither::Off` as the pattern for flat banded levels).
    pub dither: Quant,
    /// Palette-banded levels (true) or smooth tone (real art only).
    pub banded: bool,
    /// Tinted with the game's palette (true) or in the artwork's original colours (real art only).
    pub tint: bool,
}

fn mask_code(m: Mask) -> u8 {
    match m {
        Mask::None => 0,
        Mask::Left => 1,
        Mask::Bottom => 2,
        Mask::Dim => 3,
        Mask::Tv => 4,
        Mask::Cover => 5,
        Mask::Shot => 6,
        Mask::Page => 7,
    }
}

fn mask_from(c: u8) -> Option<Mask> {
    Some(match c {
        0 => Mask::None,
        1 => Mask::Left,
        2 => Mask::Bottom,
        3 => Mask::Dim,
        4 => Mask::Tv,
        5 => Mask::Cover,
        6 => Mask::Shot,
        7 => Mask::Page,
        _ => return None,
    })
}

/// Flag byte bits for the pattern: bit 0 says a pattern is on (as before patterns existed), bits 3-5
/// hold its index in `Dither::ALL` and bits 6-7 the tone count (0 five, 1 three, 2 two). Files from
/// before patterns have bit 0 and no index: the default pattern, five tones.
fn dither_bits(q: Quant) -> u8 {
    let ix = Dither::ALL.iter().position(|x| *x == q.pattern).unwrap_or(0) as u8;
    let tones = match q.tone_count() {
        3 => 1,
        2 => 2,
        _ => 0,
    };
    (q.pattern != Dither::Off) as u8 | ix << 3 | tones << 6
}

fn dither_from_bits(b: u8) -> Quant {
    let tones = match b >> 6 {
        1 => 3,
        2 => 2,
        _ => 5,
    };
    if b & 1 == 0 {
        return Quant::new(Dither::Off, tones);
    }
    let pattern = match (b >> 3) & 7 {
        0 => Dither::Bayer4,
        ix => Dither::ALL.get(ix as usize).copied().unwrap_or_default(),
    };
    Quant::new(pattern, tones)
}

/// Content signature of a decoded image (FNV-1a over size and pixels).
pub fn art_sig(a: &ArtImage) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ ((a.w as u64) << 32 | a.h as u64);
    for b in &a.luma {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Compute a grid for `key`: dithered real art, or the generated landscape.
pub fn compute(gen_: &mut Generator, key: &GridKey, art: Option<&ArtImage>) -> LevelGrid {
    let (gw, gh) = (key.gw as usize, key.gh as usize);
    match art {
        Some(a) if key.real => real_grid(a, gw, gh, 0, fit_for(key.mask), key.mask, key.light, key.dither, key.banded, key.tint),
        _ => {
            let hash = gl_core::stable_hash(&key.id) ^ (key.variant as u64).wrapping_mul(0x9E37_79B9);
            let params = GenParams::from_hash(hash);
            let t = 4.0 + (hash % 400) as f32 / 10.0;
            let mut g = LevelGrid::default();
            gen_.dither = key.dither;
            gen_.levels(&mut g, gw, gh, &params, t, key.mask, None, 0.0);
            g
        }
    }
}

fn file_for(dir: &Path, key: &GridKey) -> PathBuf {
    let name = format!("{}|{}|{}x{}|{}|{}|{}|{}|{}|{}", key.id, key.variant, key.gw, key.gh, mask_code(key.mask), key.light, key.real, format_args!("{}{}", key.dither.pattern.id(), key.dither.tone_count()), key.banded, key.tint);
    dir.join(format!("{:016x}.lg", gl_core::stable_hash(&name)))
}

fn encode(key: &GridKey, sig: u64, g: &LevelGrid) -> Vec<u8> {
    let id = key.id.as_bytes();
    let mut b = Vec::with_capacity(32 + id.len() + g.levels.len() + g.colors.len());
    b.extend_from_slice(MAGIC);
    b.extend_from_slice(&sig.to_le_bytes());
    b.extend_from_slice(&key.gw.to_le_bytes());
    b.extend_from_slice(&key.gh.to_le_bytes());
    b.extend_from_slice(&key.variant.to_le_bytes());
    b.extend_from_slice(&[mask_code(key.mask), key.light as u8, key.real as u8, dither_bits(key.dither) | (!key.banded as u8) << 1 | (!key.tint as u8) << 2]);
    b.extend_from_slice(&(id.len() as u16).to_le_bytes());
    b.extend_from_slice(id);
    b.extend_from_slice(&g.levels);
    b.extend_from_slice(&g.colors);
    b
}

/// Parse a cache file into its key, signature and grid.
fn decode(b: &[u8]) -> Option<(GridKey, u64, LevelGrid)> {
    if b.len() < 30 || &b[..4] != MAGIC {
        return None;
    }
    let sig = u64::from_le_bytes(b[4..12].try_into().ok()?);
    let gw = u32::from_le_bytes(b[12..16].try_into().ok()?);
    let gh = u32::from_le_bytes(b[16..20].try_into().ok()?);
    let variant = u32::from_le_bytes(b[20..24].try_into().ok()?);
    let (mask, light, real, dither) = (mask_from(b[24])?, b[25] != 0, b[26] != 0, dither_from_bits(b[27]));
    let banded = b[27] & 2 == 0;
    let tint = b[27] & 4 == 0;
    let n = u16::from_le_bytes(b[28..30].try_into().ok()?) as usize;
    let id = String::from_utf8(b.get(30..30 + n)?.to_vec()).ok()?;
    let rest = b.get(30 + n..)?;
    let cells = gw as usize * gh as usize;
    // Original-colour grids carry three colour bytes per cell after the levels; a file written
    // as untinted but without them was a tinted fallback (no colour data existed).
    let (levels, colors) = if rest.len() == cells * 4 { rest.split_at(cells) } else { (rest, &rest[..0]) };
    if gw == 0 || gh == 0 || levels.len() != cells || (banded && colors.is_empty() && levels.iter().any(|l| *l > 4)) {
        return None;
    }
    let smooth = !banded && real && colors.is_empty();
    let grid = LevelGrid { w: gw as usize, h: gh as usize, levels: levels.to_vec(), smooth, colors: colors.to_vec() };
    Some((GridKey { id, variant, gw, gh, mask, light, real, dither, banded, tint }, sig, grid))
}

fn disk_read(dir: &Path, key: &GridKey) -> Option<(u64, LevelGrid)> {
    let (k, sig, g) = decode(&std::fs::read(file_for(dir, key)).ok()?)?;
    (k == *key).then_some((sig, g))
}

fn disk_write(dir: &Path, key: &GridKey, sig: u64, g: &LevelGrid) {
    let _ = std::fs::create_dir_all(dir);
    let path = file_for(dir, key);
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, encode(key, sig, g)).is_ok() && std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn prune(dir: &Path, budget: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<_> = rd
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

pub enum Lookup {
    Ready(Arc<LevelGrid>),
    /// Work is queued or running; ask again after [`GridCache::done`] ticks.
    Pending,
    /// A real-art grid that does not exist and cannot be made without an image.
    Absent,
}

enum Slot {
    /// `verified`: matches the current source image (always true for generated grids).
    Ready { grid: Arc<LevelGrid>, verified: bool, art: usize },
    /// Real grid not on disk and no image yet.
    Absent,
}

struct Job {
    key: GridKey,
    art: Option<Arc<ArtImage>>,
}

#[derive(Default)]
struct State {
    mem: HashMap<GridKey, (Slot, u64)>,
    tick: u64,
    queued: HashSet<GridKey>,
    queue: VecDeque<Job>,
    dir: Option<PathBuf>,
    prefetch: bool,
    closed: bool,
    epoch: u64,
}

struct Shared {
    st: Mutex<State>,
    cv: Condvar,
    done: AtomicU64,
}

pub struct GridCache {
    sh: Arc<Shared>,
}

impl Default for GridCache {
    fn default() -> Self {
        Self::new()
    }
}

impl GridCache {
    pub fn new() -> Self {
        let sh = Arc::new(Shared { st: Mutex::new(State::default()), cv: Condvar::new(), done: AtomicU64::new(0) });
        let w = sh.clone();
        let _ = std::thread::Builder::new().name("gl-grids".into()).spawn(move || worker(w));
        Self { sh }
    }

    /// Point the cache at a profile's directory (or none). Clears memory when it changes and
    /// reads the directory back in the background.
    pub fn set_dir(&self, dir: Option<PathBuf>) {
        let mut st = self.sh.st.lock().unwrap();
        if st.dir == dir {
            return;
        }
        st.mem.clear();
        st.queued.clear();
        st.queue.clear();
        st.epoch += 1;
        st.prefetch = dir.is_some();
        st.dir = dir;
        self.sh.cv.notify_one();
    }

    /// Forget every grid held in memory (the files were deleted); textures built from them
    /// are rebuilt and grids are recomputed on demand.
    pub fn clear_memory(&self) {
        let mut st = self.sh.st.lock().unwrap();
        st.mem.clear();
        st.queued.clear();
        st.queue.clear();
        st.epoch += 1;
        self.sh.done.fetch_add(1, Ordering::Relaxed);
    }

    pub fn dir(&self) -> Option<PathBuf> {
        self.sh.st.lock().unwrap().dir.clone()
    }

    /// Ticks whenever background work finished (something may be ready to paint).
    pub fn done(&self) -> u64 {
        self.sh.done.load(Ordering::Relaxed)
    }

    /// Ticks when previously served grids were replaced (art changed or profile switched);
    /// textures built from them must be rebuilt.
    pub fn epoch(&self) -> u64 {
        self.sh.st.lock().unwrap().epoch
    }

    /// Memory-only lookup; never queues work.
    pub fn peek(&self, key: &GridKey) -> Option<Arc<LevelGrid>> {
        match self.sh.st.lock().unwrap().mem.get(key) {
            Some((Slot::Ready { grid, .. }, _)) => Some(grid.clone()),
            _ => None,
        }
    }

    /// Non-blocking lookup. `art` is the decoded source when known; it lets the worker
    /// compute (or verify) a real-art grid.
    pub fn get(&self, key: &GridKey, art: Option<&Arc<ArtImage>>) -> Option<Arc<LevelGrid>> {
        match self.lookup(key, art) {
            Lookup::Ready(g) => Some(g),
            _ => None,
        }
    }

    /// Like [`get`](Self::get), but tells "still working" from "there is nothing to show".
    pub fn lookup(&self, key: &GridKey, art: Option<&Arc<ArtImage>>) -> Lookup {
        let mut st = self.sh.st.lock().unwrap();
        st.tick += 1;
        let tick = st.tick;
        let enqueue;
        let out = match st.mem.get_mut(key) {
            Some((Slot::Ready { grid, verified, art: seen }, used)) => {
                *used = tick;
                // Re-check when the source image object changed (art replaced), not only when the
                // grid came from disk.
                let now = art.map_or(0, |a| Arc::as_ptr(a) as usize);
                enqueue = key.real && now != 0 && (!*verified || (*seen != 0 && *seen != now));
                Lookup::Ready(grid.clone())
            }
            Some((Slot::Absent, used)) => {
                *used = tick;
                enqueue = art.is_some();
                if art.is_some() { Lookup::Pending } else { Lookup::Absent }
            }
            None => {
                enqueue = true;
                if key.real && art.is_none() && st.dir.is_none() { Lookup::Absent } else { Lookup::Pending }
            }
        };
        // A real grid with neither an image nor a directory has nothing to work from.
        let want = enqueue && (!key.real || art.is_some() || st.dir.is_some());
        if want && st.queued.insert(key.clone()) {
            st.queue.push_back(Job { key: key.clone(), art: art.cloned() });
            self.sh.cv.notify_one();
        }
        out
    }

    pub fn len(&self) -> usize {
        self.sh.st.lock().unwrap().mem.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Drop for GridCache {
    fn drop(&mut self) {
        self.sh.st.lock().unwrap().closed = true;
        self.sh.cv.notify_all();
    }
}

fn insert(st: &mut State, key: GridKey, slot: Slot) {
    st.tick += 1;
    let tick = st.tick;
    st.mem.insert(key, (slot, tick));
    if st.mem.len() > MEM_ENTRIES {
        let mut by_use: Vec<_> = st.mem.iter().map(|(k, (_, u))| (*u, k.clone())).collect();
        by_use.sort_by_key(|(u, _)| *u);
        for (_, k) in by_use.into_iter().take(MEM_ENTRIES / 10) {
            st.mem.remove(&k);
        }
    }
}

fn worker(sh: Arc<Shared>) {
    let mut gen_ = Generator::new();
    loop {
        enum Work {
            Job(Job, Option<PathBuf>),
            Prefetch(PathBuf),
        }
        let work = {
            let mut st = sh.st.lock().unwrap();
            loop {
                if st.closed {
                    return;
                }
                if let Some(j) = st.queue.pop_front() {
                    break Work::Job(j, st.dir.clone());
                }
                if st.prefetch {
                    st.prefetch = false;
                    if let Some(d) = st.dir.clone() {
                        break Work::Prefetch(d);
                    }
                }
                st = sh.cv.wait(st).unwrap();
            }
        };
        match work {
            Work::Prefetch(dir) => {
                prune(&dir, DISK_BUDGET);
                let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                let mut bytes = 0usize;
                for e in rd.filter_map(|e| e.ok()) {
                    if bytes > PREFETCH_BYTES {
                        break;
                    }
                    let Ok(b) = std::fs::read(e.path()) else { continue };
                    let Some((key, _sig, grid)) = decode(&b) else { continue };
                    bytes += grid.levels.len();
                    let mut st = sh.st.lock().unwrap();
                    if st.dir.as_deref() != Some(dir.as_path()) {
                        break;
                    }
                    if !st.mem.contains_key(&key) {
                        let verified = !key.real;
                        insert(&mut st, key, Slot::Ready { grid: Arc::new(grid), verified, art: 0 });
                    }
                }
                sh.done.fetch_add(1, Ordering::Relaxed);
            }
            Work::Job(job, dir) => {
                let Job { key, art } = job;
                let sig = art.as_deref().map(art_sig).unwrap_or(0);
                let art_ptr = art.as_ref().map_or(0, |a| Arc::as_ptr(a) as usize);
                let mut replaced = false;
                let slot = if key.real && art.is_none() {
                    // Disk only: show last session's grid until the image arrives to verify it.
                    match dir.as_deref().and_then(|d| disk_read(d, &key)) {
                        Some((_, g)) => Slot::Ready { grid: Arc::new(g), verified: false, art: 0 },
                        None => Slot::Absent,
                    }
                } else {
                    match dir.as_deref().and_then(|d| disk_read(d, &key)) {
                        Some((s, g)) if !key.real || s == sig => Slot::Ready { grid: Arc::new(g), verified: true, art: art_ptr },
                        old => {
                            let g = compute(&mut gen_, &key, art.as_deref());
                            if let Some(d) = dir.as_deref() {
                                disk_write(d, &key, sig, &g);
                            }
                            replaced = old.is_some();
                            Slot::Ready { grid: Arc::new(g), verified: true, art: art_ptr }
                        }
                    }
                };
                let mut st = sh.st.lock().unwrap();
                st.queued.remove(&key);
                if st.dir != dir {
                    continue;
                }
                // A verified grid identical to the one on screen must not invalidate textures.
                let same = matches!((&slot, st.mem.get(&key)), (Slot::Ready { grid: n, .. }, Some((Slot::Ready { grid: o, .. }, _))) if n.levels == o.levels && n.colors == o.colors);
                if replaced && !same {
                    st.epoch += 1;
                }
                if same {
                    if let (Slot::Ready { verified, art, .. }, Some((Slot::Ready { verified: v, art: a, .. }, _))) = (&slot, st.mem.get_mut(&key)) {
                        *v = *verified;
                        *a = *art;
                    }
                } else {
                    insert(&mut st, key, slot);
                }
                drop(st);
                sh.done.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn key(real: bool) -> GridKey {
        GridKey { id: "game-1".into(), variant: 0, gw: 24, gh: 32, mask: Mask::Cover, light: false, real, dither: Quant::default(), banded: true, tint: true }
    }

    fn art(v: u8) -> Arc<ArtImage> {
        let luma: Vec<u8> = (0..64 * 96).map(|i| ((i * 7) % 256) as u8 ^ v).collect();
        Arc::new(ArtImage { w: 64, h: 96, luma, hue: (10.0, 0.5), chroma: None })
    }

    fn wait(c: &GridCache, k: &GridKey, a: Option<&Arc<ArtImage>>) -> Arc<LevelGrid> {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(g) = c.get(k, a) {
                return g;
            }
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn file_round_trip() {
        let mut g = LevelGrid::new(24, 32);
        g.levels[3] = 4;
        let k = key(true);
        let (k2, sig, g2) = decode(&encode(&k, 77, &g)).unwrap();
        assert_eq!((k2, sig, g2.levels), (k, 77, g.levels));
        assert!(decode(b"junk").is_none());
    }

    #[test]
    fn every_dither_pattern_survives_the_file_format_and_gets_its_own_file() {
        let g = LevelGrid::new(24, 32);
        let dir = Path::new("/c");
        let mut files = std::collections::HashSet::new();
        for d in Dither::ALL {
            for tones in [5u8, 3, 2] {
                let k = GridKey { dither: Quant::new(d, tones), ..key(true) };
                assert_eq!(decode(&encode(&k, 1, &g)).unwrap().0, k, "{d:?} {tones}");
                assert!(files.insert(file_for(dir, &k)), "{d:?} {tones} shares a cache file");
            }
        }
        // A file written before patterns existed (bit 0 set, no index) is the default look.
        assert_eq!(dither_from_bits(0b001), Quant::default());
        assert_eq!(dither_from_bits(0b010), Quant::new(Dither::Off, 5));
        // Unrelated flag bits (banded/tint) do not leak into the pattern or tones.
        assert_eq!(dither_from_bits(dither_bits(Quant::new(Dither::Dots, 3)) | 0b110), Quant::new(Dither::Dots, 3));
    }

    #[test]
    fn get_never_blocks_and_second_session_is_instant() {
        let dir = tempfile::tempdir().unwrap();
        let a = art(0);
        let c = GridCache::new();
        c.set_dir(Some(dir.path().to_path_buf()));
        assert!(c.get(&key(true), Some(&a)).is_none(), "first call queues work");
        let first = wait(&c, &key(true), Some(&a));
        assert_eq!((first.w, first.h), (24, 32));
        assert!(first.levels.iter().any(|l| *l > 0));

        // New session: no image yet, grid comes from the persisted file.
        let c2 = GridCache::new();
        c2.set_dir(Some(dir.path().to_path_buf()));
        let end = Instant::now() + Duration::from_secs(10);
        while c2.peek(&key(true)).is_none() {
            assert!(Instant::now() < end, "prefetch did not load the grid");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(c2.peek(&key(true)).unwrap().levels, first.levels);
    }

    #[test]
    fn changed_art_recomputes_and_bumps_epoch() {
        let dir = tempfile::tempdir().unwrap();
        let c = GridCache::new();
        c.set_dir(Some(dir.path().to_path_buf()));
        let (a1, a2) = (art(0), art(0x5a));
        let g1 = wait(&c, &key(true), Some(&a1));
        let e0 = c.epoch();
        // Fresh session shows the old grid first, then verifies against the new image.
        let c2 = GridCache::new();
        c2.set_dir(Some(dir.path().to_path_buf()));
        let shown = wait(&c2, &key(true), None);
        assert_eq!(shown.levels, g1.levels);
        let e1 = c2.epoch();
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let g = c2.get(&key(true), Some(&a2)).unwrap();
            if g.levels != g1.levels {
                break;
            }
            assert!(Instant::now() < end, "never recomputed");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(c2.epoch() > e1);
        let _ = e0;
    }

    #[test]
    fn generated_grids_work_without_a_directory() {
        let c = GridCache::new();
        let g = wait(&c, &key(false), None);
        assert_eq!((g.w, g.h), (24, 32));
    }
}
