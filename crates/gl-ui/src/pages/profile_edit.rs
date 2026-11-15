//! "Edit profile" panel on the Profile page: name, colour, PIN set / change / remove.
//! There is no avatar image in the data model (the avatar is the hue swatch), so the colour
//! picker is the avatar editor. Rules live in [`crate::onboarding`]; calls go through the
//! backend and are persisted there.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};
use gpui_base::Button;

use crate::{
    app::AppRoot,
    components::{BtnKind, InputOutcome, InputState, button, eyebrow, input_box, key_box},
    focus::{NodeKind, tracker},
    onboarding::{HUES, HUE_NAMES, nearest_swatch, validate_name, validate_pin},
    style::{FONT_MONO, Theme, rgb_hsla},
};

/// Inputs and last result of the profile editor.
pub struct ProfileEdit {
    pub name: InputState,
    pub cur_pin: InputState,
    pub new_pin: InputState,
    pub confirm: InputState,
    /// Profile id the name field was last seeded for.
    pub seeded: Option<String>,
    pub msg: Option<(String, bool)>,
    pub recovery: Option<String>,
    /// Read-only field showing `recovery`, so it can be selected and copied.
    pub key_view: InputState,
}

impl ProfileEdit {
    pub fn new(cx: &mut Context<AppRoot>) -> Self {
        let masked = |cx: &mut Context<AppRoot>, max: usize| {
            let mut i = InputState::new(cx.focus_handle());
            i.set_masked(true);
            i.set_digits(max);
            i
        };
        Self {
            name: InputState::new(cx.focus_handle()),
            cur_pin: masked(cx, crate::onboarding::PIN_UNLOCK_MAX),
            new_pin: masked(cx, crate::onboarding::PIN_MAX),
            confirm: masked(cx, crate::onboarding::PIN_MAX),
            seeded: None,
            msg: None,
            recovery: None,
            key_view: InputState::new_readonly(cx.focus_handle()),
        }
    }

    pub fn inputs(&self) -> [&InputState; 4] {
        [&self.name, &self.cur_pin, &self.new_pin, &self.confirm]
    }
}

impl AppRoot {
    /// A recovery key the user can click to copy or select with the mouse and copy by hand.
    /// `view` must already hold `key`.
    pub(crate) fn recovery_key_box(&self, id: &'static str, view: &InputState, window: &Window, cx: &mut Context<Self>, t: &Theme, copy: fn(&mut AppRoot, &mut Context<AppRoot>)) -> AnyElement {
        key_box(id, view, view.focus.is_focused(window), t)
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                let outcome = match id {
                    "ob-key" => this.onboard.as_mut().map(|o| AppRoot::input_key(ev, &mut o.key_view, cx)),
                    _ => Some(AppRoot::input_key(ev, &mut this.pedit.key_view, cx)),
                };
                if outcome.is_some_and(|o| o != InputOutcome::Ignored) {
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                // A plain click copies the whole key; dragging a selection leaves copying to Ctrl+C.
                let selecting = match id {
                    "ob-key" => this.onboard.as_ref().is_some_and(|o| o.key_view.has_selection()),
                    _ => this.pedit.key_view.has_selection(),
                };
                if !selecting {
                    copy(this, cx);
                }
            }))
            .into_any_element()
    }

    fn pe_copy_key(&mut self, cx: &mut Context<Self>) {
        if let Some(k) = self.pedit.recovery.clone() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(k));
            self.toast("Recovery key copied", cx);
        }
    }

    fn pe_refresh(&mut self) {
        self.profiles = self.backend.list_profiles();
        if let Some(p) = self.backend.active_profile() {
            self.profile = Some(p);
        }
    }

    fn pe_result(&mut self, msg: impl Into<String>, ok: bool, cx: &mut Context<Self>) {
        self.pedit.msg = Some((msg.into(), ok));
        cx.notify();
    }

    fn pe_save_name(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.profile.clone() else { return };
        let others: Vec<String> = self.backend.list_profiles().into_iter().filter(|x| x.id != p.id).map(|x| x.name).collect();
        match validate_name(&self.pedit.name.text(), &others) {
            Err(e) => self.pe_result(e, false, cx),
            Ok(name) => match self.backend.update_profile(&p.id, &name, p.hue) {
                Ok(_) => {
                    self.pe_refresh();
                    self.pedit.name.set(&name);
                    self.pe_result("Name saved.", true, cx);
                }
                Err(e) => self.pe_result(e.to_string(), false, cx),
            },
        }
    }

    fn pe_set_hue(&mut self, hue: f32, cx: &mut Context<Self>) {
        let Some(p) = self.profile.clone() else { return };
        match self.backend.update_profile(&p.id, &p.name, hue) {
            Ok(_) => {
                self.pe_refresh();
                self.pe_result("Colour saved.", true, cx);
            }
            Err(e) => self.pe_result(e.to_string(), false, cx),
        }
    }

    fn pe_set_pin(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.profile.clone() else { return };
        let (cur, new, conf) = (self.pedit.cur_pin.text(), self.pedit.new_pin.text(), self.pedit.confirm.text());
        if p.has_pin && cur.is_empty() {
            return self.pe_result("Enter your current PIN first.", false, cx);
        }
        if let Err(e) = validate_pin(&new, &conf) {
            return self.pe_result(e, false, cx);
        }
        match self.backend.set_profile_pin(&p.id, p.has_pin.then_some(cur.as_str()), &new) {
            Ok(key) => {
                for i in [&mut self.pedit.cur_pin, &mut self.pedit.new_pin, &mut self.pedit.confirm] {
                    i.clear();
                }
                self.pedit.recovery = key;
                self.pe_refresh();
                self.pe_result(if p.has_pin { "PIN changed." } else { "PIN set." }, true, cx);
            }
            Err(e) => self.pe_result(e.to_string(), false, cx),
        }
    }

    fn pe_remove_pin(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.profile.clone() else { return };
        let cur = self.pedit.cur_pin.text();
        if cur.is_empty() {
            return self.pe_result("Enter your current PIN to remove it.", false, cx);
        }
        match self.backend.remove_profile_pin(&p.id, &cur) {
            Ok(()) => {
                self.pedit.cur_pin.clear();
                self.pedit.recovery = None;
                self.pe_refresh();
                self.pe_result("PIN removed.", true, cx);
            }
            Err(e) => self.pe_result(e.to_string(), false, cx),
        }
    }

    fn pe_field(&mut self, which: u8, id: &'static str, label: &'static str, ph: &'static str, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let st = match which {
            0 => &self.pedit.name,
            1 => &self.pedit.cur_pin,
            2 => &self.pedit.new_pin,
            _ => &self.pedit.confirm,
        };
        let focused = st.focus.is_focused(window);
        let bx = input_box(id, st, ph, focused, t).on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
            let st = match which {
                0 => &mut this.pedit.name,
                1 => &mut this.pedit.cur_pin,
                2 => &mut this.pedit.new_pin,
                _ => &mut this.pedit.confirm,
            };
            match AppRoot::input_key(ev, st, cx) {
                InputOutcome::Submit => match which {
                    0 => this.pe_save_name(cx),
                    1 | 2 => {
                        let next = if which == 1 { this.pedit.new_pin.focus.clone() } else { this.pedit.confirm.focus.clone() };
                        window.focus(&next, cx);
                    }
                    _ => this.pe_set_pin(cx),
                },
                InputOutcome::Cancel => window.focus(&this.focus, cx),
                _ => {}
            }
            cx.notify();
        }));
        div().flex().flex_col().gap(t.s(4.0)).child(eyebrow(label, t)).child(bx).into_any_element()
    }

    pub fn profile_editor(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let Some(p) = self.profile.clone() else { return div().into_any_element() };
        if self.pedit.seeded.as_deref() != Some(p.id.as_str()) {
            self.pedit.seeded = Some(p.id.as_str().to_string());
            self.pedit.name.set(&p.name);
            self.pedit.msg = None;
            self.pedit.recovery = None;
        }
        let sel = nearest_swatch(p.hue);
        let swatches: Vec<AnyElement> = HUES
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let key = format!("pe-hue-{i}");
                let c = gl_art::Palette::for_theme(*h, 0.55, t.light).0[2];
                let hue = *h;
                Button::new(SharedString::from(key.clone()))
                    .w(t.target(34.0))
                    .h(t.target(34.0))
                    .bg(rgb_hsla(c, 1.0))
                    .border_2()
                    .border_color(if i == sel { t.text } else { t.border_strong })
                    .cursor_pointer()
                    .focus_visible(move |s| s.border_color(t.ring(t.accent_hi)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pe_set_hue(hue, cx)))
                    .child(tracker(&key, NodeKind::Click, None, None))
                    .into_any_element()
            })
            .collect();

        let name = self.pe_field(0, "pe-name", "Name", "Profile name", &t, window, cx);
        let cur = self.pe_field(1, "pe-cur", "Current PIN", "Only if one is set", &t, window, cx);
        let new = self.pe_field(2, "pe-new", "New PIN", "4 to 6 digits", &t, window, cx);
        let conf = self.pe_field(3, "pe-conf", "Confirm new PIN", "Enter it again", &t, window, cx);

        let mut pin_btns = div().flex().gap(t.s(8.0)).child(
            button("pe-setpin", if p.has_pin { "Change PIN" } else { "Set PIN" }, BtnKind::Ghost, &t)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pe_set_pin(cx))),
        );
        if p.has_pin {
            pin_btns = pin_btns.child(
                button("pe-rmpin", "Remove PIN", BtnKind::Danger, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pe_remove_pin(cx))),
            );
        }

        let mut col = div()
            .flex()
            .flex_col()
            .gap(t.s(12.0))
            .max_w(t.s(520.0))
            .child(eyebrow("Edit profile", &t))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(t.s(8.0))
                    .child(div().flex_1().child(name))
                    .child(button("pe-savename", "Save name", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pe_save_name(cx)))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(6.0))
                    .child(eyebrow("Colour", &t))
                    .child(div().flex().flex_wrap().gap(t.s(6.0)).children(swatches))
                    .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(format!("{} / hue {:.0}", HUE_NAMES[sel], p.hue)))),
            )
            .child(div().text_size(t.s(12.0)).text_color(t.dim).child(SharedString::from(if p.has_pin {
                "This profile is locked with a PIN. Enter the current PIN to change or remove it."
            } else {
                "No PIN. Set one to encrypt this profile and ask for it on the profile picker."
            })));
        if p.has_pin {
            col = col.child(cur);
        }
        col = col.child(new).child(conf).child(pin_btns);
        if let Some(k) = self.pedit.recovery.clone() {
            if self.pedit.key_view.text() != k {
                self.pedit.key_view.set(&k);
            }
            let key_el = self.recovery_key_box("pe-key", &self.pedit.key_view, window, cx, &t, AppRoot::pe_copy_key);
            col = col.child(
                div()
                    .p(t.s(10.0))
                    .border_1()
                    .border_color(t.border_strong)
                    .flex()
                    .flex_col()
                    .gap(t.s(4.0))
                    .child(eyebrow("New recovery key (shown once)", &t))
                    .child(key_el)
                    .child(div().text_size(t.s(11.5)).text_color(t.faint).child("Click the key to copy it, or select it to copy part."))
                    .child(button("pe-key-ok", "I saved it", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.pedit.recovery = None;
                        cx.notify();
                    }))),
            );
        }
        if let Some((m, ok)) = self.pedit.msg.clone() {
            col = col.child(div().text_size(t.s(12.5)).text_color(if ok { t.ok } else { t.danger }).child(SharedString::from(m)));
        }
        col.into_any_element()
    }
}
