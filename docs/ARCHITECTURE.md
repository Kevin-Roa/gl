# Architecture

## Crate map

Only `gl-ui` and `gl-app` depend on GPUI; everything else is plain Rust.

| Crate | Role |
|---|---|
| `gl-core` | Shared types and contracts: `Game`, `Source`, ids, the `Provider` trait, `Error`, `stable_hash`. |
| `gl-art` | Dither engine: Bayer quantizer, `Palette`, `Mask`, generated landscapes, real-art quantizing, dissolve. No UI dependency. |
| `gl-store` | SQLite/SQLCipher database per profile, migrations, blob store, profile registry, key handling (Argon2id PIN, OS keychain). |
| `gl-log` | Logging: rotating redacted log files, level control, panic hook, recent-log reader. Plain Rust. |
| `gl-platform` | OS integration: paths, process spawn and supervision (Job Object / process group), power state, autostart, display mode detection. |
| `gl-providers` | `Provider` implementations (Steam, Epic, GOG, itch.io, Xbox, emulators, manual), VDF parser, `ProviderRegistry`. |
| `gl-metadata` | Metadata client: proxy mode or direct IGDB/SteamGridDB with user keys, plus a cache layer. |
| `gl-merge` | Duplicate detection and canonical game resolution (ids, normalized titles, fuzzy suggestions). |
| `gl-launch` | Launch pipeline: resolve source, apply settings layers, spawn, supervise sessions, playtime, limits. |
| `gl-input` | Gamepad (`gilrs`), focus graph, command registry, fuzzy search. |
| `gl-ui` | GPUI views, pages, style layer, settings schema, particles, art widgets. |
| `gl-app` | Binary. |
| `services/gl-proxy` | Cloudflare Worker (IGDB + SteamGridDB, KV/R2/Durable Object). |

## Data flow

```
providers --scan/list--> DiscoveredGame --gl-merge--> Game + Sources --gl-store--> per-profile DB
                                                          ^                            |
gl-metadata (proxy or user keys, cached) -- metadata/art -+                            v
                                                                       gl-ui reads cached rows
gl-art <- palette hue + cover image or game-id hash ----------------> RGBA frames -> GPUI
gl-launch: Source + settings layers -> gl-platform spawn -> session -> PlaySession rows in gl-store
```

1. On start the library paints from the store cache; syncs run afterwards.
2. Each provider scans local files only if this profile opted in (connected account, `stores.<id>.enabled`, or explicit `stores.<id>.folders`; emulators follow `emu.config`) and optionally lists owned games via its API. Profiles are a hard isolation boundary: a new profile has zero games and Home/Library show an empty state (`pages/empty.rs`) pointing at library folders, stores and emulators.
3. Discovered games are merged into canonical `Game`s with one `Source` per owned copy. User overrides live separately, so re-syncs never clobber them.
4. `gl-metadata` enriches games by title or IGDB id. It sends only titles and ids, never account data.
5. The UI turns art into a `LevelGrid` (levels 0..=4) with a 4-colour palette; one renderer produces RGBA, which is pre-scaled nearest-neighbour and painted 1:1 by GPUI (see SPIKE-GPUI.md).
6. Launching goes through `gl-launch`, which uses `gl-platform` for the process tree. Stop sends a graceful close, then kills after a grace period.

## First-run onboarding

`gl-ui/src/onboarding.rs` is the pure wizard (steps, name/PIN validation, transitions, the settings the library step writes); `pages/onboarding.rs` renders it over the profile-picker route and calls `Backend::create_profile_full` (name, hue, optional PIN; returns the one-time recovery key), then `unlock_profile`, settings and `sync`. Library choices are held in the wizard and written after unlock because settings live in the profile database. `RealBackend::sync` coalesces a request made during a running sync into one follow-up run so those settings are picked up.

## Art caching

Art is cached in three layers so scrolling and restarts never decode or dither on the UI thread:

1. `gl-backend/src/art.rs` decodes sources off-thread into 8-bit luma and persists the result under `<data>/cache/art/<profile>/` (keyed by game id, kind and a hash of the source bytes). Visible requests use a high-priority queue (newest first); a preloader warms the whole library at low priority after unlock and after each sync. A separate `art_counter` signals arrivals without a full library refresh.
2. `gl-ui/src/gridcache.rs` holds dithered `LevelGrid`s (key: id, variant, grid size, mask, light/dark) in memory and in `<data>/cache/grids/<profile>/`. The previous session's grids are read back at startup and shown immediately, then verified against the decoded image and recomputed only if the art changed.
3. `ImageCache` keeps the rendered textures (LRU). While a grid is pending it paints a flat placeholder and the app repaints when `GridCache::done()` ticks.

Real art is placed, not stretched: `art::placement` crops it to the header (cover) or fits it inside a card (contain, with at most a 10% margin, cropping only the overflow). The hero grid carries extra columns on each side, and panning (cursor parallax plus ambient drift) slides a window over it in whole physical pixels, so the dither moves with the picture and the edges never stretch. `theme.art_tint` off renders real art in its own colours: `ArtImage::chroma` is a small RGB copy (disk cache `GLA2`) that supplies colour while full-size luma supplies detail, giving a `LevelGrid` with `colors`; the game's hue still tints particles, glow and accents.

Scrollbars: `components::scrollbar` / `scrollbar_list` (implemented in `scrollbar.rs`) are thin overlay bars that fade after inactivity and can be dragged. Add one as a child of the `.relative()` container around the scrolling element.

## Game page data

Details come from IGDB (proxy or user keys) when configured, and otherwise from the public Steam store API for games with a Steam copy (`gl-backend/src/steaminfo.rs`; only the app id is sent, and `general.offline` disables it). Fetched values only fill empty fields (`ProfileDb::fill_game_details`). User data lives apart from fetched rows so re-syncs never touch it: tags (the `Favorite` tag marks favourites), collections, notes (`game.<id>.notes`), metadata edits (`game.<id>.edit`, plus title and summary in the override table) and art overrides. Cover and header art are overridden independently (`game.<id>.art.cover|hero`: a local file, or a downloaded candidate kept in the blob store).

## Page chrome

Pages hand their hint bar to the root with `AppRoot::pin_hints`; the root draws it in a footer so it is always at the bottom of the window. Neutral colours come from a colour scheme (`style::SCHEMES`, chosen by `theme.scheme`; each has a dark and a light variant picked by `theme.mode`). To add a scheme, add a row there and an option in the `theme.scheme` schema entry; the contrast tests check every scheme in both modes. The page background is `Theme::content_bg`, the neutral background pulled toward a dark shade of the current game's art colour, and the shared art layer uses the same colour so they blend. Home reserves `home_recent_height` for the pinned recently-played row and gives the rest to the selected game.

## Window chrome and profile menu

On Windows and macOS the OS title bar is hidden (`TitlebarOptions::appears_transparent`, `gl_ui::menu::CUSTOM_CHROME`) and the top bar is the app bar. Its spacer is a `WindowControlArea::Drag` region and `menu.rs` draws min/max/close with `Min`/`Max`/`Close` control areas, so Windows performs drag, double-click maximize, snap layouts and the button actions itself. The picker route (no top bar) gets a slim overlay strip with the same drag area and buttons. Other platforms keep native decorations.

The profile button toggles `AppRoot::menu` (`menu.rs`): view profile, switch profile (sub-list), lock, Settings, Stores & accounts, Emulators, check for updates, quit. While open it takes over `dispatch_nav` like the palette; `top-profile` is a chrome focus node so a controller can reach it.

## Settings

Settings are declared once in `gl-ui/src/schema.rs` (`DEFS`). One `Def` drives the control, its live preview, the command palette entry and the search entry.

A `Def` can be placed under a sub-heading with `.group(..)` (rows with the same consecutive group share one heading). The live preview pane only appears for sections where something feeds it (`section_preview`) or while a setting with a preview is hovered.

A `Def` can depend on other settings (`.when(key, value)`); `Prefs::visible` hides its row, in the section and in search, while the dependency does not match (for example Art scale needs Dithering, which needs Palette quantization). Dependencies are not chained.

The Cache section (`pages/settings.rs::cache_pane`, state in `cache_ui.rs`) shows per-cache sizes from `Backend::cache_usage`, clears with an inline confirmation (`cache_clear`), and `cache_prune` applies the `cache.*` size/age limits on unlock and when they change. `gl-backend/src/cachectl.rs` does the work: art and grid files plus blob store prefixes (`mc/` metadata; user-picked `art-override/` images are never cleared).

## Storage and encryption

One database per profile. The file is encrypted with SQLCipher (default feature `sqlcipher`) using a 256-bit data key: Argon2id from a PIN, or a random key in the OS keychain. Contributors can opt out with `--no-default-features`, which gives plain SQLite. `RealBackend` reports the result as the read-only setting `profile.encrypted`.

## Linked store accounts

`gl-providers/src/link.rs` has one `AccountLinker` per store (Steam key + SteamID/vanity, itch API key, GOG OAuth paste-code, Epic via legendary, Xbox label only) over a mockable `Transport`. `gl-backend/src/linking.rs` stores each account as a row in the profile database (non-secret config and sync status) with secrets in the keychain under the profile id, so accounts and credentials are per profile and a store can have several. Sync lists each account's owned games; games already known locally are merged into that entry, the rest become not-installed sources (badge in the library) with `Backend::install_game` opening a store deep link (e.g. `steam://install/<id>`).

## Emulators

`gl-providers/src/emulator.rs` (+ `systems`, `presets`, `detect`) holds the model, scanner and launch resolution; the config is the `emu.config` profile setting. `gl-backend/src/emu.rs` re-resolves an emulator game command at launch (so overrides apply without a rescan) and adds an IGDB platform hint to metadata lookups. The UI is `gl-ui/src/pages/emulators.rs`, driven by `Backend::emu_*`. See EMULATORS.md.

## Library organisation

The library has a left sidebar (`pages/library_sidebar.rs`): All games, built-in and saved smart collections, manual collections and tags. `pages/org.rs` holds the state (`OrgState`, the selected `Scope`) and `refresh_library` narrows rows to the scope via `org_apply`. Manual collections and tags are rows in the profile database; smart collections are JSON in the `library.smart` profile setting (`Backend::smart_collections`). The rules engine is the pure `gl-ui/src/rules.rs` (rules and nested groups, match-all/any; incomplete rules are ignored). `pages/rule_editor.rs` is the builder modal: name and icon, rule cards (field, operator, value) in nestable groups, and a live preview with match count and sample covers. It is modal for focus (`fx_nodes` keeps only `re-*` nodes, Back closes it). Rule fields beyond the basic row (series, themes, features, platforms, age rating, exact release date, date added) live in the per-game `game.<id>.info` JSON setting (`gl-backend/src/extras.rs`, filled from IGDB and the Steam store, no schema change) and reach rules through `GameRow::extra`. Completion status is derived from play history and the Completed/Backlog/Dropped tags. "Save filters as smart collection" seeds the editor with `rules::from_filter`. Right-click a game for `pages/game_menu.rs` (favorite, collections, tags). `ViewMode::Shelf` (`pages/shelf.rs`) shows one wrapping, vertically scrolling shelf per collection. The sidebar side, section order and shelf order/visibility are set in Settings > Library layout (`pages/layout_pane.rs`, pure helpers in `layout.rs`; keys `library.sidebar_side|sidebar_order|shelf_order|shelf_hidden`, written with `set_pref_quiet`). The selected collection or smart collection row shows Edit (like a selected platform's Make collection): manual collections open `pages/coll_editor.rs` (rename/delete), smart ones the rule editor.

Every destructive action (delete collection, smart collection or profile; remove emulator or linked account; reset settings) goes through `pages/confirm.rs`: `ask_confirm(.., ConfirmAction)` opens a focus-trapping dialog (`cf-*` nodes, Cancel focused by default) and the action runs only on accept.

## Duplicates (merge and split)

`gl-merge` plans automatic matches during sync; fuzzy title matches are only suggestions, written to the `merge.suggestions` profile setting. The user's decisions are rows in the store's `merge_overrides` table, which sync turns back into `gl_merge::Overrides`, so a re-sync never undoes them.

- `ProfileDb::merge_games(from, into)` moves the sources, play sessions, tags and collection memberships, records a `merge` row between each moved source and one of the target's, and deletes the `from` game, all in one transaction (sessions must move first because they cascade on game delete). `ProfileDb::split_source` moves one source into a new game and records a `split` row paired with itself, so only that source is kept apart.
- `gl-backend/src/dupes.rs` is the backend side. A split picks a fresh game id (the id `gl_merge` gives a game's first copy is the game's own id). Merging keeps the absorbed game's notes by appending them to the target's. Dismissed pairs are the sorted `merge.dismissed` setting; entries that no longer exist are filtered out when the suggestions are read.
- UI: `GameDetail::duplicates` feeds the "Possible duplicates" card on the game page (Merge into this game, Not the same). The Owned on card shows Split on each copy once a game has more than one. Both are reversible, so they use a toast rather than the confirm dialog. Backend methods: `merge_games`, `split_source`, `dismiss_duplicate`.
- Not built yet: merging with an arbitrary game that no suggestion points at (needs a game picker).

## Game settings dialog

`pages/game_modal.rs` holds the per-game settings dialog (launch settings, tags and collections, artwork, details as tabs). State is `AppRoot::gm`, so it opens over any page: the game page's options menu, the gear on library/home cards and list rows (`gear_button`), the Settings buttons on Home and the library detail panel, and the `G` key. While open it traps focus (`fx_nodes` keeps only `gm-*` nodes, `gml-*` in the artwork lightbox) and takes over `dispatch_nav` (Back closes the lightbox, then the dialog; the shoulder buttons switch tabs; a backdrop click closes). The Artwork tab lists the current art plus fetched options per kind; previews come from `Backend::art_preview` (disk-cached, loaded in the background a few at a time) and clicking one opens a lightbox with a Use this button. `Backend::art_choice_url` says which option is applied.

## Logging and diagnostics

`gl-log` owns the `tracing` subscriber; every other crate just uses the `tracing` macros (`info!`, `warn!`, `debug!`, spans) and never installs a subscriber. `gl-app` calls `gl_log::init(&dirs.logs())` first thing in `main`, before the real backend or any window exists.

- **Files**: `<data>/logs/gl.YYYY-MM-DD.log`, rotated daily, at most 7 files and 40 MB in total (older files are pruned at start). Debug builds also write to stderr.
- **Filter**: `GL_LOG`, then `RUST_LOG`, accept any `EnvFilter` spec (for example `GL_LOG=gl_backend=trace,warn`) and win over the setting. Otherwise the Settings > Diagnostics `diagnostics.log_level` (error, warn, info, debug, trace; default info) applies to the gl crates with everything else at warn. Changing it reloads the filter live and is mirrored to `<data>/logs/level` so it applies from the next start, before any profile is unlocked.
- **Redaction**: `gl_log::redact` is applied to every byte written to any sink, so a stray `{url}` or `{:?}` cannot leak. It masks `key=`/`token`/`secret`/`password`/`pin`/`recovery_key` style pairs (query strings, JSON, headers), Bearer/Basic credentials, `Cookie:` lines, URL userinfo, one-time `code`/`state` query params and bare 32-hex strings (Steam Web API keys). Still prefer not to log secrets at all: link flows log field names only, and HTTP logs show host and path without the query string.
- **Panics**: a panic hook logs message, thread, location and a forced backtrace at `error` (target `panic`), then runs the default hook.
- **What is instrumented**: sync (`sync` span with profile; per-provider scan and owned-list counts and timings, linked-account results, merge totals, notes), HTTP requests (method, host/path, status, duration; metadata, link transport, Steam, itch), account link/unlink/browser sign-in, art fetches (game, kind, url, bytes, duration, failures), profile unlock/lock, and database migrations. Routine per-request events are `debug`; results and failures are `info`/`warn`/`error`.
- **UI**: `gl-ui/src/pages/logs.rs` renders the Diagnostics section (level setting from the schema, Open logs folder, Copy recent log, Refresh, a level filter and the last 200 lines newest first, colour-coded). Viewer state is UI-thread local rather than in `SettingsState`. It reads files through `gl_log::recent_lines`, so it works the same for the demo backend.
