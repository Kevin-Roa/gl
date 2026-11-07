//! Reads the tail of the newest log file for the in-app viewer and "Copy recent log".

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

/// Severity of a log line, ordered from least to most severe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub const ALL: [LogLevel; 5] = [LogLevel::Trace, LogLevel::Debug, LogLevel::Info, LogLevel::Warn, LogLevel::Error];

    pub fn label(self) -> &'static str {
        match self {
            LogLevel::Trace => "Trace",
            LogLevel::Debug => "Debug",
            LogLevel::Info => "Info",
            LogLevel::Warn => "Warn",
            LogLevel::Error => "Error",
        }
    }
}

/// The level of a formatted line (`<timestamp>  INFO target: msg`), None for continuation
/// lines such as backtraces.
pub fn parse_level(line: &str) -> Option<LogLevel> {
    let mut it = line.split_whitespace();
    let ts = it.next()?;
    if !ts.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    match it.next()? {
        "TRACE" => Some(LogLevel::Trace),
        "DEBUG" => Some(LogLevel::Debug),
        "INFO" => Some(LogLevel::Info),
        "WARN" => Some(LogLevel::Warn),
        "ERROR" => Some(LogLevel::Error),
        _ => None,
    }
}

/// Keep lines at or above `min`. Continuation lines follow the entry they belong to.
pub fn filter_min_level(lines: &[String], min: LogLevel) -> Vec<String> {
    let mut keep = true;
    let mut out = Vec::new();
    for l in lines {
        if let Some(lv) = parse_level(l) {
            keep = lv >= min;
        }
        if keep {
            out.push(l.clone());
        }
    }
    out
}

/// Last `max` lines across the newest log files in `dir`.
pub fn recent_lines_in(dir: &Path, max: usize) -> Vec<String> {
    let mut files = crate::log_files(dir);
    files.sort();
    let mut out: Vec<String> = Vec::new();
    for f in files.iter().rev() {
        let mut lines = tail_lines(f, max - out.len().min(max));
        lines.append(&mut out);
        out = lines;
        if out.len() >= max {
            break;
        }
    }
    let skip = out.len().saturating_sub(max);
    out.split_off(skip)
}

/// Last `max` lines of the current process's logs.
pub fn recent_lines(max: usize) -> Vec<String> {
    crate::log_dir().map(|d| recent_lines_in(&d, max)).unwrap_or_default()
}

/// Last `max` lines of a file, reading at most the final 512 KiB.
fn tail_lines(path: &Path, max: usize) -> Vec<String> {
    const WINDOW: u64 = 512 * 1024;
    let Ok(mut f) = File::open(path) else { return Vec::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(WINDOW);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    let _ = f.read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0); // probably cut mid-line
    }
    let skip = lines.len().saturating_sub(max);
    lines[skip..].iter().map(|s| s.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_levels() {
        assert_eq!(parse_level("2026-11-07T10:00:00.123456Z  INFO gl_backend: hi"), Some(LogLevel::Info));
        assert_eq!(parse_level("2026-11-07T10:00:00.123456Z ERROR panic: x"), Some(LogLevel::Error));
        assert_eq!(parse_level("   0: std::backtrace"), None);
        assert_eq!(parse_level(""), None);
    }

    #[test]
    fn filter_keeps_continuations_with_their_entry() {
        let lines: Vec<String> = [
            "2026-01-01T00:00:00Z DEBUG a: noisy",
            "2026-01-01T00:00:01Z ERROR panic: boom",
            "   0: frame",
            "2026-01-01T00:00:02Z  INFO a: ok",
            "   continuation of info",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(filter_min_level(&lines, LogLevel::Warn), lines[1..3].to_vec());
        assert_eq!(filter_min_level(&lines, LogLevel::Trace).len(), 5);
    }

    #[test]
    fn tails_across_files() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("gl.2026-01-01.log"), "a1\na2\na3\n").unwrap();
        std::fs::write(t.path().join("gl.2026-01-02.log"), "b1\nb2\n").unwrap();
        assert_eq!(recent_lines_in(t.path(), 4), ["a2", "a3", "b1", "b2"].map(String::from).to_vec());
        assert_eq!(recent_lines_in(t.path(), 2), vec!["b1".to_string(), "b2".to_string()]);
        assert!(recent_lines_in(&t.path().join("none"), 5).is_empty());
    }
}
