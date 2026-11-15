//! Store presentation data: display name, two-letter code and initial per provider id.
//!
//! Data-driven: add a row to [`STORES`] for a new provider. Unknown ids fall back to a
//! label and code derived from the id itself, so a new provider never shows "??".

use std::borrow::Cow;

use gpui::{AnyElement, FontWeight, IntoElement, ParentElement, SharedString, Styled, div};

use crate::style::{FONT_MONO, Theme, rgb_hsla};

#[derive(Clone, Copy, Debug)]
pub struct StoreInfo {
    pub id: &'static str,
    pub name: &'static str,
    /// Two-letter code shown on cover chips.
    pub code: &'static str,
    /// Initial(s) shown in the icon tile.
    pub init: &'static str,
}

/// Every provider id in gl-providers (plus a few planned stores), in display order.
pub static STORES: &[StoreInfo] = &[
    StoreInfo { id: "steam", name: "Steam", code: "ST", init: "S" },
    StoreInfo { id: "itch", name: "itch.io", code: "IT", init: "i" },
    StoreInfo { id: "xbox", name: "Xbox", code: "XB", init: "X" },
    StoreInfo { id: "gog", name: "GOG", code: "GG", init: "G" },
    StoreInfo { id: "epic", name: "Epic Games", code: "EP", init: "E" },
    StoreInfo { id: "humble", name: "Humble Bundle", code: "HB", init: "H" },
    StoreInfo { id: "ea", name: "EA app", code: "EA", init: "EA" },
    StoreInfo { id: "ubisoft", name: "Ubisoft Connect", code: "UB", init: "U" },
    StoreInfo { id: "battlenet", name: "Battle.net", code: "BN", init: "B" },
    StoreInfo { id: "amazon", name: "Amazon Games", code: "AM", init: "A" },
    StoreInfo { id: "manual", name: "Manual", code: "MN", init: "M" },
    StoreInfo { id: "emu", name: "Emulators", code: "EM", init: "Em" },
];

pub fn store_info(id: &str) -> Option<&'static StoreInfo> {
    STORES.iter().find(|s| s.id.eq_ignore_ascii_case(id))
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Display name. Unknown ids show the id capitalised ("Other" for an empty id).
pub fn store_name(id: &str) -> Cow<'static, str> {
    match store_info(id) {
        Some(s) => Cow::Borrowed(s.name),
        None if id.is_empty() => Cow::Borrowed("Other"),
        None => Cow::Owned(capitalize(id)),
    }
}

/// Short code: the table value, else the first two letters or digits of the id, uppercased.
pub fn store_code(id: &str) -> Cow<'static, str> {
    match store_info(id) {
        Some(s) => Cow::Borrowed(s.code),
        None => {
            let c: String = id.chars().filter(|c| c.is_alphanumeric()).take(2).flat_map(char::to_uppercase).collect();
            if c.is_empty() { Cow::Borrowed("??") } else { Cow::Owned(c) }
        }
    }
}

pub fn store_initial(id: &str) -> Cow<'static, str> {
    match store_info(id) {
        Some(s) => Cow::Borrowed(s.init),
        None => Cow::Owned(id.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into())),
    }
}

/// How the store badges on game covers look (`theme.badge_style`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BadgeStyle {
    /// Two-letter store code ("ST", "GG").
    #[default]
    Code,
    /// One-letter store initial.
    Initial,
    /// A small unlabelled square per store.
    Dot,
    /// No store badges.
    Hidden,
}

impl BadgeStyle {
    pub const ALL: [BadgeStyle; 4] = [Self::Code, Self::Initial, Self::Dot, Self::Hidden];

    pub fn id(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Initial => "initial",
            Self::Dot => "dot",
            Self::Hidden => "hidden",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|b| b.id() == id).unwrap_or_default()
    }

    /// Text for the badge of store `provider`: `Some("")` is an unlabelled dot, `None` draws nothing.
    pub fn label(self, provider: &str) -> Option<String> {
        match self {
            Self::Code => Some(store_code(provider).into_owned()),
            Self::Initial => Some(store_initial(provider).into_owned()),
            Self::Dot => Some(String::new()),
            Self::Hidden => None,
        }
    }
}

/// Health of a linked account, for the dot colour and the status line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountHealth {
    Ok,
    Pending,
    Error,
}

/// (health, status text) for a linked account row. Errors win over a stale last-sync time.
pub fn account_status(a: &crate::backend::LinkedAccountInfo, now: i64) -> (AccountHealth, String) {
    if let Some(e) = &a.error {
        let when = a.last_sync.map(|t| format!(" Last good sync {}.", crate::backend::fmt_ago(Some(t), now))).unwrap_or_default();
        return (AccountHealth::Error, format!("{e}{when}"));
    }
    match a.last_sync {
        None => (AccountHealth::Pending, "Waiting for the first sync".to_string()),
        Some(t) => {
            let n = if a.games == 1 { "1 game".to_string() } else { format!("{} games", a.games) };
            (AccountHealth::Ok, format!("{n}  /  synced {}", crate::backend::fmt_ago(Some(t), now)))
        }
    }
}

/// Values for the link form in field order; `Err` names the first required field left empty.
pub fn collect_link_fields(method: &crate::backend::LinkMethod, values: &[String]) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut out = std::collections::BTreeMap::new();
    for (i, f) in method.fields.iter().enumerate() {
        let v = values.get(i).map(|s| s.trim()).unwrap_or("");
        if v.is_empty() {
            return Err(format!("Enter {}", f.label.to_lowercase()));
        }
        out.insert(f.key.clone(), v.to_string());
    }
    Ok(out)
}

/// Square icon tile with the store initial (placeholder until brand logos are supplied).
pub fn store_icon(id: &str, size: f32, t: &Theme) -> AnyElement {
    div()
        .w(t.s(size))
        .h(t.s(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .bg(t.surface2_hsla())
        .border_1()
        .border_color(t.border_strong)
        .text_color(rgb_hsla(t.accent_rgb, 1.0))
        .font_family(FONT_MONO)
        .font_weight(FontWeight::BOLD)
        .text_size(t.s(size * 0.42))
        .child(SharedString::from(store_initial(id).into_owned()))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_provider_id_has_an_entry() {
        for id in ["steam", "epic", "gog", "itch", "xbox", "amazon", "ubisoft", "ea", "battlenet", "humble", "emu", "manual"] {
            assert!(store_info(id).is_some(), "{id}");
        }
        assert_eq!(store_code("steam"), "ST");
        assert_eq!(store_name("epic"), "Epic Games");
        assert_eq!(store_name("gog"), "GOG");
    }

    #[test]
    fn badge_styles_label_stores_and_the_default_is_the_old_code() {
        assert_eq!(BadgeStyle::default(), BadgeStyle::Code);
        assert_eq!(BadgeStyle::Code.label("steam").as_deref(), Some("ST"));
        assert_eq!(BadgeStyle::Initial.label("steam").as_deref(), Some("S"));
        assert_eq!(BadgeStyle::Initial.label("humble").as_deref(), Some("H"));
        assert_eq!(BadgeStyle::Dot.label("steam").as_deref(), Some(""), "a dot is an empty label");
        assert_eq!(BadgeStyle::Hidden.label("steam"), None);
        // Unknown stores still get something sensible, never "??" or a panic.
        assert_eq!(BadgeStyle::Code.label("fanatical").as_deref(), Some("FA"));
        assert_eq!(BadgeStyle::Initial.label("").as_deref(), Some("?"));
        for b in BadgeStyle::ALL {
            assert_eq!(BadgeStyle::from_id(b.id()), b);
        }
        assert_eq!(BadgeStyle::from_id("nope"), BadgeStyle::Code);
    }

    #[test]
    fn unknown_ids_fall_back_gracefully() {
        assert_eq!(store_name("fanatical"), "Fanatical");
        assert_eq!(store_code("fanatical"), "FA");
        assert_eq!(store_initial("fanatical"), "F");
        assert_eq!(store_name(""), "Other");
        assert_eq!(store_code(""), "??");
    }

    fn acct(last: Option<i64>, games: usize, error: Option<&str>) -> crate::backend::LinkedAccountInfo {
        crate::backend::LinkedAccountInfo { provider: "steam".into(), id: "1".into(), label: "Kev".into(), last_sync: last, games, error: error.map(str::to_string) }
    }

    #[test]
    fn account_status_lines() {
        assert_eq!(account_status(&acct(None, 0, None), 100).0, AccountHealth::Pending);
        let (h, s) = account_status(&acct(Some(0), 1, None), 7200);
        assert_eq!(h, AccountHealth::Ok);
        assert!(s.starts_with("1 game") && s.contains("2 h ago"), "{s}");
        let (h, s) = account_status(&acct(Some(0), 5, Some("Sign-in needed")), 7200);
        assert_eq!(h, AccountHealth::Error);
        assert!(s.starts_with("Sign-in needed") && s.contains("Last good sync"), "{s}");
        assert_eq!(account_status(&acct(None, 0, Some("bad")), 1).1, "bad");
    }

    #[test]
    fn link_fields_are_collected_and_validated() {
        let m = crate::backend::LinkMethod {
            provider: "steam".into(),
            fields: vec![
                crate::backend::LinkFieldInfo { key: "api_key".into(), label: "Web API key".into(), secret: true, help: String::new() },
                crate::backend::LinkFieldInfo { key: "account".into(), label: "Profile".into(), secret: false, help: String::new() },
            ],
            instructions: String::new(),
            auth_url: None,
            browser_sign_in: false,
        };
        let ok = collect_link_fields(&m, &[" K ".into(), "me".into()]).unwrap();
        assert_eq!(ok["api_key"], "K");
        assert_eq!(collect_link_fields(&m, &["K".into(), "  ".into()]).unwrap_err(), "Enter profile");
        assert!(collect_link_fields(&m, &[]).is_err());
    }

    #[test]
    fn codes_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for s in STORES {
            assert!(seen.insert(s.code), "{}", s.code);
        }
    }
}
