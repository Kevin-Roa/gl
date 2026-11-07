//! Smart-collection rules: a pure, UI-free rules engine.
//!
//! A [`RuleSet`] is a list of [`Node`]s (single [`Rule`]s or nested groups) combined with
//! match-all or match-any. Rules are plain data (`field`, `op`, text `value`s) so they
//! serialize to JSON for the profile database and are easy to edit in the UI.
//!
//! Incomplete rules (an operator that needs a value but has none) are skipped, so a
//! half-built rule never empties the live preview.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::backend::{FAVORITE_TAG, GameFilter, GameRow, InstalledFilter};

const DAY: i64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Field {
    Title,
    Tag,
    Collection,
    Store,
    Genre,
    Installed,
    Favorite,
    Hidden,
    Played,
    /// Total hours played.
    Playtime,
    /// Days since the game was last played.
    LastPlayed,
    ReleaseYear,
    /// 0..=100.
    Rating,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    /// Membership in a list of known values (tags, stores, genres, collections).
    List,
    Bool,
    Number,
    Date,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Op {
    // text
    Contains,
    NotContains,
    Is,
    IsNot,
    StartsWith,
    // lists
    AnyOf,
    AllOf,
    NoneOf,
    // numbers
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
    Between,
    // dates
    WithinDays,
    OlderThanDays,
    Never,
    // bools
    IsTrue,
    IsFalse,
}

impl Field {
    pub const ALL: [Field; 13] = [
        Field::Title,
        Field::Tag,
        Field::Collection,
        Field::Store,
        Field::Genre,
        Field::Installed,
        Field::Favorite,
        Field::Played,
        Field::Hidden,
        Field::Playtime,
        Field::LastPlayed,
        Field::ReleaseYear,
        Field::Rating,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Field::Title => "Title",
            Field::Tag => "Tag",
            Field::Collection => "Collection",
            Field::Store => "Store",
            Field::Genre => "Genre",
            Field::Installed => "Installed",
            Field::Favorite => "Favorite",
            Field::Hidden => "Hidden",
            Field::Played => "Has been played",
            Field::Playtime => "Playtime (hours)",
            Field::LastPlayed => "Last played",
            Field::ReleaseYear => "Release year",
            Field::Rating => "Rating",
        }
    }

    pub fn kind(self) -> FieldKind {
        match self {
            Field::Title => FieldKind::Text,
            Field::Tag | Field::Collection | Field::Store | Field::Genre => FieldKind::List,
            Field::Installed | Field::Favorite | Field::Hidden | Field::Played => FieldKind::Bool,
            Field::Playtime | Field::ReleaseYear | Field::Rating => FieldKind::Number,
            Field::LastPlayed => FieldKind::Date,
        }
    }

    pub fn ops(self) -> &'static [Op] {
        match self.kind() {
            FieldKind::Text => &[Op::Contains, Op::NotContains, Op::Is, Op::IsNot, Op::StartsWith],
            FieldKind::List => &[Op::AnyOf, Op::AllOf, Op::NoneOf],
            FieldKind::Bool => &[Op::IsTrue, Op::IsFalse],
            FieldKind::Number => &[Op::Gt, Op::Ge, Op::Lt, Op::Le, Op::Eq, Op::Ne, Op::Between],
            FieldKind::Date => &[Op::WithinDays, Op::OlderThanDays, Op::Never],
        }
    }
}

impl Op {
    pub fn label(self) -> &'static str {
        match self {
            Op::Contains => "contains",
            Op::NotContains => "does not contain",
            Op::Is => "is",
            Op::IsNot => "is not",
            Op::StartsWith => "starts with",
            Op::AnyOf => "is any of",
            Op::AllOf => "has all of",
            Op::NoneOf => "is none of",
            Op::Eq => "=",
            Op::Ne => "is not",
            Op::Gt => ">",
            Op::Ge => ">=",
            Op::Lt => "<",
            Op::Le => "<=",
            Op::Between => "between",
            Op::WithinDays => "within the last (days)",
            Op::OlderThanDays => "longer ago than (days)",
            Op::Never => "never",
            Op::IsTrue => "yes",
            Op::IsFalse => "no",
        }
    }

    /// Number of value boxes the operator needs (0, 1 or 2).
    pub fn arity(self) -> usize {
        match self {
            Op::IsTrue | Op::IsFalse | Op::Never => 0,
            Op::Between => 2,
            _ => 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub field: Field,
    pub op: Op,
    /// Text, a comma-separated list (lists), or a number.
    #[serde(default)]
    pub value: String,
    /// Upper bound for [`Op::Between`].
    #[serde(default)]
    pub value2: String,
}

impl Rule {
    pub fn new(field: Field) -> Self {
        Rule { field, op: field.ops()[0], value: String::new(), value2: String::new() }
    }

    /// Switch field, resetting the operator and value when they no longer fit.
    pub fn set_field(&mut self, field: Field) {
        if self.field != field {
            let was = self.field.kind();
            self.field = field;
            if !field.ops().contains(&self.op) {
                self.op = field.ops()[0];
            }
            if was != field.kind() || field.kind() == FieldKind::List {
                self.value.clear();
                self.value2.clear();
            }
        }
    }

    pub fn set_op(&mut self, op: Op) {
        self.op = op;
    }

    /// Rules that still need a value are skipped when matching.
    pub fn is_complete(&self) -> bool {
        match self.op.arity() {
            0 => true,
            1 => !self.value.trim().is_empty() && (self.field.kind() != FieldKind::Number && self.field.kind() != FieldKind::Date || num(&self.value).is_some()),
            _ => num(&self.value).is_some() && num(&self.value2).is_some(),
        }
    }

    /// The comma-separated `value` as lowercase tokens.
    pub fn tokens(&self) -> Vec<String> {
        split_list(&self.value)
    }

    /// Add or remove a token of a list rule (chip toggling in the editor).
    pub fn toggle_token(&mut self, token: &str) {
        let mut v: Vec<String> = self.value.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        if let Some(p) = v.iter().position(|x| x.eq_ignore_ascii_case(token)) {
            v.remove(p);
        } else {
            v.push(token.to_string());
        }
        self.value = v.join(",");
    }

    pub fn matches(&self, s: &Subject) -> bool {
        let r = s.row;
        let v = self.value.trim().to_lowercase();
        match self.field {
            Field::Title => {
                let t = r.title.to_lowercase();
                match self.op {
                    Op::Contains => t.contains(&v),
                    Op::NotContains => !t.contains(&v),
                    Op::Is => t == v,
                    Op::IsNot => t != v,
                    Op::StartsWith => t.starts_with(&v),
                    _ => false,
                }
            }
            Field::Tag => list_match(self.op, &self.tokens(), &r.tags.iter().map(|x| x.to_lowercase()).collect::<Vec<_>>()),
            Field::Genre => list_match(self.op, &self.tokens(), &r.genres.iter().map(|x| x.to_lowercase()).collect::<Vec<_>>()),
            Field::Store => list_match(self.op, &self.tokens(), &r.providers.iter().map(|x| x.to_lowercase()).collect::<Vec<_>>()),
            Field::Collection => list_match(self.op, &self.tokens(), &s.collections.iter().map(|c| c.to_string()).collect::<Vec<_>>()),
            Field::Installed => bool_match(self.op, r.installed),
            Field::Favorite => bool_match(self.op, r.tags.iter().any(|t| t.eq_ignore_ascii_case(FAVORITE_TAG))),
            Field::Hidden => bool_match(self.op, r.hidden),
            Field::Played => bool_match(self.op, r.playtime_secs > 0 || r.last_played.is_some()),
            Field::Playtime => num_match(self.op, Some(r.playtime_secs as f64 / 3600.0), &self.value, &self.value2),
            Field::ReleaseYear => num_match(self.op, r.year.map(f64::from), &self.value, &self.value2),
            Field::Rating => num_match(self.op, r.rating.map(f64::from), &self.value, &self.value2),
            Field::LastPlayed => match (self.op, r.last_played) {
                (Op::Never, lp) => lp.is_none(),
                (_, None) => false,
                (Op::WithinDays, Some(lp)) => num(&self.value).is_some_and(|n| s.now - lp <= (n * DAY as f64) as i64),
                (Op::OlderThanDays, Some(lp)) => num(&self.value).is_some_and(|n| s.now - lp > (n * DAY as f64) as i64),
                _ => false,
            },
        }
    }
}

fn num(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

fn split_list(s: &str) -> Vec<String> {
    s.split(',').map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty()).collect()
}

fn list_match(op: Op, wanted: &[String], have: &[String]) -> bool {
    match op {
        Op::AnyOf => wanted.iter().any(|w| have.contains(w)),
        Op::AllOf => wanted.iter().all(|w| have.contains(w)),
        Op::NoneOf => !wanted.iter().any(|w| have.contains(w)),
        _ => false,
    }
}

fn bool_match(op: Op, v: bool) -> bool {
    match op {
        Op::IsTrue => v,
        Op::IsFalse => !v,
        _ => false,
    }
}

/// Games without the value (no rating, no year) never match a numeric comparison.
fn num_match(op: Op, have: Option<f64>, a: &str, b: &str) -> bool {
    let (Some(h), Some(a)) = (have, num(a)) else { return false };
    match op {
        Op::Eq => (h - a).abs() < 1e-9,
        Op::Ne => (h - a).abs() >= 1e-9,
        Op::Gt => h > a,
        Op::Ge => h >= a,
        Op::Lt => h < a,
        Op::Le => h <= a,
        Op::Between => num(b).is_some_and(|b| h >= a.min(b) && h <= a.max(b)),
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    All,
    Any,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::All => "Match all",
            Mode::Any => "Match any",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Node {
    Rule(Rule),
    Group(RuleSet),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RuleSet {
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub nodes: Vec<Node>,
}

/// What rules are evaluated against.
pub struct Subject<'a> {
    pub row: &'a GameRow,
    /// Ids of the manual collections the game is in.
    pub collections: &'a [i64],
    /// Unix seconds.
    pub now: i64,
}

impl Node {
    /// `None` when the node has nothing to evaluate yet.
    fn eval(&self, s: &Subject) -> Option<bool> {
        match self {
            Node::Rule(r) => r.is_complete().then(|| r.matches(s)),
            Node::Group(g) => g.eval(s),
        }
    }
}

impl RuleSet {
    pub fn new(mode: Mode) -> Self {
        RuleSet { mode, nodes: Vec::new() }
    }

    fn eval(&self, s: &Subject) -> Option<bool> {
        let mut any_seen = false;
        for n in &self.nodes {
            let Some(v) = n.eval(s) else { continue };
            any_seen = true;
            match self.mode {
                Mode::All if !v => return Some(false),
                Mode::Any if v => return Some(true),
                _ => {}
            }
        }
        any_seen.then_some(self.mode == Mode::All)
    }

    /// An empty (or all-incomplete) set matches every game.
    pub fn matches(&self, s: &Subject) -> bool {
        self.eval(s).unwrap_or(true)
    }

    /// Number of complete rules, counting nested groups.
    pub fn active_rules(&self) -> usize {
        self.nodes
            .iter()
            .map(|n| match n {
                Node::Rule(r) => r.is_complete() as usize,
                Node::Group(g) => g.active_rules(),
            })
            .sum()
    }

    pub fn node_mut(&mut self, path: &[usize]) -> Option<&mut Node> {
        let (&first, rest) = path.split_first()?;
        let n = self.nodes.get_mut(first)?;
        if rest.is_empty() {
            return Some(n);
        }
        match n {
            Node::Group(g) => g.node_mut(rest),
            Node::Rule(_) => None,
        }
    }

    /// The set that directly contains the node at `path` (the root for a one-element path).
    pub fn parent_mut(&mut self, path: &[usize]) -> Option<&mut RuleSet> {
        match path.split_last()? {
            (_, []) => Some(self),
            (_, parent) => match self.node_mut(parent)? {
                Node::Group(g) => Some(g),
                Node::Rule(_) => None,
            },
        }
    }

    pub fn remove(&mut self, path: &[usize]) {
        if let (Some(&i), Some(p)) = (path.last(), self.parent_mut(path))
            && i < p.nodes.len()
        {
            p.nodes.remove(i);
        }
    }
}

/// A saved, named rule set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartCollection {
    pub id: u64,
    pub name: String,
    pub rules: RuleSet,
}

/// Ids below this are built in and cannot be edited or deleted.
pub const USER_SMART_BASE: u64 = 1000;

pub const SMART_FAVORITES: u64 = 1;
pub const SMART_RECENT: u64 = 2;
pub const SMART_INSTALLED: u64 = 3;
pub const SMART_UNPLAYED: u64 = 4;

pub fn builtin_smart() -> Vec<SmartCollection> {
    let one = |id, name: &str, mut r: Rule, value: &str| {
        r.value = value.into();
        SmartCollection { id, name: name.into(), rules: RuleSet { mode: Mode::All, nodes: vec![Node::Rule(r)] } }
    };
    let mut fav = Rule::new(Field::Favorite);
    fav.op = Op::IsTrue;
    let mut recent = Rule::new(Field::LastPlayed);
    recent.op = Op::WithinDays;
    let mut inst = Rule::new(Field::Installed);
    inst.op = Op::IsTrue;
    let mut unplayed = Rule::new(Field::Played);
    unplayed.op = Op::IsFalse;
    vec![
        one(SMART_FAVORITES, "Favorites", fav, ""),
        one(SMART_RECENT, "Recently played", recent, "30"),
        one(SMART_INSTALLED, "Installed", inst, ""),
        one(SMART_UNPLAYED, "Never played", unplayed, ""),
    ]
}

pub fn next_smart_id(list: &[SmartCollection]) -> u64 {
    list.iter().map(|s| s.id + 1).max().unwrap_or(0).max(USER_SMART_BASE)
}

/// Which slice of the library the sidebar selects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    All,
    Collection(i64),
    Smart(u64),
    Tag(String),
}

/// The library filter bar expressed as rules, for "save current filters as smart collection".
pub fn from_filter(f: &GameFilter) -> RuleSet {
    let mut nodes = Vec::new();
    if !f.query.trim().is_empty() {
        let mut r = Rule::new(Field::Title);
        r.op = Op::Contains;
        r.value = f.query.trim().to_string();
        nodes.push(Node::Rule(r));
    }
    if !f.providers.is_empty() {
        let mut r = Rule::new(Field::Store);
        r.op = Op::AnyOf;
        r.value = f.providers.join(",");
        nodes.push(Node::Rule(r));
    }
    match f.installed {
        InstalledFilter::Any => {}
        InstalledFilter::Installed | InstalledFilter::NotInstalled => {
            let mut r = Rule::new(Field::Installed);
            r.op = if f.installed == InstalledFilter::Installed { Op::IsTrue } else { Op::IsFalse };
            nodes.push(Node::Rule(r));
        }
    }
    if let Some(t) = &f.tag {
        let mut r = Rule::new(Field::Tag);
        r.op = Op::AnyOf;
        r.value = t.clone();
        nodes.push(Node::Rule(r));
    }
    RuleSet { mode: Mode::All, nodes }
}

/// Keep only the rows in `scope`. `members` maps a manual collection to its game ids.
pub fn filter_scope(
    rows: Vec<GameRow>,
    scope: &Scope,
    smart: &[SmartCollection],
    memberships: &BTreeMap<gl_core::GameId, Vec<i64>>,
    now: i64,
) -> Vec<GameRow> {
    match scope {
        Scope::All => rows,
        Scope::Collection(c) => rows.into_iter().filter(|r| memberships.get(&r.id).is_some_and(|m| m.contains(c))).collect(),
        Scope::Tag(t) => rows.into_iter().filter(|r| r.tags.iter().any(|x| x.eq_ignore_ascii_case(t))).collect(),
        Scope::Smart(id) => {
            let Some(sc) = smart.iter().find(|s| s.id == *id) else { return rows };
            rows.into_iter().filter(|r| sc.rules.matches(&Subject { row: r, collections: memberships.get(&r.id).map(Vec::as_slice).unwrap_or(&[]), now })).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gl_core::GameId;

    const NOW: i64 = 1_700_000_000;

    fn row(id: &str, title: &str) -> GameRow {
        GameRow {
            id: GameId::new(id),
            title: title.into(),
            installed: false,
            providers: vec![],
            playtime_secs: 0,
            last_played: None,
            tags: vec![],
            genres: vec![],
            hidden: false,
            rating: None,
            year: None,
            hue: 0.0,
            sat: 0.0,
        }
    }

    fn rule(field: Field, op: Op, value: &str) -> Rule {
        Rule { field, op, value: value.into(), value2: String::new() }
    }

    fn check(r: &Rule, g: &GameRow, cols: &[i64]) -> bool {
        r.matches(&Subject { row: g, collections: cols, now: NOW })
    }

    #[test]
    fn title_ops() {
        let g = row("a", "Hollow Knight");
        assert!(check(&rule(Field::Title, Op::Contains, "low kn"), &g, &[]));
        assert!(check(&rule(Field::Title, Op::NotContains, "zelda"), &g, &[]));
        assert!(check(&rule(Field::Title, Op::Is, "hollow knight"), &g, &[]));
        assert!(check(&rule(Field::Title, Op::StartsWith, "HOL"), &g, &[]));
        assert!(!check(&rule(Field::Title, Op::IsNot, "Hollow Knight"), &g, &[]));
    }

    #[test]
    fn list_ops_are_case_insensitive() {
        let mut g = row("a", "A");
        g.tags = vec!["Co-op".into(), "Cozy".into()];
        g.providers = vec!["steam".into()];
        assert!(check(&rule(Field::Tag, Op::AnyOf, "co-op, indie"), &g, &[]));
        assert!(!check(&rule(Field::Tag, Op::AllOf, "co-op,indie"), &g, &[]));
        assert!(check(&rule(Field::Tag, Op::AllOf, "COZY,co-op"), &g, &[]));
        assert!(check(&rule(Field::Tag, Op::NoneOf, "horror"), &g, &[]));
        assert!(check(&rule(Field::Store, Op::AnyOf, "gog,steam,epic"), &g, &[]));
        assert!(!check(&rule(Field::Store, Op::NoneOf, "steam"), &g, &[]));
    }

    #[test]
    fn collection_membership() {
        let g = row("a", "A");
        assert!(check(&rule(Field::Collection, Op::AnyOf, "3,7"), &g, &[7]));
        assert!(!check(&rule(Field::Collection, Op::AnyOf, "3,7"), &g, &[1]));
        assert!(check(&rule(Field::Collection, Op::NoneOf, "3"), &g, &[]));
    }

    #[test]
    fn bools_and_favorite() {
        let mut g = row("a", "A");
        g.installed = true;
        g.tags = vec!["favorite".into()];
        assert!(check(&rule(Field::Installed, Op::IsTrue, ""), &g, &[]));
        assert!(check(&rule(Field::Favorite, Op::IsTrue, ""), &g, &[]));
        assert!(check(&rule(Field::Hidden, Op::IsFalse, ""), &g, &[]));
        assert!(check(&rule(Field::Played, Op::IsFalse, ""), &g, &[]));
        g.playtime_secs = 60;
        assert!(check(&rule(Field::Played, Op::IsTrue, ""), &g, &[]));
    }

    #[test]
    fn numbers() {
        let mut g = row("a", "A");
        g.playtime_secs = 10 * 3600;
        g.year = Some(2019);
        g.rating = Some(88.0);
        assert!(check(&rule(Field::Playtime, Op::Ge, "10"), &g, &[]));
        assert!(!check(&rule(Field::Playtime, Op::Gt, "10"), &g, &[]));
        assert!(check(&rule(Field::ReleaseYear, Op::Eq, "2019"), &g, &[]));
        assert!(check(&rule(Field::Rating, Op::Lt, "90"), &g, &[]));
        let mut b = rule(Field::ReleaseYear, Op::Between, "2020");
        b.value2 = "2010".into();
        assert!(check(&b, &g, &[]), "bounds may be given in any order");
        b.value2 = "2021".into();
        assert!(!check(&b, &g, &[]));
        // Missing data never matches a comparison.
        let none = row("b", "B");
        assert!(!check(&rule(Field::Rating, Op::Lt, "90"), &none, &[]));
        assert!(!check(&rule(Field::ReleaseYear, Op::Ne, "2000"), &none, &[]));
    }

    #[test]
    fn last_played_windows() {
        let mut g = row("a", "A");
        g.last_played = Some(NOW - 3 * DAY);
        assert!(check(&rule(Field::LastPlayed, Op::WithinDays, "7"), &g, &[]));
        assert!(!check(&rule(Field::LastPlayed, Op::OlderThanDays, "7"), &g, &[]));
        g.last_played = Some(NOW - 40 * DAY);
        assert!(!check(&rule(Field::LastPlayed, Op::WithinDays, "30"), &g, &[]));
        assert!(check(&rule(Field::LastPlayed, Op::OlderThanDays, "30"), &g, &[]));
        assert!(!check(&rule(Field::LastPlayed, Op::Never, ""), &g, &[]));
        let never = row("b", "B");
        assert!(check(&rule(Field::LastPlayed, Op::Never, ""), &never, &[]));
        assert!(!check(&rule(Field::LastPlayed, Op::OlderThanDays, "30"), &never, &[]));
        assert!(!check(&rule(Field::LastPlayed, Op::WithinDays, "30"), &never, &[]));
    }

    #[test]
    fn all_any_and_groups() {
        let mut g = row("a", "Celeste");
        g.installed = true;
        g.genres = vec!["Platformer".into()];
        let installed = Node::Rule(rule(Field::Installed, Op::IsTrue, ""));
        let rpg = Node::Rule(rule(Field::Genre, Op::AnyOf, "rpg"));
        let plat = Node::Rule(rule(Field::Genre, Op::AnyOf, "platformer"));
        let s = |set: &RuleSet| set.matches(&Subject { row: &g, collections: &[], now: NOW });

        assert!(!s(&RuleSet { mode: Mode::All, nodes: vec![installed.clone(), rpg.clone()] }));
        assert!(s(&RuleSet { mode: Mode::Any, nodes: vec![installed.clone(), rpg.clone()] }));
        // installed AND (rpg OR platformer)
        let nested = RuleSet { mode: Mode::All, nodes: vec![installed.clone(), Node::Group(RuleSet { mode: Mode::Any, nodes: vec![rpg.clone(), plat] })] };
        assert!(s(&nested));
        // installed AND (rpg OR rpg)
        let nested = RuleSet { mode: Mode::All, nodes: vec![installed, Node::Group(RuleSet { mode: Mode::Any, nodes: vec![rpg.clone(), rpg] })] };
        assert!(!s(&nested));
    }

    #[test]
    fn empty_and_incomplete_rules_match_everything() {
        let g = row("a", "A");
        let s = |set: &RuleSet| set.matches(&Subject { row: &g, collections: &[], now: NOW });
        assert!(s(&RuleSet::default()));
        assert!(s(&RuleSet::new(Mode::Any)));
        let half = RuleSet { mode: Mode::All, nodes: vec![Node::Rule(rule(Field::Title, Op::Contains, "  ")), Node::Rule(rule(Field::Playtime, Op::Gt, "abc"))] };
        assert!(s(&half));
        assert_eq!(half.active_rules(), 0);
        // An incomplete rule next to a complete one is ignored, in both modes.
        let mixed = RuleSet { mode: Mode::Any, nodes: vec![Node::Rule(rule(Field::Title, Op::Contains, "")), Node::Rule(rule(Field::Title, Op::Is, "nope"))] };
        assert!(!s(&mixed));
        assert_eq!(mixed.active_rules(), 1);
    }

    #[test]
    fn field_change_keeps_valid_state() {
        let mut r = rule(Field::Playtime, Op::Between, "1");
        r.value2 = "5".into();
        r.set_field(Field::Title);
        assert_eq!(r.op, Op::Contains);
        assert!(r.value.is_empty() && r.value2.is_empty());
        for f in Field::ALL {
            assert!(f.ops().contains(&Rule::new(f).op));
        }
    }

    #[test]
    fn toggle_tokens() {
        let mut r = Rule::new(Field::Tag);
        r.toggle_token("Co-op");
        r.toggle_token("Indie");
        assert_eq!(r.value, "Co-op,Indie");
        r.toggle_token("co-op");
        assert_eq!(r.value, "Indie");
    }

    #[test]
    fn edit_by_path() {
        let mut set = RuleSet::default();
        set.nodes.push(Node::Rule(Rule::new(Field::Title)));
        set.nodes.push(Node::Group(RuleSet { mode: Mode::Any, nodes: vec![Node::Rule(Rule::new(Field::Tag)), Node::Rule(Rule::new(Field::Genre))] }));
        assert!(matches!(set.node_mut(&[1, 1]), Some(Node::Rule(r)) if r.field == Field::Genre));
        set.remove(&[1, 0]);
        assert!(matches!(set.node_mut(&[1, 0]), Some(Node::Rule(r)) if r.field == Field::Genre));
        set.remove(&[0]);
        assert_eq!(set.nodes.len(), 1);
        assert!(set.parent_mut(&[0, 0]).is_some());
    }

    #[test]
    fn json_round_trip() {
        let sc = SmartCollection { id: 1000, name: "Backlog".into(), rules: RuleSet { mode: Mode::All, nodes: vec![Node::Rule(rule(Field::Tag, Op::AnyOf, "a,b")), Node::Group(RuleSet::new(Mode::Any))] } };
        let s = serde_json::to_string(&vec![sc.clone()]).unwrap();
        let back: Vec<SmartCollection> = serde_json::from_str(&s).unwrap();
        assert_eq!(back, vec![sc]);
    }

    #[test]
    fn builtins_work_and_ids_are_reserved() {
        let b = builtin_smart();
        assert!(b.iter().all(|s| s.id < USER_SMART_BASE));
        assert_eq!(next_smart_id(&b), USER_SMART_BASE);
        let mut g = row("a", "A");
        g.tags = vec!["Favorite".into()];
        g.last_played = Some(NOW - DAY);
        let subj = Subject { row: &g, collections: &[], now: NOW };
        let get = |id| b.iter().find(|s| s.id == id).unwrap().rules.matches(&subj);
        assert!(get(SMART_FAVORITES) && get(SMART_RECENT) && !get(SMART_INSTALLED) && !get(SMART_UNPLAYED));
    }

    #[test]
    fn filter_becomes_rules() {
        let f = GameFilter { query: "zel".into(), providers: vec!["steam".into(), "gog".into()], installed: InstalledFilter::Installed, tag: Some("rpg".into()), ..Default::default() };
        let set = from_filter(&f);
        assert_eq!(set.nodes.len(), 4);
        let mut g = row("a", "Zelda");
        g.installed = true;
        g.providers = vec!["gog".into()];
        g.tags = vec!["rpg".into()];
        assert!(set.matches(&Subject { row: &g, collections: &[], now: NOW }));
        g.installed = false;
        assert!(!set.matches(&Subject { row: &g, collections: &[], now: NOW }));
        assert!(from_filter(&GameFilter::default()).nodes.is_empty());
    }

    #[test]
    fn scopes() {
        let mut a = row("a", "A");
        a.tags = vec!["Cozy".into()];
        let b = row("b", "B");
        let mut mem = BTreeMap::new();
        mem.insert(GameId::new("b"), vec![5i64]);
        let rows = vec![a, b];
        let ids = |v: Vec<GameRow>| v.into_iter().map(|r| r.id.as_str().to_string()).collect::<Vec<_>>();
        assert_eq!(ids(filter_scope(rows.clone(), &Scope::All, &[], &mem, NOW)), ["a", "b"]);
        assert_eq!(ids(filter_scope(rows.clone(), &Scope::Collection(5), &[], &mem, NOW)), ["b"]);
        assert_eq!(ids(filter_scope(rows.clone(), &Scope::Tag("cozy".into()), &[], &mem, NOW)), ["a"]);
        let smart = vec![SmartCollection { id: 1000, name: "x".into(), rules: RuleSet { mode: Mode::All, nodes: vec![Node::Rule(rule(Field::Collection, Op::AnyOf, "5"))] } }];
        assert_eq!(ids(filter_scope(rows, &Scope::Smart(1000), &smart, &mem, NOW)), ["b"]);
    }
}
