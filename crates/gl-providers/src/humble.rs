//! Humble Bundle: the owned library through Humble's order API, on every OS. There is no Humble client,
//! so nothing is scanned locally; installed copies come from the user's library folders.
//!
//! Humble has no API key or OAuth flow for third parties. The account is linked with the session
//! cookie (`_simpleauth_sess`) from a signed-in browser, which is stored in the keychain.

use crate::{
    link::{
        AccountLinker, HttpResponse, LinkField, LinkedAccount, Transport, check, field,
        query_string, secret,
    },
    sanitize_text,
};
use gl_core::{
    Capability, DiscoveredGame, Error, LaunchSpec, Provider, ProviderId, Result, ScanOptions,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, collections::HashSet, sync::Arc};

pub const HUMBLE_ID: &str = "humble";
const API: &str = "https://www.humblebundle.com";
const LIBRARY_URL: &str = "https://www.humblebundle.com/home/library";
const COOKIE_NAME: &str = "_simpleauth_sess";
/// Order keys per `/api/v1/orders` request, and a ceiling on requests per sync.
const CHUNK: usize = 40;
const MAX_CHUNKS: usize = 50;

/// Accept the bare cookie value or a pasted `_simpleauth_sess=...;` pair. Rejects anything that could
/// not be a cookie value, so it can never inject another header.
pub fn clean_cookie(raw: &str) -> Option<String> {
    let v = raw.trim().trim_end_matches(';').trim();
    let v = v
        .strip_prefix(&format!("{COOKIE_NAME}="))
        .unwrap_or(v)
        .trim();
    let ok = v.len() >= 16
        && v.len() <= 4096
        && v.bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b';' | b',' | b'\\'));
    ok.then(|| v.to_string())
}

fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// Order keys from `/api/v1/user/order`: `[{"gamekey": "..."}]`.
pub fn parse_gamekeys(body: &str) -> Result<Vec<String>> {
    let v: Value = serde_json::from_str(body)
        .map_err(|e| Error::Other(format!("humble api: bad json: {e}")))?;
    let list = v.as_array().ok_or_else(|| {
        Error::Auth("Humble Bundle did not return your orders; sign in again".into())
    })?;
    Ok(list
        .iter()
        .filter_map(|o| o.get("gamekey")?.as_str().map(str::to_string))
        .filter(|k| valid_id(k))
        .collect())
}

/// Games in an `/api/v1/orders` response (an object keyed by order, or a single order). Only products
/// with a Windows, Mac or Linux download count; books, soundtracks, videos and store keys are skipped.
pub fn parse_orders(body: &str) -> Result<Vec<DiscoveredGame>> {
    let v: Value = serde_json::from_str(body)
        .map_err(|e| Error::Other(format!("humble api: bad json: {e}")))?;
    let orders: Vec<&Value> = match &v {
        Value::Object(m) if m.contains_key("subproducts") => vec![&v],
        Value::Object(m) => m.values().collect(),
        Value::Array(a) => a.iter().collect(),
        _ => {
            return Err(Error::Other(
                "humble api: unexpected orders response".into(),
            ));
        }
    };
    let mut out = Vec::new();
    for sp in orders
        .iter()
        .filter_map(|o| o.get("subproducts")?.as_array())
        .flatten()
    {
        let is_game = sp
            .get("downloads")
            .and_then(Value::as_array)
            .is_some_and(|d| {
                d.iter().any(|x| {
                    matches!(
                        x.get("platform").and_then(Value::as_str),
                        Some("windows" | "mac" | "linux")
                    )
                })
            });
        let (Some(id), Some(name)) = (
            sp.get("machine_name").and_then(Value::as_str),
            sp.get("human_name").and_then(Value::as_str),
        ) else {
            continue;
        };
        let title = sanitize_text(name, 256);
        if !is_game || !valid_id(id) || title.is_empty() {
            continue;
        }
        out.push(DiscoveredGame {
            external_id: id.to_string(),
            title,
            install_path: None,
            installed: false,
            launch: LaunchSpec::Uri(LIBRARY_URL.into()),
            playtime_secs: None,
            last_played: None,
            size_bytes: None,
            art_url: sp
                .get("icon")
                .and_then(Value::as_str)
                .filter(|u| u.starts_with("https://"))
                .map(str::to_string),
            xrefs: vec![(HUMBLE_ID.into(), id.to_string())],
        });
    }
    Ok(out)
}

pub struct HumbleLinker {
    http: Arc<dyn Transport>,
    api_base: String,
}

impl HumbleLinker {
    pub fn new(http: Arc<dyn Transport>) -> Self {
        Self {
            http,
            api_base: API.into(),
        }
    }

    pub fn with_api_base(mut self, b: impl Into<String>) -> Self {
        self.api_base = b.into();
        self
    }

    fn get(&self, path_and_query: &str, cookie: &str) -> Result<String> {
        let url = format!("{}{path_and_query}", self.api_base.trim_end_matches('/'));
        let c = format!("{COOKIE_NAME}={cookie}");
        let r: HttpResponse = self.http.get(
            &url,
            &[
                ("Cookie", &c),
                ("Accept", "application/json"),
                ("X-Requested-By", "hb_android_app"),
            ],
        )?;
        // An expired session answers 401, or 200 with an error object instead of a list.
        check(r, "Humble Bundle")
    }
}

impl AccountLinker for HumbleLinker {
    fn provider(&self) -> &'static str {
        HUMBLE_ID
    }

    fn fields(&self) -> Vec<LinkField> {
        vec![LinkField {
            key: "cookie",
            label: "Session cookie",
            secret: true,
            help: "Value of the _simpleauth_sess cookie on humblebundle.com",
        }]
    }

    fn instructions(&self) -> &'static str {
        "Humble has no API keys. Sign in at humblebundle.com, open your browser's developer tools, copy the \
         _simpleauth_sess cookie value (Application or Storage > Cookies) and paste it here."
    }

    fn auth_url(&self) -> Option<String> {
        Some("https://www.humblebundle.com/login".into())
    }

    fn link(&self, input: &BTreeMap<String, String>) -> Result<LinkedAccount> {
        let raw = field(input, "cookie")
            .ok_or_else(|| Error::Auth("enter your Humble Bundle session cookie".into()))?;
        let cookie = clean_cookie(raw).ok_or_else(|| {
            Error::Auth("that does not look like a _simpleauth_sess cookie value".into())
        })?;
        let keys = parse_gamekeys(&self.get("/api/v1/user/order", &cookie)?)?;
        Ok(LinkedAccount {
            provider: HUMBLE_ID.into(),
            // The API does not name the user, and one Humble account per profile is all that makes sense.
            id: "humble".into(),
            label: "Humble Bundle".into(),
            config: json!({"orders": keys.len()}),
            secrets: BTreeMap::from([("cookie".to_string(), cookie)]),
        })
    }

    fn list_owned(&self, acct: &mut LinkedAccount) -> Result<Vec<DiscoveredGame>> {
        let cookie = secret(acct, "cookie")?.to_string();
        let keys = parse_gamekeys(&self.get("/api/v1/user/order", &cookie)?)?;
        let mut all = Vec::new();
        for chunk in keys.chunks(CHUNK).take(MAX_CHUNKS) {
            let q: Vec<(&str, &str)> = std::iter::once(("all_tpkds", "true"))
                .chain(chunk.iter().map(|k| ("gamekeys", k.as_str())))
                .collect();
            all.extend(parse_orders(
                &self.get(&format!("/api/v1/orders?{}", query_string(&q)), &cookie)?,
            )?);
        }
        let mut seen = HashSet::new();
        all.retain(|g| seen.insert(g.external_id.clone()));
        Ok(all)
    }
}

/// Registry entry so the store shows up in Settings; the library comes entirely from the linked account.
#[derive(Default)]
pub struct HumbleProvider;

impl Provider for HumbleProvider {
    fn id(&self) -> ProviderId {
        ProviderId::new(HUMBLE_ID)
    }

    fn name(&self) -> &'static str {
        "Humble Bundle"
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![Capability::ListOwned]
    }

    fn scan_installed(&self, _opts: &ScanOptions) -> Result<Vec<DiscoveredGame>> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Answers by URL substring (first match) and records every requested URL.
    #[derive(Default)]
    struct Mock {
        rules: Vec<(&'static str, u16, &'static str)>,
        seen: Mutex<Vec<String>>,
    }

    impl Mock {
        fn on(mut self, needle: &'static str, status: u16, body: &'static str) -> Self {
            self.rules.push((needle, status, body));
            self
        }
        fn calls(&self) -> Vec<String> {
            self.seen.lock().unwrap().clone()
        }
    }

    impl Transport for Mock {
        fn get(&self, url: &str, _headers: &[(&str, &str)]) -> Result<HttpResponse> {
            self.seen.lock().unwrap().push(url.to_string());
            let (status, body) = self
                .rules
                .iter()
                .find(|(n, ..)| url.contains(n))
                .map(|(_, s, b)| (*s, b.to_string()))
                .unwrap_or((404, String::new()));
            Ok(HttpResponse { status, body })
        }
        fn post_form(
            &self,
            _: &str,
            _: &[(&str, &str)],
            _: &[(&str, &str)],
        ) -> Result<HttpResponse> {
            Err(Error::Unsupported("no posts".into()))
        }
    }

    const ORDERS: &str = r#"{
      "KEY1": {"gamekey":"KEY1","subproducts":[
        {"machine_name":"celeste","human_name":"Celeste","icon":"https://x/c.png",
         "downloads":[{"platform":"windows"},{"platform":"linux"}]},
        {"machine_name":"ost","human_name":"Celeste OST","downloads":[{"platform":"audio"}]},
        {"machine_name":"book","human_name":"A Book","downloads":[{"platform":"ebook"}]},
        {"machine_name":"bad id!","human_name":"Bad","downloads":[{"platform":"mac"}]}]},
      "KEY2": {"gamekey":"KEY2","subproducts":[
        {"machine_name":"celeste","human_name":"Celeste","downloads":[{"platform":"mac"}]},
        {"machine_name":"hades","human_name":"Hades","icon":"http://insecure/h.png",
         "downloads":[{"platform":"windows"}]}]}}"#;

    #[test]
    fn cookie_cleaning() {
        let v = "\"eyJhYmMxMjM0NTY3ODkw=|1700000000|sig\"";
        assert_eq!(
            clean_cookie(&format!("_simpleauth_sess={v};")).as_deref(),
            Some(v)
        );
        assert_eq!(clean_cookie(&format!("  {v} ")).as_deref(), Some(v));
        assert!(clean_cookie("short").is_none());
        assert!(clean_cookie("aaaaaaaaaaaaaaaaaaaa\r\nX-Evil: 1").is_none());
        assert!(clean_cookie("aaaaaaaaaaaaaaaa; other=1").is_none());
    }

    #[test]
    fn orders_yield_games_only_with_https_art() {
        let g = parse_orders(ORDERS).unwrap();
        let ids: Vec<_> = g.iter().map(|g| g.external_id.as_str()).collect();
        assert_eq!(ids, ["celeste", "celeste", "hades"]);
        assert_eq!(g[0].art_url.as_deref(), Some("https://x/c.png"));
        assert!(g[2].art_url.is_none());
        assert!(!g[0].installed);
        assert!(parse_orders("[]").unwrap().is_empty());
        assert!(parse_orders("nope").is_err());
    }

    #[test]
    fn gamekeys_parse_and_non_list_is_an_auth_error() {
        assert_eq!(
            parse_gamekeys(r#"[{"gamekey":"A1"},{"gamekey":"b c"},{}]"#).unwrap(),
            ["A1"]
        );
        assert!(matches!(
            parse_gamekeys(r#"{"error":"x"}"#),
            Err(Error::Auth(_))
        ));
    }

    fn cookie_input() -> BTreeMap<String, String> {
        BTreeMap::from([("cookie".to_string(), "aaaaaaaaaaaaaaaa|123|sig".to_string())])
    }

    #[test]
    fn links_and_lists_owned_dedupes_across_orders() {
        let mock = Arc::new(
            Mock::default()
                .on(
                    "/api/v1/user/order",
                    200,
                    r#"[{"gamekey":"KEY1"},{"gamekey":"KEY2"}]"#,
                )
                .on("/api/v1/orders", 200, ORDERS),
        );
        let l = HumbleLinker::new(mock.clone());
        let mut acct = l.link(&cookie_input()).unwrap();
        assert_eq!(acct.provider, "humble");
        assert_eq!(acct.secrets["cookie"], "aaaaaaaaaaaaaaaa|123|sig");
        let games = l.list_owned(&mut acct).unwrap();
        assert_eq!(games.len(), 2);
        let calls = mock.calls();
        assert!(
            calls
                .iter()
                .any(|c| c.contains("gamekeys=KEY1") && c.contains("gamekeys=KEY2"))
        );
    }

    #[test]
    fn rejected_cookie_is_an_auth_error() {
        let l = HumbleLinker::new(Arc::new(Mock::default().on("/api/v1/user/order", 401, "")));
        assert!(matches!(l.link(&cookie_input()), Err(Error::Auth(_))));
        let l = HumbleLinker::new(Arc::new(Mock::default().on(
            "/api/v1/user/order",
            200,
            r#"{"error":"auth"}"#,
        )));
        assert!(matches!(l.link(&cookie_input()), Err(Error::Auth(_))));
        assert!(matches!(l.link(&BTreeMap::new()), Err(Error::Auth(_))));
    }
}
