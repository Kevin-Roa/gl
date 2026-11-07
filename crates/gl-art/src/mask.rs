/// Fades art into the page background. Depends only on position, so it can be cached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mask {
    None,
    Left,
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
        matches!(self, Mask::Left | Mask::Bottom | Mask::Dim | Mask::Tv)
    }

    /// Multiplier in 0..=1 at normalized position (u, v).
    pub fn value(self, u: f32, v: f32) -> f32 {
        match self {
            Mask::Left => {
                // Fades in from the left towards the top only; the bottom-left corner stays
                // fully visible (no bottom or corner gradient).
                let m_t = 1.0 - smooth(0.15, 0.6, v);
                smooth(0.1, 0.6, u).max(m_t * 0.45).max(smooth(0.5, 0.7, v))
            }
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
}
