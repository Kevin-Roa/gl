//! Fuzzy search over a fixed set of items, backed by `nucleo-matcher`.

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

struct Item {
    id: String,
    text: String,
    text_chars: Vec<char>,
    keywords_chars: Vec<char>,
    boost: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub id: String,
    pub score: i64,
    /// Char (not byte) indices into the display text that matched.
    pub match_indices: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub text: String,
    pub hit: bool,
}

pub struct Searcher {
    items: Vec<Item>,
    matcher: Matcher,
}

/// Matches on keywords only are scaled down so title matches win.
const KEYWORD_PENALTY_DIV: i64 = 2;

impl Default for Searcher {
    fn default() -> Self {
        Self::new()
    }
}

impl Searcher {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            matcher: Matcher::new(Config::DEFAULT),
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn add(&mut self, id: impl Into<String>, text: impl Into<String>, keywords: &[&str]) {
        let text = text.into();
        self.items.push(Item {
            id: id.into(),
            text_chars: text.chars().collect(),
            keywords_chars: keywords.join(" ").chars().collect(),
            text,
            boost: 0,
        });
    }

    /// Sets the additive score boost for an item. Returns false if the id is unknown.
    pub fn set_boost(&mut self, id: &str, boost: i64) -> bool {
        match self.items.iter_mut().find(|i| i.id == id) {
            Some(i) => {
                i.boost = boost;
                true
            }
            None => false,
        }
    }

    pub fn clear_boosts(&mut self) {
        for i in &mut self.items {
            i.boost = 0;
        }
    }

    /// Empty query: original order, stably sorted by boost descending.
    pub fn search(&mut self, query: &str, limit: usize) -> Vec<Hit> {
        let query = query.trim();
        if query.is_empty() {
            let mut idx: Vec<usize> = (0..self.items.len()).collect();
            idx.sort_by_key(|&i| std::cmp::Reverse(self.items[i].boost));
            return idx
                .into_iter()
                .take(limit)
                .map(|i| Hit {
                    id: self.items[i].id.clone(),
                    score: self.items[i].boost,
                    match_indices: Vec::new(),
                })
                .collect();
        }

        let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
        let mut scored: Vec<(usize, i64)> = Vec::new();
        for (i, item) in self.items.iter().enumerate() {
            let t = pattern.score(Utf32Str::Unicode(&item.text_chars), &mut self.matcher);
            let k = if item.keywords_chars.is_empty() {
                None
            } else {
                pattern
                    .score(Utf32Str::Unicode(&item.keywords_chars), &mut self.matcher)
                    .map(|s| s as i64 / KEYWORD_PENALTY_DIV)
            };
            let base = match (t.map(|s| s as i64), k) {
                (Some(a), Some(b)) => a.max(b),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => continue,
            };
            scored.push((i, base + item.boost));
        }
        // Stable on ties: lower index first.
        scored.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        scored.truncate(limit);

        let mut buf = Vec::new();
        scored
            .into_iter()
            .map(|(i, score)| {
                let item = &self.items[i];
                buf.clear();
                pattern.indices(
                    Utf32Str::Unicode(&item.text_chars),
                    &mut self.matcher,
                    &mut buf,
                );
                buf.sort_unstable();
                buf.dedup();
                Hit {
                    id: item.id.clone(),
                    score,
                    match_indices: buf.clone(),
                }
            })
            .collect()
    }

    pub fn text_of(&self, id: &str) -> Option<&str> {
        self.items
            .iter()
            .find(|i| i.id == id)
            .map(|i| i.text.as_str())
    }
}

/// Splits `text` into alternating highlighted / plain runs given char indices.
pub fn segments(text: &str, indices: &[u32]) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    let mut set = indices.iter().copied().peekable();
    for (i, ch) in text.chars().enumerate() {
        while set.peek().is_some_and(|&x| (x as usize) < i) {
            set.next();
        }
        let hit = set.peek() == Some(&(i as u32));
        match out.last_mut() {
            Some(seg) if seg.hit == hit => seg.text.push(ch),
            _ => out.push(Segment {
                text: ch.to_string(),
                hit,
            }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn sample() -> Searcher {
        let mut s = Searcher::new();
        s.add("a", "Hollow Knight", &["metroidvania"]);
        s.add("b", "Hades", &["roguelike"]);
        s.add("c", "Celeste", &[]);
        s.add("d", "Half-Life 2", &["fps", "valve"]);
        s
    }

    #[test]
    fn empty_query_keeps_order() {
        let mut s = sample();
        let ids: Vec<_> = s.search("", 10).into_iter().map(|h| h.id).collect();
        assert_eq!(ids, ["a", "b", "c", "d"]);
    }

    #[test]
    fn empty_query_orders_by_boost_stably() {
        let mut s = sample();
        s.set_boost("c", 50);
        s.set_boost("d", 50);
        let ids: Vec<_> = s.search("  ", 3).into_iter().map(|h| h.id).collect();
        assert_eq!(ids, ["c", "d", "a"]);
    }

    #[test]
    fn fuzzy_matches_and_indices() {
        let mut s = sample();
        let hits = s.search("hk", 10);
        assert_eq!(hits[0].id, "a");
        assert_eq!(hits[0].match_indices, vec![0, 7]);
        assert!(s.search("zzzz", 10).is_empty());
    }

    #[test]
    fn keyword_match_found_without_indices() {
        let mut s = sample();
        let hits = s.search("valve", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "d");
        assert!(hits[0].match_indices.is_empty());
    }

    #[test]
    fn boost_changes_ranking() {
        let mut s = Searcher::new();
        s.add("1", "Alpha Game", &[]);
        s.add("2", "Alpha Game", &[]);
        assert_eq!(s.search("alpha", 5)[0].id, "1");
        s.set_boost("2", 100);
        assert_eq!(s.search("alpha", 5)[0].id, "2");
        assert!(!s.set_boost("missing", 1));
    }

    #[test]
    fn limit_respected() {
        let mut s = sample();
        assert_eq!(s.search("e", 2).len(), 2);
    }

    #[test]
    fn segments_group_runs() {
        let segs = segments("Hades", &[0, 1, 4]);
        assert_eq!(
            segs,
            vec![
                Segment {
                    text: "Ha".into(),
                    hit: true
                },
                Segment {
                    text: "de".into(),
                    hit: false
                },
                Segment {
                    text: "s".into(),
                    hit: true
                },
            ]
        );
        assert!(segments("", &[]).is_empty());
        let plain = segments("abc", &[]);
        assert_eq!(
            plain,
            vec![Segment {
                text: "abc".into(),
                hit: false
            }]
        );
    }

    #[test]
    fn unicode_indices_are_char_based() {
        let mut s = Searcher::new();
        s.add("x", "Pokémon Arceus", &[]);
        let h = s.search("arc", 1);
        let segs = segments(s.text_of("x").unwrap(), &h[0].match_indices);
        let hit: String = segs
            .iter()
            .filter(|g| g.hit)
            .map(|g| g.text.as_str())
            .collect();
        assert_eq!(hit, "Arc");
    }

    #[test]
    fn five_thousand_items_fast() {
        let mut s = Searcher::new();
        for i in 0..6000 {
            s.add(
                format!("id{i}"),
                format!("Some Game Title Number {i} Deluxe Edition"),
                &["steam", "rpg"],
            );
        }
        s.add("target", "Zanzibar Chronicles", &[]);
        let _ = s.search("warm", 20);
        let start = Instant::now();
        let n = 10;
        for _ in 0..n {
            let h = s.search("zanzchr", 20);
            assert_eq!(h[0].id, "target");
        }
        let per = start.elapsed() / n;
        // generous bound for debug builds on slow CI
        assert!(per.as_millis() < 250, "too slow: {per:?}");
    }
}
