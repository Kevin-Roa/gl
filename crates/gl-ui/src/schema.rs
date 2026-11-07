//! Declarative settings schema. One definition produces the control, the live preview,
//! the command-palette entries and the settings search entry.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    General,
    Library,
    Stores,
    Profiles,
    Controller,
    Display,
    Theme,
    Updates,
}

impl Section {
    pub const ALL: [Section; 8] = [
        Section::General,
        Section::Library,
        Section::Stores,
        Section::Profiles,
        Section::Controller,
        Section::Display,
        Section::Theme,
        Section::Updates,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Section::General => "General",
            Section::Library => "Library folders",
            Section::Stores => "Stores & accounts",
            Section::Profiles => "Profiles",
            Section::Controller => "Controller",
            Section::Display => "Display mode",
            Section::Theme => "Theme",
            Section::Updates => "Updates",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Section::General => "Startup and launch behavior.",
            Section::Library => "Where gl looks for installed games, and how the library is shown.",
            Section::Stores => "Connect stores. Local scans work without signing in.",
            Section::Profiles => "Each profile has its own library data, settings, and optional PIN.",
            Section::Controller => "Glyphs, deadzones and repeat rate. Navigation works without a controller too.",
            Section::Display => "Desktop, handheld and TV are density, scale and focus presets.",
            Section::Theme => "Dark or light, art scale, particles, motion.",
            Section::Updates => "Update channel and checks. gl never sends telemetry.",
        }
    }
}

/// What the live preview pane shows for a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preview {
    None,
    ArtScale,
    Particles,
    Density,
    Theme,
    Motion,
    Display,
    TvSafe,
    Controller,
    LibraryView,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dv {
    B(bool),
    N(f64),
    S(&'static str),
}

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Toggle,
    Choice(&'static [(&'static str, &'static str)]),
    Range { min: f64, max: f64, step: f64, unit: &'static str },
    /// Folder list editor (custom control, schema supplies label and key).
    Folders,
}

#[derive(Clone, Copy, Debug)]
pub struct Def {
    pub key: &'static str,
    pub section: Section,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    pub default: Dv,
    pub preview: Preview,
    pub keywords: &'static str,
}

const fn d(
    key: &'static str,
    section: Section,
    label: &'static str,
    help: &'static str,
    kind: Kind,
    default: Dv,
    preview: Preview,
    keywords: &'static str,
) -> Def {
    Def { key, section, label, help, kind, default, preview, keywords }
}

use Dv::{B, N, S};
use Kind::{Choice, Range, Toggle};
use Preview as P;
use Section as Sec;

pub static DEFS: &[Def] = &[
    d("general.start_page", Sec::General, "Start page", "Where gl opens after choosing a profile.", Choice(&[("home", "Home"), ("library", "Library")]), S("home"), P::None, "startup landing"),
    d("general.on_play", Sec::General, "When a game starts", "Global default; each game can override it.", Choice(&[("stay", "Stay open"), ("minimize", "Minimize"), ("close", "Close gl")]), S("stay"), P::None, "launch minimize close behavior"),
    d("general.confirm_stop", Sec::General, "Confirm before stopping a game", "Stop sends a graceful close first, then force-kills after a timeout.", Toggle, B(true), P::None, "stop kill confirm"),
    d("general.playtime_limit", Sec::General, "Playtime reminder", "Warning only, never blocks. Hours per day, 0 is off.", Range { min: 0.0, max: 8.0, step: 1.0, unit: " h" }, N(0.0), P::None, "limit warning time"),
    d("library.folders", Sec::Library, "Scan folders", "Extra folders to scan for installed games.", Kind::Folders, S(""), P::None, "folders directories scan paths"),
    d("library.view", Sec::Library, "Default view", "Grid, list or detail.", Choice(&[("grid", "Grid"), ("list", "List"), ("detail", "Detail")]), S("grid"), P::LibraryView, "grid list detail layout"),
    d("library.sort", Sec::Library, "Default sort", "", Choice(&[("title", "Title"), ("last_played", "Last played"), ("playtime", "Playtime"), ("rating", "Rating"), ("year", "Year")]), S("title"), P::None, "order"),
    d("library.show_hidden", Sec::Library, "Show hidden games", "Hidden games can also be excluded from search and the palette.", Toggle, B(false), P::None, "hidden"),
    d("library.hidden_in_search", Sec::Library, "Hidden games appear in search", "Off excludes them from search, the palette and stats.", Toggle, B(false), P::None, "hidden search palette"),
    d("library.cover_width", Sec::Library, "Cover size", "Width of grid covers.", Range { min: 120.0, max: 240.0, step: 10.0, unit: " px" }, N(160.0), P::LibraryView, "cover size grid"),
    d("stores.auto_sync", Sec::Stores, "Sync on start", "Local scans run after the library paints from cache.", Toggle, B(true), P::None, "sync refresh"),
    d("controller.glyphs", Sec::Controller, "Button glyphs", "Auto detects the controller family.", Choice(&[("auto", "Auto"), ("xbox", "Xbox"), ("ps", "PlayStation"), ("nintendo", "Nintendo")]), S("auto"), P::Controller, "xbox playstation nintendo glyph buttons"),
    d("controller.deadzone", Sec::Controller, "Stick deadzone", "", Range { min: 0.0, max: 40.0, step: 1.0, unit: "%" }, N(15.0), P::Controller, "dead zone stick"),
    d("controller.repeat_rate", Sec::Controller, "Navigation repeat rate", "Moves per second while a direction is held.", Range { min: 2.0, max: 20.0, step: 1.0, unit: "/s" }, N(8.0), P::Controller, "repeat speed"),
    d("controller.rumble", Sec::Controller, "Rumble", "", Toggle, B(true), P::Controller, "vibration haptics"),
    d("display.mode", Sec::Display, "Mode", "Presets for density, scale and focus.", Choice(&[("desktop", "Desktop"), ("handheld", "Handheld"), ("tv", "TV")]), S("desktop"), P::Display, "handheld tv desktop density"),
    d("display.tv_safe", Sec::Display, "TV safe area", "Inset on every edge in TV mode.", Range { min: 0.0, max: 10.0, step: 1.0, unit: "%" }, N(3.0), P::TvSafe, "overscan margin"),
    d("display.fullscreen", Sec::Display, "Fullscreen shell mode", "For handheld and TV: hides window chrome.", Toggle, B(false), P::Display, "fullscreen shell kiosk"),
    d("theme.mode", Sec::Theme, "Theme", "Light inverts the art palette's lightness.", Choice(&[("dark", "Dark"), ("light", "Light")]), S("dark"), P::Theme, "dark light appearance color"),
    d("theme.art_scale", Sec::Theme, "Art scale", "Size of each dither cell. Default 2.", Range { min: 1.0, max: 5.0, step: 1.0, unit: "x" }, N(2.0), P::ArtScale, "dither pixel size"),
    d("theme.particles", Sec::Theme, "Particles", "Drifting specks over the hero. Burst on Play.", Toggle, B(true), P::Particles, "sparkle dots effects"),
    d("theme.density", Sec::Theme, "Particle density", "Cells per particle. Lower is denser.", Range { min: 200.0, max: 1400.0, step: 20.0, unit: "" }, N(520.0), P::Density, "particles count amount"),
    d("theme.parallax", Sec::Theme, "Mouse parallax", "Hero ridges shift with the cursor.", Toggle, B(true), P::Motion, "mouse hero depth"),
    d("theme.glow", Sec::Theme, "Glow", "Used sparingly on the primary action.", Toggle, B(true), P::Theme, "shadow bloom"),
    d("theme.density_mode", Sec::Theme, "Spacing", "", Choice(&[("comfortable", "Comfortable"), ("compact", "Compact")]), S("comfortable"), P::Display, "compact comfortable padding"),
    d("theme.reduced_motion", Sec::Theme, "Reduced motion", "No drift, parallax, dissolves or transitions.", Toggle, B(false), P::Motion, "animation accessibility"),
    d("theme.battery_saver", Sec::Theme, "Battery saver", "Low fps, no particles, no drift, no dissolve.", Toggle, B(false), P::Motion, "power low fps"),
    d("updates.channel", Sec::Updates, "Channel", "", Choice(&[("stable", "Stable"), ("beta", "Beta")]), S("stable"), P::None, "release"),
    d("updates.auto_check", Sec::Updates, "Check automatically", "", Toggle, B(true), P::None, "auto"),
];

pub fn find_def(key: &str) -> Option<&'static Def> {
    DEFS.iter().find(|d| d.key == key)
}

pub fn defs_in(section: Section) -> impl Iterator<Item = &'static Def> {
    DEFS.iter().filter(move |d| d.section == section)
}

/// Palette entries derived from one definition: (title, keywords, value to apply or toggle).
/// `None` value means "toggle".
pub fn palette_entries(def: &'static Def) -> Vec<(String, Option<serde_json::Value>)> {
    use serde_json::json;
    match def.kind {
        Kind::Toggle => vec![(format!("Toggle {}", def.label.to_lowercase()), None)],
        Kind::Choice(opts) => opts.iter().map(|(v, l)| (format!("{}: {}", def.label, l), Some(json!(v)))).collect(),
        Kind::Range { min, max, step, unit } => {
            let n = ((max - min) / step).round() as usize;
            if n <= 8 {
                (0..=n).map(|i| {
                    let v = min + step * i as f64;
                    (format!("{}: {}{}", def.label, v, unit), Some(json!(v)))
                }).collect()
            } else {
                vec![
                    (format!("{}: minimum", def.label), Some(json!(min))),
                    (format!("{}: maximum", def.label), Some(json!(max))),
                    (format!("{}: default", def.label), Some(match def.default { Dv::N(n) => json!(n), _ => json!(min) })),
                ]
            }
        }
        Kind::Folders => vec![],
    }
}
