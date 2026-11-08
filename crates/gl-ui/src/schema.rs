//! Declarative settings schema. One definition produces the control, the live preview,
//! the command-palette entries and the settings search entry.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    General,
    Library,
    Layout,
    Stores,
    Emulators,
    Profiles,
    Controller,
    Display,
    Power,
    Theme,
    Cache,
    Updates,
    Diagnostics,
}

impl Section {
    pub const ALL: [Section; 13] = [
        Section::General,
        Section::Library,
        Section::Layout,
        Section::Stores,
        Section::Emulators,
        Section::Profiles,
        Section::Controller,
        Section::Display,
        Section::Power,
        Section::Theme,
        Section::Cache,
        Section::Updates,
        Section::Diagnostics,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Section::General => "General",
            Section::Library => "Library folders",
            Section::Layout => "Library layout",
            Section::Stores => "Stores & accounts",
            Section::Emulators => "Emulators",
            Section::Profiles => "Profiles",
            Section::Controller => "Controller",
            Section::Display => "Display mode",
            Section::Power => "Power",
            Section::Theme => "Theme",
            Section::Cache => "Cache",
            Section::Updates => "Updates",
            Section::Diagnostics => "Diagnostics",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Section::General => "Startup and launch behavior.",
            Section::Library => "Where gl looks for installed games, and how the library is shown.",
            Section::Layout => "Where the library sidebar sits, the order of its sections, and which shelves show in shelf view and in what order.",
            Section::Stores => "Connect stores. Local scans work without signing in.",
            Section::Emulators => "Play ROMs through emulators: set up an emulator, add ROM folders, rescan.",
            Section::Profiles => "Each profile has its own library data, settings, and optional PIN.",
            Section::Controller => "Glyphs, deadzones and repeat rate. Navigation works without a controller too.",
            Section::Display => "Desktop, handheld and TV are density, scale and focus presets.",
            Section::Power => "Battery saver lowers frame rate and turns off particles, drift and dissolves.",
            Section::Theme => "Dark or light, art scale, particles, motion.",
            Section::Cache => "Local art, metadata and image caches. Safe to clear: everything is rebuilt on demand.",
            Section::Updates => "Update channel and checks. gl never sends telemetry.",
            Section::Diagnostics => "Logs stay on this device. Secrets such as keys and tokens are scrubbed before anything is written.",
        }
    }
}

/// What the live preview pane shows for a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preview {
    None,
    ArtScale,
    CardScale,
    Particles,
    Density,
    Theme,
    Motion,
    Display,
    TvSafe,
    Power,
    Controller,
    LibraryView,
    Offline,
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
    /// Shown only while other settings have given values (see [`Def::visible`]); all must hold.
    pub when: [Option<Dep>; 2],
    /// Sub-heading within its section; consecutive rows with the same group share one heading.
    pub group: Option<&'static str>,
}

/// A dependency on another setting: the dependent row is visible only while `key == eq`.
#[derive(Clone, Copy, Debug)]
pub struct Dep {
    pub key: &'static str,
    pub eq: Dv,
}

impl Def {
    /// Make this setting depend on `key` having value `eq`.
    pub const fn when(mut self, key: &'static str, eq: Dv) -> Def {
        let slot = if self.when[0].is_none() { 0 } else { 1 };
        self.when[slot] = Some(Dep { key, eq });
        self
    }

    /// Put this setting under a sub-heading in its section.
    pub const fn group(mut self, name: &'static str) -> Def {
        self.group = Some(name);
        self
    }

    /// Whether the row should be shown, given a way to read current values. A dependency on
    /// a missing value keeps the row visible. Dependencies are not chained, so a row only
    /// reacts to the settings it names.
    pub fn visible(&self, value_of: &dyn Fn(&str) -> serde_json::Value) -> bool {
        self.when.iter().flatten().all(|dep| {
            let v = value_of(dep.key);
            match dep.eq {
                Dv::B(b) => v.as_bool().is_none_or(|x| x == b),
                Dv::N(n) => v.as_f64().is_none_or(|x| (x - n).abs() < 1e-9),
                Dv::S(s) => v.as_str().is_none_or(|x| x == s),
            }
        })
    }
}

#[allow(clippy::too_many_arguments)]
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
    Def { key, section, label, help, kind, default, preview, keywords, when: [None, None], group: None }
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
    d("general.offline", Sec::General, "Offline mode", "Never touches the network: no metadata or art fetches, no store API calls, no update checks. Local scans, cached art and launching keep working. Turn off to resume syncing.", Toggle, B(false), P::Offline, "network internet airplane disconnected metadata sync updates"),
    d("library.sidebar_side", Sec::Layout, "Sidebar position", "Which side of the library the sidebar sits on.", Choice(&[("left", "Left"), ("right", "Right")]), S("left"), P::None, "sidebar side left right filters collections"),
    d("library.folders", Sec::Library, "Scan folders", "Extra folders to scan for installed games.", Kind::Folders, S(""), P::None, "folders directories scan paths"),
    d("library.view", Sec::Library, "Default view", "Grid, list or detail.", Choice(&[("grid", "Grid"), ("list", "List"), ("detail", "Detail")]), S("grid"), P::LibraryView, "grid list detail layout"),
    d("library.sort", Sec::Library, "Default sort", "", Choice(&[("title", "Title"), ("last_played", "Last played"), ("playtime", "Playtime"), ("rating", "Rating"), ("year", "Year")]), S("title"), P::None, "order"),
    d("library.show_hidden", Sec::Library, "Show hidden games", "Hidden games can also be excluded from search and the palette.", Toggle, B(false), P::None, "hidden"),
    d("search.exclude_hidden", Sec::Library, "Exclude hidden games from search", "Applies to library search, the command palette and stats. Off lets hidden games appear.", Toggle, B(true), P::None, "hidden search palette stats"),
    d("library.cover_width", Sec::Library, "Cover size", "Width of grid covers.", Range { min: 120.0, max: 240.0, step: 10.0, unit: " px" }, N(160.0), P::LibraryView, "cover size grid"),
    d("stores.auto_sync", Sec::Stores, "Sync on start", "Local scans run after the library paints from cache.", Toggle, B(true), P::None, "sync refresh"),
    d("controller.glyphs", Sec::Controller, "Button glyphs", "Auto detects the controller family.", Choice(&[("auto", "Auto"), ("xbox", "Xbox"), ("ps", "PlayStation"), ("nintendo", "Nintendo")]), S("auto"), P::Controller, "xbox playstation nintendo glyph buttons"),
    d("controller.deadzone", Sec::Controller, "Stick deadzone", "", Range { min: 0.0, max: 40.0, step: 1.0, unit: "%" }, N(15.0), P::Controller, "dead zone stick"),
    d("controller.repeat_rate", Sec::Controller, "Navigation repeat rate", "Moves per second while a direction is held.", Range { min: 2.0, max: 20.0, step: 1.0, unit: "/s" }, N(8.0), P::Controller, "repeat speed"),
    d("controller.rumble", Sec::Controller, "Rumble", "", Toggle, B(true), P::Controller, "vibration haptics"),
    d("display.mode", Sec::Display, "Mode", "Presets for density, scale and focus.", Choice(&[("desktop", "Desktop"), ("handheld", "Handheld"), ("tv", "TV")]), S("desktop"), P::Display, "handheld tv desktop density"),
    d("display.tv_safe", Sec::Display, "TV safe area", "Inset on every edge in TV mode.", Range { min: 0.0, max: 10.0, step: 1.0, unit: "%" }, N(3.0), P::TvSafe, "overscan margin").when("display.mode", S("tv")),
    d("display.fullscreen", Sec::Display, "Fullscreen shell mode", "For handheld and TV: hides window chrome.", Toggle, B(false), P::Display, "fullscreen shell kiosk"),
    d("theme.mode", Sec::Theme, "Theme", "Light inverts the art palette's lightness.", Choice(&[("dark", "Dark"), ("light", "Light")]), S("dark"), P::Theme, "dark light appearance color").group("Appearance"),
    d("theme.density_mode", Sec::Theme, "Spacing", "", Choice(&[("comfortable", "Comfortable"), ("compact", "Compact")]), S("comfortable"), P::Display, "compact comfortable padding").group("Appearance"),
    d("theme.glow", Sec::Theme, "Glow", "Used sparingly on the primary action.", Toggle, B(true), P::Theme, "shadow bloom").group("Appearance"),
    d("theme.art_tint", Sec::Theme, "Tint artwork", "Colors artwork with the game's palette. Off shows artwork in its original colors; the game's colors still drive the glow, particles and accents.", Toggle, B(true), P::ArtScale, "color colour original natural tint palette").group("Artwork"),
    d("theme.banded", Sec::Theme, "Palette quantization", "Reduces art to the palette's five levels. Off blends art smoothly across the palette for a full tone range, with no banding or dithering.", Toggle, B(true), P::ArtScale, "color colour space compression banding palette levels full smooth gradient").when("theme.art_tint", B(true)).group("Artwork"),
    d("theme.dither", Sec::Theme, "Dithering", "Ordered dither pattern on art. Off renders flat, banded levels.", Toggle, B(true), P::ArtScale, "dither pattern flat bands smooth").when("theme.banded", B(true)).when("theme.art_tint", B(true)).group("Artwork"),
    d("theme.art_scale", Sec::Theme, "Header pixel scale", "Size of each dither cell in the large header art. Default 2.", Range { min: 1.0, max: 5.0, step: 1.0, unit: "x" }, N(2.0), P::ArtScale, "dither pixel size art scale header hero banner").when("theme.dither", B(true)).group("Artwork"),
    d("theme.card_scale", Sec::Theme, "Card pixel scale", "Size of each dither cell on game cards and covers. Default 1.", Range { min: 1.0, max: 5.0, step: 1.0, unit: "x" }, N(1.0), P::CardScale, "dither pixel size art scale card cover grid").when("theme.dither", B(true)).group("Artwork"),
    d("theme.particles", Sec::Theme, "Particles", "Drifting specks over the hero. Burst on Play.", Toggle, B(true), P::Particles, "sparkle dots effects").group("Motion and effects"),
    d("theme.density", Sec::Theme, "Particle density", "Cells per particle. Lower is denser.", Range { min: 200.0, max: 1400.0, step: 20.0, unit: "" }, N(520.0), P::Density, "particles count amount").group("Motion and effects"),
    d("theme.parallax", Sec::Theme, "Mouse parallax", "Hero ridges shift with the cursor.", Toggle, B(true), P::Motion, "mouse hero depth").group("Motion and effects"),
    d("theme.ambient", Sec::Theme, "Ambient drift", "Hero art slowly pans on its own. Pauses when the window is unfocused.", Toggle, B(true), P::Motion, "hero idle pan parallax animation").group("Motion and effects"),
    d("theme.reduced_motion", Sec::Theme, "Reduced motion", "No drift, parallax, dissolves or transitions.", Toggle, B(false), P::Motion, "animation accessibility").group("Motion and effects"),
    d("theme.decrypt", Sec::Theme, "Text decryption effect", "Titles and headings scramble, then resolve left to right. Also off with reduced motion.", Toggle, B(true), P::Motion, "scramble text animation titles hacker glitch").group("Text"),
    d("theme.decrypt_scope", Sec::Theme, "Decryption covers", "Titles only, titles and descriptions, or everything (playtime, dates, stats and other details).", Choice(&[("titles", "Titles"), ("descriptions", "Titles & descriptions"), ("all", "All text")]), S("titles"), P::Motion, "scramble text animation titles descriptions summary details playtime").when("theme.decrypt", B(true)).group("Text"),
    d("theme.decrypt_speed", Sec::Theme, "Decryption speed", "How quickly scrambled text resolves.", Choice(&[("slow", "Slow"), ("normal", "Normal"), ("fast", "Fast")]), S("normal"), P::Motion, "scramble text animation duration").when("theme.decrypt", B(true)).group("Text"),
    d("power.battery_saver", Sec::Power, "Battery saver", "Auto turns on at the threshold while unplugged. Low fps, no particles, no drift, no dissolve.", Choice(&[("auto", "Auto"), ("on", "On"), ("off", "Off")]), S("auto"), P::Power, "power low fps battery"),
    d("power.threshold", Sec::Power, "Auto threshold", "Battery level at or below which saver turns on in Auto.", Range { min: 5.0, max: 50.0, step: 5.0, unit: "%" }, N(20.0), P::Power, "battery percent level"),
    d("cache.auto_prune", Sec::Cache, "Prune automatically", "On start and when these limits change, delete the oldest cached files over the limits below. Off keeps only the built-in per-cache limits.", Toggle, B(true), P::None, "cache clean limit evict"),
    d("cache.max_mb", Sec::Cache, "Cache size limit", "Total for art, processed grids, metadata and downloaded images. Oldest entries go first.", Range { min: 256.0, max: 8192.0, step: 256.0, unit: " MB" }, N(2048.0), P::None, "cache size disk space limit maximum").when("cache.auto_prune", B(true)),
    d("cache.max_age", Sec::Cache, "Discard cached files older than", "Cached art and grids not rewritten for this long are removed. They are rebuilt when needed.", Choice(&[("0", "Never"), ("30", "30 days"), ("90", "90 days"), ("180", "180 days")]), S("0"), P::None, "cache age days expire old").when("cache.auto_prune", B(true)),
    d("updates.channel", Sec::Updates, "Channel", "", Choice(&[("stable", "Stable"), ("beta", "Beta")]), S("stable"), P::None, "release"),
    d("updates.auto_check", Sec::Updates, "Check automatically", "", Toggle, B(true), P::None, "auto"),
    d("diagnostics.log_level", Sec::Diagnostics, "Log level", "How much gl writes to its log files. Use Debug when chasing a sync, account or art problem. GL_LOG or RUST_LOG overrides this.", Choice(gl_log::LEVELS), S("info"), P::None, "logs logging debug trace verbose diagnostics troubleshoot"),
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn keys_are_unique_and_sectioned() {
        let mut seen = HashSet::new();
        for d in DEFS {
            assert!(seen.insert(d.key), "duplicate key {}", d.key);
            assert!(d.key.starts_with(|c: char| c.is_ascii_lowercase()));
            assert!(Section::ALL.contains(&d.section));
        }
        for s in Section::ALL {
            // Sections without schema rows must have a custom pane (stores, profiles, updates).
            if defs_in(s).count() == 0 {
                assert!(matches!(s, Section::Stores | Section::Emulators | Section::Profiles | Section::Updates), "{s:?} is empty");
            }
        }
    }

    #[test]
    fn defaults_are_valid_for_their_kind() {
        for d in DEFS {
            match (d.kind, d.default) {
                (Kind::Toggle, Dv::B(_)) => {}
                (Kind::Choice(opts), Dv::S(v)) => assert!(opts.iter().any(|(o, _)| *o == v), "{} default {v}", d.key),
                (Kind::Range { min, max, .. }, Dv::N(n)) => assert!((min..=max).contains(&n), "{} default {n}", d.key),
                (Kind::Folders, _) => {}
                (k, dv) => panic!("{}: kind {k:?} does not match default {dv:?}", d.key),
            }
        }
    }

    #[test]
    fn palette_entries_cover_every_control() {
        for d in DEFS {
            let e = palette_entries(d);
            match d.kind {
                Kind::Folders => assert!(e.is_empty()),
                Kind::Toggle => assert_eq!(e.len(), 1),
                Kind::Choice(opts) => assert_eq!(e.len(), opts.len()),
                Kind::Range { .. } => assert!(!e.is_empty()),
            }
        }
        assert!(find_def("search.exclude_hidden").is_some_and(|d| matches!(d.default, Dv::B(true))));
        assert!(find_def("power.battery_saver").is_some());
        let off = find_def("general.offline").expect("offline setting");
        assert!(matches!((off.kind, off.default, off.preview), (Kind::Toggle, Dv::B(false), Preview::Offline)));
        assert!(off.help.len() > 40, "needs explanatory text");
    }

    #[test]
    fn dependencies_point_at_real_settings_and_hide_rows() {
        use serde_json::json;
        for d in DEFS {
            for dep in d.when.iter().flatten() {
                assert!(find_def(dep.key).is_some(), "{} depends on unknown {}", d.key, dep.key);
                assert_ne!(dep.key, d.key);
            }
        }
        let scale = find_def("theme.art_scale").unwrap();
        assert!(scale.visible(&|_| json!(true)));
        assert!(!scale.visible(&|_| json!(false)));
        assert!(scale.visible(&|_| serde_json::Value::Null), "unknown values keep the row visible");
        let speed = find_def("theme.decrypt_speed").unwrap();
        assert!(!speed.visible(&|_| json!(false)));
    }

    #[test]
    fn small_ranges_list_every_step() {
        let d = find_def("theme.art_scale").unwrap();
        let titles: Vec<_> = palette_entries(d).into_iter().map(|(t, _)| t).collect();
        assert_eq!(titles.len(), 5);
        assert!(titles[1].contains('2'));
    }
}
