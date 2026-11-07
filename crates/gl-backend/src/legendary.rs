//! App-managed `legendary` (Epic sidecar): status, install with progress, and path resolution.

use crate::Inner;
use gl_core::{Error, Result};
use gl_providers::legendary::{Downloader, LegendaryInstaller, UreqDownloader};
use gl_ui::backend::HelperStatus;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, RwLock, atomic::{AtomicBool, Ordering}},
};

pub(crate) struct LegendaryState {
    installing: AtomicBool,
    progress: Mutex<Option<(u64, Option<u64>)>>,
    error: Mutex<Option<String>>,
    /// Replaceable in tests.
    pub downloader: RwLock<Arc<dyn Downloader>>,
}

impl Default for LegendaryState {
    fn default() -> Self {
        Self {
            installing: AtomicBool::new(false),
            progress: Mutex::new(None),
            error: Mutex::new(None),
            downloader: RwLock::new(Arc::new(UreqDownloader)),
        }
    }
}

impl Inner {
    fn legendary_installer(&self) -> LegendaryInstaller {
        LegendaryInstaller::new(&self.data_dir)
    }

    /// Path of the managed binary when it is installed and intact.
    pub(crate) fn managed_legendary(&self) -> Option<PathBuf> {
        self.legendary_installer().installed().map(|i| i.path)
    }

    pub(crate) fn legendary_status(&self) -> HelperStatus {
        let inst = self.legendary_installer().installed();
        HelperStatus {
            supported: true,
            installed: inst.is_some(),
            version: inst.and_then(|i| i.version),
            installing: self.legendary.progress.lock().unwrap().filter(|_| self.legendary.installing.load(Ordering::Relaxed)).or_else(|| {
                self.legendary.installing.load(Ordering::Relaxed).then_some((0, None))
            }),
            error: self.legendary.error.lock().unwrap().clone(),
        }
    }

    /// Download and install legendary. Blocking; one install at a time.
    pub(crate) fn install_legendary(&self, offline: bool) -> Result<String> {
        if offline {
            return Err(Error::Unsupported("Offline mode is on; turn it off to install Legendary".into()));
        }
        if self.legendary.installing.swap(true, Ordering::SeqCst) {
            return Err(Error::Other("Legendary is already being installed".into()));
        }
        *self.legendary.error.lock().unwrap() = None;
        *self.legendary.progress.lock().unwrap() = Some((0, None));
        let dl = self.legendary.downloader.read().unwrap().clone();
        let res = self.legendary_installer().install(dl.as_ref(), &mut |got, total| {
            *self.legendary.progress.lock().unwrap() = Some((got, total));
        });
        self.legendary.installing.store(false, Ordering::SeqCst);
        *self.legendary.progress.lock().unwrap() = None;
        match res {
            Ok(i) => {
                tracing::info!("legendary installed at {}", i.path.display());
                Ok(format!("Legendary {} installed", i.version.unwrap_or_default()).replace("  ", " "))
            }
            Err(e) => {
                tracing::warn!("legendary install failed: {e}");
                let msg = match &e {
                    Error::Unsupported(m) | Error::Io(m) | Error::Other(m) => m.clone(),
                    other => other.to_string(),
                };
                *self.legendary.error.lock().unwrap() = Some(msg);
                Err(e)
            }
        }
    }
}
