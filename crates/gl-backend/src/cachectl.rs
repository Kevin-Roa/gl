//! Local cache accounting, clearing and pruning for the settings Cache section.
//!
//! Four caches, all rebuilt on demand and none holding user data:
//! - decoded art (`<data>/cache/art/<profile>/`, files),
//! - processed art grids (`<data>/cache/grids/<profile>/`, files),
//! - metadata responses (blob store keys `mc/…`),
//! - downloaded images (the other blob store keys, except `art-override/…` which holds
//!   images the user picked and is kept).

use crate::{BLOB_BUDGET, Ctx, art};
use gl_ui::backend::{CacheKind, CachePolicy, CacheUsage};
use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const METADATA_PREFIX: &str = "mc/";
const KEEP_PREFIXES: [&str; 2] = [METADATA_PREFIX, "art-override/"];

fn art_dir(data: &Path, ctx: &Ctx) -> PathBuf {
    data.join("cache").join("art").join(ctx.profile.id.to_string())
}

fn grids_dir(data: &Path, ctx: &Ctx) -> PathBuf {
    data.join("cache").join("grids").join(ctx.profile.id.to_string())
}

/// Total size of the regular files directly inside `dir`.
pub(crate) fn dir_bytes(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.filter_map(|e| e.ok()?.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
}

/// Delete the regular files directly inside `dir`. Returns the bytes freed.
pub(crate) fn clear_dir(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let mut freed = 0;
    for e in rd.filter_map(|e| e.ok()) {
        let Ok(m) = e.metadata() else { continue };
        if m.is_file() && std::fs::remove_file(e.path()).is_ok() {
            freed += m.len();
        }
    }
    freed
}

/// Delete files in `dir` last written more than `max_age` ago. Returns the bytes freed.
pub(crate) fn prune_older_than(dir: &Path, max_age: Duration) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let now = SystemTime::now();
    let mut freed = 0;
    for e in rd.filter_map(|e| e.ok()) {
        let Ok(m) = e.metadata() else { continue };
        let old = m.modified().ok().and_then(|t| now.duration_since(t).ok()).is_some_and(|age| age > max_age);
        if m.is_file() && old && std::fs::remove_file(e.path()).is_ok() {
            freed += m.len();
        }
    }
    freed
}

/// Share of a total size limit given to (art, grids, blob store).
pub(crate) fn budgets(max_bytes: u64) -> (u64, u64, u64) {
    (max_bytes / 2, max_bytes / 5, max_bytes - max_bytes / 2 - max_bytes / 5)
}

pub(crate) fn usage(data: &Path, ctx: &Ctx) -> CacheUsage {
    let (metadata, blobs) = match ctx.blobs.lock() {
        Ok(b) => {
            let total = b.total_bytes().unwrap_or(0);
            let metadata = b.bytes_with_prefix(METADATA_PREFIX).unwrap_or(0);
            let kept = b.bytes_with_prefix("art-override/").unwrap_or(0);
            (metadata, total.saturating_sub(metadata + kept))
        }
        Err(_) => (0, 0),
    };
    CacheUsage {
        art: dir_bytes(&art_dir(data, ctx)),
        grids: dir_bytes(&grids_dir(data, ctx)),
        metadata,
        blobs,
        location: Some(data.join("cache")),
    }
}

/// Clear caches. Returns bytes freed (blob store sizes are the stored, encrypted sizes).
pub(crate) fn clear(data: &Path, ctx: &Ctx, kind: CacheKind) -> u64 {
    let all = kind == CacheKind::All;
    let mut freed = 0;
    if all || kind == CacheKind::Art {
        freed += clear_dir(&art_dir(data, ctx));
        ctx.art.forget_all();
    }
    if all || kind == CacheKind::Grids {
        freed += clear_dir(&grids_dir(data, ctx));
    }
    if let Ok(mut b) = ctx.blobs.lock() {
        if all || kind == CacheKind::Metadata {
            freed += b.bytes_with_prefix(METADATA_PREFIX).unwrap_or(0);
            let _ = b.remove_prefix(METADATA_PREFIX);
        }
        if all || kind == CacheKind::Blobs {
            let before = b.total_bytes().unwrap_or(0);
            let _ = b.remove_except_prefixes(&KEEP_PREFIXES);
            freed += before.saturating_sub(b.total_bytes().unwrap_or(0));
        }
    }
    tracing::info!(?kind, freed, "cache cleared");
    freed
}

/// Apply the age limit, then keep each cache within its share of the size limit (oldest
/// files first). Zero limits are skipped. Returns bytes freed.
pub(crate) fn prune(data: &Path, ctx: &Ctx, policy: CachePolicy) -> u64 {
    let (art_dir, grids_dir) = (art_dir(data, ctx), grids_dir(data, ctx));
    let before = dir_bytes(&art_dir) + dir_bytes(&grids_dir);
    if policy.max_age_days > 0 {
        let age = Duration::from_secs(policy.max_age_days as u64 * 86_400);
        prune_older_than(&art_dir, age);
        prune_older_than(&grids_dir, age);
    }
    let mut blob_budget = BLOB_BUDGET;
    if policy.max_bytes > 0 {
        let (a, g, b) = budgets(policy.max_bytes);
        art::prune(&art_dir, a);
        art::prune(&grids_dir, g);
        blob_budget = b.min(BLOB_BUDGET);
    }
    let mut freed = before.saturating_sub(dir_bytes(&art_dir) + dir_bytes(&grids_dir));
    if let Ok(mut b) = ctx.blobs.lock() {
        let was = b.total_bytes().unwrap_or(0);
        let _ = b.set_max_bytes(blob_budget);
        freed += was.saturating_sub(b.total_bytes().unwrap_or(0));
    }
    if freed > 0 {
        tracing::info!(freed, "cache pruned");
    }
    freed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_helpers_count_clear_and_age() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a"), [0u8; 100]).unwrap();
        std::fs::write(d.path().join("b"), [0u8; 50]).unwrap();
        assert_eq!(dir_bytes(d.path()), 150);
        assert_eq!(prune_older_than(d.path(), Duration::from_secs(3600)), 0);
        assert_eq!(dir_bytes(d.path()), 150);
        assert_eq!(prune_older_than(d.path(), Duration::ZERO), 150);
        std::fs::write(d.path().join("c"), [0u8; 7]).unwrap();
        assert_eq!(clear_dir(d.path()), 7);
        assert_eq!(dir_bytes(d.path()), 0);
        assert_eq!(dir_bytes(&d.path().join("missing")), 0);
    }

    #[test]
    fn budgets_split_the_limit() {
        let (a, g, b) = budgets(1000);
        assert_eq!(a + g + b, 1000);
        assert!(a > g);
    }
}
