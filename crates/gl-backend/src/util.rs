use gl_core::{Error, GameId};
use serde_json::Value;
use std::path::PathBuf;

/// Map storage errors to short, user-readable `gl_core` errors.
pub(crate) fn se(e: gl_store::Error) -> Error {
    use gl_store::Error as S;
    match e {
        S::WrongPin => Error::Other("Incorrect PIN".into()),
        S::WrongRecoveryKey => Error::Other("Incorrect recovery key".into()),
        S::PinRequired => Error::Other("This profile is protected by a PIN".into()),
        S::NotFound(s) => Error::NotFound(s),
        S::Crypto(_) => Error::Other("Could not unlock the profile (wrong key or damaged data)".into()),
        S::KeyStore(m) => Error::Other(format!("Key store unavailable: {m}")),
        other => Error::Other(other.to_string()),
    }
}

pub(crate) fn default_hue(id: &GameId) -> (f32, f32) {
    ((gl_core::stable_hash(id.as_str()) % 360) as f32, 0.5)
}

pub(crate) fn as_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.as_str() {
            "true" | "on" | "1" => Some(true),
            "false" | "off" | "0" => Some(false),
            _ => None,
        },
        Value::Number(n) => n.as_f64().map(|x| x != 0.0),
        _ => None,
    }
}

pub(crate) fn as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A list of paths from either a JSON array of strings or one string separated by `;` or newlines.
pub(crate) fn as_paths(v: &Value) -> Vec<PathBuf> {
    let items: Vec<String> = match v {
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        Value::String(s) => s.split([';', '\n']).map(str::to_string).collect(),
        _ => Vec::new(),
    };
    items.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).map(PathBuf::from).collect()
}

/// Split an argument string, honoring double quotes.
pub(crate) fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_split() {
        assert_eq!(split_args("-a \"b c\" d"), vec!["-a", "b c", "d"]);
        assert!(split_args("  ").is_empty());
    }

    #[test]
    fn paths_parse() {
        let v = serde_json::json!(["C:/a", " ", "D:/b"]);
        assert_eq!(as_paths(&v).len(), 2);
        assert_eq!(as_paths(&serde_json::json!("C:/a;D:/b\nE:/c")).len(), 3);
    }
}
