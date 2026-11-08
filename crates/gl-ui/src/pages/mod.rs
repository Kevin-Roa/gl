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
        let img = self.covers.borrow_mut().generated(id, variant, hue, sat.max(0.25), (w, h), window.scale_factor(), d.card_scale, mask, t.bg, d.light, real, d.dither, d.banded, d.tint);
        div().relative().w(px(w)).h(px(h)).flex_none().overflow_hidden().border_1().border_color(t.border).child(static_image(img)).into_any_element()
    }

    pub fn cover(&self, row: &GameRow, w: f32, t: &Theme, window: &Window, cx: &App) -> AnyElement {
        let h = (w * 1.4).round();
        let art = self.art_for(&row.id, ArtKind::Cover);
        let (hue, sat) = art.as_ref().map(|a| (a.hue.0, a.hue.1)).unwrap_or((row.hue, row.sat));
        let base = self.art_box_with(row.id.as_str(), 0, hue, sat, (w, h), Mask::Cover, t, window, cx, art.as_ref());
        let mut badges = div().absolute().left(px(6.0)).bottom(px(6.0)).flex().gap(px(4.0));
        for p in &row.providers {
            badges = badges.child(
                div()
                    .px(px(4.0))
                    .h(px(15.0))
                    .flex()
                    .items_center()
                    .bg(rgb_hsla(t.bg, 0.82))
                    .border_1()
                    .border_color(t.border_strong)
                    .font_family(FONT_MONO)
                    .text_size(px(9.5))
                    .text_color(t.dim)
                    .child(provider_code(p)),
            );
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
        let gear = self.gear_button(&row.id, group, selected, t, cx);
        if !row.installed {
            return div().relative().w(px(w)).h(px((w * 1.4).round())).flex_none().child(cover).child(gear).into_any_element();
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
            .h(px((w * 1.4).round()))
            .flex_none()
            .child(cover)
            .child(div().absolute().left_0().bottom(t.s(26.0)).w_full().flex().justify_center().child(pill))
            .child(gear)
            .into_any_element()
    }

    pub fn provider_tags(&self, row: &GameRow, t: &Theme) -> Vec<AnyElement> {
        row.providers.iter().map(|p| tag(SharedString::from(provider_label(p)), t)).collect()
    }
}

#[allow(dead_code)]
fn _i(_: impl IntoElement) {}
