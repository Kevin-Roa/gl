# Accessibility

## Screen readers: not supported (GPUI limitation)

gl draws every control itself through GPUI. The GPUI snapshot we build on (`gpui-pre 0.3.11`) has no accessibility tree: it does not expose UIA (Windows), NSAccessibility (macOS) or AT-SPI (Linux) nodes. NVDA, JAWS, Narrator and VoiceOver therefore see one unlabelled window and read nothing inside it. gl cannot fix this from the UI layer. It needs upstream GPUI support (an AccessKit integration is the likely route), and we will adopt it when it lands.

What this means in practice:

| Area | Status |
|---|---|
| Screen-reader output (names, roles, values, live regions) | Not supported |
| Windows high-contrast mode / forced colours | Not honoured; use the Light theme |
| OS text scaling | Not read; use Display mode (Handheld 1.15x, TV 1.5x) and Compact/Comfortable spacing |
| OS "reduce motion" preference | Not read automatically; set Theme > Reduced motion (also off in battery saver) |
| Keyboard-only use | Supported on every page (below) |
| Gamepad-only use | Supported (spatial focus, on-screen PIN keypad) |
| Colour contrast | WCAG AA, enforced by a unit test |
| Reduced motion | Supported |
| Hit-target sizes | Floors per display mode |
| IME text entry | Supported in text fields |

## Contrast

`style::tests::theme_tokens_meet_wcag_aa` checks every text and accent token against the three surface grounds in Dark and Light, across hues 0-350 and three saturations (the accent derives from the selected game's art):

- text, dim, faint, ok, danger, accent, accent_hi: at least 4.5:1 on bg, surface and surface2
- on_accent on accent and accent hover: at least 4.5:1
- text and dim on the tinted selection colour: at least 4.5:1

Art-derived accents that fall short are pushed toward the text colour (`style::ensure_contrast`), so the accent may look a little greyer for pale or very dark art. Text drawn over hero art (home hero block, game hero block and synopsis, settings page title and blurb) sits on `Theme::art_scrim`, the page background at 93% opacity (`style::ART_SCRIM_ALPHA`). `style::tests::text_over_art_meets_wcag_aa` checks text, dim, faint and ok on that backing over every one of the four palette levels (the worst case for each theme: the darkest level in Light, the brightest in Dark), across hues and saturations, at 4.5:1. It covers generated art; a real cover image is quantised to the same palette, so the same bound applies.

Borders: `border_strong` is a decorative separator (about 1.8:1). Controls that rely on a border alone (text input, toggle track) do not reach the 3:1 non-text guideline in the default look; the focus state (accent ring, 4.5:1) does.

## Motion

Reduced motion (Theme > Reduced motion) or battery saver turns off: hero drift, mouse parallax, dissolves between games, particles and the Play burst, page transitions, toast fades and the animated progress bars (they show a static pattern). Everything is gated on `Derived::motion` or `Derived::particles`.

## Targets and focus

Interactive controls have a minimum height (`Theme::floor`): 24 px desktop (WCAG 2.5.8), 40 px handheld, 56 px TV. Toggle tracks are 60% of that floor high. The focus ring is 2 px on desktop and scales up with the display mode.

Focus is always visible in Handheld and TV. On Desktop the ring appears after the first keyboard or gamepad input and stays until the mouse is used, like `:focus-visible`.

## Keyboard map

- Tab / Shift-Tab: traverse (also works with every control, via the base root)
- Arrow keys: spatial focus; Left/Right adjust sliders; in the library they move the selection
- Enter / Space: activate the focused control (both map to Accept at the root; Space is ignored while a text field has focus because it types a space); Esc or Alt-Left: back or close
- Ctrl-K palette (every setting is also a palette command, including Offline mode), Ctrl-1..4 pages, Ctrl-F or `/` search, F11 fullscreen
- PIN entry: type digits, Enter submits, Esc cancels, or use the on-screen keypad with the arrows and Enter

## First-run wizard

`pages/onboarding.rs` (rules in `onboarding.rs`, unit tested) is built from the same focus-node components, so arrows, Tab, Enter/Space and Esc work as elsewhere. The name field takes focus when its step opens (Enter continues, Esc goes back), with name suggestions for people without a keyboard; colour swatches preview as they gain focus; PIN entry has the on-screen keypad (it fills the highlighted PIN or Confirm box); the recovery key can be copied with a button and must be acknowledged with a checkbox. Back is disabled once the profile exists (Recovery step) so the key cannot be skipped. The page scrolls to the focused control, which matters in TV mode on short windows. Reduced motion only affects the shared art layer and the progress bar.

## Keyboard audit (what was verified)

Every button, chip, toggle, segmented option and list row comes from `components` and registers a spatial-focus node, so the arrows reach it and Enter/Space synthesise a click on it. Sliders take Left/Right, text fields take Enter to start typing (then Esc or Tab to leave), library cells and Home cards are indexed nodes, the profile picker uses Left/Right plus Enter, and the PIN keypad is reachable with the arrows.

Verified by scripted runs of the debug build (`--demo`, SendKeys): Down moves focus through the settings section list and switches the section, and the focus ring follows. Verified by unit test: `nav_for_key` maps Enter and Space to Accept (Space was missing before this audit although this document claimed it). Not exercised end to end: Space on every individual control, and Tab order inside the game page. The disabled Check/Download buttons on Settings > Updates still take focus but do nothing.
