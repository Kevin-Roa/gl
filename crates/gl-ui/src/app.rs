//! The application root: state, navigation, transitions, key handling, top bar and the
//! persistent art layer. Pages live in `pages/` as `impl AppRoot` blocks.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    rc::Rc,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use gl_art::Mask;
use gl_core::{GameId, Profile, ProfileId};
use gl_input::{commands::UsageStats, focus::NodeId};
use gl_platform::{PowerSource, PowerState, SystemPower};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyBinding, KeyDownEvent, MouseMoveEvent, ParentElement, Render, SharedString, Styled,
    Window, actions, div, px,
};
use gpui_base::slider::SliderState;
use serde_json::Value;

use crate::{
    art::{ArtStyle, HeroArt, ImageCache, hero_canvas},
    artstore::ArtStore,
    backend::{ArtKind, Backend, GameDetail, GameFilter, GameRow, SortKey, now_unix},
    components::{BtnKind, InputOutcome, InputState, button},
    focus::{FocusFrame, SharedFrame},
    pad::PadState,
    palette::{PaletteIndex, PaletteState},
    schema::Section,
    style::{FONT_MONO, FONT_UI, Prefs, Theme, ease, lerp_hue, rgb_hsla},
};

actions!(
    gl,
    [OpenPalette, GoHome, GoLibrary, GoProfile, GoSettings, GoBack, FocusSearch, ToggleStats, ClosePalette, ToggleFullscreen]
);

pub const CONTEXT: &str = "GlApp";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-k", OpenPalette, Some(CONTEXT)),
        KeyBinding::new("cmd-k", OpenPalette, Some(CONTEXT)),
        KeyBinding::new("ctrl-1", GoHome, Some(CONTEXT)),
        KeyBinding::new("ctrl-2", GoLibrary, Some(CONTEXT)),
        KeyBinding::new("ctrl-3", GoProfile, Some(CONTEXT)),
        KeyBinding::new("ctrl-4", GoSettings, Some(CONTEXT)),
        KeyBinding::new("ctrl-,", GoSettings, Some(CONTEXT)),
        KeyBinding::new("alt-left", GoBack, Some(CONTEXT)),
        KeyBinding::new("ctrl-f", FocusSearch, Some(CONTEXT)),
        KeyBinding::new("f3", ToggleStats, Some(CONTEXT)),
        KeyBinding::new("f11", ToggleFullscreen, Some(CONTEXT)),
    ]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Profiles,
    Home,
    Library,
    Game(GameId),
    Profile,
    Settings,
}

impl Route {
    fn same_page(&self, other: &Route) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// Input-agnostic navigation commands. The keyboard maps onto these today; gl-input
/// (gamepad) will call [`AppRoot::dispatch_nav`] with the same values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
    Accept,
    Back,
    Menu,
    PagePrev,
    PageNext,
    /// Secondary action (e.g. Play on a focused game).
    Alt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    Grid,
    List,
    Detail,
    /// Games grouped by collection as horizontal shelves.
    Shelf,
}

impl ViewMode {
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "list" => Self::List,
            "detail" => Self::Detail,
            "shelf" => Self::Shelf,
            _ => Self::Grid,
        }
    }
    pub fn index(self) -> usize {
        self as usize
    }
}

pub struct LibState {
    pub view: ViewMode,
    pub filter: GameFilter,
    pub query: InputState,
    pub rows: Vec<GameRow>,
    pub sel: usize,
    pub cols: usize,
    pub grid_scroll: gpui::UniformListScrollHandle,
    pub list_scroll: gpui::UniformListScrollHandle,
    pub detail_scroll: gpui::ScrollHandle,
    pub detail_cache: Option<GameDetail>,
    /// The profile has no games at all (not just none matching the filters).
    pub empty: bool,
}

/// State of the "add account" form in Settings > Stores.
#[derive(Clone)]
pub struct LinkForm {
    pub method: crate::backend::LinkMethod,
    pub busy: bool,
    pub error: Option<String>,
}

pub struct SettingsState {
    pub section: Section,
    pub search: InputState,
    pub sliders: HashMap<&'static str, Entity<SliderState>>,
    pub hover_key: Option<&'static str>,
    pub new_folder: InputState,
    pub new_profile: InputState,
    /// Open "add account" form (one at a time) and its two shared inputs.
    pub link: Option<LinkForm>,
    pub link_a: InputState,
    pub link_b: InputState,
    pub emu: crate::pages::emulators::EmuUi,
    pub update: crate::update_ui::UpdateUi,
    pub cache: crate::cache_ui::CacheUi,
    pub scroll: gpui::ScrollHandle,
}

pub struct PickerState {
    pub sel: usize,
    pub pin: InputState,
    pub pin_for: Option<ProfileId>,
    pub error: Option<String>,
}

/// Everything fetched off-thread when a profile unlocks.
pub struct UnlockData {
    pub profile: Option<Profile>,
    pub settings: BTreeMap<String, Value>,
    pub recent: Vec<GameRow>,
    pub rows: Vec<GameRow>,
    pub filter: GameFilter,
}

enum WriteMsg {
    Set(String, Value),
    Flush(mpsc::Sender<()>),
}

/// Ordered, coalescing settings writer so slider drags never block the UI thread.
fn spawn_writer(backend: Arc<dyn Backend>) -> mpsc::Sender<WriteMsg> {
    let (tx, rx) = mpsc::channel::<WriteMsg>();
    let _ = std::thread::Builder::new().name("gl-settings-writer".into()).spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut batch: BTreeMap<String, Value> = BTreeMap::new();
            let mut acks = Vec::new();
            let take = |m: WriteMsg, batch: &mut BTreeMap<String, Value>, acks: &mut Vec<mpsc::Sender<()>>| match m {
                WriteMsg::Set(k, v) => {
                    batch.insert(k, v);
                }
                WriteMsg::Flush(a) => acks.push(a),
            };
            take(first, &mut batch, &mut acks);
            while let Ok(m) = rx.try_recv() {
                take(m, &mut batch, &mut acks);
            }
            for (k, v) in batch {
                if let Err(e) = backend.setting_set(&k, v) {
                    eprintln!("gl: saving setting {k} failed: {e}");
                }
            }
            for a in acks {
                let _ = a.send(());
            }
        }
    });
    tx
}

/// Library filter and view implied by stored settings (used when a profile unlocks).
pub fn filter_from_settings(settings: &BTreeMap<String, Value>, mut base: GameFilter) -> (GameFilter, ViewMode) {
    let p = Prefs::new(settings.clone());
    base.sort = SortKey::from_str(&p.string("library.sort"));
    base.include_hidden = p.bool("library.show_hidden");
    (base, ViewMode::from_str(&p.string("library.view")))
}

/// The game page's options dropdown. Its settings panels live in the app-level game modal.
#[derive(Default, Clone, Copy)]
pub struct GameOpts {
    pub menu: bool,
}

pub struct GameState {
    pub opts: GameOpts,
    pub args: InputState,
    pub scroll: gpui::ScrollHandle,
    pub notes: InputState,
    pub tag: InputState,
    pub collection: InputState,
    pub edit_title: InputState,
    pub edit_summary: InputState,
    pub edit_devs: InputState,
    pub edit_pubs: InputState,
    pub edit_genres: InputState,
    pub edit_year: InputState,
    /// Game ids whose details were already refreshed this session (avoid refetch loops).
    pub refreshed: std::collections::HashSet<GameId>,
    pub refreshing: bool,
}

impl GameState {
    pub fn new(mk: &mut dyn FnMut() -> InputState) -> Self {
        Self {
            opts: GameOpts::default(),
            args: mk(),
            scroll: gpui::ScrollHandle::new(),
            notes: mk(),
            tag: mk(),
            collection: mk(),
            edit_title: mk(),
            edit_summary: mk(),
            edit_devs: mk(),
            edit_pubs: mk(),
            edit_genres: mk(),
            edit_year: mk(),
            refreshed: Default::default(),
            refreshing: false,
        }
    }

    /// Every text field on the page.
    pub fn inputs(&self) -> [&InputState; 10] {
        [&self.args, &self.notes, &self.tag, &self.collection, &self.edit_title, &self.edit_summary, &self.edit_devs, &self.edit_pubs, &self.edit_genres, &self.edit_year]
    }
}

pub struct AppRoot {
    pub backend: Arc<dyn Backend>,
    pub focus: FocusHandle,
    pub route: Route,
    pub history: Vec<Route>,
    /// Pages left by going back, for the mouse's forward button. Cleared by any other navigation.
    pub forward: Vec<Route>,
    keep_forward: bool,
    pub route_started: Instant,
    pub transition_ms: f32,
    pub hero_from: f32,
    pub hero_h_now: f32,
    pub profile: Option<Profile>,
    pub profiles: Vec<Profile>,
    pub home_detail: Option<GameDetail>,

    // Selected game: its art and tint persist across pages.
    pub selected: Option<GameRow>,
    pub tint_hue: f32,
    pub tint_sat: f32,
    pub last_tick: Instant,

    pub hero: Rc<RefCell<HeroArt>>,
    /// Window-sized particles, painted behind all page content from the bottom edge.
    pub particle_layer: Rc<RefCell<crate::particles::ParticleLayer>>,
    pub preview_art: Rc<RefCell<HeroArt>>,
    pub covers: Rc<RefCell<ImageCache>>,
    pub prefs_gen: u64,

    pub recent: Vec<GameRow>,
    pub home_sel: usize,
    pub home_scroll: gpui::ScrollHandle,
    pub home_recent_scroll: gpui::ScrollHandle,
    pub home_ready_scroll: gpui::ScrollHandle,
    pub profile_scroll: gpui::ScrollHandle,
    focus_lost: Option<Instant>,
    pub profile_data: Option<std::rc::Rc<crate::pages::profile::ProfileData>>,
    pub detail: Option<GameDetail>,
    pub lib: LibState,
    pub settings: SettingsState,
    pub pedit: crate::pages::ProfileEdit,
    pub picker: PickerState,
    /// First-run / add-profile wizard; replaces the picker while set.
    pub onboard: Option<crate::pages::Onboard>,
    pub game: GameState,
    pub org: crate::pages::OrgState,
    pub palette: Option<PaletteState>,
    /// Per-game settings dialog (launch, tags, artwork, details); opens over any page.
    pub gm: Option<crate::pages::GameModal>,
    /// Open "are you sure?" dialog for a destructive action.
    pub confirm: Option<crate::pages::Confirm>,
    /// The dialog just closed: hand keyboard focus back to the root on the next tick.
    pub gm_refocus: bool,
    /// Profile dropdown in the top bar.
    pub menu: Option<crate::menu::MenuState>,
    pub pal_index: Option<((u64, bool, u64), PaletteIndex)>,
    pub pal_usage: UsageStats,
    /// Bumps whenever library data is reloaded (invalidates the palette's game index).
    pub lib_rev: u64,

    // Focus and controller.
    pub fx: SharedFrame,
    pub fx_restore: HashMap<u8, NodeId>,
    pub pad: PadState,
    pub rumble_enabled: bool,

    // Art and background state.
    pub art: Rc<RefCell<ArtStore>>,
    writer: mpsc::Sender<WriteMsg>,
    pub last_change: u64,
    pub last_art: u64,
    /// Legendary install is running; progress is polled while set.
    pub helper_busy: bool,
    pub last_grids: u64,
    pub last_poll: Instant,
    pub sync_status: Option<String>,
    pub syncing: bool,
    pub power: PowerState,
    pub last_power: Option<Instant>,
    pub unlocking: Option<ProfileId>,
    pub launching: Option<GameId>,
    pub stopping: bool,
    pub pending_page: Option<String>,
    pub fs_requested: Option<bool>,
    pub started: Instant,

    pub toast: Option<(String, Instant)>,
    pub session_started: Option<Instant>,
    /// Hint bar built by the page being rendered; shown pinned at the bottom of the window.
    pub pinned_hints: Option<AnyElement>,
    /// Focus-node key of the Play button that started the pending launch, if known.
    pub play_key: Option<String>,
    /// Where the launch burst starts, as 0..1 of the art layer, captured when Play was pressed.
    pub burst_uv: Option<(f32, f32)>,
    pub show_stats: bool,
    pub last_stats_print: Instant,
    pub window_active: bool,
}

/// Root-level key to navigation mapping (Enter and Space both activate).
pub fn nav_for_key(key: &str) -> Option<Nav> {
    Some(match key {
        "up" => Nav::Up,
        "down" => Nav::Down,
        "left" => Nav::Left,
        "right" => Nav::Right,
        "enter" | "space" => Nav::Accept,
        "escape" => Nav::Back,
        "pageup" => Nav::PagePrev,
        "pagedown" => Nav::PageNext,
        "p" => Nav::Alt,
        _ => return None,
    })
}

/// Height of the "Recently played" row pinned to the bottom of Home.
pub fn home_recent_height(scale: f32, cover_aspect: f32, recent_scale: f32, text_trim: f32) -> f32 {
    if recent_scale <= 0.0 {
        return 0.0;
    }
    // Covers shrink with the row; the heading and padding around them do not. `text_trim` is how much
    // shorter the cards are for showing less text under the cover (0 for title and details).
    148.0 * scale.min(1.2) * recent_scale * cover_aspect + scale * (104.0 - text_trim)
}

/// Height reserved for the pinned hint bar.
pub fn footer_height(scale: f32) -> f32 {
    (scale * 30.0).round()
}

/// Home: the selected-game section takes whatever the recent row and hint bar leave.
pub fn home_hero_height(content_h: f32, scale: f32, cover_aspect: f32, recent_scale: f32, text_trim: f32) -> f32 {
    (content_h - home_recent_height(scale, cover_aspect, recent_scale, text_trim)).max(220.0)
}

/// Library hero: the 150px header plus art that runs on behind the filter bar and list, fading out.
pub const LIBRARY_HERO_H: f32 = 290.0;

/// Height of the game page header; the hero art and the page layout both use it.
pub fn game_hero_height(scale: f32, header: f32) -> f32 {
    420.0 * scale.min(1.15) * header
}

/// Height of the library page's title and search header. The original is 150. A shorter header
/// never goes below what its title, count and search box need at the current UI `scale`, and a
/// taller one is simply scaled up.
pub fn library_header_height(scale: f32, header: f32) -> f32 {
    const BASE: f32 = 150.0;
    if header >= 1.0 { BASE * header } else { (BASE * header).max(scale * 84.0).min(BASE) }
}

/// Page layout inputs that decide how tall the shared hero art is on each page.
#[derive(Clone, Copy, Debug)]
pub struct HeroLayout {
    pub scale: f32,
    pub cover_aspect: f32,
    pub recent_scale: f32,
    pub game_header: f32,
    pub library_header: f32,
    /// How much shorter Home's recent cards are for showing less text under the cover (design px).
    pub home_text_trim: f32,
}

pub fn hero_target(route: &Route, content_h: f32, l: HeroLayout) -> (f32, Mask) {
    let scale = l.scale;
    match route {
        Route::Home => (home_hero_height(content_h, scale, l.cover_aspect, l.recent_scale, l.home_text_trim), Mask::Left),
        Route::Game(_) => (game_hero_height(scale, l.game_header), Mask::Page),
        // The hero runs on behind the filters and list, so it grows and shrinks with the header.
        Route::Library => (LIBRARY_HERO_H - 150.0 + library_header_height(scale, l.library_header), Mask::Dim),
        Route::Profile => (170.0, Mask::Dim),
        Route::Settings => (96.0, Mask::Dim),
        Route::Profiles => (content_h, Mask::Tv),
    }
}

impl AppRoot {
    pub fn new(backend: Arc<dyn Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stored = backend.settings_all();
        cx.set_global(Prefs::new(stored));
        let prefs_gen = cx.global::<Prefs>().generation;
        let focus = cx.focus_handle();
        let mk = |cx: &mut Context<Self>| InputState::new(cx.focus_handle());
        let fx: SharedFrame = Rc::new(RefCell::new(FocusFrame::default()));
        crate::focus::install(fx.clone());
        let writer = spawn_writer(backend.clone());
        let last_change = backend.change_counter();
        let hero = Rc::new(RefCell::new(HeroArt::new("gl", 190.0, 0.5)));
        let mut prev = HeroArt::new("preview", 190.0, 0.5);
        prev.fixed_time = None;
        let profiles = backend.list_profiles();
        let single = profiles.len() == 1;
        let mut this = AppRoot {
            pal_index: None,
            pal_usage: UsageStats::default(),
            lib_rev: 0,
            fx,
            fx_restore: HashMap::new(),
            pad: PadState::new(),
            rumble_enabled: true,
            art: Rc::new(RefCell::new(ArtStore::default())),
            writer,
            last_change,
            last_art: 0,
            helper_busy: false,
            last_grids: 0,
            last_poll: Instant::now(),
            sync_status: None,
            syncing: false,
            power: PowerState::default(),
            last_power: None,
            unlocking: None,
            launching: None,
            stopping: false,
            pending_page: None,
            fs_requested: None,
            started: Instant::now(),
            backend,
            focus,
            route: Route::Profiles,
            history: vec![],
            forward: vec![],
            keep_forward: false,
            route_started: Instant::now() - Duration::from_secs(5),
            transition_ms: 0.0,
            hero_from: 0.0,
            hero_h_now: 600.0,
            profile: None,
            profiles: profiles.clone(),
            home_detail: None,
            selected: None,
            tint_hue: 190.0,
            tint_sat: 0.5,
            last_tick: Instant::now(),
            hero,
            particle_layer: Rc::new(RefCell::new(crate::particles::ParticleLayer::new(0x9E37_79B9))),
            preview_art: Rc::new(RefCell::new(prev)),
            covers: Rc::new(RefCell::new(ImageCache::new(420))),
            prefs_gen,
            recent: vec![],
            home_sel: 0,
            home_scroll: gpui::ScrollHandle::new(),
            home_recent_scroll: gpui::ScrollHandle::new(),
            home_ready_scroll: gpui::ScrollHandle::new(),
            profile_scroll: gpui::ScrollHandle::new(),
            focus_lost: None,
            profile_data: None,
            detail: None,
            lib: LibState {
                view: ViewMode::Grid,
                filter: GameFilter::default(),
                query: mk(cx),
                rows: vec![],
                sel: 0,
                cols: 4,
                grid_scroll: gpui::UniformListScrollHandle::new(),
                list_scroll: gpui::UniformListScrollHandle::new(),
                detail_scroll: gpui::ScrollHandle::new(),
                detail_cache: None,
                empty: false,
            },
            pedit: crate::pages::ProfileEdit::new(cx),
            settings: SettingsState {
                section: Section::General,
                search: mk(cx),
                sliders: HashMap::new(),
                hover_key: None,
                new_folder: mk(cx),
                new_profile: mk(cx),
                link: None,
                link_a: mk(cx),
                link_b: mk(cx),
                emu: crate::pages::emulators::EmuUi::new(&mut || mk(cx)),
                update: Default::default(),
                cache: Default::default(),
                scroll: gpui::ScrollHandle::new(),
            },
            picker: PickerState { sel: 0, pin: { let mut i = mk(cx); i.set_masked(true); i.set_digits(crate::onboarding::PIN_UNLOCK_MAX); i }, pin_for: None, error: None },
            onboard: None,
            game: GameState::new(&mut || mk(cx)),
            org: crate::pages::OrgState::new(&mut || mk(cx)),
            palette: None,
            gm: None,
            confirm: None,
            gm_refocus: false,
            menu: None,
            toast: None,
            session_started: None,
            pinned_hints: None,
            play_key: None,
            burst_uv: None,
            show_stats: cfg!(debug_assertions),
            last_stats_print: Instant::now(),
            window_active: true,
        };
        if single {
            this.begin_unlock(&profiles[0].id.clone(), None, window, cx);
        } else if profiles.is_empty() {
            this.start_onboarding(true, window, cx);
        }
        this.start_ticker(window, cx);
        this.start_pad_task(window, cx);
        window.focus(&this.focus, cx);
        this
    }

    // ----- state helpers ---------------------------------------------------------------

    pub fn theme(&self, cx: &App) -> Theme {
        let p = cx.global::<Prefs>();
        Theme::new(&p.d, self.tint_hue, self.tint_sat)
    }

    pub fn prefs<'a>(&self, cx: &'a App) -> &'a Prefs {
        cx.global::<Prefs>()
    }

    /// Persist a value that does not change appearance (a list order, say) without dropping the
    /// cover caches the way [`set_pref`](Self::set_pref) does.
    pub fn set_pref_quiet(&mut self, key: &str, v: Value, cx: &mut Context<Self>) {
        cx.global_mut::<Prefs>().set_raw(key, v.clone());
        let _ = self.writer.send(WriteMsg::Set(key.to_string(), v));
        cx.notify();
    }

    /// Apply a setting immediately and persist it off the UI thread.
    pub fn set_pref(&mut self, key: &str, v: Value, cx: &mut Context<Self>) {
        cx.global_mut::<Prefs>().set(key, v.clone());
        let _ = self.writer.send(WriteMsg::Set(key.to_string(), v));
        if key.starts_with("cache.") {
            self.auto_prune_cache(cx);
        }
        cx.notify();
    }

    /// Enforce the cache limits from preferences on the background executor.
    pub fn auto_prune_cache(&mut self, cx: &mut Context<Self>) {
        let policy = crate::cache_ui::policy_from(cx.global::<Prefs>());
        self.run_bg_nowin(
            cx,
            move |b| b.cache_prune(policy),
            |this, freed, cx| {
                if freed > 0 {
                    this.settings.cache.fresh = false;
                    cx.notify();
                }
            },
        );
    }

    /// Measure the caches off-thread for the Cache pane.
    pub fn measure_cache(&mut self, cx: &mut Context<Self>) {
        if self.settings.cache.measuring {
            return;
        }
        self.settings.cache.measuring = true;
        self.settings.cache.fresh = true;
        self.run_bg_nowin(
            cx,
            |b| b.cache_usage(),
            |this, usage, cx| {
                this.settings.cache.measuring = false;
                this.settings.cache.usage = Some(usage);
                cx.notify();
            },
        );
    }

    /// Clear one cache (the caller already confirmed), then refresh the numbers.
    pub fn clear_cache(&mut self, kind: crate::backend::CacheKind, cx: &mut Context<Self>) {
        if self.settings.cache.working {
            return;
        }
        self.settings.cache.working = true;
        self.settings.cache.confirm = None;
        cx.notify();
        self.run_bg_nowin(
            cx,
            move |b| b.cache_clear(kind),
            move |this, res, cx| {
                this.settings.cache.working = false;
                match res {
                    Ok(freed) => {
                        if matches!(kind, crate::backend::CacheKind::Grids | crate::backend::CacheKind::All) {
                            this.covers.borrow().grids.clear_memory();
                        }
                        if matches!(kind, crate::backend::CacheKind::Art | crate::backend::CacheKind::All) {
                            this.art.borrow_mut().invalidate();
                        }
                        this.toast(format!("Cleared {} ({} freed)", kind.label(), crate::cache_ui::format_bytes(freed)), cx);
                    }
                    Err(e) => this.toast(format!("Could not clear {}: {e}", kind.label()), cx),
                }
                this.settings.cache.fresh = false;
                cx.notify();
            },
        );
    }

    /// Persist a value that does not affect appearance (usage history, bindings).
    pub fn persist_setting(&mut self, key: &str, v: Value, cx: &mut Context<Self>) {
        cx.global_mut::<Prefs>().set_raw(key, v.clone());
        let _ = self.writer.send(WriteMsg::Set(key.to_string(), v));
    }

    /// Wait (briefly) for queued settings writes, e.g. before the profile changes.
    pub fn flush_writes(&self) {
        let (tx, rx) = mpsc::channel();
        if self.writer.send(WriteMsg::Flush(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
    }

    /// Run slow backend work on the background executor, then finish on the UI thread.
    pub fn run_bg<T: Send + 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(Arc<dyn Backend>) -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let backend = self.backend.clone();
        cx.spawn_in(window, async move |this, cx| {
            let out = cx.background_executor().spawn(async move { work(backend) }).await;
            let _ = this.update_in(cx, |this, window, cx| done(this, out, window, cx));
        })
        .detach();
    }

    /// Like [`run_bg`](Self::run_bg) for callers without a window.
    pub fn run_bg_nowin<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(Arc<dyn Backend>) -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let backend = self.backend.clone();
        cx.spawn(async move |this, cx| {
            let out = cx.background_executor().spawn(async move { work(backend) }).await;
            let _ = this.update(cx, |this, cx| done(this, out, cx));
        })
        .detach();
    }

    /// Something slow is running in the background (drives the dithered progress bars).
    pub fn busy(&self) -> bool {
        self.unlocking.is_some() || self.launching.is_some() || self.stopping || self.syncing || self.sync_status.is_some()
    }

    pub fn toggle_pref(&mut self, key: &str, cx: &mut Context<Self>) {
        let cur = cx.global::<Prefs>().bool(key);
        self.set_pref(key, Value::Bool(!cur), cx);
    }

    pub fn toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast = Some((msg.into(), Instant::now()));
        cx.notify();
    }

    fn default_row(&self) -> Option<GameRow> {
        self.recent.first().cloned()
    }

    /// Select a game: its art and tint now persist across pages.
    pub fn select_game(&mut self, row: &GameRow) {
        if self.selected.as_ref().map(|r| &r.id) != Some(&row.id) {
            self.selected = Some(row.clone());
        }
    }

    /// Unlock a profile without blocking the UI: the PIN check, settings and first library
    /// page are fetched on the background executor.
    pub fn begin_unlock(&mut self, id: &ProfileId, pin: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.unlocking.is_some() {
            return;
        }
        self.flush_writes();
        self.unlocking = Some(id.clone());
        self.picker.error = None;
        let id2 = id.clone();
        let base = self.lib.filter.clone();
        self.run_bg(
            window,
            cx,
            move |b| -> Result<UnlockData, String> {
                b.unlock_profile(&id2, pin.as_deref()).map_err(|e| e.to_string())?;
                let settings = b.settings_all();
                let (filter, _) = filter_from_settings(&settings, base);
                Ok(UnlockData { profile: b.active_profile(), recent: visible_recent(b.as_ref(), 10), rows: visible_games(b.as_ref(), &filter), filter, settings })
            },
            |this, res, window, cx| this.finish_unlock(res, window, cx),
        );
        cx.notify();
    }

    fn finish_unlock(&mut self, res: Result<UnlockData, String>, window: &mut Window, cx: &mut Context<Self>) {
        self.unlocking = None;
        match res {
            Ok(d) => {
                self.profile = d.profile;
                self.settings.cache = Default::default();
                let auto = cx.global::<Prefs>().power_auto();
                cx.set_global(Prefs::new(d.settings.clone()));
                cx.global_mut::<Prefs>().set_power_auto(auto);
                self.auto_prune_cache(cx);
                self.pal_usage = d.settings.get(crate::palette::USAGE_KEY).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
                self.pal_index = None;
                self.pad.bindings = d.settings.get(crate::pad::BINDINGS_KEY).map(crate::pad::bindings_from_json).unwrap_or_default();
                self.picker.pin.clear();
                self.picker.pin_for = None;
                self.picker.error = None;
                let onboarding = self.onboard.take();
                self.recent = d.recent;
                self.selected = None;
                self.home_detail = None;
                self.home_sel = 0;
                if self.selected.is_none() {
                    self.selected = self.default_row();
                }
                let (_, view) = filter_from_settings(&d.settings, GameFilter::default());
                self.lib.view = view;
                self.lib.filter = d.filter;
                self.lib.rows = d.rows;
                // The sidebar's games, counts and filters belong to the previous profile.
                self.org_reset();
                self.org_reload();
                self.lib.sel = self.lib.sel.min(self.lib.rows.len().saturating_sub(1));
                self.update_lib_empty();
                self.lib_rev += 1;
                let start = self.prefs(cx).string("general.start_page");
                let target = if start == "library" { Route::Library } else { Route::Home };
                self.history.clear();
                self.fx_restore.clear();
                self.go(target, cx);
                window.focus(&self.focus, cx);
                if let Some(page) = self.pending_page.take() {
                    self.apply_debug_page(&page, window, cx);
                }
                if let Some(ob) = onboarding {
                    self.ob_complete(ob, cx);
                } else if self.prefs(cx).bool("stores.auto_sync") {
                    self.start_sync(cx);
                }
            }
            Err(e) if self.ob_unlock_failed(e.clone()) => {}
            Err(e) => {
                self.picker.error = Some(e);
                self.picker.pin.clear();
                if self.picker.pin_for.is_some() {
                    window.focus(&self.picker.pin.focus, cx);
                }
                self.fx.borrow_mut().focused = None;
            }
        }
        cx.notify();
    }

    pub fn lock(&mut self, cx: &mut Context<Self>) {
        self.flush_writes();
        self.backend.lock_profile();
        self.pal_index = None;
        self.gm = None;
        // Nothing from this profile may linger on screen for the next one.
        self.selected = None;
        self.recent.clear();
        self.home_detail = None;
        self.home_sel = 0;
        self.detail = None;
        self.lib.rows.clear();
        self.org_reset();
        self.lib.detail_cache = None;
        self.lib.sel = 0;
        self.lib.empty = false;
        self.lib_rev += 1;
        self.fx.borrow_mut().focused = None;
        self.profile = None;
        self.history.clear();
        self.picker.pin_for = None;
        self.picker.pin.clear();
        self.picker.error = None;
        self.go(Route::Profiles, cx);
    }

    pub fn refresh_all(&mut self, _cx: &mut Context<Self>) {
        self.recent = self.recent_rows(10);
        if self.selected.is_none()
            && let Some(r) = self.default_row() {
                self.selected = Some(r);
            }
        self.refresh_library();
    }

    /// Recompute whether the profile has no games at all (hidden ones count as games).
    fn update_lib_empty(&mut self) {
        self.lib.empty = self.lib.rows.is_empty()
            && self.games(&GameFilter { include_hidden: true, ..Default::default() }).is_empty();
    }

    /// Games the current profile shows: the backend's rows without those that only come from
    /// stores the profile has not connected. Every list of games (library, sidebar counts,
    /// search, recents, profile stats) goes through this so they always agree.
    pub fn games(&self, filter: &GameFilter) -> Vec<GameRow> {
        visible_games(self.backend.as_ref(), filter)
    }

    pub fn recent_rows(&self, limit: usize) -> Vec<GameRow> {
        visible_recent(self.backend.as_ref(), limit)
    }

    pub fn refresh_library(&mut self) {
        self.lib_rev += 1;
        let rows = self.games(&self.lib.filter.clone());
        self.lib.rows = self.org_apply(rows);
        self.update_lib_empty();
        if self.lib.sel >= self.lib.rows.len() {
            self.lib.sel = self.lib.rows.len().saturating_sub(1);
        }
    }

    // ----- navigation ----------------------------------------------------------------------

    pub fn go(&mut self, route: Route, cx: &mut Context<Self>) {
        if route == self.route {
            return;
        }
        self.menu = None;
        self.gm = None;
        crate::decrypt::new_page();
        let (motion, speed) = {
            let d = &cx.global::<Prefs>().d;
            (d.motion, d.motion_speed)
        };
        {
            let mut f = self.fx.borrow_mut();
            if let Some(cur) = f.focused.take() {
                self.fx_restore.insert(crate::focus::page_id(&self.route), cur);
            }
        }
        self.hero_from = self.hero_h_now;
        self.route_started = Instant::now();
        self.transition_ms = if motion { 220.0 * speed } else { 0.0 };
        if !self.keep_forward {
            self.forward.clear();
        }
        if !matches!(route, Route::Profiles) && !matches!(self.route, Route::Profiles) {
            if self.history.last() != Some(&self.route) {
                self.history.push(self.route.clone());
            }
            if self.history.len() > 40 {
                self.history.remove(0);
            }
        }
        match &route {
            Route::Home => {
                self.recent = self.recent_rows(10);
                self.update_lib_empty();
                if self.home_sel > self.recent.len() {
                    self.home_sel = 0;
                }
            }
            Route::Library => self.refresh_library(),
            Route::Profile => self.profile_data = None,
            Route::Game(id) => {
                self.detail = self.backend.game_detail(id);
                self.load_game_fields();
                self.maybe_auto_refresh(id, cx);
                if let Some(row) = self.games(&GameFilter { include_hidden: true, ..Default::default() }).into_iter().find(|r| &r.id == id) {
                    self.select_game(&row);
                }
            }
            _ => {}
        }
        self.route = route;
        cx.notify();
    }

    pub fn back(&mut self, cx: &mut Context<Self>) {
        if self.gm.is_some() {
            self.gm_back(cx);
            return;
        }
        if let Some(prev) = self.history.pop() {
            // Avoid re-pushing the page we are leaving.
            let cur = self.route.clone();
            self.keep_forward = true;
            self.go(prev, cx);
            self.keep_forward = false;
            if self.history.last() == Some(&cur) {
                self.history.pop();
            }
            self.forward.push(cur);
        }
    }

    /// Mouse forward button: undo a [`back`](Self::back).
    pub fn forward(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.forward.pop() {
            self.keep_forward = true;
            self.go(next, cx);
            self.keep_forward = false;
        }
    }

    /// True while a modal owns input, so the mouse's back/forward buttons leave the page alone.
    fn modal_open(&self) -> bool {
        self.gm.is_some() || self.palette.is_some() || self.confirm.is_some() || self.org.coll_edit.is_some() || self.org.editor.is_some() || self.onboard.is_some()
    }

    pub fn open_game(&mut self, id: &GameId, cx: &mut Context<Self>) {
        self.go(Route::Game(id.clone()), cx);
        // Re-entering the same game page from itself refreshes the detail.
        self.detail = self.backend.game_detail(id);
    }

    /// Open the store client's install prompt for an owned game that is not installed.
    pub fn install(&mut self, id: &GameId, window: &mut Window, cx: &mut Context<Self>) {
        let gid = id.clone();
        self.run_bg(
            window,
            cx,
            move |b| b.install_game(&gid, None).map_err(|e| e.to_string()),
            |this, res, _, cx| match res {
                Ok(m) => this.toast(m, cx),
                Err(e) => this.toast(format!("Cannot install: {e}"), cx),
            },
        );
    }

    /// Play, with the burst anchored to the Play button registered under `key`.
    pub fn play_at(&mut self, id: &GameId, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.play_key = Some(key.to_string());
        self.play(id, window, cx);
    }

    /// The Play control that normally launches `id` on the current page.
    fn default_play_key(&self, id: &GameId) -> String {
        match &self.route {
            Route::Game(_) => "g-play".into(),
            Route::Home => "home-play".into(),
            Route::Library if self.lib.view == ViewMode::Detail => "dp-play".into(),
            _ => format!("card-play:{id}"),
        }
    }

    /// Where the burst should start for the button under `key`, as 0..1 of the art layer.
    fn burst_origin(&self, key: &str, window: &Window, cx: &App) -> Option<(f32, f32)> {
        let rect = self.fx.borrow().bounds_of(key)?;
        let t = self.theme(cx);
        let top = if matches!(self.route, Route::Profiles) { 0.0 } else { f32::from(t.target(44.0)) };
        let vw = f32::from(window.viewport_size().width);
        Some(crate::focus::burst_uv(rect, top, vw, self.hero_h_now))
    }

    pub fn play(&mut self, id: &GameId, window: &mut Window, cx: &mut Context<Self>) {
        self.play_with(id, None, window, cx);
    }

    /// Launch one specific owned copy of the game.
    pub fn play_source(&mut self, id: &GameId, source: gl_core::SourceId, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.play_key = Some(key.to_string());
        self.play_with(id, Some(source), window, cx);
    }

    fn play_with(&mut self, id: &GameId, source: Option<gl_core::SourceId>, window: &mut Window, cx: &mut Context<Self>) {
        if self.launching.is_some() {
            return;
        }
        // Launching an owned but uninstalled game offers to install it instead.
        if self.backend.game_detail(id).is_some_and(|d| !d.installed()) {
            self.install(id, window, cx);
            return;
        }
        let key = self.play_key.take().unwrap_or_else(|| self.default_play_key(id));
        self.burst_uv = self.burst_origin(&key, window, cx);
        self.launching = Some(id.clone());
        let gid = id.clone();
        let gid2 = id.clone();
        self.run_bg(
            window,
            cx,
            move |b| b.launch(&gid, source.as_ref()).map_err(|e| e.to_string()),
            move |this, res, window, cx| {
                this.launching = None;
                match res {
                    Ok(()) => {
                        this.session_started = Some(Instant::now());
                        let (ux, uy) = this.burst_uv.take().unwrap_or((0.16, 0.78));
                        this.particle_layer.borrow_mut().burst_at(ux, uy, 220);
                        let title = this
                            .detail
                            .as_ref()
                            .filter(|d| d.game.id == gid2)
                            .map(|d| d.game.title.clone())
                            .or_else(|| this.selected.as_ref().filter(|r| r.id == gid2).map(|r| r.title.clone()))
                            .unwrap_or_default();
                        this.toast(format!("Launched {title}"), cx);
                        match this.prefs(cx).string("general.on_play").as_str() {
                            "minimize" => window.minimize_window(),
                            "close" => cx.quit(),
                            _ => {}
                        }
                    }
                    Err(e) => this.toast(format!("Cannot launch: {e}"), cx),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    pub fn stop(&mut self, id: &GameId, cx: &mut Context<Self>) {
        if self.stopping {
            return;
        }
        self.stopping = true;
        let gid = id.clone();
        let gid2 = id.clone();
        self.run_bg_nowin(
            cx,
            move |b| {
                let _ = b.stop(&gid);
            },
            move |this, _, cx| {
                this.stopping = false;
                this.session_started = None;
                this.recent = this.recent_rows(10);
                if matches!(this.route, Route::Game(_)) {
                    this.detail = this.backend.game_detail(&gid2);
                }
                this.refresh_library();
                this.toast("Game stopped", cx);
            },
        );
        cx.notify();
    }

    /// Start a library sync in the background.
    pub fn start_sync(&mut self, cx: &mut Context<Self>) {
        if self.syncing {
            return;
        }
        self.syncing = true;
        self.run_bg_nowin(
            cx,
            |b| b.sync(),
            |this, _, cx| {
                this.syncing = false;
                this.poll_backend(cx);
                cx.notify();
            },
        );
        self.toast("Syncing library...", cx);
    }

    pub fn check_updates(&mut self, cx: &mut Context<Self>) {
        let offline = self.prefs(cx).bool("general.offline");
        if !self.settings.update.begin_check(offline) {
            if let Some(m) = self.settings.update.msg.clone() {
                self.toast(m, cx);
            }
            cx.notify();
            return;
        }
        cx.notify();
        self.run_bg_nowin(
            cx,
            |b| {
                let r = b.check_updates().map_err(|e| e.to_string());
                (r, b.update_available())
            },
            |this, (res, avail), cx| {
                this.settings.update.finish_check(res, avail);
                if let Some(m) = this.settings.update.msg.clone() {
                    this.toast(m, cx);
                }
                cx.notify();
            },
        );
    }

    pub fn download_update(&mut self, cx: &mut Context<Self>) {
        let offline = self.prefs(cx).bool("general.offline");
        if !self.settings.update.begin_download(offline) {
            if let Some(m) = self.settings.update.msg.clone() {
                self.toast(m, cx);
            }
            cx.notify();
            return;
        }
        cx.notify();
        self.run_bg_nowin(
            cx,
            |b| b.stage_update().map_err(|e| e.to_string()),
            |this, res, cx| {
                this.settings.update.finish_download(res);
                if let Some(m) = this.settings.update.msg.clone() {
                    this.toast(m, cx);
                }
                cx.notify();
            },
        );
    }

    /// Cheap backend poll (~500 ms): data changes and sync status.
    pub fn poll_backend(&mut self, cx: &mut Context<Self>) {
        let c = self.backend.change_counter();
        if c != self.last_change {
            self.last_change = c;
            self.on_data_changed(cx);
        }
        if self.helper_busy {
            cx.notify(); // repaint the install progress
        }
        let st = self.backend.sync_status();
        if st != self.sync_status {
            self.sync_status = st;
            cx.notify();
        }
    }

    /// Every tick: art that finished loading or processing in the background.
    fn poll_art(&mut self, cx: &mut Context<Self>) {
        // Re-ask only for entries that had none, without the full library refresh a data
        // change implies.
        let ac = self.backend.art_counter();
        if ac != self.last_art {
            self.last_art = ac;
            self.art.borrow_mut().retry_unready();
            cx.notify();
        }
        // Processed-art cache follows the active profile; finished grids repaint.
        let dir = self.backend.art_cache_dir();
        {
            let covers = self.covers.borrow();
            if covers.grids.dir() != dir {
                covers.grids.set_dir(dir);
                cx.notify();
            }
            let done = covers.grids.done();
            if done != self.last_grids {
                self.last_grids = done;
                cx.notify();
            }
        }
    }

    /// Library data moved in the background: refresh lists, details and art.
    pub fn on_data_changed(&mut self, cx: &mut Context<Self>) {
        self.art.borrow_mut().invalidate();
        if self.profile.is_none() {
            return;
        }
        self.recent = self.recent_rows(10);
        self.refresh_library();
        self.home_detail = None;
        self.lib.detail_cache = None;
        if let Route::Game(id) = self.route.clone() {
            self.detail = self.backend.game_detail(&id);
        }
        if let Some(m) = self.gm.as_mut() {
            m.detail = self.backend.game_detail(&m.id);
        }
        cx.notify();
    }

    /// Art for a game, loaded off-thread. `None` until it arrives or when none exists.
    pub fn art_for(&self, id: &GameId, kind: ArtKind) -> Option<Arc<crate::backend::ArtImage>> {
        self.art.borrow_mut().get(id, kind)
    }

    fn flush_art_requests(&mut self, cx: &mut Context<Self>) {
        let reqs = self.art.borrow_mut().take_requests();
        if reqs.is_empty() {
            return;
        }
        self.run_bg_nowin(
            cx,
            move |b| reqs.into_iter().map(|(id, kind)| {
                let img = b.art_image(&id, kind);
                ((id, kind), img)
            }).collect::<Vec<_>>(),
            |this, results, cx| {
                if this.art.borrow_mut().finish(results) {
                    cx.notify();
                }
            },
        );
    }

    // ----- ticking ---------------------------------------------------------------------------

    fn start_ticker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let mut next = Instant::now();
            loop {
                let (period, ok) = match this.update_in(cx, |this, window, cx| this.tick(window, cx)) {
                    Ok(p) => (p, true),
                    Err(_) => (Duration::ZERO, false),
                };
                if !ok {
                    break;
                }
                next += period;
                let now = Instant::now();
                let wait = next.saturating_duration_since(now);
                if wait.is_zero() {
                    next = now;
                }
                cx.background_executor().timer(wait.max(Duration::from_millis(1))).await;
            }
        })
        .detach();
    }

    /// Runs on the ticker. Returns the delay before the next tick: the hero frame period
    /// while it is visible and the window focused, a slow poll otherwise (idle CPU stays
    /// near zero).
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Duration {
        let active = window.is_window_active() && window.is_visible();
        if active != self.window_active {
            self.window_active = active;
            cx.notify();
        }
        let toast_life = Duration::from_secs_f32(cx.global::<Prefs>().d.toast_life);
        if let Some((_, at)) = &self.toast
            && at.elapsed() > toast_life {
                self.toast = None;
                cx.notify();
            }
        if std::mem::take(&mut self.gm_refocus) {
            window.focus(&self.focus, cx);
        }
        // Shortcuts only reach the root handler while something inside the app holds focus. When
        // the focused element leaves the tree (a field that unmounts, a closed dialog) or the
        // window regains the foreground with no focus, take it back so hotkeys keep working
        // without a click.
        // A short grace period: a field that was just focused (palette, dialogs) is not in the
        // rendered tree until the next frame.
        if active && !self.focus.contains_focused(window, cx) {
            let since = *self.focus_lost.get_or_insert_with(Instant::now);
            if since.elapsed() > Duration::from_millis(250) {
                self.focus_lost = None;
                window.focus(&self.focus, cx);
            }
        } else {
            self.focus_lost = None;
        }
        self.poll_art(cx);
        if self.last_poll.elapsed() >= Duration::from_millis(500) {
            self.last_poll = Instant::now();
            self.poll_backend(cx);
        }
        self.sample_power(cx);
        let d = cx.global::<Prefs>().d;
        // Fullscreen shell mode follows the setting (F11 flips the setting).
        let fs = window.is_fullscreen();
        if d.fullscreen == fs {
            self.fs_requested = None;
        } else if self.fs_requested != Some(d.fullscreen) {
            self.fs_requested = Some(d.fullscreen);
            window.toggle_fullscreen();
        }
        // Handheld and TV are focus-first: always keep something focused with a visible ring.
        if self.onboard.is_some() {
            if d.display.focus_first() {
                self.fx.borrow_mut().visible = true;
            }
            self.fx_ensure(cx);
        } else if d.display.focus_first() && ((self.profile.is_some() && self.palette.is_none()) || self.picker.pin_for.is_some()) {
            self.fx.borrow_mut().visible = true;
            self.fx_ensure(cx);
        }
        let hero_visible = self.hero_h_now > 4.0;
        let preview_visible = matches!(self.route, Route::Settings);
        self.hero.borrow_mut().running = active && hero_visible && d.motion;
        self.preview_art.borrow_mut().running = active && preview_visible && d.motion;
        if !active {
            return Duration::from_millis(250);
        }
        self.particle_layer.borrow_mut().running = active && d.motion;
        let animating_art = d.motion && (hero_visible || preview_visible || d.particles);
        let progress = self.busy() && d.motion;
        if animating_art || self.show_stats || progress {
            cx.notify();
        }
        if animating_art || self.show_stats {
            Duration::from_millis(1000 / d.hero_fps.max(1) as u64)
        } else if progress {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(250)
        }
    }

    /// Battery state every ~20 s drives the auto battery saver.
    fn sample_power(&mut self, cx: &mut Context<Self>) {
        if self.last_power.is_some_and(|t| t.elapsed() < Duration::from_secs(20)) {
            return;
        }
        self.last_power = Some(Instant::now());
        let state = match std::env::var("GL_FAKE_BATTERY").ok().and_then(|v| v.parse::<u8>().ok()) {
            Some(pct) => PowerState { has_battery: true, on_battery: true, percent: Some(pct) },
            None => SystemPower.state(),
        };
        self.power = state;
        let threshold = self.prefs(cx).num("power.threshold");
        let auto = crate::style::auto_saver(state, threshold);
        if auto != self.prefs(cx).power_auto() {
            cx.global_mut::<Prefs>().set_power_auto(auto);
            cx.notify();
        }
    }

    /// Tint (hue, saturation) for a game: from its real art when loaded, else the row.
    pub fn tint_of(&self, r: &GameRow) -> (f32, f32) {
        let mut st = self.art.borrow_mut();
        match st.get(&r.id, ArtKind::Hero).or_else(|| st.get(&r.id, ArtKind::Cover)) {
            Some(a) => (a.hue.0, a.hue.1.max(0.25)),
            None => (r.hue, r.sat.max(0.25)),
        }
    }

    /// Advance tint and transition animation; returns whether another frame is wanted soon.
    fn animate(&mut self, cx: &App) -> bool {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().min(0.1);
        self.last_tick = now;
        let (motion, speed) = {
            let d = &cx.global::<Prefs>().d;
            (d.motion, d.motion_speed)
        };
        let (th, ts) = match (&self.route, &self.selected, &self.profile) {
            (Route::Profiles, _, _) => match &self.onboard {
                Some(ob) => (ob.wiz.hue, 0.5),
                None => (self.profiles.get(self.picker.sel).map(|p| p.hue).unwrap_or(self.tint_hue), 0.5),
            },
            (Route::Profile | Route::Settings, _, prof) => (prof.as_ref().map(|p| p.hue).unwrap_or(190.0), 0.5),
            (_, Some(r), _) => self.tint_of(r),
            _ => (190.0, 0.5),
        };
        let mut busy = false;
        let k = if motion { 1.0 - (-dt * 9.0 / speed).exp() } else { 1.0 };
        let dh = ((th - self.tint_hue + 540.0).rem_euclid(360.0) - 180.0).abs();
        if dh > 0.3 || (ts - self.tint_sat).abs() > 0.004 {
            self.tint_hue = lerp_hue(self.tint_hue, th, k);
            self.tint_sat += (ts - self.tint_sat) * k;
            busy = true;
        } else {
            self.tint_hue = th;
            self.tint_sat = ts;
        }
        let tp = self.transition_progress();
        if tp < 1.0 {
            busy = true;
        }
        busy || self.hero.borrow().needs_frames() || self.particle_layer.borrow().needs_frames()
    }

    pub fn transition_progress(&self) -> f32 {
        if self.transition_ms <= 0.0 {
            return 1.0;
        }
        (self.route_started.elapsed().as_secs_f32() * 1000.0 / self.transition_ms).clamp(0.0, 1.0)
    }

    // ----- navigation commands (keyboard now, gamepad later) ---------------------------------

    pub fn dispatch_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        if self.pad.test_mode {
            // Controller test mode swallows navigation; Esc leaves it.
            if nav == Nav::Back {
                self.pad_exit_test(cx);
            }
            return;
        }
        if self.confirm.is_some() {
            self.confirm_nav(nav, window, cx);
            return;
        }
        if self.menu.is_some() {
            self.menu_nav(nav, window, cx);
            return;
        }
        if self.palette.is_some() {
            self.palette_nav(nav, window, cx);
            return;
        }
        if self.org.coll_edit.is_some() {
            self.coll_editor_nav(nav, window, cx);
            return;
        }
        if self.org.editor.is_some() {
            // Modal: Back closes it and everything else stays inside it (see `fx_nodes`).
            if nav == Nav::Back {
                self.close_rule_editor(cx);
            } else {
                self.fx_nav(nav, window, cx);
            }
            return;
        }
        if self.gm.is_some() {
            self.gm_nav(nav, window, cx);
            return;
        }
        match nav {
            Nav::Menu => {
                if !matches!(self.route, Route::Profiles) {
                    self.open_palette(window, cx);
                }
                return;
            }
            Nav::PagePrev | Nav::PageNext => {
                let order = [Route::Home, Route::Library, Route::Profile];
                let cur = order.iter().position(|r| r.same_page(&self.route)).unwrap_or(0);
                let n = if nav == Nav::PageNext { (cur + 1) % order.len() } else { (cur + order.len() - 1) % order.len() };
                if !matches!(self.route, Route::Profiles) {
                    self.go(order[n].clone(), cx);
                }
                return;
            }
            _ => {}
        }
        // Spatial focus handles directions, Accept and Alt on whatever is focused; pages keep
        // their own handling for Back and as a fallback (e.g. Accept before anything is focused).
        if self.onboard.is_some() && nav != Nav::Accept {
            self.ob_blur_text(window, cx);
        }
        if (!matches!(self.route, Route::Profiles) || self.picker.pin_for.is_some() || self.onboard.is_some())
            && nav != Nav::Back && self.fx_nav(nav, window, cx) {
                return;
            }
        match self.route.clone() {
            Route::Profiles => self.picker_nav(nav, window, cx),
            Route::Home => self.home_nav(nav, window, cx),
            Route::Library => self.library_nav(nav, window, cx),
            Route::Game(id) => match nav {
                Nav::Back => self.back(cx),
                Nav::Alt | Nav::Accept => {
                    if self.backend.running().as_ref() == Some(&id) {
                        if nav == Nav::Alt {
                            self.stop(&id, cx);
                        }
                    } else {
                        self.play(&id, window, cx);
                    }
                }
                _ => {}
            },
            Route::Profile => {
                if nav == Nav::Back {
                    self.back(cx);
                }
            }
            Route::Settings => self.settings_nav(nav, window, cx),
        }
    }

    fn on_root_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if std::env::var("GL_KEYLOG").is_ok() {
            eprintln!("root key {:?} prefer {}", ev.keystroke, ev.prefer_character_input);
        }
        let ks = &ev.keystroke;
        if ks.modifiers.control || ks.modifiers.platform || ks.modifiers.alt {
            return;
        }
        // Typing in a field: letters belong to it, not to shortcuts like P or /.
        if InputState::is_text_key(ev) && self.text_input_focused(window) {
            return;
        }
        if ks.key == "/" {
            self.focus_search(window, cx);
            return;
        }
        if ks.key == "g" && self.gm.is_none() && self.menu.is_none() && self.palette.is_none() && self.open_selected_game_settings(window, cx) {
            cx.stop_propagation();
            return;
        }
        let Some(nav) = nav_for_key(ks.key.as_str()) else { return };
        self.dispatch_nav(nav, window, cx);
        cx.stop_propagation();
    }

    fn text_input_focused(&self, window: &Window) -> bool {
        [&self.lib.query, &self.settings.search, &self.settings.new_folder, &self.settings.new_profile, &self.settings.link_a, &self.settings.link_b, &self.picker.pin]
            .iter()
            .any(|i| i.focus.is_focused(window))
            || self.game.inputs().iter().any(|i| i.focus.is_focused(window))
            || self.pedit.inputs().iter().any(|i| i.focus.is_focused(window))
            || self.org_text_focused(window)
            || self.ob_text_focused(window)
            || self.palette.as_ref().is_some_and(|p| p.input.focus.is_focused(window))
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pad.test_mode {
            return;
        }
        match self.route {
            Route::Library => window.focus(&self.lib.query.focus, cx),
            Route::Settings => window.focus(&self.settings.search.focus, cx),
            Route::Profiles => {}
            _ => self.open_palette(window, cx),
        }
    }

    /// Apply the side effects of text typed through the platform input handler (typing,
    /// IME), which bypasses the per-field key listeners.
    fn poll_text_inputs(&mut self, cx: &mut Context<Self>) {
        if self.lib.query.take_external() {
            self.lib.filter.query = self.lib.query.text();
            self.lib.sel = 0;
            self.lib_changed(cx);
        }
        if let Some(p) = &mut self.palette
            && p.input.take_external()
        {
            p.sel = 0;
            self.update_palette(cx);
        }
        if self.picker.pin.take_external() {
            self.picker.error = None;
        }
        self.ob_poll_inputs();
        for i in self.pedit.inputs() {
            i.take_external();
        }
        for i in [&self.settings.search, &self.settings.new_folder, &self.settings.new_profile, &self.settings.link_a, &self.settings.link_b] {
            i.take_external();
        }
        for i in self.game.inputs() {
            i.take_external();
        }
        self.org_poll_inputs(cx);
    }

    /// Hand the page's hint bar to the root, which pins it to the bottom of the window.
    pub fn pin_hints(&mut self, hints: AnyElement) {
        self.pinned_hints = Some(hints);
    }

    /// Key handling shared by text inputs: stops propagation when consumed so global
    /// navigation keys do not fire while typing.
    pub fn input_key(ev: &KeyDownEvent, input: &mut InputState, cx: &mut App) -> InputOutcome {
        if std::env::var("GL_KEYLOG").is_ok() {
            eprintln!("input key {:?}", ev.keystroke);
        }
        let o = input.handle_key(ev, cx);
        // Printable keys must stay unhandled so Windows still delivers WM_CHAR to the input handler.
        if o != InputOutcome::Ignored {
            cx.stop_propagation();
        }
        o
    }
}

// ---------------------------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------------------------

impl Focusable for AppRoot {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for AppRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        {
            let d = cx.global::<Prefs>().d;
            crate::decrypt::set_enabled(d.motion && d.decrypt);
            crate::decrypt::set_speed(d.decrypt_speed);
            crate::decrypt::set_scope(d.decrypt_scope);
        }
        let el = self.render_root(window, cx);
        if crate::decrypt::take_active() {
            window.request_animation_frame();
        }
        el
    }
}

impl AppRoot {
    fn render_root(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // Preference changes: drop cached covers (theme/scale may have changed).
        let pg = cx.global::<Prefs>().generation;
        if pg != self.prefs_gen {
            self.prefs_gen = pg;
            self.covers.borrow_mut().clear();
        }
        self.poll_text_inputs(cx);
        self.covers.borrow_mut().flush_dead(window);
        self.rumble_enabled = cx.global::<Prefs>().bool("controller.rumble");
        let busy = self.animate(cx);
        if busy {
            window.request_animation_frame();
        }
        let t = self.theme(cx);
        let d = cx.global::<Prefs>().d;
        self.fx.borrow_mut().begin(t.accent_hi);
        self.fx.borrow_mut().ring_w = (2.0 * t.scale).round();
        if d.display.focus_first() {
            self.fx.borrow_mut().visible = true;
        }
        let vp = window.viewport_size();
        // TV safe area: the whole app is wrapped in a black frame inset by the same fraction of
        // each edge's own dimension; everything below lays out inside the remaining area.
        let safe = d.safe_frac();
        let (safe_x, safe_y) = (f32::from(vp.width) * safe, f32::from(vp.height) * safe);
        let (vw, vh) = (f32::from(vp.width) - 2.0 * safe_x, f32::from(vp.height) - 2.0 * safe_y);
        let top_h = if matches!(self.route, Route::Profiles) { 0.0 } else { f32::from(t.target(44.0)) };
        let footer_h = d.hint_style.footer_height(t.scale);
        let content_h = (vh - top_h - footer_h).max(0.0);

        // Shared hero layer: height eases between page targets.
        let (target_h, mask) = hero_target(
            &self.route,
            content_h,
            HeroLayout {
                scale: t.scale,
                cover_aspect: t.cover_aspect,
                recent_scale: t.recent_scale,
                game_header: t.game_header,
                library_header: t.library_header,
                home_text_trim: t.home_card_text.trim(),
            },
        );
        let p = ease(self.transition_progress());
        let target_h = if matches!(self.route, Route::Settings) && vw < 900.0 { 0.0 } else { target_h };
        self.hero_h_now = self.hero_from + (target_h - self.hero_from) * p;
        {
            let mut hero = self.hero.borrow_mut();
            hero.set_style(ArtStyle {
                bg: t.content_bg,
                light: d.light,
                scale: d.art_scale,
                mask,
                motion: d.motion,
                particles: false,
                density: d.density,
                parallax: d.parallax,
                dither: d.dither_mode(),
                banded: d.banded,
                tint: d.tint,
                particle_shape: d.particle_shape,
                motion_speed: d.motion_speed,
                art_dim: d.art_dim,
            });
            hero.accent = t.accent_rgb;
            hero.ambient = d.ambient;
            {
                let mut pl = self.particle_layer.borrow_mut();
                pl.enabled = d.particles;
                pl.motion = d.motion;
                pl.density = d.density;
                pl.set_shape(d.particle_shape);
                pl.cell = d.art_scale as f32;
                pl.hero = (top_h, self.hero_h_now);
                pl.set_colors(&gl_art::Palette::for_theme(hero.hue(), self.tint_sat.max(0.2), d.light), t.accent_rgb);
            }
            match (&self.route, &self.selected) {
                (Route::Profiles, _) => hero.set_game("who", self.tint_hue, 0.5),
                (Route::Profile | Route::Settings, _) => {
                    let h = self.profile.as_ref().map(|p| p.hue).unwrap_or(190.0);
                    hero.set_game("gl", h, 0.5);
                }
                (_, Some(r)) => {
                    let art = self.art_for(&r.id, ArtKind::Hero);
                    let (h, s) = art.as_ref().map(|a| (a.hue.0, a.hue.1.max(0.25))).unwrap_or((r.hue, r.sat.max(0.25)));
                    // While the new game's art is still loading keep showing the current picture
                    // rather than dissolving through a generated placeholder first.
                    let hold = art.is_none() && hero.has_real() && self.art.borrow().is_loading(&r.id, ArtKind::Hero);
                    if !hold {
                        hero.set_game_art(r.id.as_str(), h, s, art);
                    }
                }
                _ => hero.set_game("gl", 190.0, 0.5),
            }
        }
        {
            let mut pv = self.preview_art.borrow_mut();
            pv.set_style(ArtStyle {
                bg: t.content_bg,
                light: d.light,
                scale: d.art_scale,
                mask: Mask::Left,
                motion: d.motion,
                particles: d.particles,
                density: d.density,
                parallax: d.parallax,
                dither: d.dither_mode(),
                banded: d.banded,
                tint: d.tint,
                particle_shape: d.particle_shape,
                motion_speed: d.motion_speed,
                art_dim: d.art_dim,
            });
            pv.accent = t.accent_rgb;
            if let Some(r) = &self.selected {
                let art = self.art_for(&r.id, ArtKind::Hero);
                let (h, s) = art.as_ref().map(|a| (a.hue.0, a.hue.1.max(0.25))).unwrap_or((r.hue, r.sat.max(0.25)));
                pv.set_game_art(r.id.as_str(), h, s, art);
            }
        }

        let page: AnyElement = match self.route.clone() {
            Route::Profiles => self.render_picker(&t, window, cx),
            Route::Home => self.render_home(&t, window, cx),
            Route::Library => self.render_library(&t, window, cx),
            Route::Game(_) => self.render_game(&t, window, cx),
            Route::Profile => self.render_profile(&t, window, cx),
            Route::Settings => self.render_settings(&t, window, cx),
        };
        // Quick page transition: fade and a small slide.
        let page = div()
            .relative()
            .size_full()
            .opacity(0.25 + 0.75 * p)
            .top(px((1.0 - p) * 10.0))
            .child(page);

        if self.last_stats_print.elapsed() > Duration::from_secs(2) {
            self.last_stats_print = Instant::now();
            if std::env::var("GL_STATS").is_ok() {
                let s = self.hero.borrow().stats;
                println!(
                    "hero {}x{} cell {} gen {:.2} scale {:.2} upload {:.2} paint {:.2} ms interval {:.1} ms covers {} (hit {} miss {})",
                    s.w, s.h, s.cell, s.gen_ms, s.scale_ms, s.upload_ms, s.paint_ms, s.interval_ms,
                    self.covers.borrow().len(), self.covers.borrow().hits, self.covers.borrow().misses
                );
            }
        }

        let hero_el = div()
            .absolute()
            .top(px(top_h))
            .left_0()
            .w_full()
            .h(px(self.hero_h_now))
            .overflow_hidden()
            .child(hero_canvas(self.hero.clone()));

        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .child(div().absolute().size_full().child(page));
        // Controls and hints stay at the bottom of the window on every page.
        // Hidden hints are still taken so a stale bar never lingers into the next frame.
        let footer = self.pinned_hints.take().filter(|_| footer_h > 0.0).map(|hints| {
            div()
                .w_full()
                .flex_none()
                .h(px(footer_h))
                .overflow_hidden()
                .px(t.pad(36.0))
                .flex()
                .items_center()
                .bg(rgb_hsla(t.bg, 0.8))
                .border_t_1()
                .border_color(t.border)
                .child(hints)
        });

        let mut root = div()
            .id("gl-root")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb_hsla(t.content_bg, 1.0))
            .text_color(t.text)
            .font_family(FONT_UI)
            .text_size(t.s(13.0))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_root_key(ev, window, cx)))
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, cx| {
                // Mouse use hides the focus ring on desktop (handheld/TV keep it).
                let focus_first = cx.global::<Prefs>().d.display.focus_first();
                let mut f = this.fx.borrow_mut();
                if f.visible && !focus_first {
                    f.visible = false;
                    drop(f);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleFullscreen, _, cx| {
                this.toggle_pref("display.fullscreen", cx);
            }))
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| {
                this.menu = None;
                if this.palette.is_some() {
                    this.close_palette(window, cx);
                } else if !matches!(this.route, Route::Profiles) {
                    this.open_palette(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &GoHome, _, cx| this.go_if_unlocked(Route::Home, cx)))
            .on_action(cx.listener(|this, _: &GoLibrary, _, cx| this.go_if_unlocked(Route::Library, cx)))
            .on_action(cx.listener(|this, _: &GoProfile, _, cx| this.go_if_unlocked(Route::Profile, cx)))
            .on_action(cx.listener(|this, _: &GoSettings, _, cx| this.go_if_unlocked(Route::Settings, cx)))
            .on_action(cx.listener(|this, _: &GoBack, _, cx| this.back(cx)))
            .on_mouse_down(gpui::MouseButton::Navigate(gpui::NavigationDirection::Back), cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                if !this.modal_open() {
                    this.back(cx);
                }
            }))
            .on_mouse_down(gpui::MouseButton::Navigate(gpui::NavigationDirection::Forward), cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                if !this.modal_open() {
                    this.forward(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| this.focus_search(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleStats, _, cx| {
                this.show_stats = !this.show_stats;
                cx.notify();
            }));
        // Back to front: hero art, then particles (full window, from the very bottom), then the
        // chrome and page content.
        root = root.child(hero_el).child(crate::particles::particle_canvas(self.particle_layer.clone()));
        if top_h > 0.0 {
            root = root.child(self.render_topbar(&t, window, cx));
        } else if let Some(c) = self.render_window_controls(&t, window, px(32.0)) {
            // Profile picker: no top bar, but the frameless window still needs drag and controls.
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(32.0))
                    .flex()
                    .child(div().flex_1().h_full().window_control_area(gpui::WindowControlArea::Drag))
                    .child(c),
            );
        }
        root = root.child(body).children(footer);
        if let Some(m) = self.render_profile_menu(&t, px(top_h), cx) {
            root = root.child(m);
        }

        if self.palette.is_some() {
            root = root.child(self.render_palette(&t, window, cx));
        }
        if let Some(m) = self.render_game_modal(&t, window, cx) {
            root = root.child(m);
        }
        if let Some(m) = self.render_coll_editor(&t, window, cx) {
            root = root.child(m);
        }
        if let Some(m) = self.render_confirm(&t, cx) {
            root = root.child(m);
        }
        if let Some((msg, at)) = &self.toast {
            let age = at.elapsed().as_secs_f32();
            let a = crate::style::toast_alpha(age, d.toast_life, d.motion);
            let spot = div().absolute();
            // Top toasts sit just under the top bar; bottom ones above the hint bar.
            let spot = if d.toast_top { spot.top(px(top_h) + t.s(16.0)) } else { spot.bottom(t.s(28.0) + px(footer_h)) };
            root = root.child(
                spot
                    .w_full()
                    .flex()
                    .justify_center()
                    .opacity(a)
                    .child(
                        div()
                            .px(t.s(16.0))
                            .py(t.s(8.0))
                            .bg(t.surface_hsla())
                            .border_1()
                            .border_color(t.accent)
                            .shadow(t.glow(0.6))
                            .font_family(FONT_MONO)
                            .text_size(t.s(12.0))
                            .child(SharedString::from(msg.clone())),
                    ),
            );
        }
        if self.show_stats && cfg!(debug_assertions) {
            root = root.child(self.render_stats(&t, window));
        }
        self.flush_art_requests(cx);
        // Black frame outside the safe area (overscan region), wrapping the entire app.
        div()
            .size_full()
            .bg(gpui::black())
            .px(px(safe_x))
            .py(px(safe_y))
            .child(root.relative().overflow_hidden())
    }
}

/// Drop games that only come from stores the profile has not connected. Local sources
/// (manual, emulators, ROMs) have no account and always show.
fn hide_unconnected(b: &dyn Backend, rows: &mut Vec<GameRow>) {
    let off: Vec<String> = b
        .accounts()
        .into_iter()
        .filter(|a| !a.connected && !matches!(a.provider.as_str(), "manual" | "emu" | "emulator" | "emulators" | "rom" | "roms" | "local"))
        .map(|a| a.provider)
        .collect();
    if !off.is_empty() {
        rows.retain(|r| r.providers.is_empty() || r.providers.iter().any(|p| !off.contains(p)));
    }
}

pub fn visible_games(b: &dyn Backend, filter: &GameFilter) -> Vec<GameRow> {
    let mut rows = b.list_games(filter);
    hide_unconnected(b, &mut rows);
    rows
}

pub fn visible_recent(b: &dyn Backend, limit: usize) -> Vec<GameRow> {
    // Ask for extra so filtering still leaves `limit` rows.
    let mut rows = b.recent(limit.saturating_mul(4).max(limit));
    hide_unconnected(b, &mut rows);
    rows.truncate(limit);
    rows
}

impl AppRoot {
    fn go_if_unlocked(&mut self, r: Route, cx: &mut Context<Self>) {
        if !matches!(self.route, Route::Profiles) {
            self.go(r, cx);
        }
    }

    fn render_stats(&self, t: &Theme, window: &Window) -> AnyElement {
        let s = self.hero.borrow().stats;
        let c = self.covers.borrow();
        let fps = if s.interval_ms > 0.0 { 1000.0 / s.interval_ms } else { 0.0 };
        div()
            .absolute()
            .bottom(px(8.0))
            .right(px(8.0))
            .p_2()
            .bg(rgb_hsla(t.bg, 0.86))
            .border_1()
            .border_color(t.border)
            .font_family(FONT_MONO)
            .text_size(px(10.5))
            .text_color(t.dim)
            .child(SharedString::from(format!(
                "hero {}x{} cell {} | gen {:.1} scale {:.1} upload {:.1} paint {:.1} ms | {:.0} fps | particles {} | covers {} hit {} miss {} | sf {:.2}",
                s.w, s.h, s.cell, s.gen_ms, s.scale_ms, s.upload_ms, s.paint_ms, fps, s.particles,
                c.len(), c.hits, c.misses, window.scale_factor()
            )))
            .into_any_element()
    }

    fn render_topbar(&mut self, t: &Theme, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let (motion, wordmark) = {
            let d = &cx.global::<Prefs>().d;
            (d.motion, d.wordmark)
        };
        let phase = if motion { (self.started.elapsed().as_millis() / 110) as usize } else { 0 };
        let activity: Option<String> = if let Some(id) = &self.unlocking {
            let _ = id;
            Some("Unlocking profile".into())
        } else if let Some(id) = &self.launching {
            let title = self.selected.as_ref().filter(|r| &r.id == id).map(|r| r.title.clone()).unwrap_or_else(|| id.to_string());
            Some(format!("Launching {title}"))
        } else if self.stopping {
            Some("Stopping game".into())
        } else if let Some(s) = &self.sync_status {
            Some(s.clone())
        } else if self.syncing {
            Some("Syncing".into())
        } else {
            None
        };
        let tabs: [(&str, Route); 3] =
            [("Home", Route::Home), ("Library", Route::Library), ("Profile", Route::Profile)];
        let running = self.backend.running();
        let running_title = running.as_ref().and_then(|id| {
            self.selected.as_ref().filter(|r| &r.id == id).map(|r| r.title.clone()).or_else(|| self.recent.iter().find(|r| &r.id == id).map(|r| r.title.clone())).or(Some(id.to_string()))
        });
        let hue = self.profile.as_ref().map(|p| p.hue).unwrap_or(190.0);
        let initial = self.profile.as_ref().and_then(|p| p.name.chars().next()).unwrap_or('?').to_uppercase().to_string();
        let menu_open = self.menu.is_some();
        let on_settings = matches!(self.route, Route::Settings);
        let controls = self.render_window_controls(&t, _window, t.target(44.0));
        div()
            .id("topbar")
            .relative()
            .w_full()
            .h(t.target(44.0))
            .flex_none()
            .flex()
            .items_center()
            .gap(t.s(6.0))
            .pl(t.s(16.0) + if cfg!(target_os = "macos") { px(70.0) } else { px(0.0) })
            .pr(if controls.is_some() { px(0.0) } else { t.s(16.0) })
            .bg(rgb_hsla(t.bg, 0.8))
            .border_b_1()
            .border_color(t.border)
            .children(wordmark.then(|| {
                div()
                    .font_family(FONT_MONO)
                    .text_size(t.s(15.0))
                    .text_color(t.accent_hi)
                    .mr(t.s(14.0))
                    .child("gl_")
            }))
            .children(tabs.into_iter().enumerate().map(|(i, (label, route))| {
                let sel = self.route.same_page(&route);
                let r = route.clone();
                
                button(SharedString::from(format!("tab-{i}")), label, BtnKind::Subtle, &t)
                    .h(t.target(28.0))
                    .text_color(if sel { t.text } else { t.dim })
                    .bg(t.tab_fill(sel))
                    .border_b_1()
                    .border_color(t.tab_line(sel))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.go(r.clone(), cx)))
            }))
            .child(div().flex_1().h_full().window_control_area(gpui::WindowControlArea::Drag))
            .children(activity.map(|msg| {
                div()
                    .flex()
                    .items_center()
                    .gap(t.s(8.0))
                    .mr(t.s(8.0))
                    .child(crate::components::dither_bar(&t, 8, phase))
                    .child(div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.dim).child(SharedString::from(msg)))
            }))
            .child(
                button("top-sync", "Sync", BtnKind::Subtle, &t)
                    .font_family(FONT_MONO)
                    .text_size(t.s(11.5))
                    .disabled(self.syncing)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start_sync(cx))),
            )
            .children(running_title.map(|title| {
                let rid = running.clone().unwrap();
                div()
                    .flex()
                    .items_center()
                    .gap(t.s(8.0))
                    .mr(t.s(8.0))
                    .child(div().w(px(6.0)).h(px(6.0)).bg(t.ok))
                    .child(div().font_family(FONT_MONO).text_size(t.s(11.5)).text_color(t.dim).child(SharedString::from(format!("Playing {title}"))))
                    .child(button("top-stop", "Stop", BtnKind::Ghost, &t).h(t.target(24.0)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.stop(&rid, cx))))
            }))
            .child(
                button("top-profile", initial, BtnKind::Ghost, &t)
                    .w(t.s(32.0))
                    .px(px(0.0))
                    .rounded(t.avatar_radius(32.0))
                    .bg(rgb_hsla(mix_hue(&t, hue), 1.0))
                    .text_color(t.on_accent)
                    .border_color(if menu_open || on_settings { t.accent } else { t.border })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_profile_menu(cx))),
            )
            .children(controls.map(|c| div().ml(t.s(10.0)).child(c)))
            // Search sits at the true centre of the window, independent of the side content. The
            // palette grows out of this spot (see `render_palette`).
            .child(
                div().absolute().top_0().left_0().w_full().h_full().flex().items_center().justify_center().child(
                    // Occlude: this sits over the title bar's drag region, which on Windows would
                    // otherwise take the click as a caption press.
                    div().occlude().child(
                        button("top-palette", t.search_button.text(), BtnKind::Ghost, &t)
                            .w(crate::palette::search_button_w(&t))
                            .justify_center()
                            .font_family(FONT_MONO)
                            .text_size(t.s(11.5))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_palette(window, cx))),
                    ),
                ),
            )
            .into_any_element()
    }

    /// Jump straight to a page (used by `--page` for screenshots and demos).
    pub fn debug_page(&mut self, page: &str, window: &mut Window, cx: &mut Context<Self>) {
        if page == "picker" {
            return;
        }
        if page.starts_with("onboarding") {
            self.debug_onboarding(page, window, cx);
            return;
        }
        if self.profile.is_none() {
            // Unlocking is asynchronous: remember the page and apply it when the profile is in.
            self.pending_page = Some(page.to_string());
            if self.unlocking.is_none()
                && let Some(id) = self.profiles.first().map(|p| p.id.clone()) {
                    self.begin_unlock(&id, None, window, cx);
                }
            return;
        }
        self.apply_debug_page(page, window, cx);
    }

    pub fn apply_debug_page(&mut self, page: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.transition_ms = 0.0;
        // `<page>-light` forces the light theme (screenshots and manual checks).
        let page = match page.strip_suffix("-light") {
            Some(base) => {
                self.set_pref("theme.mode", Value::String("light".into()), cx);
                base
            }
            None => page,
        };
        match page {
            "library" | "library-list" | "library-detail" => {
                self.lib.view = match page {
                    "library-list" => ViewMode::List,
                    "library-detail" => ViewMode::Detail,
                    _ => ViewMode::Grid,
                };
                self.go(Route::Library, cx);
                self.lib.sel = 2.min(self.lib.rows.len().saturating_sub(1));
                if let Some(r) = self.lib.rows.get(self.lib.sel).cloned() {
                    self.select_game(&r);
                }
            }
            "game" => self.open_game(&GameId::new("kestrel"), cx),
            "profile" => self.go(Route::Profile, cx),
            "settings" | "settings-updates" | "settings-profiles" | "settings-general" | "settings-display" | "settings-theme" | "settings-controller" | "settings-stores" | "settings-power" | "settings-library" | "settings-layout" | "settings-emulators" | "settings-cache" | "settings-diagnostics" => {
                self.settings.section = match page {
                    "settings-display" => Section::Display,
                    "settings-profiles" => Section::Profiles,
                    "settings-general" => Section::General,
                    "settings-controller" => Section::Controller,
                    "settings-stores" => Section::Stores,
                    "settings-power" => Section::Power,
                    "settings-library" => Section::Library,
                    "settings-layout" => Section::Layout,
                    "settings-emulators" => Section::Emulators,
                    "settings-updates" => Section::Updates,
                    "settings-cache" => Section::Cache,
                    "settings-diagnostics" => Section::Diagnostics,
                    _ => Section::Theme,
                };
                self.go(Route::Settings, cx);
            }
            "tv" | "handheld" | "desktop" => {
                self.set_pref("display.mode", Value::String(page.to_string()), cx);
                self.go(Route::Home, cx);
            }
            "pin" => {
                if let Some(p) = self.profiles.iter().find(|p| p.has_pin).cloned() {
                    self.lock(cx);
                    self.picker.sel = self.profiles.iter().position(|x| x.id == p.id).unwrap_or(0);
                    self.picker.pin_for = Some(p.id);
                }
            }
            "pin-typed" => {
                if let Some(p) = self.profiles.iter().find(|p| p.has_pin).cloned() {
                    self.lock(cx);
                    self.picker.sel = self.profiles.iter().position(|x| x.id == p.id).unwrap_or(0);
                    self.picker.pin_for = Some(p.id);
                    self.picker.pin.set("2468");
                }
            }
            "palette" => {
                self.open_palette(window, cx);
                if let Some(p) = &mut self.palette {
                    p.input.set("sc");
                }
                self.update_palette(cx);
            }
            "focus" => {
                self.fx.borrow_mut().visible = true;
            }
            _ => {}
        }
        self.transition_ms = 0.0;
        cx.notify();
    }

    pub fn now(&self) -> i64 {
        now_unix()
    }
}

pub(crate) fn mix_hue(t: &Theme, hue: f32) -> gl_art::Rgb {
    gl_art::Palette::for_theme(hue, 0.55, t.light).0[2]
}

#[cfg(test)]
mod key_tests {
    use super::*;

    #[test]
    fn enter_and_space_both_activate() {
        assert_eq!(nav_for_key("enter"), Some(Nav::Accept));
        assert_eq!(nav_for_key("space"), Some(Nav::Accept));
        assert_eq!(nav_for_key("escape"), Some(Nav::Back));
        assert_eq!(nav_for_key("x"), None);
    }

    #[test]
    fn home_gives_the_selected_game_the_majority_of_the_page() {
        use crate::style::{CardText, DEFAULT_COVER_ASPECT, cover_aspect_factor};
        // Every cover shape, row size and card text, not just the defaults.
        for aspect in ["tall", "poster", "square", "wide"].map(cover_aspect_factor) {
            for recent in ["full", "small", "hidden"].map(crate::style::recent_row_scale) {
                for trim in ["full", "title", "none"].map(|id| CardText::from_id(id).trim()) {
                    for scale in [0.9_f32, 1.0, 1.25, 1.5] {
                        let content = 1080.0 * scale;
                        let hero = home_hero_height(content, scale, aspect, recent, trim);
                        let row = home_recent_height(scale, aspect, recent, trim);
                        assert!(hero > row * 1.5, "aspect {aspect} recent {recent} trim {trim} scale {scale}: hero {hero} row {row}");
                        assert!((hero + row - content).abs() < 0.5, "the two sections fill the body");
                        assert!(footer_height(scale) > 0.0);
                    }
                }
            }
        }
        // Tiny windows never collapse the selected section.
        assert!(home_hero_height(300.0, 1.0, DEFAULT_COVER_ASPECT, 1.0, 0.0) >= 220.0);
        let layout = HeroLayout { scale: 1.0, cover_aspect: 1.4, recent_scale: 1.0, game_header: 1.0, library_header: 1.0, home_text_trim: 0.0 };
        assert_eq!(hero_target(&Route::Home, 800.0, layout).0, home_hero_height(800.0, 1.0, 1.4, 1.0, 0.0));
        // Less text under the cards makes the row shorter, never taller, and the title-only trim is exact.
        assert!(home_recent_height(1.0, 1.4, 1.0, CardText::None.trim()) < home_recent_height(1.0, 1.4, 1.0, CardText::Title.trim()));
        assert!(home_recent_height(1.0, 1.4, 1.0, CardText::Title.trim()) < home_recent_height(1.0, 1.4, 1.0, 0.0));
        assert_eq!(CardText::Full.trim(), 0.0);
        assert_eq!(home_recent_height(1.0, 1.4, 1.0, 16.0), home_recent_height(1.0, 1.4, 1.0, 0.0) - 16.0);
        assert_eq!(hero_target(&Route::Home, 800.0, HeroLayout { home_text_trim: 16.0, ..layout }).0, home_hero_height(800.0, 1.0, 1.4, 1.0, 16.0));
        // The library header: 150 and a 290 hero by default; the hero follows the header exactly.
        assert_eq!(library_header_height(1.0, 1.0), 150.0);
        assert_eq!(hero_target(&Route::Library, 800.0, layout).0, LIBRARY_HERO_H);
        for scale in [0.9f32, 1.0, 1.15, 1.5, 1.95] {
            let (c, s, t) = (library_header_height(scale, 0.8), library_header_height(scale, 1.0), library_header_height(scale, 1.25));
            assert!(c <= s && s < t, "scale {scale}: {c} {s} {t}");
            assert_eq!(s, 150.0, "standard stays exactly 150 at scale {scale}");
            assert!(c >= (scale * 84.0).min(150.0), "compact never drops below its content at scale {scale}");
            let l = HeroLayout { scale, library_header: 0.8, ..layout };
            assert_eq!(hero_target(&Route::Library, 800.0, l).0, LIBRARY_HERO_H - 150.0 + c);
        }
        assert!(library_header_height(1.0, 0.8) < 150.0);
        // The game page header: the original 420 by default, shorter or taller by the setting, and
        // the page layout and the hero art ask the same function so they cannot disagree.
        let game = Route::Game(gl_core::GameId::new("x"));
        assert_eq!(hero_target(&game, 800.0, layout).0, 420.0);
        assert_eq!(hero_target(&game, 800.0, HeroLayout { game_header: 0.75, ..layout }).0, 315.0);
        assert_eq!(hero_target(&game, 800.0, HeroLayout { scale: 1.5, ..layout }).0, game_hero_height(1.5, 1.0));
        assert!(game_hero_height(1.0, 0.75) < game_hero_height(1.0, 1.0) && game_hero_height(1.0, 1.0) < game_hero_height(1.0, 1.25));
        // The recent row is taller for taller covers, shorter when small, and gone when hidden.
        assert!(home_recent_height(1.0, 1.5, 1.0, 0.0) > home_recent_height(1.0, 1.0, 1.0, 0.0));
        assert!(home_recent_height(1.0, 1.4, 0.75, 0.0) < home_recent_height(1.0, 1.4, 1.0, 0.0));
        assert_eq!(home_recent_height(1.0, 1.4, 0.0, 0.0), 0.0);
        // Hidden: the selected game gets the whole body, whatever text the cards would have had.
        assert_eq!(home_hero_height(1000.0, 1.0, 1.4, 0.0, 16.0), 1000.0);
        // Full keeps the original formula exactly.
        assert_eq!(home_recent_height(1.0, 1.4, 1.0, 0.0), 148.0 * 1.0 * 1.4 + 104.0);
    }
}
