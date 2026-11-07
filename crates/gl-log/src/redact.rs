//! Scrubs secrets from log text. Applied to every byte that reaches a log sink, so even a
//! careless `tracing::debug!("{url}")` cannot leak an API key.

use std::{borrow::Cow, sync::OnceLock};

use regex::Regex;

const MASK: &str = "[redacted]";

struct Rules {
    bearer: Regex,
    pair: Regex,
    query: Regex,
    hex_key: Regex,
    userinfo: Regex,
}

fn rules() -> &'static Rules {
    static R: OnceLock<Rules> = OnceLock::new();
    R.get_or_init(|| Rules {
        // `Bearer abc`, `Basic abc`
        bearer: Regex::new(r"(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=\-]{6,}").unwrap(),
        // `api_key=v`, `"token": "v"`, `password: v`, `Cookie: a=b; c=d` (the rest of the line).
        pair: Regex::new(
            r#"(?i)\b((?:[a-z0-9]+[_-])*(?:api[_-]?key|apikey|key|token|secret|password|passwd|pwd|pin|passcode|session[_-]?id|sessionid|steamloginsecure|authorization|auth|credential|recovery[_-]?key)s?)(["']?\s*[:=]\s*["']?)([^&\s"',;}]+)"#,
        )
        .unwrap(),
        // Query params that carry one-time codes.
        query: Regex::new(r"(?i)([?&](?:code|state|refresh_token|access_token)=)[^&\s]+").unwrap(),
        // A bare 32-char hex string is the shape of a Steam Web API key.
        hex_key: Regex::new(r"\b[0-9A-Fa-f]{32}\b").unwrap(),
        // user:pass@host in URLs.
        userinfo: Regex::new(r"(?i)(\b[a-z][a-z0-9+.\-]*://)[^/\s:@]+:[^/\s@]+@").unwrap(),
    })
}

/// Cookie headers hold many `name=value` pairs; mask everything after the header name.
fn cookie_lines(s: &str) -> Cow<'_, str> {
    let lower = s.to_ascii_lowercase();
    if !lower.contains("cookie") {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    let mut lrest = lower.as_str();
    while let Some(i) = lrest.find("cookie") {
        let after = i + "cookie".len();
        // Optional closing quote, then ':' or '=' marks a header/field.
        let tail = &rest[after..];
        let trimmed = tail.trim_start_matches(['"', '\'']);
        let skipped = tail.len() - trimmed.len();
        let sep = trimmed.trim_start();
        if sep.starts_with(':') || sep.starts_with('=') {
            let ws = trimmed.len() - sep.len();
            let head_end = after + skipped + ws + 1;
            let value_start = head_end + rest[head_end..].len() - rest[head_end..].trim_start().len();
            // The value runs to the end of the line.
            let end = rest[value_start..].find('\n').map(|n| value_start + n).unwrap_or(rest.len());
            out.push_str(&rest[..value_start]);
            out.push_str(MASK);
            rest = &rest[end..];
            lrest = &lrest[end..];
        } else {
            out.push_str(&rest[..after]);
            rest = &rest[after..];
            lrest = &lrest[after..];
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// Replace secrets in `s` with `[redacted]`.
pub fn redact(s: &str) -> String {
    let r = rules();
    let s = cookie_lines(s);
    let s = r.userinfo.replace_all(&s, format!("${{1}}{MASK}@"));
    let s = r.bearer.replace_all(&s, format!("${{1}} {MASK}"));
    let s = r.query.replace_all(&s, format!("${{1}}{MASK}"));
    let s = r.pair.replace_all(&s, |c: &regex::Captures| {
        let v = &c[3];
        // Already masked, or an empty-ish value: leave it.
        if v == MASK || v.starts_with(MASK) { c[0].to_string() } else { format!("{}{}{MASK}", &c[1], &c[2]) }
    });
    r.hex_key.replace_all(&s, MASK).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(s: &str, secret: &str) {
        let out = redact(s);
        assert!(!out.contains(secret), "leaked {secret:?} in {out:?}");
        assert!(out.contains(MASK), "no mask in {out:?}");
    }

    #[test]
    fn query_string_keys() {
        clean("GET https://api.steampowered.com/IPlayerService/GetOwnedGames/v1/?key=ABCDEF0123&steamid=765", "ABCDEF0123");
        clean("url=https://x/y?api_key=s3cr3t&q=1", "s3cr3t");
        clean("redirect https://x/cb?code=onetimecode&state=zzz", "onetimecode");
        let out = redact("https://x/y?key=k1&steamid=7656");
        assert!(out.contains("steamid=7656"), "{out}");
    }

    #[test]
    fn steam_hex_key() {
        clean("using 0123456789ABCDEF0123456789abcdef now", "0123456789ABCDEF0123456789abcdef");
    }

    #[test]
    fn headers_and_json() {
        clean("Authorization: Bearer abcdef.ghijkl.mnop", "abcdef.ghijkl");
        clean(r#"{"access_token":"tok123456","expires":3600}"#, "tok123456");
        clean("password=hunter2 user=kev", "hunter2");
        clean("client_secret: shhh-1234", "shhh-1234");
        clean("pin=4821", "4821");
        clean("recovery_key=AAAA-BBBB-CCCC", "AAAA-BBBB");
        clean("https://user:pw0rd@example.com/x", "pw0rd");
    }

    #[test]
    fn cookies() {
        clean("Cookie: steamLoginSecure=abc123; sessionid=def456\nnext line", "abc123");
        let out = redact("Cookie: a=b; c=d\nnext line");
        assert!(out.ends_with("\nnext line"), "{out}");
        clean(r#"set-cookie="sid=zzz999""#, "zzz999");
    }

    #[test]
    fn ordinary_text_survives() {
        let s = "synced steam: 120 games in 340ms status=200 keyboard focus";
        assert_eq!(redact(s), s);
        assert_eq!(redact("key bindings loaded"), "key bindings loaded");
    }

    #[test]
    fn idempotent() {
        let once = redact("token=abc123 key=zzz999");
        assert_eq!(redact(&once), once);
    }
}
