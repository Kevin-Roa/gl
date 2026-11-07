//! Logging for gl: rotating log files, redaction of secrets, runtime level control, a panic
//! hook and a reader for the in-app log viewer. Other crates just use the `tracing` macros;
//! only `gl-app` calls [`init`].

mod reader;
mod redact;

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::{
    EnvFilter, Registry, fmt, layer::SubscriberExt, reload, util::SubscriberInitExt,
};

pub use reader::{LogLevel, filter_min_level, parse_level, recent_lines, recent_lines_in};
pub use redact::redact;

/// Log files kept (one per day).
pub const KEEP_FILES: usize = 7;
/// Total size cap for the log directory; the oldest files are deleted past it.
pub const MAX_TOTAL_BYTES: u64 = 40 * 1024 * 1024;
const FILE_PREFIX: &str = "gl";
const FILE_SUFFIX: &str = "log";
const LEVEL_FILE: &str = "level";
/// Crates whose level the user-facing setting controls; everything else stays at `warn`.
const OWN_TARGETS: &[&str] = &[
    "gl_app", "gl_art", "gl_backend", "gl_core", "gl_input", "gl_launch", "gl_log", "gl_merge",
    "gl_metadata", "gl_platform", "gl_providers", "gl_store", "gl_ui",
];

/// Selectable levels for the setting, as `(value, label)`.
pub const LEVELS: &[(&str, &str)] = &[
    ("error", "Errors only"),
    ("warn", "Warnings"),
    ("info", "Info"),
    ("debug", "Debug"),
    ("trace", "Trace"),
];

static DIR: OnceLock<PathBuf> = OnceLock::new();
static RELOAD: OnceLock<reload::Handle<EnvFilter, Registry>> = OnceLock::new();
static ENV_OVERRIDE: OnceLock<Option<String>> = OnceLock::new();

/// Directory the current process writes logs to (None before [`init`]).
pub fn log_dir() -> Option<PathBuf> {
    DIR.get().cloned()
}

/// `GL_LOG` (preferred) or `RUST_LOG`, when set and non-empty.
fn env_spec() -> Option<String> {
    ["GL_LOG", "RUST_LOG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .map(|s| s.trim().to_string())
        .find(|s| !s.is_empty())
}

/// True when the environment pins the filter, so the level setting has no effect.
pub fn env_overrides_level() -> bool {
    matches!(ENV_OVERRIDE.get(), Some(Some(_)))
}

fn valid_level(l: &str) -> bool {
    LEVELS.iter().any(|(v, _)| *v == l)
}

fn default_level() -> &'static str {
    "info"
}

/// Filter directives for a plain level applied to our crates.
fn spec_for_level(level: &str) -> String {
    let mut s = String::from("warn");
    for t in OWN_TARGETS {
        s.push_str(&format!(",{t}={level}"));
    }
    s
}

fn saved_level(dir: &Path) -> Option<String> {
    let l = std::fs::read_to_string(dir.join(LEVEL_FILE)).ok()?.trim().to_string();
    valid_level(&l).then_some(l)
}

/// The level in effect: the saved one, else the build default.
pub fn current_level() -> String {
    DIR.get().and_then(|d| saved_level(d)).unwrap_or_else(|| default_level().to_string())
}

/// Change the level at runtime and remember it for the next start. No-op while `GL_LOG` or
/// `RUST_LOG` pins the filter. Returns false for an unknown level.
pub fn set_level(level: &str) -> bool {
    if !valid_level(level) {
        return false;
    }
    if let Some(d) = DIR.get()
        && saved_level(d).as_deref() != Some(level)
    {
        let _ = std::fs::write(d.join(LEVEL_FILE), level);
    }
    if env_overrides_level() {
        return true;
    }
    if let Some(h) = RELOAD.get() {
        let _ = h.modify(|f| *f = EnvFilter::new(spec_for_level(level)));
    }
    true
}

/// Wraps a writer so every chunk passes through [`redact`] first. The fmt layer writes one
/// formatted event per call, so patterns are never split across writes.
struct Redacting<W>(W);

impl<W: Write> Write for Redacting<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        let clean = redact(&text);
        self.0.write_all(clean.as_bytes())?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[derive(Clone)]
struct FileWriter(&'static Mutex<RollingFileAppender>);

struct FileGuard(&'static Mutex<RollingFileAppender>);

impl Write for FileGuard {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self.0.lock() {
            Ok(mut f) => f.write(buf),
            Err(_) => Ok(buf.len()),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self.0.lock() {
            Ok(mut f) => f.flush(),
            Err(_) => Ok(()),
        }
    }
}

impl<'a> fmt::MakeWriter<'a> for FileWriter {
    type Writer = Redacting<FileGuard>;
    fn make_writer(&'a self) -> Self::Writer {
        Redacting(FileGuard(self.0))
    }
}

struct StderrWriter;

impl<'a> fmt::MakeWriter<'a> for StderrWriter {
    type Writer = Redacting<io::Stderr>;
    fn make_writer(&'a self) -> Self::Writer {
        Redacting(io::stderr())
    }
}

/// Delete log files beyond [`KEEP_FILES`] and, oldest first, until the total is under the cap.
pub fn prune(dir: &Path, keep: usize, max_total: u64) {
    let mut files = log_files(dir);
    // Oldest first (names embed the date).
    files.sort();
    let mut sizes: Vec<u64> = files.iter().map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)).collect();
    let mut total: u64 = sizes.iter().sum();
    let mut i = 0;
    // Never delete the newest file.
    while i + 1 < files.len() && (files.len() - i > keep || total > max_total) {
        let _ = std::fs::remove_file(&files[i]);
        total = total.saturating_sub(sizes[i]);
        sizes[i] = 0;
        i += 1;
    }
}

/// All `gl.*.log` files in `dir`, unsorted.
pub fn log_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(FILE_PREFIX) && n.ends_with(FILE_SUFFIX))
        })
        .collect()
}

/// Set up logging. Safe to call once; later calls are ignored. Returns the log directory, or
/// None when the files could not be created (stderr logging still works in debug builds).
pub fn init(dir: &Path) -> Option<PathBuf> {
    if DIR.get().is_some() {
        return DIR.get().cloned();
    }
    let file_ok = std::fs::create_dir_all(dir).is_ok();
    let _ = DIR.set(dir.to_path_buf());
    let env = env_spec();
    let _ = ENV_OVERRIDE.set(env.clone());

    let spec = env.unwrap_or_else(|| spec_for_level(&current_level()));
    let filter = EnvFilter::try_new(&spec).unwrap_or_else(|_| EnvFilter::new(spec_for_level(default_level())));
    let (filter, handle) = reload::Layer::new(filter);
    let _ = RELOAD.set(handle);

    let mut file_layer = None;
    if file_ok {
        prune(dir, KEEP_FILES, MAX_TOTAL_BYTES);
        match RollingFileAppender::builder()
            .rotation(Rotation::DAILY)
            .filename_prefix(FILE_PREFIX)
            .filename_suffix(FILE_SUFFIX)
            .max_log_files(KEEP_FILES)
            .build(dir)
        {
            Ok(app) => {
                let w: &'static Mutex<RollingFileAppender> = Box::leak(Box::new(Mutex::new(app)));
                file_layer = Some(fmt::layer().with_ansi(false).with_writer(FileWriter(w)));
            }
            Err(e) => eprintln!("gl: cannot open log file in {}: {e}", dir.display()),
        }
    }
    let stderr_layer = cfg!(debug_assertions).then(|| fmt::layer().with_ansi(false).with_writer(StderrWriter));

    let ok = tracing_subscriber::registry().with(filter).with(file_layer).with(stderr_layer).try_init().is_ok();
    if !ok {
        return None;
    }
    install_panic_hook();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        dir = %dir.display(),
        filter = %spec,
        "logging started"
    );
    Some(dir.to_path_buf())
}

/// Log panics (message, location, backtrace) before the default hook runs.
fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "non-string panic payload".into());
        let loc = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_default();
        let thread = std::thread::current();
        let bt = std::backtrace::Backtrace::force_capture();
        tracing::error!(target: "panic", thread = thread.name().unwrap_or("unnamed"), location = %loc, "panic: {msg}\n{bt}");
        prev(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_spec_covers_own_crates() {
        let s = spec_for_level("debug");
        assert!(s.starts_with("warn,"));
        assert!(s.contains("gl_backend=debug"));
        assert!(EnvFilter::try_new(&s).is_ok());
    }

    #[test]
    fn prune_keeps_newest_and_respects_caps() {
        let t = tempfile::tempdir().unwrap();
        for d in 1..=5 {
            std::fs::write(t.path().join(format!("gl.2026-01-0{d}.log")), vec![b'x'; 100]).unwrap();
        }
        std::fs::write(t.path().join("level"), "info").unwrap();
        prune(t.path(), 3, u64::MAX);
        let mut left: Vec<_> = log_files(t.path()).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["gl.2026-01-03.log", "gl.2026-01-04.log", "gl.2026-01-05.log"]);
        prune(t.path(), 3, 150);
        assert_eq!(log_files(t.path()).len(), 1, "size cap deletes oldest but keeps the newest");
        assert!(t.path().join("level").exists());
    }

    #[test]
    fn redacting_writer_scrubs_output() {
        let mut out = Vec::new();
        Redacting(&mut out).write_all(b"GET https://x/y?key=abcd1234 status=200\n").unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(!s.contains("abcd1234") && s.contains("status=200"), "{s}");
    }
}
