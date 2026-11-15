//! Controller runtime: polls `gl_input::controller::GamepadPoller`, maps buttons through the
//! user's `Bindings` onto `AppRoot::dispatch_nav`, keeps live state for the input tester, and
//! renders glyph hint bars and the Controller settings pane.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use gl_input::controller::{
    Axis, Bindings, Button, GamepadPoller, GlyphSet, InputEvent, RepeatConfig, Rumble, UiAction,
};
use gpui::{
    AnyElement, App, ClickEvent, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, px,
};
use serde_json::Value;

use crate::{
    app::{AppRoot, Nav, Route},
    components::{BtnKind, button},
    schema::Section,
    style::{FONT_MONO, Theme, rgb_hsla},
};

pub const BINDINGS_KEY: &str = "controller.bindings";

/// Every remappable action with its label and the keyboard equivalent shown in hint bars.
pub const UI_ACTIONS: [(UiAction, &str, &str); 11] = [
    (UiAction::Confirm, "Confirm", "Enter"),
    (UiAction::Back, "Back", "Esc"),
    (UiAction::Up, "Up", "Up"),
    (UiAction::Down, "Down", "Down"),
    (UiAction::Left, "Left", "Left"),
    (UiAction::Right, "Right", "Right"),
    (UiAction::PageLeft, "Previous page", "PgUp"),
    (UiAction::PageRight, "Next page", "PgDn"),
    (UiAction::Menu, "Command palette", "Ctrl K"),
    (UiAction::Search, "Search", "/"),
    (UiAction::Context, "Play / context", "P"),
];

pub fn action_label(a: UiAction) -> &'static str {
    UI_ACTIONS.iter().find(|(x, _, _)| *x == a).map_or("?", |(_, l, _)| l)
}

pub fn keyboard_hint(a: UiAction) -> &'static str {
    UI_ACTIONS.iter().find(|(x, _, _)| *x == a).map_or("", |(_, _, k)| k)
}

/// Navigation command for a UI action (`Search` is handled separately).
pub fn ui_nav(a: UiAction) -> Option<Nav> {
    Some(match a {
        UiAction::Confirm => Nav::Accept,
        UiAction::Back => Nav::Back,
        UiAction::Up => Nav::Up,
        UiAction::Down => Nav::Down,
        UiAction::Left => Nav::Left,
        UiAction::Right => Nav::Right,
        UiAction::PageLeft => Nav::PagePrev,
        UiAction::PageRight => Nav::PageNext,
        UiAction::Menu => Nav::Menu,
        UiAction::Context => Nav::Alt,
        UiAction::Search => return None,
    })
}

/// Glyph set from the `controller.glyphs` setting and the detected controller.
pub fn glyph_set(setting: &str, detected: GlyphSet) -> GlyphSet {
    match setting {
        "xbox" => GlyphSet::Xbox,
        "ps" => GlyphSet::PlayStation,
        "nintendo" => GlyphSet::Nintendo,
        _ => match detected {
            GlyphSet::Generic => GlyphSet::Xbox,
            g => g,
        },
    }
}

pub fn glyph_name(g: GlyphSet) -> &'static str {
    match g {
        GlyphSet::Xbox => "Xbox",
        GlyphSet::PlayStation => "PlayStation",
        GlyphSet::Nintendo => "Nintendo",
        GlyphSet::Generic => "Generic",
    }
}

/// Key-repeat timing for a "moves per second" setting.
pub fn repeat_config(rate_per_sec: f64) -> RepeatConfig {
    let rate = rate_per_sec.clamp(1.0, 60.0);
    RepeatConfig { initial_delay: Duration::from_millis(400), interval: Duration::from_secs_f64(1.0 / rate) }
}

pub fn bindings_from_json(v: &Value) -> Bindings {
    serde_json::from_value(v.clone()).unwrap_or_default()
}

pub fn bindings_to_json(b: &Bindings) -> Value {
    serde_json::to_value(b).unwrap_or(Value::Null)
}

pub struct PadState {
    pub poller: Option<GamepadPoller>,
    pub init_error: Option<String>,
    pub name: Option<String>,
    pub detected: GlyphSet,
    pub bindings: Bindings,
    pub pressed: HashSet<Button>,
    pub left: (f32, f32),
    pub right: (f32, f32),
    pub triggers: (f32, f32),
    pub last: Option<String>,
    pub rebinding: Option<UiAction>,
    /// A pad drove the UI this session: hint bars show glyphs.
    pub used: bool,
    pub applied_gen: u64,
    pub rumble_note: Option<String>,
    /// When the running rumble pulse should be stopped.
    pub rumble_until: Option<Instant>,
    /// Dedicated controller test mode: pad buttons only drive the visualization.
    pub test_mode: bool,
    /// Since when the exit combo has been held.
    pub exit_hold: Option<Instant>,
}

/// How long the exit combo must be held to leave controller test mode.
pub const TEST_EXIT_HOLD: Duration = Duration::from_millis(1000);
/// Length of the rumble test pulse.
pub const RUMBLE_PULSE: Duration = Duration::from_millis(450);

/// How the hint bar at the bottom of each page looks (`theme.hint_style`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HintStyle {
    /// Boxed key with its label (the original look).
    #[default]
    Chips,
    /// The key as plain text, no box.
    Plain,
    /// Boxed keys only, without labels.
    Keys,
    /// No hint bar; the page gets the footer row back.
    Hidden,
}

impl HintStyle {
    pub const ALL: [HintStyle; 4] = [Self::Chips, Self::Plain, Self::Keys, Self::Hidden];

    pub fn id(self) -> &'static str {
        match self {
            Self::Chips => "chips",
            Self::Plain => "plain",
            Self::Keys => "keys",
            Self::Hidden => "hidden",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|h| h.id() == id).unwrap_or_default()
    }

    /// Height of the footer row for this style at UI `scale` (nothing when the bar is hidden).
    pub fn footer_height(self, scale: f32) -> f32 {
        if self == Self::Hidden { 0.0 } else { crate::app::footer_height(scale) }
    }
}

/// Hold B (East) or Start+Select to leave the controller test.
pub fn exit_combo_held(pressed: &HashSet<Button>) -> bool {
    pressed.contains(&Button::East) || (pressed.contains(&Button::Start) && pressed.contains(&Button::Select))
}

impl PadState {
    pub fn new() -> Self {
        let (poller, init_error) = match GamepadPoller::new() {
            Ok(p) => (Some(p), None),
            Err(e) => (None, Some(e.to_string())),
        };
        let mut s = Self {
            poller,
            init_error,
            name: None,
            detected: GlyphSet::Generic,
            bindings: Bindings::default(),
            pressed: HashSet::new(),
            left: (0.0, 0.0),
            right: (0.0, 0.0),
            triggers: (0.0, 0.0),
            last: None,
            rebinding: None,
            used: false,
            applied_gen: 0,
            rumble_note: None,
            rumble_until: None,
            test_mode: false,
            exit_hold: None,
        };
        if let Some(p) = &s.poller
            && p.is_connected() {
                s.detected = p.glyphs();
                s.name = Some("Controller".into());
            }
        s
    }

    pub fn connected(&self) -> bool {
        self.poller.as_ref().is_some_and(|p| p.is_connected())
    }

    fn apply_event(&mut self, ev: &InputEvent) {
        match ev {
            InputEvent::Connected { name, glyphs } => {
                self.name = Some(name.clone());
                self.detected = *glyphs;
            }
            InputEvent::Disconnected => {
                self.name = None;
                self.pressed.clear();
                self.left = (0.0, 0.0);
                self.right = (0.0, 0.0);
                self.triggers = (0.0, 0.0);
            }
            InputEvent::ButtonDown { button, repeat } => {
                if !repeat {
                    self.pressed.insert(*button);
                }
            }
            InputEvent::ButtonUp { button } => {
                self.pressed.remove(button);
            }
            InputEvent::Axis { axis, value } => match axis {
                Axis::LeftStickX => self.left.0 = *value,
                Axis::LeftStickY => self.left.1 = *value,
                Axis::RightStickX => self.right.0 = *value,
                Axis::RightStickY => self.right.1 = *value,
                Axis::LeftTrigger => self.triggers.0 = *value,
                Axis::RightTrigger => self.triggers.1 = *value,
            },
        }
    }
}

impl Default for PadState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppRoot {
    pub fn glyphs(&self, cx: &App) -> GlyphSet {
        glyph_set(&self.prefs(cx).string("controller.glyphs"), self.pad.detected)
    }

    pub(crate) fn start_pad_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let wait = match this.update_in(cx, |this, window, cx| this.pad_poll(window, cx)) {
                    Ok(w) => w,
                    Err(_) => break,
                };
                cx.background_executor().timer(wait).await;
            }
        })
        .detach();
    }

    /// Push deadzone and repeat settings into the input processor when they change.
    fn pad_apply_prefs(&mut self, cx: &App) {
        let generation = self.prefs(cx).generation;
        if generation == self.pad.applied_gen {
            return;
        }
        self.pad.applied_gen = generation;
        let (dz, rate) = (self.prefs(cx).num("controller.deadzone"), self.prefs(cx).num("controller.repeat_rate"));
        if let Some(p) = self.pad.poller.as_mut() {
            let proc = p.processor_mut();
            proc.deadzone = (dz / 100.0).clamp(0.0, 0.6) as f32;
            proc.set_repeat(repeat_config(rate));
        }
    }

    /// Timer body: returns the delay until the next poll.
    pub fn pad_poll(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Duration {
        self.pad_apply_prefs(cx);
        self.pad_test_tick(cx);
        let Some(poller) = self.pad.poller.as_mut() else { return Duration::from_secs(5) };
        let events = poller.poll();
        let connected = poller.is_connected();
        if !events.is_empty() {
            let active = window.is_window_active();
            for ev in &events {
                self.pad.apply_event(ev);
                match ev {
                    InputEvent::Connected { name, glyphs } => {
                        self.pad.last = Some(format!("Connected: {name}"));
                        self.toast(format!("Controller connected ({})", glyph_name(*glyphs)), cx);
                    }
                    InputEvent::Disconnected => {
                        self.pad.last = Some("Disconnected".into());
                        self.toast("Controller disconnected", cx);
                    }
                    InputEvent::ButtonDown { button, repeat } => {
                        let g = self.glyphs(cx);
                        if !repeat {
                            self.pad.last = Some(format!("{} pressed", g.label(*button)));
                        }
                        if active {
                            self.pad_button(*button, window, cx);
                        }
                    }
                    _ => {}
                }
            }
            if matches!(self.route, Route::Settings) || self.palette.is_some() {
                cx.notify();
            }
        }
        self.pad_test_tick(cx);
        if connected { Duration::from_millis(12) } else { Duration::from_millis(250) }
    }

    fn pad_button(&mut self, button: Button, window: &mut Window, cx: &mut Context<Self>) {
        if self.pad.test_mode {
            // Test mode: show the press only, never trigger UI actions.
            self.pad.used = true;
            return;
        }
        if let Some(action) = self.pad.rebinding.take() {
            self.pad.bindings.rebind(button, action);
            let v = bindings_to_json(&self.pad.bindings);
            self.persist_setting(BINDINGS_KEY, v, cx);
            let g = self.glyphs(cx);
            self.toast(format!("{} is now {}", action_label(action), g.label(button)), cx);
            cx.notify();
            return;
        }
        let Some(action) = self.pad.bindings.resolve(button) else { return };
        self.pad.used = true;
        self.fx.borrow_mut().visible = true;
        match ui_nav(action) {
            Some(nav) => self.dispatch_nav(nav, window, cx),
            None => self.focus_search(window, cx),
        }
    }

    /// Light haptic tick when confirming with the pad (if rumble is enabled).
    pub fn pad_confirm_tick(&mut self) {
        if !self.pad.used || !self.rumble_enabled {
            return;
        }
        if let Some(p) = self.pad.poller.as_mut() {
            let _ = Rumble::tick(p);
        }
    }

    pub fn pad_rumble_test(&mut self, cx: &mut Context<Self>) {
        if self.pad.rumble_until.is_some() {
            self.pad_stop_rumble();
            self.pad.rumble_note = Some("Rumble stopped".to_string());
            cx.notify();
            return;
        }
        let note = match self.pad.poller.as_mut() {
            Some(p) => match p.rumble(0.8, 0.6, RUMBLE_PULSE) {
                Ok(()) => {
                    self.pad.rumble_until = Some(Instant::now() + RUMBLE_PULSE);
                    "Rumble sent".to_string()
                }
                Err(e) => e.to_string(),
            },
            None => "Gamepad support is unavailable".to_string(),
        };
        self.pad.rumble_note = Some(note);
        cx.notify();
    }

    pub fn pad_stop_rumble(&mut self) {
        self.pad.rumble_until = None;
        if let Some(p) = self.pad.poller.as_mut() {
            p.stop_rumble();
        }
    }

    pub fn pad_enter_test(&mut self, cx: &mut Context<Self>) {
        self.pad.test_mode = true;
        self.pad.exit_hold = None;
        self.pad.rebinding = None;
        cx.notify();
    }

    pub fn pad_exit_test(&mut self, cx: &mut Context<Self>) {
        self.pad.test_mode = false;
        self.pad.exit_hold = None;
        self.pad_stop_rumble();
        cx.notify();
    }

    /// Per-poll upkeep: end finished rumble pulses, track the test-mode exit hold, and leave
    /// test mode when the user navigates away from Settings.
    fn pad_test_tick(&mut self, cx: &mut Context<Self>) {
        if self.pad.rumble_until.is_some_and(|t| Instant::now() >= t) {
            self.pad_stop_rumble();
            cx.notify();
        }
        if !self.pad.test_mode {
            return;
        }
        if !matches!(self.route, Route::Settings) {
            self.pad_exit_test(cx);
            return;
        }
        if exit_combo_held(&self.pad.pressed) {
            let since = *self.pad.exit_hold.get_or_insert_with(Instant::now);
            if since.elapsed() >= TEST_EXIT_HOLD {
                self.pad_exit_test(cx);
            } else {
                cx.notify();
            }
        } else if self.pad.exit_hold.take().is_some() {
            cx.notify();
        }
    }

    pub fn pad_reset_bindings(&mut self, cx: &mut Context<Self>) {
        self.pad.bindings.reset();
        let v = bindings_to_json(&self.pad.bindings);
        self.persist_setting(BINDINGS_KEY, v, cx);
        self.toast("Controller bindings reset", cx);
    }

    // ------------------------------------------------------------------------------------
    // Hint bar
    // ------------------------------------------------------------------------------------

    /// `[key] label` chips. Shows controller glyphs once a pad is in use, else keyboard keys.
    /// The look follows `theme.hint_style` (the page layout drops the footer row when hidden).
    pub fn hint_bar(&self, items: &[(UiAction, &str)], t: &Theme, cx: &App) -> AnyElement {
        let t = *t;
        let style = cx.global::<crate::style::Prefs>().d.hint_style;
        let use_pad = self.pad.used || self.pad.connected();
        let g = self.glyphs(cx);
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(t.s(14.0))
            .gap_y(t.s(4.0))
            .children(items.iter().map(|(action, label)| {
                let key: String = if use_pad {
                    self.pad.bindings.button_for(*action).map(|b| g.label(b).to_string()).unwrap_or_else(|| "-".into())
                } else {
                    keyboard_hint(*action).to_string()
                };
                let key_el = div().h(t.s(18.0)).flex().items_center().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.text);
                // Plain text drops the box around the key; the other styles keep it.
                let key_el = if style == HintStyle::Plain { key_el } else { key_el.px(t.s(6.0)).border_1().border_color(t.border_strong) };
                let row = div().flex().items_center().gap(t.s(6.0)).child(key_el.child(SharedString::from(key)));
                if style == HintStyle::Keys {
                    row
                } else {
                    row.child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(label.to_string())))
                }
            }))
            .into_any_element()
    }

    // ------------------------------------------------------------------------------------
    // Controller settings pane
    // ------------------------------------------------------------------------------------

    pub(crate) fn controller_pane(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let g = self.glyphs(cx);
        let connected = self.pad.connected();
        let status = match (&self.pad.init_error, connected, &self.pad.name) {
            (Some(e), _, _) => format!("Gamepad support unavailable: {e}"),
            (None, true, Some(n)) => format!("{n}  /  {} glyphs", glyph_name(self.pad.detected)),
            (None, true, None) => "Controller connected".to_string(),
            _ => "No controller detected. Plug one in or pair it; keyboard works throughout.".to_string(),
        };
        let rebinding = self.pad.rebinding;
        let rows: Vec<AnyElement> = UI_ACTIONS
            .iter()
            .map(|(action, label, _)| {
                let a = *action;
                let current = self.pad.bindings.button_for(a).map(|b| g.label(b).to_string()).unwrap_or_else(|| "unbound".into());
                let waiting = rebinding == Some(a);
                div()
                    .h(t.target(32.0))
                    .px(t.s(14.0))
                    .flex()
                    .items_center()
                    .gap(t.s(12.0))
                    .border_b_1()
                    .border_color(t.border)
                    .child(div().flex_1().child(SharedString::from(label.to_string())))
                    .child(
                        div()
                            .min_w(t.s(90.0))
                            .h(t.s(22.0))
                            .px(t.s(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(if waiting { t.accent } else { t.border_strong })
                            .text_color(if waiting { t.accent_hi } else { t.text })
                            .font_family(FONT_MONO)
                            .text_size(t.s(11.5))
                            .child(SharedString::from(if waiting { "Press a button...".to_string() } else { current })),
                    )
                    .child(
                        button(SharedString::from(format!("rebind-{a:?}")), if waiting { "Cancel" } else { "Rebind" }, BtnKind::Ghost, &t)
                            .h(t.target(26.0))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.pad.rebinding = if this.pad.rebinding == Some(a) { None } else { Some(a) };
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .py(t.s(14.0))
                    .px(t.s(14.0))
                    .flex()
                    .items_center()
                    .gap(t.s(14.0))
                    .border_b_1()
                    .border_color(t.border)
                    .child(div().w(t.s(8.0)).h(t.s(8.0)).bg(if connected { t.ok } else { t.faint }))
                    .child(div().flex_1().flex().flex_col().gap(t.s(2.0)).child(div().text_size(t.s(14.0)).child("Controller")).child(
                        div().text_size(t.s(11.5)).text_color(t.faint).child(SharedString::from(status)),
                    ))
                    .child(
                        button("rumble-test", if self.pad.rumble_until.is_some() { "Stop rumble" } else { "Test rumble" }, BtnKind::Ghost, &t)
                            .disabled(!connected)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pad_rumble_test(cx))),
                    )
                    .child(if self.pad.test_mode {
                        button("test-exit", "Exit test", BtnKind::Subtle, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pad_exit_test(cx)))
                    } else {
                        button("test-enter", "Test controller", BtnKind::Ghost, &t)
                            .disabled(!connected)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pad_enter_test(cx)))
                    }),
            )
            .children(self.pad.test_mode.then(|| {
                let held = self.pad.exit_hold.map_or(0.0, |s| (s.elapsed().as_secs_f32() / TEST_EXIT_HOLD.as_secs_f32()).min(1.0));
                div()
                    .px(t.s(14.0))
                    .py(t.s(8.0))
                    .flex()
                    .flex_col()
                    .gap(t.s(4.0))
                    .bg(t.accent_dim)
                    .font_family(FONT_MONO)
                    .text_size(t.s(11.0))
                    .text_color(t.text)
                    .child("CONTROLLER TEST MODE: buttons do not navigate. Hold B (or Start+Select) for 1s, press Esc, or click Exit test to leave.")
                    .child(div().h(t.s(4.0)).w_full().bg(t.border).child(div().h_full().w(gpui::relative(held)).bg(t.accent)))
            }))
            .children(self.pad.rumble_note.clone().map(|n| div().px(t.s(14.0)).py(t.s(6.0)).font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.dim).child(SharedString::from(n))))
            .child(div().px(t.s(14.0)).pt(t.s(12.0)).pb(t.s(4.0)).child(crate::components::eyebrow("Button bindings", &t)))
            .children(rows)
            .child(
                div().py(t.s(12.0)).px(t.s(14.0)).child(
                    button("reset-bindings", "Reset bindings", BtnKind::Subtle, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pad_reset_bindings(cx))),
                ),
            )
            .into_any_element()
    }

    /// Live tester: sticks with the deadzone ring, d-pad, face buttons, shoulders, triggers.
    pub(crate) fn controller_preview(&self, t: &Theme, cx: &App) -> AnyElement {
        let t = *t;
        let g = self.glyphs(cx);
        let dz = (self.prefs(cx).num("controller.deadzone") as f32 / 100.0).clamp(0.0, 0.6);
        let rate = self.prefs(cx).num("controller.repeat_rate") as f32;
        let down = |b: Button| self.pad.pressed.contains(&b);
        let key = |b: Button, w: f32| {
            let on = down(b);
            div()
                .min_w(t.s(w))
                .h(t.s(26.0))
                .px(t.s(5.0))
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(if on { t.accent_hi } else { t.border_strong })
                .bg(if on { t.accent } else { rgb_hsla(t.surface, 1.0) })
                .text_color(if on { t.on_accent } else { t.dim })
                .font_family(FONT_MONO)
                .text_size(t.s(10.5))
                .child(SharedString::from(match b {
                    Button::DPadUp => "Up".to_string(),
                    Button::DPadDown => "Dn".to_string(),
                    Button::DPadLeft => "Lt".to_string(),
                    Button::DPadRight => "Rt".to_string(),
                    _ => g.label(b).to_string(),
                }))
        };
        let r = 46.0 * t.scale.min(1.2);
        let stick = |(x, y): (f32, f32), pressed: bool| {
            // Stick Y is positive when pushed up.
            let (dx, dy) = (x * (r - 5.0), -y * (r - 5.0));
            div()
                .relative()
                .w(px(r * 2.0))
                .h(px(r * 2.0))
                .border_1()
                .border_color(if pressed { t.accent_hi } else { t.border_strong })
                .child(div().absolute().left(px(r - r * dz)).top(px(r - r * dz)).w(px(2.0 * r * dz)).h(px(2.0 * r * dz)).border_1().border_color(t.border).bg(t.accent_dim))
                .child(div().absolute().left(px(r + dx - 5.0)).top(px(r + dy - 5.0)).w(px(10.0)).h(px(10.0)).bg(t.accent_hi))
        };
        let trig = |v: f32, b: Button| {
            div()
                .relative()
                .w(t.s(52.0))
                .h(t.s(8.0))
                .border_1()
                .border_color(t.border_strong)
                .child(div().absolute().left_0().top_0().bottom_0().w(px(50.0 * t.scale * (if v > 0.0 { v } else if down(b) { 1.0 } else { 0.0 }))).bg(t.accent))
        };
        let dpad = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.0))
            .child(key(Button::DPadUp, 24.0))
            .child(div().flex().gap(px(2.0)).child(key(Button::DPadLeft, 24.0)).child(key(Button::DPadRight, 24.0)))
            .child(key(Button::DPadDown, 24.0));
        let face = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.0))
            .child(key(Button::North, 24.0))
            .child(div().flex().gap(t.s(26.0)).child(key(Button::West, 24.0)).child(key(Button::East, 24.0)))
            .child(key(Button::South, 24.0));
        div()
            .flex()
            .flex_col()
            .gap(t.s(12.0))
            .child(
                div()
                    .p(t.s(12.0))
                    .bg(t.surface_hsla())
                    .border_1()
                    .border_color(t.border)
                    .flex()
                    .flex_col()
                    .gap(t.s(12.0))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(div().flex().gap(t.s(6.0)).child(key(Button::LeftTrigger, 22.0)).child(key(Button::LeftBumper, 22.0)))
                            .child(div().flex().gap(t.s(6.0)).child(key(Button::RightBumper, 22.0)).child(key(Button::RightTrigger, 22.0))),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(div().flex().flex_col().gap(t.s(4.0)).child(trig(self.pad.triggers.0, Button::LeftTrigger)).child(dpad))
                            .child(div().flex().flex_col().items_center().gap(t.s(6.0)).child(key(Button::Select, 36.0)).child(key(Button::Guide, 36.0)).child(key(Button::Start, 36.0)))
                            .child(div().flex().flex_col().items_end().gap(t.s(4.0)).child(trig(self.pad.triggers.1, Button::RightTrigger)).child(face)),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_around()
                            .items_center()
                            .child(stick(self.pad.left, down(Button::LeftStick)))
                            .child(stick(self.pad.right, down(Button::RightStick))),
                    ),
            )
            .child(
                div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.dim).child(SharedString::from(format!(
                    "Glyphs: {}   deadzone {:.0}%   repeat {:.0}/s",
                    glyph_name(g),
                    dz * 100.0,
                    rate
                ))),
            )
            .child(div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(if self.pad.connected() { t.text } else { t.faint }).child(SharedString::from(
                if self.pad.connected() {
                    format!("Last input: {}", self.pad.last.clone().unwrap_or_else(|| "press any button".into()))
                } else {
                    "No controller. The tester lights up when one is connected.".to_string()
                },
            )))
            .child(div().flex().gap(px(2.0)).children((0..rate.clamp(1.0, 20.0) as usize).map(|_| div().w(t.s(8.0)).h(t.s(12.0)).bg(t.accent))))
            .into_any_element()
    }
}

#[allow(dead_code)]
fn _section(_: Section) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nav_mapping_covers_actions() {
        for (a, _, _) in UI_ACTIONS {
            if a == UiAction::Search {
                assert!(ui_nav(a).is_none());
            } else {
                assert!(ui_nav(a).is_some(), "{a:?}");
            }
        }
        assert_eq!(ui_nav(UiAction::Confirm), Some(Nav::Accept));
        assert_eq!(ui_nav(UiAction::Context), Some(Nav::Alt));
    }

    #[test]
    fn dpad_resolves_through_default_bindings() {
        let b = Bindings::default();
        assert_eq!(b.resolve(Button::DPadDown).and_then(ui_nav), Some(Nav::Down));
        assert_eq!(b.resolve(Button::South).and_then(ui_nav), Some(Nav::Accept));
    }

    #[test]
    fn bindings_roundtrip_through_settings_json() {
        let mut b = Bindings::default();
        b.rebind(Button::North, UiAction::Confirm);
        let v = bindings_to_json(&b);
        let back = bindings_from_json(&v);
        assert_eq!(back.resolve(Button::North), Some(UiAction::Confirm));
        assert_eq!(back.resolve(Button::South), None);
        assert_eq!(bindings_from_json(&Value::Null).resolve(Button::South), Some(UiAction::Confirm));
    }

    #[test]
    fn glyph_override_and_auto() {
        assert_eq!(glyph_set("auto", GlyphSet::PlayStation), GlyphSet::PlayStation);
        assert_eq!(glyph_set("auto", GlyphSet::Generic), GlyphSet::Xbox);
        assert_eq!(glyph_set("nintendo", GlyphSet::Xbox), GlyphSet::Nintendo);
        assert_eq!(glyph_set("ps", GlyphSet::Generic).label(Button::South), "Cross");
    }

    #[test]
    fn repeat_rate_sets_interval() {
        let c = repeat_config(10.0);
        assert_eq!(c.interval, Duration::from_millis(100));
        assert!(repeat_config(0.0).interval <= Duration::from_secs(1));
    }

    #[test]
    fn exit_combo_is_b_or_start_select() {
        let mut p = HashSet::new();
        assert!(!exit_combo_held(&p));
        p.insert(Button::Start);
        assert!(!exit_combo_held(&p));
        p.insert(Button::Select);
        assert!(exit_combo_held(&p));
        assert!(exit_combo_held(&HashSet::from([Button::East])));
    }
}
