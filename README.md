<img src="assets/icon.svg" width="64" height="64" alt="">

# gl

A local-first, cross-platform game hub. gl gathers your game libraries from many stores and emulators, merges duplicate titles, and gives each game one place for settings and launching. The UI is dithered, tinted per game, and fast.

Status: early development, with no published release yet, so you build it from source. Windows 11 is the primary target. The code keeps OS specifics behind `gl-platform`, but macOS and Linux builds are unverified. See [docs/PLAN.md](docs/PLAN.md) for the plan and what is built.

## Features

**Libraries**
- Finds installed games from Steam, Epic, GOG, itch.io, Xbox, Amazon, Humble, Ubisoft, EA and Battle.net, plus emulator ROMs and manual entries. Detection for some stores is Windows only.
- Lists owned games you have not installed for Steam (with your Web API key), Epic (through legendary), GOG and itch.io. A store can have several accounts.
- Merges duplicate copies of a game by shared ids, then normalized title. Merges and splits are reversible.
- Collections, tags, rule-based smart collections and a shelf view.

**Playing**
- Launches games, supervises the process tree, stops them cleanly and tracks playtime.
- Emulator setup with presets and auto-detection ([docs/EMULATORS.md](docs/EMULATORS.md)).
- Per-game settings, artwork picker, notes and metadata edits.

**Interface**
- Dithered art, real or a generated landscape per game, with palette tinting, particles and light and dark color schemes.
- Keyboard, mouse and controller navigation, command palette, desktop, handheld and TV display modes.
- No screen reader support yet; see [docs/ACCESSIBILITY.md](docs/ACCESSIBILITY.md).

**Privacy**
- Local-first, no telemetry, and an offline mode that stops all network use.
- One database per profile, encrypted with SQLCipher, with an optional PIN.

## Metadata and art

Without any setup, games with a Steam copy get details from the public Steam store and games with no art get a generated landscape. For IGDB and SteamGridDB data, add your own API keys in Settings, or deploy the caching proxy in [services/gl-proxy](services/gl-proxy/README.md) and set `GL_PROXY_URL` to it. No hosted proxy is provided.

## Build and run

Requires a recent stable Rust (edition 2024). On Windows, set up the encryption toolchain below first.

```sh
cargo run -p gl-app --release              # the app
cargo run -p gl-app --release -- --demo    # sample data instead of your libraries
cargo test -p gl-art -p gl-core -p gl-store -p gl-providers -p gl-platform \
           -p gl-launch -p gl-merge -p gl-input -p gl-metadata -p gl-log
cargo test -p gl-ui -p gl-backend
cargo run --release -p gl-art --example bench
```

`GL_DATA_DIR` moves the data directory, which is handy for trying the first run again.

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

### Packaging and updates

`.\scripts\package.ps1` builds the release exe and writes `dist\gl-v<version>-windows-x86_64.zip` with a `.sha256`; add `-Installer` for a per-user MSI when WiX is installed. Pushing a `v*` tag runs the same through CI and drafts a GitHub release. "Check now" in Updates settings looks for a newer release, and gl never replaces its own running exe. Details are in [docs/RELEASING.md](docs/RELEASING.md).

## Docs

- [Plan and requirements](docs/PLAN.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Emulators](docs/EMULATORS.md)
- [Accessibility](docs/ACCESSIBILITY.md)
- [Contributing](docs/CONTRIBUTING.md)
- [Releasing](docs/RELEASING.md)
- [GPUI spike notes](docs/SPIKE-GPUI.md)

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).

Created in [T3 Code](https://t3.codes).
