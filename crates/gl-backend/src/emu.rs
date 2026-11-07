//! Emulator glue: config loading, launch resolution at play time, metadata platform hints.

use crate::Ctx;
use gl_core::{ProviderId, Result, Source};
use gl_metadata::PlatformId;
use gl_providers::{EMU_ID, EmuConfig, emulator};

/// Emulator config from the profile settings (new key, else the legacy profiles array).
pub(crate) fn load_config(ctx: &Ctx) -> Result<EmuConfig> {
    EmuConfig::from_settings(&|k| ctx.setting(k))
}

/// Metadata lookup hint: the IGDB platform of an emulator ROM, so "Mario Kart" finds the right system.
pub(crate) fn platform_hint(s: &Source) -> Option<PlatformId> {
    if s.provider.as_str() != EMU_ID {
        return None;
    }
    let sys = emulator::systems::system(emulator::system_of(&s.external_id))?;
    (sys.igdb != 0).then(|| PlatformId { provider: "igdb_platform".into(), id: sys.igdb.to_string() })
}

/// Re-resolve an emulator source's command from the current config so per-game overrides and changed
/// defaults apply without a rescan. Other providers are untouched.
pub(crate) fn refresh_launch(ctx: &Ctx, src: &mut Source, title: &str) -> Result<()> {
    if src.provider != ProviderId::new(EMU_ID) {
        return Ok(());
    }
    let rom = src.install_path.clone().ok_or_else(|| gl_core::Error::NotFound("ROM path".into()))?;
    if !rom.exists() {
        return Err(gl_core::Error::NotFound(format!("ROM file is missing: {}", rom.display())));
    }
    src.launch = load_config(ctx)?.resolve_launch(&src.external_id, &rom, title)?;
    Ok(())
}

/// Directory name of a system on thumbnails.libretro.com (None for unknown / custom systems).
pub(crate) fn libretro_dir(system: &str) -> Option<&'static str> {
    Some(match system {
        "nes" => "Nintendo - Nintendo Entertainment System",
        "snes" => "Nintendo - Super Nintendo Entertainment System",
        "n64" => "Nintendo - Nintendo 64",
        "gb" => "Nintendo - Game Boy",
        "gbc" => "Nintendo - Game Boy Color",
        "gba" => "Nintendo - Game Boy Advance",
        "nds" => "Nintendo - Nintendo DS",
        "3ds" => "Nintendo - Nintendo 3DS",
        "gamecube" => "Nintendo - GameCube",
        "wii" => "Nintendo - Wii",
        "wiiu" => "Nintendo - Wii U",
        "mastersystem" => "Sega - Master System - Mark III",
        "genesis" => "Sega - Mega Drive - Genesis",
        "segacd" => "Sega - Mega-CD - Sega CD",
        "saturn" => "Sega - Saturn",
        "dreamcast" => "Sega - Dreamcast",
        "psx" => "Sony - PlayStation",
        "ps2" => "Sony - PlayStation 2",
        "ps3" => "Sony - PlayStation 3",
        "psp" => "Sony - PlayStation Portable",
        "vita" => "Sony - PlayStation Vita",
        "xbox" => "Microsoft - Xbox",
        "x360" => "Microsoft - Xbox 360",
        "pce" => "NEC - PC Engine - TurboGrafx 16",
        "atari2600" => "Atari - 2600",
        "arcade" => "MAME",
        _ => return None,
    })
}

/// libretro-thumbnails file names replace these characters with `_`.
fn libretro_name(s: &str) -> String {
    s.chars().map(|c| if "&*/:`<>?\\|\"".contains(c) { '_' } else { c }).collect()
}

/// libretro-thumbnails URLs for an emulator ROM: the ROM's own file name first (No-Intro names
/// match exactly), then the cleaned title. Boxart for covers, title screens / snaps for heroes.
pub(crate) fn libretro_art_urls(sources: &[Source], title: &str, hero: bool) -> Vec<(String, String)> {
    let dirs: &[&str] = if hero { &["Named_Titles", "Named_Snaps"] } else { &["Named_Boxarts", "Named_Titles"] };
    let mut out: Vec<(String, String)> = Vec::new();
    for s in sources.iter().filter(|s| s.provider.as_str() == EMU_ID) {
        let Some(sys) = libretro_dir(emulator::system_of(&s.external_id)) else { continue };
        let stem = s.install_path.as_ref().and_then(|p| p.file_stem()).map(|n| n.to_string_lossy().into_owned());
        let names: Vec<String> = stem.into_iter().chain(std::iter::once(title.to_string())).filter(|n| !n.is_empty()).collect();
        for dir in dirs {
            for n in &names {
                let url = format!("https://thumbnails.libretro.com/{}/{dir}/{}.png", sys.replace(' ', "%20"), libretro_name(n).replace(' ', "%20"));
                if !out.iter().any(|(u, _)| *u == url) {
                    out.push((url, format!("libretro {}", dir.trim_start_matches("Named_"))));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod libretro_tests {
    use super::*;

    #[test]
    fn names_are_sanitised_and_mapped() {
        assert_eq!(libretro_name("Sonic & Knuckles: 3"), "Sonic _ Knuckles_ 3");
        assert_eq!(libretro_dir("snes"), Some("Nintendo - Super Nintendo Entertainment System"));
        assert_eq!(libretro_dir("other"), None);
    }
}
