//! Empty-library state shared by Home and Library: shown when the active profile has no games at
//! all. Profiles are isolated, so a new profile starts here until it adds a folder, links an
//! account or sets up an emulator.

use gpui::{AnyElement, ClickEvent, Context, FontWeight, IntoElement, ParentElement, SharedString, Styled, div};

use gl_input::controller::UiAction;

use crate::{
    app::AppRoot,
    components::{BtnKind, button, eyebrow},
    schema::Section,
    style::{FONT_MONO, Theme},
};

impl AppRoot {
    /// Full-page empty state. `scope` makes the button ids unique per page (`home`, `lib`).
    pub fn render_empty_library(&mut self, t: &Theme, scope: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let hints = self.hint_bar(&[(UiAction::Up, "Move"), (UiAction::Confirm, "Select"), (UiAction::Menu, "Palette")], &t, cx);
        self.pin_hints(hints);
        let name = self.profile.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        let lead = if name.is_empty() {
            "Nothing here yet. Each profile has its own library and only shows what you connect to it.".to_string()
        } else {
            format!("Nothing here yet. {name} has its own library and only shows what you connect to this profile.")
        };
        let folder = cx.listener(|this, _: &ClickEvent, _, cx| this.open_section(Section::Library, cx));
        let account = cx.listener(|this, _: &ClickEvent, _, cx| this.open_section(Section::Stores, cx));
        let emulators = cx.listener(|this, _: &ClickEvent, _, cx| this.open_section(Section::Emulators, cx));
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(t.s(560.0))
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap(t.s(14.0))
                    .p(t.s(28.0))
                    .rounded(t.s(10.0))
                    .bg(t.art_scrim)
                    .border_1()
                    .border_color(t.border)
                    .child(eyebrow("Empty library", &t))
                    .child(div().text_size(t.s(30.0)).font_weight(FontWeight::BOLD).child("Add some games"))
                    .child(div().text_color(t.dim).line_height(t.s(22.0)).child(SharedString::from(lead)))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(t.s(10.0))
                            .mt(t.s(6.0))
                            .child(button(SharedString::from(format!("{scope}-empty-folder")), "Add a library folder", BtnKind::Primary, &t).on_click(folder))
                            .child(button(SharedString::from(format!("{scope}-empty-account")), "Link an account", BtnKind::Primary, &t).on_click(account)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(t.s(10.0))
                            .mt(t.s(6.0))
                            .pt(t.s(12.0))
                            .border_t_1()
                            .border_color(t.border)
                            .child(
                                div()
                                    .flex_1()
                                    .font_family(FONT_MONO)
                                    .text_size(t.s(11.5))
                                    .text_color(t.faint)
                                    .child("Playing retro games? Point gl at your emulators and ROM folders."),
                            )
                            .child(button(SharedString::from(format!("{scope}-empty-emulators")), "Set up emulators", BtnKind::Ghost, &t).on_click(emulators)),
                    ),
            )
            .into_any_element()
    }
}
