//! Profile page: read-only presentation of the profile and its library stats. Editing lives in
//! Settings > Profiles.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px, relative,
};

use gl_input::controller::UiAction;

use crate::{
    app::{AppRoot, Route},
    focus::{add_scroller, click_node},
    backend::{FAVORITE_TAG, GameFilter, GameRow, ProfileStats, fmt_ago, fmt_hours, now_unix},
    components::{BtnKind, button, eyebrow, tag},
    style::{FONT_MONO, Theme, rgb_hsla},
};


/// Fun numbers derived from the library and the stats the backend already computes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FunStats {
    pub owned: usize,
    pub played: usize,
    pub backlog: usize,
    pub completion_pct: u32,
    pub avg_played_secs: u64,
    pub favorites: usize,
    pub longest_game: Option<(String, u64)>,
    pub oldest: Option<(String, i32)>,
    pub top_rated: Option<(String, f32)>,
    pub playing_since: Option<i64>,
    pub longest_streak_weeks: usize,
    pub current_streak_weeks: usize,
    pub favorite_genre: Option<(String, u32)>,
    pub genres_played: usize,
    pub badges: Vec<(&'static str, &'static str)>,
}

/// Longest and trailing runs of weeks with any play.
pub fn week_streaks(weekly: &[f32]) -> (usize, usize) {
    let (mut best, mut run) = (0, 0);
    for h in weekly {
        run = if *h > 0.0 { run + 1 } else { 0 };
        best = best.max(run);
    }
    (best, run)
}

pub fn compute_fun(rows: &[GameRow], s: &ProfileStats) -> FunStats {
    let mut f = FunStats { owned: rows.len(), ..Default::default() };
    let played: Vec<&GameRow> = rows.iter().filter(|r| r.playtime_secs > 0).collect();
    f.played = played.len();
    f.backlog = f.owned - f.played;
    f.completion_pct = if f.owned == 0 { 0 } else { (f.played * 100 / f.owned) as u32 };
    f.avg_played_secs = if played.is_empty() { 0 } else { played.iter().map(|r| r.playtime_secs).sum::<u64>() / played.len() as u64 };
    f.favorites = rows.iter().filter(|r| r.tags.iter().any(|t| t == FAVORITE_TAG)).count();
    f.longest_game = played.iter().max_by_key(|r| r.playtime_secs).map(|r| (r.title.clone(), r.playtime_secs));
    f.oldest = rows.iter().filter_map(|r| r.year.map(|y| (r.title.clone(), y))).filter(|(_, y)| *y > 0).min_by_key(|(_, y)| *y);
    f.top_rated = rows
        .iter()
        .filter_map(|r| r.rating.map(|x| (r.title.clone(), x)))
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    f.playing_since = rows.iter().filter_map(|r| r.last_played).filter(|t| *t > 0).min();
    (f.longest_streak_weeks, f.current_streak_weeks) = week_streaks(&s.weekly_hours);
    let genre_total: u64 = s.by_genre.iter().map(|g| g.1).sum();
    f.genres_played = s.by_genre.len();
    if let (Some(g), true) = (s.by_genre.first(), genre_total > 0) {
        f.favorite_genre = Some((g.0.clone(), (g.1 * 100 / genre_total) as u32));
    }
    let mut b: Vec<(&'static str, &'static str)> = Vec::new();
    if f.owned >= 5 && f.completion_pct >= 75 {
        b.push(("Completionist", "Plays almost everything they own"));
    }
    if f.owned >= 20 && f.backlog * 100 / f.owned >= 60 {
        b.push(("Collector", "A backlog with its own gravity"));
    }
    if f.avg_played_secs >= 20 * 3600 {
        b.push(("Marathoner", "Averages 20+ hours per game"));
    }
    if f.played >= 5 && f.avg_played_secs < 5 * 3600 {
        b.push(("Sampler", "Tries a lot, moves on quickly"));
    }
    if f.favorite_genre.as_ref().is_some_and(|g| g.1 >= 50) {
        b.push(("Genre loyalist", "More than half of all time in one genre"));
    }
    if f.genres_played >= 4 {
        b.push(("Explorer", "Plays across many genres"));
    }
    if f.current_streak_weeks >= 4 {
        b.push(("On a roll", "Playing every week lately"));
    }
    if s.total_secs >= 500 * 3600 {
        b.push(("Veteran", "500+ hours logged"));
    }
    if b.is_empty() {
        b.push(("Newcomer", "Just getting started"));
    }
    f.badges = b;
    f
}

/// "Mar 2023" from a unix timestamp (UTC).
pub fn fmt_month_year(ts: i64) -> String {
    let z = ts.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    const N: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{} {y}", N[(m - 1) as usize])
}

/// Everything the profile page reads from the backend, cached between frames.
pub struct ProfileData {
    key: Option<gl_core::ProfileId>,
    s: ProfileStats,
    fun: FunStats,
    recent: Vec<GameRow>,
}

/// Which blocks of the profile page are shown (`profile.show_*`). The header and the row of headline
/// numbers (games, installed, hidden, playtime) are always there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProfileSections {
    playstyle: bool,
    facts: bool,
    completion: bool,
    weekly: bool,
    breakdowns: bool,
    activity: bool,
}

impl ProfileSections {
    const KEYS: [&'static str; 6] = [
        "profile.show_playstyle",
        "profile.show_facts",
        "profile.show_completion",
        "profile.show_weekly",
        "profile.show_breakdowns",
        "profile.show_activity",
    ];

    fn from_prefs(p: &crate::style::Prefs) -> Self {
        let [playstyle, facts, completion, weekly, breakdowns, activity] = Self::KEYS.map(|k| p.bool(k));
        Self { playstyle, facts, completion, weekly, breakdowns, activity }
    }
}

/// Which of the five headline numbers at the top of the profile page are shown
/// (`profile.stat_*`). With all five off the whole row goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HeadlineStats {
    games: bool,
    installed: bool,
    hidden: bool,
    total: bool,
    last_30: bool,
}

impl HeadlineStats {
    const KEYS: [&'static str; 5] = ["profile.stat_games", "profile.stat_installed", "profile.stat_hidden", "profile.stat_total", "profile.stat_last30"];

    fn from_prefs(p: &crate::style::Prefs) -> Self {
        let [games, installed, hidden, total, last_30] = Self::KEYS.map(|k| p.bool(k));
        Self { games, installed, hidden, total, last_30 }
    }

    fn any(self) -> bool {
        self.games || self.installed || self.hidden || self.total || self.last_30
    }
}

impl AppRoot {
    pub fn render_profile(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        // Stats come from several database queries and the page repaints every frame, so load
        // them once per visit. `go` clears the cache when the page is entered.
        let key = self.profile.as_ref().map(|p| p.id.clone());
        let data = match &self.profile_data {
            Some(d) if d.key == key => d.clone(),
            _ => {
                let s = self.backend.stats();
                let rows = self.games(&GameFilter { include_hidden: true, ..Default::default() });
                let d = std::rc::Rc::new(ProfileData { key, fun: compute_fun(&rows, &s), recent: self.recent_rows(5), s });
                self.profile_data = Some(d.clone());
                d
            }
        };
        let (s, fun, recent) = (&data.s, &data.fun, &data.recent);
        let now = now_unix();
        let sections = ProfileSections::from_prefs(self.prefs(cx));
        let headline = HeadlineStats::from_prefs(self.prefs(cx));
        let hue = self.profile.as_ref().map(|p| p.hue).unwrap_or(190.0);
        let avatar = gl_art::Palette::for_theme(hue, 0.55, t.light).0[2];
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
                .bg(rgb_hsla(t.surface, 0.78))
                .border_1()
                .border_color(t.border)
                .flex()
                .flex_col()
                .gap(t.s(4.0))
                .child(div().font_family(FONT_MONO).text_size(t.s(10.0)).text_color(t.faint).child(SharedString::from(k.to_uppercase())))
                .child(div().text_size(t.s(26.0)).font_weight(FontWeight::BOLD).child(crate::decrypt::decrypt_at(crate::decrypt::Level::Detail, &format!("profile.stat.{k}"), &v)))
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

        let _ = window;
        let fact = |k: &str, big: String, sub: String, click: Option<gl_core::GameId>, i: usize, cx: &mut Context<Self>| -> AnyElement {
            let mut c = div()
                .id(SharedString::from(format!("fact-{i}")))
                .relative()
                .min_w(t.s(200.0))
                .flex_1()
                .p(t.s(14.0))
                .bg(rgb_hsla(t.surface, 0.92))
                .border_1()
                .border_color(t.border)
                .flex()
                .flex_col()
                .gap(t.s(3.0))
                .child(div().font_family(FONT_MONO).text_size(t.s(10.0)).text_color(t.faint).child(SharedString::from(k.to_uppercase())))
                .child(div().text_size(t.s(17.0)).font_weight(FontWeight::BOLD).overflow_hidden().whitespace_nowrap().child(SharedString::from(big)))
                .child(div().text_size(t.s(11.5)).text_color(t.dim).child(SharedString::from(sub)));
            if let Some(gid) = click {
                c = c.child(click_node(&format!("pf-fact-{i}"))).cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_game(&gid, cx)));
            }
            c.into_any_element()
        };
        let mut facts: Vec<AnyElement> = Vec::new();
        if let Some((g, pct)) = &fun.favorite_genre {
            facts.push(fact("Favorite genre", g.clone(), format!("{pct}% of your playtime"), None, 0, cx));
        }
        if let Some((p, n, _)) = s.by_provider.first() {
            facts.push(fact("Favorite platform", p.clone(), format!("{n} games"), None, 1, cx));
        }
        if let Some((id, title, secs)) = s.top.first() {
            facts.push(fact("Most played", title.clone(), fmt_hours(*secs), Some(id.clone()), 2, cx));
        }
        facts.push(fact(
            "Longest streak",
            format!("{} week{}", fun.longest_streak_weeks, if fun.longest_streak_weeks == 1 { "" } else { "s" }),
            format!("{} week(s) running now", fun.current_streak_weeks),
            None,
            3,
            cx,
        ));
        if let Some(ts) = fun.playing_since {
            facts.push(fact("Playing since", fmt_month_year(ts), format!("first tracked {}", fmt_ago(Some(ts), now)), None, 4, cx));
        }
        if let Some((title, y)) = &fun.oldest {
            facts.push(fact("Oldest game", title.clone(), format!("released {y}"), None, 5, cx));
        }
        if let Some((title, r)) = &fun.top_rated {
            facts.push(fact("Highest rated", title.clone(), format!("{r:.1} rating"), None, 6, cx));
        }
        facts.push(fact("Avg per played game", fmt_hours(fun.avg_played_secs), format!("{} favorites marked", fun.favorites), None, 7, cx));
        let completion = div()
            .flex()
            .flex_col()
            .gap(t.s(6.0))
            .child(eyebrow("Library completion", &t))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.s(12.0))
                    .child(div().flex_1().h(t.s(12.0)).bg(t.surface2_hsla()).child(div().h_full().w(relative((fun.completion_pct as f32 / 100.0).clamp(0.01, 1.0))).bg(t.accent)))
                    .child(div().font_family(FONT_MONO).text_size(t.s(12.0)).text_color(t.dim).child(SharedString::from(format!(
                        "{}% / {} played, {} in the backlog",
                        fun.completion_pct, fun.played, fun.backlog
                    )))),
            );
        let badges = div().flex().flex_wrap().gap(t.s(8.0)).children(fun.badges.iter().map(|(n, d)| {
            div()
                .px(t.s(10.0))
                .py(t.s(5.0))
                .bg(t.accent_dim)
                .border_1()
                .border_color(t.accent)
                .flex()
                .flex_col()
                .child(div().text_size(t.s(12.5)).font_weight(FontWeight::BOLD).child(SharedString::from(n.to_string())))
                .child(div().text_size(t.s(10.5)).text_color(t.dim).child(SharedString::from(d.to_string())))
        }));
        let store_chips = div().flex().flex_wrap().gap(t.s(8.0)).children(s.by_provider.iter().map(|(p, n, _)| tag(format!("{p}  {n}"), &t)));
        let activity: Vec<AnyElement> = recent
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let gid = r.id.clone();
                div()
                    .id(SharedString::from(format!("act-{i}")))
                    .relative()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(t.target(26.0))
                    .child(div().overflow_hidden().whitespace_nowrap().child(SharedString::from(r.title.clone())))
                    .child(div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.faint).child(SharedString::from(fmt_ago(r.last_played, now))))
                    .child(click_node(&format!("pf-act-{i}")))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_game(&gid, cx)))
                    .into_any_element()
            })
            .collect();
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
                        div()
                            .flex()
                            .items_end()
                            .gap(t.s(16.0))
                            .child(div().w(t.s(64.0)).h(t.s(64.0)).flex_none().rounded(t.avatar_radius(64.0)).border_2().border_color(t.border_strong).bg(rgb_hsla(avatar, 1.0)))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(t.s(4.0))
                                    .child(eyebrow("Profile", &t))
                                    .child(div().text_size(t.s(32.0)).font_weight(FontWeight::BOLD).child(crate::decrypt::decrypt("profile.name", &name)))
                                    .child(div().text_size(t.s(12.0)).text_color(t.dim).child(SharedString::from(match fun.playing_since {
                                        Some(ts) => format!("{} games / {} played / playing since {}", fun.owned, fun.played, fmt_month_year(ts)),
                                        None => format!("{} games", fun.owned),
                                    }))),
                            ),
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
                    .children(headline.any().then(|| {
                        div()
                            .flex()
                            .gap(t.s(14.0))
                            .children(headline.games.then(|| stat("Games", s.games.to_string())))
                            .children(headline.installed.then(|| stat("Installed", s.installed.to_string())))
                            .children(headline.hidden.then(|| stat("Hidden", s.hidden.to_string())))
                            .children(headline.total.then(|| stat("Total playtime", fmt_hours(s.total_secs))))
                            .children(headline.last_30.then(|| stat("Last 30 days", fmt_hours(s.last_30_days_secs))))
                    }))
                    .children(sections.playstyle.then(|| div().flex().flex_col().gap(t.s(8.0)).child(eyebrow("Playstyle", &t)).child(badges)))
                    .children(sections.facts.then(|| div().flex().flex_wrap().gap(t.s(14.0)).children(facts)))
                    .children(sections.completion.then_some(completion))
                    .children(sections.weekly.then(|| div().flex().flex_col().gap(t.s(8.0)).child(eyebrow("Hours per week (last 12)", &t)).child(weeks)))
                    .children(sections.breakdowns.then(|| {
                        div()
                            .flex()
                            .gap(t.s(40.0))
                            .child(panel("Most played", top_rows))
                            .child(panel("By store", prov_rows))
                            .child(panel("By genre", genre_rows))
                    }))
                    .children(sections.activity.then(|| {
                        div()
                            .flex()
                            .gap(t.s(40.0))
                            .child(panel("Recent activity", activity))
                            .child(div().flex_1().min_w_0().flex().flex_col().gap(t.s(8.0)).child(eyebrow("Games owned per store", &t)).child(store_chips))
                    })),
            );
        div().relative().size_full().child(page).child(crate::components::scrollbar("sb-profile", &self.profile_scroll, &t)).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefs(pairs: &[(&str, serde_json::Value)]) -> crate::style::Prefs {
        crate::style::Prefs::new(pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())
    }

    #[test]
    fn headline_stats_default_to_all_five_and_each_toggle_is_independent() {
        use serde_json::json;
        for key in HeadlineStats::KEYS {
            assert_eq!(crate::schema::find_def(key).map(|d| d.default), Some(crate::schema::Dv::B(true)), "{key}");
        }
        let all = HeadlineStats::from_prefs(&prefs(&[]));
        assert_eq!(all, HeadlineStats { games: true, installed: true, hidden: true, total: true, last_30: true });
        assert!(all.any());
        let expect = [
            HeadlineStats { games: false, ..all },
            HeadlineStats { installed: false, ..all },
            HeadlineStats { hidden: false, ..all },
            HeadlineStats { total: false, ..all },
            HeadlineStats { last_30: false, ..all },
        ];
        for (key, want) in HeadlineStats::KEYS.iter().zip(expect) {
            assert_eq!(HeadlineStats::from_prefs(&prefs(&[(*key, json!(false))])), want, "{key}");
        }
        // The row exists while any number does, and goes only when all five are off.
        let off: Vec<_> = HeadlineStats::KEYS.iter().map(|k| (*k, json!(false))).collect();
        assert!(!HeadlineStats::from_prefs(&prefs(&off)).any());
        let one_left: Vec<_> = HeadlineStats::KEYS.iter().skip(1).map(|k| (*k, json!(false))).collect();
        assert!(HeadlineStats::from_prefs(&prefs(&one_left)).any());
    }

    #[test]
    fn profile_sections_default_to_all_shown_and_each_toggle_is_independent() {
        use serde_json::json;
        for key in ProfileSections::KEYS {
            assert_eq!(crate::schema::find_def(key).map(|d| d.default), Some(crate::schema::Dv::B(true)), "{key}");
        }
        let all = ProfileSections::from_prefs(&prefs(&[]));
        assert_eq!(all, ProfileSections { playstyle: true, facts: true, completion: true, weekly: true, breakdowns: true, activity: true });
        // Each key controls exactly its own block.
        let expect = [
            ProfileSections { playstyle: false, ..all },
            ProfileSections { facts: false, ..all },
            ProfileSections { completion: false, ..all },
            ProfileSections { weekly: false, ..all },
            ProfileSections { breakdowns: false, ..all },
            ProfileSections { activity: false, ..all },
        ];
        for (key, want) in ProfileSections::KEYS.iter().zip(expect) {
            assert_eq!(ProfileSections::from_prefs(&prefs(&[(*key, json!(false))])), want, "{key}");
        }
    }

    fn row(title: &str, secs: u64) -> GameRow {
        GameRow {
            id: gl_core::GameId::new(title),
            title: title.into(),
            installed: false,
            providers: vec![],
            playtime_secs: secs,
            last_played: None,
            tags: vec![],
            genres: vec![],
            hidden: false,
            rating: None,
            year: None,
            hue: 0.0,
            sat: 0.0,
            extra: Default::default(),
        }
    }

    #[test]
    fn streaks() {
        assert_eq!(week_streaks(&[0.0, 1.0, 2.0, 0.0, 3.0, 1.0, 1.0]), (3, 3));
        assert_eq!(week_streaks(&[1.0, 1.0, 0.0]), (2, 0));
        assert_eq!(week_streaks(&[]), (0, 0));
    }

    #[test]
    fn completion_and_badges() {
        let rows = vec![row("a", 3600), row("b", 0), row("c", 7200), row("d", 100), row("e", 50)];
        let f = compute_fun(&rows, &ProfileStats::default());
        assert_eq!((f.owned, f.played, f.backlog, f.completion_pct), (5, 4, 1, 80));
        assert!(f.badges.iter().any(|b| b.0 == "Completionist"));
        assert_eq!(f.longest_game.unwrap().0, "c");
        assert_eq!(compute_fun(&[], &ProfileStats::default()).badges[0].0, "Newcomer");
    }

    #[test]
    fn month_year() {
        assert_eq!(fmt_month_year(0), "Jan 1970");
        assert_eq!(fmt_month_year(1_700_000_000), "Nov 2023");
    }
}
