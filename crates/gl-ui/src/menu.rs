//! Profile dropdown (top right) and the custom window controls that replace the OS title bar.
//!
//! The menu is an overlay that owns navigation while open (like the palette): Up/Down move,
//! Accept runs, Right opens the profile switcher, Left/Back steps out, Menu closes. It is
//! reachable by mouse, by focusing the `top-profile` button, or by `ToggleProfileMenu`.

use gl_core::ProfileId;
use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowControlArea, div, px,
};

use crate::{
    app::{AppRoot, Nav, Route, mix_hue},
    schema::Section,
    style::{FONT_MONO, Theme, rgb_hsla, transparent},
};

/// Whether the app draws its own title bar (Windows, macOS). Elsewhere the OS keeps its own.
pub const CUSTOM_CHROME: bool = cfg!(any(target_os = "windows", target_os = "macos"));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Main,
    Switch,
}

#[derive(Clone, Copy, Debug)]
pub struct MenuState {
    pub level: Level,
    pub sel: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MenuAct {
    ViewProfile,
    Switch,
    Lock,
    Settings,
    Stores,
    Emulators,
    Updates,
    Quit,
    SwitchTo(ProfileId),
}

#[derive(Clone, Debug)]
pub struct MenuItem {
    pub act: MenuAct,
    pub label: String,
    pub hint: String,
    pub sep: bool,
    pub chevron: bool,
}

fn item(act: MenuAct, label: &str, hint: &str) -> MenuItem {
    MenuItem { act, label: label.into(), hint: hint.into(), sep: false, chevron: false }
}

impl AppRoot {
    pub fn menu_items(&self, level: Level) -> Vec<MenuItem> {
        match level {
            Level::Main => {
                let mut v = vec![
                    item(MenuAct::ViewProfile, "View profile", "Ctrl 3"),
                    MenuItem { chevron: true, ..item(MenuAct::Switch, "Switch profile", "") },
                    item(MenuAct::Lock, "Lock / all profiles", ""),
                    MenuItem { sep: true, ..item(MenuAct::Settings, "Settings", "Ctrl ,") },
                    item(MenuAct::Stores, "Stores & accounts", ""),
                    item(MenuAct::Emulators, "Emulators", ""),
                ];
                let upd = self.backend.update_available().map(|v| format!("{v} available")).unwrap_or_default();
                v.push(MenuItem { sep: true, ..item(MenuAct::Updates, "Check for updates", &upd) });
                v.push(item(MenuAct::Quit, "Quit", ""));
                v
            }
            Level::Switch => {
                let cur = self.profile.as_ref().map(|p| p.id.clone());
                self.profiles
                    .iter()
                    .filter(|p| Some(&p.id) != cur.as_ref())
                    .map(|p| item(MenuAct::SwitchTo(p.id.clone()), &p.name, if p.has_pin { "PIN" } else { "" }))
                    .collect()
            }
        }
    }

    pub fn toggle_profile_menu(&mut self, cx: &mut Context<Self>) {
        if matches!(self.route, Route::Profiles) {
            return;
        }
        self.menu = if self.menu.is_some() { None } else { Some(MenuState { level: Level::Main, sel: 0 }) };
        cx.notify();
    }

    pub fn menu_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.menu else { return };
        let items = self.menu_items(m.level);
        let last = items.len().saturating_sub(1);
        let set = |this: &mut Self, m: MenuState| this.menu = Some(m);
        match nav {
            Nav::Up => set(self, MenuState { sel: if m.sel == 0 { last } else { m.sel - 1 }, ..m }),
            Nav::Down => set(self, MenuState { sel: if m.sel >= last { 0 } else { m.sel + 1 }, ..m }),
            Nav::PagePrev => set(self, MenuState { sel: 0, ..m }),
            Nav::PageNext => set(self, MenuState { sel: last, ..m }),
            Nav::Right => {
                if items.get(m.sel).is_some_and(|i| i.act == MenuAct::Switch) {
                    self.menu_run(MenuAct::Switch, window, cx);
                    return;
                }
            }
            Nav::Left => {
                if m.level == Level::Switch {
                    set(self, MenuState { level: Level::Main, sel: 1 });
                }
            }
            Nav::Back => {
                if m.level == Level::Switch {
                    set(self, MenuState { level: Level::Main, sel: 1 });
                } else {
                    self.menu = None;
                    window.focus(&self.focus, cx);
                }
            }
            Nav::Menu => {
                self.menu = None;
                window.focus(&self.focus, cx);
            }
            Nav::Accept => {
                if let Some(it) = items.get(m.sel) {
                    self.menu_run(it.act.clone(), window, cx);
                }
                return;
            }
            Nav::Alt => {}
        }
        cx.notify();
    }

    pub(crate) fn open_section(&mut self, s: Section, cx: &mut Context<Self>) {
        if self.settings.section != s {
            self.settings.section = s;
            self.settings.search.clear();
            self.settings.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        }
        self.go(Route::Settings, cx);
    }

    pub fn menu_run(&mut self, act: MenuAct, window: &mut Window, cx: &mut Context<Self>) {
        if act == MenuAct::Switch {
            self.menu = Some(MenuState { level: Level::Switch, sel: 0 });
            cx.notify();
            return;
        }
        self.menu = None;
        window.focus(&self.focus, cx);
        match act {
            MenuAct::ViewProfile => self.go(Route::Profile, cx),
            MenuAct::Lock => self.lock(cx),
            MenuAct::Settings => self.go(Route::Settings, cx),
            MenuAct::Stores => self.open_section(Section::Stores, cx),
            MenuAct::Emulators => self.open_section(Section::Emulators, cx),
            MenuAct::Updates => self.check_updates(cx),
            MenuAct::Quit => {
                self.flush_writes();
                cx.quit();
            }
            MenuAct::SwitchTo(id) => {
                let (idx, has_pin) = self.profiles.iter().position(|p| p.id == id).map(|i| (i, self.profiles[i].has_pin)).unwrap_or((0, false));
                self.lock(cx);
                if has_pin {
                    self.picker.sel = idx;
                    self.picker.pin_for = Some(id);
                    self.fx.borrow_mut().focused = None;
                    window.focus(&self.picker.pin.focus, cx);
                } else {
                    self.begin_unlock(&id, None, window, cx);
                }
            }
            MenuAct::Switch => {}
        }
        cx.notify();
    }

    /// The dropdown and its click-away scrim. `top` is the bar height it hangs from.
    pub fn render_profile_menu(&mut self, t: &Theme, top: gpui::Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.menu?;
        let t = *t;
        let items = self.menu_items(m.level);
        let hue = self.profile.as_ref().map(|p| p.hue).unwrap_or(190.0);
        let name = self.profile.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        let initial = name.chars().next().unwrap_or('?').to_uppercase().to_string();
        let row_h = t.target(32.0);

        let header: AnyElement = if m.level == Level::Main {
            div()
                .flex()
                .items_center()
                .gap(t.s(10.0))
                .px(t.s(12.0))
                .py(t.s(10.0))
                .border_b_1()
                .border_color(t.border)
                .child(
                    div()
                        .w(t.s(32.0))
                        .h(t.s(32.0))
                        .rounded(t.avatar_radius(32.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgb_hsla(mix_hue(&t, hue), 1.0))
                        .text_color(t.on_accent)
                        .child(SharedString::from(initial)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().text_color(t.text).child(SharedString::from(name)))
                        .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child("Signed in")),
                )
                .into_any_element()
        } else {
            div()
                .px(t.s(12.0))
                .py(t.s(8.0))
                .border_b_1()
                .border_color(t.border)
                .font_family(FONT_MONO)
                .text_size(t.s(10.5))
                .text_color(t.faint)
                .child("\u{2039} SWITCH PROFILE")
                .into_any_element()
        };

        let rows = items.into_iter().enumerate().flat_map(|(i, it)| {
            let sep = (it.sep && i > 0).then(|| div().w_full().h(px(1.0)).my(t.s(3.0)).bg(t.border).into_any_element());
            let act = it.act.clone();
            let sel = i == m.sel;
            let right = if it.chevron { "\u{203a}".to_string() } else { it.hint.clone() };
            let row = div()
                .id(SharedString::from(format!("menu-{i}")))
                .w_full()
                .h(row_h)
                .px(t.s(12.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(t.s(16.0))
                .cursor_pointer()
                .bg(if sel { t.sel_bg(0.16) } else { transparent() })
                .border_l_2()
                .border_color(if sel { t.sel_rail() } else { transparent() })
                .hover(move |s| s.bg(t.tinted(0.10)))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.menu_run(act.clone(), window, cx)))
                .child(div().whitespace_nowrap().text_color(if matches!(it.act, MenuAct::Quit) { t.danger } else { t.text }).child(SharedString::from(it.label)))
                .child(div().flex_none().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(right)))
                .into_any_element();
            sep.into_iter().chain(std::iter::once(row))
        });
        let empty = (m.level == Level::Switch && self.menu_items(Level::Switch).is_empty()).then(|| {
            div().px(t.s(12.0)).py(t.s(10.0)).text_color(t.dim).child("No other profiles").into_any_element()
        });

        Some(
            div()
                .id("menu-scrim")
                .absolute()
                .top(top)
                .left_0()
                .right_0()
                .bottom_0()
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.menu = None;
                    window.focus(&this.focus, cx);
                    cx.notify();
                }))
                .child(
                    div()
                        .id("menu-panel")
                        .absolute()
                        .top(t.s(2.0))
                        .right(t.s(12.0))
                        .w(t.s(260.0))
                        .flex()
                        .flex_col()
                        .bg(t.surface_hsla())
                        .border_1()
                        .border_color(t.border_strong)
                        .shadow(t.glow(0.8))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(header)
                        .children(rows)
                        .children(empty),
                )
                .into_any_element(),
        )
    }

    /// Minimize / maximize / close for the frameless window. On Windows the OS performs the
    /// actions through the hit-test areas (this also gives snap layouts and caption double click).
    pub fn render_window_controls(&self, t: &Theme, window: &Window, h: gpui::Pixels) -> Option<AnyElement> {
        if !cfg!(target_os = "windows") || window.is_fullscreen() {
            return None;
        }
        let t = *t;
        let maxed = window.is_maximized();
        let w = t.s(46.0);
        let ink = t.dim;
        // Every glyph is built from 1px pieces in a shared 10x10 box so the three buttons have the
        // same optical size and centre, and follow the cell's hover colour through a group.
        let piece = |group: &'static str, danger: bool| {
            let hover = if danger { t.on_accent } else { t.text };
            div().absolute().bg(ink).group_hover(group, move |s| s.bg(hover))
        };
        let outline = |group: &'static str| {
            let hover = t.text;
            div().absolute().border_1().border_color(ink).group_hover(group, move |s| s.border_color(hover))
        };
        let cell = |id: &'static str, area: WindowControlArea, glyph: AnyElement, danger: bool| {
            div()
                .id(id)
                .group(id)
                .w(w)
                .h(h)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .window_control_area(area)
                .hover(move |s| if danger { s.bg(t.danger) } else { s.bg(t.tinted(0.14)) })
                .child(div().relative().flex_none().w(px(10.0)).h(px(10.0)).child(glyph))
        };
        let line = piece("wc-min", false).left_0().top(px(5.0)).w(px(10.0)).h(px(1.0)).into_any_element();
        let boxed = if maxed {
            div()
                .absolute()
                .size_full()
                .child(outline("wc-max").top_0().right_0().w(px(8.0)).h(px(8.0)))
                .child(outline("wc-max").bottom_0().left_0().w(px(8.0)).h(px(8.0)).bg(t.bg_hsla()))
                .into_any_element()
        } else {
            outline("wc-max").size_full().into_any_element()
        };
        let mut cross = div().absolute().size_full();
        for i in 0..10 {
            let f = i as f32;
            cross = cross
                .child(piece("wc-close", true).left(px(f)).top(px(f)).w(px(1.0)).h(px(1.0)))
                .child(piece("wc-close", true).left(px(9.0 - f)).top(px(f)).w(px(1.0)).h(px(1.0)));
        }
        let cross = cross.into_any_element();
        Some(
            div()
                .flex()
                .flex_none()
                .h(h)
                .child(cell("wc-min", WindowControlArea::Min, line, false))
                .child(cell("wc-max", WindowControlArea::Max, boxed, false))
                .child(cell("wc-close", WindowControlArea::Close, cross, true))
                .into_any_element(),
        )
    }
}
