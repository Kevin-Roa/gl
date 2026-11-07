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
}

impl Particles {
    pub fn new(seed: u64) -> Self {
        Self { ps: Vec::new(), ambient: 0, rng: seed | 1 }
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

    /// Resize the ambient population to `w*h/density`.
    pub fn set_field(&mut self, w: usize, h: usize, density: f32) {
        let want = if density <= 0.0 { 0 } else { ((w * h) as f32 / density) as usize };
        if want == self.ambient {
            return;
        }
        self.ambient = want;
        let mut amb = 0;
        self.ps.retain(|p| {
            if p.life < 0.0 {
                amb += 1;
                amb <= want
            } else {
                true
            }
        });
        while amb < want {
            let (x, y) = (self.rand() * w as f32, self.rand() * h as f32);
            let p = self.new_ambient(x, y);
            self.ps.push(p);
            amb += 1;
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
                p.y = hf + 1.0;
                p.x = (p.x + 37.0).rem_euclid(wf.max(1.0));
            }
        }
        self.ps.retain(|p| p.life < 0.0 || p.life > 0.0);
    }

    pub fn draw(&self, rgba: &mut [u8], w: usize, h: usize, pal: &Palette, accent: Rgb, t: f32) {
        let colors = [pal.0[1], pal.0[2], pal.0[3], accent];
        for p in &self.ps {
            let mut a = 0.55 + 0.45 * (t * 2.2 + p.ph * 3.0).sin();
            if p.life >= 0.0 {
                a = (p.life / p.max_life).clamp(0.0, 1.0);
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
