//! Phase 0 spike: animated dithered hero in a bare GPUI window, with a timing overlay.
//! Run: `cargo run -p gl-app --release -- --spike [--scale N] [--seconds S]`

use std::{cell::RefCell, rc::Rc, time::Duration};

use gl_ui::art::{ArtStyle, HeroArt, hero_canvas};
use gpui::{
    App, AppContext, Context, IntoElement, ParentElement, Render, Styled, Window, WindowOptions, div, px, rgb,
};

struct Spike {
    art: Rc<RefCell<HeroArt>>,
    started: std::time::Instant,
    limit: Option<f32>,
    last_print: std::time::Instant,
}

impl Render for Spike {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.art.borrow().stats;
        if self.last_print.elapsed().as_secs_f32() > 1.0 {
            self.last_print = std::time::Instant::now();
            println!(
                "frame {:>5}  {}x{} cell {}  gen {:.2}ms  scale {:.2}ms  upload {:.2}ms  paint {:.2}ms  interval {:.1}ms ({:.0} fps)  particles {}  sf {:.2}",
                s.frames, s.w, s.h, s.cell, s.gen_ms, s.scale_ms, s.upload_ms, s.paint_ms, s.interval_ms,
                if s.interval_ms > 0.0 { 1000.0 / s.interval_ms } else { 0.0 }, s.particles, window.scale_factor()
            );
        }
        if let Some(l) = self.limit {
            if self.started.elapsed().as_secs_f32() > l {
                std::process::exit(0);
            }
        }
        div()
            .size_full()
            .bg(rgb(0x0c0d10))
            .child(hero_canvas(self.art.clone()))
            .child(
                div()
                    .absolute()
                    .top(px(8.0))
                    .left(px(8.0))
                    .p_2()
                    .bg(rgb(0x000000))
                    .text_color(rgb(0xcfd6e4))
                    .text_size(px(12.0))
                    .child(format!(
                        "{}x{} cell {}  gen {:.2} scale {:.2} upload {:.2} paint {:.2} ms  {:.0} fps  particles {}",
                        s.w, s.h, s.cell, s.gen_ms, s.scale_ms, s.upload_ms, s.paint_ms,
                        if s.interval_ms > 0.0 { 1000.0 / s.interval_ms } else { 0.0 }, s.particles
                    )),
            )
    }
}

pub fn run(args: &[String]) {
    let scale = args.iter().position(|a| a == "--scale").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(2u32);
    let limit = args.iter().position(|a| a == "--seconds").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok());
    gpui_kit::application().run(move |cx: &mut App| {
        gpui_kit::init(cx);
        let bounds = gpui::Bounds::centered(None, gpui::size(px(1280.0), px(720.0)), cx);
        let opts = WindowOptions { window_bounds: Some(gpui::WindowBounds::Windowed(bounds)), ..Default::default() };
        cx.open_window(opts, move |window, cx| {
            let mut hero = HeroArt::new("spike", 190.0, 0.6);
            hero.style = ArtStyle { scale, ..ArtStyle::default() };
            let art = Rc::new(RefCell::new(hero));
            let a = art.clone();
            cx.new(|cx| {
                // 30 fps ticker, only while focused and visible.
                cx.spawn_in(window, async move |this, cx| {
                    let mut next = std::time::Instant::now();
                    loop {
                        next += Duration::from_millis(33);
                        let wait = next.saturating_duration_since(std::time::Instant::now());
                        if wait.is_zero() {
                            next = std::time::Instant::now();
                        }
                        cx.background_executor().timer(wait).await;
                        let r = this.update_in(cx, |_, window, cx| {
                            let run = window.is_window_active() && window.is_visible();
                            a.borrow_mut().running = run;
                            if run {
                                cx.notify();
                            }
                        });
                        if r.is_err() {
                            break;
                        }
                    }
                })
                .detach();
                Spike { art: art.clone(), started: std::time::Instant::now(), limit, last_print: std::time::Instant::now() }
            })
        })
        .expect("open window");
        cx.activate(true);
    });
}
