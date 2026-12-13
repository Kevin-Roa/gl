use crate::{Palette, Rgb, bayer::threshold};

/// Coarse grid of levels 0..=4 (row-major). When `smooth` is set the values are instead a
/// continuous tone 0..=255 that is blended across the five palette stops (no banding).
#[derive(Clone, Debug, Default)]
pub struct LevelGrid {
    pub w: usize,
    pub h: usize,
    pub levels: Vec<u8>,
    pub smooth: bool,
    /// Original-colour art: three bytes (RGB) per cell, with `levels` as the 0..=255 coverage
    /// that fades the cell into the page background. Empty for tinted grids.
    pub colors: Vec<u8>,
}

impl LevelGrid {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            levels: vec![0; w * h],
            smooth: false,
            colors: Vec::new(),
        }
    }

    pub fn resize(&mut self, w: usize, h: usize) {
        self.w = w;
        self.h = h;
        self.levels.resize(w * h, 0);
    }

    /// Write RGBA8 into `out` (len >= w*h*4).
    pub fn to_rgba(&self, pal: &Palette, bg: Rgb, out: &mut [u8]) {
        if self.colors.len() == self.levels.len() * 3 {
            let cells = out
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(&self.levels)
                .zip(self.colors.as_chunks::<3>().0);
            for ((px, &a), c) in cells {
                let k = a as u32;
                let mix =
                    |i: usize| ((bg[i] as u32 * (255 - k) + c[i] as u32 * k + 127) / 255) as u8;
                px.copy_from_slice(&[mix(0), mix(1), mix(2), 255]);
            }
            return;
        }
        let lut = grid_lut(self, pal, bg);
        for (px, &lv) in out.as_chunks_mut::<4>().0.iter_mut().zip(&self.levels) {
            px.copy_from_slice(&lut[lv as usize]);
        }
    }
}

/// Colour table for a grid: 5 entries when banded, 256 when smooth.
fn grid_lut(g: &LevelGrid, pal: &Palette, bg: Rgb) -> Vec<[u8; 4]> {
    if g.smooth {
        smooth_lut(pal, bg)
    } else {
        lut(pal, bg).to_vec()
    }
}

/// 256 tones blended linearly across the stops background, palette 1..=4.
pub fn smooth_lut(pal: &Palette, bg: Rgb) -> Vec<[u8; 4]> {
    let stops = [bg, pal.0[0], pal.0[1], pal.0[2], pal.0[3]];
    (0..256)
        .map(|v| {
            let p = v as f32 / 255.0 * 4.0;
            let i = (p.floor() as usize).min(3);
            let f = p - i as f32;
            let m = |c: usize| {
                (stops[i][c] as f32 + (stops[i + 1][c] as f32 - stops[i][c] as f32) * f).round()
                    as u8
            };
            [m(0), m(1), m(2), 255]
        })
        .collect()
}

fn lut(pal: &Palette, bg: Rgb) -> [[u8; 4]; 5] {
    let c = |c: Rgb| [c[0], c[1], c[2], 255];
    [c(bg), c(pal.0[0]), c(pal.0[1]), c(pal.0[2]), c(pal.0[3])]
}

/// Ordered-dither dissolve from `a` to `b` (`k` in 0..=1). Both grids must share a size.
pub fn dissolve_rgba(
    a: (&LevelGrid, &Palette),
    b: (&LevelGrid, &Palette),
    k: f32,
    bg: Rgb,
    out: &mut [u8],
) {
    debug_assert_eq!((a.0.w, a.0.h), (b.0.w, b.0.h));
    if !a.0.colors.is_empty() || !b.0.colors.is_empty() {
        // Original-colour grids have no lookup table: render both, then pick per pixel.
        let n = a.0.levels.len().min(out.len() / 4);
        let (mut ra, mut rb) = (vec![0u8; n * 4], vec![0u8; n * 4]);
        a.0.to_rgba(a.1, bg, &mut ra);
        b.0.to_rgba(b.1, bg, &mut rb);
        let kk = k.clamp(0.0, 1.0) * 16.0;
        let w = a.0.w;
        for i in 0..n {
            let src = if kk > threshold(i % w, i / w) as f32 {
                &rb
            } else {
                &ra
            };
            out[i * 4..i * 4 + 4].copy_from_slice(&src[i * 4..i * 4 + 4]);
        }
        return;
    }
    let (la, lb) = (grid_lut(a.0, a.1, bg), grid_lut(b.0, b.1, bg));
    let kk = k.clamp(0.0, 1.0) * 16.0;
    let w = a.0.w;
    for (i, px) in out
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
        .take(a.0.levels.len())
    {
        let (x, y) = (i % w, i / w);
        // Matches the reference: a pixel shows the new grid once k*16 passes its threshold.
        let use_new = kk > threshold(x, y) as f32;
        let c = if use_new {
            lb[b.0.levels[i] as usize]
        } else {
            la[a.0.levels[i] as usize]
        };
        px.copy_from_slice(&c);
    }
}
