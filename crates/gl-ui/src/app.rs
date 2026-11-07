//! The application root: state, navigation, transitions, key handling, top bar and the
//! persistent art layer. Pages live in `pages/` as `impl AppRoot` blocks.

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gl_art::Mask;
use gl_core::{GameId, Profile, ProfileId};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyBinding, KeyDownEvent, ParentElement, Render, SharedString, Styled,
    Window, actions, div, px,
};
use gpui_base::slider::SliderState;
use serde_json::Value;

use crate::{
    art::{ArtStyle, HeroArt, ImageCache, hero_canvas},
    backend::{Backend, GameDetail, GameFilter, GameRow, SortKey, now_unix},
    components::{BtnKind, InputOutcome, InputState, button},
    palette::PaletteState,
    schema::Section,
    style::{FONT_MONO, FONT_UI, Prefs, Theme, ease, lerp_hue, rgb_hsla, transparent},
};

actions!(
    gl,
    [OpenPalette, GoHome, GoLibrary, GoProfile, GoSettings, GoBack, FocusSearch, ToggleStats, ClosePalette]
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
}

impl ViewMode {
    pub fn from_str(s: &str) -> Self {
        match s {
            "list" => Self::List,
            "detail" => Self::Detail,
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
    pub detail_cache: Option<GameDetail>,
}

pub struct SettingsState {
    pub section: Section,
    pub search: InputState,
    pub sliders: HashMap<&'static str, Entity<SliderState>>,
    pub hover_key: Option<&'static str>,
    pub new_folder: InputState,
    pub new_profile: InputState,
    pub update_msg: Option<String>,
}

pub struct PickerState {
    pub sel: usize,
    pub pin: InputState,
    pub pin_for: Option<ProfileId>,
    pub error: Option<String>,
}

pub struct GameState {
    pub args: InputState,
    pub scroll: gpui::ScrollHandle,
}

pub struct AppRoot {
    pub backend: Arc<dyn Backend>,
    pub focus: FocusHandle,
    pub route: Route,
    pub history: Vec<Route>,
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
    pub preview_art: Rc<RefCell<HeroArt>>,
    pub covers: Rc<RefCell<ImageCache>>,
    pub prefs_gen: u64,

    pub recent: Vec<GameRow>,
    pub home_sel: usize,
    pub home_scroll: gpui::ScrollHandle,
    pub detail: Option<GameDetail>,
    pub lib: LibState,
    pub settings: SettingsState,
    pub picker: PickerState,
    pub game: GameState,
    pub palette: Option<PaletteState>,
    pub palette_usage: HashMap<String, (u32, i64)>,

    pub toast: Option<(String, Instant)>,
    pub session_started: Option<Instant>,
    pub show_stats: bool,
    pub last_stats_print: Instant,
    pub window_active: bool,
}

pub fn hero_target(route: &Route, content_h: f32) -> (f32, Mask) {
    match route {
        Route::Home => (400.0, Mask::Left),
        Route::Game(_) => (420.0, Mask::Left),
        Route::Library => (150.0, Mask::Dim),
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
        let hero = Rc::new(RefCell::new(HeroArt::new("gl", 190.0, 0.5)));
        let mut prev = HeroArt::new("preview", 190.0, 0.5);
        prev.fixed_time = None;
        let profiles = backend.list_profiles();
        let single = profiles.len() == 1;
        let mut this = AppRoot {
            backend,
            focus,
            route: Route::Profiles,
            history: vec![],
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
            preview_art: Rc::new(RefCell::new(prev)),
            covers: Rc::new(RefCell::new(ImageCache::new(420))),
            prefs_gen,
            recent: vec![],
            home_sel: 0,
            home_scroll: gpui::ScrollHandle::new(),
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
                detail_cache: None,
            },
            settings: SettingsState {
                section: Section::Theme,
                search: mk(cx),
                sliders: HashMap::new(),
                hover_key: None,
                new_folder: mk(cx),
                new_profile: mk(cx),
                update_msg: None,
            },
            picker: PickerState { sel: 0, pin: { let mut i = mk(cx); i.masked = true; i }, pin_for: None, error: None },
            game: GameState { args: mk(cx), scroll: gpui::ScrollHandle::new() },
            palette: None,
            palette_usage: HashMap::new(),
            toast: None,
            session_started: None,
            show_stats: cfg!(debug_assertions),
            last_stats_print: Instant::now(),
            window_active: true,
        };
        if single {
            let _ = this.unlock(&profiles[0].id.clone(), None, cx);
        }
        this.start_ticker(window, cx);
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

    pub fn set_pref(&mut self, key: &str, v: Value, cx: &mut Context<Self>) {
        cx.global_mut::<Prefs>().set(key, v.clone());
        let _ = self.backend.setting_set(key, v);
        cx.notify();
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

    pub fn unlock(&mut self, id: &ProfileId, pin: Option<&str>, cx: &mut Context<Self>) -> Result<(), String> {
        match self.backend.unlock_profile(id, pin) {
            Ok(()) => {
                self.profile = self.backend.active_profile();
                let stored = self.backend.settings_all();
                cx.set_global(Prefs::new(stored));
                self.picker.pin.clear();
                self.picker.pin_for = None;
                self.picker.error = None;
                self.refresh_all(cx);
                let start = self.prefs(cx).string("general.start_page");
                let d = self.prefs(cx);
                self.lib.view = ViewMode::from_str(&d.string("library.view"));
                self.lib.filter.sort = SortKey::from_str(&d.string("library.sort"));
                self.lib.filter.include_hidden = d.bool("library.show_hidden");
                self.refresh_library();
                let target = if start == "library" { Route::Library } else { Route::Home };
                self.history.clear();
                self.go(target, cx);
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn lock(&mut self, cx: &mut Context<Self>) {
        self.backend.lock_profile();
        self.profile = None;
        self.history.clear();
        self.picker.pin_for = None;
        self.picker.pin.clear();
        self.picker.error = None;
        self.go(Route::Profiles, cx);
    }

    pub fn refresh_all(&mut self, _cx: &mut Context<Self>) {
        self.recent = self.backend.recent(10);
        if self.selected.is_none() {
            if let Some(r) = self.default_row() {
                self.selected = Some(r);
            }
        }
        self.refresh_library();
    }

    pub fn refresh_library(&mut self) {
        self.lib.rows = self.backend.list_games(&self.lib.filter);
        if self.lib.sel >= self.lib.rows.len() {
            self.lib.sel = self.lib.rows.len().saturating_sub(1);
        }
    }

    // ----- navigation ----------------------------------------------------------------------

    pub fn go(&mut self, route: Route, cx: &mut Context<Self>) {
        if route == self.route {
            return;
        }
        let motion = cx.global::<Prefs>().d.motion;
        self.hero_from = self.hero_h_now;
        self.route_started = Instant::now();
        self.transition_ms = if motion { 220.0 } else { 0.0 };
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
                self.recent = self.backend.recent(10);
                if self.home_sel > self.recent.len() {
                    self.home_sel = 0;
                }
            }
            Route::Library => self.refresh_library(),
            Route::Game(id) => {
                self.detail = self.backend.game_detail(id);
                if let Some(d) = &self.detail {
                    self.game.args.set(&d.launch_options.args);
                }
                if let Some(row) = self.backend.list_games(&GameFilter { include_hidden: true, ..Default::default() }).into_iter().find(|r| &r.id == id) {
                    self.select_game(&row);
                }
            }
            _ => {}
        }
        self.route = route;
        cx.notify();
    }

    pub fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.history.pop() {
            // Avoid re-pushing the page we are leaving.
            let cur = self.route.clone();
            self.go(prev, cx);
            if self.history.last() == Some(&cur) {
                self.history.pop();
            }
        }
    }

    pub fn open_game(&mut self, id: &GameId, cx: &mut Context<Self>) {
        self.go(Route::Game(id.clone()), cx);
        // Re-entering the same game page from itself refreshes the detail.
        self.detail = self.backend.game_detail(id);
    }

    pub fn play(&mut self, id: &GameId, window: &mut Window, cx: &mut Context<Self>) {
        match self.backend.launch(id, None) {
            Ok(()) => {
                self.session_started = Some(Instant::now());
                self.hero.borrow_mut().burst_at(0.16, 0.78, 220);
                let title = self.detail.as_ref().filter(|d| &d.game.id == id).map(|d| d.game.title.clone()).or_else(|| self.selected.as_ref().map(|r| r.title.clone())).unwrap_or_default();
                self.toast(format!("Launched {title}"), cx);
                match self.prefs(cx).string("general.on_play").as_str() {
                    "minimize" => window.minimize_window(),
                    "close" => cx.quit(),
                    _ => {}
                }
            }
            Err(e) => self.toast(format!("Cannot launch: {e}"), cx),
        }
        cx.notify();
    }

    pub fn stop(&mut self, id: &GameId, cx: &mut Context<Self>) {
        let _ = self.backend.stop(id);
        self.session_started = None;
        self.recent = self.backend.recent(10);
        if matches!(self.route, Route::Game(_)) {
            self.detail = self.backend.game_detail(id);
        }
        self.refresh_library();
        self.toast("Game stopped", cx);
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

    /// Runs on the ticker. Returns the delay before the next tick: ~30 fps while the hero
    /// is visible and the window focused, a slow poll otherwise (idle CPU stays near zero).
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Duration {
        let active = window.is_window_active() && window.is_visible();
        if active != self.window_active {
            self.window_active = active;
            cx.notify();
        }
        if let Some((_, at)) = &self.toast {
            if at.elapsed() > Duration::from_millis(2600) {
                self.toast = None;
                cx.notify();
            }
        }
        let d = cx.global::<Prefs>().d;
        let hero_visible = self.hero_h_now > 4.0;
        let preview_visible = matches!(self.route, Route::Settings);
        self.hero.borrow_mut().running = active && hero_visible && d.motion;
        self.preview_art.borrow_mut().running = active && preview_visible && d.motion;
        if !active {
            return Duration::from_millis(250);
        }
        let animating_art = d.motion && (hero_visible || preview_visible);
        if animating_art || self.show_stats {
            cx.notify();
        }
        if d.battery_saver {
            Duration::from_millis(100)
        } else if animating_art || self.show_stats {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(250)
        }
    }

    /// Advance tint and transition animation; returns whether another frame is wanted soon.
    fn animate(&mut self, cx: &App) -> bool {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().min(0.1);
        self.last_tick = now;
        let motion = cx.global::<Prefs>().d.motion;
        let (th, ts) = match (&self.route, &self.selected, &self.profile) {
            (Route::Profiles, _, _) => (self.profiles.get(self.picker.sel).map(|p| p.hue).unwrap_or(self.tint_hue), 0.5),
            (_, Some(r), _) => (r.hue, r.sat.max(0.25)),
            _ => (190.0, 0.5),
        };
        let mut busy = false;
        let k = if motion { 1.0 - (-dt * 9.0).exp() } else { 1.0 };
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
        busy || self.hero.borrow().needs_frames()
    }

    pub fn transition_progress(&self) -> f32 {
        if self.transition_ms <= 0.0 {
            return 1.0;
        }
        (self.route_started.elapsed().as_secs_f32() * 1000.0 / self.transition_ms).clamp(0.0, 1.0)
    }

    // ----- navigation commands (keyboard now, gamepad later) ---------------------------------

    pub fn dispatch_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.palette_nav(nav, window, cx);
            return;
        }
        match nav {
            Nav::Menu => {
                self.open_palette(window, cx);
                return;
            }
            Nav::PagePrev | Nav::PageNext => {
                let order = [Route::Home, Route::Library, Route::Profile, Route::Settings];
                let cur = order.iter().position(|r| r.same_page(&self.route)).unwrap_or(0);
                let n = if nav == Nav::PageNext { (cur + 1) % order.len() } else { (cur + order.len() - 1) % order.len() };
                if !matches!(self.route, Route::Profiles) {
                    self.go(order[n].clone(), cx);
                }
                return;
            }
            _ => {}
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
        let nav = match ks.key.as_str() {
            "up" => Nav::Up,
            "down" => Nav::Down,
            "left" => Nav::Left,
            "right" => Nav::Right,
            "enter" => Nav::Accept,
            "escape" => Nav::Back,
            "pageup" => Nav::PagePrev,
            "pagedown" => Nav::PageNext,
            "p" => Nav::Alt,
            "/" => {
                self.focus_search(window, cx);
                return;
            }
            _ => return,
        };
        self.dispatch_nav(nav, window, cx);
        cx.stop_propagation();
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.route {
            Route::Library => window.focus(&self.lib.query.focus, cx),
            Route::Settings => window.focus(&self.settings.search.focus, cx),
            _ => self.open_palette(window, cx),
        }
    }

    pub fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            return;
        }
        let st = PaletteState::new(cx.focus_handle());
        window.focus(&st.input.focus, cx);
        self.palette = Some(st);
        self.update_palette(cx);
        cx.notify();
    }

    pub fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Key handling shared by text inputs: stops propagation when consumed so global
    /// navigation keys do not fire while typing.
    pub fn input_key(ev: &KeyDownEvent, input: &mut InputState, cx: &mut App) -> InputOutcome {
        if std::env::var("GL_KEYLOG").is_ok() {
            eprintln!("input key {:?}", ev.keystroke);
        }
        let o = input.handle_key(ev);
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
        // Preference changes: drop cached covers (theme/scale may have changed).
        let pg = cx.global::<Prefs>().generation;
        if pg != self.prefs_gen {
            self.prefs_gen = pg;
            self.covers.borrow_mut().clear();
        }
        self.covers.borrow_mut().flush_dead(window);
        let busy = self.animate(cx);
        if busy {
            window.request_animation_frame();
        }
        let t = self.theme(cx);
        let d = cx.global::<Prefs>().d;
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let top_h = if matches!(self.route, Route::Profiles) { 0.0 } else { t.scale * 44.0 };
        let content_h = (vh - top_h).max(0.0);

        // Shared hero layer: height eases between page targets.
        let (target_h, mask) = hero_target(&self.route, content_h);
        let p = ease(self.transition_progress());
        let target_h = if matches!(self.route, Route::Settings) && vw < 900.0 { 0.0 } else { target_h };
        self.hero_h_now = self.hero_from + (target_h - self.hero_from) * p;
        {
            let mut hero = self.hero.borrow_mut();
            hero.set_style(ArtStyle {
                bg: t.bg,
                light: d.light,
                scale: d.art_scale,
                mask,
                motion: d.motion,
                particles: d.particles,
                density: d.density,
                parallax: d.parallax,
            });
            hero.accent = t.accent_rgb;
            match (&self.route, &self.selected) {
                (Route::Profiles, _) => hero.set_game("who", self.tint_hue, 0.5),
                (_, Some(r)) => hero.set_game(r.id.as_str(), r.hue, r.sat.max(0.25)),
                _ => hero.set_game("gl", 190.0, 0.5),
            }
        }
        {
            let mut pv = self.preview_art.borrow_mut();
            pv.set_style(ArtStyle {
                bg: t.bg,
                light: d.light,
                scale: d.art_scale,
                mask: Mask::Left,
                motion: d.motion,
                particles: d.particles,
                density: d.density,
                parallax: d.parallax,
            });
            pv.accent = t.accent_rgb;
            if let Some(r) = &self.selected {
                pv.set_game(r.id.as_str(), r.hue, r.sat.max(0.25));
            }
        }

        let safe = if d.display == crate::style::DisplayMode::Tv { d.tv_safe / 100.0 } else { 0.0 };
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
            .absolute()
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
            .top_0()
            .left_0()
            .w_full()
            .h(px(self.hero_h_now))
            .overflow_hidden()
            .child(hero_canvas(self.hero.clone()))
            // Fade the bottom edge of the layer into the page.
            .child(div().absolute().bottom_0().left_0().w_full().h(px(1.0)).bg(t.border));

        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .child(hero_el)
            .child(div().absolute().size_full().when_safe(safe, vw, content_h).child(page));

        let mut root = div()
            .id("gl-root")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg_hsla())
            .text_color(t.text)
            .font_family(FONT_UI)
            .text_size(t.s(13.0))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_root_key(ev, window, cx)))
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| {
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
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| this.focus_search(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleStats, _, cx| {
                this.show_stats = !this.show_stats;
                cx.notify();
            }));
        if top_h > 0.0 {
            root = root.child(self.render_topbar(&t, window, cx));
        }
        root = root.child(body);

        if self.palette.is_some() {
            root = root.child(self.render_palette(&t, window, cx));
        }
        if let Some((msg, at)) = &self.toast {
            let age = at.elapsed().as_secs_f32();
            let a = (1.0 - ((age - 2.2) / 0.4).clamp(0.0, 1.0)).min((age / 0.15).clamp(0.0, 1.0));
            root = root.child(
                div()
                    .absolute()
                    .bottom(t.s(28.0))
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
        root
    }
}

trait SafeArea: Sized {
    fn when_safe(self, safe: f32, vw: f32, h: f32) -> Self;
}
impl SafeArea for gpui::Div {
    fn when_safe(self, safe: f32, vw: f32, h: f32) -> Self {
        if safe > 0.0 { self.px(px(vw * safe)).py(px(h * safe)) } else { self }
    }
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
        let tabs: [(&str, Route); 4] =
            [("Home", Route::Home), ("Library", Route::Library), ("Profile", Route::Profile), ("Settings", Route::Settings)];
        let running = self.backend.running();
        let running_title = running.as_ref().and_then(|id| {
            self.selected.as_ref().filter(|r| &r.id == id).map(|r| r.title.clone()).or_else(|| self.recent.iter().find(|r| &r.id == id).map(|r| r.title.clone())).or(Some(id.to_string()))
        });
        let hue = self.profile.as_ref().map(|p| p.hue).unwrap_or(190.0);
        let initial = self.profile.as_ref().and_then(|p| p.name.chars().next()).unwrap_or('?').to_uppercase().to_string();
        div()
            .w_full()
            .h(t.s(44.0))
            .flex_none()
            .flex()
            .items_center()
            .gap(t.s(6.0))
            .px(t.s(16.0))
            .bg(rgb_hsla(t.bg, 0.92))
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .font_family(FONT_MONO)
                    .text_size(t.s(15.0))
                    .text_color(t.accent_hi)
                    .mr(t.s(14.0))
                    .child("gl_"),
            )
            .children(tabs.into_iter().enumerate().map(|(i, (label, route))| {
                let sel = self.route.same_page(&route);
                let r = route.clone();
                let b = button(SharedString::from(format!("tab-{i}")), label, BtnKind::Subtle, &t)
                    .h(t.s(28.0))
                    .text_color(if sel { t.text } else { t.dim })
                    .border_b_1()
                    .border_color(if sel { t.accent } else { transparent() })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.go(r.clone(), cx)));
                b
            }))
            .child(div().flex_1())
            .children(running_title.map(|title| {
                let rid = running.clone().unwrap();
                div()
                    .flex()
                    .items_center()
                    .gap(t.s(8.0))
                    .mr(t.s(8.0))
                    .child(div().w(px(6.0)).h(px(6.0)).bg(t.ok))
                    .child(div().font_family(FONT_MONO).text_size(t.s(11.5)).text_color(t.dim).child(SharedString::from(format!("Playing {title}"))))
                    .child(button("top-stop", "Stop", BtnKind::Ghost, &t).h(t.s(24.0)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.stop(&rid, cx))))
            }))
            .child(
                button("top-palette", "Search  Ctrl K", BtnKind::Ghost, &t)
                    .font_family(FONT_MONO)
                    .text_size(t.s(11.5))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_palette(window, cx))),
            )
            .child(
                button("top-profile", initial, BtnKind::Ghost, &t)
                    .w(t.s(32.0))
                    .px(px(0.0))
                    .bg(rgb_hsla(mix_hue(&t, hue), 1.0))
                    .text_color(t.on_accent)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.lock(cx))),
            )
            .into_any_element()
    }

    /// Jump straight to a page (used by `--page` for screenshots and demos).
    pub fn debug_page(&mut self, page: &str, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.profiles.first().map(|p| p.id.clone());
        if page != "picker" && self.profile.is_none() {
            if let Some(id) = first {
                let _ = self.unlock(&id, None, cx);
            }
        }
        self.transition_ms = 0.0;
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
            "settings" | "settings-display" | "settings-theme" | "settings-controller" | "settings-stores" => {
                self.settings.section = match page {
                    "settings-display" => Section::Display,
                    "settings-controller" => Section::Controller,
                    "settings-stores" => Section::Stores,
                    _ => Section::Theme,
                };
                self.go(Route::Settings, cx);
            }
            "palette" => {
                self.open_palette(window, cx);
                if let Some(p) = &mut self.palette {
                    p.input.set("sc");
                }
                self.update_palette(cx);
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

fn mix_hue(t: &Theme, hue: f32) -> gl_art::Rgb {
    gl_art::Palette::for_theme(hue, 0.55, t.light).0[2]
}
