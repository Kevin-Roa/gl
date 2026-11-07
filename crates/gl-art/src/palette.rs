pub type Rgb = [u8; 3];

/// Four colours for levels 1..=4 (level 0 is the page background, supplied at render time).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette(pub [Rgb; 4]);

fn hsl(h: f32, s: f32, l: f32) -> Rgb {
    let h = h.rem_euclid(360.0) / 360.0;
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let f = |mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (v * 255.0).round() as u8
    };
    [f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0)]
}

impl Palette {
    /// Dark theme: ramps dark -> bright from the hue. `h` in degrees, `s` in 0..=1.
    pub fn dark(h: f32, s: f32) -> Self {
        Palette([
            hsl(h, s * 0.55, 0.10),
            hsl(h, s * 0.60, 0.24),
            hsl(h + 6.0, s, 0.52),
            hsl(h + 18.0, (s * 0.9).min(1.0), 0.86),
        ])
    }

    /// Light theme: lightness is inverted so higher levels are darker ink on a light page.
    pub fn light(h: f32, s: f32) -> Self {
        Palette([
            hsl(h, s * 0.45, 0.90),
            hsl(h, s * 0.55, 0.76),
            hsl(h + 6.0, s, 0.50),
            hsl(h + 18.0, (s * 0.9).min(1.0), 0.18),
        ])
    }

    pub fn for_theme(h: f32, s: f32, light: bool) -> Self {
        if light {
            Self::light(h, s)
        } else {
            Self::dark(h, s)
        }
    }

    /// Mid colour, used for glow.
    pub fn glow(&self) -> Rgb {
        self.0[2]
    }

    /// Brightest/most prominent colour, used for highlights.
    pub fn hi(&self) -> Rgb {
        self.0[3]
    }
}
