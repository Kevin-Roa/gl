//! Shelf view: the visible games grouped by collection as horizontal shelves.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::{
    app::AppRoot,
    backend::{GameRow, now_unix},
    components::{BtnKind, button, scrollbar},
    rules::{Scope, Subject},
    style::{FONT_MONO, Theme, transparent},
};

/// Cards shown per shelf before the "more" button.
const SHELF_CARDS: usize = 24;

pub struct Shelf {
    pub title: String,
    pub scope: Scope,
    pub rows: Vec<GameRow>,
}

impl AppRoot {
    /// Group the visible rows: manual collections, then smart collections, then games in no
    /// collection. Empty shelves are skipped.
    pub fn shelves(&self) -> Vec<Shelf> {
        let now = now_unix();
        let rows = &self.lib.rows;
        let mut out = Vec::new();
        for c in &self.org.collections {
            let rs: Vec<GameRow> = rows.iter().filter(|r| self.org.memberships.get(&r.id).is_some_and(|m| m.contains(&c.id))).cloned().collect();
            out.push(Shelf { title: c.name.clone(), scope: Scope::Collection(c.id), rows: rs });
        }
        for s in self.org.all_smart() {
            let rs: Vec<GameRow> = rows
                .iter()
                .filter(|r| s.rules.matches(&Subject { row: r, collections: self.org.memberships.get(&r.id).map(Vec::as_slice).unwrap_or(&[]), now }))
                .cloned()
                .collect();
            out.push(Shelf { title: s.name.clone(), scope: Scope::Smart(s.id), rows: rs });
        }
        out.retain(|s| !s.rows.is_empty());
        let loose: Vec<GameRow> = rows.iter().filter(|r| self.org.memberships.get(&r.id).is_none_or(|m| m.is_empty())).cloned().collect();
        if !loose.is_empty() {
            out.push(Shelf { title: "Not in a collection".into(), scope: Scope::All, rows: loose });
        }
        out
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
        let shelves = self.shelves();
        if shelves.is_empty() {
            return div().p(t.s(24.0)).text_color(t.faint).child("No games match the filters.").into_any_element();
        }
        let cw = (cw * 0.8).round();
        let mut col = div().w_full().flex().flex_col().gap(t.s(18.0)).px(t.pad(24.0)).pb(t.s(24.0));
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
            let open_btn = (scope != Scope::All).then(|| {
                let sc = scope.clone();
                button(SharedString::from(format!("shelf-open-{si}")), "Open", BtnKind::Subtle, &t)
                    .h(t.target(24.0))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_scope(sc.clone(), cx)))
            });
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(t.s(10.0))
                            .child(div().text_size(t.s(15.0)).font_weight(FontWeight::SEMIBOLD).child(SharedString::from(sh.title)))
                            .child(div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.faint).child(SharedString::from(total.to_string())))
                            .children(open_btn),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("shelf-row-{si}")))
                            .w_full()
                            .flex()
                            .gap(px(14.0))
                            .overflow_x_scroll()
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
