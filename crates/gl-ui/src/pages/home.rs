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
    style::{FONT_MONO, Theme, rgb_hsla},
};

impl AppRoot {
    pub fn home_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        let n = {
            let p = self.prefs(cx);
            recent_shown(self.recent.len(), p.num("home.recent_count"), p.d.recent_scale > 0.0)
        };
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
        let recent_h = home_recent_height(t.scale, t.cover_aspect, t.recent_scale, t.home_card_text.trim());
        let info = HomeInfo::from_prefs(self.prefs(cx));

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
                    .children((info.summary && !summary.is_empty()).then(|| {
                        div().max_h(t.s(66.0)).overflow_hidden().text_color(t.dim).line_height(t.s(22.0)).child(crate::decrypt::decrypt_at(Level::Description, "home.summary", &summary))
                    }))
                    .children((info.facts && !facts.is_empty()).then(|| {
                        div().font_family(FONT_MONO).text_size(t.s(11.5)).text_color(t.faint).child(crate::decrypt::decrypt_at(Level::Detail, "home.facts", &facts.join("  /  ")))
                    }))
                    .children(info.has_status_line().then(|| {
                        let line = div().flex().items_center().gap(t.s(8.0));
                        let line = if info.playtime {
                            line.child(div().font_family(FONT_MONO).text_size(t.s(12.0)).text_color(t.text).child(crate::decrypt::decrypt_at(Level::Detail, "home.playtime", &fmt_hours(row.playtime_secs))))
                                .child(div().text_color(t.faint).child("/"))
                                .child(div().font_family(FONT_MONO).text_size(t.s(12.0)).text_color(t.dim).child(crate::decrypt::decrypt_at(Level::Detail, "home.last", &fmt_ago(row.last_played, now))))
                        } else {
                            line
                        };
                        if info.stores { line.children(self.provider_tags(&row, &t, cx)) } else { line }
                    }))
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

        let cw = 148.0 * t.scale.min(1.2) * t.recent_scale;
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
                .border_color(t.card_border(selected))
                .shadow(t.card_glow(selected, 0.7))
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
                .children(t.home_card_text.title().then(|| div().overflow_hidden().whitespace_nowrap().text_size(t.s(12.5)).child(SharedString::from(row.title.clone()))))
                .children(t.home_card_text.details().then(|| div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(fmt_ago(row.last_played, now)))))
                .into_any_element()
        };

        // A hidden row has no cards at all, so it also registers no keyboard or controller targets.
        let show_recent = recent_h > 0.0;
        let shown = recent_shown(recent.len(), self.prefs(cx).num("home.recent_count"), show_recent);
        let mut cards = Vec::new();
        for (i, r) in recent.iter().enumerate().take(shown) {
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
            .children(show_recent.then(|| {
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
                    .child(div().id("recent-row").flex().gap(t.s(8.0)).overflow_x_scroll().track_scroll(&self.home_recent_scroll).pb(t.s(6.0)).children(cards))
            }))
            .into_any_element()
    }
}

#[allow(dead_code)]
fn _r(_: Route) {}

/// How many of the `total` recent games Home's row shows: the `home.recent_count` setting (kept in
/// 1..=10, the most the app loads), nothing when the row is hidden. Navigation uses the same count
/// so the selection can never land on a card that is not drawn.
fn recent_shown(total: usize, wanted: f64, row_visible: bool) -> usize {
    if !row_visible {
        return 0;
    }
    total.min(wanted.round().clamp(1.0, 10.0) as usize)
}

/// Which pieces of the selected-game panel on Home are shown (`home.show_*`). The title, chapter and
/// buttons are always there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HomeInfo {
    summary: bool,
    facts: bool,
    playtime: bool,
    stores: bool,
}

impl HomeInfo {
    fn from_prefs(p: &crate::style::Prefs) -> Self {
        Self { summary: p.bool("home.show_summary"), facts: p.bool("home.show_facts"), playtime: p.bool("home.show_playtime"), stores: p.bool("home.show_stores") }
    }

    /// The playtime / last-played / store-tags line has something to show.
    fn has_status_line(self) -> bool {
        self.playtime || self.stores
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn prefs(pairs: &[(&str, serde_json::Value)]) -> crate::style::Prefs {
        crate::style::Prefs::new(pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())
    }

    #[test]
    fn recent_count_limits_the_row_and_navigation_together() {
        use crate::schema::{Dv, Kind, find_def};
        let def = find_def("home.recent_count").expect("home.recent_count exists");
        assert_eq!(def.default, Dv::N(10.0));
        assert!(matches!(def.kind, Kind::Range { min, max, .. } if min == 3.0 && max == 10.0));
        // Default: everything the app loaded, as before.
        assert_eq!(recent_shown(10, 10.0, true), 10);
        assert_eq!(recent_shown(4, 10.0, true), 4, "never more than there are");
        assert_eq!(recent_shown(10, 5.0, true), 5);
        assert_eq!(recent_shown(0, 5.0, true), 0);
        // Out-of-range stored values are clamped, not trusted.
        assert_eq!(recent_shown(10, 0.0, true), 1);
        assert_eq!(recent_shown(10, 99.0, true), 10);
        assert_eq!(recent_shown(10, 4.6, true), 5);
        // A hidden row shows nothing and therefore also has nothing to navigate.
        assert_eq!(recent_shown(10, 10.0, false), 0);
    }

    #[test]
    fn home_info_defaults_to_everything_shown_and_each_toggle_is_independent() {
        for key in ["home.show_summary", "home.show_facts", "home.show_playtime", "home.show_stores"] {
            assert_eq!(crate::schema::find_def(key).map(|d| d.default), Some(crate::schema::Dv::B(true)), "{key}");
        }
        let all = HomeInfo::from_prefs(&prefs(&[]));
        assert_eq!(all, HomeInfo { summary: true, facts: true, playtime: true, stores: true });
        assert!(all.has_status_line());
        let c = HomeInfo::from_prefs(&prefs(&[("home.show_summary", json!(false))]));
        assert_eq!(c, HomeInfo { summary: false, ..all });
        // The status line disappears only when both of its parts are off.
        assert!(HomeInfo::from_prefs(&prefs(&[("home.show_playtime", json!(false))])).has_status_line());
        assert!(HomeInfo::from_prefs(&prefs(&[("home.show_stores", json!(false))])).has_status_line());
        let none = HomeInfo::from_prefs(&prefs(&[("home.show_playtime", json!(false)), ("home.show_stores", json!(false))]));
        assert!(!none.has_status_line());
    }
}
