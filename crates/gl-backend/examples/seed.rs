//! Seeds a data directory for GUI end-to-end runs: two profiles (one PIN-less so the app can
//! auto-unlock it with `--page library`), fixture Steam and folder libraries, already synced.
//! Uses the real OS keychain, so remove the profiles afterwards with `--clean`.
//!
//!     cargo run -p gl-backend --example seed -- <data-dir> <fixture-dir>
//!     cargo run -p gl-backend --example seed -- <data-dir> <fixture-dir> --clean

#[path = "../tests/common/mod.rs"]
mod common;

use gl_backend::{BackendConfig, RealBackend};
use gl_ui::backend::Backend;
use serde_json::json;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (data, fix) = (&args[1], &args[2]);
    let be = RealBackend::with_config(data, BackendConfig::default()).unwrap();
    if args.iter().any(|a| a == "--clean") {
        for p in be.list_profiles() {
            be.delete_profile(&p.id).unwrap();
        }
        return;
    }
    let fx = common::build(std::path::Path::new(fix));
    let kev = be.create_profile("Kevin", 210.0).unwrap();
    be.create_profile_with_pin("Guest", 20.0, "1234").unwrap();
    be.unlock_profile(&kev.id, None).unwrap();
    be.setting_set("stores.steam.folders", json!([fx.steam.to_string_lossy()])).unwrap();
    be.setting_set("library.folders", json!([fx.games.to_string_lossy()])).unwrap();
    be.sync();
    assert!(be.wait_idle(Duration::from_secs(60)));
    println!("seeded {} games", be.list_games(&Default::default()).len());
    be.lock_profile();
}
