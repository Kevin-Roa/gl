//! Game page: hero, synopsis, metadata, playtime, per-source rows, launch options
//! (placeholders) and screenshots rendered as generated art.

use gl_art::Mask;
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use gl_input::controller::UiAction;

use crate::{
    app::{AppRoot, Route},
    focus::add_scroller,
    backend::{GameDetail, LaunchOptions, fmt_ago, fmt_hours, now_unix},
    components::{BtnKind, InputOutcome, button, eyebrow, hairline, input_box, segmented, tag},
    pages::provider_label,
    style::{FONT_MONO, Theme, rgb_hsla},
};

impl AppRoot {
    pub fn render_game(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let Route::Game(id) = self.route.clone() else { return div().into_any_element() };
        if self.detail.as_ref().map(|d| &d.game.id) != Some(&id) {
            self.detail = self.backend.game_detail(&id);
        }
        let Some(d) = self.detail.clone() else {
            return div().p(t.s(40.0)).child("Game not found").into_any_element();
        };
        let now = now_unix();
        let running = self.backend.running();
        let this_running = running.as_ref() == Some(&id);
        let other_running = running.is_some() && !this_running;
        let installed = d.installed();
        let id_a = id.clone();
        let id_b = id.clone();
        let id_i = id.clone();
        let hero_h = 420.0 * t.scale.min(1.15);
        let pad = t.pad(44.0);
        add_scroller(&self.game.scroll);
        let launching = self.launching.as_ref() == Some(&id);

        let primary: AnyElement = if this_running {
            button("g-stop", "Stop", BtnKind::Danger, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.stop(&id_a, cx))).into_any_element()
        } else if installed && !other_running {
            button("g-play", if launching { "Launching..." } else { "Play" }, BtnKind::Primary, &t)
                .w(t.s(120.0))
                .disabled(launching)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.play(&id_a, window, cx)))
                .into_any_element()
        } else if installed {
            button("g-play", "Another game is running", BtnKind::Ghost, &t).into_any_element()
        } else {
            button("g-install", "Install", BtnKind::Primary, &t)
                .w(t.s(120.0))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.install(&id_i, window, cx)))
                .into_any_element()
        };
        let hidden = d.game.hidden;
        let session = if this_running { self.session_started.map(|s| format!("Session {}", fmt_clock(s.elapsed().as_secs()))) } else { None };

        let hero_block = div()
            .absolute()
            .left(pad)
            .bottom(t.s(36.0))
            .max_w(t.s(640.0))
            .flex()
            .flex_col()
            .gap(t.s(10.0))
            .p(t.s(14.0))
            .rounded(t.s(10.0))
            .bg(t.art_scrim)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.s(10.0))
                    .child(button("g-back", "Back", BtnKind::Subtle, &t).h(t.target(22.0)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.back(cx))))
                    .child(eyebrow(&d.game.genres.join(" / "), &t)),
            )
            .child(div().text_size(t.s(42.0)).font_weight(FontWeight::BOLD).line_height(t.s(46.0)).child(SharedString::from(d.game.title.clone())))
            .child(div().font_family(FONT_MONO).text_size(t.s(12.0)).text_color(t.dim).child(SharedString::from(d.chapter.clone().unwrap_or_default())))
            .child(
                div()
                    .flex()
                    .gap(t.s(10.0))
                    .items_center()
                    .mt(t.s(6.0))
                    .child(primary)
                    .child(
                        button("g-hide", if hidden { "Unhide" } else { "Hide" }, BtnKind::Ghost, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let _ = this.backend.set_hidden(&id_b, !hidden);
                            this.detail = this.backend.game_detail(&id_b);
                            this.refresh_library();
                            this.toast(if hidden { "Game is visible again" } else { "Game hidden from library views" }, cx);
                        })),
                    )
                    .children(session.map(|s| div().font_family(FONT_MONO).text_size(t.s(12.0)).text_color(t.ok).child(SharedString::from(s)))),
            );

        // Metadata
        let meta = |k: &str, v: String| -> AnyElement {
            div()
                .flex()
                .justify_between()
                .py(t.s(6.0))
                .border_b_1()
                .border_color(t.border)
                .child(div().text_color(t.faint).font_family(FONT_MONO).text_size(t.s(11.0)).child(SharedString::from(k.to_uppercase())))
                .child(div().text_color(t.text).child(SharedString::from(v)))
                .into_any_element()
        };
        let g = &d.game;
        let meta_rows = vec![
            meta("Developer", g.developers.join(", ")),
            meta("Publisher", g.publishers.join(", ")),
            meta("Release", g.release_year.map(|y| y.to_string()).unwrap_or("-".into())),
            meta("Rating", g.rating.map(|r| format!("{r:.0} / 100")).unwrap_or("-".into())),
            meta("How long to beat", d.how_long_to_beat.map(|(a, b)| format!("{a:.0} h main / {b:.0} h complete")).unwrap_or("-".into())),
            meta("ProtonDB", d.protondb.clone().unwrap_or("n/a".into())),
        ];

        // Screenshots as generated art.
        let shots: Vec<AnyElement> = (0..d.screenshots)
            .map(|i| self.art_box(d.game.id.as_str(), 10 + i, (d.hue + i as f32 * 9.0) % 360.0, d.sat, (200.0 * t.scale.min(1.2), 112.0 * t.scale.min(1.2)), Mask::Shot, &t, window, cx))
            .collect();

        let row_info = self.recent.iter().find(|r| r.id == id).cloned();
        let _ = row_info;

        let left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(t.s(22.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(8.0))
                    .p(t.s(12.0))
                    .rounded(t.s(10.0))
                    .bg(t.art_scrim)
                    .child(eyebrow("About", &t))
                    .child(div().text_color(t.dim).line_height(t.s(21.0)).child(SharedString::from(g.summary.clone().unwrap_or_default())))
                    .child(div().flex().flex_wrap().gap(t.s(6.0)).children(g.tags.iter().map(|x| tag(SharedString::from(x.clone()), &t)))),
            )
            .child(div().flex().flex_col().child(eyebrow("Details", &t)).child(div().h(t.s(6.0))).children(meta_rows))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(8.0))
                    .child(eyebrow("Screenshots", &t))
                    .child(div().id("shots").flex().gap(t.s(10.0)).overflow_x_scroll().children(shots)),
            );

        let right = div()
            .w(t.s(380.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(t.s(22.0))
            .child(self.playtime_card(&d, &t, now))
            .child(self.sources_card(&d, &t, this_running, window, cx))
            .child(self.launch_options_card(&d, &t, window, cx));

        let page = div()
            .id("game-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.game.scroll)
            .child(div().relative().w_full().h(px(hero_h)).child(hero_block))
            .child(div().px(pad).pb(t.s(48.0)).flex().gap(t.s(40.0)).child(left).child(right))
            .child(div().px(pad).pb(t.s(24.0)).child(self.hint_bar(&[(UiAction::Up, "Move"), (UiAction::Confirm, "Select"), (UiAction::Context, "Play / stop"), (UiAction::Back, "Back")], &t, cx)));
        div().relative().size_full().child(page).child(crate::components::scrollbar("sb-game", &self.game.scroll, &t)).into_any_element()
    }

    fn playtime_card(&self, d: &GameDetail, t: &Theme, now: i64) -> AnyElement {
        let t = *t;
        let stat = |k: &str, v: String| {
            div()
                .flex()
                .flex_col()
                .gap(t.s(2.0))
                .child(div().font_family(FONT_MONO).text_size(t.s(10.0)).text_color(t.faint).child(SharedString::from(k.to_uppercase())))
                .child(div().text_size(t.s(20.0)).child(SharedString::from(v)))
        };
        div()
            .p(t.s(16.0))
            .bg(rgb_hsla(t.surface, 0.9))
            .border_1()
            .border_color(t.border)
            .flex()
            .gap(t.s(28.0))
            .child(stat("Playtime", fmt_hours(d.playtime_secs())))
            .child(stat("Last played", fmt_ago(d.last_played(), now)))
            .child(stat("Sources", d.sources.len().to_string()))
            .into_any_element()
    }

    fn sources_card(&self, d: &GameDetail, t: &Theme, this_running: bool, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let rows: Vec<AnyElement> = d
            .sources
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let gid = d.game.id.clone();
                let sid = s.id.clone();
                let installed = s.installed;
                div()
                    .py(t.s(10.0))
                    .flex()
                    .flex_col()
                    .gap(t.s(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().flex().items_center().gap(t.s(8.0)).child(div().text_size(t.s(14.0)).child(provider_label(&s.provider.0))).child(tag(if installed { "Installed" } else { "Not installed" }, &t)))
                            .child(
                                button(SharedString::from(format!("src-play-{i}")), "Launch", if installed && !this_running { BtnKind::Ghost } else { BtnKind::Subtle }, &t)
                                    .h(t.target(24.0))
                                    .disabled(!installed || this_running)
                                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                        let _ = &sid;
                                        this.play(&gid, window, cx)
                                    })),
                            ),
                    )
                    .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(format!(
                        "{}  /  {}  /  {}",
                        s.account.clone().unwrap_or_else(|| "local".into()),
                        fmt_hours(s.playtime_secs),
                        s.size_bytes.map(|b| format!("{:.1} GB", b as f64 / 1e9)).unwrap_or_default()
                    ))))
                    .children(s.install_path.as_ref().map(|p| div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(p.display().to_string()))))
                    .child(hairline(&t))
                    .into_any_element()
            })
            .collect();
        div().flex().flex_col().child(eyebrow("Owned on", &t)).children(rows).into_any_element()
    }

    fn launch_options_card(&mut self, d: &GameDetail, t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let compat = ["Default", "Proton", "Wine", "None"];
        let onplay = ["Global", "Stay", "Minimize", "Close"];
        let ci = compat.iter().position(|c| *c == d.launch_options.compat_layer).unwrap_or(0);
        let oi = onplay.iter().position(|c| *c == d.launch_options.on_play).unwrap_or(0);
        let gid = d.game.id.clone();
        let gid2 = d.game.id.clone();
        let gid3 = d.game.id.clone();
        let (h1, h2) = (cx.entity(), cx.entity());
        let focused = self.game.args.focus.is_focused(window);
        let opts = d.launch_options.clone();
        let (o1, o2) = (opts.clone(), opts.clone());
        div()
            .flex()
            .flex_col()
            .gap(t.s(10.0))
            .child(eyebrow("Launch options  (placeholders)", &t))
            .child(
                input_box("g-args", &self.game.args, "Launch arguments", focused, &t).on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                    match AppRoot::input_key(ev, &mut this.game.args, cx) {
                        InputOutcome::Submit | InputOutcome::Cancel => {
                            let _ = this.backend.set_launch_options(&gid3, LaunchOptions { args: this.game.args.text(), ..opts.clone() });
                            window.focus(&this.focus, cx);
                        }
                        _ => {}
                    }
                    cx.notify();
                })),
            )
            .child(div().text_color(t.faint).text_size(t.s(11.5)).child("Compatibility layer"))
            .child(segmented("g-compat", &compat, ci, &t, move |i, _, cx| {
                let (gid, o) = (gid.clone(), o1.clone());
                h1.update(cx, |this, cx| {
                    let _ = this.backend.set_launch_options(&gid, LaunchOptions { compat_layer: compat[i].to_string(), ..o });
                    this.detail = this.backend.game_detail(&gid);
                    cx.notify();
                })
            }))
            .child(div().text_color(t.faint).text_size(t.s(11.5)).child("When this game starts"))
            .child(segmented("g-onplay", &onplay, oi, &t, move |i, _, cx| {
                let (gid, o) = (gid2.clone(), o2.clone());
                h2.update(cx, |this, cx| {
                    let _ = this.backend.set_launch_options(&gid, LaunchOptions { on_play: onplay[i].to_string(), ..o });
                    this.detail = this.backend.game_detail(&gid);
                    cx.notify();
                })
            }))
            .into_any_element()
    }
}

fn fmt_clock(secs: u64) -> String {
    format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
}
