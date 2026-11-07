/// What the app window does when a game starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnPlay {
    #[default]
    StayOpen,
    Minimize,
    Close,
}

impl OnPlay {
    /// A per-game setting overrides the global one.
    pub fn resolve(global: OnPlay, per_game: Option<OnPlay>) -> OnPlay {
        per_game.unwrap_or(global)
    }
}

/// Advisory per-session limit; exceeding it only produces a [`Warning`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaytimeLimit {
    pub limit_secs: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Warning {
    pub limit_secs: u64,
    pub elapsed_secs: u64,
}

impl Warning {
    pub fn over_by_secs(&self) -> u64 {
        self.elapsed_secs.saturating_sub(self.limit_secs)
    }
}

impl PlaytimeLimit {
    pub fn check(&self, elapsed_secs: u64) -> Option<Warning> {
        (elapsed_secs > self.limit_secs).then_some(Warning {
            limit_secs: self.limit_secs,
            elapsed_secs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_boundaries() {
        let l = PlaytimeLimit { limit_secs: 60 };
        assert!(l.check(60).is_none());
        assert_eq!(l.check(75).unwrap().over_by_secs(), 15);
    }

    #[test]
    fn on_play_override() {
        assert_eq!(OnPlay::resolve(OnPlay::Close, None), OnPlay::Close);
        assert_eq!(
            OnPlay::resolve(OnPlay::Close, Some(OnPlay::Minimize)),
            OnPlay::Minimize
        );
    }
}
