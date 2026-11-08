//! Spatial focus for the whole UI.
//!
//! Every interactive element registers a node while it paints (see [`tracker`]); the
//! framework-agnostic `gl_input::focus::FocusGraph` then picks the neighbour in a direction.
//! Controls built from `components` register themselves; pages add nodes for cells, rows and
//! sliders. Library cells are virtualized, so for them focus is the selected index (`Lib(i)`)
//! and index maths moves it; the graph handles everything around the grid.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use gl_input::focus::{Direction, FocusGraph, FocusNode, GroupId, NodeId, Rect};
use gpui::{
    App, Bounds, BorderStyle, FocusHandle, Hsla, IntoElement, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput,
    PaintQuad, Point, ScrollHandle, Styled, Window, canvas, point, px, size, transparent_black,
};

use crate::{
    app::{AppRoot, Nav, Route},
    schema::Section,
};

pub const GROUP_CHROME: GroupId = GroupId(0);
pub const GROUP_CONTENT: GroupId = GroupId(1);

/// What a focus node is, which decides what Accept and the arrows do on it.
#[derive(Clone, Debug, PartialEq)]
pub enum NodeKind {
    /// Activated by a synthesized click.
    Click,
    /// Left/Right change the value of a schema range setting.
    Slider { key: &'static str, min: f64, max: f64, step: f64 },
    /// Accept moves keyboard focus into the text field.
    Input,
    /// Library cell or row (index into `lib.rows`).
    Lib(usize),
    /// Home recent card (index into `recent`).
    Home(usize),
    /// Settings section row.
    Section(Section),
}

#[derive(Clone)]
pub struct Painted {
    pub id: NodeId,
    pub key: String,
    pub rect: Rect,
    pub kind: NodeKind,
    pub group: GroupId,
    pub rev: u64,
    /// Setting key to show in the live preview while this node is focused.
    pub pref: Option<&'static str>,
    pub handle: Option<FocusHandle>,
}

pub fn node_id(key: &str) -> NodeId {
    NodeId(gl_core::stable_hash(key))
}

pub fn lib_key(i: usize) -> String {
    format!("lib:{i}")
}

pub fn home_key(i: usize) -> String {
    format!("home:recent:{i}")
}

pub fn section_key(s: Section) -> String {
    format!("set:sec:{s:?}")
}

pub fn group_for(key: &str) -> GroupId {
    if key.starts_with("top") || key.starts_with("tab-") { GROUP_CHROME } else { GROUP_CONTENT }
}

/// Frame-to-frame focus bookkeeping shared between elements (paint) and `AppRoot`.
#[derive(Default)]
pub struct FocusFrame {
    rev: u64,
    latest: u64,
    nodes: HashMap<NodeId, Painted>,
    pub focused: Option<NodeId>,
    /// Focus ring shown (always in handheld/TV; after keyboard or pad input on desktop).
    pub visible: bool,
    pub ring: Option<Hsla>,
    /// Ring thickness in logical px (thicker on TV and handheld).
    pub ring_w: f32,
    pub scrollers: Vec<ScrollHandle>,
    /// Bounds of measured, non-focusable elements (see [`bounds_probe`]).
    pub probes: HashMap<String, Rect>,
}

pub type SharedFrame = Rc<RefCell<FocusFrame>>;

thread_local! {
    static FRAME: RefCell<Option<SharedFrame>> = const { RefCell::new(None) };
}

pub fn install(frame: SharedFrame) {
    FRAME.with(|f| *f.borrow_mut() = Some(frame));
}

fn with_frame<R>(f: impl FnOnce(&SharedFrame) -> R) -> Option<R> {
    FRAME.with(|fr| fr.borrow().as_ref().map(f))
}

impl FocusFrame {
    /// Start a new render pass.
    pub fn begin(&mut self, ring: Hsla) {
        self.rev += 1;
        self.ring = Some(ring);
        self.scrollers.clear();
        let g = self.rev;
        self.nodes.retain(|_, n| n.rev + 3 >= g);
    }

    pub fn record(&mut self, p: Painted) {
        self.latest = self.latest.max(p.rev);
        self.nodes.insert(p.id, p);
    }

    /// Nodes painted in the most recent frame.
    pub fn snapshot(&self) -> Vec<Painted> {
        self.nodes.values().filter(|n| n.rev == self.latest).cloned().collect()
    }

    pub fn get(&self, id: NodeId) -> Option<&Painted> {
        self.nodes.get(&id).filter(|n| n.rev == self.latest)
    }

    pub fn generation(&self) -> u64 {
        self.rev
    }

    /// Last painted bounds for a probe key or a focus node key.
    pub fn bounds_of(&self, key: &str) -> Option<Rect> {
        self.probes.get(key).copied().or_else(|| self.get(node_id(key)).map(|p| p.rect))
    }
}

/// Register the element's bounds as a focus node and paint the ring when it is focused.
/// Returns an absolutely positioned, input-transparent canvas to add as a child.
pub fn tracker(key: &str, kind: NodeKind, pref: Option<&'static str>, handle: Option<FocusHandle>) -> impl IntoElement + use<> {
    let frame = with_frame(Rc::clone);
    let id = node_id(key);
    let key_s = key.to_string();
    let group = group_for(key);
    let rev = frame.as_ref().map_or(0, |f| f.borrow().rev);
    canvas(
        |b, _, _| b,
        move |bounds: Bounds<Pixels>, _, window, _| {
            let Some(fr) = &frame else { return };
            let rect = rect_of(bounds);
            let mut f = fr.borrow_mut();
            f.record(Painted { id, key: key_s.clone(), rect, kind: kind.clone(), group, rev, pref, handle: handle.clone() });
            if f.visible && f.focused == Some(id)
                && let Some(c) = f.ring {
                    window.paint_quad(PaintQuad {
                        bounds,
                        corner_radii: Default::default(),
                        background: transparent_black().into(),
                        border_widths: px(f.ring_w.max(2.0)).into(),
                        border_color: c,
                        border_style: BorderStyle::Solid,
                    });
                }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn rect_of(b: Bounds<Pixels>) -> Rect {
    Rect::new(f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height))
}

/// Records the element's bounds under `key` without making it focusable (see
/// [`FocusFrame::bounds_of`]). Add as a child of the element to measure.
pub fn bounds_probe(key: &str) -> impl IntoElement + use<> {
    let frame = with_frame(Rc::clone);
    let key = key.to_string();
    canvas(
        |b, _, _| b,
        move |bounds: Bounds<Pixels>, _, _, _| {
            if let Some(fr) = &frame {
                fr.borrow_mut().probes.insert(key.clone(), rect_of(bounds));
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Where a launch burst should start: the centre of `r` as 0..1 of the art layer that spans the
/// window width, starts `top` px down and is `hero_h` tall. Clamped to stay on the layer.
pub fn burst_uv(r: Rect, top: f32, vw: f32, hero_h: f32) -> (f32, f32) {
    let ux = if vw > 0.0 { (r.x + r.w / 2.0) / vw } else { 0.5 };
    let uy = if hero_h > 0.0 { (r.y + r.h / 2.0 - top) / hero_h } else { 0.5 };
    (ux.clamp(0.02, 0.98), uy.clamp(0.02, 0.98))
}

/// Shorthand for the common click node.
pub fn click_node(key: &str) -> impl IntoElement + use<> {
    tracker(key, NodeKind::Click, None, None)
}

/// Let `scroll_into_view` adjust this handle for nodes inside it (call every render).
pub fn add_scroller(h: &ScrollHandle) {
    with_frame(|f| f.borrow_mut().scrollers.push(h.clone()));
}

// ---------------------------------------------------------------------------------------------
// Pure helpers (unit tested)
// ---------------------------------------------------------------------------------------------

pub fn build_graph(nodes: &[Painted]) -> FocusGraph {
    let mut g = FocusGraph::new();
    for n in nodes {
        g.insert(FocusNode::new(n.id, n.rect).group(n.group));
    }
    g
}

/// Neighbour of `current` in `dir` among `nodes`; with no current node, the default start.
pub fn step(nodes: &[Painted], current: Option<NodeId>, dir: Direction) -> Option<NodeId> {
    let mut g = build_graph(nodes);
    match current.filter(|c| g.get(*c).is_some()) {
        Some(c) => g.navigate(c, dir),
        None => g.focus_first_in(GROUP_CONTENT).or_else(|| g.focus_first()),
    }
}

/// First of `prefs` that exists, else the top-left content node, else the top-left node.
pub fn pick_default(nodes: &[Painted], prefs: &[NodeId]) -> Option<NodeId> {
    let mut g = build_graph(nodes);
    for p in prefs {
        if g.get(*p).is_some() {
            return Some(*p);
        }
    }
    g.focus_first_in(GROUP_CONTENT).or_else(|| g.focus_first())
}

/// Scroll offset change (in px, to add to the current offset) that brings `node` into
/// `view` along one axis with `margin` to spare. Offsets are <= 0, `max` is the scroll range.
pub fn scroll_delta(node: (f32, f32), view: (f32, f32), margin: f32, offset: f32, max: f32) -> f32 {
    let (n0, n1) = node;
    let (v0, v1) = view;
    let want = if n0 < v0 + margin {
        v0 + margin - n0
    } else if n1 > v1 - margin {
        -(n1 - (v1 - margin))
    } else {
        0.0
    };
    let new = (offset + want).clamp(-max.max(0.0), 0.0);
    new - offset
}

/// Setting key for a settings control node id (`set-<key>` or `set-<key>-<n>`).
pub fn pref_for_key(node_key: &str) -> Option<&'static str> {
    let rest = node_key.strip_prefix("set-")?;
    crate::schema::DEFS.iter().find(|d| rest == d.key || rest.strip_prefix(d.key).is_some_and(|r| r.starts_with('-'))).map(|d| d.key)
}

pub fn page_id(r: &Route) -> u8 {
    match r {
        Route::Profiles => 0,
        Route::Home => 1,
        Route::Library => 2,
        Route::Game(_) => 3,
        Route::Profile => 4,
        Route::Settings => 5,
    }
}

pub fn dir_of(nav: Nav) -> Option<Direction> {
    match nav {
        Nav::Up => Some(Direction::Up),
        Nav::Down => Some(Direction::Down),
        Nav::Left => Some(Direction::Left),
        Nav::Right => Some(Direction::Right),
        _ => None,
    }
}

/// Index after moving in a library grid/list of `n` items with `cols` columns, or `None`
/// when the move leaves the grid (the caller then lets the focus graph take over).
pub fn grid_step(sel: usize, n: usize, cols: usize, dir: Direction) -> Option<usize> {
    if n == 0 {
        return None;
    }
    let cols = cols.max(1);
    let sel = sel.min(n - 1);
    match dir {
        Direction::Left => (cols > 1 && sel > 0).then(|| sel - 1),
        Direction::Right => (cols > 1 && sel + 1 < n).then_some(sel + 1),
        Direction::Up => (sel >= cols).then(|| sel - cols),
        Direction::Down => {
            if sel + cols < n {
                Some(sel + cols)
            } else if sel / cols < (n - 1) / cols {
                Some(n - 1)
            } else {
                None
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// AppRoot integration
// ---------------------------------------------------------------------------------------------

impl AppRoot {
    fn fx_nodes(&self) -> Vec<Painted> {
        let mut nodes = self.fx.borrow().snapshot();
        // The confirmation dialog sits above everything, including the other modals.
        if self.confirm.is_some() {
            nodes.retain(|n| n.key.starts_with("cf-"));
            return nodes;
        }
        if self.org.coll_edit.is_some() {
            nodes.retain(|n| n.key.starts_with("ce-"));
        }
        // The smart collection editor is modal: only its own controls (keys `re-*`) take focus.
        if self.org.editor.is_some() {
            nodes.retain(|n| n.key.starts_with("re-"));
        }
        // The game settings dialog traps focus too: only `gm-` (or `gml-` in the lightbox) nodes count.
        if let Some(p) = self.gm_focus_prefix() {
            nodes.retain(|n| n.key.starts_with(p));
        }
        nodes
    }

    /// Current focused node id, resynchronised with selection state that mouse clicks change.
    fn fx_current(&self) -> Option<NodeId> {
        let f = self.fx.borrow();
        let cur = f.focused?;
        match f.get(cur).map(|n| n.kind.clone()) {
            Some(NodeKind::Lib(_)) => Some(node_id(&lib_key(self.lib.sel))),
            Some(NodeKind::Home(_)) => Some(node_id(&home_key(self.home_sel))),
            _ => Some(cur),
        }
    }

    pub fn fx_default_keys(&self) -> Vec<String> {
        if self.confirm.is_some() {
            return vec!["cf-cancel".into()];
        }
        if self.org.coll_edit.is_some() {
            return vec!["ce-name".into(), "ce-save".into()];
        }
        if self.org.editor.is_some() {
            return vec!["re-add-root".into(), "re-name".into()];
        }
        if let Some(k) = self.gm_default_keys() {
            return k;
        }
        match &self.route {
            Route::Home => vec!["home-play".into(), "home-stop".into(), "home-install".into(), home_key(self.home_sel)],
            Route::Library => vec![lib_key(self.lib.sel), "lib-search".into()],
            Route::Game(_) => vec!["g-play".into(), "g-stop".into(), "g-install".into(), "g-back".into()],
            Route::Settings => vec![section_key(self.settings.section)],
            Route::Profiles => self.ob_default_keys(),
            Route::Profile => vec![],
        }
    }

    /// Focus a node by key and run its side effects (selection, preview hover, scroll).
    pub fn fx_focus(&mut self, id: NodeId, cx: &mut gpui::Context<Self>) {
        let node = self.fx.borrow().get(id).cloned();
        {
            let mut f = self.fx.borrow_mut();
            f.focused = Some(id);
        }
        if self.gm.is_none() {
            self.fx_restore.insert(page_id(&self.route), id);
        }
        let Some(n) = node else {
            cx.notify();
            return;
        };
        match n.kind {
            NodeKind::Lib(i) => self.lib_select(i, cx),
            NodeKind::Home(i) => {
                self.home_sel = i;
                if let Some(r) = self.recent.get(i).cloned() {
                    self.select_game(&r);
                }
            }
            NodeKind::Section(s) => {
                if self.settings.section != s {
                    self.settings.section = s;
                    self.settings.search.clear();
                    self.settings.scroll.set_offset(point(px(0.0), px(0.0)));
                }
                self.settings.hover_key = None;
            }
            _ => {}
        }
        // Onboarding color swatches preview as they gain focus.
        if let Some(i) = n.key.strip_prefix("ob-hue-").and_then(|s| s.parse::<usize>().ok())
            && let (Some(h), Some(ob)) = (crate::onboarding::HUES.get(i), self.onboard.as_mut())
        {
            ob.wiz.set_hue(*h);
        }
        if let Some(k) = n.pref.or_else(|| pref_for_key(&n.key)) {
            self.settings.hover_key = Some(k);
        }
        self.scroll_into_view(n.rect);
        cx.notify();
    }

    /// Focus by key even if the node has not painted yet (virtualized cells).
    pub fn fx_focus_key(&mut self, key: &str, cx: &mut gpui::Context<Self>) {
        let id = node_id(key);
        self.fx.borrow_mut().focused = Some(id);
        if self.gm.is_none() {
            self.fx_restore.insert(page_id(&self.route), id);
        }
        cx.notify();
    }

    /// Give the page its initial focus (restoring the last focus for that page).
    pub fn fx_ensure(&mut self, cx: &mut gpui::Context<Self>) {
        let nodes = self.fx_nodes();
        if nodes.is_empty() {
            return;
        }
        let cur = self.fx.borrow().focused;
        let has = cur.is_some_and(|c| nodes.iter().any(|n| n.id == c));
        let is_virtual_lib = cur.is_some() && matches!(self.route, Route::Library) && cur == Some(node_id(&lib_key(self.lib.sel)));
        if has || is_virtual_lib {
            return;
        }
        let mut prefs: Vec<NodeId> = Vec::new();
        if let Some(r) = self.fx_restore.get(&page_id(&self.route)) {
            prefs.push(*r);
        }
        prefs.extend(self.fx_default_keys().iter().map(|k| node_id(k)));
        if let Some(id) = pick_default(&nodes, &prefs) {
            self.fx_focus(id, cx);
        }
    }

    pub fn scroll_into_view(&self, r: Rect) {
        let margin = 28.0;
        for h in self.fx.borrow().scrollers.iter() {
            let b = h.bounds();
            let (bx0, by0, bx1, by1) = (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.origin.x + b.size.width), f32::from(b.origin.y + b.size.height));
            if bx1 <= bx0 || by1 <= by0 {
                continue;
            }
            let off = h.offset();
            let max = h.max_offset();
            let overlap_x = r.x < bx1 && r.x + r.w > bx0;
            let overlap_y = r.y < by1 && r.y + r.h > by0;
            let (mut ox, mut oy) = (f32::from(off.x), f32::from(off.y));
            if overlap_x && f32::from(max.y) > 0.0 {
                oy += scroll_delta((r.y, r.y + r.h), (by0, by1), margin, oy, f32::from(max.y));
            }
            if overlap_y && f32::from(max.x) > 0.0 {
                ox += scroll_delta((r.x, r.x + r.w), (bx0, bx1), margin, ox, f32::from(max.x));
            }
            if (ox, oy) != (f32::from(off.x), f32::from(off.y)) {
                h.set_offset(point(px(ox), px(oy)));
            }
        }
    }

    /// Move focus in a direction. Returns whether the input was consumed.
    pub fn fx_move(&mut self, dir: Direction, cx: &mut gpui::Context<Self>) -> bool {
        self.fx.borrow_mut().visible = true;
        let nodes = self.fx_nodes();
        if nodes.is_empty() {
            return false;
        }
        let cur = self.fx_current();
        let cur_kind = cur.and_then(|c| nodes.iter().find(|n| n.id == c).map(|n| n.kind.clone()));
        let virtual_lib = matches!(self.route, Route::Library) && cur == Some(node_id(&lib_key(self.lib.sel)));
        // Library items move by index so scrolling and virtualization stay correct.
        if virtual_lib || matches!(cur_kind, Some(NodeKind::Lib(_))) {
            let cols = if self.lib.view == crate::app::ViewMode::Grid { self.lib.cols.max(1) } else { 1 };
            if let Some(ix) = grid_step(self.lib.sel, self.lib.rows.len(), cols, dir) {
                self.lib_select(ix, cx);
                self.fx_focus_key(&lib_key(self.lib.sel), cx);
                return true;
            }
        }
        // Slider: left/right change the value.
        if let Some(NodeKind::Slider { key, min, max, step }) = cur_kind.clone()
            && matches!(dir, Direction::Left | Direction::Right) {
                let v = self.prefs(cx).num(key);
                let nv = (v + if dir == Direction::Right { step } else { -step }).clamp(min, max);
                if (nv - v).abs() > f64::EPSILON {
                    self.settings.hover_key = Some(key);
                    self.set_pref(key, serde_json::json!(nv), cx);
                }
                return true;
            }
        match step(&nodes, cur, dir) {
            Some(id) if Some(id) != cur => {
                self.fx_focus(id, cx);
                true
            }
            Some(id) => {
                // First focus (nothing was focused yet).
                self.fx_focus(id, cx);
                true
            }
            None => cur.is_some(),
        }
    }

    /// Accept (or Alt) on the focused node.
    pub fn fx_activate(&mut self, alt: bool, window: &mut Window, cx: &mut gpui::Context<Self>) -> bool {
        let nodes = self.fx_nodes();
        let cur = self.fx_current();
        let virtual_lib = matches!(self.route, Route::Library) && cur == Some(node_id(&lib_key(self.lib.sel)));
        let kind = cur.and_then(|c| nodes.iter().find(|n| n.id == c)).map(|n| (n.kind.clone(), n.rect, n.handle.clone()));
        if virtual_lib && kind.is_none() {
            return false;
        }
        let Some((kind, rect, handle)) = kind else { return false };
        match kind {
            NodeKind::Lib(_) => return false, // library_nav handles open/play on lib.sel
            NodeKind::Home(i) => {
                if let Some(r) = self.recent.get(i).cloned() {
                    if alt {
                        self.play(&r.id, window, cx);
                    } else {
                        self.open_game(&r.id, cx);
                    }
                }
            }
            NodeKind::Input => {
                if let Some(h) = handle {
                    window.focus(&h, cx);
                }
            }
            NodeKind::Slider { .. } => {}
            NodeKind::Click | NodeKind::Section(_) => {
                if alt {
                    return false;
                }
                self.pad_confirm_tick();
                synth_click(window, cx, rect);
            }
        }
        true
    }

    /// Dispatch a graph-based nav. Returns whether it was consumed.
    pub fn fx_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut gpui::Context<Self>) -> bool {
        if let Some(dir) = dir_of(nav) {
            return self.fx_move(dir, cx);
        }
        match nav {
            Nav::Accept => {
                self.fx.borrow_mut().visible = true;
                self.fx_activate(false, window, cx)
            }
            Nav::Alt => self.fx_activate(true, window, cx),
            _ => false,
        }
    }
}

/// Click the centre of `rect` the way a mouse would. Deferred because click handlers update
/// the app entity, which is already borrowed while navigation runs.
pub fn synth_click(window: &mut Window, cx: &mut App, rect: Rect) {
    let pos: Point<Pixels> = point(px(rect.x + rect.w / 2.0), px(rect.y + rect.h / 2.0));
    window.defer(cx, move |window, cx| {
        let down = MouseDownEvent { button: MouseButton::Left, position: pos, modifiers: Default::default(), click_count: 1, first_mouse: false };
        let up = MouseUpEvent { button: MouseButton::Left, position: pos, modifiers: Default::default(), click_count: 1 };
        window.dispatch_event(PlatformInput::MouseDown(down), cx);
        window.dispatch_event(PlatformInput::MouseUp(up), cx);
    });
}

#[allow(dead_code)]
fn _size(_: gpui::Size<Pixels>) {
    let _ = size(px(0.0), px(0.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(key: &str, x: f32, y: f32, w: f32, h: f32) -> Painted {
        Painted { id: node_id(key), key: key.to_string(), rect: Rect::new(x, y, w, h), kind: NodeKind::Click, group: group_for(key), rev: 1, pref: None, handle: None }
    }

    fn grid() -> Vec<Painted> {
        vec![
            n("tab-home", 0.0, 0.0, 80.0, 30.0),
            n("tab-lib", 90.0, 0.0, 80.0, 30.0),
            n("a", 0.0, 60.0, 100.0, 100.0),
            n("b", 120.0, 60.0, 100.0, 100.0),
            n("c", 0.0, 180.0, 100.0, 100.0),
            n("d", 120.0, 180.0, 100.0, 100.0),
        ]
    }

    #[test]
    fn burst_starts_at_the_button_centre() {
        // A 100x40 button at (200, 300) on a 1000 wide window with a 50px top bar and 500px art layer.
        let (u, v) = burst_uv(Rect::new(200.0, 300.0, 100.0, 40.0), 50.0, 1000.0, 500.0);
        assert!((u - 0.25).abs() < 1e-4 && (v - 0.54).abs() < 1e-4, "{u} {v}");
        // Below the layer: clamped onto it.
        let (_, v) = burst_uv(Rect::new(0.0, 900.0, 10.0, 10.0), 50.0, 1000.0, 500.0);
        assert_eq!(v, 0.98);
    }

    #[test]
    fn spatial_moves_in_grid() {
        let g = grid();
        assert_eq!(step(&g, Some(node_id("a")), Direction::Right), Some(node_id("b")));
        assert_eq!(step(&g, Some(node_id("a")), Direction::Down), Some(node_id("c")));
        assert_eq!(step(&g, Some(node_id("d")), Direction::Left), Some(node_id("c")));
        assert_eq!(step(&g, Some(node_id("d")), Direction::Right), None);
        assert_eq!(step(&g, Some(node_id("b")), Direction::Up), Some(node_id("tab-lib")));
        assert_eq!(step(&g, Some(node_id("tab-home")), Direction::Down), Some(node_id("a")));
    }

    #[test]
    fn default_prefers_content_group() {
        let g = grid();
        assert_eq!(pick_default(&g, &[]), Some(node_id("a")));
        assert_eq!(pick_default(&g, &[node_id("missing"), node_id("d")]), Some(node_id("d")));
        assert_eq!(step(&g, None, Direction::Down), Some(node_id("a")));
    }

    #[test]
    fn stale_nodes_are_ignored() {
        let mut f = FocusFrame::default();
        f.begin(gpui::hsla(0.0, 0.0, 1.0, 1.0));
        let mut old = n("old", 0.0, 0.0, 10.0, 10.0);
        old.rev = f.generation();
        f.record(old);
        f.begin(gpui::hsla(0.0, 0.0, 1.0, 1.0));
        let mut new = n("new", 0.0, 0.0, 10.0, 10.0);
        new.rev = f.generation();
        f.record(new);
        let snap = f.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].id, node_id("new"));
    }

    #[test]
    fn grid_step_covers_edges() {
        // 7 items in 3 columns: rows [0 1 2] [3 4 5] [6]
        assert_eq!(grid_step(0, 7, 3, Direction::Right), Some(1));
        assert_eq!(grid_step(2, 7, 3, Direction::Right), Some(3));
        assert_eq!(grid_step(0, 7, 3, Direction::Left), None);
        assert_eq!(grid_step(3, 7, 3, Direction::Left), Some(2));
        assert_eq!(grid_step(1, 7, 3, Direction::Up), None);
        assert_eq!(grid_step(4, 7, 3, Direction::Up), Some(1));
        assert_eq!(grid_step(4, 7, 3, Direction::Down), Some(6));
        assert_eq!(grid_step(6, 7, 3, Direction::Down), None);
        // single column list
        assert_eq!(grid_step(2, 5, 1, Direction::Down), Some(3));
        assert_eq!(grid_step(2, 5, 1, Direction::Left), None);
        assert_eq!(grid_step(2, 5, 1, Direction::Right), None);
        assert_eq!(grid_step(0, 0, 3, Direction::Down), None);
    }

    #[test]
    fn scroll_delta_brings_node_into_view() {
        // Node below the view: scroll up (negative offset change).
        assert!(scroll_delta((700.0, 760.0), (0.0, 600.0), 20.0, 0.0, 1000.0) < 0.0);
        // Node above the view while scrolled: scroll back.
        assert!(scroll_delta((-50.0, 10.0), (0.0, 600.0), 20.0, -300.0, 1000.0) > 0.0);
        // Already visible: no change.
        assert_eq!(scroll_delta((100.0, 200.0), (0.0, 600.0), 20.0, -100.0, 1000.0), 0.0);
        // Clamped to the scroll range.
        assert_eq!(scroll_delta((2000.0, 2100.0), (0.0, 600.0), 20.0, -950.0, 1000.0), -50.0);
    }

    #[test]
    fn settings_controls_map_to_schema_keys() {
        assert_eq!(pref_for_key("set-theme.particles"), Some("theme.particles"));
        assert_eq!(pref_for_key("set-display.mode-2"), Some("display.mode"));
        assert_eq!(pref_for_key("set-nope"), None);
        assert_eq!(pref_for_key("tab-0"), None);
    }

    #[test]
    fn page_ids_distinct() {
        let ids = [Route::Profiles, Route::Home, Route::Library, Route::Game(gl_core::GameId::new("x")), Route::Profile, Route::Settings].map(|r| page_id(&r));
        let mut s = ids.to_vec();
        s.sort();
        s.dedup();
        assert_eq!(s.len(), ids.len());
    }
}
