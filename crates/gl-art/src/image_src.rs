use crate::{LevelGrid, Mask, Quant, bayer::quantize_opt};

/// Dither a real image. `luma` is `sw x sh` 8-bit luminance.
/// Area-downsamples to `w x h`, contrast-stretches (2nd..98th percentile), masks,
/// then Bayer-quantizes. `shift` is a parallax offset as a fraction of the width.
pub fn quantize_luma(
    luma: &[u8],
    sw: usize,
    sh: usize,
    w: usize,
    h: usize,
    mask: Mask,
    shift: f32,
) -> LevelGrid {
    quantize_luma_opt(luma, sw, sh, w, h, mask, shift, true)
}

/// Like [`quantize_luma`]; `dither` false rounds to flat levels instead of ordered dithering.
#[allow(clippy::too_many_arguments)]
pub fn quantize_luma_opt(
    luma: &[u8],
    sw: usize,
    sh: usize,
    w: usize,
    h: usize,
    mask: Mask,
    shift: f32,
    dither: impl Into<Quant>,
) -> LevelGrid {
    quantize_luma_mode(luma, sw, sh, w, h, mask, shift, dither, true)
}

/// Like [`quantize_luma_opt`]; `banded` false skips palette quantization entirely: the grid
/// keeps a smooth 0..=255 tone (`LevelGrid::smooth`) blended across the palette when rendered.
#[allow(clippy::too_many_arguments)]
pub fn quantize_luma_mode(
    luma: &[u8],
    sw: usize,
    sh: usize,
    w: usize,
    h: usize,
    mask: Mask,
    shift: f32,
    dither: impl Into<Quant>,
    banded: bool,
) -> LevelGrid {
    let dither = dither.into();
    assert_eq!(luma.len(), sw * sh);
    let mut grid = LevelGrid::new(w, h);
    grid.smooth = !banded;
    if w == 0 || h == 0 || sw == 0 || sh == 0 {
        return grid;
    }
    let off = (shift * sw as f32).round() as isize;
    let mut small = vec![0f32; w * h];
    for y in 0..h {
        let y0 = y * sh / h;
        let y1 = ((y + 1) * sh).div_ceil(h).clamp(y0 + 1, sh);
        for x in 0..w {
            let x0 = x * sw / w;
            let x1 = ((x + 1) * sw).div_ceil(w).clamp(x0 + 1, sw);
            let (mut sum, mut n) = (0u32, 0u32);
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let sx = (sx as isize + off).clamp(0, sw as isize - 1) as usize;
                    sum += luma[sy * sw + sx] as u32;
                    n += 1;
                }
            }
            small[y * w + x] = sum as f32 / n as f32;
        }
    }
    let mut hist = [0u32; 256];
    for &v in &small {
        hist[v as usize] += 1;
    }
    let total = small.len() as u32;
    let pct = |p: f32| {
        let target = (total as f32 * p) as u32;
        let mut acc = 0;
        for (i, &c) in hist.iter().enumerate() {
            acc += c;
            if acc > target {
                return i as f32;
            }
        }
        255.0
    };
    let (lo, hi) = (pct(0.02), pct(0.98));
    let span = (hi - lo).max(1.0);
    let mask = mask.bake(w, h);
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let val = ((small[i] - lo) / span).clamp(0.0, 1.0) * mask[i];
            grid.levels[i] = if banded {
                quantize_opt(val, x, y, dither)
            } else {
                (val * 255.0).round() as u8
            };
        }
    }
    grid
}

/// A small RGB copy of an image (row-major, 3 bytes per pixel) that supplies colour for
/// original-colour rendering; luma detail still comes from the full-size image.
#[derive(Clone, Debug, Default)]
pub struct Chroma {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

impl Chroma {
    pub fn is_valid(&self) -> bool {
        self.w > 0 && self.h > 0 && self.rgb.len() == self.w * self.h * 3
    }

    /// Bilinear colour at normalized (u, v) in 0..=1.
    fn sample(&self, u: f32, v: f32) -> [f32; 3] {
        let x = (u * self.w as f32 - 0.5).clamp(0.0, (self.w - 1) as f32);
        let y = (v * self.h as f32 - 0.5).clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let px = |xx: usize, yy: usize, c: usize| self.rgb[(yy * self.w + xx) * 3 + c] as f32;
        let mut out = [0.0; 3];
        for (c, o) in out.iter_mut().enumerate() {
            let top = px(x0, y0, c) * (1.0 - fx) + px(x1, y0, c) * fx;
            let bot = px(x0, y1, c) * (1.0 - fx) + px(x1, y1, c) * fx;
            *o = top * (1.0 - fy) + bot * fy;
        }
        out
    }
}

/// Where a source image lands in an output grid: the `src` rectangle (x, y, w, h in source
/// pixels) is scaled into the `dest` rectangle (x, y, w, h in grid cells). Cells outside
/// `dest` stay empty (page background).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub src: (usize, usize, usize, usize),
    pub dest: (usize, usize, usize, usize),
}

/// Options shared by the placed renderers.
#[derive(Clone, Copy, Debug)]
pub struct PlaceOpts {
    pub mask: Mask,
    /// Extra columns on each side of the visible window (the mask follows the window).
    pub pad: usize,
    /// Flip luma so bright art lands on a light page colour.
    pub invert: bool,
    pub dither: Quant,
    pub banded: bool,
}

/// Area-averaged luma for every output cell inside `place.dest`; `None` outside it.
fn sample_cells(
    luma: &[u8],
    sw: usize,
    sh: usize,
    place: Placement,
    w: usize,
    h: usize,
    invert: bool,
) -> Vec<Option<f32>> {
    let (sx, sy, scw, sch) = place.src;
    let (dx, dy, dw, dh) = place.dest;
    let mut out = vec![None; w * h];
    if dw == 0 || dh == 0 || scw == 0 || sch == 0 {
        return out;
    }
    for y in dy..(dy + dh).min(h) {
        let y0 = sy + (y - dy) * sch / dh;
        let y1 = (sy + ((y - dy + 1) * sch).div_ceil(dh)).clamp(y0 + 1, sh);
        for x in dx..(dx + dw).min(w) {
            let x0 = sx + (x - dx) * scw / dw;
            let x1 = (sx + ((x - dx + 1) * scw).div_ceil(dw)).clamp(x0 + 1, sw);
            let (mut sum, mut n) = (0u32, 0u32);
            for yy in y0.min(sh - 1)..y1 {
                for xx in x0.min(sw - 1)..x1 {
                    sum += luma[yy * sw + xx] as u32;
                    n += 1;
                }
            }
            let v = sum as f32 / n.max(1) as f32;
            out[y * w + x] = Some(if invert { 255.0 - v } else { v });
        }
    }
    out
}

/// Dither (or smooth-map) a placed image into a `w x h` grid of palette levels. Like
/// [`quantize_luma_mode`] but with an explicit crop/placement, a masked window and no shift:
/// panning is done by the caller sliding a window over the padded grid.
#[allow(clippy::too_many_arguments)]
pub fn quantize_placed(
    luma: &[u8],
    sw: usize,
    sh: usize,
    place: Placement,
    w: usize,
    h: usize,
    o: PlaceOpts,
) -> LevelGrid {
    let mut grid = LevelGrid::new(w, h);
    grid.smooth = !o.banded;
    if w == 0 || h == 0 || sw == 0 || sh == 0 || luma.len() != sw * sh {
        return grid;
    }
    let small = sample_cells(luma, sw, sh, place, w, h, o.invert);
    let mut hist = [0u32; 256];
    let mut total = 0u32;
    for v in small.iter().flatten() {
        hist[*v as usize] += 1;
        total += 1;
    }
    let pct = |p: f32| {
        let target = (total as f32 * p) as u32;
        let mut acc = 0;
        for (i, &c) in hist.iter().enumerate() {
            acc += c;
            if acc > target {
                return i as f32;
            }
        }
        255.0
    };
    let (lo, hi) = (pct(0.02), pct(0.98));
    let span = (hi - lo).max(1.0);
    let mask = o.mask.bake_window(w, h, o.pad);
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let Some(v) = small[i] else { continue };
            let val = ((v - lo) / span).clamp(0.0, 1.0) * mask[i];
            grid.levels[i] = if o.banded {
                quantize_opt(val, x, y, o.dither)
            } else {
                (val * 255.0).round() as u8
            };
        }
    }
    grid
}

/// Render a placed image in its original colours: each cell takes the colour of the picture
/// (colour from `chroma`, brightness detail from `luma`), faded into the page by the mask.
/// `levels` holds the coverage, `colors` the cell colours.
#[allow(clippy::too_many_arguments)]
pub fn color_placed(
    luma: &[u8],
    sw: usize,
    sh: usize,
    chroma: &Chroma,
    place: Placement,
    w: usize,
    h: usize,
    mask: Mask,
    pad: usize,
) -> LevelGrid {
    let mut grid = LevelGrid::new(w, h);
    if w == 0 || h == 0 || sw == 0 || sh == 0 || luma.len() != sw * sh || !chroma.is_valid() {
        return grid;
    }
    let small = sample_cells(luma, sw, sh, place, w, h, false);
    let mask = mask.bake_window(w, h, pad);
    let (sx, sy, scw, sch) = place.src;
    let (dx, dy, dw, dh) = place.dest;
    grid.colors = vec![0; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let Some(y_luma) = small[i] else { continue };
            // Source position of the cell centre, as a fraction of the whole image.
            let u = (sx as f32
                + (x - dx) as f32 / dw as f32 * scw as f32
                + 0.5 * scw as f32 / dw as f32)
                / sw as f32;
            let v = (sy as f32
                + (y - dy) as f32 / dh as f32 * sch as f32
                + 0.5 * sch as f32 / dh as f32)
                / sh as f32;
            let c = chroma.sample(u, v);
            // Keep the colour's hue but take brightness detail from the full-size luma.
            let c_luma = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
            let delta = y_luma - c_luma;
            for (dst, ch) in grid.colors[i * 3..i * 3 + 3].iter_mut().zip(c) {
                *dst = (ch + delta).clamp(0.0, 255.0).round() as u8;
            }
            grid.levels[i] = (mask[i] * 255.0).round() as u8;
        }
    }
    grid
}

/// Dominant hue (degrees) and a saturation suited to the palette, from RGBA pixels.
/// Saturation-and-value weighted hue histogram, so grey/dark pixels barely vote.
pub fn dominant_hue(rgba: &[u8]) -> (f32, f32) {
    let mut bins = [0f32; 36];
    let mut sat_sum = [0f32; 36];
    for px in rgba.as_chunks::<4>().0 {
        let (r, g, b) = (
            px[0] as f32 / 255.0,
            px[1] as f32 / 255.0,
            px[2] as f32 / 255.0,
        );
        let max = r.max(g).max(b);
        let d = max - r.min(g).min(b);
        if d < 0.05 || max < 0.1 {
            continue;
        }
        let s = d / max;
        let h = if max == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        } * 60.0;
        let bin = ((h / 10.0) as usize).min(35);
        let wgt = s * max;
        bins[bin] += wgt;
        sat_sum[bin] += s * wgt;
    }
    let (best, &score) = bins
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .unwrap();
    if score <= 0.0 {
        return (0.0, 0.06); // effectively monochrome
    }
    (
        best as f32 * 10.0 + 5.0,
        (sat_sum[best] / score).clamp(0.2, 0.8),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stretches_flat_gradient_to_full_range() {
        let (sw, sh) = (64, 16);
        let luma: Vec<u8> = (0..sh)
            .flat_map(|_| (0..sw).map(|x| (100 + x / 4) as u8))
            .collect();
        let g = quantize_luma(&luma, sw, sh, 32, 8, Mask::None, 0.0);
        assert!(g.levels.contains(&0));
        assert!(g.levels.contains(&4));
    }

    #[test]
    fn smooth_mode_keeps_full_tone_range() {
        let (sw, sh) = (64, 8);
        let luma: Vec<u8> = (0..sh)
            .flat_map(|_| (0..sw).map(|x| (x * 4) as u8))
            .collect();
        let g = quantize_luma_mode(&luma, sw, sh, 64, 8, Mask::None, 0.0, true, false);
        assert!(g.smooth);
        let mut distinct: Vec<u8> = g.levels.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert!(distinct.len() > 5, "{distinct:?}");
        let pal = crate::Palette::dark(200.0, 0.5);
        let mut out = vec![0u8; 64 * 8 * 4];
        g.to_rgba(&pal, [10, 10, 10], &mut out);
        assert_eq!(&out[..3], &[10, 10, 10]);
    }

    #[test]
    fn placed_render_leaves_cells_outside_the_destination_empty() {
        let (sw, sh) = (40, 40);
        let luma: Vec<u8> = (0..sw * sh).map(|i| 40 + (i % sw) as u8 * 5).collect();
        let place = Placement {
            src: (0, 0, sw, sh),
            dest: (2, 0, 6, 8),
        };
        let o = PlaceOpts {
            mask: Mask::None,
            pad: 0,
            invert: false,
            dither: crate::Dither::Off.into(),
            banded: true,
        };
        let g = quantize_placed(&luma, sw, sh, place, 10, 8, o);
        for y in 0..8 {
            assert_eq!(g.levels[y * 10], 0);
            assert_eq!(g.levels[y * 10 + 9], 0);
            assert!(g.levels[y * 10 + 6] > 0);
        }
    }

    #[test]
    fn original_colours_keep_the_picture_hue() {
        let (sw, sh) = (32, 32);
        let luma = vec![120u8; sw * sh];
        let chroma = Chroma {
            w: 2,
            h: 2,
            rgb: [200, 40, 40].repeat(4),
        };
        let place = Placement {
            src: (0, 0, sw, sh),
            dest: (0, 0, 8, 8),
        };
        let g = color_placed(&luma, sw, sh, &chroma, place, 8, 8, Mask::None, 0);
        assert_eq!(g.colors.len(), 8 * 8 * 3);
        let c = &g.colors[..3];
        assert!(c[0] > c[1] && c[0] > c[2], "{c:?}");
        assert_eq!(g.levels[0], 255);
        let mut rgba = vec![0u8; 8 * 8 * 4];
        g.to_rgba(&crate::Palette::dark(200.0, 0.5), [0, 0, 0], &mut rgba);
        assert_eq!(&rgba[..3], c);
    }

    #[test]
    fn hue_finds_red_and_ignores_grey() {
        let red: Vec<u8> = [200, 20, 20, 255].repeat(100);
        let (h, _) = dominant_hue(&red);
        assert!(!(15.0..=345.0).contains(&h));
        let grey: Vec<u8> = [90, 90, 90, 255].repeat(100);
        assert!(dominant_hue(&grey).1 < 0.1);
    }
}
