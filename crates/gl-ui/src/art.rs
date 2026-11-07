//! Bridges gl-art to GPUI's image path.
//!
//! Findings (see docs/SPIKE-GPUI.md): GPUI's sprite sampler is bilinear
//! (D3D11_FILTER_MIN_MAG_MIP_LINEAR), so a small grid stretched by the GPU would blur.
//! We pre-scale on the CPU with nearest-neighbour to the exact physical pixel size, so
//! GPU sampling is 1:1 texel-to-pixel and stays crisp. Images are BGRA.

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc, time::Instant};

use gl_art::{GenParams, Generator, LevelGrid, Mask, Palette, Rgb, dissolve_rgba};
use gpui::{App, Bounds, Corners, Pixels, RenderImage, Window, canvas};
use image::{Frame, RgbaImage};
use smallvec::SmallVec;

use crate::particles::Particles;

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
        for (d, s) in dst.chunks_mut(cell * 4).zip(src.chunks_exact(4)) {
            let px = [s[2], s[1], s[0], s[3]];
            for q in d.chunks_exact_mut(4) {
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
}

impl Default for ArtStyle {
    fn default() -> Self {
        Self { bg: [12, 13, 16], light: false, scale: 2, mask: Mask::Left, motion: true, particles: true, density: 520.0, parallax: true }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Look {
    params: GenParams,
    hue: f32,
    sat: f32,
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
    pub accent: Rgb,
    version: u64,
    /// Frozen preview mode: fixed time, no cursor interaction.
    pub fixed_time: Option<f32>,
}

impl HeroArt {
    pub fn new(seed_id: &str, hue: f32, sat: f32) -> Self {
        let look = Look { params: GenParams::from_hash(gl_core::stable_hash(seed_id)), hue, sat };
        Self {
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
            accent: [255, 255, 255],
            version: 0,
            fixed_time: None,
        }
    }

    /// Switch to another game's art. Dissolves unless motion is disabled.
    pub fn set_game(&mut self, id: &str, hue: f32, sat: f32) {
        let look = Look { params: GenParams::from_hash(gl_core::stable_hash(id)), hue, sat };
        if look == self.cur {
            return;
        }
        if self.style.motion && self.last.is_some() {
            self.prev = Some((self.cur, Instant::now()));
        } else {
            self.prev = None;
        }
        self.cur = look;
        self.version += 1;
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
        let mu_target = match (self.cursor, st.parallax && st.motion) {
            (Some((u, _)), true) => u - 0.5,
            _ => 0.0,
        };
        let before = self.mu;
        self.mu += (mu_target - self.mu) * (1.0 - (-dt * 7.0).exp());
        if (self.mu - mu_target).abs() < 0.0005 {
            self.mu = mu_target;
        }
        let parallax_moved = (self.mu - before).abs() > 1e-5;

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
        let animating = k.is_some()
            || (self.running && st.motion && self.fixed_time.is_none())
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
        self.generator.levels(&mut self.grid, gw, gh, &self.cur.params, self.t, st.mask, None, self.mu);
        self.rgba.resize(gw * gh * 4, 0);
        if let (Some(kk), Some((pl, _))) = (k, self.prev) {
            let ppal = Palette::for_theme(pl.hue, pl.sat, st.light);
            self.generator.levels(&mut self.grid_prev, gw, gh, &pl.params, self.t, st.mask, None, self.mu);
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
}

/// LRU of rendered static textures. Evicted images are queued in `dead` so the caller can
/// free their atlas space with `Window::drop_image`.
pub struct ImageCache {
    map: HashMap<StaticKey, (Arc<RenderImage>, u64)>,
    tick: u64,
    cap: usize,
    pub dead: Vec<Arc<RenderImage>>,
    generator: Generator,
    grid: LevelGrid,
    pub hits: u64,
    pub misses: u64,
}

impl ImageCache {
    pub fn new(cap: usize) -> Self {
        Self { map: HashMap::new(), tick: 0, cap, dead: Vec::new(), generator: Generator::new(), grid: LevelGrid::default(), hits: 0, misses: 0 }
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
    ) -> Arc<RenderImage> {
        let (pw, ph) = ((w * sf).round().max(1.0) as usize, (h * sf).round().max(1.0) as usize);
        let cell = cell_px(scale, sf);
        let key = StaticKey { id: id.to_string(), variant, w: pw as u32, h: ph as u32, cell: cell as u32, light, hue10: (hue * 10.0) as u32, bg };
        self.tick += 1;
        if let Some((img, used)) = self.map.get_mut(&key) {
            *used = self.tick;
            self.hits += 1;
            return img.clone();
        }
        self.misses += 1;
        let (gw, gh) = (pw.div_ceil(cell), ph.div_ceil(cell));
        let hash = gl_core::stable_hash(id) ^ (variant as u64).wrapping_mul(0x9E37_79B9);
        let params = GenParams::from_hash(hash);
        let t = 4.0 + (hash % 400) as f32 / 10.0;
        self.generator.levels(&mut self.grid, gw, gh, &params, t, mask, None, 0.0);
        let pal = Palette::for_theme(hue, sat, light);
        let mut rgba = vec![0u8; gw * gh * 4];
        self.grid.to_rgba(&pal, bg, &mut rgba);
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
