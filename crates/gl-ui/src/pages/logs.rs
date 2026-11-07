//! Settings > Diagnostics: where the logs are, copy/open actions and a recent-log viewer.
//!
//! The level itself is the schema entry `diagnostics.log_level`; this pane applies it to the
//! running logger (`gl_log::set_level`) and adds the viewer. View state is UI-thread local so
//! the shared settings state stays untouched.

use std::{cell::RefCell, time::{Duration, Instant}};

use gl_log::LogLevel;
use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};

use crate::{
    app::AppRoot,
    components::{BtnKind, button, segmented},
    style::{FONT_MONO, Theme},
};

/// Lines shown in the viewer and copied by "Copy recent log".
const RECENT: usize = 200;
/// How long loaded lines are reused before a repaint re-reads the file.
const STALE: Duration = Duration::from_millis(1500);

struct View {
    min: LogLevel,
    lines: Vec<String>,
    loaded: Option<Instant>,
}

thread_local! {
    static VIEW: RefCell<View> = const { RefCell::new(View { min: LogLevel::Info, lines: Vec::new(), loaded: None }) };
}

fn reload(force: bool) {
    VIEW.with(|v| {
        let mut v = v.borrow_mut();
        if force || v.loaded.is_none_or(|t| t.elapsed() > STALE) {
            v.lines = gl_log::recent_lines(RECENT);
            v.loaded = Some(Instant::now());
        }
    });
}

impl AppRoot {
    pub(super) fn logs_pane(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        // Apply the stored level to the running logger (no-op when already in effect).
        let want = self.prefs(cx).string("diagnostics.log_level");
        if !want.is_empty() && want != gl_log::current_level() {
            gl_log::set_level(&want);
        }
        reload(false);

        let dir = gl_log::log_dir();
        let (min, shown) = VIEW.with(|v| {
            let v = v.borrow();
            (v.min, gl_log::filter_min_level(&v.lines, v.min))
        });

        let open = {
            let dir = dir.clone();
            let mut b = button("logs-open", "Open logs folder", BtnKind::Ghost, &t);
            if let Some(dir) = dir {
                b = b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Err(e) = gl_platform::open_uri(&dir.to_string_lossy()) {
                        this.toast(format!("Could not open the logs folder: {e}"), cx);
                    }
                }));
            } else {
                b = b.opacity(0.5);
            }
            b
        };
        let copy = button("logs-copy", "Copy recent log", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            reload(true);
            let text = VIEW.with(|v| v.borrow().lines.join("\n"));
            if text.is_empty() {
                this.toast("The log is empty", cx);
            } else {
                let n = text.lines().count();
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                this.toast(format!("Copied the last {n} log lines"), cx);
            }
        }));
        let refresh = button("logs-refresh", "Refresh", BtnKind::Subtle, &t).on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
            reload(true);
            cx.notify();
        }));

        let labels: Vec<&str> = LogLevel::ALL.iter().map(|l| l.label()).collect();
        let cur = LogLevel::ALL.iter().position(|l| *l == min).unwrap_or(0);
        let h = cx.entity();
        let filter = segmented("logs-filter", &labels, cur, &t, move |i, _, cx| {
            h.update(cx, |_, cx| {
                VIEW.with(|v| v.borrow_mut().min = LogLevel::ALL[i]);
                cx.notify();
            })
        });

        let mut notes: Vec<AnyElement> = Vec::new();
        if gl_log::env_overrides_level() {
            notes.push(note("GL_LOG or RUST_LOG is set, so it decides what is logged; the level above is saved but not applied.", &t));
        }
        notes.push(match &dir {
            Some(d) => note(&format!("Log files: {} (last {} days kept)", d.display(), gl_log::KEEP_FILES), &t),
            None => note("Logging to files is unavailable on this run (the log folder could not be created).", &t),
        });

        // Newest first, so the latest events are visible without scrolling.
        let body: Vec<AnyElement> = shown.iter().rev().map(|l| line(l, &t)).collect();
        let empty = body.is_empty();
        let viewer = div()
            .id("log-view")
            .h(px(320.0))
            .overflow_y_scroll()
            .border_1()
            .border_color(t.border)
            .bg(t.tinted(0.04))
            .p(t.s(8.0))
            .flex()
            .flex_col()
            .gap(px(1.0))
            .children(body)
            .when_empty(empty, &t, if dir.is_none() { "No log file." } else if min > LogLevel::Trace { "No entries at this level yet." } else { "No log entries yet." });

        div()
            .py(t.s(14.0))
            .px(t.s(14.0))
            .flex()
            .flex_col()
            .gap(t.s(12.0))
            .child(div().flex().flex_wrap().items_center().gap(t.s(10.0)).child(open).child(copy).child(refresh))
            .children(notes)
            .child(div().flex().flex_wrap().items_center().gap(t.s(10.0)).child(div().text_size(t.s(12.0)).text_color(t.dim).child("Recent log, newest first")).child(filter))
            .child(viewer)
            .into_any_element()
    }
}

fn note(text: &str, t: &Theme) -> AnyElement {
    div().text_size(t.s(12.0)).text_color(t.faint).child(SharedString::from(text.to_string())).into_any_element()
}

fn line(l: &str, t: &Theme) -> AnyElement {
    let color = match gl_log::parse_level(l) {
        Some(LogLevel::Error) => t.danger,
        Some(LogLevel::Warn) => t.accent_hi,
        Some(LogLevel::Info) => t.text,
        Some(_) => t.dim,
        None => t.faint,
    };
    div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(color).child(SharedString::from(l.to_string())).into_any_element()
}

/// Shows a centered hint when the viewer has nothing to list.
trait WhenEmpty: Sized {
    fn when_empty(self, empty: bool, t: &Theme, msg: &'static str) -> Self;
}

impl WhenEmpty for gpui::Stateful<gpui::Div> {
    fn when_empty(self, empty: bool, t: &Theme, msg: &'static str) -> Self {
        if empty {
            self.child(div().text_size(t.s(12.0)).text_color(t.faint).child(msg))
        } else {
            self
        }
    }
}
