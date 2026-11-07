//! Home: continue-playing hero (art layer is shared and lives in the root), play button
//! with particle burst, recently played row.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use gl_input::controller::UiAction;

use crate::{
    app::{AppRoot, Nav, Route},
    backend::{GameFilter, GameRow, fmt_ago, fmt_hours, now_unix},
    components::{BtnKind, button, eyebrow},
    focus::{NodeKind, add_scroller, home_key, tracker},
    style::{FONT_MONO, Theme, transparent},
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
        let now = now_unix();
        let sel = self.home_selected();
        let running = self.backend.running();
        let recent = self.recent.clone();
        let hero_h = 400.0 * t.scale.clamp(1.0, 1.15);
        add_scroller(&self.home_scroll);
        add_scroller(&self.home_recent_scroll);
        add_scroller(&self.home_ready_scroll);
        let launching = self.launching.clone();

        let hero_block: AnyElement = match sel {
            Some(row) => {
                let detail = self.sel_detail_cached(&row.id);
                let is_continue = recent.first().map(|r| r.id == row.id).unwrap_or(false);
                let this_running = running.as_ref() == Some(&row.id);
                let id = row.id.clone();
                let id2 = row.id.clone();
                let chapter = detail.as_ref().and_then(|d| d.chapter.clone()).unwrap_or_default();
                let primary: AnyElement = if this_running {
                    button("home-stop", "Stop", BtnKind::Danger, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.stop(&id, cx))).into_any_element()
                } else if row.installed {
                    button("home-play", if launching.as_ref() == Some(&row.id) { "Launching..." } else { "Play" }, BtnKind::Primary, &t)
                        .w(t.s(110.0))
                        .disabled(launching.is_some())
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.play(&id, window, cx)))
                        .into_any_element()
                } else {
                    button("home-install", "Install", BtnKind::Ghost, &t)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toast("Installing is not part of v1; use the store client", cx)))
                        .into_any_element()
                };
                div()
                    .absolute()
                    .left(t.pad(44.0))
                    .bottom(t.s(40.0))
                    .max_w(t.s(620.0))
                    .flex()
                    .flex_col()
                    .gap(t.s(10.0))
                    .p(t.s(14.0))
                    .rounded(t.s(10.0))
                    .bg(t.art_scrim)
                    .child(eyebrow(if is_continue { "Continue playing" } else { "Recently played" }, &t))
                    .child(div().text_size(t.s(40.0)).font_weight(FontWeight::BOLD).line_height(t.s(44.0)).child(SharedString::from(row.title.clone())))
                    .child(div().font_family(FONT_MONO).text_size(t.s(12.0)).text_color(t.dim).child(SharedString::from(chapter)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(t.s(8.0))
                            .child(div().font_family(FONT_MONO).text_size(t.s(12.0)).text_color(t.text).child(SharedString::from(fmt_hours(row.playtime_secs))))
                            .child(div().text_color(t.faint).child("/"))
                            .child(div().font_family(FONT_MONO).text_size(t.s(12.0)).text_color(t.dim).child(SharedString::from(fmt_ago(row.last_played, now))))
                            .children(self.provider_tags(&row, &t)),
                    )
                    .child(
                        div().flex().gap(t.s(10.0)).mt(t.s(6.0)).child(primary).child(
                            button("home-details", "Details", BtnKind::Ghost, &t)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_game(&id2, cx))),
                        ),
                    )
                    .into_any_element()
            }
            None => div().absolute().left(t.s(44.0)).bottom(t.s(60.0)).child("No games yet. Add a store in Settings.").into_any_element(),
        };

        let card = |this: &mut AppRoot, i: usize, row: &GameRow, window: &mut Window, cx: &mut Context<Self>| -> AnyElement {
            let selected = i == this.home_sel;
            let cw = 148.0 * t.scale.min(1.2);
            let cover = this.cover(row, cw, &t, window, cx);
            let rid = row.id.clone();
            let rrow = row.clone();
            div()
                .id(SharedString::from(format!("recent-{i}")))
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
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if this.home_sel == i {
                        this.open_game(&rid, cx);
                    } else {
                        this.home_sel = i;
                        this.select_game(&rrow);
                        cx.notify();
                    }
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

        // "Ready to install": uninstalled games from the library.
        let ready: Vec<GameRow> = self
            .backend
            .list_games(&GameFilter::default())
            .into_iter()
            .filter(|r| !r.installed)
            .take(8)
            .collect();
        let ready_cards: Vec<AnyElement> = ready
            .iter()
            .enumerate()
            .map(|(ri, r)| {
                let rid = r.id.clone();
                let cw = 120.0 * t.scale.min(1.2);
                div()
                    .id(SharedString::from(format!("ready-{}", r.id)))
                    .relative()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(t.s(6.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_game(&rid, cx)))
                    .child(self.cover(r, cw, &t, window, cx))
                    .child(crate::focus::click_node(&format!("home:ready:{ri}")))
                    .child(div().w(px(cw)).overflow_hidden().whitespace_nowrap().text_size(t.s(12.0)).text_color(t.dim).child(SharedString::from(r.title.clone())))
                    .into_any_element()
            })
            .collect();

        let hints = self.hint_bar(
            &[(UiAction::Left, "Move"), (UiAction::Confirm, "Select"), (UiAction::Context, "Play"), (UiAction::PageRight, "Next page"), (UiAction::Menu, "Palette")],
            &t,
            cx,
        );
        let page = div()
            .id("home-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.home_scroll)
            .child(div().relative().w_full().h(px(hero_h)).child(hero_block))
            .child(
                div()
                    .px(t.pad(44.0))
                    .pb(t.s(40.0))
                    .flex()
                    .flex_col()
                    .gap(t.s(28.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(t.s(10.0))
                            .child(eyebrow("Recently played", &t))
                            .child(div().id("recent-row").flex().gap(t.s(8.0)).overflow_x_scroll().track_scroll(&self.home_recent_scroll).pb(t.s(6.0)).children(cards)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(t.s(10.0))
                            .child(eyebrow("Ready to install", &t))
                            .child(div().id("ready-row").flex().gap(t.s(14.0)).overflow_x_scroll().track_scroll(&self.home_ready_scroll).children(ready_cards)),
                    )
                    .child(hints),
            );
        div().relative().size_full().child(page).child(crate::components::scrollbar("sb-home", &self.home_scroll, &t)).into_any_element()
    }
}

#[allow(dead_code)]
fn _r(_: Route) {}
