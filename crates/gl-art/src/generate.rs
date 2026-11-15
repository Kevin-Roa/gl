use crate::{LevelGrid, Mask, bayer::quantize_opt};

/// Per-game parameters for the generated landscape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GenParams {
    /// Horizon (0..1 from top).
    pub hz: f32,
    /// Sun x for hero layouts.
    pub sx: f32,
    /// Sun x for cover layouts.
    pub csx: f32,
    /// Sun height above horizon.
    pub sh: f32,
    /// Sun radius.
    pub sr: f32,
    /// Ridge frequency multiplier.
    pub f: f32,
    pub seed: f32,
}

impl GenParams {
    /// Deterministic parameters derived from a stable hash (e.g. of the game id).
    pub fn from_hash(hash: u64) -> Self {
        let mut s = hash ^ 0x9E37_79B9_7F4A_7C15;
        let mut next = move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 40) as f32 / (1u64 << 24) as f32
        };
        Self {
            hz: 0.50 + next() * 0.24,
            sx: 0.25 + next() * 0.57,
            csx: 0.30 + next() * 0.40,
            sh: 0.07 + next() * 0.23,
            sr: 0.05 + next() * 0.11,
            f: 0.5 + next() * 2.2,
            seed: 0.4 + next() * 9.0,
        }
    }
}

impl Default for GenParams {
    fn default() -> Self {
        Self {
            hz: 0.62,
            sx: 0.72,
            csx: 0.5,
            sh: 0.16,
            sr: 0.11,
            f: 1.0,
            seed: 1.3,
        }
    }
}

fn noise(x: f32) -> f32 {
    x.sin() * 0.5 + (x * 2.13 + 1.7).sin() * 0.3 + (x * 4.71 + 0.3).sin() * 0.2
}

const AMPS: [f32; 3] = [0.11, 0.08, 0.05];
const FRS: [f32; 3] = [1.6, 2.9, 5.2];
const SPS: [f32; 3] = [0.015, 0.04, 0.09];
const PAR: [f32; 3] = [0.03, 0.07, 0.14];
const SHADE: [f32; 3] = [0.34, 0.20, 0.08];
const RIM: [f32; 3] = [0.30, 0.24, 0.18];

/// Reusable scratch + mask cache for the generated landscape.
#[derive(Default)]
pub struct Generator {
    ridges: [Vec<f32>; 3],
    mask_key: Option<(usize, usize, Mask)>,
    mask: Vec<f32>,
    /// Pattern and tone count used to reduce the landscape to levels (`Dither::Off` for flat bands).
    pub dither: crate::Quant,
}

impl Generator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fill `out` with the landscape at time `t` (seconds).
    /// `sun_x` overrides the sun position; `mu` is horizontal parallax in -0.5..0.5.
    #[allow(clippy::too_many_arguments)]
    pub fn levels(
        &mut self,
        out: &mut LevelGrid,
        w: usize,
        h: usize,
        p: &GenParams,
        t: f32,
        mask: Mask,
        sun_x: Option<f32>,
        mu: f32,
    ) {
        out.resize(w, h);
        out.smooth = false;
        if self.mask_key != Some((w, h, mask)) {
            self.mask = mask.bake(w, h);
            self.mask_key = Some((w, h, mask));
        }
        let asp = w as f32 / h as f32;
        let hz = p.hz;

        for i in 0..3 {
            let base = hz + i as f32 * 0.075;
            let r = &mut self.ridges[i];
            r.resize(w, 0.0);
            for (x, slot) in r.iter_mut().enumerate() {
                let u = (x as f32 + 0.5) / w as f32 + mu * PAR[i];
                let n = noise(
                    u * FRS[i] * p.f * asp.min(3.0) * 1.4
                        + t * SPS[i] * 6.0
                        + p.seed * (i as f32 + 1.3),
                );
                *slot = base - AMPS[i] * (0.55 + 0.45 * n);
            }
        }

        let hero = mask.is_hero();
        let sx = sun_x.unwrap_or(if hero { p.sx } else { p.csx });
        let sy = hz - p.sh;
        let sr = (if hero { p.sr } else { p.sr * 1.7 }) * (1.0 + 0.02 * (t * 1.3).sin());
        let px1 = 1.01 / h as f32;
        let ridges = [&self.ridges[0], &self.ridges[1], &self.ridges[2]];

        for y in 0..h {
            let v = (y as f32 + 0.5) / h as f32;
            let sky = if v < hz {
                0.58 * (1.0 - (hz - v) / hz).powf(2.4)
            } else {
                0.05
            };
            let ay = v - sy;
            let row = y * w;
            for x in 0..w {
                let u = (x as f32 + 0.5) / w as f32;
                let ax = (u - sx) * asp;
                let d = (ax * ax + ay * ay).sqrt();
                let mut val = sky;
                if d < sr {
                    val = 1.0 - 0.16 * (d / sr);
                } else if d < sr + 0.6 {
                    // Beyond ~0.6 the glow is < 0.001 and cannot change a level.
                    val += 0.38 * (-(d - sr) * 10.0).exp();
                }
                for (k, r) in ridges.iter().enumerate() {
                    let rr = r[x];
                    if v >= rr {
                        let dd = v - rr;
                        val = SHADE[k]
                            + if dd < px1 { RIM[k] } else { 0.0 }
                            + 0.1 * (1.0 - dd * 6.0).max(0.0);
                    }
                }
                val *= self.mask[row + x];
                out.levels[row + x] = quantize_opt(val, x, y, self.dither);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_in_range() {
        let p = GenParams::from_hash(42);
        let (mut a, mut b) = (LevelGrid::default(), LevelGrid::default());
        let mut g = Generator::new();
        g.levels(&mut a, 160, 50, &p, 1.0, Mask::Left, None, 0.0);
        g.levels(&mut b, 160, 50, &p, 1.0, Mask::Left, None, 0.0);
        assert_eq!(a.levels, b.levels);
        assert!(a.levels.iter().all(|&l| l <= 4));
        assert!(a.levels.iter().any(|&l| l > 0));
    }

    #[test]
    fn ridges_drift_over_time() {
        let p = GenParams::default();
        let (mut a, mut b) = (LevelGrid::default(), LevelGrid::default());
        let mut g = Generator::new();
        g.levels(&mut a, 160, 50, &p, 0.0, Mask::None, None, 0.0);
        g.levels(&mut b, 160, 50, &p, 20.0, Mask::None, None, 0.0);
        assert_ne!(a.levels, b.levels);
    }

    #[test]
    fn parallax_shifts_ridges() {
        let p = GenParams::default();
        let (mut a, mut b) = (LevelGrid::default(), LevelGrid::default());
        let mut g = Generator::new();
        g.levels(&mut a, 160, 50, &p, 0.0, Mask::None, None, -0.5);
        g.levels(&mut b, 160, 50, &p, 0.0, Mask::None, None, 0.5);
        assert_ne!(a.levels, b.levels);
    }

    #[test]
    fn left_mask_fades_far_left() {
        let p = GenParams::default();
        let mut a = LevelGrid::default();
        Generator::new().levels(&mut a, 160, 50, &p, 0.0, Mask::Left, None, 0.0);
        let col0_lit = (0..50).filter(|&y| a.levels[y * 160] > 0).count();
        let mid_lit = (0..50).filter(|&y| a.levels[y * 160 + 120] > 0).count();
        assert!(col0_lit < mid_lit);
    }
}
