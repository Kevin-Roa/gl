//! Game details from the public Steam store API (no key needed). Used when no IGDB proxy or keys
//! are configured, and to fill gaps (release date) when they are. Only the app id is sent.

use gl_core::Result;
use gl_metadata::{Http, HttpRequest};
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SteamInfo {
    pub summary: Option<String>,
    pub genres: Vec<String>,
    pub developers: Vec<String>,
    pub publishers: Vec<String>,
    /// As the store prints it, e.g. "Nov 8, 2023".
    pub release_date: Option<String>,
    pub release_year: Option<i32>,
    /// Metacritic score, 0..=100.
    pub rating: Option<f32>,
    /// Gameplay features worth filtering on ("Co-op", "Controller support", ...).
    pub features: Vec<String>,
    /// "Windows", "macOS", "Linux".
    pub platforms: Vec<String>,
    /// One of `gl_ui::rules::AGE_RATINGS`, from the store's required age.
    pub age_rating: Option<String>,
    /// Unix seconds of the release date.
    pub release_ts: Option<i64>,
}

pub(crate) fn url(appid: &str) -> String {
    format!("https://store.steampowered.com/api/appdetails?appids={appid}&l=english&filters=basic,genres,developers,publishers,release_date,metacritic,categories,platforms")
}

pub(crate) fn fetch(http: &dyn Http, appid: &str) -> Result<Option<SteamInfo>> {
    if appid.is_empty() || !appid.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(None);
    }
    let res = http.send(&HttpRequest::get(url(appid)))?.check("Steam store")?;
    Ok(parse_appdetails(&res.body, appid))
}

pub(crate) fn parse_appdetails(body: &[u8], appid: &str) -> Option<SteamInfo> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let entry = v.get(appid)?;
    if entry.get("success").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let d = entry.get("data")?;
    let text = |k: &str| d.get(k).and_then(Value::as_str).map(strip_html).filter(|s| !s.is_empty());
    let strings = |k: &str| -> Vec<String> {
        d.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
    };
    let genres = d
        .get("genres")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|g| g.get("description").and_then(Value::as_str)).map(str::to_string).collect())
        .unwrap_or_default();
    let release_date = d
        .get("release_date")
        .filter(|r| r.get("coming_soon").and_then(Value::as_bool) != Some(true))
        .and_then(|r| r.get("date"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let info = SteamInfo {
        summary: text("short_description"),
        genres,
        developers: strings("developers"),
        publishers: strings("publishers"),
        release_year: release_date.as_deref().and_then(parse_year),
        release_ts: release_date.as_deref().and_then(parse_date_ts),
        release_date,
        features: features(d),
        platforms: platforms(d),
        age_rating: d.get("required_age").and_then(|a| a.as_u64().or_else(|| a.as_str().and_then(|s| s.parse().ok()))).and_then(|a| crate::extras::age_from_years(a as u32)).map(str::to_string),
        rating: d.get("metacritic").and_then(|m| m.get("score")).and_then(Value::as_f64).map(|s| s as f32),
    };
    Some(info)
}

/// Store categories mapped onto a few stable feature names.
fn features(d: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in d.get("categories").and_then(Value::as_array).into_iter().flatten() {
        let Some(name) = c.get("description").and_then(Value::as_str) else { continue };
        let n = name.to_lowercase();
        let f = if n == "single-player" {
            "Single-player"
        } else if n.contains("co-op") {
            "Co-op"
        } else if n == "multi-player" || n.starts_with("online pvp") || n.starts_with("lan pvp") {
            "Multiplayer"
        } else if n.contains("controller support") {
            "Controller support"
        } else if n.contains("steam cloud") {
            "Cloud saves"
        } else if n.contains("remote play together") || n.contains("shared/split screen") {
            "Split screen"
        } else if n.starts_with("vr ") || n.contains("vr support") {
            "VR"
        } else {
            continue;
        };
        if !out.iter().any(|x| x == f) {
            out.push(f.to_string());
        }
    }
    out
}

fn platforms(d: &Value) -> Vec<String> {
    let p = d.get("platforms");
    [("windows", "Windows"), ("mac", "macOS"), ("linux", "Linux")]
        .iter()
        .filter(|(k, _)| p.and_then(|p| p.get(*k)).and_then(Value::as_bool) == Some(true))
        .map(|(_, n)| n.to_string())
        .collect()
}

/// Unix seconds of a store date like "Nov 8, 2023" or "16 Nov, 2004" (also "Nov 2023").
pub(crate) fn parse_date_ts(s: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let mut month = None;
    let mut day = None;
    let mut year = None;
    for t in s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()) {
        if let Ok(n) = t.parse::<i32>() {
            if t.len() == 4 {
                year = Some(n);
            } else if (1..=31).contains(&n) {
                day = Some(n as u32);
            }
        } else if t.len() >= 3
            && let Some(m) = MONTHS.iter().position(|m| t[..3].eq_ignore_ascii_case(m))
        {
            month = Some(m as u32 + 1);
        }
    }
    gl_ui::rules::civil_ts(year?, month?, day.unwrap_or(1))
}

/// First plausible four-digit year in a free-form date.
pub(crate) fn parse_year(s: &str) -> Option<i32> {
    s.split(|c: char| !c.is_ascii_digit())
        .filter(|t| t.len() == 4)
        .filter_map(|t| t.parse::<i32>().ok())
        .find(|y| (1970..=2100).contains(y))
}

/// Drop tags and decode the few entities the store emits.
pub(crate) fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{"220":{"success":true,"data":{
        "short_description":"Gordon Freeman <b>returns</b> &amp; fights.",
        "genres":[{"id":"1","description":"Action"},{"id":"2","description":"Shooter"}],
        "developers":["Valve"],"publishers":["Valve"],
        "release_date":{"coming_soon":false,"date":"16 Nov, 2004"},
        "required_age":"17",
        "categories":[{"id":2,"description":"Single-player"},{"id":1,"description":"Multi-player"},{"id":9,"description":"Co-op"},{"id":28,"description":"Full controller support"},{"id":22,"description":"Steam Achievements"}],
        "platforms":{"windows":true,"mac":false,"linux":true},
        "metacritic":{"score":96}}}}"#;

    #[test]
    fn parses_store_payload() {
        let i = parse_appdetails(SAMPLE.as_bytes(), "220").unwrap();
        assert_eq!(i.summary.as_deref(), Some("Gordon Freeman returns & fights."));
        assert_eq!(i.genres, vec!["Action", "Shooter"]);
        assert_eq!(i.developers, vec!["Valve"]);
        assert_eq!(i.release_date.as_deref(), Some("16 Nov, 2004"));
        assert_eq!(i.release_year, Some(2004));
        assert_eq!(i.rating, Some(96.0));
        assert_eq!(i.release_ts, Some(1_100_563_200));
        assert_eq!(i.features, vec!["Single-player", "Multiplayer", "Co-op", "Controller support"]);
        assert_eq!(i.platforms, vec!["Windows", "Linux"]);
        assert_eq!(i.age_rating.as_deref(), Some("Mature 17+"));
    }

    #[test]
    fn dates_in_store_formats() {
        let nov8 = gl_ui::rules::civil_ts(2023, 11, 8);
        assert_eq!(parse_date_ts("Nov 8, 2023"), nov8);
        assert_eq!(parse_date_ts("8 Nov, 2023"), nov8);
        assert_eq!(parse_date_ts("Nov 2023"), gl_ui::rules::civil_ts(2023, 11, 1));
        assert_eq!(parse_date_ts("2023"), None);
        assert_eq!(parse_date_ts("Coming soon"), None);
    }

    #[test]
    fn failures_and_unreleased_games_are_handled() {
        assert!(parse_appdetails(br#"{"1":{"success":false}}"#, "1").is_none());
        assert!(parse_appdetails(b"not json", "1").is_none());
        let soon = br#"{"5":{"success":true,"data":{"release_date":{"coming_soon":true,"date":"Coming soon"}}}}"#;
        let i = parse_appdetails(soon, "5").unwrap();
        assert_eq!(i.release_date, None);
        assert_eq!(i.release_year, None);
    }

    #[test]
    fn year_parsing() {
        assert_eq!(parse_year("Nov 8, 2023"), Some(2023));
        assert_eq!(parse_year("2019"), Some(2019));
        assert_eq!(parse_year("Q4"), None);
    }
}
