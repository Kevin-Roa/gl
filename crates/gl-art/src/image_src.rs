use crate::{LevelGrid, Mask, bayer::quantize_opt};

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
    dither: bool,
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
    dither: bool,
    banded: bool,
) -> LevelGrid {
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
            grid.levels[i] = if banded { quantize_opt(val, x, y, dither) } else { (val * 255.0).round() as u8 };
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
        let luma: Vec<u8> = (0..sh).flat_map(|_| (0..sw).map(|x| (x * 4) as u8)).collect();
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
    fn hue_finds_red_and_ignores_grey() {
        let red: Vec<u8> = [200, 20, 20, 255].repeat(100);
        let (h, _) = dominant_hue(&red);
        assert!(!(15.0..=345.0).contains(&h));
        let grey: Vec<u8> = [90, 90, 90, 255].repeat(100);
        assert!(dominant_hue(&grey).1 < 0.1);
    }
}
