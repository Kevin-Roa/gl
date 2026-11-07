//! Smart-collection rules: a pure, UI-free rules engine.
//!
//! A [`RuleSet`] is a list of [`Node`]s (single [`Rule`]s or nested groups) combined with
//! match-all or match-any. Rules are plain data (`field`, `op`, text `value`s) so they
//! serialize to JSON for the profile database and are easy to edit in the UI.
//!
//! Incomplete rules (an operator that needs a value but has none) are skipped, so a
//! half-built rule never empties the live preview.
//!
//! Dates are typed as `YYYY`, `YYYY-MM` or `YYYY-MM-DD` and cover the whole period they name
//! (`after 2015` means from 2016-01-01), or as a number of days for the relative operators.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::backend::{FAVORITE_TAG, GameFilter, GameRow, InstalledFilter};

const DAY: i64 = 86_400;

/// Normalised age ratings (ESRB wording; PEGI and Steam ages are mapped onto these).
pub const AGE_RATINGS: [&str; 5] = ["Everyone", "Everyone 10+", "Teen", "Mature 17+", "Adults Only 18+"];

/// Completion statuses a game can have (see [`status_of`]).
pub const STATUSES: [&str; 6] = ["Unplayed", "Playing", "Played", "Completed", "Backlog", "Dropped"];

/// Glyphs offered as a smart collection's icon.
pub const ICONS: [&str; 12] = ["\u{2605}", "\u{2665}", "\u{25C6}", "\u{25CF}", "\u{25B2}", "\u{25A0}", "\u{263E}", "\u{2726}", "\u{2691}", "\u{266A}", "\u{263C}", "\u{2694}"];

/// A game played this recently counts as "Playing".
const PLAYING_DAYS: i64 = 14;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Field {
    Title,
    Series,
    Developer,
    Publisher,
    Genre,
    Theme,
    Feature,
    AgeRating,
    ReleaseDate,
    /// 0..=100.
    Rating,
    Store,
    /// The system a game runs on (Windows, Switch, ...).
    Platform,
    Collection,
    Tag,
    Favorite,
    Hidden,
    Installed,
    AddedDate,
    /// Total size of the owned copies, in GB.
    FileSize,
    Status,
    Played,
    /// Total hours played.
    Playtime,
    LastPlayed,
    /// Saved by older versions; [`Rule::upgrade_legacy`] turns it into a release date rule.
    ReleaseYear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// Free text compared with each value the game has (title, series, developer, ...).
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
    /// Numbers or dates, inclusive; the bounds may be given in either order.
    Between,
    // dates
    WithinDays,
    OlderThanDays,
    Never,
    Before,
    After,
    // bools
    IsTrue,
    IsFalse,
}

impl Field {
    pub const ALL: [Field; 23] = [
        Field::Title,
        Field::Series,
        Field::Developer,
        Field::Publisher,
        Field::Genre,
        Field::Theme,
        Field::Feature,
        Field::AgeRating,
        Field::ReleaseDate,
        Field::Rating,
        Field::Store,
        Field::Platform,
        Field::Collection,
        Field::Tag,
        Field::Favorite,
        Field::Hidden,
        Field::Installed,
        Field::AddedDate,
        Field::FileSize,
        Field::Status,
        Field::Played,
        Field::Playtime,
        Field::LastPlayed,
    ];

    /// The picker's sections.
    pub const GROUPS: &'static [(&'static str, &'static [Field])] = &[
        (
            "About the game",
            &[Field::Title, Field::Series, Field::Developer, Field::Publisher, Field::Genre, Field::Theme, Field::Feature, Field::AgeRating, Field::ReleaseDate, Field::Rating],
        ),
        (
            "In your library",
            &[Field::Store, Field::Platform, Field::Collection, Field::Tag, Field::Favorite, Field::Hidden, Field::Installed, Field::AddedDate, Field::FileSize],
        ),
        ("Your activity", &[Field::Status, Field::Played, Field::Playtime, Field::LastPlayed]),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Field::Title => "Title",
            Field::Series => "Series",
            Field::Developer => "Developer",
            Field::Publisher => "Publisher",
            Field::Genre => "Genre",
            Field::Theme => "Theme",
            Field::Feature => "Feature",
            Field::AgeRating => "Age rating",
            Field::ReleaseDate => "Release date",
            Field::Rating => "Rating",
            Field::Store => "Store",
            Field::Platform => "Platform",
            Field::Collection => "Collection",
            Field::Tag => "Tag",
            Field::Favorite => "Favorite",
            Field::Hidden => "Hidden",
            Field::Installed => "Installed",
            Field::AddedDate => "Date added",
            Field::FileSize => "File size",
            Field::Status => "Status",
            Field::Played => "Has been played",
            Field::Playtime => "Playtime",
            Field::LastPlayed => "Last played",
            Field::ReleaseYear => "Release year (old)",
        }
    }

    pub fn kind(self) -> FieldKind {
        match self {
            Field::Title | Field::Series | Field::Developer | Field::Publisher => FieldKind::Text,
            Field::Tag
            | Field::Collection
            | Field::Store
            | Field::Genre
            | Field::Theme
            | Field::Feature
            | Field::AgeRating
            | Field::Platform
            | Field::Status => FieldKind::List,
            Field::Installed | Field::Favorite | Field::Hidden | Field::Played => FieldKind::Bool,
            Field::Playtime | Field::ReleaseYear | Field::Rating | Field::FileSize => FieldKind::Number,
            Field::LastPlayed | Field::ReleaseDate | Field::AddedDate => FieldKind::Date,
        }
    }

    pub fn ops(self) -> &'static [Op] {
        match self.kind() {
            FieldKind::Text => &[Op::Contains, Op::NotContains, Op::Is, Op::IsNot, Op::StartsWith],
            FieldKind::List => &[Op::AnyOf, Op::AllOf, Op::NoneOf],
            FieldKind::Bool => &[Op::IsTrue, Op::IsFalse],
            FieldKind::Number => &[Op::Gt, Op::Ge, Op::Lt, Op::Le, Op::Eq, Op::Ne, Op::Between],
            FieldKind::Date => &[Op::WithinDays, Op::OlderThanDays, Op::Before, Op::After, Op::Between, Op::Never],
        }
    }

    /// Unit shown after a number box.
    pub fn unit(self) -> Option<&'static str> {
        match self {
            Field::Playtime => Some("hours"),
            Field::FileSize => Some("GB"),
            Field::Rating => Some("of 100"),
            _ => None,
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self.kind() {
            FieldKind::Text => match self {
                Field::Title => "part of a title",
                Field::Series => "e.g. Zelda",
                Field::Developer | Field::Publisher => "a studio name",
                _ => "text",
            },
            FieldKind::Date => "YYYY-MM-DD",
            FieldKind::Number => match self {
                Field::Rating => "0-100",
                Field::Playtime => "hours",
                Field::FileSize => "GB",
                Field::ReleaseYear => "e.g. 2015",
                _ => "number",
            },
            _ => "",
        }
    }

    /// Operator wording for this field (a few operators read differently per field).
    pub fn op_label(self, op: Op) -> &'static str {
        match op {
            Op::Never => match self {
                Field::LastPlayed => "never",
                _ => "is unknown",
            },
            _ => op.label(),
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
            Op::Eq => "equals",
            Op::Ne => "is not",
            Op::Gt => "is more than",
            Op::Ge => "is at least",
            Op::Lt => "is less than",
            Op::Le => "is at most",
            Op::Between => "is between",
            Op::WithinDays => "within the last",
            Op::OlderThanDays => "longer ago than",
            Op::Never => "never",
            Op::Before => "is before",
            Op::After => "is after",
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

    /// Operators whose value is a number of days rather than a calendar date.
    pub fn is_relative(self) -> bool {
        matches!(self, Op::WithinDays | Op::OlderThanDays)
    }

    /// Text after the value box ("days" in "within the last [30] days").
    pub fn suffix(self) -> Option<&'static str> {
        match self {
            Op::WithinDays => Some("days"),
            Op::OlderThanDays => Some("days ago"),
            _ => None,
        }
    }
}

// ----- calendar -----------------------------------------------------------------------------

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        _ => 28,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    ((yoe + era * 400 + i64::from(m <= 2)) as i32, m as u32, d as u32)
}

/// Unix seconds at 00:00 UTC of a calendar date; `None` for impossible dates.
pub fn civil_ts(y: i32, m: u32, d: u32) -> Option<i64> {
    ((1..=12).contains(&m) && d >= 1 && d <= days_in_month(y, m)).then(|| days_from_civil(y, m, d) * DAY)
}

/// `YYYY-MM-DD` for a unix timestamp.
pub fn format_date(ts: i64) -> String {
    let (y, m, d) = civil_from_days(ts.div_euclid(DAY));
    format!("{y:04}-{m:02}-{d:02}")
}

/// The period a typed date names, as `[start, end)` unix seconds: a day, a month or a year.
fn date_span(s: &str) -> Option<(i64, i64)> {
    let parts: Vec<&str> = s.trim().split(['-', '/', '.']).map(str::trim).collect();
    if parts.len() > 3 || parts.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) || parts[0].len() != 4 {
        return None;
    }
    let y: i32 = parts[0].parse().ok().filter(|y| (1800..=2300).contains(y))?;
    let part = |i: usize| -> Option<u32> { parts[i].parse().ok() };
    match parts.len() {
        1 => Some((civil_ts(y, 1, 1)?, civil_ts(y + 1, 1, 1)?)),
        2 => {
            let m = part(1)?;
            let start = civil_ts(y, m, 1)?;
            Some((start, start + i64::from(days_in_month(y, m)) * DAY))
        }
        _ => {
            let start = civil_ts(y, part(1)?, part(2)?)?;
            Some((start, start + DAY))
        }
    }
}

fn num(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

// ----- derived facts ------------------------------------------------------------------------

/// Completion status: a tag the user set (Completed, Backlog, Dropped) wins, otherwise it is
/// worked out from play history.
pub fn status_of(r: &GameRow, now: i64) -> &'static str {
    let has = |names: &[&str]| r.tags.iter().any(|t| names.iter().any(|n| t.eq_ignore_ascii_case(n)));
    if has(&["completed", "complete", "beaten", "finished"]) {
        "Completed"
    } else if has(&["dropped", "abandoned"]) {
        "Dropped"
    } else if has(&["backlog", "wishlist", "to play"]) {
        "Backlog"
    } else if r.playtime_secs == 0 && r.last_played.is_none() {
        "Unplayed"
    } else if r.last_played.is_some_and(|lp| now - lp <= PLAYING_DAYS * DAY) {
        "Playing"
    } else {
        "Played"
    }
}

/// Release date for rules: the exact date when known, else the first day of the release year.
fn release_ts(r: &GameRow) -> Option<i64> {
    r.extra.release_ts.or_else(|| r.year.and_then(|y| civil_ts(y, 1, 1)))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub field: Field,
    pub op: Op,
    /// Text, a comma-separated list (lists), a number, or a date (see the module docs).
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
            if was != field.kind() || matches!(field.kind(), FieldKind::List | FieldKind::Date) {
                self.value.clear();
                self.value2.clear();
            }
        }
    }

    pub fn set_op(&mut self, op: Op) {
        // A number of days and a calendar date are not interchangeable.
        if self.field.kind() == FieldKind::Date && self.op.is_relative() != op.is_relative() {
            self.value.clear();
            self.value2.clear();
        }
        self.op = op;
    }

    fn arg_ok(&self, s: &str) -> bool {
        match self.field.kind() {
            FieldKind::Number => num(s).is_some(),
            FieldKind::Date if self.op.is_relative() => num(s).is_some_and(|n| n >= 0.0),
            FieldKind::Date => date_span(s).is_some(),
            _ => !s.trim().is_empty(),
        }
    }

    /// Rules that still need a value are skipped when matching.
    pub fn is_complete(&self) -> bool {
        match self.op.arity() {
            0 => true,
            1 => self.arg_ok(&self.value),
            _ => self.arg_ok(&self.value) && self.arg_ok(&self.value2),
        }
    }

    /// Why a typed value is not usable yet; `None` for empty boxes and valid values.
    pub fn problem(&self) -> Option<&'static str> {
        let bad = |s: &str| !s.trim().is_empty() && !self.arg_ok(s);
        let any = bad(&self.value) || (self.op.arity() == 2 && bad(&self.value2));
        any.then_some(match self.field.kind() {
            FieldKind::Date if self.op.is_relative() => "Enter a number of days",
            FieldKind::Date => "Use a date like 2024-05-17, 2024-05 or 2024",
            _ => "Enter a number",
        })
    }

    /// Quick values offered under a number or relative-date box.
    pub fn presets(&self) -> &'static [&'static str] {
        match self.field {
            Field::Rating => &["60", "75", "85", "90"],
            Field::Playtime | Field::FileSize => &["1", "10", "50", "100"],
            Field::LastPlayed | Field::ReleaseDate | Field::AddedDate if self.op.is_relative() => &["7", "30", "90", "365"],
            _ => &[],
        }
    }

    /// Convert an old "Release year" rule into a release date rule (no-op for other rules).
    pub fn upgrade_legacy(&mut self) {
        if self.field != Field::ReleaseYear {
            return;
        }
        let year = |s: &str| num(s).filter(|n| n.fract() == 0.0).map(|n| n as i32);
        let (op, a, b) = match (self.op, year(&self.value), year(&self.value2)) {
            (Op::Eq, Some(a), _) => (Op::Between, a, Some(a)),
            (Op::Gt, Some(a), _) => (Op::After, a, None),
            (Op::Ge, Some(a), _) => (Op::After, a - 1, None),
            (Op::Lt, Some(a), _) => (Op::Before, a, None),
            (Op::Le, Some(a), _) => (Op::Before, a + 1, None),
            (Op::Between, Some(a), Some(b)) => (Op::Between, a, Some(b)),
            _ => return,
        };
        self.field = Field::ReleaseDate;
        self.op = op;
        self.value = a.to_string();
        self.value2 = b.map(|b| b.to_string()).unwrap_or_default();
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

    /// The rule as a phrase ("Release date is between 2010 and 2015"). `label` turns a list
    /// token into display text (collection ids into names).
    pub fn describe_with(&self, label: &dyn Fn(Field, &str) -> String) -> String {
        let f = self.field.label();
        let value = |s: &str| -> String {
            match self.field.kind() {
                FieldKind::List => split_list(s).iter().map(|t| label(self.field, t)).collect::<Vec<_>>().join(", "),
                _ => s.trim().to_string(),
            }
        };
        let unit = |s: String| match (self.op.suffix(), self.field.unit()) {
            (Some(x), _) | (None, Some(x)) => format!("{s} {x}"),
            _ => s,
        };
        match self.op.arity() {
            0 if self.field.kind() == FieldKind::Bool => format!("{f}: {}", self.op.label()),
            0 => format!("{f} {}", self.field.op_label(self.op)),
            1 => format!("{f} {} {}", self.field.op_label(self.op), unit(value(&self.value))),
            _ => format!("{f} {} {} and {}", self.field.op_label(self.op), value(&self.value), unit(value(&self.value2))),
        }
    }

    pub fn describe(&self) -> String {
        self.describe_with(&|_, t| t.to_string())
    }

    /// The lowercase values the game has for a text or list field.
    fn haystack(&self, s: &Subject) -> Vec<String> {
        let r = s.row;
        let x = &r.extra;
        let lower = |v: &[String]| v.iter().map(|t| t.to_lowercase()).collect::<Vec<_>>();
        let one = |v: &Option<String>| v.iter().map(|t| t.to_lowercase()).collect::<Vec<_>>();
        match self.field {
            Field::Title => vec![r.title.to_lowercase()],
            Field::Series => one(&x.series),
            Field::Developer => lower(&x.developers),
            Field::Publisher => lower(&x.publishers),
            Field::Tag => lower(&r.tags),
            Field::Genre => lower(&r.genres),
            Field::Theme => lower(&x.themes),
            Field::Feature => lower(&x.features),
            Field::AgeRating => one(&x.age_rating),
            Field::Store => lower(&r.providers),
            Field::Platform => lower(&x.platforms),
            Field::Collection => s.collections.iter().map(|c| c.to_string()).collect(),
            Field::Status => vec![status_of(r, s.now).to_lowercase()],
            _ => vec![],
        }
    }

    pub fn matches(&self, s: &Subject) -> bool {
        let r = s.row;
        match self.field.kind() {
            FieldKind::Text => text_match(self.op, &self.value.trim().to_lowercase(), &self.haystack(s)),
            FieldKind::List => list_match(self.op, &self.tokens(), &self.haystack(s)),
            FieldKind::Bool => bool_match(
                self.op,
                match self.field {
                    Field::Installed => r.installed,
                    Field::Favorite => r.tags.iter().any(|t| t.eq_ignore_ascii_case(FAVORITE_TAG)),
                    Field::Hidden => r.hidden,
                    _ => r.playtime_secs > 0 || r.last_played.is_some(),
                },
            ),
            FieldKind::Number => {
                let have = match self.field {
                    Field::Playtime => Some(r.playtime_secs as f64 / 3600.0),
                    Field::Rating => r.rating.map(f64::from),
                    Field::FileSize => r.extra.size_bytes.map(|b| b as f64 / 1e9),
                    _ => r.year.map(f64::from),
                };
                num_match(self.op, have, &self.value, &self.value2)
            }
            FieldKind::Date => {
                let have = match self.field {
                    Field::ReleaseDate => release_ts(r),
                    Field::AddedDate => r.extra.added_at,
                    _ => r.last_played,
                };
                date_match(self.op, have, &self.value, &self.value2, s.now)
            }
        }
    }
}

fn split_list(s: &str) -> Vec<String> {
    s.split(',').map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty()).collect()
}

/// Text rules look at every value the game has; "does not contain" needs all of them to pass.
fn text_match(op: Op, v: &str, have: &[String]) -> bool {
    match op {
        Op::Contains => have.iter().any(|t| t.contains(v)),
        Op::NotContains => !have.iter().any(|t| t.contains(v)),
        Op::Is => have.iter().any(|t| t == v),
        Op::IsNot => !have.iter().any(|t| t == v),
        Op::StartsWith => have.iter().any(|t| t.starts_with(v)),
        _ => false,
    }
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

/// Games without a date match only "never" / "is unknown".
fn date_match(op: Op, have: Option<i64>, a: &str, b: &str, now: i64) -> bool {
    let Some(h) = have else { return op == Op::Never };
    let days = |s: &str| num(s).map(|n| (n * DAY as f64) as i64);
    match op {
        Op::Never => false,
        Op::WithinDays => days(a).is_some_and(|d| h <= now && now - h <= d),
        Op::OlderThanDays => days(a).is_some_and(|d| now - h > d),
        Op::Before => date_span(a).is_some_and(|(start, _)| h < start),
        Op::After => date_span(a).is_some_and(|(_, end)| h >= end),
        Op::Between => match (date_span(a), date_span(b)) {
            (Some(x), Some(y)) => h >= x.0.min(y.0) && h < x.1.max(y.1),
            _ => false,
        },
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

    /// Nesting depth below this set (0 for a set without groups).
    pub fn depth(&self) -> usize {
        self.nodes.iter().map(|n| if let Node::Group(g) = n { 1 + g.depth() } else { 0 }).max().unwrap_or(0)
    }

    /// Run `f` on every rule, including those in nested groups.
    pub fn for_each_rule(&mut self, f: &mut dyn FnMut(&mut Rule)) {
        for n in &mut self.nodes {
            match n {
                Node::Rule(r) => f(r),
                Node::Group(g) => g.for_each_rule(f),
            }
        }
    }

    /// Rewrite rules saved by older versions (release year) into their current form.
    pub fn upgrade_legacy(&mut self) {
        self.for_each_rule(&mut |r| r.upgrade_legacy());
    }

    /// The rules as a sentence: "Installed: yes and (Tag is any of cozy or ...)".
    pub fn describe_with(&self, label: &dyn Fn(Field, &str) -> String) -> String {
        let parts: Vec<String> = self
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Rule(r) => r.is_complete().then(|| r.describe_with(label)),
                Node::Group(g) => (g.active_rules() > 0).then(|| {
                    let d = g.describe_with(label);
                    if g.active_rules() > 1 { format!("({d})") } else { d }
                }),
            })
            .collect();
        if parts.is_empty() {
            return "every game".into();
        }
        parts.join(if self.mode == Mode::All { " and " } else { " or " })
    }

    pub fn describe(&self) -> String {
        self.describe_with(&|_, t| t.to_string())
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
    /// One of [`ICONS`] (or any short glyph) shown next to the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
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
        SmartCollection { id, name: name.into(), rules: RuleSet { mode: Mode::All, nodes: vec![Node::Rule(r)] }, icon: None }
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

/// Studio and series names already in the library that match what was typed, most common
/// first. Used for the suggestion chips under a text rule.
pub fn suggest(rows: &[GameRow], field: Field, typed: &str, limit: usize) -> Vec<String> {
    let mut count: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for r in rows {
        let names: Vec<&String> = match field {
            Field::Developer => r.extra.developers.iter().collect(),
            Field::Publisher => r.extra.publishers.iter().collect(),
            Field::Series => r.extra.series.iter().collect(),
            _ => vec![],
        };
        for n in names.into_iter().filter(|n| !n.trim().is_empty()) {
            count.entry(n.to_lowercase()).or_insert_with(|| (n.clone(), 0)).1 += 1;
        }
    }
    let typed = typed.trim().to_lowercase();
    let mut v: Vec<(String, usize)> = count.into_iter().filter(|(k, _)| *k != typed && k.contains(&typed)).map(|(_, v)| v).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    v.into_iter().take(limit).map(|(n, _)| n).collect()
}

/// One-click starting points for an empty collection: (label, rule).
pub fn starters() -> Vec<(&'static str, Rule)> {
    let rule = |field, op, value: &str| Rule { field, op, value: value.into(), value2: String::new() };
    vec![
        ("Installed", rule(Field::Installed, Op::IsTrue, "")),
        ("Never played", rule(Field::Played, Op::IsFalse, "")),
        ("Played this month", rule(Field::LastPlayed, Op::WithinDays, "30")),
        ("Highly rated", rule(Field::Rating, Op::Ge, "85")),
        ("Added recently", rule(Field::AddedDate, Op::WithinDays, "30")),
        ("Big installs", rule(Field::FileSize, Op::Ge, "50")),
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
            extra: Default::default(),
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
        let sc = SmartCollection { id: 1000, name: "Backlog".into(), rules: RuleSet { mode: Mode::All, nodes: vec![Node::Rule(rule(Field::Tag, Op::AnyOf, "a,b")), Node::Group(RuleSet::new(Mode::Any))] }, icon: Some("\u{2605}".into()) };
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
        let smart = vec![SmartCollection { id: 1000, name: "x".into(), rules: RuleSet { mode: Mode::All, nodes: vec![Node::Rule(rule(Field::Collection, Op::AnyOf, "5"))] }, icon: None }];
        assert_eq!(ids(filter_scope(rows, &Scope::Smart(1000), &smart, &mem, NOW)), ["b"]);
    }

    fn on(y: i32, m: u32, d: u32) -> i64 {
        civil_ts(y, m, d).unwrap()
    }

    #[test]
    fn calendar_round_trips() {
        assert_eq!(on(1970, 1, 1), 0);
        assert_eq!(on(2000, 3, 1) - on(2000, 2, 28), 2 * DAY, "2000 is a leap year");
        assert_eq!(on(1900, 3, 1) - on(1900, 2, 28), DAY, "1900 is not");
        for ts in [0, on(2023, 11, 8), on(2024, 2, 29), on(1993, 12, 31)] {
            let d = format_date(ts);
            let p: Vec<u32> = d.split('-').map(|x| x.parse().unwrap()).collect();
            assert_eq!(on(p[0] as i32, p[1], p[2]), ts, "{d}");
        }
        assert!(civil_ts(2023, 2, 29).is_none() && civil_ts(2023, 13, 1).is_none());
        assert_eq!(date_span("2024"), Some((on(2024, 1, 1), on(2025, 1, 1))));
        assert_eq!(date_span("2024-02"), Some((on(2024, 2, 1), on(2024, 3, 1))));
        assert_eq!(date_span("2024/02/29"), Some((on(2024, 2, 29), on(2024, 3, 1))));
        for bad in ["", "24", "2024-13", "2023-02-29", "soon", "2024-1-1-1", "-2024"] {
            assert!(date_span(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn release_date_operators() {
        let mut g = row("a", "A");
        g.extra.release_ts = Some(on(2015, 5, 19));
        assert!(check(&rule(Field::ReleaseDate, Op::Before, "2016"), &g, &[]));
        assert!(!check(&rule(Field::ReleaseDate, Op::Before, "2015-05-19"), &g, &[]));
        assert!(check(&rule(Field::ReleaseDate, Op::After, "2015-05-18"), &g, &[]));
        assert!(!check(&rule(Field::ReleaseDate, Op::After, "2015"), &g, &[]), "after a year means from the next January");
        let mut b = rule(Field::ReleaseDate, Op::Between, "2015-05");
        b.value2 = "2015-06".into();
        assert!(check(&b, &g, &[]));
        b.value = "2015-06-01".into();
        b.value2 = "2014".into();
        assert!(check(&b, &g, &[]), "bounds in any order, whole periods");
        b.value = "2015-05-20".into();
        b.value2 = "2015-05-20".into();
        assert!(!check(&b, &g, &[]));
        // Only the year is known: it counts as January 1st.
        let mut y = row("b", "B");
        y.year = Some(2019);
        assert!(check(&rule(Field::ReleaseDate, Op::After, "2018"), &y, &[]));
        assert!(!check(&rule(Field::ReleaseDate, Op::After, "2019"), &y, &[]));
        // Relative windows ignore future releases; unknown dates only match "is unknown".
        let mut up = row("c", "C");
        up.extra.release_ts = Some(NOW + 10 * DAY);
        assert!(!check(&rule(Field::ReleaseDate, Op::WithinDays, "30"), &up, &[]));
        g.extra.release_ts = Some(NOW - 20 * DAY);
        assert!(check(&rule(Field::ReleaseDate, Op::WithinDays, "30"), &g, &[]));
        let unknown = row("d", "D");
        assert!(check(&rule(Field::ReleaseDate, Op::Never, ""), &unknown, &[]));
        assert!(!check(&rule(Field::ReleaseDate, Op::Before, "2100"), &unknown, &[]));
    }

    #[test]
    fn added_size_and_status() {
        let mut g = row("a", "A");
        g.extra.added_at = Some(NOW - 3 * DAY);
        g.extra.size_bytes = Some(60_000_000_000);
        assert!(check(&rule(Field::AddedDate, Op::WithinDays, "7"), &g, &[]));
        assert!(!check(&rule(Field::AddedDate, Op::OlderThanDays, "7"), &g, &[]));
        assert!(check(&rule(Field::FileSize, Op::Ge, "50"), &g, &[]));
        assert!(!check(&rule(Field::FileSize, Op::Lt, "50"), &g, &[]));
        assert!(!check(&rule(Field::FileSize, Op::Gt, "1"), &row("b", "B"), &[]), "unknown size never matches");

        assert_eq!(status_of(&g, NOW), "Unplayed");
        g.playtime_secs = 3600;
        g.last_played = Some(NOW - 2 * DAY);
        assert_eq!(status_of(&g, NOW), "Playing");
        g.last_played = Some(NOW - 60 * DAY);
        assert_eq!(status_of(&g, NOW), "Played");
        g.tags = vec!["Completed".into()];
        assert_eq!(status_of(&g, NOW), "Completed");
        assert!(check(&rule(Field::Status, Op::AnyOf, "completed, dropped"), &g, &[]));
        assert!(check(&rule(Field::Status, Op::NoneOf, "backlog"), &g, &[]));
        assert!(STATUSES.contains(&status_of(&g, NOW)));
    }

    #[test]
    fn people_series_and_classification() {
        let mut g = row("a", "Hades");
        g.extra.developers = vec!["Supergiant Games".into()];
        g.extra.publishers = vec!["Supergiant Games".into(), "Annapurna".into()];
        g.extra.series = Some("Underworld".into());
        g.extra.platforms = vec!["Windows".into(), "Switch".into()];
        g.extra.themes = vec!["Fantasy".into()];
        g.extra.features = vec!["Controller support".into(), "Single-player".into()];
        g.extra.age_rating = Some("Teen".into());
        assert!(check(&rule(Field::Developer, Op::Contains, "supergiant"), &g, &[]));
        assert!(check(&rule(Field::Publisher, Op::Is, "annapurna"), &g, &[]));
        assert!(!check(&rule(Field::Publisher, Op::NotContains, "annapurna"), &g, &[]));
        assert!(check(&rule(Field::Developer, Op::IsNot, "valve"), &g, &[]));
        assert!(check(&rule(Field::Series, Op::StartsWith, "under"), &g, &[]));
        assert!(check(&rule(Field::Platform, Op::AllOf, "windows, switch"), &g, &[]));
        assert!(check(&rule(Field::Theme, Op::AnyOf, "fantasy"), &g, &[]));
        assert!(check(&rule(Field::Feature, Op::AnyOf, "co-op, controller support"), &g, &[]));
        assert!(check(&rule(Field::AgeRating, Op::AnyOf, "teen, mature 17+"), &g, &[]));
        assert!(!check(&rule(Field::AgeRating, Op::AnyOf, "everyone"), &g, &[]));
        // Missing data: "contains" fails, "does not contain" passes.
        let none = row("b", "B");
        assert!(!check(&rule(Field::Series, Op::Contains, "x"), &none, &[]));
        assert!(check(&rule(Field::Series, Op::NotContains, "x"), &none, &[]));
        assert!(check(&rule(Field::AgeRating, Op::NoneOf, "teen"), &none, &[]));
    }

    #[test]
    fn completeness_and_problems() {
        assert!(!rule(Field::ReleaseDate, Op::Before, "2024-13").is_complete());
        assert_eq!(rule(Field::ReleaseDate, Op::Before, "2024-13").problem(), Some("Use a date like 2024-05-17, 2024-05 or 2024"));
        assert!(rule(Field::ReleaseDate, Op::Before, "2024-05").is_complete());
        assert!(rule(Field::AddedDate, Op::WithinDays, "30").is_complete());
        assert_eq!(rule(Field::AddedDate, Op::WithinDays, "2024-01-01").problem(), Some("Enter a number of days"));
        assert!(!rule(Field::AddedDate, Op::WithinDays, "-3").is_complete());
        assert_eq!(rule(Field::Rating, Op::Gt, "").problem(), None, "an empty box is not an error yet");
        assert_eq!(rule(Field::FileSize, Op::Gt, "big").problem(), Some("Enter a number"));
        let mut b = rule(Field::ReleaseDate, Op::Between, "2010");
        assert!(!b.is_complete());
        b.value2 = "2012".into();
        assert!(b.is_complete());
        assert!(rule(Field::Developer, Op::Contains, "x").is_complete() && !rule(Field::Developer, Op::Contains, " ").is_complete());
    }

    #[test]
    fn switching_between_relative_and_absolute_dates_clears_the_value() {
        let mut r = rule(Field::LastPlayed, Op::WithinDays, "30");
        r.set_op(Op::OlderThanDays);
        assert_eq!(r.value, "30");
        r.set_op(Op::Before);
        assert!(r.value.is_empty());
        r.value = "2020".into();
        r.set_op(Op::After);
        assert_eq!(r.value, "2020");
        r.set_field(Field::AddedDate);
        assert!(r.value.is_empty(), "dates differ per field, so the value resets");
    }

    #[test]
    fn legacy_release_year_rules_upgrade() {
        let mut g = row("a", "A");
        g.year = Some(2019);
        let cases = [
            (Op::Eq, "2019", true),
            (Op::Eq, "2018", false),
            (Op::Gt, "2018", true),
            (Op::Gt, "2019", false),
            (Op::Ge, "2019", true),
            (Op::Ge, "2020", false),
            (Op::Lt, "2020", true),
            (Op::Lt, "2019", false),
            (Op::Le, "2019", true),
            (Op::Le, "2018", false),
        ];
        for (op, a, want) in cases {
            let mut r = rule(Field::ReleaseYear, op, a);
            assert_eq!(check(&r, &g, &[]), want, "{op:?} {a} legacy");
            r.upgrade_legacy();
            assert_eq!(r.field, Field::ReleaseDate, "{op:?} {a}");
            assert_eq!(check(&r, &g, &[]), want, "{op:?} {a} upgraded");
        }
        for (a, b, want) in [("2021", "2015", true), ("2020", "2021", false)] {
            let mut r = rule(Field::ReleaseYear, Op::Between, a);
            r.value2 = b.into();
            assert_eq!(check(&r, &g, &[]), want);
            r.upgrade_legacy();
            assert_eq!(check(&r, &g, &[]), want);
        }
        // Rules that cannot be converted stay as they were.
        let mut ne = rule(Field::ReleaseYear, Op::Ne, "2019");
        ne.upgrade_legacy();
        assert_eq!(ne.field, Field::ReleaseYear);
        let mut set = RuleSet { mode: Mode::All, nodes: vec![Node::Group(RuleSet { mode: Mode::Any, nodes: vec![Node::Rule(rule(Field::ReleaseYear, Op::Eq, "2001"))] })] };
        set.upgrade_legacy();
        assert!(matches!(set.node_mut(&[0, 0]), Some(Node::Rule(r)) if r.field == Field::ReleaseDate));
        // Saved JSON from before still loads.
        let r: Rule = serde_json::from_str(r#"{"field":"ReleaseYear","op":"Ge","value":"2015"}"#).unwrap();
        assert_eq!(r.field, Field::ReleaseYear);
    }

    #[test]
    fn every_field_is_in_a_group_and_has_sane_metadata() {
        let grouped: Vec<Field> = Field::GROUPS.iter().flat_map(|(_, f)| f.iter().copied()).collect();
        assert_eq!(grouped.len(), Field::ALL.len());
        for f in Field::ALL {
            assert!(grouped.contains(&f), "{f:?} missing from GROUPS");
            assert_ne!(f, Field::ReleaseYear);
            assert!(!f.label().is_empty());
            assert!(!f.ops().is_empty());
            assert!(Rule::new(f).describe().starts_with(f.label()));
        }
        assert!(Field::AgeRating.kind() == FieldKind::List && AGE_RATINGS.len() == 5);
    }

    #[test]
    fn describe_reads_like_a_sentence() {
        let mut b = rule(Field::ReleaseDate, Op::Between, "2010");
        b.value2 = "2015".into();
        assert_eq!(b.describe(), "Release date is between 2010 and 2015");
        assert_eq!(rule(Field::LastPlayed, Op::WithinDays, "30").describe(), "Last played within the last 30 days");
        assert_eq!(rule(Field::FileSize, Op::Ge, "50").describe(), "File size is at least 50 GB");
        assert_eq!(rule(Field::Installed, Op::IsFalse, "").describe(), "Installed: no");
        assert_eq!(rule(Field::LastPlayed, Op::Never, "").describe(), "Last played never");
        let set = RuleSet {
            mode: Mode::All,
            nodes: vec![
                Node::Rule(rule(Field::Installed, Op::IsTrue, "")),
                Node::Rule(rule(Field::Title, Op::Contains, "")),
                Node::Group(RuleSet { mode: Mode::Any, nodes: vec![Node::Rule(rule(Field::Tag, Op::AnyOf, "cozy")), Node::Rule(rule(Field::Developer, Op::Is, "Valve"))] }),
            ],
        };
        assert_eq!(set.describe(), "Installed: yes and (Tag is any of cozy or Developer is Valve)");
        assert_eq!(RuleSet::default().describe(), "every game");
        assert_eq!(set.depth(), 1);
        let named = rule(Field::Collection, Op::AnyOf, "3").describe_with(&|_, t| format!("#{t}!"));
        assert_eq!(named, "Collection is any of #3!");
    }

    #[test]
    fn suggestions_rank_by_use_and_follow_the_text() {
        let mut rows = Vec::new();
        for (i, dev) in ["Valve", "Valve", "Supergiant Games", "valve", "Annapurna"].iter().enumerate() {
            let mut g = row(&i.to_string(), "G");
            g.extra.developers = vec![dev.to_string()];
            rows.push(g);
        }
        assert_eq!(suggest(&rows, Field::Developer, "", 2), ["Valve", "Annapurna"]);
        assert_eq!(suggest(&rows, Field::Developer, "GIANT", 5), ["Supergiant Games"]);
        assert!(suggest(&rows, Field::Developer, "valve", 5).is_empty(), "an exact match needs no suggestion");
        assert!(suggest(&rows, Field::Series, "", 5).is_empty());
        assert!(suggest(&rows, Field::Title, "", 5).is_empty());
    }

    #[test]
    fn starters_are_complete_rules() {
        for (label, r) in starters() {
            assert!(r.is_complete(), "{label}");
            assert!(r.field.ops().contains(&r.op));
        }
    }

    #[test]
    fn icon_is_optional_in_saved_data() {
        let old = r#"[{"id":1000,"name":"Old","rules":{"mode":"All","nodes":[]}}]"#;
        let v: Vec<SmartCollection> = serde_json::from_str(old).unwrap();
        assert_eq!(v[0].icon, None);
        assert!(!serde_json::to_string(&v).unwrap().contains("icon"));
        assert!(ICONS.iter().all(|i| !i.is_empty()));
    }
}
