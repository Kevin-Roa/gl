//! "Who's playing" profile picker.

use gl_art::Mask;
use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::{
    app::{AppRoot, Nav},
    components::{BtnKind, InputOutcome, button, eyebrow, input_box},
    style::{FONT_MONO, Theme},
};

impl AppRoot {
    pub fn picker_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.profiles.len();
        match nav {
            Nav::Left => self.picker.sel = self.picker.sel.saturating_sub(1),
            Nav::Right => self.picker.sel = (self.picker.sel + 1).min(n.saturating_sub(1)),
            Nav::Accept | Nav::Alt => self.choose_profile(self.picker.sel, window, cx),
            Nav::Back => {
                self.picker.pin_for = None;
                self.picker.error = None;
                self.picker.pin.clear();
                window.focus(&self.focus, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn choose_profile(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.profiles.get(ix).cloned() else { return };
        self.picker.sel = ix;
        self.picker.error = None;
        if p.has_pin {
            self.picker.pin_for = Some(p.id.clone());
            self.picker.pin.clear();
            window.focus(&self.picker.pin.focus, cx);
        } else if let Err(e) = self.unlock(&p.id, None, cx) {
            self.picker.error = Some(e);
        }
        cx.notify();
    }

    pub fn render_picker(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        self.profiles = self.backend.list_profiles();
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
        let pin_for = self.picker.pin_for.clone();
        let pin_name = pin_for.as_ref().and_then(|id| self.profiles.iter().find(|p| &p.id == id)).map(|p| p.name.clone());
        let focused = self.picker.pin.focus.is_focused(window);
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(t.s(28.0))
            .child(div().flex().flex_col().items_center().gap(t.s(6.0)).child(eyebrow("gl_", &t)).child(div().text_size(t.s(30.0)).child("Who's playing?")))
            .child(div().flex().gap(t.s(18.0)).children(tiles))
            .children(pin_name.map(|name| {
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(t.s(8.0))
                    .child(div().text_color(t.dim).child(SharedString::from(format!("Enter PIN for {name}  (demo PIN: 1234)"))))
                    .child(
                        div().w(t.s(200.0)).child(input_box("pin-input", &self.picker.pin, "PIN", focused, &t).on_key_down(cx.listener(
                            |this, ev: &KeyDownEvent, window, cx| {
                                match AppRoot::input_key(ev, &mut this.picker.pin, cx) {
                                    InputOutcome::Submit => {
                                        if let Some(id) = this.picker.pin_for.clone() {
                                            let pin = this.picker.pin.text.clone();
                                            match this.unlock(&id, Some(&pin), cx) {
                                                Ok(()) => window.focus(&this.focus, cx),
                                                Err(e) => {
                                                    this.picker.error = Some(e);
                                                    this.picker.pin.clear();
                                                }
                                            }
                                        }
                                    }
                                    InputOutcome::Cancel => this.picker_nav(Nav::Back, window, cx),
                                    _ => {}
                                }
                                cx.notify();
                            },
                        ))),
                    )
                    .children(self.picker.error.clone().map(|e| div().text_color(t.danger).child(SharedString::from(e))))
                    .child(button("pin-cancel", "Cancel", BtnKind::Subtle, &t).on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.picker_nav(Nav::Back, window, cx))))
            }))
            .children(self.picker.error.clone().filter(|_| pin_for.is_none()).map(|e| div().text_color(t.danger).child(SharedString::from(e))))
            .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).mt(px(8.0)).child("Left/Right choose   Enter open   Ctrl K anywhere after"))
            .into_any_element()
    }
}
