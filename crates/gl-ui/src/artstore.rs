//! Non-blocking access to `Backend::art_image`. Renders ask for art; misses are queued and
//! resolved on the background executor, so decoding never happens inside a frame.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use gl_core::GameId;

use crate::backend::{ArtImage, ArtKind};

type Key = (GameId, ArtKind);

#[derive(Clone)]
enum Slot {
    Loading,
    Missing,
    Ready(Arc<ArtImage>),
}

#[derive(Default)]
pub struct ArtStore {
    map: HashMap<Key, (Slot, bool)>,
    queue: Vec<Key>,
    inflight: HashSet<Key>,
}

fn same(a: &ArtImage, b: &ArtImage) -> bool {
    a.w == b.w && a.h == b.h && a.luma == b.luma
}

impl ArtStore {
    /// Cached art if present. Unknown or stale entries are queued for loading.
    pub fn get(&mut self, id: &GameId, kind: ArtKind) -> Option<Arc<ArtImage>> {
        let key = (id.clone(), kind);
        match self.map.get_mut(&key) {
            Some((slot, stale)) => {
                if *stale && !self.inflight.contains(&key) {
                    *stale = false;
                    self.inflight.insert(key.clone());
                    self.queue.push(key);
                }
                match slot {
                    Slot::Ready(a) => Some(a.clone()),
                    _ => None,
                }
            }
            None => {
                self.map.insert(key.clone(), (Slot::Loading, false));
                self.inflight.insert(key.clone());
                self.queue.push(key);
                None
            }
        }
    }

    /// Whether a load for this art is still in flight (nothing to show yet, but something will be).
    pub fn is_loading(&self, id: &GameId, kind: ArtKind) -> bool {
        matches!(self.map.get(&(id.clone(), kind)), Some((Slot::Loading, _)))
    }

    pub fn take_requests(&mut self) -> Vec<(GameId, ArtKind)> {
        std::mem::take(&mut self.queue)
    }

    /// Record loaded results. Returns whether anything visible changed.
    pub fn finish(&mut self, results: Vec<(Key, Option<Arc<ArtImage>>)>) -> bool {
        let mut changed = false;
        for (key, img) in results {
            self.inflight.remove(&key);
            let old = self.map.get(&key).map(|(s, _)| s.clone());
            let new = match (img, old) {
                // Keep the old Arc when the content is identical so texture caches stay valid.
                (Some(n), Some(Slot::Ready(o))) if same(&n, &o) => Slot::Ready(o),
                (Some(n), _) => {
                    changed = true;
                    Slot::Ready(n)
                }
                (None, Some(Slot::Ready(_))) => {
                    changed = true;
                    Slot::Missing
                }
                (None, _) => Slot::Missing,
            };
            self.map.insert(key, (new, false));
        }
        changed
    }

    /// Mark everything stale (library data changed); entries keep serving until reloaded.
    pub fn invalidate(&mut self) {
        for (_, stale) in self.map.values_mut() {
            *stale = true;
        }
    }

    /// New art may have arrived: entries without an image are asked for again on next use.
    /// Entries that already have one are untouched.
    pub fn retry_unready(&mut self) {
        for (slot, stale) in self.map.values_mut() {
            if !matches!(slot, Slot::Ready(_)) {
                *stale = true;
            }
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(v: u8) -> Arc<ArtImage> {
        Arc::new(ArtImage { w: 2, h: 2, luma: vec![v; 4], hue: (10.0, 0.5), chroma: None })
    }

    #[test]
    fn miss_is_queued_once_and_resolved() {
        let mut s = ArtStore::default();
        let id = GameId::new("a");
        assert!(s.get(&id, ArtKind::Hero).is_none());
        assert!(s.get(&id, ArtKind::Hero).is_none());
        let reqs = s.take_requests();
        assert_eq!(reqs.len(), 1);
        assert!(s.finish(vec![((id.clone(), ArtKind::Hero), Some(img(9)))]));
        assert!(s.get(&id, ArtKind::Hero).is_some());
        assert!(s.get(&id, ArtKind::Cover).is_none());
        assert_eq!(s.take_requests().len(), 1);
    }

    #[test]
    fn retry_unready_requeues_only_entries_without_art() {
        let mut s = ArtStore::default();
        let (a, b) = (GameId::new("a"), GameId::new("b"));
        s.get(&a, ArtKind::Cover);
        s.get(&b, ArtKind::Cover);
        s.take_requests();
        s.finish(vec![((a.clone(), ArtKind::Cover), Some(img(1))), ((b.clone(), ArtKind::Cover), None)]);
        s.retry_unready();
        assert!(s.get(&a, ArtKind::Cover).is_some());
        assert!(s.get(&b, ArtKind::Cover).is_none());
        assert_eq!(s.take_requests(), vec![(b, ArtKind::Cover)]);
    }

    #[test]
    fn stale_entries_reload_but_keep_serving_and_identical_content_keeps_arc() {
        let mut s = ArtStore::default();
        let id = GameId::new("a");
        let key = (id.clone(), ArtKind::Cover);
        s.get(&id, ArtKind::Cover);
        s.take_requests();
        let first = img(7);
        s.finish(vec![(key.clone(), Some(first.clone()))]);
        s.invalidate();
        let served = s.get(&id, ArtKind::Cover).expect("still served while stale");
        assert!(Arc::ptr_eq(&served, &first));
        assert_eq!(s.take_requests().len(), 1);
        // Same content from the backend: no change, same Arc.
        assert!(!s.finish(vec![(key.clone(), Some(img(7)))]));
        assert!(Arc::ptr_eq(&s.get(&id, ArtKind::Cover).unwrap(), &first));
        // New content replaces it.
        s.invalidate();
        s.get(&id, ArtKind::Cover);
        s.take_requests();
        assert!(s.finish(vec![(key, Some(img(8)))]));
        assert!(!Arc::ptr_eq(&s.get(&id, ArtKind::Cover).unwrap(), &first));
    }
}
