//! Gamepad abstraction: buttons, glyphs, bindings, deadzones, key repeat and a `gilrs` poller.

use gilrs::{EventType, GamepadId, Gilrs};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::time::{Duration, Instant};

/// Physical buttons, named by position (`South` is Xbox A / PlayStation Cross / Nintendo B).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Button {
    South,
    East,
    West,
    North,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
    LeftBumper,
    RightBumper,
    LeftTrigger,
    RightTrigger,
    Start,
    Select,
    Guide,
    LeftStick,
    RightStick,
}

impl Button {
    /// Buttons that auto-repeat while held.
    pub fn repeats(self) -> bool {
        matches!(
            self,
            Button::DPadUp
                | Button::DPadDown
                | Button::DPadLeft
                | Button::DPadRight
                | Button::LeftBumper
                | Button::RightBumper
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    LeftStickX,
    LeftStickY,
    RightStickX,
    RightStickY,
    LeftTrigger,
    RightTrigger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GlyphSet {
    Xbox,
    PlayStation,
    Nintendo,
    Generic,
}

impl GlyphSet {
    pub fn detect(controller_name: &str) -> Self {
        let n = controller_name.to_lowercase();
        let has = |keys: &[&str]| keys.iter().any(|k| n.contains(k));
        if has(&["xbox", "xinput", "microsoft", "x-box"]) {
            GlyphSet::Xbox
        } else if has(&[
            "dualsense",
            "dualshock",
            "playstation",
            "ps3",
            "ps4",
            "ps5",
            "sony",
            "wireless controller",
        ]) {
            GlyphSet::PlayStation
        } else if has(&["nintendo", "switch", "joy-con", "joycon", "pro controller"]) {
            GlyphSet::Nintendo
        } else {
            GlyphSet::Generic
        }
    }

    pub fn label(self, button: Button) -> &'static str {
        use Button::*;
        match (self, button) {
            (_, DPadUp) => "D-Pad Up",
            (_, DPadDown) => "D-Pad Down",
            (_, DPadLeft) => "D-Pad Left",
            (_, DPadRight) => "D-Pad Right",
            (_, LeftStick) => "L3",
            (_, RightStick) => "R3",
            (GlyphSet::Xbox, South) => "A",
            (GlyphSet::Xbox, East) => "B",
            (GlyphSet::Xbox, West) => "X",
            (GlyphSet::Xbox, North) => "Y",
            (GlyphSet::Xbox, LeftBumper) => "LB",
            (GlyphSet::Xbox, RightBumper) => "RB",
            (GlyphSet::Xbox, LeftTrigger) => "LT",
            (GlyphSet::Xbox, RightTrigger) => "RT",
            (GlyphSet::Xbox, Start) => "Menu",
            (GlyphSet::Xbox, Select) => "View",
            (GlyphSet::Xbox, Guide) => "Xbox",
            (GlyphSet::PlayStation, South) => "Cross",
            (GlyphSet::PlayStation, East) => "Circle",
            (GlyphSet::PlayStation, West) => "Square",
            (GlyphSet::PlayStation, North) => "Triangle",
            (GlyphSet::PlayStation, LeftBumper) => "L1",
            (GlyphSet::PlayStation, RightBumper) => "R1",
            (GlyphSet::PlayStation, LeftTrigger) => "L2",
            (GlyphSet::PlayStation, RightTrigger) => "R2",
            (GlyphSet::PlayStation, Start) => "Options",
            (GlyphSet::PlayStation, Select) => "Create",
            (GlyphSet::PlayStation, Guide) => "PS",
            (GlyphSet::Nintendo, South) => "B",
            (GlyphSet::Nintendo, East) => "A",
            (GlyphSet::Nintendo, West) => "Y",
            (GlyphSet::Nintendo, North) => "X",
            (GlyphSet::Nintendo, LeftBumper) => "L",
            (GlyphSet::Nintendo, RightBumper) => "R",
            (GlyphSet::Nintendo, LeftTrigger) => "ZL",
            (GlyphSet::Nintendo, RightTrigger) => "ZR",
            (GlyphSet::Nintendo, Start) => "+",
            (GlyphSet::Nintendo, Select) => "-",
            (GlyphSet::Nintendo, Guide) => "Home",
            (GlyphSet::Generic, South) => "South",
            (GlyphSet::Generic, East) => "East",
            (GlyphSet::Generic, West) => "West",
            (GlyphSet::Generic, North) => "North",
            (GlyphSet::Generic, LeftBumper) => "LB",
            (GlyphSet::Generic, RightBumper) => "RB",
            (GlyphSet::Generic, LeftTrigger) => "LT",
            (GlyphSet::Generic, RightTrigger) => "RT",
            (GlyphSet::Generic, Start) => "Start",
            (GlyphSet::Generic, Select) => "Select",
            (GlyphSet::Generic, Guide) => "Guide",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum InputEvent {
    ButtonDown {
        button: Button,
        repeat: bool,
    },
    ButtonUp {
        button: Button,
    },
    /// Stick axes are post-deadzone; stick Y is positive when pushed up.
    Axis {
        axis: Axis,
        value: f32,
    },
    Connected {
        name: String,
        glyphs: GlyphSet,
    },
    Disconnected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UiAction {
    Confirm,
    Back,
    Up,
    Down,
    Left,
    Right,
    PageLeft,
    PageRight,
    Menu,
    Search,
    Context,
}

/// Remappable physical-button to semantic-action table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bindings {
    map: HashMap<Button, UiAction>,
}

impl Default for Bindings {
    fn default() -> Self {
        use Button::*;
        let map = HashMap::from([
            (South, UiAction::Confirm),
            (East, UiAction::Back),
            (West, UiAction::Context),
            (North, UiAction::Search),
            (DPadUp, UiAction::Up),
            (DPadDown, UiAction::Down),
            (DPadLeft, UiAction::Left),
            (DPadRight, UiAction::Right),
            (LeftBumper, UiAction::PageLeft),
            (RightBumper, UiAction::PageRight),
            (Start, UiAction::Menu),
        ]);
        Self { map }
    }
}

impl Bindings {
    pub fn resolve(&self, button: Button) -> Option<UiAction> {
        self.map.get(&button).copied()
    }

    /// Binds `button` to `action`; any other button bound to the same action is unbound.
    pub fn rebind(&mut self, button: Button, action: UiAction) {
        self.map.retain(|_, a| *a != action);
        self.map.insert(button, action);
    }

    pub fn unbind(&mut self, button: Button) {
        self.map.remove(&button);
    }

    pub fn button_for(&self, action: UiAction) -> Option<Button> {
        self.map
            .iter()
            .find(|(_, a)| **a == action)
            .map(|(b, _)| *b)
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Radial deadzone with rescaling so output ramps smoothly from 0 at the threshold to 1 at full tilt.
pub fn radial_deadzone(x: f32, y: f32, threshold: f32) -> (f32, f32) {
    let t = threshold.clamp(0.0, 0.99);
    let mag = (x * x + y * y).sqrt();
    if mag <= t || mag == 0.0 {
        return (0.0, 0.0);
    }
    let scaled = ((mag - t) / (1.0 - t)).min(1.0);
    (x / mag * scaled, y / mag * scaled)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RepeatConfig {
    pub initial_delay: Duration,
    pub interval: Duration,
}

impl Default for RepeatConfig {
    fn default() -> Self {
        Self {
            initial_delay: Duration::from_millis(400),
            interval: Duration::from_millis(100),
        }
    }
}

/// Deterministic key-repeat state machine; `now` is any monotonic offset supplied by the caller.
#[derive(Debug, Default)]
pub struct KeyRepeat {
    pub config: RepeatConfig,
    held: Vec<(Button, Duration)>,
}

impl KeyRepeat {
    pub fn new(config: RepeatConfig) -> Self {
        Self {
            config,
            held: Vec::new(),
        }
    }

    pub fn press(&mut self, button: Button, now: Duration) {
        if !button.repeats() || self.held.iter().any(|(b, _)| *b == button) {
            return;
        }
        self.held.push((button, now + self.config.initial_delay));
    }

    pub fn release(&mut self, button: Button) {
        self.held.retain(|(b, _)| *b != button);
    }

    pub fn release_all(&mut self) {
        self.held.clear();
    }

    /// Returns buttons whose repeat is due; catches up on missed intervals (bounded).
    pub fn tick(&mut self, now: Duration) -> Vec<Button> {
        let interval = self.config.interval.max(Duration::from_millis(1));
        let mut out = Vec::new();
        for (button, next) in &mut self.held {
            let mut n = 0;
            while *next <= now && n < 8 {
                out.push(*button);
                *next += interval;
                n += 1;
            }
            if *next <= now {
                *next = now + interval;
            }
        }
        out
    }
}

/// Converts the left stick into virtual D-pad presses with hysteresis.
#[derive(Debug, Default)]
pub struct StickDpad {
    held: Option<Button>,
}

const STICK_PRESS: f32 = 0.6;
const STICK_RELEASE: f32 = 0.4;

impl StickDpad {
    /// Returns `(release, press)` transitions for the new stick position (y positive = up).
    pub fn update(&mut self, x: f32, y: f32) -> (Option<Button>, Option<Button>) {
        let mag = (x * x + y * y).sqrt();
        let dir = if x.abs() >= y.abs() {
            if x > 0.0 {
                Button::DPadRight
            } else {
                Button::DPadLeft
            }
        } else if y > 0.0 {
            Button::DPadUp
        } else {
            Button::DPadDown
        };
        match self.held {
            Some(h) if mag < STICK_RELEASE => {
                self.held = None;
                (Some(h), None)
            }
            Some(h) if mag >= STICK_PRESS && dir != h => {
                self.held = Some(dir);
                (Some(h), Some(dir))
            }
            None if mag >= STICK_PRESS => {
                self.held = Some(dir);
                (None, Some(dir))
            }
            _ => (None, None),
        }
    }
}

/// Backend-independent event processing: deadzones, stick-as-dpad and repeat.
#[derive(Debug)]
pub struct InputProcessor {
    pub deadzone: f32,
    pub stick_as_dpad: bool,
    repeat: KeyRepeat,
    left: (f32, f32),
    right: (f32, f32),
    dpad: StickDpad,
}

impl Default for InputProcessor {
    fn default() -> Self {
        Self::new(0.15, RepeatConfig::default())
    }
}

impl InputProcessor {
    pub fn new(deadzone: f32, repeat: RepeatConfig) -> Self {
        Self {
            deadzone,
            stick_as_dpad: true,
            repeat: KeyRepeat::new(repeat),
            left: (0.0, 0.0),
            right: (0.0, 0.0),
            dpad: StickDpad::default(),
        }
    }

    pub fn set_repeat(&mut self, config: RepeatConfig) {
        self.repeat.config = config;
    }

    pub fn button(
        &mut self,
        button: Button,
        pressed: bool,
        now: Duration,
        out: &mut Vec<InputEvent>,
    ) {
        if pressed {
            self.repeat.press(button, now);
            out.push(InputEvent::ButtonDown {
                button,
                repeat: false,
            });
        } else {
            self.repeat.release(button);
            out.push(InputEvent::ButtonUp { button });
        }
    }

    pub fn axis(&mut self, axis: Axis, raw: f32, now: Duration, out: &mut Vec<InputEvent>) {
        let (is_left, is_x) = match axis {
            Axis::LeftStickX => (true, true),
            Axis::LeftStickY => (true, false),
            Axis::RightStickX => (false, true),
            Axis::RightStickY => (false, false),
            Axis::LeftTrigger | Axis::RightTrigger => {
                out.push(InputEvent::Axis {
                    axis,
                    value: raw.clamp(0.0, 1.0),
                });
                return;
            }
        };
        let st = if is_left {
            &mut self.left
        } else {
            &mut self.right
        };
        let before = *st;
        if is_x {
            st.0 = raw
        } else {
            st.1 = raw
        }
        let (x, y) = radial_deadzone(st.0, st.1, self.deadzone);
        let (bx, by) = radial_deadzone(before.0, before.1, self.deadzone);
        let (ax, ay) = if is_left {
            (Axis::LeftStickX, Axis::LeftStickY)
        } else {
            (Axis::RightStickX, Axis::RightStickY)
        };
        if x != bx {
            out.push(InputEvent::Axis { axis: ax, value: x });
        }
        if y != by {
            out.push(InputEvent::Axis { axis: ay, value: y });
        }
        if is_left && self.stick_as_dpad {
            let (rel, press) = self.dpad.update(x, y);
            if let Some(b) = rel {
                self.button(b, false, now, out);
            }
            if let Some(b) = press {
                self.button(b, true, now, out);
            }
        }
    }

    pub fn tick(&mut self, now: Duration, out: &mut Vec<InputEvent>) {
        for button in self.repeat.tick(now) {
            out.push(InputEvent::ButtonDown {
                button,
                repeat: true,
            });
        }
    }

    pub fn reset(&mut self) {
        self.repeat.release_all();
        self.left = (0.0, 0.0);
        self.right = (0.0, 0.0);
        self.dpad = StickDpad::default();
    }
}

#[derive(Debug)]
pub enum InputError {
    Unavailable(String),
    NoGamepad,
    Rumble(String),
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InputError::Unavailable(e) => write!(f, "gamepad subsystem unavailable: {e}"),
            InputError::NoGamepad => write!(f, "no gamepad connected"),
            InputError::Rumble(e) => write!(f, "rumble failed: {e}"),
        }
    }
}

impl std::error::Error for InputError {}

/// Haptics sink; magnitudes are 0.0..=1.0.
pub trait Rumble {
    fn rumble(&mut self, strong: f32, weak: f32, duration: Duration) -> Result<(), InputError>;

    /// Stop any rumble in progress.
    fn stop_rumble(&mut self) {}

    /// Short light tick for focus changes / confirmations.
    fn tick(&mut self) -> Result<(), InputError> {
        self.rumble(0.0, 0.4, Duration::from_millis(40))
    }
}

pub struct NullRumble;

impl Rumble for NullRumble {
    fn rumble(&mut self, _: f32, _: f32, _: Duration) -> Result<(), InputError> {
        Ok(())
    }
}

pub struct GamepadPoller {
    gilrs: Gilrs,
    start: Instant,
    active: Option<GamepadId>,
    glyphs: GlyphSet,
    processor: InputProcessor,
    effect: Option<gilrs::ff::Effect>,
}

impl GamepadPoller {
    /// Never panics; returns `Err` when the platform gamepad subsystem cannot start.
    pub fn new() -> Result<Self, InputError> {
        let gilrs = Gilrs::new().map_err(|e| InputError::Unavailable(e.to_string()))?;
        let mut p = Self {
            gilrs,
            start: Instant::now(),
            active: None,
            glyphs: GlyphSet::Generic,
            processor: InputProcessor::default(),
            effect: None,
        };
        if let Some((id, gp)) = p.gilrs.gamepads().next() {
            p.glyphs = GlyphSet::detect(gp.name());
            p.active = Some(id);
        }
        Ok(p)
    }

    pub fn glyphs(&self) -> GlyphSet {
        self.glyphs
    }

    pub fn is_connected(&self) -> bool {
        self.active.is_some()
    }

    pub fn processor_mut(&mut self) -> &mut InputProcessor {
        &mut self.processor
    }

    /// Non-blocking: drains pending events and due key repeats.
    pub fn poll(&mut self) -> Vec<InputEvent> {
        let mut out = Vec::new();
        while let Some(ev) = self.gilrs.next_event() {
            let now = self.start.elapsed();
            match ev.event {
                EventType::Connected => {
                    let name = self.gilrs.gamepad(ev.id).name().to_string();
                    self.glyphs = GlyphSet::detect(&name);
                    self.active = Some(ev.id);
                    out.push(InputEvent::Connected {
                        name,
                        glyphs: self.glyphs,
                    });
                }
                EventType::Disconnected => {
                    if self.active == Some(ev.id) {
                        self.active = self
                            .gilrs
                            .gamepads()
                            .find(|(id, g)| *id != ev.id && g.is_connected())
                            .map(|(id, _)| id);
                        self.processor.reset();
                        out.push(InputEvent::Disconnected);
                    }
                }
                EventType::ButtonPressed(b, _) | EventType::ButtonReleased(b, _) => {
                    let pressed = matches!(ev.event, EventType::ButtonPressed(..));
                    self.active = Some(ev.id);
                    if let Some(button) = map_button(b) {
                        self.processor.button(button, pressed, now, &mut out);
                    }
                }
                EventType::ButtonChanged(b, v, _) => {
                    let axis = match b {
                        gilrs::Button::LeftTrigger2 => Some(Axis::LeftTrigger),
                        gilrs::Button::RightTrigger2 => Some(Axis::RightTrigger),
                        _ => None,
                    };
                    if let Some(axis) = axis {
                        self.processor.axis(axis, v, now, &mut out);
                    }
                }
                EventType::AxisChanged(a, v, _) => {
                    let axis = match a {
                        gilrs::Axis::LeftStickX => Some(Axis::LeftStickX),
                        gilrs::Axis::LeftStickY => Some(Axis::LeftStickY),
                        gilrs::Axis::RightStickX => Some(Axis::RightStickX),
                        gilrs::Axis::RightStickY => Some(Axis::RightStickY),
                        _ => None,
                    };
                    if let Some(axis) = axis {
                        self.processor.axis(axis, v, now, &mut out);
                    }
                }
                _ => {}
            }
        }
        self.processor.tick(self.start.elapsed(), &mut out);
        out
    }
}

impl Rumble for GamepadPoller {
    fn rumble(&mut self, strong: f32, weak: f32, duration: Duration) -> Result<(), InputError> {
        use gilrs::ff::{BaseEffect, BaseEffectType, EffectBuilder, Repeat, Replay, Ticks};
        let id = self.active.ok_or(InputError::NoGamepad)?;
        let mag = |v: f32| (v.clamp(0.0, 1.0) * u16::MAX as f32) as u16;
        let play_for = Ticks::from_ms(duration.as_millis().min(u32::MAX as u128) as u32);
        let replay = Replay {
            play_for,
            ..Default::default()
        };
        let effect = EffectBuilder::new()
            .add_effect(BaseEffect {
                kind: BaseEffectType::Strong {
                    magnitude: mag(strong),
                },
                scheduling: replay,
                envelope: Default::default(),
            })
            .add_effect(BaseEffect {
                kind: BaseEffectType::Weak {
                    magnitude: mag(weak),
                },
                scheduling: replay,
                envelope: Default::default(),
            })
            // gilrs repeats forever by default; bound it to the requested pulse.
            .repeat(Repeat::For(play_for))
            .gamepads(&[id])
            .finish(&mut self.gilrs)
            .map_err(|e| InputError::Rumble(e.to_string()))?;
        effect
            .play()
            .map_err(|e| InputError::Rumble(e.to_string()))?;
        self.effect = Some(effect);
        Ok(())
    }

    fn stop_rumble(&mut self) {
        if let Some(e) = self.effect.take() {
            let _ = e.stop();
        }
    }
}

fn map_button(b: gilrs::Button) -> Option<Button> {
    use gilrs::Button as G;
    Some(match b {
        G::South => Button::South,
        G::East => Button::East,
        G::West => Button::West,
        G::North => Button::North,
        G::DPadUp => Button::DPadUp,
        G::DPadDown => Button::DPadDown,
        G::DPadLeft => Button::DPadLeft,
        G::DPadRight => Button::DPadRight,
        G::LeftTrigger => Button::LeftBumper,
        G::RightTrigger => Button::RightBumper,
        G::LeftTrigger2 => Button::LeftTrigger,
        G::RightTrigger2 => Button::RightTrigger,
        G::Start => Button::Start,
        G::Select => Button::Select,
        G::Mode => Button::Guide,
        G::LeftThumb => Button::LeftStick,
        G::RightThumb => Button::RightStick,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn glyph_detection() {
        assert_eq!(GlyphSet::detect("Xbox Wireless Controller"), GlyphSet::Xbox);
        assert_eq!(GlyphSet::detect("Microsoft X-Box 360 pad"), GlyphSet::Xbox);
        assert_eq!(
            GlyphSet::detect("DualSense Wireless Controller"),
            GlyphSet::PlayStation
        );
        assert_eq!(GlyphSet::detect("PS4 Controller"), GlyphSet::PlayStation);
        assert_eq!(
            GlyphSet::detect("Nintendo Switch Pro Controller"),
            GlyphSet::Nintendo
        );
        assert_eq!(GlyphSet::detect("Logitech F310"), GlyphSet::Generic);
        assert_eq!(GlyphSet::PlayStation.label(Button::South), "Cross");
        assert_eq!(GlyphSet::Nintendo.label(Button::South), "B");
        assert_eq!(GlyphSet::Xbox.label(Button::North), "Y");
    }

    #[test]
    fn bindings_remap_and_unique() {
        let mut b = Bindings::default();
        assert_eq!(b.resolve(Button::South), Some(UiAction::Confirm));
        b.rebind(Button::East, UiAction::Confirm);
        assert_eq!(b.resolve(Button::East), Some(UiAction::Confirm));
        assert_eq!(b.resolve(Button::South), None);
        assert_eq!(b.button_for(UiAction::Confirm), Some(Button::East));
        b.unbind(Button::East);
        assert_eq!(b.button_for(UiAction::Confirm), None);
        b.reset();
        assert_eq!(b, Bindings::default());
        let json = serde_json::to_string(&b).unwrap();
        assert_eq!(serde_json::from_str::<Bindings>(&json).unwrap(), b);
    }

    #[test]
    fn deadzone_radial() {
        assert_eq!(radial_deadzone(0.1, 0.1, 0.2), (0.0, 0.0));
        let (x, y) = radial_deadzone(1.0, 0.0, 0.2);
        assert!((x - 1.0).abs() < 1e-6 && y == 0.0);
        let (x, _) = radial_deadzone(0.6, 0.0, 0.2);
        assert!((x - 0.5).abs() < 1e-6);
        // diagonal at full tilt stays unit-length and direction is preserved
        let (x, y) = radial_deadzone(0.9, 0.9, 0.2);
        assert!(((x * x + y * y).sqrt() - 1.0).abs() < 1e-5 && (x - y).abs() < 1e-6);
        // radial: small off-axis component alone is not zeroed when magnitude is large
        let (_, y) = radial_deadzone(0.9, 0.1, 0.2);
        assert!(y > 0.0);
    }

    #[test]
    fn key_repeat_timing() {
        let mut r = KeyRepeat::new(RepeatConfig {
            initial_delay: ms(400),
            interval: ms(100),
        });
        r.press(Button::DPadDown, ms(1000));
        assert!(r.tick(ms(1399)).is_empty());
        assert_eq!(r.tick(ms(1400)), vec![Button::DPadDown]);
        assert!(r.tick(ms(1450)).is_empty());
        assert_eq!(r.tick(ms(1500)), vec![Button::DPadDown]);
        // a long gap catches up but is bounded
        let burst = r.tick(ms(1900));
        assert_eq!(burst.len(), 4);
        r.release(Button::DPadDown);
        assert!(r.tick(ms(5000)).is_empty());
    }

    #[test]
    fn key_repeat_ignores_non_repeating_and_duplicates() {
        let mut r = KeyRepeat::default();
        r.press(Button::South, ms(0));
        assert!(r.tick(ms(10_000)).is_empty());
        r.press(Button::DPadUp, ms(0));
        r.press(Button::DPadUp, ms(200));
        assert_eq!(r.tick(ms(400)), vec![Button::DPadUp]);
    }

    #[test]
    fn stick_dpad_hysteresis() {
        let mut s = StickDpad::default();
        assert_eq!(s.update(0.3, 0.0), (None, None));
        assert_eq!(s.update(0.9, 0.1), (None, Some(Button::DPadRight)));
        assert_eq!(s.update(0.5, 0.0), (None, None));
        assert_eq!(
            s.update(0.0, 0.9),
            (Some(Button::DPadRight), Some(Button::DPadUp))
        );
        assert_eq!(s.update(0.1, 0.1), (Some(Button::DPadUp), None));
    }

    #[test]
    fn processor_emits_events_and_repeats() {
        let mut p = InputProcessor::new(
            0.2,
            RepeatConfig {
                initial_delay: ms(300),
                interval: ms(50),
            },
        );
        let mut out = Vec::new();
        p.button(Button::DPadRight, true, ms(0), &mut out);
        p.tick(ms(299), &mut out);
        p.tick(ms(300), &mut out);
        p.button(Button::DPadRight, false, ms(320), &mut out);
        p.tick(ms(1000), &mut out);
        assert_eq!(
            out,
            vec![
                InputEvent::ButtonDown {
                    button: Button::DPadRight,
                    repeat: false
                },
                InputEvent::ButtonDown {
                    button: Button::DPadRight,
                    repeat: true
                },
                InputEvent::ButtonUp {
                    button: Button::DPadRight
                },
            ]
        );
    }

    #[test]
    fn processor_stick_deadzone_and_dpad() {
        let mut p = InputProcessor::new(0.2, RepeatConfig::default());
        let mut out = Vec::new();
        p.axis(Axis::LeftStickX, 0.1, ms(0), &mut out);
        assert!(out.is_empty());
        p.axis(Axis::LeftStickX, 1.0, ms(10), &mut out);
        assert!(out.contains(&InputEvent::Axis {
            axis: Axis::LeftStickX,
            value: 1.0
        }));
        assert!(out.contains(&InputEvent::ButtonDown {
            button: Button::DPadRight,
            repeat: false
        }));
        out.clear();
        p.axis(Axis::LeftStickX, 0.0, ms(20), &mut out);
        assert!(out.contains(&InputEvent::ButtonUp {
            button: Button::DPadRight
        }));
        out.clear();
        p.axis(Axis::LeftTrigger, 1.5, ms(30), &mut out);
        assert_eq!(
            out,
            vec![InputEvent::Axis {
                axis: Axis::LeftTrigger,
                value: 1.0
            }]
        );
    }

    #[test]
    fn null_rumble_ok() {
        let mut r = NullRumble;
        assert!(r.tick().is_ok());
    }

    #[test]
    fn poller_construction_does_not_panic() {
        match GamepadPoller::new() {
            Ok(mut p) => {
                let _ = p.poll();
            }
            Err(e) => assert!(!e.to_string().is_empty()),
        }
    }
}
