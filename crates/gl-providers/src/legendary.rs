//! Managed install of the `legendary` Epic sidecar.
//!
//! The app downloads the release binary from the maintained fork (`legendary-gl/legendary`) into
//! `<data>/tools/legendary/`, verifies it against the SHA-256 digest GitHub publishes for the asset
//! and records the version and digest in `legendary.json` next to it. Network access goes through
//! [`Downloader`] so the flow is testable without a network.

use gl_core::{Error, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

pub const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/legendary-gl/legendary/releases/latest";
const MAX_BINARY: u64 = 200 * 1024 * 1024;

/// Fetches bytes from a URL, reporting `(received, total)` as it goes.
pub trait Downloader: Send + Sync {
    fn fetch(&self, url: &str, progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<Vec<u8>>;
}

pub struct UreqDownloader;

impl Downloader for UreqDownloader {
    fn fetch(&self, url: &str, progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<Vec<u8>> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(300)))
            .build()
            .into();
        let mut resp = agent
            .get(url)
            .header("User-Agent", "gl-launcher")
            .header(
                "Accept",
                "application/vnd.github+json, application/octet-stream",
            )
            .call()
            .map_err(|e| match e {
                ureq::Error::StatusCode(403 | 429) => Error::Other(
                    "GitHub is rate limiting requests; try again in a few minutes".into(),
                ),
                ureq::Error::StatusCode(c) => Error::Other(format!("download failed (status {c})")),
                _ => Error::Io("could not reach GitHub; check your connection".into()),
            })?;
        let total = resp.body().content_length();
        let mut reader = resp.body_mut().with_config().limit(MAX_BINARY).reader();
        let mut out = Vec::with_capacity(total.unwrap_or(0).min(MAX_BINARY) as usize);
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|_| Error::Io("the download was interrupted".into()))?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
            progress(out.len() as u64, total);
        }
        Ok(out)
    }
}

/// Release asset name for a platform, e.g. `legendary_windows_x64.exe`.
pub fn asset_name(os: &str, arch: &str) -> Option<String> {
    let os_part = match os {
        "windows" => "windows",
        "macos" => "macOS",
        "linux" => "linux",
        _ => return None,
    };
    let arch_part = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    let ext = if os == "windows" { ".exe" } else { "" };
    Some(format!("legendary_{os_part}_{arch_part}{ext}"))
}

pub fn binary_name() -> &'static str {
    if cfg!(windows) {
        "legendary.exe"
    } else {
        "legendary"
    }
}

/// A release asset chosen for download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub version: String,
    pub name: String,
    pub url: String,
    /// Lower-case hex SHA-256 published by GitHub, when present.
    pub sha256: Option<String>,
}

/// Pick the asset for `asset` from a GitHub "latest release" JSON body.
pub fn parse_release(body: &str, asset: &str) -> Result<ReleaseAsset> {
    let v: Value = serde_json::from_str(body).map_err(|_| {
        Error::Other("GitHub returned an unexpected reply for the Legendary release".into())
    })?;
    let version = v
        .get("tag_name")
        .and_then(Value::as_str)
        .map(|s| s.trim_start_matches('v').to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::Other("the Legendary release has no version".into()))?;
    let a = v
        .get("assets")
        .and_then(Value::as_array)
        .and_then(|a| a.iter().find(|a| a.get("name").and_then(Value::as_str) == Some(asset)))
        .ok_or_else(|| {
            Error::Unsupported(format!(
                "Legendary {version} has no download for this system ({asset}). Install it yourself and set its path in Stores settings."
            ))
        })?;
    let url = a
        .get("browser_download_url")
        .and_then(Value::as_str)
        .filter(|u| u.starts_with("https://github.com/"))
        .ok_or_else(|| Error::Other("the Legendary release has no download link".into()))?;
    let sha256 = a
        .get("digest")
        .and_then(Value::as_str)
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(str::to_ascii_lowercase)
        .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()));
    Ok(ReleaseAsset {
        version,
        name: asset.into(),
        url: url.into(),
        sha256,
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// What is installed in the managed directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub path: PathBuf,
    pub version: Option<String>,
}

pub struct LegendaryInstaller {
    dir: PathBuf,
    asset: Option<String>,
}

impl LegendaryInstaller {
    /// `data_dir` is the app data directory; the binary lives in `<data_dir>/tools/legendary/`.
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join("tools").join("legendary"),
            asset: asset_name(std::env::consts::OS, std::env::consts::ARCH),
        }
    }

    #[cfg(test)]
    fn with_asset(mut self, a: &str) -> Self {
        self.asset = Some(a.into());
        self
    }

    pub fn binary_path(&self) -> PathBuf {
        self.dir.join(binary_name())
    }

    fn meta_path(&self) -> PathBuf {
        self.dir.join("legendary.json")
    }

    /// The managed binary, if present and matching its recorded checksum.
    pub fn installed(&self) -> Option<Installed> {
        let path = self.binary_path();
        let data = fs::read(&path).ok()?;
        let meta: Value = fs::read_to_string(self.meta_path())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        if let Some(want) = meta.get("sha256").and_then(Value::as_str)
            && want != sha256_hex(&data)
        {
            tracing::warn!("managed legendary does not match its recorded checksum; ignoring it");
            return None;
        }
        Some(Installed {
            path,
            version: meta
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }

    /// Download and install the latest release. `progress` receives `(received, total)` bytes.
    /// Reinstalling the version already present is a no-op unless the files are damaged.
    pub fn install(
        &self,
        dl: &dyn Downloader,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<Installed> {
        let asset = self.asset.clone().ok_or_else(|| {
            Error::Unsupported(
                "Legendary has no download for this system. Install it yourself (pip install legendary-gl) and set its path in Stores settings.".into(),
            )
        })?;
        let release = dl.fetch(LATEST_RELEASE_URL, &mut |_, _| {})?;
        let rel = parse_release(&String::from_utf8_lossy(&release), &asset)?;
        if let Some(cur) = self.installed()
            && cur.version.as_deref() == Some(rel.version.as_str())
        {
            tracing::info!("legendary {} already installed", rel.version);
            return Ok(cur);
        }
        tracing::info!("downloading legendary {} ({})", rel.version, rel.name);
        let data = dl.fetch(&rel.url, progress)?;
        if data.len() < 1024 {
            return Err(Error::Other(
                "the downloaded Legendary file is too small to be valid".into(),
            ));
        }
        let sum = sha256_hex(&data);
        if let Some(want) = &rel.sha256
            && *want != sum
        {
            return Err(Error::Other(
                "the downloaded Legendary file failed its checksum and was discarded; try again"
                    .into(),
            ));
        }
        fs::create_dir_all(&self.dir)
            .map_err(|e| Error::Io(format!("cannot create {}: {e}", self.dir.display())))?;
        let path = self.binary_path();
        let tmp = self.dir.join(format!("{}.part", binary_name()));
        fs::write(&tmp, &data).map_err(|e| Error::Io(format!("cannot write Legendary: {e}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755));
        }
        // Replace atomically-ish; on Windows the old file must go first.
        let _ = fs::remove_file(&path);
        fs::rename(&tmp, &path).map_err(|e| Error::Io(format!("cannot install Legendary: {e}")))?;
        let meta = serde_json::json!({"version": rel.version, "sha256": sum, "asset": rel.name, "verified": rel.sha256.is_some()});
        fs::write(self.meta_path(), meta.to_string())
            .map_err(|e| Error::Io(format!("cannot record Legendary version: {e}")))?;
        Ok(Installed {
            path,
            version: Some(rel.version),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn release(sha: &str) -> String {
        format!(
            r#"{{"tag_name":"0.21.1","assets":[
              {{"name":"legendary_linux_x64","browser_download_url":"https://github.com/legendary-gl/legendary/releases/download/0.21.1/legendary_linux_x64","digest":"sha256:{sha}"}},
              {{"name":"legendary_windows_x64.exe","browser_download_url":"https://github.com/legendary-gl/legendary/releases/download/0.21.1/legendary_windows_x64.exe"}}]}}"#
        )
    }

    struct Fake {
        release: String,
        binary: Vec<u8>,
        calls: Mutex<Vec<String>>,
    }
    impl Downloader for Fake {
        fn fetch(&self, url: &str, progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<Vec<u8>> {
            self.calls.lock().unwrap().push(url.into());
            if url == LATEST_RELEASE_URL {
                return Ok(self.release.clone().into_bytes());
            }
            progress(10, Some(20));
            progress(self.binary.len() as u64, Some(self.binary.len() as u64));
            Ok(self.binary.clone())
        }
    }

    #[test]
    fn asset_names() {
        assert_eq!(
            asset_name("windows", "x86_64").as_deref(),
            Some("legendary_windows_x64.exe")
        );
        assert_eq!(
            asset_name("macos", "aarch64").as_deref(),
            Some("legendary_macOS_arm64")
        );
        assert_eq!(
            asset_name("linux", "x86_64").as_deref(),
            Some("legendary_linux_x64")
        );
        assert_eq!(asset_name("freebsd", "x86_64"), None);
        assert_eq!(asset_name("linux", "riscv64"), None);
    }

    #[test]
    fn release_parsing() {
        let r = parse_release(&release(&"ab".repeat(32)), "legendary_linux_x64").unwrap();
        assert_eq!(r.version, "0.21.1");
        assert_eq!(r.sha256.as_deref(), Some("ab".repeat(32).as_str()));
        let r = parse_release(&release(""), "legendary_windows_x64.exe").unwrap();
        assert!(r.sha256.is_none());
        assert!(matches!(
            parse_release(&release(""), "nope"),
            Err(Error::Unsupported(_))
        ));
        assert!(parse_release("<html>", "x").is_err());
    }

    #[test]
    fn installs_verifies_and_skips_current_version() {
        let dir = tempfile::tempdir().unwrap();
        let binary = vec![7u8; 4096];
        let fake = Fake {
            release: release(&sha256_hex(&binary)),
            binary,
            calls: Mutex::new(vec![]),
        };
        let inst = LegendaryInstaller::new(dir.path()).with_asset("legendary_linux_x64");
        assert!(inst.installed().is_none());
        let mut last = (0, None);
        let got = inst.install(&fake, &mut |a, b| last = (a, b)).unwrap();
        assert_eq!(last, (4096, Some(4096)));
        assert_eq!(got.version.as_deref(), Some("0.21.1"));
        assert_eq!(inst.installed().unwrap().path, inst.binary_path());
        // Second install does not download the binary again.
        let n = fake.calls.lock().unwrap().len();
        inst.install(&fake, &mut |_, _| {}).unwrap();
        assert_eq!(fake.calls.lock().unwrap().len(), n + 1);
        // Tampering is detected.
        fs::write(inst.binary_path(), b"tampered").unwrap();
        assert!(inst.installed().is_none());
    }

    #[test]
    fn bad_checksum_is_rejected_and_nothing_installed() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake {
            release: release(&"0".repeat(64)),
            binary: vec![1u8; 4096],
            calls: Mutex::new(vec![]),
        };
        let inst = LegendaryInstaller::new(dir.path()).with_asset("legendary_linux_x64");
        let e = inst.install(&fake, &mut |_, _| {}).unwrap_err();
        assert!(e.to_string().contains("checksum"), "{e}");
        assert!(inst.installed().is_none());
    }

    #[test]
    fn unsupported_platform_and_download_errors() {
        let dir = tempfile::tempdir().unwrap();
        let mut inst = LegendaryInstaller::new(dir.path());
        inst.asset = None;
        let fake = Fake {
            release: String::new(),
            binary: vec![],
            calls: Mutex::new(vec![]),
        };
        assert!(matches!(
            inst.install(&fake, &mut |_, _| {}),
            Err(Error::Unsupported(_))
        ));
        let inst = LegendaryInstaller::new(dir.path()).with_asset("legendary_linux_x64");
        let tiny = Fake {
            release: release(""),
            binary: vec![1; 10],
            calls: Mutex::new(vec![]),
        };
        assert!(inst.install(&tiny, &mut |_, _| {}).is_err());
    }
}
