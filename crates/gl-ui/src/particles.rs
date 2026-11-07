//! Particle layer: 1px (some 2px) squares in the art grid. They drift up, wobble,
//! twinkle, and repel from the cursor. A burst fires from Play.
//! Particles are rasterized into the same RGBA grid as the art, so they get the same
//! crisp integer scaling for free.

use gl_art::{Palette, Rgb};

#[derive(Clone, Copy)]
struct P {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    /// Cursor repel offset, eases back to zero.
    ox: f32,
    oy: f32,
    ph: f32,
    size: u8,
    col: u8,
    /// < 0: ambient. >= 0: burst particle with remaining life in seconds.
    life: f32,
    max_life: f32,
}

pub struct Particles {
    ps: Vec<P>,
    ambient: usize,
    rng: u64,
    /// Grid size the field was last laid out for.
    dims: (usize, usize),
}

/// Brightness multiplier by height: particles are born at the bottom edge nearly invisible
/// and reach full strength around three quarters of the way up.
pub fn rise_fade(y: f32, h: f32) -> f32 {
    if h <= 0.0 {
        return 1.0;
    }
    let k = ((h - y) / (h * 0.75)).clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}

impl Particles {
    pub fn new(seed: u64) -> Self {
        Self { ps: Vec::new(), ambient: 0, rng: seed | 1, dims: (0, 0) }
    }

    fn rand(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn len(&self) -> usize {
        self.ps.len()
    }

    pub fn has_bursts(&self) -> bool {
        self.ps.iter().any(|p| p.life >= 0.0)
    }

    pub fn is_empty(&self) -> bool {
        self.ps.is_empty()
    }

    /// Resize the ambient population to `w*h/density`. The first fill (and any resize) lays
    /// particles out across the whole field and simulates a couple of seconds, so the density
    /// and the bottom-to-top fade are at steady state from the first frame.
    pub fn set_field(&mut self, w: usize, h: usize, density: f32) {
        let want = if density <= 0.0 { 0 } else { ((w * h) as f32 / density) as usize };
        if want == self.ambient && self.dims == (w, h) {
            return;
        }
        let fresh = self.ambient == 0;
        let (ow, oh) = self.dims;
        self.ambient = want;
        self.dims = (w, h);
        if ow > 0 && oh > 0 && (ow, oh) != (w, h) {
            let (sx, sy) = (w as f32 / ow as f32, h as f32 / oh as f32);
            for p in self.ps.iter_mut().filter(|p| p.life < 0.0) {
                p.x *= sx;
                p.y *= sy;
            }
        }
        let mut amb = 0;
        self.ps.retain(|p| {
            if p.life < 0.0 {
                amb += 1;
                amb <= want
            } else {
                true
            }
        });
        let added = amb < want;
        while amb < want {
            let (x, y) = (self.rand() * w as f32, self.rand() * h as f32);
            let p = self.new_ambient(x, y);
            self.ps.push(p);
            amb += 1;
        }
        if fresh && added && w > 0 && h > 0 {
            // Pre-warm: let the wobble and phases settle as if the field had been running.
            for i in 0..20 {
                self.step(0.1, i as f32 * 0.1, w, h, None, true);
            }
        }
    }

    fn new_ambient(&mut self, x: f32, y: f32) -> P {
        let r = self.rand();
        P {
            x,
            y,
            vx: 0.0,
            vy: -(2.0 + self.rand() * 7.0),
            ox: 0.0,
            oy: 0.0,
            ph: self.rand() * std::f32::consts::TAU,
            size: if r > 0.9 { 2 } else { 1 },
            col: (self.rand() * 4.0) as u8,
            life: -1.0,
            max_life: 0.0,
        }
    }

    pub fn clear_ambient(&mut self) {
        self.ps.clear();
        self.ambient = 0;
        self.dims = (0, 0);
    }

    /// Radial burst of `n` particles at grid position (x, y).
    pub fn burst(&mut self, x: f32, y: f32, n: usize) {
        for _ in 0..n {
            let a = self.rand() * std::f32::consts::TAU;
            let s = 10.0 + self.rand() * 55.0;
            let life = 0.5 + self.rand() * 0.9;
            let p = P {
                x,
                y,
                vx: a.cos() * s,
                vy: a.sin() * s - 6.0,
                ox: 0.0,
                oy: 0.0,
                ph: self.rand() * std::f32::consts::TAU,
                size: if self.rand() > 0.7 { 2 } else { 1 },
                col: 2 + (self.rand() * 2.0) as u8,
                life,
                max_life: life,
            };
            self.ps.push(p);
        }
    }

    /// Advance by `dt` seconds in a `w x h` grid. `drift` false freezes ambient motion.
    pub fn step(&mut self, dt: f32, t: f32, w: usize, h: usize, cursor: Option<(f32, f32)>, drift: bool) {
        let (wf, hf) = (w as f32, h as f32);
        let mut rng = self.rng;
        let mut jitter = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng >> 40) as f32 / (1u64 << 24) as f32
        };
        for p in self.ps.iter_mut() {
            if p.life >= 0.0 {
                p.life -= dt;
                p.vx *= 1.0 - 1.5 * dt;
                p.vy = p.vy * (1.0 - 1.5 * dt) + 12.0 * dt;
                p.x += p.vx * dt;
                p.y += p.vy * dt;
                continue;
            }
            if drift {
                p.y += p.vy * dt;
                p.x += (t * 0.8 + p.ph).sin() * 3.0 * dt;
                if p.x < 0.0 || p.x >= wf {
                    p.x = p.x.rem_euclid(wf.max(1.0));
                }
            }
            if let Some((cx, cy)) = cursor {
                let (dx, dy) = (p.x + p.ox - cx, p.y + p.oy - cy);
                let d2 = dx * dx + dy * dy;
                let r = 16.0;
                if d2 < r * r && d2 > 0.01 {
                    let d = d2.sqrt();
                    let push = (1.0 - d / r) * 90.0 * dt;
                    p.ox += dx / d * push;
                    p.oy += dy / d * push;
                }
            }
            let k = (1.0 - 2.5 * dt).max(0.0);
            p.ox *= k;
            p.oy *= k;
            if p.y < -2.0 {
                // Respawn just below the bottom edge, at the dim end of the fade.
                p.y = hf + 1.0 + jitter() * 3.0;
                p.x = (jitter() * wf).rem_euclid(wf.max(1.0));
            }
        }
        self.rng = self.rng.rotate_left(7) ^ 0x9E37_79B9_7F4A_7C15;
        self.ps.retain(|p| p.life != 0.0);
    }

    pub fn draw(&self, rgba: &mut [u8], w: usize, h: usize, pal: &Palette, accent: Rgb, t: f32) {
        let colors = [pal.0[1], pal.0[2], pal.0[3], accent];
        for p in &self.ps {
            let mut a = 0.55 + 0.45 * (t * 2.2 + p.ph * 3.0).sin();
            if p.life >= 0.0 {
                a = (p.life / p.max_life).clamp(0.0, 1.0);
            } else {
                a *= rise_fade(p.y + p.oy, h as f32);
            }
            let c = colors[p.col as usize & 3];
            let (px, py) = ((p.x + p.ox).floor() as isize, (p.y + p.oy).floor() as isize);
            for dy in 0..p.size as isize {
                for dx in 0..p.size as isize {
                    let (x, y) = (px + dx, py + dy);
                    if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
                        continue;
                    }
                    let i = (y as usize * w + x as usize) * 4;
                    for k in 0..3 {
                        let bg = rgba[i + k] as f32;
                        rgba[i + k] = (bg + (c[k] as f32 - bg) * a) as u8;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fade_is_dark_at_bottom_and_full_near_top() {
        assert!(rise_fade(100.0, 100.0) < 0.01);
        assert!(rise_fade(110.0, 100.0) == 0.0);
        assert!(rise_fade(20.0, 100.0) > 0.99);
        assert!(rise_fade(80.0, 100.0) < rise_fade(50.0, 100.0));
    }

    #[test]
    fn first_frame_density_is_already_steady() {
        let (w, h) = (200usize, 120usize);
        let mut fresh = Particles::new(7);
        fresh.set_field(w, h, 400.0);
        let mut run = Particles::new(7);
        run.set_field(w, h, 400.0);
        for i in 0..2000 {
            run.step(0.05, i as f32 * 0.05, w, h, None, true);
        }
        assert_eq!(fresh.len(), run.len());
        // Fraction of particles in each vertical third matches within tolerance.
        let thirds = |p: &Particles| {
            let mut c = [0f32; 3];
            for q in &p.ps {
                c[((q.y / h as f32 * 3.0).floor().clamp(0.0, 2.0)) as usize] += 1.0;
            }
            c.map(|v| v / p.len() as f32)
        };
        let (a, b) = (thirds(&fresh), thirds(&run));
        for i in 0..3 {
            assert!((a[i] - b[i]).abs() < 0.12, "third {i}: {} vs {}", a[i], b[i]);
        }
    }

    #[test]
    fn resize_keeps_population_and_stays_in_field() {
        let mut p = Particles::new(3);
        p.set_field(100, 100, 100.0);
        p.set_field(200, 50, 100.0);
        assert_eq!(p.len(), 100);
        for q in &p.ps { assert!(q.x <= 200.0 && q.y <= 54.0, "{} {}", q.x, q.y); }
    }
}
