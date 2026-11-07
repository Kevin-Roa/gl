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

### Encryption (SQLCipher, on by default)

Profile databases are encrypted with SQLCipher using a vendored OpenSSL, so the first build compiles OpenSSL (about 7 minutes) and needs Perl and (on Windows) NASM:

- **Windows:** Strawberry Perl and NASM must come before Git's perl on `PATH`. `winget install StrawberryPerl.StrawberryPerl NASM.NASM`, then in each shell:
  ```powershell
  . .\scripts\build-env.ps1     # prepends C:\Strawberry\perl\bin and C:\Strawberry\c\bin, or tells you what is missing
  cargo build --release -p gl-app
  ```
- **Linux:** `perl make` (plus the packages above). **macOS:** the system perl and make are enough.

No toolchain? Build plain, unencrypted SQLite for development with `cargo build -p gl-app --no-default-features` (also `cargo test -p gl-store --no-default-features`). The backend reports which one you have as the read-only setting `profile.encrypted`.

### Packaging, updates and offline mode

`.\scripts\package.ps1` builds the release exe (no console window, embedded icon) and writes `dist\gl-v<version>-windows-x86_64.zip` with a `.sha256`; add `-Installer` for a per-user MSI when WiX is installed. Tags (`v*`) run the same through `.github/workflows/release.yml`. Linux AppImage and macOS `.app` templates live in `packaging/`. Details in [docs/RELEASING.md](docs/RELEASING.md).

"Check now" in Updates settings queries GitHub Releases for the repo in the `updates.repo` setting (default: Cargo `repository`), honors the `stable`/`beta` channel, and verifies staged downloads against the release's `.sha256`. gl never replaces its running exe. The `general.offline` setting turns off all network use (metadata, owned-games APIs, update checks, uncached art).

### First run

With no profiles, gl opens a guided setup instead of an empty picker: welcome, profile name, color (live preview of the tinted art), optional PIN, recovery key (only if you set a PIN), library setup, done. It works with keyboard, mouse and controller in every display mode, and Esc / B goes back. Choosing a PIN encrypts the profile with a key derived from it; gl shows a one-time recovery key (copy button, and an "I saved my recovery key" box you must tick) because a forgotten PIN can only be recovered with that key. The library step lets you switch stores off and add games folders (written to `library.folders`; accounts and API keys stay in Settings > Stores). Finishing unlocks the new profile, starts the first sync and lands on Home. The same wizard, minus the welcome step, opens from "Add profile" on the profile picker.

For screenshots: `gl-app --page onboarding` (also `onboarding-name`, `-color`, `-pin`, `-pin-mismatch`, `-recovery`, `-library`, `-done`, `-add`, with optional `-tv`, `-handheld`, `-light`). Use an empty `GL_DATA_DIR` to see the real first run.

### Metadata proxy

`services/gl-proxy` is a Cloudflare Worker. See its [README](services/gl-proxy/README.md). `npm install && npm test` in that folder runs the tests.

## Docs

- [Plan and requirements](docs/PLAN.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Contributing](docs/CONTRIBUTING.md)
- [Releasing](docs/RELEASING.md)
- [GPUI spike notes](docs/SPIKE-GPUI.md)

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).

Created in [T3 Code](https://t3.codes).
