//! OS integration behind small, mockable interfaces.

pub mod autostart;
pub mod dirs;
pub mod display;
pub mod power;
pub mod process;

pub use dirs::AppDirs;
pub use display::{DisplayMode, display_hint};
pub use power::{PowerSource, PowerState, SystemPower};
pub use process::{GameProcess, SpawnSpec, spawn_game};

/// Open a URI (or path) with the system handler, e.g. `steam://rungameid/220`.
pub fn open_uri(uri: &str) -> gl_core::Result<()> {
    open::that_detached(uri).map_err(|e| gl_core::Error::Io(e.to_string()))
}
