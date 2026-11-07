//! State and helpers for the settings Cache section: usage numbers, the pending "clear"
//! confirmation and the prune policy derived from preferences.

use crate::{
    backend::{CacheKind, CachePolicy, CacheUsage},
    style::Prefs,
};

/// What the Cache pane is showing.
#[derive(Default)]
pub struct CacheUi {
    /// Last measured usage; `None` until the first measurement finishes.
    pub usage: Option<CacheUsage>,
    /// A measurement is running.
    pub measuring: bool,
    /// A clear or prune is running (buttons are disabled meanwhile).
    pub working: bool,
    /// The cache the user asked to clear and still has to confirm.
    pub confirm: Option<CacheKind>,
    /// The section has been measured since it was last opened.
    pub fresh: bool,
}

impl CacheKind {
    /// Short name used in labels and toasts.
    pub fn label(self) -> &'static str {
        match self {
            CacheKind::Art => "art cache",
            CacheKind::Grids => "processed art",
            CacheKind::Metadata => "metadata cache",
            CacheKind::Blobs => "downloaded images",
            CacheKind::All => "all caches",
        }
    }
}

/// Human-readable size: `0 B`, `12.4 KB`, `3.2 MB`, `1.50 GB`.
pub fn format_bytes(n: u64) -> String {
    const KB: f64 = 1024.0;
    let f = n as f64;
    if f < KB {
        format!("{n} B")
    } else if f < KB * KB {
        format!("{:.1} KB", f / KB)
    } else if f < KB * KB * KB {
        format!("{:.1} MB", f / (KB * KB))
    } else {
        format!("{:.2} GB", f / (KB * KB * KB))
    }
}

/// The prune limits from preferences. With auto-prune off there are no limits.
pub fn policy_from(prefs: &Prefs) -> CachePolicy {
    if !prefs.bool("cache.auto_prune") {
        return CachePolicy::default();
    }
    CachePolicy {
        max_bytes: (prefs.num("cache.max_mb").max(0.0) as u64).saturating_mul(1024 * 1024),
        max_age_days: prefs.string("cache.max_age").parse().unwrap_or(0),
    }
}

/// Fraction (0..=1) of the size limit in use, or `None` when there is no limit.
pub fn used_fraction(usage: &CacheUsage, policy: CachePolicy) -> Option<f32> {
    (policy.max_bytes > 0).then(|| (usage.total() as f64 / policy.max_bytes as f64).clamp(0.0, 1.0) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn formats_sizes() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024 / 2), "1.50 GB");
    }

    #[test]
    fn policy_follows_preferences() {
        let mut v = BTreeMap::new();
        let p = policy_from(&Prefs::new(v.clone()));
        assert_eq!(p, CachePolicy { max_bytes: 2048 * 1024 * 1024, max_age_days: 0 });
        v.insert("cache.max_age".into(), serde_json::json!("90"));
        v.insert("cache.max_mb".into(), serde_json::json!(512.0));
        assert_eq!(policy_from(&Prefs::new(v.clone())), CachePolicy { max_bytes: 512 * 1024 * 1024, max_age_days: 90 });
        v.insert("cache.auto_prune".into(), serde_json::json!(false));
        assert_eq!(policy_from(&Prefs::new(v)), CachePolicy::default());
    }

    #[test]
    fn fraction_is_clamped_and_optional() {
        let u = CacheUsage { art: 50, grids: 50, ..Default::default() };
        assert_eq!(used_fraction(&u, CachePolicy { max_bytes: 200, max_age_days: 0 }), Some(0.5));
        assert_eq!(used_fraction(&u, CachePolicy { max_bytes: 10, max_age_days: 0 }), Some(1.0));
        assert_eq!(used_fraction(&u, CachePolicy::default()), None);
    }
}
