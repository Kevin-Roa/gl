# gl: plan and requirements

A local-first, cross-platform game hub. It aggregates libraries from many stores and emulators, merges duplicate titles, and gives each game one place for settings and launching. The UI is dithered, tinted per game, and fast.

License: **GPL-3.0-or-later**. Target: **Windows 11 first**, with all code OS-agnostic (OS specifics live behind traits in `gl-platform`).

## 1. Decisions

| Area | Decision |
|---|---|
| UI | GPUI + **gpui-base** (unstyled baseline); our own style layer (`gl-ui::style`) |
| Stores v1 | Steam, then Epic. Trait-based so more can be added (GOG, Itch, Xbox, EA, Ubisoft, Battle.net, Amazon, emulators, manual) |
| Metadata | IGDB + SteamGridDB through our caching proxy (Cloudflare Workers). Users may supply their own keys instead |
| Art | Dithered real art, or generated landscape when none exists. User-supplied art allowed |
| Storage | SQLCipher, one encrypted DB per profile. Optional PIN |
| Profiles | "Who's playing" screen at launch |
| Achievements | Future, schema reserves space |
| Telemetry | None |
| Scale | Default art scale **2**, user-customizable |
| Non-Rust | Allowed (e.g. legendary sidecar for Epic) |

Non-goals for v1: cloud sync, offline-mode logic, downloads, unified store.

## 2. Art engine (`gl-art`, implemented)

All art sources produce a `LevelGrid` (levels 0..=4) plus a 4-colour `Palette`. One renderer turns grids into RGBA.

- **Quantizer:** 4x4 Bayer ordered dither. `level = clamp(floor(val*4 + bayer/16), 0, 4)`. Level 0 is the page background; 1..=4 index the palette.
- **Grid size:** screen size divided by integer `scale` (default 2). Changing scale regenerates the grid.
- **Palette:** four HSL stops from a hue. Dark theme ramps dark to bright. **Light theme inverts lightness** (level 0 = light page, level 4 = darkest ink).
- **Masks** fade art into the page: `Left`, `Bottom`, `Dim`, `Tv`, `Cover`, `Shot`, `None`. Position-only, so baked once per size and cached.
- **Generated source:** sky gradient, sun disc with glow, three sine-noise ridges drifting at different speeds with a 1px bright rim on each top edge. Mouse parallax shifts each ridge by a different amount. Per-game parameters derive from a hash of the game id (`GenParams::from_hash`).
- **Real-art source:** area-downsample, luma, contrast-stretch (2nd to 98th percentile), mask, Bayer quantize. Parallax applies as a source x offset. Dominant hue from a saturation-weighted hue histogram. The result is cached per `(image, size, mask)`.
- **Transitions:** Bayer-threshold dissolve between two grids over about 560 ms.
- **Particles (to build):** 1px squares (some 2px) in palette and accent colors, count `W*H/density` (default 520). They drift up, wobble, twinkle, and repel from the cursor. A burst fires from Play.
- **Controls:** particles toggle, reduced motion, battery saver (low fps, no particles, no drift, no dissolve; auto on low battery, manually overridable).

First benchmark (unoptimized, single thread, 1920x600 hero): scale 3 is 0.94 ms/frame, scale 2 is 2.07 ms, scale 1 is 8.2 ms. Hero art animates at 30 fps; covers render once and animate only on hover.

**Biggest risk (Phase 0 gate):** GPUI has no custom shaders, so frames go through its image path. This needs nearest-neighbor scaling, an acceptable per-frame upload cost on DX11, and correct freeing of old frames. Fallbacks are pre-scaling on the CPU, or painting runs of equal levels as quads.

## 3. Architecture (Cargo workspace)

```
crates/
  gl-art        dither/generate/palette/dissolve/particles (no UI dependency)   [started]
  gl-core       Game, Source, Edition, Profile, Tag, Collection
  gl-store      SQLCipher, migrations, per-profile DB + blob store
  gl-platform   paths, process launch/supervise, keyring, power/battery, tray, autostart
  gl-providers  Provider trait + steam, epic, (later) gog/itch/xbox/emulator/manual
  gl-metadata   proxy client, user-key mode, merge + cache
  gl-merge      duplicate detection, canonical game resolution
  gl-launch     launch pipeline, sessions, playtime, compat layers
  gl-input      gamepad, bindings, focus graph, command registry
  gl-theme      tokens, theme tinting from palette
  gl-ui         GPUI views, pages, components, transitions
  gl-app        binary
services/
  gl-proxy      Cloudflare Worker (IGDB + SteamGridDB + image cache)
```

**Data model:** `Game` is the canonical entity. `Source` is one owned copy (provider, account, external id, install path, launch spec). A `Game` has many `Source`s. `Profile` owns accounts, settings, folders, tags, collections, hidden flags and playtime. `PlaySession` records start, end and source. User overrides are stored separately from fetched data so a re-sync never clobbers them.

**Provider trait:** `authenticate`, `list_owned`, `scan_installed(dirs)`, `launch_spec`, `detect_running`, `capabilities`. Fallback tiers: official API, local files, third party, manual.

**Duplicate merging:** shared external ids first, then normalized title plus year or platform, then fuzzy matches that are suggestions only. Merges and splits are stored overrides and are always reversible.

## 4. Providers

**Steam**
- Local scan of `libraryfolders.vdf` and `appmanifest_*.acf`, always on.
- Launch via `steam://rungameid/<id>`, always available.
- Owned games and playtime via Web API `GetOwnedGames`: Steam OpenID sign-in plus a user-supplied free API key as the fallback, and the user's game details must be public.
- Running detection on Windows through `HKCU\Software\Valve\Steam\RunningAppID` plus the process tree.

**Epic**
- No official library API. Use **legendary** (GPL-3, Python) as a version-pinned sidecar for auth, owned list and launch. Run it with timeouts and treat its output as untrusted.
- Local scan of `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item`.
- Playtime is local only.

## 5. Profiles and encryption

- SQLCipher (`bundled-sqlcipher`, vendored OpenSSL on Windows), one DB per profile.
- **With PIN:** key = Argon2id(PIN, per-profile salt). Offer a one-time recovery key. A forgotten PIN without it is unrecoverable.
- **Without PIN:** random 256-bit key in the OS keychain (encrypted at rest, protected only by the OS account).
- Art and metadata caches live in a per-profile encrypted blob store.
- Inactivity lock zeroizes the key and returns to "Who's playing".
- Limitation: nothing protects against malware running as the same user while the profile is unlocked.

## 6. Metadata proxy (`services/gl-proxy`)

- Cloudflare Worker with KV (JSON), R2 (images) and D1 (id cross-reference).
- Holds the Twitch client secret and SteamGridDB key. The app ships no secrets.
- Rate-limits per client (IGDB is about 4 req/s) and caches aggressively.
- Returns only needed fields and resized art. Logs nothing identifying.
- The client sends only titles and platform or IGDB ids, never account data or the whole library. Requests are batched.
- Offline: the app uses its local cache and never blocks on the proxy.
- To do before launch: check IGDB, Twitch and SteamGridDB terms on caching and redistribution.

## 7. Feature requirements

**Pages**
- **Home:** continue playing, recently played, pinned.
- **Library:** virtualized grid, list and detail views. Sorting, filtering, tags, collections, smart collections, and hidden games.
- **Game:** hero art, synopsis, metadata, how long to beat, rating, playtime, screenshots, per-source tabs, consolidated settings and launch options, compat layer, ProtonDB tier.
- **Profile:** stats.
- **Settings:** all sections from the original list.

**Settings previews:** every settings page has a live preview that shows what the setting actually changes (art scale, particles, theme, display mode, TV safe area, controller layout, and so on). Settings are schema-driven. One declarative definition renders the control, the preview, the command palette entry and the search entry.

**Command palette:** global command registry (id, title, keywords, context predicate, action). Fuzzy search with a recency and frequency boost. Reachable by keyboard and controller.

**Display modes:** desktop, handheld and TV are density, scale and focus presets. TV adds a safe area. An optional fullscreen **shell mode** exists for handheld and TV.

**Controller:** `gilrs`, glyph detection (Xbox, PlayStation, Nintendo), remapping, deadzones, repeat rate, rumble, input tester. Navigation is spatial with explicit overrides.

**Launching**
- Pipeline: resolve source, apply settings layers (global, platform, per game), apply compat layer, spawn, supervise.
- Stop sends a graceful close, then force-kills after a timeout.
- On-play behavior (minimize, stay open, close) is configurable globally and per game.
- Playtime limits show a warning only.
- Hidden games: option to exclude from search, palette and stats, or only from library views.

**Transitions:** shared-element transitions where the same game appears on two pages, via a persistent layer root that tracks bounds by `GameId`. 150 to 250 ms, one easing curve, global reduced-motion switch.

## 8. Performance budgets

| Metric | Target |
|---|---|
| Cold start to interactive | < 400 ms (library paints from cache; sync runs after) |
| Navigation | no blocking work in a frame; transitions steady at 60 fps |
| Library with 5,000 games | smooth scroll; only visible cells hold textures |
| Idle CPU | about 0% when unfocused or minimized to tray |
| RAM idle | < 150 MB with a large library; textures LRU-evicted |

Methods: criterion benchmarks for DB, search, merge and art. Tracing spans for startup. Frame-time overlay in debug builds.

## 9. Roadmap

**Phase 0: spikes (risk-ordered)**
1. Art engine in GPUI: crisp scaling, upload cost, crossfade. Go or no-go on the image path.
2. gpui-base styling: button, list row, focus ring, glow, light/dark token swap.
3. 5k-item virtualized grid of cached cover textures.
4. Gamepad focus-navigation prototype.
5. SQLCipher build on Windows, plus CI on Windows, macOS and Linux.

**Phase 1: foundation.** Workspace, `gl-core`, `gl-store` (schema, migrations, profile manager), theme tokens, page shell and router, settings schema framework with previews, command registry and palette, fuzzy search, proxy scaffold.

**Phase 2: Steam vertical slice.** Steam provider (local scan, then API), manual add, Library page, Game page, launch and stop, playtime, running detection.

**Phase 3: Epic and breadth.** Epic provider, metadata aggregation, duplicate merging with override UI, directory scanning.

**Phase 4: experience.** Shared-element transitions, particles, Home page, collections and tags, screenshots, profile stats.

**Phase 5: devices and profiles.** Controller settings and full focus navigation, handheld and TV modes, shell mode, PIN and lock, tray and startup, compat layers.

**Phase 6: hardening.** Packaging (MSI/MSIX first, then DMG and AppImage/Flatpak), auto-update, accessibility pass, performance regression gates, docs. Later: GOG, Itch, Xbox, emulators.

## 10. Risks

1. Store APIs are uneven. Epic and others rely on unofficial routes and third-party tools, so expect maintenance.
2. API keys and terms: shipping keys is avoided by the proxy, but caching terms must be checked.
3. GPUI churn and weaker Windows/Linux polish. Pin a git revision and upgrade deliberately.
4. Accessibility: GPUI screen reader support is immature, and a custom-drawn dithered UI needs deliberate contrast and reduced-motion handling.
5. Playtime accuracy for store-launched games.

## Status

Based on what is in the repository (updated 2026-12-13).

| Phase | State |
|---|---|
| 0. Spikes | Done: art in GPUI is a go (docs/SPIKE-GPUI.md), gpui-base styling in `gl-ui::style`, SQLCipher behind the `sqlcipher` feature of `gl-store`, CI workflows written. Not recorded: 5k-item grid measurements, a UI gamepad prototype (the focus graph exists in `gl-input`). No CI run has completed yet, so macOS and Linux builds are unverified. |
| 1. Foundation | Mostly done: `gl-core`, `gl-store` (schema, migrations, profile manager), settings schema with previews, command registry, fuzzy search, proxy scaffold with tests. Theme tokens live in `gl-ui::style`; there is no separate `gl-theme` crate. |
| 2. Steam slice | Largely done: Steam local scan, API client, running detection (Windows), manual provider, Home/Library/Game pages, `gl-launch` pipeline with playtime. The app runs on `gl-backend::RealBackend` by default (`--demo` selects the demo backend), so the UI is wired to the live store and providers. |
| 3. Epic and breadth | Partly done: Epic manifests and legendary runner, `gl-metadata`, `gl-merge`. Merge and split from the game page (with dismissable suggestions) is done; merging with an arbitrary game needs a game picker. Directory scanning UI not done. |
| 4. Experience | Partly done: particles, Home and Profile pages, collections, tags and smart collections. Shared-element transitions and screenshots not done. |
| 5. Devices and profiles | Partly done: controller and focus code in `gl-input`, display mode detection, PIN and key handling in `gl-store`, autostart. Handheld/TV UI, shell mode, tray, compat layers not done. |
| 6. Hardening | Partly done: the release workflow builds a Windows zip and MSI (not yet run), updates are checked and downloaded but not applied, and accessibility is documented in ACCESSIBILITY.md. No perf gates (bench is informational). |
