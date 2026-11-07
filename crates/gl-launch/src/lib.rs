//! Launch pipeline: resolve a source, rewrite for a compat layer, spawn, supervise.

mod command;
mod limit;
mod session;

pub use command::{CompatLayer, LaunchOptions, build_spawn_spec};
pub use limit::{OnPlay, PlaytimeLimit, Warning};
pub use session::{Session, SessionState, Timings};

use gl_core::{Error, GameId, LaunchSpec, ProviderId, Result, Source};
use gl_platform::SpawnSpec;
use std::{io, sync::Arc, time::Duration};

/// Callbacks into provider integrations (keeps this crate independent of gl-providers).
pub trait Providers: Send + Sync {
    /// Whether the game is running right now. `Err` means "unknown" and is ignored by polling.
    fn is_running(&self, provider: &ProviderId, external_id: &str) -> Result<bool>;
    fn launch_via_provider(
        &self,
        provider: &ProviderId,
        external_id: &str,
        opts: &LaunchOptions,
    ) -> Result<()>;
    /// Ask the store/client to stop the game. Optional.
    fn stop_via_provider(&self, _provider: &ProviderId, _external_id: &str) -> Result<()> {
        Err(Error::Unsupported("stop_via_provider".into()))
    }
}

/// A supervised process tree.
pub trait ProcessHandle: Send {
    fn is_running(&mut self) -> bool;
    fn request_close(&mut self) -> io::Result<bool>;
    fn kill_tree(&mut self) -> io::Result<()>;
    fn exit_code(&mut self) -> Option<i32>;
}

impl ProcessHandle for gl_platform::GameProcess {
    fn is_running(&mut self) -> bool {
        gl_platform::GameProcess::is_running(self)
    }
    fn request_close(&mut self) -> io::Result<bool> {
        gl_platform::GameProcess::request_close(self)
    }
    fn kill_tree(&mut self) -> io::Result<()> {
        gl_platform::GameProcess::kill_tree(self)
    }
    fn exit_code(&mut self) -> Option<i32> {
        gl_platform::GameProcess::exit_code(self)
    }
}

/// Process and URI side effects, mockable.
pub trait Spawner: Send + Sync {
    fn spawn(&self, spec: &SpawnSpec) -> io::Result<Box<dyn ProcessHandle>>;
    fn open_uri(&self, uri: &str) -> Result<()>;
}

pub struct SystemSpawner;

impl Spawner for SystemSpawner {
    fn spawn(&self, spec: &SpawnSpec) -> io::Result<Box<dyn ProcessHandle>> {
        Ok(Box::new(gl_platform::spawn_game(spec)?))
    }
    fn open_uri(&self, uri: &str) -> Result<()> {
        gl_platform::open_uri(uri)
    }
}

pub struct Launcher {
    providers: Arc<dyn Providers>,
    spawner: Arc<dyn Spawner>,
    timings: Timings,
}

impl Launcher {
    pub fn new(providers: Arc<dyn Providers>) -> Self {
        Self::with_spawner(providers, Arc::new(SystemSpawner), Timings::default())
    }

    pub fn with_spawner(
        providers: Arc<dyn Providers>,
        spawner: Arc<dyn Spawner>,
        timings: Timings,
    ) -> Self {
        Self {
            providers,
            spawner,
            timings,
        }
    }

    pub fn launch(
        &self,
        game_id: &GameId,
        source: &Source,
        opts: &LaunchOptions,
    ) -> Result<Session> {
        match &source.launch {
            LaunchSpec::Exe { .. } => {
                let spec = build_spawn_spec(&source.launch, opts)?;
                let proc = self.spawner.spawn(&spec)?;
                Ok(Session::for_process(
                    game_id.clone(),
                    source.id.clone(),
                    proc,
                    self.timings,
                ))
            }
            LaunchSpec::Uri(uri) => {
                self.spawner.open_uri(uri)?;
                Ok(self.detected(game_id, source))
            }
            LaunchSpec::Provider => {
                self.providers
                    .launch_via_provider(&source.provider, &source.external_id, opts)?;
                Ok(self.detected(game_id, source))
            }
        }
    }

    fn detected(&self, game_id: &GameId, source: &Source) -> Session {
        Session::for_detected(
            game_id.clone(),
            source.id.clone(),
            source.provider.clone(),
            source.external_id.clone(),
            self.providers.clone(),
            self.timings,
        )
    }
}

impl Timings {
    pub fn with_close_grace(mut self, d: Duration) -> Self {
        self.close_grace = d;
        self
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct FakeState {
        pub running: bool,
        pub closed: bool,
        pub killed: bool,
        pub ignore_close: bool,
        pub code: Option<i32>,
    }

    #[derive(Clone, Default)]
    pub struct FakeProc(pub Arc<Mutex<FakeState>>);

    impl ProcessHandle for FakeProc {
        fn is_running(&mut self) -> bool {
            self.0.lock().unwrap().running
        }
        fn request_close(&mut self) -> io::Result<bool> {
            let mut s = self.0.lock().unwrap();
            s.closed = true;
            if !s.ignore_close {
                s.running = false;
            }
            Ok(true)
        }
        fn kill_tree(&mut self) -> io::Result<()> {
            let mut s = self.0.lock().unwrap();
            s.killed = true;
            s.running = false;
            s.code = Some(-1);
            Ok(())
        }
        fn exit_code(&mut self) -> Option<i32> {
            self.0.lock().unwrap().code
        }
    }

    #[derive(Default)]
    pub struct FakeProviders {
        pub running: Mutex<Option<bool>>,
        pub launched: Mutex<Vec<(String, String)>>,
    }

    impl Providers for FakeProviders {
        fn is_running(&self, _: &ProviderId, _: &str) -> Result<bool> {
            self.running
                .lock()
                .unwrap()
                .ok_or(Error::Unsupported("x".into()))
        }
        fn launch_via_provider(&self, p: &ProviderId, id: &str, _: &LaunchOptions) -> Result<()> {
            self.launched
                .lock()
                .unwrap()
                .push((p.to_string(), id.to_string()));
            Ok(())
        }
    }

    pub struct FakeSpawner {
        pub proc: FakeProc,
        pub specs: Mutex<Vec<SpawnSpec>>,
        pub uris: Mutex<Vec<String>>,
    }

    impl FakeSpawner {
        pub fn new() -> Self {
            Self {
                proc: FakeProc::default(),
                specs: Default::default(),
                uris: Default::default(),
            }
        }
    }

    impl Spawner for FakeSpawner {
        fn spawn(&self, spec: &SpawnSpec) -> io::Result<Box<dyn ProcessHandle>> {
            self.specs.lock().unwrap().push(spec.clone());
            self.proc.0.lock().unwrap().running = true;
            Ok(Box::new(self.proc.clone()))
        }
        fn open_uri(&self, uri: &str) -> Result<()> {
            self.uris.lock().unwrap().push(uri.into());
            Ok(())
        }
    }

    pub fn source(launch: LaunchSpec) -> Source {
        Source {
            id: gl_core::SourceId::new("s1"),
            game_id: GameId::new("g1"),
            provider: ProviderId::new(ProviderId::STEAM),
            account: None,
            external_id: "220".into(),
            install_path: None,
            installed: true,
            launch,
            playtime_secs: 0,
            last_played: None,
            size_bytes: None,
            art_url: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::*;
    use super::*;
    use std::collections::BTreeMap;

    fn exe() -> LaunchSpec {
        LaunchSpec::Exe {
            path: "C:/g/game.exe".into(),
            args: vec!["-a".into()],
            cwd: None,
            env: BTreeMap::new(),
        }
    }

    #[test]
    fn exe_session_lifecycle_with_graceful_stop() {
        let sp = Arc::new(FakeSpawner::new());
        let l = Launcher::with_spawner(
            Arc::new(FakeProviders::default()),
            sp.clone(),
            Timings::default(),
        );
        let opts = LaunchOptions {
            extra_args: vec!["-b".into()],
            ..Default::default()
        };
        let mut s = l.launch(&GameId::new("g1"), &source(exe()), &opts).unwrap();
        assert_eq!(sp.specs.lock().unwrap()[0].args, vec!["-a", "-b"]);
        assert_eq!(s.state(), SessionState::Starting);
        let t0 = s.started_instant();
        assert_eq!(
            s.poll_at(t0 + Duration::from_secs(1)),
            SessionState::Running
        );
        s.stop_at(t0 + Duration::from_secs(60));
        assert_eq!(s.state(), SessionState::Stopping);
        assert_eq!(
            s.poll_at(t0 + Duration::from_secs(61)),
            SessionState::Exited { code: None }
        );
        assert!(sp.proc.0.lock().unwrap().closed && !sp.proc.0.lock().unwrap().killed);
        assert_eq!(s.elapsed_secs(t0 + Duration::from_secs(500)), 61);
    }

    #[test]
    fn stop_kills_after_grace() {
        let sp = Arc::new(FakeSpawner::new());
        sp.proc.0.lock().unwrap().ignore_close = true;
        let t = Timings::default().with_close_grace(Duration::from_secs(5));
        let l = Launcher::with_spawner(Arc::new(FakeProviders::default()), sp.clone(), t);
        let mut s = l
            .launch(
                &GameId::new("g1"),
                &source(exe()),
                &LaunchOptions::default(),
            )
            .unwrap();
        let t0 = s.started_instant();
        s.poll_at(t0);
        s.stop_at(t0 + Duration::from_secs(10));
        assert_eq!(
            s.poll_at(t0 + Duration::from_secs(12)),
            SessionState::Stopping
        );
        assert!(!sp.proc.0.lock().unwrap().killed);
        assert_eq!(
            s.poll_at(t0 + Duration::from_secs(16)),
            SessionState::Exited { code: Some(-1) }
        );
        assert!(sp.proc.0.lock().unwrap().killed);
    }

    #[test]
    fn uri_launch_uses_debounced_detection() {
        let sp = Arc::new(FakeSpawner::new());
        let pr = Arc::new(FakeProviders::default());
        let l = Launcher::with_spawner(pr.clone(), sp.clone(), Timings::default());
        let mut s = l
            .launch(
                &GameId::new("g1"),
                &source(LaunchSpec::Uri("steam://rungameid/220".into())),
                &LaunchOptions::default(),
            )
            .unwrap();
        assert_eq!(sp.uris.lock().unwrap()[0], "steam://rungameid/220");
        let t0 = s.started_instant();
        let at = |n| t0 + Duration::from_secs(n);

        // Not detected yet; unknown (Err) is ignored.
        assert_eq!(s.poll_at(at(1)), SessionState::Starting);
        // Flicker: seen once then gone resets the debounce.
        *pr.running.lock().unwrap() = Some(true);
        assert_eq!(s.poll_at(at(10)), SessionState::Starting);
        *pr.running.lock().unwrap() = Some(false);
        s.poll_at(at(11));
        *pr.running.lock().unwrap() = Some(true);
        assert_eq!(s.poll_at(at(20)), SessionState::Starting);
        assert_eq!(s.poll_at(at(23)), SessionState::Running);
        // Brief dropout does not end the session.
        *pr.running.lock().unwrap() = Some(false);
        assert_eq!(s.poll_at(at(100)), SessionState::Running);
        *pr.running.lock().unwrap() = Some(true);
        assert_eq!(s.poll_at(at(102)), SessionState::Running);
        *pr.running.lock().unwrap() = Some(false);
        assert_eq!(s.poll_at(at(200)), SessionState::Running);
        assert_eq!(s.poll_at(at(210)), SessionState::Exited { code: None });
        // From first sighting (t=20) to last sighting (t=102), excluding the debounce tail.
        assert_eq!(s.elapsed_secs(at(999)), 82);
    }

    #[test]
    fn uri_never_detected_times_out() {
        let sp = Arc::new(FakeSpawner::new());
        let pr = Arc::new(FakeProviders::default());
        *pr.running.lock().unwrap() = Some(false);
        let l = Launcher::with_spawner(pr, sp, Timings::default());
        let mut s = l
            .launch(
                &GameId::new("g1"),
                &source(LaunchSpec::Uri("x://".into())),
                &LaunchOptions::default(),
            )
            .unwrap();
        let t0 = s.started_instant();
        assert_eq!(
            s.poll_at(t0 + Duration::from_secs(10)),
            SessionState::Starting
        );
        assert_eq!(
            s.poll_at(t0 + Duration::from_secs(120)),
            SessionState::Exited { code: None }
        );
        assert_eq!(s.elapsed_secs(t0 + Duration::from_secs(120)), 0);
    }

    #[test]
    fn provider_launch_goes_through_callback() {
        let pr = Arc::new(FakeProviders::default());
        let l =
            Launcher::with_spawner(pr.clone(), Arc::new(FakeSpawner::new()), Timings::default());
        l.launch(
            &GameId::new("g1"),
            &source(LaunchSpec::Provider),
            &LaunchOptions::default(),
        )
        .unwrap();
        assert_eq!(
            pr.launched.lock().unwrap()[0],
            ("steam".to_string(), "220".to_string())
        );
    }

    #[test]
    fn limit_warning_fires_once() {
        let sp = Arc::new(FakeSpawner::new());
        let l = Launcher::with_spawner(Arc::new(FakeProviders::default()), sp, Timings::default());
        let mut s = l
            .launch(
                &GameId::new("g1"),
                &source(exe()),
                &LaunchOptions::default(),
            )
            .unwrap();
        let t0 = s.started_instant();
        s.poll_at(t0);
        let lim = PlaytimeLimit { limit_secs: 3600 };
        assert!(
            s.warn_if_over(&lim, t0 + Duration::from_secs(3599))
                .is_none()
        );
        let w = s
            .warn_if_over(&lim, t0 + Duration::from_secs(3700))
            .unwrap();
        assert_eq!(w.over_by_secs(), 100);
        assert!(
            s.warn_if_over(&lim, t0 + Duration::from_secs(3800))
                .is_none()
        );
    }
}
