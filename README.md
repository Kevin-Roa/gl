<img src="assets/icon.svg" width="64" height="64" alt="">

# gl

A local-first, cross-platform game hub. gl gathers your libraries from Steam, Epic and manual entries, merges duplicate titles, and gives each game one place for settings and launching. The UI is dithered, tinted per game, and fast.

Status: early development. Windows 11 is the primary target; the code is OS-agnostic behind traits in `gl-platform`. See [docs/PLAN.md](docs/PLAN.md) for the plan and its Status section for what is built.

## Features

- Steam (local scan, owned games via Web API, running detection) and Epic (local manifests, legendary sidecar) providers, plus manual entries.
- Duplicate merging by shared ids, then normalized title; merges and splits are reversible overrides.
- Metadata and art from IGDB and SteamGridDB through a caching proxy (`services/gl-proxy`), or your own keys. Offline use falls back to the local cache.
- Dithered art engine: real art or a generated landscape per game, palette tinting, parallax, particles, light and dark themes.
- Per-profile database, optionally encrypted with SQLCipher, with optional PIN.
- Schema-driven settings with live previews, command palette, controller navigation.
- Launch pipeline with process-tree supervision, graceful stop, playtime tracking. No telemetry.

## Build and run

Requires a recent stable Rust (edition 2024).

```sh
cargo run -p gl-app --release              # full app
cargo run -p gl-app --release -- --spike   # bare art spike window
cargo test -p gl-art -p gl-core -p gl-store -p gl-providers -p gl-platform \
           -p gl-launch -p gl-merge -p gl-input -p gl-metadata
cargo run --release -p gl-art --example bench
```

Linux needs GPUI's system libraries, for example on Debian/Ubuntu:
`build-essential clang cmake pkg-config libasound2-dev libfontconfig-dev libwayland-dev libx11-xcb-dev libxkbcommon-dev libxkbcommon-x11-dev libvulkan-dev libssl-dev libzstd-dev libdbus-1-dev libudev-dev`.

### Optional: SQLCipher

Databases are plain SQLite by default. Enable encryption with the `sqlcipher` feature of `gl-store` (vendored OpenSSL):

```sh
cargo test -p gl-store --features sqlcipher
```

On Windows this needs Strawberry Perl and NASM on `PATH` (plus MSVC). Without them the OpenSSL build fails.

### Metadata proxy

`services/gl-proxy` is a Cloudflare Worker. See its [README](services/gl-proxy/README.md). `npm install && npm test` in that folder runs the tests.

## Docs

- [Plan and requirements](docs/PLAN.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Contributing](docs/CONTRIBUTING.md)
- [GPUI spike notes](docs/SPIKE-GPUI.md)

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).

Created in [T3 Code](https://t3.codes).
