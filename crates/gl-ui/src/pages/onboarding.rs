//! First-run onboarding and "Add profile" wizard. State and rules live in
//! [`crate::onboarding`]; this file renders the steps, routes keyboard / controller input and
//! performs the backend calls (create, unlock, first sync).

use gl_art::Mask;
use gl_core::{Profile, ProfileId};
use gl_input::controller::UiAction;
use gpui::{
    AnyElement, ClickEvent, ClipboardItem, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, point, px,
};
use gpui_base::Button;

use crate::{
    app::{AppRoot, Nav},
    components::{BtnKind, InputOutcome, InputState, button, chip, dither_bar, eyebrow, hairline, input_box, segmented, tag, toggle},
    focus::{NodeKind, add_scroller, tracker},
    onboarding::{HUES, HUE_NAMES, NAME_MAX, Next, PIN_MAX, PinField, Step, Wizard, nearest_swatch, suggested_names},
    style::{FONT_MONO, Theme, rgb_hsla, transparent},
};

/// Wizard state held by the app while onboarding is on screen (over the profile picker route).
pub struct Onboard {
    pub wiz: Wizard,
    pub name: InputState,
    pub pin: InputState,
    pub confirm: InputState,
    pub folder: InputState,
    pub copied: bool,
    /// Read-only field showing the recovery key, so it can be selected and copied.
    pub key_view: InputState,
    pub scroll: gpui::ScrollHandle,
    pub suggestions: Vec<String>,
}

impl Onboard {
    fn inputs(&self) -> [&InputState; 4] {
        [&self.name, &self.pin, &self.confirm, &self.folder]
    }
}

/// Profiles that make up the picker's "taken names" list.
fn taken_names(profiles: &[Profile]) -> Vec<String> {
    profiles.iter().map(|p| p.name.clone()).collect()
}

impl AppRoot {
    // ----- lifecycle ---------------------------------------------------------------------

    /// Open the wizard. `first_run` adds the welcome step (no profiles exist yet).
    pub fn start_onboarding(&mut self, first_run: bool, window: &mut Window, cx: &mut Context<Self>) {
        let profiles = self.backend.list_profiles();
        let stores: Vec<(String, String)> = self.backend.providers().into_iter().filter(|(id, _)| id != "manual" && id != "emu").collect();
        let existing = taken_names(&profiles);
        let masked = |cx: &mut Context<Self>| {
            let mut i = InputState::new(cx.focus_handle());
            i.set_masked(true);
            i.set_digits(PIN_MAX);
            i
        };
        let os_user = std::env::var("USERNAME").or_else(|_| std::env::var("USER")).ok();
        self.onboard = Some(Onboard {
            suggestions: suggested_names(os_user.as_deref(), &existing),
            wiz: {
                let mut wiz = Wizard::new(first_run, existing, stores);
                wiz.offer_signin(self.backend.link_methods().into_iter().filter(|m| m.browser_sign_in).map(|m| (m.provider.clone(), crate::stores::store_name(&m.provider).into_owned())).collect());
                wiz
            },
            name: InputState::new(cx.focus_handle()),
            pin: masked(cx),
            confirm: masked(cx),
            folder: InputState::new(cx.focus_handle()),
            copied: false,
            key_view: InputState::new_readonly(cx.focus_handle()),
            scroll: gpui::ScrollHandle::new(),
        });
        self.profiles = profiles;
        self.ob_entered(window, cx);
    }

    /// Reset focus and scroll for the step that just appeared.
    fn ob_entered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        {
            let mut f = self.fx.borrow_mut();
            f.focused = None;
        }
        self.fx_restore.remove(&crate::focus::page_id(&crate::app::Route::Profiles));
        let Some(ob) = self.onboard.as_ref() else { return };
        ob.scroll.set_offset(point(px(0.0), px(0.0)));
        if ob.wiz.step == Step::Name {
            window.focus(&ob.name.focus, cx);
            self.fx_focus_key("ob-name", cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// Default focus targets per step (first one painted wins).
    pub fn ob_default_keys(&self) -> Vec<String> {
        let Some(ob) = &self.onboard else { return vec![] };
        match ob.wiz.step {
            Step::Name => vec!["ob-name".into()],
            Step::Color => vec![format!("ob-hue-{}", nearest_swatch(ob.wiz.hue)), "ob-next".into()],
            Step::Pin => vec![format!("ob-pinmode-{}", ob.wiz.use_pin as usize)],
            Step::Recovery => vec!["ob-copy".into(), "ob-next".into()],
            _ => vec!["ob-next".into()],
        }
    }

    /// Copy typed text into the wizard (typing and IME bypass key events).
    pub fn ob_sync(&mut self) {
        let Some(ob) = self.onboard.as_mut() else { return };
        let (n, p, c) = (ob.name.text(), ob.pin.text(), ob.confirm.text());
        if n != ob.wiz.name {
            ob.wiz.name = n;
            ob.wiz.error = None;
        }
        if p != ob.wiz.pin {
            ob.wiz.pin = p;
            ob.wiz.error = None;
        }
        if c != ob.wiz.confirm {
            ob.wiz.confirm = c;
            ob.wiz.error = None;
        }
    }

    /// Push wizard-side edits (keypad) back into the fields.
    fn ob_push(&mut self) {
        let Some(ob) = self.onboard.as_mut() else { return };
        if ob.pin.text() != ob.wiz.pin {
            ob.pin.set(&ob.wiz.pin.clone());
        }
        if ob.confirm.text() != ob.wiz.confirm {
            ob.confirm.set(&ob.wiz.confirm.clone());
        }
    }

    pub fn ob_text_focused(&self, window: &Window) -> bool {
        self.onboard.as_ref().is_some_and(|o| o.inputs().iter().any(|i| i.focus.is_focused(window)))
    }

    pub fn ob_poll_inputs(&mut self) {
        if let Some(ob) = &self.onboard {
            for i in ob.inputs() {
                i.take_external();
            }
        }
    }

    // ----- navigation --------------------------------------------------------------------

    /// Controller / keyboard navigation while the wizard is open. Directions are handled by the
    /// spatial focus graph before this is reached; this is the Accept / Back fallback.
    pub fn onboard_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        match nav {
            Nav::Back => self.onboard_back(window, cx),
            Nav::Accept => self.onboard_next(window, cx),
            _ => {}
        }
        cx.notify();
    }

    /// Leave a text field so arrows and the pad move focus instead of the caret.
    pub fn ob_blur_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ob_text_focused(window) {
            window.focus(&self.focus, cx);
        }
    }

    pub fn onboard_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ob_sync();
        let Some(ob) = self.onboard.as_mut() else { return };
        if ob.wiz.busy {
            return;
        }
        if ob.wiz.back_exits() {
            self.onboard = None;
            self.fx.borrow_mut().focused = None;
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        if ob.wiz.back() {
            self.ob_entered(window, cx);
        } else if ob.wiz.created_profile() {
            ob.wiz.error = Some("Your profile is already created. Continue to finish setting up.".into());
        }
        cx.notify();
    }

    pub fn onboard_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ob_sync();
        let Some(ob) = self.onboard.as_mut() else { return };
        match ob.wiz.next() {
            Next::Moved => self.ob_entered(window, cx),
            Next::Rejected => {
                if ob.wiz.step == Step::Pin {
                    let f = if ob.wiz.pin_field == PinField::Pin { ob.pin.focus.clone() } else { ob.confirm.focus.clone() };
                    window.focus(&f, cx);
                }
            }
            Next::Create => self.ob_create(window, cx),
            Next::Finish => self.ob_finish(window, cx),
        }
        cx.notify();
    }

    fn ob_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ob) = self.onboard.as_mut() else { return };
        ob.wiz.begin_create();
        let (name, hue, pin) = (ob.wiz.name.clone(), ob.wiz.hue, ob.wiz.unlock_pin());
        self.run_bg(
            window,
            cx,
            move |b| b.create_profile_full(&name, hue, pin.as_deref()).map_err(|e| e.to_string()),
            |this, res, window, cx| {
                this.profiles = this.backend.list_profiles();
                let ok = match (res, this.onboard.as_mut()) {
                    (Ok((p, key)), Some(ob)) => {
                        ob.wiz.created(p, key);
                        true
                    }
                    (Err(e), Some(ob)) => {
                        ob.wiz.creation_failed(e);
                        false
                    }
                    _ => false,
                };
                if ok {
                    this.ob_entered(window, cx);
                }
                cx.notify();
            },
        );
    }

    fn ob_finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ob) = self.onboard.as_mut() else { return };
        let Some(id) = ob.wiz.profile.as_ref().map(|p| p.id.clone()) else {
            ob.wiz.finish_failed("The profile was not created. Go back and try again.");
            return;
        };
        let pin = ob.wiz.unlock_pin();
        ob.wiz.begin_finish();
        self.begin_unlock(&id, pin, window, cx);
    }

    /// Called from `finish_unlock` once the new profile is open: write the library choices,
    /// make sure the backend sees them, then start the first sync.
    pub fn ob_complete(&mut self, ob: Onboard, cx: &mut Context<Self>) {
        for (key, value) in ob.wiz.setup_settings() {
            if key == "library.folders" {
                self.set_pref(&key, value, cx);
            } else {
                self.persist_setting(&key, value, cx);
            }
        }
        self.flush_writes();
        self.profiles = self.backend.list_profiles();
        self.start_sync(cx);
        for id in ob.wiz.signin_selected() {
            self.sign_in_browser(&id, cx);
        }
        self.toast(format!("Welcome, {}. Syncing your library...", ob.wiz.name), cx);
    }

    /// Unlock failed during the final step (bad PIN, I/O): keep the wizard and say why.
    pub fn ob_unlock_failed(&mut self, msg: String) -> bool {
        match self.onboard.as_mut() {
            Some(ob) => {
                ob.wiz.finish_failed(msg);
                true
            }
            None => false,
        }
    }

    fn ob_set_pin_mode(&mut self, on: bool) {
        self.ob_sync();
        if let Some(ob) = self.onboard.as_mut() {
            ob.wiz.set_pin_mode(on);
        }
        self.ob_push();
    }

    fn ob_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.ob_sync();
        if let Some(ob) = self.onboard.as_mut() {
            match key {
                "Del" => ob.wiz.pin_pop(),
                "OK" => {
                    match ob.wiz.pin_ok() {
                        Next::Create => {
                            self.ob_push();
                            self.onboard_next(window, cx);
                            return;
                        }
                        Next::Moved => {
                            let f = ob.confirm.focus.clone();
                            window.focus(&f, cx);
                        }
                        _ => {}
                    }
                }
                d => {
                    if let Some(c) = d.chars().next() {
                        ob.wiz.pin_push(c);
                    }
                }
            }
        }
        self.ob_push();
        cx.notify();
    }

    fn ob_add_folder(&mut self, cx: &mut Context<Self>) {
        let Some(ob) = self.onboard.as_mut() else { return };
        let text = ob.folder.text();
        if ob.wiz.add_folder(&text) {
            ob.folder.clear();
        }
        cx.notify();
    }

    fn ob_copy_key(&mut self, cx: &mut Context<Self>) {
        if let Some(ob) = self.onboard.as_mut()
            && let Some(k) = ob.wiz.recovery_key.clone()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(k));
            ob.copied = true;
            self.toast("Recovery key copied", cx);
        }
        cx.notify();
    }

    // ----- screenshots -------------------------------------------------------------------

    /// `--page onboarding[-<step>]` and `onboarding-add`. Fakes the state a step needs.
    pub fn debug_onboarding(&mut self, page: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Trailing display flags: `-tv`, `-handheld`, `-light` (settings are per profile, so
        // they only apply to this session; nothing is saved without a profile).
        let mut page = page;
        for (suffix, key, val) in [("-tv", "display.mode", "tv"), ("-handheld", "display.mode", "handheld"), ("-light", "theme.mode", "light")] {
            if let Some(base) = page.strip_suffix(suffix) {
                self.set_pref(key, serde_json::Value::String(val.into()), cx);
                page = base;
            }
        }
        let slug = page.strip_prefix("onboarding").unwrap_or("").trim_start_matches('-');
        let (slug, variant) = slug.split_once('-').unwrap_or((slug, ""));
        let first_run = slug != "add";
        self.start_onboarding(first_run, window, cx);
        let step = if slug.is_empty() || slug == "add" { None } else { Step::from_slug(slug) };
        let Some(ob) = self.onboard.as_mut() else { return };
        if let Some(step) = step {
            ob.name.set("Kevin");
            ob.wiz.name = "Kevin".into();
            ob.wiz.set_hue(210.0);
            if step == Step::Name && variant == "error" {
                ob.name.set("");
                ob.wiz.name.clear();
                ob.wiz.error = Some("Enter a name for your profile.".into());
            }
            if matches!(step, Step::Pin) && variant != "off" {
                ob.wiz.set_pin_mode(true);
                if variant == "mismatch" {
                    ob.wiz.pin = "2468".into();
                    ob.wiz.confirm = "2467".into();
                    ob.wiz.pin_field = PinField::Confirm;
                    ob.wiz.error = Some("The two PINs do not match. Enter them again.".into());
                } else if variant == "typed" {
                    ob.wiz.pin = "2468".into();
                    ob.wiz.pin_field = PinField::Confirm;
                }
            }
            if matches!(step, Step::Recovery | Step::Library | Step::Done) {
                let pin = variant != "nopin";
                if pin {
                    ob.wiz.set_pin_mode(true);
                    ob.wiz.pin = "2468".into();
                    ob.wiz.confirm = "2468".into();
                }
                let p = Profile { id: ProfileId::new("debug"), name: "Kevin".into(), hue: 210.0, has_pin: pin };
                ob.wiz.created(p, pin.then(|| "K7QD-4XMN-2PWB-ZV6R-HJ3C-9TFE-YA5G-L8SU".to_string()));
                if step != Step::Recovery {
                    ob.wiz.saved = true;
                    ob.wiz.jump(step);
                }
                if step == Step::Recovery && variant == "saved" {
                    ob.wiz.saved = true;
                }
                if step == Step::Library && variant == "filled" {
                    ob.wiz.toggle_store(1);
                    ob.wiz.add_folder("D:/Games");
                    ob.wiz.add_folder("E:/Emulation/Roms");
                }
            } else {
                let keep = ob.wiz.error.take();
                ob.wiz.jump(step);
                ob.wiz.error = keep;
            }
            ob.pin.set(&ob.wiz.pin.clone());
            ob.confirm.set(&ob.wiz.confirm.clone());
        }
        self.transition_ms = 0.0;
        self.ob_entered(window, cx);
    }

    // ----- rendering ---------------------------------------------------------------------

    fn ob_indicator(&self, w: &Wizard, t: &Theme) -> AnyElement {
        let t = *t;
        let (cur, total) = w.position();
        let steps = w.steps();
        div()
            .flex()
            .flex_col()
            .gap(t.s(6.0))
            .child(
                div().flex().flex_wrap().items_center().gap_x(t.s(8.0)).gap_y(t.s(4.0)).children(steps.iter().enumerate().map(|(i, s)| {
                    let (done, here) = (i < cur, i == cur);
                    let c = if here { t.accent_hi } else if done { t.dim } else { t.faint };
                    div()
                        .flex()
                        .items_center()
                        .gap(t.s(5.0))
                        .child(div().w(t.s(8.0)).h(t.s(8.0)).border_1().border_color(c).bg(if here || done { c } else { transparent() }))
                        .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(c).child(s.label()))
                        .into_any_element()
                })),
            )
            .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(format!("Step {} of {}", cur + 1, total))))
            .into_any_element()
    }

    fn ob_heading(&self, title: &str, sub: &str, t: &Theme) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(t.s(6.0))
            .child(div().text_size(t.s(24.0)).child(crate::decrypt::decrypt("ob.heading", title)))
            .child(div().text_color(t.dim).child(SharedString::from(sub.to_string())))
            .into_any_element()
    }

    fn ob_avatar(&self, name: &str, hue: f32, size: f32, t: &Theme) -> AnyElement {
        let initial = name.trim().chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
        let c = gl_art::Palette::for_theme(hue, 0.55, t.light).0[2];
        div()
            .w(t.s(size))
            .h(t.s(size))
            .rounded(t.avatar_radius(size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb_hsla(c, 1.0))
            .border_1()
            .border_color(t.border_strong)
            .text_color(t.on_accent)
            .text_size(t.s(size * 0.5))
            .child(SharedString::from(initial))
            .into_any_element()
    }

    fn checkbox(&self, id: &'static str, checked: bool, label: &str, t: &Theme) -> Button {
        let t = *t;
        Button::new(id)
            .h(t.target(32.0))
            .px(t.s(8.0))
            .gap(t.s(10.0))
            .justify_start()
            .border_1()
            .border_color(transparent())
            .cursor_pointer()
            .text_size(t.s(13.0))
            .text_color(t.text)
            .hover(move |s| s.bg(t.surface2_hsla()))
            .focus_visible(move |s| s.border_color(t.ring(t.accent_hi)))
            .child(
                div()
                    .w(t.s(16.0))
                    .h(t.s(16.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(if checked { t.accent } else { t.border_strong })
                    .bg(if checked { t.accent } else { transparent() })
                    .text_color(t.on_accent)
                    .text_size(t.s(12.0))
                    .child(if checked { "x" } else { "" }),
            )
            .child(SharedString::from(label.to_string()))
            .child(tracker(id, NodeKind::Click, None, None))
    }

    fn ob_pad(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let key = |label: &'static str, id: &'static str, cx: &mut Context<Self>| -> AnyElement {
            button(id, label, BtnKind::Ghost, &t)
                .w(t.target(52.0))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.ob_key(label, window, cx)))
                .into_any_element()
        };
        let row = |keys: [(&'static str, &'static str); 3], cx: &mut Context<Self>| -> AnyElement {
            div().flex().gap(t.s(6.0)).children(keys.map(|(l, i)| key(l, i, cx))).into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(t.s(6.0))
            .child(row([("1", "ob-k-1"), ("2", "ob-k-2"), ("3", "ob-k-3")], cx))
            .child(row([("4", "ob-k-4"), ("5", "ob-k-5"), ("6", "ob-k-6")], cx))
            .child(row([("7", "ob-k-7"), ("8", "ob-k-8"), ("9", "ob-k-9")], cx))
            .child(row([("Del", "ob-k-del"), ("0", "ob-k-0"), ("OK", "ob-k-ok")], cx))
            .into_any_element()
    }

    fn ob_field(&mut self, which: u8, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let Some(ob) = self.onboard.as_ref() else { return div().into_any_element() };
        let (id, label, placeholder, st) = match which {
            0 => ("ob-name", "Profile name", "e.g. Kevin", &ob.name),
            1 => ("ob-pin", "PIN", "4 to 6 digits", &ob.pin),
            2 => ("ob-confirm", "Confirm PIN", "Enter it again", &ob.confirm),
            _ => ("ob-folder", "", "Folder path, e.g. D:/Games", &ob.folder),
        };
        let focused = st.focus.is_focused(window);
        let active = which == 1 && ob.wiz.pin_field == PinField::Pin || which == 2 && ob.wiz.pin_field == PinField::Confirm;
        let bx = input_box(id, st, placeholder, focused || active && ob.wiz.step == Step::Pin, &t).on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
            let outcome = match this.onboard.as_mut() {
                Some(ob) => {
                    let st = match which {
                        0 => &mut ob.name,
                        1 => &mut ob.pin,
                        2 => &mut ob.confirm,
                        _ => &mut ob.folder,
                    };
                    AppRoot::input_key(ev, st, cx)
                }
                None => InputOutcome::Ignored,
            };
            match outcome {
                InputOutcome::Submit => {
                    if which == 3 {
                        this.ob_add_folder(cx);
                    } else if which == 1 {
                        this.ob_sync();
                        if let Some(ob) = this.onboard.as_mut() {
                            ob.wiz.pin_field = PinField::Confirm;
                            let f = ob.confirm.focus.clone();
                            window.focus(&f, cx);
                        }
                    } else {
                        this.onboard_next(window, cx);
                    }
                }
                InputOutcome::Cancel => this.onboard_back(window, cx),
                InputOutcome::Changed => this.ob_sync(),
                _ => {}
            }
            cx.notify();
        }));
        if label.is_empty() {
            return bx.into_any_element();
        }
        div().flex().flex_col().gap(t.s(4.0)).child(eyebrow(label, &t)).child(bx).into_any_element()
    }

    pub fn render_onboarding(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        self.ob_sync();
        // The field the user clicked into is the one the keypad types into.
        if let Some(ob) = self.onboard.as_mut() {
            if ob.pin.focus.is_focused(window) {
                ob.wiz.pin_field = PinField::Pin;
            } else if ob.confirm.focus.is_focused(window) {
                ob.wiz.pin_field = PinField::Confirm;
            }
        }
        let Some(w) = self.onboard.as_ref().map(|o| o.wiz.clone()) else { return div().into_any_element() };
        if let Some(ob) = &self.onboard {
            add_scroller(&ob.scroll);
        }
        let copied = self.onboard.as_ref().is_some_and(|o| o.copied);
        let motion = cx.global::<crate::style::Prefs>().d.motion;
        let phase = if motion { (self.started.elapsed().as_millis() / 110) as usize } else { 0 };

        let body: AnyElement = match w.step {
            Step::Welcome => {
                let encrypted = self.backend.setting_get("profile.encrypted").and_then(|v| v.as_bool());
                let enc_line = match encrypted {
                    Some(true) => "Your library, playtime and settings stay on this computer, in an encrypted database per profile. Nothing is uploaded.",
                    Some(false) => "Your library, playtime and settings stay on this computer, in one database per profile. This build has encryption turned off.",
                    None => "Your library, playtime and settings stay on this computer, in one database per profile.",
                };
                let point_row = |title: &str, text: &str| {
                    div()
                        .flex()
                        .gap(t.s(12.0))
                        .child(div().mt(t.s(5.0)).w(t.s(8.0)).h(t.s(8.0)).flex_none().bg(t.accent))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(t.s(2.0))
                                .child(div().child(SharedString::from(title.to_string())))
                                .child(div().text_color(t.dim).child(SharedString::from(text.to_string()))),
                        )
                        .into_any_element()
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(16.0))
                    .child(self.ob_heading("Welcome to gl_", "One tinted, dithered home for the games from Steam, Epic, GOG and your own folders. Launch them, track playtime and keep each game's settings in one place.", &t))
                    .child(hairline(&t))
                    .child(point_row("Local first", enc_line))
                    .child(point_row("Profiles", "A profile keeps its own library view, settings and optional PIN. You can add more later from the profile picker."))
                    .child(point_row("About a minute", "Name, color, an optional PIN and which games to look for. Everything can be changed later in Settings."))
                    .into_any_element()
            }
            Step::Name => {
                let sugg: Vec<AnyElement> = self
                    .onboard
                    .as_ref()
                    .map(|o| o.suggestions.clone())
                    .unwrap_or_default()
                    .into_iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let s2 = s.clone();
                        chip(SharedString::from(format!("ob-sug-{i}")), s, false, &t)
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                if let Some(ob) = this.onboard.as_mut() {
                                    ob.name.set(&s2);
                                    ob.wiz.error = None;
                                }
                                this.onboard_next(window, cx);
                            }))
                            .into_any_element()
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(14.0))
                    .child(self.ob_heading("Name your profile", "This is what the profile picker shows. Pick the name of a person, not of a computer.", &t))
                    .child(self.ob_field(0, &t, window, cx))
                    .child(div().text_size(t.s(11.5)).text_color(t.faint).child(SharedString::from(format!("Up to {NAME_MAX} characters. Press Enter to continue."))))
                    .children((!sugg.is_empty()).then(|| {
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(t.s(8.0))
                            .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child("NO KEYBOARD? PICK ONE"))
                            .children(sugg)
                    }))
                    .into_any_element()
            }
            Step::Color => {
                let sel = nearest_swatch(w.hue);
                let swatches: Vec<AnyElement> = HUES
                    .iter()
                    .enumerate()
                    .map(|(i, h)| {
                        let key = format!("ob-hue-{i}");
                        let c = gl_art::Palette::for_theme(*h, 0.55, t.light).0[2];
                        let hue = *h;
                        Button::new(SharedString::from(key.clone()))
                            .w(t.target(44.0))
                            .h(t.target(44.0))
                            .bg(rgb_hsla(c, 1.0))
                            .border_2()
                            .border_color(if i == sel { t.text } else { t.border_strong })
                            .cursor_pointer()
                            .focus_visible(move |s| s.border_color(t.ring(t.accent_hi)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(ob) = this.onboard.as_mut() {
                                    ob.wiz.set_hue(hue);
                                }
                                cx.notify();
                            }))
                            .child(tracker(&key, NodeKind::Click, None, None))
                            .into_any_element()
                    })
                    .collect();
                let art = self.art_box("onboard-preview", 0, w.hue, 0.55, (280.0 * t.scale.min(1.4), 150.0 * t.scale.min(1.4)), Mask::Shot, &t, window, cx);
                let preview = div()
                    .flex()
                    .flex_col()
                    .gap(t.s(10.0))
                    .child(art)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(t.s(10.0))
                            .child(self.ob_avatar(&w.name, w.hue, 40.0, &t))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(div().child(SharedString::from(w.name.clone())))
                                    .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(format!("{} / hue {:.0}", HUE_NAMES[sel], w.hue)))),
                            ),
                    );
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(14.0))
                    .child(self.ob_heading("Pick a color", "It tints the artwork and accents while this profile is open. Move over a swatch to preview it.", &t))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(t.s(24.0))
                            .child(div().w(t.s(6.0 * 44.0 + 5.0 * 8.0 + 4.0)).flex().flex_wrap().content_start().gap(t.s(8.0)).children(swatches))
                            .child(preview),
                    )
                    .into_any_element()
            }
            Step::Pin => {
                let h = cx.entity();
                let mode = segmented("ob-pinmode", &["No PIN", "Set a PIN"], w.use_pin as usize, &t, move |i, _, cx| {
                    h.update(cx, |this, cx| {
                        this.ob_set_pin_mode(i == 1);
                        cx.notify();
                    })
                });
                let mut col = div().flex().flex_col().gap(t.s(14.0)).child(self.ob_heading("Protect this profile?", "A PIN is optional. You can add or change one later in Settings.", &t)).child(div().flex().child(mode));
                if w.use_pin {
                    let pad = self.ob_pad(&t, cx);
                    col = col
                        .child(
                            div()
                                .p(t.s(10.0))
                                .border_1()
                                .border_color(t.border)
                                .text_color(t.dim)
                                .child("A PIN encrypts this profile: its database key is derived from the PIN, so gl cannot open the profile without it. If you forget the PIN, the only way back in is the recovery key shown on the next step."),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(t.s(24.0))
                                .child(
                                    div()
                                        .w(t.s(250.0))
                                        .flex()
                                        .flex_col()
                                        .gap(t.s(10.0))
                                        .child(self.ob_field(1, &t, window, cx))
                                        .child(self.ob_field(2, &t, window, cx))
                                        .child(div().text_size(t.s(11.5)).text_color(t.faint).child(SharedString::from(format!("Digits only, 4 to {PIN_MAX}. Type, or use the keypad: it fills the highlighted box.")))),
                                )
                                .child(pad),
                        );
                } else {
                    col = col.child(
                        div()
                            .p(t.s(10.0))
                            .border_1()
                            .border_color(t.border)
                            .text_color(t.dim)
                            .child("Anyone who can use this computer account can open this profile. Its encryption key is kept in the operating system keychain, so there is nothing to remember and no recovery key."),
                    );
                }
                col.into_any_element()
            }
            Step::Recovery => {
                let key = w.recovery_key.clone().unwrap_or_default();
                if let Some(ob) = self.onboard.as_mut()
                    && ob.key_view.text() != key
                {
                    ob.key_view.set(&key);
                }
                let key_el = match self.onboard.as_ref() {
                    Some(ob) => self.recovery_key_box("ob-key", &ob.key_view, window, cx, &t, AppRoot::ob_copy_key),
                    None => div().into_any_element(),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(14.0))
                    .child(self.ob_heading("Save your recovery key", "This is the only way to open the profile if you forget its PIN. It is shown once and gl does not keep a readable copy.", &t))
                    .child(key_el)
                    .child(div().text_size(t.s(12.0)).text_color(t.faint).child("Click the key to copy it, or select part of it with the mouse and press Ctrl+C."))
                    .child(div().text_color(t.dim).child("Store it in a password manager or print it. Anyone with the key can open the profile, so do not leave it next to the computer."))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(t.s(14.0))
                            .child(button("ob-copy", if copied { "Copied" } else { "Copy key" }, BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.ob_copy_key(cx))))
                            .child(self.checkbox("ob-saved", w.saved, "I saved my recovery key", &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                if let Some(ob) = this.onboard.as_mut() {
                                    ob.wiz.saved = !ob.wiz.saved;
                                    ob.wiz.error = None;
                                }
                                cx.notify();
                            }))),
                    )
                    .into_any_element()
            }
            Step::Library => {
                let h = cx.entity();
                let rows: Vec<AnyElement> = w
                    .stores
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let h = h.clone();
                        div()
                            .flex()
                            .items_center()
                            .gap(t.s(12.0))
                            .child(toggle(SharedString::from(format!("ob-store-{i}")), s.enabled, &t, move |_, _, _, cx| {
                                h.update(cx, |this, cx| {
                                    if let Some(ob) = this.onboard.as_mut() {
                                        ob.wiz.toggle_store(i);
                                    }
                                    cx.notify();
                                })
                            }))
                            .child(crate::stores::store_icon(&s.id, 24.0, &t))
                            .child(div().flex_1().child(SharedString::from(s.name.clone())))
                            .child(tag(if s.enabled { "Scan" } else { "Off" }, &t))
                            .into_any_element()
                    })
                    .collect();
                let folders: Vec<AnyElement> = w
                    .folders
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(t.s(8.0))
                            .h(t.target(28.0))
                            .px(t.s(8.0))
                            .border_1()
                            .border_color(t.border)
                            .child(div().font_family(FONT_MONO).text_size(t.s(11.5)).child(SharedString::from(f.clone())))
                            .child(button(SharedString::from(format!("ob-rm-{i}")), "Remove", BtnKind::Subtle, &t).h(t.target(24.0)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(ob) = this.onboard.as_mut() {
                                    ob.wiz.remove_folder(i);
                                }
                                cx.notify();
                            })))
                            .into_any_element()
                    })
                    .collect();
                let signin_rows: Vec<AnyElement> = w
                    .signin
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let h = h.clone();
                        div()
                            .flex()
                            .items_center()
                            .gap(t.s(12.0))
                            .child(toggle(SharedString::from(format!("ob-signin-{i}")), s.enabled, &t, move |_, _, _, cx| {
                                h.update(cx, |this, cx| {
                                    if let Some(ob) = this.onboard.as_mut() {
                                        ob.wiz.toggle_signin(i);
                                    }
                                    cx.notify();
                                })
                            }))
                            .child(crate::stores::store_icon(&s.id, 24.0, &t))
                            .child(div().flex_1().child(SharedString::from(format!("Sign in to {}", s.name))))
                            .child(tag(if s.enabled { "After setup" } else { "Later" }, &t))
                            .into_any_element()
                    })
                    .collect();
                let field = self.ob_field(3, &t, window, cx);
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(14.0))
                    .child(self.ob_heading("Set up your library", "Optional. Choose where gl looks for games. Installed games from these stores are found automatically; you can skip this and sync later.", &t))
                    .child(eyebrow("Stores to scan", &t))
                    .child(div().flex().flex_col().gap(t.s(8.0)).children(rows))
                    .children((!signin_rows.is_empty()).then(|| eyebrow("Owned games", &t)))
                    .children((!signin_rows.is_empty()).then(|| div().flex().flex_col().gap(t.s(8.0)).children(signin_rows)))
                    .child(eyebrow("Games folders", &t))
                    .child(div().flex().flex_col().gap(t.s(6.0)).children(folders))
                    .child(div().flex().gap(t.s(6.0)).child(div().flex_1().child(field)).child(button("ob-add-folder", "Add", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.ob_add_folder(cx)))))
                    .child(div().text_size(t.s(11.5)).text_color(t.faint).child("Each subfolder of a games folder becomes one game. Other accounts and API keys for owned-game lists can be added later in Settings > Stores."))
                    .into_any_element()
            }
            Step::Done => {
                let enabled: Vec<String> = w.stores.iter().filter(|s| s.enabled).map(|s| s.name.clone()).collect();
                let line = |k: &str, v: String| {
                    div()
                        .flex()
                        .gap(t.s(12.0))
                        .child(div().w(t.s(90.0)).flex_none().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.faint).child(SharedString::from(k.to_uppercase())))
                        .child(div().flex_1().child(SharedString::from(v)))
                        .into_any_element()
                };
                let activity: Option<AnyElement> = w.busy.then(|| {
                    let msg = self.sync_status.clone().unwrap_or_else(|| "Unlocking profile".into());
                    div().flex().items_center().gap(t.s(8.0)).child(dither_bar(&t, 10, phase)).child(div().font_family(FONT_MONO).text_size(t.s(11.5)).text_color(t.dim).child(SharedString::from(msg))).into_any_element()
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(14.0))
                    .child(self.ob_heading("You are all set", "gl will open your library and run the first sync in the background. Games appear as they are found.", &t))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(t.s(14.0))
                            .p(t.s(12.0))
                            .border_1()
                            .border_color(t.border)
                            .child(self.ob_avatar(&w.name, w.hue, 48.0, &t))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(t.s(6.0))
                                    .child(line("Profile", w.name.clone()))
                                    .child(line("PIN", if w.recovery_key.is_some() || w.profile.as_ref().is_some_and(|p| p.has_pin) { "Set (recovery key saved)".into() } else { "None".into() }))
                                    .child(line("Stores", if enabled.is_empty() { "None".into() } else { enabled.join(", ") }))
                                    .child(line("Folders", if w.folders.is_empty() { "None added".into() } else { w.folders.join(", ") })),
                            ),
                    )
                    .children(activity)
                    .into_any_element()
            }
        };

        // Footer: Back on the left, the primary action on the right.
        let next_label = match w.step {
            Step::Welcome => "Get started",
            Step::Pin => "Create profile",
            Step::Library if w.library_untouched() => "Skip for now",
            Step::Done => "Open my library",
            _ => "Next",
        };
        let next_label = if w.busy && w.step != Step::Done { "Working..." } else if w.busy { "Opening..." } else { next_label };
        let mut next = button("ob-next", next_label, BtnKind::Primary, &t);
        if w.busy || (w.step == Step::Recovery && !w.saved) {
            next = next.opacity(0.6);
        }
        if !w.busy {
            next = next.on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.onboard_next(window, cx)));
        }
        let back_label = if w.back_exits() { "Cancel" } else { "Back" };
        let back = (w.can_back() || w.back_exits()).then(|| button("ob-back", back_label, BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.onboard_back(window, cx))));
        let footer = div().flex().items_center().justify_between().gap(t.s(10.0)).child(div().flex().child(back.map(|b| b.into_any_element()).unwrap_or_else(|| div().into_any_element()))).child(next);

        let hints = self.hint_bar(&[(UiAction::Left, "Move"), (UiAction::Confirm, "Select"), (UiAction::Back, if w.can_back() || w.back_exits() { "Back" } else { "Stay" })], &t, cx);
        let err = w.error.clone().map(|e| div().text_color(t.danger).child(SharedString::from(e)));

        let card = div()
            .w(t.s(680.0))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(t.s(16.0))
            .p(t.s(24.0))
            .bg(t.surface_hsla())
            .border_1()
            .border_color(t.border_strong)
            .shadow(t.glow(0.5))
            .child(self.ob_indicator(&w, &t))
            .child(hairline(&t))
            .child(body)
            .children(err)
            .child(footer);

        let scroll = self.onboard.as_ref().map(|o| o.scroll.clone()).unwrap_or_default();
        self.pin_hints(hints);
        let page = div()
            .id("ob-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(
                div()
                    .min_h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(t.s(14.0))
                    .py(t.s(24.0))
                    .child(card),
            );
        div().relative().size_full().child(page).child(crate::components::scrollbar("sb-onboarding", &scroll, &t)).into_any_element()
    }
}
