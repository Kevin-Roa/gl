use gl_core::{Error, Result};
use serde_json::Value;
use std::{io::Read, sync::Arc, time::Duration};

#[derive(Clone, Debug)]
pub struct HttpRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: "GET",
            url: url.into(),
            headers: vec![],
            body: None,
        }
    }
    pub fn post(url: impl Into<String>, body: impl Into<Vec<u8>>) -> Self {
        Self {
            method: "POST",
            url: url.into(),
            headers: vec![],
            body: Some(body.into()),
        }
    }
    pub fn header(mut self, k: &str, v: impl Into<String>) -> Self {
        self.headers.push((k.to_string(), v.into()));
        self
    }
}

#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            body: body.into(),
        }
    }

    /// Map status to the shared error type. Server-side and rate-limit failures are `Io` so callers back off.
    pub fn check(self, what: &str) -> Result<Self> {
        match self.status {
            200..=299 => Ok(self),
            401 | 403 => Err(Error::Auth(format!("{what}: HTTP {}", self.status))),
            404 => Err(Error::NotFound(what.to_string())),
            s => Err(Error::Io(format!("{what}: HTTP {s}"))),
        }
    }

    pub fn json(&self) -> Result<Value> {
        serde_json::from_slice(&self.body).map_err(|e| Error::Other(format!("bad json: {e}")))
    }
}

/// Transport abstraction. Network failures must be reported as `Error::Io`.
pub trait Http: Send + Sync {
    fn send(&self, req: &HttpRequest) -> Result<HttpResponse>;
}

const MAX_BODY: u64 = 32 * 1024 * 1024;

pub struct UreqHttp {
    agent: ureq::Agent,
}

impl UreqHttp {
    pub fn shared() -> Arc<dyn Http> {
        Arc::new(Self::new())
    }

    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(5))
            .timeout(Duration::from_secs(20))
            .user_agent("gl-launcher")
            .build();
        Self { agent }
    }
}

impl Default for UreqHttp {
    fn default() -> Self {
        Self::new()
    }
}

impl Http for UreqHttp {
    fn send(&self, req: &HttpRequest) -> Result<HttpResponse> {
        let t0 = std::time::Instant::now();
        let out = self.send_inner(req);
        // Only scheme, host and path are logged: query strings and headers can hold secrets.
        let shown = req.url.split(['?', '#']).next().unwrap_or("");
        let ms = t0.elapsed().as_millis() as u64;
        match &out {
            Ok(r) => tracing::debug!(
                method = req.method,
                url = shown,
                status = r.status,
                bytes = r.body.len(),
                elapsed_ms = ms,
                "http request"
            ),
            Err(e) => {
                tracing::warn!(method = req.method, url = shown, error = %e, elapsed_ms = ms, "http request failed")
            }
        }
        out
    }
}

impl UreqHttp {
    fn send_inner(&self, req: &HttpRequest) -> Result<HttpResponse> {
        let mut r = self.agent.request(req.method, &req.url);
        for (k, v) in &req.headers {
            r = r.set(k, v);
        }
        let res = match &req.body {
            Some(b) => r.send_bytes(b),
            None => r.call(),
        };
        let resp = match res {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(e) => return Err(Error::Io(e.to_string())),
        };
        let status = resp.status();
        let mut body = Vec::new();
        resp.into_reader()
            .take(MAX_BODY)
            .read_to_end(&mut body)
            .map_err(|e| Error::Io(e.to_string()))?;
        Ok(HttpResponse { status, body })
    }
}

pub(crate) fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::Mutex;

    type Handler = Box<dyn Fn(&HttpRequest) -> Result<HttpResponse> + Send + Sync>;

    pub struct FakeHttp {
        handler: Handler,
        log: Mutex<Vec<HttpRequest>>,
    }

    impl FakeHttp {
        pub fn new(
            f: impl Fn(&HttpRequest) -> Result<HttpResponse> + Send + Sync + 'static,
        ) -> Arc<Self> {
            Arc::new(Self {
                handler: Box::new(f),
                log: Mutex::new(vec![]),
            })
        }
        pub fn requests(&self) -> Vec<HttpRequest> {
            self.log.lock().unwrap().clone()
        }
    }

    impl Http for FakeHttp {
        fn send(&self, req: &HttpRequest) -> Result<HttpResponse> {
            self.log.lock().unwrap().push(req.clone());
            (self.handler)(req)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encodes() {
        assert_eq!(encode("a b&c/é"), "a%20b%26c%2F%C3%A9");
    }

    #[test]
    fn status_mapping() {
        assert!(matches!(
            HttpResponse::new(401, "").check("x"),
            Err(Error::Auth(_))
        ));
        assert!(matches!(
            HttpResponse::new(404, "").check("x"),
            Err(Error::NotFound(_))
        ));
        assert!(matches!(
            HttpResponse::new(429, "").check("x"),
            Err(Error::Io(_))
        ));
        assert!(HttpResponse::new(200, "{}").check("x").is_ok());
    }
}
