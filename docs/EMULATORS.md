# Emulators

How gl turns a folder of ROMs into launchable library games.

## Model

Four small concepts. All of them are plain data in one per-profile setting, `emu.config` (JSON), so they ride along with profile backup, PIN encryption and `settings_all`.

| Concept | What it is |
|---|---|
| **System** | A platform such as "Super Nintendo" or "GameCube". A built-in table (`emulator/systems.rs`) gives each system an id, display name, ROM extensions, folder-name aliases and an IGDB platform id. Systems are not user-editable; the special system `other` takes its extensions from the folder. |
| **Emulator** | A program that can run one or more systems: name, `exe` path, an `args` template, the systems it runs, optional per-system args and (RetroArch) per-system cores. Created from a **preset** or from scratch. |
| **ROM folder** | A directory plus a system id (or `auto`) and an optional emulator pin. The scanner walks it (depth 6, 200k entries max). |
| **Config** | The emulators, the folders, `defaults` (system -> emulator id) and `overrides` (game external id -> emulator id). |

```json
{
  "emulators": [
    {"id":"dolphin","name":"Dolphin","preset":"dolphin","exe":"C:/Emu/Dolphin/Dolphin.exe",
     "args":"-b -e \"{rom}\"","systems":["gamecube","wii"]},
    {"id":"retroarch","name":"RetroArch","preset":"retroarch","exe":"C:/RetroArch/retroarch.exe",
     "args":"-f -L \"{core}\" \"{rom}\"","systems":["nes","snes"],
     "cores":{"snes":"snes9x_libretro"}}
  ],
  "folders": [
    {"path":"D:/Roms/GameCube","system":"gamecube"},
    {"path":"D:/Roms/Mixed","system":"auto"}
  ],
  "defaults": {"snes":"retroarch"},
  "overrides": {"snes:Chrono Trigger.sfc":"mesen"}
}
```

Everything is optional; an empty or missing config means "no emulators". The legacy `stores.emu.profiles` setting is still read once, converted in memory, when `emu.config` does not exist.

## Argument templates

Splitting happens first (whitespace separates, double quotes group), then placeholders are substituted, so a ROM path with spaces is always one argument and values are never re-parsed.

| Placeholder | Value |
|---|---|
| `{rom}` | Absolute ROM path. If the template has no `{rom}`, it is appended as the last argument. |
| `{rom_dir}` | Directory containing the ROM |
| `{rom_name}` | File name without extension |
| `{title}` | Cleaned game title |
| `{system}` | System id, for example `snes` |
| `{core}` | Resolved RetroArch core path (see below); empty if none |
| `{emu_dir}` | Directory of the emulator exe |

A per-system args override (`system_args`) wins over `args`. The working directory is the emulator's directory.

RetroArch cores: `cores[system]` is either an absolute path or a bare core name such as `snes9x_libretro`, which resolves to `<emu_dir>/cores/<name>.dll|.so|.dylib` for the host OS. The RetroArch preset ships a default core name per system.

## Systems and detection

Each ROM folder has a system or `auto`.

* A fixed system accepts that system's extensions.
* `auto` decides per file. An extension that belongs to exactly one system (`.sfc`, `.gba`, `.nsp`, `.wbfs`) decides alone. Ambiguous extensions (`.iso`, `.bin`, `.cue`, `.chd`, `.zip`, `.7z`, `.rvz`) are resolved by the folder names on the path below the root and the root name itself (`PS2`, `playstation 2`, `snes`, `Super Nintendo`, ...). A file that cannot be placed is skipped.
* Files in the same folder sharing a stem keep only the extension listed first for the system (`.cue` beats `.bin`, `.m3u` beats `.cue`).

## Presets

`emulator/presets.rs`: id, name, exe candidates per OS, default args, systems, default cores, install-location hints. Included: RetroArch, Dolphin, PCSX2, RPCS3, Cemu, Ryujinx, Yuzu forks (Suyu/Sudachi/Citron share the yuzu args), Citra and Azahar, Lime3DS, DuckStation, PPSSPP, mGBA, melonDS, Snes9x, Mesen, Flycast, xemu, Xenia, mupen64plus/Project64, Vita3K. A preset is only defaults; the user can always edit or build a custom emulator.

## Auto-detection

`emulator/detect.rs` looks for each preset's exe in a small list of well-known places per OS (Program Files, `%LOCALAPPDATA%\Programs`, `%USERPROFILE%\Emulation`, `C:\Emulation`, `/Applications`, `~/Applications`, `/usr/bin`, `/usr/local/bin`, `~/.local/bin`, Flatpak exports, AppImages in `~/Applications`) and on `PATH`. It is a pure function of an injected environment (directories, `PATH`, a file-exists predicate), so it is unit tested without touching the disk. Detection never launches anything. The UI shows detected emulators with an "Add" button which creates the emulator from the preset with `exe` filled in.

## ROM scanning

`EmulatorProvider::scan_installed` walks each folder and yields one `DiscoveredGame` per ROM:

* `external_id`: `<system>:<path relative to the folder root, / separated>`. It does not contain the emulator, so switching emulators never loses playtime, tags or art.
* Title: filename cleanup (`title_from_filename`) strips `(USA)`/`[!]` tags, converts `_`, moves a trailing `, The` to the front.
* `install_path`: the ROM. `size_bytes`: file size. `installed`: true.
* `launch`: resolved through the config (below). If no emulator can run the system the game is still listed, with `LaunchSpec::Provider` and launching explains what to set up.
* Games merge by normalized title like other sources, so "Super Mario World" on SNES and a store copy of a different game never clash, but the same ROM present twice merges.

## Choosing the emulator

For a ROM with external id `system:rel`, resolution order:

1. `overrides["system:rel"]` (per-game override)
2. The ROM folder's pinned emulator
3. `defaults[system]`
4. The first emulator that lists the system

Resolution happens at scan time (so the stored `LaunchSpec` is accurate) and again at launch time in `gl-backend` (so a changed override or default applies without a rescan). Launching then goes through the normal `gl-launch` path: `Launcher::launch` receives an `Exe` spec, the per-game launch options still add extra args, `on_play` and playtime tracking work unchanged, and stopping the emulator ends the session.

## Art lookup

ROM titles are cleaned before metadata lookup. The sync adds a platform hint `{provider: "igdb_platform", id: <IGDB platform id>}` to the lookup query for emulator games; the direct IGDB client uses it to restrict the title search to that platform, which turns "Mario Kart" on three platforms into the right cover. Without keys, games use the generated landscape art as usual.

## Settings page

Settings > Emulators (rationale in EMULATORS-UX.md). A status header (library summary, problems, **Rescan ROMs**; a three step checklist while nothing is set up) over a segmented control with three views:

1. **Systems**: master list of systems that have games or a folder (count, assigned emulator, status badge, problems first) and a detail pane with the emulator chips (sets the default for the system), presets that could run it when none can, and its ROM folders. Below: **Per-game exceptions** (list with "Clear", search a game, pick an emulator).
2. **Emulators**: master list with Ready / Program missing / Not set up badges, "Found on this computer" with Add, and Add emulator. Detail pane: path, systems handled now and alternatives, Edit/Remove. The editor shows name, program and systems first; arguments, placeholders and cores are under Advanced.
3. **ROM folders**: path, system, status (Scanning, No games found, Folder missing), Remove, and an add form with a collapsed system picker.

The game page can call `Backend::emu_set_override`; the Emulators page is the always-available entry.

## Not done / future

Disc-image heuristics (reading ISO headers), `.m3u` auto-generation for multi-disc games, per-emulator save-state or controller profiles, directory pickers (the UI takes typed paths like the other folder editors), ROM hashing against No-Intro DATs.
