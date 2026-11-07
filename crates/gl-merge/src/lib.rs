//! Duplicate detection: decides which discovered entries attach to which game.
//! Pure computation; the caller applies the plan and persists [`Overrides`].

pub mod fuzzy;
pub mod titles;

use gl_core::{DiscoveredGame, Game, GameId, ProviderId, Source, SourceId, stable_hash};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Identity of a source independent of its row id.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SourceKey {
    pub provider: ProviderId,
    pub account: Option<String>,
    pub external_id: String,
}

impl SourceKey {
    pub fn of(s: &Source) -> Self {
        Self {
            provider: s.provider.clone(),
            account: s.account.clone(),
            external_id: s.external_id.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForceMerge {
    pub source: SourceKey,
    pub game: GameId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DismissedSuggestion {
    pub source: SourceKey,
    pub game: GameId,
}

/// User decisions. Stored separately from fetched data so re-syncs never undo them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overrides {
    pub force_merge: Vec<ForceMerge>,
    /// Sources that must never be matched automatically.
    pub split: Vec<SourceKey>,
    pub dismissed: Vec<DismissedSuggestion>,
}

impl Overrides {
    pub fn merge(&mut self, source: SourceKey, game: GameId) {
        self.split.retain(|k| *k != source);
        self.force_merge.retain(|f| f.source != source);
        self.force_merge.push(ForceMerge { source, game });
    }

    /// Undo a split so the source takes part in automatic matching again.
    pub fn unsplit(&mut self, source: &SourceKey) {
        self.split.retain(|k| k != source);
    }

    /// Undo a force-merge (the caller still moves the source, e.g. with [`split`]).
    pub fn unmerge(&mut self, source: &SourceKey) {
        self.force_merge.retain(|f| f.source != *source);
    }

    pub fn dismiss(&mut self, source: SourceKey, game: GameId) {
        let d = DismissedSuggestion { source, game };
        if !self.dismissed.contains(&d) {
            self.dismissed.push(d);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiscoveredBatch {
    pub provider: ProviderId,
    pub account: Option<String>,
    pub items: Vec<DiscoveredGame>,
}

#[derive(Clone, Debug)]
pub struct MergeConfig {
    /// Minimum similarity for a fuzzy suggestion.
    pub suggest_threshold: f64,
    pub max_suggestions_per_game: usize,
}

impl Default for MergeConfig {
    fn default() -> Self {
        Self {
            suggest_threshold: 0.88,
            max_suggestions_per_game: 3,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatchReason {
    /// The source already exists; refresh in place.
    Known,
    Forced,
    /// Shared cross-reference, e.g. `("igdb", "1942")`.
    Xref(String, String),
    /// Same normalized title (and compatible year).
    Title,
    /// No match: starts its own game.
    Created,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub key: SourceKey,
    pub game_id: GameId,
    pub reason: MatchReason,
    pub discovered: DiscoveredGame,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewGame {
    pub game_id: GameId,
    pub title: String,
    pub release_year: Option<i32>,
    pub igdb_id: Option<u64>,
}

/// Possible duplicate; never applied automatically.
#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    /// The (new) game that might be a duplicate...
    pub game_id: GameId,
    pub title: String,
    /// ...of this one.
    pub candidate: GameId,
    pub candidate_title: String,
    pub score: f64,
    /// Sources to pass to [`Overrides::merge`] if the user accepts.
    pub sources: Vec<SourceKey>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MergePlan {
    pub attachments: Vec<Attachment>,
    pub new_games: Vec<NewGame>,
    pub suggestions: Vec<Suggestion>,
}

impl MergePlan {
    pub fn attachments_for<'a>(&'a self, game: &'a GameId) -> impl Iterator<Item = &'a Attachment> {
        self.attachments.iter().filter(move |a| a.game_id == *game)
    }
}

/// Deterministic id for a game created from a first source.
pub fn new_game_id(title: &str, provider: &ProviderId, external_id: &str) -> GameId {
    let seed = format!(
        "{}|{}:{}",
        gl_core::normalize_title(title),
        provider,
        external_id
    );
    GameId(format!("g{:016x}", stable_hash(&seed)))
}

#[derive(Debug, PartialEq)]
pub struct SplitOutcome {
    pub new_game: NewGame,
    /// The source with its `game_id` repointed.
    pub source: Source,
    /// Persist so future syncs keep it apart.
    pub rule: SourceKey,
}

/// Detach a source into its own game. Reverse with [`Overrides::merge`] or [`Overrides::unsplit`].
pub fn split(source: &Source, title: &str) -> SplitOutcome {
    let game_id = new_game_id(title, &source.provider, &source.external_id);
    let mut moved = source.clone();
    moved.game_id = game_id.clone();
    SplitOutcome {
        new_game: NewGame {
            game_id,
            title: title.to_string(),
            release_year: None,
            igdb_id: None,
        },
        source: moved,
        rule: SourceKey::of(source),
    }
}

type Xref = (String, String);

struct Target {
    id: GameId,
    title: String,
    key: String,
    year: Option<i32>,
    xrefs: HashSet<Xref>,
    is_new: bool,
    eligible: bool,
    keys: Vec<SourceKey>,
}

struct Entry {
    key: SourceKey,
    mkey: String,
    year: Option<i32>,
    xrefs: HashSet<Xref>,
    discovered: DiscoveredGame,
}

fn xref(p: &str, id: &str) -> Xref {
    (p.to_ascii_lowercase(), id.to_string())
}

fn years_conflict(a: Option<i32>, b: Option<i32>) -> bool {
    matches!((a, b), (Some(x), Some(y)) if x != y)
}

fn entry_year(d: &DiscoveredGame) -> Option<i32> {
    d.xrefs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("year"))
        .and_then(|(_, v)| v.parse().ok())
        .or_else(|| titles::split_year(&d.title).1)
}

/// Similarity of two match keys in 0..=1, or 0 when sequel numbers disagree.
pub fn title_similarity(a: &str, b: &str) -> f64 {
    if titles::number_tokens(a) != titles::number_tokens(b) {
        return 0.0;
    }
    let mut s = fuzzy::jaro_winkler(a, b).max(fuzzy::levenshtein_similarity(a, b));
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if short.len() >= 4 && long.strip_prefix(short).is_some_and(|r| r.starts_with(' ')) {
        s = s.max(0.9);
    }
    s
}

pub fn plan(
    games: &[Game],
    sources: &[Source],
    batches: &[DiscoveredBatch],
    overrides: &Overrides,
    cfg: &MergeConfig,
) -> MergePlan {
    let split_keys: HashSet<&SourceKey> = overrides.split.iter().collect();
    let forced: HashMap<&SourceKey, &GameId> = overrides
        .force_merge
        .iter()
        .map(|f| (&f.source, &f.game))
        .collect();

    let mut targets: Vec<Target> = games
        .iter()
        .map(|g| {
            let mut xrefs = HashSet::new();
            if let Some(i) = g.igdb_id {
                xrefs.insert(xref("igdb", &i.to_string()));
            }
            let mut keys = Vec::new();
            let mut any = false;
            let mut all_split = true;
            for s in sources.iter().filter(|s| s.game_id == g.id) {
                any = true;
                let k = SourceKey::of(s);
                if !split_keys.contains(&k) {
                    all_split = false;
                    xrefs.insert(xref(s.provider.as_str(), &s.external_id));
                }
                keys.push(k);
            }
            Target {
                id: g.id.clone(),
                title: g.title.clone(),
                key: titles::match_key(&g.title),
                year: g.release_year,
                xrefs,
                is_new: false,
                eligible: !(any && all_split),
                keys,
            }
        })
        .collect();
    let mut index: HashMap<GameId, usize> = targets
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.clone(), i))
        .collect();
    let known: HashMap<SourceKey, GameId> = sources
        .iter()
        .map(|s| (SourceKey::of(s), s.game_id.clone()))
        .collect();

    let mut entries: Vec<Entry> = batches
        .iter()
        .flat_map(|b| {
            b.items.iter().map(move |d| {
                let mut xrefs: HashSet<Xref> = d
                    .xrefs
                    .iter()
                    .filter(|(k, _)| !k.eq_ignore_ascii_case("year"))
                    .map(|(k, v)| xref(k, v))
                    .collect();
                xrefs.insert(xref(b.provider.as_str(), &d.external_id));
                Entry {
                    key: SourceKey {
                        provider: b.provider.clone(),
                        account: b.account.clone(),
                        external_id: d.external_id.clone(),
                    },
                    mkey: titles::match_key(&d.title),
                    year: entry_year(d),
                    xrefs,
                    discovered: d.clone(),
                }
            })
        })
        .collect();
    entries.sort_by(|a, b| (&a.mkey, &a.key).cmp(&(&b.mkey, &b.key)));

    let mut out = MergePlan::default();
    let mut pending = Vec::new();

    let attach = |targets: &mut Vec<Target>,
                  ti: usize,
                  e: &Entry,
                  reason: MatchReason,
                  out: &mut MergePlan| {
        let t = &mut targets[ti];
        t.xrefs.extend(
            e.xrefs
                .iter()
                .filter(|_| !split_keys.contains(&e.key))
                .cloned(),
        );
        t.keys.push(e.key.clone());
        out.attachments.push(Attachment {
            key: e.key.clone(),
            game_id: t.id.clone(),
            reason,
            discovered: e.discovered.clone(),
        });
    };

    // Pass 1: sources we already know, and user force-merges.
    for e in entries {
        if let Some(gid) = forced.get(&e.key) {
            if let Some(&ti) = index.get(*gid) {
                attach(&mut targets, ti, &e, MatchReason::Forced, &mut out);
            } else {
                out.attachments.push(Attachment {
                    key: e.key.clone(),
                    game_id: (*gid).clone(),
                    reason: MatchReason::Forced,
                    discovered: e.discovered.clone(),
                });
            }
        } else if let Some(gid) = known.get(&e.key) {
            match index.get(gid) {
                Some(&ti) => attach(&mut targets, ti, &e, MatchReason::Known, &mut out),
                None => out.attachments.push(Attachment {
                    key: e.key.clone(),
                    game_id: gid.clone(),
                    reason: MatchReason::Known,
                    discovered: e.discovered.clone(),
                }),
            }
        } else {
            pending.push(e);
        }
    }

    // Pass 2: new entries, in a stable order independent of batch order.
    for e in pending {
        let is_split = split_keys.contains(&e.key);
        let mut hit: Option<(usize, MatchReason)> = None;
        if !is_split {
            let pick = |cands: Vec<usize>, targets: &[Target]| {
                cands
                    .into_iter()
                    .min_by_key(|&i| (targets[i].is_new, targets[i].id.clone()))
            };
            let by_xref = targets
                .iter()
                .enumerate()
                .filter(|(_, t)| t.eligible && !years_conflict(t.year, e.year))
                .filter(|(_, t)| t.xrefs.intersection(&e.xrefs).next().is_some())
                .map(|(i, _)| i)
                .collect::<Vec<_>>();
            if let Some(i) = pick(by_xref, &targets) {
                let x = targets[i]
                    .xrefs
                    .intersection(&e.xrefs)
                    .min()
                    .cloned()
                    .unwrap_or_default();
                hit = Some((i, MatchReason::Xref(x.0, x.1)));
            } else {
                let by_title = targets
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| {
                        t.eligible && t.key == e.mkey && !years_conflict(t.year, e.year)
                    })
                    .map(|(i, _)| i)
                    .collect::<Vec<_>>();
                if let Some(i) = pick(by_title, &targets) {
                    hit = Some((i, MatchReason::Title));
                }
            }
        }
        match hit {
            Some((ti, reason)) => {
                attach(&mut targets, ti, &e, reason, &mut out);
            }
            None => {
                let id = new_game_id(&e.discovered.title, &e.key.provider, &e.key.external_id);
                let (clean, _) = titles::split_year(&e.discovered.title);
                let igdb_id = e
                    .xrefs
                    .iter()
                    .find(|(k, _)| k == "igdb")
                    .and_then(|(_, v)| v.parse().ok());
                out.new_games.push(NewGame {
                    game_id: id.clone(),
                    title: clean.trim().to_string(),
                    release_year: e.year,
                    igdb_id,
                });
                index.insert(id.clone(), targets.len());
                targets.push(Target {
                    id,
                    title: clean.trim().to_string(),
                    key: e.mkey.clone(),
                    year: e.year,
                    xrefs: HashSet::new(),
                    is_new: true,
                    eligible: !is_split,
                    keys: Vec::new(),
                });
                let ti = targets.len() - 1;
                attach(&mut targets, ti, &e, MatchReason::Created, &mut out);
            }
        }
    }

    // Suggestions for new games only; they never change the plan above.
    let dismissed: HashSet<(&SourceKey, &GameId)> = overrides
        .dismissed
        .iter()
        .map(|d| (&d.source, &d.game))
        .collect();
    for t in targets.iter().filter(|t| t.is_new && t.eligible) {
        let mut found: Vec<(f64, &Target)> = targets
            .iter()
            .filter(|c| c.eligible && c.id != t.id && !(c.is_new && c.id > t.id))
            .filter(|c| !years_conflict(c.year, t.year))
            .filter(|c| !t.keys.iter().any(|k| dismissed.contains(&(k, &c.id))))
            .map(|c| (title_similarity(&t.key, &c.key), c))
            .filter(|(s, _)| *s >= cfg.suggest_threshold)
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
        for (score, c) in found.into_iter().take(cfg.max_suggestions_per_game) {
            out.suggestions.push(Suggestion {
                game_id: t.id.clone(),
                title: t.title.clone(),
                candidate: c.id.clone(),
                candidate_title: c.title.clone(),
                score,
                sources: t
                    .keys
                    .iter()
                    .cloned()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            });
        }
    }
    out
}

/// Source id helper for appliers creating new rows from an attachment.
pub fn source_id_for(key: &SourceKey) -> SourceId {
    let acct = key.account.as_deref().unwrap_or("");
    SourceId(format!("{}:{}:{}", key.provider, acct, key.external_id))
}

#[cfg(test)]
mod tests;
