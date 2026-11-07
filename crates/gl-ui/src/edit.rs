//! Pure single-line text editing logic: buffer, selection, word boundaries, undo and IME
//! composition. No GPUI types here so everything is unit tested. All positions are byte
//! offsets on grapheme boundaries unless a method says UTF-16.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

const UNDO_LIMIT: usize = 200;
const BULLET: &str = "\u{2022}";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    text: String,
    anchor: usize,
    head: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Insert,
    Delete,
    Compose,
    Other,
}

#[derive(Clone, Debug, Default)]
pub struct Editor {
    text: String,
    /// Selection start (where the drag began); `head` is the caret.
    anchor: usize,
    head: usize,
    marked: Option<Range<usize>>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last: Option<Kind>,
    masked: bool,
}

fn is_blank(s: &str) -> bool {
    s.chars().all(char::is_whitespace)
}

/// Remove characters a single-line field cannot hold.
fn sanitize(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

impl Editor {
    pub fn new() -> Self {
        Self::default()
    }

    // ---- basic accessors ------------------------------------------------------------------

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn len_graphemes(&self) -> usize {
        self.text.graphemes(true).count()
    }

    pub fn cursor(&self) -> usize {
        self.head
    }

    pub fn anchor(&self) -> usize {
        self.anchor
    }

    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn has_selection(&self) -> bool {
        self.anchor != self.head
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    pub fn masked(&self) -> bool {
        self.masked
    }

    pub fn set_masked(&mut self, m: bool) {
        self.masked = m;
    }

    /// Replace the whole content (history is dropped), caret at the end.
    pub fn set(&mut self, s: &str) {
        self.text = sanitize(s);
        self.head = self.text.len();
        self.anchor = self.head;
        self.marked = None;
        self.undo.clear();
        self.redo.clear();
        self.last = None;
    }

    pub fn clear(&mut self) {
        self.set("");
    }

    // ---- display (masking) ----------------------------------------------------------------

    /// What is drawn: the text, or one bullet per grapheme when masked.
    pub fn display(&self) -> String {
        if self.masked { BULLET.repeat(self.len_graphemes()) } else { self.text.clone() }
    }

    /// Byte offset in [`display`](Self::display) for a text byte offset.
    pub fn display_index(&self, byte: usize) -> usize {
        if !self.masked {
            return byte;
        }
        let byte = byte.min(self.text.len());
        self.text.grapheme_indices(true).take_while(|(i, _)| *i < byte).count() * BULLET.len()
    }

    /// Text byte offset (on a grapheme boundary) for a display byte offset.
    pub fn text_index(&self, display_byte: usize) -> usize {
        if !self.masked {
            return self.snap(display_byte);
        }
        let n = display_byte / BULLET.len();
        self.text.grapheme_indices(true).nth(n).map_or(self.text.len(), |(i, _)| i)
    }

    // ---- boundaries -----------------------------------------------------------------------

    /// Nearest grapheme boundary at or before `idx`.
    pub fn snap(&self, idx: usize) -> usize {
        if idx >= self.text.len() {
            return self.text.len();
        }
        self.text.grapheme_indices(true).map(|(i, _)| i).take_while(|i| *i <= idx).last().unwrap_or(0)
    }

    pub fn prev_boundary(&self, idx: usize) -> usize {
        self.text.grapheme_indices(true).map(|(i, _)| i).take_while(|i| *i < idx).last().unwrap_or(0)
    }

    pub fn next_boundary(&self, idx: usize) -> usize {
        self.text.grapheme_indices(true).map(|(i, g)| i + g.len()).find(|e| *e > idx).unwrap_or(self.text.len())
    }

    /// Start of the previous word (skipping whitespace first).
    pub fn word_left(&self, idx: usize) -> usize {
        if self.masked {
            return 0;
        }
        let mut pos = idx;
        let segs: Vec<(usize, &str)> = self.text.split_word_bound_indices().collect();
        for (s, seg) in segs.iter().rev() {
            if *s >= pos {
                continue;
            }
            if is_blank(seg) {
                pos = *s;
            } else {
                return *s;
            }
        }
        pos
    }

    /// Start of the next word: finish the current word, then skip whitespace.
    pub fn word_right(&self, idx: usize) -> usize {
        if self.masked {
            return self.text.len();
        }
        let mut pos = idx;
        let mut in_word = false;
        for (s, seg) in self.text.split_word_bound_indices() {
            let e = s + seg.len();
            if e <= pos {
                continue;
            }
            if !in_word {
                if is_blank(seg) {
                    return e;
                }
                in_word = true;
                pos = e;
            } else if is_blank(seg) {
                pos = e;
            } else {
                break;
            }
        }
        pos.max(idx)
    }

    /// The word (or whitespace run) around `idx`, for double-click.
    pub fn word_range_at(&self, idx: usize) -> Range<usize> {
        if self.masked || self.text.is_empty() {
            return 0..self.text.len();
        }
        let idx = idx.min(self.text.len());
        let mut prev: Option<Range<usize>> = None;
        for (s, seg) in self.text.split_word_bound_indices() {
            let r = s..s + seg.len();
            if idx < r.end {
                return r;
            }
            prev = Some(r);
        }
        prev.unwrap_or(0..0)
    }

    // ---- selection / movement -------------------------------------------------------------

    pub fn move_to(&mut self, idx: usize, extend: bool) {
        self.head = self.snap(idx);
        if !extend {
            self.anchor = self.head;
        }
        self.last = None;
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.head = self.text.len();
        self.last = None;
    }

    pub fn select_range(&mut self, r: Range<usize>) {
        self.anchor = self.snap(r.start);
        self.head = self.snap(r.end);
        self.last = None;
    }

    pub fn select_word_at(&mut self, idx: usize) {
        let r = self.word_range_at(idx);
        self.select_range(r);
    }

    pub fn left(&mut self, extend: bool) {
        if !extend && self.has_selection() {
            self.move_to(self.selection().start, false);
        } else {
            self.move_to(self.prev_boundary(self.head), extend);
        }
    }

    pub fn right(&mut self, extend: bool) {
        if !extend && self.has_selection() {
            self.move_to(self.selection().end, false);
        } else {
            self.move_to(self.next_boundary(self.head), extend);
        }
    }

    pub fn word_left_move(&mut self, extend: bool) {
        self.move_to(self.word_left(self.head), extend);
    }

    pub fn word_right_move(&mut self, extend: bool) {
        self.move_to(self.word_right(self.head), extend);
    }

    pub fn home(&mut self, extend: bool) {
        self.move_to(0, extend);
    }

    pub fn end(&mut self, extend: bool) {
        self.move_to(self.text.len(), extend);
    }

    // ---- editing --------------------------------------------------------------------------

    fn snapshot(&self) -> Snapshot {
        Snapshot { text: self.text.clone(), anchor: self.anchor, head: self.head }
    }

    fn restore(&mut self, s: Snapshot) {
        self.text = s.text;
        self.anchor = s.anchor;
        self.head = s.head;
        self.marked = None;
        self.last = None;
    }

    /// Push an undo entry unless this edit continues a run of the same kind.
    fn record(&mut self, kind: Kind) {
        let coalesce = kind != Kind::Other && self.last == Some(kind);
        if !coalesce {
            self.undo.push(self.snapshot());
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last = Some(kind);
    }

    fn splice(&mut self, r: Range<usize>, s: &str, kind: Kind) {
        self.record(kind);
        self.text.replace_range(r.clone(), s);
        self.head = r.start + s.len();
        self.anchor = self.head;
        self.marked = None;
    }

    /// Type or paste text over the selection.
    pub fn insert(&mut self, s: &str) {
        let s = sanitize(s);
        if s.is_empty() {
            return;
        }
        let r = self.marked.clone().unwrap_or_else(|| self.selection());
        let kind = if r.is_empty() { Kind::Insert } else { Kind::Other };
        self.splice(r, &s, kind);
    }

    pub fn backspace(&mut self) -> bool {
        if self.has_selection() {
            self.delete_selection();
            return true;
        }
        if self.head == 0 {
            return false;
        }
        let from = self.prev_boundary(self.head);
        self.splice(from..self.head, "", Kind::Delete);
        true
    }

    pub fn delete(&mut self) -> bool {
        if self.has_selection() {
            self.delete_selection();
            return true;
        }
        if self.head >= self.text.len() {
            return false;
        }
        let to = self.next_boundary(self.head);
        self.splice(self.head..to, "", Kind::Delete);
        true
    }

    pub fn backspace_word(&mut self) -> bool {
        if self.has_selection() {
            self.delete_selection();
            return true;
        }
        let from = self.word_left(self.head);
        if from == self.head {
            return false;
        }
        self.splice(from..self.head, "", Kind::Other);
        true
    }

    pub fn delete_word(&mut self) -> bool {
        if self.has_selection() {
            self.delete_selection();
            return true;
        }
        let to = self.word_right(self.head);
        if to == self.head {
            return false;
        }
        self.splice(self.head..to, "", Kind::Other);
        true
    }

    pub fn delete_selection(&mut self) {
        if self.has_selection() {
            let r = self.selection();
            self.splice(r, "", Kind::Other);
        }
    }

    /// Text to put on the clipboard for copy; `None` when nothing is selected or masked.
    pub fn copy_text(&self) -> Option<String> {
        (self.has_selection() && !self.masked).then(|| self.selected_text().to_string())
    }

    /// Cut: the copied text, with the selection removed.
    pub fn cut(&mut self) -> Option<String> {
        let t = self.copy_text()?;
        self.delete_selection();
        Some(t)
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else { return false };
        self.redo.push(self.snapshot());
        self.restore(prev);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else { return false };
        self.undo.push(self.snapshot());
        self.restore(next);
        true
    }

    // ---- UTF-16 (IME) ---------------------------------------------------------------------

    pub fn utf16_of(&self, byte: usize) -> usize {
        let byte = byte.min(self.text.len());
        self.text.char_indices().take_while(|(i, _)| *i < byte).map(|(_, c)| c.len_utf16()).sum()
    }

    /// Byte offset of a UTF-16 offset, rounded down to a char boundary.
    pub fn byte_of_utf16(&self, u: usize) -> usize {
        let mut n = 0;
        for (i, c) in self.text.char_indices() {
            if n + c.len_utf16() > u {
                return i;
            }
            n += c.len_utf16();
        }
        self.text.len()
    }

    pub fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.utf16_of(r.start)..self.utf16_of(r.end)
    }

    pub fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        let a = self.byte_of_utf16(r.start);
        let b = self.byte_of_utf16(r.end);
        a.min(b)..a.max(b)
    }

    /// Text in a UTF-16 range, plus the range actually covered (after clamping).
    pub fn text_for_utf16(&self, r: &Range<usize>) -> (String, Range<usize>) {
        let b = self.range_from_utf16(r);
        (self.text[b.clone()].to_string(), self.range_to_utf16(&b))
    }

    /// IME entry point: replace `range16` (default: marked text, else selection) with `s`.
    /// With `mark`, `s` becomes the composition and `sel16` (relative to `s`) the caret.
    pub fn ime_replace(&mut self, range16: Option<Range<usize>>, s: &str, mark: bool, sel16: Option<Range<usize>>) {
        let s = sanitize(s);
        let r = match range16 {
            Some(r) => self.range_from_utf16(&r),
            None => self.marked.clone().unwrap_or_else(|| self.selection()),
        };
        if r.is_empty() && s.is_empty() {
            self.marked = None;
            return;
        }
        let composing = mark && !s.is_empty();
        // Compose steps share one undo entry; the commit continues it.
        let kind = if composing || self.marked.is_some() {
            Kind::Compose
        } else if r.is_empty() {
            Kind::Insert
        } else {
            Kind::Other
        };
        self.splice(r.clone(), &s, kind);
        if composing {
            self.marked = Some(r.start..r.start + s.len());
            if let Some(sel) = sel16 {
                let rel = |u: usize| {
                    let mut n = 0;
                    for (i, c) in s.char_indices() {
                        if n + c.len_utf16() > u {
                            return i;
                        }
                        n += c.len_utf16();
                    }
                    s.len()
                };
                self.anchor = r.start + rel(sel.start);
                self.head = r.start + rel(sel.end);
            }
        } else {
            self.last = Some(Kind::Insert);
        }
    }

    pub fn unmark(&mut self) {
        self.marked = None;
        if self.last == Some(Kind::Compose) {
            self.last = Some(Kind::Insert);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(s: &str) -> Editor {
        let mut e = Editor::new();
        e.set(s);
        e
    }

    #[test]
    fn insert_and_caret() {
        let mut e = Editor::new();
        e.insert("h\u{e9}llo");
        assert_eq!(e.text(), "h\u{e9}llo");
        assert_eq!(e.cursor(), e.text().len());
        e.move_to(1, false);
        e.insert("X");
        assert_eq!(e.text(), "hX\u{e9}llo");
    }

    #[test]
    fn newlines_and_controls_are_dropped() {
        let mut e = Editor::new();
        e.insert("a\r\nb\tc");
        assert_eq!(e.text(), "abc");
    }

    #[test]
    fn grapheme_clusters_move_and_delete_as_one() {
        let mut e = ed("a\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}b");
        e.move_to(1, false);
        e.right(false);
        assert_eq!(&e.text()[e.cursor()..], "b");
        e.backspace();
        assert_eq!(e.text(), "ab");
        let mut e = ed("e\u{0301}x");
        e.move_to(0, false);
        e.delete();
        assert_eq!(e.text(), "x");
    }

    #[test]
    fn selection_extend_and_replace() {
        let mut e = ed("hello world");
        e.home(false);
        e.right(true);
        e.right(true);
        assert_eq!(e.selected_text(), "he");
        e.insert("J");
        assert_eq!(e.text(), "Jllo world");
        e.select_all();
        assert_eq!(e.selected_text(), "Jllo world");
        e.left(false);
        assert_eq!(e.cursor(), 0);
        assert!(!e.has_selection());
        e.select_all();
        e.right(false);
        assert_eq!(e.cursor(), e.text().len());
    }

    #[test]
    fn word_motion() {
        let mut e = ed("foo  bar-baz qux");
        e.home(false);
        e.word_right_move(false);
        assert_eq!(e.cursor(), 5);
        e.word_right_move(false);
        assert_eq!(e.cursor(), 8);
        e.word_right_move(false);
        assert_eq!(e.cursor(), 9);
        e.end(false);
        e.word_left_move(false);
        assert_eq!(e.cursor(), 13);
        e.word_left_move(false);
        assert_eq!(e.cursor(), 9);
        e.word_left_move(false);
        assert_eq!(e.cursor(), 8);
        e.home(false);
        e.word_left_move(false);
        assert_eq!(e.cursor(), 0);
    }

    #[test]
    fn word_delete() {
        let mut e = ed("foo bar");
        e.backspace_word();
        assert_eq!(e.text(), "foo ");
        e.home(false);
        e.delete_word();
        assert_eq!(e.text(), "");
        assert!(!e.delete_word());
    }

    #[test]
    fn double_click_word() {
        let mut e = ed("foo  bar");
        e.select_word_at(1);
        assert_eq!(e.selected_text(), "foo");
        e.select_word_at(4);
        assert_eq!(e.selected_text(), "  ");
        e.select_word_at(100);
        assert_eq!(e.selected_text(), "bar");
    }

    #[test]
    fn undo_redo_coalesce_typing() {
        let mut e = Editor::new();
        for c in ["a", "b", "c"] {
            e.insert(c);
        }
        e.backspace();
        e.backspace();
        assert_eq!(e.text(), "a");
        assert!(e.undo());
        assert_eq!(e.text(), "abc");
        assert!(e.undo());
        assert_eq!(e.text(), "");
        assert!(!e.undo());
        assert!(e.redo());
        assert_eq!(e.text(), "abc");
        assert!(e.redo());
        assert_eq!(e.text(), "a");
        assert!(!e.redo());
        e.insert("z");
        assert!(!e.redo());
    }

    #[test]
    fn cut_copy_paste() {
        let mut e = ed("hello world");
        e.select_range(0..5);
        assert_eq!(e.copy_text().as_deref(), Some("hello"));
        assert_eq!(e.cut().as_deref(), Some("hello"));
        assert_eq!(e.text(), " world");
        e.end(false);
        e.insert("hello");
        assert_eq!(e.text(), " worldhello");
        assert!(e.undo());
        assert_eq!(e.text(), " world");
        assert!(e.undo());
        assert_eq!(e.text(), "hello world");
    }

    #[test]
    fn masking() {
        let mut e = ed("ab\u{e9}");
        e.set_masked(true);
        assert_eq!(e.display(), "\u{2022}\u{2022}\u{2022}");
        assert_eq!(e.display_index("ab".len()), 6);
        assert_eq!(e.text_index(6), 2);
        assert_eq!(e.text_index(3), 1);
        e.select_all();
        assert_eq!(e.copy_text(), None);
        assert_eq!(e.word_left(2), 0);
    }

    #[test]
    fn utf16_roundtrip() {
        let e = ed("a\u{1F600}b");
        assert_eq!(e.utf16_of(1), 1);
        assert_eq!(e.utf16_of(5), 3);
        assert_eq!(e.byte_of_utf16(3), 5);
        assert_eq!(e.byte_of_utf16(2), 1);
        assert_eq!(e.range_from_utf16(&(0..3)), 0..5);
    }

    #[test]
    fn ime_composition_flow() {
        let mut e = Editor::new();
        e.insert("ab");
        e.ime_replace(None, "ni", true, Some(2..2));
        assert_eq!(e.text(), "abni");
        assert_eq!(e.marked(), Some(2..4));
        e.ime_replace(None, "\u{4f60}", true, None);
        assert_eq!(e.text(), "ab\u{4f60}");
        assert_eq!(e.marked(), Some(2..5));
        // Commit replaces the composition.
        e.ime_replace(None, "\u{4f60}\u{597d}", false, None);
        assert_eq!(e.text(), "ab\u{4f60}\u{597d}");
        assert_eq!(e.marked(), None);
        assert_eq!(e.cursor(), e.text().len());
        // The composition is one undo step.
        assert!(e.undo());
        assert_eq!(e.text(), "ab");
    }

    #[test]
    fn ime_cancel_removes_composition() {
        let mut e = ed("x");
        e.ime_replace(None, "k", true, None);
        e.ime_replace(None, "", false, None);
        assert_eq!(e.text(), "x");
        assert_eq!(e.marked(), None);
    }

    #[test]
    fn ime_selection_inside_composition() {
        let mut e = Editor::new();
        e.ime_replace(None, "abc", true, Some(1..1));
        assert_eq!(e.cursor(), 1);
        assert!(!e.has_selection());
    }

    #[test]
    fn snap_to_boundaries() {
        let e = ed("a\u{e9}b");
        assert_eq!(e.snap(2), 1);
        assert_eq!(e.snap(99), e.text().len());
    }
}
