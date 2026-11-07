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
