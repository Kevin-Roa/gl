use crate::{Palette, Rgb, bayer::threshold};

/// Coarse grid of levels 0..=4 (row-major).
#[derive(Clone, Debug, Default)]
pub struct LevelGrid {
    pub w: usize,
    pub h: usize,
    pub levels: Vec<u8>,
}

impl LevelGrid {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            levels: vec![0; w * h],
        }
    }

    pub fn resize(&mut self, w: usize, h: usize) {
        self.w = w;
        self.h = h;
        self.levels.resize(w * h, 0);
    }

    /// Write RGBA8 into `out` (len >= w*h*4).
    pub fn to_rgba(&self, pal: &Palette, bg: Rgb, out: &mut [u8]) {
        let lut = lut(pal, bg);
        for (px, &lv) in out.as_chunks_mut::<4>().0.iter_mut().zip(&self.levels) {
            px.copy_from_slice(&lut[lv as usize]);
        }
    }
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
    let (la, lb) = (lut(a.1, bg), lut(b.1, bg));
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
