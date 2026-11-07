//! Profile page: stats.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px, relative,
};

use gl_input::controller::UiAction;

use crate::{
    app::{AppRoot, Route},
    focus::{add_scroller, click_node},
    backend::fmt_hours,
    components::{BtnKind, button, eyebrow},
    style::{FONT_MONO, Theme, rgb_hsla},
};

impl AppRoot {
    pub fn render_profile(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let s = self.backend.stats();
        let name = self.profile.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        let pad = t.pad(44.0);
        add_scroller(&self.profile_scroll);
        let max_week = s.weekly_hours.iter().cloned().fold(1.0f32, f32::max);
        let max_top = s.top.iter().map(|x| x.2).max().unwrap_or(1).max(1) as f32;
        let max_prov = s.by_provider.iter().map(|x| x.2).max().unwrap_or(1).max(1) as f32;
        let max_genre = s.by_genre.iter().map(|x| x.1).max().unwrap_or(1).max(1) as f32;

        let stat = |k: &str, v: String| -> AnyElement {
            div()
                .flex_1()
                .p(t.s(16.0))
                .bg(rgb_hsla(t.surface, 0.92))
                .border_1()
                .border_color(t.border)
                .flex()
                .flex_col()
                .gap(t.s(4.0))
                .child(div().font_family(FONT_MONO).text_size(t.s(10.0)).text_color(t.faint).child(SharedString::from(k.to_uppercase())))
                .child(div().text_size(t.s(26.0)).font_weight(FontWeight::BOLD).child(crate::decrypt::decrypt(&format!("profile.stat.{k}"), &v)))
                .into_any_element()
        };
        let bar = |label: String, value: String, frac: f32, click: Option<gl_core::GameId>, i: usize, cx: &mut Context<Self>| -> AnyElement {
            let mut row = div()
                .id(SharedString::from(format!("bar-{label}-{i}")))
                .flex()
                .items_center()
                .gap(t.s(10.0))
                .h(t.target(26.0))
                .child(div().w(t.s(150.0)).flex_none().overflow_hidden().whitespace_nowrap().child(SharedString::from(label.clone())))
                .child(
                    div()
                        .flex_1()
                        .h(t.s(8.0))
                        .bg(t.surface2_hsla())
                        .child(div().h_full().w(relative(frac.clamp(0.02, 1.0))).bg(t.accent)),
                )
                .child(div().w(t.s(70.0)).flex_none().font_family(FONT_MONO).text_size(t.s(11.5)).text_color(t.dim).child(SharedString::from(value)));
            if let Some(gid) = click {
                row = row.relative().child(click_node(&format!("pf-bar-{i}"))).cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_game(&gid, cx)));
            }
            row.into_any_element()
        };

        let top_rows: Vec<AnyElement> = s.top.iter().enumerate().map(|(i, (id, title, secs))| bar(title.clone(), fmt_hours(*secs), *secs as f32 / max_top, Some(id.clone()), i, cx)).collect();
        let prov_rows: Vec<AnyElement> = s.by_provider.iter().enumerate().map(|(i, (p, n, secs))| bar(format!("{p} ({n})"), fmt_hours(*secs), *secs as f32 / max_prov, None, i, cx)).collect();
        let genre_rows: Vec<AnyElement> = s.by_genre.iter().enumerate().map(|(i, (g, secs))| bar(g.clone(), fmt_hours(*secs), *secs as f32 / max_genre, None, i, cx)).collect();
        let weeks = div().flex().items_end().gap(t.s(6.0)).h(t.s(110.0)).children(s.weekly_hours.iter().enumerate().map(|(i, h)| {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_end()
                .gap(t.s(4.0))
                .h_full()
                .child(div().w_full().h(px((h / max_week) * 90.0 * t.scale)).bg(if i + 1 == s.weekly_hours.len() { t.accent_hi } else { t.accent_dim }).border_1().border_color(t.accent))
                .child(div().font_family(FONT_MONO).text_size(t.s(9.5)).text_color(t.faint).child(SharedString::from(format!("{:.0}", h))))
        }));

        let panel = |title: &str, body: Vec<AnyElement>| -> AnyElement {
            div().flex_1().min_w_0().flex().flex_col().gap(t.s(8.0)).child(eyebrow(title, &t)).children(body).into_any_element()
        };

        let editor = self.profile_editor(&t, window, cx);
        let hints = self.hint_bar(&[(UiAction::Up, "Move"), (UiAction::Confirm, "Select"), (UiAction::Back, "Back")], &t, cx);
        self.pin_hints(hints);
        let page = div()
            .id("profile-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.profile_scroll)
            .child(
                div()
                    .w_full()
                    .h(px(170.0))
                    .px(pad)
                    .flex()
                    .items_end()
                    .justify_between()
                    .pb(t.s(18.0))
                    .child(
                        div().flex().flex_col().gap(t.s(4.0)).child(eyebrow("Profile", &t)).child(div().text_size(t.s(32.0)).font_weight(FontWeight::BOLD).child(crate::decrypt::decrypt("profile.name", &name))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(t.s(10.0))
                            .child(button("pf-switch", "Switch profile", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.lock(cx))))
                            .child(button("pf-settings", "Profile settings", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.settings.section = crate::schema::Section::Profiles;
                                this.go(Route::Settings, cx);
                            }))),
                    ),
            )
            .child(
                div()
                    .px(pad)
                    .pb(t.s(48.0))
                    .flex()
                    .flex_col()
                    .gap(t.s(28.0))
                    .child(
                        div()
                            .flex()
                            .gap(t.s(14.0))
                            .child(stat("Games", s.games.to_string()))
                            .child(stat("Installed", s.installed.to_string()))
                            .child(stat("Hidden", s.hidden.to_string()))
                            .child(stat("Total playtime", fmt_hours(s.total_secs)))
                            .child(stat("Last 30 days", fmt_hours(s.last_30_days_secs))),
                    )
                    .child(editor)
                    .child(div().flex().flex_col().gap(t.s(8.0)).child(eyebrow("Hours per week (last 12)", &t)).child(weeks))
                    .child(
                        div()
                            .flex()
                            .gap(t.s(40.0))
                            .child(panel("Most played", top_rows))
                            .child(panel("By store", prov_rows))
                            .child(panel("By genre", genre_rows)),
                    ),
            );
        div().relative().size_full().child(page).child(crate::components::scrollbar("sb-profile", &self.profile_scroll, &t)).into_any_element()
    }
}
