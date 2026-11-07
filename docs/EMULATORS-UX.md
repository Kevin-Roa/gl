# Emulators page: UX analysis

Settings > Emulators (`pages/emulators.rs`). The data model is in EMULATORS.md; this note is about how the page presents it.

## What people come here to do

1. See what gl found and what works: which emulators exist, which are installed, which games each system has.
2. Know which emulator handles which system, and change it (default per system, per-game exception).
3. Tell gl where the ROMs are (folders, with a system or Auto).
4. Fix problems: a moved emulator, a missing ROM folder, a system with games but nothing to run them.
5. Install or add a missing emulator (detected on disk, from a preset, or custom).

Tasks 1, 2 and 4 are about systems ("can I play SNES?"). Tasks 3 and 5 are about things (folders, programs). Most visits are for 1 and 4, rarely 3 and 5 (setup).

## What is confusing now

* The page is one long scroll of seven sections ordered by implementation (detected, emulators, editor, folders, rescan, defaults, overrides). The order does not follow a mental model and the editor opens far from the button that opened it.
* There is no system view. To answer "what runs my SNES games?" you cross-read folders, emulators, the default list (which hides systems with a single candidate) and the library summary sentence.
* Status is mostly absent. Only an emulator with a bad path shows a red line; a system with games but no emulator, or a ROM folder that no longer exists, says nothing.
* Everything is exposed at once: argument templates, placeholders and cores sit in the first form screen next to Name and Program, and a 50-chip system picker is shown for every emulator.
* Every add/edit action is a text field plus 40+ chips; the primary action is unclear, and "Rescan" is buried mid-page.
* The same 20 chips are repeated for the folder system picker; on a controller that is a long walk.

## Information architecture

A status header, then three views of the same data, switched with a segmented control (one focus node, Left/Right-friendly, state kept while editing):

* **Header**: one-line library summary ("128 games on 5 systems, 3 emulators ready"), a next-step hint when setup is incomplete or something is broken, and the primary action **Rescan ROMs**.
* **Systems** (default once anything exists). Master: systems that have games, a folder, or an emulator, each with game count, assigned emulator and a status badge. Detail: games, folders for this system, the emulator that handles it with a one-click switch when several can, and what to do when none can (presets that run this system, detected ones first). Per-game exceptions live at the bottom of this view because they are exceptions to the system assignment.
* **Emulators**. Master: configured emulators with a badge (Ready, Program missing, Not set up), then "Found on this computer" entries with Add, then Add emulator. Detail: status, path, systems it runs, Edit and Remove. Editing happens in the detail pane, not below the list.
* **ROM folders**. Rows with path, system, badge (Scanning, Folder missing) and Remove; an add form whose system picker is collapsed to the current choice with a "Change" disclosure.

Status vocabulary (colour plus word, never colour alone): Ready (ok), Program missing (danger), No emulator (danger), Folder missing (danger), No games yet (faint), Found (accent, not yet added).

Progressive disclosure: the editor shows Name, Program and the systems summary first. Arguments, placeholders and cores are under **Advanced** (open by default only for custom emulators). The all-systems chip grid sits behind "Change systems".

Empty states: no emulators and no folders shows a three-step checklist with the first step as the primary button (add a detected emulator when one exists); emulators but no folders points to the folder tab; folders but no games says the scan found nothing and suggests Auto or checking the system.

Keyboard and controller: every control is a `components` focus node, so spatial navigation, Enter/Space and Esc behave as elsewhere. Master rows are list rows (Enter selects and shows the detail on the right; Right moves into the detail). Text fields leave with Esc. The page keeps one primary button per pane.
