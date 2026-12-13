/// Fades art into the page background. Depends only on position, so it can be cached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mask {
    None,
    Left,
    /// Like `Left`, and the bottom edge dissolves into the page below (game page header).
    Page,
    Bottom,
    Dim,
    Tv,
    Cover,
    Shot,
}

pub(crate) fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Mask {
    /// Hero masks place the sun at the hero x position, others at the cover x position.
    pub fn is_hero(self) -> bool {
        matches!(
            self,
            Mask::Left | Mask::Page | Mask::Bottom | Mask::Dim | Mask::Tv
        )
    }

    /// Multiplier in 0..=1 at normalized position (u, v).
    pub fn value(self, u: f32, v: f32) -> f32 {
        match self {
            // The picture is shown as is: any darkening of a region of the artwork reads as a
            // box. Text sits on its own scrim.
            Mask::Left => 1.0,
            Mask::Page => Mask::Left.value(u, v) * (1.0 - smooth(0.58, 1.0, v)),
            Mask::Tv => (1.0 - smooth(0.55, 1.0, v)) * smooth(0.05, 0.5, u).max(0.4),
            Mask::Bottom => 1.0 - 0.95 * smooth(0.5, 1.0, v),
            Mask::Dim => 0.55 * (1.0 - smooth(0.55, 1.0, v)),
            Mask::Cover => 1.0 - 0.55 * smooth(0.75, 1.0, v),
            Mask::None | Mask::Shot => 1.0,
        }
    }

    /// Precompute the mask for a w x h grid (row-major).
    pub fn bake(self, w: usize, h: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(w * h);
        for y in 0..h {
            let v = (y as f32 + 0.5) / h as f32;
            for x in 0..w {
                out.push(self.value((x as f32 + 0.5) / w as f32, v));
            }
        }
        out
    }

    /// Like [`bake`](Self::bake) for a grid that has `pad` extra columns on each side of the
    /// visible window (used for panning). The mask follows the visible window; the padding
    /// repeats its edge values.
    pub fn bake_window(self, w: usize, h: usize, pad: usize) -> Vec<f32> {
        let vis = w.saturating_sub(2 * pad).max(1);
        let mut out = Vec::with_capacity(w * h);
        for y in 0..h {
            let v = (y as f32 + 0.5) / h as f32;
            for x in 0..w {
                let u = ((x as f32 - pad as f32 + 0.5) / vis as f32).clamp(0.0, 1.0);
                out.push(self.value(u, v));
            }
        }
        out
    }
}
