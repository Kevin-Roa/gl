#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod spike;

use std::{path::PathBuf, sync::Arc, time::Duration};

use gl_backend::{BackendConfig, RealBackend};
use gl_platform::AppDirs;
use gl_ui::{
    app::AppRoot,
    backend::Backend,
    demo::DemoBackend,
};
use gpui::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

/// `GL_DATA_DIR` wins (portable installs, tests); otherwise the platform default.
fn app_dirs() -> AppDirs {
    if let Some(p) = std::env::var_os("GL_DATA_DIR").filter(|p| !p.is_empty()) {
        let root = PathBuf::from(p);
        return AppDirs { data: root.clone(), config: root.join("config"), cache: root.join("cache") };
    }
    AppDirs::system("gl").unwrap_or_else(|| AppDirs::rooted("gl-data"))
}

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn main() {
    // Logging comes first so every later step (and any panic) is recorded.
    let log_dirs = app_dirs();
    gl_log::init(&log_dirs.logs());
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--spike") {
        spike::run(&args);
        return;
    }
    let seconds: Option<f32> = arg_value(&args, "--seconds").and_then(|v| v.parse().ok());
    let extra: usize = arg_value(&args, "--games").and_then(|v| v.parse().ok()).unwrap_or(0);
    let page = arg_value(&args, "--page");
    let demo = args.iter().any(|a| a == "--demo");

    // The real backend is built before the window so a broken data dir fails loudly, not as a blank UI.
    let (backend, real): (Arc<dyn Backend>, Option<Arc<RealBackend>>) = if demo {
        (Arc::new(DemoBackend::with_extra(extra)), None)
    } else {
        let dirs = app_dirs();
        if let Err(e) = dirs.ensure() {
            tracing::error!(dir = %dirs.data.display(), error = %e, "cannot create data directory");
            eprintln!("gl: cannot create data directory {}: {e}", dirs.data.display());
            std::process::exit(1);
        }
        let cfg = BackendConfig {
            auto_sync: true,
            default_proxy_url: std::env::var("GL_PROXY_URL").ok().filter(|s| !s.is_empty()),
            ..Default::default()
        };
        match RealBackend::with_config(dirs.data.clone(), cfg) {
            Ok(b) => {
                let b = Arc::new(b);
                (b.clone() as Arc<dyn Backend>, Some(b))
            }
            Err(e) => {
                tracing::error!(dir = %dirs.data.display(), error = %e, "cannot open profiles");
                eprintln!("gl: cannot open profiles in {}: {e}", dirs.data.display());
                std::process::exit(1);
            }
        }
    };

    gpui_kit::application().run(move |cx: &mut App| {
        gpui_kit::init(cx);
        gl_ui::app::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1360.0), px(840.0)), cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("gl".into()),
                // Custom app bar on Windows/macOS (see gl_ui::menu::CUSTOM_CHROME).
                appears_transparent: gl_ui::menu::CUSTOM_CHROME,
                traffic_light_position: Some(gpui::point(px(14.0), px(14.0))),
            }),
            ..Default::default()
        };
        cx.open_window(opts, move |window, cx| {
            let page = page.clone();
            let real = real.clone();
            let app = cx.new(|cx| {
                let mut a = AppRoot::new(backend.clone(), window, cx);
                if let Some(p) = &page {
                    a.debug_page(p, window, cx);
                }
                // Surface backend-only notices (playtime reminders) as toasts.
                if let Some(real) = real {
                    cx.spawn_in(window, async move |this, cx| {
                        loop {
                            cx.background_executor().timer(Duration::from_secs(2)).await;
                            if let Some(msg) = real.take_warning()
                                && this.update(cx, |a, cx| a.toast(msg, cx)).is_err()
                            {
                                break;
                            }
                        }
                    })
                    .detach();
                }
                a
            });
            // Base Root provides Tab / Shift-Tab traversal and overlay plumbing.
            cx.new(|cx| gpui_kit::base::Root::new(app, window, cx))
        })
        .expect("open window");
        if let Some(s) = seconds {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs_f32(s)).await;
                std::process::exit(0);
            })
            .detach();
        }
        cx.activate(true);
    });
}
