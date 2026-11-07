#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DisplayMode {
    #[default]
    Desktop,
    Handheld,
    Tv,
}

impl DisplayMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "desktop" => Some(Self::Desktop),
            "handheld" => Some(Self::Handheld),
            "tv" => Some(Self::Tv),
            _ => None,
        }
    }
}

const HANDHELD_MODELS: &[&str] = &[
    "rog ally",
    "legion go",
    "steam deck",
    "jupiter",
    "galileo",
    "msi claw",
    "onexplayer",
    "ayaneo",
    "gpd win",
];

pub(crate) fn classify_product(name: &str) -> DisplayMode {
    let n = name.to_ascii_lowercase();
    if HANDHELD_MODELS.iter().any(|m| n.contains(m)) {
        DisplayMode::Handheld
    } else {
        DisplayMode::Desktop
    }
}

/// Best-effort guess. `GL_DISPLAY_MODE` overrides; otherwise hardware model heuristics.
pub fn display_hint() -> DisplayMode {
    if let Some(m) = std::env::var("GL_DISPLAY_MODE")
        .ok()
        .and_then(|v| DisplayMode::parse(&v))
    {
        return m;
    }
    if std::env::var_os("SteamDeck").is_some() {
        return DisplayMode::Handheld;
    }
    product_name()
        .map(|n| classify_product(&n))
        .unwrap_or_default()
}

#[cfg(windows)]
fn product_name() -> Option<String> {
    use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
    let k = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"HARDWARE\DESCRIPTION\System\BIOS")
        .ok()?;
    k.get_value("SystemProductName").ok()
}

#[cfg(target_os = "linux")]
fn product_name() -> Option<String> {
    std::fs::read_to_string("/sys/devices/virtual/dmi/id/product_name").ok()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn product_name() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify() {
        assert_eq!(classify_product("ROG Ally RC71L"), DisplayMode::Handheld);
        assert_eq!(classify_product("Jupiter"), DisplayMode::Handheld);
        assert_eq!(classify_product("MS-7C94"), DisplayMode::Desktop);
    }

    #[test]
    fn parse_modes() {
        assert_eq!(DisplayMode::parse(" TV "), Some(DisplayMode::Tv));
        assert_eq!(DisplayMode::parse("x"), None);
    }
}
