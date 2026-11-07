//! Bridges gl-art to GPUI's image path.
//!
//! Findings (see docs/SPIKE-GPUI.md): GPUI's sprite sampler is bilinear
//! (D3D11_FILTER_MIN_MAG_MIP_LINEAR), so a small grid stretched by the GPU would blur.
//! We pre-scale on the CPU with nearest-neighbour to the exact physical pixel size, so
//! GPU sampling is 1:1 texel-to-pixel and stays crisp. Images are BGRA.

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc, time::Instant};

use gl_art::{GenParams, Generator, LevelGrid, Mask, Palette, Rgb, dissolve_rgba, quantize_luma_mode};
use gpui::{App, Bounds, Corners, Pixels, RenderImage, Window, canvas};
use image::{Frame, RgbaImage};
use smallvec::SmallVec;

use crate::{
    backend::ArtImage,
    gridcache::{GridCache, GridKey, Lookup, compute},
    particles::Particles,
};

/// Dither a real image into a `gw x gh` grid. The source is centre-cropped (biased a little
/// toward the top) to the target aspect, then quantized with the mask. `shift` is the
/// parallax offset as a fraction of the cropped width. `invert` flips luma for light themes
/// so bright image areas land on the light page colour.
pub fn real_grid(art: &ArtImage, gw: usize, gh: usize, mask: Mask, shift: f32, invert: bool, dither: bool, banded: bool) -> LevelGrid {
    if gw == 0 || gh == 0 || art.w == 0 || art.h == 0 || art.luma.len() != art.w * art.h {
        return LevelGrid::new(gw, gh);
    }
    let (sw, sh) = (art.w, art.h);
    // Crop rectangle with the target aspect.
    let (cw, ch) = if sw * gh > sh * gw { ((sh * gw / gh).max(1), sh) } else { (sw, (sw * gh / gw).max(1)) };
    let (x0, y0) = ((sw - cw) / 2, ((sh - ch) as f32 * 0.35) as usize);
    if cw == sw && ch == sh && !invert {
        return quantize_luma_mode(&art.luma, sw, sh, gw, gh, mask, shift, dither, banded);
    }
    let mut crop = Vec::with_capacity(cw * ch);
    for y in y0..y0 + ch {
        let row = &art.luma[y * sw + x0..y * sw + x0 + cw];
        if invert {
            crop.extend(row.iter().map(|v| 255 - v));
        } else {
            crop.extend_from_slice(row);
        }
    }
    quantize_luma_mode(&crop, cw, ch, gw, gh, mask, shift, dither, banded)
}

type RealKey = (usize, u32, u32, Mask, i32, bool, bool, bool);

/// Quantized real-art grids cached per (image, grid size, mask, parallax step, theme).
#[derive(Default)]
pub struct RealGrids {
    map: HashMap<RealKey, LevelGrid>,
}

impl RealGrids {
    pub fn get(&mut self, art: &Arc<ArtImage>, gw: usize, gh: usize, mask: Mask, step: i32, invert: bool, dither: bool, banded: bool) -> &LevelGrid {
        if self.map.len() > 40 {
            self.map.clear();
        }
        let key = (Arc::as_ptr(art) as usize, gw as u32, gh as u32, mask, step, invert, dither, banded);
        self.map.entry(key).or_insert_with(|| real_grid(art, gw, gh, mask, step as f32 / gw.max(1) as f32, invert, dither, banded))
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// Parallax shift in grid cells for a cursor offset `mu` (-0.5..0.5).
fn parallax_step(mu: f32, gw: usize) -> i32 {
    (mu * 0.06 * gw as f32).round() as i32
}

/// Wrap tightly packed BGRA bytes as a GPUI image.
pub fn render_image(bgra: Vec<u8>, w: u32, h: u32) -> Arc<RenderImage> {
    // RgbaImage is just a byte container here; GPUI treats the bytes as BGRA.
    let buf = RgbaImage::from_raw(w, h, bgra).expect("buffer size");
    Arc::new(RenderImage::new(SmallVec::from_elem(Frame::new(buf), 1)))
}

/// Nearest-neighbour upscale of an RGBA grid (`gw` wide) by integer `cell`, cropped to
/// `pw x ph`, written as BGRA. `out` is resized to `pw*ph*4`.
pub fn upscale_bgra(rgba: &[u8], gw: usize, cell: usize, pw: usize, ph: usize, out: &mut Vec<u8>) {
    out.resize(pw * ph * 4, 0);
    let row_bytes = pw * 4;
    for y in 0..ph {
        if y % cell != 0 {
            out.copy_within((y - 1) * row_bytes..y * row_bytes, y * row_bytes);
            continue;
        }
        let src = &rgba[(y / cell) * gw * 4..(y / cell + 1) * gw * 4];
        let dst = &mut out[y * row_bytes..(y + 1) * row_bytes];
        for (d, s) in dst.chunks_mut(cell * 4).zip(src.as_chunks::<4>().0) {
            let px = [s[2], s[1], s[0], s[3]];
            for q in d.as_chunks_mut::<4>().0 {
                q.copy_from_slice(&px);
            }
        }
    }
}

/// Grid cell size in physical pixels for an art scale (logical) at a window scale factor.
pub fn cell_px(scale: u32, sf: f32) -> usize {
    ((scale.max(1) as f32 * sf).round() as usize).max(1)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStats {
    pub gen_ms: f32,
    pub scale_ms: f32,
    pub upload_ms: f32,
    pub paint_ms: f32,
    pub interval_ms: f32,
    pub w: u32,
    pub h: u32,
    pub cell: u32,
    pub frames: u64,
    pub particles: u32,
}

/// Everything that affects how art looks, taken from the theme and preferences.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArtStyle {
    pub bg: Rgb,
    pub light: bool,
    pub scale: u32,
    pub mask: Mask,
    pub motion: bool,
    pub particles: bool,
    pub density: f32,
    pub parallax: bool,
    /// Ordered dithering; false renders flat banded levels.
    pub dither: bool,
    /// Reduce real art to the palette's five levels; false keeps a smooth tone range.
    pub banded: bool,
}

impl Default for ArtStyle {
    fn default() -> Self {
        Self { bg: [12, 13, 16], light: false, scale: 2, mask: Mask::Left, motion: true, particles: true, density: 520.0, parallax: true, dither: true, banded: true }
    }
}

#[derive(Clone)]
struct Look {
    params: GenParams,
    hue: f32,
    sat: f32,
    real: Option<Arc<ArtImage>>,
}

impl PartialEq for Look {
    fn eq(&self, o: &Self) -> bool {
        self.params == o.params
            && self.hue == o.hue
            && self.sat == o.sat
            && match (&self.real, &o.real) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
    }
}

const DISSOLVE_SECS: f32 = 0.56;

type ReuseKey = (u32, u32, usize, u64, Mask, bool, [u8; 3]);

/// A persistent animated generated-art layer (hero). Owns its scratch buffers and the
/// last uploaded image.
pub struct HeroArt {
    generator: Generator,
    grid: LevelGrid,
    grid_prev: LevelGrid,
    cur: Look,
    prev: Option<(Look, Instant)>,
    real_grids: RealGrids,
    last_tick: Instant,
    t: f32,
    mu: f32,
    rgba: Vec<u8>,
    bgra: Vec<u8>,
    last: Option<Arc<RenderImage>>,
    last_key: Option<ReuseKey>,
    pub particles: Particles,
    pending_bursts: Vec<(f32, f32, usize)>,
    pub stats: FrameStats,
    last_paint: Option<Instant>,
    pub style: ArtStyle,
    /// Cursor relative to the art bounds in 0..1, if over it.
    pub cursor: Option<(f32, f32)>,
    /// When false the art holds its current time (unfocused / hidden).
    pub running: bool,
    /// Slow time-driven pan on top of the cursor parallax (the "Ambient drift" setting).
    pub ambient: bool,
    last_step: i32,
    pub accent: Rgb,
    version: u64,
    /// Frozen preview mode: fixed time, no cursor interaction.
    pub fixed_time: Option<f32>,
}

impl HeroArt {
    pub fn new(seed_id: &str, hue: f32, sat: f32) -> Self {
        let look = Look { params: GenParams::from_hash(gl_core::stable_hash(seed_id)), hue, sat, real: None };
        Self {
            real_grids: RealGrids::default(),
            generator: Generator::new(),
            grid: LevelGrid::default(),
            grid_prev: LevelGrid::default(),
            cur: look,
            prev: None,
            last_tick: Instant::now(),
            t: 3.0,
            mu: 0.0,
            rgba: Vec::new(),
            bgra: Vec::new(),
            last: None,
            last_key: None,
            particles: Particles::new(gl_core::stable_hash(seed_id)),
            pending_bursts: Vec::new(),
            stats: FrameStats::default(),
            last_paint: None,
            style: ArtStyle::default(),
            cursor: None,
            running: true,
            ambient: true,
            last_step: 0,
            accent: [255, 255, 255],
            version: 0,
            fixed_time: None,
        }
    }

    /// Switch to another game's art. Dissolves unless motion is disabled.
    pub fn set_game(&mut self, id: &str, hue: f32, sat: f32) {
        self.set_game_art(id, hue, sat, None);
    }

    /// Like [`set_game`](Self::set_game) with optional real art. Dissolves between any two
    /// looks, real or generated.
    pub fn set_game_art(&mut self, id: &str, hue: f32, sat: f32, real: Option<Arc<ArtImage>>) {
        let look = Look { params: GenParams::from_hash(gl_core::stable_hash(id)), hue, sat, real };
        if look == self.cur {
            return;
        }
        if self.style.motion && self.last.is_some() {
            self.prev = Some((self.cur.clone(), Instant::now()));
        } else {
            self.prev = None;
        }
        self.cur = look;
        self.version += 1;
    }

    pub fn has_real(&self) -> bool {
        self.cur.real.is_some()
    }

    /// Update the style; bumps the reuse key if anything changed.
    pub fn set_style(&mut self, st: ArtStyle) {
        if st != self.style {
            self.style = st;
            self.version += 1;
        }
    }

    pub fn hue(&self) -> f32 {
        self.cur.hue
    }

    pub fn is_dissolving(&self) -> bool {
        self.prev.is_some()
    }

    /// Whether the layer needs continuous redraws right now.
    pub fn needs_frames(&self) -> bool {
        self.prev.is_some() || !self.pending_bursts.is_empty() || self.particles.has_bursts()
    }

    /// Queue a particle burst at a position (0..1 of the art bounds).
    pub fn burst_at(&mut self, ux: f32, uy: f32, n: usize) {
        self.pending_bursts.push((ux, uy, n));
    }

    pub fn palette(&self) -> Palette {
        Palette::for_theme(self.cur.hue, self.cur.sat, self.style.light)
    }

    /// Release the GPU copy of the last frame.
    pub fn release(&mut self, window: &mut Window) {
        if let Some(old) = self.last.take() {
            let _ = window.drop_image(old);
        }
        self.last_key = None;
    }

    /// Compute (if needed) and paint a frame into `bounds`.
    pub fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, _cx: &mut App) {
        let t0 = Instant::now();
        let sf = window.scale_factor();
        let pw = (f32::from(bounds.size.width) * sf).round() as usize;
        let ph = (f32::from(bounds.size.height) * sf).round() as usize;
        if pw == 0 || ph == 0 {
            return;
        }
        let st = self.style;
        let cell = cell_px(st.scale, sf);
        let (gw, gh) = (pw.div_ceil(cell), ph.div_ceil(cell));

        // Time and parallax.
        let now = t0;
        let dt = (now - self.last_tick).as_secs_f32().min(0.1);
        self.last_tick = now;
        if let Some(ft) = self.fixed_time {
            self.t = ft;
        } else if self.running && st.motion {
            self.t += dt;
        }
        let mp = window.mouse_position();
        let over = bounds.contains(&mp) && self.fixed_time.is_none();
        self.cursor = over.then(|| {
            (
                f32::from(mp.x - bounds.origin.x) / f32::from(bounds.size.width),
                f32::from(mp.y - bounds.origin.y) / f32::from(bounds.size.height),
            )
        });
        let cursor_mu = match (self.cursor, st.parallax && st.motion) {
            (Some((u, _)), true) => u - 0.5,
            _ => 0.0,
        };
        // Ambient drift: a slow, time-driven pan (two incommensurate sines, a few cells at most).
        // `t` only advances while running, so it stops when the window is unfocused.
        let ambient_mu = if self.ambient && st.motion { 0.2 * (self.t * 0.13).sin() + 0.07 * (self.t * 0.31 + 1.3).sin() } else { 0.0 };
        let mu_target = cursor_mu + ambient_mu;
        let before = self.mu;
        self.mu += (mu_target - self.mu) * (1.0 - (-dt * 7.0).exp());
        if (self.mu - mu_target).abs() < 0.0005 {
            self.mu = mu_target;
        }
        // Real art is quantized per whole-cell step, so only a step change needs a new frame;
        // generated art takes `mu` continuously.
        let step = parallax_step(self.mu, gw);
        let parallax_moved = if self.cur.real.is_some() && self.prev.is_none() {
            let moved = step != self.last_step;
            self.last_step = step;
            moved
        } else {
            self.last_step = step;
            (self.mu - before).abs() > 1e-5
        };

        // Dissolve progress.
        let mut k = None;
        if let Some((_, started)) = self.prev {
            let kk = started.elapsed().as_secs_f32() / DISSOLVE_SECS;
            if kk >= 1.0 {
                self.prev = None;
            } else {
                k = Some(kk);
            }
        }

        let particles_on = st.particles && st.motion;
        let drifting = self.cur.real.is_none() || self.prev.is_some();
        let animating = k.is_some()
            || (self.running && st.motion && self.fixed_time.is_none() && (drifting || particles_on))
            || parallax_moved
            || !self.pending_bursts.is_empty()
            || (particles_on && self.running && !self.particles.is_empty() && self.fixed_time.is_none());
        let key: ReuseKey = (pw as u32, ph as u32, cell, self.version, st.mask, st.light, st.bg);
        if self.last.is_some() && self.last_key == Some(key) && !animating {
            // Nothing changed: repaint the existing texture, no regeneration or upload.
            if let Some(img) = &self.last {
                let _ = window.paint_image(bounds, bounds, Corners::default(), img.clone(), 0, false);
            }
            return;
        }

        // 1. Generate.
        let g0 = Instant::now();
        let pal = Palette::for_theme(self.cur.hue, self.cur.sat, st.light);
        fill_grid(&mut self.generator, &mut self.real_grids, &self.cur, &mut self.grid, (gw, gh), self.t, st.mask, self.mu, st.light, st.dither, st.banded);
        self.rgba.resize(gw * gh * 4, 0);
        if let (Some(kk), Some((pl, _))) = (k, self.prev.as_ref()) {
            let ppal = Palette::for_theme(pl.hue, pl.sat, st.light);
            fill_grid(&mut self.generator, &mut self.real_grids, pl, &mut self.grid_prev, (gw, gh), self.t, st.mask, self.mu, st.light, st.dither, st.banded);
            dissolve_rgba((&self.grid_prev, &ppal), (&self.grid, &pal), kk, st.bg, &mut self.rgba);
        } else {
            self.grid.to_rgba(&pal, st.bg, &mut self.rgba);
        }
        if particles_on {
            self.particles.set_field(gw, gh, st.density);
            let cur = self.cursor.map(|(u, v)| (u * gw as f32, v * gh as f32));
            for (ux, uy, n) in self.pending_bursts.drain(..) {
                self.particles.burst(ux * gw as f32, uy * gh as f32, n);
            }
            let step = if self.running && self.fixed_time.is_none() { dt } else { 0.0 };
            self.particles.step(step, self.t, gw, gh, cur, st.motion);
            self.particles.draw(&mut self.rgba, gw, gh, &pal, self.accent, self.t);
        } else {
            self.pending_bursts.clear();
            self.particles.clear_ambient();
        }
        let gen_ms = g0.elapsed().as_secs_f32() * 1e3;

        // 2. Nearest-neighbour pre-scale to physical pixels, BGRA.
        let s0 = Instant::now();
        let mut buf = std::mem::take(&mut self.bgra);
        upscale_bgra(&self.rgba, gw, cell, pw, ph, &mut buf);
        let scale_ms = s0.elapsed().as_secs_f32() * 1e3;

        // 3. Hand to GPUI (this inserts into the sprite atlas, i.e. the upload).
        let u0 = Instant::now();
        let img = render_image(buf, pw as u32, ph as u32);
        let _ = window.paint_image(bounds, bounds, Corners::default(), img.clone(), 0, false);
        let upload_ms = u0.elapsed().as_secs_f32() * 1e3;
        if let Some(old) = self.last.replace(img) {
            let _ = window.drop_image(old);
        }
        self.last_key = Some(key);

        let interval = self.last_paint.map(|p| (now - p).as_secs_f32() * 1e3).unwrap_or(0.0);
        self.last_paint = Some(now);
        let sm = |old: f32, new: f32| if old == 0.0 { new } else { old + (new - old) * 0.1 };
        self.stats = FrameStats {
            gen_ms: sm(self.stats.gen_ms, gen_ms),
            scale_ms: sm(self.stats.scale_ms, scale_ms),
            upload_ms: sm(self.stats.upload_ms, upload_ms),
            paint_ms: sm(self.stats.paint_ms, t0.elapsed().as_secs_f32() * 1e3),
            interval_ms: if interval > 0.0 && interval < 500.0 { sm(self.stats.interval_ms, interval) } else { self.stats.interval_ms },
            w: pw as u32,
            h: ph as u32,
            cell: cell as u32,
            frames: self.stats.frames + 1,
            particles: self.particles.len() as u32,
        };
    }
}

/// Fill `out` with the grid for one look: dithered real art when present, else generated.
#[allow(clippy::too_many_arguments)]
fn fill_grid(
    gen_: &mut Generator,
    cache: &mut RealGrids,
    look: &Look,
    out: &mut LevelGrid,
    (gw, gh): (usize, usize),
    t: f32,
    mask: Mask,
    mu: f32,
    light: bool,
    dither: bool,
    banded: bool,
) {
    gen_.no_dither = !dither;
    match &look.real {
        Some(img) => {
            let g = cache.get(img, gw, gh, mask, parallax_step(mu, gw), light, dither, banded);
            out.w = g.w;
            out.h = g.h;
            out.smooth = g.smooth;
            out.levels.clear();
            out.levels.extend_from_slice(&g.levels);
        }
        None => gen_.levels(out, gw, gh, &look.params, t, mask, None, mu),
    }
}

/// A GPUI element painting a shared [`HeroArt`] to fill its box.
pub fn hero_canvas(art: Rc<RefCell<HeroArt>>) -> impl gpui::IntoElement {
    use gpui::Styled;
    canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window, cx| {
            art.borrow_mut().paint(bounds, window, cx);
        },
    )
    .absolute()
    .size_full()
}

// ---------------------------------------------------------------------------
// Static art (covers, avatars, screenshots)
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct StaticKey {
    pub id: String,
    pub variant: u32,
    pub w: u32,
    pub h: u32,
    pub cell: u32,
    pub light: bool,
    pub hue10: u32,
    pub bg: [u8; 3],
    pub mask: Mask,
    pub dither: bool,
    pub banded: bool,
    /// Pointer identity of the real art used (0 for generated).
    pub art: usize,
    /// Where the grid came from: 0 generated, 1 persisted real grid (image not loaded yet),
    /// 2 real grid for the loaded image.
    pub src: u8,
}

/// LRU of rendered static textures. Evicted images are queued in `dead` so the caller can
/// free their atlas space with `Window::drop_image`.
pub struct ImageCache {
    map: HashMap<StaticKey, (Arc<RenderImage>, u64)>,
    tick: u64,
    cap: usize,
    pub dead: Vec<Arc<RenderImage>>,
    generator: Generator,
    pub hits: u64,
    pub misses: u64,
    /// Processed-grid cache (persistent, background): real art is never dithered here.
    pub grids: GridCache,
    grid_epoch: u64,
    blanks: HashMap<(u32, u32, [u8; 3]), Arc<RenderImage>>,
}

impl ImageCache {
    pub fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            tick: 0,
            cap,
            dead: Vec::new(),
            generator: Generator::new(),
            hits: 0,
            misses: 0,
            grids: GridCache::new(),
            grid_epoch: 0,
            blanks: HashMap::new(),
        }
    }

    /// Flat page-coloured placeholder shown while a grid is being prepared in the background.
    fn blank(&mut self, pw: usize, ph: usize, bg: Rgb) -> Arc<RenderImage> {
        if self.blanks.len() > 32 {
            self.dead.extend(self.blanks.drain().map(|(_, i)| i));
        }
        self.blanks
            .entry((pw as u32, ph as u32, bg))
            .or_insert_with(|| render_image([bg[2], bg[1], bg[0], 255].repeat(pw * ph), pw as u32, ph as u32))
            .clone()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Drop everything (e.g. theme or scale changed).
    pub fn clear(&mut self) {
        self.dead.extend(self.map.drain().map(|(_, (i, _))| i));
        self.dead.extend(self.blanks.drain().map(|(_, i)| i));
    }

    pub fn flush_dead(&mut self, window: &mut Window) {
        for img in self.dead.drain(..) {
            let _ = window.drop_image(img);
        }
    }

    /// Render (once) a generated static image of `w x h` logical px.
    #[allow(clippy::too_many_arguments)]
    pub fn generated(
        &mut self,
        id: &str,
        variant: u32,
        hue: f32,
        sat: f32,
        (w, h): (f32, f32),
        sf: f32,
        scale: u32,
        mask: Mask,
        bg: Rgb,
        light: bool,
        real: Option<&Arc<ArtImage>>,
        dither: bool,
        banded: bool,
    ) -> Arc<RenderImage> {
        let (pw, ph) = ((w * sf).round().max(1.0) as usize, (h * sf).round().max(1.0) as usize);
        let cell = cell_px(scale, sf);
        let epoch = self.grids.epoch();
        if epoch != self.grid_epoch {
            self.grid_epoch = epoch;
            self.clear();
        }
        let (gw, gh) = (pw.div_ceil(cell), ph.div_ceil(cell));
        let gkey = GridKey { id: id.to_string(), variant, gw: gw as u32, gh: gh as u32, mask, light, real: true, dither, banded };
        let (cached_grid, src) = match self.grids.lookup(&gkey, real) {
            Lookup::Ready(g) => (Some(g), if real.is_some() { 2 } else { 1 }),
            // Being prepared off-thread: flat placeholder now, the app repaints when done.
            Lookup::Pending => return self.blank(pw, ph, bg),
            Lookup::Absent => (None, 0),
        };
        let key = StaticKey { id: id.to_string(), variant, w: pw as u32, h: ph as u32, cell: cell as u32, light, hue10: (hue * 10.0) as u32, bg, mask, dither, banded, art: real.map_or(0, |a| Arc::as_ptr(a) as usize), src };
        self.tick += 1;
        if let Some((img, used)) = self.map.get_mut(&key) {
            *used = self.tick;
            self.hits += 1;
            return img.clone();
        }
        self.misses += 1;
        // Real art comes from the grid cache; only the generated landscape (no art exists)
        // is made here.
        let grid = match &cached_grid {
            Some(g) => g.clone(),
            None => {
                let gk = GridKey { real: false, ..gkey };
                Arc::new(compute(&mut self.generator, &gk, None))
            }
        };
        let pal = Palette::for_theme(hue, sat, light);
        let mut rgba = vec![0u8; gw * gh * 4];
        grid.to_rgba(&pal, bg, &mut rgba);
        let mut bgra = Vec::new();
        upscale_bgra(&rgba, gw, cell, pw, ph, &mut bgra);
        let img = render_image(bgra, pw as u32, ph as u32);
        self.map.insert(key, (img.clone(), self.tick));
        while self.map.len() > self.cap {
            let oldest = self.map.iter().min_by_key(|(_, (_, u))| *u).map(|(k, _)| k.clone());
            match oldest.and_then(|k| self.map.remove(&k)) {
                Some((img, _)) => self.dead.push(img),
                None => break,
            }
        }
        img
    }
}

/// Paint an already-rendered static image at 1:1 into the box.
pub fn static_image(img: Arc<RenderImage>) -> impl gpui::IntoElement {
    use gpui::Styled;
    canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window, _| {
            let _ = window.paint_image(bounds, bounds, Corners::default(), img.clone(), 0, false);
        },
    )
    .absolute()
    .size_full()
}
