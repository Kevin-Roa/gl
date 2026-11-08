//! Settings > Library layout: the order of the sidebar sections, and which shelves show in shelf
//! view and in what order. The sidebar side is an ordinary schema setting above these lists.

use gpui::{AnyElement, ClickEvent, Context, IntoElement, ParentElement, SharedString, Styled, div};
use serde_json::json;

use crate::{
    app::AppRoot,
    components::{BtnKind, button, chip, eyebrow},
    layout,
    style::Theme,
};

impl AppRoot {
    /// One list row: title, optional show/hide chip, and up/down buttons.
    #[allow(clippy::too_many_arguments)]
    fn layout_row(
        &self,
        id: String,
        title: String,
        shown: Option<bool>,
        can_up: bool,
        can_down: bool,
        t: &Theme,
        cx: &mut Context<Self>,
        on_toggle: impl Fn(&mut AppRoot, &mut Context<AppRoot>) + 'static,
        on_move: impl Fn(&mut AppRoot, isize, &mut Context<AppRoot>) + Clone + 'static,
    ) -> AnyElement {
        let t = *t;
        let (up, down) = (on_move.clone(), on_move);
        div()
            .py(t.s(8.0))
            .px(t.s(14.0))
            .flex()
            .items_center()
            .gap(t.s(10.0))
            .border_b_1()
            .border_color(t.border)
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_color(if shown == Some(false) { t.faint } else { t.text }).child(SharedString::from(title)))
            .children(shown.map(|on| chip(SharedString::from(format!("{id}-vis")), if on { "Shown" } else { "Hidden" }, on, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| on_toggle(this, cx)))))
            .child(button(SharedString::from(format!("{id}-up")), "Up", BtnKind::Subtle, &t).h(t.target(24.0)).disabled(!can_up).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| up(this, -1, cx))))
            .child(button(SharedString::from(format!("{id}-down")), "Down", BtnKind::Subtle, &t).h(t.target(24.0)).disabled(!can_down).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| down(this, 1, cx))))
            .into_any_element()
    }

    pub fn layout_pane(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let mut out = div().flex().flex_col();

        // Sidebar sections.
        let order = layout::sidebar_order(&layout::string_list(&self.prefs(cx).get(layout::KEY_SIDEBAR_ORDER)));
        out = out.child(div().px(t.s(14.0)).pt(t.s(22.0)).pb(t.s(6.0)).border_b_1().border_color(t.border).child(eyebrow("Sidebar sections", &t)));
        let n = order.len();
        for (i, key) in order.iter().enumerate() {
            out = out.child(self.layout_row(
                format!("lo-sb-{key}"),
                layout::sidebar_title(key).to_string(),
                None,
                i > 0,
                i + 1 < n,
                &t,
                cx,
                |_, _| {},
                move |this, d, cx| {
                    let mut o = layout::sidebar_order(&layout::string_list(&this.prefs(cx).get(layout::KEY_SIDEBAR_ORDER)));
                    if layout::move_by(&mut o, i, d) {
                        this.set_pref_quiet(layout::KEY_SIDEBAR_ORDER, json!(o), cx);
                    }
                },
            ));
        }

        // Shelves.
        out = out.child(div().px(t.s(14.0)).pt(t.s(22.0)).pb(t.s(6.0)).border_b_1().border_color(t.border).child(eyebrow("Shelves (shelf view)", &t)));
        let hidden = layout::string_list(&self.prefs(cx).get(layout::KEY_SHELF_HIDDEN));
        let defs = self.shelf_defs(cx);
        let n = defs.len();
        for (i, (id, title, _)) in defs.into_iter().enumerate() {
            let shown = !hidden.contains(&id);
            let tid = id.clone();
            out = out.child(self.layout_row(
                format!("lo-sh-{id}"),
                title,
                Some(shown),
                i > 0,
                i + 1 < n,
                &t,
                cx,
                move |this, cx| {
                    let mut h = layout::string_list(&this.prefs(cx).get(layout::KEY_SHELF_HIDDEN));
                    if let Some(p) = h.iter().position(|x| x == &tid) {
                        h.remove(p);
                    } else {
                        h.push(tid.clone());
                    }
                    this.set_pref_quiet(layout::KEY_SHELF_HIDDEN, json!(h), cx);
                },
                move |this, d, cx| {
                    // Persist the full order so moving one shelf never reshuffles the others.
                    let mut ids: Vec<String> = this.shelf_defs(cx).into_iter().map(|d| d.0).collect();
                    if layout::move_by(&mut ids, i, d) {
                        this.set_pref_quiet(layout::KEY_SHELF_ORDER, json!(ids), cx);
                    }
                },
            ));
        }
        out.into_any_element()
    }
}
