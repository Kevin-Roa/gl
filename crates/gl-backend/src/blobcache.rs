//! `gl_metadata::Cache` over the profile's encrypted blob store. Entries carry an expiry stamp.

use gl_metadata::{Cache, CacheEntry};
use gl_store::BlobStore;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

pub(crate) struct BlobCache {
    pub store: Arc<Mutex<BlobStore>>,
}

fn now() -> i64 {
    gl_ui::backend::now_unix()
}

impl Cache for BlobCache {
    fn get(&self, key: &str) -> Option<CacheEntry> {
        let raw = self.store.lock().ok()?.get(&format!("mc/{key}")).ok().flatten()?;
        if raw.len() < 8 {
            return None;
        }
        let exp = i64::from_be_bytes(raw[..8].try_into().ok()?);
        Some(CacheEntry { data: raw[8..].to_vec(), fresh: now() < exp })
    }

    fn put(&self, key: &str, data: &[u8], ttl: Duration) {
        let mut buf = Vec::with_capacity(data.len() + 8);
        buf.extend_from_slice(&(now() + ttl.as_secs() as i64).to_be_bytes());
        buf.extend_from_slice(data);
        if let Ok(mut s) = self.store.lock() {
            let _ = s.put(&format!("mc/{key}"), &buf);
        }
    }
}
