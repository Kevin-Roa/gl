//! Discreet overlay scrollbar, re-exported from `components`. Thin, fades out when idle,
//! fades in on scroll or when the pointer nears the right edge, and the thumb is draggable.

use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Instant};

use gpui::{
    AnyElement, Corners, DispatchPhase, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ScrollHandle, SharedString, Styled, UniformListScrollHandle, canvas, point, px, quad,
};

use crate::style::Theme;

/// Seconds the bar stays fully visible after the last scroll or hover.
const SB_HOLD: f32 = 0.9;
/// Seconds it then takes to fade out.
const SB_FADE: f32 = 0.45;
const SB_ZONE: f32 = 14.0;
const SB_MIN_THUMB: f32 = 28.0;

/// Bar opacity (0..=1) after `idle` seconds without activity.
pub fn scrollbar_alpha(idle: f32) -> f32 {
    if idle <= SB_HOLD { 1.0 } else { (1.0 - (idle - SB_HOLD) / SB_FADE).clamp(0.0, 1.0) }
}

/// Thumb `(top, len)` inside a track of `track` px for a viewport of `view` px whose content
/// can scroll `max` px, currently at `offset` (<= 0). `None` when nothing scrolls.
pub fn scrollbar_thumb(view: f32, max: f32, offset: f32, track: f32) -> Option<(f32, f32)> {
    if max <= 0.5 || track <= 1.0 || view <= 0.0 {
        return None;
    }
    let len = (track * view / (view + max)).clamp(SB_MIN_THUMB.min(track), track);
    let frac = (-offset / max).clamp(0.0, 1.0);
    Some((frac * (track - len), len))
}

/// Scroll offset (<= 0) that puts the thumb top at `top`.
pub fn scrollbar_offset_for(top: f32, len: f32, track: f32, max: f32) -> f32 {
    -((top / (track - len).max(1.0)).clamp(0.0, 1.0)) * max
}

#[derive(Default)]
struct SbState {
    last_off: Option<f32>,
    active_at: Option<Instant>,
    /// Grab offset inside the thumb while dragging.
    drag: Option<f32>,
}

thread_local! {
    static SB_STATES: RefCell<HashMap<SharedString, Rc<RefCell<SbState>>>> = RefCell::new(HashMap::new());
}

fn sb_state(id: &SharedString) -> Rc<RefCell<SbState>> {
    SB_STATES.with(|m| m.borrow_mut().entry(id.clone()).or_default().clone())
}

/// Thin overlay scrollbar for a scrollable area. Add it as a child of the `.relative()`
/// container that holds the scrolling element. It has no hit box of its own, so wheel and
/// clicks pass through to the content (except a press on the thumb zone, which drags).
/// `id` must be unique per scroll area.
pub fn scrollbar(id: impl Into<SharedString>, handle: &ScrollHandle, t: &Theme) -> AnyElement {
    let id: SharedString = id.into();
    let state = sb_state(&id);
    let handle = handle.clone();
    let col = t.text;
    let look = t.scrollbar;
    canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window, _cx| {
            let track = f32::from(bounds.size.height);
            let view = f32::from(handle.bounds().size.height).max(track);
            let max = f32::from(handle.max_offset().y);
            let off = f32::from(handle.offset().y);
            let now = Instant::now();
            let mouse = window.mouse_position();
            let in_zone = move |p: gpui::Point<gpui::Pixels>| {
                p.x >= bounds.right() - px(SB_ZONE) && p.x <= bounds.right() + px(4.0) && p.y >= bounds.top() && p.y <= bounds.bottom()
            };
            let near = in_zone(mouse);
            let mut st = state.borrow_mut();
            if st.last_off.is_some_and(|l| (l - off).abs() > 0.01) || (near && max > 0.5) || st.drag.is_some() {
                st.active_at = Some(now);
            }
            st.last_off = Some(off);
            let Some((top, len)) = scrollbar_thumb(view, max, off, track) else { return };
            let idle = st.active_at.map_or(f32::MAX, |a| now.duration_since(a).as_secs_f32());
            let fade = scrollbar_alpha(idle);
            let a = look.alpha(fade);
            if a <= 0.0 {
                return;
            }
            let hot = near || st.drag.is_some();
            let w = look.width(hot);
            let mut c = col;
            c.a *= a * if hot { 0.55 } else { 0.32 };
            let thumb = gpui::Bounds { origin: point(bounds.right() - px(w + 2.0), bounds.top() + px(top)), size: gpui::size(px(w), px(len)) };
            window.paint_quad(quad(thumb, Corners::all(px(w / 2.0)), c, 0.0, gpui::transparent_black(), gpui::BorderStyle::default()));
            // A bar that never fades only needs frames while something is changing (a fade that
            // would have been running, a drag, the pointer near it), not for ever.
            if look.fades() || fade > 0.0 || hot {
                window.request_animation_frame();
            }
            drop(st);

            let s2 = state.clone();
            let h2 = handle.clone();
            window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left || !in_zone(ev.position) {
                    return;
                }
                let y = f32::from(ev.position.y - bounds.top());
                let grab = if y >= top && y <= top + len { y - top } else { len / 2.0 };
                s2.borrow_mut().drag = Some(grab);
                let nt = (y - grab).clamp(0.0, (track - len).max(0.0));
                h2.set_offset(point(h2.offset().x, px(scrollbar_offset_for(nt, len, track, max))));
                window.refresh();
                cx.stop_propagation();
            });
            let s3 = state.clone();
            let h3 = handle.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, _, window, _| {
                let mut st = s3.borrow_mut();
                let Some(grab) = st.drag else { return };
                if ev.pressed_button != Some(MouseButton::Left) {
                    st.drag = None;
                    return;
                }
                st.active_at = Some(Instant::now());
                let y = f32::from(ev.position.y - bounds.top());
                let nt = (y - grab).clamp(0.0, (track - len).max(0.0));
                h3.set_offset(point(h3.offset().x, px(scrollbar_offset_for(nt, len, track, max))));
                window.refresh();
            });
            let s4 = state.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, _, _, _| {
                s4.borrow_mut().drag = None;
            });
        },
    )
    .absolute()
    .top_0()
    .right_0()
    .bottom_0()
    .w(px(SB_ZONE))
    .into_any_element()
}

/// [`scrollbar`] for a `uniform_list`'s scroll handle.
pub fn scrollbar_list(id: impl Into<SharedString>, handle: &UniformListScrollHandle, t: &Theme) -> AnyElement {
    let base = handle.0.borrow().base_handle.clone();
    scrollbar(id, &base, t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_holds_then_fades() {
        assert_eq!(scrollbar_alpha(0.0), 1.0);
        assert_eq!(scrollbar_alpha(SB_HOLD), 1.0);
        let mid = scrollbar_alpha(SB_HOLD + SB_FADE / 2.0);
        assert!(mid > 0.4 && mid < 0.6);
        assert_eq!(scrollbar_alpha(SB_HOLD + SB_FADE + 1.0), 0.0);
    }

    #[test]
    fn scrollbar_styles_fade_or_stay_and_wide_is_thicker() {
        use crate::style::ScrollbarStyle::{Always, Fade, Wide};
        let Some(crate::schema::Kind::Choice(opts)) = crate::schema::find_def("theme.scrollbar").map(|d| d.kind) else {
            panic!("theme.scrollbar must be a Choice");
        };
        assert_eq!(opts.iter().map(|(v, _)| *v).collect::<Vec<_>>(), crate::style::ScrollbarStyle::ALL.iter().map(|s| s.id()).collect::<Vec<_>>());
        assert_eq!(crate::schema::find_def("theme.scrollbar").map(|d| d.default), Some(crate::schema::Dv::S("fade")));
        assert_eq!(crate::style::ScrollbarStyle::from_id("nope"), Fade);
        // The default is exactly the original: thin, 3 px idle and 6 px hot, and it fades.
        assert_eq!((Fade.width(false), Fade.width(true)), (3.0, 6.0));
        assert_eq!(Fade.alpha(0.25), 0.25);
        // The others never fade, even long after the last scroll.
        let gone = scrollbar_alpha(SB_HOLD + SB_FADE + 10.0);
        assert_eq!(gone, 0.0);
        assert_eq!(Fade.alpha(gone), 0.0);
        assert_eq!((Always.alpha(gone), Wide.alpha(gone)), (1.0, 1.0));
        // Always keeps the original width; wide is thicker both at rest and under the pointer.
        assert_eq!((Always.width(false), Always.width(true)), (3.0, 6.0));
        assert!(Wide.width(false) > Always.width(false) && Wide.width(true) > Always.width(true));
        // The thumb fits inside the grab zone next to the edge.
        assert!(Wide.width(true) + 2.0 <= SB_ZONE);
    }

    #[test]
    fn thumb_geometry_and_inverse() {
        assert!(scrollbar_thumb(500.0, 0.0, 0.0, 500.0).is_none());
        let (top, len) = scrollbar_thumb(500.0, 500.0, 0.0, 500.0).unwrap();
        assert_eq!((top, len), (0.0, 250.0));
        let (top, len) = scrollbar_thumb(500.0, 500.0, -500.0, 500.0).unwrap();
        assert_eq!(top + len, 500.0);
        let (top, len) = scrollbar_thumb(500.0, 500.0, -250.0, 500.0).unwrap();
        assert!((scrollbar_offset_for(top, len, 500.0, 500.0) + 250.0).abs() < 0.01);
        assert_eq!(scrollbar_thumb(500.0, 1e6, 0.0, 500.0).unwrap().1, SB_MIN_THUMB);
    }
}
