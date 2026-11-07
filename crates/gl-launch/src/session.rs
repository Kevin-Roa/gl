use crate::{PlaytimeLimit, ProcessHandle, Providers, Warning};
use gl_core::{GameId, ProviderId, SourceId};
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    Starting,
    Running,
    Stopping,
    Exited { code: Option<i32> },
}

#[derive(Clone, Copy, Debug)]
pub struct Timings {
    /// Detected sessions: give up if the game never appears.
    pub start_timeout: Duration,
    /// Detected sessions: must be seen continuously this long before counting as running.
    pub start_debounce: Duration,
    /// Detected sessions: must be missing this long before counting as exited.
    pub stop_debounce: Duration,
    /// Graceful close, then kill after this long.
    pub close_grace: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            start_timeout: Duration::from_secs(90),
            start_debounce: Duration::from_secs(3),
            stop_debounce: Duration::from_secs(10),
            close_grace: Duration::from_secs(8),
        }
    }
}

enum Backing {
    Process {
        proc: Box<dyn ProcessHandle>,
        killed: bool,
    },
    Detected {
        provider: ProviderId,
        external_id: String,
        providers: Arc<dyn Providers>,
        first_seen: Option<Instant>,
        gone_since: Option<Instant>,
    },
}

pub struct Session {
    pub game_id: GameId,
    pub source_id: SourceId,
    /// Unix seconds at launch.
    pub started_at: i64,
    started: Instant,
    state: SessionState,
    backing: Backing,
    timings: Timings,
    running_since: Option<Instant>,
    last_alive: Option<Instant>,
    stop_deadline: Option<Instant>,
    warned: bool,
}

impl Session {
    fn new(game_id: GameId, source_id: SourceId, backing: Backing, timings: Timings) -> Self {
        Self {
            game_id,
            source_id,
            started_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0),
            started: Instant::now(),
            state: SessionState::Starting,
            backing,
            timings,
            running_since: None,
            last_alive: None,
            stop_deadline: None,
            warned: false,
        }
    }

    pub(crate) fn for_process(
        g: GameId,
        s: SourceId,
        proc: Box<dyn ProcessHandle>,
        t: Timings,
    ) -> Self {
        let mut me = Self::new(
            g,
            s,
            Backing::Process {
                proc,
                killed: false,
            },
            t,
        );
        me.running_since = Some(me.started);
        me
    }

    pub(crate) fn for_detected(
        g: GameId,
        s: SourceId,
        provider: ProviderId,
        external_id: String,
        providers: Arc<dyn Providers>,
        t: Timings,
    ) -> Self {
        let b = Backing::Detected {
            provider,
            external_id,
            providers,
            first_seen: None,
            gone_since: None,
        };
        Self::new(g, s, b, t)
    }

    pub fn state(&self) -> SessionState {
        self.state
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.state, SessionState::Exited { .. })
    }

    pub fn started_instant(&self) -> Instant {
        self.started
    }

    pub fn poll(&mut self) -> SessionState {
        self.poll_at(Instant::now())
    }

    pub fn stop(&mut self) {
        self.stop_at(Instant::now());
    }

    /// Playtime so far in seconds. Once exited, this excludes detection debounce tails.
    pub fn elapsed_secs(&self, now: Instant) -> u64 {
        let Some(start) = self.running_since else {
            return 0;
        };
        let end = if self.is_finished() {
            self.last_alive.unwrap_or(start)
        } else {
            now
        };
        end.saturating_duration_since(start).as_secs()
    }

    /// Returns a warning the first time the session exceeds `limit`.
    pub fn warn_if_over(&mut self, limit: &PlaytimeLimit, now: Instant) -> Option<Warning> {
        if self.warned {
            return None;
        }
        let w = limit.check(self.elapsed_secs(now))?;
        self.warned = true;
        Some(w)
    }

    /// Graceful close now; the process is killed on a later poll if it outlives the grace period.
    pub fn stop_at(&mut self, now: Instant) {
        if matches!(
            self.state,
            SessionState::Stopping | SessionState::Exited { .. }
        ) {
            return;
        }
        match &mut self.backing {
            Backing::Process { proc, .. } => {
                let _ = proc.request_close();
            }
            Backing::Detected {
                provider,
                external_id,
                providers,
                ..
            } => {
                let _ = providers.stop_via_provider(provider, external_id);
            }
        }
        self.state = SessionState::Stopping;
        self.stop_deadline = Some(now + self.timings.close_grace);
    }

    /// Kill immediately (process sessions only; detected sessions have nothing to kill).
    pub fn kill(&mut self) {
        if let Backing::Process { proc, killed } = &mut self.backing {
            let _ = proc.kill_tree();
            *killed = true;
        }
    }

    pub fn poll_at(&mut self, now: Instant) -> SessionState {
        if self.is_finished() {
            return self.state;
        }
        let t = self.timings;
        let deadline = self.stop_deadline;
        let stopping = self.state == SessionState::Stopping;
        let mut next = self.state;
        let mut alive_now = false;
        let mut exit = None;

        match &mut self.backing {
            Backing::Process { proc, killed } => {
                if proc.is_running() {
                    alive_now = true;
                    if !stopping {
                        next = SessionState::Running;
                    } else if !*killed && deadline.is_some_and(|d| now >= d) {
                        let _ = proc.kill_tree();
                        *killed = true;
                        if !proc.is_running() {
                            alive_now = false;
                        }
                    }
                }
                if !alive_now {
                    exit = Some(proc.exit_code());
                }
            }
            Backing::Detected {
                provider,
                external_id,
                providers,
                first_seen,
                gone_since,
            } => match providers.is_running(provider, external_id) {
                Ok(true) => {
                    *gone_since = None;
                    if self.running_since.is_some() {
                        alive_now = true;
                    } else {
                        let s = *first_seen.get_or_insert(now);
                        if now.saturating_duration_since(s) >= t.start_debounce {
                            self.running_since = Some(s);
                            alive_now = true;
                            if !stopping {
                                next = SessionState::Running;
                            }
                        }
                    }
                }
                Ok(false) => {
                    *first_seen = None;
                    if self.running_since.is_some() {
                        let g = *gone_since.get_or_insert(now);
                        if now.saturating_duration_since(g) >= t.stop_debounce {
                            exit = Some(None);
                        }
                    } else if stopping
                        || now.saturating_duration_since(self.started) >= t.start_timeout
                    {
                        exit = Some(None);
                    }
                }
                Err(_) => {
                    if self.running_since.is_none()
                        && now.saturating_duration_since(self.started) >= t.start_timeout
                    {
                        exit = Some(None);
                    }
                }
            },
        }

        if alive_now {
            self.last_alive = Some(now);
        }
        self.state = match exit {
            Some(code) => {
                if matches!(self.backing, Backing::Process { .. }) {
                    self.last_alive = Some(now);
                }
                SessionState::Exited { code }
            }
            None => next,
        };
        self.state
    }
}
