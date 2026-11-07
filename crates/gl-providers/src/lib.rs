//! Provider implementations for the game launcher.

pub mod epic;
pub mod registry;
pub mod scanner;
pub mod steam;
pub mod vdf;

pub use epic::{EpicProvider, LegendaryRunner, ProcessRunner, RunOutput};
pub use registry::{ManualProvider, ProviderRegistry, default_registry};
pub use scanner::scan_for_executables;
pub use steam::{RunningAppReader, SteamProvider};

/// Strip control characters and bound length for strings that came from untrusted sources.
pub(crate) fn sanitize_text(s: &str, max_chars: usize) -> String {
    let cleaned: String = s
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect();
    cleaned.trim().to_string()
}
