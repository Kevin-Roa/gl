# Contributing

Before sending changes run, for the non-UI crates:

```sh
cargo fmt -p <crate> --check
cargo clippy -p <crate> --all-targets -- -D warnings
cargo test -p <crate>
```

`gl-store`, `gl-backend` and `gl-app` build with SQLCipher by default. On Windows run `. .\scripts\build-env.ps1` first (Strawberry Perl + NASM ahead of Git's perl; the first OpenSSL build takes about 7 minutes). Without the toolchain, add `--no-default-features` to get plain SQLite; the encryption-specific tests are skipped in that mode. `cargo test -p gl-backend` includes `tests/e2e.rs` (empty data dir, PIN profile, fixture Steam library, sync, merge, real fake-game launch and playtime). `scripts/e2e.ps1` runs it and also drives the real GUI for screenshots.

CI runs the same on Windows, Linux and macOS. Keep OS-specific code behind `cfg` in `gl-platform`, or in a small private function with a non-Windows fallback (as in `gl-providers/src/steam.rs`).

## Adding a provider

1. Add a module in `crates/gl-providers/src/` and implement `gl_core::Provider`. `id`, `name` and `capabilities` are required; implement `scan_installed` for local detection, and `list_owned` / `is_running` where the store allows. Unsupported methods return `Error::Unsupported`.
2. Put parsing in pure functions that take text, so they can be unit tested with fixtures (see `vdf.rs` and the manifest parsers in `epic.rs`). Treat external tool output as untrusted and use timeouts.
3. Register it in `default_registry()` in `registry.rs` and extend the registry test.
4. If it needs a new provider id constant, add it next to `ProviderId::STEAM` in `gl-core`.
5. Launch specs flow through `gl-launch`; add a case there if the store needs a URL scheme or helper rather than a direct executable.

## Providers

Ids are constants in `gl-providers` (`GOG_ID`, `ITCH_ID`, `XBOX_ID`, `EMU_ID`) next to the `ProviderId` ones in `gl-core`. Every provider can be switched off with `stores.<id>.enabled`, and `stores.<id>.folders` is passed as `ScanOptions::extra_dirs`. The sync loop in `gl-backend` reads these keys:

| Provider | Id | Installed games | Owned games | Settings |
|---|---|---|---|---|
| GOG | `gog` | Registry `HKLM\SOFTWARE\WOW6432Node\GOG.com\Games` (Windows); `goggame-*.info` files in `stores.gog.folders` (any OS) | Local GOG Galaxy database (`%ProgramData%\GOG.com\Galaxy\storage\galaxy-2.0.db`, read from a temp copy); `Unsupported` if absent | `stores.gog.folders` |
| itch.io | `itch` | `%APPDATA%\itch\db\butler.db` caves; folders in `stores.itch.folders` are scanned as plain game folders | `https://api.itch.io/profile/owned-keys` with the key | `stores.itch.api_key` (secret, needs the account connected), `stores.itch.folders` |
| Xbox | `xbox` | `XboxGames` folders on every drive (Windows only), plus `stores.xbox.folders`; package family names from `Get-AppxPackage` when available | none | `stores.xbox.folders` |
| Emulators | `emu` | ROMs found in each profile's `rom_dirs` | none | `stores.emu.profiles`: JSON array of `{id, name, exe, args_template, extensions, rom_dirs, platform}`; `"preset": "dolphin"` fills missing fields from a built-in preset (`retroarch`, `dolphin`, `pcsx2`, `rpcs3`, `ryujinx`, `yuzu`, `cemu`, `duckstation`, `mgba`, `snes9x`) |

Emulator `args_template` is split on spaces (double quotes group) before `{rom}`, `{rom_dir}` and `{title}` are substituted; `{rom}` is appended when the template has none. External ids are `<profile id>:<path relative to the ROM folder>`.

Database-backed providers (GOG Galaxy, itch) never open the original file: they copy it (with its WAL files) to a temp file and query defensively, because those schemas are internal to the apps. Test them with a small SQLite file built in the test.

## Adding a setting

1. Add a `Def` to `DEFS` in `crates/gl-ui/src/schema.rs`: a dotted `key`, section, label, help, `Kind` (Toggle, Choice, Range, Folders), default, `Preview` and search keywords. Palette and search entries come from the same definition.
2. Pick a `Preview` that shows what the setting changes; add a variant and renderer if none fits.
3. Read the value by key in the UI code. Per-game overrides layer over the global value.

## Art engine tuning

- Code lives in `crates/gl-art/src`: `generate.rs` (landscapes), `palette.rs` (hue ramps), `mask.rs` (fades), `bayer.rs` (quantizer).
- Per-game look derives from `GenParams::from_hash`; changing ranges there shifts every game, so check several ids.
- Measure with `cargo run --release -p gl-art --example bench`. Reference: a 1920x600 hero at scale 2 is about 2 ms/frame single threaded. CI prints the numbers as informational output.
- Keep generation deterministic for a given id and time so cached grids stay valid.
