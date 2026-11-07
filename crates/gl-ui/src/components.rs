//! Our own components on top of gpui-base's unstyled behavior: buttons, rows, chips,
//! toggles, sliders, segmented controls, text input and the focus ring.

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, SharedString, Styled, Window, div, px, relative,
};
use gpui_base::{
    Button, Slider, SliderIndicator, SliderThumb, SliderTrack, Switch, slider::SliderState,
};

use crate::{
    focus::{NodeKind, tracker},
    style::{FONT_MONO, FONT_UI, Theme, transparent},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    Primary,
    Ghost,
    Subtle,
    Danger,
}

/// Standard text button. Add `.on_click(...)`.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: BtnKind, t: &Theme) -> Button {
    let label: SharedString = label.into();
    let t = *t;
    let id: ElementId = id.into();
    let key = id.to_string();
    let b = Button::new(id)
        .h(t.target(32.0))
        .px(t.s(14.0))
        .border_1()
        .border_color(transparent())
        .cursor_pointer()
        .font_family(FONT_UI)
        .text_size(t.s(13.0))
        .child(label)
        .child(tracker(&key, NodeKind::Click, None, None));
    match kind {
        BtnKind::Primary => b
            .bg(t.accent)
            .text_color(t.on_accent)
            .border_color(t.accent_hi)
            .shadow(t.glow(1.0))
            .hover(move |s| s.bg(t.accent_hi))
            .focus_visible(move |s| s.border_color(t.text)),
        BtnKind::Ghost => b
            .border_color(t.border_strong)
            .text_color(t.text)
            .hover(move |s| s.bg(t.surface2_hsla()))
            .focus_visible(move |s| s.border_color(t.accent_hi)),
        BtnKind::Subtle => b
            .text_color(t.dim)
            .hover(move |s| s.bg(t.surface2_hsla()).text_color(t.text))
            .focus_visible(move |s| s.border_color(t.accent_hi)),
        BtnKind::Danger => b
            .border_color(t.danger)
            .text_color(t.danger)
            .hover(move |s| s.bg(t.surface2_hsla()))
            .focus_visible(move |s| s.border_color(t.text)),
    }
}

/// List row container (selected rows pick up the game tint and a 2px rail).
pub fn list_row(id: impl Into<ElementId>, selected: bool, t: &Theme) -> Button {
    let t = *t;
    Button::new(id)
        .w_full()
        .min_h(t.target(36.0))
        .px(t.s(12.0))
        .gap(t.s(10.0))
        .justify_start()
        .border_1()
        .border_color(transparent())
        .relative()
        .child(div().absolute().left_0().top_0().bottom_0().w(px(2.0)).bg(if selected { t.accent } else { transparent() }))
        .bg(if selected { t.tinted(0.14) } else { transparent() })
        .cursor_pointer()
        .font_family(FONT_UI)
        .text_size(t.s(13.0))
        .text_color(t.text)
        .hover(move |s| s.bg(t.tinted(0.08)))
        .focus_visible(move |s| s.border_color(t.accent_hi))
}

/// Small tag / filter chip.
pub fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, active: bool, t: &Theme) -> Button {
    let t = *t;
    let id: ElementId = id.into();
    let key = id.to_string();
    let b = Button::new(id)
        .h(t.target(22.0))
        .px(t.s(8.0))
        .border_1()
        .cursor_pointer()
        .font_family(FONT_MONO)
        .text_size(t.s(11.0))
        .child(label.into())
        .child(tracker(&key, NodeKind::Click, None, None));
    if active {
        b.border_color(t.accent).bg(t.accent_dim).text_color(t.accent_hi)
    } else {
        b.border_color(t.border).text_color(t.dim).hover(move |s| s.border_color(t.border_strong).text_color(t.text))
    }
    .focus_visible(move |s| s.border_color(t.accent_hi))
}

/// Static (non-interactive) tag.
pub fn tag(label: impl Into<SharedString>, t: &Theme) -> AnyElement {
    div()
        .h(t.s(20.0))
        .px(t.s(7.0))
        .flex()
        .items_center()
        .border_1()
        .border_color(t.border)
        .font_family(FONT_MONO)
        .text_size(t.s(10.5))
        .text_color(t.dim)
        .child(label.into())
        .into_any_element()
}

/// On/off toggle on gpui-base's `Switch`.
pub fn toggle(
    id: impl Into<ElementId>,
    on: bool,
    t: &Theme,
    on_change: impl Fn(bool, &ClickEvent, &mut Window, &mut App) + 'static,
) -> Switch {
    let t = *t;
    let w = t.s(36.0);
    let h = t.s(18.0);
    let thumb = h - px(6.0);
    let id: ElementId = id.into();
    let key = id.to_string();
    Switch::new(id)
        .checked(on)
        .w(w)
        .h(h)
        .border_1()
        .border_color(if on { t.accent } else { t.border_strong })
        .bg(if on { t.accent_dim } else { transparent() })
        .cursor_pointer()
        .flex()
        .items_center()
        .focus_visible(move |s| s.border_color(t.accent_hi))
        .on_change(on_change)
        .child(tracker(&key, NodeKind::Click, None, None))
        .child(
            div()
                .w(thumb)
                .h(thumb)
                .ml(if on { w - thumb - px(6.0) } else { px(2.0) })
                .bg(if on { t.accent_hi } else { t.dim }),
        )
}

/// Segmented control. `on_select` gets the option index.
pub fn segmented<F>(id_prefix: &str, options: &[&str], current: usize, t: &Theme, on_select: F) -> AnyElement
where
    F: Fn(usize, &mut Window, &mut App) + Clone + 'static,
{
    let tt = *t;
    div()
        .flex()
        .border_1()
        .border_color(t.border_strong)
        .children(options.iter().enumerate().map(|(i, label)| {
            let sel = i == current;
            let cb = on_select.clone();
            let key = format!("{id_prefix}-{i}");
            let id: ElementId = SharedString::from(key.clone()).into();
            Button::new(id)
                .h(tt.target(28.0))
                .px(tt.s(12.0))
                .cursor_pointer()
                .font_family(FONT_UI)
                .text_size(tt.s(12.5))
                .bg(if sel { tt.accent } else { transparent() })
                .text_color(if sel { tt.on_accent } else { tt.dim })
                .hover(move |s| if sel { s } else { s.bg(tt.surface2_hsla()).text_color(tt.text) })
                .focus_visible(move |s| s.border_color(tt.text))
                .selected(sel)
                .on_click(move |_, w, cx| cb(i, w, cx))
                .child(SharedString::from(label.to_string()))
                .child(tracker(&key, NodeKind::Click, None, None))
        }))
        .into_any_element()
}

/// Slider track + fill + thumb on gpui-base's `Slider`. `pct` is the current 0..1 position
/// (read from the state so drags track the pointer).
pub fn slider(state: &gpui::Entity<SliderState>, t: &Theme, width: f32, cx: &App) -> AnyElement {
    let t = *t;
    let st = state.read(cx);
    let pct = st.percentage().end.clamp(0.0, 1.0);
    Slider::new(state)
        .w(px(width))
        .h(t.s(22.0))
        .child(
            SliderTrack::new(state).w_full().h_full().flex().items_center().cursor_pointer().child(
                SliderIndicator::new(state)
                    .relative()
                    .w_full()
                    .h(px(4.0))
                    .bg(t.surface2_hsla())
                    .border_1()
                    .border_color(t.border)
                    .child(div().h_full().w(relative(pct)).bg(t.accent))
                    .child(
                        SliderThumb::new(state)
                            .absolute()
                            .top(px(-6.0))
                            .left(relative(pct))
                            .ml(px(-5.0))
                            .w(px(10.0))
                            .h(px(14.0))
                            .bg(t.accent_hi)
                            .border_1()
                            .border_color(t.bg_hsla()),
                    ),
            ),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Text input
// ---------------------------------------------------------------------------

/// Minimal single-line text field state. ASCII/UTF-8 typing, cursor movement and delete;
/// no IME or selection (a full editor can replace it behind the same call sites).
pub struct InputState {
    pub text: String,
    /// Cursor as a char index.
    pub cursor: usize,
    pub focus: FocusHandle,
    pub masked: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InputOutcome {
    Ignored,
    Changed,
    Moved,
    Submit,
    Cancel,
}

impl InputState {
    pub fn new(focus: FocusHandle) -> Self {
        Self { text: String::new(), cursor: 0, focus, masked: false }
    }

    pub fn set(&mut self, s: &str) {
        self.text = s.to_string();
        self.cursor = self.text.chars().count();
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    fn byte_at(&self, ci: usize) -> usize {
        self.text.char_indices().nth(ci).map(|(b, _)| b).unwrap_or(self.text.len())
    }

    pub fn handle_key(&mut self, ev: &KeyDownEvent) -> InputOutcome {
        let ks = &ev.keystroke;
        let m = &ks.modifiers;
        let n = self.text.chars().count();
        match ks.key.as_str() {
            "backspace" => {
                if self.cursor > 0 {
                    let b = self.byte_at(self.cursor - 1);
                    self.text.remove(b);
                    self.cursor -= 1;
                    return InputOutcome::Changed;
                }
                return InputOutcome::Moved;
            }
            "delete" => {
                if self.cursor < n {
                    let b = self.byte_at(self.cursor);
                    self.text.remove(b);
                    return InputOutcome::Changed;
                }
                return InputOutcome::Moved;
            }
            "left" => {
                self.cursor = self.cursor.saturating_sub(1);
                return InputOutcome::Moved;
            }
            "right" => {
                self.cursor = (self.cursor + 1).min(n);
                return InputOutcome::Moved;
            }
            "home" => {
                self.cursor = 0;
                return InputOutcome::Moved;
            }
            "end" => {
                self.cursor = n;
                return InputOutcome::Moved;
            }
            "enter" => return InputOutcome::Submit,
            "escape" => return InputOutcome::Cancel,
            _ => {}
        }
        if m.control || m.platform || m.alt {
            return InputOutcome::Ignored;
        }
        if let Some(s) = ks.key_char.as_ref() {
            if !s.is_empty() && !s.chars().any(|c| c.is_control()) {
                let b = self.byte_at(self.cursor);
                self.text.insert_str(b, s);
                self.cursor += s.chars().count();
                return InputOutcome::Changed;
            }
        }
        InputOutcome::Ignored
    }
}

/// Render a text field. Wire key events with `.on_key_down(...)` on the returned element.
pub fn input_box(id: impl Into<ElementId>, st: &InputState, placeholder: &str, focused: bool, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let t = *t;
    let id: ElementId = id.into();
    let node = tracker(&id.to_string(), NodeKind::Input, None, Some(st.focus.clone()));
    let shown: String = if st.masked { "\u{2022}".repeat(st.text.chars().count()) } else { st.text.clone() };
    let split = shown.char_indices().nth(st.cursor).map(|(i, _)| i).unwrap_or(shown.len());
    let (a, b) = (shown[..split].to_string(), shown[split..].to_string());
    let empty = shown.is_empty();
    let caret = || div().w(px(1.0)).h(t.s(16.0)).bg(t.accent_hi);
    let mut d = div()
        .id(id)
        .track_focus(&st.focus)
        .relative()
        .h(t.target(32.0))
        .px(t.s(10.0))
        .flex()
        .items_center()
        .border_1()
        .border_color(if focused { t.accent } else { t.border_strong })
        .bg(t.surface_hsla())
        .font_family(FONT_UI)
        .text_size(t.s(13.0))
        .text_color(t.text)
        .overflow_hidden()
        .child(node);
    if empty {
        if focused {
            d = d.child(caret());
        }
        d = d.child(div().text_color(t.faint).whitespace_nowrap().child(SharedString::from(placeholder.to_string())));
    } else {
        d = d.child(div().whitespace_nowrap().child(SharedString::from(a)));
        if focused {
            d = d.child(caret());
        }
        d = d.child(div().whitespace_nowrap().child(SharedString::from(b)));
    }
    d
}

/// Section heading in small mono caps.
pub fn eyebrow(label: &str, t: &Theme) -> AnyElement {
    div()
        .font_family(FONT_MONO)
        .text_size(t.s(10.5))
        .text_color(t.faint)
        .child(SharedString::from(label.to_uppercase()))
        .into_any_element()
}

/// 1px hairline.
pub fn hairline(t: &Theme) -> AnyElement {
    div().w_full().h(px(1.0)).bg(t.border).into_any_element()
}

/// Dithered indeterminate progress: a row of cells whose lit pattern marches along.
pub fn dither_bar(t: &Theme, cells: usize, phase: usize) -> AnyElement {
    let t = *t;
    div()
        .flex()
        .gap(px(1.0))
        .children((0..cells).map(move |i| {
            // 4-step ordered pattern: two lit, one half, one dark.
            let lvl = (i + cells * 4 - phase % (cells * 4)) % 4;
            let c = match lvl {
                0 | 1 => t.accent_hi,
                2 => t.accent,
                _ => t.accent_dim,
            };
            div().w(px(5.0)).h(px(8.0)).bg(c)
        }))
        .into_any_element()
}
