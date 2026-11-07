//! Epic Games Store: local manifest scan plus ownership via the `legendary` sidecar.
//!
//! Launch choice: installed and owned games use `LaunchSpec::Provider` (external_id = AppName, launched
//! through legendary elsewhere). The launcher URI fallback is exposed as the `epic_launch_uri` xref so a
//! caller can fall back to `LaunchSpec::Uri` when legendary is unavailable.

use crate::sanitize_text;
use gl_core::{
    Capability, DiscoveredGame, Error, LaunchSpec, Provider, ProviderConfig, ProviderId, Result,
    ScanOptions,
};
use serde_json::Value;
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_OUTPUT: u64 = 64 * 1024 * 1024;
const LEGENDARY_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Default)]
pub struct RunOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Spawns the legendary process; abstracted so tests can fake it.
pub trait LegendaryRunner: Send + Sync {
    /// A missing binary must surface as `Error::Unsupported`, a timeout as `Error::Other`.
    fn run(&self, program: &Path, args: &[&str], timeout: Duration) -> Result<RunOutput>;
}

#[derive(Default)]
pub struct ProcessRunner;

impl LegendaryRunner for ProcessRunner {
    fn run(&self, program: &Path, args: &[&str], timeout: Duration) -> Result<RunOutput> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd.spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                Error::Unsupported(format!("{} not found", program.display()))
            }
            _ => Error::Io(format!("failed to start {}: {e}", program.display())),
        })?;
        fn drain<R: Read + Send + 'static>(r: Option<R>) -> std::thread::JoinHandle<Vec<u8>> {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                if let Some(r) = r {
                    let _ = r.take(MAX_OUTPUT).read_to_end(&mut buf);
                }
                buf
            })
        }
        let out_h = drain(child.stdout.take());
        let err_h = drain(child.stderr.take());
        let start = Instant::now();
        let status = loop {
            match child.try_wait()? {
                Some(s) => break s,
                None if start.elapsed() >= timeout => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Error::Other(format!("{} timed out", program.display())));
                }
                None => std::thread::sleep(Duration::from_millis(25)),
            }
        };
        let stdout = out_h.join().unwrap_or_default();
        let stderr = err_h.join().unwrap_or_default();
        Ok(RunOutput {
            success: status.success(),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }
}

pub fn epic_launch_uri(namespace: &str, catalog_item_id: &str, app_name: &str) -> String {
    format!(
        "com.epicgames.launcher://apps/{namespace}%3A{catalog_item_id}%3A{app_name}?action=launch&silent=true"
    )
}

fn valid_app_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn str_field<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn uri_part(s: &str) -> Option<&str> {
    (!s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')))
    .then_some(s)
}

fn xrefs(app: &str, ns: &str, item: &str) -> Vec<(String, String)> {
    let mut x = vec![("epic".to_string(), app.to_string())];
    if let (Some(ns), Some(item)) = (uri_part(ns), uri_part(item)) {
        x.push(("epic_namespace".into(), ns.into()));
        x.push(("epic_catalog_item".into(), item.into()));
        x.push(("epic_launch_uri".into(), epic_launch_uri(ns, item, app)));
    }
    x
}

/// Parse one `.item` manifest. Returns `None` for DLC, incomplete installs and malformed files.
pub fn parse_manifest(text: &str) -> Option<DiscoveredGame> {
    let v: Value = serde_json::from_str(text).ok()?;
    let app = str_field(&v, "AppName");
    if !valid_app_name(app) {
        return None;
    }
    let main = str_field(&v, "MainGameAppName");
    if !main.is_empty() && main != app {
        return None;
    }
    if v.get("bIsIncompleteInstall").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let title = sanitize_text(str_field(&v, "DisplayName"), 256);
    let loc = str_field(&v, "InstallLocation");
    Some(DiscoveredGame {
        external_id: app.to_string(),
        title: if title.is_empty() {
            app.to_string()
        } else {
            title
        },
        install_path: (!loc.is_empty()).then(|| PathBuf::from(loc)),
        installed: true,
        launch: LaunchSpec::Provider,
        playtime_secs: None,
        last_played: None,
        size_bytes: v.get("InstallSize").and_then(Value::as_u64),
        art_url: None,
        xrefs: xrefs(
            app,
            str_field(&v, "CatalogNamespace"),
            str_field(&v, "CatalogItemId"),
        ),
    })
}

/// Parse `legendary list --json` output. Output is untrusted: names are validated and text sanitized.
pub fn parse_legendary_list(stdout: &str) -> Result<Vec<DiscoveredGame>> {
    let t = stdout.trim();
    let json: Value = serde_json::from_str(t)
        .or_else(|first| match (t.find('['), t.rfind(']')) {
            (Some(a), Some(b)) if a < b => serde_json::from_str(&t[a..=b]),
            _ => Err(first),
        })
        .map_err(|e| Error::Other(format!("legendary: unparseable output: {e}")))?;
    let list = json
        .as_array()
        .ok_or_else(|| Error::Other("legendary: expected a JSON array".into()))?;
    let mut out = Vec::new();
    for g in list {
        let app = str_field(g, "app_name");
        if !valid_app_name(app) {
            continue;
        }
        let meta = g.get("metadata").unwrap_or(&Value::Null);
        let mut title = sanitize_text(str_field(g, "app_title"), 256);
        if title.is_empty() {
            title = sanitize_text(str_field(meta, "title"), 256);
        }
        if title.is_empty() {
            title = app.to_string();
        }
        let art = meta
            .get("keyImages")
            .and_then(Value::as_array)
            .and_then(|imgs| {
                ["DieselGameBoxTall", "DieselGameBox", "Thumbnail"]
                    .iter()
                    .find_map(|want| {
                        imgs.iter()
                            .find(|i| str_field(i, "type") == *want)
                            .map(|i| str_field(i, "url").to_string())
                    })
            })
            .filter(|u| u.starts_with("https://"));
        out.push(DiscoveredGame {
            external_id: app.to_string(),
            title,
            install_path: None,
            installed: false,
            launch: LaunchSpec::Provider,
            playtime_secs: None,
            last_played: None,
            size_bytes: None,
            art_url: art,
            xrefs: xrefs(app, str_field(meta, "namespace"), str_field(meta, "id")),
        });
    }
    Ok(out)
}

fn default_manifests_dir() -> Option<PathBuf> {
    let program_data = std::env::var_os("ProgramData").map(PathBuf::from);
    manifests_dir_for(crate::HostOs::current(), program_data.as_deref())
}

/// Epic Games Launcher manifest directory for `os`. Linux has no launcher (use legendary/Heroic).
pub(crate) fn manifests_dir_for(os: crate::HostOs, program_data: Option<&Path>) -> Option<PathBuf> {
    use crate::HostOs;
    let base = match os {
        HostOs::Windows => program_data
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData")),
        HostOs::MacOs => PathBuf::from("/Users/Shared"),
        HostOs::Linux => return None,
    };
    Some(
        base.join("Epic")
            .join("EpicGamesLauncher")
            .join("Data")
            .join("Manifests"),
    )
}

/// Places a `legendary` binary may live besides PATH: Heroic's bundled copy (native and Flatpak) and pip --user.
pub(crate) fn legendary_candidates(os: crate::HostOs, home: Option<&Path>) -> Vec<PathBuf> {
    use crate::HostOs;
    let Some(h) = home else {
        return Vec::new();
    };
    match os {
        HostOs::Windows => Vec::new(),
        HostOs::MacOs => vec![
            h.join("Library/Application Support/heroic/tools/legendary/legendary"),
            h.join(".local/bin/legendary"),
        ],
        HostOs::Linux => vec![
            h.join(".config/heroic/tools/legendary/legendary"),
            h.join(".var/app/com.heroicgameslauncher.hgl/config/heroic/tools/legendary/legendary"),
            h.join(".local/bin/legendary"),
        ],
    }
}

/// Shown when the legendary binary cannot be found.
pub const LEGENDARY_MISSING: &str = "Epic needs a small helper called Legendary, which is not installed yet. Open Settings > Stores & accounts > Epic and choose Install Legendary.";

/// Replace the runner's raw "not found" with the actionable message.
pub(crate) fn friendly_missing(e: Error) -> Error {
    match e {
        Error::Unsupported(_) => Error::Unsupported(LEGENDARY_MISSING.into()),
        other => other,
    }
}

fn find_on_path(names: &[&str]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
}

pub struct EpicProvider {
    manifests_dir: Option<PathBuf>,
    runner: Arc<dyn LegendaryRunner>,
}

impl Default for EpicProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl EpicProvider {
    pub fn new() -> Self {
        Self {
            manifests_dir: default_manifests_dir(),
            runner: Arc::new(ProcessRunner),
        }
    }

    pub fn with_manifests_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.manifests_dir = Some(dir.into());
        self
    }

    pub fn with_runner(mut self, runner: Arc<dyn LegendaryRunner>) -> Self {
        self.runner = runner;
        self
    }

    /// `options["legendary_path"]`, else the first `legendary` on PATH, else the bare name (the runner reports absence).
    fn legendary_path(cfg: &ProviderConfig) -> PathBuf {
        if let Some(p) = cfg.options.get("legendary_path").filter(|p| !p.is_empty()) {
            return PathBuf::from(p);
        }
        if let Some(p) = find_on_path(&["legendary.exe", "legendary"]) {
            return p;
        }
        let home = std::env::var_os("HOME").map(PathBuf::from);
        legendary_candidates(crate::HostOs::current(), home.as_deref())
            .into_iter()
            .find(|p| p.is_file())
            .unwrap_or_else(|| PathBuf::from("legendary"))
    }

    fn scan_manifest_dir(dir: &Path, out: &mut Vec<DiscoveredGame>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("item"))
            })
            .collect();
        files.sort();
        for f in files {
            if let Some(g) = std::fs::read_to_string(&f)
                .ok()
                .and_then(|t| parse_manifest(&t))
                && !out.iter().any(|o| o.external_id == g.external_id)
            {
                out.push(g);
            }
        }
    }
}

impl Provider for EpicProvider {
    fn id(&self) -> ProviderId {
        ProviderId::new(ProviderId::EPIC)
    }

    fn name(&self) -> &'static str {
        "Epic Games"
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![
            Capability::ScanInstalled,
            Capability::ListOwned,
            Capability::Launch,
        ]
    }

    /// `extra_dirs` are treated as additional manifest directories.
    fn scan_installed(&self, opts: &ScanOptions) -> Result<Vec<DiscoveredGame>> {
        let mut out = Vec::new();
        for dir in self.manifests_dir.iter().chain(opts.extra_dirs.iter()) {
            Self::scan_manifest_dir(dir, &mut out);
        }
        Ok(out)
    }

    fn list_owned(&self, cfg: &ProviderConfig) -> Result<Vec<DiscoveredGame>> {
        let program = Self::legendary_path(cfg);
        let out = self
            .runner
            .run(&program, &["list", "--json"], LEGENDARY_TIMEOUT)
            .map_err(friendly_missing)?;
        if !out.success {
            let err = out.stderr.to_lowercase();
            if ["not logged in", "log in", "login", "logged in", "auth"]
                .iter()
                .any(|k| err.contains(k))
            {
                return Err(Error::Auth("legendary is not logged in".into()));
            }
            return Err(Error::Other(format!(
                "legendary failed: {}",
                sanitize_text(&out.stderr, 200)
            )));
        }
        if out.stdout.trim().is_empty() {
            return Err(Error::Auth(
                "legendary returned no data; log in first".into(),
            ));
        }
        let mut owned = parse_legendary_list(&out.stdout)?;
        for g in &mut owned {
            let mut local = Vec::new();
            if let Some(d) = &self.manifests_dir {
                Self::scan_manifest_dir(d, &mut local);
            }
            if let Some(i) = local.iter().find(|i| i.external_id == g.external_id) {
                g.installed = true;
                g.install_path = i.install_path.clone();
                g.size_bytes = i.size_bytes;
            }
        }
        Ok(owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_dirs_per_os() {
        use crate::HostOs;
        let m = manifests_dir_for(HostOs::Windows, Some(Path::new(r"D:\PD"))).unwrap();
        assert!(m.starts_with(r"D:\PD") && m.ends_with("Manifests"));
        assert!(manifests_dir_for(HostOs::Windows, None).is_some());
        assert!(manifests_dir_for(HostOs::Linux, Some(Path::new("/x"))).is_none());
        assert!(
            manifests_dir_for(HostOs::MacOs, None)
                .unwrap()
                .starts_with("/Users/Shared")
        );
        let home = Path::new("/home/u");
        let l = legendary_candidates(HostOs::Linux, Some(home));
        assert!(l.contains(&home.join(".config/heroic/tools/legendary/legendary")));
        assert!(legendary_candidates(HostOs::Linux, None).is_empty());
    }
    use std::sync::Mutex;

    struct Fake {
        result: Mutex<Option<Result<RunOutput>>>,
        seen: Mutex<Vec<(PathBuf, Vec<String>)>>,
    }

    impl Fake {
        fn new(r: Result<RunOutput>) -> Arc<Self> {
            Arc::new(Self {
                result: Mutex::new(Some(r)),
                seen: Mutex::new(vec![]),
            })
        }
    }

    impl LegendaryRunner for Fake {
        fn run(&self, program: &Path, args: &[&str], _t: Duration) -> Result<RunOutput> {
            self.seen.lock().unwrap().push((
                program.to_path_buf(),
                args.iter().map(|s| s.to_string()).collect(),
            ));
            self.result.lock().unwrap().take().unwrap()
        }
    }

    const ITEM: &str = r#"{"FormatVersion":0,"bIsIncompleteInstall":false,"DisplayName":"Fortnite","InstallLocation":"C:\\Games\\Fortnite",
        "LaunchExecutable":"FortniteGame\\Binaries\\Win64\\FortniteClient-Win64-Shipping.exe","AppName":"Fortnite",
        "CatalogNamespace":"fn","CatalogItemId":"4fe75bbc5a674f4f9b356b5c90567da5","InstallSize":123456789,"MainGameAppName":"Fortnite"}"#;

    #[test]
    fn manifest_parses() {
        let g = parse_manifest(ITEM).unwrap();
        assert_eq!(g.title, "Fortnite");
        assert_eq!(g.launch, LaunchSpec::Provider);
        assert_eq!(g.size_bytes, Some(123_456_789));
        assert_eq!(g.install_path, Some(PathBuf::from(r"C:\Games\Fortnite")));
        assert!(g.xrefs.contains(&(
            "epic_launch_uri".into(),
            "com.epicgames.launcher://apps/fn%3A4fe75bbc5a674f4f9b356b5c90567da5%3AFortnite?action=launch&silent=true".into()
        )));
    }

    #[test]
    fn manifest_rejects_dlc_incomplete_and_bad_names() {
        assert!(
            parse_manifest(&ITEM.replace(
                r#""MainGameAppName":"Fortnite""#,
                r#""MainGameAppName":"Other""#
            ))
            .is_none()
        );
        assert!(
            parse_manifest(&ITEM.replace(
                "\"bIsIncompleteInstall\":false",
                "\"bIsIncompleteInstall\":true"
            ))
            .is_none()
        );
        assert!(
            parse_manifest(&ITEM.replace("\"AppName\":\"Fortnite\"", "\"AppName\":\"a b/../c\""))
                .is_none()
        );
        assert!(parse_manifest("{nope").is_none());
    }

    #[test]
    fn scans_item_files() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("A.item"), ITEM).unwrap();
        std::fs::write(tmp.path().join("junk.txt"), "x").unwrap();
        std::fs::write(tmp.path().join("bad.item"), "{").unwrap();
        let p = EpicProvider::new().with_manifests_dir(tmp.path());
        let g = p.scan_installed(&ScanOptions::default()).unwrap();
        assert_eq!(g.len(), 1);
        assert!(g[0].installed);
        let missing = EpicProvider::new().with_manifests_dir(tmp.path().join("none"));
        assert!(
            missing
                .scan_installed(&ScanOptions::default())
                .unwrap()
                .is_empty()
        );
    }

    const LIST: &str = r#"Some log line
    [{"app_name":"Fortnite","app_title":"Fortnite\u0007","metadata":{"id":"cid","namespace":"fn","keyImages":[{"type":"DieselGameBoxTall","url":"https://img/x.jpg"}]}},
     {"app_name":"bad name!","app_title":"Evil"},
     {"app_name":"Sugar","metadata":{"title":"Sugar Game"}}]"#;

    #[test]
    fn legendary_list_parses_untrusted_output() {
        let g = parse_legendary_list(LIST).unwrap();
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].title, "Fortnite");
        assert_eq!(g[0].art_url.as_deref(), Some("https://img/x.jpg"));
        assert_eq!(g[1].title, "Sugar Game");
        assert!(!g[1].installed);
        assert!(parse_legendary_list("{}").is_err());
        assert!(parse_legendary_list("garbage").is_err());
    }

    #[test]
    fn list_owned_runs_legendary_and_marks_installed() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("A.item"), ITEM).unwrap();
        let fake = Fake::new(Ok(RunOutput {
            success: true,
            stdout: LIST.into(),
            stderr: String::new(),
        }));
        let p = EpicProvider::new()
            .with_manifests_dir(tmp.path())
            .with_runner(fake.clone());
        let mut cfg = ProviderConfig::default();
        cfg.options
            .insert("legendary_path".into(), "/opt/legendary".into());
        let g = p.list_owned(&cfg).unwrap();
        assert!(g[0].installed && g[0].size_bytes == Some(123_456_789));
        assert!(!g[1].installed);
        let seen = fake.seen.lock().unwrap();
        assert_eq!(seen[0].0, PathBuf::from("/opt/legendary"));
        assert_eq!(seen[0].1, ["list", "--json"]);
    }

    #[test]
    fn not_logged_in_is_auth() {
        let fake = Fake::new(Ok(RunOutput {
            success: false,
            stdout: String::new(),
            stderr: "[cli] ERROR: Not logged in".into(),
        }));
        let p = EpicProvider::new().with_runner(fake);
        assert!(matches!(
            p.list_owned(&ProviderConfig::default()),
            Err(Error::Auth(_))
        ));
    }

    #[test]
    fn missing_binary_is_unsupported() {
        let p = EpicProvider::new().with_runner(Fake::new(Err(Error::Unsupported("x".into()))));
        assert!(matches!(
            p.list_owned(&ProviderConfig::default()),
            Err(Error::Unsupported(_))
        ));
        let mut cfg = ProviderConfig::default();
        cfg.options.insert(
            "legendary_path".into(),
            "/definitely/not/here/legendary".into(),
        );
        assert!(matches!(
            EpicProvider::new().list_owned(&cfg),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn other_failure_is_other() {
        let fake = Fake::new(Ok(RunOutput {
            success: false,
            stdout: String::new(),
            stderr: "boom".into(),
        }));
        assert!(matches!(
            EpicProvider::new()
                .with_runner(fake)
                .list_owned(&ProviderConfig::default()),
            Err(Error::Other(_))
        ));
    }
}
