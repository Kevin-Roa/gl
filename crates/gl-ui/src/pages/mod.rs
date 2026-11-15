//! Pages as `impl AppRoot` blocks, plus helpers shared between them.

mod coll_editor;
mod confirm;
pub mod emulators;
mod empty;
mod game;
mod game_menu;
mod game_modal;
mod home;
mod layout_pane;
mod library;
mod library_sidebar;
mod logs;
mod onboarding;
pub mod org;
mod picker;
pub(crate) mod profile;
mod profile_edit;
mod rule_editor;
mod settings;
mod shelf;

use gl_art::Mask;
pub use confirm::{Confirm, ConfirmAction};
pub use game_modal::{GameModal, GmTab};
pub use onboarding::Onboard;
pub use org::OrgState;
pub use profile_edit::ProfileEdit;

use gpui::{AnyElement, App, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px};

use std::sync::Arc;

use crate::{
    app::AppRoot,
    art::static_image,
    backend::{ArtImage, ArtKind, GameRow},
    components::tag,
    style::{FONT_MONO, Theme, rgb_hsla},
};

pub fn provider_code(p: &str) -> String {
    crate::stores::store_code(p).into_owned()
}

/// How a game's stores are written next to it on Home and in the library detail panel
/// (`library.store_tags`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StoreTags {
    /// The store's name in a small box (the original).
    #[default]
    Name,
    /// The two-letter code, as on covers, in a box.
    Code,
    /// The store's name as plain text, without a box.
    Plain,
}

impl StoreTags {
    pub const ALL: [StoreTags; 3] = [Self::Name, Self::Code, Self::Plain];

    pub fn id(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Code => "code",
            Self::Plain => "plain",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|s| s.id() == id).unwrap_or_default()
    }

    pub fn label(self, provider: &str) -> String {
        match self {
            Self::Code => provider_code(provider),
            Self::Name | Self::Plain => provider_label(provider),
        }
    }

    pub fn boxed(self) -> bool {
        self != Self::Plain
    }
}

/// Which quick actions appear on a cover for a `library.card_actions` id: (Play pill, settings
/// gear). Unknown ids keep both, the original behaviour. Playing from the keyboard or controller and
/// the right-click menu do not depend on these buttons.
pub fn card_actions(id: &str) -> (bool, bool) {
    match id {
        "play" => (true, false),
        "settings" => (false, true),
        "none" => (false, false),
        _ => (true, true),
    }
}

pub fn provider_label(p: &str) -> String {
    crate::stores::store_name(p).into_owned()
}

impl AppRoot {
    /// A static dithered cover/shot rendered once via gl-art and cached as a texture (LRU).
    #[allow(clippy::too_many_arguments)]
    pub fn art_box(
        &self,
        id: &str,
        variant: u32,
        hue: f32,
        sat: f32,
        size: (f32, f32),
        mask: Mask,
        t: &Theme,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        self.art_box_with(id, variant, hue, sat, size, mask, t, window, cx, None)
    }

    /// Like [`art_box`](Self::art_box) with optional real art (dithered via gl-art, cached per
    /// size, mask and scale, re-quantized when those change).
    #[allow(clippy::too_many_arguments)]
    pub fn art_box_with(
        &self,
        id: &str,
        variant: u32,
        hue: f32,
        sat: f32,
        (w, h): (f32, f32),
        mask: Mask,
        t: &Theme,
        window: &Window,
        cx: &App,
        real: Option<&Arc<ArtImage>>,
    ) -> AnyElement {
        let d = cx.global::<crate::style::Prefs>().d;
        let img = self.covers.borrow_mut().generated(id, variant, hue, sat.max(0.25), (w, h), window.scale_factor(), d.card_scale, mask, t.bg, d.light, real, d.dither_mode(), d.banded, d.tint);
        div().relative().w(px(w)).h(px(h)).flex_none().overflow_hidden().border_1().border_color(t.border).child(static_image(img)).into_any_element()
    }

    pub fn cover(&self, row: &GameRow, w: f32, t: &Theme, window: &Window, cx: &App) -> AnyElement {
        let h = t.cover_h(w);
        let art = self.art_for(&row.id, ArtKind::Cover);
        let (hue, sat) = art.as_ref().map(|a| (a.hue.0, a.hue.1)).unwrap_or((row.hue, row.sat));
        let base = self.art_box_with(row.id.as_str(), 0, hue, sat, (w, h), Mask::Cover, t, window, cx, art.as_ref());
        let style = cx.global::<crate::style::Prefs>().d.badge_style;
        let mut badges = div().absolute().left(px(6.0)).bottom(px(6.0)).flex().gap(px(4.0));
        for p in &row.providers {
            let Some(label) = style.label(p) else { continue };
            // A dot has no text: a small square, the same height as the lettered badges' text line.
            let badge = div().flex().items_center().bg(rgb_hsla(t.bg, 0.82)).border_1().border_color(t.border_strong);
            badges = badges.child(if label.is_empty() {
                badge.w(px(9.0)).h(px(9.0)).bg(t.dim)
            } else {
                badge.px(px(4.0)).h(px(15.0)).font_family(FONT_MONO).text_size(px(9.5)).text_color(t.dim).child(label)
            });
        }
        let mut c = div().relative().w(px(w)).h(px(h)).flex_none().child(base).child(badges);
        if !row.installed {
            c = c.child(
                div()
                    .absolute()
                    .top(px(6.0))
                    .right(px(6.0))
                    .px(px(5.0))
                    .h(px(15.0))
                    .flex()
                    .items_center()
                    .bg(rgb_hsla(t.bg, 0.82))
                    .border_1()
                    .border_color(t.accent)
                    .font_family(FONT_MONO)
                    .text_size(px(9.5))
                    .text_color(t.accent_hi)
                    .child("INSTALL"),
            );
        }
        c.into_any_element()
    }

    /// A cover with a Play button over it. The button shows while the card is selected or focused
    /// (`selected`) and on hover; clicking it launches the game and does not open the game page
    /// (the card's own click handler does that for everything else on the card).
    #[allow(clippy::too_many_arguments)]
    pub fn cover_with_play(
        &self,
        row: &GameRow,
        w: f32,
        selected: bool,
        group: &str,
        t: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cover = self.cover(row, w, t, window, cx);
        let (show_play, show_gear) = card_actions(&cx.global::<crate::style::Prefs>().string("library.card_actions"));
        let gear = self.gear_button(&row.id, group, selected, t, cx);
        if !row.installed {
            return div().relative().w(px(w)).h(px(t.cover_h(w))).flex_none().child(cover).children(show_gear.then_some(gear)).into_any_element();
        }
        let t = *t;
        let key = format!("card-play:{}", row.id);
        let (rid, rrow, k2) = (row.id.clone(), row.clone(), key.clone());
        let mut pill = div()
            .id(SharedString::from(format!("play-{group}-{}", row.id)))
            .relative()
            .h(t.target(24.0))
            .px(t.s(12.0))
            .flex()
            .items_center()
            .bg(t.accent)
            .text_color(t.on_accent)
            .border_1()
            .border_color(t.accent_hi)
            .shadow(t.glow(0.9))
            .cursor_pointer()
            .text_size(t.s(12.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .hover(move |s| s.bg(t.accent_hi))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.select_game(&rrow);
                this.play_at(&rid, &k2, window, cx);
            }))
            .child("Play")
            .child(crate::focus::bounds_probe(&key));
        let g: SharedString = SharedString::from(group.to_string());
        pill = if selected { pill } else { pill.opacity(0.0).group_hover(g, |s| s.opacity(1.0)) };
        div()
            .relative()
            .w(px(w))
            .h(px(t.cover_h(w)))
            .flex_none()
            .child(cover)
            .children(show_play.then(|| div().absolute().left_0().bottom(t.s(26.0)).w_full().flex().justify_center().child(pill)))
            .children(show_gear.then_some(gear))
            .into_any_element()
    }

    /// The stores that own a game, as small tags. The look follows `library.store_tags`.
    pub fn provider_tags(&self, row: &GameRow, t: &Theme, cx: &gpui::App) -> Vec<AnyElement> {
        let style = StoreTags::from_id(&cx.global::<crate::style::Prefs>().string("library.store_tags"));
        let t = *t;
        row.providers
            .iter()
            .map(|p| {
                let label = SharedString::from(style.label(p));
                if style.boxed() {
                    tag(label, &t)
                } else {
                    div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.dim).child(label).into_any_element()
                }
            })
            .collect()
    }
}

#[allow(dead_code)]
fn _i(_: impl IntoElement) {}

#[cfg(test)]
mod card_action_tests {
    use super::{StoreTags, card_actions};
    use crate::schema::{Dv, Kind, find_def};

    #[test]
    fn store_tags_label_the_stores_and_name_is_the_original() {
        let Some(Kind::Choice(opts)) = find_def("library.store_tags").map(|d| d.kind) else {
            panic!("library.store_tags must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), StoreTags::ALL.iter().map(|s| s.id()).collect::<Vec<_>>());
        assert_eq!(find_def("library.store_tags").map(|d| d.default), Some(Dv::S("name")));
        assert_eq!(StoreTags::from_id("nope"), StoreTags::Name);
        // Name is the full store name in a box, exactly as before.
        assert_eq!((StoreTags::Name.label("steam"), StoreTags::Name.boxed()), ("Steam".to_string(), true));
        assert_eq!((StoreTags::Code.label("steam"), StoreTags::Code.boxed()), ("ST".to_string(), true));
        // Plain says the same name but without the box.
        assert_eq!((StoreTags::Plain.label("steam"), StoreTags::Plain.boxed()), ("Steam".to_string(), false));
        // A store the app does not know still gets a readable tag in every style.
        for s in StoreTags::ALL {
            assert!(!s.label("fanatical").is_empty(), "{s:?}");
        }
        assert_eq!(StoreTags::Code.label("fanatical"), "FA");
    }

    #[test]
    fn quick_action_choices_map_to_the_buttons_and_both_is_the_default() {
        let Some(Kind::Choice(opts)) = find_def("library.card_actions").map(|d| d.kind) else {
            panic!("library.card_actions must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), ["both", "play", "settings", "none"]);
        assert_eq!(find_def("library.card_actions").map(|d| d.default), Some(Dv::S("both")));
        let got: Vec<_> = opts.iter().map(|(v, _)| card_actions(v)).collect();
        assert_eq!(got, [(true, true), (true, false), (false, true), (false, false)]);
        // Anything unrecognised behaves like the original: both buttons.
        assert_eq!(card_actions("nope"), (true, true));
        assert_eq!(card_actions(""), (true, true));
    }
}
