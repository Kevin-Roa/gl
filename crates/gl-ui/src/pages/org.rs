//! Library organisation state: the sidebar scope (collections, smart collections, tags),
//! the smart-collection rule editor and the per-game context menu. Rendering lives in
//! `library_sidebar.rs`, `rule_editor.rs`, `game_menu.rs` and `shelf.rs`; the matching
//! logic is the pure `rules` module.

use std::collections::{BTreeMap, HashMap, HashSet};

use gpui::{Context, Pixels, Point, ScrollHandle};

use gl_core::GameId;

use crate::{
    app::AppRoot,
    backend::{CollectionInfo, FAVORITE_TAG, GameFilter, GameRow, InstalledFilter, now_unix},
    input::InputState,
    rules::{self, Field, Mode, Node, Op, Rule, RuleSet, Scope, SmartCollection, Subject},
};

/// Which chooser is open under a rule row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Field,
    Op,
}

/// Values the chip pickers offer for list fields.
#[derive(Clone, Debug, Default)]
pub struct RuleOptions {
    pub tags: Vec<String>,
    /// (provider id, display name)
    pub stores: Vec<(String, String)>,
    pub genres: Vec<String>,
    pub collections: Vec<(i64, String)>,
    pub themes: Vec<String>,
    pub features: Vec<String>,
    pub platforms: Vec<String>,
}

impl RuleOptions {
    /// (stored value, label) choices for a list field. Empty for fields without a fixed set.
    pub fn choices(&self, f: Field) -> Vec<(String, String)> {
        let same = |v: &[String]| v.iter().map(|x| (x.clone(), x.clone())).collect();
        match f {
            Field::Tag => same(&self.tags),
            Field::Genre => same(&self.genres),
            Field::Theme => same(&self.themes),
            Field::Feature => same(&self.features),
            Field::Platform => same(&self.platforms),
            Field::Store => self.stores.clone(),
            Field::Collection => self.collections.iter().map(|(id, n)| (id.to_string(), n.clone())).collect(),
            Field::AgeRating => same(&rules::AGE_RATINGS.map(String::from)),
            Field::Status => same(&rules::STATUSES.map(String::from)),
            _ => vec![],
        }
    }

    /// Display text for a stored list token (collection ids and store ids become names).
    pub fn label(&self, f: Field, token: &str) -> String {
        self.choices(f).into_iter().find(|(v, _)| v.eq_ignore_ascii_case(token)).map(|(_, l)| l).unwrap_or_else(|| token.to_string())
    }
}

pub struct RuleEditor {
    /// `None` while creating a new smart collection.
    pub id: Option<u64>,
    pub rules: RuleSet,
    pub open: Option<(Vec<usize>, Pick)>,
    /// Text boxes per (rule path, slot 0|1); rebuilt from the rules when the structure changes.
    pub inputs: HashMap<(Vec<usize>, u8), InputState>,
    /// Games the live preview counts (visible games).
    pub pool: Vec<GameRow>,
    pub options: RuleOptions,
    /// Chosen icon glyph (one of `rules::ICONS`).
    pub icon: Option<String>,
}

impl RuleEditor {
    /// The rule set that contains children at `group` (empty path = the root).
    pub fn group_mut(&mut self, group: &[usize]) -> Option<&mut RuleSet> {
        if group.is_empty() {
            return Some(&mut self.rules);
        }
        match self.rules.node_mut(group)? {
            Node::Group(g) => Some(g),
            Node::Rule(_) => None,
        }
    }

    pub fn rule_mut(&mut self, path: &[usize]) -> Option<&mut Rule> {
        match self.rules.node_mut(path)? {
            Node::Rule(r) => Some(r),
            Node::Group(_) => None,
        }
    }

    pub fn set_value(&mut self, path: &[usize], slot: u8, text: String) {
        if let Some(r) = self.rule_mut(path) {
            if slot == 0 { r.value = text } else { r.value2 = text }
        }
    }

    pub fn matching(&self, memberships: &BTreeMap<GameId, Vec<i64>>, now: i64) -> Vec<&GameRow> {
        self.pool
            .iter()
            .filter(|r| self.rules.matches(&Subject { row: r, collections: memberships.get(&r.id).map(Vec::as_slice).unwrap_or(&[]), now }))
            .collect()
    }
}

pub struct GameMenu {
    pub id: GameId,
    pub pos: Point<Pixels>,
}

/// Which "+" text field is revealed in the game menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAdd {
    Collection,
    Tag,
}

/// A console/platform that has emulated games, with the games that belong to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Platform {
    /// System id (`snes`, `ps2`, ...).
    pub id: String,
    pub name: String,
    pub games: Vec<GameId>,
}

pub struct OrgState {
    pub scope: Scope,
    pub collections: Vec<CollectionInfo>,
    /// The user's smart collections (built-ins are in `rules::builtin_smart`).
    pub smart: Vec<SmartCollection>,
    pub memberships: BTreeMap<GameId, Vec<i64>>,
    pub tags: Vec<String>,
    /// Visible games, for sidebar counts and the editor preview.
    pub pool: Vec<GameRow>,
    pub coll_counts: HashMap<i64, usize>,
    pub smart_counts: HashMap<u64, usize>,
    pub dirty: bool,
    seen: u64,
    pub editor: Option<RuleEditor>,
    pub menu: Option<GameMenu>,
    /// The "+" field open in the game menu.
    pub menu_add: Option<MenuAdd>,
    /// Emulated games grouped by console/platform.
    pub platforms: Vec<Platform>,
    /// Connected stores (plus local sources that have games): (provider id, display name).
    pub stores: Vec<(String, String)>,
    /// Sidebar filters: platform system id and genre.
    pub platform: Option<String>,
    pub genre: Option<String>,
    /// Sidebar sections the user collapsed.
    pub collapsed: HashSet<&'static str>,
    pub name: InputState,
    pub new_coll: InputState,
    /// The sidebar "new collection" box is open.
    pub adding: bool,
    /// Collection open in the edit dialog, and its name field.
    pub coll_edit: Option<i64>,
    pub coll_name: InputState,
    pub menu_tag: InputState,
    pub menu_coll: InputState,
    pub side_scroll: ScrollHandle,
    pub shelf_scroll: ScrollHandle,
    pub editor_scroll: ScrollHandle,
}

fn list_rule(field: Field, value: String) -> Rule {
    let mut r = Rule::new(field);
    r.op = Op::AnyOf;
    r.value = value;
    r
}

impl OrgState {
    pub fn new(mk: &mut dyn FnMut() -> InputState) -> Self {
        Self {
            scope: Scope::All,
            collections: vec![],
            smart: vec![],
            memberships: BTreeMap::new(),
            tags: vec![],
            pool: vec![],
            coll_counts: HashMap::new(),
            smart_counts: HashMap::new(),
            dirty: true,
            seen: u64::MAX,
            editor: None,
            menu: None,
            menu_add: None,
            platforms: vec![],
            stores: vec![],
            platform: None,
            genre: None,
            collapsed: HashSet::from(["genres"]),
            name: mk(),
            new_coll: mk(),
            adding: false,
            coll_edit: None,
            coll_name: mk(),
            menu_tag: mk(),
            menu_coll: mk(),
            side_scroll: ScrollHandle::new(),
            shelf_scroll: ScrollHandle::new(),
            editor_scroll: ScrollHandle::new(),
        }
    }

    pub fn inputs(&self) -> [&InputState; 5] {
        [&self.name, &self.new_coll, &self.menu_tag, &self.menu_coll, &self.coll_name]
    }

    /// Built-in smart collections followed by the user's.
    pub fn all_smart(&self) -> Vec<SmartCollection> {
        let mut v = rules::builtin_smart();
        v.extend(self.smart.iter().cloned());
        v
    }

    pub fn scope_title(&self) -> String {
        match &self.scope {
            Scope::All => "Library".into(),
            Scope::Collection(c) => self.collections.iter().find(|x| x.id == *c).map(|x| x.name.clone()).unwrap_or_default(),
            Scope::Smart(s) => self.all_smart().into_iter().find(|x| x.id == *s).map(|x| x.name).unwrap_or_default(),
            Scope::Tag(t) => format!("#{t}"),
        }
    }

    fn collections_of(&self, id: &GameId) -> &[i64] {
        self.memberships.get(id).map(Vec::as_slice).unwrap_or(&[])
    }
}

impl AppRoot {
    /// Forget everything the sidebar knew (another profile is opening or the lock screen is up).
    pub(crate) fn org_reset(&mut self) {
        let o = &mut self.org;
        o.scope = Scope::All;
        o.platform = None;
        o.genre = None;
        o.collections.clear();
        o.smart.clear();
        o.memberships.clear();
        o.tags.clear();
        o.pool.clear();
        o.platforms.clear();
        o.stores.clear();
        o.coll_counts.clear();
        o.smart_counts.clear();
        o.coll_edit = None;
        o.editor = None;
        o.menu = None;
        o.dirty = true;
    }

    /// Reload sidebar data when the backend changed or we invalidated it ourselves.
    pub(crate) fn org_reload(&mut self) {
        let counter = self.backend.change_counter();
        if !self.org.dirty && counter == self.org.seen {
            return;
        }
        self.org.dirty = false;
        self.org.seen = counter;
        self.org.collections = self.backend.collections();
        self.org.smart = self.backend.smart_collections();
        self.org.memberships = self.backend.collection_memberships();
        self.org.tags = self.backend.all_tags();
        self.org.pool = self.games(&GameFilter::default());
        self.org.platforms = self.load_platforms();
        self.org.stores = self.load_stores();
        let now = now_unix();
        let mut cc: HashMap<i64, usize> = HashMap::new();
        // Count only visible games.
        for r in &self.org.pool {
            for c in self.org.collections_of(&r.id) {
                *cc.entry(*c).or_default() += 1;
            }
        }
        self.org.coll_counts = cc;
        let smart = self.org.all_smart();
        self.org.smart_counts = smart
            .iter()
            .map(|s| {
                let n = self.org.pool.iter().filter(|r| s.rules.matches(&Subject { row: r, collections: self.org.collections_of(&r.id), now })).count();
                (s.id, n)
            })
            .collect();
        if let Scope::Collection(c) = &self.org.scope
            && !self.org.collections.iter().any(|x| x.id == *c)
        {
            self.org.scope = Scope::All;
        }
    }

    /// Emulated games grouped by system, biggest first.
    fn load_platforms(&self) -> Vec<Platform> {
        let mut by: BTreeMap<String, Vec<GameId>> = BTreeMap::new();
        for g in self.backend.emu_games() {
            by.entry(g.system).or_default().push(g.id);
        }
        let mut v: Vec<Platform> = by
            .into_iter()
            .map(|(id, games)| Platform { name: gl_providers::emulator::systems::system_name(&id), id, games })
            .collect();
        v.sort_by(|a, b| b.games.len().cmp(&a.games.len()).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        v
    }

    /// Stores worth a filter entry: connected accounts, and local sources that have games.
    fn load_stores(&self) -> Vec<(String, String)> {
        let accounts = self.backend.accounts();
        self.backend
            .providers()
            .into_iter()
            .filter(|(id, _)| match accounts.iter().find(|a| &a.provider == id) {
                Some(a) => a.connected,
                None => self.org.pool.iter().any(|r| r.providers.contains(id)),
            })
            .map(|(id, name)| {
                let name = crate::stores::store_info(&id).map(|s| s.name.to_string()).unwrap_or(name);
                (id, name)
            })
            .collect()
    }

    /// Number of visible games that belong to `platform`.
    pub fn platform_count(&self, p: &Platform) -> usize {
        let ids: HashSet<&GameId> = p.games.iter().collect();
        self.org.pool.iter().filter(|r| ids.contains(&r.id)).count()
    }

    /// Called from `refresh_library`: refresh sidebar data and narrow the rows to the scope
    /// and the sidebar platform/genre filters.
    pub(crate) fn org_apply(&mut self, rows: Vec<GameRow>) -> Vec<GameRow> {
        self.org_reload();
        let smart = self.org.all_smart();
        let mut rows = rules::filter_scope(rows, &self.org.scope, &smart, &self.org.memberships, now_unix());
        if let Some(pid) = self.org.platform.clone() {
            match self.org.platforms.iter().find(|p| p.id == pid) {
                Some(p) => {
                    let ids: HashSet<&GameId> = p.games.iter().collect();
                    rows.retain(|r| ids.contains(&r.id));
                }
                None => self.org.platform = None,
            }
        }
        if let Some(g) = &self.org.genre {
            rows.retain(|r| r.genres.iter().any(|x| x.eq_ignore_ascii_case(g)));
        }
        rows
    }

    /// Reset every sidebar filter (not the scope or the search).
    pub fn clear_filters(&mut self, cx: &mut Context<Self>) {
        let f = &mut self.lib.filter;
        f.providers.clear();
        f.installed = InstalledFilter::Any;
        f.tag = None;
        f.include_hidden = false;
        self.org.platform = None;
        self.org.genre = None;
        self.lib.sel = 0;
        self.lib_changed(cx);
    }

    /// Make a manual collection from a platform (reusing one of the same name) and open it.
    /// "Make collection" on a platform: a smart collection matching that platform, so games
    /// added later join it on their own. Reuses one of the same name.
    pub fn org_platform_to_collection(&mut self, platform: &str, cx: &mut Context<Self>) {
        let Some(p) = self.org.platforms.iter().find(|p| p.id == platform).cloned() else { return };
        let mut list = self.org.smart.clone();
        let id = match list.iter().find(|s| s.name.eq_ignore_ascii_case(&p.name)) {
            Some(s) => s.id,
            None => {
                let mut rule = Rule::new(Field::Platform);
                rule.op = Op::AnyOf;
                rule.value = p.name.clone();
                let id = rules::next_smart_id(&list);
                list.push(SmartCollection { id, name: p.name.clone(), rules: RuleSet { mode: Mode::All, nodes: vec![Node::Rule(rule)] }, icon: None });
                id
            }
        };
        match self.backend.set_smart_collections(&list) {
            Ok(()) => {
                self.org.platform = None;
                self.org.dirty = true;
                self.set_scope(Scope::Smart(id), cx);
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
    }

    pub fn set_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.org.scope != scope {
            self.org.scope = scope;
            self.lib.sel = 0;
        }
        self.org.adding = false;
        self.lib_changed(cx);
    }

    /// Re-read organisation data and refresh the library after a change.
    pub fn org_changed(&mut self, cx: &mut Context<Self>) {
        self.org.dirty = true;
        self.lib_changed(cx);
    }

    // ----- collections --------------------------------------------------------------------

    pub fn org_submit_collection(&mut self, cx: &mut Context<Self>) {
        let name = self.org.new_coll.text();
        match self.backend.create_collection(&name) {
            Ok(id) => {
                self.org.new_coll.clear();
                self.org.adding = false;
                self.org.dirty = true;
                self.set_scope(Scope::Collection(id), cx);
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
    }

    pub fn org_delete_collection(&mut self, id: i64, cx: &mut Context<Self>) {
        match self.backend.delete_collection(id) {
            Ok(()) => {
                if self.org.scope == Scope::Collection(id) {
                    self.org.scope = Scope::All;
                }
                if self.org.coll_edit == Some(id) {
                    self.org.coll_edit = None;
                }
                self.org_changed(cx);
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
    }

    // ----- smart collection editor --------------------------------------------------------

    fn editor_options(&self) -> RuleOptions {
        let mut genres: Vec<String> = self.org.pool.iter().flat_map(|r| r.genres.iter().cloned()).collect();
        genres.sort_by_key(|g| g.to_lowercase());
        genres.dedup();
        // The distinct values the library actually has, most common first.
        let top = |f: &dyn Fn(&GameRow) -> Vec<String>| -> Vec<String> {
            let mut n: HashMap<String, usize> = HashMap::new();
            for r in &self.org.pool {
                for v in f(r) {
                    *n.entry(v).or_default() += 1;
                }
            }
            let mut v: Vec<(String, usize)> = n.into_iter().collect();
            v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
            v.into_iter().map(|(k, _)| k).collect()
        };
        RuleOptions {
            themes: top(&|r| r.extra.themes.clone()),
            features: top(&|r| r.extra.features.clone()),
            platforms: top(&|r| r.extra.platforms.clone()),
            tags: self.org.tags.clone(),
            stores: self.backend.providers().into_iter().map(|(id, name)| (id.clone(), crate::stores::store_info(&id).map(|s| s.name.to_string()).unwrap_or(name))).collect(),
            genres,
            collections: self.org.collections.iter().map(|c| (c.id, c.name.clone())).collect(),
        }
    }

    pub fn open_rule_editor(&mut self, id: Option<u64>, cx: &mut Context<Self>) {
        self.org_reload();
        let (name, mut rules, icon) = match id.and_then(|i| self.org.smart.iter().find(|s| s.id == i)) {
            Some(s) => (s.name.clone(), s.rules.clone(), s.icon.clone()),
            None => (String::new(), RuleSet::new(Mode::All), None),
        };
        self.org.name.set(&name);
        rules.upgrade_legacy();
        self.org.editor = Some(RuleEditor { id, rules, open: None, inputs: HashMap::new(), pool: self.org.pool.clone(), options: self.editor_options(), icon });
        cx.notify();
    }

    /// "Save current filters as smart collection": opens the editor pre-filled from the filter bar.
    pub fn save_filters_as_smart(&mut self, cx: &mut Context<Self>) {
        self.open_rule_editor(None, cx);
        let mut rules = rules::from_filter(&self.lib.filter);
        // The sidebar's platform and genre filters, and the collection being browsed, are part of
        // what is on screen too.
        if let Some(name) = self.org.platform.as_ref().and_then(|id| self.org.platforms.iter().find(|p| &p.id == id)).map(|p| p.name.clone()) {
            rules.nodes.push(Node::Rule(list_rule(Field::Platform, name)));
        }
        if let Some(g) = self.org.genre.clone() {
            rules.nodes.push(Node::Rule(list_rule(Field::Genre, g)));
        }
        match self.org.scope.clone() {
            Scope::All => {}
            Scope::Collection(c) => rules.nodes.push(Node::Rule(list_rule(Field::Collection, c.to_string()))),
            Scope::Tag(t) => {
                if self.lib.filter.tag.as_deref() != Some(t.as_str()) {
                    rules.nodes.push(Node::Rule(list_rule(Field::Tag, t)));
                }
            }
            Scope::Smart(id) => {
                if let Some(s) = self.org.all_smart().into_iter().find(|s| s.id == id) {
                    rules.nodes.push(Node::Group(s.rules));
                }
            }
        }
        if let Some(ed) = self.org.editor.as_mut() {
            ed.rules = rules;
        }
        cx.notify();
    }

    /// True when the filter bar differs from the default, so "save as smart collection" is useful.
    pub fn filters_active(&self) -> bool {
        let f = &self.lib.filter;
        !f.query.trim().is_empty() || !f.providers.is_empty() || f.installed != InstalledFilter::Any || f.tag.is_some() || self.org.platform.is_some() || self.org.genre.is_some()
    }

    /// Sidebar filters set (not the search), for "Clear filters".
    pub fn sidebar_filters_active(&self) -> bool {
        let f = &self.lib.filter;
        !f.providers.is_empty() || f.installed != InstalledFilter::Any || f.tag.is_some() || f.include_hidden || self.org.platform.is_some() || self.org.genre.is_some()
    }

    pub fn save_rule_editor(&mut self, cx: &mut Context<Self>) {
        let name = self.org.name.text().trim().to_string();
        if name.is_empty() {
            self.toast("Name the smart collection first", cx);
            return;
        }
        let Some(ed) = self.org.editor.take() else { return };
        let mut list = self.org.smart.clone();
        let id = match ed.id {
            Some(id) => {
                if let Some(s) = list.iter_mut().find(|s| s.id == id) {
                    s.name = name;
                    s.rules = ed.rules;
                    s.icon = ed.icon;
                }
                id
            }
            None => {
                let id = rules::next_smart_id(&list);
                list.push(SmartCollection { id, name, rules: ed.rules, icon: ed.icon });
                id
            }
        };
        match self.backend.set_smart_collections(&list) {
            Ok(()) => {
                self.org.dirty = true;
                self.set_scope(Scope::Smart(id), cx);
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
    }

    pub fn close_rule_editor(&mut self, cx: &mut Context<Self>) {
        self.org.editor = None;
        cx.notify();
    }

    pub fn delete_smart(&mut self, id: u64, cx: &mut Context<Self>) {
        let list: Vec<SmartCollection> = self.org.smart.iter().filter(|s| s.id != id).cloned().collect();
        match self.backend.set_smart_collections(&list) {
            Ok(()) => {
                self.org.editor = None;
                if self.org.scope == Scope::Smart(id) {
                    self.org.scope = Scope::All;
                }
                self.org_changed(cx);
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
    }

    /// Create text boxes for rules that lack one.
    pub fn editor_prepare(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.org.editor.as_mut() else { return };
        fn walk(set: &RuleSet, path: &mut Vec<usize>, out: &mut Vec<(Vec<usize>, Rule)>) {
            for (i, n) in set.nodes.iter().enumerate() {
                path.push(i);
                match n {
                    Node::Rule(r) => out.push((path.clone(), r.clone())),
                    Node::Group(g) => walk(g, path, out),
                }
                path.pop();
            }
        }
        let mut rules = Vec::new();
        walk(&ed.rules, &mut Vec::new(), &mut rules);
        for (path, r) in rules {
            use crate::rules::FieldKind::{Date, Number, Text};
            if !matches!(r.field.kind(), Text | Number | Date) {
                continue;
            }
            for slot in 0..r.op.arity() as u8 {
                ed.inputs.entry((path.clone(), slot)).or_insert_with(|| {
                    let mut st = InputState::new(cx.focus_handle());
                    st.set(if slot == 0 { &r.value } else { &r.value2 });
                    st
                });
            }
        }
    }

    pub fn org_text_focused(&self, window: &gpui::Window) -> bool {
        self.org.inputs().iter().any(|i| i.focus.is_focused(window))
            || self.org.editor.as_ref().is_some_and(|e| e.inputs.values().any(|i| i.focus.is_focused(window)))
    }

    /// Text typed through the platform input handler bypasses the key listeners; mirror it
    /// into the rules here.
    pub fn org_poll_inputs(&mut self, cx: &mut Context<Self>) {
        for i in self.org.inputs() {
            if i.take_external() {
                cx.notify();
            }
        }
        if let Some(ed) = self.org.editor.as_mut() {
            let changed: Vec<(Vec<usize>, u8, String)> = ed.inputs.iter().filter(|(_, i)| i.take_external()).map(|((p, s), i)| (p.clone(), *s, i.text())).collect();
            if !changed.is_empty() {
                for (p, s, txt) in changed {
                    ed.set_value(&p, s, txt);
                }
                cx.notify();
            }
        }
    }

    // ----- per-game menu ------------------------------------------------------------------

    pub fn open_game_menu(&mut self, id: &GameId, pos: Point<Pixels>, cx: &mut Context<Self>) {
        self.org_reload();
        self.org.menu_tag.clear();
        self.org.menu_coll.clear();
        self.org.menu_add = None;
        self.org.menu = Some(GameMenu { id: id.clone(), pos });
        cx.notify();
    }

    fn menu_row_tags(&self, id: &GameId) -> Vec<String> {
        self.org.pool.iter().find(|r| &r.id == id).map(|r| r.tags.clone()).unwrap_or_default()
    }

    pub fn menu_toggle_tag(&mut self, id: &GameId, tag: &str, cx: &mut Context<Self>) {
        let mut tags = self.menu_row_tags(id);
        if let Some(p) = tags.iter().position(|t| t.eq_ignore_ascii_case(tag)) {
            tags.remove(p);
        } else {
            tags.push(tag.to_string());
        }
        self.menu_apply(self.backend.set_tags(id, tags), id, cx);
    }

    pub fn menu_toggle_favorite(&mut self, id: &GameId, cx: &mut Context<Self>) {
        self.menu_toggle_tag(id, FAVORITE_TAG, cx);
    }

    pub fn menu_add_tag(&mut self, id: &GameId, cx: &mut Context<Self>) {
        let new = self.org.menu_tag.text().trim().to_string();
        if new.is_empty() {
            return;
        }
        self.org.menu_tag.clear();
        self.org.menu_add = None;
        let mut tags = self.menu_row_tags(id);
        if !tags.iter().any(|t| t.eq_ignore_ascii_case(&new)) {
            tags.push(new);
        }
        self.menu_apply(self.backend.set_tags(id, tags), id, cx);
    }

    pub fn menu_toggle_collection(&mut self, id: &GameId, collection: i64, cx: &mut Context<Self>) {
        let member = self.org.memberships.get(id).is_some_and(|m| m.contains(&collection));
        self.menu_apply(self.backend.set_in_collection(id, collection, !member), id, cx);
    }

    pub fn menu_new_collection(&mut self, id: &GameId, cx: &mut Context<Self>) {
        let name = self.org.menu_coll.text();
        match self.backend.create_collection(&name) {
            Ok(c) => {
                self.org.menu_coll.clear();
                self.org.menu_add = None;
                self.menu_apply(self.backend.set_in_collection(id, c, true), id, cx);
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
    }

    fn menu_apply(&mut self, res: gl_core::Result<()>, id: &GameId, cx: &mut Context<Self>) {
        match res {
            Ok(()) => {
                self.org.dirty = true;
                self.org_reload();
                self.lib_changed(cx);
                if self.detail.as_ref().is_some_and(|d| &d.game.id == id) {
                    self.detail = self.backend.game_detail(id);
                }
                self.lib.detail_cache = None;
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
    }
}
