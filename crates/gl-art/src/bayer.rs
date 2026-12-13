/// 4x4 ordered-dither matrix, values 0..16.
pub const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

/// 4x4 clustered-dot (halftone) matrix, values 0..16.
const DOTS: [u8; 16] = [12, 5, 6, 13, 4, 0, 1, 7, 11, 3, 2, 8, 15, 10, 9, 14];

/// Threshold for pixel (x, y), in 0..16.
#[inline]
pub fn threshold(x: usize, y: usize) -> u8 {
    BAYER[(y & 3) * 4 + (x & 3)]
}

/// How art is reduced to palette levels. `Bayer4` is the original look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Dither {
    /// Flat bands, no pattern.
    Off,
    /// Fine 2x2 ordered pattern: coarse, blocky.
    Bayer2,
    #[default]
    Bayer4,
    /// Fine 8x8 ordered pattern: smoother gradients.
    Bayer8,
    /// Clustered dots, like a printed halftone.
    Dots,
    /// Horizontal scanlines.
    Lines,
    /// Stable per-cell grain.
    Grain,
}

impl Dither {
    pub const ALL: [Dither; 7] = [
        Self::Off,
        Self::Bayer2,
        Self::Bayer4,
        Self::Bayer8,
        Self::Dots,
        Self::Lines,
        Self::Grain,
    ];

    /// Settings id (`theme.dither_pattern`).
    pub fn id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Bayer2 => "bayer2",
            Self::Bayer4 => "bayer4",
            Self::Bayer8 => "bayer8",
            Self::Dots => "dots",
            Self::Lines => "lines",
            Self::Grain => "grain",
        }
    }

    /// The pattern for a settings id; unknown ids give the default.
    pub fn from_id(id: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|d| d.id() == id)
            .unwrap_or_default()
    }

    /// Threshold for cell (x, y) in 0.0..1.0 (always below 1).
    #[inline]
    pub fn offset(self, x: usize, y: usize) -> f32 {
        match self {
            Self::Off => 0.5,
            Self::Bayer2 => [0u8, 2, 3, 1][(y & 1) * 2 + (x & 1)] as f32 / 4.0,
            Self::Bayer4 => threshold(x, y) as f32 / 16.0,
            Self::Bayer8 => bayer8(x, y) as f32 / 64.0,
            Self::Dots => DOTS[(y & 3) * 4 + (x & 3)] as f32 / 16.0,
            Self::Lines => (y & 3) as f32 / 4.0,
            Self::Grain => {
                let mut h =
                    (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
                h ^= h >> 15;
                h = h.wrapping_mul(0x2C1B_3C6D);
                h ^= h >> 12;
                (h & 0xFFFF) as f32 / 65536.0
            }
        }
    }
}

impl From<bool> for Dither {
    fn from(on: bool) -> Self {
        if on { Self::Bayer4 } else { Self::Off }
    }
}

/// 8x8 Bayer value (0..64) by bit interleaving.
#[inline]
fn bayer8(x: usize, y: usize) -> u8 {
    let (x, y) = (x & 7, y & 7);
    let xy = x ^ y;
    let bit = |v: usize, i: usize| ((v >> i) & 1) as u8;
    bit(y, 2)
        | (bit(xy, 2) << 1)
        | (bit(y, 1) << 2)
        | (bit(xy, 1) << 3)
        | (bit(y, 0) << 4)
        | (bit(xy, 0) << 5)
}

/// How art is reduced to palette levels: a dither pattern and how many tones it may use.
/// The default is the original look, the 4x4 pattern over all five levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Quant {
    pub pattern: Dither,
    /// Distinct levels used: 2 (page colour and the brightest palette colour), 3 (adds the middle
    /// one) or 5 (all). Any other value means 5.
    pub tones: u8,
}

impl Quant {
    pub const fn new(pattern: Dither, tones: u8) -> Self {
        Self { pattern, tones }
    }

    /// The tone count after normalising: 2, 3 or 5.
    pub fn tone_count(self) -> u8 {
        match self.tones {
            2 | 3 => self.tones,
            _ => 5,
        }
    }
}

impl Default for Quant {
    fn default() -> Self {
        Self {
            pattern: Dither::Bayer4,
            tones: 5,
        }
    }
}

impl From<Dither> for Quant {
    fn from(pattern: Dither) -> Self {
        Self { pattern, tones: 5 }
    }
}

impl From<bool> for Quant {
    fn from(on: bool) -> Self {
        Dither::from(on).into()
    }
}

/// Quantize a 0..=1 intensity to level 0..=4 with ordered dithering.
#[inline]
pub fn quantize(val: f32, x: usize, y: usize) -> u8 {
    quantize_opt(val, x, y, Dither::Bayer4)
}

/// Quantize with the given pattern and tone count. `Off` rounds to the nearest level (flat bands).
/// Fewer tones spread the same range over fewer steps, still landing on levels 0..=4: 3 tones use
/// levels 0, 2 and 4, 2 tones use 0 and 4. `true`/`false` convert to the default pattern or `Off`.
#[inline]
pub fn quantize_opt(val: f32, x: usize, y: usize, q: impl Into<Quant>) -> u8 {
    let q = q.into();
    let segs = q.tone_count() as usize - 1;
    let lv = (val * segs as f32 + q.pattern.offset(x, y)).floor();
    (lv.clamp(0.0, segs as f32) as usize * (4 / segs)) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_pattern_is_the_original_matrix() {
        for y in 0..8 {
            for x in 0..8 {
                assert_eq!(Dither::Bayer4.offset(x, y), threshold(x, y) as f32 / 16.0);
            }
        }
        // `Off` rounds to the nearest level like before.
        assert_eq!(quantize_opt(0.37, 0, 0, false), 1);
        assert_eq!(quantize_opt(0.38, 0, 0, Dither::Off), 2);
        assert_eq!(quantize_opt(0.5, 3, 3, true), quantize(0.5, 3, 3));
    }

    #[test]
    fn default_quant_is_the_original_five_level_look() {
        assert_eq!(Quant::default(), Quant::new(Dither::Bayer4, 5));
        for i in 0..400usize {
            let v = (i % 101) as f32 / 100.0;
            assert_eq!(
                quantize_opt(v, i % 7, i % 5, Quant::default()),
                quantize(v, i % 7, i % 5)
            );
        }
        // Unknown tone counts mean all five.
        assert_eq!(Quant::new(Dither::Bayer4, 0).tone_count(), 5);
        assert_eq!(Quant::new(Dither::Bayer4, 4).tone_count(), 5);
    }

    #[test]
    fn fewer_tones_use_only_their_levels_and_keep_the_average_brightness() {
        for (tones, allowed) in [(2u8, &[0u8, 4][..]), (3, &[0, 2, 4][..])] {
            for d in Dither::ALL {
                for i in 0..2000usize {
                    let lv = quantize_opt(
                        (i % 101) as f32 / 100.0,
                        i % 13,
                        i % 11,
                        Quant::new(d, tones),
                    );
                    assert!(allowed.contains(&lv), "{d:?} {tones} tones gave level {lv}");
                }
            }
            // A flat mid tone dithers to the right mix of the available levels.
            let total: u32 = (0..64 * 64)
                .map(|i| {
                    quantize_opt(0.4, i % 64, i / 64, Quant::new(Dither::Bayer8, tones)) as u32
                })
                .sum();
            let avg = total as f32 / (64.0 * 64.0) / 4.0;
            assert!((avg - 0.4).abs() < 0.04, "{tones} tones: {avg}");
        }
        // Extremes stay extreme.
        assert_eq!(quantize_opt(0.0, 3, 3, Quant::new(Dither::Bayer4, 2)), 0);
        assert_eq!(quantize_opt(1.0, 3, 3, Quant::new(Dither::Bayer4, 2)), 4);
        // With the pattern off, 3 tones are flat bands at the thirds.
        let flat = |v: f32| quantize_opt(v, 0, 0, Quant::new(Dither::Off, 3));
        assert_eq!((flat(0.2), flat(0.5), flat(0.8)), (0, 2, 4));
    }

    #[test]
    fn every_pattern_is_a_full_balanced_threshold_set() {
        for (d, n) in [
            (Dither::Bayer2, 2usize),
            (Dither::Bayer4, 4),
            (Dither::Bayer8, 8),
            (Dither::Dots, 4),
        ] {
            let mut seen: Vec<u32> = (0..n * n)
                .map(|i| (d.offset(i % n, i / n) * (n * n) as f32).round() as u32)
                .collect();
            seen.sort();
            assert_eq!(seen, (0..(n * n) as u32).collect::<Vec<_>>(), "{d:?}");
        }
        for d in Dither::ALL {
            for y in 0..16 {
                for x in 0..16 {
                    let o = d.offset(x, y);
                    assert!((0.0..1.0).contains(&o), "{d:?} {o}");
                }
            }
        }
    }

    #[test]
    fn patterns_keep_average_intensity() {
        // Dithering a flat tone should average to that tone for every real pattern.
        // The 2x2 and line patterns only have four steps, so they land within a quarter step.
        for (d, tol) in [
            (Dither::Bayer2, 0.07),
            (Dither::Bayer4, 0.03),
            (Dither::Bayer8, 0.03),
            (Dither::Dots, 0.03),
            (Dither::Lines, 0.07),
        ] {
            let total: u32 = (0..64 * 64)
                .map(|i| quantize_opt(0.3, i % 64, i / 64, d) as u32)
                .sum();
            let avg = total as f32 / (64.0 * 64.0) / 4.0;
            assert!((avg - 0.3).abs() < tol, "{d:?} {avg}");
        }
        let total: u32 = (0..128 * 128)
            .map(|i| quantize_opt(0.3, i % 128, i / 128, Dither::Grain) as u32)
            .sum();
        assert!((total as f32 / (128.0 * 128.0) / 4.0 - 0.3).abs() < 0.03);
    }

    #[test]
    fn ids_round_trip_and_unknown_is_default() {
        for d in Dither::ALL {
            assert_eq!(Dither::from_id(d.id()), d);
        }
        assert_eq!(Dither::from_id("nope"), Dither::Bayer4);
    }
}
