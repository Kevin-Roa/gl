//! Settings > Emulators: a status header plus three views (Systems, Emulators, ROM folders) over the
//! `emu.config` setting (see docs/EMULATORS.md). The reasoning for the layout is in docs/EMULATORS-UX.md.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString,
    Styled, Window, div,
};

use gl_providers::{
    EmuConfig, Emulator, RomFolder,
    emulator::{
        AUTO,
        detect::Detected,
        presets::{PRESETS, preset},
        system_of,
        systems::{SYSTEMS, system_name},
    },
};

use crate::{
    app::AppRoot,
    backend::EmuGame,
    components::{BtnKind, InputOutcome, button, chip, eyebrow, input_box, list_row, segmented, tag},
    input::InputState,
    style::{FONT_MONO, Theme},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Exe,
    Args,
    Cores,
    FolderPath,
    OverrideQuery,
}

/// The three views of the page.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum EmuTab {
    #[default]
    Systems,
    Emulators,
    Folders,
}

impl EmuTab {
    const ALL: [EmuTab; 3] = [EmuTab::Systems, EmuTab::Emulators, EmuTab::Folders];
    fn index(self) -> usize {
        Self::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }
}

/// The emulator being added or edited.
#[derive(Clone, Default)]
pub struct Draft {
    /// `None` while adding.
    pub id: Option<String>,
    pub preset: Option<String>,
    pub systems: Vec<String>,
}

pub struct EmuUi {
    pub detected: Option<Vec<Detected>>,
    pub draft: Option<Draft>,
    pub name: InputState,
    pub exe: InputState,
    pub args: InputState,
    pub cores: InputState,
    pub folder_path: InputState,
    pub folder_system: String,
    pub query: InputState,
    pub ov_game: Option<String>,
    pub tab: EmuTab,
    /// Selected system (Systems view) and emulator (Emulators view).
    pub sel_system: Option<String>,
    pub sel_emu: Option<String>,
    /// Emulators view shows the "add an emulator" picker instead of a detail pane.
    pub picking: bool,
    /// Editor disclosure state: advanced options and the full system picker.
    pub adv: bool,
    pub sys_open: bool,
    /// Folder form: show the full system picker.
    pub fsys_open: bool,
    games: Option<(u64, Vec<EmuGame>)>,
}

impl EmuUi {
    pub fn new(mk: &mut dyn FnMut() -> InputState) -> Self {
        Self {
            detected: None,
            draft: None,
            name: mk(),
            exe: mk(),
            args: mk(),
            cores: mk(),
            folder_path: mk(),
            folder_system: AUTO.into(),
            query: mk(),
            ov_game: None,
            tab: EmuTab::default(),
            sel_system: None,
            sel_emu: None,
            picking: false,
            adv: false,
            sys_open: false,
            fsys_open: false,
            games: None,
        }
    }

    fn field(&mut self, f: Field) -> &mut InputState {
        match f {
            Field::Name => &mut self.name,
            Field::Exe => &mut self.exe,
            Field::Args => &mut self.args,
            Field::Cores => &mut self.cores,
            Field::FolderPath => &mut self.folder_path,
            Field::OverrideQuery => &mut self.query,
        }
    }
}

/// `snes=snes9x_libretro, gba=mgba_libretro` -> map. Unknown systems and empty halves are skipped.
pub fn parse_cores(s: &str) -> std::collections::BTreeMap<String, String> {
    s.split([',', ';', '\n'])
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            let (k, v) = (k.trim().to_lowercase(), v.trim());
            (!k.is_empty() && !v.is_empty() && SYSTEMS.iter().any(|s| s.id == k)).then(|| (k, v.to_string()))
        })
        .collect()
}

pub fn format_cores(m: &std::collections::BTreeMap<String, String>) -> String {
    m.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", ")
}

/// A unique id from a display name: lower-case letters and digits joined by `-`.
pub fn slug_id(name: &str, taken: &[String]) -> String {
    let mut base: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    base = base.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if base.is_empty() {
        base = "emulator".into();
    }
    let mut id = base.clone();
    let mut n = 2;
    while taken.contains(&id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// Count games per system for the summary line, ordered by count.
pub fn system_counts(games: &[EmuGame]) -> Vec<(String, usize)> {
    let mut m: std::collections::BTreeMap<&str, usize> = Default::default();
    for g in games {
        *m.entry(g.system.as_str()).or_default() += 1;
    }
    let mut v: Vec<(String, usize)> = m.into_iter().map(|(k, n)| (system_name(k), n)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

/// Whether an emulator can be started as configured.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EmuHealth {
    Ready,
    /// No program path yet.
    NoProgram,
    /// An absolute path that does not exist.
    ProgramMissing,
    /// Nothing selected to run.
    NoSystems,
}

pub fn emu_health(e: &Emulator) -> EmuHealth {
    if e.exe.as_os_str().is_empty() {
        EmuHealth::NoProgram
    } else if e.exe.is_absolute() && !e.exe.exists() {
        EmuHealth::ProgramMissing
    } else if e.systems.is_empty() {
        EmuHealth::NoSystems
    } else {
        EmuHealth::Ready
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SysState {
    /// Games or folders exist but nothing can run them.
    NoEmulator,
    /// The assigned emulator cannot start.
    Broken,
    /// A folder is set but no games were found.
    NoGames,
    Ready,
}

#[derive(Clone, Debug)]
pub struct SysRow {
    pub id: &'static str,
    pub name: &'static str,
    pub games: usize,
    pub folders: usize,
    /// Display name of the emulator that handles the system, and how many could.
    pub emulator: Option<String>,
    pub emulator_id: Option<String>,
    pub candidates: usize,
    pub state: SysState,
}

impl SysRow {
    fn is_problem(&self) -> bool {
        matches!(self.state, SysState::NoEmulator | SysState::Broken)
    }
}

/// Systems that have games or a ROM folder, problems first, then by game count.
pub fn system_rows(cfg: &EmuConfig, games: &[EmuGame]) -> Vec<SysRow> {
    let mut rows: Vec<SysRow> = SYSTEMS
        .iter()
        .filter_map(|s| {
            let n = games.iter().filter(|g| g.system == s.id).count();
            let folders = cfg.folders.iter().filter(|f| f.system == s.id).count();
            if n == 0 && folders == 0 {
                return None;
            }
            let em = cfg.pick_emulator("", s.id, None);
            let state = match em {
                None => SysState::NoEmulator,
                Some(e) if emu_health(e) != EmuHealth::Ready => SysState::Broken,
                Some(_) if n == 0 => SysState::NoGames,
                Some(_) => SysState::Ready,
            };
            Some(SysRow {
                id: s.id,
                name: s.name,
                games: n,
                folders,
                emulator: em.map(|e| e.name.clone()),
                emulator_id: em.map(|e| e.id.clone()),
                candidates: cfg.candidates(s.id).len(),
                state,
            })
        })
        .collect();
    rows.sort_by(|a, b| b.is_problem().cmp(&a.is_problem()).then(b.games.cmp(&a.games)).then(a.name.cmp(b.name)));
    rows
}

/// Things that need fixing, as short sentences for the header.
pub fn problems(cfg: &EmuConfig, rows: &[SysRow]) -> Vec<String> {
    let mut v = Vec::new();
    let none: Vec<&str> = rows.iter().filter(|r| r.state == SysState::NoEmulator).map(|r| r.name).collect();
    if !none.is_empty() {
        v.push(format!("No emulator is set up for {}.", none.join(", ")));
    }
    for e in &cfg.emulators {
        match emu_health(e) {
            EmuHealth::ProgramMissing => v.push(format!("{} was not found at its saved path.", e.name)),
            EmuHealth::NoProgram => v.push(format!("{} has no program path yet.", e.name)),
            _ => {}
        }
    }
    let missing = cfg.folders.iter().filter(|f| !f.path.exists()).count();
    if missing > 0 {
        v.push(format!("{missing} ROM folder{} could not be found.", if missing == 1 { "" } else { "s" }));
    }
    v
}

fn row() -> gpui::Div {
    div().flex()
}

fn line(t: &Theme) -> gpui::Div {
    row().items_center().gap(t.s(12.0)).px(t.s(14.0)).py(t.s(10.0)).border_b_1().border_color(t.border)
}

fn note(s: impl Into<String>, t: &Theme) -> gpui::Div {
    div().py(t.s(8.0)).text_size(t.s(12.0)).text_color(t.dim).child(SharedString::from(s.into()))
}

/// Status dot plus word (colour is never the only signal).
fn badge(text: impl Into<String>, color: Hsla, t: &Theme) -> AnyElement {
    row()
        .items_center()
        .gap(t.s(5.0))
        .flex_none()
        .child(div().size(t.s(7.0)).rounded_full().bg(color))
        .child(div().text_size(t.s(11.5)).text_color(color).child(SharedString::from(text.into())))
        .into_any_element()
}

fn health_badge(h: EmuHealth, t: &Theme) -> AnyElement {
    match h {
        EmuHealth::Ready => badge("Ready", t.ok, t),
        EmuHealth::ProgramMissing => badge("Program missing", t.danger, t),
        EmuHealth::NoProgram => badge("Not set up", t.danger, t),
        EmuHealth::NoSystems => badge("No systems", t.danger, t),
    }
}

fn sys_badge(s: SysState, t: &Theme) -> AnyElement {
    match s {
        SysState::Ready => badge("Ready", t.ok, t),
        SysState::NoEmulator => badge("No emulator", t.danger, t),
        SysState::Broken => badge("Emulator broken", t.danger, t),
        SysState::NoGames => badge("No games yet", t.faint, t),
    }
}

fn label(s: &str, t: &Theme) -> gpui::Div {
    div().text_size(t.s(12.0)).text_color(t.faint).child(SharedString::from(s.to_string()))
}

fn heading(title: &str, t: &Theme) -> gpui::Div {
    div().text_size(t.s(17.0)).font_weight(FontWeight::SEMIBOLD).child(SharedString::from(title.to_string()))
}

fn panel(t: &Theme) -> gpui::Div {
    div().flex().flex_col().gap(t.s(10.0)).p(t.s(14.0)).border_1().border_color(t.border)
}

fn mono_path(p: &std::path::Path, t: &Theme) -> gpui::Div {
    div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.faint).overflow_hidden().child(SharedString::from(p.to_string_lossy().into_owned()))
}

impl AppRoot {
    fn emu_games(&mut self) -> Vec<EmuGame> {
        let counter = self.backend.change_counter();
        match &self.settings.emu.games {
            Some((c, g)) if *c == counter => g.clone(),
            _ => {
                let g = self.backend.emu_games();
                self.settings.emu.games = Some((counter, g.clone()));
                g
            }
        }
    }

    /// Save the config. `rescan` also starts a library sync (needed when folders or emulators changed).
    fn emu_commit(&mut self, mut cfg: EmuConfig, rescan: bool, cx: &mut Context<Self>) {
        cfg.sanitize();
        if let Err(e) = self.backend.emu_set_config(&cfg) {
            self.toast(e.to_string(), cx);
            return;
        }
        if rescan {
            if self.syncing {
                self.backend.sync();
            } else {
                self.start_sync(cx);
            }
        }
        cx.notify();
    }

    fn emu_begin(&mut self, d: Draft, e: Option<&Emulator>, window: &mut Window, cx: &mut Context<Self>) {
        let ui = &mut self.settings.emu;
        ui.name.set(e.map(|e| e.name.as_str()).unwrap_or(""));
        ui.exe.set(e.map(|e| e.exe.to_string_lossy().into_owned()).as_deref().unwrap_or(""));
        ui.args.set(e.map(|e| e.args.as_str()).unwrap_or("\"{rom}\""));
        ui.cores.set(&e.map(|e| format_cores(&e.cores)).unwrap_or_default());
        ui.adv = d.preset.is_none();
        ui.sys_open = d.systems.is_empty();
        ui.tab = EmuTab::Emulators;
        ui.picking = false;
        ui.sel_emu = d.id.clone();
        ui.draft = Some(d);
        window.focus(&ui.exe.focus, cx);
        cx.notify();
    }

    /// Start adding an emulator from a preset (exe filled in when detected).
    fn emu_begin_preset(&mut self, pid: &str, exe: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = preset(pid) else { return };
        let e = Emulator::from_preset(p, exe);
        let d = Draft { id: None, preset: Some(pid.into()), systems: e.systems.clone() };
        self.emu_begin(d, Some(&e), window, cx);
    }

    fn emu_save_draft(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.settings.emu.draft.clone() else { return };
        let ui = &self.settings.emu;
        let name = ui.name.text().trim().to_string();
        let exe = ui.exe.text().trim().to_string();
        if name.is_empty() || exe.is_empty() {
            self.toast("Give the emulator a name and the path to its program", cx);
            return;
        }
        if d.systems.is_empty() {
            self.toast("Pick at least one system this emulator runs", cx);
            return;
        }
        let mut cfg = self.backend.emu_config();
        let taken: Vec<String> = cfg.emulators.iter().filter(|e| Some(&e.id) != d.id.as_ref()).map(|e| e.id.clone()).collect();
        let id = d.id.clone().unwrap_or_else(|| slug_id(&name, &taken));
        let em = Emulator {
            id: id.clone(),
            name,
            preset: d.preset.clone(),
            exe: exe.into(),
            args: ui.args.text().trim().to_string(),
            system_args: cfg.emulator(&id).map(|e| e.system_args.clone()).unwrap_or_default(),
            systems: d.systems.clone(),
            cores: parse_cores(&ui.cores.text()),
        };
        match cfg.emulators.iter_mut().find(|e| e.id == id) {
            Some(slot) => *slot = em,
            None => cfg.emulators.push(em),
        }
        self.settings.emu.draft = None;
        self.settings.emu.sel_emu = Some(id);
        self.emu_commit(cfg, true, cx);
        self.toast("Emulator saved", cx);
    }

    fn emu_add_folder(&mut self, cx: &mut Context<Self>) {
        let path = self.settings.emu.folder_path.text().trim().to_string();
        if path.is_empty() {
            self.toast("Type or paste the ROM folder path first", cx);
            return;
        }
        let mut cfg = self.backend.emu_config();
        let system = self.settings.emu.folder_system.clone();
        cfg.folders.push(RomFolder { path: path.into(), system, ..Default::default() });
        self.settings.emu.folder_path.clear();
        self.emu_commit(cfg, true, cx);
    }

    fn emu_submit(&mut self, f: Field, cx: &mut Context<Self>) {
        match f {
            Field::FolderPath => self.emu_add_folder(cx),
            Field::Name | Field::Exe | Field::Args | Field::Cores => self.emu_save_draft(cx),
            Field::OverrideQuery => {}
        }
    }

    fn emu_input(&mut self, f: Field, id: &'static str, placeholder: &'static str, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let focused = self.settings.emu.field(f).focus.is_focused(window);
        let el = input_box(id, self.settings.emu.field(f), placeholder, focused, t).on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
            match AppRoot::input_key(ev, this.settings.emu.field(f), cx) {
                InputOutcome::Submit => this.emu_submit(f, cx),
                InputOutcome::Cancel => window.focus(&this.focus, cx),
                _ => {}
            }
            cx.notify();
        }));
        div().w_full().child(el).into_any_element()
    }

    fn ask_remove_emulator(&mut self, id: &str, cx: &mut Context<Self>) {
        let cfg = self.backend.emu_config();
        let name = cfg.emulator(id).map(|e| e.name.clone()).unwrap_or_else(|| id.to_string());
        self.ask_confirm(
            "Remove emulator?",
            format!("\u{201C}{name}\u{201D} will be removed from gl. Its ROM folders and games stay on disk; the games leave your library until you set an emulator up again."),
            "Remove",
            crate::pages::ConfirmAction::Emulator(id.to_string()),
            cx,
        );
    }

    pub(crate) fn emu_remove(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut cfg = self.backend.emu_config();
        cfg.emulators.retain(|e| e.id != id);
        if self.settings.emu.sel_emu.as_deref() == Some(id) {
            self.settings.emu.sel_emu = None;
        }
        self.emu_commit(cfg, true, cx);
    }

    pub fn emulators_pane(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let cfg = self.backend.emu_config();
        let games = self.emu_games();
        if self.settings.emu.detected.is_none() {
            self.settings.emu.detected = Some(self.backend.emu_detect());
        }
        let detected = self.settings.emu.detected.clone().unwrap_or_default();
        let rows = system_rows(&cfg, &games);

        let header = self.emu_header(&cfg, &games, &rows, &detected, &t, cx);
        let tabs = {
            let h = cx.entity();
            div().px(t.s(14.0)).py(t.s(10.0)).child(segmented("emu-tab", &["Systems", "Emulators", "ROM folders"], self.settings.emu.tab.index(), &t, move |i, _, cx| {
                h.update(cx, |this, cx| {
                    this.settings.emu.tab = EmuTab::ALL[i];
                    cx.notify();
                })
            }))
        };
        let body = match self.settings.emu.tab {
            EmuTab::Systems => self.emu_systems_view(&cfg, &games, &rows, &detected, &t, window, cx),
            EmuTab::Emulators => self.emu_emulators_view(&cfg, &rows, &detected, &t, window, cx),
            EmuTab::Folders => self.emu_folders_view(&cfg, &games, &t, window, cx),
        };
        div().flex().flex_col().child(header).child(tabs).child(body).into_any_element()
    }

    // ---- header -----------------------------------------------------------------------------

    fn emu_header(&mut self, cfg: &EmuConfig, games: &[EmuGame], rows: &[SysRow], detected: &[Detected], t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let mut out = div().flex().flex_col().gap(t.s(8.0)).px(t.s(14.0)).py(t.s(12.0)).border_b_1().border_color(t.border);

        if cfg.emulators.is_empty() && cfg.folders.is_empty() {
            // Empty state: a three step checklist with the first step as the primary action.
            let first = detected.iter().find(|d| cfg.emulator(&d.preset_id).is_none()).cloned();
            let primary = match first {
                Some(d) => {
                    let (pid, exe) = (d.preset_id.clone(), d.exe.clone());
                    button("emu-start-det", format!("Add {}", d.name), BtnKind::Primary, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let Some(p) = preset(&pid) else { return };
                        let mut cfg = this.backend.emu_config();
                        cfg.emulators.push(Emulator::from_preset(p, exe.clone()));
                        this.emu_commit(cfg, true, cx);
                    }))
                }
                None => button("emu-start-add", "Add an emulator", BtnKind::Primary, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.settings.emu.tab = EmuTab::Emulators;
                    this.settings.emu.picking = true;
                    this.settings.emu.sel_emu = None;
                    cx.notify();
                })),
            };
            return out
                .child(heading("Play ROMs through emulators", &t))
                .child(div().text_size(t.s(12.5)).text_color(t.dim).child("gl scans your ROM folders, turns file names into titles, and starts each game with the emulator for its system."))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(t.s(3.0))
                        .text_size(t.s(12.5))
                        .child("1. Add an emulator (installed ones are found automatically).")
                        .child("2. Add the folder that holds your ROMs.")
                        .child("3. Games appear in your library after the scan."),
                )
                .child(
                    row().gap(t.s(8.0)).child(primary).child(button("emu-start-folder", "Add a ROM folder", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.settings.emu.tab = EmuTab::Folders;
                        cx.notify();
                    }))),
                )
                .into_any_element();
        }

        let ready = cfg.emulators.iter().filter(|e| emu_health(e) == EmuHealth::Ready).count();
        let summary = if games.is_empty() {
            format!("No ROM games yet. {} emulator{} ready.", ready, if ready == 1 { "" } else { "s" })
        } else {
            let systems = system_counts(games).len();
            format!(
                "{} ROM game{} on {} system{}. {} of {} emulator{} ready.",
                games.len(),
                if games.len() == 1 { "" } else { "s" },
                systems,
                if systems == 1 { "" } else { "s" },
                ready,
                cfg.emulators.len(),
                if cfg.emulators.len() == 1 { "" } else { "s" }
            )
        };
        out = out.child(
            row()
                .items_center()
                .gap(t.s(12.0))
                .child(div().flex_1().min_w_0().text_size(t.s(13.0)).child(SharedString::from(summary)))
                .child(button("emu-rescan", if self.syncing { "Scanning..." } else { "Rescan ROMs" }, BtnKind::Primary, &t).disabled(self.syncing).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start_sync(cx)))),
        );
        let mut issues = problems(cfg, rows);
        if cfg.emulators.is_empty() {
            issues.push("Add an emulator so your ROM folders can launch games.".into());
        } else if cfg.folders.is_empty() {
            issues.push("Add the folder that holds your ROMs (ROM folders tab).".into());
        } else if games.is_empty() && !self.syncing {
            issues.push("The folders contain no recognised ROMs. Check the system chosen for each folder, or use Auto.".into());
        }
        for s in issues {
            out = out.child(badge(s, t.danger, &t));
        }
        out.into_any_element()
    }

    // ---- systems view -----------------------------------------------------------------------

    fn emu_systems_view(&mut self, cfg: &EmuConfig, games: &[EmuGame], rows: &[SysRow], detected: &[Detected], t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let mut out = div().flex().flex_col();
        if rows.is_empty() {
            out = out.child(div().px(t.s(14.0)).child(note("No systems yet. Systems appear here once a ROM folder with a chosen system exists or games are found.", &t)));
        } else {
            let sel = self.settings.emu.sel_system.clone().filter(|s| rows.iter().any(|r| r.id == s)).unwrap_or_else(|| rows[0].id.to_string());
            let mut master = div().w(t.s(250.0)).flex_none().flex().flex_col();
            for r in rows {
                let sid = r.id;
                let sub = match (&r.emulator, r.games) {
                    (Some(e), n) => format!("{n} game{} · {e}", if n == 1 { "" } else { "s" }),
                    (None, n) => format!("{n} game{} · no emulator", if n == 1 { "" } else { "s" }),
                };
                master = master.child(
                    list_row(SharedString::from(format!("emu-sys-row-{sid}")), sel == sid, &t)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(t.s(2.0))
                                .py(t.s(4.0))
                                .child(div().text_size(t.s(13.0)).child(SharedString::from(r.name)))
                                .child(div().text_size(t.s(11.0)).text_color(t.dim).child(SharedString::from(sub)))
                                .child(sys_badge(r.state, &t)),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.settings.emu.sel_system = Some(sid.to_string());
                            cx.notify();
                        })),
                );
            }
            let row_sel = rows.iter().find(|r| r.id == sel).unwrap_or(&rows[0]).clone();
            let detail = self.emu_system_detail(cfg, &row_sel, detected, &t, cx);
            out = out.child(row().items_start().gap(t.s(16.0)).px(t.s(14.0)).child(master).child(div().flex_1().min_w_0().child(detail)));
        }
        out.child(self.emu_overrides(cfg, games, &t, window, cx)).into_any_element()
    }

    fn emu_system_detail(&mut self, cfg: &EmuConfig, r: &SysRow, detected: &[Detected], t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let sid = r.id;
        let mut p = panel(&t).child(row().items_center().gap(t.s(10.0)).child(heading(r.name, &t)).child(sys_badge(r.state, &t))).child(note(
            format!(
                "{} game{} found in {} ROM folder{} set to this system.",
                r.games,
                if r.games == 1 { "" } else { "s" },
                r.folders,
                if r.folders == 1 { "" } else { "s" }
            ),
            &t,
        ));

        // Who runs it.
        let cands = cfg.candidates(sid);
        p = p.child(eyebrow("Handled by", &t));
        if cands.is_empty() {
            p = p.child(note("No emulator you added can run this system. Add one:", &t));
            let options: Vec<_> = PRESETS.iter().filter(|pr| pr.systems.contains(&sid) && cfg.emulator(pr.id).is_none()).collect();
            if options.is_empty() {
                p = p.child(note("None of the built-in presets cover this system. Add a custom emulator in the Emulators tab.", &t));
            }
            p = p.child(row().flex_wrap().gap(t.s(6.0)).children(options.into_iter().map(|pr| {
                let pid = pr.id;
                let exe = detected.iter().find(|d| d.preset_id == pid).map(|d| d.exe.clone());
                let found = exe.is_some();
                chip(SharedString::from(format!("emu-sys-add-{pid}")), if found { format!("{} (found)", pr.name) } else { pr.name.to_string() }, found, &t).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.emu_begin_preset(pid, exe.clone().unwrap_or_default(), window, cx);
                }))
            })));
        } else {
            let cur = r.emulator_id.clone();
            p = p.child(row().flex_wrap().gap(t.s(6.0)).children(cands.iter().map(|e| {
                let eid = e.id.clone();
                let active = cur.as_deref() == Some(e.id.as_str());
                chip(SharedString::from(format!("emu-def-{sid}-{eid}")), e.name.clone(), active, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let mut cfg = this.backend.emu_config();
                    cfg.defaults.insert(sid.to_string(), eid.clone());
                    this.emu_commit(cfg, false, cx);
                }))
            })));
            p = p.child(note(
                if cands.len() > 1 { "Several emulators can run this system. The highlighted one is the default; a game can still override it below." } else { "This is the only emulator that can run this system." },
                &t,
            ));
            if r.state == SysState::Broken {
                if let Some(id) = r.emulator_id.clone() {
                    p = p.child(row().child(button("emu-sys-fix", "Fix this emulator", BtnKind::Primary, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.settings.emu.tab = EmuTab::Emulators;
                        this.settings.emu.sel_emu = Some(id.clone());
                        this.settings.emu.picking = false;
                        cx.notify();
                    }))));
                }
            }
        }

        // Folders.
        let folders: Vec<&RomFolder> = cfg.folders.iter().filter(|f| f.system == sid).collect();
        p = p.child(eyebrow("ROM folders", &t));
        if folders.is_empty() {
            p = p.child(note("These games come from Auto-detect folders. Add a folder set to this system in the ROM folders tab to scan it directly.", &t));
        }
        for f in folders {
            p = p.child(row().items_center().gap(t.s(8.0)).child(div().flex_1().min_w_0().child(mono_path(&f.path, &t))).children((!f.path.exists()).then(|| badge("Folder missing", t.danger, &t))));
        }
        p.into_any_element()
    }

    // ---- emulators view ---------------------------------------------------------------------

    fn emu_emulators_view(&mut self, cfg: &EmuConfig, rows: &[SysRow], detected: &[Detected], t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let ui = &self.settings.emu;
        let sel = ui.sel_emu.clone().filter(|s| cfg.emulator(s).is_some()).or_else(|| (!ui.picking && ui.draft.is_none()).then(|| cfg.emulators.first().map(|e| e.id.clone())).flatten());

        let mut master = div().w(t.s(250.0)).flex_none().flex().flex_col();
        for e in &cfg.emulators {
            let eid = e.id.clone();
            master = master.child(
                list_row(SharedString::from(format!("emu-row-{eid}")), sel.as_deref() == Some(e.id.as_str()) && self.settings.emu.draft.is_none(), &t)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(t.s(2.0))
                            .py(t.s(4.0))
                            .child(div().text_size(t.s(13.0)).child(SharedString::from(e.name.clone())))
                            .child(health_badge(emu_health(e), &t)),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.settings.emu.sel_emu = Some(eid.clone());
                        this.settings.emu.picking = false;
                        this.settings.emu.draft = None;
                        cx.notify();
                    })),
            );
        }
        if cfg.emulators.is_empty() {
            master = master.child(note("No emulators yet.", &t).px(t.s(12.0)));
        }

        // Found on disk but not added.
        let found: Vec<&Detected> = detected.iter().filter(|d| cfg.emulator(&d.preset_id).is_none()).collect();
        if !found.is_empty() {
            master = master.child(div().px(t.s(12.0)).pt(t.s(14.0)).pb(t.s(4.0)).child(eyebrow("Found on this computer", &t)));
            for d in found {
                let (pid, exe) = (d.preset_id.clone(), d.exe.clone());
                master = master.child(
                    row()
                        .items_center()
                        .gap(t.s(8.0))
                        .px(t.s(12.0))
                        .py(t.s(4.0))
                        .child(div().flex_1().min_w_0().text_size(t.s(13.0)).child(SharedString::from(d.name.clone())))
                        .child(button(SharedString::from(format!("emu-det-{pid}")), "Add", BtnKind::Ghost, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let Some(p) = preset(&pid) else { return };
                            let mut cfg = this.backend.emu_config();
                            cfg.emulators.push(Emulator::from_preset(p, exe.clone()));
                            this.settings.emu.sel_emu = Some(pid.clone());
                            this.emu_commit(cfg, true, cx);
                        }))),
                );
            }
        }
        master = master.child(
            row()
                .gap(t.s(6.0))
                .px(t.s(12.0))
                .pt(t.s(12.0))
                .child(button("emu-add", "Add emulator", BtnKind::Primary, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.settings.emu.picking = true;
                    this.settings.emu.draft = None;
                    cx.notify();
                })))
                .child(button("emu-redetect", "Look again", BtnKind::Subtle, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.settings.emu.detected = None;
                    cx.notify();
                }))),
        );

        let detail = if let Some(d) = self.settings.emu.draft.clone() {
            self.emu_editor(&d, &t, window, cx)
        } else if let Some(e) = sel.as_deref().and_then(|s| cfg.emulator(s)).filter(|_| !self.settings.emu.picking) {
            self.emu_detail(cfg, e, rows, &t, cx)
        } else {
            self.emu_picker(cfg, detected, &t, cx)
        };
        row().items_start().gap(t.s(16.0)).px(t.s(14.0)).pb(t.s(14.0)).child(master).child(div().flex_1().min_w_0().child(detail)).into_any_element()
    }

    fn emu_detail(&mut self, cfg: &EmuConfig, e: &Emulator, rows: &[SysRow], t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let health = emu_health(e);
        let (eid, eid2) = (e.id.clone(), e.id.clone());
        let mut p = panel(&t)
            .child(row().items_center().gap(t.s(10.0)).child(heading(&e.name, &t)).child(health_badge(health, &t)))
            .child(div().flex().flex_col().gap(t.s(3.0)).child(label("Program", &t)).child(mono_path(&e.exe, &t)));
        match health {
            EmuHealth::ProgramMissing => p = p.child(note("The program is not at this path any more (moved, uninstalled, or on a drive that is not connected). Edit it to point at the new location.", &t)),
            EmuHealth::NoProgram => p = p.child(note("Set the path to the emulator's program to use it.", &t)),
            EmuHealth::NoSystems => p = p.child(note("Pick at least one system this emulator runs.", &t)),
            EmuHealth::Ready => {}
        }

        let handles: Vec<&str> = e.systems.iter().map(|s| s.as_str()).filter(|s| cfg.pick_emulator("", s, None).is_some_and(|x| x.id == e.id)).collect();
        let others: Vec<&str> = e.systems.iter().map(|s| s.as_str()).filter(|s| !handles.contains(s)).collect();
        p = p.child(eyebrow("Handles now", &t));
        if handles.is_empty() {
            p = p.child(note("No system uses this emulator by default.", &t));
        } else {
            p = p.child(row().flex_wrap().gap(t.s(6.0)).children(handles.iter().map(|s| {
                let games = rows.iter().find(|r| r.id == *s).map(|r| r.games).unwrap_or(0);
                tag(if games > 0 { format!("{} · {games}", system_name(s)) } else { system_name(s) }, &t)
            })));
        }
        if !others.is_empty() {
            p = p.child(eyebrow("Can also run", &t)).child(row().flex_wrap().gap(t.s(6.0)).children(others.iter().map(|s| tag(system_name(s), &t))));
        }

        let fix = health != EmuHealth::Ready;
        p.child(
            row()
                .gap(t.s(8.0))
                .pt(t.s(4.0))
                .child(button(SharedString::from(format!("emu-edit-{eid}")), if fix { "Fix settings" } else { "Edit" }, if fix { BtnKind::Primary } else { BtnKind::Ghost }, &t).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    let cfg = this.backend.emu_config();
                    if let Some(e) = cfg.emulator(&eid) {
                        let d = Draft { id: Some(e.id.clone()), preset: e.preset.clone(), systems: e.systems.clone() };
                        let e = e.clone();
                        this.emu_begin(d, Some(&e), window, cx);
                    }
                })))
                .child(button(SharedString::from(format!("emu-rm-{eid2}")), "Remove", BtnKind::Danger, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.ask_remove_emulator(&eid2, cx)))),
        )
        .into_any_element()
    }

    /// "Add an emulator": presets (found ones first) and custom.
    fn emu_picker(&mut self, cfg: &EmuConfig, detected: &[Detected], t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let mut avail: Vec<_> = PRESETS.iter().filter(|p| cfg.emulator(p.id).is_none()).collect();
        avail.sort_by_key(|p| !detected.iter().any(|d| d.preset_id == p.id));
        let mut p = panel(&t).child(heading("Add an emulator", &t));
        if cfg.emulators.is_empty() {
            p = p.child(note("No emulators are set up yet. Pick one below; the arguments and systems are filled in for you, you only point gl at the program.", &t));
        } else {
            p = p.child(note("Pick a preset (fills in arguments and systems) or add a custom emulator.", &t));
        }
        p = p.child(row().flex_wrap().gap(t.s(6.0)).children(avail.into_iter().map(|pr| {
            let pid = pr.id;
            let exe = detected.iter().find(|d| d.preset_id == pid).map(|d| d.exe.clone());
            let found = exe.is_some();
            chip(SharedString::from(format!("emu-preset-{pid}")), if found { format!("{} (found)", pr.name) } else { pr.name.to_string() }, found, &t).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.emu_begin_preset(pid, exe.clone().unwrap_or_default(), window, cx);
            }))
        })));
        p.child(row().child(button("emu-custom", "Add a custom emulator", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
            this.emu_begin(Draft::default(), None, window, cx);
        }))))
        .into_any_element()
    }

    fn emu_editor(&mut self, d: &Draft, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let (adv, sys_open) = (self.settings.emu.adv, self.settings.emu.sys_open);
        let mut form = panel(&t).border_color(t.border_strong).child(heading(if d.id.is_some() { "Edit emulator" } else { "New emulator" }, &t));
        if let Some(p) = d.preset.as_deref().and_then(preset).filter(|p| !p.note.is_empty()) {
            form = form.child(note(p.note, &t));
        }
        form = form
            .child(label("Name", &t))
            .child(self.emu_input(Field::Name, "emu-f-name", "e.g. Dolphin", &t, window, cx))
            .child(label("Program (full path to the emulator's executable)", &t))
            .child(self.emu_input(Field::Exe, "emu-f-exe", "e.g. C:/Emulation/Dolphin/Dolphin.exe", &t, window, cx));

        // Systems: summary first, full picker on demand.
        let names = if d.systems.is_empty() { "none selected".to_string() } else { d.systems.iter().map(|s| system_name(s)).collect::<Vec<_>>().join(", ") };
        form = form.child(label("Runs these systems", &t)).child(
            row().items_start().gap(t.s(8.0)).child(div().flex_1().min_w_0().text_size(t.s(12.5)).child(SharedString::from(names))).child(
                button("emu-sys-toggle", if sys_open { "Done" } else { "Change systems" }, BtnKind::Subtle, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.settings.emu.sys_open = !this.settings.emu.sys_open;
                    cx.notify();
                })),
            ),
        );
        if sys_open {
            form = form.child(row().flex_wrap().gap(t.s(6.0)).children(SYSTEMS.iter().map(|s| {
                let sid = s.id;
                let on = d.systems.iter().any(|x| x == sid);
                chip(SharedString::from(format!("emu-sys-{sid}")), s.name, on, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(d) = this.settings.emu.draft.as_mut() {
                        if let Some(i) = d.systems.iter().position(|x| x == sid) {
                            d.systems.remove(i);
                        } else {
                            d.systems.push(sid.to_string());
                        }
                    }
                    cx.notify();
                }))
            })));
        }

        // Advanced.
        form = form.child(
            row().child(button("emu-adv-toggle", if adv { "Hide advanced options" } else { "Advanced options" }, BtnKind::Subtle, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.settings.emu.adv = !this.settings.emu.adv;
                cx.notify();
            }))),
        );
        if adv {
            form = form
                .child(label("Arguments. Placeholders: {rom} {rom_dir} {rom_name} {title} {system} {core} {emu_dir}", &t))
                .child(self.emu_input(Field::Args, "emu-f-args", "\"{rom}\"", &t, window, cx));
            if d.preset.as_deref() == Some("retroarch") || self.settings.emu.args.text().contains("{core}") {
                form = form
                    .child(label("Cores per system (RetroArch). A name such as snes9x_libretro is looked up in the cores folder next to the program.", &t))
                    .child(self.emu_input(Field::Cores, "emu-f-cores", "snes=snes9x_libretro, gba=mgba_libretro", &t, window, cx));
            }
        }
        form.child(
            row()
                .gap(t.s(8.0))
                .child(button("emu-save", "Save emulator", BtnKind::Primary, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.emu_save_draft(cx))))
                .child(button("emu-cancel", "Cancel", BtnKind::Subtle, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.settings.emu.draft = None;
                    cx.notify();
                }))),
        )
        .into_any_element()
    }

    // ---- folders view -----------------------------------------------------------------------

    fn emu_folders_view(&mut self, cfg: &EmuConfig, games: &[EmuGame], t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let mut out = div().flex().flex_col().pb(t.s(14.0));
        out = out.child(div().px(t.s(14.0)).child(note("Folders are searched several levels deep. Pick the system, or Auto-detect to sort a mixed folder by file type and folder names like PS2 or SNES.", &t)));
        if cfg.folders.is_empty() {
            out = out.child(div().px(t.s(14.0)).child(note("No ROM folders yet. Add one below.", &t)));
        }
        for (i, f) in cfg.folders.iter().enumerate() {
            let sys = if f.system == AUTO { "Auto-detect".to_string() } else { system_name(&f.system) };
            let missing = !f.path.exists();
            let n = if f.system == AUTO { None } else { Some(games.iter().filter(|g| g.system == f.system).count()) };
            out = out.child(
                line(&t)
                    .child(div().flex_1().min_w_0().child(mono_path(&f.path, &t)))
                    .child(tag(SharedString::from(sys), &t))
                    .child(if missing {
                        badge("Folder missing", t.danger, &t)
                    } else if n == Some(0) {
                        badge("No games found", t.faint, &t)
                    } else {
                        badge("Scanning", t.ok, &t)
                    })
                    .child(button(SharedString::from(format!("emu-folder-rm-{i}")), "Remove", BtnKind::Subtle, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let mut cfg = this.backend.emu_config();
                        if i < cfg.folders.len() {
                            cfg.folders.remove(i);
                        }
                        this.emu_commit(cfg, true, cx);
                    }))),
            );
        }

        let sel_sys = self.settings.emu.folder_system.clone();
        let open = self.settings.emu.fsys_open;
        let cur = if sel_sys == AUTO { "Auto-detect".to_string() } else { system_name(&sel_sys) };
        let mut add = panel(&t)
            .mx(t.s(14.0))
            .mt(t.s(12.0))
            .child(eyebrow("Add a ROM folder", &t))
            .child(self.emu_input(Field::FolderPath, "emu-folder-path", "ROM folder path, e.g. D:/Roms/GameCube", &t, window, cx))
            .child(
                row().items_center().gap(t.s(8.0)).child(div().flex_1().text_size(t.s(12.5)).child(SharedString::from(format!("System in this folder: {cur}")))).child(
                    button("emu-fsys-toggle", if open { "Done" } else { "Change" }, BtnKind::Subtle, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.settings.emu.fsys_open = !this.settings.emu.fsys_open;
                        cx.notify();
                    })),
                ),
            );
        if open {
            add = add.child(
                row()
                    .flex_wrap()
                    .gap(t.s(6.0))
                    .child(chip("emu-fsys-auto", "Auto-detect", sel_sys == AUTO, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.settings.emu.folder_system = AUTO.into();
                        cx.notify();
                    })))
                    .children(SYSTEMS.iter().map(|s| {
                        let sid = s.id;
                        chip(SharedString::from(format!("emu-fsys-{sid}")), s.name, sel_sys == sid, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.settings.emu.folder_system = sid.into();
                            cx.notify();
                        }))
                    })),
            );
        }
        out.child(add.child(row().child(button("emu-folder-add", "Add folder and scan", BtnKind::Primary, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.emu_add_folder(cx)))))).into_any_element()
    }

    // ---- per-game exceptions ----------------------------------------------------------------

    fn emu_overrides(&mut self, cfg: &EmuConfig, games: &[EmuGame], t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let mut ov = div().flex().flex_col().mt(t.s(16.0)).border_t_1().border_color(t.border).child(
            div().px(t.s(14.0)).pt(t.s(14.0)).pb(t.s(4.0)).flex().flex_col().gap(t.s(3.0)).child(eyebrow("Per-game exceptions", &t)).child(label("Run a specific game with a different emulator than the default for its system.", &t)),
        );
        for (ext, emu_id) in &cfg.overrides {
            let title = games.iter().find(|g| &g.external_id == ext).map(|g| g.title.clone()).unwrap_or_else(|| ext.clone());
            let emu_name = cfg.emulator(emu_id).map(|e| e.name.clone()).unwrap_or_else(|| emu_id.clone());
            let ext = ext.clone();
            ov = ov.child(
                line(&t)
                    .child(div().flex_1().min_w_0().text_size(t.s(13.5)).overflow_hidden().whitespace_nowrap().child(SharedString::from(format!("{title}  ({})", system_name(system_of(&ext))))))
                    .child(tag(SharedString::from(emu_name), &t))
                    .child(button(SharedString::from(format!("emu-ov-clear-{ext}")), "Clear", BtnKind::Subtle, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let mut cfg = this.backend.emu_config();
                        cfg.overrides.remove(&ext);
                        this.emu_commit(cfg, false, cx);
                    }))),
            );
        }
        let q = self.settings.emu.query.text().trim().to_lowercase();
        let picked = self.settings.emu.ov_game.clone().and_then(|e| games.iter().find(|g| g.external_id == e).cloned());
        let mut add = div().px(t.s(14.0)).py(t.s(10.0)).flex().flex_col().gap(t.s(8.0));
        if let Some(g) = picked {
            let cands: Vec<&Emulator> = {
                let c = cfg.candidates(&g.system);
                if c.is_empty() { cfg.emulators.iter().collect() } else { c }
            };
            let ext = g.external_id.clone();
            add = add
                .child(div().text_size(t.s(13.0)).font_weight(FontWeight::MEDIUM).child(SharedString::from(format!("Run {} with:", g.title))))
                .child(row().flex_wrap().gap(t.s(6.0)).children(cands.into_iter().map(|e| {
                    let (eid, ext) = (e.id.clone(), ext.clone());
                    chip(SharedString::from(format!("emu-ov-pick-{}", e.id)), e.name.clone(), false, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let mut cfg = this.backend.emu_config();
                        cfg.overrides.insert(ext.clone(), eid.clone());
                        this.settings.emu.ov_game = None;
                        this.settings.emu.query.clear();
                        this.emu_commit(cfg, false, cx);
                    }))
                })))
                .child(div().child(button("emu-ov-cancel", "Cancel", BtnKind::Subtle, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.settings.emu.ov_game = None;
                    cx.notify();
                }))));
        } else if games.is_empty() {
            add = add.child(label("Exceptions become available once ROM games are in your library.", &t));
        } else {
            add = add.child(self.emu_input(Field::OverrideQuery, "emu-ov-query", "Search your ROM games to give one its own emulator", &t, window, cx));
            if !q.is_empty() {
                let hits: Vec<EmuGame> = games.iter().filter(|g| g.title.to_lowercase().contains(&q)).take(6).cloned().collect();
                if hits.is_empty() {
                    add = add.child(label("No ROM game matches.", &t));
                }
                for g in hits {
                    let ext = g.external_id.clone();
                    add = add.child(
                        list_row(SharedString::from(format!("emu-ov-game-{}", g.external_id)), false, &t)
                            .child(SharedString::from(format!("{}  ({})", g.title, system_name(&g.system))))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.settings.emu.ov_game = Some(ext.clone());
                                cx.notify();
                            })),
                    );
                }
            }
        }
        ov.child(add).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cores_roundtrip() {
        let m = parse_cores("snes=snes9x_libretro, GBA = mgba_libretro; bogus=x, nes=, =y");
        assert_eq!(m.len(), 2);
        assert_eq!(m["snes"], "snes9x_libretro");
        assert_eq!(m["gba"], "mgba_libretro");
        assert_eq!(parse_cores(&format_cores(&m)), m);
    }

    #[test]
    fn slugs_are_unique_ids() {
        assert_eq!(slug_id("My Emu (x64)", &[]), "my-emu-x64");
        assert_eq!(slug_id("Dolphin", &["dolphin".into()]), "dolphin-2");
        assert_eq!(slug_id("!!!", &[]), "emulator");
    }

    fn game(s: &str) -> EmuGame {
        EmuGame { id: gl_core::GameId::new(s), title: s.into(), external_id: format!("{s}:x"), system: s.into() }
    }

    #[test]
    fn counts_by_system() {
        let c = system_counts(&[game("snes"), game("snes"), game("n64")]);
        assert_eq!(c, vec![("Super Nintendo".to_string(), 2), ("Nintendo 64".to_string(), 1)]);
    }

    fn emu(id: &str, exe: std::path::PathBuf, systems: &[&str]) -> Emulator {
        Emulator { id: id.into(), name: id.into(), exe, args: "\"{rom}\"".into(), systems: systems.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn health_levels() {
        let missing = std::env::temp_dir().join("gl-no-such-dir-xyz").join("emu.exe");
        assert_eq!(emu_health(&emu("a", "".into(), &["snes"])), EmuHealth::NoProgram);
        assert_eq!(emu_health(&emu("a", missing, &["snes"])), EmuHealth::ProgramMissing);
        assert_eq!(emu_health(&emu("a", "retroarch".into(), &["snes"])), EmuHealth::Ready);
        assert_eq!(emu_health(&emu("a", "retroarch".into(), &[])), EmuHealth::NoSystems);
    }

    #[test]
    fn system_rows_flag_missing_emulators_first() {
        let cfg = EmuConfig { emulators: vec![emu("ra", "retroarch".into(), &["snes"])], ..Default::default() };
        let rows = system_rows(&cfg, &[game("snes"), game("n64"), game("n64")]);
        assert_eq!(rows.len(), 2);
        // N64 has no emulator, so it sorts first despite SNES being listed first in the table.
        assert_eq!((rows[0].id, rows[0].state), ("n64", SysState::NoEmulator));
        assert_eq!((rows[1].id, rows[1].state), ("snes", SysState::Ready));
        assert_eq!(rows[1].emulator.as_deref(), Some("ra"));
        let p = problems(&cfg, &rows);
        assert_eq!(p.len(), 1);
        assert!(p[0].contains("Nintendo 64"));
    }

    #[test]
    fn folder_only_system_has_no_games_state() {
        let cfg = EmuConfig {
            emulators: vec![emu("ra", "retroarch".into(), &["snes"])],
            folders: vec![RomFolder { path: std::env::temp_dir(), system: "snes".into(), ..Default::default() }],
            ..Default::default()
        };
        let rows = system_rows(&cfg, &[]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, SysState::NoGames);
        assert!(problems(&cfg, &rows).is_empty());
    }
}
