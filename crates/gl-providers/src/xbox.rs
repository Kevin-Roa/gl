//! Xbox / Microsoft Store: installed Game Pass games found in `XboxGames` folders, matched against the
//! registered package list (best effort, via PowerShell) to get the package family name for launching.
//! Windows only; other platforms scan nothing.

use crate::{epic::LegendaryRunner, sanitize_text};
use gl_core::{
    Capability, DiscoveredGame, Error, LaunchSpec, Provider, ProviderId, Result, ScanOptions,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

pub const XBOX_ID: &str = "xbox";
const LIST_TIMEOUT: Duration = Duration::from_secs(25);

/// An installed package as reported by `Get-AppxPackage`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Package {
    /// Identity name, e.g. `Microsoft.254428597CFE2`.
    pub name: String,
    pub family_name: String,
    pub install_location: String,
}

pub trait PackageLister: Send + Sync {
    /// Best effort: failures should be returned as errors, the scan carries on without family names.
    fn packages(&self) -> Result<Vec<Package>>;
}

/// Shells out to `powershell Get-AppxPackage` with a timeout.
pub struct PowerShellLister {
    runner: Arc<dyn LegendaryRunner>,
}

impl Default for PowerShellLister {
    fn default() -> Self {
        Self {
            runner: Arc::new(crate::epic::ProcessRunner),
        }
    }
}

impl PowerShellLister {
    pub fn with_runner(runner: Arc<dyn LegendaryRunner>) -> Self {
        Self { runner }
    }
}

impl PackageLister for PowerShellLister {
    fn packages(&self) -> Result<Vec<Package>> {
        if !cfg!(windows) {
            return Err(Error::Unsupported("Get-AppxPackage is Windows-only".into()));
        }
        let script = "Get-AppxPackage | Where-Object { -not $_.IsFramework } | \
                      Select-Object Name,PackageFamilyName,InstallLocation | ConvertTo-Json -Compress";
        let out = self.runner.run(
            Path::new("powershell.exe"),
            &["-NoProfile", "-NonInteractive", "-Command", script],
            LIST_TIMEOUT,
        )?;
        if !out.success {
            return Err(Error::Other(format!(
                "Get-AppxPackage failed: {}",
                sanitize_text(&out.stderr, 200)
            )));
        }
        parse_packages(&out.stdout)
    }
}

/// Parse `ConvertTo-Json` output: an array, or a bare object when there is a single package.
pub fn parse_packages(text: &str) -> Result<Vec<Package>> {
    let t = text.trim().trim_start_matches('\u{feff}');
    if t.is_empty() {
        return Ok(Vec::new());
    }
    let v: Value = serde_json::from_str(t)
        .map_err(|e| Error::Other(format!("package list: bad json: {e}")))?;
    let items = match v {
        Value::Array(a) => a,
        o @ Value::Object(_) => vec![o],
        _ => return Err(Error::Other("package list: unexpected json".into())),
    };
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    Ok(items
        .iter()
        .map(|p| Package {
            name: s(p, "Name"),
            family_name: s(p, "PackageFamilyName"),
            install_location: s(p, "InstallLocation"),
        })
        .filter(|p| !p.name.is_empty())
        .collect())
}

/// What we need from `appxmanifest.xml` / `MicrosoftGame.config`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Manifest {
    pub identity_name: String,
    pub display_name: Option<String>,
    pub app_id: Option<String>,
    pub executable: Option<String>,
}

fn real_name(s: &str) -> Option<String> {
    let s = sanitize_text(s, 256);
    (!s.is_empty() && !s.starts_with("ms-resource:")).then_some(s)
}

/// Parse `appxmanifest.xml` (the `Application Id` and `Executable`).
pub fn parse_appx_manifest(xml: &str) -> Option<Manifest> {
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            ..Default::default()
        },
    )
    .ok()?;
    let local = |n: &roxmltree::Node, name: &str| n.is_element() && n.tag_name().name() == name;
    let identity = doc.descendants().find(|n| local(n, "Identity"))?;
    let app = doc.descendants().find(|n| local(n, "Application"));
    let display = doc
        .descendants()
        .find(|n| local(n, "Properties"))
        .and_then(|p| p.children().find(|c| local(c, "DisplayName")))
        .and_then(|d| d.text())
        .and_then(real_name)
        .or_else(|| {
            doc.descendants()
                .find(|n| local(n, "VisualElements"))
                .and_then(|v| v.attribute("DisplayName"))
                .and_then(real_name)
        });
    Some(Manifest {
        identity_name: identity.attribute("Name")?.to_string(),
        display_name: display,
        app_id: app.and_then(|a| a.attribute("Id")).map(str::to_string),
        executable: app
            .and_then(|a| a.attribute("Executable"))
            .map(str::to_string),
    })
}

/// Parse `MicrosoftGame.config`: identity, display name and first executable.
pub fn parse_game_config(xml: &str) -> Option<Manifest> {
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            ..Default::default()
        },
    )
    .ok()?;
    let find = |name: &str| {
        doc.descendants()
            .find(|n| n.is_element() && n.tag_name().name() == name)
    };
    let identity = find("Identity")?;
    Some(Manifest {
        identity_name: identity.attribute("Name")?.to_string(),
        display_name: find("ShellVisuals")
            .and_then(|s| s.attribute("DefaultDisplayName"))
            .and_then(real_name),
        app_id: doc
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "Executable")
            .and_then(|e| e.attribute("Id"))
            .map(str::to_string),
        executable: doc
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "Executable")
            .and_then(|e| e.attribute("Name"))
            .map(str::to_string),
    })
}

fn valid_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// `shell:AppsFolder\<PackageFamilyName>!<AppId>`
pub fn apps_folder_target(family: &str, app_id: &str) -> Option<String> {
    (valid_token(family) && valid_token(app_id))
        .then(|| format!(r"shell:AppsFolder\{family}!{app_id}"))
}

fn explorer_launch(target: String) -> LaunchSpec {
    LaunchSpec::Exe {
        path: PathBuf::from("explorer.exe"),
        args: vec![target],
        cwd: None,
        env: BTreeMap::new(),
    }
}

/// Build a game from one `XboxGames\<Title>` folder.
pub fn game_from_folder(folder: &Path, packages: &[Package]) -> Option<DiscoveredGame> {
    let content = folder.join("Content");
    let read = |p: PathBuf| std::fs::read_to_string(p).ok();
    let appx = read(content.join("appxmanifest.xml"))
        .or_else(|| read(content.join("AppxManifest.xml")))
        .and_then(|x| parse_appx_manifest(&x));
    let cfg = read(content.join("MicrosoftGame.config")).and_then(|x| parse_game_config(&x));
    let identity = appx
        .as_ref()
        .map(|m| m.identity_name.clone())
        .or_else(|| cfg.as_ref().map(|m| m.identity_name.clone()))?;
    let folder_name = folder.file_name()?.to_string_lossy().into_owned();
    let title = cfg
        .as_ref()
        .and_then(|m| m.display_name.clone())
        .or_else(|| appx.as_ref().and_then(|m| m.display_name.clone()))
        .unwrap_or_else(|| sanitize_text(&folder_name, 256));
    let app_id = appx
        .as_ref()
        .and_then(|m| m.app_id.clone())
        .or_else(|| cfg.as_ref().and_then(|m| m.app_id.clone()))
        .unwrap_or_else(|| "Game".into());
    let exe_rel = appx
        .as_ref()
        .and_then(|m| m.executable.clone())
        .or_else(|| cfg.as_ref().and_then(|m| m.executable.clone()))
        .filter(|e| !e.contains("..") && !e.starts_with(['/', '\\']) && !e.contains(':'));
    let pkg = packages.iter().find(|p| p.name == identity);
    let launch = pkg
        .and_then(|p| apps_folder_target(&p.family_name, &app_id))
        .map(explorer_launch)
        .or_else(|| {
            exe_rel.map(|e| {
                let exe = content.join(e.replace('\\', "/"));
                LaunchSpec::Exe {
                    cwd: exe.parent().map(Path::to_path_buf),
                    path: exe,
                    args: Vec::new(),
                    env: BTreeMap::new(),
                }
            })
        })?;
    let mut xrefs = vec![(XBOX_ID.to_string(), identity.clone())];
    if let Some(p) = pkg
        && valid_token(&p.family_name)
    {
        xrefs.push(("xbox_family".into(), p.family_name.clone()));
    }
    Some(DiscoveredGame {
        external_id: identity,
        title,
        install_path: Some(folder.to_path_buf()),
        installed: true,
        launch,
        playtime_secs: None,
        last_played: None,
        size_bytes: None,
        art_url: None,
        xrefs,
    })
}

pub struct XboxProvider {
    roots: Vec<PathBuf>,
    lister: Box<dyn PackageLister>,
    enabled: bool,
}

impl Default for XboxProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl XboxProvider {
    pub fn new() -> Self {
        let roots = if cfg!(windows) {
            ('C'..='Z')
                .map(|d| PathBuf::from(format!(r"{d}:\XboxGames")))
                .filter(|p| p.is_dir())
                .collect()
        } else {
            Vec::new()
        };
        Self {
            roots,
            lister: Box::new(PowerShellLister::default()),
            enabled: cfg!(windows),
        }
    }

    /// Replace the default `XboxGames` roots (also enables scanning on any OS, for tests).
    pub fn with_roots(mut self, roots: Vec<PathBuf>) -> Self {
        self.roots = roots;
        self.enabled = true;
        self
    }

    pub fn with_lister(mut self, l: Box<dyn PackageLister>) -> Self {
        self.lister = l;
        self
    }
}

impl Provider for XboxProvider {
    fn id(&self) -> ProviderId {
        ProviderId::new(XBOX_ID)
    }

    fn name(&self) -> &'static str {
        "Xbox"
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![Capability::ScanInstalled, Capability::Launch]
    }

    fn scan_installed(&self, opts: &ScanOptions) -> Result<Vec<DiscoveredGame>> {
        if !self.enabled {
            return Ok(Vec::new());
        }
        let mut roots = self.roots.clone();
        for d in &opts.extra_dirs {
            if !roots.contains(d) {
                roots.push(d.clone());
            }
        }
        let mut folders: Vec<PathBuf> = Vec::new();
        for r in &roots {
            if let Ok(rd) = std::fs::read_dir(r) {
                folders.extend(
                    rd.flatten()
                        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                        .map(|e| e.path()),
                );
            }
        }
        if folders.is_empty() {
            return Ok(Vec::new());
        }
        folders.sort();
        // Family names are optional; without them we fall back to the game's own executable.
        let packages = self.lister.packages().unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        Ok(folders
            .iter()
            .filter_map(|f| game_from_folder(f, &packages))
            .filter(|g| seen.insert(g.external_id.clone()))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epic::RunOutput;
    use std::fs;

    const APPX: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10">
  <Identity Name="Microsoft.254428597CFE2" Publisher="CN=Microsoft" Version="1.0.0.0"/>
  <Properties><DisplayName>ms-resource:IDS_NAME</DisplayName></Properties>
  <Applications><Application Id="Game" Executable="Gears5.exe" EntryPoint="Windows.FullTrustApplication">
    <uap:VisualElements xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10" DisplayName="Gears 5"/>
  </Application></Applications>
</Package>"#;

    const CONFIG: &str = r#"<Game configVersion="1">
  <Identity Name="Microsoft.254428597CFE2" Publisher="CN=Microsoft" Version="1.0.0.0"/>
  <ExecutableList><Executable Name="Gears5.exe" Id="Game"/></ExecutableList>
  <ShellVisuals DefaultDisplayName="Gears 5 (Config)"/>
</Game>"#;

    struct FakeLister(Result<Vec<Package>>);
    impl PackageLister for FakeLister {
        fn packages(&self) -> Result<Vec<Package>> {
            match &self.0 {
                Ok(v) => Ok(v.clone()),
                Err(_) => Err(Error::Other("boom".into())),
            }
        }
    }

    fn pkg() -> Package {
        Package {
            name: "Microsoft.254428597CFE2".into(),
            family_name: "Microsoft.254428597CFE2_8wekyb3d8bbwe".into(),
            install_location: String::new(),
        }
    }

    #[test]
    fn manifests_parse() {
        let m = parse_appx_manifest(APPX).unwrap();
        assert_eq!(m.identity_name, "Microsoft.254428597CFE2");
        assert_eq!(m.display_name.as_deref(), Some("Gears 5"));
        assert_eq!(m.app_id.as_deref(), Some("Game"));
        assert_eq!(m.executable.as_deref(), Some("Gears5.exe"));
        let c = parse_game_config(CONFIG).unwrap();
        assert_eq!(c.display_name.as_deref(), Some("Gears 5 (Config)"));
        assert_eq!(c.executable.as_deref(), Some("Gears5.exe"));
        assert!(parse_appx_manifest("<nope").is_none());
        assert!(parse_game_config("<Game/>").is_none());
    }

    #[test]
    fn packages_parse_array_and_single_object() {
        let one = r#"{"Name":"A.B","PackageFamilyName":"A.B_x","InstallLocation":"C:\\x"}"#;
        assert_eq!(parse_packages(one).unwrap().len(), 1);
        let many = format!("[{one},{one},{{\"Name\":\"\"}}]");
        assert_eq!(parse_packages(&many).unwrap().len(), 2);
        assert!(parse_packages("").unwrap().is_empty());
        assert!(parse_packages("nope").is_err());
    }

    #[test]
    fn scan_uses_family_name_for_explorer_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("Gears 5/Content");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("appxmanifest.xml"), APPX).unwrap();
        fs::write(game.join("MicrosoftGame.config"), CONFIG).unwrap();
        fs::create_dir_all(tmp.path().join("Junk/Content")).unwrap();
        let p = XboxProvider::new()
            .with_roots(vec![tmp.path().to_path_buf()])
            .with_lister(Box::new(FakeLister(Ok(vec![pkg()]))));
        let games = p.scan_installed(&ScanOptions::default()).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].title, "Gears 5 (Config)");
        assert_eq!(games[0].external_id, "Microsoft.254428597CFE2");
        match &games[0].launch {
            LaunchSpec::Exe { path, args, .. } => {
                assert_eq!(path, &PathBuf::from("explorer.exe"));
                assert_eq!(
                    args,
                    &[r"shell:AppsFolder\Microsoft.254428597CFE2_8wekyb3d8bbwe!Game"]
                );
            }
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn lister_failure_falls_back_to_game_exe() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("Gears 5/Content");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("appxmanifest.xml"), APPX).unwrap();
        let p = XboxProvider::new()
            .with_roots(vec![tmp.path().to_path_buf()])
            .with_lister(Box::new(FakeLister(Err(Error::Other("x".into())))));
        let games = p.scan_installed(&ScanOptions::default()).unwrap();
        assert!(
            matches!(&games[0].launch, LaunchSpec::Exe { path, .. } if path.ends_with("Gears5.exe"))
        );
    }

    #[test]
    fn apps_folder_target_rejects_odd_names() {
        assert!(apps_folder_target("A_b", "Game").is_some());
        assert!(apps_folder_target("A b", "Game").is_none());
        assert!(apps_folder_target("A_b", "Game!x").is_none());
    }

    #[test]
    fn powershell_lister_parses_runner_output() {
        struct R;
        impl LegendaryRunner for R {
            fn run(&self, _p: &Path, _a: &[&str], _t: Duration) -> Result<RunOutput> {
                Ok(RunOutput {
                    success: true,
                    stdout: r#"[{"Name":"A","PackageFamilyName":"A_x","InstallLocation":"C:\\a"}]"#
                        .into(),
                    stderr: String::new(),
                })
            }
        }
        let l = PowerShellLister::with_runner(Arc::new(R));
        let r = l.packages();
        if cfg!(windows) {
            assert_eq!(r.unwrap()[0].family_name, "A_x");
        } else {
            assert!(matches!(r, Err(Error::Unsupported(_))));
        }
    }

    #[test]
    fn disabled_without_roots_on_other_oses() {
        let p = XboxProvider::new();
        if !cfg!(windows) {
            assert!(
                p.scan_installed(&ScanOptions::default())
                    .unwrap()
                    .is_empty()
            );
        }
    }
}
