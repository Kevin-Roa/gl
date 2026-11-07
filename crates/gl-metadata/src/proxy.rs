//! Proxy mode: talks to our gl-proxy Worker, which holds all API keys.

use crate::http::{Http, HttpRequest};
use crate::{ArtOptions, GameMetadata, LookupQuery, MetadataSource};
use gl_core::{Error, Result};
use std::sync::Arc;

/// Must match the Worker's per-request limit.
const LOOKUP_BATCH: usize = 50;

pub struct ProxySource {
    base: String,
    http: Arc<dyn Http>,
}

impl ProxySource {
    pub fn new(base_url: impl Into<String>, http: Arc<dyn Http>) -> Self {
        Self {
            base: base_url.into().trim_end_matches('/').to_string(),
            http,
        }
    }
}

impl MetadataSource for ProxySource {
    fn lookup(&self, queries: &[LookupQuery]) -> Result<Vec<Option<GameMetadata>>> {
        let mut out = Vec::with_capacity(queries.len());
        for chunk in queries.chunks(LOOKUP_BATCH) {
            let body = serde_json::json!({ "titles": chunk }).to_string();
            let req = HttpRequest::post(format!("{}/v1/games/lookup", self.base), body)
                .header("Content-Type", "application/json");
            let v = self.http.send(&req)?.check("proxy lookup")?.json()?;
            let results: Vec<Option<GameMetadata>> =
                serde_json::from_value(v["results"].clone())
                    .map_err(|e| Error::Other(format!("proxy lookup: {e}")))?;
            if results.len() != chunk.len() {
                return Err(Error::Other("proxy lookup: result count mismatch".into()));
            }
            out.extend(results);
        }
        Ok(out)
    }

    fn art(&self, igdb_id: u64) -> Result<ArtOptions> {
        let v = self
            .http
            .send(&HttpRequest::get(format!("{}/v1/art/{igdb_id}", self.base)))?
            .check("proxy art")?
            .json()?;
        serde_json::from_value(v).map_err(|e| Error::Other(format!("proxy art: {e}")))
    }

    fn fetch_image(&self, url: &str) -> Result<Vec<u8>> {
        // Image URLs come from the proxy itself or from IGDB/SteamGridDB CDNs; both are plain GETs.
        if !url.starts_with("https://") && !url.starts_with(&self.base) {
            return Err(Error::Unsupported("only https image urls".into()));
        }
        Ok(self.http.send(&HttpRequest::get(url))?.check("image")?.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PlatformId;
    use crate::http::HttpResponse;
    use crate::http::fake::FakeHttp;
    use serde_json::json;

    #[test]
    fn lookup_posts_only_titles_and_ids() {
        let http = FakeHttp::new(|r| {
            let body: serde_json::Value = serde_json::from_slice(r.body.as_ref().unwrap()).unwrap();
            let n = body["titles"].as_array().unwrap().len();
            let results: Vec<_> = (0..n)
                .map(|i| {
                    if i == 0 {
                        json!({"igdb_id":1,"name":"A"})
                    } else {
                        json!(null)
                    }
                })
                .collect();
            Ok(HttpResponse::new(
                200,
                json!({ "results": results }).to_string(),
            ))
        });
        let s = ProxySource::new("https://p.example/", http.clone());
        let mut q = LookupQuery::new("A");
        q.platform_ids = vec![PlatformId {
            provider: "steam".into(),
            id: "1".into(),
        }];
        let out = s.lookup(&[q]).unwrap();
        assert_eq!(out[0].as_ref().unwrap().name, "A");
        let req = &http.requests()[0];
        assert_eq!(req.url, "https://p.example/v1/games/lookup");
        let sent = String::from_utf8(req.body.clone().unwrap()).unwrap();
        let sent: serde_json::Value = serde_json::from_str(&sent).unwrap();
        assert_eq!(
            sent,
            json!({"titles":[{"platform_ids":[{"id":"1","provider":"steam"}],"title":"A"}]})
        );
    }

    #[test]
    fn lookup_chunks_large_batches() {
        let http = FakeHttp::new(|r| {
            let body: serde_json::Value = serde_json::from_slice(r.body.as_ref().unwrap()).unwrap();
            let n = body["titles"].as_array().unwrap().len();
            Ok(HttpResponse::new(
                200,
                json!({ "results": vec![json!(null); n] }).to_string(),
            ))
        });
        let s = ProxySource::new("https://p.example", http.clone());
        let qs: Vec<_> = (0..120)
            .map(|i| LookupQuery::new(format!("g{i}")))
            .collect();
        assert_eq!(s.lookup(&qs).unwrap().len(), 120);
        assert_eq!(http.requests().len(), 3);
    }

    #[test]
    fn count_mismatch_is_an_error() {
        let http = FakeHttp::new(|_| Ok(HttpResponse::new(200, r#"{"results":[]}"#)));
        let s = ProxySource::new("https://p.example", http);
        assert!(s.lookup(&[LookupQuery::new("a")]).is_err());
    }

    #[test]
    fn art_parses_with_missing_fields() {
        let http = FakeHttp::new(|r| {
            assert!(r.url.ends_with("/v1/art/42"));
            Ok(HttpResponse::new(200, r#"{"heroes":["https://p/h"]}"#))
        });
        let art = ProxySource::new("https://p.example", http).art(42).unwrap();
        assert_eq!(art.heroes, vec!["https://p/h"]);
        assert!(art.grids.is_empty());
    }
}
