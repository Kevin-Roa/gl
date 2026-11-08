//! Shelf view: the visible games grouped by collection as horizontal shelves.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::{
    app::AppRoot,
    backend::{GameRow, now_unix},
    components::{BtnKind, button, scrollbar},
    layout,
    rules::{Scope, Subject},
    schema::Section,
    style::{FONT_MONO, Theme, transparent},
};

/// Cards shown per shelf before the "more" button.
const SHELF_CARDS: usize = 24;

pub struct Shelf {
    pub id: String,
    pub title: String,
    pub scope: Scope,
    pub rows: Vec<GameRow>,
}

impl AppRoot {
    /// Every possible shelf as (id, title, scope) in the user's order: manual collections, then
    /// smart collections, then games in no collection, rearranged by `library.shelf_order`.
    pub fn shelf_defs(&self, cx: &gpui::App) -> Vec<(String, String, Scope)> {
        let mut defs: Vec<(String, String, Scope)> = Vec::new();
        for c in &self.org.collections {
            defs.push((layout::shelf_collection(c.id), c.name.clone(), Scope::Collection(c.id)));
        }
        for s in self.org.all_smart() {
            defs.push((layout::shelf_smart(s.id), s.name.clone(), Scope::Smart(s.id)));
        }
        defs.push((layout::SHELF_LOOSE.to_string(), "Not in a collection".to_string(), Scope::All));
        let ids: Vec<String> = defs.iter().map(|d| d.0.clone()).collect();
        let order = layout::ordered(&layout::string_list(&self.prefs(cx).get(layout::KEY_SHELF_ORDER)), &ids);
        order.into_iter().filter_map(|id| defs.iter().find(|d| d.0 == id).cloned()).collect()
    }

    /// The visible rows grouped into the shelves the user has not hidden. Empty shelves are skipped.
    pub fn shelves(&self, cx: &gpui::App) -> Vec<Shelf> {
        let now = now_unix();
        let rows = &self.lib.rows;
        let hidden = layout::string_list(&self.prefs(cx).get(layout::KEY_SHELF_HIDDEN));
        let mut out = Vec::new();
        for (id, title, scope) in self.shelf_defs(cx) {
            if hidden.contains(&id) {
                continue;
            }
            let rs: Vec<GameRow> = match &scope {
                Scope::Collection(c) => rows.iter().filter(|r| self.org.memberships.get(&r.id).is_some_and(|m| m.contains(c))).cloned().collect(),
                Scope::Smart(sid) => match self.org.all_smart().into_iter().find(|s| s.id == *sid) {
                    Some(s) => rows
                        .iter()
                        .filter(|r| s.rules.matches(&Subject { row: r, collections: self.org.memberships.get(&r.id).map(Vec::as_slice).unwrap_or(&[]), now }))
                        .cloned()
                        .collect(),
                    None => continue,
                },
                _ => rows.iter().filter(|r| self.org.memberships.get(&r.id).is_none_or(|m| m.is_empty())).cloned().collect(),
            };
            if !rs.is_empty() {
                out.push(Shelf { id, title, scope, rows: rs });
            }
        }
        out
    }

    /// Hide one shelf (it can be brought back in Settings > Library layout).
    fn hide_shelf(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut hidden = layout::string_list(&self.prefs(cx).get(layout::KEY_SHELF_HIDDEN));
        if !hidden.iter().any(|h| h == id) {
            hidden.push(id.to_string());
        }
        self.set_pref_quiet(layout::KEY_SHELF_HIDDEN, serde_json::json!(hidden), cx);
    }

    fn shelf_card(&mut self, si: usize, row: &GameRow, cw: f32, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let group = format!("shelf-{si}-{}", row.id);
        let cover = self.cover_with_play(row, cw, false, &group, &t, window, cx);
        let (rid, rrow, mid) = (row.id.clone(), row.clone(), row.id.clone());
        div()
            .id(SharedString::from(group.clone()))
            .group(group)
            .flex_none()
            .w(px(cw + 8.0))
            .p(px(3.0))
            .flex()
            .flex_col()
            .gap(t.s(5.0))
            .cursor_pointer()
            .border_1()
            .border_color(transparent())
            .hover(move |s| s.border_color(t.border_strong))
            .opacity(if row.installed { 1.0 } else { 0.78 })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.select_game(&rrow);
                this.open_game(&rid, cx);
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| this.open_game_menu(&mid, ev.position, cx)))
            .child(cover)
            .child(div().overflow_hidden().whitespace_nowrap().text_size(t.s(12.5)).child(SharedString::from(row.title.clone())))
            .into_any_element()
    }

    pub fn shelf_view(&mut self, t: &Theme, cw: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let shelves = self.shelves(cx);
        if shelves.is_empty() {
            return div()
                .p(t.s(24.0))
                .flex()
                .flex_col()
                .items_start()
                .gap(t.s(10.0))
                .text_color(t.faint)
                .child("No shelves to show. Games match no visible shelf, or the shelves are hidden.")
                .child(button("shelf-manage-empty", "Choose shelves", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_section(Section::Layout, cx))))
                .into_any_element();
        }
        let cw = (cw * 0.8).round();
        let mut col = div().w_full().flex().flex_col().gap(t.s(18.0)).px(t.pad(24.0)).pb(t.s(24.0));
        col = col.child(div().flex().justify_end().child(button("shelf-manage", "Choose shelves", BtnKind::Subtle, &t).h(t.target(26.0)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_section(Section::Layout, cx)))));
        for (si, sh) in shelves.into_iter().enumerate() {
            let total = sh.rows.len();
            let scope = sh.scope.clone();
            let cards: Vec<AnyElement> = sh.rows.iter().take(SHELF_CARDS).map(|r| self.shelf_card(si, r, cw, &t, window, cx)).collect();
            let more = (total > SHELF_CARDS).then(|| {
                let sc = scope.clone();
                button(SharedString::from(format!("shelf-more-{si}")), format!("+{} more", total - SHELF_CARDS), BtnKind::Ghost, &t)
                    .flex_none()
                    .self_center()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_scope(sc.clone(), cx)))
            });
            let hide_id = sh.id.clone();
            let group = format!("shelf-head-{si}");
            let hide_btn = button(SharedString::from(format!("shelf-hide-{si}")), "Hide shelf", BtnKind::Subtle, &t)
                .h(t.target(24.0))
                .opacity(0.0)
                .group_hover(SharedString::from(group.clone()), |s| s.opacity(1.0))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.hide_shelf(&hide_id, cx)));
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(8.0))
                    .child(
                        div()
                            .id(SharedString::from(group.clone()))
                            .group(SharedString::from(group))
                            .flex()
                            .items_center()
                            .gap(t.s(10.0))
                            .child(div().text_size(t.s(15.0)).font_weight(FontWeight::SEMIBOLD).child(SharedString::from(sh.title)))
                            .child(div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.faint).child(SharedString::from(total.to_string())))
                            .child(hide_btn),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("shelf-row-{si}")))
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .gap(px(14.0))
                            .children(cards)
                            .children(more),
                    ),
            );
        }
        div()
            .relative()
            .size_full()
            .child(div().id("shelf-scroll").size_full().overflow_y_scroll().track_scroll(&self.org.shelf_scroll).pt(t.s(8.0)).child(col))
            .child(scrollbar("sb-shelf", &self.org.shelf_scroll, &t))
            .into_any_element()
    }
}
