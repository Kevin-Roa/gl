# Releasing

## Cut a release

1. Bump `[workspace.package] version` in `Cargo.toml` (semver, for example `0.2.0` or `0.3.0-beta.1`).
2. Set `repository = "https://github.com/<owner>/<repo>"` there too, or the built-in update check has nothing to ask (see below).
3. Tag and push: `git tag v0.2.0 && git push origin v0.2.0`.
4. `.github/workflows/release.yml` builds on `windows-latest` and creates a **draft** GitHub release with:
   - `gl-v<version>-windows-x86_64.zip` (`gl-v.../gl.exe`, `LICENSE`, `README.md`) and its `.sha256`
   - `gl-v<version>-windows-x86_64.msi` and its `.sha256` (when WiX could be installed)
   - `SHA256SUMS.txt` covering the zip and MSI
5. Review the draft, write the notes, publish. A tag containing `-` (for example `v0.3.0-beta.1`) is marked as a pre-release.

The workflow fails if the tag and the Cargo version disagree.

## Build packages locally

```powershell
.\scripts\package.ps1              # build (sets up Perl/NASM via build-env.ps1 if needed) and write dist\*.zip + .sha256
.\scripts\package.ps1 -Installer   # also dist\*.msi when the `wix` tool is on PATH
.\scripts\package.ps1 -SkipBuild   # reuse target\release\gl-app.exe
```

Add `/dist` to `.gitignore` if it is not already there.

### Windows details

- The release exe uses the GUI subsystem (`#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`), so there is no console window. Debug builds keep the console. As a consequence `eprintln!` output is invisible in release builds.
- The icon and version resource are embedded by `crates/gl-app/build.rs` with the `winresource` crate from `assets/icon.ico`. If the resource compiler is missing the build prints a warning and produces an exe without icon. Regenerate the icon with `python scripts/make-icon.py` (needs Pillow; it redraws the design of `assets/icon.svg`, keep them in sync).
- The installer is `packaging/windows/gl.wxs` (WiX v4): per-user (`%LOCALAPPDATA%\Programs\gl`, no admin prompt), Start menu shortcut, `MajorUpgrade` with a fixed `UpgradeCode` (never change it). Install the tool with `dotnet tool install --global wix`. The definition has not been built on a machine without the .NET SDK yet, so the first tagged run is its first real test; use `workflow_dispatch` to try it before tagging. The MSI is unsigned, so SmartScreen will warn.

### Linux and macOS (stubs, not built in CI)

- `packaging/linux/gl.desktop` and `packaging/linux/build-appimage.sh`: assemble an AppDir and run `appimagetool`. Needs `assets/icon.png` (export from the SVG).
- `packaging/macos/Info.plist` (template, `@VERSION@`) and `packaging/macos/build-app.sh`: wrap the binary in `gl.app` and zip it. Unsigned and not notarized; needs `assets/icon.icns`.

Both write `dist/gl-v<version>-<os>-<arch>.*` plus a `.sha256`, matching what the updater looks for.

## Updates

The settings page's "Check now" calls `RealBackend::check_updates`:

- It asks the GitHub Releases API (`/repos/<owner>/<repo>/releases`) for the repository in the `updates.repo` setting (`owner/name` or a github.com URL). Without that setting it uses `GL_UPDATE_REPO` (build-time env) or Cargo's `repository`. If all are empty it says updates are not set up and sends nothing.
- It compares semver with the running version (`CARGO_PKG_VERSION`). `updates.channel` of `stable` ignores pre-releases and drafts; `beta` also considers pre-releases.
- The message includes the release notes URL and the download URL of the asset for this OS (Windows: a `.zip` whose name contains `windows`, preferring `x86_64`).
- `general.offline = true` skips the request.

`RealBackend::stage_update()` additionally downloads that archive to `<data dir>/updates/<version>/`, verifies it against the release's `<asset>.sha256` file (a mismatch deletes the download and fails; with no checksum asset it says it is unverified) and tells the user to close gl and extract or run it. gl never replaces its own running exe. Settings > Updates has "Check now" and, once a check finds a newer version, "Download update" (`Backend::stage_update`, run off the UI thread; both are disabled in offline mode). `Backend::update_available` reports the version the last check found.

To keep updates working, always attach the zip with its `.sha256` and keep the `gl-v<version>-windows-x86_64.zip` naming.

## Offline mode

`general.offline` (a profile setting) stops all network use: metadata lookups, owned-games APIs, the update check and art downloads. Art already in the profile's cache is still shown. `sync_status()` reports "Offline mode" while idle and sync notes say what was skipped. The `gl-ui` settings schema does not list the toggle yet; until it does the key can be set through `setting_set`.
