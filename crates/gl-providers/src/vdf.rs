//! Minimal parser for Valve KeyValues (VDF/ACF) text files.

use std::fmt;

const MAX_DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Str(String),
    Object(Vec<(String, Value)>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParseError {
    pub line: usize,
    pub msg: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "vdf parse error at line {}: {}", self.line, self.msg)
    }
}

impl std::error::Error for ParseError {}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn entries(&self) -> &[(String, Value)] {
        match self {
            Value::Object(v) => v,
            _ => &[],
        }
    }

    /// Case-insensitive lookup of the first entry with this key.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries()
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Value::as_str)
    }
}

enum Tok {
    Str(String),
    Open,
    Close,
    Eof,
}

struct Parser {
    s: Vec<char>,
    i: usize,
    line: usize,
}

impl Parser {
    fn err<T>(&self, msg: &str) -> Result<T, ParseError> {
        Err(ParseError {
            line: self.line,
            msg: msg.to_string(),
        })
    }

    fn skip_trivia(&mut self) {
        while let Some(&c) = self.s.get(self.i) {
            if c == '\n' {
                self.line += 1;
                self.i += 1;
            } else if c.is_whitespace() {
                self.i += 1;
            } else if c == '/' && self.s.get(self.i + 1) == Some(&'/') {
                while self.s.get(self.i).is_some_and(|&c| c != '\n') {
                    self.i += 1;
                }
            } else {
                break;
            }
        }
    }

    fn token(&mut self) -> Result<Tok, ParseError> {
        self.skip_trivia();
        let Some(&c) = self.s.get(self.i) else {
            return Ok(Tok::Eof);
        };
        match c {
            '{' => {
                self.i += 1;
                Ok(Tok::Open)
            }
            '}' => {
                self.i += 1;
                Ok(Tok::Close)
            }
            '"' => {
                self.i += 1;
                let mut out = String::new();
                loop {
                    let Some(&c) = self.s.get(self.i) else {
                        return self.err("unterminated string");
                    };
                    self.i += 1;
                    match c {
                        '"' => return Ok(Tok::Str(out)),
                        '\\' => {
                            let Some(&e) = self.s.get(self.i) else {
                                return self.err("unterminated escape");
                            };
                            self.i += 1;
                            match e {
                                'n' => out.push('\n'),
                                't' => out.push('\t'),
                                '\\' => out.push('\\'),
                                '"' => out.push('"'),
                                other => {
                                    out.push('\\');
                                    out.push(other);
                                }
                            }
                        }
                        '\n' => {
                            self.line += 1;
                            out.push('\n');
                        }
                        c => out.push(c),
                    }
                }
            }
            _ => {
                let start = self.i;
                while self
                    .s
                    .get(self.i)
                    .is_some_and(|&c| !c.is_whitespace() && !matches!(c, '"' | '{' | '}'))
                {
                    self.i += 1;
                }
                Ok(Tok::Str(self.s[start..self.i].iter().collect()))
            }
        }
    }

    fn object(&mut self, depth: usize, top: bool) -> Result<Vec<(String, Value)>, ParseError> {
        if depth > MAX_DEPTH {
            return self.err("nesting too deep");
        }
        let mut out = Vec::new();
        loop {
            match self.token()? {
                Tok::Eof if top => return Ok(out),
                Tok::Eof => return self.err("unexpected end of input, missing '}'"),
                Tok::Close if top => return self.err("unexpected '}'"),
                Tok::Close => return Ok(out),
                Tok::Open => return self.err("unexpected '{'"),
                Tok::Str(key) => match self.token()? {
                    Tok::Str(v) => out.push((key, Value::Str(v))),
                    Tok::Open => {
                        let inner = self.object(depth + 1, false)?;
                        out.push((key, Value::Object(inner)));
                    }
                    _ => return self.err(&format!("missing value for key '{key}'")),
                },
            }
        }
    }
}

/// Parse a document; the returned value is a root object holding the top-level keys.
pub fn parse(input: &str) -> Result<Value, ParseError> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut p = Parser {
        s: input.chars().collect(),
        i: 0,
        line: 1,
    };
    Ok(Value::Object(p.object(0, true)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_pairs() {
        let v = parse(r#""a" "1" "b" "two words""#).unwrap();
        assert_eq!(v.get_str("a"), Some("1"));
        assert_eq!(v.get_str("b"), Some("two words"));
    }

    #[test]
    fn nested_blocks_and_lookup() {
        let v = parse(
            "\"AppState\"\n{\n\t\"appid\"\t\"220\"\n\t\"Inner\"\n\t{\n\t\t\"k\" \"v\"\n\t}\n}\n",
        )
        .unwrap();
        let app = v.get("appstate").unwrap();
        assert_eq!(app.get_str("APPID"), Some("220"));
        assert_eq!(app.get("inner").unwrap().get_str("k"), Some("v"));
    }

    #[test]
    fn escapes() {
        let v = parse(r#""path" "C:\\Games\\Steam" "q" "say \"hi\"" "n" "a\nb\tc" "odd" "x\qy""#)
            .unwrap();
        assert_eq!(v.get_str("path"), Some("C:\\Games\\Steam"));
        assert_eq!(v.get_str("q"), Some("say \"hi\""));
        assert_eq!(v.get_str("n"), Some("a\nb\tc"));
        assert_eq!(v.get_str("odd"), Some("x\\qy"));
    }

    #[test]
    fn comments_and_bom() {
        let src = "\u{feff}// header\n\"a\" \"1\" // trailing\n\"b\" \"http://x//y\"\n";
        let v = parse(src).unwrap();
        assert_eq!(v.get_str("a"), Some("1"));
        assert_eq!(v.get_str("b"), Some("http://x//y"));
    }

    #[test]
    fn unquoted_tokens_and_duplicates() {
        let v = parse("key value\nkey other\nblock{ a b }").unwrap();
        assert_eq!(v.entries().len(), 3);
        assert_eq!(v.get_str("key"), Some("value"));
        assert_eq!(v.get("block").unwrap().get_str("a"), Some("b"));
    }

    #[test]
    fn empty_input_and_empty_values() {
        assert!(parse("").unwrap().entries().is_empty());
        let v = parse(r#""a" "" "o" { }"#).unwrap();
        assert_eq!(v.get_str("a"), Some(""));
        assert!(v.get("o").unwrap().entries().is_empty());
    }

    #[test]
    fn errors_report_line() {
        let e = parse("\"a\" {\n\"b\" \"c\"\n").unwrap_err();
        assert!(e.msg.contains("missing"));
        assert!(parse("\"a\" \"unterminated").is_err());
        assert!(parse("}").is_err());
        assert!(parse("\"a\"").is_err());
        let e = parse("\n\n\"a\" }").unwrap_err();
        assert_eq!(e.line, 3);
    }

    #[test]
    fn depth_is_bounded() {
        let src = "\"a\" {".repeat(200);
        assert!(parse(&src).is_err());
    }
}
