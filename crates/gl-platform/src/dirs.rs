use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppDirs {
    pub data: PathBuf,
    pub config: PathBuf,
    pub cache: PathBuf,
}

impl AppDirs {
    /// Platform default locations for the app.
    pub fn system(app: &str) -> Option<Self> {
        let d = directories::ProjectDirs::from("", "", app)?;
        Some(Self {
            data: d.data_dir().to_path_buf(),
            config: d.config_dir().to_path_buf(),
            cache: d.cache_dir().to_path_buf(),
        })
    }

    /// Everything under one root (tests, portable mode).
    pub fn rooted(root: impl AsRef<Path>) -> Self {
        let r = root.as_ref();
        Self {
            data: r.join("data"),
            config: r.join("config"),
            cache: r.join("cache"),
        }
    }

    pub fn profile_dir(&self, profile: &str) -> PathBuf {
        self.data.join("profiles").join(profile)
    }

    /// Rotating log files (see `gl-log`).
    pub fn logs(&self) -> PathBuf {
        self.data.join("logs")
    }

    pub fn ensure(&self) -> std::io::Result<()> {
        for d in [&self.data, &self.config, &self.cache] {
            std::fs::create_dir_all(d)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooted_and_ensure() {
        let t = tempfile::tempdir().unwrap();
        let d = AppDirs::rooted(t.path());
        d.ensure().unwrap();
        assert!(d.cache.is_dir() && d.config.is_dir() && d.data.is_dir());
        assert!(d.profile_dir("kev").ends_with("kev"));
    }

    #[test]
    fn system_dirs_resolve() {
        let d = AppDirs::system("gl-test").unwrap();
        assert!(d.data.to_string_lossy().contains("gl-test"));
    }
}
