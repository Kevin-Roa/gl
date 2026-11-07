//! Launch-at-login. `name` is the registry value / entry name; `command` the full command line.

use gl_core::Result;

#[cfg(windows)]
mod imp {
    use super::*;
    use winreg::{RegKey, enums::*};
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    pub fn get(name: &str) -> Result<Option<String>> {
        let k = RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN)?;
        match k.get_value::<String, _>(name) {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn set(name: &str, command: Option<&str>) -> Result<()> {
        let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN)?;
        match command {
            Some(c) => k.set_value(name, &c)?,
            None => match k.delete_value(name) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            },
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn get(_: &str) -> Result<Option<String>> {
        Err(gl_core::Error::Unsupported("autostart".into()))
    }
    pub fn set(_: &str, _: Option<&str>) -> Result<()> {
        Err(gl_core::Error::Unsupported("autostart".into()))
    }
}

/// The registered command line, if autostart is enabled.
pub fn get(name: &str) -> Result<Option<String>> {
    imp::get(name)
}

pub fn is_enabled(name: &str) -> Result<bool> {
    get(name).map(|v| v.is_some())
}

/// `Some(command)` enables, `None` disables.
pub fn set(name: &str, command: Option<&str>) -> Result<()> {
    imp::set(name, command)
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn roundtrip() {
        let n = "gl-platform-test-entry";
        super::set(n, Some("C:\\x\\gl.exe --tray")).unwrap();
        assert_eq!(
            super::get(n).unwrap().as_deref(),
            Some("C:\\x\\gl.exe --tray")
        );
        super::set(n, None).unwrap();
        assert!(!super::is_enabled(n).unwrap());
        super::set(n, None).unwrap();
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    #[test]
    fn unsupported() {
        assert!(matches!(
            super::set("x", None),
            Err(gl_core::Error::Unsupported(_))
        ));
    }
}
