//! Library layout preferences: the order of the sidebar sections and of the shelves in shelf
//! view, plus which shelves are hidden. Pure helpers; the settings page and the library render
//! through them so the stored lists can be stale (a deleted collection, a section added later)
//! without breaking anything.

use serde_json::Value;

/// Sidebar sections the user can reorder, in their default order: (key, title). "All games" is
/// always first and is not listed.
pub const SIDEBAR_SECTIONS: [(&str, &str); 7] = [
    ("smart", "Smart collections"),
    ("collections", "Collections"),
    ("tags", "Tags"),
    ("status", "Status"),
    ("stores", "Stores"),
    ("platforms", "Platforms"),
    ("genres", "Genres"),
];

pub const KEY_SIDEBAR_SIDE: &str = "library.sidebar_side";
pub const KEY_SIDEBAR_ORDER: &str = "library.sidebar_order";
pub const KEY_SHELF_ORDER: &str = "library.shelf_order";
pub const KEY_SHELF_HIDDEN: &str = "library.shelf_hidden";

/// Id of the shelf for games that are in no collection.
pub const SHELF_LOOSE: &str = "loose";

pub fn shelf_collection(id: i64) -> String {
    format!("c:{id}")
}

pub fn shelf_smart(id: u64) -> String {
    format!("s:{id}")
}

/// A stored JSON array of strings (anything else reads as empty).
pub fn string_list(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// `stored` order applied to `defaults`: known entries in the stored order, then any default the
/// stored list lacks (new sections, new collections) in default order. Unknown entries and
/// repeats are dropped.
pub fn ordered(stored: &[String], defaults: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(defaults.len());
    for s in stored {
        if defaults.contains(s) && !out.contains(s) {
            out.push(s.clone());
        }
    }
    for d in defaults {
        if !out.contains(d) {
            out.push(d.clone());
        }
    }
    out
}

/// The sidebar section keys in the user's order.
pub fn sidebar_order(stored: &[String]) -> Vec<String> {
    let defaults: Vec<String> = SIDEBAR_SECTIONS.iter().map(|(k, _)| k.to_string()).collect();
    ordered(stored, &defaults)
}

/// Title of a sidebar section key.
pub fn sidebar_title(key: &str) -> &'static str {
    SIDEBAR_SECTIONS.iter().find(|(k, _)| *k == key).map(|(_, t)| *t).unwrap_or("")
}

/// Move the entry at `i` by `delta` places. False when it would leave the list.
pub fn move_by(list: &mut [String], i: usize, delta: isize) -> bool {
    let Some(j) = i.checked_add_signed(delta).filter(|j| *j < list.len() && i < list.len()) else { return false };
    list.swap(i, j);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn ordered_keeps_stored_order_and_appends_new() {
        let d = v(&["a", "b", "c", "d"]);
        assert_eq!(ordered(&[], &d), d);
        assert_eq!(ordered(&v(&["c", "a"]), &d), v(&["c", "a", "b", "d"]));
        // Unknown and repeated entries are dropped.
        assert_eq!(ordered(&v(&["zzz", "b", "b"]), &d), v(&["b", "a", "c", "d"]));
    }

    #[test]
    fn sidebar_order_always_lists_every_section() {
        let o = sidebar_order(&v(&["genres", "smart"]));
        assert_eq!(o.len(), SIDEBAR_SECTIONS.len());
        assert_eq!(&o[..2], &["genres", "smart"]);
        assert_eq!(sidebar_title("tags"), "Tags");
    }

    #[test]
    fn move_by_stays_in_bounds() {
        let mut l = v(&["a", "b", "c"]);
        assert!(!move_by(&mut l, 0, -1));
        assert!(!move_by(&mut l, 2, 1));
        assert!(move_by(&mut l, 0, 1));
        assert_eq!(l, v(&["b", "a", "c"]));
        assert!(!move_by(&mut l, 9, -1));
    }

    #[test]
    fn string_list_ignores_other_json() {
        assert_eq!(string_list(&json!(["a", 3, "b"])), v(&["a", "b"]));
        assert!(string_list(&json!("a")).is_empty());
        assert!(string_list(&Value::Null).is_empty());
    }
}
