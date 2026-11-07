//! Per-game settings dialog: launch settings, tags and collections, artwork and the metadata
//! editor as tabs. The state lives on `AppRoot::gm`, so it opens over any page (the game
//! page's options menu, the gear on library / home cards, the `G` key) without navigating.
//!
//! The dialog traps focus: while it is open only nodes keyed `gm-*` take part in spatial
//! navigation (`gml-*` inside the artwork lightbox). Esc / Back closes the lightbox, then the
//! dialog; a click on the backdrop does the same; the shoulder buttons switch tabs.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use gl_art::Mask;
use gl_core::GameId;
use gl_input::{controller::UiAction, focus::NodeId};
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::{
    app::{AppRoot, Nav, Route},
    backend::{ArtCandidate, ArtChoice, ArtImage, ArtKind, GameDetail, LaunchOptions},
    components::{BtnKind, button, chip, eyebrow, hairline, scrollbar, segmented, tag},
    focus::{NodeKind, add_scroller, tracker},
    style::{FONT_MONO, Theme, rgb_hsla, transparent},
};

/// Candidates shown per art kind before "Show more".
const PAGE: usize = 12;
/// Preview downloads running at once.
const MAX_INFLIGHT: usize = 6;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GmTab {
    Launch,
    Organise,
    Artwork,
    Details,
}

impl GmTab {
    pub const ALL: [GmTab; 4] = [GmTab::Launch, GmTab::Organise, GmTab::Artwork, GmTab::Details];

    pub fn label(self) -> &'static str {
        match self {
            GmTab::Launch => "Launch",
            GmTab::Organise => "Tags and collections",
            GmTab::Artwork => "Artwork",
            GmTab::Details => "Details",
        }
    }

    fn key(self) -> &'static str {
        match self {
            GmTab::Launch => "launch",
            GmTab::Organise => "organise",
            GmTab::Artwork => "artwork",
            GmTab::Details => "details",
        }
    }

    /// The next tab in `dir` (+1 / -1), wrapping.
    pub fn step(self, dir: i32) -> GmTab {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0) as i32;
        Self::ALL[(i + dir).rem_euclid(Self::ALL.len() as i32) as usize]
    }
}

/// A downloaded art option preview.
#[derive(Clone)]
pub enum Preview {
    Loading,
    Missing,
    Ready(Arc<ArtImage>),
}

/// One entry of the lightbox: the art in use now, or a fetched option.
struct LbItem {
    url: Option<String>,
    label: String,
    in_use: bool,
}

pub struct GameModal {
    pub id: GameId,
    pub tab: GmTab,
    pub detail: Option<GameDetail>,
    /// Open lightbox: art kind and index into [`AppRoot::lb_items`] (0 is the current art).
    pub lightbox: Option<(ArtKind, usize)>,
    pub cands: HashMap<ArtKind, Vec<ArtCandidate>>,
    pub loading: HashSet<ArtKind>,
    /// Fetched option currently applied per kind.
    pub current: HashMap<ArtKind, Option<String>>,
    pub previews: HashMap<(ArtKind, String), Preview>,
    shown: HashMap<ArtKind, usize>,
    /// Focus to restore when the dialog closes.
    back_focus: Option<NodeId>,
    pub scroll: gpui::ScrollHandle,
}

impl GameModal {
    fn shown(&self, kind: ArtKind) -> usize {
        self.shown.get(&kind).copied().unwrap_or(PAGE)
    }
}

fn kind_prefix(kind: ArtKind) -> &'static str {
    match kind {
        ArtKind::Cover => "cover",
        ArtKind::Hero => "hero",
    }
}

/// Largest `(w, h)` with the aspect of `(aw, ah)` that fits in `(mw, mh)`.
pub fn fit_box(aspect: f32, (mw, mh): (f32, f32)) -> (f32, f32) {
    let aspect = if aspect.is_finite() && aspect > 0.05 { aspect } else { 1.0 };
    let (mut w, mut h) = (mw, mw / aspect);
    if h > mh {
        h = mh;
        w = mh * aspect;
    }
    (w.floor().max(1.0), h.floor().max(1.0))
}

impl AppRoot {
    // ---- opening and closing -----------------------------------------------------------------

    pub fn open_game_modal(&mut self, id: &GameId, tab: GmTab, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.backend.game_detail(id) else {
            self.toast("That game is no longer in the library", cx);
            return;
        };
        self.menu = None;
        self.game.opts.menu = false;
        self.game.args.set(&detail.launch_options.args);
        self.game.tag.clear();
        self.game.collection.clear();
        let back_focus = self.fx.borrow().focused;
        let current = [ArtKind::Cover, ArtKind::Hero].into_iter().map(|k| (k, self.backend.art_choice_url(id, k))).collect();
        self.gm = Some(GameModal {
            id: id.clone(),
            tab,
            detail: Some(detail),
            lightbox: None,
            cands: HashMap::new(),
            loading: HashSet::new(),
            current,
            previews: HashMap::new(),
            shown: HashMap::new(),
            back_focus,
            scroll: gpui::ScrollHandle::new(),
        });
        self.open_editor(id);
        self.gm_set_tab(tab, cx);
        window.focus(&self.focus, cx);
        self.fx_focus_key(&format!("gm-tab-{}", tab.key()), cx);
        cx.notify();
    }

    /// `G`: settings for the game under the selection, if the page has one.
    pub fn open_selected_game_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let id = match &self.route {
            Route::Game(id) => id.clone(),
            Route::Home | Route::Library => match &self.selected {
                Some(r) => r.id.clone(),
                None => return false,
            },
            _ => return false,
        };
        self.open_game_modal(&id, GmTab::Launch, window, cx);
        true
    }

    fn gm_close(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = self.gm.take() {
            self.fx.borrow_mut().focused = m.back_focus;
            self.gm_refocus = true;
        }
        cx.notify();
    }

    /// Back / Esc: leave the lightbox first, then the dialog.
    pub fn gm_back(&mut self, cx: &mut Context<Self>) {
        match self.gm.as_mut() {
            Some(m) if m.lightbox.is_some() => {
                m.lightbox = None;
                cx.notify();
            }
            Some(_) => self.gm_close(cx),
            None => {}
        }
    }

    pub(crate) fn gm_focus_prefix(&self) -> Option<&'static str> {
        self.gm.as_ref().map(|m| if m.lightbox.is_some() { "gml-" } else { "gm-" })
    }

    pub(crate) fn gm_default_keys(&self) -> Option<Vec<String>> {
        let m = self.gm.as_ref()?;
        Some(if m.lightbox.is_some() { vec!["gml-use".into(), "gml-close".into()] } else { vec![format!("gm-tab-{}", m.tab.key()), "gm-close".into()] })
    }

    pub fn gm_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        let lightbox = self.gm.as_ref().is_some_and(|m| m.lightbox.is_some());
        match nav {
            Nav::Back => self.gm_back(cx),
            Nav::PagePrev | Nav::PageNext if !lightbox => {
                let Some(tab) = self.gm.as_ref().map(|m| m.tab) else { return };
                self.gm_set_tab(tab.step(if nav == Nav::PageNext { 1 } else { -1 }), cx);
                cx.notify();
            }
            Nav::Left | Nav::Right if lightbox => self.lb_step(if nav == Nav::Right { 1 } else { -1 }, cx),
            Nav::Menu | Nav::Alt | Nav::PagePrev | Nav::PageNext => {}
            _ => {
                self.fx_nav(nav, window, cx);
            }
        }
    }

    pub(crate) fn gm_set_tab(&mut self, tab: GmTab, cx: &mut Context<Self>) {
        let Some(m) = self.gm.as_mut() else { return };
        m.tab = tab;
        m.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        if tab == GmTab::Details {
            let id = m.id.clone();
            self.open_editor(&id);
        }
        if tab == GmTab::Artwork {
            self.gm_load_cands(ArtKind::Cover, cx);
            self.gm_load_cands(ArtKind::Hero, cx);
        }
        // Keep the ring on the tab the user just chose.
        if self.gm.as_ref().is_some_and(|m| m.lightbox.is_none()) {
            self.fx_focus_key(&format!("gm-tab-{}", tab.key()), cx);
        }
    }

    // ---- artwork data ------------------------------------------------------------------------

    fn gm_load_cands(&mut self, kind: ArtKind, cx: &mut Context<Self>) {
        let Some(m) = self.gm.as_mut() else { return };
        if m.cands.contains_key(&kind) || !m.loading.insert(kind) {
            return;
        }
        let (gid, gid2) = (m.id.clone(), m.id.clone());
        self.run_bg_nowin(
            cx,
            move |b| b.art_candidates(&gid, kind),
            move |this, list, cx| {
                if let Some(m) = this.gm.as_mut().filter(|m| m.id == gid2) {
                    m.loading.remove(&kind);
                    m.cands.insert(kind, list);
                }
                cx.notify();
            },
        );
    }

    /// An art override changed: re-read which fetched option is in use.
    pub(crate) fn gm_art_changed(&mut self, id: &GameId, kind: ArtKind) {
        let url = self.backend.art_choice_url(id, kind);
        if let Some(m) = self.gm.as_mut().filter(|m| &m.id == id) {
            m.current.insert(kind, url);
        }
    }

    /// Start downloading previews that are on screen (or in the lightbox), a few at a time.
    fn gm_pump_previews(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.gm.as_mut() else { return };
        if m.tab != GmTab::Artwork {
            return;
        }
        let inflight = m.previews.values().filter(|p| matches!(p, Preview::Loading)).count();
        if inflight >= MAX_INFLIGHT {
            return;
        }
        let mut want: Vec<(ArtKind, String)> = Vec::new();
        if let Some((kind, i)) = m.lightbox
            && let Some(c) = i.checked_sub(1).and_then(|i| m.cands.get(&kind).and_then(|l| l.get(i)))
        {
            want.push((kind, c.url.clone()));
        }
        for kind in [ArtKind::Cover, ArtKind::Hero] {
            if let Some(list) = m.cands.get(&kind) {
                want.extend(list.iter().take(m.shown(kind)).map(|c| (kind, c.url.clone())));
            }
        }
        want.retain(|k| !m.previews.contains_key(k));
        want.dedup();
        want.truncate(MAX_INFLIGHT - inflight);
        for k in &want {
            m.previews.insert(k.clone(), Preview::Loading);
        }
        for (kind, url) in want {
            let u = url.clone();
            self.run_bg_nowin(
                cx,
                move |b| b.art_preview(&u, kind),
                move |this, img, cx| {
                    if let Some(m) = this.gm.as_mut() {
                        m.previews.insert((kind, url), img.map_or(Preview::Missing, Preview::Ready));
                    }
                    cx.notify();
                },
            );
        }
    }

    fn lb_items(&self, kind: ArtKind) -> Vec<LbItem> {
        let Some(m) = self.gm.as_ref() else { return vec![] };
        let cur = m.current.get(&kind).cloned().flatten();
        let mut out = vec![LbItem { url: None, label: "Current art".into(), in_use: true }];
        if let Some(list) = m.cands.get(&kind) {
            out.extend(list.iter().map(|c| LbItem { url: Some(c.url.clone()), label: c.label.clone(), in_use: Some(&c.url) == cur.as_ref() }));
        }
        out
    }

    fn lb_step(&mut self, dir: i32, cx: &mut Context<Self>) {
        let Some((kind, i)) = self.gm.as_ref().and_then(|m| m.lightbox) else { return };
        let n = self.lb_items(kind).len() as i32;
        if let Some(m) = self.gm.as_mut() {
            m.lightbox = Some((kind, (i as i32 + dir).rem_euclid(n.max(1)) as usize));
        }
        cx.notify();
    }

    fn lb_use(&mut self, cx: &mut Context<Self>) {
        let Some((kind, i)) = self.gm.as_ref().and_then(|m| m.lightbox) else { return };
        let Some(item) = self.lb_items(kind).into_iter().nth(i) else { return };
        let (Some(url), Some(id)) = (item.url, self.gm.as_ref().map(|m| m.id.clone())) else { return };
        if let Some(m) = self.gm.as_mut() {
            m.lightbox = None;
        }
        self.apply_art(&id, kind, ArtChoice::Url(url), format!("Using {}", item.label), cx);
        cx.notify();
    }

    // ---- gear button -------------------------------------------------------------------------

    fn gear_base(&self, id: &GameId, group: &str, t: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = *t;
        let gid = id.clone();
        div()
            .id(SharedString::from(format!("gear-{group}")))
            .w(t.s(22.0))
            .h(t.s(22.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb_hsla(t.bg, 0.82))
            .border_1()
            .border_color(t.border_strong)
            .text_color(t.dim)
            .text_size(t.s(13.0))
            .cursor_pointer()
            .hover(move |s| s.text_color(t.accent_hi).border_color(t.accent))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                // The card's own click opens the game page; this one only opens the dialog.
                cx.stop_propagation();
                this.open_game_modal(&gid, GmTab::Launch, window, cx);
            }))
            .child("\u{2699}")
    }

    /// Small gear in the top-left corner of a card: shown while the card is selected or hovered
    /// (`group` is the card's hover group), opens the settings dialog over the current page.
    pub(crate) fn gear_button(&self, id: &GameId, group: &str, selected: bool, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let g: SharedString = SharedString::from(group.to_string());
        let el = self.gear_base(id, &format!("card-{group}"), &t, cx).absolute().top(t.s(6.0)).left(t.s(6.0));
        if selected { el } else { el.opacity(0.0).group_hover(g, |s| s.opacity(1.0)) }.into_any_element()
    }

    /// The same button at the end of a list row.
    pub(crate) fn gear_button_row(&self, id: &GameId, group: &str, selected: bool, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let g: SharedString = SharedString::from(group.to_string());
        let el = self.gear_base(id, &format!("row-{group}"), &t, cx);
        if selected { el } else { el.opacity(0.0).group_hover(g, |s| s.opacity(1.0)) }.into_any_element()
    }

    // ---- rendering ---------------------------------------------------------------------------

    pub fn render_game_modal(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.gm.as_ref()?;
        let t = *t;
        self.gm_pump_previews(cx);
        let m = self.gm.as_ref()?;
        let (id, tab, scroll) = (m.id.clone(), m.tab, m.scroll.clone());
        let lightbox = m.lightbox;
        let detail = m.detail.clone();
        // Only the dialog's own scroll area follows focus while it is open.
        {
            let mut f = self.fx.borrow_mut();
            f.scrollers.clear();
        }
        add_scroller(&scroll);

        let title = detail.as_ref().map(|d| d.game.title.clone()).unwrap_or_default();
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let max_h = (vh * 0.86).min(780.0 * t.scale.max(1.0));

        let body: AnyElement = match &detail {
            Some(d) => match tab {
                GmTab::Launch => self.launch_pane(d, &t, window, cx),
                GmTab::Organise => self.organise_pane(d, &t, window, cx),
                GmTab::Artwork => self.artwork_pane(d, &t, window, cx),
                GmTab::Details => self.details_pane(&id, d, &t, window, cx),
            },
            None => div().p(t.s(24.0)).text_color(t.faint).child("This game is no longer in the library.").into_any_element(),
        };

        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(t.s(12.0))
            .px(t.s(20.0))
            .pt(t.s(16.0))
            .pb(t.s(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(t.s(2.0))
                    .child(eyebrow("Game settings", &t))
                    .child(div().overflow_hidden().whitespace_nowrap().text_size(t.s(18.0)).font_weight(FontWeight::BOLD).child(SharedString::from(title))),
            )
            .child(button("gm-close", "Close", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.gm_close(cx))));

        let tabs = div().flex_none().flex().gap(t.s(4.0)).px(t.s(14.0)).border_b_1().border_color(t.border).children(GmTab::ALL.into_iter().map(|tb| {
            let sel = tb == tab;
            button(SharedString::from(format!("gm-tab-{}", tb.key())), tb.label(), BtnKind::Subtle, &t)
                .h(t.target(30.0))
                .text_color(if sel { t.text } else { t.dim })
                .border_b_1()
                .border_color(if sel { t.accent } else { transparent() })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.gm_set_tab(tb, cx);
                    cx.notify();
                }))
        }));

        let hints = if lightbox.is_some() {
            self.hint_bar(&[(UiAction::Left, "Previous / next"), (UiAction::Confirm, "Select"), (UiAction::Back, "Back")], &t, cx)
        } else {
            self.hint_bar(&[(UiAction::Up, "Move"), (UiAction::Confirm, "Select"), (UiAction::PageLeft, "Tabs"), (UiAction::Back, "Close")], &t, cx)
        };
        let footer = div().flex_none().h(t.target(30.0)).px(t.s(20.0)).flex().items_center().border_t_1().border_color(t.border).child(hints);

        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("gm-body")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .p(t.s(20.0))
                    .flex()
                    .flex_col()
                    .gap(t.s(14.0))
                    .child(body),
            )
            .child(scrollbar("sb-gm", &scroll, &t));

        let panel = div()
            .id("gm-panel")
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .relative()
            .w(t.s(900.0))
            .max_w_full()
            .h(px(max_h))
            .flex()
            .flex_col()
            .bg(t.surface_hsla())
            .border_1()
            .border_color(t.border_strong)
            .shadow(t.glow(0.8))
            .child(header)
            .child(tabs)
            .child(body)
            .child(footer);

        let mut root = div()
            .id("gm-scrim")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .bg(t.scrim)
            .flex()
            .items_center()
            .justify_center()
            .p(t.s(24.0))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.gm_close(cx)))
            .child(panel);
        if let Some((kind, i)) = lightbox {
            root = root.child(self.render_lightbox(kind, i, (vw, vh), &t, window, cx));
        }
        Some(root.into_any_element())
    }

    fn label(&self, s: &str, t: &Theme) -> gpui::Div {
        div().text_color(t.faint).text_size(t.s(11.5)).child(SharedString::from(s.to_string()))
    }

    fn launch_pane(&mut self, d: &GameDetail, t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let compat = ["Default", "Proton", "Wine", "None"];
        let onplay = ["Global", "Stay", "Minimize", "Close"];
        let ci = compat.iter().position(|c| *c == d.launch_options.compat_layer).unwrap_or(0);
        let oi = onplay.iter().position(|c| *c == d.launch_options.on_play).unwrap_or(0);
        let (gid, gid2) = (d.game.id.clone(), d.game.id.clone());
        let (h1, h2) = (cx.entity(), cx.entity());
        let (o1, o2) = (d.launch_options.clone(), d.launch_options.clone());
        div()
            .flex()
            .flex_col()
            .gap(t.s(10.0))
            .child(self.label("Launch arguments (Enter to save)", &t))
            .child(self.field_el("gm-args", super::game::GField::Args, "Launch arguments", window, cx, &t))
            .child(self.label("Compatibility layer", &t))
            .child(segmented("gm-compat", &compat, ci, &t, move |i, _, cx| {
                let (gid, o) = (gid.clone(), o1.clone());
                h1.update(cx, |this, cx| {
                    let _ = this.backend.set_launch_options(&gid, LaunchOptions { compat_layer: compat[i].to_string(), ..o });
                    this.reload_game(&gid);
                    cx.notify();
                })
            }))
            .child(self.label("When this game starts", &t))
            .child(segmented("gm-onplay", &onplay, oi, &t, move |i, _, cx| {
                let (gid, o) = (gid2.clone(), o2.clone());
                h2.update(cx, |this, cx| {
                    let _ = this.backend.set_launch_options(&gid, LaunchOptions { on_play: onplay[i].to_string(), ..o });
                    this.reload_game(&gid);
                    cx.notify();
                })
            }))
            .into_any_element()
    }

    fn organise_pane(&mut self, d: &GameDetail, t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let id = d.game.id.clone();
        let tag_chips: Vec<AnyElement> = d
            .game
            .tags
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let (gid, n) = (id.clone(), name.clone());
                chip(SharedString::from(format!("gm-tag-{i}")), SharedString::from(format!("{name}  x")), true, &t)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let tags = this.detail_of(&gid).map(|d| d.game.tags.iter().filter(|x| **x != n).cloned().collect()).unwrap_or_default();
                        this.set_tags(&gid, tags, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        let collections = self.backend.collections();
        let col_chips: Vec<AnyElement> = collections
            .iter()
            .map(|c| {
                let member = d.collections.contains(&c.id);
                let (gid, cid) = (id.clone(), c.id);
                chip(SharedString::from(format!("gm-col-{}", c.id)), SharedString::from(c.name.clone()), member, &t)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let _ = this.backend.set_in_collection(&gid, cid, !member);
                        this.reload_game(&gid);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let none = |s: &str| div().text_size(t.s(11.5)).text_color(t.faint).child(SharedString::from(s.to_string()));
        div()
            .flex()
            .flex_col()
            .gap(t.s(10.0))
            .child(eyebrow("Tags", &t))
            .child(if tag_chips.is_empty() { none("No tags yet.").into_any_element() } else { div().flex().flex_wrap().gap(t.s(6.0)).children(tag_chips).into_any_element() })
            .child(self.field_el("gm-tag-in", super::game::GField::Tag, "Add a tag (Enter)", window, cx, &t))
            .child(hairline(&t))
            .child(eyebrow("Collections", &t))
            .child(if col_chips.is_empty() { none("No collections yet. Name one below to create it.").into_any_element() } else { div().flex().flex_wrap().gap(t.s(6.0)).children(col_chips).into_any_element() })
            .child(self.field_el("gm-col-in", super::game::GField::Collection, "New collection (Enter)", window, cx, &t))
            .into_any_element()
    }

    fn details_pane(&mut self, id: &GameId, d: &GameDetail, t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        use super::game::GField;
        let t = *t;
        let (a, b) = (id.clone(), id.clone());
        div()
            .flex()
            .flex_col()
            .gap(t.s(8.0))
            .child(div().text_color(t.faint).text_size(t.s(11.5)).child("Your edits are kept when the library re-syncs. Leave a field empty to use the fetched value."))
            .child(self.label("Title", &t))
            .child(self.field_el("gm-ed-title", GField::Title, "Title", window, cx, &t))
            .child(self.label("Description", &t))
            .child(self.field_el("gm-ed-summary", GField::Summary, "Description", window, cx, &t))
            .child(self.label("Developers (comma separated)", &t))
            .child(self.field_el("gm-ed-devs", GField::Devs, "Developers", window, cx, &t))
            .child(self.label("Publishers (comma separated)", &t))
            .child(self.field_el("gm-ed-pubs", GField::Pubs, "Publishers", window, cx, &t))
            .child(self.label("Genres (comma separated)", &t))
            .child(self.field_el("gm-ed-genres", GField::Genres, "Genres", window, cx, &t))
            .child(self.label("Release year", &t))
            .child(self.field_el("gm-ed-year", GField::Year, "Year", window, cx, &t))
            .child(
                div()
                    .flex()
                    .gap(t.s(8.0))
                    .mt(t.s(6.0))
                    .child(button("gm-ed-save", "Save", BtnKind::Primary, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.save_editor(&a, cx))))
                    .child(button("gm-ed-revert", "Discard changes", BtnKind::Ghost, &t).on_click(cx.listener({
                        let id = id.clone();
                        move |this, _: &ClickEvent, _, cx| {
                            this.open_editor(&id);
                            cx.notify();
                        }
                    })))
                    .children((!d.edit.is_empty()).then(|| {
                        button("gm-ed-reset", "Reset to fetched", BtnKind::Subtle, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.clear_edits(&b, cx)))
                    })),
            )
            .into_any_element()
    }

    // ---- artwork -----------------------------------------------------------------------------

    fn artwork_pane(&mut self, d: &GameDetail, t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        div()
            .flex()
            .flex_col()
            .gap(t.s(22.0))
            .child(self.art_section(ArtKind::Cover, d, &t, window, cx))
            .child(self.art_section(ArtKind::Hero, d, &t, window, cx))
            .into_any_element()
    }

    /// Image (or placeholder) for a tile: `(w, h)` logical px.
    fn tile_image(&self, kind: ArtKind, item: &LbItem, d: &GameDetail, variant: u32, size: (f32, f32), t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let note = |s: &str| {
            div()
                .w(px(size.0))
                .h(px(size.1))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(t.border)
                .bg(rgb_hsla(t.surface, 0.6))
                .font_family(FONT_MONO)
                .text_size(t.s(10.5))
                .text_color(t.faint)
                .child(SharedString::from(s.to_string()))
                .into_any_element()
        };
        match &item.url {
            None => {
                let art = self.art_for(&d.game.id, kind);
                let (hue, sat) = art.as_ref().map(|a| (a.hue.0, a.hue.1)).unwrap_or((d.hue, d.sat));
                let key = format!("cur:{}:{}", d.game.id, kind_prefix(kind));
                self.art_box_with(&key, variant, hue, sat, size, Mask::None, &t, window, cx, art.as_ref())
            }
            Some(url) => match self.gm.as_ref().and_then(|m| m.previews.get(&(kind, url.clone()))) {
                Some(Preview::Ready(img)) => self.art_box_with(&format!("prev:{url}"), variant, img.hue.0, img.hue.1, size, Mask::None, &t, window, cx, Some(img)),
                Some(Preview::Missing) => note("Unavailable"),
                _ => note("Loading"),
            },
        }
    }

    fn art_section(&mut self, kind: ArtKind, d: &GameDetail, t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let pfx = kind_prefix(kind);
        let (label, custom) = match kind {
            ArtKind::Cover => ("Card art (cover)", d.cover_custom),
            ArtKind::Hero => ("Header art (hero)", d.hero_custom),
        };
        let id = d.game.id.clone();
        let (idf, idr) = (id.clone(), id.clone());
        let sc = t.scale.min(1.2);
        let size = match kind {
            ArtKind::Cover => (112.0 * sc, (112.0 * 1.5 * sc).round()),
            ArtKind::Hero => (208.0 * sc, (208.0 * 9.0 / 16.0 * sc).round()),
        };
        let items = self.lb_items(kind);
        let (loading, loaded, shown) = self.gm.as_ref().map(|m| (m.loading.contains(&kind), m.cands.contains_key(&kind), m.shown(kind))).unwrap_or_default();

        let mut head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(t.s(8.0))
            .child(div().text_color(t.dim).text_size(t.s(12.5)).child(label))
            .child(tag(if custom { "Custom" } else { "Default" }, &t))
            .child(div().flex_1())
            .child(
                button(SharedString::from(format!("gm-{pfx}-file")), "Choose file", BtnKind::Ghost, &t)
                    .h(t.target(26.0))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_art_file(&idf, kind, cx))),
            );
        if custom {
            head = head.child(
                button(SharedString::from(format!("gm-{pfx}-reset")), "Reset", BtnKind::Subtle, &t)
                    .h(t.target(26.0))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.apply_art(&idr, kind, ArtChoice::Reset, "Art reset".into(), cx))),
            );
        }

        let mut grid = div().flex().flex_wrap().gap(t.s(12.0));
        let visible = (shown + 1).min(items.len());
        for (i, item) in items.iter().enumerate().take(visible) {
            let img = self.tile_image(kind, item, d, 0, size, &t, window, cx);
            let key = format!("gm-art-{pfx}-{i}");
            let caption = if i == 0 { "Current".to_string() } else { item.label.clone() };
            let in_use = item.in_use && i > 0;
            grid = grid.child(
                div()
                    .id(SharedString::from(key.clone()))
                    .relative()
                    .w(px(size.0 + 8.0))
                    .p(px(3.0))
                    .flex()
                    .flex_col()
                    .gap(t.s(4.0))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if in_use { t.accent } else { transparent() })
                    .hover(move |s| s.border_color(t.border_strong))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(m) = this.gm.as_mut() {
                            m.lightbox = Some((kind, i));
                        }
                        this.fx_focus_key("gml-use", cx);
                    }))
                    .child(tracker(&key, NodeKind::Click, None, None))
                    .child(img)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(t.s(4.0))
                            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(if in_use || i == 0 { t.text } else { t.faint }).child(SharedString::from(caption)))
                            .children(in_use.then(|| div().font_family(FONT_MONO).text_size(t.s(10.0)).text_color(t.accent_hi).child("IN USE"))),
                    ),
            );
        }

        let mut col = div().flex().flex_col().gap(t.s(10.0)).child(head).child(grid);
        if loading {
            col = col.child(div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.faint).child("Looking for more options..."));
        } else if loaded && items.len() <= 1 {
            col = col.child(div().text_size(t.s(11.5)).text_color(t.faint).child("No other options were found for this game. Choose a file instead."));
        }
        if items.len() > visible {
            let more = items.len() - visible;
            col = col.child(div().flex().child(
                button(SharedString::from(format!("gm-{pfx}-more")), format!("Show {more} more"), BtnKind::Ghost, &t).h(t.target(26.0)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(m) = this.gm.as_mut() {
                        let n = m.shown(kind) + PAGE;
                        m.shown.insert(kind, n);
                    }
                    cx.notify();
                })),
            ));
        }
        col.into_any_element()
    }

    fn render_lightbox(&mut self, kind: ArtKind, index: usize, (vw, vh): (f32, f32), t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let items = self.lb_items(kind);
        let n = items.len();
        let index = index.min(n.saturating_sub(1));
        let Some(item) = items.get(index) else { return div().into_any_element() };
        let Some(d) = self.gm.as_ref().and_then(|m| m.detail.clone()) else { return div().into_any_element() };
        let pfx = kind_prefix(kind);

        // The picture keeps the source's aspect ratio so nothing is cropped.
        let aspect = match &item.url {
            None => self.art_for(&d.game.id, kind).map(|a| a.w as f32 / a.h.max(1) as f32),
            Some(u) => match self.gm.as_ref().and_then(|m| m.previews.get(&(kind, u.clone()))) {
                Some(Preview::Ready(img)) => Some(img.w as f32 / img.h.max(1) as f32),
                _ => None,
            },
        }
        .unwrap_or(if kind == ArtKind::Cover { 2.0 / 3.0 } else { 16.0 / 9.0 });
        let size = fit_box(aspect, (vw * 0.78, vh * 0.66));
        let img = self.tile_image(kind, item, &d, 1, size, &t, window, cx);

        let can_use = item.url.is_some() && !item.in_use;
        let use_label = if item.url.is_none() { "In use now" } else if item.in_use { "In use now" } else { "Use this" };
        let caption = div()
            .flex()
            .items_center()
            .gap(t.s(10.0))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(item.label.clone())))
            .child(div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.faint).child(SharedString::from(format!("{} / {}", index + 1, n))))
            .children((item.in_use && item.url.is_some()).then(|| tag("In use", &t)));

        let controls = div()
            .flex()
            .items_center()
            .gap(t.s(8.0))
            .child(button("gml-prev", "Previous", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.lb_step(-1, cx))))
            .child(button("gml-next", "Next", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.lb_step(1, cx))))
            .child(button("gml-use", use_label, BtnKind::Primary, &t).disabled(!can_use).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.lb_use(cx))))
            .child(button("gml-close", "Back", BtnKind::Subtle, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.gm_back(cx))));

        div()
            .id(SharedString::from(format!("gml-scrim-{pfx}")))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .bg(rgb_hsla(t.bg, 0.92))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.gm_back(cx)))
            .child(
                div()
                    .id("gml-panel")
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(t.s(12.0))
                    .p(t.s(16.0))
                    .bg(t.surface_hsla())
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow(t.glow(0.8))
                    .child(img)
                    .child(caption)
                    .child(controls),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_wrap_in_both_directions() {
        assert_eq!(GmTab::Launch.step(-1), GmTab::Details);
        assert_eq!(GmTab::Details.step(1), GmTab::Launch);
        assert_eq!(GmTab::Organise.step(1), GmTab::Artwork);
    }

    #[test]
    fn fit_box_keeps_aspect_inside_the_limit() {
        let (w, h) = fit_box(16.0 / 9.0, (800.0, 300.0));
        assert!(w <= 800.0 && h <= 300.0);
        assert!((w / h - 16.0 / 9.0).abs() < 0.05);
        let (w, h) = fit_box(2.0 / 3.0, (800.0, 300.0));
        assert_eq!(h, 300.0);
        assert!((w - 200.0).abs() < 1.0);
        // Nonsense aspect ratios fall back to square rather than dividing by zero.
        assert_eq!(fit_box(0.0, (100.0, 100.0)), (100.0, 100.0));
    }
}
