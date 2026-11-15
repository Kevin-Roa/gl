//! Single-line text field: GPUI glue over the pure [`Editor`](crate::edit::Editor).
//!
//! Printable text arrives through the platform input handler (`WM_CHAR` / IME on Windows),
//! so composition, dead keys and candidate windows work. Key events only drive editing
//! commands (caret movement, deletion, clipboard, undo). The field paints itself in a
//! canvas so it can map pixels to carets for mouse selection and IME candidate placement.

use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, CursorStyle, DispatchPhase, ElementId, FocusHandle, Hitbox, HitboxBehavior,
    InputHandler, InteractiveElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, SharedString, ShapedLine, Styled, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, canvas, div, fill, font, point, px, size,
};

use crate::{
    edit::Editor,
    focus::{NodeKind, tracker},
    style::{FONT_MONO, Theme, typeface},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InputOutcome {
    Ignored,
    Changed,
    Moved,
    Submit,
    Cancel,
}

struct Layout {
    line: ShapedLine,
    /// Window x of the text origin (field left minus scroll).
    text_x: Pixels,
    bounds: Bounds<Pixels>,
}

struct Shared {
    ed: Editor,
    layout: Option<Layout>,
    scroll: f32,
    drag: bool,
    /// Text changed through the platform handler (typing, IME); owners poll [`InputState::take_external`].
    external: bool,
    /// Selectable but not editable (e.g. a recovery key).
    readonly: bool,
    /// Digits only, at most this many (PIN fields). Typing, IME and paste are all filtered.
    digits: Option<usize>,
}

/// What survives of `text` when inserted into `ed`: digits only, within `max` characters after
/// the current selection is replaced.
fn digits_only(ed: &Editor, text: &str, max: usize) -> String {
    let room = max.saturating_sub(ed.len_graphemes().saturating_sub(ed.copy_text().map_or(0, |s| s.chars().count())));
    text.chars().filter(char::is_ascii_digit).take(room).collect()
}

impl Shared {
    fn index_at(&self, x: Pixels) -> usize {
        let Some(l) = &self.layout else { return self.ed.cursor() };
        self.ed.text_index(l.line.closest_index_for_x(x - l.text_x))
    }

    fn x_of(&self, byte: usize) -> Option<Pixels> {
        let l = self.layout.as_ref()?;
        Some(l.text_x + l.line.x_for_index(self.ed.display_index(byte)))
    }
}

/// Text field state: the editor plus the focus handle. Cheap to keep inside page state.
pub struct InputState {
    pub focus: FocusHandle,
    shared: Rc<RefCell<Shared>>,
}

impl InputState {
    pub fn new(focus: FocusHandle) -> Self {
        Self { focus, shared: Rc::new(RefCell::new(Shared { ed: Editor::new(), layout: None, scroll: 0.0, drag: false, external: false, readonly: false, digits: None })) }
    }

    pub fn text(&self) -> String {
        self.shared.borrow().ed.text().to_string()
    }

    pub fn is_empty(&self) -> bool {
        self.shared.borrow().ed.is_empty()
    }

    /// Number of user-perceived characters.
    pub fn char_count(&self) -> usize {
        self.shared.borrow().ed.len_graphemes()
    }

    /// A field whose text can be selected and copied but not changed.
    pub fn new_readonly(focus: FocusHandle) -> Self {
        let st = Self::new(focus);
        st.shared.borrow_mut().readonly = true;
        st
    }

    pub fn has_selection(&self) -> bool {
        self.shared.borrow().ed.has_selection()
    }

    pub fn select_all(&mut self) {
        self.shared.borrow_mut().ed.select_all();
    }

    pub fn set(&mut self, s: &str) {
        self.shared.borrow_mut().ed.set(s);
    }

    pub fn clear(&mut self) {
        self.set("");
    }

    /// Accept only digits, up to `max` of them.
    pub fn set_digits(&mut self, max: usize) {
        self.shared.borrow_mut().digits = Some(max);
    }

    pub fn set_masked(&mut self, m: bool) {
        self.shared.borrow_mut().ed.set_masked(m);
    }

    pub fn is_masked(&self) -> bool {
        self.shared.borrow().ed.masked()
    }

    /// True once after text changed outside `handle_key` (typing or IME).
    pub fn take_external(&self) -> bool {
        std::mem::take(&mut self.shared.borrow_mut().external)
    }

    /// Whether a key event is printable text that the platform input handler will insert.
    pub fn is_text_key(ev: &KeyDownEvent) -> bool {
        let m = &ev.keystroke.modifiers;
        let blocked = m.platform || (m.control && !m.alt) || (m.alt && !m.control);
        !blocked && ev.keystroke.key_char.as_ref().is_some_and(|s| !s.is_empty() && !s.chars().any(char::is_control))
    }

    /// Editing commands. Printable characters are not handled here (see module docs).
    pub fn handle_key(&mut self, ev: &KeyDownEvent, cx: &mut App) -> InputOutcome {
        let ks = &ev.keystroke;
        let m = &ks.modifiers;
        let cmd = m.control || m.platform;
        let shift = m.shift;
        let mut sh = self.shared.borrow_mut();
        let readonly = sh.readonly;
        let digits = sh.digits;
        let ed = &mut sh.ed;
        let edit = |ok: bool| if ok { InputOutcome::Changed } else { InputOutcome::Moved };
        if readonly {
            return Self::handle_readonly_key(ed, ks.key.as_str(), cmd, shift, cx);
        }
        match ks.key.as_str() {
            "enter" => return InputOutcome::Submit,
            "escape" => return InputOutcome::Cancel,
            "backspace" => return edit(if cmd { ed.backspace_word() } else { ed.backspace() }),
            "delete" if shift && !cmd => {
                return match ed.cut() {
                    Some(t) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(t));
                        InputOutcome::Changed
                    }
                    None => InputOutcome::Moved,
                };
            }
            "delete" => return edit(if cmd { ed.delete_word() } else { ed.delete() }),
            "left" => {
                if cmd { ed.word_left_move(shift) } else { ed.left(shift) }
                return InputOutcome::Moved;
            }
            "right" => {
                if cmd { ed.word_right_move(shift) } else { ed.right(shift) }
                return InputOutcome::Moved;
            }
            "home" => {
                ed.home(shift);
                return InputOutcome::Moved;
            }
            "end" => {
                ed.end(shift);
                return InputOutcome::Moved;
            }
            "insert" if shift && !cmd => return Self::paste(ed, digits, cx),
            "insert" if cmd => {
                if let Some(t) = ed.copy_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(t));
                }
                return InputOutcome::Moved;
            }
            _ => {}
        }
        if !cmd || m.alt {
            return InputOutcome::Ignored;
        }
        match ks.key.as_str() {
            "a" => {
                ed.select_all();
                InputOutcome::Moved
            }
            "c" => {
                if let Some(t) = ed.copy_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(t));
                }
                InputOutcome::Moved
            }
            "x" => match ed.cut() {
                Some(t) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(t));
                    InputOutcome::Changed
                }
                None => InputOutcome::Moved,
            },
            "v" => Self::paste(ed, digits, cx),
            "z" if shift => edit(ed.redo()),
            "z" => edit(ed.undo()),
            "y" => edit(ed.redo()),
            _ => InputOutcome::Ignored,
        }
    }

    /// Movement, select-all and copy only.
    fn handle_readonly_key(ed: &mut Editor, key: &str, cmd: bool, shift: bool, cx: &mut App) -> InputOutcome {
        match key {
            "left" => ed.left(shift),
            "right" => ed.right(shift),
            "home" => ed.home(shift),
            "end" => ed.end(shift),
            "a" if cmd => ed.select_all(),
            "c" | "insert" if cmd => {
                if let Some(t) = ed.copy_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(t));
                }
            }
            _ => return InputOutcome::Ignored,
        }
        InputOutcome::Moved
    }

    fn paste(ed: &mut Editor, digits: Option<usize>, cx: &mut App) -> InputOutcome {
        match cx.read_from_clipboard().and_then(|i| i.text()) {
            Some(t) if !t.is_empty() => {
                let t = match digits {
                    Some(max) => digits_only(ed, &t, max),
                    None => t,
                };
                if t.is_empty() {
                    return InputOutcome::Moved;
                }
                ed.insert(&t);
                InputOutcome::Changed
            }
            _ => InputOutcome::Moved,
        }
    }
}

/// Platform text input bridge (IME composition, candidate window placement).
struct FieldHandler {
    shared: Rc<RefCell<Shared>>,
}

impl InputHandler for FieldHandler {
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut App) -> Option<UTF16Selection> {
        let sh = self.shared.borrow();
        let r = sh.ed.selection();
        Some(UTF16Selection { range: sh.ed.range_to_utf16(&r), reversed: sh.ed.cursor() < sh.ed.anchor() })
    }

    fn marked_text_range(&mut self, _: &mut Window, _: &mut App) -> Option<Range<usize>> {
        let sh = self.shared.borrow();
        sh.ed.marked().map(|r| sh.ed.range_to_utf16(&r))
    }

    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, _: &mut App) -> Option<String> {
        let sh = self.shared.borrow();
        let (t, a) = sh.ed.text_for_utf16(&range);
        *adjusted = Some(a);
        Some(t)
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, window: &mut Window, _: &mut App) {
        let mut sh = self.shared.borrow_mut();
        if sh.readonly {
            return;
        }
        let clean;
        let text = match sh.digits {
            Some(max) => {
                clean = digits_only(&sh.ed, text, max);
                if clean.is_empty() && !text.is_empty() {
                    return;
                }
                clean.as_str()
            }
            None => text,
        };
        sh.ed.ime_replace(range, text, false, None);
        sh.external = true;
        window.refresh();
    }

    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, sel: Option<Range<usize>>, window: &mut Window, _: &mut App) {
        let mut sh = self.shared.borrow_mut();
        if sh.readonly {
            return;
        }
        let clean;
        let (text, sel) = match sh.digits {
            Some(max) => {
                clean = digits_only(&sh.ed, text, max);
                if clean.is_empty() && !text.is_empty() {
                    return;
                }
                (clean.as_str(), None)
            }
            None => (text, sel),
        };
        sh.ed.ime_replace(range, text, true, sel);
        sh.external = true;
        window.refresh();
    }

    fn unmark_text(&mut self, window: &mut Window, _: &mut App) {
        self.shared.borrow_mut().ed.unmark();
        window.refresh();
    }

    fn bounds_for_range(&mut self, range: Range<usize>, _: &mut Window, _: &mut App) -> Option<Bounds<Pixels>> {
        let sh = self.shared.borrow();
        let l = sh.layout.as_ref()?;
        let r = sh.ed.range_from_utf16(&range);
        let (x0, x1) = (sh.x_of(r.start)?, sh.x_of(r.end)?);
        Some(Bounds::new(point(x0, l.bounds.top()), size((x1 - x0).max(px(1.0)), l.bounds.size.height)))
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut App) -> Option<usize> {
        let sh = self.shared.borrow();
        sh.layout.as_ref()?;
        Some(sh.ed.utf16_of(sh.index_at(p.x)))
    }
}

/// Render a text field. Wire key events with `.on_key_down(...)` on the returned element.
pub fn input_box(id: impl Into<ElementId>, st: &InputState, placeholder: &str, focused: bool, t: &Theme) -> gpui::Stateful<gpui::Div> {
    field_box(id, st, placeholder, focused, t, false)
}

/// A large monospace read-only field for secrets the user has to copy (recovery keys). Click
/// handling is up to the caller; selecting with the mouse and Ctrl+C work like any field.
pub fn key_box(id: impl Into<ElementId>, st: &InputState, focused: bool, t: &Theme) -> gpui::Stateful<gpui::Div> {
    field_box(id, st, "", focused, t, true)
}

fn field_box(id: impl Into<ElementId>, st: &InputState, placeholder: &str, focused: bool, t: &Theme, key: bool) -> gpui::Stateful<gpui::Div> {
    let t = *t;
    let id: ElementId = id.into();
    let node = tracker(&id.to_string(), NodeKind::Input, None, Some(st.focus.clone()));
    let shared = st.shared.clone();
    let focus = st.focus.clone();
    let placeholder = SharedString::from(placeholder.to_string());
    let field = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds: Bounds<Pixels>, hitbox: Hitbox, window, cx| {
            paint_field(&shared, &focus, &placeholder, &t, key, bounds, hitbox, window, cx);
        },
    )
    .w_full()
    .h(t.s(if key { 26.0 } else { 18.0 }));
    div()
        .id(id)
        .track_focus(&st.focus)
        .relative()
        .h(t.target(if key { 48.0 } else { 32.0 }))
        .px(t.s(if key { 14.0 } else { 10.0 }))
        .flex()
        .items_center()
        .rounded(t.corner())
        .border_1()
        .border_color(if focused || key { t.accent } else { t.border_strong })
        .bg(if key { t.surface2_hsla() } else { t.surface_hsla() })
        .overflow_hidden()
        .child(node)
        .child(field)
}

#[allow(clippy::too_many_arguments)]
fn paint_field(shared: &Rc<RefCell<Shared>>, focus: &FocusHandle, placeholder: &SharedString, t: &Theme, key: bool, bounds: Bounds<Pixels>, hitbox: Hitbox, window: &mut Window, cx: &mut App) {
    // PIN bullets are small at body size, so masked fields draw them larger.
    let masked = shared.borrow().ed.masked();
    let font_size = if key { t.s(17.0) } else if masked { t.s(13.0 * 1.7) } else { t.s(13.0) };
    let lh = t.s(if key { 26.0 } else { 18.0 });
    let focused = focus.is_focused(window);
    let base = font(if key { FONT_MONO } else { typeface().family() });
    let text_color = if key { t.accent_hi } else { t.text };
    {
        let mut sh = shared.borrow_mut();
        let display = sh.ed.display();
        let mk_run = |len: usize, color, underline| TextRun { len, font: base.clone(), color, background_color: None, underline, strikethrough: None };
        let mut runs = Vec::new();
        match sh.ed.marked().map(|r| sh.ed.display_index(r.start)..sh.ed.display_index(r.end)) {
            Some(m) if m.end <= display.len() && !m.is_empty() => {
                let ul = Some(UnderlineStyle { thickness: px(1.0), color: Some(text_color), wavy: false });
                if m.start > 0 {
                    runs.push(mk_run(m.start, text_color, None));
                }
                runs.push(mk_run(m.end - m.start, text_color, ul));
                if m.end < display.len() {
                    runs.push(mk_run(display.len() - m.end, text_color, None));
                }
            }
            _ => {
                if !display.is_empty() {
                    runs.push(mk_run(display.len(), text_color, None));
                }
            }
        }
        let line = window.text_system().shape_line(SharedString::from(display.clone()), font_size, &runs, None);

        // Keep the caret in view.
        let avail = f32::from(bounds.size.width);
        let caret_x = f32::from(line.x_for_index(sh.ed.display_index(sh.ed.cursor())));
        let mut scroll = sh.scroll;
        if caret_x - scroll > avail - 2.0 {
            scroll = caret_x - avail + 2.0;
        }
        if caret_x < scroll {
            scroll = caret_x;
        }
        scroll = scroll.clamp(0.0, (f32::from(line.width) - avail + 2.0).max(0.0));
        sh.scroll = scroll;

        let origin = point(bounds.left() - px(scroll), bounds.top() + (bounds.size.height - lh) / 2.0);
        let x_at = |b: usize| origin.x + line.x_for_index(sh.ed.display_index(b));
        let mask = ContentMask { bounds };
        window.with_content_mask(Some(mask), |window| {
            if display.is_empty() && !placeholder.is_empty() {
                let pr = [mk_run(placeholder.len(), t.faint, None)];
                let ph = window.text_system().shape_line(placeholder.clone(), t.s(13.0), &pr, None);
                let _ = ph.paint(point(bounds.left(), origin.y), lh, TextAlign::Left, None, window, cx);
            }
            if focused && sh.ed.has_selection() {
                let sel = sh.ed.selection();
                let (x0, x1) = (x_at(sel.start), x_at(sel.end));
                let mut c = t.accent;
                c.a = 0.38;
                window.paint_quad(fill(Bounds::new(point(x0, origin.y), size(x1 - x0, lh)), c));
            }
            let _ = line.paint(origin, lh, TextAlign::Left, None, window, cx);
            if focused && !sh.ed.has_selection() && !sh.readonly {
                window.paint_quad(fill(Bounds::new(point(x_at(sh.ed.cursor()), origin.y + px(1.0)), size(t.s(1.5).max(px(1.0)), lh - px(2.0))), t.accent_hi));
            }
        });
        sh.layout = Some(Layout { line, text_x: origin.x, bounds });
    }

    window.handle_input(focus, FieldHandler { shared: shared.clone() }, cx);
    window.set_cursor_style(CursorStyle::IBeam, &hitbox);

    window.on_mouse_event({
        let (shared, focus, hb) = (shared.clone(), focus.clone(), hitbox.clone());
        move |ev: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left || !hb.is_hovered(window) {
                return;
            }
            window.focus(&focus, cx);
            let mut sh = shared.borrow_mut();
            let idx = sh.index_at(ev.position.x);
            match ev.click_count {
                0 | 1 => {
                    sh.ed.move_to(idx, ev.modifiers.shift);
                    sh.drag = true;
                }
                2 => sh.ed.select_word_at(idx),
                _ => sh.ed.select_all(),
            }
            window.refresh();
        }
    });
    window.on_mouse_event({
        let shared = shared.clone();
        move |ev: &MouseMoveEvent, phase, window, _| {
            let mut sh = shared.borrow_mut();
            if phase != DispatchPhase::Bubble || !sh.drag {
                return;
            }
            if !ev.dragging() {
                sh.drag = false;
                return;
            }
            let idx = sh.index_at(ev.position.x);
            sh.ed.move_to(idx, true);
            window.refresh();
        }
    });
    window.on_mouse_event({
        let shared = shared.clone();
        move |ev: &MouseUpEvent, phase, _, _| {
            if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left {
                shared.borrow_mut().drag = false;
            }
        }
    });
}
