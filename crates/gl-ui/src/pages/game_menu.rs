//! Right-click menu on a game: favourite, collections and tags.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
    anchored, deferred, div, px,
};

use crate::{
    app::AppRoot,
    backend::FAVORITE_TAG,
    components::{BtnKind, InputOutcome, button, chip, eyebrow, input_box},
    pages::org::MenuAdd,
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
        // The text fields stay hidden behind a "+" chip until asked for.
        let adding = self.org.menu_add;
        let coll_plus = chip("gm-coll-plus", if adding == Some(MenuAdd::Collection) { "\u{2212}" } else { "+" }, adding == Some(MenuAdd::Collection), &t)
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.menu_toggle_add(MenuAdd::Collection, window, cx)))
            .into_any_element();
        let tag_plus = chip("gm-tag-plus", if adding == Some(MenuAdd::Tag) { "\u{2212}" } else { "+" }, adding == Some(MenuAdd::Tag), &t)
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.menu_toggle_add(MenuAdd::Tag, window, cx)))
            .into_any_element();
        let coll_input = (adding == Some(MenuAdd::Collection)).then(|| {
            let focused = self.org.menu_coll.focus.is_focused(window);
            input_box("gm-coll-in", &self.org.menu_coll, "New collection (Enter)", focused, &t).on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                match AppRoot::input_key(ev, &mut this.org.menu_coll, cx) {
                    InputOutcome::Submit => this.menu_new_collection(&g1, cx),
                    InputOutcome::Cancel => {
                        this.org.menu_add = None;
                        window.focus(&this.focus, cx);
                        cx.notify();
                    }
                    InputOutcome::Changed | InputOutcome::Moved => cx.notify(),
                    InputOutcome::Ignored => {}
                }
            }))
        });
        let tag_input = (adding == Some(MenuAdd::Tag)).then(|| {
            let focused = self.org.menu_tag.focus.is_focused(window);
            input_box("gm-tag-in", &self.org.menu_tag, "New tag (Enter)", focused, &t).on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                match AppRoot::input_key(ev, &mut this.org.menu_tag, cx) {
                    InputOutcome::Submit => this.menu_add_tag(&g2, cx),
                    InputOutcome::Cancel => {
                        this.org.menu_add = None;
                        window.focus(&this.focus, cx);
                        cx.notify();
                    }
                    InputOutcome::Changed | InputOutcome::Moved => cx.notify(),
                    InputOutcome::Ignored => {}
                }
            }))
        });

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
            .child(div().flex().flex_wrap().gap(t.s(6.0)).children(coll_chips).child(coll_plus))
            .children(coll_input)
            .child(eyebrow("Tags", &t))
            .child(div().flex().flex_wrap().gap(t.s(6.0)).children(tag_chips).child(tag_plus))
            .children(tag_input)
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
        // A window-sized layer under the panel so a click anywhere else closes the menu. It is
        // anchored at the window origin; a plain absolute child would size to its empty parent.
        let vp = window.viewport_size();
        Some(
            div()
                .child(deferred(anchored().position(gpui::point(px(0.0), px(0.0))).child(
                    div().id("game-menu-scrim").occlude().w(vp.width).h(vp.height).on_mouse_down(MouseButton::Left, cx.listener(close)).on_mouse_down(MouseButton::Right, cx.listener(close)),
                )))
                .child(deferred(anchored().position(pos).snap_to_window_with_margin(px(8.0)).child(panel)))
                .into_any_element(),
        )
    }

    /// "+" in the game menu: reveal and focus the matching text field, or hide it again.
    fn menu_toggle_add(&mut self, which: MenuAdd, window: &mut Window, cx: &mut Context<Self>) {
        if self.org.menu_add == Some(which) {
            self.org.menu_add = None;
            window.focus(&self.focus, cx);
        } else {
            self.org.menu_add = Some(which);
            let input = if which == MenuAdd::Collection { &mut self.org.menu_coll } else { &mut self.org.menu_tag };
            input.clear();
            let focus = input.focus.clone();
            window.focus(&focus, cx);
        }
        cx.notify();
    }
}
