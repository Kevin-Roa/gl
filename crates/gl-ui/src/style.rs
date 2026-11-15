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

/// The page background for a game: the neutral background pulled slightly toward a dark shade of
/// the art colour (light themes get a faint wash instead).
pub fn content_bg_for(bg: Rgb, accent: Rgb, light: bool) -> Rgb {
    if light {
        mix(bg, accent, 0.08)
    } else {
        let dark = [(accent[0] as f32 * 0.30) as u8, (accent[1] as f32 * 0.30) as u8, (accent[2] as f32 * 0.30) as u8];
        mix(bg, dark, 0.14)
    }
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

    /// Hard floor (logical px) for the height of any interactive control, chips and
    /// segmented options included. Desktop meets WCAG 2.5.8 (24 px); handheld and TV are
    /// sized for thumbs and couch distance.
    pub fn min_target(self) -> f32 {
        match self {
            Self::Desktop => 24.0,
            Self::Handheld => 40.0,
            Self::Tv => 56.0,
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

/// The neutral colours of one scheme in one mode. Accents, status colours and borders are derived
/// from these and the game's art palette, so a scheme only has to supply the grounds and text.
#[derive(Clone, Copy, Debug)]
pub struct Grounds {
    pub bg: Rgb,
    pub surface: Rgb,
    pub surface2: Rgb,
    pub text: Rgb,
    pub dim: Rgb,
    pub faint: Rgb,
}

const fn g(bg: Rgb, surface: Rgb, surface2: Rgb, text: Rgb, dim: Rgb, faint: Rgb) -> Grounds {
    Grounds { bg, surface, surface2, text, dim, faint }
}

/// A named colour scheme with a dark and a light variant (`theme.mode` picks the variant).
#[derive(Debug)]
pub struct Scheme {
    pub id: &'static str,
    pub name: &'static str,
    pub dark: Grounds,
    pub light: Grounds,
}

impl Scheme {
    pub fn grounds(&self, light: bool) -> &Grounds {
        if light { &self.light } else { &self.dark }
    }
}

/// Every scheme, default first. Keep in step with the `theme.scheme` choices in the settings schema
/// (a test checks they match). Text, dim and faint must reach WCAG AA (4.5:1) on all three grounds.
pub static SCHEMES: &[Scheme] = &[
    Scheme {
        id: "midnight",
        name: "Midnight",
        dark: g([11, 12, 15], [18, 20, 25], [27, 30, 37], [226, 230, 238], [174, 181, 195], [132, 140, 154]),
        light: g([244, 242, 238], [250, 249, 246], [233, 231, 225], [24, 26, 32], [72, 78, 90], [92, 97, 109]),
    },
    Scheme {
        id: "slate",
        name: "Slate",
        dark: g([17, 21, 28], [24, 29, 38], [34, 40, 52], [226, 232, 240], [186, 196, 212], [148, 160, 179]),
        light: g([241, 244, 248], [250, 251, 253], [226, 231, 238], [22, 28, 38], [70, 80, 96], [90, 100, 116]),
    },
    Scheme {
        id: "amoled",
        name: "AMOLED",
        dark: g([0, 0, 0], [10, 10, 12], [22, 23, 27], [236, 238, 242], [178, 184, 196], [140, 146, 159]),
        light: g([255, 255, 255], [247, 247, 247], [235, 235, 235], [0, 0, 0], [60, 60, 60], [85, 85, 85]),
    },
    Scheme {
        id: "nord",
        name: "Nord",
        dark: g([46, 52, 64], [59, 66, 82], [67, 76, 94], [236, 239, 244], [220, 227, 240], [194, 205, 223]),
        light: g([236, 239, 244], [245, 247, 250], [229, 233, 240], [46, 52, 64], [70, 80, 100], [76, 86, 106]),
    },
    Scheme {
        id: "gruvbox",
        name: "Gruvbox",
        dark: g([40, 40, 40], [50, 48, 47], [60, 56, 54], [235, 219, 178], [222, 210, 180], [196, 183, 154]),
        light: g([251, 241, 199], [253, 247, 222], [242, 229, 188], [60, 56, 54], [92, 82, 70], [102, 92, 84]),
    },
    Scheme {
        id: "solarized",
        name: "Solarized",
        dark: g([0, 43, 54], [7, 54, 66], [16, 64, 77], [238, 232, 213], [202, 214, 214], [178, 194, 196]),
        light: g([253, 246, 227], [255, 251, 240], [238, 232, 213], [7, 54, 66], [60, 86, 94], [80, 104, 112]),
    },
    Scheme {
        id: "dracula",
        name: "Dracula",
        dark: g([30, 31, 41], [40, 42, 54], [52, 55, 70], [248, 248, 242], [206, 210, 230], [172, 180, 210]),
        light: g([255, 251, 235], [255, 253, 243], [238, 234, 215], [31, 31, 31], [80, 76, 90], [96, 92, 106]),
    },
    Scheme {
        id: "rose",
        name: "Rosé",
        dark: g([25, 23, 36], [31, 29, 46], [38, 35, 58], [224, 222, 244], [186, 182, 212], [156, 152, 184]),
        light: g([250, 244, 237], [255, 250, 243], [242, 233, 222], [60, 56, 90], [80, 74, 110], [90, 84, 120]),
    },
    Scheme {
        id: "terminal",
        name: "Terminal",
        dark: g([4, 12, 6], [8, 20, 10], [14, 32, 17], [150, 255, 170], [112, 204, 130], [88, 170, 106]),
        light: g([236, 244, 236], [245, 250, 245], [222, 235, 222], [10, 50, 20], [40, 86, 52], [58, 102, 70]),
    },
    Scheme {
        id: "contrast",
        name: "High contrast",
        dark: g([0, 0, 0], [12, 12, 12], [26, 26, 26], [255, 255, 255], [232, 232, 232], [208, 208, 208]),
        light: g([255, 255, 255], [255, 255, 255], [238, 238, 238], [0, 0, 0], [30, 30, 30], [50, 50, 50]),
    },
];

/// Fixed accent choices for `theme.accent`: (id, hue in degrees, saturation). The id `art` (anything
/// not listed) follows the selected game's palette instead.
pub const ACCENTS: &[(&str, f32, f32)] = &[
    ("blue", 215.0, 0.75),
    ("teal", 175.0, 0.7),
    ("green", 140.0, 0.65),
    ("amber", 40.0, 0.85),
    ("red", 5.0, 0.75),
    ("pink", 330.0, 0.7),
    ("violet", 268.0, 0.7),
];

/// Hue and saturation for a pinned accent id, or `None` to follow the game.
pub fn pinned_accent(id: &str) -> Option<(f32, f32)> {
    ACCENTS.iter().find(|a| a.0 == id).map(|a| (a.1, a.2))
}

/// Keyboard and controller focus ring colour (`theme.focus_ring`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FocusRing {
    /// Each control keeps its own focus colour (the accent, or the text colour).
    #[default]
    Match,
    /// The text colour: the strongest contrast the scheme offers.
    Contrast,
    /// Yellow (amber on light schemes).
    Bright,
    /// Cyan (deep blue on light schemes).
    Cool,
}

impl FocusRing {
    pub const ALL: [FocusRing; 4] = [Self::Match, Self::Contrast, Self::Bright, Self::Cool];

    pub fn id(self) -> &'static str {
        match self {
            Self::Match => "match",
            Self::Contrast => "contrast",
            Self::Bright => "bright",
            Self::Cool => "cool",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|f| f.id() == id).unwrap_or_default()
    }

    /// Fixed ring colour for the mode, or `None` to leave each control's own colour.
    fn color(self, light: bool, text: Rgb) -> Option<Rgb> {
        match (self, light) {
            (Self::Match, _) => None,
            (Self::Contrast, _) => Some(text),
            (Self::Bright, false) => Some([255, 214, 10]),
            (Self::Bright, true) => Some([122, 78, 0]),
            (Self::Cool, false) => Some([80, 220, 255]),
            (Self::Cool, true) => Some([0, 90, 140]),
        }
    }
}

/// Corner rounding of buttons, rows, chips, tags and text fields (`theme.corners`). Covers, artwork
/// and the segmented controls stay square.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Corners {
    /// Square corners (the original).
    #[default]
    Sharp,
    Soft,
    Round,
}

impl Corners {
    pub const ALL: [Corners; 3] = [Self::Sharp, Self::Soft, Self::Round];

    pub fn id(self) -> &'static str {
        match self {
            Self::Sharp => "sharp",
            Self::Soft => "soft",
            Self::Round => "round",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|c| c.id() == id).unwrap_or_default()
    }

    /// Corner radius in design px.
    pub fn radius(self) -> f32 {
        match self {
            Self::Sharp => 0.0,
            Self::Soft => 4.0,
            Self::Round => 8.0,
        }
    }
}

/// Shape of profile avatars (`theme.avatar_shape`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AvatarShape {
    /// Square corners (the original).
    #[default]
    Square,
    Rounded,
    Circle,
}

impl AvatarShape {
    pub const ALL: [AvatarShape; 3] = [Self::Square, Self::Rounded, Self::Circle];

    pub fn id(self) -> &'static str {
        match self {
            Self::Square => "square",
            Self::Rounded => "rounded",
            Self::Circle => "circle",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|s| s.id() == id).unwrap_or_default()
    }

    /// Corner radius as a fraction of the avatar's side (0.5 is a full circle).
    pub fn radius_fraction(self) -> f32 {
        match self {
            Self::Square => 0.0,
            Self::Rounded => 0.2,
            Self::Circle => 0.5,
        }
    }
}

/// Text under a cover card (`library.card_text` in the grid, `home.card_text` on Home).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardText {
    /// Title and a small line (playtime, genre or last played): the original.
    Full,
    Title,
    /// The cover alone.
    None,
}

impl CardText {
    pub fn from_id(id: &str) -> Self {
        match id {
            "title" => Self::Title,
            "none" => Self::None,
            _ => Self::Full,
        }
    }

    pub fn title(self) -> bool {
        self != Self::None
    }

    pub fn details(self) -> bool {
        self == Self::Full
    }

    /// Height in design px reserved under the cover for the text, the card's padding and border
    /// included, so a row is always exactly as tall as the card in it. It is generous, never
    /// tight: a card taller than its row would overlap the next one.
    pub fn reserve(self) -> f32 {
        match self {
            Self::Full => 48.0,
            Self::Title => 32.0,
            Self::None => 14.0,
        }
    }

    /// How much shorter than a full card this text makes it, in design px (0 for the original).
    pub fn trim(self) -> f32 {
        Self::Full.reserve() - self.reserve()
    }
}

/// What the search button in the middle of the top bar says (`theme.search_button`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchButton {
    /// "Search  Ctrl K" (the original).
    #[default]
    Full,
    /// "Search".
    Label,
    /// "Ctrl K", the shortcut alone.
    Shortcut,
}

impl SearchButton {
    pub const ALL: [SearchButton; 3] = [Self::Full, Self::Label, Self::Shortcut];

    pub fn id(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Label => "label",
            Self::Shortcut => "shortcut",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|s| s.id() == id).unwrap_or_default()
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Full => "Search  Ctrl K",
            Self::Label => "Search",
            Self::Shortcut => "Ctrl K",
        }
    }

    /// Button width in design px. The command palette grows out of this width, and each text must
    /// fit inside it (a test measures them at the mono font's character width).
    pub fn width(self) -> f32 {
        match self {
            Self::Full => 150.0,
            Self::Label => 100.0,
            Self::Shortcut => 90.0,
        }
    }
}

/// Scrollbar look (`theme.scrollbar`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollbarStyle {
    /// Thin, and fades out when idle (the original look).
    #[default]
    Fade,
    /// Thin, and stays visible whenever the content scrolls.
    Always,
    /// Thicker, and stays visible: easier to see and grab from a distance.
    Wide,
}

impl ScrollbarStyle {
    pub const ALL: [ScrollbarStyle; 3] = [Self::Fade, Self::Always, Self::Wide];

    pub fn id(self) -> &'static str {
        match self {
            Self::Fade => "fade",
            Self::Always => "always",
            Self::Wide => "wide",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|s| s.id() == id).unwrap_or_default()
    }

    /// Whether the bar fades out when nothing is happening.
    pub fn fades(self) -> bool {
        self == Self::Fade
    }

    /// Thumb width in px; `hot` is the pointer near the bar or a drag in progress.
    pub fn width(self, hot: bool) -> f32 {
        match (self, hot) {
            (Self::Wide, false) => 8.0,
            (Self::Wide, true) => 12.0,
            (_, false) => 3.0,
            (_, true) => 6.0,
        }
    }

    /// Opacity multiplier of the thumb; the idle fade only applies to the fading style.
    pub fn alpha(self, idle_alpha: f32) -> f32 {
        if self.fades() { idle_alpha } else { 1.0 }
    }
}

/// How the selected cover card is marked (`theme.card_highlight`). There is deliberately no
/// "nothing" choice: the selection must always be visible.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CardHighlight {
    /// An accent outline and a glow (the original look).
    #[default]
    OutlineGlow,
    Outline,
    /// The glow alone. Falls back to the outline when the glow effect is switched off.
    Glow,
}

impl CardHighlight {
    pub const ALL: [CardHighlight; 3] = [Self::OutlineGlow, Self::Outline, Self::Glow];

    pub fn id(self) -> &'static str {
        match self {
            Self::OutlineGlow => "outline_glow",
            Self::Outline => "outline",
            Self::Glow => "glow",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|c| c.id() == id).unwrap_or_default()
    }
}

/// How the selected row in a list, menu or palette is marked (`theme.selection`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Selection {
    /// A tinted fill and an accent rail on the left edge (the original look).
    #[default]
    FillRail,
    /// A stronger tinted fill, no rail.
    Fill,
    /// The accent rail only, no fill.
    Rail,
}

impl Selection {
    pub const ALL: [Selection; 3] = [Self::FillRail, Self::Fill, Self::Rail];

    pub fn id(self) -> &'static str {
        match self {
            Self::FillRail => "fill_rail",
            Self::Fill => "fill",
            Self::Rail => "rail",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|s| s.id() == id).unwrap_or_default()
    }
}

/// How the current page's tab is marked in the top bar (`theme.tab_style`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabStyle {
    /// An accent line under the tab (the original look).
    #[default]
    Underline,
    /// A tinted fill behind the tab.
    Fill,
    /// Only the brighter text colour.
    Plain,
}

impl TabStyle {
    pub const ALL: [TabStyle; 3] = [Self::Underline, Self::Fill, Self::Plain];

    pub fn id(self) -> &'static str {
        match self {
            Self::Underline => "underline",
            Self::Fill => "fill",
            Self::Plain => "plain",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|s| s.id() == id).unwrap_or_default()
    }
}

/// Seconds a toast stays up for a `theme.toast_time` id; unknown ids mean the original 2.6 s.
pub fn toast_life_secs(id: &str) -> f32 {
    match id {
        "short" => 1.6,
        "long" => 5.0,
        _ => 2.6,
    }
}

/// Seconds a toast spends fading in, and fading out at the end of its life.
const TOAST_FADE_IN: f32 = 0.15;
const TOAST_FADE_OUT: f32 = 0.4;

/// Opacity of a toast `age` seconds old that lives `life` seconds. Without motion it is fully
/// opaque until it disappears.
pub fn toast_alpha(age: f32, life: f32, motion: bool) -> f32 {
    if !motion {
        return 1.0;
    }
    let fade_out = 1.0 - ((age - (life - TOAST_FADE_OUT)) / TOAST_FADE_OUT).clamp(0.0, 1.0);
    fade_out.min((age / TOAST_FADE_IN).clamp(0.0, 1.0))
}

/// Game page header height relative to the original for a `game.header_size` id. The compact size
/// is the smallest that still holds a title wrapped onto two lines with its buttons.
pub fn game_header_factor(id: &str) -> f32 {
    match id {
        "compact" => 0.75,
        "tall" => 1.25,
        _ => 1.0,
    }
}

/// Opacity multiplier for the backdrop behind dialogs and the command palette, for a
/// `theme.backdrop` id. Unknown ids mean normal.
pub fn backdrop_factor(id: &str) -> f32 {
    match id {
        "light" => 0.6,
        "strong" => 1.3,
        _ => 1.0,
    }
}

/// Library page header height relative to the original for a `library.header_size` id.
pub fn library_header_factor(id: &str) -> f32 {
    match id {
        "compact" => 0.8,
        "tall" => 1.25,
        _ => 1.0,
    }
}

/// Library sidebar width relative to the original for a `library.sidebar_width` id.
pub fn sidebar_width_factor(id: &str) -> f32 {
    match id {
        "narrow" => 0.8,
        "wide" => 1.2,
        _ => 1.0,
    }
}

/// Size of Home's "Recently played" row relative to the original for a `home.recent_row` id:
/// 1 full, 0.75 small, 0 hidden. Unknown ids mean full.
pub fn recent_row_scale(id: &str) -> f32 {
    match id {
        "small" => 0.75,
        "hidden" => 0.0,
        _ => 1.0,
    }
}

/// Height-to-width ratio of the original cover shape.
pub const DEFAULT_COVER_ASPECT: f32 = 1.4;

/// Cover height over width for a `theme.cover_shape` id; unknown ids mean the original tall shape.
pub fn cover_aspect_factor(id: &str) -> f32 {
    match id {
        "poster" => 1.5,
        "square" => 1.0,
        "wide" => 9.0 / 16.0,
        _ => DEFAULT_COVER_ASPECT,
    }
}

/// Distinct artwork tones for a `theme.art_tones` id; unknown ids mean all five.
pub fn art_tones_count(id: &str) -> u8 {
    match id {
        "three" => 3,
        "two" => 2,
        _ => 5,
    }
}

/// How far hero art is dimmed toward the page colour for a `theme.art_dim` id; unknown ids mean full.
pub fn art_dim_amount(id: &str) -> f32 {
    match id {
        "soft" => 0.25,
        "dim" => 0.5,
        "faint" => 0.75,
        _ => 0.0,
    }
}

/// Opacity multiplier for borders from a `theme.border_strength` id; unknown ids mean normal.
pub fn border_strength_factor(id: &str) -> f32 {
    match id {
        "subtle" => 0.75,
        "strong" => 1.7,
        _ => 1.0,
    }
}

/// Duration multiplier for a `theme.motion_style` id; unknown ids mean smooth (the original timing).
pub fn motion_speed_factor(id: &str) -> f32 {
    match id {
        "snappy" => 0.5,
        "relaxed" => 1.8,
        _ => 1.0,
    }
}

/// UI size multiplier for a `theme.ui_size` id; unknown ids mean normal.
pub fn ui_size_factor(id: &str) -> f32 {
    match id {
        "small" => 0.9,
        "large" => 1.15,
        "xlarge" => 1.3,
        _ => 1.0,
    }
}

/// The scheme with this id; unknown ids fall back to the default.
pub fn scheme_by_id(id: &str) -> &'static Scheme {
    SCHEMES.iter().find(|s| s.id == id).unwrap_or(&SCHEMES[0])
}

/// Appearance values derived from preferences. Cheap to copy.
#[derive(Clone, Copy, Debug)]
pub struct Derived {
    pub light: bool,
    pub scheme: &'static Scheme,
    /// Fixed accent (hue, saturation) that replaces the game's colour for the UI accent, if any.
    pub accent_pin: Option<(f32, f32)>,
    /// Interface size multiplier from `theme.ui_size`, on top of the display mode's scale.
    pub ui_size: f32,
    pub focus_ring: FocusRing,
    /// Duration multiplier for page transitions, the art dissolve and the tint follow
    /// (`theme.motion_style`): below 1 is snappier, above 1 slower.
    pub motion_speed: f32,
    /// Opacity multiplier for borders (`theme.border_strength`).
    pub border_strength: f32,
    /// How far the hero art is pulled toward the page colour (`theme.art_dim`), 0 to 0.8.
    pub art_dim: f32,
    pub selection: Selection,
    pub card_highlight: CardHighlight,
    pub scrollbar: ScrollbarStyle,
    pub search_button: SearchButton,
    /// Text under Home's recently played covers (`home.card_text`).
    pub home_card_text: CardText,
    pub avatar_shape: AvatarShape,
    pub corners: Corners,
    /// Opacity multiplier for the dialog backdrop (`theme.backdrop`).
    pub backdrop: f32,
    /// Cover height over width (`theme.cover_shape`).
    pub cover_aspect: f32,
    /// Size of Home's recently played row: 1 full, 0.75 small, 0 hidden (`home.recent_row`).
    pub recent_scale: f32,
    /// Game page header height factor (`game.header_size`).
    pub game_header: f32,
    /// Library sidebar width factor (`library.sidebar_width`).
    pub sidebar_k: f32,
    /// Library page header height factor (`library.header_size`).
    pub library_header: f32,
    pub badge_style: crate::stores::BadgeStyle,
    pub hint_style: crate::pad::HintStyle,
    /// Seconds a notification stays up (`theme.toast_time`).
    pub toast_life: f32,
    /// Notifications appear at the top of the window instead of the bottom (`theme.toast_position`).
    pub toast_top: bool,
    pub tab_style: TabStyle,
    /// Show the "gl_" wordmark at the left of the top bar (`theme.wordmark`).
    pub wordmark: bool,
    /// Dither cell size for the header (hero) art.
    pub art_scale: u32,
    /// Dither cell size for cards and covers.
    pub card_scale: u32,
    pub particles: bool,
    pub dither: bool,
    /// Pattern used when `dither` is on (`theme.dither_pattern`).
    pub dither_pattern: gl_art::Dither,
    /// Distinct artwork tones: 5 (all), 3 or 2 (`theme.art_tones`).
    pub art_tones: u8,
    /// Ambient particle shape (`theme.particle_shape`).
    pub particle_shape: crate::particles::Shape,
    /// Reduce art to the palette's levels (true) or keep a smooth tone range.
    pub banded: bool,
    /// Tint real art with the game's palette (true) or show its original colours.
    pub tint: bool,
    /// Text decryption effect on, and its speed multiplier (1.0 is normal).
    pub decrypt: bool,
    pub decrypt_speed: f32,
    pub decrypt_scope: crate::decrypt::Level,
    pub density: f32,
    pub motion: bool,
    pub battery_saver: bool,
    pub parallax: bool,
    pub ambient: bool,
    pub glow: bool,
    pub display: DisplayMode,
    pub tv_safe: f32,
    pub compact: bool,
    /// Hero redraw rate for whatever still animates (15 in battery saver, else 30).
    pub hero_fps: u32,
    pub fullscreen: bool,
}

impl Derived {
    /// The pattern to render art with: `Off` (flat bands) when dithering is switched off.
    pub fn dither_mode(&self) -> gl_art::Quant {
        let pattern = if self.dither { self.dither_pattern } else { gl_art::Dither::Off };
        gl_art::Quant::new(pattern, self.art_tones)
    }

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
                scheme: &SCHEMES[0],
                accent_pin: None,
                ui_size: 1.0,
                focus_ring: FocusRing::Match,
                motion_speed: 1.0,
                border_strength: 1.0,
                art_dim: 0.0,
                selection: Selection::FillRail,
                card_highlight: CardHighlight::OutlineGlow,
                scrollbar: ScrollbarStyle::Fade,
                search_button: SearchButton::Full,
                home_card_text: CardText::Full,
                avatar_shape: AvatarShape::Square,
                corners: Corners::Sharp,
                backdrop: 1.0,
                cover_aspect: DEFAULT_COVER_ASPECT,
                recent_scale: 1.0,
                game_header: 1.0,
                sidebar_k: 1.0,
                library_header: 1.0,
                badge_style: crate::stores::BadgeStyle::Code,
                hint_style: crate::pad::HintStyle::Chips,
                toast_life: 2.6,
                toast_top: false,
                tab_style: TabStyle::Underline,
                wordmark: true,
                art_scale: 2,
                card_scale: 1,
                particles: true,
                dither: true,
                dither_pattern: gl_art::Dither::Bayer4,
                art_tones: 5,
                particle_shape: crate::particles::Shape::Specks,
                banded: true,
                tint: true,
                decrypt: true,
                decrypt_speed: 1.0,
                decrypt_scope: crate::decrypt::Level::Title,
                density: 520.0,
                motion: true,
                battery_saver: false,
                parallax: true,
                ambient: true,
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

    /// Whether a settings row should be shown given the current values of its dependencies.
    pub fn visible(&self, def: &crate::schema::Def) -> bool {
        def.visible(&|k| self.get(k))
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
        set_typeface(Typeface::from_id(&self.string("theme.typeface")));
        let reduced = self.bool("theme.reduced_motion");
        let saver = saver_active(&self.string("power.battery_saver"), self.power_auto);
        self.d = Derived {
            light: self.string("theme.mode") == "light",
            scheme: scheme_by_id(&self.string("theme.scheme")),
            accent_pin: pinned_accent(&self.string("theme.accent")),
            ui_size: ui_size_factor(&self.string("theme.ui_size")),
            focus_ring: FocusRing::from_id(&self.string("theme.focus_ring")),
            motion_speed: motion_speed_factor(&self.string("theme.motion_style")),
            border_strength: border_strength_factor(&self.string("theme.border_strength")),
            art_dim: art_dim_amount(&self.string("theme.art_dim")),
            selection: Selection::from_id(&self.string("theme.selection")),
            card_highlight: CardHighlight::from_id(&self.string("theme.card_highlight")),
            scrollbar: ScrollbarStyle::from_id(&self.string("theme.scrollbar")),
            search_button: SearchButton::from_id(&self.string("theme.search_button")),
            home_card_text: CardText::from_id(&self.string("home.card_text")),
            avatar_shape: AvatarShape::from_id(&self.string("theme.avatar_shape")),
            corners: Corners::from_id(&self.string("theme.corners")),
            backdrop: backdrop_factor(&self.string("theme.backdrop")),
            cover_aspect: cover_aspect_factor(&self.string("theme.cover_shape")),
            recent_scale: recent_row_scale(&self.string("home.recent_row")),
            game_header: game_header_factor(&self.string("game.header_size")),
            sidebar_k: sidebar_width_factor(&self.string("library.sidebar_width")),
            library_header: library_header_factor(&self.string("library.header_size")),
            badge_style: crate::stores::BadgeStyle::from_id(&self.string("theme.badge_style")),
            hint_style: crate::pad::HintStyle::from_id(&self.string("theme.hint_style")),
            toast_life: toast_life_secs(&self.string("theme.toast_time")),
            toast_top: self.string("theme.toast_position") == "top",
            tab_style: TabStyle::from_id(&self.string("theme.tab_style")),
            wordmark: self.bool("theme.wordmark"),
            art_scale: self.num("theme.art_scale").round().clamp(1.0, 6.0) as u32,
            card_scale: self.num("theme.card_scale").round().clamp(1.0, 6.0) as u32,
            particles: self.bool("theme.particles") && !saver,
            dither: self.bool("theme.dither"),
            dither_pattern: gl_art::Dither::from_id(&self.string("theme.dither_pattern")),
            art_tones: art_tones_count(&self.string("theme.art_tones")),
            particle_shape: crate::particles::Shape::from_id(&self.string("theme.particle_shape")),
            banded: self.bool("theme.banded"),
            tint: self.bool("theme.art_tint"),
            decrypt: self.bool("theme.decrypt"),
            decrypt_speed: crate::decrypt::speed_factor(&self.string("theme.decrypt_speed")),
            decrypt_scope: crate::decrypt::scope_level(&self.string("theme.decrypt_scope")),
            density: self.num("theme.density") as f32,
            motion: !reduced && !saver,
            battery_saver: saver,
            parallax: self.bool("theme.parallax"),
            ambient: self.bool("theme.ambient"),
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
    /// Page background tinted with a dark shade of the current game's art colour.
    pub content_bg: Rgb,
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
    /// Backing drawn behind text that sits over hero art (page blurbs, synopsis, hero text).
    pub art_scrim: Hsla,
    pub glow_on: bool,
    /// Fixed focus ring colour from `theme.focus_ring`, if one is chosen.
    pub focus_ring: Option<Hsla>,
    pub selection: Selection,
    pub card_highlight: CardHighlight,
    pub scrollbar: ScrollbarStyle,
    pub search_button: SearchButton,
    /// Text under Home's recently played covers.
    pub home_card_text: CardText,
    pub avatar_shape: AvatarShape,
    pub corners: Corners,
    /// Cover height over width.
    pub cover_aspect: f32,
    /// Size of Home's recently played row (1 full, 0 hidden).
    pub recent_scale: f32,
    /// Game page header height factor.
    pub game_header: f32,
    /// Library sidebar width factor.
    pub sidebar_k: f32,
    /// Library page header height factor.
    pub library_header: f32,
    pub tab_style: TabStyle,
    pub scale: f32,
    pub compact: bool,
    /// Minimum hit-target height (logical px) for the display mode.
    pub hit: f32,
    /// Page padding multiplier for the display mode.
    pub dens: f32,
    /// Floor for any interactive control height (logical px).
    pub floor: f32,
    pub hue: f32,
    pub sat: f32,
}

/// Opacity of [`Theme::art_scrim`]; the contrast test proves text stays AA over the worst art level.
pub const ART_SCRIM_ALPHA: f32 = 0.91;

/// The system interface font for this platform.
pub const SYSTEM_UI_FONT: &str = if cfg!(target_os = "windows") {
    "Segoe UI"
} else if cfg!(target_os = "macos") {
    ".AppleSystemUIFont"
} else {
    "Noto Sans"
};

/// A serif face every desktop ships: Georgia on Windows and macOS, a common serif on Linux.
pub const SERIF_UI_FONT: &str = if cfg!(target_os = "linux") { "DejaVu Serif" } else { "Georgia" };

/// Interface typeface (`theme.typeface`). Monospace labels stay monospace in every choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Typeface {
    /// The platform's interface font.
    #[default]
    System,
    /// The monospace font everywhere, for a terminal look.
    Mono,
    /// A serif face.
    Serif,
}

impl Typeface {
    pub const ALL: [Typeface; 3] = [Self::System, Self::Mono, Self::Serif];

    pub fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Mono => "mono",
            Self::Serif => "serif",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|t| t.id() == id).unwrap_or_default()
    }

    /// Font family name to hand to the renderer.
    pub fn family(self) -> &'static str {
        match self {
            Self::System => SYSTEM_UI_FONT,
            Self::Mono => FONT_MONO,
            Self::Serif => SERIF_UI_FONT,
        }
    }
}

static UI_TYPEFACE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Select the interface typeface for everything drawn with [`FONT_UI`]. Set from the preferences
/// whenever they change; a text-measuring cache must be rebuilt by the next layout, which GPUI does
/// every frame.
pub fn set_typeface(t: Typeface) {
    let ix = Typeface::ALL.iter().position(|x| *x == t).unwrap_or(0) as u8;
    UI_TYPEFACE.store(ix, std::sync::atomic::Ordering::Relaxed);
}

/// The interface typeface currently in effect.
pub fn typeface() -> Typeface {
    Typeface::ALL.get(UI_TYPEFACE.load(std::sync::atomic::Ordering::Relaxed) as usize).copied().unwrap_or_default()
}

/// Stand-in for the interface font family: converts to whichever one is selected at the time, so
/// `.font_family(FONT_UI)` follows the typeface setting without any call site knowing about it.
#[derive(Clone, Copy, Debug)]
pub struct UiFont;

pub const FONT_UI: UiFont = UiFont;

impl From<UiFont> for gpui::SharedString {
    fn from(_: UiFont) -> Self {
        typeface().family().into()
    }
}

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
        let Grounds { bg, surface, surface2, text, dim, faint } = *d.scheme.grounds(light);
        let (pal_hue, pal_sat) = d.accent_pin.unwrap_or((hue, sat));
        let pal = Palette::for_theme(pal_hue, pal_sat.max(0.2), light);
        let grounds = [bg, surface, surface2];
        // Accent is also used as text, so it must reach AA on every ground; art-derived hues
        // that fall short are pushed toward the text colour.
        let accent_rgb = ensure_contrast(pal.0[2], &grounds, 4.5, text);
        let accent_hi_rgb = ensure_contrast(pal.0[3], &grounds, 4.5, text);
        let on_accent = best_on(&[accent_rgb, accent_hi_rgb], if light { [250, 249, 246] } else { [10, 11, 14] });
        Theme {
            light,
            bg,
            content_bg: content_bg_for(bg, accent_rgb, light),
            surface,
            surface2,
            border: if light { hsla(0.0, 0.0, 0.0, 0.13 * d.border_strength) } else { hsla(0.0, 0.0, 1.0, 0.10 * d.border_strength) },
            border_strong: if light { hsla(0.0, 0.0, 0.0, 0.28 * d.border_strength) } else { hsla(0.0, 0.0, 1.0, 0.24 * d.border_strength) },
            text: rgb_hsla(text, 1.0),
            dim: rgb_hsla(dim, 1.0),
            faint: rgb_hsla(faint, 1.0),
            accent_rgb,
            accent: rgb_hsla(accent_rgb, 1.0),
            accent_hi: rgb_hsla(accent_hi_rgb, 1.0),
            accent_dim: rgb_hsla(mix(bg, accent_rgb, 0.22), 1.0),
            on_accent: rgb_hsla(on_accent, 1.0),
            danger: rgb_hsla(ensure_contrast(if light { [176, 48, 48] } else { [240, 110, 110] }, &grounds, 4.5, text), 1.0),
            ok: rgb_hsla(ensure_contrast(if light { [28, 108, 62] } else { [120, 220, 150] }, &grounds, 4.5, text), 1.0),
            scrim: if light { hsla(0.0, 0.0, 1.0, (0.7 * d.backdrop).min(1.0)) } else { hsla(0.0, 0.0, 0.0, (0.62 * d.backdrop).min(1.0)) },
            art_scrim: rgb_hsla(bg, ART_SCRIM_ALPHA),
            glow_on: d.glow,
            focus_ring: d.focus_ring.color(light, text).map(|c| rgb_hsla(c, 1.0)),
            selection: d.selection,
            card_highlight: d.card_highlight,
            scrollbar: d.scrollbar,
            search_button: d.search_button,
            home_card_text: d.home_card_text,
            avatar_shape: d.avatar_shape,
            corners: d.corners,
            cover_aspect: d.cover_aspect,
            recent_scale: d.recent_scale,
            game_header: d.game_header,
            sidebar_k: d.sidebar_k,
            library_header: d.library_header,
            tab_style: d.tab_style,
            scale: d.display.ui_scale() * d.ui_size * if d.compact { 0.9 } else { 1.0 },
            compact: d.compact,
            hit: d.display.min_hit(),
            dens: d.display.spacing(),
            floor: d.display.min_target(),
            hue,
            sat,
        }
    }

    /// Border colour of a cover card: the accent when selected, unless the glow alone is chosen and
    /// the glow is actually on (then the glow is the whole marker).
    pub fn card_border(&self, selected: bool) -> Hsla {
        let glow_only = self.card_highlight == CardHighlight::Glow && self.glow_on;
        if selected && !glow_only { self.accent } else { transparent() }
    }

    /// Glow around a selected cover card, at `strength` (none for the outline-only style).
    pub fn card_glow(&self, selected: bool, strength: f32) -> Vec<BoxShadow> {
        if selected && self.card_highlight != CardHighlight::Outline { self.glow(strength) } else { vec![] }
    }

    /// Line under a top-bar tab: the accent for the current tab in the underline style.
    pub fn tab_line(&self, current: bool) -> Hsla {
        if current && self.tab_style == TabStyle::Underline { self.accent } else { transparent() }
    }

    /// Fill behind a top-bar tab: tinted for the current tab in the fill style.
    pub fn tab_fill(&self, current: bool) -> Hsla {
        if current && self.tab_style == TabStyle::Fill { self.tinted(0.14) } else { transparent() }
    }

    /// Corner radius of a control (button, row, chip, tag or text field) in the chosen style.
    pub fn corner(&self) -> Pixels {
        px((self.corners.radius() * self.scale).round())
    }

    /// Corner radius for an avatar `size` design px wide, in the chosen shape.
    pub fn avatar_radius(&self, size: f32) -> Pixels {
        px(f32::from(self.s(size)) * self.avatar_shape.radius_fraction())
    }

    /// Height of a cover `w` wide, in the chosen cover shape.
    pub fn cover_h(&self, w: f32) -> f32 {
        (w * self.cover_aspect).round()
    }

    /// Background of a selected row. `amount` is the usual tint strength; the fill-only style raises
    /// it to 0.22 (the strongest tint the contrast tests cover) and the rail-only style draws none.
    pub fn sel_bg(&self, amount: f32) -> Hsla {
        match self.selection {
            Selection::FillRail => self.tinted(amount),
            Selection::Fill => self.tinted(amount.max(0.22)),
            Selection::Rail => transparent(),
        }
    }

    /// Colour of the accent rail on a selected row (transparent when the style has none).
    pub fn sel_rail(&self) -> Hsla {
        match self.selection {
            Selection::Fill => transparent(),
            _ => self.accent,
        }
    }

    /// Colour of a focused control's border: the chosen focus ring, else the control's own `default`.
    pub fn ring(&self, default: Hsla) -> Hsla {
        self.focus_ring.unwrap_or(default)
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
        px((base * self.scale).max(self.hit * (base / 32.0).min(1.0)).max(self.floor).round())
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

/// Mix `fg` toward `toward` until it reaches `min` contrast on every ground (or is fully there).
pub fn ensure_contrast(fg: Rgb, grounds: &[Rgb], min: f64, toward: Rgb) -> Rgb {
    let mut c = fg;
    for step in 0..=20 {
        c = mix(fg, toward, step as f32 / 20.0);
        if grounds.iter().all(|g| contrast(c, *g) >= min) {
            break;
        }
    }
    c
}

/// Text colour for filled surfaces: `preferred`, else whichever of near-black or near-white
/// has the better worst-case contrast against all the fills.
pub fn best_on(fills: &[Rgb], preferred: Rgb) -> Rgb {
    let worst = |c: Rgb| fills.iter().map(|f| contrast(c, *f)).fold(f64::MAX, f64::min);
    if worst(preferred) >= 4.5 {
        return preferred;
    }
    [[10, 11, 14], [250, 249, 246]].into_iter().max_by(|a, b| worst(*a).total_cmp(&worst(*b))).unwrap_or(preferred)
}

/// WCAG 2.x relative luminance of an sRGB colour.
pub fn luminance(c: Rgb) -> f64 {
    let f = |v: u8| {
        let v = v as f64 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
}

/// WCAG contrast ratio between two opaque colours (1.0 to 21.0).
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Opaque colour of an `Hsla` token composited over `bg`.
pub fn flatten(c: Hsla, bg: Rgb) -> Rgb {
    let r: Rgba = c.into();
    let ch = |fg: f32, b: u8| ((fg * r.a + (b as f32 / 255.0) * (1.0 - r.a)) * 255.0).round().clamp(0.0, 255.0) as u8;
    [ch(r.r, bg[0]), ch(r.g, bg[1]), ch(r.b, bg[2])]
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
    fn content_background_is_a_dark_tint_of_the_art_colour() {
        let bg = [11, 12, 15];
        let warm = content_bg_for(bg, [220, 120, 40], false);
        let cool = content_bg_for(bg, [40, 120, 220], false);
        assert!(warm[0] > warm[2] && cool[2] > cool[0], "{warm:?} {cool:?}");
        // Still dark.
        assert!(warm.iter().all(|c| *c < 60) && cool.iter().all(|c| *c < 60));
        // Light themes stay light.
        assert!(content_bg_for([244, 242, 238], [220, 120, 40], true).iter().all(|c| *c > 190));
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
    fn interactive_targets_respect_floor() {
        for (mode, floor) in [("desktop", 24.0), ("handheld", 40.0), ("tv", 56.0)] {
            let t = Theme::new(&prefs(&[("display.mode", json!(mode))]).d, 200.0, 0.5);
            for base in [18.0, 22.0, 28.0, 32.0, 36.0, 44.0] {
                assert!(f32::from(t.target(base)) >= floor, "{mode} base {base}");
            }
        }
    }

    #[test]
    fn safe_area_only_in_tv() {
        let p = prefs(&[("display.mode", json!("tv")), ("display.tv_safe", json!(5.0))]);
        assert!((p.d.safe_frac() - 0.05).abs() < 1e-6);
        let p = prefs(&[("display.tv_safe", json!(5.0))]);
        assert_eq!(p.d.safe_frac(), 0.0);
    }

    #[test]
    fn schemes_match_the_settings_choices_and_unknown_ids_fall_back() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.scheme").map(|d| d.kind) else {
            panic!("theme.scheme must be a Choice");
        };
        let ids: Vec<_> = opts.iter().map(|(v, _)| *v).collect();
        let table: Vec<_> = SCHEMES.iter().map(|s| s.id).collect();
        assert_eq!(ids, table);
        for (o, s) in opts.iter().zip(SCHEMES) {
            assert_eq!(o.1, s.name);
        }
        assert_eq!(find_def("theme.scheme").map(|d| d.default), Some(Dv::S("midnight")));
        assert_eq!(scheme_by_id("nope").id, "midnight");
        let p = prefs(&[("theme.scheme", json!("nord")), ("theme.mode", json!("light"))]);
        assert_eq!(Theme::new(&p.d, 200.0, 0.5).bg, SCHEMES[3].light.bg);
        // The first scheme is the original look.
        assert_eq!(Theme::new(&prefs(&[]).d, 200.0, 0.5).bg, [11, 12, 15]);
    }

    #[test]
    fn accent_choices_match_schema_and_pinning_ignores_the_game() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.accent").map(|d| d.kind) else {
            panic!("theme.accent must be a Choice");
        };
        let ids: Vec<_> = opts.iter().map(|(v, _)| *v).collect();
        let mut expect = vec!["art"];
        expect.extend(ACCENTS.iter().map(|a| a.0));
        assert_eq!(ids, expect);
        assert!(pinned_accent("art").is_none() && pinned_accent("nope").is_none());
        let mut d = prefs(&[]).d;
        let followed = (Theme::new(&d, 20.0, 0.8).accent_rgb, Theme::new(&d, 220.0, 0.8).accent_rgb);
        assert_ne!(followed.0, followed.1);
        d.accent_pin = pinned_accent("violet");
        assert_eq!(Theme::new(&d, 20.0, 0.8).accent_rgb, Theme::new(&d, 220.0, 0.8).accent_rgb);
        assert_eq!(prefs(&[("theme.accent", json!("teal"))]).d.accent_pin, pinned_accent("teal"));
    }

    #[test]
    fn dither_pattern_setting_matches_art_patterns_and_respects_the_toggle() {
        use gl_art::Dither;
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.dither_pattern").map(|d| d.kind) else {
            panic!("theme.dither_pattern must be a Choice");
        };
        // Every option is a real pattern; Off is the separate toggle.
        for (id, _) in opts {
            assert_ne!(Dither::from_id(id), Dither::Off, "{id}");
            assert_eq!(Dither::from_id(id).id(), *id);
        }
        assert_eq!(find_def("theme.dither_pattern").map(|d| d.default), Some(Dv::S("bayer4")));
        assert_eq!(prefs(&[]).d.dither_mode(), gl_art::Quant::default());
        assert_eq!(prefs(&[("theme.dither_pattern", json!("dots"))]).d.dither_mode().pattern, Dither::Dots);
        assert_eq!(prefs(&[("theme.dither_pattern", json!("dots")), ("theme.dither", json!(false))]).d.dither_mode().pattern, Dither::Off);
    }

    #[test]
    fn particle_shape_setting_matches_the_shapes() {
        use crate::particles::Shape;
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.particle_shape").map(|d| d.kind) else {
            panic!("theme.particle_shape must be a Choice");
        };
        let ids: Vec<_> = opts.iter().map(|(v, _)| *v).collect();
        assert_eq!(ids, Shape::ALL.iter().map(|s| s.id()).collect::<Vec<_>>());
        assert_eq!(find_def("theme.particle_shape").map(|d| d.default), Some(Dv::S("specks")));
        assert_eq!(prefs(&[]).d.particle_shape, Shape::Specks);
        assert_eq!(prefs(&[("theme.particle_shape", json!("snow"))]).d.particle_shape, Shape::Snow);
    }

    #[test]
    fn focus_ring_setting_matches_the_enum_and_default_leaves_controls_alone() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.focus_ring").map(|d| d.kind) else {
            panic!("theme.focus_ring must be a Choice");
        };
        let ids: Vec<_> = opts.iter().map(|(v, _)| *v).collect();
        assert_eq!(ids, FocusRing::ALL.iter().map(|f| f.id()).collect::<Vec<_>>());
        assert_eq!(find_def("theme.focus_ring").map(|d| d.default), Some(Dv::S("match")));
        assert_eq!(FocusRing::from_id("nope"), FocusRing::Match);
        let own = hsla(0.3, 0.5, 0.5, 1.0);
        let t = Theme::new(&prefs(&[]).d, 200.0, 0.5);
        assert!(t.focus_ring.is_none() && t.ring(own) == own);
        let t = Theme::new(&prefs(&[("theme.focus_ring", json!("bright"))]).d, 200.0, 0.5);
        assert_ne!(t.ring(own), own);
        // Contrast follows the scheme's text colour.
        let t = Theme::new(&prefs(&[("theme.focus_ring", json!("contrast"))]).d, 200.0, 0.5);
        assert_eq!(t.ring(own), t.text);
    }

    /// A focus ring is a UI graphic: it needs 3:1 against every ground it can sit on.
    #[test]
    fn focus_rings_are_visible_on_every_scheme_and_mode() {
        let mut fails = vec![];
        for (sc, light) in SCHEMES.iter().flat_map(|s| [(s, false), (s, true)]) {
            for ring in FocusRing::ALL.iter().filter(|r| **r != FocusRing::Match) {
                let mut d = prefs(&[]).d;
                d.light = light;
                d.scheme = sc;
                d.focus_ring = *ring;
                let t = Theme::new(&d, 200.0, 0.5);
                let c = flatten(t.ring(t.text), t.bg);
                for (gn, g) in [("bg", t.bg), ("surface", t.surface), ("surface2", t.surface2)] {
                    let r = contrast(c, g);
                    if r < 3.0 {
                        fails.push(format!("{} {} {} on {gn}: {r:.2}", sc.id, if light { "light" } else { "dark" }, ring.id()));
                    }
                }
            }
        }
        assert!(fails.is_empty(), "{}", fails.join("\n"));
    }

    /// Strong borders must stay at least as visible as normal ones, subtle ones must still be
    /// distinguishable (1.4:1 for the strong border, the same floor the contrast test uses).
    #[test]
    fn border_strength_orders_visibility_and_subtle_stays_visible() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.border_strength").map(|d| d.kind) else {
            panic!("theme.border_strength must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), ["subtle", "normal", "strong"]);
        assert_eq!(find_def("theme.border_strength").map(|d| d.default), Some(Dv::S("normal")));
        assert_eq!(border_strength_factor("nope"), 1.0);
        let mut fails = vec![];
        for (sc, light) in SCHEMES.iter().flat_map(|s| [(s, false), (s, true)]) {
            let vis = |id: &str, g: fn(&Theme) -> Rgb| {
                let mut d = prefs(&[("theme.border_strength", json!(id))]).d;
                d.light = light;
                d.scheme = sc;
                let t = Theme::new(&d, 200.0, 0.5);
                let ground = g(&t);
                contrast(flatten(t.border_strong, ground), ground)
            };
            for (gn, g) in [("bg", (|t: &Theme| t.bg) as fn(&Theme) -> Rgb), ("surface2", |t: &Theme| t.surface2)] {
                let (s, n, st) = (vis("subtle", g), vis("normal", g), vis("strong", g));
                if !(s < n && n < st) {
                    fails.push(format!("{} {} {gn}: {s:.2} {n:.2} {st:.2} not increasing", sc.id, if light { "light" } else { "dark" }));
                }
                if s < 1.3 {
                    fails.push(format!("{} {} {gn}: subtle only {s:.2}", sc.id, if light { "light" } else { "dark" }));
                }
            }
        }
        assert!(fails.is_empty(), "{}", fails.join("\n"));
    }

    #[test]
    fn typeface_setting_matches_the_enum_and_families_are_distinct_real_names() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.typeface").map(|d| d.kind) else {
            panic!("theme.typeface must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), Typeface::ALL.iter().map(|t| t.id()).collect::<Vec<_>>());
        assert_eq!(find_def("theme.typeface").map(|d| d.default), Some(Dv::S("system")));
        assert_eq!(Typeface::from_id("nope"), Typeface::System);
        // The default is the platform font the app always used; mono reuses the existing mono face.
        assert_eq!(Typeface::System.family(), SYSTEM_UI_FONT);
        assert_eq!(Typeface::Mono.family(), FONT_MONO);
        let fams: Vec<_> = Typeface::ALL.iter().map(|t| t.family()).collect();
        let unique: std::collections::HashSet<_> = fams.iter().collect();
        assert_eq!(unique.len(), fams.len(), "{fams:?}");
        assert!(fams.iter().all(|f| !f.is_empty()));
        // The stored preference selects the typeface (the process-wide switch itself is not asserted
        // here: every test builds its own preferences, which would race on it).
        assert_eq!(Typeface::from_id(&prefs(&[("theme.typeface", json!("serif"))]).string("theme.typeface")), Typeface::Serif);
    }

    #[test]
    fn art_tones_setting_feeds_the_quantizer_and_the_default_is_five() {
        use gl_art::Dither;
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.art_tones").map(|d| d.kind) else {
            panic!("theme.art_tones must be a Choice");
        };
        let counts: Vec<u8> = opts.iter().map(|(v, _)| art_tones_count(v)).collect();
        assert_eq!(counts, [5, 3, 2]);
        assert_eq!(find_def("theme.art_tones").map(|d| d.default), Some(Dv::S("five")));
        assert_eq!(art_tones_count("nope"), 5);
        assert_eq!(prefs(&[]).d.art_tones, 5);
        let q = prefs(&[("theme.art_tones", json!("three"))]).d.dither_mode();
        assert_eq!((q.pattern, q.tone_count()), (Dither::Bayer4, 3));
        // The tone count survives the dithering toggle: flat bands still use three tones.
        let q = prefs(&[("theme.art_tones", json!("two")), ("theme.dither", json!(false))]).d.dither_mode();
        assert_eq!((q.pattern, q.tone_count()), (Dither::Off, 2));
        // The row hides with palette quantization, which it depends on.
        let def = find_def("theme.art_tones").unwrap();
        assert!(prefs(&[]).visible(def) && !prefs(&[("theme.banded", json!(false))]).visible(def));
    }

    #[test]
    fn tab_styles_mark_only_the_current_tab_in_the_chosen_way() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.tab_style").map(|d| d.kind) else {
            panic!("theme.tab_style must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), TabStyle::ALL.iter().map(|s| s.id()).collect::<Vec<_>>());
        assert_eq!(find_def("theme.tab_style").map(|d| d.default), Some(Dv::S("underline")));
        assert_eq!(find_def("theme.wordmark").map(|d| d.default), Some(Dv::B(true)));
        assert_eq!(TabStyle::from_id("nope"), TabStyle::Underline);
        assert!(prefs(&[]).d.wordmark);
        assert!(!prefs(&[("theme.wordmark", json!(false))]).d.wordmark);
        let none = hsla(0.0, 0.0, 0.0, 0.0);
        let mk = |id: &str| Theme::new(&prefs(&[("theme.tab_style", json!(id))]).d, 200.0, 0.5);
        let (u, f, p) = (mk("underline"), mk("fill"), mk("plain"));
        // Default: the accent underline, no fill, as before.
        assert_eq!((u.tab_line(true), u.tab_fill(true)), (u.accent, none));
        assert_eq!((f.tab_line(true), f.tab_fill(true)), (none, f.tinted(0.14)));
        assert_eq!((p.tab_line(true), p.tab_fill(true)), (none, none));
        // Other tabs are never marked, whatever the style.
        for t in [u, f, p] {
            assert_eq!((t.tab_line(false), t.tab_fill(false)), (none, none));
        }
    }

    /// The current tab's text sits on the fill: it must stay readable.
    #[test]
    fn current_tab_text_is_readable_on_the_fill_in_every_scheme() {
        let mut fails = vec![];
        for (sc, light) in SCHEMES.iter().flat_map(|s| [(s, false), (s, true)]) {
            let mut d = prefs(&[]).d;
            d.light = light;
            d.scheme = sc;
            d.tab_style = TabStyle::Fill;
            let t = Theme::new(&d, 200.0, 0.9);
            // The top bar is the page background at 80% over the content background.
            let bar = flatten(rgb_hsla(t.bg, 0.8), t.content_bg);
            let ground = flatten(t.tab_fill(true), bar);
            let c = contrast(flatten(t.text, ground), ground);
            if c < 4.5 {
                fails.push(format!("{} {}: {c:.2}", sc.id, if light { "light" } else { "dark" }));
            }
        }
        assert!(fails.is_empty(), "{}", fails.join("\n"));
    }

    #[test]
    fn toast_settings_and_the_default_fade_match_the_original_timing() {
        let choices = |key: &str| match find_def(key).map(|d| d.kind) {
            Some(crate::schema::Kind::Choice(o)) => o.iter().map(|(v, _)| *v).collect::<Vec<_>>(),
            _ => panic!("{key} must be a Choice"),
        };
        assert_eq!(choices("theme.toast_position"), ["bottom", "top"]);
        assert_eq!(choices("theme.toast_time"), ["short", "normal", "long"]);
        assert_eq!(find_def("theme.toast_position").map(|d| d.default), Some(Dv::S("bottom")));
        assert_eq!(find_def("theme.toast_time").map(|d| d.default), Some(Dv::S("normal")));
        let lives: Vec<f32> = choices("theme.toast_time").iter().map(|t| toast_life_secs(t)).collect();
        assert_eq!(lives, [1.6, 2.6, 5.0]);
        assert_eq!(toast_life_secs("nope"), 2.6);
        let d = prefs(&[]).d;
        assert!(!d.toast_top && d.toast_life == 2.6);
        let d = prefs(&[("theme.toast_position", json!("top")), ("theme.toast_time", json!("long"))]).d;
        assert!(d.toast_top && d.toast_life == 5.0);

        // At the default life the fade is the original curve: in over 0.15 s, out over the last 0.4 s.
        let old = |age: f32| (1.0 - ((age - 2.2) / 0.4).clamp(0.0, 1.0)).min((age / 0.15).clamp(0.0, 1.0));
        for i in 0..=30 {
            let age = i as f32 * 0.1;
            assert!((toast_alpha(age, 2.6, true) - old(age)).abs() < 1e-5, "age {age}");
        }
        // Whatever the life: invisible at birth, solid in the middle, gone by the end.
        for life in lives {
            assert_eq!(toast_alpha(0.0, life, true), 0.0);
            assert_eq!(toast_alpha(life / 2.0, life, true), 1.0);
            assert!(toast_alpha(life, life, true) <= 1e-6, "life {life}");
            // Fading out is monotone.
            let mut prev = 1.0;
            for i in 0..=40 {
                let a = toast_alpha(life - 0.4 + i as f32 * 0.01, life, true);
                assert!(a <= prev + 1e-6);
                prev = a;
            }
        }
        // Without motion a toast is simply there until it is removed.
        assert_eq!(toast_alpha(0.0, 2.6, false), 1.0);
        assert_eq!(toast_alpha(2.5, 2.6, false), 1.0);
    }

    #[test]
    fn hint_style_setting_matches_the_enum_and_hidden_gives_the_footer_back() {
        use crate::pad::HintStyle;
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.hint_style").map(|d| d.kind) else {
            panic!("theme.hint_style must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), HintStyle::ALL.iter().map(|h| h.id()).collect::<Vec<_>>());
        assert_eq!(find_def("theme.hint_style").map(|d| d.default), Some(Dv::S("chips")));
        assert_eq!(HintStyle::from_id("nope"), HintStyle::Chips);
        assert_eq!(prefs(&[]).d.hint_style, HintStyle::Chips);
        assert_eq!(prefs(&[("theme.hint_style", json!("keys"))]).d.hint_style, HintStyle::Keys);
        for scale in [0.9f32, 1.0, 1.5] {
            let full = crate::app::footer_height(scale);
            assert!(full > 0.0);
            for s in [HintStyle::Chips, HintStyle::Plain, HintStyle::Keys] {
                assert_eq!(s.footer_height(scale), full, "{s:?}");
            }
            assert_eq!(HintStyle::Hidden.footer_height(scale), 0.0);
        }
    }

    #[test]
    fn badge_style_setting_matches_the_enum() {
        use crate::stores::BadgeStyle;
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.badge_style").map(|d| d.kind) else {
            panic!("theme.badge_style must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), BadgeStyle::ALL.iter().map(|b| b.id()).collect::<Vec<_>>());
        assert_eq!(find_def("theme.badge_style").map(|d| d.default), Some(Dv::S("code")));
        assert_eq!(prefs(&[]).d.badge_style, BadgeStyle::Code);
        assert_eq!(prefs(&[("theme.badge_style", json!("hidden"))]).d.badge_style, BadgeStyle::Hidden);
    }

    #[test]
    fn library_header_setting_matches_the_factors_and_defaults_to_standard() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("library.header_size").map(|d| d.kind) else {
            panic!("library.header_size must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), ["compact", "standard", "tall"]);
        let factors: Vec<f32> = opts.iter().map(|(v, _)| prefs(&[("library.header_size", json!(v))]).d.library_header).collect();
        assert_eq!(factors, [0.8, 1.0, 1.25]);
        assert_eq!(find_def("library.header_size").map(|d| d.default), Some(Dv::S("standard")));
        assert_eq!(library_header_factor("nope"), 1.0);
        assert_eq!(Theme::new(&prefs(&[("library.header_size", json!("compact"))]).d, 200.0, 0.5).library_header, 0.8);
    }

    #[test]
    fn game_header_setting_scales_the_header_and_defaults_to_standard() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("game.header_size").map(|d| d.kind) else {
            panic!("game.header_size must be a Choice");
        };
        let factors: Vec<f32> = opts.iter().map(|(v, _)| prefs(&[("game.header_size", json!(v))]).d.game_header).collect();
        assert_eq!(factors, [0.75, 1.0, 1.25]);
        assert_eq!(find_def("game.header_size").map(|d| d.default), Some(Dv::S("standard")));
        assert_eq!(game_header_factor("nope"), 1.0);
        assert_eq!(prefs(&[]).d.game_header, 1.0);
        assert_eq!(Theme::new(&prefs(&[("game.header_size", json!("tall"))]).d, 200.0, 0.5).game_header, 1.25);
    }

    #[test]
    fn recent_row_setting_scales_the_home_row_and_defaults_to_full() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("home.recent_row").map(|d| d.kind) else {
            panic!("home.recent_row must be a Choice");
        };
        let scales: Vec<f32> = opts.iter().map(|(v, _)| prefs(&[("home.recent_row", json!(v))]).d.recent_scale).collect();
        assert_eq!(scales, [1.0, 0.75, 0.0]);
        assert_eq!(find_def("home.recent_row").map(|d| d.default), Some(Dv::S("full")));
        assert_eq!(recent_row_scale("nope"), 1.0);
        assert_eq!(prefs(&[]).d.recent_scale, 1.0);
        assert_eq!(Theme::new(&prefs(&[("home.recent_row", json!("hidden"))]).d, 200.0, 0.5).recent_scale, 0.0);
    }

    #[test]
    fn cover_shape_setting_gives_the_expected_heights_and_default_is_unchanged() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.cover_shape").map(|d| d.kind) else {
            panic!("theme.cover_shape must be a Choice");
        };
        let ids: Vec<_> = opts.iter().map(|(v, _)| *v).collect();
        assert_eq!(ids, ["tall", "poster", "square", "wide"]);
        assert_eq!(find_def("theme.cover_shape").map(|d| d.default), Some(Dv::S("tall")));
        let t = |id: &str| Theme::new(&prefs(&[("theme.cover_shape", json!(id))]).d, 200.0, 0.5);
        // The default keeps the old (w * 1.4).round() exactly.
        for w in [100.0f32, 143.0, 180.0, 221.0] {
            assert_eq!(t("tall").cover_h(w), (w * 1.4).round());
        }
        assert_eq!(t("poster").cover_h(180.0), 270.0);
        assert_eq!(t("square").cover_h(180.0), 180.0);
        assert_eq!(t("wide").cover_h(160.0), 90.0);
        assert_eq!(cover_aspect_factor("nope"), DEFAULT_COVER_ASPECT);
        assert_eq!(prefs(&[]).d.cover_aspect, DEFAULT_COVER_ASPECT);
    }

    #[test]
    fn corner_styles_step_up_scale_with_the_ui_and_sharp_is_the_original() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.corners").map(|d| d.kind) else {
            panic!("theme.corners must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), Corners::ALL.iter().map(|c| c.id()).collect::<Vec<_>>());
        assert_eq!(find_def("theme.corners").map(|d| d.default), Some(Dv::S("sharp")));
        assert_eq!(Corners::from_id("nope"), Corners::Sharp);
        assert_eq!(prefs(&[]).d.corners, Corners::Sharp);
        let t = |id: &str, display: &str| Theme::new(&prefs(&[("theme.corners", json!(id)), ("display.mode", json!(display))]).d, 200.0, 0.5);
        for mode in ["desktop", "handheld", "tv"] {
            let (s, so, r) = (f32::from(t("sharp", mode).corner()), f32::from(t("soft", mode).corner()), f32::from(t("round", mode).corner()));
            assert_eq!(s, 0.0, "sharp must stay square, the original look");
            assert!(0.0 < so && so < r, "{mode}: {so} {r}");
        }
        // Bigger UI modes round proportionally more, so the corners keep their look.
        assert!(f32::from(t("round", "tv").corner()) > f32::from(t("round", "desktop").corner()));
        // Even the roundest corner is far below half the smallest control's height: never a lens shape.
        let smallest = f32::from(t("round", "desktop").s(20.0));
        assert!(f32::from(t("round", "desktop").corner()) * 2.0 <= smallest);
    }

    #[test]
    fn avatar_shapes_round_the_corners_by_size_and_square_is_the_original() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.avatar_shape").map(|d| d.kind) else {
            panic!("theme.avatar_shape must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), AvatarShape::ALL.iter().map(|s| s.id()).collect::<Vec<_>>());
        assert_eq!(find_def("theme.avatar_shape").map(|d| d.default), Some(Dv::S("square")));
        assert_eq!(AvatarShape::from_id("nope"), AvatarShape::Square);
        let t = |id: &str, display: &str| Theme::new(&prefs(&[("theme.avatar_shape", json!(id)), ("display.mode", json!(display))]).d, 200.0, 0.5);
        for mode in ["desktop", "handheld", "tv"] {
            for size in [32.0f32, 40.0, 48.0, 64.0] {
                let side = f32::from(t("square", mode).s(size));
                assert_eq!(f32::from(t("square", mode).avatar_radius(size)), 0.0, "square has sharp corners");
                let (r, c) = (f32::from(t("rounded", mode).avatar_radius(size)), f32::from(t("circle", mode).avatar_radius(size)));
                assert!(0.0 < r && r < c, "{mode} {size}: {r} {c}");
                // A circle's radius is exactly half the side, so it is round and never over-rounded.
                assert_eq!(c, side / 2.0, "{mode} {size}");
            }
        }
    }

    #[test]
    fn home_card_text_setting_matches_the_card_text_choices_and_defaults_to_full() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("home.card_text").map(|d| d.kind) else {
            panic!("home.card_text must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), ["full", "title", "none"]);
        assert_eq!(find_def("home.card_text").map(|d| d.default), Some(Dv::S("full")));
        // It offers exactly what the grid's setting offers.
        let Some(crate::schema::Kind::Choice(grid)) = find_def("library.card_text").map(|d| d.kind) else {
            panic!("library.card_text must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), grid.iter().map(|(v, _)| *v).collect::<Vec<_>>());
        assert_eq!(prefs(&[]).d.home_card_text, CardText::Full);
        assert_eq!(prefs(&[("home.card_text", json!("none"))]).d.home_card_text, CardText::None);
        assert_eq!(CardText::from_id("nope"), CardText::Full);
        assert_eq!(CardText::Full.reserve(), 48.0);
        assert!(CardText::None.reserve() < CardText::Title.reserve() && CardText::Title.reserve() < CardText::Full.reserve());
    }

    #[test]
    fn search_button_texts_fit_their_widths_and_full_is_the_original() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.search_button").map(|d| d.kind) else {
            panic!("theme.search_button must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), SearchButton::ALL.iter().map(|s| s.id()).collect::<Vec<_>>());
        assert_eq!(find_def("theme.search_button").map(|d| d.default), Some(Dv::S("full")));
        assert_eq!(SearchButton::from_id("nope"), SearchButton::Full);
        assert_eq!((SearchButton::Full.text(), SearchButton::Full.width()), ("Search  Ctrl K", 150.0));
        // The button's text is 11.5 design px monospace, about 0.62 em per character, and the button
        // keeps 12 px of padding on each side: the text must fit with room to spare.
        for s in SearchButton::ALL {
            let text_w = s.text().chars().count() as f32 * 11.5 * 0.62;
            assert!(text_w + 24.0 <= s.width(), "{:?}: text {text_w} + padding does not fit {}", s, s.width());
        }
        // Shorter text, narrower button; the palette grows out of whichever width is shown.
        assert!(SearchButton::Shortcut.width() < SearchButton::Label.width() && SearchButton::Label.width() < SearchButton::Full.width());
        let t = |id: &str| Theme::new(&prefs(&[("theme.search_button", json!(id))]).d, 200.0, 0.5);
        assert_eq!(f32::from(crate::palette::search_button_w(&t("full"))), 150.0);
        assert_eq!(f32::from(crate::palette::search_button_w(&t("label"))), 100.0);
    }

    #[test]
    fn backdrop_setting_steps_the_dimming_and_normal_is_the_original() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.backdrop").map(|d| d.kind) else {
            panic!("theme.backdrop must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), ["light", "normal", "strong"]);
        assert_eq!(find_def("theme.backdrop").map(|d| d.default), Some(Dv::S("normal")));
        assert_eq!(backdrop_factor("nope"), 1.0);
        for light in [false, true] {
            let alpha = |id: &str| {
                let mut d = prefs(&[("theme.backdrop", json!(id))]).d;
                d.light = light;
                Theme::new(&d, 200.0, 0.5).scrim.a
            };
            let (l, n, s) = (alpha("light"), alpha("normal"), alpha("strong"));
            assert!(l < n && n < s && s <= 1.0, "light {light}: {l} {n} {s}");
            // Normal is the original opacity: 0.7 over light pages, 0.62 over dark ones.
            assert!((n - if light { 0.7 } else { 0.62 }).abs() < 1e-6, "light {light}: {n}");
            // Even the lightest backdrop still visibly dims the page.
            assert!(l >= 0.35);
        }
    }

    #[test]
    fn card_highlight_always_leaves_a_selected_card_visible() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.card_highlight").map(|d| d.kind) else {
            panic!("theme.card_highlight must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), CardHighlight::ALL.iter().map(|c| c.id()).collect::<Vec<_>>());
        assert_eq!(find_def("theme.card_highlight").map(|d| d.default), Some(Dv::S("outline_glow")));
        assert_eq!(CardHighlight::from_id("nope"), CardHighlight::OutlineGlow);
        let none = hsla(0.0, 0.0, 0.0, 0.0);
        let mk = |style: &str, glow: bool| Theme::new(&prefs(&[("theme.card_highlight", json!(style)), ("theme.glow", json!(glow))]).d, 200.0, 0.5);
        for glow in [true, false] {
            for style in CardHighlight::ALL.map(CardHighlight::id) {
                let t = mk(style, glow);
                // Unselected cards are never marked.
                assert_eq!((t.card_border(false), t.card_glow(false, 1.0).len()), (none, 0), "{style} glow {glow}");
                // A selected card always shows something: an outline or a glow.
                let marked = t.card_border(true) != none || !t.card_glow(true, 1.0).is_empty();
                assert!(marked, "{style} with glow {glow} left the selected card unmarked");
            }
        }
        // The original look: outline and glow.
        let t = mk("outline_glow", true);
        assert_eq!((t.card_border(true), t.card_glow(true, 0.8).len()), (t.accent, 1));
        // Outline only has no glow; glow only has no outline, unless the glow is off.
        assert_eq!((mk("outline", true).card_border(true), mk("outline", true).card_glow(true, 0.8).len()), (mk("outline", true).accent, 0));
        assert_eq!((mk("glow", true).card_border(true), mk("glow", true).card_glow(true, 0.8).len()), (none, 1));
        assert_eq!(mk("glow", false).card_border(true), mk("glow", false).accent);
    }

    #[test]
    fn selection_styles_pick_fill_and_rail_and_the_default_is_unchanged() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.selection").map(|d| d.kind) else {
            panic!("theme.selection must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), Selection::ALL.iter().map(|s| s.id()).collect::<Vec<_>>());
        assert_eq!(find_def("theme.selection").map(|d| d.default), Some(Dv::S("fill_rail")));
        assert_eq!(Selection::from_id("nope"), Selection::FillRail);
        let mk = |id: &str| Theme::new(&prefs(&[("theme.selection", json!(id))]).d, 200.0, 0.5);
        let none = hsla(0.0, 0.0, 0.0, 0.0);
        let (fr, f, r) = (mk("fill_rail"), mk("fill"), mk("rail"));
        // Original look: the usual tint and the accent rail.
        assert_eq!((fr.sel_bg(0.14), fr.sel_rail()), (fr.tinted(0.14), fr.accent));
        // Fill only: a stronger fill (never beyond the contrast-tested 0.22), no rail.
        assert_eq!((f.sel_bg(0.14), f.sel_rail()), (f.tinted(0.22), none));
        assert_eq!(f.sel_bg(0.3), f.tinted(0.3), "an already-strong tint is kept");
        // Rail only: no fill.
        assert_eq!((r.sel_bg(0.14), r.sel_rail()), (none, r.accent));
    }

    /// Whatever marks the selection, text on it must stay readable.
    #[test]
    fn text_is_readable_on_every_selection_style_in_every_scheme() {
        let mut fails = vec![];
        for (sc, light) in SCHEMES.iter().flat_map(|s| [(s, false), (s, true)]) {
            for sel in Selection::ALL {
                for hue in (0..360).step_by(30) {
                    let mut d = prefs(&[]).d;
                    d.light = light;
                    d.scheme = sc;
                    d.selection = sel;
                    let t = Theme::new(&d, hue as f32, 0.9);
                    for amount in [0.14, 0.16] {
                        let ground = flatten(t.sel_bg(amount), t.surface);
                        for (n, tok) in [("text", t.text), ("dim", t.dim)] {
                            let c = contrast(flatten(tok, ground), ground);
                            if c < 4.5 {
                                fails.push(format!("{} {} {} {n} hue {hue}: {c:.2}", sc.id, if light { "light" } else { "dark" }, sel.id()));
                            }
                        }
                    }
                }
            }
        }
        fails.dedup_by(|a, b| a.split(" hue").next() == b.split(" hue").next());
        assert!(fails.is_empty(), "{}", fails.join("\n"));
    }

    #[test]
    fn art_dim_setting_steps_up_and_defaults_to_full_brightness() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.art_dim").map(|d| d.kind) else {
            panic!("theme.art_dim must be a Choice");
        };
        let amounts: Vec<f32> = opts.iter().map(|(v, _)| prefs(&[("theme.art_dim", json!(v))]).d.art_dim).collect();
        assert_eq!(amounts, [0.0, 0.25, 0.5, 0.75]);
        assert_eq!(find_def("theme.art_dim").map(|d| d.default), Some(Dv::S("full")));
        assert_eq!(prefs(&[]).d.art_dim, 0.0);
        assert_eq!(art_dim_amount("nope"), 0.0);
        // Never dim all the way: the picture must stay recognisable.
        assert!(amounts.iter().all(|a| *a < 0.8));
    }

    #[test]
    fn motion_style_scales_durations_and_smooth_is_the_original_timing() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.motion_style").map(|d| d.kind) else {
            panic!("theme.motion_style must be a Choice");
        };
        let speeds: Vec<f32> = opts.iter().map(|(v, _)| prefs(&[("theme.motion_style", json!(v))]).d.motion_speed).collect();
        assert_eq!(speeds, [0.5, 1.0, 1.8]);
        assert_eq!(find_def("theme.motion_style").map(|d| d.default), Some(Dv::S("smooth")));
        assert_eq!(prefs(&[]).d.motion_speed, 1.0);
        assert_eq!(motion_speed_factor("nope"), 1.0);
        // Reduced motion still wins over any style.
        let p = prefs(&[("theme.motion_style", json!("relaxed")), ("theme.reduced_motion", json!(true))]);
        assert!(!p.d.motion);
        // The setting is hidden while reduced motion is on.
        let def = find_def("theme.motion_style").unwrap();
        assert!(!p.visible(def) && prefs(&[]).visible(def));
    }

    #[test]
    fn ui_size_scales_the_theme_and_matches_the_schema() {
        let Some(crate::schema::Kind::Choice(opts)) = find_def("theme.ui_size").map(|d| d.kind) else {
            panic!("theme.ui_size must be a Choice");
        };
        let scales: Vec<f32> = opts.iter().map(|(v, _)| Theme::new(&prefs(&[("theme.ui_size", json!(v))]).d, 200.0, 0.5).scale).collect();
        assert!(scales.windows(2).all(|w| w[0] < w[1]), "{scales:?}");
        assert_eq!(scales[1], 1.0);
        assert_eq!(ui_size_factor("nope"), 1.0);
        // Display mode and size compose.
        let tv = Theme::new(&prefs(&[("display.mode", json!("tv")), ("theme.ui_size", json!("large"))]).d, 200.0, 0.5);
        assert!((tv.scale - 1.5 * 1.15).abs() < 1e-6);
    }

    /// Every pinned accent keeps all tokens at AA in every scheme and mode.
    #[test]
    fn pinned_accents_meet_wcag_aa() {
        let mut fails = vec![];
        for (sc, light) in SCHEMES.iter().flat_map(|s| [(s, false), (s, true)]) {
            for (id, ..) in ACCENTS {
                let mut d = prefs(&[]).d;
                d.light = light;
                d.scheme = sc;
                d.accent_pin = pinned_accent(id);
                let t = Theme::new(&d, 0.0, 0.5);
                for g in [t.bg, t.surface, t.surface2] {
                    for (n, tok) in [("accent", t.accent), ("accent_hi", t.accent_hi)] {
                        let c = contrast(flatten(tok, g), g);
                        if c < 4.5 {
                            fails.push(format!("{} {} {id} {n}: {c:.2}", sc.id, if light { "light" } else { "dark" }));
                        }
                    }
                }
                let acc = flatten(t.accent, t.bg);
                let c = contrast(flatten(t.on_accent, acc), acc);
                if c < 4.5 {
                    fails.push(format!("{} {} {id} on_accent: {c:.2}", sc.id, if light { "light" } else { "dark" }));
                }
            }
        }
        assert!(fails.is_empty(), "{}", fails.join("\n"));
    }

    /// WCAG AA over every colour token, both themes, across many art hues.
    /// Body text needs 4.5:1; borders and other UI graphics need 3:1.
    #[test]
    fn text_over_art_meets_wcag_aa() {
        let mut fails = vec![];
        for (sc, light) in SCHEMES.iter().flat_map(|s| [(s, false), (s, true)]) {
            for hue in (0..360).step_by(10) {
                for sat in [0.2f32, 0.5, 0.9, 1.0] {
                    let mut d = prefs(&[]).d;
                    d.light = light;
                    d.scheme = sc;
                    let t = Theme::new(&d, hue as f32, sat);
                    // Every palette level can sit under the text; the worst one decides.
                    for (lv, art) in Palette::for_theme(hue as f32, sat.max(0.2), light).0.iter().enumerate() {
                        let ground = flatten(t.art_scrim, *art);
                        for (tn, tok) in [("text", t.text), ("dim", t.dim), ("faint", t.faint), ("ok", t.ok)] {
                            let c = contrast(flatten(tok, ground), ground);
                            if c < 4.5 {
                                fails.push(format!("{} {} {tn} over art level {lv} hue {hue} sat {sat}: {c:.2}", sc.id, if light { "light" } else { "dark" }));
                            }
                        }
                    }
                }
            }
        }
        fails.sort();
        fails.dedup_by(|a, b| a.split(" hue").next() == b.split(" hue").next());
        assert!(fails.is_empty(), "text-over-art failures:
{}", fails.join("
"));
    }

    #[test]
    fn theme_tokens_meet_wcag_aa() {
        let mut fails = vec![];
        for (sc, light) in SCHEMES.iter().flat_map(|s| [(s, false), (s, true)]) {
            for hue in (0..360).step_by(10) {
                for sat in [0.2f32, 0.5, 0.9] {
                    let mut d = prefs(&[]).d;
                    d.light = light;
                    d.scheme = sc;
                    let t = Theme::new(&d, hue as f32, sat);
                    let name = |n: &str| format!("{} {} {n} hue {hue} sat {sat}", sc.id, if light { "light" } else { "dark" });
                    let grounds = [("bg", t.bg), ("surface", t.surface), ("surface2", t.surface2)];
                    let mut check = |n: String, fg: Rgb, bg: Rgb, min: f64| {
                        let c = contrast(fg, bg);
                        if c < min {
                            fails.push(format!("{n}: {c:.2} < {min}"));
                        }
                    };
                    for (gn, g) in grounds {
                        for (tn, tok) in [("text", t.text), ("dim", t.dim), ("faint", t.faint), ("danger", t.danger), ("ok", t.ok), ("accent", t.accent), ("accent_hi", t.accent_hi)] {
                            check(name(&format!("{tn} on {gn}")), flatten(tok, g), g, 4.5);
                        }
                        check(name(&format!("border_strong on {gn}")), flatten(t.border_strong, g), g, 1.4);
                    }
                    let acc = flatten(t.accent, t.bg);
                    check(name("on_accent on accent"), flatten(t.on_accent, acc), acc, 4.5);
                    let hi = flatten(t.accent_hi, t.bg);
                    check(name("on_accent on accent_hi (hover)"), flatten(t.on_accent, hi), hi, 4.5);
                    let tint = flatten(t.tinted(0.22), t.bg);
                    check(name("text on tinted selection"), flatten(t.text, tint), tint, 4.5);
                    check(name("dim on tinted selection"), flatten(t.dim, tint), tint, 4.5);
                }
            }
        }
        fails.sort();
        fails.dedup_by(|a, b| a.split(" hue").next() == b.split(" hue").next());
        assert!(fails.is_empty(), "contrast failures:
{}", fails.join("
"));
    }
}
