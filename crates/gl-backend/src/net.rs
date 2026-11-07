//! Network sources, injectable for tests. Everything here is offline-tolerant.

use crate::{Ctx, Inner, blobcache::BlobCache};
use gl_core::{Error, Result};
use gl_metadata::{
    ArtOptions, CachedSource, GameMetadata, Http, HttpRequest, LookupQuery, MetadataClient, MetadataSource, UreqHttp,
};
use std::sync::Arc;

pub(crate) struct Net {
    /// Lookup and art listings (cached in the profile blob store).
    pub meta: Arc<dyn MetadataSource>,
    /// Raw image bytes; we cache decoded art ourselves, so no second copy is kept.
    pub raw: Arc<dyn MetadataSource>,
    /// False when no proxy or keys are configured: only provider art URLs work.
    pub has_meta: bool,
}

struct Dyn(Arc<dyn MetadataSource>);

impl MetadataSource for Dyn {
    fn lookup(&self, q: &[LookupQuery]) -> Result<Vec<Option<GameMetadata>>> {
        self.0.lookup(q)
    }
    fn art(&self, igdb_id: u64) -> Result<ArtOptions> {
        self.0.art(igdb_id)
    }
    fn fetch_image(&self, url: &str) -> Result<Vec<u8>> {
        self.0.fetch_image(url)
    }
}

/// `general.offline`: nothing leaves the machine.
struct Offline;

impl MetadataSource for Offline {
    fn lookup(&self, q: &[LookupQuery]) -> Result<Vec<Option<GameMetadata>>> {
        Ok(vec![None; q.len()])
    }
    fn art(&self, _igdb_id: u64) -> Result<ArtOptions> {
        Ok(ArtOptions::default())
    }
    fn fetch_image(&self, _url: &str) -> Result<Vec<u8>> {
        Err(Error::Io("offline mode".into()))
    }
}

/// No metadata service configured: provider-supplied image URLs only.
struct HttpImages(Arc<dyn Http>);

impl MetadataSource for HttpImages {
    fn lookup(&self, q: &[LookupQuery]) -> Result<Vec<Option<GameMetadata>>> {
        Ok(vec![None; q.len()])
    }
    fn art(&self, _igdb_id: u64) -> Result<ArtOptions> {
        Ok(ArtOptions::default())
    }
    fn fetch_image(&self, url: &str) -> Result<Vec<u8>> {
        if !url.starts_with("https://") && !url.starts_with("http://") {
            return Err(Error::Unsupported("only http(s) image urls".into()));
        }
        Ok(self.0.send(&HttpRequest::get(url))?.check("image")?.body)
    }
}

impl Inner {
    /// The network sources for the profile, rebuilt when the relevant settings change.
    pub(crate) fn net(&self, ctx: &Ctx) -> Arc<Net> {
        if ctx.offline() {
            let off: Arc<dyn MetadataSource> = Arc::new(Offline);
            return Arc::new(Net { meta: off.clone(), raw: off, has_meta: false });
        }
        if let Some(o) = &self.cfg.metadata {
            return Arc::new(Net { meta: o.clone(), raw: o.clone(), has_meta: true });
        }
        let enabled = ctx.setting("metadata.enabled").and_then(|v| crate::util::as_bool(&v)).unwrap_or(true);
        let proxy = ctx
            .setting_str("metadata.proxy_url")
            .or_else(|| self.cfg.default_proxy_url.clone())
            .filter(|s| !s.trim().is_empty());
        let tid = ctx.setting_str("metadata.twitch_client_id").filter(|s| !s.is_empty());
        let tsec = self.secrets.get(&ctx.secret_name("metadata.twitch_secret")).filter(|s| !s.is_empty());
        let sgdb = self.secrets.get(&ctx.secret_name("metadata.sgdb_key")).filter(|s| !s.is_empty());
        let sig = format!("{enabled}|{proxy:?}|{tid:?}|{tsec:?}|{sgdb:?}");
        {
            let cur = ctx.net.lock().unwrap();
            if let Some((s, n)) = cur.as_ref()
                && *s == sig
            {
                return n.clone();
            }
        }
        let client = if !enabled {
            None
        } else if let Some(url) = proxy {
            Some(MetadataClient::proxy(url))
        } else if let (Some(id), Some(sec), Some(key)) = (tid, tsec, sgdb) {
            Some(MetadataClient::direct(id, sec, key))
        } else {
            None
        };
        let net = match client {
            Some(c) => {
                let raw: Arc<dyn MetadataSource> = Arc::new(c);
                let cached = CachedSource::new(Dyn(raw.clone()), BlobCache { store: ctx.blobs.clone() });
                Net { meta: Arc::new(cached), raw, has_meta: true }
            }
            None => {
                let raw: Arc<dyn MetadataSource> = Arc::new(HttpImages(UreqHttp::shared()));
                Net { meta: raw.clone(), raw, has_meta: false }
            }
        };
        let net = Arc::new(net);
        *ctx.net.lock().unwrap() = Some((sig, net.clone()));
        net
    }
}
