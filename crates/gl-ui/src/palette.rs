//! Command palette: a registry of commands with a context predicate, a small local fuzzy
//! matcher with a recency and frequency boost, and the overlay UI.
//! (A shared searcher from gl-input will replace `fuzzy_score` later.)

use gpui::{
    AnyElement, ClickEvent, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use serde_json::Value;

use crate::{
    app::{AppRoot, Nav, Route},
    backend::{GameFilter, now_unix},
    components::{InputOutcome, InputState, eyebrow, input_box},
    schema::{DEFS, Kind, Section, palette_entries},
    style::{FONT_MONO, Theme, rgb_hsla, transparent},
};

#[derive(Clone, Debug)]
pub enum Action {
    Goto(Route),
    OpenSettingsSection(Section),
    /// Set a preference (None toggles a boolean).
    Pref(&'static str, Option<Value>),
    OpenGame(gl_core::GameId),
    PlaySelected,
    StopRunning,
    Lock,
    ResetPrefs,
    ToggleStats,
    SortBy(crate::backend::SortKey),
    CheckUpdates,
}

#[derive(Clone, Debug)]
pub struct Cmd {
    pub id: String,
    pub title: String,
    pub hint: String,
    pub keywords: String,
    pub action: Action,
    pub score: f32,
}

pub struct PaletteState {
    pub input: InputState,
    pub sel: usize,
    pub results: Vec<Cmd>,
}

impl PaletteState {
    pub fn new(focus: FocusHandle) -> Self {
        Self { input: InputState::new(focus), sel: 0, results: vec![] }
    }
}

/// Subsequence match. Higher is better; None means no match.
pub fn fuzzy_score(query: &str, text: &str) -> Option<f32> {
    if query.is_empty() {
        return Some(0.0);
    }
    let q: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    let tl: Vec<char> = text.to_lowercase().chars().collect();
    let mut qi = 0;
    let mut score = 0.0f32;
    let mut last: Option<usize> = None;
    for (i, c) in tl.iter().enumerate() {
        if qi < q.len() && *c == q[qi] {
            score += 1.0;
            if let Some(l) = last {
                if l + 1 == i {
                    score += 1.5;
                }
            }
            if i == 0 || !tl[i - 1].is_alphanumeric() {
                score += 2.0;
            }
            last = Some(i);
            qi += 1;
        }
    }
    if qi < q.len() {
        return None;
    }
    // Prefer shorter targets and prefix matches.
    score -= tl.len() as f32 * 0.04;
    if text.to_lowercase().starts_with(&query.to_lowercase()) {
        score += 4.0;
    }
    Some(score)
}

impl AppRoot {
    /// The command registry. Predicates are evaluated here against current state.
    pub fn commands(&self, cx: &gpui::App) -> Vec<Cmd> {
        let mut v: Vec<Cmd> = Vec::new();
        let mut add = |id: &str, title: &str, hint: &str, kw: &str, a: Action| {
            v.push(Cmd { id: id.into(), title: title.into(), hint: hint.into(), keywords: kw.into(), action: a, score: 0.0 });
        };
        add("go.home", "Go to Home", "Page", "continue recent", Action::Goto(Route::Home));
        add("go.library", "Go to Library", "Page", "games grid list", Action::Goto(Route::Library));
        add("go.profile", "Go to Profile", "Page", "stats", Action::Goto(Route::Profile));
        add("go.settings", "Go to Settings", "Page", "preferences options", Action::Goto(Route::Settings));
        for s in Section::ALL {
            add(&format!("settings.{s:?}"), &format!("Settings: {}", s.title()), "Settings", "preferences", Action::OpenSettingsSection(s));
        }
        add("profile.lock", "Switch profile (lock)", "Profile", "who's playing logout", Action::Lock);
        add("debug.stats", "Toggle frame stats overlay", "Debug", "fps timing", Action::ToggleStats);
        add("settings.reset", "Reset all settings to defaults", "Settings", "default", Action::ResetPrefs);
        add("updates.check", "Check for updates", "Updates", "version", Action::CheckUpdates);
        if matches!(self.route, Route::Library) {
            for k in crate::backend::SortKey::ALL {
                add(&format!("sort.{k:?}"), &format!("Sort library by {}", k.label().to_lowercase()), "Library", "order", Action::SortBy(k));
            }
        }
        // Context predicates.
        let running = self.backend.running();
        if let Some(sel) = &self.selected {
            if running.is_none() && sel.installed {
                add("game.play", &format!("Play {}", sel.title), "Game", "launch start", Action::PlaySelected);
            }
        }
        if running.is_some() {
            add("game.stop", "Stop running game", "Game", "kill close", Action::StopRunning);
        }
        // Settings from the schema: control, preview and palette entry share one definition.
        for def in DEFS {
            if matches!(def.kind, Kind::Folders) {
                continue;
            }
            for (title, val) in palette_entries(def) {
                v.push(Cmd {
                    id: format!("pref.{}.{}", def.key, title),
                    title,
                    hint: format!("Setting - {}", def.section.title()),
                    keywords: def.keywords.to_string(),
                    action: Action::Pref(def.key, val),
                    score: 0.0,
                });
            }
        }
        // Games.
        let hidden_ok = self.prefs(cx).bool("library.hidden_in_search");
        for r in self.backend.list_games(&GameFilter { include_hidden: hidden_ok, ..Default::default() }) {
            v.push(Cmd {
                id: format!("game.open.{}", r.id),
                title: r.title.clone(),
                hint: format!("Game - {}", r.genres.first().cloned().unwrap_or_default()),
                keywords: r.tags.join(" "),
                action: Action::OpenGame(r.id.clone()),
                score: 0.0,
            });
        }
        v
    }

    pub fn update_palette(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &self.palette else { return };
        let q = p.input.text.trim().to_string();
        let now = now_unix();
        let mut all = self.commands(cx);
        for c in all.iter_mut() {
            let base = if q.is_empty() {
                Some(0.0)
            } else {
                let a = fuzzy_score(&q, &c.title);
                let b = fuzzy_score(&q, &c.keywords).map(|s| s * 0.4);
                match (a, b) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                }
            };
            c.score = base.unwrap_or(f32::MIN);
            if c.score > f32::MIN {
                if let Some((n, last)) = self.palette_usage.get(&c.id) {
                    let age_h = (now - last).max(0) as f32 / 3600.0;
                    c.score += (1.0 + *n as f32).ln() * 1.8 + 3.0 / (1.0 + age_h);
                } else if q.is_empty() && c.hint == "Game" {
                    c.score += 0.5;
                }
            }
        }
        all.retain(|c| c.score > f32::MIN);
        // Empty query: show pages, play, and recently used first.
        if q.is_empty() {
            all.retain(|c| !c.hint.starts_with("Setting - ") && !c.hint.starts_with("Game -") || self.palette_usage.contains_key(&c.id));
        }
        all.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.title.cmp(&b.title)));
        all.truncate(50);
        if let Some(p) = &mut self.palette {
            p.results = all;
            p.sel = p.sel.min(p.results.len().saturating_sub(1));
        }
    }

    pub fn palette_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.palette else { return };
        match nav {
            Nav::Up => p.sel = p.sel.saturating_sub(1),
            Nav::Down => p.sel = (p.sel + 1).min(p.results.len().saturating_sub(1)),
            Nav::Back => {
                self.close_palette(window, cx);
                return;
            }
            Nav::Accept => {
                if let Some(c) = p.results.get(p.sel).cloned() {
                    self.run_command(c, window, cx);
                }
                return;
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn run_command(&mut self, c: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        let e = self.palette_usage.entry(c.id.clone()).or_insert((0, 0));
        e.0 += 1;
        e.1 = now_unix();
        self.close_palette(window, cx);
        match c.action {
            Action::Goto(r) => self.go(r, cx),
            Action::OpenSettingsSection(s) => {
                self.settings.section = s;
                self.go(Route::Settings, cx);
            }
            Action::Pref(key, val) => {
                match val {
                    Some(v) => self.set_pref(key, v, cx),
                    None => self.toggle_pref(key, cx),
                }
                self.settings.hover_key = Some(key);
                self.toast(c.title, cx);
            }
            Action::OpenGame(id) => self.open_game(&id, cx),
            Action::PlaySelected => {
                if let Some(id) = self.selected.as_ref().map(|r| r.id.clone()) {
                    self.play(&id, window, cx);
                }
            }
            Action::StopRunning => {
                if let Some(id) = self.backend.running() {
                    self.stop(&id, cx);
                }
            }
            Action::Lock => self.lock(cx),
            Action::ResetPrefs => {
                cx.global_mut::<crate::style::Prefs>().reset_all();
                self.settings.sliders.clear();
                self.toast("Settings reset", cx);
            }
            Action::ToggleStats => {
                self.show_stats = !self.show_stats;
                cx.notify();
            }
            Action::SortBy(k) => {
                self.lib.filter.sort = k;
                self.refresh_library();
                cx.notify();
            }
            Action::CheckUpdates => {
                let msg = self.backend.check_updates().unwrap_or_else(|e| e.to_string());
                self.settings.update_msg = Some(msg.clone());
                self.toast(msg, cx);
            }
        }
    }

    pub fn render_palette(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let vp = window.viewport_size();
        let panel_w = f32::from(vp.width).min(620.0 * t.scale);
        let Some(p) = &self.palette else { return div().into_any_element() };
        let focused = p.input.focus.is_focused(window);
        let sel = p.sel;
        let rows: Vec<AnyElement> = p
            .results
            .iter()
            .take(10)
            .enumerate()
            .map(|(i, c)| {
                let cmd = c.clone();
                div()
                    .id(SharedString::from(format!("pal-{i}")))
                    .w_full()
                    .h(t.s(34.0))
                    .px(t.s(14.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .bg(if i == sel { t.tinted(0.16) } else { transparent() })
                    .border_l_2()
                    .border_color(if i == sel { t.accent } else { transparent() })
                    .hover(move |s| s.bg(t.tinted(0.10)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.run_command(cmd.clone(), window, cx)))
                    .child(div().overflow_hidden().whitespace_nowrap().child(SharedString::from(c.title.clone())))
                    .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(c.hint.clone())))
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        div()
            .id("palette-scrim")
            .absolute()
            .size_full()
            .bg(t.scrim)
            .flex()
            .items_start()
            .justify_center()
            .pt(t.s(90.0))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_palette(window, cx)))
            .child(
                div()
                    .id("palette-panel")
                    .w(px(panel_w))
                    .h_auto()
                    .max_h(px(f32::from(vp.height) - 140.0))
                    .flex()
                    .flex_col()
                    .bg(t.surface_hsla())
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow(t.glow(0.8))
                    // Swallow clicks inside the panel.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div().p(t.s(10.0)).border_b_1().border_color(t.border).flex().flex_col().gap(t.s(6.0)).child(eyebrow("Command palette", &t)).child(
                            input_box("palette-input", &self.palette.as_ref().unwrap().input, "Type a command or game...", focused, &t).on_key_down(cx.listener(
                                |this, ev: &KeyDownEvent, window, cx| {
                                    let Some(p) = &mut this.palette else { return };
                                    match AppRoot::input_key(ev, &mut p.input, cx) {
                                        InputOutcome::Changed => {
                                            p.sel = 0;
                                            this.update_palette(cx);
                                            cx.notify();
                                        }
                                        InputOutcome::Submit => this.palette_nav(Nav::Accept, window, cx),
                                        InputOutcome::Cancel => this.palette_nav(Nav::Back, window, cx),
                                        InputOutcome::Moved => cx.notify(),
                                        InputOutcome::Ignored => {
                                            let nav = match ev.keystroke.key.as_str() {
                                                "up" => Some(Nav::Up),
                                                "down" => Some(Nav::Down),
                                                _ => None,
                                            };
                                            if let Some(n) = nav {
                                                cx.stop_propagation();
                                                this.palette_nav(n, window, cx);
                                            }
                                        }
                                    }
                                },
                            )),
                        ),
                    )
                    .child(div().flex().flex_col().py(t.s(4.0)).children(rows).when_empty(empty, &t))
                    .child(
                        div()
                            .px(t.s(14.0))
                            .py(t.s(6.0))
                            .border_t_1()
                            .border_color(t.border)
                            .font_family(FONT_MONO)
                            .text_size(t.s(10.5))
                            .text_color(t.faint)
                            .child("Up/Down select   Enter run   Esc close"),
                    ),
            )
            .into_any_element()
    }
}

trait EmptyNote: Sized {
    fn when_empty(self, empty: bool, t: &Theme) -> Self;
}

impl EmptyNote for gpui::Div {
    fn when_empty(self, empty: bool, t: &Theme) -> Self {
        if empty {
            self.child(div().px(t.s(14.0)).py(t.s(10.0)).text_color(t.faint).child("No matches"))
        } else {
            self
        }
    }
}

#[allow(dead_code)]
fn _unused(t: &Theme) -> gpui::Hsla {
    rgb_hsla(t.bg, 1.0)
}
