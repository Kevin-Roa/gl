//! Find installed emulators by probing well-known locations and `PATH` for each preset's exe.
//! `detect_with` is a pure function of an injected environment so it is testable without a disk.

use super::presets::{PRESETS, Preset};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detected {
    pub preset_id: String,
    pub name: String,
    pub exe: PathBuf,
}

/// What detection can see.
pub struct DetectEnv<'a> {
    /// Directories searched directly and one level down by preset folder name.
    pub roots: Vec<PathBuf>,
    /// Directories on `PATH`.
    pub path_dirs: Vec<PathBuf>,
    pub exists: &'a dyn Fn(&Path) -> bool,
}

fn first_hit(p: &Preset, env: &DetectEnv) -> Option<PathBuf> {
    for root in &env.roots {
        let mut dirs: Vec<PathBuf> = vec![root.clone()];
        dirs.extend(p.dirs.iter().map(|d| root.join(d)));
        for dir in dirs {
            for exe in p.exes {
                let cand = dir.join(exe);
                if (env.exists)(&cand) {
                    return Some(cand);
                }
            }
        }
    }
    for dir in &env.path_dirs {
        for exe in p.exes {
            let cand = dir.join(exe);
            if (env.exists)(&cand) {
                return Some(cand);
            }
        }
    }
    None
}

pub fn detect_with(env: &DetectEnv) -> Vec<Detected> {
    PRESETS
        .iter()
        .filter_map(|p| {
            first_hit(p, env).map(|exe| Detected {
                preset_id: p.id.into(),
                name: p.name.into(),
                exe,
            })
        })
        .collect()
}

/// Well-known install roots for the current OS, derived from environment variables.
pub fn default_roots() -> Vec<PathBuf> {
    let var = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let mut r: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for k in ["ProgramFiles", "ProgramFiles(x86)"] {
            r.extend(var(k));
        }
        if let Some(l) = var("LOCALAPPDATA") {
            r.push(l.join("Programs"));
            r.push(l);
        }
        if let Some(a) = var("APPDATA") {
            r.push(a);
        }
        if let Some(h) = var("USERPROFILE") {
            r.push(h.join("Emulation"));
            r.push(h.join("Emulators"));
            r.push(h.join("Games"));
            r.push(h.join("Desktop"));
        }
        for drive in ['C', 'D', 'E'] {
            r.push(PathBuf::from(format!("{drive}:/Emulation")));
            r.push(PathBuf::from(format!("{drive}:/Emulators")));
        }
    } else {
        r.push(PathBuf::from("/Applications"));
        r.push(PathBuf::from("/usr/bin"));
        r.push(PathBuf::from("/usr/local/bin"));
        r.push(PathBuf::from("/usr/games"));
        r.push(PathBuf::from("/var/lib/flatpak/exports/bin"));
        if let Some(h) = var("HOME") {
            r.push(h.join("Applications"));
            r.push(h.join(".local/bin"));
            r.push(h.join("Emulation"));
            r.push(h.join("Emulators"));
            r.push(h.join(".local/share/flatpak/exports/bin"));
        }
    }
    r
}

/// Probe the real file system.
pub fn detect_installed() -> Vec<Detected> {
    let path_dirs = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let exists = |p: &Path| p.is_file();
    detect_with(&DetectEnv {
        roots: default_roots(),
        path_dirs,
        exists: &exists,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn finds_in_roots_subdirs_and_path() {
        let files: HashSet<PathBuf> = [
            "/pf/Dolphin-x64/Dolphin.exe",
            "/emu/RetroArch/retroarch.exe",
            "/usr/bin/mgba-qt",
            "/pf/PPSSPP/PPSSPPWindows64.exe",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        let exists = |p: &Path| files.contains(p);
        let env = DetectEnv {
            roots: vec![PathBuf::from("/pf"), PathBuf::from("/emu")],
            path_dirs: vec![PathBuf::from("/usr/bin")],
            exists: &exists,
        };
        let found = detect_with(&env);
        let ids: Vec<_> = found.iter().map(|d| d.preset_id.as_str()).collect();
        assert_eq!(ids, ["retroarch", "dolphin", "ppsspp", "mgba"]);
        assert_eq!(found[1].exe, PathBuf::from("/pf/Dolphin-x64/Dolphin.exe"));
        assert_eq!(found[3].exe, PathBuf::from("/usr/bin/mgba-qt"));
    }

    #[test]
    fn nothing_found_is_empty() {
        let exists = |_: &Path| false;
        let env = DetectEnv {
            roots: vec![PathBuf::from("/x")],
            path_dirs: vec![],
            exists: &exists,
        };
        assert!(detect_with(&env).is_empty());
        assert!(!default_roots().is_empty());
    }
}
