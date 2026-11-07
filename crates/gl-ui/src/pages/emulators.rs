//! Settings > Emulators: guided setup for emulators, ROM folders, default emulators and per-game
//! overrides. All state lives in the `emu.config` setting (see docs/EMULATORS.md); this page only edits it.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString,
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
    components::{BtnKind, InputOutcome, button, chip, eyebrow, input_box, list_row, tag},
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

fn row() -> gpui::Div {
    div().flex()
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
        ui.draft = Some(d);
        window.focus(&ui.exe.focus, cx);
        cx.notify();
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

    pub fn emulators_pane(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let cfg = self.backend.emu_config();
        let games = self.emu_games();
        if self.settings.emu.detected.is_none() {
            self.settings.emu.detected = Some(self.backend.emu_detect());
        }
        let detected = self.settings.emu.detected.clone().unwrap_or_default();

        let section = |title: &str, help: &str| {
            div()
                .px(t.s(14.0))
                .pt(t.s(16.0))
                .pb(t.s(6.0))
                .flex()
                .flex_col()
                .gap(t.s(3.0))
                .child(eyebrow(title, &t))
                .child(div().text_size(t.s(12.0)).text_color(t.faint).child(SharedString::from(help.to_string())))
        };
        let note = |s: String| div().px(t.s(14.0)).py(t.s(8.0)).text_size(t.s(12.0)).text_color(t.dim).child(SharedString::from(s));
        let line = || row().items_center().gap(t.s(12.0)).px(t.s(14.0)).py(t.s(10.0)).border_b_1().border_color(t.border);

        let mut out = div().flex().flex_col();

        // Intro / how it works.
        let steps = if cfg.emulators.is_empty() {
            "Nothing is set up yet. 1. Add an emulator below (detected ones take one click). 2. Add the folder that holds your ROMs and say which system it is. 3. Rescan. Your games appear in the library and launch through the emulator."
        } else if cfg.folders.is_empty() {
            "Next step: add the folder that holds your ROMs. Choose a system, or Auto to sort mixed folders by file type and folder name."
        } else {
            "gl scans your ROM folders, cleans file names into titles, and starts each game with its emulator. Changes here rescan automatically."
        };
        out = out.child(div().px(t.s(14.0)).py(t.s(12.0)).border_b_1().border_color(t.border).text_size(t.s(13.0)).text_color(t.dim).child(steps));

        // Detected emulators.
        let mut det = div().flex().flex_col().child(section("Detected on this computer", "Found by looking in common install folders and on your PATH. gl never runs them to find out."));
        let present: Vec<Detected> = detected.clone();
        if present.is_empty() {
            det = det.child(note("No known emulators were found. Use a preset below and point it at the program, or add a custom emulator.".into()));
        }
        for d in present {
            let added = cfg.emulator(&d.preset_id).is_some();
            let pid = d.preset_id.clone();
            let exe = d.exe.clone();
            det = det.child(
                line()
                    .child(div().flex_1().flex().flex_col().gap(t.s(2.0)).child(div().text_size(t.s(14.0)).child(SharedString::from(d.name.clone()))).child(
                        div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.faint).child(SharedString::from(d.exe.to_string_lossy().into_owned())),
                    ))
                    .child(if added {
                        tag("Added", &t)
                    } else {
                        button(SharedString::from(format!("emu-det-{pid}")), "Add", BtnKind::Primary, &t)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let Some(p) = preset(&pid) else { return };
                                let mut cfg = this.backend.emu_config();
                                cfg.emulators.push(Emulator::from_preset(p, exe.clone()));
                                this.emu_commit(cfg, true, cx);
                            }))
                            .into_any_element()
                    }),
            );
        }
        det = det.child(
            div().px(t.s(14.0)).py(t.s(8.0)).child(button("emu-redetect", "Look again", BtnKind::Subtle, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.settings.emu.detected = None;
                cx.notify();
            }))),
        );
        out = out.child(det);

        // Emulators.
        let mut list = div().flex().flex_col().child(section("Your emulators", "Each emulator runs one or more systems. The arguments tell it which game to open; {rom} is the game file."));
        if cfg.emulators.is_empty() {
            list = list.child(note("None yet. Add a detected one above, pick a preset, or add a custom emulator.".into()));
        }
        for e in &cfg.emulators {
            let eid = e.id.clone();
            let eid2 = e.id.clone();
            let systems = e.systems.iter().map(|s| system_name(s)).collect::<Vec<_>>().join(", ");
            let exe_missing = !e.exe.as_os_str().is_empty() && e.exe.is_absolute() && !e.exe.exists();
            list = list.child(
                line()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(t.s(2.0))
                            .child(div().text_size(t.s(14.0)).child(SharedString::from(e.name.clone())))
                            .child(div().text_size(t.s(11.5)).text_color(t.dim).child(SharedString::from(systems)))
                            .child(div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.faint).child(SharedString::from(e.exe.to_string_lossy().into_owned())))
                            .children(exe_missing.then(|| div().text_size(t.s(11.5)).text_color(t.danger).child("Program not found at this path."))),
                    )
                    .child(button(SharedString::from(format!("emu-edit-{eid}")), "Edit", BtnKind::Ghost, &t).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        let cfg = this.backend.emu_config();
                        if let Some(e) = cfg.emulator(&eid) {
                            let d = Draft { id: Some(e.id.clone()), preset: e.preset.clone(), systems: e.systems.clone() };
                            let e = e.clone();
                            this.emu_begin(d, Some(&e), window, cx);
                        }
                    })))
                    .child(button(SharedString::from(format!("emu-rm-{eid2}")), "Remove", BtnKind::Danger, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let mut cfg = this.backend.emu_config();
                        cfg.emulators.retain(|e| e.id != eid2);
                        this.emu_commit(cfg, true, cx);
                    }))),
            );
        }
        // Add: presets and custom.
        list = list.child(
            div()
                .px(t.s(14.0))
                .py(t.s(10.0))
                .flex()
                .flex_col()
                .gap(t.s(8.0))
                .child(div().text_size(t.s(12.0)).text_color(t.faint).child("Add from a preset (fills in the arguments and systems for you):"))
                .child(
                    row()
                        .flex_wrap()
                        .gap(t.s(6.0))
                        .children(PRESETS.iter().filter(|p| cfg.emulator(p.id).is_none()).map(|p| {
                            let pid = p.id;
                            let exe_hint = detected.iter().find(|d| d.preset_id == pid).map(|d| d.exe.clone());
                            chip(SharedString::from(format!("emu-preset-{pid}")), p.name, false, &t).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                let Some(p) = preset(pid) else { return };
                                let e = Emulator::from_preset(p, exe_hint.clone().unwrap_or_default());
                                let d = Draft { id: None, preset: Some(pid.into()), systems: e.systems.clone() };
                                this.emu_begin(d, Some(&e), window, cx);
                            }))
                        })),
                )
                .child(div().child(button("emu-custom", "Add a custom emulator", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.emu_begin(Draft::default(), None, window, cx);
                })))),
        );
        out = out.child(list);

        // Editor.
        if let Some(d) = self.settings.emu.draft.clone() {
            let title = if d.id.is_some() { "Edit emulator" } else { "New emulator" };
            let mut form = div().flex().flex_col().gap(t.s(8.0)).mx(t.s(14.0)).my(t.s(10.0)).p(t.s(12.0)).border_1().border_color(t.border_strong).child(eyebrow(title, &t));
            if let Some(p) = d.preset.as_deref().and_then(preset).filter(|p| !p.note.is_empty()) {
                form = form.child(div().text_size(t.s(12.0)).text_color(t.dim).child(SharedString::from(p.note.to_string())));
            }
            let label = |s: &str| div().text_size(t.s(12.0)).text_color(t.faint).child(SharedString::from(s.to_string()));
            form = form
                .child(label("Name"))
                .child(self.emu_input(Field::Name, "emu-f-name", "e.g. Dolphin", &t, window, cx))
                .child(label("Program (full path to the emulator's executable)"))
                .child(self.emu_input(Field::Exe, "emu-f-exe", "e.g. C:/Emulation/Dolphin/Dolphin.exe", &t, window, cx))
                .child(label("Arguments. Placeholders: {rom} {rom_dir} {rom_name} {title} {system} {core} {emu_dir}"))
                .child(self.emu_input(Field::Args, "emu-f-args", "\"{rom}\"", &t, window, cx))
                .child(label("Runs these systems"))
                .child(
                    row().flex_wrap().gap(t.s(6.0)).children(SYSTEMS.iter().map(|s| {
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
                    })),
                );
            if d.preset.as_deref() == Some("retroarch") || d.systems.iter().any(|_| self.settings.emu.args.text().contains("{core}")) {
                form = form
                    .child(label("Cores per system (RetroArch). A name such as snes9x_libretro is looked up in the cores folder next to the program."))
                    .child(self.emu_input(Field::Cores, "emu-f-cores", "snes=snes9x_libretro, gba=mgba_libretro", &t, window, cx));
            }
            form = form.child(
                row()
                    .gap(t.s(8.0))
                    .child(button("emu-save", "Save emulator", BtnKind::Primary, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.emu_save_draft(cx))))
                    .child(button("emu-cancel", "Cancel", BtnKind::Subtle, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.settings.emu.draft = None;
                        cx.notify();
                    }))),
            );
            out = out.child(form);
        }

        // ROM folders.
        let mut folders = div().flex().flex_col().child(section("ROM folders", "Folders are searched several levels deep. Pick the system, or Auto to sort a mixed folder by file type and folder names like PS2 or SNES."));
        if cfg.folders.is_empty() {
            folders = folders.child(note("No ROM folders yet. Add one below.".into()));
        }
        for (i, f) in cfg.folders.iter().enumerate() {
            let sys = if f.system == AUTO { "Auto-detect".to_string() } else { system_name(&f.system) };
            folders = folders.child(
                line()
                    .child(div().flex_1().min_w_0().font_family(FONT_MONO).text_size(t.s(11.5)).overflow_hidden().whitespace_nowrap().child(SharedString::from(f.path.to_string_lossy().into_owned())))
                    .child(tag(SharedString::from(sys), &t))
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
        folders = folders.child(
            div()
                .px(t.s(14.0))
                .py(t.s(10.0))
                .flex()
                .flex_col()
                .gap(t.s(8.0))
                .child(self.emu_input(Field::FolderPath, "emu-folder-path", "ROM folder path, e.g. D:/Roms/GameCube", &t, window, cx))
                .child(div().text_size(t.s(12.0)).text_color(t.faint).child("System in this folder:"))
                .child(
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
                )
                .child(div().child(button("emu-folder-add", "Add folder and scan", BtnKind::Primary, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.emu_add_folder(cx))))),
        );
        out = out.child(folders);

        // Library summary and rescan.
        let counts = system_counts(&games);
        let summary = if counts.is_empty() {
            "No ROM games in the library yet.".to_string()
        } else {
            format!("In your library: {} games. {}", games.len(), counts.iter().map(|(s, n)| format!("{s} {n}")).collect::<Vec<_>>().join(", "))
        };
        out = out.child(
            line()
                .mt(t.s(8.0))
                .child(div().flex_1().text_size(t.s(12.5)).text_color(t.dim).child(SharedString::from(summary)))
                .child(button("emu-rescan", "Rescan ROMs", BtnKind::Ghost, &t).disabled(self.syncing).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start_sync(cx)))),
        );

        // Default emulator per system (only where there is a real choice).
        let mut choices: Vec<(&'static str, Vec<(String, String)>)> = Vec::new();
        for s in SYSTEMS {
            let c = cfg.candidates(s.id);
            if c.len() > 1 {
                choices.push((s.id, c.iter().map(|e| (e.id.clone(), e.name.clone())).collect()));
            }
        }
        if !choices.is_empty() {
            let mut defs = div().flex().flex_col().child(section("Default emulator per system", "More than one emulator can run these systems. The highlighted one is used unless a game overrides it."));
            for (sid, cands) in choices {
                let cur = cfg.defaults.get(sid).cloned().or_else(|| cands.first().map(|c| c.0.clone()));
                defs = defs.child(
                    line()
                        .child(div().w(t.s(150.0)).text_size(t.s(13.0)).child(SharedString::from(system_name(sid))))
                        .child(row().flex_wrap().gap(t.s(6.0)).children(cands.into_iter().map(|(eid, name)| {
                            let active = cur.as_deref() == Some(eid.as_str());
                            chip(SharedString::from(format!("emu-def-{sid}-{eid}")), name, active, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let mut cfg = this.backend.emu_config();
                                cfg.defaults.insert(sid.to_string(), eid.clone());
                                this.emu_commit(cfg, false, cx);
                            }))
                        }))),
                );
            }
            out = out.child(defs);
        }

        // Per-game overrides.
        let mut ov = div().flex().flex_col().child(section("Per-game emulator", "Run a specific game with a different emulator than the default for its system."));
        for (ext, emu_id) in &cfg.overrides {
            let title = games.iter().find(|g| &g.external_id == ext).map(|g| g.title.clone()).unwrap_or_else(|| ext.clone());
            let emu_name = cfg.emulator(emu_id).map(|e| e.name.clone()).unwrap_or_else(|| emu_id.clone());
            let ext = ext.clone();
            ov = ov.child(
                line()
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
            add = add.child(div().text_size(t.s(12.0)).text_color(t.faint).child("Overrides become available once ROM games are in your library."));
        } else {
            add = add.child(self.emu_input(Field::OverrideQuery, "emu-ov-query", "Search your ROM games to give one its own emulator", &t, window, cx));
            if !q.is_empty() {
                let hits: Vec<EmuGame> = games.iter().filter(|g| g.title.to_lowercase().contains(&q)).take(6).cloned().collect();
                if hits.is_empty() {
                    add = add.child(div().text_size(t.s(12.0)).text_color(t.faint).child("No ROM game matches."));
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
        ov = ov.child(add);
        out = out.child(ov);

        out.into_any_element()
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

    #[test]
    fn counts_by_system() {
        let g = |s: &str| EmuGame { id: gl_core::GameId::new(s), title: s.into(), external_id: format!("{s}:x"), system: s.into() };
        let c = system_counts(&[g("snes"), g("snes"), g("n64")]);
        assert_eq!(c, vec![("Super Nintendo".to_string(), 2), ("Nintendo 64".to_string(), 1)]);
    }
}
