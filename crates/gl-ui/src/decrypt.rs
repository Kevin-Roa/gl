//! Text "decryption" effect: characters scramble through random glyphs and resolve left to right.
//!
//! Use [`decrypt`] where a title, heading or stat value is built. It returns the string to show for
//! this frame; the app root keeps requesting frames while any text is still resolving
//! (`take_active`). The effect replays when the text for a key changes or a new page is entered
//! ([`new_page`]), and is skipped entirely when the Motion preference is off ([`set_enabled`]).

use gpui::SharedString;
use std::{cell::RefCell, collections::HashMap, time::Instant};

/// Glyphs the scramble draws from (no punctuation that would change a line's width much).
const GLYPHS: &[char] = &[
    'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'K', 'L', 'M', 'N', 'P', 'R', 'S', 'T', 'X', 'Z', '0', '1', '2', '3', '4', '5', '7', '8', '#', '%', '&', '*', '+', '=', '?', '<', '>',
];

/// Milliseconds each character takes to resolve after the one before it.
const STEP_MS: f32 = 28.0;
/// How long a character keeps scrambling before it can resolve.
const LEAD_MS: f32 = 180.0;
/// Upper bound for the whole effect so long titles do not drag.
const MAX_MS: f32 = 900.0;
/// How often the scramble glyphs change.
const TICK_MS: f32 = 55.0;

/// How much text the effect covers. Each level includes the ones before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Titles and headings.
    Title,
    /// Descriptions and summaries.
    Description,
    /// Everything else: playtime, dates, stats and other details.
    Detail,
}

/// Coverage for a `theme.decrypt_scope` choice value.
pub fn scope_level(choice: &str) -> Level {
    match choice {
        "descriptions" => Level::Description,
        "all" => Level::Detail,
        _ => Level::Title,
    }
}

/// Speed multiplier for a `theme.decrypt_speed` choice value.
pub fn speed_factor(choice: &str) -> f32 {
    match choice {
        "slow" => 0.55,
        "fast" => 2.0,
        _ => 1.0,
    }
}

/// Total duration for `chars` characters at normal speed.
pub fn duration_ms(chars: usize) -> f32 {
    (LEAD_MS + STEP_MS * chars as f32).min(MAX_MS)
}

/// The text at `elapsed_ms` since the start: a resolved prefix followed by scrambled glyphs.
/// Spaces and line breaks are kept so word shapes stay put. Pure and deterministic for a seed.
pub fn scramble(target: &str, elapsed_ms: f32, seed: u64) -> String {
    let n = target.chars().count();
    if n == 0 || elapsed_ms >= duration_ms(n) {
        return target.to_string();
    }
    // Squeeze long strings so the last character resolves by `duration_ms`.
    let step = if n > 1 { ((duration_ms(n) - LEAD_MS) / n as f32).min(STEP_MS) } else { 0.0 };
    let tick = (elapsed_ms / TICK_MS) as u64;
    target
        .chars()
        .enumerate()
        .map(|(i, c)| {
            if c.is_whitespace() || elapsed_ms >= LEAD_MS + step * i as f32 {
                c
            } else {
                GLYPHS[(mix(seed ^ tick.wrapping_mul(0x9E37_79B9) ^ (i as u64).wrapping_mul(0x85EB_CA6B)) % GLYPHS.len() as u64) as usize]
            }
        })
        .collect()
}

fn mix(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^ (x >> 33)
}

struct Entry {
    target: String,
    start: Instant,
    epoch: u64,
}

#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    epoch: u64,
    enabled: bool,
    speed: f32,
    scope: Option<Level>,
    active: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State { enabled: true, speed: 1.0, scope: Some(Level::Title), ..State::default() });
}

/// Turn the effect on or off (the Motion preference). Off shows text as-is.
pub fn set_enabled(on: bool) {
    STATE.with(|s| s.borrow_mut().enabled = on);
}

/// Set the playback speed multiplier (1.0 is normal; larger resolves faster).
pub fn set_speed(speed: f32) {
    STATE.with(|s| s.borrow_mut().speed = speed.clamp(0.1, 10.0));
}

/// Set how much text is covered (the `theme.decrypt_scope` preference).
pub fn set_scope(level: Level) {
    STATE.with(|s| s.borrow_mut().scope = Some(level));
}

/// A new page was entered: every key replays its effect the next time it is drawn.
pub fn new_page() {
    STATE.with(|s| s.borrow_mut().epoch += 1);
}

/// True (once) if some text was still resolving during the frame just built; the caller should
/// request another frame.
pub fn take_active() -> bool {
    STATE.with(|s| std::mem::take(&mut s.borrow_mut().active))
}

/// Text to draw now for the element identified by `key`. Keys must be unique per place on screen
/// (for example `"game.title"`); the same key with new text restarts the effect.
pub fn decrypt(key: &str, text: &str) -> SharedString {
    decrypt_at(Level::Title, key, text)
}

/// Like [`decrypt`] for text of the given `level`; shown as-is when the scope preference does not
/// reach that level.
pub fn decrypt_at(level: Level, key: &str, text: &str) -> SharedString {
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        if !st.enabled || text.is_empty() || level > st.scope.unwrap_or(Level::Title) {
            return SharedString::from(text.to_string());
        }
        let epoch = st.epoch;
        let now = Instant::now();
        let fresh = st.entries.get(key).is_none_or(|e| e.target != text || e.epoch != epoch);
        if fresh {
            st.entries.insert(key.to_string(), Entry { target: text.to_string(), start: now, epoch });
        }
        let e = &st.entries[key];
        let ms = now.duration_since(e.start).as_secs_f32() * 1000.0 * st.speed;
        if ms >= duration_ms(text.chars().count()) {
            return SharedString::from(text.to_string());
        }
        let seed = key.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
        let out = scramble(text, ms, seed);
        st.active = true;
        SharedString::from(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_scrambled_and_ends_resolved() {
        let t = "Hollow Knight";
        let start = scramble(t, 0.0, 7);
        assert_ne!(start, t);
        assert_eq!(start.chars().count(), t.chars().count());
        assert_eq!(start.chars().nth(6), Some(' '), "spaces stay");
        assert_eq!(scramble(t, duration_ms(t.len()), 7), t);
        assert_eq!(scramble(t, 99999.0, 7), t);
    }

    #[test]
    fn resolves_left_to_right() {
        let t = "ABCDEFGHIJ";
        let mid = scramble(t, LEAD_MS + STEP_MS * 4.5, 3);
        let resolved = mid.chars().zip(t.chars()).take_while(|(a, b)| a == b).count();
        assert!(resolved >= 4, "{mid}");
        // Everything after the resolved prefix is still scrambled glyphs (never partially resolved out of order).
        assert!(mid.chars().skip(6).all(|c| GLYPHS.contains(&c)), "{mid}");
    }

    #[test]
    fn deterministic_and_bounded() {
        assert_eq!(scramble("Title", 50.0, 1), scramble("Title", 50.0, 1));
        assert!(duration_ms(1000) <= MAX_MS);
        assert_eq!(scramble("", 0.0, 1), "");
        let long = "x".repeat(200);
        assert_eq!(scramble(&long, MAX_MS, 1), long);
    }

    #[test]
    fn speed_factors_order() {
        assert!(speed_factor("slow") < speed_factor("normal"));
        assert!(speed_factor("normal") < speed_factor("fast"));
        assert_eq!(speed_factor("bogus"), 1.0);
    }

    #[test]
    fn scope_limits_levels() {
        assert_eq!(scope_level("titles"), Level::Title);
        assert_eq!(scope_level("descriptions"), Level::Description);
        assert_eq!(scope_level("all"), Level::Detail);
        assert_eq!(scope_level("bogus"), Level::Title);
        set_enabled(true);
        set_speed(1.0);
        set_scope(Level::Title);
        assert_eq!(decrypt_at(Level::Description, "scope.d", "Some summary").as_ref(), "Some summary");
        assert_eq!(decrypt_at(Level::Detail, "scope.x", "12 h").as_ref(), "12 h");
        set_scope(Level::Detail);
        assert_ne!(decrypt_at(Level::Detail, "scope.y", "12 hours").as_ref(), "12 hours");
        take_active();
        set_scope(Level::Title);
    }

    #[test]
    fn disabled_and_replay() {
        set_enabled(false);
        assert_eq!(decrypt("k", "Hello").as_ref(), "Hello");
        assert!(!take_active());
        set_enabled(true);
        set_speed(1.0);
        let first = decrypt("k", "Hello");
        assert_ne!(first.as_ref(), "Hello");
        assert!(take_active());
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert_eq!(decrypt("k", "Hello").as_ref(), "Hello");
        assert!(!take_active());
        new_page();
        assert_ne!(decrypt("k", "Hello").as_ref(), "Hello");
        // New text restarts.
        take_active();
        assert_ne!(decrypt("k", "Other text").as_ref(), "Other text");
    }
}
