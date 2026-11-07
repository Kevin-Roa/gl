//! "Who's playing" profile picker, with an on-screen PIN pad so a controller can unlock too.

use gl_art::Mask;
use gl_input::controller::UiAction;
use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::{
    app::{AppRoot, Nav},
    components::{BtnKind, InputOutcome, button, dither_bar, eyebrow, input_box},
    style::{FONT_MONO, Theme},
};

impl AppRoot {
    pub fn picker_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        if self.onboard.is_some() {
            self.onboard_nav(nav, window, cx);
            return;
        }
        // One extra slot past the profiles: the "Add profile" tile.
        let n = self.profiles.len() + 1;
        match nav {
            Nav::Left => self.picker.sel = self.picker.sel.saturating_sub(1),
            Nav::Right => self.picker.sel = (self.picker.sel + 1).min(n.saturating_sub(1)),
            Nav::Accept | Nav::Alt => self.choose_profile(self.picker.sel, window, cx),
            Nav::Back => self.close_pin(window, cx),
            _ => {}
        }
        cx.notify();
    }

    fn close_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker.pin_for = None;
        self.picker.error = None;
        self.picker.pin.clear();
        self.fx.borrow_mut().focused = None;
        window.focus(&self.focus, cx);
    }

    fn choose_profile(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.unlocking.is_some() {
            return;
        }
        if ix >= self.profiles.len() {
            self.picker.sel = self.profiles.len();
            self.picker.error = None;
            self.start_onboarding(false, window, cx);
            return;
        }
        let Some(p) = self.profiles.get(ix).cloned() else { return };
        self.picker.sel = ix;
        self.picker.error = None;
        if p.has_pin {
            self.picker.pin_for = Some(p.id.clone());
            self.picker.pin.clear();
            self.fx.borrow_mut().focused = None;
            window.focus(&self.picker.pin.focus, cx);
        } else {
            self.begin_unlock(&p.id, None, window, cx);
        }
        cx.notify();
    }

    /// Submit the typed PIN (background unlock; wrong PIN shows error text).
    fn submit_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.picker.pin_for.clone() {
            let pin = self.picker.pin.text();
            self.begin_unlock(&id, Some(pin), window, cx);
        }
    }

    fn pin_pad(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let key = |label: &'static str, id: &'static str, cx: &mut Context<Self>| -> AnyElement {
            button(id, label, BtnKind::Ghost, &t)
                .w(t.target(52.0))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    match label {
                        "Del" => {
                            let mut s = this.picker.pin.text();
                            s.pop();
                            this.picker.pin.set(&s);
                        }
                        "OK" => this.submit_pin(window, cx),
                        d => {
                            if this.picker.pin.char_count() < 12 {
                                let s = format!("{}{d}", this.picker.pin.text());
                                this.picker.pin.set(&s);
                            }
                        }
                    }
                    this.picker.error = None;
                    cx.notify();
                }))
                .into_any_element()
        };
        let row = |keys: [(&'static str, &'static str); 3], cx: &mut Context<Self>| -> AnyElement {
            div().flex().gap(t.s(6.0)).children(keys.map(|(l, i)| key(l, i, cx))).into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(t.s(6.0))
            .child(row([("1", "pin-1"), ("2", "pin-2"), ("3", "pin-3")], cx))
            .child(row([("4", "pin-4"), ("5", "pin-5"), ("6", "pin-6")], cx))
            .child(row([("7", "pin-7"), ("8", "pin-8"), ("9", "pin-9")], cx))
            .child(row([("Del", "pin-del"), ("0", "pin-0"), ("OK", "pin-ok")], cx))
            .into_any_element()
    }

    pub fn render_picker(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        if self.onboard.is_some() {
            return self.render_onboarding(&t, window, cx);
        }
        self.profiles = self.backend.list_profiles();
        let unlocking = self.unlocking.is_some();
        let motion = cx.global::<crate::style::Prefs>().d.motion;
        let phase = if motion { (self.started.elapsed().as_millis() / 110) as usize } else { 0 };
        let tiles: Vec<AnyElement> = self
            .profiles
            .clone()
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let sel = i == self.picker.sel;
                let art = self.art_box(&format!("profile:{}", p.id), 0, p.hue, 0.5, (140.0 * t.scale, 140.0 * t.scale), Mask::Shot, &t, window, cx);
                div()
                    .id(SharedString::from(format!("profile-{i}")))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(t.s(10.0))
                    .p(t.s(8.0))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if sel { t.accent } else { crate::style::transparent() })
                    .shadow(if sel { t.glow(0.9) } else { vec![] })
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.choose_profile(i, window, cx)))
                    .child(art)
                    .child(div().text_size(t.s(16.0)).text_color(if sel { t.text } else { t.dim }).child(SharedString::from(p.name.clone())))
                    .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(if p.has_pin { "PIN protected" } else { "No PIN" }))
                    .into_any_element()
            })
            .collect();
        let add_sel = self.picker.sel >= self.profiles.len();
        let add_tile = div()
            .id("profile-add")
            .flex()
            .flex_col()
            .items_center()
            .gap(t.s(10.0))
            .p(t.s(8.0))
            .cursor_pointer()
            .border_1()
            .border_color(if add_sel { t.accent } else { crate::style::transparent() })
            .shadow(if add_sel { t.glow(0.9) } else { vec![] })
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                let n = this.profiles.len();
                this.choose_profile(n, window, cx)
            }))
            .child(
                div()
                    .w(t.s(140.0))
                    .h(t.s(140.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(t.border_strong)
                    .text_size(t.s(40.0))
                    .text_color(if add_sel { t.accent_hi } else { t.dim })
                    .child("+"),
            )
            .child(div().text_size(t.s(16.0)).text_color(if add_sel { t.text } else { t.dim }).child("Add profile"))
            .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child("Guided setup"));
        let pin_for = self.picker.pin_for.clone();
        let pin_name = pin_for.as_ref().and_then(|id| self.profiles.iter().find(|p| &p.id == id)).map(|p| p.name.clone());
        let focused = self.picker.pin.focus.is_focused(window);
        let dots = self.picker.pin.char_count();
        let hints = self.hint_bar(
            &[(UiAction::Left, "Choose"), (UiAction::Confirm, if pin_name.is_some() { "Press key" } else { "Open" }), (UiAction::Back, "Cancel")],
            &t,
            cx,
        );
        let pin_dialog = pin_name.map(|name| {
            let pad = self.pin_pad(&t, cx);
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(t.s(10.0))
                .p(t.s(18.0))
                .bg(t.surface_hsla())
                .border_1()
                .border_color(t.border_strong)
                .shadow(t.glow(0.5))
                .child(eyebrow("Enter PIN", &t))
                .child(div().text_color(t.dim).child(SharedString::from(format!("{name} is PIN protected"))))
                .child(
                    div().w(t.s(220.0)).child(input_box("pin-input", &self.picker.pin, "PIN", focused, &t).on_key_down(cx.listener(
                        |this, ev: &KeyDownEvent, window, cx| {
                            match AppRoot::input_key(ev, &mut this.picker.pin, cx) {
                                InputOutcome::Submit => this.submit_pin(window, cx),
                                InputOutcome::Cancel => this.picker_nav(Nav::Back, window, cx),
                                InputOutcome::Changed => this.picker.error = None,
                                _ => {}
                            }
                            cx.notify();
                        },
                    ))),
                )
                .child(div().flex().gap(px(4.0)).h(t.s(10.0)).children((0..dots).map(|_| div().w(t.s(8.0)).h(t.s(8.0)).bg(t.accent_hi))))
                .child(pad)
                .child(if unlocking {
                    div().flex().items_center().gap(t.s(8.0)).child(dither_bar(&t, 10, phase)).child(div().text_color(t.dim).child("Checking PIN")).into_any_element()
                } else {
                    div()
                        .h(t.s(18.0))
                        .text_color(t.danger)
                        .child(SharedString::from(self.picker.error.clone().map(|e| format!("{e}. Try again.")).unwrap_or_default()))
                        .into_any_element()
                })
                .child(button("pin-cancel", "Cancel", BtnKind::Subtle, &t).on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.picker_nav(Nav::Back, window, cx))))
        });
        self.pin_hints(hints);
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(t.s(24.0))
            .child(div().flex().flex_col().items_center().gap(t.s(6.0)).child(eyebrow("gl_", &t)).child(div().text_size(t.s(30.0)).child(crate::decrypt::decrypt("picker.title", "Who's playing?"))))
            .child(div().flex().gap(t.s(18.0)).children(tiles).child(add_tile))
            .children(pin_dialog)
            .children((pin_for.is_none() && unlocking).then(|| {
                div().flex().items_center().gap(t.s(8.0)).child(dither_bar(&t, 10, phase)).child(div().text_color(t.dim).child("Unlocking profile")).into_any_element()
            }))
            .children(self.picker.error.clone().filter(|_| pin_for.is_none()).map(|e| div().text_color(t.danger).child(SharedString::from(e))))
            .into_any_element()
    }
}
