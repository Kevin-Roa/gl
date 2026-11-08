//! Edit dialog for a manual collection, opened from the Edit button that appears on a sidebar
//! row (the same affordance smart collections use). Rename or delete; deleting asks to confirm.
//!
//! Modal for focus: `fx_nodes` keeps only `ce-*` nodes and Back closes it.

use gpui::{AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div};

use crate::{
    app::{AppRoot, Nav},
    components::{BtnKind, InputOutcome, button, eyebrow, input_box},
    style::Theme,
};

impl AppRoot {
    pub fn open_coll_editor(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(c) = self.org.collections.iter().find(|c| c.id == id).cloned() else { return };
        self.org.adding = false;
        self.org.coll_name.set(&c.name);
        self.org.coll_edit = Some(id);
        self.fx.borrow_mut().focused = None;
        cx.notify();
    }

    pub fn close_coll_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.org.coll_edit = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn save_coll_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.org.coll_edit else { return };
        let name = self.org.coll_name.text().trim().to_string();
        if name.is_empty() {
            self.toast("Name the collection first", cx);
            return;
        }
        let unchanged = self.org.collections.iter().find(|c| c.id == id).is_some_and(|c| c.name == name);
        if !unchanged && let Err(e) = self.backend.rename_collection(id, &name) {
            self.toast(e.to_string(), cx);
            return;
        }
        self.org.coll_edit = None;
        window.focus(&self.focus, cx);
        self.org_changed(cx);
    }

    /// Navigation while the dialog is open: Back closes it, everything else stays inside.
    pub fn coll_editor_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        if nav == Nav::Back {
            self.close_coll_editor(window, cx);
        } else {
            self.fx_nav(nav, window, cx);
        }
    }

    pub fn render_coll_editor(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.org.coll_edit?;
        let t = *t;
        let games = self.org.coll_counts.get(&id).copied().unwrap_or(0);
        let focused = self.org.coll_name.focus.is_focused(window);
        let empty = self.org.coll_name.text().trim().is_empty();
        let name = input_box("ce-name", &self.org.coll_name, "Collection name", focused, &t).on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            match AppRoot::input_key(ev, &mut this.org.coll_name, cx) {
                InputOutcome::Submit => this.save_coll_editor(window, cx),
                InputOutcome::Cancel => this.close_coll_editor(window, cx),
                InputOutcome::Changed | InputOutcome::Moved => cx.notify(),
                InputOutcome::Ignored => {}
            }
        }));
        let panel = div()
            .relative()
            .w(t.s(440.0))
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
            .child(div().absolute().top_0().left_0().w_full().h(t.s(3.0)).bg(t.accent))
            .child(eyebrow("Edit collection", &t))
            .child(div().text_size(t.s(18.0)).font_weight(FontWeight::SEMIBOLD).child("Rename or delete"))
            .child(name)
            .child(div().text_size(t.s(12.0)).text_color(t.faint).child(SharedString::from(match games {
                0 => "No games in this collection yet.".to_string(),
                1 => "1 game. Deleting the collection keeps the game in your library.".to_string(),
                n => format!("{n} games. Deleting the collection keeps them in your library."),
            })))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.s(10.0))
                    .pt(t.s(6.0))
                    .child(div().flex_1().child(button("ce-delete", "Delete", BtnKind::Danger, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.ask_delete_collection(id, cx)))))
                    .child(button("ce-cancel", "Cancel", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_coll_editor(window, cx))))
                    .child(button("ce-save", "Save", BtnKind::Primary, &t).disabled(empty).on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.save_coll_editor(window, cx)))),
            );
        Some(
            div()
                .id("coll-editor-scrim")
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
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_coll_editor(window, cx)))
                .child(div().id("coll-editor-panel").occlude().on_click(|_, _, cx| cx.stop_propagation()).child(panel))
                .into_any_element(),
        )
    }
}
