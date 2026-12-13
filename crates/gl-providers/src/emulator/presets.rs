//! Presets for common emulators: defaults only. The user still supplies (or detection finds) the exe.

#[derive(Clone, Copy, Debug)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    /// Candidate executable names / relative paths across OSes, most likely first.
    pub exes: &'static [&'static str],
    /// Folder names installs commonly use (checked under each search root).
    pub dirs: &'static [&'static str],
    pub args: &'static str,
    pub systems: &'static [&'static str],
    /// Default libretro core per system (RetroArch only).
    pub cores: &'static [(&'static str, &'static str)],
    pub note: &'static str,
}

const RA_CORES: &[(&str, &str)] = &[
    ("nes", "mesen_libretro"),
    ("snes", "snes9x_libretro"),
    ("n64", "mupen64plus_next_libretro"),
    ("gb", "gambatte_libretro"),
    ("gbc", "gambatte_libretro"),
    ("gba", "mgba_libretro"),
    ("nds", "melonds_libretro"),
    ("mastersystem", "genesis_plus_gx_libretro"),
    ("genesis", "genesis_plus_gx_libretro"),
    ("segacd", "genesis_plus_gx_libretro"),
    ("saturn", "mednafen_saturn_libretro"),
    ("dreamcast", "flycast_libretro"),
    ("psx", "swanstation_libretro"),
    ("psp", "ppsspp_libretro"),
    ("pce", "mednafen_pce_libretro"),
    ("atari2600", "stella_libretro"),
    ("arcade", "fbneo_libretro"),
];

const YUZU_SYSTEMS: &[&str] = &["switch"];

pub static PRESETS: &[Preset] = &[
    Preset {
        id: "retroarch",
        name: "RetroArch",
        exes: &[
            "retroarch.exe",
            "retroarch",
            "RetroArch.app/Contents/MacOS/RetroArch",
        ],
        dirs: &["RetroArch", "RetroArch-Win64", "retroarch"],
        args: "-f -L \"{core}\" \"{rom}\"",
        systems: &[
            "nes",
            "snes",
            "n64",
            "gb",
            "gbc",
            "gba",
            "nds",
            "mastersystem",
            "genesis",
            "segacd",
            "saturn",
            "dreamcast",
            "psx",
            "psp",
            "pce",
            "atari2600",
            "arcade",
        ],
        cores: RA_CORES,
        note: "One program, many systems. Each system needs a core (a libretro plugin) installed from RetroArch's Online Updater.",
    },
    Preset {
        id: "dolphin",
        name: "Dolphin",
        exes: &[
            "Dolphin.exe",
            "dolphin-emu",
            "Dolphin.app/Contents/MacOS/Dolphin",
        ],
        dirs: &["Dolphin", "Dolphin-x64", "Dolphin Emulator"],
        args: "-b -e \"{rom}\"",
        systems: &["gamecube", "wii"],
        cores: &[],
        note: "-b hides the Dolphin window so only the game shows.",
    },
    Preset {
        id: "pcsx2",
        name: "PCSX2",
        exes: &[
            "pcsx2-qt.exe",
            "pcsx2-qt",
            "PCSX2.exe",
            "PCSX2.app/Contents/MacOS/PCSX2",
        ],
        dirs: &["PCSX2", "pcsx2"],
        args: "-batch -- \"{rom}\"",
        systems: &["ps2"],
        cores: &[],
        note: "Needs a PS2 BIOS dumped from your own console.",
    },
    Preset {
        id: "rpcs3",
        name: "RPCS3",
        exes: &["rpcs3.exe", "rpcs3", "RPCS3.app/Contents/MacOS/rpcs3"],
        dirs: &["RPCS3", "rpcs3"],
        args: "--no-gui \"{rom}\"",
        systems: &["ps3"],
        cores: &[],
        note: "Needs PS3 firmware installed once from within RPCS3.",
    },
    Preset {
        id: "cemu",
        name: "Cemu",
        exes: &["Cemu.exe", "Cemu", "cemu"],
        dirs: &["Cemu", "cemu"],
        args: "-f -g \"{rom}\"",
        systems: &["wiiu"],
        cores: &[],
        note: "Run Cemu once first so it can create its settings and keys.",
    },
    Preset {
        id: "ryujinx",
        name: "Ryujinx",
        exes: &[
            "Ryujinx.exe",
            "Ryujinx",
            "ryujinx",
            "Ryujinx.app/Contents/MacOS/Ryujinx",
        ],
        dirs: &["Ryujinx", "ryujinx"],
        args: "\"{rom}\"",
        systems: YUZU_SYSTEMS,
        cores: &[],
        note: "Needs prod.keys and firmware from your own console.",
    },
    Preset {
        id: "yuzu",
        name: "yuzu",
        exes: &["yuzu.exe", "yuzu"],
        dirs: &["yuzu", "yuzu-windows-msvc"],
        args: "-f -g \"{rom}\"",
        systems: YUZU_SYSTEMS,
        cores: &[],
        note: "The original project is discontinued; forks below use the same arguments.",
    },
    Preset {
        id: "suyu",
        name: "Suyu",
        exes: &["suyu.exe", "suyu"],
        dirs: &["suyu"],
        args: "-f -g \"{rom}\"",
        systems: YUZU_SYSTEMS,
        cores: &[],
        note: "A yuzu fork.",
    },
    Preset {
        id: "citron",
        name: "Citron",
        exes: &["citron.exe", "citron"],
        dirs: &["citron"],
        args: "-f -g \"{rom}\"",
        systems: YUZU_SYSTEMS,
        cores: &[],
        note: "A yuzu fork.",
    },
    Preset {
        id: "sudachi",
        name: "Sudachi",
        exes: &["sudachi.exe", "sudachi"],
        dirs: &["sudachi"],
        args: "-f -g \"{rom}\"",
        systems: YUZU_SYSTEMS,
        cores: &[],
        note: "A yuzu fork.",
    },
    Preset {
        id: "azahar",
        name: "Azahar",
        exes: &["azahar.exe", "azahar", "Azahar.app/Contents/MacOS/azahar"],
        dirs: &["Azahar", "azahar"],
        args: "\"{rom}\"",
        systems: &["3ds"],
        cores: &[],
        note: "Citra successor. Citra and Lime3DS use the same arguments.",
    },
    Preset {
        id: "citra",
        name: "Citra",
        exes: &["citra-qt.exe", "citra", "citra-qt"],
        dirs: &["Citra", "citra"],
        args: "\"{rom}\"",
        systems: &["3ds"],
        cores: &[],
        note: "Discontinued; Azahar is the maintained successor.",
    },
    Preset {
        id: "lime3ds",
        name: "Lime3DS",
        exes: &["lime3ds-gui.exe", "lime3ds", "lime3ds-gui"],
        dirs: &["Lime3DS", "lime3ds"],
        args: "\"{rom}\"",
        systems: &["3ds"],
        cores: &[],
        note: "Citra fork.",
    },
    Preset {
        id: "duckstation",
        name: "DuckStation",
        exes: &[
            "duckstation-qt-x64-ReleaseLTCG.exe",
            "duckstation-qt.exe",
            "duckstation-qt",
            "DuckStation.app/Contents/MacOS/DuckStation",
        ],
        dirs: &["DuckStation", "duckstation"],
        args: "-batch -- \"{rom}\"",
        systems: &["psx"],
        cores: &[],
        note: "Needs a PlayStation BIOS dumped from your own console.",
    },
    Preset {
        id: "ppsspp",
        name: "PPSSPP",
        exes: &[
            "PPSSPPWindows64.exe",
            "PPSSPPSDL",
            "PPSSPPWindows.exe",
            "ppsspp",
            "PPSSPP.app/Contents/MacOS/PPSSPPSDL",
        ],
        dirs: &["PPSSPP", "ppsspp"],
        args: "\"{rom}\"",
        systems: &["psp"],
        cores: &[],
        note: "No BIOS needed.",
    },
    Preset {
        id: "mgba",
        name: "mGBA",
        exes: &["mGBA.exe", "mgba-qt", "mGBA.app/Contents/MacOS/mGBA"],
        dirs: &["mGBA", "mgba"],
        args: "-f \"{rom}\"",
        systems: &["gba", "gbc", "gb"],
        cores: &[],
        note: "-f starts fullscreen.",
    },
    Preset {
        id: "melonds",
        name: "melonDS",
        exes: &[
            "melonDS.exe",
            "melonDS",
            "melonDS.app/Contents/MacOS/melonDS",
        ],
        dirs: &["melonDS", "melonds"],
        args: "\"{rom}\"",
        systems: &["nds"],
        cores: &[],
        note: "Works without BIOS files, but is more accurate with them.",
    },
    Preset {
        id: "snes9x",
        name: "Snes9x",
        exes: &["snes9x-x64.exe", "snes9x.exe", "snes9x", "snes9x-gtk"],
        dirs: &["Snes9x", "snes9x"],
        args: "\"{rom}\"",
        systems: &["snes"],
        cores: &[],
        note: "",
    },
    Preset {
        id: "mesen",
        name: "Mesen",
        exes: &["Mesen.exe", "Mesen", "mesen"],
        dirs: &["Mesen", "mesen"],
        args: "\"{rom}\"",
        systems: &["nes", "snes", "gb", "gbc", "gba", "pce"],
        cores: &[],
        note: "Mesen 2 runs NES, SNES, Game Boy and PC Engine games.",
    },
    Preset {
        id: "mupen64plus",
        name: "Project64",
        exes: &["Project64.exe", "mupen64plus"],
        dirs: &["Project64", "Project64 3.0", "mupen64plus"],
        args: "\"{rom}\"",
        systems: &["n64"],
        cores: &[],
        note: "",
    },
    Preset {
        id: "flycast",
        name: "Flycast",
        exes: &[
            "flycast.exe",
            "flycast",
            "Flycast.app/Contents/MacOS/Flycast",
        ],
        dirs: &["Flycast", "flycast"],
        args: "\"{rom}\"",
        systems: &["dreamcast", "arcade"],
        cores: &[],
        note: "",
    },
    Preset {
        id: "xemu",
        name: "xemu",
        exes: &["xemu.exe", "xemu", "xemu.app/Contents/MacOS/xemu"],
        dirs: &["xemu"],
        args: "-dvd_path \"{rom}\"",
        systems: &["xbox"],
        cores: &[],
        note: "Needs Xbox BIOS and hard disk image set up in xemu.",
    },
    Preset {
        id: "xenia",
        name: "Xenia",
        exes: &["xenia.exe", "xenia_canary.exe"],
        dirs: &["Xenia", "xenia", "xenia_canary"],
        args: "\"{rom}\"",
        systems: &["x360"],
        cores: &[],
        note: "Windows only.",
    },
    Preset {
        id: "vita3k",
        name: "Vita3K",
        exes: &["Vita3K.exe", "Vita3K", "vita3k"],
        dirs: &["Vita3K", "vita3k"],
        args: "-r \"{rom}\"",
        systems: &["vita"],
        cores: &[],
        note: "Expects an installed title id; for .vpk files install them in Vita3K first.",
    },
];

pub fn presets() -> &'static [Preset] {
    PRESETS
}

pub fn preset(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

#[cfg(test)]
mod tests {
    use super::super::systems::system;
    use super::*;

    #[test]
    fn presets_are_well_formed() {
        let mut seen = std::collections::HashSet::new();
        for p in PRESETS {
            assert!(seen.insert(p.id), "{}", p.id);
            assert!(!p.exes.is_empty() && !p.systems.is_empty() && !p.args.is_empty());
            for s in p.systems {
                assert!(system(s).is_some(), "{} -> {s}", p.id);
            }
            for (s, _) in p.cores {
                assert!(p.systems.contains(s), "{} core for unlisted {s}", p.id);
            }
            assert!(p.args.contains("{rom}"), "{}", p.id);
        }
        assert!(PRESETS.len() >= 20);
    }

    #[test]
    fn retroarch_has_a_core_for_each_system() {
        let ra = preset("retroarch").unwrap();
        for s in ra.systems {
            assert!(ra.cores.iter().any(|(k, _)| k == s), "{s}");
        }
    }
}
