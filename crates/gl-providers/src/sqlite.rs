//! Helpers for reading other applications' SQLite databases without disturbing them.

use gl_core::{Error, Result};
use rusqlite::Connection;
use std::path::{Path, PathBuf};

/// A private copy of a database (plus `-wal`/`-shm` sidecars) that is deleted on drop. Launchers keep
/// their databases locked and in WAL mode, so we never open the original.
pub(crate) struct DbCopy {
    pub conn: Connection,
    files: Vec<PathBuf>,
}

impl Drop for DbCopy {
    fn drop(&mut self) {
        for f in &self.files {
            let _ = std::fs::remove_file(f);
        }
    }
}

pub(crate) fn open_copy(src: &Path, tag: &str) -> Result<DbCopy> {
    if !src.is_file() {
        return Err(Error::Unsupported(format!(
            "{tag} database not found at {}",
            src.display()
        )));
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base = std::env::temp_dir().join(format!("gl-{tag}-{}-{nanos}.db", std::process::id()));
    let mut files = Vec::new();
    for suffix in ["", "-wal", "-shm"] {
        let mut from = src.as_os_str().to_owned();
        from.push(suffix);
        let mut to = base.as_os_str().to_owned();
        to.push(suffix);
        let (from, to) = (PathBuf::from(from), PathBuf::from(to));
        if from.is_file() {
            match std::fs::copy(&from, &to) {
                Ok(_) => files.push(to),
                Err(e) if suffix.is_empty() => {
                    return Err(Error::Io(format!("copy {tag} database: {e}")));
                }
                Err(_) => {}
            }
        }
    }
    let conn = Connection::open(&base).map_err(|e| Error::Other(format!("{tag} database: {e}")))?;
    Ok(DbCopy { conn, files })
}

pub(crate) fn table_columns(conn: &Connection, table: &str) -> Vec<String> {
    // Table names here are compile-time constants, never user input.
    let Ok(mut st) = conn.prepare(&format!("PRAGMA table_info({table})")) else {
        return Vec::new();
    };
    st.query_map([], |r| r.get::<_, String>(1))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}
