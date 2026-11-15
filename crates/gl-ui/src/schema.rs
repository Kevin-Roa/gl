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
    d("library.store_tags", Sec::Layout, "Store tags", "How a game's stores are written on Home and in the library's detail panel: the name in a box, the short code, or the name as plain text.", Choice(&[("name", "Name"), ("code", "Code"), ("plain", "Plain")]), S("name"), P::None, "store tags provider names steam epic gog code plain home detail"),
    d("library.card_actions", Sec::Layout, "Card quick actions", "The buttons that appear over a cover when you hover or select it. You can still play from the keyboard or controller and right-click a cover for its menu.", Choice(&[("both", "Play and settings"), ("play", "Play only"), ("settings", "Settings only"), ("none", "None")]), S("both"), P::LibraryView, "card cover buttons play settings gear hover quick actions overlay"),
    d("library.card_text", Sec::Layout, "Grid card text", "What is written under each cover in the grid: the title and a small line with playtime or genre, the title alone, or nothing.", Choice(&[("full", "Title and details"), ("title", "Title only"), ("none", "Cover only")]), S("full"), P::LibraryView, "grid card text title details playtime genre label cover only"),
    d("library.shelf_cards", Sec::Layout, "Shelf: cards per shelf", "How many games each shelf shows before a \"+N more\" button.", Range { min: 6.0, max: 48.0, step: 2.0, unit: "" }, N(24.0), P::None, "shelf shelves cards games how many limit more"),
    d("library.shelf_cover", Sec::Layout, "Shelf: cover size", "Size of the covers on shelves, relative to the library's cover width setting.", Choice(&[("small", "Small"), ("normal", "Normal"), ("large", "Large")]), S("normal"), P::None, "shelf shelves cover size small large"),
    d("library.shelf_counts", Sec::Layout, "Shelf: counts", "Show how many games each shelf holds next to its name.", Toggle, B(true), P::None, "shelf shelves counts numbers games title"),
    d("library.show_count", Sec::Layout, "Library header: game count", "The large \"N games\" number under the collection name.", Toggle, B(true), P::None, "library header count games number title total"),
    d("library.show_view", Sec::Layout, "Library header: view switcher", "The Grid, List, Detail and Shelf buttons. Hidden, the view still follows the default view setting and the command palette.", Toggle, B(true), P::None, "library header view switcher grid list detail shelf buttons"),
    d("library.header_size", Sec::Layout, "Library header", "Height of the title and search header at the top of the library. Compact leaves more room for the games.", Choice(&[("compact", "Compact"), ("standard", "Standard"), ("tall", "Tall")]), S("standard"), P::None, "library header title search height size compact tall banner"),
    d("library.sidebar_width", Sec::Layout, "Sidebar width", "How wide the library sidebar is. Narrow leaves more room for the games; wide fits long collection names.", Choice(&[("narrow", "Narrow"), ("standard", "Standard"), ("wide", "Wide")]), S("standard"), P::None, "sidebar width narrow wide size filters collections"),
    d("library.sidebar_counts", Sec::Layout, "Sidebar counts", "Show how many games each sidebar entry holds.", Toggle, B(true), P::None, "sidebar counts numbers games entries filters collections"),
    d("library.sidebar_side", Sec::Layout, "Sidebar position", "Which side of the library the sidebar sits on.", Choice(&[("left", "Left"), ("right", "Right")]), S("left"), P::None, "sidebar side left right filters collections"),
    d("library.folders", Sec::Library, "Scan folders", "Extra folders to scan for installed games.", Kind::Folders, S(""), P::None, "folders directories scan paths"),
    d("library.view", Sec::Library, "Default view", "Grid, list or detail.", Choice(&[("grid", "Grid"), ("list", "List"), ("detail", "Detail")]), S("grid"), P::LibraryView, "grid list detail layout"),
    d("library.list_density", Sec::Library, "List density", "Row height in list and detail views. Tight fits more games on screen; roomy is easier to hit with a thumb or controller.", Choice(&[("tight", "Tight"), ("normal", "Normal"), ("roomy", "Roomy")]), S("normal"), P::LibraryView, "list rows height compact spacious dense tight roomy detail").group("Layout"),
    d("game.header_size", Sec::Library, "Game page header", "Height of the artwork header at the top of a game's page. Compact leaves more room for the details below it.", Choice(&[("compact", "Compact"), ("standard", "Standard"), ("tall", "Tall")]), S("standard"), P::LibraryView, "game page header hero artwork height size compact tall banner").group("Game page"),
    d("profile.stat_games", Sec::Library, "Profile: games number", "The total number of games at the top of the profile page.", Toggle, B(true), P::LibraryView, "profile page games number total count headline").group("Profile page"),
    d("profile.stat_installed", Sec::Library, "Profile: installed number", "How many of your games are installed.", Toggle, B(true), P::LibraryView, "profile page installed number headline").group("Profile page"),
    d("profile.stat_hidden", Sec::Library, "Profile: hidden number", "How many games you have hidden.", Toggle, B(true), P::LibraryView, "profile page hidden number headline").group("Profile page"),
    d("profile.stat_total", Sec::Library, "Profile: total playtime", "Hours played across your whole library.", Toggle, B(true), P::LibraryView, "profile page total playtime hours headline").group("Profile page"),
    d("profile.stat_last30", Sec::Library, "Profile: last 30 days", "Hours played in the last 30 days.", Toggle, B(true), P::LibraryView, "profile page last 30 days recent playtime headline").group("Profile page"),
    d("profile.show_playstyle", Sec::Library, "Profile: playstyle badges", "The badges describing how you play.", Toggle, B(true), P::LibraryView, "profile page playstyle badges achievements style").group("Profile page"),
    d("profile.show_facts", Sec::Library, "Profile: fun facts", "Favorite genre and platform, most played, streaks and other highlights.", Toggle, B(true), P::LibraryView, "profile page facts highlights favorite streak oldest rated").group("Profile page"),
    d("profile.show_completion", Sec::Library, "Profile: library completion", "How much of your library you have played.", Toggle, B(true), P::LibraryView, "profile page completion backlog played progress").group("Profile page"),
    d("profile.show_weekly", Sec::Library, "Profile: hours per week", "The bar chart of hours played over the last 12 weeks.", Toggle, B(true), P::LibraryView, "profile page weekly hours chart graph").group("Profile page"),
    d("profile.show_breakdowns", Sec::Library, "Profile: most played, stores and genres", "The three ranked panels: most played games, hours by store and hours by genre.", Toggle, B(true), P::LibraryView, "profile page most played store genre breakdown ranked").group("Profile page"),
    d("profile.show_activity", Sec::Library, "Profile: recent activity", "Recently played games and games owned per store at the bottom.", Toggle, B(true), P::LibraryView, "profile page recent activity owned per store").group("Profile page"),
    d("game.show_details", Sec::Library, "Game page: details", "The developer, publisher, genre, release and rating table.", Toggle, B(true), P::LibraryView, "game page details metadata developer publisher release rating table").group("Game page"),
    d("game.show_achievements", Sec::Library, "Game page: achievements", "The achievements progress bar.", Toggle, B(true), P::LibraryView, "game page achievements trophies progress").group("Game page"),
    d("game.show_notes", Sec::Library, "Game page: notes", "Your private notes field. Notes you have saved are kept when this is off.", Toggle, B(true), P::LibraryView, "game page notes private text field").group("Game page"),
    d("game.show_screenshots", Sec::Library, "Game page: screenshots", "The row of screenshots at the bottom.", Toggle, B(true), P::LibraryView, "game page screenshots images shots gallery").group("Game page"),
    d("game.show_playtime", Sec::Library, "Game page: playtime card", "The playtime totals and recent sessions at the top of the right-hand column.", Toggle, B(true), P::LibraryView, "game page playtime card hours sessions stats").group("Game page"),
    d("game.show_duplicates", Sec::Library, "Game page: duplicates card", "The note that appears when the same game was found in more than one place.", Toggle, B(true), P::LibraryView, "game page duplicates merge copies card").group("Game page"),
    d("home.card_text", Sec::Library, "Home: card text", "What is written under each cover in the recently played row: the title and when you last played, the title alone, or nothing.", Choice(&[("full", "Title and details"), ("title", "Title only"), ("none", "Cover only")]), S("full"), P::LibraryView, "home card text title last played recent row label cover only").group("Home"),
    d("home.recent_row", Sec::Library, "Home: recently played row", "The row of covers pinned to the bottom of Home. Small shrinks the covers; hidden gives the whole page to the selected game.", Choice(&[("full", "Full"), ("small", "Small"), ("hidden", "Hidden")]), S("full"), P::LibraryView, "home recently played row covers recent shelf hide small size").group("Home"),
    d("home.recent_count", Sec::Library, "Home: recently played count", "How many games the recently played row shows, at most.", Range { min: 3.0, max: 10.0, step: 1.0, unit: "" }, N(10.0), P::LibraryView, "home recently played count number how many row recent").group("Home"),
    d("home.show_summary", Sec::Library, "Home: description", "Show the game's description under its title on Home.", Toggle, B(true), P::LibraryView, "home summary description blurb text selected game").group("Home"),
    d("home.show_facts", Sec::Library, "Home: details line", "Show developer, release year and rating on Home.", Toggle, B(true), P::LibraryView, "home details developer year release rating facts").group("Home"),
    d("home.show_playtime", Sec::Library, "Home: playtime", "Show hours played and when the game was last played on Home.", Toggle, B(true), P::LibraryView, "home playtime hours last played recent").group("Home"),
    d("home.show_stores", Sec::Library, "Home: stores", "Show which stores own the selected game on Home.", Toggle, B(true), P::LibraryView, "home stores tags providers steam epic gog").group("Home"),
    d("library.col_stores", Sec::Library, "List column: Stores", "Show which stores own each game in the list view.", Toggle, B(true), P::LibraryView, "list column stores badges providers").group("Layout"),
    d("library.col_genre", Sec::Library, "List column: Genre", "Show each game's first genre in the list view.", Toggle, B(true), P::LibraryView, "list column genre category").group("Layout"),
    d("library.col_time", Sec::Library, "List column: Playtime", "Show hours played in the list view. Sorting by playtime still works from the sort menu.", Toggle, B(true), P::LibraryView, "list column playtime hours").group("Layout"),
    d("library.col_last", Sec::Library, "List column: Last played", "Show when each game was last played in the list view.", Toggle, B(true), P::LibraryView, "list column last played recent date").group("Layout"),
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
    d("display.tv_safe", Sec::Display, "TV safe area", "Inset on every edge in TV mode.", Range { min: 0.0, max: 10.0, step: 0.1, unit: "%" }, N(3.0), P::TvSafe, "overscan margin").when("display.mode", S("tv")),
    d("display.fullscreen", Sec::Display, "Fullscreen shell mode", "For handheld and TV: hides window chrome.", Toggle, B(false), P::Display, "fullscreen shell kiosk"),
    d("theme.scheme", Sec::Theme, "Color scheme", "Neutral colors for backgrounds and text. Each has a dark and a light variant; accents still follow the game.", Choice(&[("midnight", "Midnight"), ("slate", "Slate"), ("amoled", "AMOLED"), ("nord", "Nord"), ("gruvbox", "Gruvbox"), ("solarized", "Solarized"), ("dracula", "Dracula"), ("rose", "Rosé"), ("terminal", "Terminal"), ("contrast", "High contrast")]), S("midnight"), P::Theme, "color colour scheme palette style nord gruvbox solarized dracula rose terminal amoled black contrast accessibility").group("Appearance"),
    d("theme.accent", Sec::Theme, "Accent color", "Follow the selected game's colors, or keep one accent everywhere. Artwork, glow and particles still use the game's colors.", Choice(&[("art", "Match game"), ("blue", "Blue"), ("teal", "Teal"), ("green", "Green"), ("amber", "Amber"), ("red", "Red"), ("pink", "Pink"), ("violet", "Violet")]), S("art"), P::Theme, "color colour accent highlight pin fixed blue teal green amber red pink violet purple").group("Appearance"),
    d("theme.focus_ring", Sec::Theme, "Focus ring", "Color of the outline around the focused control with keyboard or controller. Match theme keeps each control's own color.", Choice(&[("match", "Match theme"), ("contrast", "High contrast"), ("bright", "Yellow"), ("cool", "Cyan")]), S("match"), P::Theme, "focus outline highlight keyboard controller accessibility cursor selection ring").group("Appearance"),
    d("theme.mode", Sec::Theme, "Theme", "Light inverts the art palette's lightness.", Choice(&[("dark", "Dark"), ("light", "Light")]), S("dark"), P::Theme, "dark light appearance color").group("Appearance"),
    d("theme.typeface", Sec::Theme, "Typeface", "The font for menus, titles and text: your system's interface font, monospace everywhere, or a serif face.", Choice(&[("system", "System"), ("mono", "Mono"), ("serif", "Serif")]), S("system"), P::Display, "font typeface family text serif mono monospace system look").group("Appearance"),
    d("theme.ui_size", Sec::Theme, "Interface size", "Scales text and controls on top of the display mode.", Choice(&[("small", "Small"), ("normal", "Normal"), ("large", "Large"), ("xlarge", "Extra large")]), S("normal"), P::Display, "text font size zoom scale bigger smaller accessibility").group("Appearance"),
    d("theme.density_mode", Sec::Theme, "Spacing", "", Choice(&[("comfortable", "Comfortable"), ("compact", "Compact")]), S("comfortable"), P::Display, "compact comfortable padding").group("Appearance"),
    d("theme.cover_shape", Sec::Theme, "Cover shape", "Proportions of game covers in the library, on Home and on shelves. Tall is the default; poster is 2:3, wide is 16:9 like a screenshot.", Choice(&[("tall", "Tall"), ("poster", "Poster"), ("square", "Square"), ("wide", "Wide")]), S("tall"), P::CardScale, "cover card shape aspect ratio poster square wide grid box art proportions").group("Artwork"),
    d("theme.badge_style", Sec::Theme, "Store badges", "How a game's stores are marked on its cover: a two-letter code, one letter, a plain dot per store, or nothing.", Choice(&[("code", "Code"), ("initial", "Initial"), ("dot", "Dot"), ("hidden", "Hidden")]), S("code"), P::CardScale, "store badge label provider steam epic gog cover card chip").group("Artwork"),
    d("theme.hint_style", Sec::Theme, "Hint bar", "The key hints at the bottom of each page: boxed keys with labels, plain text, keys without labels, or hidden to give the page the space. Hide them only if you know the controls.", Choice(&[("chips", "Chips"), ("plain", "Plain"), ("keys", "Keys only"), ("hidden", "Hidden")]), S("chips"), P::Theme, "hint bar footer keys controls buttons help labels bottom").group("Appearance"),
    d("theme.toast_position", Sec::Theme, "Notification position", "Where short messages such as \"Syncing library\" appear.", Choice(&[("bottom", "Bottom"), ("top", "Top")]), S("bottom"), P::Theme, "toast notification message popup position top bottom").group("Appearance"),
    d("theme.toast_time", Sec::Theme, "Notification time", "How long short messages stay on screen.", Choice(&[("short", "Short"), ("normal", "Normal"), ("long", "Long")]), S("normal"), P::Theme, "toast notification message popup duration time seconds linger").group("Appearance"),
    d("theme.tab_style", Sec::Theme, "Tab style", "How the current page is marked in the top bar: an accent underline, a tinted fill, or just brighter text.", Choice(&[("underline", "Underline"), ("fill", "Fill"), ("plain", "Plain")]), S("underline"), P::Theme, "tab top bar navigation current page underline pill indicator").group("Appearance"),
    d("theme.wordmark", Sec::Theme, "Show gl_ wordmark", "The small logo at the left of the top bar.", Toggle, B(true), P::Theme, "logo brand title top bar name").group("Appearance"),
    d("settings.nav_width", Sec::Display, "Settings: section list width", "How wide the list of settings sections at the left is.", Choice(&[("narrow", "Narrow"), ("standard", "Standard"), ("wide", "Wide")]), S("standard"), P::None, "settings section list nav width narrow wide sidebar"),
    d("settings.content_width", Sec::Display, "Settings: content width", "Full uses the whole pane. Comfortable stops the rows from stretching on very wide windows, which is easier to read.", Choice(&[("full", "Full"), ("comfortable", "Comfortable")]), S("full"), P::None, "settings content width comfortable full wide rows readable"),
    d("settings.preview", Sec::Display, "Settings: live preview", "The preview pane beside the settings on wide windows. It shows what the setting you point at looks like.", Toggle, B(true), P::None, "settings live preview pane right side show hide"),
    d("theme.corners", Sec::Theme, "Corners", "Rounding of buttons, list rows, chips, tags and text fields. Covers, artwork and the segmented controls stay square.", Choice(&[("sharp", "Sharp"), ("soft", "Soft"), ("round", "Round")]), S("sharp"), P::Theme, "corners rounded round soft sharp radius buttons fields style shape").group("Appearance"),
    d("theme.avatar_shape", Sec::Theme, "Avatar shape", "The shape of profile avatars in the top bar, the profile menu and the profile page.", Choice(&[("square", "Square"), ("rounded", "Rounded"), ("circle", "Circle")]), S("square"), P::Theme, "avatar profile picture shape round circle square rounded corners").group("Appearance"),
    d("theme.search_button", Sec::Theme, "Search button", "What the button in the middle of the top bar says. Ctrl K opens the command palette either way.", Choice(&[("full", "Search and shortcut"), ("label", "Search"), ("shortcut", "Shortcut")]), S("full"), P::Theme, "search button top bar command palette shortcut ctrl k label").group("Appearance"),
    d("theme.scrollbar", Sec::Theme, "Scrollbars", "Fade hides the bar when you are not scrolling. Always keeps it visible; wide makes it thicker, which is easier to see and grab from a distance.", Choice(&[("fade", "Fade"), ("always", "Always visible"), ("wide", "Wide")]), S("fade"), P::Theme, "scrollbar scroll bar thumb visible always wide thick fade accessibility").group("Appearance"),
    d("theme.backdrop", Sec::Theme, "Dialog backdrop", "How strongly the page is dimmed behind dialogs and the command palette. Strong makes the dialog stand out; light keeps the page visible.", Choice(&[("light", "Light"), ("normal", "Normal"), ("strong", "Strong")]), S("normal"), P::Theme, "dialog backdrop dim overlay scrim modal palette darken").group("Appearance"),
    d("theme.card_highlight", Sec::Theme, "Selected card", "How the selected cover is marked in the grid and on Home. The glow follows the Glow setting; with it off, the outline is used.", Choice(&[("outline_glow", "Outline and glow"), ("outline", "Outline"), ("glow", "Glow")]), S("outline_glow"), P::Theme, "selected card cover outline glow highlight border grid home").group("Appearance"),
    d("theme.selection", Sec::Theme, "Selection highlight", "How the selected row is marked in lists, menus and the command palette: a tinted fill with an accent rail, the fill alone, or just the rail.", Choice(&[("fill_rail", "Fill and rail"), ("fill", "Fill"), ("rail", "Rail")]), S("fill_rail"), P::Theme, "selected row highlight list menu palette rail bar fill selection").group("Appearance"),
    d("theme.border_strength", Sec::Theme, "Border strength", "How visible outlines and dividers are. Strong helps separate controls on low-contrast displays.", Choice(&[("subtle", "Subtle"), ("normal", "Normal"), ("strong", "Strong")]), S("normal"), P::Theme, "border outline divider line separator contrast accessibility").group("Appearance"),
    d("theme.glow", Sec::Theme, "Glow", "Used sparingly on the primary action.", Toggle, B(true), P::Theme, "shadow bloom").group("Appearance"),
    d("theme.art_tint", Sec::Theme, "Tint artwork", "Colors artwork with the game's palette. Off shows artwork in its original colors; the game's colors still drive the glow, particles and accents.", Toggle, B(true), P::ArtScale, "color colour original natural tint palette").group("Artwork"),
    d("theme.banded", Sec::Theme, "Palette quantization", "Reduces art to the palette's five levels. Off blends art smoothly across the palette for a full tone range, with no banding or dithering.", Toggle, B(true), P::ArtScale, "color colour space compression banding palette levels full smooth gradient").when("theme.art_tint", B(true)).group("Artwork"),
    d("theme.dither", Sec::Theme, "Dithering", "Ordered dither pattern on art. Off renders flat, banded levels.", Toggle, B(true), P::ArtScale, "dither pattern flat bands smooth").when("theme.banded", B(true)).when("theme.art_tint", B(true)).group("Artwork"),
    d("theme.art_tones", Sec::Theme, "Artwork tones", "How many shades the palette quantization uses. Three or two tones give a bolder, more graphic look; all five is the default.", Choice(&[("five", "Five"), ("three", "Three"), ("two", "Two")]), S("five"), P::ArtScale, "tones levels shades posterize colors palette two three five graphic contrast").when("theme.banded", B(true)).when("theme.art_tint", B(true)).group("Artwork"),
    d("theme.dither_pattern", Sec::Theme, "Dither pattern", "How levels are mixed. Fine 4x4 is the default; coarse is blocky, fine 8x8 is smoother, dots look like a print, lines like a scanline display.", Choice(&[("bayer2", "Coarse"), ("bayer4", "Fine 4x4"), ("bayer8", "Fine 8x8"), ("dots", "Dots"), ("lines", "Lines"), ("grain", "Grain")]), S("bayer4"), P::ArtScale, "dither pattern halftone bayer lines scanline grain noise dots coarse").when("theme.dither", B(true)).when("theme.banded", B(true)).when("theme.art_tint", B(true)).group("Artwork"),
    d("theme.art_dim", Sec::Theme, "Header art brightness", "Fades the large header artwork toward the page color so text stands out more. Particles stay bright.", Choice(&[("full", "Full"), ("soft", "Soft"), ("dim", "Dim"), ("faint", "Faint")]), S("full"), P::ArtScale, "hero banner brightness dim fade opacity darker readability contrast artwork").group("Artwork"),
    d("theme.art_scale", Sec::Theme, "Header pixel scale", "Size of each dither cell in the large header art. Default 2.", Range { min: 1.0, max: 5.0, step: 1.0, unit: "x" }, N(2.0), P::ArtScale, "dither pixel size art scale header hero banner").when("theme.dither", B(true)).group("Artwork"),
    d("theme.card_scale", Sec::Theme, "Card pixel scale", "Size of each dither cell on game cards and covers. Default 1.", Range { min: 1.0, max: 5.0, step: 1.0, unit: "x" }, N(1.0), P::CardScale, "dither pixel size art scale card cover grid").when("theme.dither", B(true)).group("Artwork"),
    d("theme.particles", Sec::Theme, "Particles", "Drifting specks over the hero. Burst on Play.", Toggle, B(true), P::Particles, "sparkle dots effects").group("Motion and effects"),
    d("theme.particle_shape", Sec::Theme, "Particle style", "Specks drift up, embers rise and flicker, snow and rain fall, sparkles twinkle in place.", Choice(&[("specks", "Specks"), ("embers", "Embers"), ("snow", "Snow"), ("rain", "Rain"), ("sparkles", "Sparkles")]), S("specks"), P::Particles, "particles shape style snow rain embers sparkles stars dots effects").when("theme.particles", B(true)).group("Motion and effects"),
    d("theme.density", Sec::Theme, "Particle density", "Cells per particle. Lower is denser.", Range { min: 200.0, max: 1400.0, step: 20.0, unit: "" }, N(520.0), P::Density, "particles count amount").group("Motion and effects"),
    d("theme.parallax", Sec::Theme, "Mouse parallax", "Hero ridges shift with the cursor.", Toggle, B(true), P::Motion, "mouse hero depth").group("Motion and effects"),
    d("theme.ambient", Sec::Theme, "Ambient drift", "Hero art slowly pans on its own. Pauses when the window is unfocused.", Toggle, B(true), P::Motion, "hero idle pan parallax animation").group("Motion and effects"),
    d("theme.motion_style", Sec::Theme, "Motion style", "How fast page transitions, the artwork dissolve and the tint change run. Reduced motion turns them off.", Choice(&[("snappy", "Snappy"), ("smooth", "Smooth"), ("relaxed", "Relaxed")]), S("smooth"), P::Motion, "animation speed transition fast slow duration dissolve").when("theme.reduced_motion", B(false)).group("Motion and effects"),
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
