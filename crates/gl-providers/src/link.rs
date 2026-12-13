//! Account linking: real store account clients behind the [`AccountLinker`] trait.
//!
//! A linker turns user input (API key, pasted OAuth code, ...) into a [`LinkedAccount`] and lists the
//! games that account owns. All HTTP goes through [`Transport`] so every flow is unit-tested with a
//! mock. Secrets (API keys, tokens) are returned in `LinkedAccount::secrets` for the caller to put in
//! the keychain; `config` is non-secret and safe for the database.
//!
//! Flows:
//! - Steam: Web API key + SteamID64 / vanity name / profile URL. [`steam_openid_login_url`] and
//!   [`verify_steam_openid`] implement the OpenID alternative for a UI that can host a callback.
//! - itch.io: API key (validated against `/profile`).
//! - Humble Bundle: the `_simpleauth_sess` session cookie (validated against the order list).
//! - GOG: OAuth authorization-code flow; open [`AccountLinker::auth_url`], then paste the redirect URL.
//! - Epic: `legendary auth --code` with the authorization code from the login page.
//! - Xbox: gamertag label only; Microsoft sign-in (XSTS) is not implemented.

use crate::{
    epic::{EpicProvider, LegendaryRunner, ProcessRunner},
    gog::galaxy_uri,
    itch::{ITCH_ID, itch_uri, parse_owned_keys},
    sanitize_text,
    steam::parse_owned_games,
};
use gl_core::{DiscoveredGame, Error, LaunchSpec, Provider, ProviderConfig, Result};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};

// ---- HTTP ------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// Minimal blocking HTTP. Non-2xx statuses are returned, not errors; only transport failures are.
pub trait Transport: Send + Sync {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse>;
    fn post_form(
        &self,
        url: &str,
        form: &[(&str, &str)],
        headers: &[(&str, &str)],
    ) -> Result<HttpResponse>;
}

pub fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn urldecode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let h = std::str::from_utf8(&b[i + 1..i + 3])
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok());
                match h {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn query_string(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", urlencode(k), urlencode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Real transport over ureq with a global timeout and a body size cap.
pub struct UreqTransport {
    agent: ureq::Agent,
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqTransport {
    pub fn new() -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(25)))
            .http_status_as_error(false)
            .build()
            .into();
        Self { agent }
    }

    /// Log method, host/path (no query string), status and duration; never headers or bodies.
    fn logged(
        method: &str,
        url: &str,
        t0: std::time::Instant,
        r: Result<HttpResponse>,
    ) -> Result<HttpResponse> {
        let shown = url.split(['?', '#']).next().unwrap_or("");
        let ms = t0.elapsed().as_millis() as u64;
        match &r {
            Ok(h) => tracing::debug!(
                method,
                url = shown,
                status = h.status,
                elapsed_ms = ms,
                "http request"
            ),
            Err(e) => {
                tracing::warn!(method, url = shown, error = %e, elapsed_ms = ms, "http request failed")
            }
        }
        r
    }

    fn finish(
        res: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<HttpResponse> {
        let mut resp = res.map_err(|e| Error::Io(format!("network request failed: {e}")))?;
        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .with_config()
            .limit(32 * 1024 * 1024)
            .read_to_string()
            .map_err(|_| Error::Io("could not read the response".into()))?;
        Ok(HttpResponse { status, body })
    }
}

impl Transport for UreqTransport {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
        let mut req = self.agent.get(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let t0 = std::time::Instant::now();
        Self::logged("GET", url, t0, Self::finish(req.call()))
    }

    fn post_form(
        &self,
        url: &str,
        form: &[(&str, &str)],
        headers: &[(&str, &str)],
    ) -> Result<HttpResponse> {
        let mut req = self
            .agent
            .post(url)
            .header("Content-Type", "application/x-www-form-urlencoded");
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let t0 = std::time::Instant::now();
        Self::logged("POST", url, t0, Self::finish(req.send(query_string(form))))
    }
}

/// Map a non-2xx response to a clear error.
pub(crate) fn check(r: HttpResponse, what: &str) -> Result<String> {
    match r.status {
        200..=299 => Ok(r.body),
        401 | 403 => Err(Error::Auth(format!("{what} rejected the credentials"))),
        429 => Err(Error::Other(format!(
            "{what} is rate limiting requests; try again later"
        ))),
        c => Err(Error::Other(format!("{what} returned status {c}"))),
    }
}

// ---- trait and types --------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkField {
    pub key: &'static str,
    pub label: &'static str,
    /// Mask the input and keep the value in the keychain.
    pub secret: bool,
    pub help: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinkedAccount {
    pub provider: String,
    /// Stable account id within the provider (SteamID64, itch user id, GOG user id, ...).
    pub id: String,
    /// Display name.
    pub label: String,
    /// Non-secret settings for the database.
    pub config: Value,
    /// Secrets for the keychain, by name.
    pub secrets: BTreeMap<String, String>,
}

pub trait AccountLinker: Send + Sync {
    fn provider(&self) -> &'static str;
    fn fields(&self) -> Vec<LinkField>;
    fn instructions(&self) -> &'static str;
    /// Page to open in the browser before the user pastes a code or key.
    fn auth_url(&self) -> Option<String> {
        None
    }
    /// True when [`AccountLinker::browser_sign_in`] works (sign-in in the system browser).
    fn supports_browser_sign_in(&self) -> bool {
        false
    }
    /// Sign in through the system browser (`open` shows a URL) and return the input for [`AccountLinker::link`].
    /// Blocks until the user finishes or `timeout` passes.
    fn browser_sign_in(
        &self,
        _open: &dyn Fn(&str) -> Result<()>,
        _timeout: Duration,
    ) -> Result<BTreeMap<String, String>> {
        Err(Error::Unsupported(
            "this store has no browser sign-in".into(),
        ))
    }
    /// Validate input against the store and describe the account.
    fn link(&self, input: &BTreeMap<String, String>) -> Result<LinkedAccount>;
    /// Owned games. May refresh tokens in `acct.secrets`; callers persist them afterwards.
    fn list_owned(&self, acct: &mut LinkedAccount) -> Result<Vec<DiscoveredGame>>;
}

pub(crate) fn field<'a>(input: &'a BTreeMap<String, String>, k: &str) -> Option<&'a str> {
    input.get(k).map(|s| s.trim()).filter(|s| !s.is_empty())
}

pub(crate) fn secret<'a>(a: &'a LinkedAccount, k: &str) -> Result<&'a str> {
    a.secrets
        .get(k)
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::Auth(format!("missing {k}; link the account again")))
}

// ---- Steam ------------------------------------------------------------------------------------

const STEAM_API: &str = "https://api.steampowered.com";

pub struct SteamLinker {
    http: Arc<dyn Transport>,
    api_base: String,
}

impl SteamLinker {
    pub fn new(http: Arc<dyn Transport>) -> Self {
        Self {
            http,
            api_base: STEAM_API.into(),
        }
    }
    pub fn with_api_base(mut self, b: impl Into<String>) -> Self {
        self.api_base = b.into();
        self
    }
    fn api(&self, path: &str, q: &[(&str, &str)]) -> Result<String> {
        let url = format!(
            "{}/{path}?{}",
            self.api_base.trim_end_matches('/'),
            query_string(q)
        );
        check(self.http.get(&url, &[])?, "Steam")
    }
}

/// What the user typed: a SteamID64, a vanity name or a profile URL.
#[derive(Debug, PartialEq, Eq)]
pub enum SteamRef {
    Id(String),
    Vanity(String),
}

pub fn parse_steam_ref(s: &str) -> Option<SteamRef> {
    let s = s.trim().trim_end_matches('/');
    if s.is_empty() {
        return None;
    }
    let tail = if let Some(i) = s.find("/profiles/") {
        &s[i + "/profiles/".len()..]
    } else if let Some(i) = s.find("/id/") {
        &s[i + "/id/".len()..]
    } else {
        s
    };
    let tail = tail.split(['/', '?', '#']).next().unwrap_or("");
    if tail.is_empty() {
        return None;
    }
    if tail.len() == 17 && tail.starts_with("7656") && tail.bytes().all(|b| b.is_ascii_digit()) {
        Some(SteamRef::Id(tail.to_string()))
    } else if tail
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Some(SteamRef::Vanity(tail.to_string()))
    } else {
        None
    }
}

impl AccountLinker for SteamLinker {
    fn provider(&self) -> &'static str {
        "steam"
    }
    fn fields(&self) -> Vec<LinkField> {
        vec![
            LinkField {
                key: "api_key",
                label: "Web API key",
                secret: true,
                help: "From steamcommunity.com/dev/apikey",
            },
            LinkField {
                key: "account",
                label: "SteamID64, vanity name or profile URL",
                secret: false,
                help: "Game details must be public",
            },
        ]
    }
    fn instructions(&self) -> &'static str {
        "Enter a Steam Web API key and your profile. Your Steam game details must be public for the owned list."
    }
    fn supports_browser_sign_in(&self) -> bool {
        true
    }
    fn browser_sign_in(
        &self,
        open: &dyn Fn(&str) -> Result<()>,
        timeout: Duration,
    ) -> Result<BTreeMap<String, String>> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| Error::Other(format!("could not start the sign-in listener: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| Error::Other(e.to_string()))?
            .port();
        let return_to = format!("http://127.0.0.1:{port}{STEAM_CALLBACK_PATH}");
        let realm = format!("http://127.0.0.1:{port}/");
        open(&steam_openid_login_url(&return_to, &realm))?;
        let id = await_steam_openid(&listener, &return_to, timeout, self.http.as_ref())?;
        Ok(BTreeMap::from([("steamid".to_string(), id)]))
    }
    fn link(&self, input: &BTreeMap<String, String>) -> Result<LinkedAccount> {
        // Browser sign-in supplies a verified SteamID64 and needs no API key.
        if let Some(id) = field(input, "steamid") {
            if !is_steam_id64(id) {
                return Err(Error::NotFound("that is not a SteamID64".into()));
            }
            let key = field(input, "api_key");
            let name = key
                .and_then(|k| self.persona_via_api(k, id).ok())
                .or_else(|| self.persona_via_community(id))
                .unwrap_or_else(|| format!("Steam {id}"));
            let mut secrets = BTreeMap::new();
            if let Some(k) = key {
                secrets.insert("api_key".to_string(), k.to_string());
            }
            return Ok(LinkedAccount {
                provider: "steam".into(),
                id: id.to_string(),
                label: name,
                config: json!({"steamid": id, "keyless": key.is_none()}),
                secrets,
            });
        }
        let key = field(input, "api_key")
            .ok_or_else(|| Error::Auth("enter a Steam Web API key".into()))?;
        let who = field(input, "account").ok_or_else(|| {
            Error::NotFound("enter a SteamID64, vanity name or profile URL".into())
        })?;
        let id = match parse_steam_ref(who)
            .ok_or_else(|| Error::NotFound("that is not a Steam profile".into()))?
        {
            SteamRef::Id(i) => i,
            SteamRef::Vanity(v) => {
                let body = self.api(
                    "ISteamUser/ResolveVanityURL/v1/",
                    &[("key", key), ("vanityurl", &v)],
                )?;
                let j: Value = serde_json::from_str(&body)
                    .map_err(|e| Error::Other(format!("steam api: bad json: {e}")))?;
                let r = j
                    .get("response")
                    .ok_or_else(|| Error::Other("steam api: missing response".into()))?;
                if r.get("success").and_then(Value::as_u64) != Some(1) {
                    return Err(Error::NotFound(format!("no Steam profile named \"{v}\"")));
                }
                r.get("steamid")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| Error::Other("steam api: no steamid".into()))?
            }
        };
        let name = self.persona_via_api(key, &id)?;
        Ok(LinkedAccount {
            provider: "steam".into(),
            id: id.clone(),
            label: name,
            config: json!({"steamid": id}),
            secrets: BTreeMap::from([("api_key".to_string(), key.to_string())]),
        })
    }
    fn list_owned(&self, acct: &mut LinkedAccount) -> Result<Vec<DiscoveredGame>> {
        let keyless = acct.config.get("keyless").and_then(Value::as_bool) == Some(true);
        let key = if keyless {
            secret(acct, "api_key").map(str::to_string)
        } else {
            Ok(secret(acct, "api_key")?.to_string())
        };
        let Ok(key) = key else {
            // Signed in with the browser only: read the public profile's game list.
            return public_games(self.http.as_ref(), &acct.id);
        };
        let body = self.api(
            "IPlayerService/GetOwnedGames/v1/",
            &[
                ("key", &key),
                ("steamid", &acct.id),
                ("include_appinfo", "1"),
                ("include_played_free_games", "1"),
                ("format", "json"),
            ],
        )?;
        parse_owned_games(&body)
    }
}

const STEAM_COMMUNITY: &str = "https://steamcommunity.com";
const STEAM_CALLBACK_PATH: &str = "/steam-callback";

fn is_steam_id64(s: &str) -> bool {
    s.len() == 17 && s.starts_with("7656") && s.bytes().all(|b| b.is_ascii_digit())
}

impl SteamLinker {
    fn persona_via_api(&self, key: &str, id: &str) -> Result<String> {
        let body = self.api(
            "ISteamUser/GetPlayerSummaries/v2/",
            &[("key", key), ("steamids", id)],
        )?;
        let j: Value = serde_json::from_str(&body)
            .map_err(|e| Error::Other(format!("steam api: bad json: {e}")))?;
        j.pointer("/response/players/0/personaname")
            .and_then(Value::as_str)
            .map(|n| sanitize_text(n, 64))
            .filter(|n| !n.is_empty())
            .ok_or_else(|| Error::NotFound("Steam does not know that profile".into()))
    }

    /// Public profile name without an API key; `None` when it cannot be read.
    fn persona_via_community(&self, id: &str) -> Option<String> {
        let r = self
            .http
            .get(&format!("{STEAM_COMMUNITY}/profiles/{id}?xml=1"), &[])
            .ok()?;
        let name = xml_tag(&r.body, "steamID").map(|n| sanitize_text(&n, 64))?;
        (r.status < 300 && !name.is_empty()).then_some(name)
    }
}

/// Text of the first `<tag>` element (CDATA unwrapped, the common entities decoded).
fn xml_tag(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let start = body.find(&open)? + open.len();
    let end = start + body[start..].find(&format!("</{tag}>"))?;
    let raw = body[start..end].trim();
    Some(
        match raw
            .strip_prefix("<![CDATA[")
            .and_then(|r| r.strip_suffix("]]>"))
        {
            Some(c) => c.to_string(),
            None => raw
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&amp;", "&"),
        },
    )
}

const UNEXPECTED_GAMES: &str = "Steam did not return a games list. Make sure Game details are Public (Steam > Profile > Edit Profile > Privacy Settings), or add a Steam Web API key, then sync again.";

/// Balanced `[...]` starting at the first `[` in `s` (string/escape aware).
fn balanced_array(s: &str) -> Option<&str> {
    let start = s.find('[')?;
    let (mut depth, mut in_str, mut esc) = (0usize, false, false);
    for (i, c) in s[start..].char_indices() {
        if in_str {
            match (esc, c) {
                (true, _) => esc = false,
                (_, '\\') => esc = true,
                (_, '"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[start..start + i + 1]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Parse the games embedded in the profile games page (`steamcommunity.com/profiles/<id>/games/?tab=all`).
/// Handles `var rgGames = [...]`, `"rgGames":[...]` inside a `data-profile-gameslist` attribute
/// (HTML-escaped JSON) and a plain `"games":[...]` array; `hours_forever` is a string like "1,234.5",
/// newer pages give `playtime_forever` in minutes.
pub fn parse_steam_games_html(body: &str) -> Result<Vec<DiscoveredGame>> {
    let text = if body.contains("&quot;") {
        body.replace("&quot;", "\"").replace("&amp;", "&")
    } else {
        body.to_string()
    };
    let arr = ["rgGames", "\"games\""].iter().find_map(|k| {
        let at = text.find(k)? + k.len();
        let rest = &text[at..];
        // The array must follow the key directly (after `=` / `:` / whitespace).
        let lead = rest
            .trim_start_matches(|c: char| c.is_whitespace() || c == '=' || c == ':' || c == '"');
        lead.starts_with('[')
            .then(|| balanced_array(lead))
            .flatten()
    });
    let Some(arr) = arr else {
        let lower = text.to_lowercase();
        if lower.contains("profile is private")
            || lower.contains("profile_private_info")
            || lower.contains("this profile is private")
        {
            return Err(Error::Auth(crate::steam::PRIVATE_HELP.into()));
        }
        return Err(Error::Other(UNEXPECTED_GAMES.into()));
    };
    let list: Vec<Value> =
        serde_json::from_str(arr).map_err(|_| Error::Other(UNEXPECTED_GAMES.into()))?;
    let mut out = Vec::new();
    for g in &list {
        let Some(appid) = g.get("appid").and_then(Value::as_u64) else {
            continue;
        };
        let name = sanitize_text(g.get("name").and_then(Value::as_str).unwrap_or(""), 256);
        let name = if name.is_empty() {
            format!("App {appid}")
        } else {
            name
        };
        if crate::steam::is_non_game(appid, &name) {
            continue;
        }
        let secs = match (
            g.get("playtime_forever").and_then(Value::as_u64),
            g.get("hours_forever").and_then(Value::as_str),
        ) {
            (Some(m), _) => m * 60,
            (None, Some(h)) => {
                (h.replace(',', "").trim().parse::<f64>().unwrap_or(0.0) * 3600.0) as u64
            }
            _ => 0,
        };
        out.push(DiscoveredGame {
            external_id: appid.to_string(),
            title: name,
            install_path: None,
            installed: false,
            launch: crate::steam::launch_uri(appid),
            playtime_secs: Some(secs),
            last_played: g
                .get("last_played")
                .and_then(Value::as_i64)
                .filter(|&t| t > 0),
            size_bytes: None,
            art_url: Some(crate::steam::header_art_url(appid)),
            xrefs: vec![("steam".into(), appid.to_string())],
        });
    }
    Ok(out)
}

/// Public games list without an API key: the XML endpoint, then the profile page's embedded JSON.
fn public_games(http: &dyn Transport, id: &str) -> Result<Vec<DiscoveredGame>> {
    let xml = http
        .get(&format!("{STEAM_COMMUNITY}/profiles/{id}/games?xml=1"), &[])
        .and_then(|r| check(r, "Steam"))
        .and_then(|b| parse_steam_games_xml(&b));
    match xml {
        Ok(g) => return Ok(g),
        Err(e @ Error::Auth(_)) => return Err(e),
        Err(e) => tracing::debug!("steam xml games list failed: {e}"),
    }
    let page = check(
        http.get(
            &format!("{STEAM_COMMUNITY}/profiles/{id}/games/?tab=all"),
            &[],
        )?,
        "Steam",
    )?;
    parse_steam_games_html(&page)
}

/// Parse `steamcommunity.com/profiles/<id>/games?xml=1` (public profiles, no API key).
pub fn parse_steam_games_xml(body: &str) -> Result<Vec<DiscoveredGame>> {
    if let Some(e) = xml_tag(body, "error") {
        return Err(Error::Auth(format!(
            "Steam says: {}. {}",
            e.trim_end_matches('.'),
            crate::steam::PRIVATE_HELP
        )));
    }
    if !body.contains("<gamesList") {
        return Err(Error::Other(UNEXPECTED_GAMES.into()));
    }
    let mut out = Vec::new();
    for chunk in body.split("<game>").skip(1) {
        let chunk = chunk.split("</game>").next().unwrap_or("");
        let Some(appid) = xml_tag(chunk, "appID").and_then(|a| a.trim().parse::<u64>().ok()) else {
            continue;
        };
        let name = xml_tag(chunk, "name")
            .map(|n| sanitize_text(&n, 256))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("App {appid}"));
        if crate::steam::is_non_game(appid, &name) {
            continue;
        }
        let hours: f64 = xml_tag(chunk, "hoursOnRecord")
            .map(|h| h.replace(',', ""))
            .and_then(|h| h.trim().parse().ok())
            .unwrap_or(0.0);
        out.push(DiscoveredGame {
            external_id: appid.to_string(),
            title: name,
            install_path: None,
            installed: false,
            launch: crate::steam::launch_uri(appid),
            playtime_secs: Some((hours * 3600.0) as u64),
            last_played: None,
            size_bytes: None,
            art_url: Some(crate::steam::header_art_url(appid)),
            xrefs: vec![("steam".into(), appid.to_string())],
        });
    }
    Ok(out)
}

/// Serve the OpenID callback on `listener` until Steam's redirect to `return_to` arrives, then verify it
/// with Steam and return the SteamID64. Other requests (favicon, probes) get a 404.
pub fn await_steam_openid(
    listener: &std::net::TcpListener,
    return_to: &str,
    timeout: Duration,
    http: &dyn Transport,
) -> Result<String> {
    use std::io::{Read, Write};
    listener
        .set_nonblocking(true)
        .map_err(|e| Error::Other(e.to_string()))?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if std::time::Instant::now() >= deadline {
            return Err(Error::Auth("Steam sign-in timed out; try again".into()));
        }
        let mut stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(40));
                continue;
            }
            Err(e) => return Err(Error::Other(format!("sign-in listener failed: {e}"))),
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        let mut buf = Vec::new();
        let mut chunk = [0u8; 2048];
        while buf.len() < 16 * 1024 && !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        let head = String::from_utf8_lossy(&buf);
        let target = head
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("GET "))
            .and_then(|l| l.split(' ').next())
            .unwrap_or("");
        let Some(query) = target
            .strip_prefix(STEAM_CALLBACK_PATH)
            .and_then(|r| r.strip_prefix('?'))
        else {
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            continue;
        };
        let result = if urldecode_param(query, "openid.return_to").as_deref() == Some(return_to) {
            verify_steam_openid(query, http)
        } else {
            Err(Error::Auth(
                "sign-in response was for a different request".into(),
            ))
        };
        let msg = match &result {
            Ok(_) => "Signed in. You can close this tab and return to gl_.".to_string(),
            Err(e) => format!("Sign-in failed: {e}. Return to gl_ and try again."),
        };
        let page = format!(
            "<!doctype html><meta charset=utf-8><title>gl_</title><body style=\"font-family:sans-serif;background:#111;color:#eee;padding:3em\"><h2>{}</h2>",
            msg.replace('<', "&lt;")
        );
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
        return result;
    }
}

fn urldecode_param(query: &str, key: &str) -> Option<String> {
    query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| urldecode(k) == key)
        .map(|(_, v)| urldecode(v))
}

const STEAM_OPENID: &str = "https://steamcommunity.com/openid/login";

/// URL that starts Steam OpenID sign-in. `return_to` must be a page the app can read the query of.
pub fn steam_openid_login_url(return_to: &str, realm: &str) -> String {
    let ns = "http://specs.openid.net/auth/2.0";
    let ident = "http://specs.openid.net/auth/2.0/identifier_select";
    format!(
        "{STEAM_OPENID}?{}",
        query_string(&[
            ("openid.ns", ns),
            ("openid.mode", "checkid_setup"),
            ("openid.return_to", return_to),
            ("openid.realm", realm),
            ("openid.identity", ident),
            ("openid.claimed_id", ident),
        ])
    )
}

/// Verify a Steam OpenID callback (`query` is the callback's query string) and return the SteamID64.
pub fn verify_steam_openid(query: &str, http: &dyn Transport) -> Result<String> {
    let q = query.trim_start_matches('?');
    let mut pairs: Vec<(String, String)> = q
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (urldecode(k), urldecode(v)))
        .collect();
    let claimed = pairs
        .iter()
        .find(|(k, _)| k == "openid.claimed_id")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let id = claimed
        .strip_prefix("https://steamcommunity.com/openid/id/")
        .filter(|i| i.len() == 17 && i.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| Error::Auth("not a Steam sign-in response".into()))?
        .to_string();
    for (k, v) in pairs.iter_mut() {
        if k == "openid.mode" {
            *v = "check_authentication".into();
        }
    }
    let form: Vec<(&str, &str)> = pairs
        .iter()
        .filter(|(k, _)| k.starts_with("openid."))
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let body = check(http.post_form(STEAM_OPENID, &form, &[])?, "Steam")?;
    if body.lines().any(|l| l.trim() == "is_valid:true") {
        Ok(id)
    } else {
        Err(Error::Auth("Steam did not confirm the sign-in".into()))
    }
}

// ---- itch.io ----------------------------------------------------------------------------------

const ITCH_API: &str = "https://api.itch.io";
const ITCH_MAX_PAGES: u32 = 100;

pub struct ItchLinker {
    http: Arc<dyn Transport>,
    api_base: String,
}

impl ItchLinker {
    pub fn new(http: Arc<dyn Transport>) -> Self {
        Self {
            http,
            api_base: ITCH_API.into(),
        }
    }
    pub fn with_api_base(mut self, b: impl Into<String>) -> Self {
        self.api_base = b.into();
        self
    }
    fn get(&self, path: &str, key: &str) -> Result<String> {
        let url = format!("{}{path}", self.api_base.trim_end_matches('/'));
        let auth = format!("Bearer {key}");
        let r = self.http.get(&url, &[("Authorization", &auth)])?;
        let body = check(r, "itch.io")?;
        if serde_json::from_str::<Value>(&body)
            .ok()
            .is_some_and(|v| v.get("errors").is_some())
        {
            return Err(Error::Auth("itch.io rejected the API key".into()));
        }
        Ok(body)
    }
}

impl AccountLinker for ItchLinker {
    fn provider(&self) -> &'static str {
        ITCH_ID
    }
    fn fields(&self) -> Vec<LinkField> {
        vec![LinkField {
            key: "api_key",
            label: "API key",
            secret: true,
            help: "itch.io > Settings > API keys",
        }]
    }
    fn instructions(&self) -> &'static str {
        "Create an API key in your itch.io settings and paste it here."
    }
    fn auth_url(&self) -> Option<String> {
        Some("https://itch.io/user/settings/api-keys".into())
    }
    fn link(&self, input: &BTreeMap<String, String>) -> Result<LinkedAccount> {
        let key = field(input, "api_key")
            .ok_or_else(|| Error::Auth("enter an itch.io API key".into()))?;
        let body = self.get("/profile", key)?;
        let j: Value = serde_json::from_str(&body)
            .map_err(|e| Error::Other(format!("itch api: bad json: {e}")))?;
        let u = j
            .get("user")
            .ok_or_else(|| Error::Auth("itch.io did not return a user".into()))?;
        let id = u
            .get("id")
            .and_then(Value::as_u64)
            .map(|n| n.to_string())
            .ok_or_else(|| Error::Other("itch api: no user id".into()))?;
        let name = ["display_name", "username"]
            .iter()
            .find_map(|k| u.get(*k).and_then(Value::as_str))
            .map(|n| sanitize_text(n, 64))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("itch user {id}"));
        Ok(LinkedAccount {
            provider: ITCH_ID.into(),
            id: id.clone(),
            label: name,
            config: json!({"user_id": id}),
            secrets: BTreeMap::from([("api_key".to_string(), key.to_string())]),
        })
    }
    fn list_owned(&self, acct: &mut LinkedAccount) -> Result<Vec<DiscoveredGame>> {
        let key = secret(acct, "api_key")?.to_string();
        let mut all = Vec::new();
        for page in 1..=ITCH_MAX_PAGES {
            let body = self.get(&format!("/profile/owned-keys?page={page}"), &key)?;
            let (games, more) = parse_owned_keys(&body)?;
            all.extend(games);
            if !more {
                break;
            }
        }
        let mut seen = std::collections::HashSet::new();
        all.retain(|g| seen.insert(g.external_id.clone()));
        Ok(all)
    }
}

// ---- GOG --------------------------------------------------------------------------------------

// Public client credentials of the GOG Galaxy desktop client, as used by third-party GOG tools.
const GOG_CLIENT_ID: &str = "46899977096215655";
const GOG_CLIENT_SECRET: &str = "9d85c43b1482497dbbce61f6e4aa173a433796eeae2ca8c5f6129f2dc4de46d9";
const GOG_REDIRECT: &str = "https://embed.gog.com/on_login_success?origin=client";

pub struct GogLinker {
    http: Arc<dyn Transport>,
    auth_base: String,
    embed_base: String,
}

impl GogLinker {
    pub fn new(http: Arc<dyn Transport>) -> Self {
        Self {
            http,
            auth_base: "https://auth.gog.com".into(),
            embed_base: "https://embed.gog.com".into(),
        }
    }
    pub fn with_bases(mut self, auth: impl Into<String>, embed: impl Into<String>) -> Self {
        self.auth_base = auth.into();
        self.embed_base = embed.into();
        self
    }

    fn token(&self, extra: &[(&str, &str)]) -> Result<(String, String, String)> {
        let mut q = vec![
            ("client_id", GOG_CLIENT_ID),
            ("client_secret", GOG_CLIENT_SECRET),
        ];
        q.extend_from_slice(extra);
        let url = format!(
            "{}/token?{}",
            self.auth_base.trim_end_matches('/'),
            query_string(&q)
        );
        let r = self.http.get(&url, &[])?;
        if r.status == 400 || r.status == 401 {
            return Err(Error::Auth(
                "GOG rejected the sign-in; the code may have expired".into(),
            ));
        }
        let body = check(r, "GOG")?;
        let j: Value = serde_json::from_str(&body)
            .map_err(|e| Error::Other(format!("gog api: bad json: {e}")))?;
        let s = |k: &str| j.get(k).and_then(Value::as_str).map(str::to_string);
        let access =
            s("access_token").ok_or_else(|| Error::Auth("GOG returned no access token".into()))?;
        let refresh = s("refresh_token")
            .ok_or_else(|| Error::Auth("GOG returned no refresh token".into()))?;
        let uid = s("user_id").unwrap_or_default();
        Ok((access, refresh, uid))
    }
}

/// Accept a bare code or the whole redirect URL and return the `code` value.
pub fn extract_oauth_code(pasted: &str) -> Option<String> {
    let p = pasted.trim();
    if p.is_empty() {
        return None;
    }
    let code = match p.find("code=") {
        Some(i) => p[i + 5..]
            .split(['&', '#', ' '])
            .next()
            .unwrap_or("")
            .to_string(),
        None => p.to_string(),
    };
    let code = urldecode(&code);
    (!code.is_empty() && code.bytes().all(|b| b.is_ascii_graphic())).then_some(code)
}

impl AccountLinker for GogLinker {
    fn provider(&self) -> &'static str {
        "gog"
    }
    fn fields(&self) -> Vec<LinkField> {
        vec![LinkField {
            key: "code",
            label: "Redirect URL or code",
            secret: true,
            help: "Paste the address you land on after signing in",
        }]
    }
    fn instructions(&self) -> &'static str {
        "Sign in to GOG in your browser, then paste the address of the page you end up on (it contains code=...)."
    }
    fn auth_url(&self) -> Option<String> {
        Some(format!(
            "{}/auth?{}",
            self.auth_base.trim_end_matches('/'),
            query_string(&[
                ("client_id", GOG_CLIENT_ID),
                ("redirect_uri", GOG_REDIRECT),
                ("response_type", "code"),
                ("layout", "client2"),
            ])
        ))
    }
    fn link(&self, input: &BTreeMap<String, String>) -> Result<LinkedAccount> {
        let code = field(input, "code")
            .and_then(extract_oauth_code)
            .ok_or_else(|| Error::Auth("paste the redirect URL or code".into()))?;
        let (access, refresh, uid) = self.token(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", GOG_REDIRECT),
        ])?;
        let url = format!("{}/userData.json", self.embed_base.trim_end_matches('/'));
        let auth = format!("Bearer {access}");
        let body = check(self.http.get(&url, &[("Authorization", &auth)])?, "GOG")?;
        let j: Value = serde_json::from_str(&body)
            .map_err(|e| Error::Other(format!("gog api: bad json: {e}")))?;
        let id = j
            .get("userId")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or(Some(uid).filter(|u| !u.is_empty()))
            .ok_or_else(|| Error::Other("gog api: no user id".into()))?;
        let name = j
            .get("username")
            .and_then(Value::as_str)
            .map(|n| sanitize_text(n, 64))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("GOG user {id}"));
        Ok(LinkedAccount {
            provider: "gog".into(),
            id: id.clone(),
            label: name,
            config: json!({"user_id": id}),
            secrets: BTreeMap::from([
                ("refresh_token".to_string(), refresh),
                ("access_token".to_string(), access),
            ]),
        })
    }
    fn list_owned(&self, acct: &mut LinkedAccount) -> Result<Vec<DiscoveredGame>> {
        let rt = secret(acct, "refresh_token")?.to_string();
        let (access, refresh, _) = self.token(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", &rt),
            ("redirect_uri", GOG_REDIRECT),
        ])?;
        acct.secrets.insert("access_token".into(), access.clone());
        acct.secrets.insert("refresh_token".into(), refresh);
        let auth = format!("Bearer {access}");
        let mut out = Vec::new();
        let mut page = 1u32;
        loop {
            let url = format!(
                "{}/account/getFilteredProducts?mediaType=1&page={page}",
                self.embed_base.trim_end_matches('/')
            );
            let body = check(self.http.get(&url, &[("Authorization", &auth)])?, "GOG")?;
            let (games, pages) = parse_gog_products(&body)?;
            out.extend(games);
            if page >= pages || page >= 200 {
                break;
            }
            page += 1;
        }
        Ok(out)
    }
}

pub fn parse_gog_products(body: &str) -> Result<(Vec<DiscoveredGame>, u32)> {
    let j: Value =
        serde_json::from_str(body).map_err(|e| Error::Other(format!("gog api: bad json: {e}")))?;
    let products = j
        .get("products")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::Other("gog api: missing products".into()))?;
    let pages = j.get("totalPages").and_then(Value::as_u64).unwrap_or(1) as u32;
    let mut out = Vec::new();
    for p in products {
        let Some(id) = p.get("id").and_then(Value::as_u64).map(|n| n.to_string()) else {
            continue;
        };
        let title = sanitize_text(p.get("title").and_then(Value::as_str).unwrap_or(""), 256);
        if title.is_empty() {
            continue;
        }
        let art = p
            .get("image")
            .and_then(Value::as_str)
            .map(|i| {
                if i.starts_with("//") {
                    format!("https:{i}.jpg")
                } else {
                    format!("{i}.jpg")
                }
            })
            .filter(|u| u.starts_with("https://"));
        out.push(DiscoveredGame {
            xrefs: vec![
                ("gog".into(), id.clone()),
                ("gog_launch_uri".into(), galaxy_uri(&id)),
            ],
            launch: LaunchSpec::Uri(galaxy_uri(&id)),
            external_id: id,
            title,
            install_path: None,
            installed: false,
            playtime_secs: None,
            last_played: None,
            size_bytes: None,
            art_url: art,
        });
    }
    Ok((out, pages))
}

// ---- Epic (legendary) -------------------------------------------------------------------------

pub struct EpicLinker {
    runner: Arc<dyn LegendaryRunner>,
}

impl EpicLinker {
    pub fn new(runner: Arc<dyn LegendaryRunner>) -> Self {
        Self { runner }
    }
    fn path(input_or_cfg: Option<&str>) -> PathBuf {
        PathBuf::from(
            input_or_cfg
                .filter(|s| !s.is_empty())
                .unwrap_or("legendary"),
        )
    }
}

impl AccountLinker for EpicLinker {
    fn provider(&self) -> &'static str {
        "epic"
    }
    fn fields(&self) -> Vec<LinkField> {
        vec![LinkField {
            key: "code",
            label: "Authorization code",
            secret: true,
            help: "The authorizationCode value from the login page",
        }]
    }
    fn instructions(&self) -> &'static str {
        "Epic sign-in uses Legendary (install it from this page first). Open the Epic sign-in page, log in, then paste the authorizationCode. Legendary keeps one login, so linking another Epic account replaces it."
    }
    fn auth_url(&self) -> Option<String> {
        Some("https://legendary.gl/epiclogin".into())
    }
    fn link(&self, input: &BTreeMap<String, String>) -> Result<LinkedAccount> {
        let code = field(input, "code")
            .ok_or_else(|| Error::Auth("paste the authorization code".into()))?;
        // The page shows JSON; accept it pasted whole.
        let code = serde_json::from_str::<Value>(code)
            .ok()
            .and_then(|v| {
                v.get("authorizationCode")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| code.trim_matches('"').to_string());
        let program = Self::path(field(input, "legendary_path"));
        let out = self
            .runner
            .run(
                &program,
                &["auth", "--code", &code],
                Duration::from_secs(60),
            )
            .map_err(crate::epic::friendly_missing)?;
        if !out.success {
            let err = sanitize_text(&out.stderr, 160);
            return Err(Error::Auth(format!("legendary could not sign in: {err}")));
        }
        let text = format!("{}\n{}", out.stdout, out.stderr);
        let name = text
            .split("logged in as")
            .nth(1)
            .map(|r| {
                sanitize_text(
                    r.trim()
                        .trim_matches(['"', '\'', '.'])
                        .split_whitespace()
                        .next()
                        .unwrap_or(""),
                    64,
                )
            })
            .map(|n| n.trim_matches(['"', '\'', '.']).to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Epic account".into());
        Ok(LinkedAccount {
            provider: "epic".into(),
            id: name.to_lowercase().replace(' ', "-"),
            label: name,
            config: json!({"legendary_path": program.to_string_lossy()}),
            secrets: BTreeMap::new(),
        })
    }
    fn list_owned(&self, acct: &mut LinkedAccount) -> Result<Vec<DiscoveredGame>> {
        let mut cfg = ProviderConfig::default();
        if let Some(p) = acct.config.get("legendary_path").and_then(Value::as_str) {
            cfg.options.insert("legendary_path".into(), p.into());
        }
        EpicProvider::new()
            .with_runner(self.runner.clone())
            .list_owned(&cfg)
    }
}

// ---- Xbox -------------------------------------------------------------------------------------

/// Label-only: Microsoft sign-in and XSTS tokens are not implemented, so no owned list is available.
pub struct XboxLinker;

impl AccountLinker for XboxLinker {
    fn provider(&self) -> &'static str {
        "xbox"
    }
    fn fields(&self) -> Vec<LinkField> {
        vec![LinkField {
            key: "account",
            label: "Gamertag",
            secret: false,
            help: "Label only",
        }]
    }
    fn instructions(&self) -> &'static str {
        "Installed Xbox and Game Pass games are found locally. Owned-game lists need Microsoft sign-in, which is not available yet."
    }
    fn link(&self, input: &BTreeMap<String, String>) -> Result<LinkedAccount> {
        let tag = field(input, "account")
            .map(|t| sanitize_text(t, 32))
            .filter(|t| !t.is_empty())
            .ok_or_else(|| Error::NotFound("enter a gamertag".into()))?;
        Ok(LinkedAccount {
            provider: "xbox".into(),
            id: tag.to_lowercase(),
            label: tag,
            config: json!({}),
            secrets: BTreeMap::new(),
        })
    }
    fn list_owned(&self, _acct: &mut LinkedAccount) -> Result<Vec<DiscoveredGame>> {
        Err(Error::Unsupported(
            "Xbox owned-game lists need Microsoft sign-in, which is not available yet".into(),
        ))
    }
}

// ---- registry and install deep links ----------------------------------------------------------

pub struct LinkerRegistry {
    linkers: Vec<Arc<dyn AccountLinker>>,
}

impl LinkerRegistry {
    pub fn new(linkers: Vec<Arc<dyn AccountLinker>>) -> Self {
        Self { linkers }
    }
    pub fn with_transport(http: Arc<dyn Transport>, runner: Arc<dyn LegendaryRunner>) -> Self {
        Self::new(vec![
            Arc::new(SteamLinker::new(http.clone())),
            Arc::new(ItchLinker::new(http.clone())),
            Arc::new(crate::humble::HumbleLinker::new(http.clone())),
            Arc::new(GogLinker::new(http)),
            Arc::new(EpicLinker::new(runner)),
            Arc::new(XboxLinker),
        ])
    }
    pub fn get(&self, provider: &str) -> Option<Arc<dyn AccountLinker>> {
        self.linkers
            .iter()
            .find(|l| l.provider() == provider)
            .cloned()
    }
    pub fn all(&self) -> &[Arc<dyn AccountLinker>] {
        &self.linkers
    }
}

impl Default for LinkerRegistry {
    fn default() -> Self {
        Self::with_transport(Arc::new(UreqTransport::new()), Arc::new(ProcessRunner))
    }
}

/// Deep link that opens the store client at the game's install prompt, where one exists.
pub fn install_uri(provider: &str, external_id: &str, launch: &LaunchSpec) -> Option<String> {
    let id_ok = !external_id.is_empty()
        && external_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    match provider {
        "steam" if external_id.bytes().all(|b| b.is_ascii_digit()) && id_ok => {
            Some(format!("steam://install/{external_id}"))
        }
        "gog" if id_ok => Some(galaxy_uri(external_id)),
        "itch" if id_ok => Some(itch_uri(external_id)),
        "epic" => match launch {
            LaunchSpec::Uri(u) if u.starts_with("com.epicgames.launcher://") => Some(
                u.replace("action=launch", "action=install")
                    .replace("&silent=true", ""),
            ),
            _ => None,
        },
        "xbox" if id_ok => Some(format!("ms-windows-store://pdp/?productid={external_id}")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epic::RunOutput;
    use std::{collections::VecDeque, sync::Mutex};

    /// Scripted (status, body) replies for one URL substring.
    type Rule = (String, VecDeque<(u16, String)>);
    /// A request's URL and headers.
    type Request = (String, Vec<(String, String)>);

    /// Scripted transport: matches the first rule whose substring is in the URL.
    #[derive(Default)]
    struct Mock {
        rules: Mutex<Vec<Rule>>,
        seen: Mutex<Vec<Request>>,
    }

    impl Mock {
        fn on(self, needle: &str, status: u16, body: &str) -> Self {
            self.rules
                .lock()
                .unwrap()
                .push((needle.into(), VecDeque::from([(status, body.to_string())])));
            self
        }
        fn answer(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
            self.seen.lock().unwrap().push((
                url.into(),
                headers
                    .iter()
                    .map(|(a, b)| (a.to_string(), b.to_string()))
                    .collect(),
            ));
            let mut rules = self.rules.lock().unwrap();
            for (n, q) in rules.iter_mut() {
                if url.contains(n.as_str()) {
                    let (status, body) = if q.len() > 1 {
                        q.pop_front().unwrap()
                    } else {
                        q.front().cloned().unwrap()
                    };
                    return Ok(HttpResponse { status, body });
                }
            }
            Ok(HttpResponse {
                status: 404,
                body: String::new(),
            })
        }
    }

    impl Transport for Mock {
        fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
            self.answer(url, headers)
        }
        fn post_form(
            &self,
            url: &str,
            form: &[(&str, &str)],
            headers: &[(&str, &str)],
        ) -> Result<HttpResponse> {
            let r = self.answer(url, headers);
            self.seen
                .lock()
                .unwrap()
                .push((format!("FORM {}", query_string(form)), vec![]));
            r
        }
    }

    fn input(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn steam_ref_parsing() {
        assert_eq!(
            parse_steam_ref("76561198000000001"),
            Some(SteamRef::Id("76561198000000001".into()))
        );
        assert_eq!(
            parse_steam_ref("https://steamcommunity.com/profiles/76561198000000001/"),
            Some(SteamRef::Id("76561198000000001".into()))
        );
        assert_eq!(
            parse_steam_ref("https://steamcommunity.com/id/gaben?x=1"),
            Some(SteamRef::Vanity("gaben".into()))
        );
        assert_eq!(
            parse_steam_ref("gaben"),
            Some(SteamRef::Vanity("gaben".into()))
        );
        assert_eq!(parse_steam_ref("a b"), None);
        assert_eq!(parse_steam_ref(" "), None);
    }

    #[test]
    fn steam_links_by_vanity_and_lists_owned() {
        let mock = Arc::new(
            Mock::default()
                .on("ResolveVanityURL", 200, r#"{"response":{"success":1,"steamid":"76561198000000001"}}"#)
                .on("GetPlayerSummaries", 200, r#"{"response":{"players":[{"personaname":"Kev"}]}}"#)
                .on("GetOwnedGames", 200, r#"{"response":{"game_count":1,"games":[{"appid":220,"name":"Half-Life 2","playtime_forever":60}]}}"#),
        );
        let l = SteamLinker::new(mock.clone());
        let mut a = l
            .link(&input(&[("api_key", "KEY"), ("account", "kev")]))
            .unwrap();
        assert_eq!(
            (a.id.as_str(), a.label.as_str()),
            ("76561198000000001", "Kev")
        );
        assert_eq!(a.secrets["api_key"], "KEY");
        assert!(a.config.get("api_key").is_none());
        let owned = l.list_owned(&mut a).unwrap();
        assert_eq!(owned.len(), 1);
        assert!(!owned[0].installed);
        assert_eq!(owned[0].playtime_secs, Some(3600));
    }

    #[test]
    fn steam_keyless_link_reads_public_profile() {
        let xml = r#"<?xml version="1.0"?><gamesList><steamID64>76561198000000001</steamID64><games>
<game><appID>220</appID><name><![CDATA[Half-Life 2 & Co]]></name><hoursOnRecord>1,234.5</hoursOnRecord></game>
<game><appID>228980</appID><name><![CDATA[Steamworks Common Redistributables]]></name></game>
<game><appID>10</appID><name>Counter-Strike</name></game></games></gamesList>"#;
        let mock = Arc::new(Mock::default().on("/games?xml=1", 200, xml).on(
            "?xml=1",
            200,
            r#"<profile><steamID><![CDATA[Kev]]></steamID></profile>"#,
        ));
        let l = SteamLinker::new(mock);
        let mut a = l.link(&input(&[("steamid", "76561198000000001")])).unwrap();
        assert_eq!(
            (a.id.as_str(), a.label.as_str()),
            ("76561198000000001", "Kev")
        );
        assert!(a.secrets.is_empty());
        let owned = l.list_owned(&mut a).unwrap();
        let names: Vec<_> = owned.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(names, ["Half-Life 2 & Co", "Counter-Strike"]);
        assert_eq!(owned[0].playtime_secs, Some(4_444_200));
        assert!(l.link(&input(&[("steamid", "123")])).is_err());
    }

    #[test]
    fn steam_games_html_variants() {
        let js = r#"<script>var rgGames = [{"appid":220,"name":"Half-Life 2 [Remastered]","hours_forever":"1,234.5"},{"appid":228980,"name":"Steamworks Common Redistributables"}];</script>"#;
        let g = parse_steam_games_html(js).unwrap();
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].title, "Half-Life 2 [Remastered]");
        assert_eq!(g[0].playtime_secs, Some(4_444_200));
        let attr = r#"<div data-profile-gameslist="{&quot;rgGames&quot;:[{&quot;appid&quot;:10,&quot;name&quot;:&quot;CS&quot;,&quot;playtime_forever&quot;:60}],&quot;strProfileName&quot;:&quot;x&quot;}"></div>"#;
        let g = parse_steam_games_html(attr).unwrap();
        assert_eq!(
            (g[0].external_id.as_str(), g[0].playtime_secs),
            ("10", Some(3600))
        );
        let plain = r#"{"games":[{"appid":70,"name":"Half-Life"}]}"#;
        assert_eq!(parse_steam_games_html(plain).unwrap().len(), 1);
        assert!(
            parse_steam_games_html("var rgGames = [];")
                .unwrap()
                .is_empty()
        );
        let e = parse_steam_games_html(
            "<div class=\"profile_private_info\">This profile is private.</div>",
        )
        .unwrap_err();
        assert!(matches!(e, Error::Auth(_)), "{e}");
        assert!(matches!(
            parse_steam_games_html("<html>login</html>"),
            Err(Error::Other(_))
        ));
    }

    #[test]
    fn steam_keyless_falls_back_from_xml_to_profile_page() {
        let mock = Arc::new(
            Mock::default()
                .on("games?xml=1", 200, "<html>nope</html>")
                .on(
                    "games/?tab=all",
                    200,
                    r#"var rgGames = [{"appid":70,"name":"Half-Life"}];"#,
                ),
        );
        let g = public_games(mock.as_ref(), "7656119").unwrap();
        assert_eq!(g[0].title, "Half-Life");
        let mock = Mock::default().on(
            "games?xml=1",
            200,
            "<response><error>This profile is private.</error></response>",
        );
        assert!(matches!(public_games(&mock, "1"), Err(Error::Auth(_))));
    }

    #[test]
    fn steam_games_xml_private_profile_is_an_auth_error() {
        let e = parse_steam_games_xml(
            "<response><error><![CDATA[This profile is private.]]></error></response>",
        )
        .unwrap_err();
        assert!(matches!(e, Error::Auth(_)), "{e}");
    }

    fn get_local(port: u16, path: &str) {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
    }

    #[test]
    fn steam_browser_sign_in_end_to_end() {
        let mock = Arc::new(Mock::default().on(
            "openid/login",
            200,
            "ns:http://specs.openid.net/auth/2.0\nis_valid:true\n",
        ));
        let l = SteamLinker::new(mock);
        assert!(l.supports_browser_sign_in());
        let open = |url: &str| -> Result<()> {
            assert!(url.starts_with("https://steamcommunity.com/openid/login?"));
            let rt = url
                .split("openid.return_to=")
                .nth(1)
                .unwrap()
                .split('&')
                .next()
                .unwrap();
            let rt = urldecode(rt);
            let port: u16 = rt
                .split(':')
                .nth(2)
                .unwrap()
                .split('/')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            let path = rt.split(&format!(":{port}")).nth(1).unwrap().to_string();
            std::thread::spawn(move || {
                get_local(port, "/favicon.ico");
                let cb = format!(
                    "{path}?openid.ns=x&openid.mode=id_res&openid.return_to={}&openid.claimed_id={}",
                    urlencode(&format!("http://127.0.0.1:{port}{path}")),
                    urlencode("https://steamcommunity.com/openid/id/76561198000000001")
                );
                get_local(port, &cb);
            });
            Ok(())
        };
        let got = l.browser_sign_in(&open, Duration::from_secs(10)).unwrap();
        assert_eq!(got["steamid"], "76561198000000001");
    }

    #[test]
    fn steam_browser_sign_in_times_out() {
        let l = SteamLinker::new(Arc::new(Mock::default()));
        let e = l
            .browser_sign_in(&|_| Ok(()), Duration::from_millis(150))
            .unwrap_err();
        assert!(matches!(e, Error::Auth(_)), "{e}");
    }

    #[test]
    fn steam_errors_are_clear() {
        let bad_key = Arc::new(Mock::default().on("GetPlayerSummaries", 403, ""));
        let e = SteamLinker::new(bad_key)
            .link(&input(&[
                ("api_key", "K"),
                ("account", "76561198000000001"),
            ]))
            .unwrap_err();
        assert!(matches!(e, Error::Auth(_)), "{e}");
        let no_vanity =
            Arc::new(Mock::default().on("ResolveVanityURL", 200, r#"{"response":{"success":42}}"#));
        let e = SteamLinker::new(no_vanity)
            .link(&input(&[("api_key", "K"), ("account", "nobody")]))
            .unwrap_err();
        assert!(matches!(e, Error::NotFound(_)));
        let e = SteamLinker::new(Arc::new(Mock::default()))
            .link(&input(&[("account", "x")]))
            .unwrap_err();
        assert!(matches!(e, Error::Auth(_)));
        let private = Arc::new(Mock::default().on("GetOwnedGames", 200, r#"{"response":{}}"#));
        let mut a = LinkedAccount {
            provider: "steam".into(),
            id: "1".into(),
            label: "x".into(),
            config: json!({}),
            secrets: BTreeMap::from([("api_key".into(), "K".into())]),
        };
        assert!(matches!(
            SteamLinker::new(private).list_owned(&mut a),
            Err(Error::Auth(_))
        ));
    }

    #[test]
    fn steam_openid_roundtrip() {
        let url = steam_openid_login_url("http://127.0.0.1:9/cb", "http://127.0.0.1:9");
        assert!(url.starts_with(STEAM_OPENID) && url.contains("openid.mode=checkid_setup"));
        let q = "?openid.ns=http%3A%2F%2Fspecs.openid.net%2Fauth%2F2.0&openid.mode=id_res&openid.claimed_id=https%3A%2F%2Fsteamcommunity.com%2Fopenid%2Fid%2F76561198000000001&openid.sig=abc%2B";
        let ok = Mock::default().on(
            "openid/login",
            200,
            "ns:http://specs.openid.net/auth/2.0\nis_valid:true\n",
        );
        assert_eq!(verify_steam_openid(q, &ok).unwrap(), "76561198000000001");
        let sent = ok.seen.lock().unwrap().last().unwrap().0.clone();
        assert!(
            sent.contains("openid.mode=check_authentication") && sent.contains("openid.sig=abc%2B"),
            "{sent}"
        );
        let bad = Mock::default().on("openid/login", 200, "is_valid:false\n");
        assert!(verify_steam_openid(q, &bad).is_err());
        assert!(
            verify_steam_openid("?openid.claimed_id=https%3A%2F%2Fevil.example%2F1", &ok).is_err()
        );
    }

    #[test]
    fn itch_links_and_pages() {
        let mock = Arc::new(
            Mock::default()
                .on("/profile/owned-keys?page=1", 200, r#"{"owned_keys":[{"game":{"id":10,"title":"Alpha","classification":"game"}}]}"#)
                .on("/profile/owned-keys?page=2", 200, r#"{"owned_keys":[]}"#)
                .on("/profile", 200, r#"{"user":{"id":7,"username":"kev","display_name":"Kevin"}}"#),
        );
        let l = ItchLinker::new(mock.clone());
        let mut a = l.link(&input(&[("api_key", "K")])).unwrap();
        assert_eq!((a.id.as_str(), a.label.as_str()), ("7", "Kevin"));
        let owned = l.list_owned(&mut a).unwrap();
        assert_eq!(owned.len(), 1);
        assert_eq!(owned[0].external_id, "10");
        let seen = mock.seen.lock().unwrap();
        assert_eq!(
            seen[0].1[0],
            ("Authorization".to_string(), "Bearer K".to_string())
        );
    }

    #[test]
    fn itch_rejects_bad_key() {
        let l = ItchLinker::new(Arc::new(Mock::default().on(
            "/profile",
            200,
            r#"{"errors":["invalid key"]}"#,
        )));
        assert!(matches!(
            l.link(&input(&[("api_key", "K")])),
            Err(Error::Auth(_))
        ));
        let l = ItchLinker::new(Arc::new(Mock::default().on("/profile", 401, "")));
        assert!(matches!(
            l.link(&input(&[("api_key", "K")])),
            Err(Error::Auth(_))
        ));
        let l = ItchLinker::new(Arc::new(Mock::default().on("/profile", 500, "")));
        assert!(matches!(
            l.link(&input(&[("api_key", "K")])),
            Err(Error::Other(_))
        ));
    }

    #[test]
    fn oauth_code_extraction() {
        assert_eq!(
            extract_oauth_code(
                "https://embed.gog.com/on_login_success?origin=client&code=AbC123&x=1"
            )
            .as_deref(),
            Some("AbC123")
        );
        assert_eq!(extract_oauth_code("  AbC123 ").as_deref(), Some("AbC123"));
        assert_eq!(extract_oauth_code(""), None);
    }

    fn gog_mock() -> Arc<Mock> {
        Arc::new(
            Mock::default()
                .on("grant_type=authorization_code", 200, r#"{"access_token":"A1","refresh_token":"R1","user_id":"55"}"#)
                .on("grant_type=refresh_token", 200, r#"{"access_token":"A2","refresh_token":"R2","user_id":"55"}"#)
                .on("userData.json", 200, r#"{"userId":"55","username":"kev_gog"}"#)
                .on("page=1", 200, r#"{"totalPages":2,"products":[{"id":1207658930,"title":"Game One","image":"//images.gog.com/abc"}]}"#)
                .on("page=2", 200, r#"{"totalPages":2,"products":[{"id":2,"title":"Game Two"}]}"#),
        )
    }

    #[test]
    fn gog_oauth_link_refresh_and_list() {
        let l = GogLinker::new(gog_mock());
        assert!(l.auth_url().unwrap().contains("response_type=code"));
        let mut a = l
            .link(&input(&[(
                "code",
                "https://embed.gog.com/on_login_success?origin=client&code=XYZ",
            )]))
            .unwrap();
        assert_eq!((a.id.as_str(), a.label.as_str()), ("55", "kev_gog"));
        assert_eq!(a.secrets["refresh_token"], "R1");
        let owned = l.list_owned(&mut a).unwrap();
        assert_eq!(owned.len(), 2);
        assert_eq!(
            owned[0].art_url.as_deref(),
            Some("https://images.gog.com/abc.jpg")
        );
        assert_eq!(
            owned[0].launch,
            LaunchSpec::Uri("goggalaxy://openGameView/1207658930".into())
        );
        assert_eq!(
            a.secrets["refresh_token"], "R2",
            "rotated tokens are handed back for storage"
        );
    }

    #[test]
    fn gog_expired_code_is_auth_error() {
        let l = GogLinker::new(Arc::new(Mock::default().on("/token", 400, "{}")));
        assert!(matches!(
            l.link(&input(&[("code", "old")])),
            Err(Error::Auth(_))
        ));
        assert!(matches!(l.link(&input(&[])), Err(Error::Auth(_))));
    }

    struct FakeRunner(Mutex<Vec<Vec<String>>>, RunOutput);
    impl LegendaryRunner for FakeRunner {
        fn run(&self, _p: &std::path::Path, args: &[&str], _t: Duration) -> Result<RunOutput> {
            self.0
                .lock()
                .unwrap()
                .push(args.iter().map(|s| s.to_string()).collect());
            Ok(self.1.clone())
        }
    }

    #[test]
    fn epic_links_via_legendary() {
        let ok = RunOutput {
            success: true,
            stdout: String::new(),
            stderr: "[cli] INFO: Successfully logged in as \"KevEpic\"".into(),
        };
        let r = Arc::new(FakeRunner(Mutex::new(vec![]), ok));
        let l = EpicLinker::new(r.clone());
        let a = l
            .link(&input(&[("code", r#"{"authorizationCode":"CODE1"}"#)]))
            .unwrap();
        assert_eq!(a.label, "KevEpic");
        assert_eq!(r.0.lock().unwrap()[0], ["auth", "--code", "CODE1"]);
        let bad = Arc::new(FakeRunner(
            Mutex::new(vec![]),
            RunOutput {
                success: false,
                stdout: String::new(),
                stderr: "bad code".into(),
            },
        ));
        assert!(matches!(
            EpicLinker::new(bad).link(&input(&[("code", "x")])),
            Err(Error::Auth(_))
        ));
    }

    #[test]
    fn xbox_is_label_only() {
        let mut a = XboxLinker.link(&input(&[("account", "Kev Tag")])).unwrap();
        assert_eq!(a.label, "Kev Tag");
        assert!(matches!(
            XboxLinker.list_owned(&mut a),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn install_links() {
        let none = LaunchSpec::Provider;
        assert_eq!(
            install_uri("steam", "220", &none).as_deref(),
            Some("steam://install/220")
        );
        assert_eq!(install_uri("steam", "22 0;", &none), None);
        assert_eq!(
            install_uri("gog", "5", &none).as_deref(),
            Some("goggalaxy://openGameView/5")
        );
        assert_eq!(
            install_uri("itch", "10", &none).as_deref(),
            Some("itch://games/10")
        );
        let epic = LaunchSpec::Uri(
            "com.epicgames.launcher://apps/a%3Ab%3Ac?action=launch&silent=true".into(),
        );
        assert_eq!(
            install_uri("epic", "c", &epic).as_deref(),
            Some("com.epicgames.launcher://apps/a%3Ab%3Ac?action=install")
        );
        assert_eq!(install_uri("manual", "x", &none), None);
    }

    #[test]
    fn registry_has_every_store() {
        let reg = LinkerRegistry::default();
        for p in ["steam", "itch", "gog", "epic", "xbox"] {
            assert!(reg.get(p).is_some(), "{p}");
        }
    }

    #[test]
    fn url_codec() {
        assert_eq!(urlencode("a b&c"), "a%20b%26c");
        assert_eq!(urldecode("a%20b+c%2"), "a b c%2");
    }
}
