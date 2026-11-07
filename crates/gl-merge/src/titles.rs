//! Title keys used for matching. Builds on `gl_core::normalize_title`.

use gl_core::normalize_title;

const EDITION_SUFFIXES: &[&str] = &[
    "digital deluxe edition",
    "game of the year edition",
    "legendary edition",
    "anniversary edition",
    "collectors edition",
    "definitive edition",
    "enhanced edition",
    "complete edition",
    "standard edition",
    "premium edition",
    "ultimate edition",
    "special edition",
    "digital edition",
    "deluxe edition",
    "gold edition",
    "goty edition",
    "game of the year",
    "goty",
];

/// Extract a `(YYYY)` year from a title, returning the title without it.
pub fn split_year(title: &str) -> (String, Option<i32>) {
    let b = title.as_bytes();
    for i in 0..b.len().saturating_sub(5) {
        if b[i] == b'(' && b[i + 5] == b')' && b[i + 1..i + 5].iter().all(u8::is_ascii_digit) {
            let y: i32 = title[i + 1..i + 5].parse().unwrap_or(0);
            if (1950..=2100).contains(&y) {
                let rest = format!("{}{}", &title[..i], &title[i + 6..]);
                return (rest, Some(y));
            }
        }
    }
    (title.to_string(), None)
}

fn roman(tok: &str) -> Option<&'static str> {
    Some(match tok {
        "ii" => "2",
        "iii" => "3",
        "iv" => "4",
        "vi" => "6",
        "vii" => "7",
        "viii" => "8",
        "ix" => "9",
        _ => return None,
    })
}

/// Aggressive key: no year, no edition noise, no leading "the"/"and", roman numerals as digits.
pub fn match_key(title: &str) -> String {
    let (t, _) = split_year(title);
    let mut n = normalize_title(&t);
    loop {
        let before = n.len();
        for s in EDITION_SUFFIXES {
            if let Some(rest) = n.strip_suffix(s).and_then(|r| r.strip_suffix(' ')) {
                n = rest.trim_end().to_string();
            }
        }
        if n.len() == before {
            break;
        }
    }
    let toks: Vec<&str> = n
        .split(' ')
        .enumerate()
        .filter(|(i, t)| !(*i == 0 && *t == "the") && *t != "and" && !t.is_empty())
        .map(|(_, t)| roman(t).unwrap_or(t))
        .collect();
    if toks.is_empty() {
        normalize_title(title)
    } else {
        toks.join(" ")
    }
}

/// Digit tokens of a key (sequel numbers); keys with different sets are different games.
pub fn number_tokens(key: &str) -> Vec<&str> {
    let mut v: Vec<&str> = key
        .split(' ')
        .filter(|t| t.chars().all(|c| c.is_ascii_digit()) && !t.is_empty())
        .collect();
    v.sort_unstable();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(
            match_key("The Witcher 3: Wild Hunt - Game of the Year Edition"),
            "witcher 3 wild hunt"
        );
        assert_eq!(match_key("DOOM Eternal Standard Edition"), "doom eternal");
        assert_eq!(match_key("Half-Life II"), match_key("Half-Life 2"));
        assert_eq!(match_key("Ratchet & Clank"), match_key("Ratchet and Clank"));
        assert_eq!(match_key("Cyberpunk 2077 (2020)"), "cyberpunk 2077");
        assert_ne!(match_key("Witcher 2"), match_key("Witcher 3"));
    }

    #[test]
    fn year_split() {
        assert_eq!(split_year("Tomb Raider (2013)").1, Some(2013));
        assert_eq!(split_year("Tomb Raider (ABCD)").1, None);
        assert_eq!(number_tokens("fallout 4 goty 76"), vec!["4", "76"]);
    }
}
