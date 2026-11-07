# Contributing

Before sending changes run, for the non-UI crates:

```sh
cargo fmt -p <crate> --check
cargo clippy -p <crate> --all-targets -- -D warnings
cargo test -p <crate>
```

CI runs the same on Windows, Linux and macOS. Keep OS-specific code behind `cfg` in `gl-platform`, or in a small private function with a non-Windows fallback (as in `gl-providers/src/steam.rs`).

## Adding a provider

1. Add a module in `crates/gl-providers/src/` and implement `gl_core::Provider`. `id`, `name` and `capabilities` are required; implement `scan_installed` for local detection, and `list_owned` / `is_running` where the store allows. Unsupported methods return `Error::Unsupported`.
2. Put parsing in pure functions that take text, so they can be unit tested with fixtures (see `vdf.rs` and the manifest parsers in `epic.rs`). Treat external tool output as untrusted and use timeouts.
3. Register it in `default_registry()` in `registry.rs` and extend the registry test.
4. If it needs a new provider id constant, add it next to `ProviderId::STEAM` in `gl-core`.
5. Launch specs flow through `gl-launch`; add a case there if the store needs a URL scheme or helper rather than a direct executable.

## Adding a setting

1. Add a `Def` to `DEFS` in `crates/gl-ui/src/schema.rs`: a dotted `key`, section, label, help, `Kind` (Toggle, Choice, Range, Folders), default, `Preview` and search keywords. Palette and search entries come from the same definition.
2. Pick a `Preview` that shows what the setting changes; add a variant and renderer if none fits.
3. Read the value by key in the UI code. Per-game overrides layer over the global value.

## Art engine tuning

- Code lives in `crates/gl-art/src`: `generate.rs` (landscapes), `palette.rs` (hue ramps), `mask.rs` (fades), `bayer.rs` (quantizer).
- Per-game look derives from `GenParams::from_hash`; changing ranges there shifts every game, so check several ids.
- Measure with `cargo run --release -p gl-art --example bench`. Reference: a 1920x600 hero at scale 2 is about 2 ms/frame single threaded. CI prints the numbers as informational output.
- Keep generation deterministic for a given id and time so cached grids stay valid.
