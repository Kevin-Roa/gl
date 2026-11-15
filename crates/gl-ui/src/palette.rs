//! Command palette on gl-input's `Registry` (commands) and `Searcher` (games).
//!
//! Commands, every setting from the schema (one definition: control, preview and palette
//! entry) and every game are searchable. Match segments are highlighted, recency and
//! frequency boosts persist in the `palette.usage` setting, and hidden games follow
//! `search.exclude_hidden`.

use std::collections::HashMap;

use gl_core::GameId;
use gl_input::{
    commands::{Action, Command, CommandContext, Page, Registry, UsageStats},
    search::{Searcher, Segment, segments},
};
use gpui::{
    AnyElement, ClickEvent, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gl_input::controller::UiAction;
use serde_json::Value;

use crate::{
    app::{AppRoot, Nav, Route},
    backend::{GameFilter, GameRow, SortKey},
    components::{InputOutcome, InputState, eyebrow, input_box},
    schema::{DEFS, Kind, Section, palette_entries},
    style::{FONT_MONO, Theme, transparent},
};

pub const USAGE_KEY: &str = "palette.usage";

/// App state the command definitions depend on.
#[derive(Clone, Debug, Default)]
pub struct CmdInputs {
    /// (id, title) of the selected game when it can be launched.
    pub playable: Option<(String, String)>,
}

/// What running a command does.
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    Navigate(Page),
    Section(Section),
    Launch(GameId),
    OpenGame(GameId),
    Stop,
    SetSetting(String, Value),
    ToggleSetting(String),
    SwitchProfile,
    ToggleTheme,
    ToggleBatterySaver,
    Sync,
    CheckUpdates,
    ResetSettings,
    ToggleStats,
    SortBy(SortKey),
}

fn page_cmd(id: &str, title: &str, page: Page, kw: &[&str], shortcut: &str) -> Command {
    Command::new(id, title, Action::Navigate(page)).group("Page").keywords(kw).shortcut(shortcut)
}

/// The static and context-dependent commands (no games).
pub fn build_registry(inp: &CmdInputs, usage: UsageStats) -> Registry {
    let mut r = Registry::new();
    r.load_usage(usage);
    r.register(page_cmd("nav.home", "Go to Home", Page::Home, &["continue", "recent"], "Ctrl+1"));
    r.register(page_cmd("nav.library", "Go to Library", Page::Library, &["games", "grid", "list"], "Ctrl+2"));
    r.register(page_cmd("nav.profile", "Go to Profile", Page::Profile, &["stats", "playtime"], "Ctrl+3"));
    r.register(page_cmd("nav.settings", "Go to Settings", Page::Settings, &["preferences", "options"], "Ctrl+4"));
    for s in Section::ALL {
        r.register(
            Command::new(format!("settings.{s:?}"), format!("Settings: {}", s.title()), Action::Custom(format!("section:{s:?}")))
                .group("Settings")
                .keywords(&["preferences", "open"]),
        );
    }
    r.register(Command::new("profile.switch", "Switch profile", Action::SwitchProfile).group("Profile").keywords(&["who's playing", "lock", "logout"]));
    r.register(Command::new("sync.run", "Sync library now", Action::Custom("sync".into())).group("Library").keywords(&["refresh", "scan", "stores", "update"]));
    r.register(Command::new("theme.toggle", "Toggle theme", Action::ToggleTheme).group("Appearance").keywords(&["dark", "light", "appearance"]));
    r.register(Command::new("saver.toggle", "Toggle battery saver", Action::Custom("saver.toggle".into())).group("Appearance").keywords(&["power", "low fps"]));
    r.register(Command::new("updates.check", "Check for updates", Action::Custom("updates.check".into())).group("Updates").keywords(&["version"]));
    r.register(Command::new("settings.reset", "Reset all settings to defaults", Action::Custom("settings.reset".into())).group("Settings").keywords(&["default"]));
    r.register(Command::new("debug.stats", "Toggle frame stats overlay", Action::Custom("debug.stats".into())).group("Debug").keywords(&["fps", "timing"]).shortcut("F3"));
    for k in SortKey::ALL {
        r.register(
            Command::new(format!("sort.{k:?}"), format!("Sort library by {}", k.label().to_lowercase()), Action::Custom(format!("sort:{k:?}")))
                .group("Library")
                .keywords(&["order"])
                .enabled_when(|c| c.page == Page::Library),
        );
    }
    if let Some((id, title)) = &inp.playable {
        r.register(
            Command::new("game.play", format!("Play {title}"), Action::LaunchGame(id.clone()))
                .group("Game")
                .keywords(&["launch", "start"])
                .enabled_when(|c| c.has_selected_game && !c.game_running),
        );
    }
    r.register(Command::new("game.stop", "Stop running game", Action::StopGame).group("Game").keywords(&["kill", "close", "quit"]).enabled_when(|c| c.game_running));
    // Settings from the schema: one definition drives the control, preview and these entries.
    for def in DEFS {
        if matches!(def.kind, Kind::Folders) {
            continue;
        }
        for (i, (title, val)) in palette_entries(def).into_iter().enumerate() {
            let value = match &val {
                Some(v) => serde_json::to_string(v).unwrap_or_default(),
                None => "toggle".to_string(),
            };
            r.register(
                Command::new(format!("pref.{}.{i}", def.key), title, Action::SetSetting { key: def.key.to_string(), value })
                    .group(format!("Setting: {}", def.section.title()))
                    .keywords(&[def.keywords, def.label]),
            );
        }
    }
    r
}

/// Interpret a registry action as an app effect.
pub fn to_do(a: &Action) -> Option<Do> {
    Some(match a {
        Action::Navigate(p) => Do::Navigate(*p),
        Action::LaunchGame(id) => Do::Launch(GameId::new(id.clone())),
        Action::StopGame => Do::Stop,
        Action::SwitchProfile => Do::SwitchProfile,
        Action::ToggleTheme => Do::ToggleTheme,
        Action::SetSetting { key, value } => {
            if value == "toggle" {
                Do::ToggleSetting(key.clone())
            } else {
                Do::SetSetting(key.clone(), serde_json::from_str(value).ok()?)
            }
        }
        Action::Custom(c) => match c.as_str() {
            "sync" => Do::Sync,
            "saver.toggle" => Do::ToggleBatterySaver,
            "updates.check" => Do::CheckUpdates,
            "settings.reset" => Do::ResetSettings,
            "debug.stats" => Do::ToggleStats,
            other => {
                if let Some(name) = other.strip_prefix("section:") {
                    Do::Section(Section::ALL.into_iter().find(|s| format!("{s:?}") == name)?)
                } else {
                    let name = other.strip_prefix("sort:")?;
                    Do::SortBy(SortKey::ALL.into_iter().find(|k| format!("{k:?}") == name)?)
                }
            }
        },
    })
}

#[derive(Clone, Debug)]
pub enum HitKind {
    Command(Action),
    Game(GameId),
    /// A tier: entering it lists its children. Holds the full path of the category.
    Category(Vec<String>),
}

#[derive(Clone, Debug)]
pub struct PalHit {
    pub id: String,
    pub title: String,
    pub group: String,
    pub shortcut: Option<String>,
    pub segs: Vec<Segment>,
    pub score: i64,
    pub kind: HitKind,
    pub installed: bool,
    /// Hierarchical location, ending in the entry itself (e.g. Settings / Display / Theme).
    pub path: Vec<String>,
}

/// Where a command lives in the palette hierarchy; the last element is the entry itself.
pub fn cmd_path(id: &str, group: &str, title: &str) -> Vec<String> {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    if id.starts_with("nav.") {
        return v(&["Go to", title.strip_prefix("Go to ").unwrap_or(title)]);
    }
    if id == "settings.reset" {
        return v(&["Settings", title]);
    }
    if id.starts_with("settings.") {
        return v(&["Settings", title.strip_prefix("Settings: ").unwrap_or(title)]);
    }
    if let Some(sec) = group.strip_prefix("Setting: ") {
        return v(&["Settings", sec, title]);
    }
    if group == "Game" {
        return v(&["Current game", title]);
    }
    v(&[group, title])
}

const ROOT_ORDER: [&str; 6] = ["Go to", "Games", "Current game", "Library", "Settings", "Appearance"];

/// Entries of one tier. `path` is the category being browsed (empty for the top level).
pub fn browse(idx: &mut PaletteIndex, path: &[String], ctx: &CommandContext) -> Vec<PalHit> {
    // (path, hit) for every enabled command.
    let cmds: Vec<(Vec<String>, PalHit)> = idx
        .registry
        .search("", ctx, usize::MAX)
        .into_iter()
        .filter_map(|h| {
            let cmd = idx.registry.get(&h.id)?;
            let p = cmd_path(&h.id, &h.group, &h.title);
            Some((
                p.clone(),
                PalHit {
                    segs: vec![Segment { text: h.title.clone(), hit: false }],
                    kind: HitKind::Command(cmd.action.clone()),
                    id: h.id,
                    title: h.title,
                    group: h.group,
                    shortcut: h.shortcut,
                    score: h.score,
                    installed: true,
                    path: p,
                },
            ))
        })
        .collect();
    // Paths that have something below them (a section command is also a category).
    let parents: std::collections::HashSet<Vec<String>> = cmds.iter().flat_map(|(p, _)| (1..p.len()).map(|n| p[..n].to_vec())).collect();
    let mut cats: Vec<(String, usize)> = Vec::new();
    let mut leaves: Vec<PalHit> = Vec::new();
    let mut open: Option<PalHit> = None;
    let mut add_cat = |name: &str, n: usize| match cats.iter_mut().find(|(c, _)| c == name) {
        Some(c) => c.1 += n,
        None => cats.push((name.to_string(), n)),
    };
    for (p, hit) in cmds {
        if p.len() <= path.len() || p[..path.len()] != *path {
            // A command that sits exactly on this category is offered first as its "open" entry.
            if p == path && !path.is_empty() {
                let mut h = hit;
                h.title = format!("Open {}", path.last().unwrap());
                h.segs = vec![Segment { text: h.title.clone(), hit: false }];
                open = Some(h);
            }
            continue;
        }
        if p.len() == path.len() + 1 {
            // A leaf, unless a deeper category shares its name (section command vs its settings).
            if parents.contains(&p) {
                add_cat(&p[path.len()], 0);
            } else {
                leaves.push(hit);
            }
        } else {
            add_cat(&p[path.len()], 1);
        }
    }
    if path.is_empty() {
        if !idx.info.is_empty() {
            add_cat("Games", idx.info.len());
        }
    } else if path.len() == 1 && path[0] == "Games" {
        let mut games: Vec<(String, String, GameId, bool)> = idx
            .info
            .iter()
            .map(|(eid, (gid, _, inst))| (eid.clone(), idx.games.text_of(eid).unwrap_or_default().to_string(), gid.clone(), *inst))
            .map(|(e, t, g, i)| (t.to_lowercase() + "|" + &e, t, g, i))
            .collect();
        games.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, title, gid, installed) in games {
            leaves.push(PalHit {
                id: game_entry_id(&gid),
                segs: vec![Segment { text: title.clone(), hit: false }],
                path: vec!["Games".into(), title.clone()],
                title,
                group: "Game".into(),
                shortcut: None,
                score: 0,
                kind: HitKind::Game(gid),
                installed,
            });
        }
    }
    let rank = |n: &str| ROOT_ORDER.iter().position(|r| *r == n).unwrap_or(ROOT_ORDER.len());
    if path.is_empty() {
        cats.sort_by(|a, b| rank(&a.0).cmp(&rank(&b.0)).then_with(|| a.0.cmp(&b.0)));
    } else {
        cats.sort_by(|a, b| a.0.cmp(&b.0));
    }
    let mut out: Vec<PalHit> = open.into_iter().collect();
    let mut cat_hits: Vec<PalHit> = cats
        .into_iter()
        .map(|(name, n)| {
            let mut full = path.to_vec();
            full.push(name.clone());
            PalHit {
                id: format!("cat:{}", full.join("/")),
                segs: vec![Segment { text: name.clone(), hit: false }],
                title: name,
                group: if n > 0 { format!("{n}") } else { String::new() },
                shortcut: None,
                score: 0,
                kind: HitKind::Category(full.clone()),
                installed: true,
                path: full,
            }
        })
        .collect();
    out.append(&mut cat_hits);
    out.extend(leaves);
    out
}

/// Commands plus a searcher over games.
pub struct PaletteIndex {
    pub registry: Registry,
    pub games: Searcher,
    pub info: HashMap<String, (GameId, String, bool)>,
}

pub fn game_entry_id(id: &GameId) -> String {
    format!("g:{id}")
}

/// Searcher over the games that are allowed in search.
pub fn build_games(rows: &[GameRow], exclude_hidden: bool) -> (Searcher, HashMap<String, (GameId, String, bool)>) {
    let mut s = Searcher::new();
    let mut info = HashMap::new();
    for r in rows.iter().filter(|r| !(exclude_hidden && r.hidden)) {
        let eid = game_entry_id(&r.id);
        let mut kw: Vec<&str> = r.tags.iter().chain(r.genres.iter()).map(String::as_str).collect();
        kw.extend(r.providers.iter().map(String::as_str));
        if r.installed {
            kw.extend(["play", "launch"]);
        }
        s.add(eid.clone(), r.title.clone(), &kw);
        info.insert(eid, (r.id.clone(), r.genres.first().cloned().unwrap_or_default(), r.installed));
    }
    (s, info)
}

/// Rank commands and games for a query. An empty query shows pages and recent history.
pub fn search(idx: &mut PaletteIndex, q: &str, ctx: &CommandContext, limit: usize) -> Vec<PalHit> {
    let q = q.trim();
    let mut hits: Vec<PalHit> = Vec::new();
    for h in idx.registry.search(q, ctx, 400) {
        let boost = idx.registry.usage().boost(&h.id);
        if q.is_empty() && h.group.starts_with("Setting:") && boost == 0 {
            continue;
        }
        let Some(cmd) = idx.registry.get(&h.id) else { continue };
        hits.push(PalHit {
            segs: segments(&h.title, &h.match_indices),
            path: cmd_path(&h.id, &h.group, &h.title),
            kind: HitKind::Command(cmd.action.clone()),
            id: h.id,
            title: h.title,
            group: h.group,
            shortcut: h.shortcut,
            score: h.score,
            installed: true,
        });
        if hits.len() >= limit {
            break;
        }
    }
    idx.games.clear_boosts();
    let boosted: Vec<(String, i64)> =
        idx.registry.usage().records.keys().filter(|k| k.starts_with("g:")).map(|k| (k.clone(), idx.registry.usage().boost(k))).collect();
    for (k, b) in boosted {
        idx.games.set_boost(&k, b);
    }
    for h in idx.games.search(q, limit) {
        if q.is_empty() && h.score <= 0 {
            continue;
        }
        let Some((gid, genre, installed)) = idx.info.get(&h.id) else { continue };
        let title = idx.games.text_of(&h.id).unwrap_or_default().to_string();
        hits.push(PalHit {
            segs: segments(&title, &h.match_indices),
            kind: HitKind::Game(gid.clone()),
            id: h.id.clone(),
            group: if genre.is_empty() { "Game".into() } else { format!("Game - {genre}") },
            shortcut: None,
            score: h.score,
            installed: *installed,
            path: vec!["Games".into(), title.clone()],
            title,
        });
    }
    // Stable: commands first on ties.
    hits.sort_by_key(|h| std::cmp::Reverse(h.score));
    hits.truncate(limit);
    hits
}

pub struct PaletteState {
    pub input: InputState,
    pub sel: usize,
    pub results: Vec<PalHit>,
    /// Category being browsed; empty at the top level. Ignored while a query is typed.
    pub path: Vec<String>,
    pub scroll: gpui::ScrollHandle,
    /// Detail of the highlighted game, cached for the preview card.
    pub preview: Option<(GameId, Option<crate::backend::GameDetail>)>,
    /// When the palette opened; drives the grow-from-search-button animation.
    pub opened: std::time::Instant,
}

/// Width of the centred top-bar search button, the size the palette grows from.
pub fn search_button_w(t: &Theme) -> gpui::Pixels {
    t.s(t.search_button.width())
}

const OPEN_SECS: f32 = 0.18;

impl PaletteState {
    pub fn new(focus: FocusHandle) -> Self {
        Self { input: InputState::new(focus), sel: 0, results: vec![], path: vec![], scroll: gpui::ScrollHandle::new(), preview: None, opened: std::time::Instant::now() }
    }
}

/// The card row for a game, rebuilt from its detail (so `cover()` can draw it).
fn row_of(d: &crate::backend::GameDetail) -> GameRow {
    GameRow {
        id: d.game.id.clone(),
        title: d.game.title.clone(),
        installed: d.installed(),
        providers: d.sources.iter().map(|s| s.provider.0.clone()).collect(),
        playtime_secs: d.playtime_secs(),
        last_played: d.last_played(),
        tags: d.game.tags.clone(),
        genres: d.game.genres.clone(),
        hidden: d.game.hidden,
        rating: d.game.rating,
        year: d.game.release_year,
        hue: d.hue,
        sat: d.sat,
        extra: Default::default(),
    }
}

fn page_of(r: &Route) -> Page {
    match r {
        Route::Profiles | Route::Home => Page::Home,
        Route::Library => Page::Library,
        Route::Game(_) => Page::Game,
        Route::Profile => Page::Profile,
        Route::Settings => Page::Settings,
    }
}

impl AppRoot {
    fn command_context(&self) -> CommandContext {
        CommandContext { page: page_of(&self.route), game_running: self.backend.running().is_some(), has_selected_game: self.selected.is_some() }
    }

    fn rebuild_palette_index(&mut self, cx: &gpui::App) {
        let playable = self.selected.as_ref().filter(|r| r.installed).map(|r| (r.id.to_string(), r.title.clone()));
        let registry = build_registry(&CmdInputs { playable }, self.pal_usage.clone());
        let exclude = self.prefs(cx).bool("search.exclude_hidden");
        let stamp = (self.backend.change_counter(), exclude, self.lib_rev);
        let reuse = self.pal_index.as_ref().is_some_and(|i| i.0 == stamp);
        if reuse {
            if let Some((_, idx)) = &mut self.pal_index {
                idx.registry = registry;
            }
            return;
        }
        let rows = self.games(&GameFilter { include_hidden: true, ..Default::default() });
        let (games, info) = build_games(&rows, exclude);
        self.pal_index = Some((stamp, PaletteIndex { registry, games, info }));
    }

    pub fn update_palette(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &self.palette else { return };
        let q = p.input.text();
        let ctx = self.command_context();
        if self.pal_index.is_none() {
            self.rebuild_palette_index(cx);
        }
        let Some((_, idx)) = &mut self.pal_index else { return };
        let path = self.palette.as_ref().map(|p| p.path.clone()).unwrap_or_default();
        let results = if q.trim().is_empty() { browse(idx, &path, &ctx) } else { search(idx, &q, &ctx, 40) };
        if let Some(p) = &mut self.palette {
            p.results = results;
            p.sel = p.sel.min(p.results.len().saturating_sub(1));
            p.scroll.scroll_to_item(p.sel);
        }
    }

    pub fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() || self.pad.test_mode {
            return;
        }
        self.rebuild_palette_index(cx);
        let st = PaletteState::new(cx.focus_handle());
        window.focus(&st.input.focus, cx);
        self.palette = Some(st);
        self.update_palette(cx);
        cx.notify();
    }

    pub fn palette_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.palette else { return };
        match nav {
            Nav::Up => p.sel = p.sel.saturating_sub(1),
            Nav::Down => p.sel = (p.sel + 1).min(p.results.len().saturating_sub(1)),
            Nav::PagePrev => p.sel = p.sel.saturating_sub(8),
            Nav::PageNext => p.sel = (p.sel + 8).min(p.results.len().saturating_sub(1)),
            Nav::Right => {
                if let Some(HitKind::Category(path)) = p.results.get(p.sel).map(|h| h.kind.clone()) {
                    self.palette_enter(path, cx);
                }
                return;
            }
            Nav::Left => {
                if p.input.text().trim().is_empty() && !p.path.is_empty() {
                    self.palette_up(cx);
                }
                return;
            }
            Nav::Back | Nav::Menu => {
                if nav == Nav::Back && p.input.text().trim().is_empty() && !p.path.is_empty() {
                    self.palette_up(cx);
                } else {
                    self.close_palette(window, cx);
                }
                return;
            }
            Nav::Accept | Nav::Alt => {
                if let Some(h) = p.results.get(p.sel).cloned() {
                    self.run_hit(h, nav == Nav::Alt, window, cx);
                }
                return;
            }
        }
        p.scroll.scroll_to_item(p.sel);
        cx.notify();
    }

    fn palette_enter(&mut self, path: Vec<String>, cx: &mut Context<Self>) {
        let Some(p) = &mut self.palette else { return };
        p.path = path;
        p.sel = 0;
        self.update_palette(cx);
        cx.notify();
    }

    /// Go up one tier, putting the selection back on the category just left.
    fn palette_up(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &mut self.palette else { return };
        let left = p.path.pop();
        p.sel = 0;
        self.update_palette(cx);
        if let (Some(left), Some(p)) = (left, &mut self.palette)
            && let Some(i) = p.results.iter().position(|h| h.title == left)
        {
            p.sel = i;
            p.scroll.scroll_to_item(i);
        }
        cx.notify();
    }

    pub fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn record_palette_use(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some((_, idx)) = &mut self.pal_index {
            idx.registry.record_use(id);
            self.pal_usage = idx.registry.usage().clone();
        } else {
            let mut u = self.pal_usage.clone();
            u.record(id, crate::backend::now_unix().max(0) as u64);
            self.pal_usage = u;
        }
        if let Ok(v) = serde_json::to_value(&self.pal_usage) {
            self.persist_setting(USAGE_KEY, v, cx);
        }
    }

    /// Run a result. `alt` launches a game instead of opening its page.
    pub fn run_hit(&mut self, h: PalHit, alt: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let HitKind::Category(path) = h.kind {
            self.palette_enter(path, cx);
            return;
        }
        self.record_palette_use(&h.id, cx);
        self.close_palette(window, cx);
        match h.kind {
            HitKind::Game(id) => {
                if alt && h.installed {
                    if let Some(row) = self.games(&GameFilter { include_hidden: true, ..Default::default() }).into_iter().find(|r| r.id == id) {
                        self.select_game(&row);
                    }
                    self.play(&id, window, cx);
                } else {
                    self.open_game(&id, cx);
                }
            }
            HitKind::Command(a) => {
                if let Some(d) = to_do(&a) {
                    self.run_do(d, &h.title, window, cx);
                }
            }
            HitKind::Category(_) => {}
        }
    }

    pub fn run_do(&mut self, d: Do, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        match d {
            Do::Navigate(p) => {
                let r = match p {
                    Page::Home => Route::Home,
                    Page::Library => Route::Library,
                    Page::Profile => Route::Profile,
                    Page::Settings => Route::Settings,
                    Page::Game => return,
                };
                self.go(r, cx);
            }
            Do::Section(s) => {
                self.settings.section = s;
                self.settings.search.clear();
                self.go(Route::Settings, cx);
            }
            Do::Launch(id) => self.play(&id, window, cx),
            Do::OpenGame(id) => self.open_game(&id, cx),
            Do::Stop => {
                if let Some(id) = self.backend.running() {
                    self.stop(&id, cx);
                }
            }
            Do::SetSetting(key, v) => {
                self.set_pref(&key, v, cx);
                self.settings.hover_key = crate::schema::find_def(&key).map(|d| d.key);
                self.toast(title.to_string(), cx);
            }
            Do::ToggleSetting(key) => {
                self.toggle_pref(&key, cx);
                self.settings.hover_key = crate::schema::find_def(&key).map(|d| d.key);
                self.toast(title.to_string(), cx);
            }
            Do::SwitchProfile => self.lock(cx),
            Do::ToggleTheme => {
                let light = self.prefs(cx).string("theme.mode") == "light";
                self.set_pref("theme.mode", Value::String(if light { "dark" } else { "light" }.into()), cx);
                self.toast(if light { "Dark theme" } else { "Light theme" }, cx);
            }
            Do::ToggleBatterySaver => {
                let on = self.prefs(cx).d.battery_saver;
                self.set_pref("power.battery_saver", Value::String(if on { "off" } else { "on" }.into()), cx);
                self.toast(if on { "Battery saver off" } else { "Battery saver on" }, cx);
            }
            Do::Sync => self.start_sync(cx),
            Do::CheckUpdates => self.check_updates(cx),
            Do::ResetSettings => {
                cx.global_mut::<crate::style::Prefs>().reset_all();
                self.settings.sliders.clear();
                self.toast("Settings reset", cx);
            }
            Do::ToggleStats => {
                self.show_stats = !self.show_stats;
                cx.notify();
            }
            Do::SortBy(k) => {
                self.lib.filter.sort = k;
                self.refresh_library();
                cx.notify();
            }
        }
    }

    pub fn render_palette(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let vp = window.viewport_size();
        let panel_w = f32::from(vp.width).min(660.0 * t.scale.min(1.3));
        // Preview card for the highlighted game (detail cached per game while the palette is open).
        let hovered_game = self.palette.as_ref().and_then(|p| match p.results.get(p.sel).map(|h| &h.kind) {
            Some(HitKind::Game(id)) => Some(id.clone()),
            _ => None,
        });
        if let Some(gid) = &hovered_game {
            let stale = self.palette.as_ref().is_some_and(|p| p.preview.as_ref().map(|(i, _)| i) != Some(gid));
            if stale {
                let d = self.backend.game_detail(gid);
                if let Some(p) = &mut self.palette {
                    p.preview = Some((gid.clone(), d));
                }
            }
        }
        // Grow out of the centred search button: width, vertical position and opacity ease from
        // the button's box to the panel. Snaps open when Motion is off.
        let motion = cx.global::<crate::style::Prefs>().d.motion;
        let open_k = match (&self.palette, motion) {
            (Some(p), true) => (p.opened.elapsed().as_secs_f32() / OPEN_SECS).min(1.0),
            _ => 1.0,
        };
        let ease = 1.0 - (1.0 - open_k).powi(3);
        if open_k < 1.0 {
            window.request_animation_frame();
        }
        let start_w = f32::from(search_button_w(&t)).min(panel_w);
        let shown_w = start_w + (panel_w - start_w) * ease;
        let bar_mid = f32::from(t.target(44.0)) / 2.0;
        let lift = (1.0 - ease) * (90.0 * t.scale - bar_mid).max(0.0);
        let preview_w = 250.0 * t.scale.min(1.2);
        let room = open_k >= 1.0 && (f32::from(vp.width) - panel_w) / 2.0 > preview_w + 16.0;
        let preview_card: Option<AnyElement> = match (&hovered_game, self.palette.as_ref().and_then(|p| p.preview.as_ref())) {
            (Some(gid), Some((pid, Some(d)))) if room && pid == gid => Some(self.palette_preview(d, preview_w, &t, window, cx)),
            _ => None,
        };
        let Some(p) = &self.palette else { return div().into_any_element() };
        let focused = p.input.focus.is_focused(window);
        let sel = p.sel;
        let row_h = t.target(34.0);
        let searching = !p.input.text().trim().is_empty();
        let crumb = (!searching && !p.path.is_empty()).then(|| p.path.join(" / "));
        let list_max = (row_h * 10.0).min(px(f32::from(vp.height) - 340.0).max(row_h * 3.0));
        let scroll = p.scroll.clone();
        let rows: Vec<AnyElement> = p
            .results
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let hit = c.clone();
                let right = if matches!(c.kind, HitKind::Category(_)) {
                    if c.group.is_empty() { "\u{203a}".to_string() } else { format!("{}  \u{203a}", c.group) }
                } else if searching {
                    let parent = c.path[..c.path.len().saturating_sub(1)].join(" / ");
                    match &c.shortcut {
                        Some(s) => format!("{parent}  {s}"),
                        None => parent,
                    }
                } else {
                    c.shortcut.clone().unwrap_or_default()
                };
                div()
                    .id(SharedString::from(format!("pal-{i}")))
                    .w_full()
                    .h(row_h)
                    .px(t.s(14.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(t.s(10.0))
                    .cursor_pointer()
                    .bg(if i == sel { t.sel_bg(0.16) } else { transparent() })
                    .border_l_2()
                    .border_color(if i == sel { t.sel_rail() } else { transparent() })
                    .hover(move |s| s.bg(t.tinted(0.10)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.run_hit(hit.clone(), false, window, cx)))
                    .child(
                        div().flex().min_w_0().overflow_hidden().whitespace_nowrap().children(c.segs.iter().map(|s| {
                            div().whitespace_nowrap().text_color(if s.hit { t.accent_hi } else { t.text }).child(SharedString::from(s.text.clone()))
                        })),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(FONT_MONO)
                            .text_size(t.s(10.5))
                            .text_color(t.faint)
                            .child(SharedString::from(right)),
                    )
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        let footer = self.hint_bar(
            &[(UiAction::Up, "Select"), (UiAction::Confirm, "Run / open"), (UiAction::Context, "Play game"), (UiAction::Back, "Back / close")],
            &t,
            cx,
        );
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
                    .relative()
                    .children(preview_card.map(|c| div().absolute().top_0().left(px(panel_w + 14.0)).on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(c)))
                    .child(
                div()
                    .id("palette-panel")
                    .w(px(shown_w))
                    .mt(px(-lift))
                    .opacity((open_k * 2.5).min(1.0))
                    .overflow_hidden()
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
                                        InputOutcome::Submit => {
                                            let nav = if ev.keystroke.modifiers.shift { Nav::Alt } else { Nav::Accept };
                                            this.palette_nav(nav, window, cx)
                                        }
                                        InputOutcome::Cancel => this.palette_nav(Nav::Back, window, cx),
                                        InputOutcome::Moved => cx.notify(),
                                        InputOutcome::Ignored => {
                                            let nav = match ev.keystroke.key.as_str() {
                                                "up" => Some(Nav::Up),
                                                "down" => Some(Nav::Down),
                                                "pageup" => Some(Nav::PagePrev),
                                                "pagedown" => Some(Nav::PageNext),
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
                    .children(crumb.map(|c| {
                        div().px(t.s(14.0)).py(t.s(5.0)).border_b_1().border_color(t.border).font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.dim).child(SharedString::from(c))
                    }))
                    .child(
                        div()
                            .id("pal-list")
                            .flex()
                            .flex_col()
                            .py(t.s(4.0))
                            .max_h(list_max)
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .children(rows)
                            .children(empty.then(|| div().px(t.s(14.0)).py(t.s(10.0)).text_color(t.faint).child("No matches"))),
                    )
                    .child(div().px(t.s(14.0)).py(t.s(6.0)).border_t_1().border_color(t.border).child(footer)),
                    ),
            )
            .into_any_element()
    }

    /// Side card for the highlighted game: cover, title, facts and the start of the description.
    fn palette_preview(&self, d: &crate::backend::GameDetail, w: f32, t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let now = crate::backend::now_unix();
        let row = row_of(d);
        let cover_w = (w - 30.0 * t.scale).max(60.0);
        let mut facts: Vec<String> = Vec::new();
        if !d.game.genres.is_empty() {
            facts.push(d.game.genres.iter().take(3).cloned().collect::<Vec<_>>().join(" / "));
        }
        if d.game.release_year.is_some() || d.release_date.is_some() {
            facts.push(d.release_label());
        }
        let summary = d.game.summary.clone().filter(|s| !s.trim().is_empty());
        div()
            .id("palette-preview")
            .w(px(w))
            .flex()
            .flex_col()
            .gap(t.s(8.0))
            .p(t.s(14.0))
            .bg(t.surface_hsla())
            .border_1()
            .border_color(t.border_strong)
            .shadow(t.glow(0.8))
            .child(self.cover(&row, cover_w, &t, window, cx))
            .child(div().text_size(t.s(16.0)).font_weight(gpui::FontWeight::BOLD).child(SharedString::from(d.game.title.clone())))
            .children((!facts.is_empty()).then(|| div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.dim).child(SharedString::from(facts.join("  /  ")))))
            .child(
                div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(format!(
                    "{}  /  {}  /  {}",
                    crate::backend::fmt_hours(d.playtime_secs()),
                    crate::backend::fmt_ago(d.last_played(), now),
                    if d.installed() { "Installed" } else { "Not installed" }
                ))),
            )
            .children(summary.map(|s| div().max_h(t.s(66.0)).overflow_hidden().text_size(t.s(12.0)).text_color(t.dim).line_height(t.s(16.0)).child(SharedString::from(s))))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, title: &str, hidden: bool, installed: bool) -> GameRow {
        GameRow {
            id: GameId::new(id),
            title: title.into(),
            installed,
            providers: vec!["steam".into()],
            playtime_secs: 0,
            last_played: None,
            tags: vec!["indie".into()],
            genres: vec!["Platformer".into()],
            hidden,
            rating: None,
            year: None,
            hue: 100.0,
            sat: 0.5,
            extra: Default::default(),
        }
    }

    fn index(playable: bool, rows: &[GameRow], exclude_hidden: bool, usage: UsageStats) -> PaletteIndex {
        let inp = CmdInputs { playable: playable.then(|| ("celeste".to_string(), "Celeste".to_string())) };
        let (games, info) = build_games(rows, exclude_hidden);
        PaletteIndex { registry: build_registry(&inp, usage), games, info }
    }

    fn ctx(page: Page, running: bool, selected: bool) -> CommandContext {
        CommandContext { page, game_running: running, has_selected_game: selected }
    }

    #[test]
    fn registry_has_navigation_settings_and_schema_entries() {
        let mut i = index(true, &[], true, UsageStats::default());
        let c = ctx(Page::Home, false, true);
        let ids = |q: &str, i: &mut PaletteIndex| search(i, q, &c, 50).into_iter().map(|h| h.id).collect::<Vec<_>>();
        assert!(ids("library", &mut i).contains(&"nav.library".to_string()));
        assert!(ids("offline", &mut i).contains(&"pref.general.offline.0".to_string()));
        assert!(ids("sync", &mut i).contains(&"sync.run".to_string()));
        assert!(ids("switch profile", &mut i).contains(&"profile.switch".to_string()));
        assert!(ids("particles", &mut i).iter().any(|id| id.starts_with("pref.theme.particles")));
        assert!(ids("reduced motion", &mut i).iter().any(|id| id.starts_with("pref.theme.reduced_motion")));
        assert!(ids("battery saver", &mut i).iter().any(|id| id.starts_with("pref.power.battery_saver")));
        assert!(ids("play celeste", &mut i).contains(&"game.play".to_string()));
        // Every non-folder setting has at least one entry.
        for d in DEFS.iter().filter(|d| !matches!(d.kind, Kind::Folders)) {
            assert!(i.registry.get(&format!("pref.{}.0", d.key)).is_some(), "{}", d.key);
        }
    }

    #[test]
    fn context_predicates_gate_commands() {
        let mut i = index(true, &[], true, UsageStats::default());
        let find = |i: &mut PaletteIndex, q: &str, c: &CommandContext, id: &str| search(i, q, c, 80).iter().any(|h| h.id == id);
        assert!(!find(&mut i, "stop", &ctx(Page::Home, false, true), "game.stop"));
        assert!(find(&mut i, "stop", &ctx(Page::Home, true, true), "game.stop"));
        assert!(!find(&mut i, "play", &ctx(Page::Home, true, true), "game.play"));
        assert!(!find(&mut i, "sort title", &ctx(Page::Home, false, true), "sort.Title"));
        assert!(find(&mut i, "sort title", &ctx(Page::Library, false, true), "sort.Title"));
    }

    #[test]
    fn games_are_searchable_with_highlights() {
        let rows = [row("hades", "Hades", false, true), row("celeste", "Celeste", false, false)];
        let mut i = index(false, &rows, true, UsageStats::default());
        let hits = search(&mut i, "hade", &ctx(Page::Home, false, false), 10);
        let g = hits.iter().find(|h| h.id == "g:hades").expect("game hit");
        assert!(matches!(g.kind, HitKind::Game(_)));
        assert!(g.segs.iter().any(|s| s.hit));
        assert_eq!(g.segs.iter().map(|s| s.text.as_str()).collect::<String>(), "Hades");
    }

    #[test]
    fn hidden_games_follow_exclude_setting() {
        let rows = [row("secret", "Secret Game", true, true), row("open", "Open Game", false, true)];
        let c = ctx(Page::Home, false, false);
        // "secret" appears only in this game's title; a common word such as "game" also matches many
        // setting names and could push the game out of the top results as settings are added.
        let mut excl = index(false, &rows, true, UsageStats::default());
        assert!(!search(&mut excl, "secret", &c, 10).iter().any(|h| h.id == "g:secret"));
        let mut incl = index(false, &rows, false, UsageStats::default());
        assert!(search(&mut incl, "secret", &c, 10).iter().any(|h| h.id == "g:secret"));
        // The visible game is found either way.
        assert!(search(&mut excl, "open", &c, 10).iter().any(|h| h.id == "g:open"));
    }

    #[test]
    fn usage_boost_orders_empty_query_and_persists() {
        let mut usage = UsageStats::default();
        usage.record("nav.profile", 1);
        usage.record("nav.profile", 2);
        let json = serde_json::to_value(&usage).unwrap();
        let usage: UsageStats = serde_json::from_value(json).unwrap();
        let mut i = index(false, &[], true, usage);
        let hits = search(&mut i, "", &ctx(Page::Home, false, false), 10);
        assert_eq!(hits[0].id, "nav.profile");
        // Settings stay out of the empty-query list unless used.
        assert!(!hits.iter().any(|h| h.group.starts_with("Setting:")));
    }

    #[test]
    fn recent_games_show_on_empty_query_only_when_used() {
        let rows = [row("hades", "Hades", false, true)];
        let c = ctx(Page::Home, false, false);
        let mut i = index(false, &rows, true, UsageStats::default());
        assert!(!search(&mut i, "", &c, 20).iter().any(|h| h.id == "g:hades"));
        let mut usage = UsageStats::default();
        usage.record("g:hades", 5);
        let mut i = index(false, &rows, true, usage);
        assert!(search(&mut i, "", &c, 20).iter().any(|h| h.id == "g:hades"));
    }

    #[test]
    fn actions_map_to_effects() {
        assert_eq!(to_do(&Action::StopGame), Some(Do::Stop));
        assert_eq!(to_do(&Action::Custom("section:Display".into())), Some(Do::Section(Section::Display)));
        assert_eq!(to_do(&Action::Custom("sort:Year".into())), Some(Do::SortBy(SortKey::Year)));
        assert_eq!(to_do(&Action::Custom("sync".into())), Some(Do::Sync));
        assert_eq!(to_do(&Action::Custom("nope".into())), None);
        let a = Action::SetSetting { key: "theme.mode".into(), value: "\"light\"".into() };
        assert_eq!(to_do(&a), Some(Do::SetSetting("theme.mode".into(), Value::String("light".into()))));
        let t = Action::SetSetting { key: "theme.particles".into(), value: "toggle".into() };
        assert_eq!(to_do(&t), Some(Do::ToggleSetting("theme.particles".into())));
    }

    #[test]
    fn top_level_shows_categories_and_drills_down() {
        let rows = [row("hades", "Hades", false, true)];
        let c = ctx(Page::Home, false, false);
        let mut i = index(false, &rows, true, UsageStats::default());
        let top = browse(&mut i, &[], &c);
        let names: Vec<&str> = top.iter().map(|h| h.title.as_str()).collect();
        assert!(names.contains(&"Settings") && names.contains(&"Go to") && names.contains(&"Games"), "{names:?}");
        assert!(top.iter().all(|h| matches!(h.kind, HitKind::Category(_))));
        let settings = browse(&mut i, &["Settings".to_string()], &c);
        assert!(settings.iter().any(|h| h.title == "Theme" && matches!(h.kind, HitKind::Category(_))));
        let display = browse(&mut i, &["Settings".to_string(), "Theme".to_string()], &c);
        assert_eq!(display[0].title, "Open Theme");
        assert!(display.len() > 1);
        assert!(display.iter().all(|h| h.path.starts_with(&["Settings".to_string(), "Theme".to_string()])));
        let games = browse(&mut i, &["Games".to_string()], &c);
        assert_eq!(games.len(), 1);
        assert!(matches!(games[0].kind, HitKind::Game(_)));
    }

    #[test]
    fn flat_search_carries_full_path() {
        let mut i = index(false, &[], true, UsageStats::default());
        let hits = search(&mut i, "particles", &ctx(Page::Home, false, false), 20);
        let h = hits.iter().find(|h| h.id.starts_with("pref.theme.particles")).expect("hit");
        assert_eq!(h.path.len(), 3);
        assert_eq!(h.path[0], "Settings");
        assert_eq!(h.path[1], h.group.trim_start_matches("Setting: "));
    }
}
