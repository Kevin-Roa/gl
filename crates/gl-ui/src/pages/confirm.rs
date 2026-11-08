//! Confirmation dialog shown before anything is deleted or removed. One modal serves every
//! destructive action: callers pass what to say and a [`ConfirmAction`] to run on accept.
//!
//! Cancel is the default focus, so Enter or Accept on a controller never destroys by accident.
//! Back and a click on the backdrop cancel. While open it traps focus (`fx_nodes` keeps only
//! `cf-*` nodes) and takes over `dispatch_nav`.

use gl_core::ProfileId;
use gl_input::focus::NodeId;
use gpui::{AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div};

use crate::{
    app::{AppRoot, Nav},
    components::{BtnKind, button, eyebrow},
    style::Theme,
};

/// What runs when the dialog is accepted.
#[derive(Clone, Debug, PartialEq)]
pub enum ConfirmAction {
    Collection(i64),
    Smart(u64),
    Profile(ProfileId),
    Emulator(String),
    Account { provider: String, id: String },
    ResetSettings,
}

pub struct Confirm {
    pub title: String,
    pub body: String,
    /// Label of the destructive button, e.g. "Delete".
    pub label: String,
    pub action: ConfirmAction,
    /// Focus to give back when the dialog closes.
    back_focus: Option<NodeId>,
}

impl AppRoot {
    pub fn ask_confirm(&mut self, title: impl Into<String>, body: impl Into<String>, label: impl Into<String>, action: ConfirmAction, cx: &mut Context<Self>) {
        let back_focus = self.fx.borrow().focused;
        self.confirm = Some(Confirm { title: title.into(), body: body.into(), label: label.into(), action, back_focus });
        // The dialog's buttons are not painted yet; the default (Cancel) is picked next frame.
        self.fx.borrow_mut().focused = None;
        cx.notify();
    }

    pub fn ask_delete_collection(&mut self, id: i64, cx: &mut Context<Self>) {
        let name = self.org.collections.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default();
        self.ask_confirm(
            "Delete collection?",
            format!("\u{201C}{name}\u{201D} will be deleted. The games in it stay in your library."),
            "Delete",
            ConfirmAction::Collection(id),
            cx,
        );
    }

    pub fn ask_delete_smart(&mut self, id: u64, cx: &mut Context<Self>) {
        let name = self.org.smart.iter().find(|s| s.id == id).map(|s| s.name.clone()).unwrap_or_default();
        self.ask_confirm(
            "Delete smart collection?",
            format!("\u{201C}{name}\u{201D} and its rules will be deleted. Your games are not affected."),
            "Delete",
            ConfirmAction::Smart(id),
            cx,
        );
    }

    pub fn ask_delete_profile(&mut self, id: ProfileId, name: &str, cx: &mut Context<Self>) {
        self.ask_confirm(
            "Delete profile?",
            format!("\u{201C}{name}\u{201D} and everything in it will be deleted: its library data, settings, playtime and PIN. This cannot be undone."),
            "Delete profile",
            ConfirmAction::Profile(id),
            cx,
        );
    }

    pub fn confirm_cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.confirm.take() {
            self.fx.borrow_mut().focused = c.back_focus;
        }
        cx.notify();
    }

    pub fn confirm_accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.confirm.take() else { return };
        self.fx.borrow_mut().focused = c.back_focus;
        match c.action {
            ConfirmAction::Collection(id) => self.org_delete_collection(id, cx),
            ConfirmAction::Smart(id) => self.delete_smart(id, cx),
            ConfirmAction::Profile(id) => match self.backend.delete_profile(&id) {
                Ok(()) => self.toast("Profile deleted", cx),
                Err(e) => self.toast(e.to_string(), cx),
            },
            ConfirmAction::Emulator(id) => self.emu_remove(&id, cx),
            ConfirmAction::Account { provider, id } => {
                self.run_bg(
                    window,
                    cx,
                    move |b| b.unlink_account(&provider, &id).map_err(|e| e.to_string()),
                    |this, res, _, cx| {
                        match res {
                            Ok(()) => this.toast("Account removed", cx),
                            Err(e) => this.toast(e, cx),
                        }
                        this.poll_backend(cx);
                        cx.notify();
                    },
                );
            }
            ConfirmAction::ResetSettings => {
                cx.global_mut::<crate::style::Prefs>().reset_all();
                self.settings.sliders.clear();
                self.toast("Settings reset to defaults", cx);
            }
        }
        cx.notify();
    }

    /// Navigation while the dialog is open: Back cancels, everything else moves between its buttons.
    pub fn confirm_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        if nav == Nav::Back {
            self.confirm_cancel(cx);
        } else {
            self.fx_nav(nav, window, cx);
        }
    }

    pub fn render_confirm(&mut self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = self.confirm.as_ref()?;
        let t = *t;
        let (title, body, label) = (c.title.clone(), c.body.clone(), c.label.clone());
        let panel = div()
            .relative()
            .w(t.s(420.0))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(t.s(12.0))
            .px(t.s(24.0))
            .pt(t.s(22.0))
            .pb(t.s(18.0))
            .bg(t.surface_hsla())
            .border_1()
            .border_color(t.border_strong)
            .shadow(t.glow(0.7))
            .child(div().absolute().top_0().left_0().w_full().h(t.s(3.0)).bg(t.danger))
            .child(eyebrow("Confirm", &t))
            .child(div().text_size(t.s(18.0)).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().text_color(t.dim).line_height(t.s(20.0)).child(body))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(t.s(10.0))
                    .pt(t.s(6.0))
                    .child(button("cf-cancel", "Cancel", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.confirm_cancel(cx))))
                    .child(button("cf-ok", label, BtnKind::Danger, &t).on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.confirm_accept(window, cx)))),
            );
        Some(
            div()
                .id("confirm-scrim")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .bg(t.scrim)
                .flex()
                .items_center()
                .justify_center()
                .p(t.s(24.0))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.confirm_cancel(cx)))
                .child(div().id("confirm-panel").occlude().on_click(|_, _, cx| cx.stop_propagation()).child(panel))
                .into_any_element(),
        )
    }
}
