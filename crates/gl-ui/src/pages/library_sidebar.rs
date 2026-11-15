//! Left (or right) sidebar of the library, full height beside the header: All games, then the
//! sections in the order set in Settings > Library layout (smart and manual collections, tags,
//! status, stores, platforms, genres).

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};

use crate::{
    app::AppRoot,
    backend::InstalledFilter,
    components::{BtnKind, InputOutcome, button, input_box, scrollbar},
    layout,
    rules::{Scope, USER_SMART_BASE},
    schema::Section,
    style::{FONT_MONO, Theme, rgb_hsla, transparent},
};

pub const SIDEBAR_W: f32 = 232.0;
/// Genres listed before the rest are cut off (most common first).
const MAX_GENRES: usize = 30;

impl AppRoot {
    #[allow(clippy::too_many_arguments)]
    fn side_row(&self, id: String, label: String, count: Option<usize>, active: bool, t: &Theme, on_click: impl Fn(&mut AppRoot, &mut Context<AppRoot>) + 'static, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = *t;
        // Row counts are optional; the status rows' own text (such as the hidden-games toggle) is not.
        let count = count.filter(|_| self.prefs(cx).bool("library.sidebar_counts"));
        div()
            .id(SharedString::from(id.clone()))
            .group(SharedString::from(id))
            .w_full()
            .min_h(t.s(28.0))
            .px(t.s(10.0))
            .flex()
            .items_center()
            .gap(t.s(6.0))
            .cursor_pointer()
            .border_l_2()
            .border_color(if active { t.sel_rail() } else { transparent() })
            .bg(if active { t.sel_bg(0.14) } else { transparent() })
            .text_size(t.s(12.5))
            .text_color(if active { t.text } else { t.dim })
            .hover(move |s| s.bg(t.tinted(0.08)).text_color(t.text))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| on_click(this, cx)))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(SharedString::from(label)))
            .children(count.map(|n| div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(n.to_string()))))
    }

    /// Collapsible section header. `lit` marks a collapsed section that still has an active
    /// filter inside; `extra` is a trailing control (a "+" button).
    fn side_section(&self, key: &'static str, label: &str, lit: bool, extra: Option<AnyElement>, t: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = *t;
        let open = !self.org.collapsed.contains(key);
        div()
            .id(SharedString::from(format!("sb-sec-{key}")))
            .w_full()
            .px(t.s(10.0))
            .pt(t.s(14.0))
            .pb(t.s(4.0))
            .flex()
            .items_center()
            .gap(t.s(6.0))
            .cursor_pointer()
            .font_family(FONT_MONO)
            .text_size(t.s(10.5))
            .text_color(t.faint)
            .hover(move |s| s.text_color(t.dim))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if !this.org.collapsed.remove(key) {
                    this.org.collapsed.insert(key);
                }
                cx.notify();
            }))
            .child(if open { "\u{25BE}" } else { "\u{25B8}" })
            .child(div().flex_1().child(SharedString::from(label.to_uppercase())))
            .children((lit && !open).then(|| div().text_color(t.accent_hi).child("\u{25CF}")))
            .children(extra)
    }

    fn side_plus(&self, id: &str, t: &Theme, cx: &mut Context<Self>, f: impl Fn(&mut AppRoot, &mut Context<AppRoot>) + 'static) -> AnyElement {
        let t = *t;
        div()
            .id(SharedString::from(id.to_string()))
            .px(t.s(6.0))
            .cursor_pointer()
            .text_color(t.dim)
            .text_size(t.s(14.0))
            .hover(move |s| s.text_color(t.accent_hi))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                f(this, cx)
            }))
            .child("+")
            .into_any_element()
    }

    /// "Edit" at the end of the selected row. Stops the click from selecting the row.
    ///
    /// It is only added to the active row, like the platform's "Make collection": toggling
    /// `display` on hover instead makes gpui paint children it never laid out (a panic when a page
    /// appears under a stationary cursor).
    fn side_edit(&self, id: String, t: &Theme, cx: &mut Context<Self>, f: impl Fn(&mut AppRoot, &mut Context<AppRoot>) + 'static) -> AnyElement {
        let t = *t;
        div()
            .id(SharedString::from(id))
            .px(t.s(4.0))
            .cursor_pointer()
            .text_size(t.s(11.0))
            .text_color(t.accent_hi)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                f(this, cx)
            }))
            .child("Edit")
            .into_any_element()
    }

    /// Small text button at the end of a row (stops the click from selecting the row).
    fn side_action(&self, id: String, label: &str, t: &Theme, cx: &mut Context<Self>, f: impl Fn(&mut AppRoot, &mut Context<AppRoot>) + 'static) -> AnyElement {
        let t = *t;
        div()
            .id(SharedString::from(id))
            .px(t.s(4.0))
            .text_size(t.s(11.0))
            .text_color(t.accent_hi)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                f(this, cx)
            }))
            .child(SharedString::from(label.to_string()))
            .into_any_element()
    }

    fn side_hint(&self, text: &str, t: &Theme) -> AnyElement {
        div().px(t.s(10.0)).py(t.s(4.0)).text_size(t.s(11.5)).text_color(t.faint).child(SharedString::from(text.to_string())).into_any_element()
    }

    pub fn render_lib_sidebar(&mut self, t: &Theme, window: &mut Window, right: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let scope = self.org.scope.clone();
        let mut col = div().w_full().flex().flex_col().pb(t.s(12.0));

        col = col.child(self.side_row("sb-all".into(), "All games".into(), Some(self.org.pool.len()), scope == Scope::All, &t, |this, cx| this.set_scope(Scope::All, cx), cx));

        let order = layout::sidebar_order(&layout::string_list(&self.prefs(cx).get(layout::KEY_SIDEBAR_ORDER)));
        for key in order {
            col = match key.as_str() {
                "smart" => self.smart_section(col, &t, cx),
                "collections" => self.collections_section(col, &t, window, cx),
                "tags" => self.tags_section(col, &t, cx),
                "status" => self.status_section(col, &t, cx),
                "stores" => self.stores_section(col, &t, cx),
                "platforms" => self.platforms_section(col, &t, cx),
                "genres" => self.genres_section(col, &t, cx),
                _ => col,
            };
        }

        // Actions.
        let mut actions = div().w_full().px(t.s(10.0)).pt(t.s(14.0)).flex().flex_col().gap(t.s(6.0));
        if self.sidebar_filters_active() {
            actions = actions.child(button("sb-clear-filters", "Clear filters", BtnKind::Subtle, &t).h(t.target(28.0)).text_size(t.s(11.5)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.clear_filters(cx))));
        }
        if self.filters_active() {
            actions = actions.child(
                button("sb-save-filters", "Save filters as smart collection", BtnKind::Ghost, &t)
                    .h(t.target(28.0))
                    .text_size(t.s(11.5))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_filters_as_smart(cx))),
            );
        }
        col = col.child(actions);

        let frame = div().relative().w(gpui::px(sidebar_width(&t))).h_full().flex_none().bg(rgb_hsla(t.bg, 0.94)).border_color(t.border);
        let frame = if right { frame.border_l_1() } else { frame.border_r_1() };
        frame
            .child(div().id("lib-sidebar").size_full().overflow_y_scroll().track_scroll(&self.org.side_scroll).child(div().pt(t.s(8.0)).font_weight(FontWeight::NORMAL).child(col)))
            .child(scrollbar("sb-lib-side", &self.org.side_scroll, &t))
            .into_any_element()
    }

    fn smart_section(&mut self, mut col: gpui::Div, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let t = *t;
        let scope = self.org.scope.clone();
        let plus = self.side_plus("sb-smart-new", &t, cx, |this, cx| this.open_rule_editor(None, cx));
        col = col.child(self.side_section("smart", "Smart collections", matches!(scope, Scope::Smart(_)), Some(plus), &t, cx));
        if !self.org.collapsed.contains("smart") {
            for s in self.org.all_smart() {
                let id = s.id;
                let n = self.org.smart_counts.get(&id).copied();
                let active = scope == Scope::Smart(id);
                let mut row = self.side_row(format!("sb-smart-{id}"), s.name.clone(), n, active, &t, move |this, cx| this.set_scope(Scope::Smart(id), cx), cx);
                if active && id >= USER_SMART_BASE {
                    row = row.child(self.side_edit(format!("sb-smart-edit-{id}"), &t, cx, move |this, cx| this.open_rule_editor(Some(id), cx)));
                }
                col = col.child(row);
            }
        }
        col
    }

    fn collections_section(&mut self, mut col: gpui::Div, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let t = *t;
        let scope = self.org.scope.clone();
        let plus = self.side_plus("sb-coll-new", &t, cx, |this, cx| {
            this.org.adding = !this.org.adding;
            this.org.new_coll.clear();
            this.org.collapsed.remove("collections");
            cx.notify();
        });
        col = col.child(self.side_section("collections", "Collections", matches!(scope, Scope::Collection(_)), Some(plus), &t, cx));
        if self.org.collapsed.contains("collections") {
            return col;
        }
        if self.org.adding {
            let focused = self.org.new_coll.focus.is_focused(window);
            col = col.child(
                div().w_full().px(t.s(8.0)).pb(t.s(4.0)).child(
                    input_box("sb-coll-input", &self.org.new_coll, "New collection (Enter)", focused, &t).on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        match AppRoot::input_key(ev, &mut this.org.new_coll, cx) {
                            InputOutcome::Submit => this.org_submit_collection(cx),
                            InputOutcome::Cancel => {
                                this.org.adding = false;
                                window.focus(&this.focus, cx);
                                cx.notify();
                            }
                            InputOutcome::Changed | InputOutcome::Moved => cx.notify(),
                            InputOutcome::Ignored => {}
                        }
                    })),
                ),
            );
        }
        if self.org.collections.is_empty() && !self.org.adding {
            col = col.child(self.side_hint("None yet. Press + or right-click a game.", &t));
        }
        for c in self.org.collections.clone() {
            let id = c.id;
            let n = self.org.coll_counts.get(&id).copied().unwrap_or(0);
            let active = scope == Scope::Collection(id);
            let mut row = self.side_row(format!("sb-coll-{id}"), c.name.clone(), Some(n), active, &t, move |this, cx| this.set_scope(Scope::Collection(id), cx), cx);
            if active {
                row = row.child(self.side_edit(format!("sb-coll-edit-{id}"), &t, cx, move |this, cx| this.open_coll_editor(id, cx)));
            }
            col = col.child(row);
        }
        col
    }

    fn tags_section(&mut self, mut col: gpui::Div, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let t = *t;
        let scope = self.org.scope.clone();
        if self.org.tags.is_empty() {
            return col;
        }
        col = col.child(self.side_section("tags", "Tags", matches!(scope, Scope::Tag(_)), None, &t, cx));
        if !self.org.collapsed.contains("tags") {
            for tg in self.org.tags.clone() {
                let active = matches!(&scope, Scope::Tag(x) if x == &tg);
                let n = self.org.pool.iter().filter(|r| r.tags.iter().any(|x| x == &tg)).count();
                let tgc = tg.clone();
                col = col.child(self.side_row(format!("sb-tag-{tg}"), tg, Some(n), active, &t, move |this, cx| this.set_scope(Scope::Tag(tgc.clone()), cx), cx));
            }
        }
        col
    }

    fn status_section(&mut self, mut col: gpui::Div, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let t = *t;
        let f = self.lib.filter.clone();
        let installed_n = self.org.pool.iter().filter(|r| r.installed).count();
        let total = self.org.pool.len();
        let status_lit = f.installed != InstalledFilter::Any || f.include_hidden;
        col = col.child(self.side_section("status", "Status", status_lit, None, &t, cx));
        if !self.org.collapsed.contains("status") {
            let opts = [("any", "Any", InstalledFilter::Any, total), ("inst", "Installed", InstalledFilter::Installed, installed_n), ("not", "Not installed", InstalledFilter::NotInstalled, total - installed_n)];
            for (key, label, val, n) in opts {
                col = col.child(self.side_row(format!("sf-status-{key}"), label.into(), Some(n), f.installed == val, &t, move |this, cx| {
                    this.lib.filter.installed = val;
                    this.lib_changed(cx);
                }, cx));
            }
            let mark = if f.include_hidden { "\u{25A0}" } else { "\u{25A1}" };
            col = col.child(self.side_row("sf-hidden".into(), format!("{mark} Show hidden"), None, f.include_hidden, &t, |this, cx| {
                this.lib.filter.include_hidden = !this.lib.filter.include_hidden;
                this.lib_changed(cx);
            }, cx));
        }
        col
    }

    /// Stores (connected only); the "+" opens Settings > Stores & accounts.
    fn stores_section(&mut self, mut col: gpui::Div, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let t = *t;
        let f = self.lib.filter.clone();
        let plus = self.side_plus("sf-store-add", &t, cx, |this, cx| this.open_section(Section::Stores, cx));
        col = col.child(self.side_section("stores", "Stores", !f.providers.is_empty(), Some(plus), &t, cx));
        if self.org.collapsed.contains("stores") {
            return col;
        }
        if self.org.stores.is_empty() {
            return col.child(self.side_hint("No stores connected. Press + to add one.", &t));
        }
        for (id, name) in self.org.stores.clone() {
            let n = self.org.pool.iter().filter(|r| r.providers.contains(&id)).count();
            let active = f.providers.contains(&id);
            let pid = id.clone();
            col = col.child(self.side_row(format!("sf-store-{id}"), name, Some(n), active, &t, move |this, cx| {
                if let Some(p) = this.lib.filter.providers.iter().position(|x| x == &pid) {
                    this.lib.filter.providers.remove(p);
                } else {
                    this.lib.filter.providers.push(pid.clone());
                }
                this.lib_changed(cx);
            }, cx));
        }
        col
    }

    /// Platforms: one entry per console; the "+" opens Settings > Emulators.
    fn platforms_section(&mut self, mut col: gpui::Div, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let t = *t;
        let plus = self.side_plus("sf-plat-add", &t, cx, |this, cx| this.open_section(Section::Emulators, cx));
        col = col.child(self.side_section("platforms", "Platforms", self.org.platform.is_some(), Some(plus), &t, cx));
        if self.org.collapsed.contains("platforms") {
            return col;
        }
        if self.org.platforms.is_empty() {
            return col.child(self.side_hint("No emulated games. Press + to set up an emulator.", &t));
        }
        for p in self.org.platforms.clone() {
            let n = self.platform_count(&p);
            let active = self.org.platform.as_deref() == Some(p.id.as_str());
            let pid = p.id.clone();
            let mut row = self.side_row(format!("sf-plat-{}", p.id), p.name.clone(), Some(n), active, &t, move |this, cx| {
                this.org.platform = if this.org.platform.as_deref() == Some(pid.as_str()) { None } else { Some(pid.clone()) };
                this.lib.sel = 0;
                this.lib_changed(cx);
            }, cx);
            if active {
                let pid = p.id.clone();
                row = row.child(self.side_action(format!("sf-plat-coll-{}", p.id), "Make collection", &t, cx, move |this, cx| this.org_platform_to_collection(&pid, cx)));
            }
            col = col.child(row);
        }
        col
    }

    /// Genres, most common first.
    fn genres_section(&mut self, mut col: gpui::Div, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let t = *t;
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for r in &self.org.pool {
            for g in &r.genres {
                *counts.entry(g.clone()).or_default() += 1;
            }
        }
        if counts.is_empty() {
            return col;
        }
        let mut genres: Vec<(String, usize)> = counts.into_iter().collect();
        genres.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        genres.truncate(MAX_GENRES);
        col = col.child(self.side_section("genres", "Genres", self.org.genre.is_some(), None, &t, cx));
        if !self.org.collapsed.contains("genres") {
            for (g, n) in genres {
                let active = self.org.genre.as_deref() == Some(g.as_str());
                let gc = g.clone();
                col = col.child(self.side_row(format!("sf-genre-{g}"), g, Some(n), active, &t, move |this, cx| {
                    this.org.genre = if this.org.genre.as_deref() == Some(gc.as_str()) { None } else { Some(gc.clone()) };
                    this.lib.sel = 0;
                    this.lib_changed(cx);
                }, cx));
            }
        }
        col
    }

    /// Width the sidebar takes, for column math.
    pub fn sidebar_px(t: &Theme) -> f32 {
        sidebar_width(t) + 1.0
    }
}

/// The sidebar's width in px: one function for the frame and for the library's column math, so the
/// grid is always laid out for the width the sidebar really has.
pub fn sidebar_width(t: &Theme) -> f32 {
    f32::from(t.s(SIDEBAR_W * t.sidebar_k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{Prefs, sidebar_width_factor};
    use serde_json::json;

    fn theme(width: &str, display: &str) -> Theme {
        let p = Prefs::new([("library.sidebar_width".to_string(), json!(width)), ("display.mode".to_string(), json!(display))].into());
        Theme::new(&p.d, 200.0, 0.5)
    }

    #[test]
    fn sidebar_width_setting_scales_the_sidebar_and_standard_is_the_original() {
        let Some(crate::schema::Kind::Choice(opts)) = crate::schema::find_def("library.sidebar_width").map(|d| d.kind) else {
            panic!("library.sidebar_width must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), ["narrow", "standard", "wide"]);
        assert_eq!(crate::schema::find_def("library.sidebar_width").map(|d| d.default), Some(crate::schema::Dv::S("standard")));
        assert_eq!(sidebar_width_factor("nope"), 1.0);
        for mode in ["desktop", "handheld", "tv"] {
            let (n, s, w) = (sidebar_width(&theme("narrow", mode)), sidebar_width(&theme("standard", mode)), sidebar_width(&theme("wide", mode)));
            assert!(n < s && s < w, "{mode}: {n} {s} {w}");
            // Standard is exactly what the constant always produced.
            assert_eq!(s, f32::from(theme("standard", mode).s(SIDEBAR_W)), "{mode}");
            // The column math reserves the width plus the 1px border, whatever the width.
            assert_eq!(AppRoot::sidebar_px(&theme("wide", mode)), w + 1.0);
        }
        assert_eq!(sidebar_width(&theme("standard", "desktop")), 232.0);
    }

    #[test]
    fn sidebar_counts_default_on() {
        assert_eq!(crate::schema::find_def("library.sidebar_counts").map(|d| d.default), Some(crate::schema::Dv::B(true)));
    }
}
