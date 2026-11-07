mod spike;

use std::sync::Arc;

use gpui::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use gl_ui::{app::AppRoot, demo::DemoBackend};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--spike") {
        spike::run(&args);
        return;
    }
    let seconds: Option<f32> = args.iter().position(|a| a == "--seconds").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok());
    let extra: usize = args.iter().position(|a| a == "--games").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(0);
    let page: Option<String> = args.iter().position(|a| a == "--page").and_then(|i| args.get(i + 1)).cloned();
    gpui_kit::application().run(move |cx: &mut App| {
        gpui_kit::init(cx);
        gl_ui::app::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1360.0), px(840.0)), cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("gl".into()), ..Default::default() }),
            ..Default::default()
        };
        let backend = Arc::new(DemoBackend::with_extra(extra));
        cx.open_window(opts, move |window, cx| {
            let page = page.clone();
            let app = cx.new(|cx| {
                let mut a = AppRoot::new(backend.clone(), window, cx);
                if let Some(p) = &page {
                    a.debug_page(p, window, cx);
                }
                a
            });
            // Base Root provides Tab / Shift-Tab traversal and overlay plumbing.
            cx.new(|cx| gpui_kit::base::Root::new(app, window, cx))
        })
        .expect("open window");
        if let Some(s) = seconds {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(std::time::Duration::from_secs_f32(s)).await;
                std::process::exit(0);
            })
            .detach();
        }
        cx.activate(true);
    });
}
