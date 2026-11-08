//! Home: the selected game fills the page (art layer is shared and lives in the root) and the
//! "Recently played" row is pinned along the bottom, above the hint bar.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use gl_input::controller::UiAction;

use crate::decrypt::Level;

use crate::{
    app::{AppRoot, Nav, Route, home_recent_height},
    backend::{GameRow, fmt_ago, fmt_hours, now_unix},
    components::{BtnKind, button, eyebrow},
    focus::{NodeKind, add_scroller, home_key, tracker},
    pages::GmTab,
    style::{FONT_MONO, Theme, rgb_hsla, transparent},
};

impl AppRoot {
    pub fn home_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.recent.len();
        if n == 0 {
            return;
        }
        match nav {
            Nav::Left => self.home_sel = self.home_sel.saturating_sub(1),
            Nav::Right => self.home_sel = (self.home_sel + 1).min(n - 1),
            Nav::Accept => {
                if let Some(r) = self.recent.get(self.home_sel).cloned() {
                    self.open_game(&r.id, cx);
                }
            }
            Nav::Alt => {
                if let Some(r) = self.recent.get(self.home_sel).cloned() {
                    self.play(&r.id, window, cx);
                }
            }
            _ => {}
        }
        if let Some(r) = self.recent.get(self.home_sel).cloned() {
            self.select_game(&r);
        }
        cx.notify();
    }

    fn home_selected(&mut self) -> Option<GameRow> {
        self.selected.clone().or_else(|| self.recent.first().cloned())
    }

    fn sel_detail_cached(&mut self, id: &gl_core::GameId) -> Option<crate::backend::GameDetail> {
        if self.home_detail.as_ref().map(|d| &d.game.id) != Some(id) {
            self.home_detail = self.backend.game_detail(id);
        }
        self.home_detail.clone()
    }

    pub fn render_home(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        if self.lib.empty {
            return self.render_empty_library(&t, "home", cx);
        }
        let now = now_unix();
        let sel = self.home_selected();
        let running = self.backend.running();
        let recent = self.recent.clone();
        add_scroller(&self.home_recent_scroll);
        let launching = self.launching.clone();
        let recent_h = home_recent_height(t.scale);

        // The selected game fills the page above the pinned row.
        let hero_block: AnyElement = match sel {
            Some(row) => {
                let detail = self.sel_detail_cached(&row.id);
                let is_continue = recent.first().map(|r| r.id == row.id).unwrap_or(false);
                let this_running = running.as_ref() == Some(&row.id);
                let id = row.id.clone();
                let id2 = row.id.clone();
                let id3 = row.id.clone();
                let chapter = detail.as_ref().and_then(|d| d.chapter.clone()).unwrap_or_default();
                let summary = detail.as_ref().and_then(|d| d.game.summary.clone()).unwrap_or_default();
                let facts: Vec<String> = detail
                    .as_ref()
                    .map(|d| {
                        let mut f = Vec::new();
                        if !d.game.developers.is_empty() {
                            f.push(d.game.developers.join(", "));
                        }
                        if d.game.release_year.is_some() || d.release_date.is_some() {
                            f.push(d.release_label());
                        }
                        if let Some(r) = d.game.rating {
                            f.push(format!("Rating {r:.0}"));
                        }
                        f
                    })
                    .unwrap_or_default();
                let primary: AnyElement = if this_running {
                    button("home-stop", "Stop", BtnKind::Danger, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.stop(&id, cx))).into_any_element()
                } else if row.installed {
                    button("home-play", if launching.as_ref() == Some(&row.id) { "Launching..." } else { "Play" }, BtnKind::Primary, &t)
                        .w(t.s(120.0))
                        .disabled(launching.is_some())
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.play_at(&id, "home-play", window, cx)))
                        .into_any_element()
                } else {
                    button("home-install", "Install", BtnKind::Ghost, &t)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toast("Installing is not part of v1; use the store client", cx)))
                        .into_any_element()
                };
                div()
                    .absolute()
                    .left(t.pad(44.0))
                    .bottom(t.s(28.0))
                    .max_w(t.s(700.0))
                    .flex()
                    .flex_col()
                    .gap(t.s(10.0))
                    .p(t.s(16.0))
                    .rounded(t.s(10.0))
                    .bg(t.art_scrim)
                    .child(eyebrow(if is_continue { "Continue playing" } else { "Selected" }, &t))
                    .child(div().text_size(t.s(48.0)).font_weight(FontWeight::BOLD).line_height(t.s(52.0)).child(crate::decrypt::decrypt("home.title", &row.title)))
                    .child(div().font_family(FONT_MONO).text_size(t.s(12.0)).text_color(t.dim).child(crate::decrypt::decrypt_at(Level::Detail, "home.chapter", &chapter)))
                    .children((!summary.is_empty()).then(|| {
                        div().max_h(t.s(66.0)).overflow_hidden().text_color(t.dim).line_height(t.s(22.0)).child(crate::decrypt::decrypt_at(Level::Description, "home.summary", &summary))
                    }))
                    .children((!facts.is_empty()).then(|| {
                        div().font_family(FONT_MONO).text_size(t.s(11.5)).text_color(t.faint).child(crate::decrypt::decrypt_at(Level::Detail, "home.facts", &facts.join("  /  ")))
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(t.s(8.0))
                            .child(div().font_family(FONT_MONO).text_size(t.s(12.0)).text_color(t.text).child(crate::decrypt::decrypt_at(Level::Detail, "home.playtime", &fmt_hours(row.playtime_secs))))
                            .child(div().text_color(t.faint).child("/"))
                            .child(div().font_family(FONT_MONO).text_size(t.s(12.0)).text_color(t.dim).child(crate::decrypt::decrypt_at(Level::Detail, "home.last", &fmt_ago(row.last_played, now))))
                            .children(self.provider_tags(&row, &t)),
                    )
                    .child(
                        div().flex().gap(t.s(10.0)).mt(t.s(6.0)).child(primary).child(
                            button("home-details", "Details", BtnKind::Ghost, &t)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_game(&id2, cx))),
                        ).child(
                            button("home-settings", "Settings", BtnKind::Subtle, &t)
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.open_game_modal(&id3, GmTab::Launch, window, cx))),
                        ),
                    )
                    .into_any_element()
            }
            None => div().absolute().left(t.pad(44.0)).bottom(t.s(60.0)).child("No games yet. Add a store in Settings.").into_any_element(),
        };

        let cw = 148.0 * t.scale.min(1.2);
        let card = |this: &mut AppRoot, i: usize, row: &GameRow, window: &mut Window, cx: &mut Context<Self>| -> AnyElement {
            let selected = i == this.home_sel;
            let group = format!("recent-{i}");
            let cover = this.cover_with_play(row, cw, selected, &group, &t, window, cx);
            let rid = row.id.clone();
            let rrow = row.clone();
            let hrow = row.clone();
            div()
                .id(SharedString::from(group.clone()))
                .group(group)
                .relative()
                .flex_none()
                .w(px(cw + 8.0))
                .p(px(3.0))
                .flex()
                .flex_col()
                .gap(t.s(6.0))
                .cursor_pointer()
                .border_1()
                .border_color(if selected { t.accent } else { transparent() })
                .shadow(if selected { t.glow(0.7) } else { vec![] })
                .hover(move |s| s.border_color(t.border_strong))
                // Hovering a card previews it in the selected section above.
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered && this.home_sel != i {
                        this.home_sel = i;
                        this.select_game(&hrow);
                        cx.notify();
                    }
                }))
                // Anywhere on the card opens the game page; the Play button handles its own click.
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.home_sel = i;
                    this.select_game(&rrow);
                    this.open_game(&rid, cx);
                }))
                .child(cover)
                .child(tracker(&home_key(i), NodeKind::Home(i), None, None))
                .child(div().overflow_hidden().whitespace_nowrap().text_size(t.s(12.5)).child(SharedString::from(row.title.clone())))
                .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(fmt_ago(row.last_played, now))))
                .into_any_element()
        };

        let mut cards = Vec::new();
        for (i, r) in recent.iter().enumerate() {
            cards.push(card(self, i, r, window, cx));
        }

        let hints = self.hint_bar(
            &[(UiAction::Left, "Move"), (UiAction::Confirm, "Select"), (UiAction::Context, "Play"), (UiAction::PageRight, "Next page"), (UiAction::Menu, "Palette")],
            &t,
            cx,
        );
        self.pin_hints(hints);

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().id("home-selected").relative().flex_1().min_h_0().w_full().child(hero_block))
            .child(
                // Pinned along the bottom of the screen, above the hint bar.
                div()
                    .w_full()
                    .flex_none()
                    .h(px(recent_h))
                    .px(t.pad(44.0))
                    .pt(t.s(10.0))
                    .flex()
                    .flex_col()
                    .gap(t.s(8.0))
                    .overflow_hidden()
                    .bg(rgb_hsla(t.content_bg, 0.76))
                    .border_t_1()
                    .border_color(t.border)
                    .child(eyebrow("Recently played", &t))
                    .child(div().id("recent-row").flex().gap(t.s(8.0)).overflow_x_scroll().track_scroll(&self.home_recent_scroll).pb(t.s(6.0)).children(cards)),
            )
            .into_any_element()
    }
}

#[allow(dead_code)]
fn _r(_: Route) {}
