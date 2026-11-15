//! Bridges gl-art to GPUI's image path.
//!
//! Findings (see docs/SPIKE-GPUI.md): GPUI's sprite sampler is bilinear
//! (D3D11_FILTER_MIN_MAG_MIP_LINEAR), so a small grid stretched by the GPU would blur.
//! We pre-scale on the CPU with nearest-neighbour to the exact physical pixel size, so
//! GPU sampling is 1:1 texel-to-pixel and stays crisp. Images are BGRA.

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc, time::Instant};

use gl_art::{GenParams, Generator, Quant, LevelGrid, Mask, Palette, PlaceOpts, Placement, Rgb, color_placed, dissolve_rgba, quantize_placed};
use gpui::{App, Bounds, Corners, Pixels, RenderImage, Window, canvas};
use image::{Frame, RgbaImage};
use smallvec::SmallVec;

use crate::{
    backend::ArtImage,
    gridcache::{GridCache, GridKey, Lookup, compute},
    particles::{Particles, Shape},
};

/// How real art is fitted to its box.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fit {
    /// Fill the box, cropping whatever overflows (headers).
    Cover,
    /// Show as much of the picture as possible: the whole image when its shape is close to the
    /// box's, otherwise a small margin is left and only the overflow is cropped (cards).
    Contain,
}

/// Cards show the whole cover; every other mask fills its box.
pub fn fit_for(mask: Mask) -> Fit {
    if mask == Mask::Cover { Fit::Contain } else { Fit::Cover }
}

/// Largest share of a box that may stay empty when fitting with [`Fit::Contain`].
const MAX_BAR: f32 = 0.10;

/// Where a `sw x sh` image lands in a `gw x gh` grid.
pub fn placement(sw: usize, sh: usize, gw: usize, gh: usize, fit: Fit) -> Placement {
    let full = (0, 0, gw, gh);
    if fit == Fit::Cover {
        // Largest rectangle with the grid's aspect, centred and biased a little toward the top.
        let (cw, ch) = if sw * gh > sh * gw { ((sh * gw / gh).max(1), sh) } else { (sw, (sw * gh / gw).max(1)) };
        return Placement { src: ((sw - cw) / 2, ((sh - ch) as f32 * 0.35) as usize, cw, ch), dest: full };
    }
    let (a_art, a_box) = (sw as f32 / sh as f32, gw as f32 / gh as f32);
    if a_art >= a_box {
        // Wider than the box: fits the width, leaves bars above and below.
        let used = (a_box / a_art).max(1.0 - MAX_BAR);
        let dh = ((gh as f32 * used).round() as usize).clamp(1, gh);
        let visible = (gw as f32 / (dh as f32 * a_art)).min(1.0);
        let cw = ((sw as f32 * visible).round() as usize).clamp(1, sw);
        Placement { src: ((sw - cw) / 2, 0, cw, sh), dest: (0, (gh - dh) / 2, gw, dh) }
    } else {
        let used = (a_art / a_box).max(1.0 - MAX_BAR);
        let dw = ((gw as f32 * used).round() as usize).clamp(1, gw);
        let visible = (gh as f32 / (dw as f32 / a_art)).min(1.0);
        let ch = ((sh as f32 * visible).round() as usize).clamp(1, sh);
        Placement { src: (0, ((sh - ch) as f32 * 0.3) as usize, sw, ch), dest: ((gw - dw) / 2, 0, dw, gh) }
    }
}

/// Render a real image into a `gw x gh` grid (the middle `gw - 2 * pad` columns are the
/// visible window; the padding exists so the hero can pan without running off the picture).
/// `invert` flips luma for light themes so bright image areas land on the light page colour;
/// `tint` false keeps the picture's own colours.
#[allow(clippy::too_many_arguments)]
pub fn real_grid(art: &ArtImage, gw: usize, gh: usize, pad: usize, fit: Fit, mask: Mask, invert: bool, dither: Quant, banded: bool, tint: bool) -> LevelGrid {
    if gw == 0 || gh == 0 || art.w == 0 || art.h == 0 || art.luma.len() != art.w * art.h {
        return LevelGrid::new(gw, gh);
    }
    let place = placement(art.w, art.h, gw, gh, fit);
    if !tint && let Some(c) = art.chroma.as_ref().filter(|c| c.is_valid()) {
        return color_placed(&art.luma, art.w, art.h, c, place, gw, gh, mask, pad);
    }
    quantize_placed(&art.luma, art.w, art.h, place, gw, gh, PlaceOpts { mask, pad, invert, dither, banded })
}

/// Cache key for a padded hero grid: (image, grid size, pad, mask, light, dither, banded, tint).
type RealKey = (usize, u32, u32, u32, Mask, bool, Quant, bool, bool);

/// Quantized real-art grids for the hero, cached per (image, padded grid size, mask, theme,
/// style). Panning slides a window over a grid, so a pan never recomputes anything.
#[derive(Default)]
pub struct RealGrids {
    map: HashMap<RealKey, LevelGrid>,
}

impl RealGrids {
    #[allow(clippy::too_many_arguments)]
    pub fn get(&mut self, art: &Arc<ArtImage>, gw: usize, gh: usize, pad: usize, mask: Mask, invert: bool, dither: Quant, banded: bool, tint: bool) -> &LevelGrid {
        if self.map.len() > 12 {
            self.map.clear();
        }
        let key = (Arc::as_ptr(art) as usize, gw as u32, gh as u32, pad as u32, mask, invert, dither, banded, tint);
        self.map.entry(key).or_insert_with(|| real_grid(art, gw, gh, pad, Fit::Cover, mask, invert, dither, banded, tint))
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// Largest cursor-plus-drift offset (in `mu` units) the pan can reach.
const MU_MAX: f32 = 0.8;
/// Share of the width that a full unit of `mu` moves the art.
const PAN_RANGE: f32 = 0.06;

/// Pan distance in grid cells for an offset `mu`.
fn pan_cells(mu: f32, gw: usize) -> f32 {
    mu.clamp(-MU_MAX, MU_MAX) * PAN_RANGE * gw as f32
}

/// Extra columns kept on each side of a real-art grid so the pan always has picture to show.
fn pan_pad(gw: usize) -> usize {
    (MU_MAX * PAN_RANGE * gw as f32).ceil() as usize + 2
}

/// Wrap tightly packed BGRA bytes as a GPUI image.
pub fn render_image(bgra: Vec<u8>, w: u32, h: u32) -> Arc<RenderImage> {
    // RgbaImage is just a byte container here; GPUI treats the bytes as BGRA.
    let buf = RgbaImage::from_raw(w, h, bgra).expect("buffer size");
    Arc::new(RenderImage::new(SmallVec::from_elem(Frame::new(buf), 1)))
}

/// Nearest-neighbour upscale of an RGBA grid (`gw` wide) by integer `cell`, starting `xoff`
/// pixels into the scaled image and cropped to `pw x ph`, written as BGRA. `out` is resized
/// to `pw*ph*4`. The grid must cover `xoff + pw` pixels.
pub fn upscale_bgra(rgba: &[u8], gw: usize, cell: usize, xoff: usize, pw: usize, ph: usize, out: &mut Vec<u8>) {
    out.resize(pw * ph * 4, 0);
    let row_bytes = pw * 4;
    for y in 0..ph {
        if y % cell != 0 {
            out.copy_within((y - 1) * row_bytes..y * row_bytes, y * row_bytes);
            continue;
        }
        let src = &rgba[(y / cell) * gw * 4..(y / cell + 1) * gw * 4];
        let dst = &mut out[y * row_bytes..(y + 1) * row_bytes];
        // The first cell may start before the crop; `skip` pixels of it are dropped.
        let mut skip = xoff % cell;
        let mut x = 0;
        for s in src.as_chunks::<4>().0.iter().skip(xoff / cell) {
            let px = [s[2], s[1], s[0], s[3]];
            let n = (cell - skip).min(pw - x);
            for q in dst[x * 4..(x + n) * 4].as_chunks_mut::<4>().0 {
                q.copy_from_slice(&px);
            }
            x += n;
            skip = 0;
            if x >= pw {
                break;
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
    /// Dither pattern and tone count; `Dither::Off` as the pattern renders flat banded levels.
    pub dither: Quant,
    /// Reduce real art to the palette's five levels; false keeps a smooth tone range.
    pub banded: bool,
    /// Tint real art with the game's palette; false keeps the picture's own colours.
    pub tint: bool,
    pub particle_shape: Shape,
    /// Duration multiplier for the dissolve between games (`Derived::motion_speed`).
    pub motion_speed: f32,
    /// How far the hero art is pulled toward the page colour, 0 (full brightness) to 0.8.
    pub art_dim: f32,
}

/// Pull every pixel of an RGBA buffer toward `bg` by `amount` (0 leaves it as is).
pub fn dim_rgba(rgba: &mut [u8], bg: Rgb, amount: f32) {
    let k = amount.clamp(0.0, 1.0);
    if k <= 0.0 {
        return;
    }
    let keep = ((1.0 - k) * 256.0) as u32;
    let take = 256 - keep;
    for px in rgba.as_chunks_mut::<4>().0 {
        for c in 0..3 {
            px[c] = ((px[c] as u32 * keep + bg[c] as u32 * take) >> 8) as u8;
        }
    }
}

impl Default for ArtStyle {
    fn default() -> Self {
        Self { bg: [12, 13, 16], light: false, scale: 2, mask: Mask::Left, motion: true, particles: true, density: 520.0, parallax: true, dither: Quant::default(), banded: true, tint: true, particle_shape: Shape::Specks, motion_speed: 1.0, art_dim: 0.0 }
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
    /// A look that arrived mid-dissolve; shown once the current dissolve finishes so a
    /// transition never jumps.
    queued: Option<Look>,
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
    /// Last pan offset painted, in physical pixels (real art repaints when it changes).
    last_pan: i32,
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
            queued: None,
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
            last_pan: 0,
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
        if self.prev.is_some() {
            // Mid-dissolve: finish the one in flight, then go on to the newest look.
            self.queued = if look == self.cur { None } else { Some(look) };
            return;
        }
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
        // One spare column so the picture can slide by a fraction of a cell.
        let gwx = gw + 1;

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
        // Real art pans in whole physical pixels over a fixed grid (the dither moves with the
        // picture), so only a pixel change needs a new frame; generated art takes `mu`
        // continuously.
        let pan_px = (pan_cells(self.mu, gw) * cell as f32).round() as i32;
        let parallax_moved = if self.cur.real.is_some() && self.prev.is_none() {
            pan_px != self.last_pan
        } else {
            (self.mu - before).abs() > 1e-5
        };
        self.last_pan = pan_px;

        // Dissolve progress.
        let mut k = None;
        if let Some((_, started)) = self.prev {
            let kk = started.elapsed().as_secs_f32() / (DISSOLVE_SECS * st.motion_speed.max(0.1));
            if kk >= 1.0 {
                self.prev = None;
                // Do not reuse the last (almost finished) dissolve frame as the settled image.
                self.last_key = None;
                if let Some(next) = self.queued.take() {
                    self.prev = Some((self.cur.clone(), Instant::now()));
                    self.cur = next;
                    self.version += 1;
                    k = Some(0.0);
                }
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
        let fg = FillArgs { size: (gwx, gh), vis_w: gw, t: self.t, mu: self.mu, pan_px, cell, style: st };
        fill_grid(&mut self.generator, &mut self.real_grids, &self.cur, &mut self.grid, &fg);
        self.rgba.resize(gwx * gh * 4, 0);
        if let (Some(kk), Some((pl, _))) = (k, self.prev.as_ref()) {
            let ppal = Palette::for_theme(pl.hue, pl.sat, st.light);
            fill_grid(&mut self.generator, &mut self.real_grids, pl, &mut self.grid_prev, &fg);
            dissolve_rgba((&self.grid_prev, &ppal), (&self.grid, &pal), kk, st.bg, &mut self.rgba);
        } else {
            self.grid.to_rgba(&pal, st.bg, &mut self.rgba);
        }
        // Dim the picture, not the particles drawn over it.
        dim_rgba(&mut self.rgba, st.bg, st.art_dim);
        if particles_on {
            self.particles.set_shape(st.particle_shape);
            self.particles.set_field(gwx, gh, st.density);
            let cur = self.cursor.map(|(u, v)| (u * gw as f32, v * gh as f32));
            for (ux, uy, n) in self.pending_bursts.drain(..) {
                self.particles.burst(ux * gw as f32, uy * gh as f32, n);
            }
            let step = if self.running && self.fixed_time.is_none() { dt } else { 0.0 };
            self.particles.step(step, self.t, gwx, gh, cur, st.motion);
            self.particles.draw(&mut self.rgba, gwx, gh, &pal, self.accent, self.t);
        } else {
            self.pending_bursts.clear();
            self.particles.clear_ambient();
        }
        let gen_ms = g0.elapsed().as_secs_f32() * 1e3;

        // 2. Nearest-neighbour pre-scale to physical pixels, BGRA.
        let s0 = Instant::now();
        let mut buf = std::mem::take(&mut self.bgra);
        let xoff = if self.cur.real.is_some() { pan_px.rem_euclid(cell as i32) as usize } else { 0 };
        upscale_bgra(&self.rgba, gwx, cell, xoff, pw, ph, &mut buf);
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

/// Everything `fill_grid` needs besides the look and the output.
struct FillArgs {
    /// Output grid size in cells (visible width plus the spare column).
    size: (usize, usize),
    /// Visible width in cells (before the spare column).
    vis_w: usize,
    t: f32,
    mu: f32,
    /// Real-art pan in physical pixels.
    pan_px: i32,
    cell: usize,
    style: ArtStyle,
}

/// Fill `out` with the grid for one look: real art when present (a window slid over the
/// padded grid), else the generated landscape.
fn fill_grid(gen_: &mut Generator, cache: &mut RealGrids, look: &Look, out: &mut LevelGrid, a: &FillArgs) {
    let (gwx, gh) = a.size;
    let st = &a.style;
    gen_.dither = st.dither;
    match &look.real {
        Some(img) => {
            let pad = pan_pad(a.vis_w);
            let total = gwx + 2 * pad;
            let g = cache.get(img, total, gh, pad, st.mask, st.light, st.dither, st.banded, st.tint);
            let start = (pad as i32 + a.pan_px.div_euclid(a.cell as i32)).clamp(0, (total - gwx) as i32) as usize;
            out.w = gwx;
            out.h = gh;
            out.smooth = g.smooth;
            out.levels.clear();
            out.colors.clear();
            for y in 0..gh {
                let row = y * total + start;
                out.levels.extend_from_slice(&g.levels[row..row + gwx]);
                if !g.colors.is_empty() {
                    out.colors.extend_from_slice(&g.colors[row * 3..(row + gwx) * 3]);
                }
            }
        }
        None => {
            out.colors.clear();
            gen_.levels(out, gwx, gh, &look.params, a.t, st.mask, None, a.mu);
        }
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
    pub dither: Quant,
    pub banded: bool,
    pub tint: bool,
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
        dither: Quant,
        banded: bool,
        tint: bool,
    ) -> Arc<RenderImage> {
        let (pw, ph) = ((w * sf).round().max(1.0) as usize, (h * sf).round().max(1.0) as usize);
        let cell = cell_px(scale, sf);
        let epoch = self.grids.epoch();
        if epoch != self.grid_epoch {
            self.grid_epoch = epoch;
            self.clear();
        }
        let (gw, gh) = (pw.div_ceil(cell), ph.div_ceil(cell));
        let gkey = GridKey { id: id.to_string(), variant, gw: gw as u32, gh: gh as u32, mask, light, real: true, dither, banded, tint };
        let (cached_grid, src) = match self.grids.lookup(&gkey, real) {
            Lookup::Ready(g) => (Some(g), if real.is_some() { 2 } else { 1 }),
            // Being prepared off-thread: flat placeholder now, the app repaints when done.
            Lookup::Pending => return self.blank(pw, ph, bg),
            Lookup::Absent => (None, 0),
        };
        let key = StaticKey { id: id.to_string(), variant, w: pw as u32, h: ph as u32, cell: cell as u32, light, hue10: (hue * 10.0) as u32, bg, mask, dither, banded, tint, art: real.map_or(0, |a| Arc::as_ptr(a) as usize), src };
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
                let gk = GridKey { real: false, tint: true, ..gkey };
                Arc::new(compute(&mut self.generator, &gk, None))
            }
        };
        let pal = Palette::for_theme(hue, sat, light);
        let mut rgba = vec![0u8; gw * gh * 4];
        grid.to_rgba(&pal, bg, &mut rgba);
        let mut bgra = Vec::new();
        upscale_bgra(&rgba, gw, cell, 0, pw, ph, &mut bgra);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimming_blends_toward_the_page_colour_and_keeps_alpha() {
        let bg = [10, 20, 30];
        let src = [200u8, 100, 0, 255, 10, 20, 30, 255];
        let mut none = src;
        dim_rgba(&mut none, bg, 0.0);
        assert_eq!(none, src, "zero dim must not touch the buffer");
        let mut half = src;
        dim_rgba(&mut half, bg, 0.5);
        assert_eq!(half[3], 255);
        // Halfway, give or take rounding.
        for (got, want) in [(half[0], 105), (half[1], 60), (half[2], 15)] {
            assert!((got as i32 - want).abs() <= 1, "{got} vs {want}");
        }
        // Page-coloured cells stay page-coloured.
        assert!(half[4..7].iter().zip(bg).all(|(g, b)| (*g as i32 - b as i32).abs() <= 1));
        // More dimming is never brighter than less.
        let (mut a, mut b) = (src, src);
        dim_rgba(&mut a, bg, 0.25);
        dim_rgba(&mut b, bg, 0.75);
        assert!(b[0] < a[0] && a[0] < src[0]);
        // Full dim lands on the page colour.
        let mut full = src;
        dim_rgba(&mut full, bg, 1.0);
        assert_eq!(&full[..3], &bg);
    }

    #[test]
    fn cover_fit_fills_the_grid_from_the_centre() {
        let p = placement(1000, 500, 40, 40, Fit::Cover);
        assert_eq!(p.dest, (0, 0, 40, 40));
        assert_eq!((p.src.2, p.src.3), (500, 500));
        assert_eq!(p.src.0, 250);
    }

    #[test]
    fn contain_fit_shows_the_whole_picture_when_the_shapes_are_close() {
        // 2:3 cover in a 5:7 card: nothing is cropped, thin bars at the sides.
        let p = placement(600, 900, 50, 70, Fit::Contain);
        assert_eq!((p.src.2, p.src.3 >= 890), (600, true), "{:?}", p.src);
        assert!(p.dest.2 < 50 && p.dest.2 >= 45, "{:?}", p.dest);
        assert_eq!((p.dest.1, p.dest.3), (0, 70));
    }

    #[test]
    fn contain_fit_crops_only_the_overflow_for_very_different_shapes() {
        // A wide banner in a tall card keeps the bars small and crops the sides.
        let p = placement(920, 430, 50, 70, Fit::Contain);
        assert!(p.dest.3 >= 62, "{:?}", p.dest);
        assert!(p.src.2 < 920 && p.src.3 == 430, "{:?}", p.src);
    }

    #[test]
    fn upscale_offset_starts_inside_the_first_cell() {
        // Two cells, cell 3, 6 px wide image; start 1 px in, 4 px wide crop.
        let rgba = [10, 0, 0, 255, 20, 0, 0, 255, 30, 0, 0, 255];
        let mut out = Vec::new();
        upscale_bgra(&rgba, 3, 3, 1, 4, 1, &mut out);
        let reds: Vec<u8> = out.chunks(4).map(|p| p[2]).collect();
        assert_eq!(reds, vec![10, 10, 20, 20]);
    }

    #[test]
    fn pan_window_stays_inside_the_padded_grid() {
        for gw in [40usize, 400, 960] {
            let pad = pan_pad(gw);
            let max = pan_cells(10.0, gw).ceil() as usize;
            assert!(pad > max, "gw {gw}: pad {pad} max {max}");
        }
    }
}
