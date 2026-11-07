//! Heuristic discovery of game executables in user folders.

use gl_core::{DiscoveredGame, LaunchSpec, ProviderId};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const MAX_ENTRIES_PER_GAME: usize = 20_000;

const SKIP_NAME_PREFIXES: &[&str] = &[
    "unins",
    "uninstall",
    "setup",
    "install",
    "vc_redist",
    "vcredist",
    "dxsetup",
    "dotnet",
    "ndp",
    "oalinst",
    "ue4prereq",
    "uereq",
    "ueprereq",
    "unitycrashhandler",
    "crashreport",
    "crashpad",
    "crashhandler",
    "notification_helper",
    "dxwebsetup",
    "directx",
    "physx",
    "update",
    "patch",
    "cefsubprocess",
    "createdump",
    "7z",
    "python",
    "vulkan",
];

const SKIP_DIRS: &[&str] = &[
    "_redist",
    "redist",
    "redistributable",
    "redistributables",
    "_commonredist",
    "commonredist",
    "__installer",
    "installer",
    "directx",
    "dotnet",
    "vcredist",
    "support",
    "crashhandler",
    "_isdone",
    ".git",
    "node_modules",
];

pub(crate) fn is_skipped_exe(name: &str) -> bool {
    let lower = name.to_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    SKIP_NAME_PREFIXES.iter().any(|p| stem.starts_with(p))
}

fn is_skipped_dir(name: &str) -> bool {
    let lower = name.to_lowercase();
    SKIP_DIRS.iter().any(|d| lower == *d)
}

pub(crate) fn find_best_exe(root: &Path, max_depth: usize) -> Option<(PathBuf, u64)> {
    let mut best: Option<(PathBuf, u64)> = None;
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            visited += 1;
            if visited > MAX_ENTRIES_PER_GAME {
                return best;
            }
            let Ok(ft) = entry.file_type() else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            if ft.is_dir() {
                if depth < max_depth && !is_skipped_dir(&name) {
                    stack.push((entry.path(), depth + 1));
                }
            } else if ft.is_file()
                && name.to_lowercase().ends_with(".exe")
                && !is_skipped_exe(&name)
            {
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                let better = match &best {
                    None => true,
                    Some((p, s)) => size > *s || (size == *s && entry.path() < *p),
                };
                if better {
                    best = Some((entry.path(), size));
                }
            }
        }
    }
    best
}

/// Each immediate subfolder of every `dirs` entry is treated as one game; the largest plausible `.exe`
/// within `max_depth` levels below it becomes the launch target. Symlinks are not followed.
pub fn scan_for_executables(dirs: &[PathBuf], max_depth: usize) -> Vec<DiscoveredGame> {
    let mut found: BTreeMap<PathBuf, DiscoveredGame> = BTreeMap::new();
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in rd.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let folder = entry.path();
            let fname = entry.file_name().to_string_lossy().into_owned();
            if is_skipped_dir(&fname) || fname.starts_with('.') {
                continue;
            }
            let Some((exe, size)) = find_best_exe(&folder, max_depth) else {
                continue;
            };
            let game = DiscoveredGame {
                external_id: exe.to_string_lossy().into_owned(),
                title: fname,
                install_path: Some(folder.clone()),
                installed: true,
                launch: LaunchSpec::Exe {
                    cwd: exe.parent().map(Path::to_path_buf),
                    path: exe,
                    args: Vec::new(),
                    env: BTreeMap::new(),
                },
                playtime_secs: None,
                last_played: None,
                size_bytes: Some(size),
                art_url: None,
                xrefs: vec![(
                    ProviderId::MANUAL.to_string(),
                    folder.to_string_lossy().into_owned(),
                )],
            };
            found.entry(folder).or_insert(game);
        }
    }
    found.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(p: &Path, bytes: usize) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, vec![0u8; bytes]).unwrap();
    }

    #[test]
    fn picks_largest_exe_and_skips_helpers() {
        let tmp = tempfile::tempdir().unwrap();
        let g = tmp.path().join("Cool Game");
        write(&g.join("unins000.exe"), 5000);
        write(&g.join("Game.exe"), 100);
        write(&g.join("bin/CoolGame-Win64.exe"), 900);
        write(&g.join("_redist/vcredist_x64.exe"), 9000);
        write(&g.join("UnityCrashHandler64.exe"), 4000);
        write(&g.join("readme.txt"), 99999);
        let games = scan_for_executables(&[tmp.path().to_path_buf()], 3);
        assert_eq!(games.len(), 1);
        let game = &games[0];
        assert_eq!(game.title, "Cool Game");
        assert_eq!(game.size_bytes, Some(900));
        match &game.launch {
            LaunchSpec::Exe {
                path, cwd, args, ..
            } => {
                assert_eq!(path, &g.join("bin/CoolGame-Win64.exe"));
                assert_eq!(cwd.as_deref(), Some(g.join("bin").as_path()));
                assert!(args.is_empty());
            }
            other => panic!("unexpected launch {other:?}"),
        }
    }

    #[test]
    fn respects_depth_and_ignores_empty_folders() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join("Deep/a/b/c/game.exe"), 10);
        write(&tmp.path().join("Shallow/game.exe"), 10);
        write(&tmp.path().join("OnlySetup/setup.exe"), 10);
        fs::create_dir_all(tmp.path().join("Empty")).unwrap();
        fs::write(tmp.path().join("loose.exe"), "x").unwrap();
        let titles: Vec<_> = scan_for_executables(&[tmp.path().to_path_buf()], 1)
            .into_iter()
            .map(|g| g.title)
            .collect();
        assert_eq!(titles, ["Shallow"]);
        let titles: Vec<_> = scan_for_executables(&[tmp.path().to_path_buf()], 4)
            .into_iter()
            .map(|g| g.title)
            .collect();
        assert_eq!(titles, ["Deep", "Shallow"]);
    }

    #[test]
    fn missing_dirs_are_ignored() {
        assert!(scan_for_executables(&[PathBuf::from("/no/such/dir/at/all")], 2).is_empty());
    }
}
