//! Library: virtualized grid, list and detail views with sorting, filtering and search.
//! Covers are rendered once via gl-art, cached as textures (LRU) and only visible rows
//! ask for them.

use std::ops::Range;

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, Window, div, px, uniform_list,
};

use gl_input::controller::UiAction;

use crate::{decrypt::Level, layout};

use crate::{
    app::{AppRoot, Nav, ViewMode},
    focus::{NodeKind, lib_key, tracker},
    backend::{GameRow, SortKey, fmt_ago, fmt_hours, now_unix},
    components::{BtnKind, InputOutcome, button, chip, eyebrow, input_box, scrollbar, scrollbar_list, segmented},
    pages::provider_code,
    style::{CardText, FONT_MONO, Theme},
};

const GRID_GAP: f32 = 18.0;
const PAD: f32 = 36.0;
/// Horizontal chrome around a cover in a grid cell (3px padding + 1px border each side).
const CELL_CHROME: f32 = 8.0;
/// Space kept clear at the right edge for the overlay scrollbar.
const SCROLLBAR_RESERVE: f32 = 12.0;

/// Columns that fit in `vw` with `side` padding on each side and the scrollbar gutter, for
/// cells `cell_w` wide separated by `gap`. Always at least 1, never wider than the row.
fn grid_cols(vw: f32, side: f32, cell_w: f32, gap: f32) -> usize {
    let avail = vw - side * 2.0 - SCROLLBAR_RESERVE.min(side);
    (((avail + gap) / (cell_w + gap)).floor() as usize).max(1)
}

/// Arrow for a sort direction: up is ascending. Title is naturally ascending and the other keys
/// naturally descending (best/most recent first); `descending` flips that.
fn sort_arrow(sort: SortKey, descending: bool) -> &'static str {
    if (sort == SortKey::Title) != descending { "\u{25B2}" } else { "\u{25BC}" }
}

impl AppRoot {
    /// Header click: sort by `key`, or flip the direction when it is already the sort.
    fn sort_by_column(&mut self, key: SortKey, cx: &mut Context<Self>) {
        if self.lib.filter.sort == key {
            self.lib.filter.descending = !self.lib.filter.descending;
        } else {
            self.lib.filter.sort = key;
            self.lib.filter.descending = false;
        }
        self.lib_changed(cx);
    }

    pub fn lib_select(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.lib.rows.is_empty() {
            return;
        }
        let ix = ix.min(self.lib.rows.len() - 1);
        self.lib.sel = ix;
        let row = self.lib.rows[ix].clone();
        self.select_game(&row);
        let cols = if self.lib.view == ViewMode::Grid { self.lib.cols.max(1) } else { 1 };
        match self.lib.view {
            ViewMode::Grid => self.lib.grid_scroll.scroll_to_item(ix / cols, ScrollStrategy::Nearest),
            _ => self.lib.list_scroll.scroll_to_item(ix, ScrollStrategy::Nearest),
        }
        cx.notify();
    }

    pub fn library_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        let cols = if self.lib.view == ViewMode::Grid { self.lib.cols.max(1) } else { 1 };
        let sel = self.lib.sel;
        match nav {
            Nav::Left => self.lib_select(sel.saturating_sub(1), cx),
            Nav::Right => self.lib_select(sel + 1, cx),
            Nav::Up => self.lib_select(sel.saturating_sub(cols), cx),
            Nav::Down => self.lib_select(sel + cols, cx),
            Nav::Accept => {
                if let Some(r) = self.lib.rows.get(sel).cloned() {
                    self.open_game(&r.id, cx);
                }
            }
            Nav::Alt => {
                if let Some(r) = self.lib.rows.get(sel).cloned() {
                    self.select_game(&r);
                    self.play(&r.id, window, cx);
                }
            }
            Nav::Back if self.org.menu.is_some() => {
                self.org.menu = None;
                cx.notify();
            }
            Nav::Back => self.back(cx),
            _ => {}
        }
    }

    pub(crate) fn lib_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh_library();
        if let Some(r) = self.lib.rows.get(self.lib.sel).cloned() {
            self.select_game(&r);
        }
        cx.notify();
    }

    fn grid_metrics(&self, t: &Theme, cx: &gpui::App, vw: f32) -> (f32, usize) {
        let cw = (self.prefs(cx).num("library.cover_width") as f32 * t.scale.min(1.25)).round();
        let side = f32::from(t.s(PAD));
        (cw, grid_cols(vw, side, cw + CELL_CHROME, GRID_GAP))
    }

    pub fn render_library(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        if self.lib.empty {
            return self.render_empty_library(&t, "lib", cx);
        }
        let vw = f32::from(window.viewport_size().width) - Self::sidebar_px(&t);
        let (cw, cols) = self.grid_metrics(&t, cx, vw);
        self.lib.cols = cols;
        let n = self.lib.rows.len();
        let focused = self.lib.query.focus.is_focused(window);
        let pad = t.pad(PAD);
        let parts = HeaderParts::from_prefs(self.prefs(cx));

        // Header over the dim hero strip.
        let header = div()
            .w_full()
            .h(px(crate::app::library_header_height(t.scale, t.library_header)))
            .flex_none()
            .px(pad)
            .flex()
            .items_end()
            .justify_between()
            .pb(t.s(16.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(4.0))
                    .child(eyebrow(&self.org.scope_title(), &t))
                    .children(parts.count.then(|| div().text_size(t.s(30.0)).font_weight(FontWeight::BOLD).child(SharedString::from(format!("{n} games"))))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.s(12.0))
                    .child(
                        div().w(t.s(300.0)).child(input_box("lib-search", &self.lib.query, "Search  ( / )", focused, &t).on_key_down(cx.listener(
                            |this, ev: &KeyDownEvent, window, cx| {
                                match AppRoot::input_key(ev, &mut this.lib.query, cx) {
                                    InputOutcome::Changed => {
                                        this.lib.filter.query = this.lib.query.text();
                                        this.lib.sel = 0;
                                        this.lib_changed(cx);
                                    }
                                    InputOutcome::Submit | InputOutcome::Cancel => window.focus(&this.focus, cx),
                                    InputOutcome::Moved => cx.notify(),
                                    InputOutcome::Ignored => {
                                        // Arrow down hands over to the grid.
                                        if matches!(ev.keystroke.key.as_str(), "down" | "up") {
                                            window.focus(&this.focus, cx);
                                            cx.stop_propagation();
                                        }
                                    }
                                }
                            },
                        ))),
                    )
                    .children(parts.view_switch.then(|| {
                        segmented("lib-view", &["Grid", "List", "Detail", "Shelf"], self.lib.view.index(), &t, {
                            let h = cx.entity();
                            move |i, _, cx| {
                                h.update(cx, |this, cx| {
                                    this.lib.view = [ViewMode::Grid, ViewMode::List, ViewMode::Detail, ViewMode::Shelf][i];
                                    cx.notify();
                                })
                            }
                        })
                    })),
            );

        let filters = self.render_filters(&t, cx);

        let body: AnyElement = match self.lib.view {
            ViewMode::Grid => {
                let rows_n = n.div_ceil(cols);
                let ch = t.cover_h(cw);
                let row_h = ch + t.scale * CardText::from_id(&self.prefs(cx).string("library.card_text")).reserve() + GRID_GAP;
                let list = uniform_list(
                    "lib-grid",
                    rows_n,
                    cx.processor(move |this, range: Range<usize>, window, cx| {
                        let t = this.theme(cx);
                        let cols = this.lib.cols.max(1);
                        range
                            .map(|r| {
                                let cells: Vec<AnyElement> = (r * cols..((r + 1) * cols).min(this.lib.rows.len()))
                                    .map(|i| this.grid_cell(i, cw, &t, window, cx))
                                    .collect();
                                div().w_full().h(px(row_h)).px(t.s(PAD)).flex().gap(px(GRID_GAP)).children(cells)
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.lib.grid_scroll)
                .size_full();
                div().relative().size_full().child(list).child(scrollbar_list("sb-lib-grid", &self.lib.grid_scroll, &t)).into_any_element()
            }
            ViewMode::List => self.list_view(&t, false, cx),
            ViewMode::Shelf => self.shelf_view(&t, cw, window, cx),
            ViewMode::Detail => {
                let sel = self.lib.rows.get(self.lib.sel).cloned();
                let panel = self.detail_panel(sel, &t, window, cx);
                div()
                    .size_full()
                    .flex()
                    .child(div().w(t.s(380.0)).h_full().flex_none().border_r_1().border_color(t.border).child(self.list_view(&t, true, cx)))
                    .child(div().flex_1().h_full().min_w_0().child(panel))
                    .into_any_element()
            }
        };

        let hints = self.hint_bar(
            &[(UiAction::Up, "Move"), (UiAction::Confirm, "Open"), (UiAction::Context, "Play"), (UiAction::Search, "Search"), (UiAction::PageRight, "Next page"), (UiAction::Menu, "Palette")],
            &t,
            cx,
        );
        let right = self.prefs(cx).string(layout::KEY_SIDEBAR_SIDE) == "right";
        let sidebar = self.render_lib_sidebar(&t, window, right, cx);
        let (sidebar_l, sidebar_r) = if right { (None, Some(sidebar)) } else { (Some(sidebar), None) };
        let editor = self.render_rule_editor(&t, window, cx);
        let menu = self.render_game_menu(&t, window, cx);
        let page = div()
            .relative()
            .size_full()
            .flex()
            .flex()
            // The sidebar runs the full page height; the header and results sit beside it.
            .children(sidebar_l)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(filters)
                    .child(div().flex_1().min_h_0().w_full().pt(t.s(10.0)).child(body)),
            )
            .children(sidebar_r)
            .children(editor)
            .children(menu)
            .into_any_element();
        self.pin_hints(hints);
        page
    }

    fn render_filters(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let f = self.lib.filter.clone();
        let pad = t.s(PAD);
        let sort_ix = SortKey::ALL.iter().position(|k| *k == f.sort).unwrap_or(0);
        let h2 = cx.entity();
        let h3 = cx.entity();
        div()
            .w_full()
            .flex_none()
            .px(pad)
            .py(t.s(8.0))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(t.s(8.0))
            .child(div().flex_1().flex().flex_wrap().items_center().gap(t.s(6.0)).children(self.sidebar_filters_active().then(|| {
                chip("f-clear", "Clear filters", false, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.clear_filters(cx))).into_any_element()
            })))
            .child(
                // One unit so the label never wraps away from its controls.
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(t.s(8.0))
                    .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child("SORT"))
                    .child(segmented("fs", &["Title", "Recent", "Hours", "Rating", "Year"], sort_ix, &t, move |i, _, cx| {
                        h2.update(cx, |this, cx| {
                            this.lib.filter.sort = SortKey::ALL[i];
                            this.lib_changed(cx);
                        })
                    }))
                    .child(
                        div()
                            .id("f-dir")
                            .w(t.target(28.0))
                            .h(t.target(28.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .border_1()
                            .border_color(t.border)
                            .text_size(t.s(11.0))
                            .text_color(t.accent_hi)
                            .hover(move |s| s.border_color(t.border_strong))
                            .child(sort_arrow(f.sort, f.descending))
                            .on_click(move |_, _, cx| {
                                h3.update(cx, |this, cx| {
                                    this.lib.filter.descending = !this.lib.filter.descending;
                                    this.lib_changed(cx);
                                })
                            }),
                    ),
            )
            .into_any_element()
    }

    fn grid_cell(&mut self, i: usize, cw: f32, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let row = self.lib.rows[i].clone();
        let selected = i == self.lib.sel;
        let group = format!("cell-{}", row.id);
        let cover = self.cover_with_play(&row, cw, selected, &group, t, window, cx);
        let t = *t;
        let text = CardText::from_id(&self.prefs(cx).string("library.card_text"));
        let rid = row.id.clone();
        let rrow = row.clone();
        div()
            .id(SharedString::from(group.clone()))
            .group(group)
            .relative()
            .flex_none()
            .w(px(cw + 8.0))
            .p(px(3.0))
            .flex()
            .flex_col()
            .gap(t.s(5.0))
            .cursor_pointer()
            .border_1()
            .border_color(t.card_border(selected))
            .shadow(t.card_glow(selected, 0.8))
            .hover(move |s| s.border_color(t.border_strong))
            .opacity(if row.installed { 1.0 } else { 0.78 })
            // Anywhere on the card opens the game page; the Play button handles its own click.
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.lib.sel = i;
                this.select_game(&rrow);
                this.open_game(&rid, cx);
            }))
            .on_mouse_down(gpui::MouseButton::Right, cx.listener({
                let id = row.id.clone();
                move |this, ev: &gpui::MouseDownEvent, _, cx| this.open_game_menu(&id, ev.position, cx)
            }))
            .child(cover)
            .child(tracker(&lib_key(i), NodeKind::Lib(i), None, None))
            .children(text.title().then(|| div().overflow_hidden().whitespace_nowrap().text_size(t.s(12.5)).child(SharedString::from(row.title.clone()))))
            .children(text.details().then(|| {
                div()
                    .font_family(FONT_MONO)
                    .text_size(t.s(10.5))
                    .text_color(t.faint)
                    .child(SharedString::from(if row.playtime_secs > 0 { fmt_hours(row.playtime_secs) } else { row.genres.first().cloned().unwrap_or_default() }))
            }))
            .into_any_element()
    }

    fn list_view(&mut self, t: &Theme, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let n = self.lib.rows.len();
        let row_h = list_row_height(&self.prefs(cx).string("library.list_density"), compact, t.scale, f32::from(t.target(36.0)));
        let cols = if compact { Vec::new() } else { ListCols::from_prefs(self.prefs(cx)).widths() };
        let t = *t;
        let row_cols = cols.clone();
        let list = uniform_list(
            "lib-list",
            n,
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                let t = this.theme(cx);
                let now = now_unix();
                range
                    .map(|i| {
                        let row = this.lib.rows[i].clone();
                        let rid = row.id.clone();
                        let rrow = row.clone();
                        let selected = i == this.lib.sel;
                        let group = format!("row-{}", row.id);
                        let mut el = crate::components::list_row(SharedString::from(group.clone()), selected, &t)
                            .group(group.clone())
                            .h(px(row_h))
                            .focusable(false)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if this.lib.sel == i && this.selected.as_ref().map(|r| &r.id) == Some(&rid) {
                                    this.open_game(&rid, cx);
                                } else {
                                    this.lib.sel = i;
                                    this.select_game(&rrow);
                                    cx.notify();
                                }
                            }))
                            .on_mouse_down(gpui::MouseButton::Right, cx.listener({
                                let id = row.id.clone();
                                move |this, ev: &gpui::MouseDownEvent, _, cx| this.open_game_menu(&id, ev.position, cx)
                            }))
                            .child(tracker(&lib_key(i), NodeKind::Lib(i), None, None))
                            .child(div().w(px(6.0)).h(px(6.0)).flex_none().bg(if row.installed { t.ok } else { t.faint }))
                            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_color(if row.installed { t.text } else { t.dim }).child(SharedString::from(row.title.clone())));
                        for (col, w) in &row_cols {
                            let cell = div().w(t.s(*w)).flex_none();
                            el = el.child(match col {
                                ListCol::Stores => cell.font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.faint).child(SharedString::from(row.providers.iter().map(|p| provider_code(p)).collect::<Vec<_>>().join(" "))),
                                ListCol::Genre => cell.text_color(t.dim).child(SharedString::from(row.genres.first().cloned().unwrap_or_default())),
                                ListCol::Time => cell.font_family(FONT_MONO).text_size(t.s(11.5)).child(SharedString::from(fmt_hours(row.playtime_secs))),
                                ListCol::Last => cell.font_family(FONT_MONO).text_size(t.s(11.5)).text_color(t.dim).child(SharedString::from(fmt_ago(row.last_played, now))),
                            });
                        }
                        el = el.child(this.gear_button_row(&row.id, &group, selected, &t, cx));
                        div().w_full().px(t.s(PAD / 2.0)).child(el)
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.lib.list_scroll)
        .size_full();
        // Sticky header: lives outside the scrolling list.
        let (cur, desc) = (self.lib.filter.sort, self.lib.filter.descending);
        let col = |id: &'static str, label: &'static str, key: Option<SortKey>, w: Option<f32>, cx: &mut Context<Self>| {
            let active = key == Some(cur);
            let text = if active { format!("{label} {}", sort_arrow(cur, desc)) } else { label.to_string() };
            let mut el = div()
                .id(id)
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .font_family(FONT_MONO)
                .text_size(t.s(10.5))
                .text_color(if active { t.accent_hi } else { t.faint })
                .child(SharedString::from(text.to_uppercase()));
            el = match w {
                Some(w) => el.w(t.s(w)),
                None => el.flex_1().min_w_0(),
            };
            if let Some(k) = key {
                el = el.cursor_pointer().hover(move |s| s.text_color(t.text)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.sort_by_column(k, cx)));
            }
            el
        };
        let mut head = div()
            .w_full()
            .flex_none()
            .h(t.s(28.0))
            .px(t.s(PAD / 2.0 + 13.0))
            .flex()
            .items_center()
            .gap(t.s(10.0))
            .border_b_1()
            .border_color(t.border)
            .child(div().w(px(6.0)).flex_none())
            .child(col("lh-title", "Title", Some(SortKey::Title), None, cx));
        for (c, w) in &cols {
            head = head.child(match c {
                ListCol::Stores => col("lh-stores", "Stores", None, Some(*w), cx),
                ListCol::Genre => col("lh-genre", "Genre", None, Some(*w), cx),
                ListCol::Time => col("lh-time", "Playtime", Some(SortKey::Playtime), Some(*w), cx),
                ListCol::Last => col("lh-last", "Last played", Some(SortKey::LastPlayed), Some(*w), cx),
            });
        }
        let body = div().relative().flex_1().min_h_0().w_full().child(list).child(scrollbar_list("sb-lib-list", &self.lib.list_scroll, &t));
        div().size_full().flex().flex_col().child(head).child(body).into_any_element()
    }

    fn detail_panel(&mut self, sel: Option<GameRow>, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let Some(row) = sel else {
            return div().p(t.s(24.0)).text_color(t.faint).child("No games match the filters.").into_any_element();
        };
        if self.lib.detail_cache.as_ref().map(|d| &d.game.id) != Some(&row.id) {
            self.lib.detail_cache = self.backend.game_detail(&row.id);
        }
        let Some(detail) = self.lib.detail_cache.clone() else { return div().into_any_element() };
        let running = self.backend.running();
        let id = row.id.clone();
        let id2 = row.id.clone();
        let id3 = row.id.clone();
        let this_running = running.as_ref() == Some(&row.id);
        let launching = self.launching.as_ref() == Some(&row.id);
        let primary: AnyElement = if this_running {
            button("dp-stop", "Stop", BtnKind::Danger, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.stop(&id, cx))).into_any_element()
        } else if row.installed {
            button("dp-play", if launching { "Launching..." } else { "Play" }, BtnKind::Primary, &t).w(t.s(100.0)).disabled(launching).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.play(&id, window, cx))).into_any_element()
        } else {
            button("dp-inst", "Install", BtnKind::Primary, &t).w(t.s(100.0)).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.install(&id, window, cx))).into_any_element()
        };
        let bar = scrollbar("sb-lib-detail", &self.lib.detail_scroll, &t);
        let panel = div()
            .id("detail-panel")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.lib.detail_scroll)
            .p(t.s(24.0))
            .flex()
            .gap(t.s(24.0))
            .child(self.cover(&row, 210.0 * t.scale.min(1.2), &t, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(t.s(10.0))
                    .child(eyebrow(&row.genres.join(" / "), &t))
                    .child(div().text_size(t.s(26.0)).font_weight(FontWeight::BOLD).child(crate::decrypt::decrypt("library.title", &row.title)))
                    .child(div().font_family(FONT_MONO).text_size(t.s(11.5)).text_color(t.dim).child(crate::decrypt::decrypt_at(Level::Detail, "library.chapter", &detail.chapter.clone().unwrap_or_default())))
                    .child(div().flex().gap(t.s(6.0)).children(self.provider_tags(&row, &t, cx)))
                    .child(div().flex().gap(t.s(10.0)).child(primary).child(button("dp-open", "Open page", BtnKind::Ghost, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_game(&id2, cx)))).child(button("dp-settings", "Settings", BtnKind::Subtle, &t).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.open_game_modal(&id3, crate::pages::GmTab::Launch, window, cx)))))
                    .child(div().text_color(t.dim).line_height(t.s(20.0)).child(crate::decrypt::decrypt_at(Level::Description, "library.summary", &detail.game.summary.clone().unwrap_or_default())))
                    .child(div().font_family(FONT_MONO).text_size(t.s(11.5)).text_color(t.dim).child(crate::decrypt::decrypt_at(
                        Level::Detail,
                        "library.facts",
                        &format!(
                            "{}  /  last played {}  /  rating {}",
                            fmt_hours(row.playtime_secs),
                            fmt_ago(row.last_played, now_unix()),
                            row.rating.map(|r| format!("{r:.0}")).unwrap_or("-".into())
                        ),
                    ))),
            );
        div().relative().size_full().child(panel).child(bar).into_any_element()
    }
}

/// Which optional parts of the library header are shown (`library.show_count`, `library.show_view`).
/// The collection title and the search box are always there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HeaderParts {
    count: bool,
    view_switch: bool,
}

impl HeaderParts {
    fn from_prefs(p: &crate::style::Prefs) -> Self {
        Self { count: p.bool("library.show_count"), view_switch: p.bool("library.show_view") }
    }
}

/// Which optional columns the wide list view shows (`library.col_*`). Title is always shown. The
/// header and every row read the same value, so they cannot disagree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ListCols {
    stores: bool,
    genre: bool,
    time: bool,
    last: bool,
}

impl ListCols {
    fn from_prefs(p: &crate::style::Prefs) -> Self {
        Self { stores: p.bool("library.col_stores"), genre: p.bool("library.col_genre"), time: p.bool("library.col_time"), last: p.bool("library.col_last") }
    }

    /// Width in design px of every shown column, in order, for the header and the row to share.
    fn widths(self) -> Vec<(ListCol, f32)> {
        [(self.stores, ListCol::Stores, 110.0), (self.genre, ListCol::Genre, 120.0), (self.time, ListCol::Time, 80.0), (self.last, ListCol::Last, 110.0)]
            .into_iter()
            .filter(|(on, ..)| *on)
            .map(|(_, c, w)| (c, w))
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListCol {
    Stores,
    Genre,
    Time,
    Last,
}

/// Height of one list row for a `library.list_density` id. `min_target` is the smallest height a
/// row can take (its own minimum for the display mode): a uniform list needs every row exactly the
/// height it is told, so the tight setting never goes below that. The default is the original
/// 40 (38 in the narrow list beside the detail panel).
fn list_row_height(density: &str, compact: bool, scale: f32, min_target: f32) -> f32 {
    let base = match density {
        "tight" => 34.0,
        "roomy" => 52.0,
        _ if compact => 38.0,
        _ => 40.0,
    };
    (scale * base).max(min_target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_text_options_match_the_schema_and_the_reserved_height_follows_them() {
        let Some(crate::schema::Kind::Choice(opts)) = crate::schema::find_def("library.card_text").map(|d| d.kind) else {
            panic!("library.card_text must be a Choice");
        };
        const IDS: [&str; 3] = ["full", "title", "none"];
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), IDS);
        assert_eq!(crate::schema::find_def("library.card_text").map(|d| d.default), Some(crate::schema::Dv::S("full")));
        let [full, title, none] = IDS.map(CardText::from_id);
        assert_eq!((full, title, none), (CardText::Full, CardText::Title, CardText::None));
        assert_eq!(CardText::from_id("nope"), CardText::Full);
        // Default keeps the original 48 and both lines.
        assert_eq!(full.reserve(), 48.0);
        assert!(full.title() && full.details());
        assert!(title.title() && !title.details());
        assert!(!none.title() && !none.details());
        // Less text reserves less room, and every style still keeps the card's own padding and border.
        assert!(none.reserve() < title.reserve() && title.reserve() < full.reserve());
        assert!(none.reserve() >= 8.0, "3 px padding and a 1 px border on each side");
    }

    #[test]
    fn header_parts_default_to_shown_and_toggles_are_independent() {
        use crate::style::Prefs;
        use serde_json::json;
        let prefs = |pairs: &[(&str, serde_json::Value)]| Prefs::new(pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect());
        for key in ["library.show_count", "library.show_view"] {
            assert_eq!(crate::schema::find_def(key).map(|d| d.default), Some(crate::schema::Dv::B(true)), "{key}");
        }
        let all = HeaderParts::from_prefs(&prefs(&[]));
        assert_eq!(all, HeaderParts { count: true, view_switch: true });
        assert_eq!(HeaderParts::from_prefs(&prefs(&[("library.show_count", json!(false))])), HeaderParts { count: false, ..all });
        assert_eq!(HeaderParts::from_prefs(&prefs(&[("library.show_view", json!(false))])), HeaderParts { view_switch: false, ..all });
    }

    #[test]
    fn list_columns_default_to_the_original_four_and_header_and_rows_share_them() {
        use crate::style::Prefs;
        use serde_json::json;
        let prefs = |pairs: &[(&str, serde_json::Value)]| Prefs::new(pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect());
        for key in ["library.col_stores", "library.col_genre", "library.col_time", "library.col_last"] {
            assert_eq!(crate::schema::find_def(key).map(|d| d.default), Some(crate::schema::Dv::B(true)), "{key}");
        }
        // Default: the four original columns, same order and widths as before.
        let all = ListCols::from_prefs(&prefs(&[])).widths();
        assert_eq!(all, [(ListCol::Stores, 110.0), (ListCol::Genre, 120.0), (ListCol::Time, 80.0), (ListCol::Last, 110.0)]);
        // Turning one off removes just that column and keeps the others in order.
        let c = ListCols::from_prefs(&prefs(&[("library.col_genre", json!(false))]));
        assert_eq!(c, ListCols { stores: true, genre: false, time: true, last: true });
        assert_eq!(c.widths().iter().map(|(c, _)| *c).collect::<Vec<_>>(), [ListCol::Stores, ListCol::Time, ListCol::Last]);
        // All off leaves only the title.
        let none = ListCols::from_prefs(&prefs(&[
            ("library.col_stores", json!(false)),
            ("library.col_genre", json!(false)),
            ("library.col_time", json!(false)),
            ("library.col_last", json!(false)),
        ]));
        assert!(none.widths().is_empty());
    }

    #[test]
    fn list_density_steps_up_and_never_drops_below_a_rows_own_minimum() {
        let Some(crate::schema::Kind::Choice(opts)) = crate::schema::find_def("library.list_density").map(|d| d.kind) else {
            panic!("library.list_density must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), ["tight", "normal", "roomy"]);
        assert_eq!(crate::schema::find_def("library.list_density").map(|d| d.default), Some(crate::schema::Dv::S("normal")));
        // (UI scale, minimum row height for that display mode): desktop, handheld, TV.
        for (scale, min) in [(1.0f32, 36.0f32), (1.15, 42.0), (1.5, 58.0)] {
            for compact in [false, true] {
                let h = |d: &str| list_row_height(d, compact, scale, min);
                assert!(h("tight") <= h("normal") && h("normal") < h("roomy"), "scale {scale} compact {compact}");
                for d in ["tight", "normal", "roomy", "nope"] {
                    assert!(h(d) >= min, "{d} row {} is below the minimum {min}", h(d));
                }
            }
            // The default keeps the original heights, except where those were smaller than the
            // row's own minimum (TV, narrow list: 57 against 58), which overflowed by a pixel.
            assert_eq!(list_row_height("normal", false, scale, min), (scale * 40.0).max(min));
            assert_eq!(list_row_height("normal", true, scale, min), (scale * 38.0).max(min));
            assert_eq!(list_row_height("nope", false, scale, min), (scale * 40.0).max(min));
        }
        // Everywhere but that one case the default is exactly the original.
        assert_eq!(list_row_height("normal", false, 1.0, 36.0), 40.0);
        assert_eq!(list_row_height("normal", true, 1.0, 36.0), 38.0);
        assert_eq!(list_row_height("normal", false, 1.5, 58.0), 60.0);
        assert!(list_row_height("tight", false, 1.0, 36.0) < list_row_height("normal", false, 1.0, 36.0));
    }

    #[test]
    fn grid_never_overflows_at_any_width() {
        for scale in [1.0f32, 1.25, 1.5] {
            let side = (PAD * scale).round();
            for cw in [140.0f32, 180.0, 220.0] {
                let cell = cw * scale.min(1.25) + CELL_CHROME;
                for vw in (500..3000).step_by(7) {
                    let vw = vw as f32;
                    let cols = grid_cols(vw, side, cell, GRID_GAP);
                    let used = cols as f32 * cell + (cols as f32 - 1.0) * GRID_GAP + side * 2.0;
                    if cols > 1 {
                        assert!(used <= vw, "vw {vw} cw {cw} cols {cols} used {used}");
                    }
                }
            }
        }
    }
}
