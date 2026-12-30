# HyperWM's overview

The window overview of hyper-shell (its "recents": desks as tiles with their windows in a carousel, and the navigation
swipe from the bottom edge that shrinks the running desk into it) as a part of HyperWM, drawn by the compositor with
live windows. Since the owner's redesign (fleet Overview 2, section 13) the desks are rows stacked vertically over the
wallpaper, a desk's windows a horizontal row of covers, and the swipe flies the running desk's windows to their covers.

## 0. Decision and status

- Owner's decision, 2026-12-27: the overview moves into HyperWM entirely. HyperWM draws it, with the windows' own
  buffers, as KWin's Overview and niri's overview are parts of their compositors. This was chosen over a split in which
  HyperWM animates the windows and the shell draws the labels and buttons. The overview therefore also works in
  standalone HyperWM, and hyper-shell drops its recents module and the window side of its gesture navigation once it
  runs embedded in HyperWM (section 8).
- Done on 2026-12-27, by hand: contract 1.3 of `hyperwm-embed` (section 7), the compositor's side of its two new host
  methods, and the rule that the picture behind the overview takes no input.
- Done by the fleet Overview, 2026-12-27 (everything but the drawing): `hyperwm-overview` (the desk model, layout,
  motion, state machine, input, navigation, chrome and the overview scene as plain data), the compositor's glue in
  `crates/compositor/src/overview/` (model adapter, manager, actions, input route, built-in navigation gesture, the
  `overview` dispatcher, theme, text measurer and app identities, the frame callbacks to the desks shown), the
  `desktop:overview` option, the licence setup (section 9) and the tests of section 12.6, then completion audits, three reviews (behaviour, compositor, licences)
  and the integration; the numbers, the tests and the exclusions are in docs/MAP.md section 0.
- The drawing is done (fleet Picture and tools, unit overview-render, 2026-12-28): the pass element
  `crates/compositor/src/render/pass/overview_pass_element.rs` compiles the scene into draw operations (tested as
  plain data) and draws them with the Vulkan renderer: fills as rectangles, text, symbols and icons as textures,
  borders, shadows and the windows' live surfaces (cropped to the window geometry) as its own leaf elements; a turned
  cover is drawn into a work buffer in its own coordinates (density from the projection's largest stretch, 0.25 to 4)
  and mapped with a mesh of up to 64 cells a side, so its texture is sampled perspective-correctly and its rounded
  clip, border and shadow stay right under the projection; the dimming blurs what lies beneath it while
  `decoration:blur:enabled` is on; the renderer keeps the wallpaper of `render::background_policy` in the work area,
  leaves out the `bottom` layer and the windows while the overview shows, keeps the shell's Panel and Raised layers
  and the `top` and `overlay` layers above it, and adds the navigation card above the shell's Overlay layer; frame
  callbacks to the desks shown go through the renderer's frame events. The `recents` IPC target's dev functions are
  the socket1 request `overviewdev`, registered only with `HYPERWM_OVERVIEW_DEV` set. Tests:
  `crates/compositor/tests/overview_render.rs` on lavapipe. docs/PICTURE.md section 9 has the details. No
  `FLEET(Picture and tools)` marker is left.
- To do: HyperTK's side of the contract (section 8).
- Owner's redesign, 2026-12-27, after the fleet: one background, desks as rows stacked vertically, a desk's windows as
  a horizontal row of covers, a window menu with "Move to desktop" and a close button (section 13).
  Built by the fleet Overview 2 on 2026-12-27, everything but the drawing (sections 13 and 14), before Picture and tools
  draws the overview: the architect, one code stage of six units, a completion audit with nothing left, three reviews
  (behaviour, compositor, licences) and the integration; the numbers, the removed tests and the exclusions are in
  docs/MAP.md section 0, what was built differently from section 13's text in section 14.9. Sections 1 to 12 describe
  the overview as the fleet Overview built it; where they differ from section 13, section 13 is what the code does
  (sections 5 and 6 say which parts are replaced).

## 1. Behaviour

The port follows hyper-shell's recents and gesture navigation one to one: its `docs/SHELL-P3.md` sections 7 to 10 and
the code in `crates/hyper-shell/src/recents/`, `crates/hyper-shell/src/navigation/` and
`crates/hyper-shell-logic/src/{recents,navigation}/` at commit `fd0c645`, with every number, curve, threshold, timer and
string unchanged. What changes because the compositor draws it:

1. Live windows instead of captures. A miniature shows the window's current buffer (the renderer's window textures).
   There is no capture, no restart of a stopped capture and no wait for pictures before the overview covers the desk:
   the windows of the running desk always have buffers. Windows on desks that the overview shows get frame callbacks
   while it shows them (HyperWM sends them otherwise only to an output's active and special workspaces).
2. No covering layer window. HyperWM draws the overview instead of the workspace in that output's work area; the frame,
   the panel and the dock outside it stay as they are. At progress 0 the running desk's tile is exactly the work area as
   it is drawn without the overview.
3. Keyboard. While open, the overview is the keyboard focus target and no client has the keyboard. The hand-back keeps
   the shell's rule: 120 ms after the overview is gone the launched window, or the desk's most recent window, gets it.
4. Touches inside the overview never become the long-press right click (HyperDE's patch 0001); this replaces the shell's
   cancel dispatch on every press.
5. Direct calls instead of dispatches: focus a workspace, a monitor or a window; move a window to a workspace without
   following it; close a window (a request, never a kill); focus the last window; cycle to the next window.
6. The mouse wheel switches one desk per 120 units of libinput's high-resolution wheel, summed while the direction stays
   and restarted when it changes, with the shell's 150 ms guard after a switch. This is written for HyperWM; the
   shell's `wheel_step` is not ported (its comment describes GNOME's behaviour, and GNOME is GPL).
7. Navigation outcomes come from hypertk-gestures' `NavigationState`, the recogniser HyperWM already runs for the bottom
   edge, with the overview distance set to the fallback distance as the shell decided (`min(450 dp, 0.6 × height)`).
8. Desk ranges come from HyperWM's own workspace rules, without a `hyperctl -j workspacerules` round trip.

## 2. What moves and what stays

Into HyperWM: the overview (the desk model with pending desks and ranges, the layout, springs and transitions, the
carousel, the add-desk buttons, Clear all, dismissing desks, carrying windows to other desks and closing them, the wheel,
the keys and focus, pointer and touch input) and the window side of gesture navigation (the live tile that follows the
finger, the settle, the shrink when going home, switching to the previous or next window, and the feedback card above
the finger).

In the shell: the home screen and its raise, the app drawer, the shade, the power menu, the dock with its overview
button (which calls the `overview` dispatcher), the frame, the on-screen keyboard, the navigation handle, and the
wallpaper, which the shell draws on the desktop and hands to the overview (section 6).

## 3. Crates and modules

- `crates/overview` (`hyperwm-overview`, Apache-2.0, section 9): the logic, with no compositor and no UI types. The desk
  model (desks of a monitor, pending desks and their numbers, ranges, the add-desk numbers), the layout, the springs
  (`hypertk-anim`), the transitions (place, resistance, settle), the per-output state machine (the phases and
  transitions of the shell's recents), the interpretation of input (press, slop, modes, long press, dismissing,
  carrying and its outcomes, the wheel, keys and focus), navigation (when the live tile comes in, outcome to action),
  the geometry of the chrome (tile radius, decorations, chips, headers, buttons, borders) and the overview scene it
  builds every frame (section 5). Its inputs and outputs are plain data and actions, so its tests need nothing else.
- `crates/compositor/src/overview/` (BSD-3-Clause): the glue. The model adapter (monitors, work areas, workspaces,
  windows and their stacking and focus history, decoration options, workspace rules), the per-output managers, the tick
  on the event loop and damage, the input route, the keyboard focus target, the actions, frame callbacks to the desks
  shown, the built-in navigation gesture, the `overview` dispatcher, the configuration, the embed events and the shell's
  styles and overlay flags.
- Drawing (fleet Picture and tools): a pass element that draws the overview scene with the renderer's primitives:
  rounded rectangles and borders, analytic shadows, textured quads with rounded clips for windows and images, and glyph
  runs.

## 4. Input and gestures

- Order: the lock screen, then the overview (in the work area of its output, while it shows), then the shell's elements,
  then clients. While open the overview holds the keyboard.
- Touch: the bottom-edge swipe (`gestures:bottom_swipe_touch` and its zones, HyperDE's patch 0004) drives the live tile
  through `NavigationState`. The overview comes in when `shows_overview` first holds and no overlay of the shell is open
  on that output (`Host::set_shell_overlay`), and is held back while the swipe may still go home. Outcomes and actions
  follow the shell's table: home, the overview (open, or back to the desk when it was open), the previous window, the
  next window, nothing. A swipe the overview takes is not offered to the shell; the shell gets `Event::Navigation` for
  every outcome but nothing. With the overview disabled, the bottom swipe's IPC events stay as they are.
- Keys and touchpad: the `overview` dispatcher (`toggle`, `open`, `close`) serves key bindings, the gesture bindings of
  the `gestures` list, `hyperctl dispatch` and `Host::dispatch`. Opening that way is the shell's atomic opening
  (500 ms, emphasized curve).

## 5. Drawing

`hyperwm-overview` builds an overview scene for every frame of an output while the overview shows, back to front: the
backdrop (a rounded clip at the frame radius, `surface`, the picture behind the overview); per desk tile its shadow, its
rounded content (`surfaceContainer`, the wallpaper scaled with the desk, the windows' buffers at their places with
the window rounding, the empty-desk icon), its chip, border and dismiss button, and the windows' headers; the add-desk
buttons, Clear all, the scrim, the carried window with its shadow, "No recent items", and the navigation card. Colours
are Material roles (section 6). Text is laid out with `hypertk-text` (Google Sans Flex when installed, else the system's
sans-serif). Icons are Material Symbols Rounded glyphs when that font is installed, else plain shapes the renderer draws.
App names and icons come from `hypertk-svc-desktop` and `hypertk-image` (a theme icon, else the shell's letter tile).

The renderer draws the scene instead of the workspace in the work area of that output; in standalone HyperWM, whose
work area is the output minus the reserved areas, likewise.

Since the fleet Overview 2 (sections 13.3 and 14.4.6) the scene is not the one above: it has no backdrop and no
wallpaper of its own, and instead of desk tiles it holds, back to front, the dimming, the desks' rows, each with its
chip and dismiss button, the covers of its windows (each a group with a projective transform, in depth order), the
selected cover's window chip and close button, the window menu, Clear all, the scrim, the carried copy and the
navigation card. The renderer draws it over the wallpaper that stays in the work area (`render::background_policy`).

## 6. Theme, density, wallpaper

- Colours: the Material scheme the shell computes, computed the same way with `hypertk-color` (Spec 2021, contrast 0,
  the original on-container tones), from the shell's settings `seed_color`, `dark_mode` and `color_scheme` (keys of
  `hyper-shell.lua`; docs/CONFIG.md section 1.4), and the palette's source by the shell's rule (owner's decision,
  2026-12-27: the colours come from the wallpaper only while a still image draws, a video leaves them as they were,
  and the accent is never blocked):
  - `theme_source` = `accent`: the source colour of `seed_color`;
  - `theme_source` = `wallpaper`: the source colour of the image in `theme_wallpaper` (a key of the shell's state
    file, `$STATE/hyper-shell-state.lua`, which the shell rewrites only while a still image draws); the seed's when it
    is empty.
  - A shell without `theme_source` (older than the rule) took its colours from `wallpaper`, and so does the overview
    with it.
  - Without any of the keys: seed `#6750A4`, dark, tonal spot, the wallpaper drawn.
- Where the values come from. The overview follows `wallpaper`, `draw_wallpaper`, `seed_color`, `dark_mode`,
  `color_scheme`, `theme_source` and `appearance.icon_theme` of `hyper-shell.lua`, plus `theme_wallpaper` of the state
  file; these names are fixed for every component.
  - While a shell is registered, the shell hands the values over with `Host::set_shell_theme` (contract 1.10, section
    7), after it registers and at every change. The compositor then evaluates no file of the shell.
  - The standalone `hyperwm`, the compositor after the shell is gone, and a shell built before 1.10 read the values
    themselves, leniently: `hyper-shell.lua` with its `.d` modules and the packaged defaults, `$HYPER_SHELL_CONFIG`
    naming another main file, safe mode reading only the packaged defaults. Every other key of the file is ignored,
    and an invalid value of a known key is reported with file and line while the key keeps its default. The compositor
    watches these files and the state file, and reloads after a 150 ms debounce.
  - An empty icon theme means `hicolor`.
  - The compositor is the only writer of the GNOME keys `cursor-theme` and `cursor-size` (`cursor:sync_gsettings_theme`);
    it writes only values that differ, through a dconf client of its own. The overview does not touch dconf.
- Density, the frame's corner radius and touch first: `Host::set_output_style`. Without a shell: one logical pixel per
  dp; the decoration radius (`decoration:rounding` + `general:border_size` + the smallest `general:gaps_out`, square
  corners when the rounding is 0); touch first when a touchscreen exists and the device is in tablet mode or lacks a
  pointer or a keyboard.
- Wallpaper: the shell's elements with the role `Wallpaper` on that output (a still image, or a video's current frame),
  scaled into every tile; the backdrop: the element with the role `OverviewBackground`, else the wallpaper elements,
  else `surface`. With the shell's `draw_wallpaper` off the overview draws neither. In standalone HyperWM the
  clients' layer-shell `background` and `bottom` surfaces of the output (swaybg and similar) take the wallpaper's place.
  Since the fleet Overview 2 (section 13.1 item 1) the overview scales the wallpaper into no tile and draws no backdrop:
  the wallpaper stays in the work area once, and nothing uses `OverviewBackground`. The theme still reads
  `draw_wallpaper` with the shell's other keys, but nothing in the overview reads it.

## 7. Contract with the shell (hyperwm-embed 1.3)

Added, all of them additions (`crates/embed/src/overview.rs`, `scene.rs`, `host.rs`, `events.rs`):

- `scene::ElementRole` (`Plain`, `Wallpaper`, `OverviewBackground`) and `scene::Element::role` (plain by default).
  A `Wallpaper` element is drawn in the scene as usual and also, scaled, in every desk tile of its output. An
  `OverviewBackground` element is never drawn in the scene and never takes input; the overview draws it behind its
  tiles, at the element's rect, clipped to the work area.
- `overview::OutputStyle` (`px_per_dp`, `frame_radius`, `touch_first`; HyperWM's own values by default) and
  `Host::set_output_style(output, Option<OutputStyle>)`. `None` goes back to HyperWM's own values; the styles go away
  with the shell.
- `Host::set_shell_overlay(output, open)`: one of the shell's overlays (app drawer, shade, power menu) is open on that
  output. A navigation swipe there does not bring in the overview. The flags go away with the shell.
- `Event::Overview { output, state }` with `overview::OverviewState::{Opened, Closed { launched }}`, and
  `Event::Navigation { output, outcome }` with `overview::NavigationOutcome::{Home, Overview, Previous, Next}`.

What the shell does with them:

- It commits its wallpaper element with the role `Wallpaper` and updates its image with every video frame.
- It commits the image chosen on its Desktop › Wallpaper page as an element with the role `OverviewBackground`.
  Section 13.1 drops this: the redesigned overview shows the wallpaper itself, and nothing uses the role.
- It calls `set_output_style` for every output from its screen profile (`px_per_dp`, the frame radius, touch first),
  and again when one of them changes.
- It calls `set_shell_overlay` when its app drawer, shade or power menu opens or closes on an output.
- On `Overview` with `Opened` it closes its overlays on that output; on `Closed { launched: true }` it leaves its home
  screen there.
- On `Navigation` it hides the on-screen keyboard; on `Home` it raises or lowers its home screen as its own navigation
  did; with an overlay open it closes it. docs/HOME.md replaces the raise (owner's decision, 2026-12-28): going home,
  HyperWM sends the windows under the desktop, and the shell keeps its desktop at the bottom (contract 1.4, in place;
  HyperWM's part comes with Picture and tools).
- Its dock's overview button and its `recents` IPC call `Host::dispatch("overview", "toggle")`.
- Since contract 1.10 (settings in Lua files) it calls `Host::set_shell_theme(ShellTheme)` after it registers and whenever
  one of the theme values of section 6 changes (a new generation of `hyper-shell.lua`, a new `theme_wallpaper` in its
  state file); the compositor then reads no settings file of the shell. A shell that never calls it is read
  leniently from its files (section 6).

## 8. HyperTK's side

hyper-shell runs only embedded in HyperWM (owner's decision, 2026-12-28: its client variant, which talked to HyperWM
over IPC and layer-shell, is removed). Embedded, it implements section 7, passes bottom-edge swipes on instead of
consuming them (the compositor's recogniser covers the bottom bands of the frame and of the on-screen keyboard), and
drops `crates/hyper-shell/src/recents/`, the live tile and `OverviewGesture` of its navigation, and the feedback card.

## 9. Licences

`hyperwm-overview` ports hyper-shell's own code. hyper-shell is Apache-2.0, and its recents follow the behaviour and
constants of AOSP's Launcher3, also Apache-2.0. The crate is therefore Apache-2.0 and keeps hyper-shell's and AOSP's
notices; `LICENSES/` gains `Apache-2.0.txt`, and the repository gains a `NOTICE` that also names the HyperTK crates
HyperWM links (missing until now). The licence gate accepts Apache-2.0. The compositor's glue and the drawing are
BSD-3-Clause; a glue file that follows one of hyper-shell's files (theme, text measurer, app identities, decoration
options) names it, the commit and `LICENSES/Apache-2.0.txt` and `NOTICE` in its header. hyper-shell's screen frame follows
DankMaterialShell (MIT); the overview's code holds none of that, but its tests compute a fixture's frame radius from its
proportions, so `NOTICE` names it and `LICENSES/MIT-DankMaterialShell.txt` holds its licence. The shell's `wheel_step`
is not ported (section 1, item 6).

The fleet Overview 2 adds no third-party work and no dependency. Its new files in `hyperwm-overview` (rows, covers,
flights, the menu, the wheel, the projective transform and their tests) are HyperWM's own, written from section 13 and
without reading KWin's Cover Switch (GPL), GNOME Shell, mutter or niri; they carry a header that names Apache-2.0, `LICENSES/Apache-2.0.txt` and `NOTICE`. The files that keep ported parts keep the
hyper-shell header and say in a comment what was replaced. The compositor's additions (`window_order` of the tiled
algorithms, the glue) are BSD-3-Clause.

## 10. Plan

- Fleet Overview (HyperWM, without drawing): the architect writes the contracts and the module tree and completes this
  document's detail (the behaviour sections with their numbers, from the shell's code); one code stage of seven units:
  the desk model, layout and motion, the state machine and actions, input, navigation, the chrome and the overview
  scene (theme, text layout, app identity), and the compositor's glue; then the completion audits with finishers, the
  reviews and the integration. It can run while HyperTK's fleet 4 runs, since that works in the other repository.
- Picture and tools gains one unit: the overview's pass element.
- The redesign of section 13 is the fleet Overview 2, before Picture and tools (section 13.5).
- Estimate from the measured stages (MAP.md section 8): architect about 60 min, the code stage about 70 to 90 min, the
  completion loop about 100 min, the reviews 35 to 60 min, the integration about 20 min: about 4.5 to 5.5 h.

## 11. Open points

Left by the fleet Overview (found by its reviews, not fixed because they cross into other parts):

- The card's band is the room below the work area. The shell used `max(profile.bottom_band, dp(8))`, its frame band or
  navigation bar without the dock, so on a screen with a bottom dock HyperWM's card stands higher by the dock's height.
  The fix needs the shell's bottom band, for example a new `Host` method with a default body (an addition to the
  contract).
- Client layer surfaces on the top or overlay layer inside the work area are drawn above the overview (it replaces
  only the workspace), but by section 4's order the overview takes pointer and touch input there: a launcher mapped
  over the overview gets the keys but its clicks reach the overview. Picture and tools decides between drawing the
  overview above those layers in the work area and letting it yield input where such a layer's input region lies.
- The input route does not record which touch device a touch id belongs to: ids from two touchscreens can collide, and
  a press whose release is lost (a device unplugged mid-press) keeps the route busy until its cancel. A device-removal
  hook that knows each press's device would fix both.
- `Overview::keyboard()` stays `OnDemand` after the hand-back until that overview opens again (the shell's memo); the
  glue counts a hand-back as pending only while its overview shows or its 120 ms timer runs. A `hand_back_pending()` in
  hyperwm-overview would make that explicit.
- As in the shell, a lower window's close button can show and take a tap under an overlapping upper miniature (hover
  does not block, and miniatures take no presses).
- The no-render frame-events path (`output/monitor.rs`, `on_presented`) also has to call
  `overview::render::send_frame_callbacks` once the renderer exists (the marker in `render/renderer.rs` covers it).

The open points the fleet Overview 2 left are in section 14.9. The point above on a lower window's close button under an
overlapping miniature is gone with the carousel (only the selected cover has a close button).

- Fonts: Google Sans Flex (OFL-1.1) and Material Symbols Rounded (Apache-2.0) come with hyper-shell's package.
  Standalone HyperWM uses the system's sans-serif and plain shapes unless a package installs them.
- A touchpad gesture that follows the fingers, as GNOME's three-finger swipe does, is not part of the shell's overview;
  a gesture binding of the `overview` dispatcher opens it atomically.

## 12. Fleet Overview: layout, ownership and contracts (architect, 2026-12-27)

Binding for the seven units of the fleet's code stage: overview-model, overview-motion, overview-machine,
overview-input, overview-navigation, overview-scene and overview-glue. docs/CONVENTIONS.md stays binding for the
compositor's code, docs/SKELETON.md section 5 for the FLEET markers, docs/DESKTOP.md for the desktop model,
input and gestures as built. Sections 1 to 11 above say what the overview is; this section says where every piece lives,
who writes it, how the pieces meet and what each unit tests.

### 12.1 State left by the architect

- `crates/overview` (`hyperwm-overview`, `license = "Apache-2.0"` in its own manifest, version 0.0.1, edition 2024) is a
  workspace member with its module tree; `crates/compositor/src/overview/` exists with its module tree and is declared in
  `crates/compositor/src/lib.rs`. `cargo check --workspace --all-targets --offline` passes; clippy `-D warnings` and the
  x86_64-unknown-linux-gnu check pass for hyperwm-overview, hyperwm-compositor and hyperwm-embed; the existing tests
  pass; `cargo xtask license-check` passes.
- Written in full (the unit named in 12.2 keeps them): `geometry.rs`, `js.rs`, `time.rs` (the clock and `Timer`),
  `anim.rs` (`Curve`, `Tween`, `SpringValue`), `profile.rs`, `effects.rs`, the model's input types (`model/mod.rs`),
  the per-output state (`overview/mod.rs`: `Overview`, `TileState`, `Phase`, `KeyboardMode`, `PointerState`,
  `Animations`, `Timers`, `Shared`, `Cx`, the constants), the scene's primitives (`scene/mod.rs`), `scene/text.rs`,
  `scene/icon.rs`, `scene/theme.rs`, `Overviews::{new, with_output, take_effects}`, every type, constant and signature
  of the other files, and the test fixture `crates/overview/tests/support/mod.rs` with its own test
  `crates/overview/tests/foundations.rs`.
- Every other body was `todo!("<unit>: <the shell's name>")` at this handover; the units have written them all, and no
  `todo!` is left. The units wired the overview into the compositor as 12.4 says.
- Every file's header names the hyper-shell files it ports with the commit (`Ported from hyper-shell (Apache-2.0),
  commit fd0c645:` ... `See LICENSES/Apache-2.0.txt and NOTICE.`) or says that it is HyperWM's own, and its owner
  (`Owner (fleet Overview): unit <unit>; docs/OVERVIEW.md section 12.`). Deviations are explained in comments, parts of later
  fleets `// FLEET(Picture and tools): <what>`.
- Dependencies added: hyperwm-overview depends on hypertk-anim and hypertk-gestures (no `toolkit` feature);
  hyperwm-compositor on hyperwm-overview, hypertk-color, hypertk-core, hypertk-image, hypertk-svc-desktop and
  hypertk-text (read-only path dependencies). Cargo.lock gained, offline from the local registry cache, the registry
  crates these HyperTK crates use: bytemuck_derive, byteorder-lite, color_quant, font-types, fontconfig-parser, gif,
  harfrust, image-webp, quick-error, read-fonts, skrifa, unicode-bidi, unicode-linebreak, unicode-segmentation, weezl,
  zune-core, zune-jpeg (all permissive; the license gate passes).
- `LICENSES/Apache-2.0.txt` is hyper-shell's licence text; `NOTICE` at the root names hyper-shell, AOSP (Launcher3,
  SystemUI's animationlib), DankMaterialShell (MIT, `LICENSES/MIT-DankMaterialShell.txt`), Material Color Utilities and
  the HyperTK crates HyperWM links.
- hyperwm-embed is unchanged: contract 1.3 (section 7) carries everything this fleet needs. A unit that finds it must
  add something adds it by the rules of docs/ARCHITECTURE.md (additions only) and lists it.

### 12.2 Files per unit

A unit edits the files it owns, and makes small targeted edits in the shared files its task names (re-read right before
each edit; never rewrite, reorder or reformat a shared file; never run `cargo fmt`). A field another unit's file lacks is
appended to `overview/mod.rs` (the state) with a targeted edit and a comment naming the unit. A file another unit owns is
changed only by appending what is needed at its end in a block `// Added by <unit> for <use>; <owner> keeps or completes
it.` Build directories: `target/<unit>`, `target/<unit>-clippy`, `target/<unit>-gnu`.

| Unit | Owns (crates/overview unless a path says otherwise) | Shared files it edits |
|---|---|---|
| overview-model | `src/model/desks.rs`, `src/model/ranges.rs`, `src/model/store.rs`, `src/model/entries.rs`; tests `tests/recents_layout_model.rs`, `tests/workspace_rules.rs`, `tests/recents_store.rs`, `tests/model_entries.rs` | none |
| overview-motion | `src/layout.rs`, `src/motion.rs`, `src/transition.rs`, `src/anim.rs`, `src/profile.rs`, `src/time.rs`, `src/geometry.rs`, `src/js.rs`; tests `tests/recents_layout.rs`, `tests/motion.rs`, `tests/transition.rs`, `tests/spring.rs`, `tests/anim.rs`, `tests/profile.rs` | `tests/foundations.rs` (its anim, time and profile cases) |
| overview-machine | `src/overview/mod.rs` (the state; others append), `src/overview/derive.rs`, `src/overview/machine.rs`, `src/overview/tile.rs`, `src/overviews.rs`, `src/effects.rs`; tests `tests/support/mod.rs` (others append), `tests/recents_window_phases.rs`, `tests/desk_tile_state.rs`, `tests/overviews.rs`, `tests/thumbnails.rs` (the ignored capture tests) | `src/lib.rs` |
| overview-input | `src/overview/pointer.rs`, `src/overview/dismiss.rs`, `src/overview/keys.rs`, `src/overview/wheel.rs`, `src/input.rs`, `src/dev.rs`; tests `tests/recents_window_input.rs`, `tests/recents_dev.rs`, `tests/wheel.rs` | `src/overview/mod.rs` (fields), `tests/support/mod.rs` (helpers) |
| overview-navigation | `src/navigation/mod.rs`, `src/navigation/card.rs`; `crates/compositor/src/overview/navigation.rs`; tests `tests/navigation.rs`, `tests/navigation_card.rs`, `crates/compositor/tests/overview_navigation.rs` | `crates/compositor/src/managers/input/trackpad/trackpad_gestures.rs` (`run_builtin`'s `BottomSwipe` arms), `crates/compositor/src/managers/input/gesture_recognition.rs` if needed |
| overview-scene | `src/scene/mod.rs`, `src/scene/build.rs`, `src/scene/card.rs`, `src/scene/chrome.rs`, `src/scene/icon.rs`, `src/scene/text.rs`, `src/scene/theme.rs`; `crates/compositor/src/overview/{theme,text,apps}.rs`; tests `tests/scene.rs`, `tests/chrome.rs`, `tests/desk_tile_scene.rs`, `tests/scene_card.rs`, `crates/compositor/tests/overview_theme.rs`, `crates/compositor/tests/overview_apps_text.rs` | `tests/foundations.rs` (its colour and transform cases) |
| overview-glue | `crates/compositor/src/overview/{mod,manager,model,actions,input,dispatcher,render}.rs`; tests `crates/compositor/tests/overview_glue.rs` (and more `overview_*.rs` targets as it needs) | `crates/compositor/src/compositor.rs` (create `G_OVERVIEW_MANAGER` in `init_managers` after HyperWM's managers, reset it at teardown before them), `crates/compositor/src/managers/input/` (the input route, 12.4.7), `crates/compositor/src/config/dispatchers/builtins.rs` (register `overview`), `crates/config/src/dispatchers` (the table entry), `crates/config/src/values/hyperwm_values.rs` and the regenerated dconf schema (`cargo --offline xtask gschema`; the schema and the task were removed in fleet 4) with the config crate's counting tests, `crates/compositor/src/embed/` (forwarding the events, the styles and overlay flags as needed), `crates/compositor/src/render/renderer.rs` (the FLEET(Picture and tools) marker where frame events go), `crates/compositor/tests/compositor_startup.rs` if a new global needs it |

### 12.3 The clock: time, animations and timers

- `time::Time` is a `Duration` on `CLOCK_MONOTONIC` from its epoch (the compositor's `SteadyTp`). Nothing in
  hyperwm-overview reads a clock; every entry point takes `now`. The shell's `now_ms()` is `time::as_ms(now)`.
- `anim::Tween` is HyperTK's `PropertyAnimation` on one value: `start(to)` takes its start time and start value at the
  next tick (the first tick shows the start value), `with_from` fixes the start value, `behavior_to` is a Behavior
  (retargeted while running it restarts at `now` from the current value). `tick(now, &mut value)` returns true on the
  tick it finishes (its `finished` handler runs then). `anim::Curve` is the easing map: `Emphasized` (the `EMPHASIZED`
  spline through `PathInterpolator::from_qml_bezier_curve`, OutCubic if rejected), `InOutSine` (AccelerateDecelerate),
  `OutBack { overshoot }` (Overshoot 1.2; Qt's default 1.70158 for the card), `OutCubic` (Launch), `InCubic`, `OutQuad`
  (Decelerate), `Linear`; `From<transition::Easing>` maps the settle's curves.
- `anim::SpringValue` is the shell's `Spring` element: `set_target` (the binding), `jump`, `animate`, `offset`,
  `use_spring`; `tick(now)` steps with `hypertk_anim::spring::step` by one 60 Hz frame on the first tick after a
  (re)start and by `min(64, frame ms)` after, and returns `Settled` once `spring::settled` holds.
- `time::Timer` is a deadline: `restart(now)`, `ensure_running(now)`, `stop()`, `fire(now)` (true once per elapsed
  deadline; a repeating timer moves on by its interval). The overview's timers are `Overview::timers`
  (`long_press` 400, `home_fade` 300, `focus` 120, `refuse` 2500, `close_all` 300, `wheel_guard` 150, `edge_scroll` 16
  repeating while `edge_direction() != 0`, `hidden_prune` 500 repeating while windows are hidden). The reveal timer and
  the miniatures' restart timer are gone (section 1 item 1).
- `Overview::advance(cx)` (overview-machine) is one step at `cx.now`, in this order: the due timers in deadline order
  with their handlers (the machine's `home_fade` → `fade_out`, `focus` → the hand-back; overview-input's
  `long_press_fired`, `edge_scroll_step`, `refuse_fired`, `close_all_fired`, `prune_hidden`, the wheel guard ending);
  the animations with their `finished` handlers (`settle_*` → `settled`, `fade` → `finish_hide`, `flight_*` → `land`,
  the add fade's stages through `step_add_fade`); the tiles' springs (a tile's `dismissed` → `desk_dismissed`) and the
  scroller; `update_tiles`; then `Overviews::after_call` runs the pending `follow_switch` (`Qt.callLater`), the `open`
  reconciliation and `announce`.
- `Overviews::advance(now)` steps every overview, the navigation (`advance_navigation`: the card's exit and scale, the
  delayed switch) and the dev player (`step_played_drag`). `Overviews::next_deadline()` is the earliest timer of all of
  them; `Overviews::animating(output)` says whether that output needs another frame. The glue calls `advance` on every
  frame of an output that animates and at the next deadline (a timer on the compositor's event loop), and before routing
  input or a dispatcher call it brings the model up to date (`update_model`).
- Test clock: `tests/support/mod.rs`' `Fixture::advance(ms)` steps every 16 ms, `frame_after(ms)` one frame on, as the
  shell's headless fixture did.

### 12.4 Contracts between units

#### 12.4.1 The model (overview-model → machine, input, scene)

- Inputs (architect, `model/mod.rs`): `Model { monitors: Vec<MonitorInfo>, focused_monitor, workspaces:
  Vec<Workspace>, windows: Vec<WindowInfo>, decoration: Decoration, workspace_rules: Vec<WorkspaceRule> }`;
  `MonitorInfo { name, origin, profile: Profile, active_workspace, shell_overlay_open }`; `WindowInfo { address (bare
  hex), workspace, hidden, floating, fullscreen, focus_history_id, at, size, class, title, buffer: Option<Size> }`;
  `Decoration { rounding, border_size, gaps_out }` (-1 unknown); `WorkspaceRule { workspace, monitor, enabled }`.
- `model::desks`: the shell's `Workspace`, `PendingDesk`, `Side`, `Window`, `Desk`, `MAX_DESK`, `desk_range`,
  `side_desk_id`, `desks`, `lowest_free_id`, `new_workspace_id`, `RangeOf`, `resolve_pending`, `miniature`, with the
  shell's signatures.
- `model::ranges`: `Range`, `Ranges` (`get`, `is_empty`) and `ranges(&[WorkspaceRule])` with the shell's counting rule
  (all digits and above 0, a monitor, enabled; min and max per monitor in first-appearance order).
- `model::store::DeskStore { pending_desks, next_desk_token }`: `add_desk`, `remove_desk`, `keep_desk_number`,
  `clear_desks`, `resolved(workspaces, ranges)`, `all_pending(resolved)`.
- `model::entries`: `WindowEntry` (with `buffer`), `DeskEntry`, `window_list(model, monitor)`, `join`,
  `current_index`, `recent_window_on`, `desk_label`, `HiddenWindow`, `HiddenWindows` (`hide`, `prune`, `hides`,
  `is_empty`).

#### 12.4.2 Layout and motion (overview-motion → machine, input, scene, navigation)

- `layout`: the shell's constants, `page_spacing`, `Buttons`, `Sides`, `Layout` (its `Default` is the degenerate
  layout), `layout`, `bezier`, `curve_scale`, `snap_target`, `scroll_to_show`, `fully_visible`, `Key`, `Shown`,
  `neighbour`, `nearest_toward` (no `wheel_step`).
- `motion`: `Spring` and `DISMISS`, `REFLOW`, `EFFECTS`, `NEW_DESK`, `NEW_DESK_OFFSCREEN_DP`, `SCROLL`; `step`, `settled`
  and `SpringState` re-exported from hypertk-anim (the same functions); `Sample`, `velocity`, `dismiss_commits`,
  `CarryOutcome`, `carry_outcome`, `carry_close_progress`, `dismiss_drag`.
- `transition`: the constants, `clamp`, `lerp`, `drag_length`, `swipe_progress`, `max_shift`, `swipe_shift`,
  `resist_fraction`, `ResistParams`, `Resistance`, `RESIST_PHONE`, `RESIST_LARGE`, `resistance`, `resisted`, `place`,
  `Target`, `Easing`, `Settle`, `settle`.
- `profile::Profile` (`screen`, `scale`, `px_per_dp`, `work_area`, `frame_radius`, `touch_first`): `dp(n)` is DeskTile's
  snapped `dp(N)`, `dpx(n)` RecentsWindow's unrounded `dp×N`; `smallest_dp`, `large`, `cutout_radius`; free `snap` and
  `cutout_radius`.

#### 12.4.3 The state machine (overview-machine) and what the others call

- The state is `overview::Overview` (one per output) and `overview::Shared` (the store, `recents_screen`, `locked`,
  `focused_monitor`, every monitor's workspaces, the ranges, the resolution) with the context `overview::Cx { now,
  shared, effects }`; every method that can act takes `&mut Cx`. `Shared::toggle_recents` and `close_all` are the
  shell's `ShellState` as far as the overview uses it; `Overviews::after_call` calls `open_changed` on every overview
  whose `open` differs from `recents_screen` after the call (the shell's reactive `open`).
- overview-machine writes, with the shell's names (12.2): `update_model`, `recompute`, `desk_at`, `snap_of`,
  `desks_len`, `pending_except`, `compute_desks`, `follow_current_desk`, `desks_changed`, `sync_tiles`, `tile`,
  `anchor_index`, `anchor_rect`, `drag_length`, `max_shift`, `scroll_value`, `place`, `update_tiles`, `scroll_to`,
  `shown`, `keyboard`, `shown_windows`, `animating` (`derive.rs`); `reset_state`, `run_settle`, `attach_to`,
  `begin_gesture`, `follow_finger`, `end_gesture`, `go_home`, `settled`, `open_atomically`, `launch`, `return_to_desk`,
  `back`, `fade_out`, `leave`, `finish_hide`, `focus_this_screen`, `hide_window`, `close_window`, `recent_window_on`,
  `move_window`, `leave_home`, `open_changed`, `drop_opened_desks`, `window_opened`, `advance`, `announce`
  (`machine.rs`); `TileState`'s `tile_scale`, `dismiss_length`, `jump_to_place`, `settle_layout`, `shift_layout`,
  `drag`, `release`, `dismiss`, `spawn`, `tick`, `opacity`, `miniature_rect`, `window_visible`, `window_at`
  (`tile.rs`); and `Overviews::{after_call, update_model, advance, next_deadline, animating, shows, keyboard,
  keyboard_target, toggle, open, close, window_opened, set_locked, shown_windows}` (`overviews.rs`).
- overview-input calls `launch`, `return_to_desk`, `back`, `fade_out`, `hide_window`, `close_window`, `move_window`,
  `leave_home`, `scroll_to`, `snap_of`, `desk_at`, `tile`, `pending_except`, `compute_desks`, `sync_tiles`, `recompute`
  and the tiles' `drag`, `release`, `dismiss`, `spawn`, `settle_layout`, `shift_layout`, `window_at`; overview-machine's
  `advance` calls overview-input's timer and animation handlers (12.3) and `sync_tiles` calls nothing of input.
- `Overview::open` is kept by `Overviews`; `Overview::announced_open` and `left_home` give `Notice::Opened` when `open`
  turns true and `Notice::Closed { launched: left_home }` once the overview is hidden again after an `Opened`; `launched`
  is set by `leave_home`, which the shell called before a tap or Return launches (not for `return_to_desk`).
- Keyboard: `Overview::keyboard()` is the shell's `keyboard` memo: `Exclusive` while open and neither Launching nor
  Closing (the overview is the keyboard focus target), `OnDemand` while it hands the keyboard back (`focus` timer: 120 ms
  after `finish_hide`, `Action::FocusWindow` of the launched window or the desk's most recent one), else `None`.

#### 12.4.4 Input (overview-input → machine, scene)

- Entry points (`input.rs`, `impl Overviews`): `takes_input_at(output, pos)`, `pointer_press(output, pos, device, now)
  -> bool`, `pointer_move`, `pointer_release`, `pointer_cancel`, `pointer_hover(output, pos, now) -> Cursor`,
  `pointer_leave`, `wheel(output, WheelInput, now) -> bool`, `key(output, keysym, now) -> bool`; positions are
  output-local logical and become view coordinates (minus the work area's origin). `PointerDevice::{Mouse, TouchPad,
  TouchScreen, Stylus}` (`finger()` for the last two); `WheelInput { source, v120, delta, inverted }`.
- The per-output methods (`overview/pointer.rs`, `dismiss.rs`, `keys.rs`, `wheel.rs`) keep the shell's names: `blocked`,
  `close_progress`, `edge_direction`, `edge_depth`, `tile_at`, `pointer_press`, `pointer_move`, `pointer_release`,
  `pointer_cancel`, `long_press_fired`, `edge_scroll_step`, `land`, `carried_position`, `hover`, `hover_leave`;
  `desk_dismissed`, `refuse_fired`, `clear_all`, `close_all_fired`, `prune_hidden`, `add_desk`, `step_add_fade`,
  `create_desk`, `tap_chrome`; `press_key` (xkb keysyms, `keys::keysyms`), `move_focus`, `focus_rect`, `show_focus`;
  `wheel`, `switch_desk`, `follow_switch`.
- Buttons come first: a press whose point `Overview::chrome_at(x, y)` (overview-scene) names goes to that button (a tap:
  released before HyperTK's 400 ms long press, never farther than 8 px from where it went down, as a TapHandler of the
  shell's layer windows), never to the pointer area; every event of a mouse, a touchpad or a pen, pressed or not, sets
  `Overview::hover` as HyperTK hovers (every tile, miniature and button under the pointer, each kept with its item until
  the next event), which the scene reads, and the cursor is `Cursor::Pointer` over a button.
- The dev functions (`dev.rs`): `steps_of`, `KEY_NAMES`, `HOLD_DELAY_MS`, `PLAYER_STEP_MS`, `PlayedDrag`,
  `Overviews::{dev_key, dev_drag, dev_hold, dev_add, dev_state, step_played_drag}`; exposing them over IPC (and the
  `HYPER_SHELL_DEV` gate) is FLEET(Picture and tools).
- The wheel (section 1 item 6, written for HyperWM, not from `wheel_step`): only while Open; `v120` of a wheel source,
  positive up or left after Qt's sign rule (vertical `−v120.y`, horizontal `−v120.x`, both negated when `inverted`;
  the larger magnitude wins, ties take the vertical); `WheelState` sums the units while the direction stays and
  restarts the sum when it changes; every full 120 switches one desk (`wheel_desk_id`'s desk, else the current one, plus
  the step; out of range nothing), and the guard (150 ms) then drops the units until it ends. What touchpads and
  continuous sources do is overview-input's decision, with a comment (the shell multiplied touchpad pixels by 12).
- No cancel-long-press dispatch (section 1 item 4): the glue cancels the recogniser's long press for every touch the
  overview takes.

#### 12.4.5 Navigation (overview-navigation → machine, scene, glue)

- `navigation::{OverviewAction, overview_action, Navigation, Swipe, Card, card::{icon_of, label_of, card_x, card_y},
  DISPATCH_DELAY_MS, EXIT_MS, card::SCALE_MS}` and `Overviews::{navigation_begin, navigation_move, navigation_stall,
  navigation_end, navigation_cancel, advance_navigation, navigation_deadline}`.
- The swipe runs its own `hypertk_gestures::NavigationTracker` in the output's dp (`offset / px_per_dp`, height above
  the edge `(screen height − (origin.y + dy)) / px_per_dp`), as the shell fed its gesture; `navigation_stall` (the
  recogniser's update without motion at its 300 ms pause deadline) calls `stalled`. The release decides with
  `NavigationState::released(&NavigationContext { overview_distance_dp: fallback_distance(screen height in dp),
  overview_open, screen_height_dp })` (section 1 item 7).
- The live tile: `wants_live_tile` = no overview open there and no shell overlay (`MonitorInfo::shell_overlay_open`);
  once `shows_overview` holds, `Overview::begin_gesture`; on every move `Overview::gesture = GestureInput { dx, up:
  max(0, −dy), attached: ever_paused, follows }` then `follow_finger`; at the lift `end_gesture(outcome, −v.y ×
  px_per_dp)` before the action (the shell's order). The card's overview distance is `Overview::drag_length()` while the
  live tile runs and it is known, else the fallback distance.
- Actions: `overview_action(outcome, overview_open)`: OpenOverview → `Shared::toggle_recents(output)` unless open there;
  CloseOverview → `close_all` when open there; Home → nothing in HyperWM (the shell raises its home screen on the notice;
  with the live tile the overview's `go_home` runs; docs/HOME.md proposes that HyperWM handles Home itself, contract
  1.4); Switch → `Action::FocusLast` (Previous) or `Action::CycleNext`
  (Next), 260 ms later when a shell overlay was open (the shell closes it on the notice), else at once. Every outcome
  but None sends `Notice::Navigation { output, outcome }` with the action's outcome: Home with no overview open →
  `Home`; Home with the overview open and Recents → `Overview`; Previous → `Previous`; Next → `Next`.

#### 12.4.6 The scene (overview-scene → glue, renderer)

- Primitives (architect, `scene/mod.rs`): `Scene { output, work_area, primitives }`; `Primitive::{PushGroup(Group),
  PopGroup, Fill, Border, Shadow, Window { address, dest }, Wallpaper { output_rect }, OverviewBackground { output_rect
  }, Image { path, dest }, Symbol { name, rect, size, color }, Text(TextRun)}`; `Group { transform, opacity, clip:
  Option<RoundedRect> }`; `Transform { scale, dx, dy }` (`scale_about`, `then`, `map`, `map_rect`); output-local
  logical coordinates; opacity multiplies down the groups as Qt Quick's does.
- Context: `scene::build::SceneContext { theme: &Theme, text: &dyn TextMeasurer, apps: &dyn AppLookup, draw_wallpaper
  }`; `scene::build::build(&Overview, &SceneContext) -> Scene`; `Overviews::scene(output, cx) -> Option<Scene>` (while it
  shows) and `Overviews::card_scene(output, cx) -> Option<Vec<Primitive>>` (the navigation card over everything).
- Chrome (`scene/chrome.rs`): `ChromeTarget::{AddDesk(Side), ClearAll, Dismiss(tile), CloseWindow { tile, address }}`,
  `decorations`, `corner_radius`, `clear_all_size(text, profile)` (machine's `update_model` uses it), `CLEAR_ALL_LABEL`,
  `EMPTY_TEXT`, `Overview::chrome_at(x, y)` and `Overview::chrome_visible(target)` (input uses them).
- Text, icons, theme (architect): `TextStyle { pixel_size, weight: FontWeight }`, `TextMetrics { width, height, ascent
  }`, `trait TextMeasurer`; `icon::symbols`, `symbol_opsz`, `AppIdentity { name, icon }`, `trait AppLookup { identity,
  icon_file }`; `Color` (straight sRGB), `tint`, `with_alpha`, `Role` (17 roles), `Theme::{from_fn, color}`.
- In the compositor (overview-scene): `ThemeSource` (the shell's `wallpaper`, `seed_color`, `dark_mode`,
  `color_scheme`, `draw_wallpaper`, `theme_source` and `icon_theme`, pushed or read from `hyper-shell.lua`; hypertk-color's role table; the built-in values without them),
  `theme_for`, `variant_of`; `FontMeasurer` (hypertk-text; `with_dirs` for fixture fonts); `AppIdentities`
  (hypertk-svc-desktop's `AppCatalog::scan`, hypertk-image's `IconTheme::lookup`; `with_dirs` for fixtures).
- The theme's clock (overview-scene, as built): `ThemeSource::new` generates at once (the seed's scheme, or the
  wallpaper's on a worker with the baseline until it lands); `reload_at(now)` after a change of the shell's files (or `set_pushed` after the shell's push)
  applies the mode and `draw-wallpaper` at once and (re)starts the shell's 50 ms `regenerate` timer when a source
  changed; the glue wakes at `deadline()` and calls `advance(now)`, and `poll()` when the worker's waker (`set_waker`)
  fires. `Scene::flatten` resolves the groups for the pass element and the tests.

#### 12.4.7 The compositor's glue (overview-glue)

- `manager::OverviewManager` (`G_OVERVIEW_MANAGER`, created in `init_managers` after HyperWM's managers and reset before
  them) holds `Overviews`, the `ThemeSource`, the `FontMeasurer` and the `AppIdentities`; it listens to the event bus
  (windows, workspaces, monitors, configuration reloads, the session lock, `window.open` → `window_opened`), refreshes
  the model, ticks, flushes effects and damages the work areas.
- `model::snapshot()` builds the `Model` (12.4.1): work areas from the reserved areas, the shell's `OutputStyle`
  (`embed::host::output_style`) or HyperWM's own (section 6), the overlay flags (`embed::host::shell_overlay_open`),
  windows in the compositor's client order with their focus history rank and buffer size, the decoration options, the
  `workspace-rules` list. It is read again when the shell goes away (its styles and flags with it) and when a monitor's
  reserved areas are arranged again.
- `actions::apply` runs `Action`s as direct calls on the desktop model (the code paths of `focusmonitor`, `workspace`,
  `focuswindow`, `movetoworkspacesilent`, `closewindow`, `focuscurrentorlast`, `cyclenext`) and sends `Notice`s as
  `Event::Overview` and `Event::Navigation` to the embedded shell. A workspace id that is no number is never resolved
  as a string (that would be a relative workspace): a gone one does nothing. A notice of a gone output sends nothing.
- `input`: the input manager asks, after the session lock's checks and before `embed::input::shell_element_at`, whether
  the overview takes the point (`takes_input_at`) and routes pointer buttons (primary), motion, touch (the first point),
  scroll and keys there; while `holds_keyboard()` no client gets the keyboard focus (as `shell_keyboard_focus`); a touch
  it takes cancels the recogniser's pending long press; key bindings still run before it. Presses stay paired across
  the lock and `desktop:overview` turning off (the overview's press ends cancelled but its release and its finger's
  lift still reach nobody). A layer surface on the top or overlay layer that the compositor gives the keyboard while
  the overview holds it (an exclusive one that maps) gets the keys, as over the shell's overview layer. When the
  overview lets go, the keyboard returns only to a surface the compositor would focus (a window's while it is mapped
  and on a workspace in sight); a shell element that lets the keyboard go meanwhile hands its surface to the overview,
  and one that has it when the overview lets go keeps it.
  A hand-back is pending while its overview shows or its 120 ms timer runs. The monitor focus follows a motion, a
  click and a touch the overview takes, as the input manager moves it. The edges' workspace swipe does not begin in
  the overview. (Review fixes, unit review-overview-compositor.) The cursor is set from `Overviews::cursor` after a
  mouse's press, motion and release too, as HyperTK sets it on every event of a hovering device (integration).
- `dispatcher`: `overview` with `toggle` (also empty), `open`, `close`, an optional output name; registered with
  `DispatcherOrigin::Builtin`; it does nothing while `desktop:overview` is off.
- `render`: `shows_on`, `scene_for`, `card_for`, `send_frame_callbacks` (FLEET(Picture and tools): the pass element and
  the renderer's frame events); none of them gives anything while the session is locked.
- Configuration: `desktop:overview` (bool, default true; "HyperWM option: the window overview, docs/OVERVIEW.md; off:
  the `overview` dispatcher does nothing and bottom-edge swipes are posted as the `bottomswipe` IPC events of patch
  0004"), in `hyperwm_values` after the `desktop:` keys, with the schema regenerated and the config crate's counts
  updated. The shell's theme (pushed through `Host::set_shell_theme`, or read leniently from `hyper-shell.lua` and the
  shell's state file) feeds overview-scene's `ThemeSource`.
- Lock: `Overviews::set_locked(true)` closes it (the shell's `close_all` on lock); while locked it takes no input
  (the lock screen first) and nothing opens it. A navigation swipe under way is cancelled first (`navigation_cancel`),
  as is one whose touchscreen goes away.

### 12.5 Decisions of the architect

- Revealing is gone (section 1 item 1): the content shows at once; `revealed`, `reveal_timer` and `anchor_pictured` are
  not ported (the test `revealing_waits_for_the_anchor_desk_s_pictures_or_three_ticks` is `#[ignore]`d with that reason
  and an own test checks that the content shows at once).
- A miniature's picture is the window's buffer (`WindowInfo::buffer`), top-left aligned and fitted by its aspect; the
  fallback surface shows while there is no buffer or it is smaller than the miniature by more than 1 px; the carried copy
  stretches it. `pictured` survives only as the picture rule.
- The navigation's text events, NavigationPull, the stale timer, the replays and the dev IPC of navigation stay with the
  shell; the shell's gesture recogniser (`gesture.rs` apart from `overview_action`) is replaced by hypertk-gestures'
  (section 1 item 7).
- `refresh()` is a no-op (the model is current); `OverviewGesture` is gone (the navigation drives the overview
  directly); the `OverviewGesture.length` binding becomes `Overview::drag_length()` read by the card.
- The card is drawn by the compositor over everything on its output; its `band` is the room below the work area.
- The `recents` IPC target's functions are ported as `dev.rs`; the target itself is FLEET(Picture and tools).
- Window addresses stay strings (bare hex, as `j/clients`), so the shell's tests port with their values; the glue maps
  them to windows.

### 12.6 Test plan

General: expected values come from hyper-shell's code and tests at fd0c645, this document and the specifications, never
from running the code under test. hyper-shell's tests keep their names (snake_case functions) and their expected values;
a test adapted to section 1 keeps its name and says what changed in a comment. hyperwm-overview's tests are integration
tests in `crates/overview/tests/` (with `mod support;` where they need the fixture); the compositor's run on the headless
backend with simulated input devices (as `crates/compositor/tests` do), configuration tests with private `HYPERDE_CONFIG_DIR`, `XDG_CONFIG_HOME` and
`XDG_RUNTIME_DIR` directories under the target directory, font and icon tests with fixture directories under the target directory.

| Unit | hyper-shell tests it ports (target) | Own tests (at least) |
|---|---|---|
| overview-model | recents_layout.rs: `side_desk_ids`, `desks_of_a_monitor_by_number`, `windows_stack_from_the_bottom`, `empty_inactive_workspace_is_no_desk`, `new_desks_stand_by_their_numbers`, `dismissed_desks_are_left_out`, `new_workspace_id_is_the_lowest_free_number`, `empty_desks_numbered_as_a_user_expects`, `pending_desks_open_under_the_number_they_show`, `pending_desk_with_its_workspace_on_its_monitor_is_that_desk`, `miniature` (`recents_layout_model.rs`); core/workspace_rules.rs: `ranges`, `rules_that_count_for_nothing`, `add_desk_within_the_monitors_range`, `new_desk_numbers_within_the_range` with the JSON cases as `WorkspaceRule`s (`workspace_rules.rs`); recents/tests.rs: `desks_made_here_get_keys_from_tokens_and_are_kept_per_output`, `resolved_desks_are_the_logic_s_resolve_pending_with_the_rules_ranges` (`recents_store.rs`); desk_tile.rs: `labels_name_numeric_desks` (`model_entries.rs`) | `window_list` placement and the empty list without a monitor, `join`, `current_index`, `recent_window_on`, hidden windows (hide, prune, "*"), `desk_label` edge cases |
| overview-motion | recents_layout.rs: `carousel_tile_is_capped_and_centred`, `carousel_leaves_room_for_neighbours`, `tiles_have_the_work_areas_shape`, `page_spacing_by_smallest_width`, `add_desk_button_beside_the_first_tile`, `carousel_left_add_desk_comes_last_and_centres`, `large_left_add_desk_keeps_side_margin`, `clear_all_above_the_row`, `empty_area_gives_no_tiles`, `curve_scale`, `snapping`, `scroll_to_show_and_visibility`, `keys`, `nearest_toward` (`recents_layout.rs`); motion.rs: all 9 (`motion.rs`); transition.rs: all 12 (`transition.rs`); spring.rs: `a_new_target_steps_frame_by_frame_as_motion_step_with_the_first_frame_one_60th`, `it_settles_at_the_threshold_on_the_target_and_emits_once`, `jump_animate_offset_and_animated_off` (`spring.rs`, on `SpringValue`); recents_window/tests.rs: `settle_curves_are_the_qml_easing_table` (`anim.rs`) | `Tween` (first tick, `with_from`, `behavior_to`, zero duration, `complete`), every `Curve` against Qt's formulas, the example numbers of the specification (section 3.8), `Profile` |
| overview-machine | recents_window/tests.rs: `dispatches_are_the_classic_dispatcher_strings` (the actions and phase names), `desks_are_the_layout_s_desks_with_their_windows_placed_in_the_area`, `the_result_is_the_logic_s_layout_and_the_side_desks`, `opening_atomically_settles_with_the_emphasized_curve_then_the_chrome_fades_in`, `a_swipe_drives_the_overview_attaches_and_settles_into_it`, `a_swipe_released_for_nothing_near_the_bottom_closes_at_once`, `a_swipe_home_goes_home_shrinks_and_fades_out_after_300_ms`, `launching_a_desk_dispatches_its_workspace_and_focuses_a_window_120_ms_after`, `launching_a_made_desk_opens_its_workspace_on_this_screen`, `an_opening_window_fades_the_overview_out`, `closing_from_elsewhere_returns_to_the_desk_and_keyboard_states_follow`, `revealing_waits_for_the_anchor_desk_s_pictures_or_three_ticks` (`#[ignore]`, 12.5) (`recents_window_phases.rs`); desk_tile.rs: `the_tile_springs_to_the_layout_and_follows_placed`, `a_dismiss_drag_follows_the_finger_and_a_release_leaves_or_springs_back`, `spawn_comes_in_from_the_side_and_jump_to_place_resets_the_springs`, `windows_are_miniatures_kept_by_address_and_window_at_finds_the_topmost` (`desk_tile_state.rs`) | every transition T1 to T13 and `reset_state`, the anchor and its fallbacks, the scroller's following rules, `Notice::Opened`/`Closed { launched }`, the keyboard modes, several outputs (one open at a time, the shared store), the lock, `next_deadline`, `shown_windows`, the content showing at once (`overviews.rs`) |
| overview-input | recents_window/tests.rs: `a_tap_launches_the_desk_under_it_and_beside_the_tiles_returns_to_the_desk`, `a_finger_s_drag_past_8_dp_scrolls_with_a_quarter_beyond_the_ends_and_snaps`, `a_mouse_never_scrolls_and_picks_a_window_up_at_once`, `a_finger_s_vertical_drag_dismisses_a_tile_and_closes_its_windows`, `a_held_finger_picks_a_window_up_and_carries_it_to_another_desk`, `a_carried_window_raised_half_way_out_flies_off_and_is_closed`, `a_carried_window_thrown_sideways_flies_to_the_next_desk_that_way_and_lights_it`, `a_carried_window_let_go_near_its_desk_goes_back`, `a_carried_window_near_an_end_of_the_row_scrolls_it`, `keys_move_the_focus_open_desks_and_dismiss`, `escape_scrolls_to_the_running_desk_first_then_returns_to_it`, `clear_all_dismisses_every_tile_and_closes_every_window_300_ms_later`, `an_add_desk_button_fades_makes_the_desk_and_it_springs_in`, `the_new_desk_springs_in_from_beyond_the_edge`, `a_dismissed_desk_before_the_middle_keeps_the_middle_one_in_place`, `a_tap_on_the_moving_row_only_stops_it`, `a_press_ignored_while_settling_does_nothing`, `every_finger_s_press_keeps_the_touch_and_only_a_window_starts_the_long_press` (adapted: no dispatch, section 1 item 4) (`recents_window_input.rs`); `the_wheel_switches_desks_by_notches_with_a_150_ms_guard` rewritten for section 1 item 6 (`wheel.rs`); desk_tile.rs: `buttons_emit_their_signals` (`recents_window_input.rs`); recents/tests.rs: `the_dev_functions_refuse_without_the_dev_hook_or_an_open_window` (the open-overview part), `the_state_is_the_qml_s_json`, `keys_by_name_and_add_by_side`, `a_played_drag_without_movement_is_a_tap`, `a_played_drag_moves_every_16_ms_and_releases_at_the_last_step`, `a_played_hold_waits_500_ms_before_it_moves` (`recents_dev.rs`) | every press, move, release and cancel path (blocked, caught row, buttons first, hover and cursors), the four carry outcomes with mouse and finger, edge scrolling at both ends, hidden windows, refused closes coming back, every key with the focus model, the wheel's sum, direction change and guard |
| overview-navigation | navigation.rs: `names_icons_and_labels_are_the_qml_texts`, `a_slow_swipe_up_with_a_rest_opens_the_overview`, `a_fast_swipe_up_goes_home_and_without_the_live_tile_brings_the_desktop` (the home as a notice), `the_overview_starts_only_past_the_slop_at_an_ordinary_pace`, `a_quick_swipe_with_all_apps_open_at_home_closes_it_and_stays_home` (the overlay flag and the notice), `along_the_edge_switches_windows_through_the_dispatch` (the actions), `a_switch_with_an_overlay_open_closes_it_and_dispatches_after_260_ms`, `the_stall_timer_pauses_a_resting_finger_after_300_ms`, `a_swipe_that_does_something_hides_the_keyboard_on_its_screen` (the notices), `locked_ignores_everything_and_garbage_does_not_parse` (the lock part), `from_an_open_overview_a_swipe_up_closes_it`, `the_overview_distance_follows_the_overview_while_it_is_live` (`navigation.rs`); overview_gesture.rs: `a_swipe_begins_updates_and_is_released_as_the_qml_singleton_does` (the live tile's begin, update, release); gesture.rs: `overview_actions` (`navigation.rs`); navigation_window.rs: `the_card_is_hidden_while_the_overview_is_held_back`, `the_card_follows_the_finger_clamped_and_rises_to_the_overview_point`, `the_card_leaves_sideways_or_down` (`navigation_card.rs`) | the outcome-to-notice table, the tracker in dp with a style's density, the live tile held back while quick, no live tile with a shell overlay or an open overview; on the headless backend (`crates/compositor/tests/overview_navigation.rs`): a simulated touchscreen swipe that opens the overview, one that goes home, one that switches to the previous window, `Event::Navigation` to a test shell, the IPC events kept with the overview disabled |
| overview-scene | desk_tile.rs: `decorations_show_by_pointer_hover_focus_and_drop`, `a_window_header_shows_on_large_enough_miniatures`, `pictured_needs_a_picture_in_every_window_and_a_desk_without_windows_never_is` (the aspect fit and the fallback with live buffers) (`desk_tile_scene.rs`); theme.rs: `the_baseline_seed_gives_baseline_js_in_every_role`, `pick_reads_the_mode_and_falls_back`, `the_seed_gives_the_scheme`, `the_wallpaper_image_gives_its_source_colour`, `several_changes_within_50_ms_regenerate_once` (`crates/compositor/tests/overview_theme.rs`); desktop_entries.rs: `ids_are_file_ids_without_desktop`, `lookups_follow_quickshells_rules` (`crates/compositor/tests/overview_apps_text.rs`) | every primitive of the scene against the shell's numbers for fixed inputs (backdrop, tile shadow, content, wallpaper crop, miniature fit and fallback, header, title width, close button, empty icon, chip and label width, border, dismiss button, add-desk buttons, Clear all, scrim, carried copy and shadow, "No recent items"), the radius blend and decorations, `chrome_at` hit areas, the card's primitives, the measurer on fixture fonts, the app lookup order and letter tile on fixture entries |
| overview-glue | hyper-shell's decoration-options module (see NOTICE): `the_options_are_read_at_the_start`, `a_reload_reads_again_and_a_read_during_a_read_reads_once_more` (the options read from the configuration after a reload) (`crates/compositor/tests/overview_glue.rs`) | on the headless backend: opening and closing by the dispatcher, launching a desk switches the workspace, moving and closing windows reach the desktop model, keys go to the overview while it is open and to the launched window after the hand-back, a locked session closes it and gives it no input, the test shell gets `Event::Overview`, a shell style changes the overview's density and radius, the model adapter (work areas, client order, focus history, buffers, rules), frame callbacks to the desks shown, the configuration option; the startup test still passes |

Exclusions known now (each keeps a comment or a `// FLEET(<fleet>):` note where code would be, and an `#[ignore =
"<reason>"]` test where the shell has one): `wheel_notches_as_gnome_takes_them` and `wheel_step` (GNOME, section 1
item 6; no test is kept, the reason is listed); thumbnails.rs' three tests and desk_tile.rs'
`a_stopped_picture_restarts_after_300_ms_at_most_five_times` (no captures, section 1 item 1; `#[ignore]`d in
`desk_tile_state.rs` and `tests/thumbnails.rs` of overview-machine); recents/tests.rs'
`headless_it_makes_no_window_and_no_target` (no layer windows or IPC target in HyperWM; `#[ignore]`d in
`recents_dev.rs`); the shell's core/workspace_rules.rs tests (its reading machinery; section 1 item 8); gesture.rs'
recogniser tests other than `overview_actions` and navigation.rs' `replay_steps_parse_as_the_qml_regex`,
`navigation_swipe_events_are_handled_as_the_compositors`, `the_dev_functions_answer_the_qml_texts`,
`a_replay_plays_its_steps_at_their_own_pace`, `the_raw_event_bottomswipe_is_followed`, `the_stale_timer_is_thirty_seconds`
(text events, replays and dev IPC stay with the shell; section 1 item 7); navigation_window.rs' three handle tests (the
handle stays with the shell, section 2); the decoration-options module's test that nothing is read outside the compositor (no IPC);
the drawing (FLEET(Picture and tools)). Found by the integration: gesture.rs' `parse` (the text events, section 1
item 7), navigation_pull.rs' seven tests (NavigationPull stays with the shell, 12.5), core/screen_profile.rs' eight tests
(the shell's screen profile; HyperWM takes the density, frame radius and touch first from `Host::set_output_style` or its
own values, section 6, and `profile.rs` has its own tests) and core/shell_state.rs' twenty tests (the home screen, the
overlays, the shell's clock and its IPC target stay with the shell; the overview uses only `toggle_recents` and
`close_all`, which `overviews.rs` tests through `Shared`). None of these has an `#[ignore]`d stand-in: none of their code
is in HyperWM.

## 13. Redesign: one background, desks in rows, windows as covers (owner, 2026-12-27; built except the drawing)

The owner decided this after the fleet Overview. It replaces the carousel of desk tiles that sections 1 to 12 describe;
the desk model, the state machine's phases, the glue and the navigation gesture stay. The fleet Overview 2 built it
before Picture and tools draws the overview (13.5); section 14 is its as-built layout, ownership and contracts.

### 13.1 Owner's decisions

1. **One background.** The overview shows the desktop wallpaper once, behind everything, not GNOME's two layers (a
   backdrop plus the wallpaper inside every desk).
   - The overview draws no background of its own. While it shows, the work area keeps the scene's wallpaper, and the
     rows lie over it. The wallpaper is what the shell draws on the Desktop layer with the role `Wallpaper`; in
     standalone HyperWM it is the output's `background` layer surfaces.
   - The rest of the Desktop layer (the desktop's icons), the `bottom` layer surfaces and the workspace are not drawn in
     the work area while the overview shows.
   - The wallpaper is a still image or a video. Both of the shell's wallpaper managers stay, and a switch on its
     Wallpaper page picks the one that draws. The still image handles HDR as the video does: passthrough on an HDR
     output, tone mapped elsewhere.
   - The contract needs no addition: it already carries an image's colour description (`ShellImage::color`, with PQ and
     BT.2020).
   - There is no separate picture for the overview. `OverviewBackground` stays in contract 1.3, since the contract
     changes only by additions, but nothing uses it: HyperWM still never draws such an element and never gives it input.
2. **Desks are rows**, stacked vertically; the overview scrolls between them vertically.
3. **A desk's windows are a horizontal row of covers**, as KDE Plasma's Cover Switch shows windows. The selected window
   faces the viewer in the middle. The others stand on both sides, turned towards the middle and overlapping. The row
   scrolls left and right.
4. **Keys and wheel.** The mouse wheel and the Up and Down keys move between desks. The Left and Right keys move between
   the selected desk's windows. Switching windows adds little in dwindle, where every window is visible anyway, but much
   in monocle and the other layouts that stack windows.
5. **Window menu.** A window has a menu at its top-left corner that slides out, as Android's task menu does, with "Move
   to desktop". After a move the focus does not go to the other desk: the overview stays on the row the window left,
   and the desktop's focused workspace does not change. The glue's move is already `movetoworkspacesilent`. (13.2
   item 1 shows the menu on the selected window only.)
6. **Close button.** A window has a close button at its top-right corner. Closing is a request, never a kill, as now.
   (13.2 item 1 applies the same restriction.) Revised by the owner on 2026-12-28 (docs/BACKGROUND.md): the button
   sends the window to the background instead of closing it, and the app keeps running. The code still sends a close
   request; the background action comes with docs/BACKGROUND.md's unit of Picture and tools.

### 13.2 Defaults (the owner started the fleet Overview 2 with them on 2026-12-27; he may change any of them later)

1. **Menu and close button only on the selected window.** They show only on the middle window, which faces the viewer.
   On a turned cover they would be too small and skewed to hit. A click or tap on a side window first brings it to the
   middle.
2. **The menu's entries.** "Move to desktop" opens the monitor's desks by their labels, with "New desktop" at the end
   (the desk model's pending desks already make one). The window flies to its new row, and the row it left selects its
   right neighbour, or its left one when it was the last. More entries (fullscreen, floating, pin, move to monitor) are
   added only when the owner asks for them.
3. **Order of the windows in a row.**
   - The layout's own order where it has one: scrolling's columns left to right, and top to bottom within a column;
     monocle's cycle order.
   - Otherwise the windows' positions: the centre's x, then its y.
   - When the overview opens, the desk's focused window is the selected one.
   - Not the most-recently-used order of a task switcher, which would reorder the row after every switch.
4. **Direction.** Wheel up and the Up key go to the desk above; wheel down and the Down key go to the desk below. Natural
   scrolling reverses the wheel, as it does elsewhere.
5. **Touch.**
   - After the slop, a drag locks to one axis: vertical drags scroll desks, horizontal drags scroll windows.
   - A long press on the selected window (400 ms, as now) picks it up. Dropped on another row, it moves there silently.
   - Two of the shell's gestures are dropped because they fight the vertical scroll: throwing a window up to close it
     (the close button replaces it) and dragging a desk tile away to dismiss it (the row's dismiss button replaces it).
6. **Mouse and touchpad.**
   - Vertical wheel and vertical two-finger scrolls move between desks. A horizontal wheel or tilt, Shift with the
     wheel, and horizontal two-finger scrolls move between windows. Each axis sums on its own with the same rule: one
     step per 120 units and the 150 ms guard (section 1, item 6).
   - A click on the selected window launches it: the overview closes onto it. A click on the background goes back to
     the desk, as now.
7. **Keys.**
   - Return launches the selected window; Escape goes back.
   - The Menu key or Shift+F10 opens the selected window's menu. Up, Down, Return and Escape then act in the menu, and
     Escape closes only the menu.
   - Delete closes the selected window. Today Delete dismisses the focused desk; the row's dismiss button takes over.
     With docs/BACKGROUND.md, Delete sends the window to the background, as the close button does (proposed).
   - Shift+Up and Shift+Down move the selected window to the desk above or below, silently.
   - Home and End select the row's first and last window; Tab and Shift+Tab act as Right and Left.
8. **Rows.**
   - The selected desk's row is centred vertically; the rows above and below show in part, smaller and dimmed.
   - Every row has the desk's label chip (`Desktop N`) and its dismiss button at its top-left.
   - "Add desk" is an empty row after the last one. Clear all moves to the work area's top-right corner. An empty desk's
     row shows the empty-desk icon.
9. **Dimming.** A dimming layer between the wallpaper and the rows keeps the covers readable over a moving video: the
   theme's scrim colour at about 40%, tuned by eye. Blur comes only once the renderer has it.
10. **Cover geometry** (starting values, tuned by eye once the renderer draws them).
    - The selected cover fits into 50% of the work area's width and 55% of its height, keeping the window's aspect.
    - Side covers are turned by 60° about their vertical axis and scaled to 85%. On screen each shows a strip 6% of the
      work area's width wide, so four fit on each side; covers past the work area's edge are not drawn.
    - The perspective's eye stands in front of the work area's centre, at 1.5 × its width.
    - Covers have the windows' rounding, the theme's shadow and no reflection.
11. **Desk switching outside the overview** also runs vertically (the workspace animation style `slidevert`, vertical
    touchpad workspace swipes), so that the overview and the desktop agree in space. This is a default of HyperDE's
    configuration, not a change in the compositor; it comes with HyperDE's default configuration in Picture and tools.
12. **Transition.** The bottom-edge swipe and the atomic opening move every window of the running desk from its place on
    screen to its cover, instead of shrinking the desk as one tile. Position, size and turn are interpolated with the
    existing settle curves and springs. The rows above and below come in with the swipe's attach progress. The
    navigation's outcomes, the card, Home, Previous and Next stay as they are.

### 13.3 What changes in the code

- **Stays:**
  - `model::*`: desks, pending desks and their numbers, ranges, the store, the entries and the hidden windows;
  - `anim`, `time`, `profile`, `geometry`, `js`, `effects`, `dev`;
  - `motion`: its springs stay; its dismiss and carry parts are adapted to the dropped gestures;
  - `Overviews`: per output, the opening's reconciliation, the lock and the dispatcher;
  - `overview::mod`, the per-output state, extended with the rows and covers;
  - the wheel's summing (`overview::wheel`) and `input`, both gaining a second, horizontal axis;
  - the press, the slop, the long press and carrying in `overview::pointer`, and adding desks and Clear all in
    `overview::dismiss`;
  - the navigation's outcomes and its card, and `scene::{card, text, icon, theme}`;
  - the whole compositor glue, with the reviews' fixes: the model adapter, manager, actions, input route, keyboard focus
    and hand-back, dispatcher, theme, text and apps.
- **Added:** the window order of 13.2 item 3. The glue reads it from the layouts through a HyperWM query on the tiled
  algorithms (scrolling's columns, monocle's order) and falls back to positions.
- **Replaced:**
  - `layout` (the carousel) by the rows and covers;
  - `transition` (the live tile) by the windows' flights;
  - `overview::{derive, tile}` (the desk tiles) by rows and covers;
  - in `overview::machine` the phases stay and the placement changes;
  - `overview::keys` by 13.2 item 7;
  - the desk-dismissing drag and the throw to close in `overview::{pointer, dismiss}`;
  - `scene::{build, chrome}` by rows, covers, the window chip with its menu and the close button.
- **The scene gains a projective transform.**
  - `scene::Transform`, today a uniform scale and a translation, gets a perspective form: a 3×3 matrix that maps an
    item's local rectangle to output coordinates. Groups compose it.
  - The renderer samples textures perspective-correctly, and evaluates rounded-rectangle coverage, borders and shadows
    in local coordinates, so that corners stay round under perspective.
  - Covers are drawn in depth order, back to front, the outermost first.
  - `chrome_at` and every hit test map points back with the inverse matrix, and find nothing where the inverse mapping
    has w ≤ 0 (behind the eye).
  - This lands before Picture and tools, so that its pass element is written for it once.
- **The doc comments** of `ElementRole::Wallpaper` and `ElementRole::OverviewBackground` in `crates/embed/src/scene.rs`
  are updated to this section. Contract 1.3 itself does not change.
- **Tests.** The ported tests that pin the carousel (layout, transitions, desk tiles, the tiles' scene, the keys) are
  replaced by tests of this section; the fleet's architect lists both by name. The tests of what stays are kept.
- **Licence.** KWin is GPL, so the covers are written from this description, and no code or numbers come from KWin's
  Cover Switch. The new files are HyperWM's own; inside `hyperwm-overview` they carry the crate's Apache-2.0, as the
  fleet Overview's own files do.

### 13.4 HyperTK's side

- Both of the shell's wallpaper managers, the still image's and the video's, stay. A switch on the Wallpaper page picks
  the one that draws.
- The still image gets HDR as the video has it: decoding HDR stills and handing them over with their colour
  description; passthrough on HDR outputs, tone mapping elsewhere.
- The image chosen for the overview's background alone goes away; the overview shows the wallpaper that draws.
- Nothing else in section 8 changes.

### 13.5 Plan and estimate

- **The fleet Overview 2**, before Picture and tools:
  - the architect;
  - one code stage: rows and covers with their motion; the state machine with the flights; input (pointer, touch,
    wheel, keys, and the menu's input); the scene and chrome with the projective transform, the menu and hit testing;
    the navigation's flights; and the glue's window order and silent move to a new desk;
  - the completion audits, the reviews and the integration.
- **Estimate.** It is counted from the fleet Overview's measured stages (MAP.md section 8): the architect 37 min, the
  code stage 48 min, the reviews 45 min and the integration 11 min.
  - Lower bound, 2 h 30 min: those times plus one audit of about 10 min that finds nothing left.
  - Upper bound, 4 h 40 min: each of those stages a quarter longer, for the larger code stage, plus three rounds of
    finishers (about 1 h 40 min).
  - No source tests can be ported this time, so the audit's test list comes only from this section.
- **Picture and tools** then draws the overview scene with the projective transform. While the overview shows, it keeps
  only the Desktop layer's `Wallpaper` elements (in standalone HyperWM, the `background` layer surfaces) in the work area,
  colour-managed by the scene's ordinary element pass, and draws the dimming and the rows over them.

## 14. Fleet Overview 2: layout, ownership and contracts (architect, 2026-12-27)

Binding for the six units of the fleet's code stage: overview2-rows, overview2-machine, overview2-input, overview2-scene,
overview2-navigation and overview2-glue. Section 13 says what the redesign is (13.1 and 13.2 are binding); this section
says where every piece lives, who writes it, how the pieces meet and what each unit tests. Sections 12.3 (the clock) and
12.4.1 (the model's inputs) stay valid where this section does not change them; docs/CONVENTIONS.md stays binding for the
compositor's code, docs/SKELETON.md section 5 for the markers, docs/DESKTOP.md for the desktop model.

### 14.1 State left by the architect

- `cargo check --workspace --all-targets --offline` passes; clippy `-D warnings` and the x86_64-unknown-linux-gnu check
  pass for hyperwm-overview, hyperwm-compositor and hyperwm-embed; every remaining test passes (hyperwm-overview's, the
  compositor's whole suite, among them `compositor_startup`); `cargo --offline xtask license-check` passes. No new
  dependency; hyperwm-embed is unchanged (contract 1.3).
- The carousel is gone from the code: `TileState`, the layout result, the scroller, the focus ring, the wheel's desk
  switching, the dismissing drag, the throws, the backdrop and the per-tile wallpaper (`Primitive::Wallpaper`,
  `Primitive::OverviewBackground` and `SceneContext::draw_wallpaper` are removed). The new state, types and signatures
  are written (14.4).
- Written in full by the architect (the unit named in 14.3 keeps them): the state in `overview/mod.rs`; the projective
  `scene::Transform` with its composition, inverse and hit-test mapping, and `scene::Clip`/`Flat`; the definitional
  cover functions `CoverPose::lerp`, `covers::eye`, `face_size`, `place_pose`, `pose_transform`; `RowState`'s springs
  (`overview/row.rs`); `motion::carry_outcome` (Move or Back); `WheelInput::axes`, `Modifiers`, `WheelUnits`; the
  glue's `modifiers()`; `ITiledAlgorithm::window_order` (default `None`); `Overview::{select_row, select_cover,
  add_desk_side, first_row, last_row, selected_row, selected_cover, selected_window, running_row_in_view,
  scroll_rows_to, row}` in a first form.
- Interim bodies keep the phases, the launch, the hand-back, the notices, the lock, the dispatcher and the glue working
  while the units write theirs: the rows know their offsets but nothing is drawn or hit (`update_rows`), the scene is
  the content group alone, no button exists (`chrome_targets_at` is empty), Escape and Return are the only keys, the
  wheel does nothing, a tap on the background goes back. Every interim body carries `// TODO <unit>: <what>`;
  everything not yet written is `todo!("<unit>: <what>")` on no path startup or the remaining tests reach. A unit is done
  only when no `TODO` and no `todo!` of its name is left.
- The units share the working tree: a test that needs another unit's part runs again once that part is there; a unit
  that waits for another names the missing part in `not_done` only if it never comes.

### 14.2 Module layout

hyperwm-overview (`crates/overview/src`, Apache-2.0):

| File | Status | Contents |
|---|---|---|
| `anim.rs`, `time.rs`, `profile.rs`, `geometry.rs`, `js.rs`, `effects.rs`, `model/*` | stay | unchanged (`Model::window_order` added) |
| `covers.rs` | new | covers: `CoverPose`, `Eye`, the 13.2 item 10 constants, faces, poses, perspective, arrangement, drawing order, the window order |
| `rows.rs` | new | rows: `RowPlace`, `row_place`, `row_step`, `clear_all_rect`, `dimming`, `DIM_OPACITY` |
| `layout.rs` | replaced | the carousel removed; PagedView's `snap_target` stays, `snap_index` added |
| `motion.rs` | adapted | springs and `velocity` stay; `SCROLL_INDEX_THRESHOLD` added; `CarryOutcome::{Move, Back}`; the dismissing drag and the throws removed |
| `transition.rs` | adapted | the live tile's `place` removed; settle, attach, drag length, shift, resistance stay |
| `flight.rs` | new | the windows' flights: `flight_pose`, `entry_shift` |
| `overview/mod.rs` | rewritten | the state (14.4.2) |
| `overview/derive.rs` | adapted | model, desks, rows, selection, anchor, `update_rows` |
| `overview/row.rs` | replaces `tile.rs` | `RowState`'s springs, dismiss, spawn, opacity, `cover_index` |
| `overview/machine.rs` | adapted | the phases stay; placement, selection, move from the menu, closing a cover |
| `overview/pointer.rs` | adapted | press, slop, axis lock, long press, carry, clicks, hit tests through the inverse, hover |
| `overview/dismiss.rs` | adapted | rows dismissed, refuse, Clear all, the add-desk row and its fade, the buttons' taps |
| `overview/keys.rs` | replaced | the key map of 13.2 item 7 |
| `overview/wheel.rs` | replaced | the two wheel axes |
| `overview/menu.rs` | new | the window menu |
| `overviews.rs` | stays | `follow_switch` removed |
| `input.rs` | adapted | `Modifiers`, `WheelUnits`, `WheelInput::{modifiers, axes}`, `Overviews::key(.., modifiers, ..)` |
| `dev.rs` | adapted | keys without modifiers, one add-desk row, the state of rows |
| `navigation/*` | stays | the swipe drives the flights through the machine's `begin_gesture`, `follow_finger`, `end_gesture` |
| `scene/mod.rs` | adapted | projective `Transform`, `Clip`, `Flat`; no wallpaper primitives |
| `scene/build.rs` | replaced | rows, covers, chrome, menu, dimming; the card's helpers (`Out`, `initial`) stay |
| `scene/chrome.rs` | replaced | `ChromeTarget` of section 13, `RowChrome`, `CoverChrome`, `MenuChrome`, hit tests |
| `scene/{card,icon,text,theme}.rs` | stay | unchanged |

The compositor (`crates/compositor/src`, BSD-3-Clause): `overview/*` stays (the glue), with `model::window_order`,
`render::{WorkAreaBackground, background_policy}` and `input::modifiers` added; `layout/algorithm/tiled_algorithm.rs`
gains `ITiledAlgorithm::window_order`.

### 14.3 Files per unit

A unit edits the files it owns and makes small targeted edits in the shared files its task names (re-read right before
each edit; never rewrite, reorder or reformat a shared file; never run `cargo fmt`). A field another unit's state lacks
is appended to `overview/mod.rs` with a comment naming the unit. A file another unit owns is changed only by appending a
block `// Added by <unit> for <use>; <owner> keeps or completes it.` at its end. Build directories: `target/<unit>`,
`target/<unit>-clippy`, `target/<unit>-gnu`. Paths are in `crates/overview` unless they say otherwise.

| Unit | Owns | Shared files it edits |
|---|---|---|
| overview2-rows | `src/rows.rs`, `src/covers.rs`, `src/layout.rs`, `src/motion.rs`, `src/anim.rs`, `src/time.rs`, `src/profile.rs`, `src/geometry.rs`, `src/js.rs`; tests `tests/recents_layout.rs`, `tests/motion.rs`, `tests/anim.rs`, `tests/spring.rs`, `tests/profile.rs`, new `tests/rows.rs`, `tests/covers.rs`, `tests/window_order.rs` | `tests/foundations.rs` (its anim, time and profile cases) |
| overview2-machine | `src/overview/mod.rs` (the state; others append), `src/overview/derive.rs`, `src/overview/machine.rs`, `src/overview/row.rs`, `src/flight.rs`, `src/transition.rs`, `src/overviews.rs`, `src/effects.rs`, `src/model/*`; tests `tests/support/mod.rs` (others append), `tests/overviews.rs`, `tests/recents_window_phases.rs`, `tests/transition.rs`, `tests/thumbnails.rs`, `tests/recents_layout_model.rs`, `tests/workspace_rules.rs`, `tests/recents_store.rs`, `tests/model_entries.rs`, new `tests/flights.rs`, `tests/selection.rs`, `tests/move_to_desk.rs` | `src/lib.rs` (module list) |
| overview2-input | `src/overview/pointer.rs`, `src/overview/dismiss.rs`, `src/overview/keys.rs`, `src/overview/wheel.rs`, `src/overview/menu.rs`, `src/input.rs`, `src/dev.rs`; tests `tests/recents_window_input.rs`, `tests/recents_dev.rs`, new `tests/wheel.rs`, `tests/keys.rs`, `tests/menu.rs`, `tests/touch.rs` | `src/overview/mod.rs` (fields), `tests/support/mod.rs` (helpers) |
| overview2-scene | `src/scene/mod.rs`, `src/scene/build.rs`, `src/scene/chrome.rs`, `src/scene/card.rs`, `src/scene/icon.rs`, `src/scene/text.rs`, `src/scene/theme.rs`; `crates/compositor/src/overview/{theme,text,apps}.rs`; tests `tests/scene.rs`, `tests/chrome.rs`, `tests/scene_card.rs`, new `tests/transform.rs`, `tests/hit_test.rs`, `crates/compositor/tests/overview_theme.rs`, `crates/compositor/tests/overview_apps_text.rs` | `tests/foundations.rs` (its colour and transform cases) |
| overview2-navigation | `src/navigation/mod.rs`, `src/navigation/card.rs`; `crates/compositor/src/overview/navigation.rs`; tests `tests/navigation.rs`, `tests/navigation_card.rs`, `crates/compositor/tests/overview_navigation.rs` | `crates/compositor/src/managers/input/trackpad/trackpad_gestures.rs` and `crates/compositor/src/managers/input/gesture_recognition.rs` if needed |
| overview2-glue | `crates/compositor/src/overview/{mod,manager,model,actions,input,dispatcher,render}.rs`; tests `crates/compositor/tests/overview_glue.rs` and new `crates/compositor/tests/overview_*.rs` targets (`overview_order.rs`, `overview_menu.rs` as it needs) | `crates/compositor/src/layout/algorithm/tiled_algorithm.rs`, `.../tiled/scrolling/scrolling_algorithm.rs`, `.../tiled/monocle/monocle_algorithm.rs` (`window_order`), `crates/embed/src/scene.rs` (the doc comments of `ElementRole::Wallpaper` and `ElementRole::OverviewBackground` only), `crates/compositor/src/compositor.rs`, `crates/compositor/src/managers/input/`, `crates/compositor/src/render/renderer.rs` (FLEET markers), `crates/config/src/values/hyperwm_values.rs` with the regenerated schema and the config crate's counts if a configuration value is needed, `crates/compositor/tests/compositor_startup.rs` if needed |

### 14.4 Contracts between units

#### 14.4.1 Coordinates, indices and units

- View coordinates: the work area, origin at its top-left (as in section 12). Row-local coordinates: the view's, as if
  the row were the selected one in the middle; `RowPlace::transform` maps them to the view. Face-local coordinates of a
  cover: `(0, 0, face.width, face.height)`; `CoverState::transform` maps them to the view (the row's transform after the
  pose's). The scene adds the work area's origin (output-local) in its content group.
- Rows: a row's index is its desk's index in `Overview::desks` (the desk model's order: the highest number first). A
  higher index is a lower number and stands above: wheel up and Up go to index + 1. The add-desk row is index -1,
  below index 0, shown while `add_desk_side()` is `Some` (the right add-desk number when there is one, else the left
  one's): `first_row()` is -1 with it, else 0; `last_row()` is the last desk's.
- Covers: a row's `covers` are its windows left to right in the row's order (`covers::window_order`); a cover's index
  is its place there.
- Scrolls: `Overview::rows_scroll` is the fractional row index in the middle of the view, `RowState::scroll` the
  fractional cover index facing the viewer; both are `SpringValue`s with `motion::SCROLL` and the threshold
  `motion::SCROLL_INDEX_THRESHOLD`, in index units. A row's offset is `index − rows_scroll`, a cover's `index −
  row.scroll`; geometry is continuous in the offsets. Touch drags move them by `dy / rows::row_step` (a drag downwards
  brings the row above: `rows_scroll = start_rows + dy / step`) and `−dx / covers::cover_step` (a drag to the right
  brings the cover on the left), a quarter beyond the ends as the carousel did; releases snap with `layout::snap_index`
  (velocity in index units per ms).

#### 14.4.2 The state (architect, `overview/mod.rs`)

- `Overview` keeps the fleet Overview's fields that stay (output, profile, the model's parts, `desks`, `current_index`,
  the phases' values `progress`, `resist`, `attach`, `shift`, `chrome`, `content_opacity`, the launch and hand-back
  fields, the hidden windows, the add fade, the carry's `lift`, `copy_fade`, `shrink`, `scrim`, the animations, timers,
  notices, `chrome_press`, `press_device`) and gains `window_order` (from the model), `rows: Vec<RowState>`,
  `selection: Selection`, `rows_scroll`, `menu: MenuState`, `frozen: Option<FrozenRow>`, `flight: Option<Flight>`,
  `wheel_rows` and `wheel_covers` (a `WheelState` per axis), `anchor_key`/`anchor_id` meaning the anchor row (the row
  whose windows fly: the running desk while a swipe or the opening runs, the launched desk while launching), and
  `follow_current` meaning that the selection follows the running desk (from `reset_state` until settled).
- `RowState { key, index, desk, covers, scroll, dismiss_spring (x, slides out to the left), spawn_spring (x, springs in
  from the right), place: RowPlace, drop_target, committed, gone }`; `CoverState { address, entry (its index in
  `desk.windows`), face, pose, transform, visible }`.
- `Selection { row: String (a desk key, `ADD_ROW_KEY`, or "" for the running desk), covers: BTreeMap<desk key, address>
  }`; a row without an entry selects its desk's most recently focused window, else its first cover.
- `MenuState { address, row, level: MenuLevel::{Closed, Main, Desks}, focus, keyboard, slide }`; `MenuEntry::
  {MoveToDesktop, Desk { key, label }, NewDesktop}`.
- `Flight { address, desk, from, face, from_pose, to_pose, pose, transform }`: the move flight on `anims.flight_fraction`
  and `anims.flight_fade` (250 ms, OutCubic and InCubic); `FrozenRow { key, place, covers: Vec<(address, CoverPose)> }`.
- `PointerState` with `PointerMode::{Undecided, ScrollRows, ScrollCovers, None, Carry}`, `start_rows`, `start_covers`,
  `pressed_row: Option<i64>`, `pressed_cover: Option<usize>`, `pressed_window`, `drop_row: Option<i64>`, `caught`.
- `HoverState { selected_cover, targets }`: only the chrome hovers.
- Timers gain `cover_wheel_guard` (150 ms) beside `wheel_guard`; animations gain `menu` (`MENU_SLIDE_MS` 200 ms,
  OutCubic, a Behavior on `menu.slide`).

#### 14.4.3 Rows and covers (overview2-rows → machine, input, scene)

- `covers`: the constants of 13.2 item 10 (`SELECTED_WIDTH` 0.5, `SELECTED_HEIGHT` 0.55, `SIDE_TURN_DEGREES` 60,
  `SIDE_SCALE` 0.85, `STRIP` 0.06, `SIDE_COVERS` 4, `EYE_DISTANCE` 1.5); `CoverPose { centre, scale, turn }` (turn in
  radians, positive turns the face's right edge away from the viewer: the covers left of the middle face it with a
  positive turn) with `lerp`; `Eye` and `eye(view)` (in front of the view's centre at 1.5 × its width);
  `face_size(window, view)`; `place_pose(window_rect, face)`; `pose_transform(&pose, face, &eye) -> Transform` (the
  matrix of its doc comment); `rest_pose(offset, face, view)` (0 the selected cover in the middle, ±1 … ±4 the side
  covers, continuous); `shown(offset, face, view)` (none past the work area's edge); `draw_order(offsets)` (back to
  front, outermost first, the middle last); `cover_step(view)`; `window_order(windows, layout_order) -> Vec<usize>`
  (13.2 item 3: the layout's order where it has one, the windows it does not order after them, else the centre's x then
  y).
- `rows`: `RowPlace { offset, transform, scale, dim, band, visible }`; `row_place(offset, view, dp)` (13.2 item 8: the
  middle row centred vertically at scale 1, the rows above and below partly visible, smaller and dimmed; `band` is
  row-local, its top-left holds the label chip and the dismiss button); `row_step(view, dp)`; `clear_all_rect(view,
  size, dp)` (the work area's top-right); `dimming(progress)` (`DIM_OPACITY` 0.4 once in, 13.2 item 9).
- `layout::snap_index(start, current, velocity, first, last, step, dp)` on `snap_target`; `motion::SCROLL` and
  `SCROLL_INDEX_THRESHOLD` for both scrolls; `motion::carry_outcome(over_row)`.

#### 14.4.4 The machine (overview2-machine → input, scene, navigation)

- The phases, `reset_state`, `run_settle`, `attach_to`, `begin_gesture`, `follow_finger`, `end_gesture`, `go_home`,
  `settled`, `open_atomically`, `launch`, `return_to_desk`, `back`, `fade_out`, `finish_hide`, the hand-back, the
  notices and `Overviews` keep their names and rules (section 12.4.3) with the placement of section 13:
  - the flights (13.2 item 12): every cover of the anchor row is at `flight::flight_pose(place_pose(window on screen),
    rest pose, progress)`; past the overview point the resistance of `transition::resistance` applies about the anchor's
    selected cover (`anchor_rect`), `shift` moves the row sideways; the rows above and below come in with `attach`
    (`flight::entry_shift`); while launching, the launched row's covers fly from `frozen` back to their places and the
    other rows fade with the progress, as the other tiles did; `go_home` shrinks with `resist` and fades as now;
  - `anchor_rect()` is the anchor's selected cover at rest in the view, `drag_length()` from the screen's bottom edge to
    its bottom (the navigation card reads it while the flights follow the finger);
  - `running_row_in_view()`: the running desk's row is the selected row (`return_to_desk` launches the running desk
    then, else it fades out; `back` selects the running desk's row first when it is not selected).
- `update_rows()` every step: rows' places (with the transition, the dismiss and spawn offsets), covers' poses,
  transforms and visibility (not carried, not hidden, `covers::shown`), the move flight's pose and transform, the drop
  target. `sync_rows` keeps rows by key and covers by address in `covers::window_order` with `window_order[workspace]`;
  covers of windows the hidden windows keep out of that desk are left out.
- The selection (13.2 items 1 to 3): `selected_row()`, `selected_cover(row)`, `selected_window()`, `select_row(index)`,
  `select_cover(row, cover)`; following rules: on opening the running desk's row with its focused window; while
  `follow_current` the rows follow the running desk; when the desks change the selection keeps its desk by key, and a
  gone desk's row gives way to the row that takes its index (clamped to `first_row..=last_row`); a gone cover (closed,
  moved, hidden) gives way to its right neighbour, or its left one when it was the last.
- `move_to_desk(cx, address, &MenuEntry)` (13.1 item 5, 13.2 items 2 and 7): `Desk { key }` or `NewDesktop` (a
  pending desk made through `Shared::store` with `add_desk_side()`'s number); the window's cover flies to its new row
  (`Flight`), `land` hides it from the desk it left (`HIDE_MOVED_MS`) and calls `move_window` (`Action::MoveWindow`, never
  following and, as built, never focusing a monitor: 14.9); the row it left selects its right
  neighbour or its left one when it was the last; the selected row stays; the desktop's focused workspace does not
  change. `close_cover(cx, address)` (13.1 item 6, 13.2 item 7): `Action::CloseWindow` (never a kill), the cover hidden
  from every row (`HIDE_CLOSED_MS`, back when the window refuses), its row selecting its neighbour as for a move.
  `launch`, `fade_out` and `reset_state` close the menu.
- The wheel no longer switches desks: `switched_desks`, `wheel_desk_id`, `wheel_kept` and `follow_switch` are gone;
  the desktop changes only by a launch, a move or a close.
- As built (overview2-machine): the rows other than the anchor row, and the add-desk row (`Overview::add_row`, its
  place with the transition), are pushed out by `flight::entry_shift(attach × progress, ..)`, so that they also come
  in with the atomic opening, whose attach is 1 from the start, as the carousel's tiles came in with its scale; the
  resistance and `shift` apply to every row. An overshooting settle carries the windows past their covers by at most
  half the way (`flight::MAX_PROGRESS` 1.5, the carousel's clamp). `desks_changed` keeps the selected row in the middle
  when rows come or go beside it (the rows' scroll moves by the same number of rows at once), and also runs when the
  add-desk row comes or goes. Once settled into the overview, the selection names the running desk's row by its key.
  The memos of the following rules are `Overview::last_selected_row` and `RowState::selected`.

#### 14.4.5 Input (overview2-input → machine, scene)

- Entry points (`input.rs`): as in section 12.4.4, with `Overviews::key(output, keysym, modifiers: Modifiers, now)`,
  `WheelInput::modifiers` and `WheelInput::axes() -> WheelUnits { rows (positive up), covers (positive left) }`:
  vertical units to the rows, horizontal ones (a horizontal wheel, a tilt, two fingers sideways) to the covers, with
  Shift the vertical ones to the covers; natural scrolling kept (13.2 item 4): the deltas are taken as libinput gives
  them, so they already carry the reversal and natural scrolling reverses the wheel; a touchpad's pixels times 12.
- `Overview::wheel(cx, units)` (13.2 items 4 and 6): each axis sums on its own (`wheel_rows`, `wheel_covers`), one step
  per 120 units, the sum restarted when the direction changes and after every step, a 150 ms guard per axis
  (`timers.wheel_guard`, `timers.cover_wheel_guard`) that drops the units; a rows step selects the row above (up) or
  below, a covers step the cover on the left (left) or right; past either end nothing and no guard; only while Open.
- Keys (`press_key(cx, keysym, modifiers)`, 13.2 item 7): with the menu open its keys first (`menu_key`: Up, Down move
  its focus, Return activates, Escape closes the menu alone, any other key is taken and does nothing); Return
  launches the selected window (`leave_home`, `launch(row, window)`; the add-desk row adds a desk, a selected empty row
  launches its desk); Escape `back`; the Menu key or Shift+F10 opens the selected window's menu (`open_menu(.., true)`);
  Delete `close_cover` of the selected window; Shift+Up and Shift+Down `move_to_desk` to the row above or below
  (Shift+Down from the lowest desk is "New desktop" when the add-desk row shows; Shift+Up from the top does nothing);
  Home and End the row's first and last cover; Tab and Shift+Tab (`ISO_Left_Tab`) as Right and Left; Left and Right
  between the selected row's covers; Up and Down between rows (down to the add-desk row). Keys count only while Open,
  Escape is always taken.
- Pointer and touch (13.2 items 5 and 6): buttons first (`chrome_at`); with the menu open, a press outside it closes the
  menu and does nothing else; hit tests go through the inverse of each item's transform (`Transform::unmap`, nothing
  where `W ≤ 0`): `cover_at` (front to back) and `row_at`; after the slop a finger's drag locks to its axis (vertical:
  rows, horizontal: the pressed row's covers); a long press (400 ms) on the selected cover of the selected row picks it
  up, a mouse's drag of it picks it up at once; dropped on another row (the add-desk row too: "New desktop") it moves
  there silently (`move_to_desk`), else it goes back; near the view's top or bottom edge (72 dp) the rows scroll under it
  (`edge_direction`, `edge_scroll_step`, 14 dp per 16 ms at full depth); a click on a side cover selects it and its row,
  on the selected cover launches it, on another row selects it, on the selected empty row launches its desk, on the
  add-desk row adds a desk, on the background goes back (`return_to_desk`); a tap that catches moving rows or covers only
  stops them. The throw to close and the desk-dismissing drag are gone (13.2 item 5).
- The menu (`menu.rs`): `open_menu(cx, address, keyboard)` (only the selected cover of the selected row has one),
  `close_menu()`, `menu_entries()` ("Move to desktop" on the main list; the monitor's desks other than the window's by
  their labels, the top row first, then "New desktop" when `add_desk_side()` is `Some`), `menu_key`,
  `activate_menu_entry`.
- `dismiss.rs`: a row's dismiss button and Clear all dismiss rows (they slide out to the left; `desk_dismissed`,
  `refuse_fired`, `close_all_fired` as before); `add_desk(cx)` (the add-desk row, `add_desk_side()`'s number, the add
  fade, `create_desk`: the new row springs in from the right); `tap_chrome` for every `ChromeTarget`.
- Hover: `hover.selected_cover` for a mouse or touchpad pointer over the selected cover; `hover.targets` the buttons;
  the hand cursor over a button.

#### 14.4.6 The scene (overview2-scene → glue, renderer)

- `scene::Transform` (architect): a 3×3 matrix `m` (row-major) mapping `(x, y)` to `(X/W, Y/W)`; `IDENTITY`, `new`,
  `translate`, `scale`, `scale_about`, `rect_to_quad`, `then` (the matrix product), `map_homogeneous`, `map`, `try_map`
  (`None` where `W ≤ 0`), `map_quad`, `map_rect` (exact for axis-keeping transforms, else the bounding box), `inverse`,
  `unmap` (hit tests: `None` when singular or where the inverse mapping has `W ≤ 0`), `is_affine`, `uniform_scale`,
  `dx`, `dy`. `Group { transform, opacity, clip }` as before; `Flat::clips: Vec<Clip { shape, transform }>` keep each
  clip in its own coordinates (`Clip::output_rect` for affine ones).
- The scene (13.1 item 1, 13.2 items 8 to 10, 13.3): no backdrop, no wallpaper; inside the content group (the work
  area's origin, `content_opacity`), back to front: the dimming (`Role::Scrim` at `rows::dimming(progress)` over the
  work area), the rows from the outermost to the middle one (the anchor row last while its windows fly), each lowered
  by its `dim` and its leaving opacity, with its label chip (`entries::desk_label`) and dismiss button at its band's
  top-left, an empty desk's icon, the add-desk row's add icon (with `add_alpha`), its drop-target highlight, and its
  covers in `covers::draw_order`: each a group with the cover's transform and a rounded clip (the windows' rounding,
  `window_radius` scaled with the face), the theme's shadow, the window's buffer (`Primitive::Window`), no reflection;
  on the selected cover only the window chip at its top-left (app icon and name; the hover tint) and the close button
  at its top-right; the menu sliding out of the chip (`menu.slide`, its keyboard focus when `menu.keyboard`); Clear all
  at the work area's top-right; the scrim and the carried copy (`carried_position`, `carried_size`, `lift`, `shrink`,
  `copy_fade`); the move flight (`Flight::transform`, `copy_fade`). The navigation card stays.
- Chrome (`chrome.rs`): `ChromeTarget::{ClearAll, Dismiss(row), WindowChip { row, address }, CloseWindow { row,
  address }, Menu(MenuEntry)}` (the add-desk row is a row, not a button); `MOVE_TO_DESKTOP_LABEL`,
  `NEW_DESKTOP_LABEL`, `CLEAR_ALL_LABEL`, `EMPTY_TEXT`; `RowChrome`, `CoverChrome`, `MenuChrome` and
  `Overview::{row_chrome, cover_chrome, menu_chrome, clear_all_rect, chrome_at, chrome_targets_at, chrome_visible}`;
  hit areas through the inverse of each item's transform, topmost first (the menu, the selected cover's chip and close
  button, Clear all, the rows' dismiss buttons).
- Added by overview2-scene for the scene and the hit tests: the chips keep the width of the shell's chip with its
  widest label (138 dp) and the menu one width (224 dp), so that a hit test, which measures no text, finds every button
  where it is drawn; `Overview::add_row_place()` (the add-desk row's place, the machine's `add_row` while that row
  shows; input's `row_at` reads it), `row_draw_order()` (`RowRef::{Desk, Add}`, back to front, the anchor last while
  its windows fly), `cover_draw_order(row)` (back to front, visible covers; `cover_at` walks it backwards),
  `row_opacity(row)`, `windows_fly()` and `selected_cover_state()`.

#### 14.4.7 Navigation (overview2-navigation)

- The swipe's API stays (section 12.4.5): `navigation_begin`, `navigation_move`, `navigation_stall`, `navigation_end`,
  `navigation_cancel`, the outcomes, Home, Previous and Next, the 260 ms delay and the card. Its "live tile" now means
  the windows' flights: `begin_gesture`, `gesture` with `follow_finger` and `end_gesture` drive them (the machine's), and
  the card's overview distance is `Overview::drag_length()` (to the selected cover's bottom) while they follow the
  finger. The unit adapts its names, comments and tests to that and extends the compositor's headless swipe tests.

#### 14.4.8 The glue (overview2-glue)

- `model::window_order()` fills `Model::window_order` from `ITiledAlgorithm::window_order()` of each workspace's tiled
  algorithm (scrolling: the columns left to right, top to bottom within a column; monocle: its cycle order; `None` for
  dwindle and master), as window addresses (`address_of`).
- The silent move to a new desk: `Action::MoveWindow { workspace }` with a number no workspace has creates that workspace
  (as built: on the moved window's monitor, see the review fixes below; no monitor is focused first) and moves the
  window there without following; the focused monitor and workspace stay; tested on the headless backend.
- Review fixes (unit review-overview2-compositor): the glue makes a new number's workspace on the moved window's monitor
  (a rule that binds the number still wins), not on the focused one, so the move needs no monitor focus; and when the
  overview lets go and nothing takes the keyboard back, a desktop focus left on a window out of sight (the overview's
  move of the desk's last window, whose refocus the held keyboard refused) is dropped, as the refocus does
  when the shell's overview layer lets go: key bindings never act on a window on another desk.
- `render::background_policy(monitor) -> Option<WorkAreaBackground::{ShellWallpaper, BackgroundLayers}>`: while the
  overview shows (not while locked), an embedded shell's `Wallpaper` elements stay in the work area, in standalone
  HyperWM the output's `background` layer surfaces; FLEET(Picture and tools): the renderer applies it and draws the
  scene over them.
- `input::modifiers()` passes the keyboards' modifiers with every key and scroll.
- The doc comments of `ElementRole::Wallpaper` (the Desktop layer's wallpaper, the only Desktop element kept in the work
  area while the overview shows there) and `ElementRole::OverviewBackground` (kept for contract 1.3, used by nothing,
  never drawn, never given input) follow section 13.1 item 1; nothing else in crates/embed changes.

### 14.5 Decisions of the architect

- The selection is the overview's own: the wheel, Up, Down, Left, Right, Home, End, Tab and clicks on side covers select
  rows and covers without touching the desktop; the desktop changes only by a launch, a move or a close (the shell's
  wheel switched workspaces; the two axes of 13.2 item 6 make the wheel a selection like the keys).
- Escape and back stay two-staged as before: when the running desk's row is not the selected one, Escape selects it
  first; the next Escape returns to the desk.
- One add-desk row (13.2 item 8) makes `add_desk_side()`'s number; `Side` survives in the desk model only.
- A dismissed row slides out to the left; a new desk's row springs in from the right.
- Dropping a carried window on the add-desk row and Shift+Down from the lowest desk move it to a new desk, as "New
  desktop" does.
- Covers of hidden windows (moved away, closed) leave their rows at once and come back if the window stays.
- The menu lists the monitor's desks other than the window's; a press outside the open menu only closes it.
- `rows_scroll` and the covers' scrolls run in index units with `motion::SCROLL`.
- The carried copy and the move flight keep the carousel's animations (lift 150 ms, scrim 0.45, shrink 0.55 over a row,
  the flight 250 ms).

### 14.6 Test plan

General: expected values come from section 13, from geometry and arithmetic worked out independently of the code under
test (the derivation in a comment next to each non-obvious number), or from hyper-shell's code for the parts that stay; never from running the code under test. The compositor's tests run on the headless backend
with simulated input devices.

| Unit | Tests (at least) |
|---|---|
| overview2-rows | the selected cover in 50 % × 55 % keeping the aspect (landscape, portrait and degenerate windows); `pose_transform` against the projection worked out by hand (corners of a turned face, w > 0 over the face, identity-like at turn 0); side covers turned by 60°, scaled to 85 %, each strip 6 % of the width on screen, four per side, the fifth not shown, nothing past the edge; continuity of `rest_pose` and `row_place` in the offset; the eye at 1.5 × the width; `draw_order`; rows centred, the neighbours smaller, dimmed and partly visible, the add-desk row below index 0; Clear all at the top-right; `dimming`; `row_step`, `cover_step`, `snap_index` (flings, 40 %, ends); `window_order` (layout order, windows it does not order, positions by x then y, ties); the kept snap and spring tests |
| overview2-machine | every transition T1 to T13 with the flights (T6 and T11 with the rows' selection, T10's opened desks without the wheel's kept ones), `reset_state` (selection, scrolls, menu, frozen row), the flights' poses at progress 0, ½ and 1 for every window of the running desk, the rows' entry with `attach`, the resistance past the overview point, the launch flying the covers back from the frozen row and the other rows fading, the selection's following rules (desks gone, covers gone, the running desk followed while opening), `move_to_desk` (the flight, the move without following, the row it left selecting its neighbour, the overview staying on that row, "New desktop" through the store), `close_cover`, rows kept by key, the spawned row, `animating`, `next_deadline` with the second guard |
| overview2-input | the axis lock, the rows' and covers' drags with a quarter beyond the ends and their snaps, the long press on the selected window only, a mouse's drag, drops on another row and on the add-desk row, going back, the edge scroll at both edges, clicks (side cover, selected cover, other row, empty row, add-desk row, background, a caught row), every key of 13.2 item 7 with and without Shift, the menu's keys, taps and its closing by a press outside, both wheel axes (sums, direction change, one step per event, the guards, the ends, Shift, a tilt, two fingers, natural scrolling), buttons' taps (drag threshold, long press), the hover of the selected cover's chrome and the cursor, the dev functions with rows |
| overview2-scene | `Transform`: composition, `rect_to_quad` against hand-computed quads, `inverse` and `unmap` (round trips, singular matrices, `W ≤ 0` finding nothing), `map_rect`, `Clip`; the scene of fixed inputs: no backdrop and no wallpaper primitive, the dimming, the rows' order and dim, chips and dismiss buttons, the empty-desk and add icons, the covers' groups in depth order with rounding and shadow, the chrome on the selected cover only, the menu at its slide, Clear all, the carried copy, the move flight; `chrome_at` through the inverse on turned covers; the card's tests kept; the window chip's icon or letter tile with the fixture font on the compositor's measurer |
| overview2-navigation | a slow swipe ends in the overview with the covers in place, a quick one goes home, along the edge switches windows; the card's overview distance follows `drag_length` while the flights follow the finger; on the headless backend the simulated touchscreen swipes of section 12.6 adapted and extended |
| overview2-glue | on the headless backend: the window order of scrolling and monocle reaches the model (and none for dwindle and master), the menu's move keeps the focused workspace and the overview's row, "New desktop" makes a workspace and moves the window there without following, the close button sends a close request, both wheel axes and the keys with Shift reach the overview, Return launches, the background policy for an embedded shell and standalone (and none while locked or closed); the startup test still passes |

### 14.7 Removed and adapted tests

Removed because they pin the carousel (section 13.3); each has a counterpart in 14.6:

- `crates/overview/tests/desk_tile_scene.rs` (file removed): `decorations_show_by_pointer_hover_focus_and_drop`,
  `a_window_header_shows_on_large_enough_miniatures`,
  `pictured_needs_a_picture_in_every_window_and_a_desk_without_windows_never_is` (the desk tile's scene).
- `crates/overview/tests/desk_tile_state.rs` (file removed): `the_tile_springs_to_the_layout_and_follows_placed`,
  `a_dismiss_drag_follows_the_finger_and_a_release_leaves_or_springs_back`,
  `spawn_comes_in_from_the_side_and_jump_to_place_resets_the_springs`,
  `windows_are_miniatures_kept_by_address_and_window_at_finds_the_topmost`,
  `a_stopped_picture_restarts_after_300_ms_at_most_five_times` (the ignored stand-in of the captures, gone with the
  tiles), `a_miniature_is_at_least_one_pixel_and_its_visibility_follows_carried_and_hidden`,
  `the_opacity_fades_with_the_launch_and_the_dismiss_offset` (`TileState`).
- `crates/overview/tests/wheel.rs` (file removed): `the_wheel_switches_desks_by_notches_with_a_150_ms_guard`,
  `the_units_take_the_larger_axis_and_ties_go_to_the_vertical`, `a_change_of_direction_starts_the_sum_over`,
  `one_event_switches_one_desk_at_most_and_the_guard_drops_what_comes_in_it`,
  `a_switch_past_either_end_does_nothing_and_starts_no_guard`,
  `zero_and_nan_units_and_a_closed_or_moving_overview_do_nothing`,
  `the_entry_point_takes_every_scroll_while_the_overview_shows`, `a_press_or_a_key_takes_the_row_over_from_the_wheel`,
  `switching_to_a_made_desk_keeps_its_number_on_this_screen`, `a_made_desk_whose_number_was_taken_gets_a_new_one`,
  `switching_to_the_running_desk_sends_no_workspace_focus_and_needs_open`,
  `follow_switch_keeps_the_focus_and_the_scroll_on_the_wheel_s_desk` (the one-axis wheel that switched desks).
- `crates/overview/tests/transition.rs`: `running_tile_fills_the_view_at_first`, `neighbours_scale_with_the_row`,
  `unattached_neighbours_stay_out`, `overshoot_passes_the_place`, `the_anchor_fills_any_view_at_progress_zero`,
  `place_clamps_progress_to_one_and_a_half_and_zero`,
  `the_side_a_tile_is_pushed_to_is_decided_within_half_a_pixel_of_the_anchors_centre`,
  `attach_is_clamped_and_the_push_is_the_offscreen_distance`, `an_anchor_without_size_does_not_scale` (the live tile's
  `place`).
- `crates/overview/tests/motion.rs`: `dismiss_thresholds`, `drag_down_resists`, `carry_outcome`,
  `carry_close_progress`, `a_dismiss_fling_is_faster_than_one_dp_per_ms_and_the_halfway_line_is_strict`,
  `a_carried_window_goes_by_the_first_rule_that_holds`, `carry_close_progress_is_linear_up_to_half_of_the_way_out`,
  `a_tile_pulled_down_follows_up_to_25_dp` (the dismissing drag and the throws, 13.2 item 5).
- `crates/overview/tests/recents_layout.rs`: `carousel_tile_is_capped_and_centred`,
  `carousel_leaves_room_for_neighbours`, `tiles_have_the_work_areas_shape`, `page_spacing_by_smallest_width`,
  `add_desk_button_beside_the_first_tile`, `carousel_left_add_desk_comes_last_and_centres`,
  `large_left_add_desk_keeps_side_margin`, `clear_all_above_the_row`, `empty_area_gives_no_tiles`, `curve_scale`,
  `scroll_to_show_and_visibility`, `keys`, `nearest_toward`, `the_default_layout_is_the_degenerate_one`,
  `any_empty_side_of_the_area_or_the_task_gives_the_degenerate_layout_keeping_large`,
  `the_specifications_large_example`, `the_specifications_phone_example`, `a_row_without_desks_centres_its_buttons`,
  `dp_scales_every_length_but_not_the_tiles_shape`, `the_tiles_follow_the_shape_of_the_task_not_the_area`,
  `the_scale_never_falls_below_a_twentieth`, `clear_all_keeps_its_margin_from_the_top`,
  `a_large_row_scrolls_on_until_the_left_button_stands_at_the_side_margin`,
  `page_spacing_changes_exactly_at_600_and_720`, `bezier_of_a_straight_line_is_the_identity_and_the_ends_are_fixed`,
  `bezier_of_a_symmetric_curve_is_odd_about_the_middle`, `bezier_and_curve_scale_of_the_carousel_curve`,
  `scroll_to_show_keeps_within_the_scroll_range`, `a_rect_is_fully_visible_within_half_a_pixel`,
  `keys_walk_the_row_and_the_ring`, `a_throw_goes_to_the_first_centre_beyond_the_hand` (the carousel's layout, curve,
  focus ring and throw).
- `crates/overview/tests/chrome.rs`: `the_corner_radius_blends_the_frame_into_the_task_radius`,
  `the_add_desk_buttons_take_presses_while_open`, `clear_all_takes_presses_past_half_its_opacity`,
  `the_dismiss_button_takes_presses_4_dp_beyond_its_circle`, `a_scaled_tile_maps_presses_through_its_scale`,
  `a_window_close_button_takes_presses_14_dp_beyond_its_circle_inside_the_window`,
  `the_drop_target_and_the_anchor_are_above_the_other_tiles`, `tile_chrome_follows_the_tile` (the carousel's chrome).
- `crates/overview/tests/scene.rs`: `the_content_item_is_the_work_area_at_the_content_opacity`,
  `the_backdrop_is_surface_at_the_cutout_radius_with_the_picture_behind`,
  `a_tile_has_its_shadow_content_wallpaper_windows_and_chip`,
  `an_empty_desk_shows_its_icon_and_a_pending_one_the_add_icon`, `siblings_are_drawn_in_qts_order_stable_by_z`,
  `the_add_desk_buttons_and_clear_all_follow_the_chrome`, `hover_tints_and_keyboard_focus_borders`,
  `a_carried_window_lifts_over_the_scrim_with_its_shadow_and_outline`,
  `without_desks_the_empty_text_shows_and_no_buttons`, `the_open_overview_draws_its_tiles_where_they_are_placed` (the
  carousel's scene with its backdrop and per-tile wallpaper).
- `crates/overview/tests/recents_window_input.rs`:
  `a_tap_launches_the_desk_under_it_and_beside_the_tiles_returns_to_the_desk`,
  `a_finger_s_drag_past_8_dp_scrolls_with_a_quarter_beyond_the_ends_and_snaps`,
  `a_mouse_never_scrolls_and_picks_a_window_up_at_once`,
  `a_finger_s_vertical_drag_dismisses_a_tile_and_closes_its_windows`,
  `a_held_finger_picks_a_window_up_and_carries_it_to_another_desk`,
  `a_carried_window_raised_half_way_out_flies_off_and_is_closed`,
  `a_carried_window_thrown_sideways_flies_to_the_next_desk_that_way_and_lights_it`,
  `a_carried_window_let_go_near_its_desk_goes_back`, `a_carried_window_near_an_end_of_the_row_scrolls_it`,
  `keys_move_the_focus_open_desks_and_dismiss`, `escape_scrolls_to_the_running_desk_first_then_returns_to_it`,
  `clear_all_dismisses_every_tile_and_closes_every_window_300_ms_later`,
  `an_add_desk_button_fades_makes_the_desk_and_it_springs_in`, `the_new_desk_springs_in_from_beyond_the_edge`,
  `a_dismissed_desk_before_the_middle_keeps_the_middle_one_in_place`, `a_tap_on_the_moving_row_only_stops_it`,
  `a_press_ignored_while_settling_does_nothing`,
  `every_finger_s_press_keeps_the_touch_and_only_a_window_starts_the_long_press`, `buttons_emit_their_signals`,
  `the_entry_points_take_the_work_area_of_a_shown_overview_only`, `a_button_s_tap_needs_its_release_on_it_without_a_drag`,
  `every_button_s_tap_does_what_its_handler_did`, `the_add_desk_buttons_tap_through_the_entry_points`,
  `hover_names_the_tile_the_window_and_the_button_and_wants_the_hand_over_buttons`,
  `a_window_s_close_button_under_the_hover_asks_to_close_it`,
  `a_mouse_carries_onto_another_desk_and_moves_the_window_there`, `a_mouse_raising_a_window_fast_never_closes_it`,
  `a_finger_raising_a_window_less_than_the_slop_puts_it_back`,
  `carrying_lifts_the_copy_dims_the_rest_and_shrinks_it_over_a_desk`, `a_flight_blocks_presses_until_it_lands`,
  `the_edge_scroll_at_the_right_end_scrolls_back_and_stops_at_the_ends`,
  `hidden_windows_are_pruned_every_500_ms_and_the_prune_stops`,
  `a_cancel_springs_a_dismissed_tile_back_and_puts_a_carried_window_back`, `a_downward_drag_resists_and_springs_back`,
  `a_finger_drag_off_the_tiles_or_sideways_on_a_tile_scrolls`, `a_press_on_a_dismissed_tile_hits_nothing`,
  `a_release_after_the_overview_left_ends_the_carry`, `the_long_press_picks_up_only_an_undecided_press_on_a_window`,
  `the_left_add_desk_button_adds_the_row_s_last_desk_without_moving_it`,
  `escape_and_the_keys_only_count_while_open_and_delete_ignores_the_buttons`,
  `space_on_a_tile_launches_it_and_the_left_button_is_return_s_too`,
  `the_focus_rects_and_moving_the_focus_scroll_to_show_it`,
  `a_press_takes_the_row_over_from_the_wheel_and_samples_keep_twelve`, `a_button_held_for_the_long_press_is_no_tap`,
  `a_button_released_off_it_within_the_drag_threshold_taps`, `the_buttons_drag_threshold_is_8_px_whatever_the_density`,
  `overlapping_windows_are_all_hovered_and_show_their_close_buttons`,
  `a_button_brought_out_by_the_hover_is_hovered_from_the_next_event`,
  `the_hover_and_a_pressed_button_stay_with_their_tile_when_the_row_changes`,
  `a_mouse_press_moves_the_hover_and_a_touch_does_not` (the carousel's input: taps on tiles, the dismissing drag,
  carrying across tiles and the throws, the row's edge scroll, the focus ring, the add-desk sides, the hover of tiles
  and miniatures, the buttons at the carousel's places).
- `crates/overview/tests/recents_dev.rs`: `the_state_is_the_qml_s_json`, `keys_by_name_and_add_by_side`,
  `a_played_drag_without_movement_is_a_tap`, `a_played_hold_waits_500_ms_before_it_moves`,
  `every_key_name_reaches_the_overview`, `add_left_takes_the_left_button_and_anything_else_the_right_one`,
  `a_played_hold_starts_at_the_first_tick_after_the_delay` (the carousel's state JSON, focus ring, sides, taps and holds
  on tiles).
- `crates/overview/tests/overviews.rs`: `t6_closed_from_elsewhere_with_the_running_desk_out_of_view_fades_out`,
  `t10_finish_hide_drops_opened_desks_but_the_wheel_s_only_on_leaving`,
  `t11_back_scrolls_to_the_running_desk_before_it_returns`, `reset_state_clears_the_opening_and_anchors_the_running_desk`,
  `the_content_shows_at_once_and_the_running_desk_fills_the_work_area`,
  `desks_changed_caps_the_focus_and_brings_the_row_back_within_its_end`,
  `a_new_desk_with_the_spawn_key_springs_in_and_tiles_are_kept_by_key`,
  `the_tiles_bindings_follow_the_phase_the_anchor_and_the_drop_target` (the carousel's scroll and snaps, the wheel's
  kept desks, the tiles, focus ring and bindings).
- `crates/compositor/tests/overview_apps_text.rs`: `miniatures_show_the_theme_icon_or_the_letter_tile` (a miniature's
  header; the selected cover's window chip replaces it).
- `crates/compositor/tests/overview_glue.rs`: `launching_a_desk_switches_the_workspace`,
  `moving_and_closing_windows_reach_the_desktop_model`,
  `keys_go_to_the_overview_and_to_the_launched_window_after_the_hand_back`, `the_wheel_switches_desks_through_the_route`
  (clicks on the carousel's tiles, its focus ring with Tab and Backspace, the wheel switching desks).

Adapted by the architect to the new API, their expected values kept: `foundations.rs`
`groups_resolve_into_transforms_opacities_and_clips` (`Clip::output_rect`); `scene_card.rs` (no `draw_wallpaper`;
`Transform::dx()`); `recents_layout.rs` `the_constants_are_the_shells` (the snap's constants); `scene.rs`
`the_scene_exists_while_the_overview_shows` (an `Overview` of the fixture's profile); `recents_dev.rs`
`a_played_drag_moves_every_16_ms_and_releases_at_the_last_step` (`pressed_row`); `recents_window_input.rs`
`the_add_fade_hands_over_its_stages_within_one_late_frame` (`add_desk(cx)`) and
`a_dismissed_pending_desk_leaves_the_store_and_the_last_desk_fades_out` (without the focus ring); `overviews.rs`
`t5_settled_below_the_overview_closes_and_a_launch_finishes` and
`t7_launching_the_running_desk_dispatches_nothing_and_a_tapped_window_gets_the_keyboard` (`frozen`),
`the_anchor_follows_the_running_desk_else_its_key_else_its_id` (without the anchor rect),
`the_scroller_follows_the_running_desk_only_while_it_follows` (`rows_scroll` in row units); `recents_window_phases.rs`
`desks_are_the_layout_s_desks_with_their_windows_placed_in_the_area` (rows),
`the_result_is_the_logic_s_layout_and_the_side_desks` (without the layout result),
`opening_atomically_settles_with_the_emphasized_curve_then_the_chrome_fades_in` (`selected_row`),
`launching_a_desk_dispatches_its_workspace_and_focuses_a_window_120_ms_after` (the frozen row; without the tiles'
fade); `tests/support/mod.rs` (`tile_centre` removed, `key_with`, `wheel(rows, covers)`); `overview_glue.rs`
`a_locked_session_closes_the_overview_and_gives_it_no_input` and `the_overview_is_offered_the_pointer_before_the_shell`
(a point of the work area, `work_area_centre` in place of `point_on_desk`), `the_test_shell_gets_event_overview` and
`after_a_hand_back_on_one_output_closing_on_another_gives_the_keyboard_back` (Return),
`a_layer_surface_that_takes_the_keyboard_over_the_overview_gets_the_keys` (Escape).

### 14.8 Not in this fleet

The drawing (FLEET(Picture and tools): the pass element with the projective transform and the background policy), the
kiosk outputs (docs/KIOSK.md), HyperTK's side (13.4) and the vertical desk switching of HyperDE's configuration (13.2
item 11). Every place that needs the renderer carries `// FLEET(Picture and tools): <what>`.

### 14.9 As built (reviews and integration, 2026-12-27)

The code does what sections 13 and 14.1 to 14.8 say, with these differences and additions:

- 13.2 item 12, the rows' entry: the rows other than the anchor row and the add-desk row are pushed out by
  `flight::entry_shift(attach × progress, ..)`, not by `attach` alone (14.4.4). With `attach` alone they would appear at
  once on the first frame of the atomic opening (whose attach is 1) and vanish at once when a swipe settles back to the
  desk; the product is continuous in every phase. The cost: a swipe that pauses low (attached, progress below about
  0.8) does not show the rows yet. A judgment call of overview2-machine, kept by the behaviour review; the owner
  decides.
- 13.1 item 5, the silent move: the shell's `moveWindow` focused this monitor before a move to a made desk
  (`focusThisScreen()`), so that the workspace was made there. With the overview on a monitor that does not have
  the focus, that changed the desktop's focused monitor and workspace. The glue now makes a new number's workspace on
  the moved window's monitor (a workspace rule that binds the number still wins), and `Overview::move_window` focuses
  no monitor (`launch` still does). When the overview lets go and nothing takes the keyboard back, a desktop focus left
  on a window out of sight is dropped, so key bindings never act on a window on another desk.
- The menu closes when its window is no longer the selected one (the window closed or moved by itself, its desk went,
  or the selection moved under it).
- The touch axis lock holds everywhere: a horizontal drag that starts off every row scrolls the selected row's covers.
- Whatever a press stopped (the rows' scroll, the pressed row's covers) settles on the nearest whole index after every
  press that was no tap, so the selected cover always ends in the middle.
- Hit tests walk `row_draw_order()` and `cover_draw_order()` backwards, so they agree with the drawing order also while
  the anchor row's windows fly.
- `desktop:overview`'s description (the option's description in the catalogue) describes the rows and covers.

Tests adapted by the integration (expected values changed for the item above, their derivation in the comments):
`move_to_desk.rs` `new_desktop_from_another_focused_monitor_focuses_this_one_first` became
`new_desktop_from_another_focused_monitor_focuses_no_monitor`, and `overviews.rs`
`moving_a_window_to_a_made_desk_numbered_on_another_monitor_takes_a_free_number` expects no `Action::FocusMonitor`.
New: `overview_glue.rs` `new_desktop_in_an_overview_on_another_monitor_keeps_the_focused_monitor_and_workspace`.

Open points left by the fleet Overview 2:

- While the overview is still open after it moved the focused window away, the desktop's focused window stays the
  moved one: the refocus is refused while the overview holds the keyboard, as with the shell's exclusive
  overview layer, and `focus_state` cannot change the focused window without the keyboard. A key binding that runs
  before the overview in that time acts on the moved window; once the overview lets go, the hand-back or the drop of
  a focus out of sight corrects it.
- `crates/embed/src/overview.rs`' module documentation still describes desks as tiles, the picture behind the overview
  and the shrinking desk; this fleet could change only the doc comments of `ElementRole::Wallpaper` and
  `ElementRole::OverviewBackground` in crates/embed. The next change of the contract's documentation should follow
  section 13.
- Checked by the renderer (fleet Picture and tools, unit overview-render, 2026-12-28), both visible pops; section 13
  specifies neither, the owner decides whether either changes. `crates/compositor/tests/overview_render.rs` measures
  them on lavapipe frames read back from a 1920 x 1080 output and asserts the behaviour as it is now:
  - `the_fifth_cover_s_sliver_leaves_at_once_at_the_end_of_the_opening`: with ten windows, the cover five places from
    the selected one shows a strip at the view's edge while the windows fly (`CoverState::visible` is
    `shown || flies && progress < 1`), between the fourth cover's outer edge at 0.49 and the view's edge at 0.5 of the
    width from the centre: 19 x 496 px of its window at progress 0.999, nothing at progress 1 nor once open. The strip
    vanishes in one frame at the end of the opening, when the motion has nearly stopped. Ways out, for the owner:
    fade the fifth cover out over the last part of the progress, or keep drawing a cover whose face
    still reaches into the view (`shown` testing any corner instead of all of them).
  - `at_progress_0_the_anchor_row_stacks_by_depth_not_by_the_desktop_s_order`: two overlapping floating windows,
    the focused one under the other on the desktop. The desktop frame shows the upper window in the overlap; the
    first frame of the atomic opening (progress 0, every cover at its window's place) draws the anchor row in depth
    order, the selected (focused) cover last, so the whole overlap (all 60 000 px of its 300 x 200) turns to the focused
    window at once. A swipe's first frame takes the same order (`Overview::cover_draw_order` does not depend on the
    phase); that case is derived, not measured. Way out, for the owner: draw the anchor row in the
    desktop's stacking order at progress 0 and blend to the depth order as the windows fly (for example, switch the
    order at the progress where the covers stop overlapping as they did on the desktop).
- `crates/compositor/tests/dmabuf_feedback.rs`' `config_feedback` tests start a private dbus-daemon whose socket lies
  under the test target's temporary directory; with a long `CARGO_TARGET_DIR` name its path exceeds the socket name
  limit and the daemon does not start. A shorter socket path in `crates/compositor/tests/dconf_env/mod.rs` would avoid
  it (not part of the overview).
