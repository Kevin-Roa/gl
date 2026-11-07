//! Style layer: design tokens, tint derived from the selected game's palette, and
//! the preferences that drive appearance (theme, art scale, particles, motion, density).

use std::collections::BTreeMap;

use gl_art::{Palette, Rgb};
use gpui::{BoxShadow, Global, Hsla, Pixels, Rgba, hsla, point, px};
use serde_json::Value;

use crate::schema::{DEFS, Dv, find_def};

pub fn rgb_hsla(c: Rgb, a: f32) -> Hsla {
    Rgba { r: c[0] as f32 / 255.0, g: c[1] as f32 / 255.0, b: c[2] as f32 / 255.0, a }.into()
}

pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2])]
}

pub fn transparent() -> Hsla {
    hsla(0.0, 0.0, 0.0, 0.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayMode {
    Desktop,
    Handheld,
    Tv,
}

impl DisplayMode {
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "handheld" => Self::Handheld,
            "tv" => Self::Tv,
            _ => Self::Desktop,
        }
    }

    /// UI size multiplier (density, scale and focus preset).
    pub fn ui_scale(self) -> f32 {
        match self {
            Self::Desktop => 1.0,
            Self::Handheld => 1.15,
            Self::Tv => 1.5,
        }
    }

    /// Minimum hit-target height in logical px for a standard control.
    pub fn min_hit(self) -> f32 {
        match self {
            Self::Desktop => 28.0,
            Self::Handheld => 42.0,
            Self::Tv => 58.0,
        }
    }

    /// Page padding / gap multiplier: handheld is denser, TV roomier.
    pub fn spacing(self) -> f32 {
        match self {
            Self::Desktop => 1.0,
            Self::Handheld => 0.82,
            Self::Tv => 1.2,
        }
    }

    /// Handheld and TV are focus-first: a focus ring is always visible and a control is
    /// focused on every page. Desktop shows the ring only after keyboard or pad input.
    pub fn focus_first(self) -> bool {
        !matches!(self, Self::Desktop)
    }
}

/// Whether battery saver is in effect for a `power.battery_saver` mode string.
pub fn saver_active(mode: &str, auto_recommended: bool) -> bool {
    match mode {
        "on" => true,
        "off" => false,
        _ => auto_recommended,
    }
}

/// Auto battery saver decision from the platform power state.
pub fn auto_saver(state: gl_platform::PowerState, threshold_pct: f64) -> bool {
    state.battery_saver_recommended(threshold_pct.round().clamp(0.0, 100.0) as u8)
}

/// Appearance values derived from preferences. Cheap to copy.
#[derive(Clone, Copy, Debug)]
pub struct Derived {
    pub light: bool,
    pub art_scale: u32,
    pub particles: bool,
    pub density: f32,
    pub motion: bool,
    pub battery_saver: bool,
    pub parallax: bool,
    pub glow: bool,
    pub display: DisplayMode,
    pub tv_safe: f32,
    pub compact: bool,
    /// Hero redraw rate for whatever still animates (15 in battery saver, else 30).
    pub hero_fps: u32,
    pub fullscreen: bool,
}

impl Derived {
    /// TV safe-area inset as a fraction of each edge (0 outside TV mode).
    pub fn safe_frac(&self) -> f32 {
        if self.display == DisplayMode::Tv { (self.tv_safe / 100.0).clamp(0.0, 0.2) } else { 0.0 }
    }
}

/// Preferences: raw JSON values keyed by schema key, plus typed derived fields.
/// Stored as a GPUI global so any view can read it; mutate through [`Prefs::set`].
pub struct Prefs {
    values: BTreeMap<String, Value>,
    power_auto: bool,
    pub d: Derived,
    pub generation: u64,
}

impl Global for Prefs {}

impl Prefs {
    pub fn new(stored: BTreeMap<String, Value>) -> Self {
        let mut p = Prefs {
            values: stored,
            d: Derived {
                light: false,
                art_scale: 2,
                particles: true,
                density: 520.0,
                motion: true,
                battery_saver: false,
                parallax: true,
                glow: true,
                display: DisplayMode::Desktop,
                tv_safe: 0.0,
                compact: false,
                hero_fps: 30,
                fullscreen: false,
            },
            power_auto: false,
            generation: 0,
        };
        p.recompute();
        p
    }

    pub fn get(&self, key: &str) -> Value {
        if let Some(v) = self.values.get(key) {
            return v.clone();
        }
        match find_def(key).map(|d| d.default) {
            Some(Dv::B(b)) => Value::Bool(b),
            Some(Dv::N(n)) => serde_json::json!(n),
            Some(Dv::S(s)) => Value::String(s.to_string()),
            None => Value::Null,
        }
    }

    pub fn bool(&self, key: &str) -> bool {
        self.get(key).as_bool().unwrap_or(false)
    }

    pub fn num(&self, key: &str) -> f64 {
        self.get(key).as_f64().unwrap_or(0.0)
    }

    pub fn string(&self, key: &str) -> String {
        self.get(key).as_str().unwrap_or("").to_string()
    }

    pub fn set(&mut self, key: &str, v: Value) {
        self.values.insert(key.to_string(), v);
        self.recompute();
    }

    /// Store a value that does not affect appearance (usage history, bindings) without
    /// invalidating caches.
    pub fn set_raw(&mut self, key: &str, v: Value) {
        self.values.insert(key.to_string(), v);
    }

    /// Update the auto battery-saver recommendation from the platform power state.
    pub fn set_power_auto(&mut self, on: bool) {
        if self.power_auto != on {
            self.power_auto = on;
            self.recompute();
        }
    }

    pub fn power_auto(&self) -> bool {
        self.power_auto
    }

    pub fn values(&self) -> &BTreeMap<String, Value> {
        &self.values
    }

    pub fn reset_all(&mut self) {
        self.values.clear();
        self.recompute();
    }

    fn recompute(&mut self) {
        self.generation += 1;
        let reduced = self.bool("theme.reduced_motion");
        let saver = saver_active(&self.string("power.battery_saver"), self.power_auto);
        self.d = Derived {
            light: self.string("theme.mode") == "light",
            art_scale: self.num("theme.art_scale").round().clamp(1.0, 6.0) as u32,
            particles: self.bool("theme.particles") && !saver,
            density: self.num("theme.density") as f32,
            motion: !reduced && !saver,
            battery_saver: saver,
            parallax: self.bool("theme.parallax"),
            glow: self.bool("theme.glow"),
            display: DisplayMode::from_str(&self.string("display.mode")),
            tv_safe: self.num("display.tv_safe") as f32,
            compact: self.string("theme.density_mode") == "compact",
            hero_fps: if saver { 15 } else { 30 },
            fullscreen: self.bool("display.fullscreen"),
        };
        let _ = DEFS.len();
    }
}

/// Design tokens for one frame. Build with [`Theme::new`] from prefs plus the current tint.
#[derive(Clone, Copy)]
pub struct Theme {
    pub light: bool,
    pub bg: Rgb,
    pub surface: Rgb,
    pub surface2: Rgb,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub text: Hsla,
    pub dim: Hsla,
    pub faint: Hsla,
    pub accent_rgb: Rgb,
    pub accent: Hsla,
    pub accent_hi: Hsla,
    pub accent_dim: Hsla,
    /// Text colour on an accent-filled surface.
    pub on_accent: Hsla,
    pub danger: Hsla,
    pub ok: Hsla,
    pub scrim: Hsla,
    pub glow_on: bool,
    pub scale: f32,
    pub compact: bool,
    /// Minimum hit-target height (logical px) for the display mode.
    pub hit: f32,
    /// Page padding multiplier for the display mode.
    pub dens: f32,
    pub hue: f32,
    pub sat: f32,
}

pub const FONT_UI: &str = if cfg!(target_os = "windows") {
    "Segoe UI"
} else if cfg!(target_os = "macos") {
    ".AppleSystemUIFont"
} else {
    "Noto Sans"
};

pub const FONT_MONO: &str = if cfg!(target_os = "windows") {
    "Consolas"
} else if cfg!(target_os = "macos") {
    "Menlo"
} else {
    "DejaVu Sans Mono"
};

impl Theme {
    pub fn new(d: &Derived, hue: f32, sat: f32) -> Self {
        let light = d.light;
        let (bg, surface, surface2, text, dim, faint): (Rgb, Rgb, Rgb, Rgb, Rgb, Rgb) = if light {
            ([244, 242, 238], [250, 249, 246], [233, 231, 225], [24, 26, 32], [86, 92, 104], [106, 111, 123])
        } else {
            ([11, 12, 15], [18, 20, 25], [27, 30, 37], [226, 230, 238], [152, 160, 174], [98, 106, 120])
        };
        let pal = Palette::for_theme(hue, sat.max(0.2), light);
        let accent_rgb = pal.0[2];
        let on_accent = if light { [250, 249, 246] } else { [10, 11, 14] };
        Theme {
            light,
            bg,
            surface,
            surface2,
            border: if light { hsla(0.0, 0.0, 0.0, 0.13) } else { hsla(0.0, 0.0, 1.0, 0.10) },
            border_strong: if light { hsla(0.0, 0.0, 0.0, 0.28) } else { hsla(0.0, 0.0, 1.0, 0.24) },
            text: rgb_hsla(text, 1.0),
            dim: rgb_hsla(dim, 1.0),
            faint: rgb_hsla(faint, 1.0),
            accent_rgb,
            accent: rgb_hsla(accent_rgb, 1.0),
            accent_hi: rgb_hsla(pal.0[3], 1.0),
            accent_dim: rgb_hsla(mix(bg, accent_rgb, 0.22), 1.0),
            on_accent: rgb_hsla(on_accent, 1.0),
            danger: rgb_hsla(if light { [176, 48, 48] } else { [240, 110, 110] }, 1.0),
            ok: rgb_hsla(if light { [34, 120, 70] } else { [120, 220, 150] }, 1.0),
            scrim: if light { hsla(0.0, 0.0, 1.0, 0.7) } else { hsla(0.0, 0.0, 0.0, 0.62) },
            glow_on: d.glow,
            scale: d.display.ui_scale() * if d.compact { 0.9 } else { 1.0 },
            compact: d.compact,
            hit: d.display.min_hit(),
            dens: d.display.spacing(),
            hue,
            sat,
        }
    }

    pub fn bg_hsla(&self) -> Hsla {
        rgb_hsla(self.bg, 1.0)
    }

    pub fn surface_hsla(&self) -> Hsla {
        rgb_hsla(self.surface, 1.0)
    }

    pub fn surface2_hsla(&self) -> Hsla {
        rgb_hsla(self.surface2, 1.0)
    }

    /// Surface blended toward the tint, for selected rows and hovers.
    pub fn tinted(&self, amount: f32) -> Hsla {
        rgb_hsla(mix(self.surface, self.accent_rgb, amount), 1.0)
    }

    /// Scale a design-pixel size by the display mode.
    pub fn s(&self, v: f32) -> Pixels {
        px((v * self.scale).round())
    }

    /// Page-level padding: scaled by UI scale and the mode's spacing.
    pub fn pad(&self, v: f32) -> Pixels {
        px((v * self.scale * self.dens).round())
    }

    /// Control height: at least `base` scaled, and large enough to hit in this display mode.
    pub fn target(&self, base: f32) -> Pixels {
        px((base * self.scale).max(self.hit * (base / 32.0).min(1.0)).round())
    }

    /// Sparing glow: only used on the primary action and focused hero elements.
    pub fn glow(&self, strength: f32) -> Vec<BoxShadow> {
        if !self.glow_on {
            return vec![];
        }
        let mut c = self.accent;
        c.a = 0.35 * strength;
        vec![BoxShadow { color: c, offset: point(px(0.0), px(0.0)), blur_radius: px(18.0), spread_radius: px(0.0), inset: false }]
    }
}

/// Shortest-path hue interpolation (degrees).
pub fn lerp_hue(a: f32, b: f32, t: f32) -> f32 {
    let mut d = (b - a).rem_euclid(360.0);
    if d > 180.0 {
        d -= 360.0;
    }
    (a + d * t).rem_euclid(360.0)
}

/// One easing curve for all transitions.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gl_platform::PowerState;
    use serde_json::json;

    fn prefs(pairs: &[(&str, Value)]) -> Prefs {
        Prefs::new(pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())
    }

    #[test]
    fn saver_modes() {
        assert!(saver_active("on", false));
        assert!(!saver_active("off", true));
        assert!(saver_active("auto", true));
        assert!(!saver_active("auto", false));
    }

    #[test]
    fn auto_saver_follows_threshold() {
        let st = PowerState { has_battery: true, on_battery: true, percent: Some(18) };
        assert!(auto_saver(st, 20.0));
        assert!(!auto_saver(st, 15.0));
        assert!(!auto_saver(PowerState { on_battery: false, ..st }, 50.0));
    }

    #[test]
    fn saver_disables_motion_and_lowers_fps() {
        let mut p = prefs(&[]);
        assert!(p.d.motion && p.d.particles && p.d.hero_fps == 30);
        p.set("power.battery_saver", json!("on"));
        assert!(!p.d.motion && !p.d.particles && p.d.hero_fps == 15);
        p.set("power.battery_saver", json!("auto"));
        assert!(p.d.motion);
        p.set_power_auto(true);
        assert!(!p.d.motion && p.d.battery_saver);
    }

    #[test]
    fn reduced_motion_and_particles_respected() {
        let p = prefs(&[("theme.reduced_motion", json!(true))]);
        assert!(!p.d.motion);
        let p = prefs(&[("theme.particles", json!(false))]);
        assert!(!p.d.particles && p.d.motion);
    }

    #[test]
    fn display_presets_change_metrics() {
        let mk = |m: &str| Theme::new(&prefs(&[("display.mode", json!(m))]).d, 200.0, 0.5);
        let (d, h, t) = (mk("desktop"), mk("handheld"), mk("tv"));
        assert!(d.scale < h.scale && h.scale < t.scale);
        assert!(f32::from(d.target(32.0)) < f32::from(h.target(32.0)));
        assert!(f32::from(h.target(32.0)) < f32::from(t.target(32.0)));
        assert!(h.dens < d.dens && d.dens < t.dens);
        assert!(!DisplayMode::Desktop.focus_first() && DisplayMode::Tv.focus_first());
    }

    #[test]
    fn safe_area_only_in_tv() {
        let p = prefs(&[("display.mode", json!("tv")), ("display.tv_safe", json!(5.0))]);
        assert!((p.d.safe_frac() - 0.05).abs() < 1e-6);
        let p = prefs(&[("display.tv_safe", json!(5.0))]);
        assert_eq!(p.d.safe_frac(), 0.0);
    }
}
