//! Left sidebar of the library: All games, built-in and saved smart collections,
//! manual collections and tags.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};

use crate::{
    app::AppRoot,
    components::{BtnKind, InputOutcome, button, input_box, scrollbar},
    rules::{Scope, USER_SMART_BASE},
    style::{FONT_MONO, Theme, rgb_hsla, transparent},
};

pub const SIDEBAR_W: f32 = 220.0;

impl AppRoot {
    #[allow(clippy::too_many_arguments)]
    fn side_row(&self, id: String, label: String, count: Option<usize>, active: bool, t: &Theme, on_click: impl Fn(&mut AppRoot, &mut Context<AppRoot>) + 'static, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = *t;
        div()
            .id(SharedString::from(id))
            .w_full()
            .min_h(t.s(28.0))
            .px(t.s(10.0))
            .flex()
            .items_center()
            .gap(t.s(6.0))
            .cursor_pointer()
            .border_l_2()
            .border_color(if active { t.accent } else { transparent() })
            .bg(if active { t.tinted(0.14) } else { transparent() })
            .text_size(t.s(12.5))
            .text_color(if active { t.text } else { t.dim })
            .hover(move |s| s.bg(t.tinted(0.08)).text_color(t.text))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| on_click(this, cx)))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(SharedString::from(label)))
            .children(count.map(|n| div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(n.to_string()))))
    }

    fn side_header(&self, label: &str, t: &Theme) -> gpui::Div {
        div().w_full().px(t.s(10.0)).pt(t.s(14.0)).pb(t.s(4.0)).flex().items_center().justify_between().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(label.to_uppercase()))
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
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| f(this, cx)))
            .child("+")
            .into_any_element()
    }

    pub fn render_lib_sidebar(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let scope = self.org.scope.clone();
        let mut col = div().w_full().flex().flex_col().pb(t.s(12.0));

        col = col.child(self.side_row("sb-all".into(), "All games".into(), Some(self.org.pool.len()), scope == Scope::All, &t, |this, cx| this.set_scope(Scope::All, cx), cx));

        // Smart collections.
        col = col.child(self.side_header("Smart collections", &t).child(self.side_plus("sb-smart-new", &t, cx, |this, cx| this.open_rule_editor(None, cx))));
        for s in self.org.all_smart() {
            let id = s.id;
            let n = self.org.smart_counts.get(&id).copied();
            let active = scope == Scope::Smart(id);
            let mut row = self.side_row(format!("sb-smart-{id}"), s.name.clone(), n, active, &t, move |this, cx| this.set_scope(Scope::Smart(id), cx), cx);
            if id >= USER_SMART_BASE && active {
                row = row.child(
                    div()
                        .id(SharedString::from(format!("sb-smart-edit-{id}")))
                        .px(t.s(4.0))
                        .text_size(t.s(11.0))
                        .text_color(t.accent_hi)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.open_rule_editor(Some(id), cx);
                        }))
                        .child("Edit"),
                );
            }
            col = col.child(row);
        }

        // Manual collections.
        col = col.child(self.side_header("Collections", &t).child(self.side_plus("sb-coll-new", &t, cx, |this, cx| {
            this.org.adding = !this.org.adding;
            this.org.renaming = None;
            this.org.new_coll.clear();
            cx.notify();
        })));
        if self.org.adding {
            let focused = self.org.new_coll.focus.is_focused(window);
            col = col.child(
                div().w_full().px(t.s(8.0)).pb(t.s(4.0)).child(
                    input_box("sb-coll-input", &self.org.new_coll, if self.org.renaming.is_some() { "Rename (Enter)" } else { "New collection (Enter)" }, focused, &t).on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        match AppRoot::input_key(ev, &mut this.org.new_coll, cx) {
                            InputOutcome::Submit => this.org_submit_collection(cx),
                            InputOutcome::Cancel => {
                                this.org.adding = false;
                                this.org.renaming = None;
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
            col = col.child(div().px(t.s(10.0)).py(t.s(4.0)).text_size(t.s(11.5)).text_color(t.faint).child("None yet. Press + or right-click a game."));
        }
        for c in self.org.collections.clone() {
            let id = c.id;
            let n = self.org.coll_counts.get(&id).copied().unwrap_or(0);
            col = col.child(self.side_row(format!("sb-coll-{id}"), c.name.clone(), Some(n), scope == Scope::Collection(id), &t, move |this, cx| this.set_scope(Scope::Collection(id), cx), cx));
        }
        if let Scope::Collection(id) = scope
            && let Some(c) = self.org.collections.iter().find(|c| c.id == id).cloned()
        {
            col = col.child(
                div()
                    .px(t.s(10.0))
                    .py(t.s(4.0))
                    .flex()
                    .gap(t.s(6.0))
                    .child(button("sb-coll-rename", "Rename", BtnKind::Subtle, &t).h(t.target(24.0)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.org.adding = true;
                        this.org.renaming = Some(id);
                        this.org.new_coll.set(&c.name);
                        cx.notify();
                    })))
                    .child(button("sb-coll-del", "Delete", BtnKind::Subtle, &t).h(t.target(24.0)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.org_delete_collection(id, cx)))),
            );
        }

        // Tags.
        if !self.org.tags.is_empty() {
            col = col.child(self.side_header("Tags", &t));
            for tg in self.org.tags.clone() {
                let active = matches!(&scope, Scope::Tag(x) if x == &tg);
                let n = self.org.pool.iter().filter(|r| r.tags.iter().any(|x| x == &tg)).count();
                let tgc = tg.clone();
                col = col.child(self.side_row(format!("sb-tag-{tg}"), tg, Some(n), active, &t, move |this, cx| this.set_scope(Scope::Tag(tgc.clone()), cx), cx));
            }
        }

        // Actions.
        let mut actions = div().w_full().px(t.s(10.0)).pt(t.s(14.0)).flex().flex_col().gap(t.s(6.0));
        if self.filters_active() {
            actions = actions.child(
                button("sb-save-filters", "Save filters as smart collection", BtnKind::Ghost, &t)
                    .h(t.target(28.0))
                    .text_size(t.s(11.5))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_filters_as_smart(cx))),
            );
        }
        actions = actions.child(button("sb-new-smart", "New smart collection", BtnKind::Subtle, &t).h(t.target(28.0)).text_size(t.s(11.5)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_rule_editor(None, cx))));
        col = col.child(actions);

        div()
            .relative()
            .w(t.s(SIDEBAR_W))
            .h_full()
            .flex_none()
            .bg(rgb_hsla(t.bg, 0.94))
            .border_r_1()
            .border_color(t.border)
            .child(div().id("lib-sidebar").size_full().overflow_y_scroll().track_scroll(&self.org.side_scroll).child(div().pt(t.s(8.0)).font_weight(FontWeight::NORMAL).child(col)))
            .child(scrollbar("sb-lib-side", &self.org.side_scroll, &t))
            .into_any_element()
    }

    /// Width the sidebar takes, for column math.
    pub fn sidebar_px(t: &Theme) -> f32 {
        f32::from(t.s(SIDEBAR_W)) + 1.0
    }
}
