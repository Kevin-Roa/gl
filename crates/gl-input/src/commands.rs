//! Command registry backing the command palette.

use crate::search::{Hit, Searcher};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Page {
    Home,
    Library,
    Game,
    Profile,
    Settings,
}

/// Opaque payload the app maps onto behavior.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Navigate(Page),
    LaunchGame(String),
    StopGame,
    SetSetting { key: String, value: String },
    SwitchProfile,
    ToggleTheme,
    Custom(String),
}

/// Snapshot of app state used by `enabled` predicates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandContext {
    pub page: Page,
    pub game_running: bool,
    pub has_selected_game: bool,
}

impl Default for CommandContext {
    fn default() -> Self {
        Self {
            page: Page::Home,
            game_running: false,
            has_selected_game: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Command {
    pub id: String,
    pub title: String,
    pub keywords: Vec<String>,
    pub group: String,
    pub shortcut: Option<String>,
    pub action: Action,
    pub enabled: Option<fn(&CommandContext) -> bool>,
}

impl Command {
    pub fn new(id: impl Into<String>, title: impl Into<String>, action: Action) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            keywords: Vec::new(),
            group: String::new(),
            shortcut: None,
            action,
            enabled: None,
        }
    }

    pub fn keywords(mut self, k: &[&str]) -> Self {
        self.keywords = k.iter().map(|s| s.to_string()).collect();
        self
    }

    pub fn group(mut self, g: impl Into<String>) -> Self {
        self.group = g.into();
        self
    }

    pub fn shortcut(mut self, s: impl Into<String>) -> Self {
        self.shortcut = Some(s.into());
        self
    }

    pub fn enabled_when(mut self, f: fn(&CommandContext) -> bool) -> Self {
        self.enabled = Some(f);
        self
    }

    pub fn is_enabled(&self, ctx: &CommandContext) -> bool {
        self.enabled.is_none_or(|f| f(ctx))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRecord {
    pub count: u32,
    /// Logical tick of the most recent use.
    pub last_tick: u64,
    /// Wall-clock seconds since the Unix epoch of the most recent use (informational).
    pub last_used_secs: u64,
}

/// Serializable usage history used to compute recency/frequency boosts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageStats {
    pub tick: u64,
    pub records: HashMap<String, UsageRecord>,
}

impl UsageStats {
    pub fn record(&mut self, id: &str, now_secs: u64) {
        self.tick += 1;
        let r = self.records.entry(id.to_string()).or_default();
        r.count = r.count.saturating_add(1);
        r.last_tick = self.tick;
        r.last_used_secs = now_secs;
    }

    /// Frequency (capped) plus a recency bonus that decays with each later command use.
    pub fn boost(&self, id: &str) -> i64 {
        let Some(r) = self.records.get(id) else {
            return 0;
        };
        let freq = r.count.min(20) as i64 * 8;
        let age = self.tick.saturating_sub(r.last_tick) as i64;
        let recency = (120 - age * 12).max(0);
        freq + recency
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    Unknown,
    Disabled,
}

#[derive(Debug, Clone)]
pub struct CommandHit {
    pub id: String,
    pub title: String,
    pub group: String,
    pub shortcut: Option<String>,
    pub score: i64,
    pub match_indices: Vec<u32>,
}

#[derive(Default)]
pub struct Registry {
    commands: Vec<Command>,
    usage: UsageStats,
    searcher: Searcher,
    dirty: bool,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a command, replacing any existing one with the same id.
    pub fn register(&mut self, cmd: Command) {
        match self.commands.iter_mut().find(|c| c.id == cmd.id) {
            Some(slot) => *slot = cmd,
            None => self.commands.push(cmd),
        }
        self.dirty = true;
    }

    pub fn unregister(&mut self, id: &str) -> bool {
        let before = self.commands.len();
        self.commands.retain(|c| c.id != id);
        self.dirty = true;
        self.commands.len() != before
    }

    pub fn get(&self, id: &str) -> Option<&Command> {
        self.commands.iter().find(|c| c.id == id)
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub fn usage(&self) -> &UsageStats {
        &self.usage
    }

    pub fn load_usage(&mut self, usage: UsageStats) {
        self.usage = usage;
    }

    pub fn record_use(&mut self, id: &str) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.usage.record(id, now);
    }

    fn rebuild(&mut self) {
        self.searcher.clear();
        for c in &self.commands {
            let mut kw: Vec<&str> = c.keywords.iter().map(String::as_str).collect();
            if !c.group.is_empty() {
                kw.push(&c.group);
            }
            // Group is searched as a keyword but shown separately.
            self.searcher.add(c.id.clone(), c.title.clone(), &kw);
        }
        self.dirty = false;
    }

    /// Searches enabled commands. Empty query lists them by recent/frequent use, then registration order.
    pub fn search(&mut self, query: &str, ctx: &CommandContext, limit: usize) -> Vec<CommandHit> {
        if self.dirty {
            self.rebuild();
        }
        for c in &self.commands {
            let b = if c.is_enabled(ctx) {
                self.usage.boost(&c.id)
            } else {
                i64::MIN / 4
            };
            self.searcher.set_boost(&c.id, b);
        }
        let hits: Vec<Hit> = self.searcher.search(query, self.commands.len());
        hits.into_iter()
            .filter_map(|h| {
                let c = self.commands.iter().find(|c| c.id == h.id)?;
                if !c.is_enabled(ctx) {
                    return None;
                }
                Some(CommandHit {
                    id: h.id,
                    title: c.title.clone(),
                    group: c.group.clone(),
                    shortcut: c.shortcut.clone(),
                    score: h.score,
                    match_indices: h.match_indices,
                })
            })
            .take(limit)
            .collect()
    }

    /// Resolves a command to its action and records the use.
    pub fn run(&mut self, id: &str, ctx: &CommandContext) -> Result<Action, RunError> {
        let cmd = self.get(id).ok_or(RunError::Unknown)?;
        if !cmd.is_enabled(ctx) {
            return Err(RunError::Disabled);
        }
        let action = cmd.action.clone();
        self.record_use(id);
        Ok(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> Registry {
        let mut r = Registry::new();
        r.register(
            Command::new("nav.home", "Go to Home", Action::Navigate(Page::Home)).group("Navigate"),
        );
        r.register(
            Command::new(
                "nav.settings",
                "Open Settings",
                Action::Navigate(Page::Settings),
            )
            .keywords(&["preferences", "options"])
            .shortcut("Ctrl+,"),
        );
        r.register(
            Command::new("game.stop", "Stop Game", Action::StopGame)
                .enabled_when(|c| c.game_running),
        );
        r.register(
            Command::new("theme.toggle", "Toggle Theme", Action::ToggleTheme)
                .keywords(&["dark", "light"]),
        );
        r
    }

    #[test]
    fn empty_query_lists_enabled_in_order() {
        let mut r = registry();
        let ids: Vec<_> = r
            .search("", &CommandContext::default(), 10)
            .into_iter()
            .map(|h| h.id)
            .collect();
        assert_eq!(ids, ["nav.home", "nav.settings", "theme.toggle"]);
    }

    #[test]
    fn disabled_hidden_and_not_runnable() {
        let mut r = registry();
        let mut ctx = CommandContext::default();
        assert!(r.search("stop", &ctx, 10).is_empty());
        assert_eq!(r.run("game.stop", &ctx), Err(RunError::Disabled));
        ctx.game_running = true;
        assert_eq!(r.search("stop", &ctx, 10)[0].id, "game.stop");
        assert_eq!(r.run("game.stop", &ctx), Ok(Action::StopGame));
        assert_eq!(r.run("nope", &ctx), Err(RunError::Unknown));
    }

    #[test]
    fn keyword_search_and_shortcut() {
        let mut r = registry();
        let hits = r.search("prefer", &CommandContext::default(), 5);
        assert_eq!(hits[0].id, "nav.settings");
        assert_eq!(hits[0].shortcut.as_deref(), Some("Ctrl+,"));
    }

    #[test]
    fn recency_boost_reorders_empty_query() {
        let mut r = registry();
        let ctx = CommandContext::default();
        r.run("theme.toggle", &ctx).unwrap();
        let ids: Vec<_> = r.search("", &ctx, 10).into_iter().map(|h| h.id).collect();
        assert_eq!(ids[0], "theme.toggle");
    }

    #[test]
    fn recency_decays_but_frequency_persists() {
        let mut u = UsageStats::default();
        u.record("a", 0);
        let fresh = u.boost("a");
        for _ in 0..15 {
            u.record("b", 0);
        }
        let stale = u.boost("a");
        assert!(stale < fresh);
        assert!(stale > 0);
        assert_eq!(u.boost("zzz"), 0);
    }

    #[test]
    fn usage_roundtrips_through_serde() {
        let mut r = registry();
        r.record_use("nav.home");
        r.record_use("nav.home");
        let json = serde_json::to_string(r.usage()).unwrap();
        let back: UsageStats = serde_json::from_str(&json).unwrap();
        let mut r2 = registry();
        r2.load_usage(back);
        assert_eq!(r2.usage().records["nav.home"].count, 2);
        let hits = r2.search("", &CommandContext::default(), 1);
        assert_eq!(hits[0].id, "nav.home");
    }

    #[test]
    fn register_replaces_and_unregister_removes() {
        let mut r = registry();
        let n = r.len();
        r.register(Command::new(
            "nav.home",
            "Home Renamed",
            Action::Navigate(Page::Home),
        ));
        assert_eq!(r.len(), n);
        assert_eq!(
            r.search("renamed", &CommandContext::default(), 3)[0].id,
            "nav.home"
        );
        assert!(r.unregister("nav.home"));
        assert!(!r.unregister("nav.home"));
        assert!(
            r.search("renamed", &CommandContext::default(), 3)
                .is_empty()
        );
    }
}
