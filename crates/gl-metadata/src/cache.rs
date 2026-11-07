//! Caching decorator with offline degradation.

use crate::{ArtOptions, GameMetadata, LookupQuery, MetadataSource};
use gl_core::{Error, Result, normalize_title};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

pub struct CacheEntry {
    pub data: Vec<u8>,
    /// False once the ttl has passed; stale data is still returned so callers can fall back to it offline.
    pub fresh: bool,
}

/// Byte cache keyed by string. The app backs this with gl-store's blob store.
pub trait Cache: Send + Sync {
    fn get(&self, key: &str) -> Option<CacheEntry>;
    fn put(&self, key: &str, data: &[u8], ttl: Duration);
}

#[derive(Default)]
pub struct MemoryCache {
    map: Mutex<HashMap<String, (Vec<u8>, Instant)>>,
}

impl MemoryCache {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Cache for MemoryCache {
    fn get(&self, key: &str) -> Option<CacheEntry> {
        let map = self.map.lock().unwrap();
        map.get(key).map(|(d, exp)| CacheEntry {
            data: d.clone(),
            fresh: Instant::now() < *exp,
        })
    }

    fn put(&self, key: &str, data: &[u8], ttl: Duration) {
        self.map
            .lock()
            .unwrap()
            .insert(key.to_string(), (data.to_vec(), Instant::now() + ttl));
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Ttls {
    pub found: Duration,
    /// For "no match" results, so unknown titles are not re-queried every launch.
    pub missing: Duration,
    pub art: Duration,
    pub image: Duration,
    /// After a network failure, skip the network for this long.
    pub offline_backoff: Duration,
}

impl Default for Ttls {
    fn default() -> Self {
        const DAY: u64 = 86_400;
        Self {
            found: Duration::from_secs(30 * DAY),
            missing: Duration::from_secs(3 * DAY),
            art: Duration::from_secs(14 * DAY),
            image: Duration::from_secs(90 * DAY),
            offline_backoff: Duration::from_secs(60),
        }
    }
}

pub struct CachedSource<S, C> {
    inner: S,
    cache: C,
    ttls: Ttls,
    offline_until: Mutex<Option<Instant>>,
}

fn lookup_key(q: &LookupQuery) -> String {
    let mut ids: Vec<String> = q
        .platform_ids
        .iter()
        .map(|p| format!("{}:{}", p.provider, p.id))
        .collect();
    ids.sort();
    format!(
        "meta/v1/{}/{}/{}",
        normalize_title(&q.title),
        q.year.map(|y| y.to_string()).unwrap_or_default(),
        ids.join(",")
    )
}

impl<S: MetadataSource, C: Cache> CachedSource<S, C> {
    pub fn new(inner: S, cache: C) -> Self {
        Self::with_ttls(inner, cache, Ttls::default())
    }

    pub fn with_ttls(inner: S, cache: C, ttls: Ttls) -> Self {
        Self {
            inner,
            cache,
            ttls,
            offline_until: Mutex::new(None),
        }
    }

    fn is_offline(&self) -> bool {
        self.offline_until
            .lock()
            .unwrap()
            .is_some_and(|t| Instant::now() < t)
    }

    fn mark_offline(&self) {
        *self.offline_until.lock().unwrap() = Some(Instant::now() + self.ttls.offline_backoff);
    }

    fn mark_online(&self) {
        *self.offline_until.lock().unwrap() = None;
    }

    /// Run a network call unless we recently failed; `Io` failures flip the offline flag.
    fn online<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<Option<T>> {
        if self.is_offline() {
            return Ok(None);
        }
        match f() {
            Ok(v) => {
                self.mark_online();
                Ok(Some(v))
            }
            Err(Error::Io(_)) => {
                self.mark_offline();
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}

impl<S: MetadataSource, C: Cache> MetadataSource for CachedSource<S, C> {
    fn lookup(&self, queries: &[LookupQuery]) -> Result<Vec<Option<GameMetadata>>> {
        let keys: Vec<String> = queries.iter().map(lookup_key).collect();
        let mut out: Vec<Option<GameMetadata>> = vec![None; queries.len()];
        let mut stale: Vec<Option<Option<GameMetadata>>> = vec![None; queries.len()];
        let mut miss = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            let decoded = self.cache.get(key).and_then(|e| {
                serde_json::from_slice::<Option<GameMetadata>>(&e.data)
                    .ok()
                    .map(|v| (v, e.fresh))
            });
            match decoded {
                Some((v, true)) => out[i] = v,
                Some((v, false)) => {
                    stale[i] = Some(v);
                    miss.push(i);
                }
                None => miss.push(i),
            }
        }
        if miss.is_empty() {
            return Ok(out);
        }
        let fetch: Vec<LookupQuery> = miss.iter().map(|&i| queries[i].clone()).collect();
        let fetched = self.online(|| {
            let r = self.inner.lookup(&fetch)?;
            if r.len() != fetch.len() {
                return Err(Error::Other("lookup: result count mismatch".into()));
            }
            Ok(r)
        })?;
        match fetched {
            Some(results) => {
                for (&i, r) in miss.iter().zip(results) {
                    let ttl = if r.is_some() {
                        self.ttls.found
                    } else {
                        self.ttls.missing
                    };
                    if let Ok(bytes) = serde_json::to_vec(&r) {
                        self.cache.put(&keys[i], &bytes, ttl);
                    }
                    out[i] = r;
                }
            }
            None => {
                for &i in &miss {
                    out[i] = stale[i].take().flatten();
                }
            }
        }
        Ok(out)
    }

    fn art(&self, igdb_id: u64) -> Result<ArtOptions> {
        let key = format!("art/v1/{igdb_id}");
        let cached = self.cache.get(&key).and_then(|e| {
            serde_json::from_slice::<ArtOptions>(&e.data)
                .ok()
                .map(|a| (a, e.fresh))
        });
        if let Some((a, true)) = &cached {
            return Ok(a.clone());
        }
        match self.online(|| self.inner.art(igdb_id))? {
            Some(art) => {
                if let Ok(bytes) = serde_json::to_vec(&art) {
                    self.cache.put(&key, &bytes, self.ttls.art);
                }
                Ok(art)
            }
            None => Ok(cached.map(|(a, _)| a).unwrap_or_default()),
        }
    }

    /// Offline with nothing cached yields `Error::Io`; callers should fall back to generated art.
    fn fetch_image(&self, url: &str) -> Result<Vec<u8>> {
        let key = format!("img/v1/{url}");
        let cached = self.cache.get(&key);
        if let Some(e) = cached.as_ref().filter(|e| e.fresh) {
            return Ok(e.data.clone());
        }
        match self.online(|| self.inner.fetch_image(url))? {
            Some(bytes) => {
                self.cache.put(&key, &bytes, self.ttls.image);
                Ok(bytes)
            }
            None => cached
                .map(|e| e.data)
                .ok_or_else(|| Error::Io("offline and image not cached".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    #[derive(Clone, Default)]
    struct Fake {
        online: Arc<AtomicBool>,
        calls: Arc<AtomicUsize>,
        sizes: Arc<Mutex<Vec<usize>>>,
    }

    impl Fake {
        fn up() -> Self {
            let f = Self::default();
            f.online.store(true, Ordering::SeqCst);
            f
        }
        fn gate(&self) -> Result<()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.online.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err(Error::Io("down".into()))
            }
        }
    }

    impl MetadataSource for Fake {
        fn lookup(&self, qs: &[LookupQuery]) -> Result<Vec<Option<GameMetadata>>> {
            self.gate()?;
            self.sizes.lock().unwrap().push(qs.len());
            Ok(qs
                .iter()
                .enumerate()
                .map(|(i, q)| {
                    (q.title != "unknown").then(|| GameMetadata {
                        igdb_id: i as u64 + 1,
                        name: q.title.clone(),
                        ..Default::default()
                    })
                })
                .collect())
        }
        fn art(&self, _: u64) -> Result<ArtOptions> {
            self.gate()?;
            Ok(ArtOptions {
                heroes: vec!["h".into()],
                ..Default::default()
            })
        }
        fn fetch_image(&self, _: &str) -> Result<Vec<u8>> {
            self.gate()?;
            Ok(vec![1, 2, 3])
        }
    }

    fn q(t: &str) -> LookupQuery {
        LookupQuery::new(t)
    }

    #[test]
    fn batches_misses_and_serves_hits_from_cache() {
        let fake = Fake::up();
        let c = CachedSource::new(fake.clone(), MemoryCache::new());
        c.lookup(&[q("Hades")]).unwrap();
        let out = c.lookup(&[q("hades"), q("Celeste"), q("Portal")]).unwrap();
        assert_eq!(out[0].as_ref().unwrap().name, "Hades");
        assert_eq!(*fake.sizes.lock().unwrap(), vec![1, 2]);
        c.lookup(&[q("Hades"), q("Celeste"), q("Portal")]).unwrap();
        assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn caches_negative_results() {
        let fake = Fake::up();
        let c = CachedSource::new(fake.clone(), MemoryCache::new());
        assert!(c.lookup(&[q("unknown")]).unwrap()[0].is_none());
        assert!(c.lookup(&[q("unknown")]).unwrap()[0].is_none());
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn offline_returns_stale_or_none_and_backs_off() {
        let fake = Fake::up();
        let ttls = Ttls {
            found: Duration::ZERO,
            ..Ttls::default()
        };
        let c = CachedSource::with_ttls(fake.clone(), MemoryCache::new(), ttls);
        c.lookup(&[q("Hades")]).unwrap();
        fake.online.store(false, Ordering::SeqCst);
        let out = c.lookup(&[q("Hades"), q("Never Seen")]).unwrap();
        assert!(out[0].is_some(), "stale entry served");
        assert!(out[1].is_none());
        let calls = fake.calls.load(Ordering::SeqCst);
        c.lookup(&[q("Another")]).unwrap();
        assert_eq!(
            fake.calls.load(Ordering::SeqCst),
            calls,
            "no network while backing off"
        );
    }

    #[test]
    fn non_network_errors_propagate() {
        struct Denied;
        impl MetadataSource for Denied {
            fn lookup(&self, _: &[LookupQuery]) -> Result<Vec<Option<GameMetadata>>> {
                Err(Error::Auth("bad key".into()))
            }
            fn art(&self, _: u64) -> Result<ArtOptions> {
                unreachable!()
            }
            fn fetch_image(&self, _: &str) -> Result<Vec<u8>> {
                unreachable!()
            }
        }
        let c = CachedSource::new(Denied, MemoryCache::new());
        assert!(matches!(c.lookup(&[q("x")]), Err(Error::Auth(_))));
    }

    #[test]
    fn art_and_images_degrade_offline() {
        let fake = Fake::up();
        let ttls = Ttls {
            art: Duration::ZERO,
            image: Duration::ZERO,
            ..Ttls::default()
        };
        let c = CachedSource::with_ttls(fake.clone(), MemoryCache::new(), ttls);
        assert_eq!(c.art(1).unwrap().heroes, vec!["h"]);
        assert_eq!(c.fetch_image("https://x/a.png").unwrap(), vec![1, 2, 3]);
        fake.online.store(false, Ordering::SeqCst);
        assert_eq!(c.art(1).unwrap().heroes, vec!["h"]);
        assert_eq!(c.art(2).unwrap(), ArtOptions::default());
        assert_eq!(c.fetch_image("https://x/a.png").unwrap(), vec![1, 2, 3]);
        assert!(matches!(
            c.fetch_image("https://x/b.png"),
            Err(Error::Io(_))
        ));
    }
}
