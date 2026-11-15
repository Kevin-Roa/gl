//! Settings: left nav, schema-driven rows and a live preview pane. Controls, previews and
//! palette entries all come from `schema::DEFS`.

use gpui::{
    AnyElement, AppContext, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_base::slider::SliderEvent;
use serde_json::{Value, json};

use gl_input::controller::UiAction;

use crate::{
    app::{AppRoot, Nav},
    art::hero_canvas,
    components::{
        BtnKind, InputOutcome, button, chip, eyebrow, hairline, input_box, list_row, segmented,
        slider, tag, toggle,
    },
    focus::{NodeKind, add_scroller, section_key, tracker},
    schema::{DEFS, Def, Dv, Kind, Preview, Section, defs_in, find_def},
    style::{FONT_MONO, Theme, rgb_hsla},
};

/// Text and health flag for the `profile.encrypted` setting reported by the backend.
pub fn encryption_status(v: Option<&Value>) -> (&'static str, bool) {
    match v.and_then(Value::as_bool) {
        Some(true) => ("Encrypted at rest (SQLCipher)", true),
        Some(false) => ("Not encrypted (plain SQLite build)", false),
        None => ("Encryption status unknown", false),
    }
}

/// Width of the live preview pane and its padding on every side, in logical px.
const PREVIEW_W: f32 = 400.0;
const PREVIEW_PAD: f32 = 16.0;
/// Width of the section list at the left of the settings page.
const NAV_W: f32 = 230.0;
/// Narrowest window that has room for the live preview beside the settings.
const PREVIEW_MIN_VW: f32 = 1040.0;
/// Widest the settings rows grow in the comfortable content width (design px).
const COMFORTABLE_W: f32 = 880.0;

/// How the settings page itself is laid out (`settings.nav_width`, `settings.preview`,
/// `settings.content_width`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct SettingsLayout {
    /// Section list width relative to the original.
    nav_k: f32,
    preview: bool,
    /// Cap on the width of the settings rows, or none to fill the pane.
    content_max: Option<f32>,
}

impl SettingsLayout {
    fn from_prefs(p: &crate::style::Prefs) -> Self {
        Self {
            nav_k: match p.string("settings.nav_width").as_str() {
                "narrow" => 0.82,
                "wide" => 1.2,
                _ => 1.0,
            },
            preview: p.bool("settings.preview"),
            content_max: (p.string("settings.content_width") == "comfortable").then_some(COMFORTABLE_W),
        }
    }

    /// The live preview shows when it is on and the window is wide enough to fit it.
    fn preview_shown(self, viewport_w: f32) -> bool {
        self.preview && viewport_w >= PREVIEW_MIN_VW
    }
}

/// What a section previews when no setting is hovered; `None` when nothing in it has an effect
/// the preview could show.
fn section_preview(section: Section) -> Option<Preview> {
    match section {
        Section::Theme => Some(Preview::Theme),
        Section::Display => Some(Preview::Display),
        Section::Power => Some(Preview::Power),
        Section::Controller => Some(Preview::Controller),
        Section::Library => Some(Preview::LibraryView),
        Section::Layout => None,
        Section::General => Some(Preview::Offline),
        Section::Stores | Section::Emulators | Section::Profiles | Section::Cache | Section::Updates | Section::Diagnostics => None,
    }
}

impl AppRoot {
    pub fn settings_nav(&mut self, nav: Nav, _window: &mut Window, cx: &mut Context<Self>) {
        let ix = Section::ALL
            .iter()
            .position(|s| *s == self.settings.section)
            .unwrap_or(0);
        match nav {
            Nav::Up => self.settings.section = Section::ALL[ix.saturating_sub(1)],
            Nav::Down => self.settings.section = Section::ALL[(ix + 1).min(Section::ALL.len() - 1)],
            Nav::Back if self.settings.cache.confirm.is_some() => self.settings.cache.confirm = None,
            Nav::Back => self.back(cx),
            _ => return,
        }
        self.settings.hover_key = None;
        cx.notify();
    }

    fn slider_state(
        &mut self,
        def: &'static Def,
        cx: &mut Context<Self>,
    ) -> gpui::Entity<gpui_base::slider::SliderState> {
        if let Some(s) = self.settings.sliders.get(def.key) {
            return s.clone();
        }
        let Kind::Range { min, max, step, .. } = def.kind else {
            unreachable!()
        };
        let v = self.prefs(cx).num(def.key) as f32;
        let s = cx.new(|_| {
            gpui_base::slider::SliderState::new()
                .max(max as f32)
                .min(min as f32)
                .step(step as f32)
                .default_value(v)
        });
        let key = def.key;
        cx.subscribe(&s, move |this, _s, ev: &SliderEvent, cx| {
            if let SliderEvent::Change(v) = ev {
                this.settings.hover_key = Some(key);
                this.set_pref(key, json!(v.end() as f64), cx);
            }
        })
        .detach();
        self.settings.sliders.insert(def.key, s.clone());
        s
    }

    fn folders(&self, cx: &gpui::App) -> Vec<String> {
        self.prefs(cx)
            .get("library.folders")
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn def_matches(def: &Def, q: &str) -> bool {
        let q = q.to_lowercase();
        def.label.to_lowercase().contains(&q)
            || def.keywords.contains(&q)
            || def.help.to_lowercase().contains(&q)
    }

    fn setting_control(
        &mut self,
        def: &'static Def,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *t;
        let key = def.key;
        let h = cx.entity();
        match def.kind {
            Kind::Toggle => {
                let on = self.prefs(cx).bool(key);
                toggle(
                    SharedString::from(format!("set-{key}")),
                    on,
                    &t,
                    move |v, _, _, cx| {
                        h.update(cx, |this, cx| {
                            this.settings.hover_key = Some(key);
                            this.set_pref(key, Value::Bool(v), cx)
                        })
                    },
                )
                .into_any_element()
            }
            Kind::Choice(opts) => {
                let cur = self.prefs(cx).string(key);
                let ix = opts.iter().position(|(v, _)| *v == cur).unwrap_or(0);
                let labels: Vec<&str> = opts.iter().map(|(_, l)| *l).collect();
                segmented(&format!("set-{key}"), &labels, ix, &t, move |i, _, cx| {
                    h.update(cx, |this, cx| {
                        this.settings.hover_key = Some(key);
                        this.set_pref(key, json!(opts[i].0), cx)
                    })
                })
            }
            Kind::Range { unit, step, .. } => {
                let st = self.slider_state(def, cx);
                let want = self.prefs(cx).num(key) as f32;
                if (st.read(cx).value().end() - want).abs() > 1e-3 {
                    st.update(cx, |s, cx| s.set_value(want, window, cx));
                }
                let shown = if step < 1.0 {
                    format!("{want:.1}{unit}")
                } else {
                    format!("{want:.0}{unit}")
                };
                let Kind::Range { min, max, .. } = def.kind else {
                    unreachable!()
                };
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .gap(t.s(12.0))
                    .child(tracker(
                        &format!("set-{key}"),
                        NodeKind::Slider {
                            key,
                            min,
                            max,
                            step,
                        },
                        Some(key),
                        None,
                    ))
                    .child(slider(&st, &t, 180.0 * t.scale, cx))
                    .child(
                        div()
                            .w(t.s(58.0))
                            .flex()
                            .justify_end()
                            .font_family(FONT_MONO)
                            .text_size(t.s(12.0))
                            .text_color(t.dim)
                            .child(SharedString::from(shown)),
                    )
                    .into_any_element()
            }
            Kind::Folders => self.folders_editor(&t, window, cx),
        }
    }

    fn folders_editor(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *t;
        let folders = self.folders(cx);
        let focused = self.settings.new_folder.focus.is_focused(window);
        div()
            .flex()
            .flex_col()
            .gap(t.s(6.0))
            .w(t.s(380.0))
            .children(folders.iter().enumerate().map(|(i, f)| {
                let fc = f.clone();
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(t.target(28.0))
                    .px(t.s(8.0))
                    .border_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(t.s(11.5))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(SharedString::from(f.clone())),
                    )
                    .child(
                        button(
                            SharedString::from(format!("rm-folder-{i}")),
                            "Remove",
                            BtnKind::Subtle,
                            &t,
                        )
                        .h(t.target(22.0))
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                let mut v = this.folders(cx);
                                v.retain(|x| x != &fc);
                                this.set_pref("library.folders", json!(v), cx);
                            },
                        )),
                    )
            }))
            .child(
                div()
                    .flex()
                    .gap(t.s(6.0))
                    .child(
                        div().flex_1().child(
                            input_box(
                                "new-folder",
                                &self.settings.new_folder,
                                "Add folder path, e.g. D:/Games",
                                focused,
                                &t,
                            )
                            .on_key_down(cx.listener(
                                |this, ev: &KeyDownEvent, window, cx| {
                                    match AppRoot::input_key(ev, &mut this.settings.new_folder, cx)
                                    {
                                        InputOutcome::Submit => this.add_folder(cx),
                                        InputOutcome::Cancel => window.focus(&this.focus, cx),
                                        _ => {}
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                    )
                    .child(
                        button("add-folder", "Add", BtnKind::Ghost, &t).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.add_folder(cx)),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn add_folder(&mut self, cx: &mut Context<Self>) {
        let p = self.settings.new_folder.text().trim().to_string();
        if p.is_empty() {
            return;
        }
        let mut v = self.folders(cx);
        if !v.contains(&p) {
            v.push(p);
        }
        self.settings.new_folder.clear();
        self.set_pref("library.folders", json!(v), cx);
    }

    fn setting_row(
        &mut self,
        def: &'static Def,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *t;
        let key = def.key;
        let control = self.setting_control(def, &t, window, cx);
        let stacked = matches!(def.kind, Kind::Folders);
        let hovered = self.settings.hover_key == Some(key);
        let mut row = div()
            .id(SharedString::from(format!("row-{key}")))
            .py(t.s(14.0))
            .px(t.s(14.0))
            .flex()
            .gap(t.s(20.0))
            .border_b_1()
            .border_color(t.border)
            .bg(if hovered {
                t.tinted(0.07)
            } else {
                crate::style::transparent()
            })
            .on_hover(cx.listener(move |this, h: &bool, _, cx| {
                if *h && this.settings.hover_key != Some(key) {
                    this.settings.hover_key = Some(key);
                    cx.notify();
                }
            }));
        let label = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(t.s(3.0))
            .child(div().text_size(t.s(14.0)).child(def.label))
            .children((!def.help.is_empty()).then(|| {
                div()
                    .text_size(t.s(12.0))
                    .text_color(t.faint)
                    .child(def.help)
            }));
        if stacked {
            row = row.flex_col().child(label).child(control);
        } else {
            row = row.items_center().child(label).child(control);
        }
        row.into_any_element()
    }

    pub fn render_settings(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *t;
        let layout = SettingsLayout::from_prefs(self.prefs(cx));
        let vw = f32::from(window.viewport_size().width);
        let section = self.settings.section;
        add_scroller(&self.settings.scroll);
        let query = self.settings.search.text().trim().to_string();
        let focused = self.settings.search.focus.is_focused(window);

        let nav = div()
            .w(t.s(NAV_W * layout.nav_k))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(t.s(2.0))
            .p(t.s(12.0))
            .border_r_1()
            .border_color(t.border)
            .bg(rgb_hsla(t.bg, 0.78))
            .child(
                div().mb(t.s(8.0)).child(
                    input_box(
                        "set-search",
                        &self.settings.search,
                        "Search settings",
                        focused,
                        &t,
                    )
                    .on_key_down(cx.listener(
                        |this, ev: &KeyDownEvent, window, cx| {
                            match AppRoot::input_key(ev, &mut this.settings.search, cx) {
                                InputOutcome::Submit | InputOutcome::Cancel => {
                                    window.focus(&this.focus, cx)
                                }
                                _ => {}
                            }
                            cx.notify();
                        },
                    )),
                ),
            )
            .children(Section::ALL.iter().map(|s| {
                let s = *s;
                list_row(
                    SharedString::from(format!("nav-{s:?}")),
                    s == section && query.is_empty(),
                    &t,
                )
                .focusable(false)
                .child(tracker(&section_key(s), NodeKind::Section(s), None, None))
                .child(s.title())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.settings.section = s;
                    this.settings.search.clear();
                    this.settings.hover_key = None;
                    cx.notify();
                }))
            }));

        // Center pane.
        let mut rows: Vec<AnyElement> = Vec::new();
        let title;
        let blurb;
        if query.is_empty() {
            title = section.title().to_string();
            blurb = section.blurb().to_string();
            if section != Section::Cache {
                // Re-measure and drop any pending confirmation next time the pane opens.
                self.settings.cache.fresh = false;
                self.settings.cache.confirm = None;
            }
            let mut group: Option<&str> = None;
            for def in defs_in(section) {
                if !self.prefs(cx).visible(def) {
                    continue;
                }
                if let Some(g) = def.group.filter(|g| Some(*g) != group) {
                    rows.push(
                        div()
                            .px(t.s(14.0))
                            .pt(t.s(if group.is_some() { 22.0 } else { 8.0 }))
                            .pb(t.s(6.0))
                            .border_b_1()
                            .border_color(t.border)
                            .child(eyebrow(g, &t))
                            .into_any_element(),
                    );
                }
                group = def.group.or(group);
                rows.push(self.setting_row(def, &t, window, cx));
            }
            match section {
                Section::Layout => rows.push(self.layout_pane(&t, cx)),
                Section::Cache => rows.push(self.cache_pane(&t, cx)),
                Section::Stores => rows.push(self.stores_pane(&t, window, cx)),
                Section::Emulators => rows.push(self.emulators_pane(&t, window, cx)),
                Section::Controller => rows.push(self.controller_pane(&t, cx)),
                Section::Profiles => rows.push(self.profiles_pane(&t, window, cx)),
                Section::Updates => rows.push(self.updates_pane(&t, cx)),
                Section::Diagnostics => rows.push(self.logs_pane(&t, cx)),
                Section::General => rows.push(
                    div()
                        .py(t.s(14.0))
                        .px(t.s(14.0))
                        .child(
                            button("reset-all", "Reset all settings", BtnKind::Danger, &t)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.ask_confirm(
                                        "Reset all settings?",
                                        "Every setting goes back to its default. Your library, playtime and accounts are not affected.",
                                        "Reset",
                                        crate::pages::ConfirmAction::ResetSettings,
                                        cx,
                                    );
                                })),
                        )
                        .into_any_element(),
                ),
                _ => {}
            }
        } else {
            title = format!("Search: {query}");
            blurb = String::new();
            let hits: Vec<&'static Def> = DEFS
                .iter()
                .filter(|d| Self::def_matches(d, &query) && self.prefs(cx).visible(d))
                .collect();
            if hits.is_empty() {
                rows.push(
                    div()
                        .p(t.s(14.0))
                        .text_color(t.faint)
                        .child("No settings match.")
                        .into_any_element(),
                );
            }
            for def in hits {
                rows.push(
                    div()
                        .px(t.s(14.0))
                        .pt(t.s(10.0))
                        .child(eyebrow(def.section.title(), &t))
                        .into_any_element(),
                );
                rows.push(self.setting_row(def, &t, window, cx));
            }
        }

        let center = div()
            .id("settings-center")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.settings.scroll)
            .px(t.pad(28.0))
            .pb(t.s(40.0))
            .child(
                div()
                    // Grows with the display scale so TV mode's larger title is never clipped.
                    .min_h(t.s(96.0))
                    .flex()
                    .flex_col()
                    .justify_end()
                    .pt(t.s(12.0))
                    .pb(t.s(14.0))
                    .child(
                        div()
                            .self_start()
                            .px(t.s(12.0))
                            .py(t.s(6.0))
                            .rounded(t.s(8.0))
                            .bg(t.art_scrim)
                            .child(
                                div()
                                    .text_size(t.s(26.0))
                                    .font_weight(FontWeight::BOLD)
                                    .child(crate::decrypt::decrypt("settings.title", &title)),
                            )
                            .child(div().text_color(t.dim).child(SharedString::from(blurb))),
                    ),
            )
            .child({
                let list = div().flex().flex_col().bg(rgb_hsla(t.bg, 0.8)).children(rows);
                match layout.content_max {
                    Some(w) => list.max_w(t.s(w)),
                    None => list,
                }
            });
        let hints = self.hint_bar(
            &[
                (UiAction::Up, "Move"),
                (UiAction::Left, "Adjust"),
                (UiAction::Confirm, "Toggle / select"),
                (UiAction::PageLeft, "Page"),
                (UiAction::Back, "Back"),
            ],
            &t,
            cx,
        );
        self.pin_hints(hints);

        // The pane only appears where something in the section feeds it: the hovered setting's
        // preview, else the section's own (none for sections with nothing to preview).
        let kind = self
            .settings
            .hover_key
            .and_then(find_def)
            .filter(|d| !query.is_empty() || d.section == section)
            .map(|d| d.preview)
            .filter(|p| *p != Preview::None)
            .or_else(|| if query.is_empty() { section_preview(section) } else { None });
        let center = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(center.size_full())
            .child(crate::components::scrollbar(
                "sb-settings",
                &self.settings.scroll,
                &t,
            ));
        let mut root = div().size_full().flex().child(nav).child(center);
        if let (true, Some(kind)) = (layout.preview_shown(vw), kind) {
            let preview = self.render_preview(kind, &t, window, cx);
            root = root.child(
                div()
                    .w(t.s(PREVIEW_W))
                    .h_full()
                    .flex_none()
                    .border_l_1()
                    .border_color(t.border)
                    .bg(rgb_hsla(t.bg, 0.78))
                    .p(t.s(PREVIEW_PAD))
                    .flex()
                    .flex_col()
                    .gap(t.s(12.0))
                    .child(eyebrow("Live preview", &t))
                    .child(preview),
            );
        }
        root.into_any_element()
    }

    fn stores_pane(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *t;
        let accounts = self.backend.accounts();
        let linked = self.backend.linked_accounts();
        let methods = self.backend.link_methods();
        let mut extra: std::collections::HashMap<String, Vec<AnyElement>> =
            std::collections::HashMap::new();
        for a in &accounts {
            let rows = self.link_section(&a.provider, &linked, &methods, window, cx, &t);
            extra.insert(a.provider.clone(), rows);
        }
        let sync_line = self.sync_status.clone().unwrap_or_else(|| {
            if self.syncing {
                "Syncing".into()
            } else {
                "Idle".into()
            }
        });
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .py(t.s(12.0))
                    .px(t.s(14.0))
                    .flex()
                    .items_center()
                    .gap(t.s(14.0))
                    .border_b_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(t.s(2.0))
                            .child(div().text_size(t.s(14.0)).child("Library sync"))
                            .child(
                                div()
                                    .text_size(t.s(11.5))
                                    .text_color(t.faint)
                                    .child(SharedString::from(format!("Status: {sync_line}"))),
                            ),
                    )
                    .child(
                        button("sync-now", "Sync now", BtnKind::Primary, &t)
                            .disabled(self.syncing)
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.start_sync(cx)),
                            ),
                    ),
            )
            .children(accounts.into_iter().map(|a| {
                let p = a.provider.clone();
                let connected = a.connected;
                let extra_rows = extra.remove(&a.provider).unwrap_or_default();
                let header = div()
                    .py(t.s(12.0))
                    .px(t.s(14.0))
                    .flex()
                    .items_center()
                    .gap(t.s(14.0))
                    .border_b_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .w(t.s(8.0))
                            .h(t.s(8.0))
                            .bg(if connected { t.ok } else { t.faint }),
                    )
                    .child(crate::stores::store_icon(&a.provider, 28.0, &t))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(t.s(2.0))
                            .child(div().text_size(t.s(14.0)).child(SharedString::from(
                                if a.name.is_empty() {
                                    crate::stores::store_name(&a.provider).into_owned()
                                } else {
                                    a.name.clone()
                                },
                            )))
                            .child(div().text_size(t.s(11.5)).text_color(t.faint).child(
                                SharedString::from(if connected {
                                    format!(
                                        "{}  /  {} games",
                                        a.account.clone().unwrap_or_default(),
                                        a.games
                                    )
                                } else if a.note.is_empty() {
                                    "Not connected".to_string()
                                } else {
                                    a.note.clone()
                                }),
                            )),
                    )
                    .child(
                        button(
                            SharedString::from(format!("acct-{p}")),
                            if connected { "Disconnect" } else { "Connect" },
                            if connected {
                                BtnKind::Ghost
                            } else {
                                BtnKind::Primary
                            },
                            &t,
                        )
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                let _ = this.backend.set_account_connected(&p, !connected);
                                cx.notify();
                            },
                        )),
                    );
                div().flex().flex_col().child(header).children(extra_rows)
            }))
            .into_any_element()
    }

    /// Linked accounts of one store, the add-account button and (when open) the link form.
    fn link_section(
        &mut self,
        provider: &str,
        linked: &[crate::backend::LinkedAccountInfo],
        methods: &[crate::backend::LinkMethod],
        window: &mut Window,
        cx: &mut Context<Self>,
        t: &Theme,
    ) -> Vec<AnyElement> {
        use crate::stores::{AccountHealth, account_status};
        let t = *t;
        let now = crate::backend::now_unix();
        let mut out: Vec<AnyElement> = Vec::new();
        if provider == "epic" {
            out.extend(self.legendary_row(&t, cx));
        }
        for a in linked.iter().filter(|a| a.provider == provider) {
            let (health, line) = account_status(a, now);
            let (prov, id) = (a.provider.clone(), a.id.clone());
            out.push(
                div()
                    .py(t.s(8.0))
                    .pl(t.s(46.0))
                    .pr(t.s(14.0))
                    .flex()
                    .items_center()
                    .gap(t.s(12.0))
                    .border_b_1()
                    .border_color(t.border)
                    .child(div().w(t.s(8.0)).h(t.s(8.0)).flex_none().bg(match health {
                        AccountHealth::Ok => t.ok,
                        AccountHealth::Pending => t.faint,
                        AccountHealth::Error => t.danger,
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(t.s(2.0))
                            .child(
                                div()
                                    .text_size(t.s(13.0))
                                    .child(SharedString::from(a.label.clone())),
                            )
                            .child(
                                div()
                                    .text_size(t.s(11.5))
                                    .text_color(if health == AccountHealth::Error {
                                        t.danger
                                    } else {
                                        t.faint
                                    })
                                    .child(SharedString::from(line)),
                            ),
                    )
                    .child(
                        button(
                            SharedString::from(format!("unlink-{prov}-{id}")),
                            "Remove",
                            BtnKind::Danger,
                            &t,
                        )
                        .h(t.target(24.0))
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                this.ask_confirm(
                                    "Remove account?",
                                    "gl forgets this linked account and its stored credentials. Games that only came from it leave your library until you link it again.",
                                    "Remove",
                                    crate::pages::ConfirmAction::Account { provider: prov.clone(), id: id.clone() },
                                    cx,
                                );
                            },
                        )),
                    )
                    .into_any_element(),
            );
        }
        let Some(method) = methods.iter().find(|m| m.provider == provider).cloned() else {
            return out;
        };
        let open = self
            .settings
            .link
            .as_ref()
            .filter(|f| f.method.provider == provider)
            .cloned();
        let Some(form) = open else {
            let m = method.clone();
            out.push(
                div()
                    .py(t.s(8.0))
                    .pl(t.s(46.0))
                    .pr(t.s(14.0))
                    .border_b_1()
                    .border_color(t.border)
                    .flex()
                    .gap(t.s(8.0))
                    .children(method.browser_sign_in.then(|| {
                        let p = method.provider.clone();
                        button(
                            SharedString::from(format!("signin-{provider}")),
                            format!(
                                "Sign in with {}",
                                crate::stores::store_name(&method.provider)
                            ),
                            BtnKind::Primary,
                            &t,
                        )
                        .h(t.target(26.0))
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| this.sign_in_browser(&p, cx),
                        ))
                    }))
                    .child(
                        button(
                            SharedString::from(format!("add-acct-{provider}")),
                            if method.browser_sign_in {
                                "Use an API key"
                            } else {
                                "Add account"
                            },
                            BtnKind::Ghost,
                            &t,
                        )
                        .h(t.target(26.0))
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, window, cx| {
                                this.open_link_form(m.clone(), window, cx)
                            },
                        )),
                    )
                    .into_any_element(),
            );
            return out;
        };
        let mut body = div()
            .py(t.s(12.0))
            .pl(t.s(46.0))
            .pr(t.s(14.0))
            .flex()
            .flex_col()
            .gap(t.s(8.0))
            .border_b_1()
            .border_color(t.border)
            .bg(t.surface2_hsla())
            .child(
                div()
                    .text_size(t.s(12.0))
                    .text_color(t.dim)
                    .child(SharedString::from(form.method.instructions.clone())),
            );
        if let Some(url) = form.method.auth_url.clone() {
            body = body.child(
                div().flex().child(
                    button("link-open", "Open sign-in page", BtnKind::Ghost, &t)
                        .h(t.target(26.0))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            match this.backend.open_url(&url) {
                                Ok(()) => this.toast("Opened your browser", cx),
                                Err(e) => {
                                    this.toast(format!("Could not open the browser: {e}"), cx)
                                }
                            }
                        })),
                ),
            );
        }
        for (i, f) in form.method.fields.iter().enumerate().take(2) {
            let focused = if i == 0 {
                self.settings.link_a.focus.is_focused(window)
            } else {
                self.settings.link_b.focus.is_focused(window)
            };
            let last = i + 1 >= form.method.fields.len().min(2);
            let st = if i == 0 {
                &self.settings.link_a
            } else {
                &self.settings.link_b
            };
            let handler = cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                let st = if i == 0 {
                    &mut this.settings.link_a
                } else {
                    &mut this.settings.link_b
                };
                match AppRoot::input_key(ev, st, cx) {
                    InputOutcome::Submit if last => this.submit_link(window, cx),
                    InputOutcome::Submit => window.focus(&this.settings.link_b.focus, cx),
                    InputOutcome::Cancel => this.close_link_form(cx),
                    _ => {}
                }
                cx.notify();
            });
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(3.0))
                    .child(div().text_size(t.s(11.5)).text_color(t.faint).child(
                        SharedString::from(if f.help.is_empty() {
                            f.label.clone()
                        } else {
                            format!("{}  /  {}", f.label, f.help)
                        }),
                    ))
                    .child(
                        div().max_w(t.s(420.0)).child(
                            input_box(
                                SharedString::from(format!("link-{i}")),
                                st,
                                &f.label,
                                focused,
                                &t,
                            )
                            .on_key_down(handler),
                        ),
                    ),
            );
        }
        if let Some(e) = &form.error {
            body = body.child(
                div()
                    .text_size(t.s(12.0))
                    .text_color(t.danger)
                    .child(SharedString::from(e.clone())),
            );
        }
        body =
            body.child(
                div()
                    .flex()
                    .gap(t.s(8.0))
                    .child(
                        button(
                            "link-submit",
                            if form.busy {
                                "Linking..."
                            } else {
                                "Link account"
                            },
                            BtnKind::Primary,
                            &t,
                        )
                        .disabled(form.busy)
                        .on_click(cx.listener(
                            |this, _: &ClickEvent, window, cx| this.submit_link(window, cx),
                        )),
                    )
                    .child(
                        button("link-cancel", "Cancel", BtnKind::Ghost, &t).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.close_link_form(cx)),
                        ),
                    ),
            );
        out.push(body.into_any_element());
        out
    }

    /// The Legendary helper row under Epic: install button, progress and errors.
    fn legendary_row(&mut self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let st = self.backend.legendary_status();
        if !st.supported {
            return None;
        }
        let t = *t;
        let (line, color) = if let Some((got, total)) = st.installing {
            let pct = total.filter(|t| *t > 0).map(|tot| format!(" {}%", got * 100 / tot)).unwrap_or_default();
            (format!("Installing Legendary{pct}..."), t.dim)
        } else if let Some(e) = st.error.clone() {
            (format!("Could not install Legendary: {e}"), t.danger)
        } else if st.installed {
            (
                format!("Legendary {} is installed. Epic sign-in and library are ready.", st.version.clone().unwrap_or_default()).replace("  ", " "),
                t.dim,
            )
        } else {
            ("Epic needs a small helper called Legendary. Install it once to sign in and list your games.".to_string(), t.dim)
        };
        let busy = st.installing.is_some();
        let label = if busy {
            "Installing..."
        } else if st.error.is_some() {
            "Try again"
        } else if st.installed {
            "Check for update"
        } else {
            "Install Legendary"
        };
        Some(
            div()
                .py(t.s(8.0))
                .pl(t.s(46.0))
                .pr(t.s(14.0))
                .flex()
                .items_center()
                .gap(t.s(12.0))
                .border_b_1()
                .border_color(t.border)
                .child(div().flex_1().min_w_0().text_size(t.s(12.0)).text_color(color).child(SharedString::from(line)))
                .child(
                    button(
                        "install-legendary",
                        label,
                        if st.installed { BtnKind::Ghost } else { BtnKind::Primary },
                        &t,
                    )
                    .h(t.target(26.0))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.install_legendary(cx))),
                )
                .into_any_element(),
        )
    }

    fn install_legendary(&mut self, cx: &mut Context<Self>) {
        if self.helper_busy {
            return;
        }
        self.helper_busy = true;
        self.toast("Downloading Legendary...", cx);
        self.run_bg_nowin(
            cx,
            |b| b.install_legendary().map_err(|e| e.to_string()),
            |this, res, cx| {
                this.helper_busy = false;
                match res {
                    Ok(m) => this.toast(m, cx),
                    Err(e) => this.toast(format!("Could not install Legendary: {e}"), cx),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Sign in through the system browser and link the account (opens the store's page; waits for the callback).
    pub(crate) fn sign_in_browser(&mut self, provider: &str, cx: &mut Context<Self>) {
        let provider = provider.to_string();
        self.toast("Finish signing in in your browser...", cx);
        self.run_bg_nowin(
            cx,
            move |b| b.link_account_browser(&provider).map_err(|e| e.to_string()),
            |this, res, cx| {
                match res {
                    Ok(a) => this.toast(format!("Linked {}. Syncing your games...", a.label), cx),
                    Err(e) => this.toast(e, cx),
                }
                this.poll_backend(cx);
                cx.notify();
            },
        );
    }

    fn open_link_form(
        &mut self,
        method: crate::backend::LinkMethod,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.link_a.clear();
        self.settings.link_b.clear();
        self.settings
            .link_a
            .set_masked(method.fields.first().is_some_and(|f| f.secret));
        self.settings
            .link_b
            .set_masked(method.fields.get(1).is_some_and(|f| f.secret));
        self.settings.link = Some(crate::app::LinkForm {
            method,
            busy: false,
            error: None,
        });
        window.focus(&self.settings.link_a.focus, cx);
        cx.notify();
    }

    fn close_link_form(&mut self, cx: &mut Context<Self>) {
        self.settings.link_a.clear();
        self.settings.link_b.clear();
        self.settings.link = None;
        cx.notify();
    }

    fn submit_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.settings.link.clone() else {
            return;
        };
        if form.busy {
            return;
        }
        let values = [
            self.settings.link_a.text().to_string(),
            self.settings.link_b.text().to_string(),
        ];
        let fields = match crate::stores::collect_link_fields(&form.method, &values) {
            Ok(f) => f,
            Err(e) => {
                if let Some(f) = &mut self.settings.link {
                    f.error = Some(e);
                }
                cx.notify();
                return;
            }
        };
        if let Some(f) = &mut self.settings.link {
            f.busy = true;
            f.error = None;
        }
        let provider = form.method.provider.clone();
        self.run_bg(
            window,
            cx,
            move |b| b.link_account(&provider, fields).map_err(|e| e.to_string()),
            |this, res, _, cx| {
                match res {
                    Ok(a) => {
                        this.settings.link_a.clear();
                        this.settings.link_b.clear();
                        this.settings.link = None;
                        this.toast(format!("Linked {}", a.label), cx);
                        this.poll_backend(cx);
                    }
                    Err(e) => {
                        if let Some(f) = &mut this.settings.link {
                            f.busy = false;
                            f.error = Some(e);
                        }
                    }
                }
                cx.notify();
            },
        );
    }

    fn profiles_pane(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *t;
        self.profiles = self.backend.list_profiles();
        let active = self.profile.as_ref().map(|p| p.id.clone());
        let focused = self.settings.new_profile.focus.is_focused(window);
        let count = self.profiles.len();
        let list: Vec<AnyElement> = self
            .profiles
            .clone()
            .into_iter()
            .map(|p| {
                let pid = p.id.clone();
                let pname = p.name.clone();
                let is_active = active.as_ref() == Some(&p.id);
                div()
                    .py(t.s(10.0))
                    .px(t.s(14.0))
                    .flex()
                    .items_center()
                    .gap(t.s(12.0))
                    .border_b_1()
                    .border_color(t.border)
                    .child(div().w(t.s(22.0)).h(t.s(22.0)).bg(rgb_hsla(
                        gl_art::Palette::for_theme(p.hue, 0.55, t.light).0[2],
                        1.0,
                    )))
                    .child(div().flex_1().child(SharedString::from(p.name.clone())))
                    .children(is_active.then(|| tag("Active", &t)))
                    .child(tag(if p.has_pin { "PIN" } else { "No PIN" }, &t))
                    .child(
                        button(
                            SharedString::from(format!("del-{}", p.id)),
                            "Delete",
                            BtnKind::Danger,
                            &t,
                        )
                        .h(t.target(24.0))
                        .disabled(count <= 1 || is_active)
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                this.ask_delete_profile(pid.clone(), &pname, cx);
                            },
                        )),
                    )
                    .into_any_element()
            })
            .collect();
        let (enc_label, enc_ok) =
            encryption_status(self.backend.setting_get("profile.encrypted").as_ref());
        let active_profile = self.profile.clone();
        let pin_line = match &active_profile {
            Some(p) if p.has_pin => format!("PIN set for {}", p.name),
            Some(p) => format!("No PIN for {}", p.name),
            None => "No active profile".to_string(),
        };
        let status = div()
            .py(t.s(12.0))
            .px(t.s(14.0))
            .flex()
            .flex_col()
            .gap(t.s(6.0))
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.s(10.0))
                    .child(
                        div()
                            .w(t.s(8.0))
                            .h(t.s(8.0))
                            .bg(if enc_ok { t.ok } else { t.danger }),
                    )
                    .child(div().text_size(t.s(14.0)).child(enc_label)),
            )
            .child(
                div()
                    .pl(t.s(18.0))
                    .text_size(t.s(12.0))
                    .text_color(t.dim)
                    .child(SharedString::from(pin_line)),
            );
        let editor = self.profile_editor(&t, window, cx);
        div()
            .flex()
            .flex_col()
            .child(div().py(t.s(14.0)).px(t.s(14.0)).border_b_1().border_color(t.border).child(editor))
            .child(status)
            .children(list)
            .child(
                div()
                    .py(t.s(12.0))
                    .px(t.s(14.0))
                    .flex()
                    .gap(t.s(8.0))
                    .child(div().w(t.s(240.0)).child(input_box("new-profile", &self.settings.new_profile, "New profile name", focused, &t).on_key_down(cx.listener(
                        |this, ev: &KeyDownEvent, window, cx| {
                            match AppRoot::input_key(ev, &mut this.settings.new_profile, cx) {
                                InputOutcome::Submit => this.add_profile(cx),
                                InputOutcome::Cancel => window.focus(&this.focus, cx),
                                _ => {}
                            }
                            cx.notify();
                        },
                    ))))
                    .child(button("add-profile", "Create profile", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.add_profile(cx)))),
            )
            .child(div().px(t.s(14.0)).pb(t.s(8.0)).text_size(t.s(11.5)).text_color(t.faint).child("Each profile has its own database and key. A PIN derives the key; without one the key lives in the OS keychain."))
            .into_any_element()
    }

    fn add_profile(&mut self, cx: &mut Context<Self>) {
        let name = self.settings.new_profile.text().trim().to_string();
        if name.is_empty() {
            return;
        }
        let hue = (gl_core::stable_hash(&name) % 360) as f32;
        match self.backend.create_profile(&name, hue) {
            Ok(_) => {
                self.settings.new_profile.clear();
                self.toast(format!("Created profile {name}"), cx);
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
    }

    /// Cache section: sizes, limit usage, location and clear actions (with inline confirmation).
    fn cache_pane(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::{
            backend::CacheKind,
            cache_ui::{format_bytes, policy_from, used_fraction},
        };
        let t = *t;
        if !self.settings.cache.fresh {
            self.measure_cache(cx);
        }
        let (usage, working, confirm) = {
            let c = &self.settings.cache;
            (c.usage.clone(), c.working, c.confirm)
        };
        let policy = policy_from(self.prefs(cx));
        let size_text = |n: Option<u64>| -> String {
            match (&usage, n) {
                (Some(_), Some(0)) => "Empty".to_string(),
                (Some(_), Some(n)) => format_bytes(n),
                _ => "Measuring...".to_string(),
            }
        };

        // Summary: total and a bar against the limit.
        let total = usage.as_ref().map(|u| u.total());
        let frac = usage.as_ref().and_then(|u| used_fraction(u, policy));
        let summary = div()
            .py(t.s(14.0))
            .px(t.s(14.0))
            .flex()
            .flex_col()
            .gap(t.s(8.0))
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .child(eyebrow("Local cache, this profile", &t))
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(t.s(12.0))
                            .text_color(t.dim)
                            .child(SharedString::from(match (total, policy.max_bytes) {
                                (Some(n), 0) => format!("{} used, no limit", format_bytes(n)),
                                (Some(n), m) => format!("{} of {} limit", format_bytes(n), format_bytes(m)),
                                _ => "Measuring...".to_string(),
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(t.s(6.0))
                    .bg(t.border)
                    .child(div().h_full().w(gpui::relative(frac.unwrap_or(0.0))).bg(
                        if frac.is_some_and(|f| f >= 0.95) { t.danger } else { t.accent },
                    )),
            );

        let row = |this: &mut Self, kind: CacheKind, label: &'static str, help: &'static str, bytes: Option<u64>| -> AnyElement {
            let empty = usage.is_some() && bytes == Some(0);
            let confirming = confirm == Some(kind);
            let action: AnyElement = if confirming {
                div()
                    .flex()
                    .items_center()
                    .gap(t.s(8.0))
                    .child(
                        button(SharedString::from(format!("cache-yes-{kind:?}")), format!("Clear {}", size_text(bytes)), BtnKind::Danger, &t)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.clear_cache(kind, cx))),
                    )
                    .child(
                        button(SharedString::from(format!("cache-no-{kind:?}")), "Cancel", BtnKind::Ghost, &t).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.settings.cache.confirm = None;
                                cx.notify();
                            }),
                        ),
                    )
                    .into_any_element()
            } else {
                let mut b = button(SharedString::from(format!("cache-clear-{kind:?}")), "Clear", BtnKind::Ghost, &t);
                if empty || working {
                    b = b.opacity(0.5);
                } else {
                    b = b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.settings.cache.confirm = Some(kind);
                        cx.notify();
                    }));
                }
                b.into_any_element()
            };
            let _ = this;
            div()
                .py(t.s(12.0))
                .px(t.s(14.0))
                .flex()
                .items_center()
                .gap(t.s(16.0))
                .border_b_1()
                .border_color(t.border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(t.s(3.0))
                        .child(div().text_size(t.s(14.0)).child(label))
                        .child(div().text_size(t.s(12.0)).text_color(t.faint).child(help)),
                )
                .child(
                    div()
                        .w(t.s(88.0))
                        .text_right()
                        .font_family(FONT_MONO)
                        .text_size(t.s(12.0))
                        .text_color(t.dim)
                        .child(SharedString::from(size_text(bytes))),
                )
                .child(action)
                .into_any_element()
        };

        let u = usage.clone().unwrap_or_default();
        let known = usage.is_some();
        let pick = |n: u64| known.then_some(n);
        let mut out = div().flex().flex_col().child(summary);
        out = out
            .child(row(self, CacheKind::Art, "Art cache", "Decoded cover and hero images. Reloaded from the library or store when needed.", pick(u.art)))
            .child(row(self, CacheKind::Grids, "Processed art", "Dithered grids built from the art. Rebuilt in the background.", pick(u.grids)))
            .child(row(self, CacheKind::Metadata, "Metadata cache", "Store and metadata responses. Fetched again on the next sync (not in offline mode).", pick(u.metadata)))
            .child(row(self, CacheKind::Blobs, "Downloaded images", "Fetched covers and screenshots. Art you picked yourself is kept.", pick(u.blobs)))
            .child(row(self, CacheKind::All, "Everything", "Clears all four caches. Library, settings and playtime are not affected.", pick(u.total())));
        if let Some(loc) = u.location {
            out = out.child(
                div()
                    .py(t.s(12.0))
                    .px(t.s(14.0))
                    .flex()
                    .flex_col()
                    .gap(t.s(3.0))
                    .child(div().text_size(t.s(14.0)).child("Location"))
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(t.s(11.5))
                            .text_color(t.dim)
                            .child(SharedString::from(loc.display().to_string())),
                    ),
            );
        }
        out.into_any_element()
    }

    fn updates_pane(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let offline = self.prefs(cx).bool("general.offline");
        let u = &self.settings.update;
        let (can_check, can_dl) = (u.can_check(offline), u.can_download(offline));
        let mut msg = u.msg.clone();
        if offline && msg.is_none() {
            msg = Some("Offline mode is on: update checks and downloads are paused.".into());
        }
        let mut check = button(
            "check-updates",
            if u.phase == crate::update_ui::Phase::Checking {
                "Checking..."
            } else {
                "Check now"
            },
            BtnKind::Ghost,
            &t,
        );
        if can_check {
            check =
                check.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.check_updates(cx)));
        } else {
            check = check.opacity(0.5);
        }
        let dl = u.version.clone().map(|v| {
            let label = if u.phase == crate::update_ui::Phase::Downloading {
                "Downloading...".to_string()
            } else {
                format!("Download update {v}")
            };
            let mut b = button("download-update", label, BtnKind::Primary, &t);
            if can_dl {
                b = b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.download_update(cx)));
            } else {
                b = b.opacity(0.5);
            }
            b
        });
        div()
            .py(t.s(14.0))
            .px(t.s(14.0))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(t.s(14.0))
            .child(check)
            .children(dl)
            .children(msg.map(|m| div().text_color(t.dim).child(SharedString::from(m))))
            .into_any_element()
    }

    // ------------------------------------------------------------------------------------
    // Live previews
    // ------------------------------------------------------------------------------------

    fn preview_art_box(&self, t: &Theme, w: f32, h: f32) -> AnyElement {
        div()
            .relative()
            .w(px(w))
            .h(px(h))
            .flex_none()
            .overflow_hidden()
            .border_1()
            .border_color(t.border_strong)
            .child(hero_canvas(self.preview_art.clone()))
            .into_any_element()
    }

    fn render_preview(
        &mut self,
        kind: Preview,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *t;
        let d = cx.global::<crate::style::Prefs>().d;
        // Every item fills the pane's content box exactly: pane width minus padding on both
        // sides and the divider line.
        let pw = f32::from(t.s(PREVIEW_W)) - 2.0 * f32::from(t.s(PREVIEW_PAD)) - 1.0;
        let ph = 200.0 * t.scale.min(1.1);
        let sf = window.scale_factor();
        let cell = crate::art::cell_px(d.art_scale, sf);
        let (gw, gh) = (
            ((pw * sf) as usize).div_ceil(cell),
            ((ph * sf) as usize).div_ceil(cell),
        );
        let note = |s: String| {
            div()
                .font_family(FONT_MONO)
                .text_size(t.s(11.0))
                .text_color(t.dim)
                .child(SharedString::from(s))
                .into_any_element()
        };
        let col = |children: Vec<AnyElement>| {
            div()
                .flex()
                .flex_col()
                .w(px(pw))
                .gap(t.s(10.0))
                .children(children)
                .into_any_element()
        };
        match kind {
            Preview::ArtScale => col(vec![
                self.preview_art_box(&t, pw, ph),
                note(format!(
                    "Art scale {}x: each dither cell is {} px on screen",
                    d.art_scale, cell
                )),
                note(format!(
                    "Grid {gw} x {gh} cells. Higher scale means chunkier art and a cheaper frame."
                )),
            ]),
            Preview::CardScale => {
                // A real game card at the current card scale, so the dither cell size is visible.
                let row = crate::backend::GameRow {
                    id: gl_core::GameId::new("pv-card-scale"),
                    title: "Sample game".into(),
                    installed: true,
                    providers: vec![],
                    playtime_secs: 0,
                    last_played: None,
                    tags: vec![],
                    genres: vec![],
                    hidden: false,
                    rating: None,
                    year: None,
                    hue: 205.0,
                    sat: 0.6,
                    extra: Default::default(),
                };
                let cw = (pw * 0.6).round();
                col(vec![
                    div().flex().justify_center().child(self.cover(&row, cw, &t, window, cx)).into_any_element(),
                    note(format!("Card scale {}x: each dither cell on a card is {} px on screen", d.card_scale, crate::art::cell_px(d.card_scale, sf))),
                ])
            }
            Preview::Particles => col(vec![
                self.preview_art_box(&t, pw, ph),
                note(if d.particles {
                    "Particles on: drifting specks, cursor repel, burst on Play".into()
                } else {
                    "Particles off".into()
                }),
            ]),
            Preview::Density => {
                let n = if d.particles {
                    (gw * gh) as f32 / d.density.max(1.0)
                } else {
                    0.0
                };
                col(vec![
                    self.preview_art_box(&t, pw, ph),
                    note(format!(
                        "{} particles = {} cells / {:.0}",
                        n as usize,
                        gw * gh,
                        d.density
                    )),
                ])
            }
            Preview::Motion => col(vec![
                self.preview_art_box(&t, pw, ph),
                note(format!(
                    "Motion {}   parallax {}   battery saver {}",
                    if d.motion { "on" } else { "off" },
                    if d.parallax && d.motion { "on" } else { "off" },
                    if d.battery_saver { "on" } else { "off" }
                )),
                note("Move the cursor over the preview.".into()),
            ]),
            Preview::Theme => {
                let pal = gl_art::Palette::for_theme(t.hue, t.sat.max(0.25), t.light);
                let sw: Vec<AnyElement> = std::iter::once(t.bg)
                    .chain(pal.0.iter().copied())
                    .map(|c| {
                        div()
                            .flex_1()
                            .h(t.s(28.0))
                            .bg(rgb_hsla(c, 1.0))
                            .border_1()
                            .border_color(t.border)
                            .into_any_element()
                    })
                    .collect();
                col(vec![
                    self.preview_art_box(&t, pw, ph * 0.7),
                    div().flex().children(sw).into_any_element(),
                    div()
                        .p(t.s(14.0))
                        .bg(t.surface_hsla())
                        .border_1()
                        .border_color(t.border)
                        .flex()
                        .flex_col()
                        .gap(t.s(10.0))
                        .child(div().text_size(t.s(15.0)).child("Sample card"))
                        .child(div().text_color(t.dim).child(
                            "Body text, dimmed text and an accent tinted by the selected game.",
                        ))
                        .child(
                            div()
                                .flex()
                                .gap(t.s(8.0))
                                .items_center()
                                .child(button("pv-btn", "Primary", BtnKind::Primary, &t))
                                .child(button("pv-btn2", "Ghost", BtnKind::Ghost, &t))
                                .child(chip("pv-chip", "chip", true, &t))
                                .child(tag("tag", &t)),
                        )
                        .into_any_element(),
                    note(format!(
                        "{} theme. Light inverts the art palette's lightness.",
                        if d.light { "Light" } else { "Dark" }
                    )),
                ])
            }
            Preview::Display => {
                let mock_row = |w: f32| div().h(t.s(10.0)).w(px(w)).bg(t.surface2_hsla());
                let s = d.display.ui_scale() * if d.compact { 0.9 } else { 1.0 };
                let inset = d.safe_frac();
                let mut screen = div()
                    .relative()
                    .w(px(pw))
                    .h(px(ph))
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.surface_hsla())
                    .p(px(10.0 * s))
                    .flex()
                    .flex_col()
                    .gap(px(6.0 * s * d.display.spacing()))
                    .child(div().h(px(14.0 * s)).w(px(80.0 * s)).bg(t.accent_dim))
                    .child(mock_row(pw * 0.8))
                    .child(mock_row(pw * 0.6))
                    .child(mock_row(pw * 0.7))
                    .child(
                        div()
                            .h(t.target(24.0))
                            .w(px(70.0 * s))
                            .bg(t.accent)
                            .border_2()
                            .border_color(if d.display.focus_first() {
                                t.accent_hi
                            } else {
                                t.accent
                            }),
                    );
                if inset > 0.0 {
                    screen = screen.child(
                        div()
                            .absolute()
                            .left(px(pw * inset))
                            .right(px(pw * inset))
                            .top(px(ph * inset))
                            .bottom(px(ph * inset))
                            .border_1()
                            .border_color(t.danger)
                            .child(
                                div()
                                    .absolute()
                                    .right(px(4.0))
                                    .bottom(px(2.0))
                                    .font_family(FONT_MONO)
                                    .text_size(px(9.5))
                                    .text_color(t.danger)
                                    .child(SharedString::from(format!(
                                        "safe area {:.1}%",
                                        inset * 100.0
                                    ))),
                            ),
                    );
                }
                col(vec![
                    screen.into_any_element(),
                    note(format!(
                        "UI scale x{:.2}   hit target {:.0} px   spacing x{:.2}",
                        s,
                        f32::from(t.target(32.0)),
                        d.display.spacing()
                    )),
                    note(format!(
                        "Mode: {:?}   focus-first: {}   fullscreen: {}",
                        d.display,
                        if d.display.focus_first() {
                            "on (ring always visible)"
                        } else {
                            "off (ring after keyboard or pad input)"
                        },
                        if d.fullscreen { "on" } else { "off" }
                    )),
                ])
            }
            Preview::Power => {
                let ps = self.power;
                let cur = d.battery_saver;
                let pct = ps
                    .percent
                    .map(|p| format!("{p}%"))
                    .unwrap_or_else(|| "unknown".into());
                let src = if !ps.has_battery {
                    "no battery (plugged in)"
                } else if ps.on_battery {
                    "on battery"
                } else {
                    "charging / plugged in"
                };
                let thr = self.prefs(cx).num("power.threshold");
                let frac = ps.percent.map(|p| p as f32 / 100.0).unwrap_or(1.0);
                col(vec![
                    div()
                        .p(t.s(14.0))
                        .bg(t.surface_hsla())
                        .border_1()
                        .border_color(if cur { t.accent } else { t.border })
                        .flex()
                        .flex_col()
                        .gap(t.s(8.0))
                        .child(div().text_size(t.s(15.0)).child(if cur {
                            "Battery saver is on"
                        } else {
                            "Battery saver is off"
                        }))
                        .child(
                            div()
                                .relative()
                                .w_full()
                                .h(t.s(12.0))
                                .border_1()
                                .border_color(t.border_strong)
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .bottom_0()
                                        .w(gpui::relative(frac.clamp(0.0, 1.0)))
                                        .bg(t.accent_dim),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(gpui::relative((thr as f32 / 100.0).clamp(0.0, 1.0)))
                                        .w(px(2.0))
                                        .bg(t.danger),
                                ),
                        )
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(t.s(11.0))
                                .text_color(t.dim)
                                .child(SharedString::from(format!(
                                    "{pct}, {src}. Threshold {thr:.0}%."
                                ))),
                        )
                        .into_any_element(),
                    self.preview_art_box(&t, pw, ph * 0.6),
                    note(format!(
                        "Hero {} fps   particles {}   drift {}   dissolve {}",
                        if cur { "15" } else { "30" },
                        if d.particles { "on" } else { "off" },
                        if d.motion { "on" } else { "off" },
                        if d.motion { "on" } else { "off" }
                    )),
                ])
            }
            Preview::Offline => {
                let off = self.prefs(cx).bool("general.offline");
                let line = |on: bool, text: &str| {
                    div()
                        .flex()
                        .items_center()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .w(t.s(8.0))
                                .h(t.s(8.0))
                                .bg(if on { t.ok } else { t.faint }),
                        )
                        .child(
                            div()
                                .text_size(t.s(12.5))
                                .text_color(if on { t.text } else { t.dim })
                                .child(SharedString::from(text.to_string())),
                        )
                        .into_any_element()
                };
                col(vec![
                    div()
                        .p(t.s(14.0))
                        .bg(t.surface_hsla())
                        .border_1()
                        .border_color(if off { t.accent } else { t.border })
                        .flex()
                        .flex_col()
                        .gap(t.s(8.0))
                        .child(div().text_size(t.s(15.0)).child(if off {
                            "Offline: network is off"
                        } else {
                            "Online: network allowed"
                        }))
                        .child(line(true, "Library, cached covers and hero art"))
                        .child(line(true, "Local folder scans and launching"))
                        .child(line(true, "Playtime tracking"))
                        .child(line(!off, "Metadata and art downloads"))
                        .child(line(!off, "Store account sync"))
                        .child(line(!off, "Update checks"))
                        .into_any_element(),
                    note("Items with a grey dot are paused while offline.".to_string()),
                ])
            }
            Preview::TvSafe => {
                let inset = if d.display == crate::style::DisplayMode::Tv {
                    d.tv_safe
                } else {
                    self.prefs(cx).num("display.tv_safe") as f32
                };
                let (w, h) = (pw, pw * 9.0 / 16.0);
                col(vec![
                    div()
                        .relative()
                        .w(px(w))
                        .h(px(h))
                        .border_1()
                        .border_color(t.border_strong)
                        .bg(t.surface2_hsla())
                        .child(
                            div()
                                .absolute()
                                .left(px(w * inset / 100.0))
                                .right(px(w * inset / 100.0))
                                .top(px(h * inset / 100.0))
                                .bottom(px(h * inset / 100.0))
                                .border_1()
                                .border_color(t.accent)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(t.dim)
                                .child("safe area"),
                        )
                        .into_any_element(),
                    note(format!(
                        "{inset:.1}% inset on every edge. Only applied in TV mode (now: {:?}).",
                        d.display
                    )),
                ])
            }
            Preview::Controller => self.controller_preview(&t, cx),
            Preview::LibraryView => {
                let cw = self.prefs(cx).num("library.cover_width") as f32;
                let mode = self.prefs(cx).string("library.view");
                let scale = 0.45;
                let cells: Vec<AnyElement> = (0..8)
                    .map(|i| {
                        let row = crate::backend::GameRow {
                            id: gl_core::GameId::new(format!("pv{i}")),
                            title: String::new(),
                            installed: true,
                            providers: vec![],
                            playtime_secs: 0,
                            last_played: None,
                            tags: vec![],
                            genres: vec![],
                            hidden: false,
                            rating: None,
                            year: None,
                            hue: (i * 47) as f32,
                            sat: 0.5,
                            extra: Default::default(),
                        };
                        if mode == "grid" {
                            self.art_box(
                                row.id.as_str(),
                                0,
                                row.hue,
                                row.sat,
                                ((cw * scale).round(), (t.cover_h(cw) * scale).round()),
                                gl_art::Mask::Cover,
                                &t,
                                window,
                                cx,
                            )
                        } else {
                            div()
                                .w(px(pw - 20.0))
                                .h(t.s(16.0))
                                .bg(t.surface2_hsla())
                                .border_1()
                                .border_color(t.border)
                                .into_any_element()
                        }
                    })
                    .collect();
                col(vec![
                    div()
                        .w(px(pw))
                        .h(px(ph + 40.0))
                        .overflow_hidden()
                        .border_1()
                        .border_color(t.border_strong)
                        .p(px(8.0))
                        .flex()
                        .flex_wrap()
                        .gap(px(8.0))
                        .children(cells)
                        .into_any_element(),
                    note(format!(
                        "View: {mode}   cover width {cw:.0}px (preview at {:.0}%)",
                        scale * 100.0
                    )),
                ])
            }
            Preview::None => div().into_any_element(),
        }
    }
}

#[allow(dead_code)]
fn _d(_: Dv) -> AnyElement {
    hairline(&Theme::new(
        &crate::style::Prefs::new(Default::default()).d,
        0.0,
        0.0,
    ))
}

#[cfg(test)]
mod enc_tests {
    use super::*;

    #[test]
    fn encryption_labels() {
        assert_eq!(
            encryption_status(Some(&json!(true))),
            ("Encrypted at rest (SQLCipher)", true)
        );
        assert!(!encryption_status(Some(&json!(false))).1);
        assert_eq!(encryption_status(None).0, "Encryption status unknown");
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use crate::schema::{Dv, Kind, find_def};
    use serde_json::json;

    fn layout(pairs: &[(&str, serde_json::Value)]) -> SettingsLayout {
        SettingsLayout::from_prefs(&crate::style::Prefs::new(pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()))
    }

    #[test]
    fn the_default_layout_is_the_original_one() {
        let l = layout(&[]);
        assert_eq!(l, SettingsLayout { nav_k: 1.0, preview: true, content_max: None });
        // Original: the preview appears from 1040 px wide.
        assert!(!l.preview_shown(1039.0) && l.preview_shown(1040.0) && l.preview_shown(2560.0));
        assert_eq!(NAV_W * l.nav_k, 230.0);
    }

    #[test]
    fn each_setting_changes_only_its_own_part() {
        let narrow = layout(&[("settings.nav_width", json!("narrow"))]);
        let wide = layout(&[("settings.nav_width", json!("wide"))]);
        assert!(narrow.nav_k < 1.0 && 1.0 < wide.nav_k);
        assert_eq!((narrow.preview, narrow.content_max), (true, None));
        let no_preview = layout(&[("settings.preview", json!(false))]);
        assert!(!no_preview.preview_shown(3000.0), "off stays off however wide the window is");
        assert_eq!((no_preview.nav_k, no_preview.content_max), (1.0, None));
        let comfy = layout(&[("settings.content_width", json!("comfortable"))]);
        assert_eq!(comfy.content_max, Some(COMFORTABLE_W));
        assert_eq!((comfy.nav_k, comfy.preview), (1.0, true));
        // Unknown stored values fall back to the originals.
        let odd = layout(&[("settings.nav_width", json!("nope")), ("settings.content_width", json!("nope"))]);
        assert_eq!((odd.nav_k, odd.content_max), (1.0, None));
    }

    #[test]
    fn the_settings_exist_with_the_right_options_and_defaults() {
        let choices = |key: &str| match find_def(key).map(|d| d.kind) {
            Some(Kind::Choice(o)) => o.iter().map(|(v, _)| *v).collect::<Vec<_>>(),
            _ => panic!("{key} must be a Choice"),
        };
        assert_eq!(choices("settings.nav_width"), ["narrow", "standard", "wide"]);
        assert_eq!(choices("settings.content_width"), ["full", "comfortable"]);
        assert_eq!(find_def("settings.nav_width").map(|d| d.default), Some(Dv::S("standard")));
        assert_eq!(find_def("settings.content_width").map(|d| d.default), Some(Dv::S("full")));
        assert_eq!(find_def("settings.preview").map(|d| d.default), Some(Dv::B(true)));
        // The content stays wide enough for a row's label and control at the largest UI size.
        assert!(COMFORTABLE_W >= 720.0);
    }
}
