//! Right-click menu on a game: favourite, collections and tags.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
    anchored, deferred, div, px,
};

use crate::{
    app::AppRoot,
    backend::FAVORITE_TAG,
    components::{BtnKind, InputOutcome, button, chip, eyebrow, input_box},
    style::{Theme, rgb_hsla},
};

impl AppRoot {
    pub fn render_game_menu(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *t;
        let m = self.org.menu.as_ref()?;
        let (id, pos) = (m.id.clone(), m.pos);
        let row = self.org.pool.iter().find(|r| r.id == id).cloned();
        let title = row.as_ref().map(|r| r.title.clone()).unwrap_or_default();
        let tags = row.as_ref().map(|r| r.tags.clone()).unwrap_or_default();
        let member_of = self.org.memberships.get(&id).cloned().unwrap_or_default();
        let is_fav = tags.iter().any(|x| x.eq_ignore_ascii_case(FAVORITE_TAG));

        let fav = {
            let gid = id.clone();
            button("gm-fav", if is_fav { "Remove from favorites" } else { "Add to favorites" }, if is_fav { BtnKind::Ghost } else { BtnKind::Primary }, &t)
                .h(t.target(28.0))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.menu_toggle_favorite(&gid, cx)))
        };

        let coll_chips: Vec<AnyElement> = self
            .org
            .collections
            .iter()
            .map(|c| {
                let (gid, cid) = (id.clone(), c.id);
                chip(SharedString::from(format!("gm-c-{}", c.id)), c.name.clone(), member_of.contains(&c.id), &t)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.menu_toggle_collection(&gid, cid, cx)))
                    .into_any_element()
            })
            .collect();
        let tag_chips: Vec<AnyElement> = self
            .org
            .tags
            .iter()
            .filter(|x| !x.eq_ignore_ascii_case(FAVORITE_TAG))
            .map(|tg| {
                let (gid, name) = (id.clone(), tg.clone());
                chip(SharedString::from(format!("gm-t-{tg}")), tg.clone(), tags.iter().any(|x| x == tg), &t)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.menu_toggle_tag(&gid, &name, cx)))
                    .into_any_element()
            })
            .collect();

        let (g1, g2, g3) = (id.clone(), id.clone(), id.clone());
        let coll_focus = self.org.menu_coll.focus.is_focused(window);
        let tag_focus = self.org.menu_tag.focus.is_focused(window);
        let coll_input = input_box("gm-coll-in", &self.org.menu_coll, "New collection (Enter)", coll_focus, &t).on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
            match AppRoot::input_key(ev, &mut this.org.menu_coll, cx) {
                InputOutcome::Submit => this.menu_new_collection(&g1, cx),
                InputOutcome::Cancel => {
                    this.org.menu = None;
                    window.focus(&this.focus, cx);
                    cx.notify();
                }
                InputOutcome::Changed | InputOutcome::Moved => cx.notify(),
                InputOutcome::Ignored => {}
            }
        }));
        let tag_input = input_box("gm-tag-in", &self.org.menu_tag, "New tag (Enter)", tag_focus, &t).on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
            match AppRoot::input_key(ev, &mut this.org.menu_tag, cx) {
                InputOutcome::Submit => this.menu_add_tag(&g2, cx),
                InputOutcome::Cancel => {
                    this.org.menu = None;
                    window.focus(&this.focus, cx);
                    cx.notify();
                }
                InputOutcome::Changed | InputOutcome::Moved => cx.notify(),
                InputOutcome::Ignored => {}
            }
        }));

        let max_h = f32::from(window.viewport_size().height) * 0.8;
        let panel = div()
            .id("game-menu")
            .occlude()
            .w(t.s(280.0))
            .max_h(px(max_h))
            .overflow_y_scroll()
            .p(t.s(12.0))
            .flex()
            .flex_col()
            .gap(t.s(8.0))
            .bg(rgb_hsla(t.surface, 1.0))
            .border_1()
            .border_color(t.border_strong)
            .shadow(t.glow(0.6))
            .child(div().overflow_hidden().whitespace_nowrap().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(title)))
            .child(fav)
            .child(eyebrow("Collections", &t))
            .child(div().flex().flex_wrap().gap(t.s(6.0)).children(coll_chips))
            .child(coll_input)
            .child(eyebrow("Tags", &t))
            .child(div().flex().flex_wrap().gap(t.s(6.0)).children(tag_chips))
            .child(tag_input)
            .child(
                div()
                    .flex()
                    .gap(t.s(8.0))
                    .child(button("gm-open", "Open page", BtnKind::Ghost, &t).h(t.target(28.0)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.org.menu = None;
                        this.open_game(&g3, cx);
                    })))
                    .child(button("gm-close", "Close", BtnKind::Subtle, &t).h(t.target(28.0)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.org.menu = None;
                        cx.notify();
                    }))),
            );

        let close = |this: &mut AppRoot, _: &gpui::MouseDownEvent, _: &mut Window, cx: &mut Context<AppRoot>| {
            this.org.menu = None;
            cx.notify();
        };
        Some(
            div()
                .child(deferred(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .on_mouse_down(MouseButton::Left, cx.listener(close))
                        .on_mouse_down(MouseButton::Right, cx.listener(close)),
                ))
                .child(deferred(anchored().position(pos).snap_to_window_with_margin(px(8.0)).child(panel)))
                .into_any_element(),
        )
    }
}
