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

/// How many cards a shelf shows before "+N more": the `library.shelf_cards` setting, kept in a
/// sensible range so a stored value can neither empty a shelf nor make it unbounded.
fn shelf_card_limit(wanted: f64) -> usize {
    wanted.round().clamp(6.0, 48.0) as usize
}

/// Cover width on a shelf for a `library.shelf_cover` id, from the library's cover width `cw`.
/// Normal is the original 80%.
fn shelf_cover_width(cw: f32, id: &str) -> f32 {
    let k = match id {
        "small" => 0.65,
        "large" => 1.0,
        _ => 0.8,
    };
    (cw * k).round()
}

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
        let (limit, show_counts, cw) = {
            let p = self.prefs(cx);
            (shelf_card_limit(p.num("library.shelf_cards")), p.bool("library.shelf_counts"), shelf_cover_width(cw, &p.string("library.shelf_cover")))
        };
        let mut col = div().w_full().flex().flex_col().gap(t.s(18.0)).px(t.pad(24.0)).pb(t.s(24.0));
        col = col.child(div().flex().justify_end().child(button("shelf-manage", "Choose shelves", BtnKind::Subtle, &t).h(t.target(26.0)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_section(Section::Layout, cx)))));
        for (si, sh) in shelves.into_iter().enumerate() {
            let total = sh.rows.len();
            let scope = sh.scope.clone();
            let cards: Vec<AnyElement> = sh.rows.iter().take(limit).map(|r| self.shelf_card(si, r, cw, &t, window, cx)).collect();
            let more = (total > limit).then(|| {
                let sc = scope.clone();
                button(SharedString::from(format!("shelf-more-{si}")), format!("+{} more", total - limit), BtnKind::Ghost, &t)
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
                            .children(show_counts.then(|| div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.faint).child(SharedString::from(total.to_string()))))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{Dv, Kind, find_def};

    #[test]
    fn card_limit_defaults_to_the_original_24_and_clamps_stored_values() {
        let def = find_def("library.shelf_cards").expect("library.shelf_cards exists");
        assert_eq!(def.default, Dv::N(24.0));
        assert!(matches!(def.kind, Kind::Range { min, max, .. } if min == 6.0 && max == 48.0));
        assert_eq!(shelf_card_limit(24.0), 24);
        assert_eq!(shelf_card_limit(0.0), 6, "a shelf can never be emptied");
        assert_eq!(shelf_card_limit(1000.0), 48, "nor unbounded");
        assert_eq!(shelf_card_limit(11.6), 12);
    }

    #[test]
    fn shelf_covers_step_up_and_normal_is_the_original_80_percent() {
        let Some(Kind::Choice(opts)) = find_def("library.shelf_cover").map(|d| d.kind) else {
            panic!("library.shelf_cover must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), ["small", "normal", "large"]);
        assert_eq!(find_def("library.shelf_cover").map(|d| d.default), Some(Dv::S("normal")));
        for cw in [140.0f32, 180.0, 221.0] {
            let (s, n, l) = (shelf_cover_width(cw, "small"), shelf_cover_width(cw, "normal"), shelf_cover_width(cw, "large"));
            assert!(s < n && n < l, "cw {cw}: {s} {n} {l}");
            assert_eq!(n, (cw * 0.8).round(), "normal must match the old calculation");
            assert_eq!(l, cw.round(), "large is the library's own cover width");
            assert_eq!(shelf_cover_width(cw, "nope"), n);
        }
    }

    #[test]
    fn shelf_counts_default_on() {
        assert_eq!(find_def("library.shelf_counts").map(|d| d.default), Some(Dv::B(true)));
    }
}
