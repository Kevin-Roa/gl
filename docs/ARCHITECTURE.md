# Architecture

## Crate map

Only `gl-ui` and `gl-app` depend on GPUI; everything else is plain Rust.

| Crate | Role |
|---|---|
| `gl-core` | Shared types and contracts: `Game`, `Source`, ids, the `Provider` trait, `Error`, `stable_hash`. |
| `gl-art` | Dither engine: Bayer quantizer, `Palette`, `Mask`, generated landscapes, real-art quantizing, dissolve. No UI dependency. |
| `gl-store` | SQLite/SQLCipher database per profile, migrations, blob store, profile registry, key handling (Argon2id PIN, OS keychain). |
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
2. Each provider scans local files (always) and optionally lists owned games via its API.
3. Discovered games are merged into canonical `Game`s with one `Source` per owned copy. User overrides live separately, so re-syncs never clobber them.
4. `gl-metadata` enriches games by title or IGDB id. It sends only titles and ids, never account data.
5. The UI turns art into a `LevelGrid` (levels 0..=4) with a 4-colour palette; one renderer produces RGBA, which is pre-scaled nearest-neighbour and painted 1:1 by GPUI (see SPIKE-GPUI.md).
6. Launching goes through `gl-launch`, which uses `gl-platform` for the process tree. Stop sends a graceful close, then kills after a grace period.

## First-run onboarding

`gl-ui/src/onboarding.rs` is the pure wizard (steps, name/PIN validation, transitions, the settings the library step writes); `pages/onboarding.rs` renders it over the profile-picker route and calls `Backend::create_profile_full` (name, hue, optional PIN; returns the one-time recovery key), then `unlock_profile`, settings and `sync`. Library choices are held in the wizard and written after unlock because settings live in the profile database. `RealBackend::sync` coalesces a request made during a running sync into one follow-up run so those settings are picked up.

## Settings

Settings are declared once in `gl-ui/src/schema.rs` (`DEFS`). One `Def` drives the control, its live preview, the command palette entry and the search entry.

## Storage and encryption

One database per profile. The file is encrypted with SQLCipher (default feature `sqlcipher`) using a 256-bit data key: Argon2id from a PIN, or a random key in the OS keychain. Contributors can opt out with `--no-default-features`, which gives plain SQLite. `RealBackend` reports the result as the read-only setting `profile.encrypted`.

## Linked store accounts

`gl-providers/src/link.rs` has one `AccountLinker` per store (Steam key + SteamID/vanity, itch API key, GOG OAuth paste-code, Epic via legendary, Xbox label only) over a mockable `Transport`. `gl-backend/src/linking.rs` stores each account as a row in the profile database (non-secret config and sync status) with secrets in the keychain under the profile id, so accounts and credentials are per profile and a store can have several. Sync lists each account's owned games; games already known locally are merged into that entry, the rest become not-installed sources (badge in the library) with `Backend::install_game` opening a store deep link (e.g. `steam://install/<id>`).
