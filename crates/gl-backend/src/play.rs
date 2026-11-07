//! Launching, session supervision and play-session bookkeeping.

use crate::{
    Ctx, Inner,
    util::{as_f64, se, split_args},
};
use gl_core::{Error, GameId, ProviderId, Result, Source, SourceId};
use gl_launch::{CompatLayer, LaunchOptions as CoreOpts, Launcher, OnPlay, PlaytimeLimit, Providers, Session, SessionState};
use gl_providers::ProviderRegistry;
use gl_ui::backend::LaunchOptions;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(crate) struct Active {
    pub game: GameId,
    pub session: Arc<Mutex<Session>>,
}

/// `gl_launch::Providers` over the provider registry.
pub struct RegistryProviders(pub ProviderRegistry);

impl Providers for RegistryProviders {
    fn is_running(&self, provider: &ProviderId, external_id: &str) -> Result<bool> {
        self.0.get(provider).ok_or_else(|| Error::NotFound(provider.to_string()))?.is_running(external_id)
    }

    fn launch_via_provider(&self, provider: &ProviderId, _external_id: &str, _opts: &CoreOpts) -> Result<()> {
        Err(Error::Unsupported(format!("{provider} cannot launch games directly")))
    }
}

pub(crate) fn parse_on_play(s: &str) -> Option<OnPlay> {
    match s.trim().to_ascii_lowercase().replace(['-', '_'], " ").as_str() {
        "stay" | "stay open" => Some(OnPlay::StayOpen),
        "minimize" | "minimise" => Some(OnPlay::Minimize),
        "close" | "close gl" => Some(OnPlay::Close),
        _ => None,
    }
}

fn game_key(id: &GameId) -> String {
    format!("game.{id}.launch")
}

pub(crate) fn load_options(ctx: &Ctx, id: &GameId) -> LaunchOptions {
    let v: Option<Value> = ctx.db.lock().ok().and_then(|db| db.get_setting(&game_key(id)).ok().flatten());
    let get = |k: &str, d: &str| v.as_ref().and_then(|v| v.get(k)).and_then(|x| x.as_str()).unwrap_or(d).to_string();
    LaunchOptions { args: get("args", ""), compat_layer: get("compat_layer", "Default"), on_play: get("on_play", "Global") }
}

pub(crate) fn save_options(ctx: &Ctx, id: &GameId, o: &LaunchOptions) -> Result<()> {
    let v = json!({"args": o.args, "compat_layer": o.compat_layer, "on_play": o.on_play});
    ctx.db.lock().unwrap().set_setting(&game_key(id), &v).map_err(se)
}

fn compat_for(ctx: &Ctx, layer: &str) -> CompatLayer {
    let path = |k: &str| ctx.setting_str(k).filter(|s| !s.is_empty()).map(PathBuf::from);
    match layer.trim().to_ascii_lowercase().as_str() {
        "wine" => CompatLayer::Wine { prefix: path("compat.wine_prefix").unwrap_or_else(|| PathBuf::from("~/.wine")) },
        "proton" => CompatLayer::Proton {
            path: path("compat.proton_path").unwrap_or_else(|| PathBuf::from("proton")),
            prefix: path("compat.proton_prefix").unwrap_or_else(|| PathBuf::from("~/.proton")),
        },
        "crossover" => {
            CompatLayer::CrossOver { bottle: ctx.setting_str("compat.crossover_bottle").unwrap_or_else(|| "Default".into()) }
        }
        _ => CompatLayer::None,
    }
}

/// Best installed source: most recently played, then Exe/provider-native before URI launches.
fn pick_source(sources: &[Source], wanted: Option<&SourceId>) -> Result<Source> {
    if let Some(w) = wanted {
        let s = sources.iter().find(|s| &s.id == w).ok_or_else(|| Error::NotFound(format!("source {w}")))?;
        return Ok(s.clone());
    }
    sources
        .iter()
        .filter(|s| s.installed)
        .max_by_key(|s| (s.last_played.unwrap_or(0), s.playtime_secs))
        .cloned()
        .ok_or_else(|| Error::Unsupported("This game is not installed".into()))
}

impl Inner {
    pub(crate) fn launch(self: &Arc<Self>, ctx: &Arc<Ctx>, id: &GameId, source: Option<&SourceId>) -> Result<()> {
        let mut active = self.active.lock().unwrap();
        if active.is_some() {
            return Err(Error::Other("A game is already running".into()));
        }
        let gws = ctx
            .db
            .lock()
            .unwrap()
            .get_game_with_sources(id)
            .map_err(se)?
            .ok_or_else(|| Error::NotFound(id.to_string()))?;
        let mut src = pick_source(&gws.sources, source)?;
        // Emulator games resolve their command now, so overrides and defaults apply without a rescan.
        crate::emu::refresh_launch(ctx, &mut src, &gws.game.title)?;
        let stored = load_options(ctx, id);
        let opts = CoreOpts {
            extra_args: split_args(&stored.args),
            compat: compat_for(ctx, &stored.compat_layer),
            ..Default::default()
        };
        let launcher = Launcher::with_spawner(
            Arc::new(RegistryProviders(self.cfg.registry.clone())),
            self.cfg.spawner.clone(),
            self.cfg.timings,
        );
        let session = launcher.launch(id, &src, &opts)?;
        let started_at = session.started_at;
        let db_session = ctx.db.lock().unwrap().record_session_start(id, &src.id, started_at).ok();

        let limit = ctx
            .setting("limits.playtime_warn_minutes")
            .and_then(|v| as_f64(&v))
            .map(|m| m * 60.0)
            .or_else(|| ctx.setting("general.playtime_limit").and_then(|v| as_f64(&v)).map(|h| h * 3600.0))
            .filter(|s| *s > 0.0)
            .map(|s| PlaytimeLimit { limit_secs: s as u64 });

        let session = Arc::new(Mutex::new(session));
        *active = Some(Active { game: id.clone(), session: session.clone() });
        drop(active);
        self.bump();

        let inner = self.clone();
        let ctx = ctx.clone();
        let title = gws.game.title.clone();
        let game = id.clone();
        let interval = self.cfg.poll_interval;
        std::thread::Builder::new()
            .name("gl-session".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(interval);
                    let (state, elapsed, warn) = {
                        let mut s = session.lock().unwrap();
                        let now = Instant::now();
                        let st = s.poll();
                        let w = limit.and_then(|l| s.warn_if_over(&l, now));
                        (st, s.elapsed_secs(now), w)
                    };
                    if let Some(w) = warn {
                        let msg = format!(
                            "You have been playing {title} for {} min (reminder set at {} min).",
                            w.elapsed_secs / 60,
                            w.limit_secs / 60
                        );
                        *inner.warning.lock().unwrap() = Some(msg);
                        inner.bump();
                    }
                    if let SessionState::Exited { .. } = state {
                        if let Some(sid) = db_session {
                            // Playtime is the time the game was actually seen running.
                            let _ = ctx.db.lock().unwrap().record_session_end(sid, started_at + elapsed as i64);
                        }
                        let mut a = inner.active.lock().unwrap();
                        if a.as_ref().is_some_and(|a| a.game == game) {
                            *a = None;
                        }
                        drop(a);
                        inner.bump();
                        break;
                    }
                }
            })
            .map_err(|e| Error::Other(e.to_string()))?;
        Ok(())
    }

    pub(crate) fn stop(&self, id: &GameId) -> Result<()> {
        let active = self.active.lock().unwrap();
        if let Some(a) = active.as_ref().filter(|a| &a.game == id) {
            a.session.lock().unwrap().stop();
        }
        Ok(())
    }
}

pub(crate) const DEFAULT_POLL: Duration = Duration::from_secs(1);
