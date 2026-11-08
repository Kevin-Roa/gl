//! First-run / "Add profile" wizard: steps, validation and transitions. No UI types here, so
//! the whole flow is unit tested. `pages/onboarding.rs` renders it and performs the backend calls.
//!
//! Flow: Welcome (first run only) -> Name -> Color -> Pin -> [Recovery] -> Library -> Done.
//! The profile is created when the Pin step is accepted (the recovery key only exists then),
//! so Back stops at the Recovery step and later: nothing before creation can be re-edited.

use gl_core::Profile;
use serde_json::{Value, json};

pub const NAME_MAX: usize = 24;
pub const PIN_MIN: usize = 4;
pub const PIN_MAX: usize = 6;
/// Longest PIN the unlock screen accepts, so a PIN set before the limit was lowered still works.
pub const PIN_UNLOCK_MAX: usize = 12;

/// Swatch hues in degrees (every 30 degrees).
pub const HUES: [f32; 12] = [0.0, 30.0, 60.0, 90.0, 120.0, 150.0, 180.0, 210.0, 240.0, 270.0, 300.0, 330.0];
pub const HUE_NAMES: [&str; 12] = ["Red", "Orange", "Yellow", "Lime", "Green", "Mint", "Cyan", "Azure", "Blue", "Violet", "Magenta", "Rose"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Welcome,
    Name,
    Color,
    Pin,
    Recovery,
    Library,
    Done,
}

impl Step {
    pub fn label(self) -> &'static str {
        match self {
            Step::Welcome => "Welcome",
            Step::Name => "Name",
            Step::Color => "Color",
            Step::Pin => "PIN",
            Step::Recovery => "Recovery key",
            Step::Library => "Library",
            Step::Done => "Done",
        }
    }

    /// Debug name used by `--page onboarding-<name>`.
    pub fn from_slug(s: &str) -> Option<Step> {
        Some(match s {
            "welcome" => Step::Welcome,
            "name" => Step::Name,
            "color" => Step::Color,
            "pin" => Step::Pin,
            "recovery" => Step::Recovery,
            "library" => Step::Library,
            "done" => Step::Done,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinField {
    Pin,
    Confirm,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoreChoice {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

/// What `next()` decided; the UI performs the side effect for `Create` and `Finish`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Moved to another step.
    Moved,
    /// Create the profile now, then call [`Wizard::created`] or [`Wizard::creation_failed`].
    Create,
    /// Unlock the profile, apply [`Wizard::setup_settings`] and start the first sync.
    Finish,
    /// Stayed put; `Wizard::error` says why.
    Rejected,
}

#[derive(Clone, Debug)]
pub struct Wizard {
    pub step: Step,
    pub first_run: bool,
    existing: Vec<String>,
    pub name: String,
    pub hue: f32,
    hue_touched: bool,
    pub use_pin: bool,
    pub pin: String,
    pub confirm: String,
    pub pin_field: PinField,
    pub profile: Option<Profile>,
    pub recovery_key: Option<String>,
    pub saved: bool,
    pub stores: Vec<StoreChoice>,
    pub folders: Vec<String>,
    /// Stores that can sign in through the browser; ticked ones start sign-in once the profile opens.
    pub signin: Vec<StoreChoice>,
    pub error: Option<String>,
    /// A backend call (create / unlock) is running.
    pub busy: bool,
}

/// Case-insensitive, trimmed, bounded, and not already taken.
pub fn validate_name(name: &str, existing: &[String]) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Enter a name for your profile.".into());
    }
    if n.chars().count() > NAME_MAX {
        return Err(format!("Keep the name to {NAME_MAX} characters or fewer."));
    }
    if n.chars().any(char::is_control) {
        return Err("The name cannot contain control characters.".into());
    }
    if existing.iter().any(|e| e.trim().to_lowercase() == n.to_lowercase()) {
        return Err(format!("A profile named \"{n}\" already exists. Pick another name."));
    }
    Ok(n.to_string())
}

/// Numeric PIN of `PIN_MIN..=PIN_MAX` digits, entered twice.
pub fn validate_pin(pin: &str, confirm: &str) -> Result<(), String> {
    if pin.is_empty() {
        return Err("Enter a PIN, or choose No PIN.".into());
    }
    if !pin.chars().all(|c| c.is_ascii_digit()) {
        return Err("A PIN can only contain digits 0-9.".into());
    }
    let n = pin.chars().count();
    if n < PIN_MIN {
        return Err(format!("Use at least {PIN_MIN} digits."));
    }
    if n > PIN_MAX {
        return Err(format!("Use at most {PIN_MAX} digits."));
    }
    if confirm.is_empty() {
        return Err("Enter the PIN a second time to confirm it.".into());
    }
    if pin != confirm {
        return Err("The two PINs do not match. Enter them again.".into());
    }
    Ok(())
}

/// Swatch index whose hue is closest to `hue`.
pub fn nearest_swatch(hue: f32) -> usize {
    let h = hue.rem_euclid(360.0);
    (0..HUES.len())
        .min_by(|&a, &b| circ_dist(HUES[a], h).total_cmp(&circ_dist(HUES[b], h)))
        .unwrap_or(0)
}

fn circ_dist(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

/// Stable default swatch for a name, so the same name starts on the same color.
pub fn default_hue(name: &str) -> f32 {
    HUES[(gl_core::stable_hash(name.trim()) % HUES.len() as u64) as usize]
}

/// Name ideas for people without a keyboard: the OS user, then generic names, minus taken ones.
pub fn suggested_names(os_user: Option<&str>, existing: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: String| {
        if validate_name(&s, existing).is_ok() && !out.iter().any(|o| o.eq_ignore_ascii_case(&s)) {
            out.push(s);
        }
    };
    if let Some(u) = os_user.map(str::trim).filter(|u| !u.is_empty()) {
        let mut c = u.chars();
        if let Some(f) = c.next() {
            push(f.to_uppercase().chain(c).collect());
        }
    }
    for g in ["Player 1", "Player 2", "Guest"] {
        push(g.to_string());
    }
    out.truncate(4);
    out
}

impl Wizard {
    /// `first_run` includes the welcome step; `stores` is `(provider id, display name)`.
    pub fn new(first_run: bool, existing_names: Vec<String>, stores: Vec<(String, String)>) -> Self {
        Wizard {
            step: if first_run { Step::Welcome } else { Step::Name },
            first_run,
            existing: existing_names,
            name: String::new(),
            hue: 190.0,
            hue_touched: false,
            use_pin: false,
            pin: String::new(),
            confirm: String::new(),
            pin_field: PinField::Pin,
            profile: None,
            recovery_key: None,
            saved: false,
            stores: stores.into_iter().map(|(id, name)| StoreChoice { id, name, enabled: true }).collect(),
            folders: Vec::new(),
            signin: Vec::new(),
            error: None,
            busy: false,
        }
    }

    /// Steps in order for the indicator. Recovery appears when a PIN is (or was) set.
    pub fn steps(&self) -> Vec<Step> {
        let mut v = Vec::new();
        if self.first_run {
            v.push(Step::Welcome);
        }
        v.extend([Step::Name, Step::Color, Step::Pin]);
        if self.has_recovery_step() {
            v.push(Step::Recovery);
        }
        v.extend([Step::Library, Step::Done]);
        v
    }

    fn has_recovery_step(&self) -> bool {
        if self.profile.is_some() { self.recovery_key.is_some() } else { self.use_pin }
    }

    /// Zero-based position and total, for "Step 2 of 6".
    pub fn position(&self) -> (usize, usize) {
        let s = self.steps();
        (s.iter().position(|x| *x == self.step).unwrap_or(0), s.len())
    }

    pub fn created_profile(&self) -> bool {
        self.profile.is_some()
    }

    /// Back button enabled. Before creation Back walks the form; after it, only Library/Done
    /// can step back (to Recovery or Library), never into the already-submitted form.
    pub fn can_back(&self) -> bool {
        if self.busy {
            return false;
        }
        match self.step {
            Step::Welcome | Step::Recovery => false,
            Step::Name => self.first_run,
            Step::Color | Step::Pin | Step::Done => true,
            Step::Library => self.has_recovery_step(),
        }
    }

    /// Back on the first step of the add-profile flow leaves the wizard (to the picker).
    pub fn back_exits(&self) -> bool {
        !self.busy && self.step == Step::Name && !self.first_run
    }

    pub fn back(&mut self) -> bool {
        if !self.can_back() {
            return false;
        }
        self.error = None;
        self.step = match self.step {
            Step::Name => Step::Welcome,
            Step::Color => Step::Name,
            Step::Pin => Step::Color,
            Step::Library => Step::Recovery,
            Step::Done => Step::Library,
            s => s,
        };
        true
    }

    pub fn jump(&mut self, step: Step) {
        self.step = step;
        self.error = None;
    }

    pub fn set_hue(&mut self, hue: f32) {
        self.hue = hue;
        self.hue_touched = true;
    }

    pub fn set_pin_mode(&mut self, use_pin: bool) {
        self.use_pin = use_pin;
        self.error = None;
        if !use_pin {
            self.pin.clear();
            self.confirm.clear();
            self.pin_field = PinField::Pin;
        }
    }

    pub fn active_pin_mut(&mut self) -> &mut String {
        match self.pin_field {
            PinField::Pin => &mut self.pin,
            PinField::Confirm => &mut self.confirm,
        }
    }

    /// On-screen keypad digit for the active field.
    pub fn pin_push(&mut self, c: char) {
        if c.is_ascii_digit() && self.active_pin_mut().chars().count() < PIN_MAX {
            self.active_pin_mut().push(c);
        }
        self.error = None;
    }

    pub fn pin_pop(&mut self) {
        self.active_pin_mut().pop();
        self.error = None;
    }

    /// Keypad OK: Pin field -> Confirm field (if the PIN looks valid); Confirm -> `next()`.
    pub fn pin_ok(&mut self) -> Next {
        if self.pin_field == PinField::Pin {
            match validate_pin(&self.pin, &self.pin) {
                Ok(()) => {
                    self.pin_field = PinField::Confirm;
                    self.error = None;
                    Next::Moved
                }
                Err(e) => {
                    self.error = Some(e);
                    Next::Rejected
                }
            }
        } else {
            self.next()
        }
    }

    pub fn offer_signin(&mut self, stores: Vec<(String, String)>) {
        self.signin = stores.into_iter().map(|(id, name)| StoreChoice { id, name, enabled: false }).collect();
    }

    pub fn toggle_signin(&mut self, i: usize) {
        if let Some(s) = self.signin.get_mut(i) {
            s.enabled = !s.enabled;
        }
    }

    /// Provider ids to sign in to after setup.
    pub fn signin_selected(&self) -> Vec<String> {
        self.signin.iter().filter(|s| s.enabled).map(|s| s.id.clone()).collect()
    }

    pub fn toggle_store(&mut self, i: usize) {
        if let Some(s) = self.stores.get_mut(i) {
            s.enabled = !s.enabled;
        }
    }

    /// Add a games folder (trimmed, de-duplicated). Returns whether the list changed.
    pub fn add_folder(&mut self, path: &str) -> bool {
        let p = path.trim().trim_matches('"').trim();
        if p.is_empty() {
            self.error = Some("Type or paste a folder path, for example D:/Games.".into());
            return false;
        }
        self.error = None;
        if self.folders.iter().any(|f| f == p) {
            return false;
        }
        self.folders.push(p.to_string());
        true
    }

    pub fn remove_folder(&mut self, i: usize) {
        if i < self.folders.len() {
            self.folders.remove(i);
        }
    }

    /// Settings to write after the profile is unlocked: only what differs from the defaults.
    pub fn setup_settings(&self) -> Vec<(String, Value)> {
        // Local scans are opt-in per profile, so a confirmed Library step writes every choice explicitly.
        let mut out: Vec<(String, Value)> = if self.library_untouched() {
            Vec::new()
        } else {
            self.stores.iter().map(|s| (format!("stores.{}.enabled", s.id), json!(s.enabled))).collect()
        };
        if !self.folders.is_empty() {
            out.push(("library.folders".into(), json!(self.folders)));
        }
        out
    }

    /// True when the Library step still has nothing chosen (button reads "Skip").
    pub fn library_untouched(&self) -> bool {
        self.folders.is_empty() && self.signin_selected().is_empty() && self.stores.iter().all(|s| s.enabled)
    }

    /// Validate the current step and advance. Typed text must already be copied into the fields.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Next {
        if self.busy {
            return Next::Rejected;
        }
        self.error = None;
        match self.step {
            Step::Welcome => self.step = Step::Name,
            Step::Name => match validate_name(&self.name, &self.existing) {
                Ok(n) => {
                    self.name = n;
                    if !self.hue_touched {
                        self.hue = default_hue(&self.name);
                    }
                    self.step = Step::Color;
                }
                Err(e) => {
                    self.error = Some(e);
                    return Next::Rejected;
                }
            },
            Step::Color => self.step = Step::Pin,
            Step::Pin => {
                if self.use_pin
                    && let Err(e) = validate_pin(&self.pin, &self.confirm)
                {
                    self.error = Some(e);
                    if self.pin.is_empty() || self.pin.len() < PIN_MIN || !self.pin.chars().all(|c| c.is_ascii_digit()) {
                        self.pin_field = PinField::Pin;
                    } else {
                        self.pin_field = PinField::Confirm;
                    }
                    return Next::Rejected;
                }
                return Next::Create;
            }
            Step::Recovery => {
                if !self.saved {
                    self.error = Some("Tick \"I saved my recovery key\" to continue. It is not shown again.".into());
                    return Next::Rejected;
                }
                self.step = Step::Library;
            }
            Step::Library => self.step = Step::Done,
            Step::Done => return Next::Finish,
        }
        Next::Moved
    }

    /// Mark the `Create` request in flight.
    pub fn begin_create(&mut self) {
        self.busy = true;
        self.error = None;
    }

    /// Backend created the profile; advance to the recovery key (PIN) or the library step.
    pub fn created(&mut self, profile: Profile, recovery_key: Option<String>) {
        self.busy = false;
        self.error = None;
        self.saved = false;
        self.recovery_key = recovery_key.filter(|k| !k.is_empty());
        self.profile = Some(profile);
        self.step = if self.recovery_key.is_some() { Step::Recovery } else { Step::Library };
    }

    pub fn creation_failed(&mut self, msg: impl Into<String>) {
        self.busy = false;
        self.error = Some(msg.into());
    }

    pub fn begin_finish(&mut self) {
        self.busy = true;
        self.error = None;
    }

    /// Unlock failed: stay on Done with the reason; the user can retry.
    pub fn finish_failed(&mut self, msg: impl Into<String>) {
        self.busy = false;
        self.error = Some(msg.into());
    }

    /// PIN to unlock the created profile with (`None` without a PIN).
    pub fn unlock_pin(&self) -> Option<String> {
        (self.use_pin && !self.pin.is_empty()).then(|| self.pin.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gl_core::ProfileId;

    fn wiz(first: bool) -> Wizard {
        Wizard::new(first, vec!["Alex".into()], vec![("steam".into(), "Steam".into()), ("epic".into(), "Epic Games".into())])
    }

    fn profile(pin: bool) -> Profile {
        Profile { id: ProfileId::new("p1"), name: "Kev".into(), hue: 210.0, has_pin: pin }
    }

    #[test]
    fn signin_choices_are_opt_in() {
        let mut w = wiz(true);
        assert!(w.signin_selected().is_empty());
        w.offer_signin(vec![("steam".into(), "Steam".into())]);
        assert!(w.library_untouched());
        w.toggle_signin(0);
        assert_eq!(w.signin_selected(), vec!["steam".to_string()]);
        assert!(!w.library_untouched());
        w.toggle_signin(9);
    }

    #[test]
    fn name_rules() {
        let ex = vec!["Alex".to_string()];
        assert!(validate_name("   ", &ex).is_err());
        assert!(validate_name("alex", &ex).unwrap_err().contains("already exists"));
        assert!(validate_name(&"x".repeat(NAME_MAX + 1), &ex).is_err());
        assert!(validate_name("a\u{7}b", &ex).is_err());
        assert_eq!(validate_name("  Kev  ", &ex).unwrap(), "Kev");
        assert!(validate_name(&"x".repeat(NAME_MAX), &ex).is_ok());
    }

    #[test]
    fn pin_rules() {
        assert!(validate_pin("", "").is_err());
        assert!(validate_pin("12a4", "12a4").is_err());
        assert!(validate_pin("123", "123").is_err());
        assert!(validate_pin(&"1".repeat(PIN_MAX + 1), &"1".repeat(PIN_MAX + 1)).is_err());
        assert!(validate_pin("1234", "").is_err());
        assert!(validate_pin("1234", "1235").unwrap_err().contains("do not match"));
        assert!(validate_pin("1234", "1234").is_ok());
    }

    #[test]
    fn swatches_and_defaults() {
        assert_eq!(nearest_swatch(214.0), 7);
        assert_eq!(nearest_swatch(359.0), 0);
        assert_eq!(nearest_swatch(-10.0), 0);
        assert_eq!(nearest_swatch(-20.0), 11);
        assert_eq!(default_hue("Kev"), default_hue(" Kev "));
        assert!(HUES.contains(&default_hue("Kev")));
    }

    #[test]
    fn suggestions_skip_taken_names() {
        let s = suggested_names(Some("alex"), &["Alex".to_string()]);
        assert!(!s.iter().any(|n| n == "Alex"));
        assert_eq!(s[0], "Player 1");
        assert_eq!(suggested_names(Some("kevin"), &[])[0], "Kevin");
    }

    #[test]
    fn first_run_flow_without_pin() {
        let mut w = wiz(true);
        assert_eq!(w.step, Step::Welcome);
        assert!(!w.can_back(), "nothing before the welcome step");
        assert_eq!(w.next(), Next::Moved);
        assert_eq!(w.step, Step::Name);
        assert!(w.can_back() && !w.back_exits());
        assert_eq!(w.next(), Next::Rejected, "empty name");
        assert!(w.error.is_some() && w.step == Step::Name);
        w.name = "  Kev ".into();
        assert_eq!(w.next(), Next::Moved);
        assert_eq!(w.name, "Kev");
        assert_eq!(w.step, Step::Color);
        assert_eq!(w.hue, default_hue("Kev"));
        assert_eq!(w.next(), Next::Moved);
        assert_eq!(w.step, Step::Pin);
        assert_eq!(w.steps(), vec![Step::Welcome, Step::Name, Step::Color, Step::Pin, Step::Library, Step::Done]);
        assert_eq!(w.next(), Next::Create, "no PIN is fine");
        w.begin_create();
        assert!(w.busy && !w.can_back() && w.next() == Next::Rejected);
        w.created(profile(false), None);
        assert_eq!(w.step, Step::Library, "no recovery step without a PIN");
        assert!(!w.can_back(), "the profile exists now");
        assert!(w.library_untouched());
        assert_eq!(w.next(), Next::Moved);
        assert_eq!(w.step, Step::Done);
        assert!(w.can_back());
        assert_eq!(w.next(), Next::Finish);
        assert_eq!(w.unlock_pin(), None);
    }

    #[test]
    fn picked_hue_survives_the_name_step() {
        let mut w = wiz(false);
        assert_eq!(w.step, Step::Name);
        assert!(w.back_exits() && !w.can_back());
        w.set_hue(270.0);
        w.name = "Kev".into();
        w.next();
        assert_eq!(w.hue, 270.0);
    }

    #[test]
    fn back_walks_the_form_before_creation() {
        let mut w = wiz(true);
        w.next();
        w.name = "Kev".into();
        w.next();
        w.next();
        assert_eq!(w.step, Step::Pin);
        assert!(w.back());
        assert_eq!(w.step, Step::Color);
        assert!(w.back());
        assert_eq!(w.step, Step::Name);
        assert!(w.back());
        assert_eq!(w.step, Step::Welcome);
        assert!(!w.back());
    }

    #[test]
    fn pin_flow_with_mismatch_pad_and_recovery_gate() {
        let mut w = wiz(false);
        w.name = "Kev".into();
        w.next();
        w.next();
        w.set_pin_mode(true);
        assert!(w.steps().contains(&Step::Recovery));
        assert_eq!(w.next(), Next::Rejected, "empty PIN");
        for c in "12".chars() {
            w.pin_push(c);
        }
        assert_eq!(w.pin_ok(), Next::Rejected, "too short");
        w.pin_push('3');
        w.pin_push('4');
        w.pin_push('x');
        assert_eq!(w.pin, "1234", "non-digits ignored");
        assert_eq!(w.pin_ok(), Next::Moved);
        assert_eq!(w.pin_field, PinField::Confirm);
        for c in "1235".chars() {
            w.pin_push(c);
        }
        assert_eq!(w.pin_ok(), Next::Rejected);
        assert!(w.error.as_deref().unwrap().contains("do not match"));
        w.pin_pop();
        w.pin_push('4');
        assert_eq!(w.confirm, "1234");
        assert_eq!(w.pin_ok(), Next::Create);
        w.begin_create();
        w.created(profile(true), Some("ABCD-EFGH".into()));
        assert_eq!(w.step, Step::Recovery);
        assert!(!w.can_back(), "the key must be saved before leaving");
        assert_eq!(w.next(), Next::Rejected, "needs the acknowledgement");
        w.saved = true;
        assert_eq!(w.next(), Next::Moved);
        assert_eq!(w.step, Step::Library);
        assert!(w.can_back(), "Library can show the key again");
        assert!(w.back());
        assert_eq!(w.step, Step::Recovery);
        assert_eq!(w.unlock_pin().as_deref(), Some("1234"));
    }

    #[test]
    fn creation_failure_keeps_the_user_on_the_pin_step() {
        let mut w = wiz(false);
        w.name = "Kev".into();
        w.next();
        w.next();
        assert_eq!(w.next(), Next::Create);
        w.begin_create();
        w.creation_failed("disk full");
        assert_eq!(w.step, Step::Pin);
        assert!(!w.busy && w.error.as_deref() == Some("disk full"));
        assert!(w.can_back());
    }

    #[test]
    fn pin_mode_off_clears_entries() {
        let mut w = wiz(false);
        w.set_pin_mode(true);
        w.pin_push('1');
        w.set_pin_mode(false);
        assert!(w.pin.is_empty() && w.confirm.is_empty());
        w.step = Step::Pin;
        assert_eq!(w.next(), Next::Create);
    }

    #[test]
    fn library_choices_become_settings() {
        let mut w = wiz(false);
        assert!(w.setup_settings().is_empty());
        w.toggle_store(1);
        assert!(w.add_folder("  D:/Games "));
        assert!(!w.add_folder("D:/Games"), "no duplicates");
        assert!(!w.add_folder("   "));
        assert!(w.error.is_some());
        assert!(w.add_folder("\"E:/More\""));
        w.remove_folder(1);
        let s = w.setup_settings();
        assert!(s.contains(&("stores.epic.enabled".to_string(), json!(false))));
        assert_eq!(s.last().unwrap(), &("library.folders".to_string(), json!(["D:/Games"])));
        assert!(!w.library_untouched());
    }

    #[test]
    fn finish_failure_is_retryable() {
        let mut w = wiz(false);
        w.step = Step::Done;
        assert_eq!(w.next(), Next::Finish);
        w.begin_finish();
        w.finish_failed("Incorrect PIN");
        assert!(!w.busy && w.error.is_some());
        assert_eq!(w.next(), Next::Finish);
    }
}
