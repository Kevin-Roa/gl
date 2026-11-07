//! Update checking and staging against GitHub Releases.
//!
//! Everything here is pure or goes through the injectable [`Http`] trait, so it is tested with fixture
//! JSON and a fake transport. gl never replaces the running executable: a verified download is staged
//! in `<data>/updates` and the user is told to restart into it (extract the zip or run the installer).

use gl_core::{Error, Result};
use gl_metadata::{Http, HttpRequest, HttpResponse};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

/// Repository used when the profile has no `updates.repo` setting: `GL_UPDATE_REPO` at build time,
/// else the `repository` field of Cargo.toml. May be empty.
pub fn default_repo() -> &'static str {
    option_env!("GL_UPDATE_REPO").unwrap_or(env!("CARGO_PKG_REPOSITORY"))
}

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

// ---- semver ------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// Dot-separated pre-release identifiers; empty for a normal release.
    pub pre: Vec<String>,
}

impl Version {
    /// Accepts `1.2.3`, `v1.2.3`, `1.2`, `1.2.3-beta.1`, `1.2.3+build`.
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim().trim_start_matches(['v', 'V']);
        let s = s.split('+').next()?;
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, p.split('.').map(str::to_string).collect::<Vec<_>>()),
            None => (s, Vec::new()),
        };
        if pre.iter().any(|p| p.is_empty()) {
            return None;
        }
        let mut it = core.split('.');
        let major = it.next()?.parse().ok()?;
        let minor = it.next().map_or(Some(0), |x| x.parse().ok())?;
        let patch = it.next().map_or(Some(0), |x| x.parse().ok())?;
        if it.next().is_some() {
            return None;
        }
        Some(Version { major, minor, patch, pre })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        Ok(())
    }
}

impl Ord for Version {
    fn cmp(&self, o: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(o.major, o.minor, o.patch))
            .then_with(|| match (self.pre.is_empty(), o.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater, // a release outranks its pre-releases
                (false, true) => Ordering::Less,
                (false, false) => cmp_pre(&self.pre, &o.pre),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

fn cmp_pre(a: &[String], b: &[String]) -> Ordering {
    for (x, y) in a.iter().zip(b) {
        let o = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            (Ok(_), Err(_)) => Ordering::Less, // numeric identifiers sort below alphanumeric ones
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => x.cmp(y),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    a.len().cmp(&b.len())
}

// ---- releases ----------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    pub name: String,
    pub notes: String,
    pub html_url: String,
    pub prerelease: bool,
    pub assets: Vec<Asset>,
}

/// Parses the `GET /repos/{slug}/releases` array. Drafts and tags that are not versions are dropped.
pub fn parse_releases(body: &[u8]) -> Result<Vec<Release>> {
    let v: Value = serde_json::from_slice(body).map_err(|e| Error::Other(format!("Unreadable release list: {e}")))?;
    let arr = match &v {
        Value::Array(a) => a.as_slice(),
        Value::Object(_) => std::slice::from_ref(&v), // a single `/releases/latest` object works too
        _ => return Err(Error::Other("Unexpected release list from GitHub".into())),
    };
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let mut out = Vec::new();
    for r in arr {
        if r.get("draft").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let tag = s(r, "tag_name");
        let Some(version) = Version::parse(&tag) else { continue };
        let assets = r
            .get("assets")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| {
                        Some(Asset {
                            name: x.get("name")?.as_str()?.to_string(),
                            url: x.get("browser_download_url")?.as_str()?.to_string(),
                            size: x.get("size").and_then(Value::as_u64).unwrap_or(0),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let prerelease = r.get("prerelease").and_then(Value::as_bool) == Some(true) || version.is_prerelease();
        out.push(Release {
            name: s(r, "name"),
            notes: s(r, "body"),
            html_url: s(r, "html_url"),
            tag,
            version,
            prerelease,
            assets,
        });
    }
    Ok(out)
}

/// Highest version newer than `current` that the channel allows.
pub fn pick_release<'a>(releases: &'a [Release], current: &Version, prerelease_ok: bool) -> Option<&'a Release> {
    releases
        .iter()
        .filter(|r| prerelease_ok || !r.prerelease)
        .filter(|r| r.version > *current)
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// The installable archive for this OS/arch: prefers `.zip` (Windows) / `.tar.gz` / `.dmg` / `.AppImage`
/// whose name mentions the OS, then the architecture. Checksum files are never chosen.
pub fn select_asset<'a>(assets: &'a [Asset], os: &str, arch: &str) -> Option<&'a Asset> {
    let os_tokens: &[&str] = match os {
        "windows" => &["windows", "win64", "win"],
        "macos" => &["macos", "darwin", "osx", "mac"],
        _ => &["linux"],
    };
    let exts: &[&str] = match os {
        "windows" => &[".zip"],
        "macos" => &[".dmg", ".zip", ".tar.gz"],
        _ => &[".appimage", ".tar.gz", ".zip"],
    };
    let arch_tokens: &[&str] = match arch {
        "aarch64" => &["aarch64", "arm64"],
        _ => &["x86_64", "x64", "amd64"],
    };
    assets
        .iter()
        .filter(|a| {
            let n = a.name.to_lowercase();
            !n.ends_with(".sha256") && exts.iter().any(|e| n.ends_with(e)) && os_tokens.iter().any(|t| n.contains(t))
        })
        .max_by_key(|a| {
            let n = a.name.to_lowercase();
            (arch_tokens.iter().any(|t| n.contains(t)) as u8, std::cmp::Reverse(n.len()))
        })
}

/// The `<asset>.sha256` companion, if the release has one.
pub fn checksum_asset<'a>(assets: &'a [Asset], asset: &Asset) -> Option<&'a Asset> {
    let want = format!("{}.sha256", asset.name).to_lowercase();
    assets.iter().find(|a| a.name.to_lowercase() == want)
}

/// First 64-hex token of a `.sha256` file (`<hash>  <name>` or just `<hash>`), lowercased.
pub fn parse_sha256(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|t| t.trim_start_matches('*').to_lowercase())
        .find(|t| t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// `owner/name` from a slug or a github.com URL.
pub fn normalize_repo(s: &str) -> Option<String> {
    let s = s.trim().trim_end_matches('/').trim_end_matches(".git");
    let s = s
        .strip_prefix("https://github.com/")
        .or_else(|| s.strip_prefix("http://github.com/"))
        .or_else(|| s.strip_prefix("github.com/"))
        .unwrap_or(s);
    let mut parts = s.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let ok = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    (parts.next().is_none() && ok(owner) && ok(name)).then(|| format!("{owner}/{name}"))
}

// ---- checking ----------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: Version,
    pub tag: String,
    pub prerelease: bool,
    pub notes_url: String,
    pub notes: String,
    /// Archive for this platform, when the release has one.
    pub asset: Option<Asset>,
    pub sha256_asset: Option<Asset>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheck {
    UpToDate { current: Version },
    Available(UpdateInfo),
}

impl UpdateCheck {
    /// The sentence shown in settings.
    pub fn message(&self) -> String {
        match self {
            UpdateCheck::UpToDate { current } => format!("You're up to date (v{current})"),
            UpdateCheck::Available(u) => {
                let mut m = format!("Update available: v{}{}", u.version, if u.prerelease { " (pre-release)" } else { "" });
                if !u.notes_url.is_empty() {
                    m.push_str(&format!(". Release notes: {}", u.notes_url));
                }
                match &u.asset {
                    Some(a) => m.push_str(&format!(". Download: {}", a.url)),
                    None => m.push_str(". No download for this platform is attached to the release yet"),
                }
                m
            }
        }
    }
}

pub struct Updater {
    pub http: Arc<dyn Http>,
    pub repo: String,
    pub prerelease_ok: bool,
    pub current: Version,
    pub os: &'static str,
    pub arch: &'static str,
}

impl Updater {
    pub fn new(http: Arc<dyn Http>, repo: String, prerelease_ok: bool) -> Self {
        Self {
            http,
            repo,
            prerelease_ok,
            current: Version::parse(CURRENT_VERSION).expect("CARGO_PKG_VERSION is semver"),
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        }
    }

    fn get(&self, url: &str, what: &str) -> Result<HttpResponse> {
        self.http
            .send(&HttpRequest::get(url).header("Accept", "application/vnd.github+json").header("X-GitHub-Api-Version", "2022-11-28"))?
            .check(what)
            .map_err(|e| match e {
                Error::NotFound(_) => Error::NotFound(format!("{what} (is the repository `{}` public and does it have releases?)", self.repo)),
                other => other,
            })
    }

    pub fn check(&self) -> Result<UpdateCheck> {
        let url = format!("https://api.github.com/repos/{}/releases?per_page=30", self.repo);
        let releases = parse_releases(&self.get(&url, "Update check")?.body)?;
        Ok(match pick_release(&releases, &self.current, self.prerelease_ok) {
            None => UpdateCheck::UpToDate { current: self.current.clone() },
            Some(r) => {
                let asset = select_asset(&r.assets, self.os, self.arch).cloned();
                let sha256_asset = asset.as_ref().and_then(|a| checksum_asset(&r.assets, a)).cloned();
                UpdateCheck::Available(UpdateInfo {
                    version: r.version.clone(),
                    tag: r.tag.clone(),
                    prerelease: r.prerelease,
                    notes_url: r.html_url.clone(),
                    notes: r.notes.clone(),
                    asset,
                    sha256_asset,
                })
            }
        })
    }

    /// Downloads the platform archive into `<dir>/<version>/`, verifying its SHA-256 against the
    /// release's `.sha256` asset when there is one. A mismatch deletes the download and fails.
    pub fn stage(&self, info: &UpdateInfo, dir: &Path) -> Result<Staged> {
        let asset = info
            .asset
            .as_ref()
            .ok_or_else(|| Error::Unsupported("This release has no download for your platform".into()))?;
        let want = match &info.sha256_asset {
            Some(c) => {
                let body = self.get(&c.url, "Checksum download")?.body;
                Some(parse_sha256(&String::from_utf8_lossy(&body)).ok_or_else(|| Error::Other(format!("{} is not a SHA-256 file", c.name)))?)
            }
            None => None,
        };
        let bytes = self.get(&asset.url, "Update download")?.body;
        if bytes.is_empty() {
            return Err(Error::Io("The update download was empty".into()));
        }
        if let Some(want) = &want {
            let got = sha256_hex(&bytes);
            if &got != want {
                return Err(Error::Other(format!("Checksum mismatch for {} (expected {want}, got {got}); the download was discarded", asset.name)));
            }
        }
        // Never trust a name from the network as a path.
        let file = Path::new(&asset.name).file_name().ok_or_else(|| Error::Other("Bad asset name".into()))?;
        let folder = dir.join(info.version.to_string());
        std::fs::create_dir_all(&folder).map_err(|e| Error::Io(e.to_string()))?;
        let path = folder.join(file);
        let part = folder.join(format!("{}.part", file.to_string_lossy()));
        std::fs::write(&part, &bytes).and_then(|_| std::fs::rename(&part, &path)).map_err(|e| Error::Io(format!("Could not save the update: {e}")))?;
        Ok(Staged { version: info.version.clone(), path, verified: want.is_some() })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Staged {
    pub version: Version,
    pub path: PathBuf,
    pub verified: bool,
}

impl Staged {
    pub fn message(&self) -> String {
        format!(
            "Update v{} downloaded to {} ({}). Close gl, then extract the zip over your install or run the installer; gl does not replace itself while it is running.",
            self.version,
            self.path.display(),
            if self.verified { "SHA-256 verified" } else { "no checksum published, not verified" }
        )
    }
}

// ---- production transport ----------------------------------------------------------------------

/// Like `UreqHttp` but with a long timeout and a large body cap, for release archives.
pub struct UpdateHttp {
    agent: ureq::Agent,
}

const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;

impl UpdateHttp {
    pub fn shared() -> Arc<dyn Http> {
        Arc::new(Self {
            agent: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(8))
                .timeout(Duration::from_secs(600))
                .user_agent(concat!("gl-launcher/", env!("CARGO_PKG_VERSION")))
                .build(),
        })
    }
}

impl Http for UpdateHttp {
    fn send(&self, req: &HttpRequest) -> Result<HttpResponse> {
        let mut r = self.agent.request(req.method, &req.url);
        for (k, v) in &req.headers {
            r = r.set(k, v);
        }
        let resp = match r.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(e) => return Err(Error::Io(e.to_string())),
        };
        let status = resp.status();
        let mut body = Vec::new();
        resp.into_reader().take(MAX_DOWNLOAD).read_to_end(&mut body).map_err(|e| Error::Io(e.to_string()))?;
        Ok(HttpResponse { status, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const FIXTURE: &str = r###"[
      {"tag_name":"v0.3.0-beta.1","name":"0.3 beta","html_url":"https://github.com/o/gl/releases/tag/v0.3.0-beta.1","prerelease":true,"draft":false,"body":"beta notes",
       "assets":[{"name":"gl-v0.3.0-beta.1-windows-x86_64.zip","browser_download_url":"https://dl/beta.zip","size":10}]},
      {"tag_name":"v0.2.0","name":"0.2","html_url":"https://github.com/o/gl/releases/tag/v0.2.0","prerelease":false,"draft":false,"body":"## Notes",
       "assets":[
         {"name":"gl-v0.2.0-linux-x86_64.tar.gz","browser_download_url":"https://dl/linux.tgz","size":5},
         {"name":"gl-v0.2.0-windows-x86_64.zip","browser_download_url":"https://dl/win.zip","size":6},
         {"name":"gl-v0.2.0-windows-x86_64.zip.sha256","browser_download_url":"https://dl/win.zip.sha256","size":90},
         {"name":"gl-0.2.0-x64.msi","browser_download_url":"https://dl/gl.msi","size":7}]},
      {"tag_name":"v9.9.9","draft":true,"prerelease":false,"assets":[]},
      {"tag_name":"nightly","prerelease":true,"assets":[]},
      {"tag_name":"v0.1.0","prerelease":false,"html_url":"u","assets":[]}
    ]"###;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn semver_parse_and_order() {
        assert_eq!(v("v1.2.3"), Version { major: 1, minor: 2, patch: 3, pre: vec![] });
        assert_eq!(v("1.2").to_string(), "1.2.0");
        assert_eq!(v("1.2.3+meta").to_string(), "1.2.3");
        assert!(Version::parse("nightly").is_none() && Version::parse("1.2.3.4").is_none() && Version::parse("1.0-").is_none());
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("1.0.0-rc.1"));
        assert!(v("1.0.0-rc.1") > v("1.0.0-beta.11"));
        assert!(v("1.0.0-beta.11") > v("1.0.0-beta.2"));
        assert!(v("1.0.0-beta") > v("1.0.0-1"));
        assert!(v("1.0.0-beta.1") > v("1.0.0-beta"));
        assert_eq!(v("1.0.0+a").cmp(&v("1.0.0+b")), Ordering::Equal);
    }

    #[test]
    fn parses_releases_dropping_drafts_and_non_versions() {
        let r = parse_releases(FIXTURE.as_bytes()).unwrap();
        let tags: Vec<_> = r.iter().map(|r| r.tag.as_str()).collect();
        assert_eq!(tags, ["v0.3.0-beta.1", "v0.2.0", "v0.1.0"]);
        assert!(r[0].prerelease && !r[1].prerelease);
        assert_eq!(r[1].assets.len(), 4);
        assert!(parse_releases(b"not json").is_err());
        assert!(parse_releases(b"\"x\"").is_err());
    }

    #[test]
    fn channel_and_current_version_decide() {
        let r = parse_releases(FIXTURE.as_bytes()).unwrap();
        assert_eq!(pick_release(&r, &v("0.1.0"), false).unwrap().tag, "v0.2.0");
        assert_eq!(pick_release(&r, &v("0.1.0"), true).unwrap().tag, "v0.3.0-beta.1");
        assert!(pick_release(&r, &v("0.2.0"), false).is_none());
        assert!(pick_release(&r, &v("0.3.0"), true).is_none());
        // A pre-release of the running version is older than that version's release.
        assert!(pick_release(&r, &v("0.2.0-rc.1"), false).is_some());
    }

    #[test]
    fn asset_selection_per_platform() {
        let r = parse_releases(FIXTURE.as_bytes()).unwrap();
        let a = &r[1].assets;
        assert_eq!(select_asset(a, "windows", "x86_64").unwrap().name, "gl-v0.2.0-windows-x86_64.zip");
        assert_eq!(select_asset(a, "linux", "x86_64").unwrap().name, "gl-v0.2.0-linux-x86_64.tar.gz");
        assert!(select_asset(a, "macos", "aarch64").is_none());
        let sum = checksum_asset(a, select_asset(a, "windows", "x86_64").unwrap()).unwrap();
        assert_eq!(sum.url, "https://dl/win.zip.sha256");
        assert!(checksum_asset(a, &a[0]).is_none());
    }

    #[test]
    fn checksum_and_repo_parsing() {
        let h = sha256_hex(b"abc");
        assert_eq!(h, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(parse_sha256(&format!("{}  gl.zip\n", h.to_uppercase())).unwrap(), h);
        assert_eq!(parse_sha256(&format!("{h} *gl.zip")).unwrap(), h);
        assert!(parse_sha256("short gl.zip").is_none());
        assert_eq!(normalize_repo("https://github.com/o/gl.git").unwrap(), "o/gl");
        assert_eq!(normalize_repo(" o/gl ").unwrap(), "o/gl");
        assert!(normalize_repo("").is_none() && normalize_repo("justone").is_none() && normalize_repo("a/b/c").is_none());
        assert!(normalize_repo("o/g l").is_none());
    }

    struct Fake {
        routes: Vec<(String, u16, Vec<u8>)>,
        log: Mutex<Vec<String>>,
    }

    impl Http for Fake {
        fn send(&self, req: &HttpRequest) -> Result<HttpResponse> {
            self.log.lock().unwrap().push(req.url.clone());
            self.routes
                .iter()
                .find(|(u, ..)| req.url.starts_with(u.as_str()))
                .map(|(_, s, b)| HttpResponse::new(*s, b.clone()))
                .ok_or_else(|| Error::Io(format!("no route {}", req.url)))
        }
    }

    fn updater(zip: &[u8], sum: Option<String>, current: &str, pre: bool) -> (Updater, Arc<Fake>) {
        let mut routes = vec![
            ("https://api.github.com/repos/o/gl/releases".to_string(), 200, FIXTURE.as_bytes().to_vec()),
            ("https://dl/win.zip.sha256".to_string(), 200, sum.map(String::into_bytes).unwrap_or_default()),
            ("https://dl/win.zip".to_string(), 200, zip.to_vec()),
        ];
        if routes[1].2.is_empty() {
            routes.remove(1);
        }
        let f = Arc::new(Fake { routes, log: Mutex::default() });
        let mut u = Updater::new(f.clone(), "o/gl".into(), pre);
        u.current = v(current);
        u.os = "windows";
        u.arch = "x86_64";
        (u, f)
    }

    #[test]
    fn check_reports_notes_and_asset_urls() {
        let (u, f) = updater(b"", None, "0.1.0", false);
        let c = u.check().unwrap();
        let UpdateCheck::Available(info) = &c else { panic!("{c:?}") };
        assert_eq!(info.version, v("0.2.0"));
        assert_eq!(info.asset.as_ref().unwrap().url, "https://dl/win.zip");
        assert!(info.sha256_asset.is_some());
        let m = c.message();
        assert!(m.contains("v0.2.0") && m.contains("releases/tag/v0.2.0") && m.contains("https://dl/win.zip"), "{m}");
        assert_eq!(f.log.lock().unwrap().len(), 1);

        let (u, _) = updater(b"", None, "0.2.0", false);
        assert_eq!(u.check().unwrap().message(), "You're up to date (v0.2.0)");
    }

    #[test]
    fn http_errors_are_readable() {
        let f = Arc::new(Fake { routes: vec![("https://api.github.com".into(), 404, vec![])], log: Mutex::default() });
        let e = Updater::new(f, "o/gl".into(), false).check().unwrap_err().to_string();
        assert!(e.contains("o/gl"), "{e}");
        let f = Arc::new(Fake { routes: vec![], log: Mutex::default() });
        assert!(Updater::new(f, "o/gl".into(), false).check().is_err());
    }

    fn info(u: &Updater) -> UpdateInfo {
        match u.check().unwrap() {
            UpdateCheck::Available(i) => i,
            c => panic!("{c:?}"),
        }
    }

    #[test]
    fn stage_verifies_checksum_and_writes_file() {
        let zip = b"PK fake zip bytes";
        let dir = tempfile::tempdir().unwrap();
        let (u, _) = updater(zip, Some(format!("{}  gl-v0.2.0-windows-x86_64.zip\n", sha256_hex(zip))), "0.1.0", false);
        let s = u.stage(&info(&u), dir.path()).unwrap();
        assert!(s.verified);
        assert_eq!(std::fs::read(&s.path).unwrap(), zip);
        assert!(s.path.ends_with("0.2.0/gl-v0.2.0-windows-x86_64.zip") || s.path.ends_with(r"0.2.0\gl-v0.2.0-windows-x86_64.zip"));
        assert!(s.message().contains("SHA-256 verified") && s.message().contains("Close gl"));
    }

    #[test]
    fn stage_rejects_a_bad_checksum_and_keeps_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (u, _) = updater(b"tampered", Some(sha256_hex(b"original")), "0.1.0", false);
        let e = u.stage(&info(&u), dir.path()).unwrap_err().to_string();
        assert!(e.contains("Checksum mismatch"), "{e}");
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    #[test]
    fn stage_without_checksum_asset_is_marked_unverified() {
        let dir = tempfile::tempdir().unwrap();
        let (u, _) = updater(b"zip", None, "0.1.0", false);
        let mut i = info(&u);
        i.sha256_asset = None;
        let s = u.stage(&i, dir.path()).unwrap();
        assert!(!s.verified && s.message().contains("not verified"));
        i.asset = None;
        assert!(u.stage(&i, dir.path()).is_err());
    }
}
