//! UI-side state machine for Settings > Updates. Pure, so it is unit tested without GPUI.

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Checking,
    /// A newer version was found (version string).
    Found(String),
    Downloading,
    Done,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateUi {
    pub phase: Phase,
    /// Last result text shown beside the buttons.
    pub msg: Option<String>,
    /// Version found by the last check, kept so the button survives a failed download.
    pub version: Option<String>,
}

impl UpdateUi {
    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Checking | Phase::Downloading)
    }

    pub fn can_check(&self, offline: bool) -> bool {
        !offline && !self.busy()
    }

    pub fn can_download(&self, offline: bool) -> bool {
        !offline && !self.busy() && self.version.is_some()
    }

    /// Returns false (and changes nothing) if a check cannot start.
    pub fn begin_check(&mut self, offline: bool) -> bool {
        if offline {
            self.msg = Some("Offline mode is on, so gl did not check for updates.".into());
            return false;
        }
        if self.busy() {
            return false;
        }
        self.phase = Phase::Checking;
        self.msg = Some("Checking for updates...".into());
        true
    }

    /// `available` is `Backend::update_available()` read after the check.
    pub fn finish_check(&mut self, res: Result<String, String>, available: Option<String>) {
        match res {
            Ok(m) => {
                self.msg = Some(m);
                self.version = available.clone();
                self.phase = match available {
                    Some(v) => Phase::Found(v),
                    None => Phase::Idle,
                };
            }
            Err(e) => {
                self.msg = Some(e);
                self.version = None;
                self.phase = Phase::Failed;
            }
        }
    }

    pub fn begin_download(&mut self, offline: bool) -> bool {
        if offline {
            self.msg = Some("Offline mode is on, so gl did not download the update.".into());
            return false;
        }
        if !self.can_download(false) {
            return false;
        }
        self.phase = Phase::Downloading;
        self.msg = Some(format!("Downloading {}...", self.version.as_deref().unwrap_or("update")));
        true
    }

    pub fn finish_download(&mut self, res: Result<String, String>) {
        match res {
            Ok(m) => {
                self.msg = Some(m);
                self.version = None;
                self.phase = Phase::Done;
            }
            Err(e) => {
                self.msg = Some(e);
                self.phase = match &self.version {
                    Some(v) => Phase::Found(v.clone()),
                    None => Phase::Failed,
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_blocks_check_and_download() {
        let mut u = UpdateUi::default();
        assert!(!u.can_check(true));
        assert!(!u.begin_check(true));
        assert_eq!(u.phase, Phase::Idle);
        assert!(u.msg.as_deref().unwrap().contains("Offline"));
        u.version = Some("1.0.0".into());
        assert!(!u.can_download(true));
        assert!(!u.begin_download(true));
        assert_eq!(u.phase, Phase::Idle);
    }

    #[test]
    fn check_then_download_flow() {
        let mut u = UpdateUi::default();
        assert!(!u.can_download(false), "nothing to download before a check");
        assert!(u.begin_check(false));
        assert!(u.busy() && !u.can_check(false) && !u.begin_check(false));
        u.finish_check(Ok("1.2.0 available".into()), Some("1.2.0".into()));
        assert_eq!(u.phase, Phase::Found("1.2.0".into()));
        assert!(u.can_download(false));
        assert!(u.begin_download(false));
        assert!(u.busy() && !u.begin_download(false));
        assert_eq!(u.msg.as_deref(), Some("Downloading 1.2.0..."));
        u.finish_download(Ok("Staged".into()));
        assert_eq!(u.phase, Phase::Done);
        assert!(!u.can_download(false), "already staged");
    }

    #[test]
    fn failed_download_keeps_retry_and_failed_check_clears_it() {
        let mut u = UpdateUi::default();
        u.begin_check(false);
        u.finish_check(Ok("x".into()), Some("2.0.0".into()));
        u.begin_download(false);
        u.finish_download(Err("checksum mismatch".into()));
        assert_eq!(u.phase, Phase::Found("2.0.0".into()));
        assert!(u.can_download(false));
        u.begin_check(false);
        u.finish_check(Err("network".into()), None);
        assert_eq!(u.phase, Phase::Failed);
        assert!(!u.can_download(false));
    }

    #[test]
    fn up_to_date_returns_to_idle() {
        let mut u = UpdateUi::default();
        u.begin_check(false);
        u.finish_check(Ok("latest".into()), None);
        assert_eq!(u.phase, Phase::Idle);
        assert!(u.can_check(false) && !u.can_download(false));
    }
}
