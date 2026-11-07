//! Emulators: configuration-driven ROM scanning. The user supplies profiles (JSON); built-in presets only
//! provide default executable names, extensions and argument templates.

use gl_core::{
    Capability, DiscoveredGame, Error, LaunchSpec, Provider, ProviderId, Result, ScanOptions,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

pub const EMU_ID: &str = "emu";

const MAX_ROM_ENTRIES: usize = 200_000;
const MAX_ROM_DEPTH: usize = 6;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EmulatorProfile {
    /// Stable key, used in external ids.
    pub id: String,
    pub name: String,
    /// Emulator executable (absolute, or a bare name resolved from PATH at launch).
    pub exe: PathBuf,
    /// Arguments; split like a shell (double quotes group) before substitution, so a `{rom}` with spaces
    /// stays one argument. Placeholders: `{rom}`, `{rom_dir}`, `{title}`.
    pub args_template: String,
    /// Lower-case extensions without the dot, in preference order (earlier wins when two files share a stem).
    pub extensions: Vec<String>,
    pub rom_dirs: Vec<PathBuf>,
    /// Display platform, e.g. "GameCube".
    pub platform: String,
}

fn p(
    id: &str,
    name: &str,
    platform: &str,
    exe: &str,
    args: &str,
    exts: &[&str],
) -> EmulatorProfile {
    EmulatorProfile {
        id: id.into(),
        name: name.into(),
        exe: PathBuf::from(exe),
        args_template: args.into(),
        extensions: exts.iter().map(|s| s.to_string()).collect(),
        rom_dirs: Vec::new(),
        platform: platform.into(),
    }
}

/// Defaults only: exe names, extensions and argument templates. The user still supplies paths.
pub fn presets() -> Vec<EmulatorProfile> {
    vec![
        p(
            "retroarch",
            "RetroArch",
            "Multi-system",
            "retroarch.exe",
            "\"{rom}\"",
            &[
                "nes", "sfc", "smc", "gb", "gbc", "gba", "md", "gen", "n64", "z64", "v64", "cue",
                "chd", "iso", "zip", "7z",
            ],
        ),
        p(
            "dolphin",
            "Dolphin",
            "GameCube / Wii",
            "Dolphin.exe",
            "-b -e \"{rom}\"",
            &[
                "rvz", "gcz", "wbfs", "ciso", "iso", "gcm", "wad", "tgc", "dol", "elf",
            ],
        ),
        p(
            "pcsx2",
            "PCSX2",
            "PlayStation 2",
            "pcsx2-qt.exe",
            "-batch -- \"{rom}\"",
            &["chd", "iso", "cso", "zso", "gz", "cue", "bin", "elf"],
        ),
        p(
            "rpcs3",
            "RPCS3",
            "PlayStation 3",
            "rpcs3.exe",
            "--no-gui \"{rom}\"",
            &["iso", "elf", "self"],
        ),
        p(
            "ryujinx",
            "Ryujinx",
            "Switch",
            "Ryujinx.exe",
            "\"{rom}\"",
            &["nsp", "xci", "nca", "nro", "nso"],
        ),
        p(
            "yuzu",
            "yuzu",
            "Switch",
            "yuzu.exe",
            "-g \"{rom}\"",
            &["nsp", "xci", "nca", "nro", "nso"],
        ),
        p(
            "cemu",
            "Cemu",
            "Wii U",
            "Cemu.exe",
            "-f -g \"{rom}\"",
            &["wua", "wud", "wux", "rpx"],
        ),
        p(
            "duckstation",
            "DuckStation",
            "PlayStation",
            "duckstation-qt-x64-ReleaseLTCG.exe",
            "-batch -- \"{rom}\"",
            &["chd", "cue", "m3u", "pbp", "iso", "bin"],
        ),
        p(
            "mgba",
            "mGBA",
            "Game Boy Advance",
            "mGBA.exe",
            "-f \"{rom}\"",
            &["gba", "gbc", "gb", "sgb", "zip", "7z"],
        ),
        p(
            "snes9x",
            "Snes9x",
            "SNES",
            "snes9x-x64.exe",
            "\"{rom}\"",
            &["sfc", "smc", "swc", "fig", "zip"],
        ),
    ]
}

pub fn preset(id: &str) -> Option<EmulatorProfile> {
    presets().into_iter().find(|p| p.id == id)
}

/// Parse the profiles JSON from settings: an array of profile objects. An object may carry
/// `"preset": "<id>"` to inherit defaults for any field it leaves out.
pub fn parse_profiles(json: &str) -> Result<Vec<EmulatorProfile>> {
    let v: serde_json::Value = serde_json::from_str(json)
        .map_err(|e| Error::Other(format!("emulator profiles: bad json: {e}")))?;
    let list = v
        .as_array()
        .ok_or_else(|| Error::Other("emulator profiles: expected a JSON array".into()))?;
    let mut out: Vec<EmulatorProfile> = Vec::new();
    for item in list {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let base = obj
            .get("preset")
            .and_then(|p| p.as_str())
            .and_then(preset)
            .map(|p| serde_json::to_value(p).unwrap_or_default())
            .unwrap_or_default();
        let mut merged = base.as_object().cloned().unwrap_or_default();
        for (k, val) in obj {
            if k != "preset" {
                merged.insert(k.clone(), val.clone());
            }
        }
        if !merged.contains_key("id")
            && let Some(pid) = obj.get("preset").and_then(|p| p.as_str())
        {
            merged.insert("id".into(), pid.into());
        }
        let Ok(mut prof) = serde_json::from_value::<EmulatorProfile>(merged.into()) else {
            continue;
        };
        prof.extensions = prof
            .extensions
            .iter()
            .map(|e| e.trim_start_matches('.').to_lowercase())
            .filter(|e| !e.is_empty())
            .collect();
        if prof.id.is_empty()
            || prof.exe.as_os_str().is_empty()
            || !prof
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || out.iter().any(|o| o.id == prof.id)
        {
            continue;
        }
        if prof.name.is_empty() {
            prof.name = prof.id.clone();
        }
        out.push(prof);
    }
    Ok(out)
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

/// Template -> argument vector. Substitution happens after splitting so values are never re-parsed.
pub fn build_args(template: &str, rom: &Path, title: &str) -> Vec<String> {
    let rom_s = rom.to_string_lossy();
    let dir_s = rom
        .parent()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut args: Vec<String> = split_args(template)
        .into_iter()
        .map(|t| {
            t.replace("{rom}", &rom_s)
                .replace("{rom_dir}", &dir_s)
                .replace("{title}", title)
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

fn rel_id(profile: &str, root: &Path, rom: &Path) -> String {
    let rel = rom.strip_prefix(root).unwrap_or(rom);
    let rel = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    format!("{profile}:{rel}")
}

/// Scan one profile. Files sharing a stem and directory keep only the extension listed first.
pub fn scan_profile(profile: &EmulatorProfile, dirs: &[PathBuf]) -> Vec<DiscoveredGame> {
    if profile.exe.as_os_str().is_empty() || profile.extensions.is_empty() {
        return Vec::new();
    }
    let mut best: HashMap<(PathBuf, String), (usize, PathBuf, PathBuf)> = HashMap::new();
    let mut visited = 0usize;
    for root in dirs {
        let mut stack = vec![(root.clone(), 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                visited += 1;
                if visited > MAX_ROM_ENTRIES {
                    break;
                }
                let Ok(ft) = e.file_type() else { continue };
                let path = e.path();
                if ft.is_dir() {
                    if depth < MAX_ROM_DEPTH {
                        stack.push((path, depth + 1));
                    }
                } else if ft.is_file() {
                    let ext = path
                        .extension()
                        .and_then(|x| x.to_str())
                        .map(str::to_lowercase)
                        .unwrap_or_default();
                    let Some(rank) = profile.extensions.iter().position(|x| *x == ext) else {
                        continue;
                    };
                    let stem = path
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    let key = (dir.clone(), stem);
                    let entry = best
                        .entry(key)
                        .or_insert((rank, path.clone(), root.clone()));
                    if rank < entry.0 {
                        *entry = (rank, path, root.clone());
                    }
                }
            }
        }
    }
    let mut roms: Vec<(PathBuf, PathBuf)> = best.into_values().map(|(_, p, r)| (p, r)).collect();
    roms.sort();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (rom, root) in roms {
        let id = rel_id(&profile.id, &root, &rom);
        if !seen.insert(id.clone()) {
            continue;
        }
        let stem = rom
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let title = title_from_filename(&stem);
        let cwd = profile
            .exe
            .parent()
            .filter(|d| !d.as_os_str().is_empty() && d.is_dir())
            .map(Path::to_path_buf);
        out.push(DiscoveredGame {
            external_id: id,
            launch: LaunchSpec::Exe {
                path: profile.exe.clone(),
                args: build_args(&profile.args_template, &rom, &title),
                cwd,
                env: BTreeMap::new(),
            },
            size_bytes: std::fs::metadata(&rom).ok().map(|m| m.len()),
            title,
            install_path: Some(rom),
            installed: true,
            playtime_secs: None,
            last_played: None,
            art_url: None,
            xrefs: Vec::new(),
        });
    }
    out
}

/// Profiles come from the `stores.emu.profiles` setting; the provider holds them for one scan.
#[derive(Default)]
pub struct EmulatorProvider {
    profiles: Vec<EmulatorProfile>,
}

impl EmulatorProvider {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_profiles(profiles: Vec<EmulatorProfile>) -> Self {
        Self { profiles }
    }

    /// Build from settings JSON; invalid JSON yields an error so the caller can surface a note.
    pub fn from_json(json: &str) -> Result<Self> {
        Ok(Self::with_profiles(parse_profiles(json)?))
    }

    pub fn profiles(&self) -> &[EmulatorProfile] {
        &self.profiles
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

    /// Each profile scans its own `rom_dirs`; `opts.extra_dirs` only apply to profiles with none.
    fn scan_installed(&self, opts: &ScanOptions) -> Result<Vec<DiscoveredGame>> {
        let mut out = Vec::new();
        for prof in &self.profiles {
            let dirs = if prof.rom_dirs.is_empty() {
                &opts.extra_dirs
            } else {
                &prof.rom_dirs
            };
            out.extend(scan_profile(prof, dirs));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
            build_args("-b -e \"{rom}\"", rom, "My Game"),
            ["-b", "-e", "/roms/My Game.iso"]
        );
        assert_eq!(
            build_args("--fullscreen", rom, "t"),
            ["--fullscreen", "/roms/My Game.iso"]
        );
        assert_eq!(build_args("{rom_dir} {title}", rom, "My Game")[0], "/roms");
    }

    #[test]
    fn profiles_parse_with_presets_and_validation() {
        let json = r#"[
          {"preset":"dolphin","exe":"C:/Emu/Dolphin.exe","rom_dirs":["D:/roms/gc"]},
          {"id":"custom","name":"Custom","exe":"x.exe","extensions":[".ROM"],"args_template":"{rom}"},
          {"id":"bad id","exe":"x"},
          {"preset":"dolphin"},
          {"preset":"nope"},
          7
        ]"#;
        let ps = parse_profiles(json).unwrap();
        let ids: Vec<_> = ps.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["dolphin", "custom"]);
        assert_eq!(ps[0].exe, PathBuf::from("C:/Emu/Dolphin.exe"));
        assert_eq!(ps[0].args_template, "-b -e \"{rom}\"");
        assert_eq!(ps[1].extensions, ["rom"]);
        assert!(parse_profiles("{}").is_err());
        assert!(parse_profiles("garbage").is_err());
    }

    #[test]
    fn presets_are_well_formed() {
        let ps = presets();
        assert!(ps.len() >= 10);
        let mut ids: Vec<_> = ps.iter().map(|p| p.id.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), ps.len());
        for p in &ps {
            assert!(!p.exe.as_os_str().is_empty() && !p.extensions.is_empty());
            assert!(p.rom_dirs.is_empty());
        }
    }

    #[test]
    fn scans_roms_by_extension_with_stable_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("Game A (USA).iso"), "12345").unwrap();
        fs::write(root.join("sub/Game B.RVZ"), "x").unwrap();
        fs::write(root.join("notes.txt"), "x").unwrap();
        fs::write(root.join("Disc.bin"), "x").unwrap();
        fs::write(root.join("Disc.cue"), "x").unwrap();
        let prof = EmulatorProfile {
            id: "dolphin".into(),
            name: "Dolphin".into(),
            exe: PathBuf::from("/opt/Dolphin"),
            args_template: "-e \"{rom}\"".into(),
            extensions: vec!["rvz".into(), "iso".into(), "cue".into(), "bin".into()],
            rom_dirs: vec![root.to_path_buf()],
            platform: "GameCube".into(),
        };
        let prov = EmulatorProvider::with_profiles(vec![prof]);
        let games = prov.scan_installed(&ScanOptions::default()).unwrap();
        let ids: Vec<_> = games.iter().map(|g| g.external_id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "dolphin:Disc.cue",
                "dolphin:Game A (USA).iso",
                "dolphin:sub/Game B.RVZ"
            ]
        );
        assert_eq!(games[1].title, "Game A");
        assert_eq!(games[1].size_bytes, Some(5));
        match &games[1].launch {
            LaunchSpec::Exe { path, args, .. } => {
                assert_eq!(path, &PathBuf::from("/opt/Dolphin"));
                assert_eq!(args[0], "-e");
                assert!(args[1].ends_with("Game A (USA).iso"));
            }
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn profiles_without_dirs_use_extra_dirs_and_skip_when_empty() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("a.nes"), "x").unwrap();
        let mut prof = preset("retroarch").unwrap();
        prof.extensions = vec!["nes".into()];
        let prov = EmulatorProvider::with_profiles(vec![prof]);
        assert!(
            prov.scan_installed(&ScanOptions::default())
                .unwrap()
                .is_empty()
        );
        let opts = ScanOptions {
            extra_dirs: vec![tmp.path().to_path_buf()],
            max_depth: None,
        };
        assert_eq!(prov.scan_installed(&opts).unwrap().len(), 1);
    }
}
