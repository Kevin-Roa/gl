//! Framework-agnostic spatial focus navigation.

use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GroupId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    fn index(self) -> usize {
        match self {
            Direction::Up => 0,
            Direction::Down => 1,
            Direction::Left => 2,
            Direction::Right => 3,
        }
    }

    pub fn opposite(self) -> Self {
        match self {
            Direction::Up => Direction::Down,
            Direction::Down => Direction::Up,
            Direction::Left => Direction::Right,
            Direction::Right => Direction::Left,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }

    fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
}

/// Explicit neighbor override for one direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Neighbor {
    Node(NodeId),
    /// Navigation in this direction goes nowhere (also suppresses wrapping).
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Wrap {
    #[default]
    None,
    /// Wrap to the opposite edge when nothing lies in the direction.
    Edge,
}

#[derive(Debug, Clone)]
pub struct FocusNode {
    pub id: NodeId,
    pub rect: Rect,
    pub enabled: bool,
    pub group: Option<GroupId>,
    overrides: [Option<Neighbor>; 4],
}

impl FocusNode {
    pub fn new(id: NodeId, rect: Rect) -> Self {
        Self {
            id,
            rect,
            enabled: true,
            group: None,
            overrides: [None; 4],
        }
    }

    pub fn group(mut self, g: GroupId) -> Self {
        self.group = Some(g);
        self
    }

    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

/// Weight of cross-axis misalignment relative to distance along the axis.
const ALIGN_WEIGHT: f32 = 3.0;
const EPS: f32 = 0.5;

#[derive(Debug, Default)]
pub struct FocusGraph {
    nodes: HashMap<NodeId, FocusNode>,
    current: Option<NodeId>,
    last_in_group: HashMap<GroupId, NodeId>,
    pub wrap: Wrap,
}

impl FocusGraph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_wrap(wrap: Wrap) -> Self {
        Self {
            wrap,
            ..Self::default()
        }
    }

    pub fn insert(&mut self, node: FocusNode) {
        self.nodes.insert(node.id, node);
    }

    pub fn remove(&mut self, id: NodeId) {
        self.nodes.remove(&id);
        if self.current == Some(id) {
            self.current = None;
        }
        self.last_in_group.retain(|_, v| *v != id);
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
        self.current = None;
        self.last_in_group.clear();
    }

    pub fn get(&self, id: NodeId) -> Option<&FocusNode> {
        self.nodes.get(&id)
    }

    pub fn set_rect(&mut self, id: NodeId, rect: Rect) {
        if let Some(n) = self.nodes.get_mut(&id) {
            n.rect = rect;
        }
    }

    pub fn set_enabled(&mut self, id: NodeId, enabled: bool) {
        if let Some(n) = self.nodes.get_mut(&id) {
            n.enabled = enabled;
        }
    }

    pub fn set_override(&mut self, id: NodeId, dir: Direction, target: Option<Neighbor>) {
        if let Some(n) = self.nodes.get_mut(&id) {
            n.overrides[dir.index()] = target;
        }
    }

    pub fn current(&self) -> Option<NodeId> {
        self.current
    }

    fn usable(&self, id: NodeId) -> bool {
        self.nodes.get(&id).is_some_and(|n| n.enabled)
    }

    /// Focuses `id` if it exists and is enabled, remembering it for its group.
    pub fn focus(&mut self, id: NodeId) -> bool {
        let Some(n) = self.nodes.get(&id).filter(|n| n.enabled) else {
            return false;
        };
        if let Some(g) = n.group {
            self.last_in_group.insert(g, id);
        }
        self.current = Some(id);
        true
    }

    /// Top-most, then left-most enabled node, optionally restricted to a group.
    fn first_where(&self, group: Option<GroupId>) -> Option<NodeId> {
        self.nodes
            .values()
            .filter(|n| n.enabled && group.is_none_or(|g| n.group == Some(g)))
            .min_by(|a, b| {
                a.rect
                    .y
                    .total_cmp(&b.rect.y)
                    .then(a.rect.x.total_cmp(&b.rect.x))
                    .then(a.id.cmp(&b.id))
            })
            .map(|n| n.id)
    }

    pub fn focus_first(&mut self) -> Option<NodeId> {
        let id = self.first_where(None)?;
        self.focus(id).then_some(id)
    }

    pub fn focus_first_in(&mut self, group: GroupId) -> Option<NodeId> {
        let id = self.first_where(Some(group))?;
        self.focus(id).then_some(id)
    }

    /// Focuses the last-focused node of `group` if still usable, otherwise its first node.
    pub fn restore_group(&mut self, group: GroupId) -> Option<NodeId> {
        let remembered = self
            .last_in_group
            .get(&group)
            .copied()
            .filter(|&id| self.usable(id) && self.nodes[&id].group == Some(group));
        let id = remembered.or_else(|| self.first_where(Some(group)))?;
        self.focus(id).then_some(id)
    }

    /// Moves focus in `dir`; falls back to `focus_first` when nothing is focused.
    pub fn move_focus(&mut self, dir: Direction) -> Option<NodeId> {
        let Some(cur) = self.current.filter(|&c| self.usable(c)) else {
            return self.focus_first();
        };
        let next = self.navigate(cur, dir)?;
        self.focus(next).then_some(next)
    }

    pub fn navigate(&self, from: NodeId, dir: Direction) -> Option<NodeId> {
        let src = self.nodes.get(&from)?;
        match src.overrides[dir.index()] {
            Some(Neighbor::Block) => return None,
            Some(Neighbor::Node(t)) if self.usable(t) => return Some(t),
            _ => {}
        }
        if let Some(best) = self.best_in_direction(src, dir) {
            return Some(best);
        }
        if self.wrap == Wrap::Edge {
            return self.wrap_target(src, dir);
        }
        None
    }

    /// (distance along axis, cross-axis misalignment) of `cand` relative to `src`.
    fn metrics(src: &Rect, cand: &Rect, dir: Direction) -> (f32, f32) {
        let (along, cross_gap, cross_center) = match dir {
            Direction::Right => (
                cand.cx() - src.cx(),
                interval_gap(src.y, src.h, cand.y, cand.h),
                (cand.cy() - src.cy()).abs(),
            ),
            Direction::Left => (
                src.cx() - cand.cx(),
                interval_gap(src.y, src.h, cand.y, cand.h),
                (cand.cy() - src.cy()).abs(),
            ),
            Direction::Down => (
                cand.cy() - src.cy(),
                interval_gap(src.x, src.w, cand.x, cand.w),
                (cand.cx() - src.cx()).abs(),
            ),
            Direction::Up => (
                src.cy() - cand.cy(),
                interval_gap(src.x, src.w, cand.x, cand.w),
                (cand.cx() - src.cx()).abs(),
            ),
        };
        (along, cross_gap + 0.5 * cross_center)
    }

    fn best_in_direction(&self, src: &FocusNode, dir: Direction) -> Option<NodeId> {
        self.nodes
            .values()
            .filter(|n| n.enabled && n.id != src.id)
            .filter_map(|n| {
                let (along, cross) = Self::metrics(&src.rect, &n.rect, dir);
                (along > EPS).then_some((n.id, along + ALIGN_WEIGHT * cross))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|(id, _)| id)
    }

    /// Picks the node furthest toward the opposite edge, best aligned with `src`.
    fn wrap_target(&self, src: &FocusNode, dir: Direction) -> Option<NodeId> {
        let opp = dir.opposite();
        self.nodes
            .values()
            .filter(|n| n.enabled && n.id != src.id)
            .filter_map(|n| {
                // `along` toward the opposite direction is negative of `dir`; use it to measure how far back it sits.
                let (back, cross) = Self::metrics(&src.rect, &n.rect, opp);
                (back > EPS).then_some((n.id, cross * ALIGN_WEIGHT - back))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|(id, _)| id)
    }
}

/// Gap between two 1-D intervals; 0 when they overlap.
fn interval_gap(a: f32, alen: f32, b: f32, blen: f32) -> f32 {
    ((b - (a + alen)).max(a - (b + blen))).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: fn(u64) -> NodeId = NodeId;

    /// Grid of `rows` x `cols`, ids = row * 10 + col.
    fn grid(rows: u64, cols: u64) -> FocusGraph {
        let mut g = FocusGraph::new();
        for r in 0..rows {
            for c in 0..cols {
                g.insert(FocusNode::new(
                    N(r * 10 + c),
                    Rect::new(c as f32 * 110.0, r as f32 * 110.0, 100.0, 100.0),
                ));
            }
        }
        g
    }

    #[test]
    fn grid_navigation() {
        let g = grid(3, 4);
        assert_eq!(g.navigate(N(11), Direction::Right), Some(N(12)));
        assert_eq!(g.navigate(N(11), Direction::Left), Some(N(10)));
        assert_eq!(g.navigate(N(11), Direction::Down), Some(N(21)));
        assert_eq!(g.navigate(N(11), Direction::Up), Some(N(1)));
        assert_eq!(g.navigate(N(0), Direction::Up), None);
        assert_eq!(g.navigate(N(0), Direction::Left), None);
        assert_eq!(g.navigate(N(23), Direction::Right), None);
        assert_eq!(g.navigate(N(999), Direction::Right), None);
    }

    #[test]
    fn ragged_rows_pick_nearest_aligned() {
        let mut g = grid(1, 4);
        // second row has only two items, at columns 0 and 1
        g.insert(FocusNode::new(N(10), Rect::new(0.0, 110.0, 100.0, 100.0)));
        g.insert(FocusNode::new(N(11), Rect::new(110.0, 110.0, 100.0, 100.0)));
        assert_eq!(g.navigate(N(3), Direction::Down), Some(N(11)));
        assert_eq!(g.navigate(N(2), Direction::Down), Some(N(11)));
        assert_eq!(g.navigate(N(0), Direction::Down), Some(N(10)));
    }

    #[test]
    fn different_sized_nodes() {
        let mut g = FocusGraph::new();
        g.insert(FocusNode::new(N(1), Rect::new(0.0, 0.0, 400.0, 100.0)));
        g.insert(FocusNode::new(N(2), Rect::new(0.0, 120.0, 100.0, 100.0)));
        g.insert(FocusNode::new(N(3), Rect::new(300.0, 120.0, 100.0, 100.0)));
        assert_eq!(g.navigate(N(1), Direction::Down), Some(N(2)));
        assert_eq!(g.navigate(N(3), Direction::Up), Some(N(1)));
        assert_eq!(g.navigate(N(2), Direction::Right), Some(N(3)));
    }

    #[test]
    fn disabled_nodes_skipped() {
        let mut g = grid(1, 3);
        g.set_enabled(N(1), false);
        assert_eq!(g.navigate(N(0), Direction::Right), Some(N(2)));
        assert!(!g.focus(N(1)));
        g.set_enabled(N(1), true);
        assert_eq!(g.navigate(N(0), Direction::Right), Some(N(1)));
    }

    #[test]
    fn overrides_win_and_block() {
        let mut g = grid(2, 3);
        g.set_override(N(0), Direction::Right, Some(Neighbor::Node(N(12))));
        assert_eq!(g.navigate(N(0), Direction::Right), Some(N(12)));
        g.set_override(N(0), Direction::Down, Some(Neighbor::Block));
        assert_eq!(g.navigate(N(0), Direction::Down), None);
        // disabled override target falls back to spatial
        g.set_enabled(N(12), false);
        assert_eq!(g.navigate(N(0), Direction::Right), Some(N(1)));
        g.set_override(N(0), Direction::Down, None);
        assert_eq!(g.navigate(N(0), Direction::Down), Some(N(10)));
    }

    #[test]
    fn wrap_edges() {
        let mut g = grid(2, 3);
        g.wrap = Wrap::Edge;
        assert_eq!(g.navigate(N(12), Direction::Right), Some(N(10)));
        assert_eq!(g.navigate(N(10), Direction::Left), Some(N(12)));
        assert_eq!(g.navigate(N(1), Direction::Up), Some(N(11)));
        assert_eq!(g.navigate(N(11), Direction::Down), Some(N(1)));
        g.set_override(N(12), Direction::Right, Some(Neighbor::Block));
        assert_eq!(g.navigate(N(12), Direction::Right), None);
    }

    #[test]
    fn focus_first_is_top_left_enabled() {
        let mut g = grid(2, 2);
        g.set_enabled(N(0), false);
        assert_eq!(g.focus_first(), Some(N(1)));
        assert_eq!(g.current(), Some(N(1)));
        assert_eq!(FocusGraph::new().focus_first(), None);
    }

    #[test]
    fn move_focus_starts_then_moves() {
        let mut g = grid(2, 2);
        assert_eq!(g.move_focus(Direction::Right), Some(N(0)));
        assert_eq!(g.move_focus(Direction::Right), Some(N(1)));
        assert_eq!(g.move_focus(Direction::Right), None);
        assert_eq!(g.current(), Some(N(1)));
        g.remove(N(1));
        assert_eq!(g.current(), None);
    }

    #[test]
    fn group_focus_is_remembered() {
        let sidebar = GroupId(1);
        let content = GroupId(2);
        let mut g = FocusGraph::new();
        for i in 0..3 {
            g.insert(
                FocusNode::new(N(i), Rect::new(0.0, i as f32 * 50.0, 80.0, 40.0)).group(sidebar),
            );
        }
        for i in 0..3 {
            g.insert(
                FocusNode::new(
                    N(10 + i),
                    Rect::new(200.0 + i as f32 * 50.0, 0.0, 40.0, 40.0),
                )
                .group(content),
            );
        }
        g.focus(N(2));
        g.focus(N(11));
        assert_eq!(g.restore_group(sidebar), Some(N(2)));
        assert_eq!(g.restore_group(content), Some(N(11)));
        g.set_enabled(N(11), false);
        assert_eq!(g.restore_group(content), Some(N(10)));
        g.remove(N(2));
        assert_eq!(g.restore_group(sidebar), Some(N(0)));
        assert_eq!(g.restore_group(GroupId(9)), None);
        assert_eq!(g.focus_first_in(content), Some(N(10)));
    }
}
