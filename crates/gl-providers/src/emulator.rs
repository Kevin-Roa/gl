//! Emulators: a per-profile config (emulators, ROM folders, defaults, per-game overrides), a scanner that
//! turns ROMs into games, and launch resolution. See docs/EMULATORS.md.

pub mod detect;
pub mod presets;
pub mod systems;

use gl_core::{
    Capability, DiscoveredGame, Error, LaunchSpec, Provider, ProviderId, Result, ScanOptions,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};
use systems::{OTHER, system};

pub const EMU_ID: &str = "emu";
/// Profile setting that holds the JSON [`EmuConfig`].
pub const CONFIG_KEY: &str = "emu.config";
/// Folder system value meaning "decide per file".
pub const AUTO: &str = "auto";

const MAX_ROM_ENTRIES: usize = 200_000;
const MAX_ROM_DEPTH: usize = 6;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Emulator {
    /// Stable key (letters, digits, `_`, `-`).
    pub id: String,
    pub name: String,
    /// Preset this was created from, if any (supplies default cores).
    pub preset: Option<String>,
    /// Executable: absolute, or a bare name resolved from PATH at launch.
    pub exe: PathBuf,
    /// Argument template, see [`build_args`].
    pub args: String,
    /// Per-system argument templates that win over `args`.
    pub system_args: BTreeMap<String, String>,
    pub systems: Vec<String>,
    /// RetroArch-style cores per system: an absolute path or a bare name such as `snes9x_libretro`.
    pub cores: BTreeMap<String, String>,
}

impl Emulator {
    /// Build from a preset with `exe` filled in. The id is the preset id.
    pub fn from_preset(p: &presets::Preset, exe: PathBuf) -> Self {
        Self {
            id: p.id.into(),
            name: p.name.into(),
            preset: Some(p.id.into()),
            exe,
            args: p.args.into(),
            system_args: BTreeMap::new(),
            systems: p.systems.iter().map(|s| s.to_string()).collect(),
            cores: p
                .cores
                .iter()
                .map(|(s, c)| (s.to_string(), c.to_string()))
                .collect(),
        }
    }

    pub fn runs(&self, system: &str) -> bool {
        self.systems.iter().any(|s| s == system)
    }

    fn args_for(&self, system: &str) -> &str {
        match self.system_args.get(system) {
            Some(a) if !a.trim().is_empty() => a,
            _ => &self.args,
        }
    }

    fn core_for(&self, system: &str) -> Option<String> {
        self.cores
            .get(system)
            .cloned()
            .or_else(|| {
                let p = presets::preset(self.preset.as_deref()?)?;
                p.cores
                    .iter()
                    .find(|(s, _)| *s == system)
                    .map(|(_, c)| c.to_string())
            })
            .filter(|c| !c.trim().is_empty())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RomFolder {
    pub path: PathBuf,
    /// A system id or [`AUTO`].
    pub system: String,
    /// Pin an emulator for everything in this folder.
    pub emulator: Option<String>,
    /// Extensions for the `other` system (without the dot).
    pub extensions: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EmuConfig {
    pub emulators: Vec<Emulator>,
    pub folders: Vec<RomFolder>,
    /// system id -> emulator id
    pub defaults: BTreeMap<String, String>,
    /// game external id (`system:relative/path`) -> emulator id
    pub overrides: BTreeMap<String, String>,
}

fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn norm_exts(v: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in v {
        let e = e.trim().trim_start_matches('.').to_lowercase();
        if !e.is_empty() && !out.contains(&e) {
            out.push(e);
        }
    }
    out
}

impl EmuConfig {
    /// Parse the setting value (a JSON object, or a string holding JSON). Invalid entries are dropped
    /// rather than failing the whole config.
    pub fn from_value(v: &serde_json::Value) -> Result<Self> {
        let v = match v {
            serde_json::Value::String(s) if s.trim().is_empty() => return Ok(Self::default()),
            serde_json::Value::String(s) => serde_json::from_str(s)
                .map_err(|e| Error::Other(format!("emulator config: bad json: {e}")))?,
            other => other.clone(),
        };
        let mut c: EmuConfig =
            serde_json::from_value(v).map_err(|e| Error::Other(format!("emulator config: {e}")))?;
        c.sanitize();
        Ok(c)
    }

    /// Load from profile settings: `emu.config`, else the legacy `stores.emu.profiles` array
    /// (a JSON array or a string holding one), else empty.
    pub fn from_settings(get: &dyn Fn(&str) -> Option<serde_json::Value>) -> Result<Self> {
        if let Some(v) = get(CONFIG_KEY)
            && !v.is_null()
        {
            return Self::from_value(&v);
        }
        match get("stores.emu.profiles") {
            Some(serde_json::Value::String(t)) if !t.trim().is_empty() => Self::from_legacy(&t),
            Some(v @ serde_json::Value::Array(_)) => Self::from_legacy(&v.to_string()),
            _ => Ok(Self::default()),
        }
    }

    pub fn to_value(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_default()
    }

    /// Drop invalid or duplicate entries and normalize case and extensions.
    pub fn sanitize(&mut self) {
        let mut seen = HashSet::new();
        self.emulators.retain_mut(|e| {
            e.systems.retain(|s| !s.trim().is_empty());
            if e.name.trim().is_empty() {
                e.name = e.id.clone();
            }
            valid_id(&e.id) && !e.exe.as_os_str().is_empty() && seen.insert(e.id.clone())
        });
        let mut paths = HashSet::new();
        self.folders.retain_mut(|f| {
            f.system = f.system.trim().to_lowercase();
            if f.system.is_empty() {
                f.system = AUTO.into();
            }
            f.extensions = norm_exts(&f.extensions);
            let valid_sys = f.system == AUTO || system(&f.system).is_some();
            !f.path.as_os_str().is_empty()
                && valid_sys
                && paths.insert((f.path.clone(), f.system.clone()))
        });
        let ids: HashSet<String> = self.emulators.iter().map(|e| e.id.clone()).collect();
        self.defaults
            .retain(|s, e| system(s).is_some() && ids.contains(e));
        self.overrides.retain(|_, e| ids.contains(e));
        for f in &mut self.folders {
            if f.emulator.as_ref().is_some_and(|e| !ids.contains(e)) {
                f.emulator = None;
            }
        }
    }

    /// Read the pre-1.0 `stores.emu.profiles` array (`preset`/`id`, `exe`, `args_template`, `extensions`,
    /// `rom_dirs`) into the current model.
    pub fn from_legacy(json: &str) -> Result<Self> {
        let v: serde_json::Value = serde_json::from_str(json)
            .map_err(|e| Error::Other(format!("emulator profiles: bad json: {e}")))?;
        let list = v
            .as_array()
            .ok_or_else(|| Error::Other("emulator profiles: expected a JSON array".into()))?;
        let mut cfg = Self::default();
        for item in list {
            let Some(o) = item.as_object() else { continue };
            let pid = o
                .get("preset")
                .and_then(|p| p.as_str())
                .or_else(|| o.get("id").and_then(|p| p.as_str()));
            let preset = pid.and_then(presets::preset);
            let s = |k: &str| o.get(k).and_then(|x| x.as_str()).map(str::to_string);
            let id = s("id")
                .or_else(|| preset.map(|p| p.id.to_string()))
                .unwrap_or_default();
            let exe = s("exe").map(PathBuf::from).unwrap_or_default();
            let mut emu = match preset {
                Some(p) => Emulator::from_preset(p, exe),
                None => Emulator {
                    exe,
                    ..Default::default()
                },
            };
            emu.id = id;
            if let Some(n) = s("name") {
                emu.name = n;
            }
            if let Some(a) = s("args_template") {
                emu.args = a;
            }
            let exts: Vec<String> = o
                .get("extensions")
                .and_then(|x| x.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let dirs: Vec<String> = o
                .get("rom_dirs")
                .and_then(|x| x.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let sys = match emu.systems.len() {
                0 => {
                    emu.systems = vec![OTHER.into()];
                    OTHER.to_string()
                }
                1 => emu.systems[0].clone(),
                _ => AUTO.to_string(),
            };
            for d in dirs {
                cfg.folders.push(RomFolder {
                    path: d.into(),
                    system: sys.clone(),
                    emulator: Some(emu.id.clone()),
                    extensions: exts.clone(),
                });
            }
            cfg.emulators.push(emu);
        }
        cfg.sanitize();
        Ok(cfg)
    }

    pub fn emulator(&self, id: &str) -> Option<&Emulator> {
        self.emulators.iter().find(|e| e.id == id)
    }

    /// Emulators able to run a system.
    pub fn candidates(&self, system: &str) -> Vec<&Emulator> {
        self.emulators.iter().filter(|e| e.runs(system)).collect()
    }

    /// The folder (longest matching root) that contains a ROM.
    pub fn folder_for(&self, rom: &Path) -> Option<&RomFolder> {
        self.folders
            .iter()
            .filter(|f| rom.starts_with(&f.path))
            .max_by_key(|f| f.path.components().count())
    }

    /// Which emulator launches a ROM: override, folder pin, system default, first capable emulator.
    pub fn pick_emulator(
        &self,
        external_id: &str,
        system: &str,
        rom: Option<&Path>,
    ) -> Option<&Emulator> {
        let by_id = |id: &String| self.emulator(id);
        self.overrides
            .get(external_id)
            .and_then(by_id)
            .or_else(|| {
                let pin = rom
                    .and_then(|r| self.folder_for(r))
                    .and_then(|f| f.emulator.as_ref())?;
                self.emulator(pin)
            })
            .or_else(|| {
                self.defaults
                    .get(system)
                    .and_then(by_id)
                    .filter(|e| e.runs(system))
            })
            .or_else(|| self.emulators.iter().find(|e| e.runs(system)))
    }

    /// Resolve the launch command for a ROM game.
    pub fn resolve_launch(&self, external_id: &str, rom: &Path, title: &str) -> Result<LaunchSpec> {
        let system = system_of(external_id);
        let emu = self
            .pick_emulator(external_id, system, Some(rom))
            .ok_or_else(|| {
                Error::Unsupported(format!(
                    "No emulator is set up for {}. Add one in Settings > Emulators.",
                    systems::system_name(system)
                ))
            })?;
        let core = emu.core_for(system).map(|c| resolve_core(&c, &emu.exe));
        let args_t = emu.args_for(system);
        if args_t.contains("{core}") && core.is_none() {
            return Err(Error::Unsupported(format!(
                "{} has no core set for {}. Set one in Settings > Emulators.",
                emu.name,
                systems::system_name(system)
            )));
        }
        let emu_dir = emu
            .exe
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .map(Path::to_path_buf);
        let vars = TemplateVars {
            rom,
            title,
            system,
            core: core.as_deref().unwrap_or(""),
            emu_dir: emu_dir.as_deref(),
        };
        let cwd = emu_dir.clone().filter(|d| d.is_dir());
        Ok(LaunchSpec::Exe {
            path: emu.exe.clone(),
            args: build_args(args_t, &vars),
            cwd,
            env: BTreeMap::new(),
        })
    }
}

/// `system:rel` -> `system`.
pub fn system_of(external_id: &str) -> &str {
    external_id.split_once(':').map(|(s, _)| s).unwrap_or("")
}

fn core_ext() -> &'static str {
    if cfg!(windows) {
        "dll"
    } else if cfg!(target_os = "macos") {
        "dylib"
    } else {
        "so"
    }
}

fn resolve_core(core: &str, exe: &Path) -> String {
    let p = Path::new(core);
    if p.is_absolute() || core.contains(['/', '\\']) {
        return core.to_string();
    }
    let dir = exe
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let name = if p.extension().is_some() {
        core.to_string()
    } else {
        format!("{core}.{}", core_ext())
    };
    dir.join("cores").join(name).to_string_lossy().into_owned()
}

/// Values available to argument templates.
pub struct TemplateVars<'a> {
    pub rom: &'a Path,
    pub title: &'a str,
    pub system: &'a str,
    pub core: &'a str,
    pub emu_dir: Option<&'a Path>,
}

/// Shell-like splitting: whitespace separates, double quotes group (and are removed).
pub fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_q = false;
    let mut have = false;
    for c in s.chars() {
        match c {
            '"' => {
                in_q = !in_q;
                have = true;
            }
            c if c.is_whitespace() && !in_q => {
                if have {
                    out.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            c => {
                cur.push(c);
                have = true;
            }
        }
    }
    if have {
        out.push(cur);
    }
    out
}

/// Single-pass placeholder substitution: inserted values are never scanned again.
fn substitute(t: &str, vars: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    'outer: while !rest.is_empty() {
        for (k, val) in vars {
            if let Some(r) = rest.strip_prefix(k) {
                out.push_str(val);
                rest = r;
                continue 'outer;
            }
        }
        let c = rest.chars().next().unwrap();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Template -> argument vector. Substitution happens after splitting so values are never re-parsed.
/// Placeholders: `{rom}`, `{rom_dir}`, `{rom_name}`, `{title}`, `{system}`, `{core}`, `{emu_dir}`.
pub fn build_args(template: &str, v: &TemplateVars) -> Vec<String> {
    let rom_s = v.rom.to_string_lossy();
    let dir_s = v
        .rom
        .parent()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name_s = v
        .rom
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let emu_s = v
        .emu_dir
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut args: Vec<String> = split_args(template)
        .into_iter()
        .map(|t| {
            substitute(
                &t,
                &[
                    ("{rom}", &rom_s),
                    ("{rom_dir}", &dir_s),
                    ("{rom_name}", &name_s),
                    ("{title}", v.title),
                    ("{system}", v.system),
                    ("{core}", v.core),
                    ("{emu_dir}", &emu_s),
                ],
            )
        })
        .collect();
    if !template.contains("{rom}") {
        args.push(rom_s.into_owned());
    }
    args
}

/// Title from a ROM file stem: drops `(...)`/`[...]` tags, turns `_` into spaces when there are no
/// spaces, and moves a trailing ", The" to the front.
pub fn title_from_filename(stem: &str) -> String {
    let mut s = String::with_capacity(stem.len());
    let mut depth = 0usize;
    for c in stem.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            c if depth == 0 => s.push(c),
            _ => {}
        }
    }
    if !s.contains(' ') && s.contains('_') {
        s = s.replace('_', " ");
    }
    let mut t = s.split_whitespace().collect::<Vec<_>>().join(" ");
    t = t
        .trim_matches(|c: char| c == '-' || c == ',' || c.is_whitespace())
        .to_string();
    for art in ["The", "A", "An"] {
        if let Some(rest) = t.strip_suffix(&format!(", {art}")) {
            t = format!("{art} {rest}");
            break;
        }
    }
    if t.is_empty() {
        stem.trim().to_string()
    } else {
        t
    }
}

/// A ROM found by the scanner.
#[derive(Clone, Debug, PartialEq)]
pub struct Rom {
    pub external_id: String,
    pub system: &'static str,
    pub path: PathBuf,
    pub title: String,
}

/// Walk one folder. Files sharing a directory and stem keep only the extension listed first for the system.
pub fn scan_folder(f: &RomFolder) -> Vec<Rom> {
    let fixed = if f.system == AUTO {
        None
    } else {
        system(&f.system)
    };
    if f.system != AUTO && fixed.is_none() {
        return Vec::new();
    }
    let root_name = f
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // (dir, stem, system) -> (rank, path, system)
    let mut best: HashMap<(PathBuf, String, &'static str), (usize, PathBuf)> = HashMap::new();
    let mut visited = 0usize;
    let mut stack = vec![(f.path.clone(), 0usize)];
    'walk: while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            visited += 1;
            if visited > MAX_ROM_ENTRIES {
                break 'walk;
            }
            let Ok(ft) = e.file_type() else { continue };
            let path = e.path();
            if ft.is_dir() {
                if depth < MAX_ROM_DEPTH {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|x| x.to_str())
                .map(str::to_lowercase)
                .unwrap_or_default();
            if ext.is_empty() {
                continue;
            }
            let (sys, rank) = match fixed {
                Some(s) if s.id == OTHER => match f.extensions.iter().position(|x| *x == ext) {
                    Some(r) => (s, r),
                    None => continue,
                },
                Some(s) => match s.exts.iter().position(|x| *x == ext) {
                    Some(r) => (s, r),
                    None => continue,
                },
                None => {
                    let mut names = vec![root_name.clone()];
                    if let Ok(rel) = dir.strip_prefix(&f.path) {
                        names.extend(
                            rel.components()
                                .map(|c| c.as_os_str().to_string_lossy().into_owned()),
                        );
                    }
                    let Some(s) = systems::detect_system(&ext, &names) else {
                        continue;
                    };
                    let r = s.exts.iter().position(|x| *x == ext).unwrap_or(usize::MAX);
                    (s, r)
                }
            };
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let entry = best
                .entry((dir.clone(), stem, sys.id))
                .or_insert((rank, path.clone()));
            if rank < entry.0 {
                *entry = (rank, path);
            }
        }
    }
    let mut roms: Vec<Rom> = best
        .into_iter()
        .map(|((_, _, sys), (_, path))| {
            let rel = path.strip_prefix(&f.path).unwrap_or(&path);
            let rel = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            Rom {
                external_id: format!("{sys}:{rel}"),
                system: system(sys).map(|s| s.id).unwrap_or(OTHER),
                title: title_from_filename(&stem),
                path,
            }
        })
        .collect();
    roms.sort_by(|a, b| a.external_id.cmp(&b.external_id));
    roms
}

/// Scan all folders of a config; first folder wins on duplicate ids.
pub fn scan_all(cfg: &EmuConfig) -> Vec<Rom> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for f in &cfg.folders {
        for r in scan_folder(f) {
            if seen.insert(r.external_id.clone()) {
                out.push(r);
            }
        }
    }
    out
}

/// Provider over one [`EmuConfig`] snapshot.
#[derive(Default)]
pub struct EmulatorProvider {
    cfg: EmuConfig,
}

impl EmulatorProvider {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_config(mut cfg: EmuConfig) -> Self {
        cfg.sanitize();
        Self { cfg }
    }

    pub fn config(&self) -> &EmuConfig {
        &self.cfg
    }
}

impl Provider for EmulatorProvider {
    fn id(&self) -> ProviderId {
        ProviderId::new(EMU_ID)
    }

    fn name(&self) -> &'static str {
        "Emulators"
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![Capability::ScanInstalled, Capability::Launch]
    }

    fn scan_installed(&self, _opts: &ScanOptions) -> Result<Vec<DiscoveredGame>> {
        Ok(scan_all(&self.cfg)
            .into_iter()
            .map(|r| {
                let launch = self
                    .cfg
                    .resolve_launch(&r.external_id, &r.path, &r.title)
                    .unwrap_or(LaunchSpec::Provider);
                DiscoveredGame {
                    size_bytes: std::fs::metadata(&r.path).ok().map(|m| m.len()),
                    external_id: r.external_id,
                    title: r.title,
                    install_path: Some(r.path),
                    installed: true,
                    launch,
                    playtime_secs: None,
                    last_played: None,
                    art_url: None,
                    xrefs: Vec::new(),
                }
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn vars<'a>(rom: &'a Path, title: &'a str) -> TemplateVars<'a> {
        TemplateVars {
            rom,
            title,
            system: "snes",
            core: "C",
            emu_dir: Some(Path::new("/e")),
        }
    }

    fn dolphin() -> Emulator {
        Emulator::from_preset(
            presets::preset("dolphin").unwrap(),
            PathBuf::from("/opt/Dolphin"),
        )
    }

    fn cfg_with(root: &Path) -> EmuConfig {
        EmuConfig {
            emulators: vec![dolphin()],
            folders: vec![RomFolder {
                path: root.to_path_buf(),
                system: "gamecube".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn titles_strip_tags() {
        assert_eq!(
            title_from_filename("Super Mario World (USA) (Rev 1) [!]"),
            "Super Mario World"
        );
        assert_eq!(
            title_from_filename("Legend of Zelda, The - A Link to the Past (Europe)"),
            "Legend of Zelda, The - A Link to the Past"
        );
        assert_eq!(
            title_from_filename("Legend of Zelda, The (USA)"),
            "The Legend of Zelda"
        );
        assert_eq!(
            title_from_filename("Sonic_the_Hedgehog_(W)"),
            "Sonic the Hedgehog"
        );
        assert_eq!(title_from_filename("(Beta)"), "(Beta)");
    }

    #[test]
    fn args_split_and_substitute() {
        assert_eq!(
            split_args(r#"-b -e "{rom}" --x="a b""#),
            ["-b", "-e", "{rom}", "--x=a b"]
        );
        let rom = Path::new("/roms/My Game.iso");
        assert_eq!(
            build_args("-b -e \"{rom}\"", &vars(rom, "My Game")),
            ["-b", "-e", "/roms/My Game.iso"]
        );
        assert_eq!(
            build_args("--fullscreen", &vars(rom, "t")),
            ["--fullscreen", "/roms/My Game.iso"]
        );
        let a = build_args(
            "{rom_dir} {title} {rom_name} {system} {core} {emu_dir}",
            &vars(rom, "My Game"),
        );
        assert_eq!(
            a,
            [
                "/roms",
                "My Game",
                "My Game",
                "snes",
                "C",
                "/e",
                "/roms/My Game.iso"
            ]
        );
    }

    #[test]
    fn values_are_not_reparsed() {
        let rom = Path::new("/r/a b {title}.sfc");
        let a = build_args("-t {title} \"{rom}\"", &vars(rom, "x y"));
        assert_eq!(a, ["-t", "x y", "/r/a b {title}.sfc"]);
    }

    #[test]
    fn config_roundtrip_and_sanitize() {
        let json = serde_json::json!({
            "emulators": [
                {"id":"dolphin","exe":"/d/Dolphin","systems":["gamecube"]},
                {"id":"dolphin","exe":"/dup"},
                {"id":"bad id","exe":"x"},
                {"id":"noexe"}
            ],
            "folders": [
                {"path":"/roms","system":"GameCube","emulator":"nope"},
                {"path":"/roms","system":"gamecube"},
                {"path":"/x","system":"bogus"},
                {"path":"","system":"auto"},
                {"path":"/m"}
            ],
            "defaults": {"gamecube":"dolphin","snes":"dolphin","fake":"dolphin","wii":"gone"},
            "overrides": {"snes:a.sfc":"dolphin","snes:b.sfc":"gone"}
        });
        let c = EmuConfig::from_value(&json).unwrap();
        assert_eq!(c.emulators.len(), 1);
        assert_eq!(c.emulators[0].name, "dolphin");
        assert_eq!(c.folders.len(), 2);
        assert_eq!(c.folders[0].emulator, None);
        assert_eq!(c.folders[1].system, AUTO);
        assert_eq!(c.defaults.len(), 2);
        assert_eq!(c.overrides.len(), 1);
        let again = EmuConfig::from_value(&c.to_value()).unwrap();
        assert_eq!(again, c);
        assert_eq!(
            EmuConfig::from_value(&serde_json::json!("")).unwrap(),
            EmuConfig::default()
        );
        assert!(EmuConfig::from_value(&serde_json::json!("{nope")).is_err());
        assert!(EmuConfig::from_value(&serde_json::json!([1])).is_err());
    }

    #[test]
    fn settings_prefer_new_key_then_legacy() {
        use serde_json::json;
        let legacy = json!([{"preset":"dolphin","exe":"/d","rom_dirs":["/r"]}]);
        let only_legacy = |k: &str| (k == "stores.emu.profiles").then(|| legacy.clone());
        assert_eq!(
            EmuConfig::from_settings(&only_legacy)
                .unwrap()
                .emulators
                .len(),
            1
        );
        let both = |k: &str| match k {
            CONFIG_KEY => Some(json!({"emulators":[]})),
            _ => Some(legacy.clone()),
        };
        assert!(
            EmuConfig::from_settings(&both)
                .unwrap()
                .emulators
                .is_empty()
        );
        assert_eq!(
            EmuConfig::from_settings(&|_: &str| None).unwrap(),
            EmuConfig::default()
        );
    }

    #[test]
    fn legacy_profiles_convert() {
        let json = r#"[
          {"preset":"dolphin","exe":"C:/Emu/Dolphin.exe","rom_dirs":["D:/roms/gc"]},
          {"id":"custom","name":"Custom","exe":"x.exe","extensions":[".ROM"],"args_template":"{rom}","rom_dirs":["/c"]},
          {"preset":"retroarch","exe":"ra","rom_dirs":["/ra"]}, 7
        ]"#;
        let c = EmuConfig::from_legacy(json).unwrap();
        assert_eq!(
            c.emulators
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>(),
            ["dolphin", "custom", "retroarch"]
        );
        assert_eq!(c.folders[0].system, AUTO);
        assert_eq!(c.folders[1].system, OTHER);
        assert_eq!(c.folders[1].extensions, ["rom"]);
        assert_eq!(c.folders[2].system, AUTO);
        assert!(EmuConfig::from_legacy("{}").is_err());
    }

    #[test]
    fn scans_with_stable_ids_and_best_extension() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("Game A (USA).iso"), "12345").unwrap();
        fs::write(root.join("sub/Game B.RVZ"), "x").unwrap();
        fs::write(root.join("notes.txt"), "x").unwrap();
        fs::write(root.join("Both.iso"), "x").unwrap();
        fs::write(root.join("Both.rvz"), "x").unwrap();
        let prov = EmulatorProvider::with_config(cfg_with(root));
        let games = prov.scan_installed(&ScanOptions::default()).unwrap();
        let ids: Vec<_> = games.iter().map(|g| g.external_id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "gamecube:Both.rvz",
                "gamecube:Game A (USA).iso",
                "gamecube:sub/Game B.RVZ"
            ]
        );
        assert_eq!(games[1].title, "Game A");
        assert_eq!(games[1].size_bytes, Some(5));
        match &games[1].launch {
            LaunchSpec::Exe { path, args, .. } => {
                assert_eq!(path, &PathBuf::from("/opt/Dolphin"));
                assert_eq!(&args[..2], ["-b", "-e"]);
                assert!(args[2].ends_with("Game A (USA).iso"));
            }
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn auto_folders_detect_systems() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("PS2")).unwrap();
        fs::create_dir_all(root.join("GameCube")).unwrap();
        fs::create_dir_all(root.join("misc")).unwrap();
        fs::write(root.join("PS2/Ico.iso"), "x").unwrap();
        fs::write(root.join("GameCube/Melee.iso"), "x").unwrap();
        fs::write(root.join("misc/Unknown.iso"), "x").unwrap();
        fs::write(root.join("misc/Chrono.sfc"), "x").unwrap();
        let roms = scan_folder(&RomFolder {
            path: root.to_path_buf(),
            system: AUTO.into(),
            ..Default::default()
        });
        let ids: Vec<_> = roms.iter().map(|r| r.external_id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "gamecube:GameCube/Melee.iso",
                "ps2:PS2/Ico.iso",
                "snes:misc/Chrono.sfc"
            ]
        );
    }

    #[test]
    fn other_system_uses_folder_extensions() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("a.xyz"), "x").unwrap();
        fs::write(tmp.path().join("b.abc"), "x").unwrap();
        let f = RomFolder {
            path: tmp.path().to_path_buf(),
            system: OTHER.into(),
            extensions: vec!["xyz".into()],
            ..Default::default()
        };
        let roms = scan_folder(&f);
        assert_eq!(roms.len(), 1);
        assert_eq!(roms[0].external_id, "other:a.xyz");
    }

    #[test]
    fn disc_image_preference_cue_over_bin() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("Disc.bin"), "x").unwrap();
        fs::write(tmp.path().join("Disc.cue"), "x").unwrap();
        let f = RomFolder {
            path: tmp.path().to_path_buf(),
            system: "psx".into(),
            ..Default::default()
        };
        let roms = scan_folder(&f);
        assert_eq!(roms.len(), 1);
        assert_eq!(roms[0].external_id, "psx:Disc.cue");
    }

    #[test]
    fn emulator_selection_order() {
        let mut cfg = EmuConfig::default();
        let mk = |id: &str, sys: &str| Emulator {
            id: id.into(),
            name: id.into(),
            exe: format!("/{id}").into(),
            args: "{rom}".into(),
            systems: vec![sys.into()],
            ..Default::default()
        };
        cfg.emulators = vec![mk("a", "snes"), mk("b", "snes"), mk("c", "snes")];
        cfg.folders = vec![
            RomFolder {
                path: "/roms/pinned".into(),
                system: "snes".into(),
                emulator: Some("c".into()),
                ..Default::default()
            },
            RomFolder {
                path: "/roms".into(),
                system: "snes".into(),
                ..Default::default()
            },
        ];
        let rom = Path::new("/roms/x.sfc");
        let pinned = Path::new("/roms/pinned/y.sfc");
        let pick = |cfg: &EmuConfig, id: &str, p: &Path| {
            cfg.pick_emulator(id, "snes", Some(p)).map(|e| e.id.clone())
        };
        assert_eq!(pick(&cfg, "snes:x.sfc", rom).as_deref(), Some("a"));
        assert_eq!(pick(&cfg, "snes:y.sfc", pinned).as_deref(), Some("c"));
        cfg.defaults.insert("snes".into(), "b".into());
        assert_eq!(pick(&cfg, "snes:x.sfc", rom).as_deref(), Some("b"));
        assert_eq!(pick(&cfg, "snes:y.sfc", pinned).as_deref(), Some("c"));
        cfg.overrides.insert("snes:y.sfc".into(), "a".into());
        assert_eq!(pick(&cfg, "snes:y.sfc", pinned).as_deref(), Some("a"));
        assert!(cfg.pick_emulator("n64:z.z64", "n64", None).is_none());
    }

    #[test]
    fn retroarch_core_resolution_and_errors() {
        let mut ra = Emulator::from_preset(
            presets::preset("retroarch").unwrap(),
            PathBuf::from("/ra/retroarch"),
        );
        ra.cores.remove("gba");
        let cfg = EmuConfig {
            emulators: vec![ra],
            ..Default::default()
        };
        match cfg
            .resolve_launch("snes:a b.sfc", Path::new("/roms/a b.sfc"), "a b")
            .unwrap()
        {
            LaunchSpec::Exe { args, .. } => {
                assert_eq!(args[0], "-f");
                assert_eq!(args[1], "-L");
                let want = Path::new("/ra")
                    .join("cores")
                    .join(format!("snes9x_libretro.{}", core_ext()));
                assert_eq!(args[2], want.to_string_lossy());
                assert_eq!(args[3], "/roms/a b.sfc");
            }
            o => panic!("{o:?}"),
        }
        // gba falls back to the preset default core even when removed from the emulator.
        assert!(
            cfg.resolve_launch("gba:a.gba", Path::new("/r/a.gba"), "a")
                .is_ok()
        );
        // No emulator for the system.
        let e = cfg
            .resolve_launch("wii:a.wbfs", Path::new("/r/a.wbfs"), "a")
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("Wii") && e.contains("Settings > Emulators"),
            "{e}"
        );
        // Template needs a core but none is known.
        let mut custom = Emulator {
            id: "x".into(),
            name: "X".into(),
            exe: "/x".into(),
            args: "-L {core} {rom}".into(),
            systems: vec!["nes".into()],
            ..Default::default()
        };
        let cfg2 = EmuConfig {
            emulators: vec![custom.clone()],
            ..Default::default()
        };
        assert!(
            cfg2.resolve_launch("nes:a.nes", Path::new("/a.nes"), "a")
                .unwrap_err()
                .to_string()
                .contains("no core")
        );
        custom.cores.insert("nes".into(), "/abs/core.so".into());
        let cfg3 = EmuConfig {
            emulators: vec![custom],
            ..Default::default()
        };
        assert!(
            cfg3.resolve_launch("nes:a.nes", Path::new("/a.nes"), "a")
                .is_ok()
        );
    }

    #[test]
    fn per_system_args_win() {
        let mut e = Emulator {
            id: "m".into(),
            name: "M".into(),
            exe: "/m".into(),
            args: "{rom}".into(),
            systems: vec!["gba".into(), "gb".into()],
            ..Default::default()
        };
        e.system_args.insert("gb".into(), "--gb {rom}".into());
        let cfg = EmuConfig {
            emulators: vec![e],
            ..Default::default()
        };
        let args = |id: &str| match cfg.resolve_launch(id, Path::new("/r/g.x"), "g").unwrap() {
            LaunchSpec::Exe { args, .. } => args,
            o => panic!("{o:?}"),
        };
        assert_eq!(args("gba:g.gba"), ["/r/g.x"]);
        assert_eq!(args("gb:g.gb"), ["--gb", "/r/g.x"]);
    }

    #[test]
    fn unrunnable_games_are_listed_with_provider_launch() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("a.nes"), "x").unwrap();
        let cfg = EmuConfig {
            folders: vec![RomFolder {
                path: tmp.path().to_path_buf(),
                system: "nes".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let games = EmulatorProvider::with_config(cfg)
            .scan_installed(&ScanOptions::default())
            .unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].launch, LaunchSpec::Provider);
        assert!(games[0].installed);
    }
}
