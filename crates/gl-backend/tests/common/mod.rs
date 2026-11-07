//! Fixture builder shared by `tests/e2e.rs` and `examples/seed.rs`: a fake Steam library plus a
//! games folder whose "games" are copies of a tiny system executable.
#![allow(dead_code)]

use std::{
    fs,
    path::{Path, PathBuf},
};

pub struct Fixture {
    pub steam: PathBuf,
    pub games: PathBuf,
}

fn acf(appid: u64, name: &str, dir: &str, flags: u32) -> String {
    format!(
        "\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"name\"\t\t\"{name}\"\n\t\"StateFlags\"\t\t\"{flags}\"\n\t\"installdir\"\t\t\"{dir}\"\n\t\"SizeOnDisk\"\t\t\"123456\"\n}}\n"
    )
}

/// A small executable that exits on its own after about 2s when run with `fake_exe_args()`.
pub fn fake_exe_source() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\Windows\System32\PING.EXE")
    } else {
        PathBuf::from("/bin/sleep")
    }
}

pub fn fake_exe_args() -> &'static str {
    if cfg!(windows) { "-n 3 127.0.0.1" } else { "2" }
}

pub fn build(root: &Path) -> Fixture {
    let steam = root.join("SteamLib");
    let apps = steam.join("steamapps");
    fs::create_dir_all(apps.join("common")).unwrap();
    let lib = steam.to_string_lossy().replace('\\', "\\\\");
    fs::write(
        apps.join("libraryfolders.vdf"),
        format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{lib}\"\n\t}}\n}}\n"),
    )
    .unwrap();
    for (id, name) in [
        (1145360, "Hades"),
        (504230, "Celeste"),
        (620, "Portal 2"),
        (367520, "Hollow Knight"),
    ] {
        fs::write(apps.join(format!("appmanifest_{id}.acf")), acf(id, name, name, 4)).unwrap();
    }
    // Redistributables and half-downloaded apps must not appear.
    fs::write(
        apps.join("appmanifest_228980.acf"),
        acf(228980, "Steamworks Common Redistributables", "r", 4),
    )
    .unwrap();
    fs::write(apps.join("appmanifest_999.acf"), acf(999, "Still Downloading", "d", 1026)).unwrap();

    let games = root.join("Games");
    for name in ["Hades", "Ping Quest", "Tiny Tactics"] {
        let d = games.join(name);
        fs::create_dir_all(&d).unwrap();
        let exe = d.join(format!("{}.exe", name.to_lowercase().replace(' ', "")));
        fs::copy(fake_exe_source(), exe).unwrap();
    }
    Fixture { steam, games }
}
