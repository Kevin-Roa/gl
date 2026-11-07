//! Pages as `impl AppRoot` blocks, plus helpers shared between them.

mod game;
mod home;
mod library;
mod picker;
mod profile;
mod settings;

use gl_art::Mask;
use gpui::{AnyElement, App, IntoElement, ParentElement, SharedString, Styled, Window, div, px};

use std::sync::Arc;

use crate::{
    app::AppRoot,
    art::static_image,
    backend::{ArtImage, ArtKind, GameRow},
    components::tag,
    style::{FONT_MONO, Theme, rgb_hsla},
};

pub fn provider_code(p: &str) -> &'static str {
    match p {
        "steam" => "ST",
        "epic" => "EP",
        "xbox" => "XB",
        "itch" => "IT",
        "gog" => "GG",
        "emu" => "EM",
        "manual" => "MN",
        _ => "??",
    }
}

pub fn provider_label(p: &str) -> &'static str {
    match p {
        "steam" => "Steam",
        "epic" => "Epic",
        "xbox" => "Xbox",
        "itch" => "itch.io",
        "gog" => "GOG",
        "emu" => "Emulator",
        "manual" => "Manual",
        _ => "Other",
    }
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
        let img = self.covers.borrow_mut().generated(id, variant, hue, sat.max(0.25), (w, h), window.scale_factor(), d.art_scale, mask, t.bg, d.light, real);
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

    pub fn provider_tags(&self, row: &GameRow, t: &Theme) -> Vec<AnyElement> {
        row.providers.iter().map(|p| tag(SharedString::from(provider_label(p)), t)).collect()
    }
}

#[allow(dead_code)]
fn _i(_: impl IntoElement) {}
