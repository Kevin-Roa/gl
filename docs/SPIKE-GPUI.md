# Phase 0 spike: dithered art in GPUI

Verdict: **go.** The image path works on Windows 11 (DX11) and is fast enough with a CPU nearest-neighbour pre-scale. Run `cargo run -p gl-app --release -- --spike [--scale N] [--seconds S]` for the bare spike window with a timing overlay, or `cargo run -p gl-app --release` for the full app (set `GL_STATS=1` to print hero and cover-cache timings to stdout; F3 toggles the overlay in debug builds).

## Versions

- `gpui-base 0.9.0` is built against **`gpui-pre 0.3.11`** (a crates.io snapshot of Zed's gpui, `zed@f816e1f`), not the `gpui 0.2.x` line. The two are different crates and their types are incompatible, so we follow gpui-base: `gpui = { package = "gpui-pre", version = "=0.3.11" }`.
- Platform and app bootstrap come from `gpui-kit 0.9.0` with `default-features = false`, which pins `gpui-pre-platform` and re-exports `application()`, `init()` and `base::Root`. Defaults would pull in `gpui-component`, which we do not use.
- Cold build is about 2.5 minutes. Rust 1.99, edition 2024 (note: `gen` is a reserved word).

## Findings

1. **GPUI samples sprites bilinearly.** `gpui-pre-windows/src/directx_renderer.rs` creates its sprite sampler with `D3D11_FILTER_MIN_MAG_MIP_LINEAR`. Stretching a small grid would blur the dither. Fix: render the grid, expand it on the CPU with nearest-neighbour by an integer cell size to the **exact physical pixel size** of the element, then `paint_image` at 1:1. Result is pixel-crisp (verified in screenshots at scale factor 2.0). Cell size in physical pixels is `round(art_scale * scale_factor)`.
2. **Byte order is BGRA.** `RenderImage` wraps `image::Frame`, but GPUI uploads the bytes as BGRA. `art::upscale_bgra` does the swizzle during the scale pass, so there is no extra pass.
3. **Image API.** `RenderImage::new(frames)` plus `Window::paint_image(bounds, image_bounds, corner_radii, Arc<RenderImage>, frame_index, grayscale)`, called from a `canvas()` element. Each new `RenderImage` gets a fresh id and is inserted into the sprite atlas on first paint, which is the upload. The call to `paint_image` is where the upload cost shows up.
4. **Freeing frames.** Atlas entries are keyed by image id and are not freed automatically. Call `Window::drop_image(old)` after painting the next frame (done in `HeroArt::paint` and `ImageCache::flush_dead`). Memory stayed flat over minutes of animation.
5. **Unchanged frames are free.** When time, parallax, dissolve and particles are idle, `HeroArt` repaints the existing `Arc<RenderImage>` with no regeneration or upload.
6. **Redraw cadence.** `Window::request_animation_frame` runs at display rate, so the hero is driven by a timer task (`cx.spawn_in` + `background_executor().timer`) at 33 ms, scheduled against a deadline so work time is not added to the period. The ticker polls at 250 ms and does not redraw when the window is unfocused, minimized or covered (`is_window_active() && is_visible()`), so idle CPU is near zero. Transitions use `request_animation_frame` for 60 fps while they run.
7. **Text input does not arrive as `key_char` for synthetic input.** Real keyboards give `KeyDownEvent` with `key_char`. Tools that use `SendKeys` emit `VK_PACKET`, which gpui-windows drops. For automation use `keybd_event` with virtual keys. Our `InputState` handles real key events only (no IME or selection yet).
8. **Flexbox gotcha.** A flex row stretches children vertically by default, so overlays need `.items_start()` to size to content.
9. **gpui-base slider state.** `SliderState::new().min(200).max(1400)` panics because the default max is 100 when `min` is applied first. Set `max` before `min`.

## Measured (release, Windows 11, scale factor 2.0, scale 2 so 4 physical px per cell, single thread)

| Case | Physical size | gen | scale | upload | total CPU/frame | cadence |
|---|---|---|---|---|---|---|
| Spike, full window with 443 particles | 2560x1440 | 2.0 ms | 2.5 ms | 3.2 ms | 8.5 ms | 30 fps (33.1 ms) |
| App, Home hero with particles | 2720x800 | 1.1 ms | 1.5 ms | 1.9 ms | 4.9 ms | 30 fps (31.6 ms) |
| App, Library strip | 2720x300 | 0.4-0.8 ms | 0.3 ms | 0.3 ms | 1.1-1.4 ms | 30 fps |
| Worst case seen, 4K-ish window at scale 2 | 3072x2119 | 3.7 ms | 5.9 ms (before row-copy optimization) | 5.5 ms | 15.8 ms | about 22 fps |

GPU time is not measured here. Cost scales with pixels, so scale 3 or more roughly halves it again. Library covers: one render per cover (about 0.1 ms each), LRU-capped at 420 textures; scrolling a 5,000 game library (`--games 5000`) held 14-150 live covers, with only visible rows requesting textures.

## Open items

- GPU frame time (needs a PIX or RenderDoc capture) and behaviour on DPI changes while running (the next frame regenerates at the new size).
- Fallback if upload ever becomes the bottleneck on weak GPUs: lower the hero fps (battery saver already does), raise the art scale, or paint runs of equal levels as quads. Not needed so far.
- Particles are rasterized into the art grid (crisp, free of extra draw calls), so they update only at hero cadence.
