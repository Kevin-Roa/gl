//! Provider implementations for the game launcher.

pub mod emulator;
pub mod epic;
pub mod gog;
pub mod itch;
pub mod legendary;
pub mod link;
pub mod registry;
pub mod scanner;
pub(crate) mod sqlite;
pub mod steam;
pub mod vdf;
pub mod xbox;

pub use emulator::{EMU_ID, EmuConfig, Emulator, EmulatorProvider, RomFolder};
pub use epic::{EpicProvider, LegendaryRunner, ProcessRunner, RunOutput};
pub use gog::{GOG_ID, GogProvider};
pub use itch::{ITCH_ID, ItchProvider};
pub use registry::{ManualProvider, ProviderRegistry, default_registry};
pub use scanner::scan_for_executables;
pub use steam::{RunningAppReader, SteamProvider};
pub use xbox::{XBOX_ID, XboxProvider};

/// Host operating system, injectable so per-OS default paths are testable from any host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HostOs {
    Windows,
    MacOs,
    Linux,
}

impl HostOs {
    pub(crate) fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }
}

/// Strip control characters and bound length for strings that came from untrusted sources.
pub(crate) fn sanitize_text(s: &str, max_chars: usize) -> String {
    let cleaned: String = s
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect();
    cleaned.trim().to_string()
}
