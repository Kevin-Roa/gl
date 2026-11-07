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
}

pub(crate) fn url(appid: &str) -> String {
    format!("https://store.steampowered.com/api/appdetails?appids={appid}&l=english&filters=basic,genres,developers,publishers,release_date,metacritic")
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
        release_date,
        rating: d.get("metacritic").and_then(|m| m.get("score")).and_then(Value::as_f64).map(|s| s as f32),
    };
    Some(info)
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
