//! Built-in table of systems: ids, names, ROM extensions, folder-name aliases and IGDB platform ids.

#[derive(Clone, Copy, Debug)]
pub struct System {
    pub id: &'static str,
    pub name: &'static str,
    /// Lower-case extensions without the dot, in preference order (earlier wins for the same stem).
    pub exts: &'static [&'static str],
    /// Normalized folder names (lower-case alphanumerics only) that identify this system.
    pub aliases: &'static [&'static str],
    /// IGDB platform id, 0 when unknown.
    pub igdb: u32,
}

const fn s(
    id: &'static str,
    name: &'static str,
    exts: &'static [&'static str],
    aliases: &'static [&'static str],
    igdb: u32,
) -> System {
    System {
        id,
        name,
        exts,
        aliases,
        igdb,
    }
}

/// Id of the catch-all system whose extensions come from the ROM folder.
pub const OTHER: &str = "other";

pub static SYSTEMS: &[System] = &[
    s(
        "nes",
        "NES",
        &["nes", "fds", "unf", "zip", "7z"],
        &["nes", "famicom", "nintendoentertainmentsystem", "fc"],
        18,
    ),
    s(
        "snes",
        "Super Nintendo",
        &["sfc", "smc", "swc", "fig", "zip", "7z"],
        &["snes", "sfc", "supernintendo", "superfamicom", "supernes"],
        19,
    ),
    s(
        "n64",
        "Nintendo 64",
        &["z64", "n64", "v64", "zip", "7z"],
        &["n64", "nintendo64"],
        4,
    ),
    s(
        "gb",
        "Game Boy",
        &["gb", "sgb", "zip", "7z"],
        &["gb", "gameboy"],
        33,
    ),
    s(
        "gbc",
        "Game Boy Color",
        &["gbc", "zip", "7z"],
        &["gbc", "gameboycolor"],
        22,
    ),
    s(
        "gba",
        "Game Boy Advance",
        &["gba", "zip", "7z"],
        &["gba", "gameboyadvance"],
        24,
    ),
    s(
        "nds",
        "Nintendo DS",
        &["nds", "dsi", "zip", "7z"],
        &["nds", "ds", "nintendods"],
        20,
    ),
    s(
        "3ds",
        "Nintendo 3DS",
        &["3ds", "cia", "cxi", "3dsx", "cci"],
        &["3ds", "n3ds", "nintendo3ds"],
        37,
    ),
    s(
        "gamecube",
        "GameCube",
        &["rvz", "gcz", "ciso", "iso", "gcm", "tgc", "dol", "elf"],
        &["gc", "gamecube", "ngc", "nintendogamecube"],
        21,
    ),
    s(
        "wii",
        "Wii",
        &["rvz", "wbfs", "wia", "iso", "wad", "ciso", "dol"],
        &["wii", "nintendowii"],
        5,
    ),
    s(
        "wiiu",
        "Wii U",
        &["wua", "wux", "wud", "rpx", "wup"],
        &["wiiu", "nintendowiiu"],
        41,
    ),
    s(
        "switch",
        "Switch",
        &["nsp", "xci", "nca", "nro", "nso", "nsz", "xcz"],
        &["switch", "nsw", "nintendoswitch"],
        130,
    ),
    s(
        "mastersystem",
        "Master System",
        &["sms", "zip", "7z"],
        &["mastersystem", "sms", "segamastersystem"],
        64,
    ),
    s(
        "genesis",
        "Genesis / Mega Drive",
        &["md", "gen", "smd", "zip", "7z"],
        &["genesis", "megadrive", "md", "segagenesis", "segamegadrive"],
        29,
    ),
    s(
        "segacd",
        "Sega CD",
        &["chd", "cue", "iso", "bin"],
        &["segacd", "megacd"],
        78,
    ),
    s(
        "saturn",
        "Sega Saturn",
        &["chd", "cue", "mdf", "ccd", "iso"],
        &["saturn", "segasaturn"],
        32,
    ),
    s(
        "dreamcast",
        "Dreamcast",
        &["gdi", "cdi", "chd", "cue"],
        &["dreamcast", "dc", "segadreamcast"],
        23,
    ),
    s(
        "psx",
        "PlayStation",
        &["m3u", "pbp", "chd", "cue", "ccd", "img", "iso", "bin"],
        &[
            "psx",
            "ps1",
            "psone",
            "playstation",
            "playstation1",
            "sonyplaystation",
        ],
        7,
    ),
    s(
        "ps2",
        "PlayStation 2",
        &["chd", "cso", "zso", "gz", "iso", "cue", "bin"],
        &["ps2", "playstation2", "sonyplaystation2"],
        8,
    ),
    s(
        "ps3",
        "PlayStation 3",
        &["iso", "elf", "self", "pkg"],
        &["ps3", "playstation3", "sonyplaystation3"],
        9,
    ),
    s(
        "psp",
        "PSP",
        &["cso", "pbp", "chd", "iso"],
        &["psp", "playstationportable"],
        38,
    ),
    s(
        "vita",
        "PS Vita",
        &["vpk", "zip"],
        &["vita", "psvita", "playstationvita"],
        46,
    ),
    s(
        "xbox",
        "Xbox",
        &["xiso", "iso"],
        &["xbox", "originalxbox"],
        11,
    ),
    s(
        "x360",
        "Xbox 360",
        &["xex", "iso", "god"],
        &["xbox360", "x360"],
        12,
    ),
    s(
        "pce",
        "PC Engine",
        &["pce", "sgx", "chd", "cue", "zip", "7z"],
        &["pce", "pcengine", "turbografx", "turbografx16", "tg16"],
        86,
    ),
    s(
        "atari2600",
        "Atari 2600",
        &["a26", "bin", "zip", "7z"],
        &["atari2600", "a2600"],
        59,
    ),
    s(
        "arcade",
        "Arcade (MAME)",
        &["zip", "7z", "chd"],
        &["arcade", "mame", "fba", "fbneo", "neogeo"],
        52,
    ),
    s(OTHER, "Other / custom", &[], &["other", "custom"], 0),
];

pub fn system(id: &str) -> Option<&'static System> {
    SYSTEMS.iter().find(|s| s.id == id)
}

pub fn system_name(id: &str) -> String {
    system(id)
        .map(|s| s.name.to_string())
        .unwrap_or_else(|| id.to_string())
}

/// Lower-case alphanumerics only, for alias comparison.
pub fn norm_name(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// System whose alias equals this folder name.
pub fn system_for_folder_name(name: &str) -> Option<&'static System> {
    let n = norm_name(name);
    if n.is_empty() {
        return None;
    }
    SYSTEMS
        .iter()
        .find(|s| s.id != OTHER && s.aliases.contains(&n.as_str()))
}

/// The system an extension belongs to when exactly one system lists it.
pub fn system_for_unique_ext(ext: &str) -> Option<&'static System> {
    let mut it = SYSTEMS.iter().filter(|s| s.exts.contains(&ext));
    let first = it.next()?;
    it.next().is_none().then_some(first)
}

/// Pick a system for a ROM found under an `auto` folder. `path_names` are the folder names from the
/// scan root (inclusive) down to the file's directory; deeper names win.
pub fn detect_system(ext: &str, path_names: &[String]) -> Option<&'static System> {
    for n in path_names.iter().rev() {
        if let Some(s) = system_for_folder_name(n)
            && s.exts.contains(&ext)
        {
            return Some(s);
        }
    }
    system_for_unique_ext(ext)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_unique_and_exts_lowercase() {
        let mut seen = std::collections::HashSet::new();
        for s in SYSTEMS {
            assert!(seen.insert(s.id));
            assert!(
                s.exts
                    .iter()
                    .all(|e| *e == e.to_lowercase() && !e.starts_with('.'))
            );
            assert!(s.aliases.iter().all(|a| *a == norm_name(a)));
        }
    }

    #[test]
    fn aliases_do_not_collide() {
        let mut seen = std::collections::HashMap::new();
        for s in SYSTEMS {
            for a in s.aliases {
                assert!(seen.insert(*a, s.id).is_none(), "alias {a}");
            }
        }
    }

    #[test]
    fn folder_and_ext_detection() {
        assert_eq!(system_for_folder_name("Super Nintendo").unwrap().id, "snes");
        assert_eq!(system_for_folder_name("PlayStation 2").unwrap().id, "ps2");
        assert_eq!(system_for_folder_name("PS2").unwrap().id, "ps2");
        assert!(system_for_folder_name("misc").is_none());
        assert_eq!(system_for_unique_ext("sfc").unwrap().id, "snes");
        assert_eq!(system_for_unique_ext("nsp").unwrap().id, "switch");
        assert!(system_for_unique_ext("iso").is_none());
        assert!(system_for_unique_ext("zip").is_none());
    }

    #[test]
    fn ambiguous_ext_uses_folder() {
        let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            detect_system("iso", &p(&["Roms", "PS2"])).unwrap().id,
            "ps2"
        );
        assert_eq!(
            detect_system("iso", &p(&["Roms", "GameCube", "Extras"]))
                .unwrap()
                .id,
            "gamecube"
        );
        assert!(detect_system("iso", &p(&["Roms"])).is_none());
        // A folder alias for a system that cannot have this extension is ignored.
        assert_eq!(
            detect_system("sfc", &p(&["Roms", "PS2"])).unwrap().id,
            "snes"
        );
        assert_eq!(detect_system("gba", &[]).unwrap().id, "gba");
    }
}
