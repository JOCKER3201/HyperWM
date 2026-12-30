# Fleet "Desktop": layout, ownership and contracts

Note (fleet 4, 2026-12-29): the settings moved from dconf to Lua files (docs/CONFIG.md). This document keeps the plan as
the fleet followed it; where it names dconf, a schema or `config/dconf/`, it says what that fleet built, and the files
are now `crates/compositor/src/config/` and the Lua files of docs/CONFIG.md.

Binding for the units of the fleet Desktop (docs/MAP.md, section 8): B9 (the
desktop model: views, windows, layer surfaces, popups, subsurfaces, groups,
view state, focus, fadeouts, rules, history, reserved areas, workspaces and
the monitor and workspace state), then at once B10 (layouts, outputs,
keybinds and hotkeys), B11 (input and seat, gestures from HyperTK, tablets,
constraints, text input and the input method, fullscreen, permissions, the
session lock, ANR, tokens, the bell, input offered to the embedded shell)
and B12 (the remaining protocols), with tablet mode, automatic rotation and
workspaces per monitor (taken over from HyperDE's session script as mutter
does them in GNOME) and HyperDE's seven touch and input behaviours (patches 0001 to 0007). It fixes the files,
which unit owns which file, the contracts between units, the order in which
their work meets and the test plan of each unit. docs/CONVENTIONS.md stays
binding for the coding conventions, docs/ARCHITECTURE.md for the roles
(HyperTK owns input, output as the shell sees it and gesture recognition),
docs/SKELETON.md for the conventions it fixed (section 4.1) and the FLEET
markers (section 5).

Units, in two stages:

- stage 1, the desktop model: **window**, **views**, **rules**,
  **desktop-state**, **workspaces**;
- stage 2, all at once on top of it: **layout-core-tiled**,
  **layout-scrolling-floating**, **outputs**, **keybinds**, **input-core**,
  **input-gestures-tablets-ime**, **seat-pointer-devices**,
  **session-managers**, **protocols-input**, **protocols-output**,
  **protocols-desktop**, **embed-desktop**.

## 0. As built (integration, 2026-12-27)

The fleet is done. Sections 1 to 9 below are the plan the units worked
from; they were kept up to date where the work changed them (4.9 after the
input review), and this section records what was built.

- **Scope**: every file of the fleet has its Rust module (section
  2) and is written; the completion audit checked 3064 method
  definitions by name (the 58 without a same-named Rust function are renamed
  overloads with a comment, `match` split by type, or exclusions). The
  ProtocolManager creates all 69 protocols except screencopy,
  toplevel export, image capture source, image copy capture and xwayland shell,
  which are `FLEET(Picture and tools)` lines at their places. All 48
  `Host` methods of hyperwm-embed are served (`embed/host.rs`); only
  `schedule_frame`, `watch_window_texture`, `set_window_transform` and
  `finish_effect` answer `NotSupported` (Picture and tools). HyperDE's patches
  0001 to 0007 are implemented with comments and tests (section 6); tablet mode,
  rotation and workspaces per monitor were compared function by function with
  HyperDE's script (section 4.10).
- **Markers**: no `FLEET(Desktop)`, `todo!()`, `unimplemented!()` or
  `TODO` marker is left in the fleet's code, and no `#![allow(dead_code)]`
  contract stub. 299 `FLEET(Picture and tools)` lines in 100 files of
  hyperwm-compositor remain (the renderer and its damage, drawing,
  decorations, Xwayland, IPC Socket2 events, screen sharing and capture, and
  19 in `tests/dmabuf.rs`). 23 `// Added by <unit>` blocks remain as
  finished additions, most of them in Picture and tools' renderer and
  Xwayland stubs (`render/renderer.rs`, `render/texture.rs`,
  `xwayland/xwayland.rs`).
- **Gates** (whole workspace, after `cargo fmt -p` of the crates the fleet
  changed): build; `cargo test --workspace --no-fail-fast` 4,659 passed, 0
  failed, 76 ignored (hyperwm-compositor 2,678 passed and 56 ignored in 157
  targets, `compositor_startup` 12 of 12 on the headless backend); clippy
  `-D warnings` and the x86_64-unknown-linux-gnu check for all targets;
  `cargo xtask license-check`, `shaders --check` (10 shaders) and
  `gschema --check` (the schema check of that time; fleet 4 replaced it with `luameta --check`); `cargo fmt -p <crate> --check` for every member;
  HyperTK's `cargo check --workspace --all-targets --locked` against the
  frozen crates.
- **Ignored tests of the compositor** (56): 18 in `dmabuf.rs` (the
  renderer's context, passes, blur and work buffers, Picture and tools), 38
  in the scripting-runtime test targets (removed with the runtime; the
  devices and their values are tested on the Lua files). The
  cases planned as ignored in section 7 (the cursor geometry's cairo
  sampling, the cursor shape formats) were dropped with the cursor-theme
  format (section 8).
- **Reviews** (layouts and outputs, input and the embedded shell,
  protocols) fixed: `WindowGroupTarget` dereferenced its group with
  `Wp::lock()` where it has to reach the dying group (now `pin()`, which
  panicked in the group's destructor); and the session lock, hardened where
  a hole was left: a shell element giving up the keyboard while
  locked returns it only to a lock surface; a touch while locked reaches only
  a lock surface; locking releases an input capture and no barrier starts
  one, cancels a client's touch sequence, takes tablet tools from clients and
  moves the pointer off them; a client's unlock under the shell's lock emits
  no unlock event; priority dialogs (permission, ANR) take no input while
  locked. Also: no relative motion to clients during a shell popup grab; a
  touch the shell keeps makes no long-press right click (patch 0001's client
  touch); simulated pointer motion is no idle activity for the shell; a
  client focused meanwhile keeps the keyboard when a shell field lets go.
- **Kept as designed** (panics, docs/CONVENTIONS.md):
  a group whose members die while grouped and mapped (compositor shutdown)
  panics in the group's destructor; output management's apply after a client released
  the committed mode; a DRM lease submit after the client destroyed a
  requested connector announced after bind. (`get_information` and
  `set_image_description` on a colour description that failed raise the
  protocol errors `not_ready` and `image_description` since the HDR round,
  docs/PICTURE.md section 11.5.) Protocol
  errors that HyperWM never sends (ext-session-lock's invalid_destroy,
  invalid_unlock, role, duplicate_output, already_constructed; the wlr output
  configuration's errors; drm lease's `released`; the `finished` events of
  ext-foreign-toplevel-list and wlr-output-management) are not sent either.
  The rule regexes use the `regex` crate, whose `\w`, `\d`, `\s` and `\b`
  are Unicode-aware where RE2's are ASCII-only.
- **Open points for later fleets** (design, not defects): an input method
  with a keyboard grab gets every key, also while locked (this is
  how typing on the lock screen works through an IME); while a dead locker's
  lock is in force `Host::lock` refuses the shell and only a new locker ends
  the lock-dead screen; the shell gets no `Event::LockChanged` when a locker
  dies; compositor focus changes (focus binds, a new window) can focus a
  client while a shell element is recorded as focused, which a "shell lost
  focus" event would fix (a contract addition); a drag and drop under way at
  lock is not aborted.

## 1. State left by the architect (before the units worked)

`cargo check --workspace --all-targets --offline` passes; clippy `-D
warnings` and the x86_64-unknown-linux-gnu check pass for
hyperwm-compositor, hyperwm-embed and hyperwm-config; the
existing tests pass (section 8 lists the ones the architect touched).

- **The module tree is complete.** Every file of this fleet has its
  Rust file at the path docs/CONVENTIONS.md section 13 gives (263 files: 96
  existed as FLEET stubs of the fleet Skeleton, 163 are new), plus the
  HyperWM files of section 2. A new file holds its header, its owner line
  and `// TODO: <unit>: <classes> (the whole file ...)`; the unit
  writes it.
- **Every file names its owner** in a line `// Owner (fleet Desktop): unit
  <unit>; docs/DESKTOP.md.` under its header.
- **Contracts are written as code** (section 4): the base traits of the
  views in full, and for every type other units reach (the hubs) its data
  members and the public methods other units call, with their final names and
  signatures. Bodies:
  - `todo!("<unit>: <item name>")`: the owner writes it; no path that
    startup or an existing test reaches leads there;
  - a neutral body marked `// TODO: <unit>: <item name>`: what
    callers get while the part is empty (no-op, `false`, null,
    the origin). Every method of a stage-2 hub that stage-1 code calls has
    one, so the desktop model's tests run before stage 2;
  - the fleet Skeleton's FLEET stub bodies stay until their owner writes
    them.
- **Contract files carry `#![allow(dead_code)] // contract stub: the owner
  removes this once the file is complete`**; the owner removes it.
- **FLEET(Desktop) markers are assigned.** In the files a unit owns, every
  marker is that unit's. In shared files (`compositor.rs`,
  `managers/protocol_manager.rs`, `config/**`, `helpers/**`, `animation/**`,
  `protocols/core/**`, `protocols/xdg_shell.rs`,
  `protocols/presentation_time.rs` and the tests) every
  marker names its unit: `// FLEET(Desktop): <unit>: <what>` (a comma list
  where several units meet; `FLEET(Desktop; unit <unit>)` inside a
  sentence). `grep -rn "FLEET(Desktop): <unit>" crates` finds a unit's share
  outside its files.
- hypertk-gestures is a dependency of hyperwm-compositor (read-only path,
  without its `toolkit` feature), and so is hyperwm-xkb (the keyboards'
  keymaps).
- hyperwm-embed is at contract 1.2 and hyperwm-config has HyperDE's patch
  options and HyperWM's own options (sections 5 and 8).

## 2. Layout

Everything of this fleet lives in hyperwm-compositor (`crates/compositor`),
following docs/SKELETON.md, section 2. New directories:
`bell/` (with `impl_/`), `hotkeys/`,
`desktop/rule/match_engine/`, `desktop/rule/utils/`,
`desktop/view/{animation_controllers,focusable,surface_tree}/`,
`layout/algorithm/floating/default/`, `layout/algorithm/tiled/{dwindle,scrolling}/`,
`workspace/{filter,filter/statement,presentation,query}/`,
`managers/fullscreen/handler/`. `desktop/view/popup.rs` also
declares the modules of the `desktop/view/popup/` directory, which
lies beside it (`popup/popup_backend.rs`, `popup/wayland_popup_backend.rs`).

Files that belong to HyperWM's own additions:

| File | Unit | What |
|---|---|---|
| `managers/input/gesture_recognition.rs` | input-gestures-tablets-ime | hypertk-gestures' recognisers, the router, the deadline timer, the adapters (section 4.6) |
| `managers/tablet_mode_manager.rs` | session-managers | tablet mode (section 4.10) |
| `managers/rotation_manager.rs` | session-managers | automatic rotation on iio-sensor-proxy (section 4.10) |
| `managers/per_monitor_workspaces.rs` | session-managers | workspaces per monitor (section 4.10) |
| `bell/impl_/shell.rs` | session-managers | the bell player that asks the shell to play (section 4.11) |
| `embed/input.rs` | embed-desktop | input offered to the shell, shell elements as focus targets (section 4.12) |
| `embed/gestures.rs` | embed-desktop | the shell as the router's consumer (section 4.6) |
| `embed/scene.rs` | embed-desktop | the committed scene per output, as data for input (section 4.12) |
| `managers/input/trackpad/gestures/dispatcher_gesture.rs` (exists) | input-gestures-tablets-ime | the `dispatcher` gesture action |

Left out (exclusions, section 9): a scripted gesture action, a libcanberra
bell and the donation, version-keeper and welcome prompts. Files of fleet Picture and tools inside this
fleet's directories (FLEET(Picture and tools) stubs): `desktop/view/window/x11_backend.rs`
(new), `managers/xwayland_manager.rs` (exists).

## 3. Ownership and how the work meets

### 3.1 Rules

- A unit edits the files section 3.3 gives it. Shared files (every
  `Cargo.toml`, every `lib.rs`/`mod.rs` module list, this document,
  `compositor.rs`, `managers/protocol_manager.rs`, the tests of other units,
  the config crate's schema generator, xtask) take small targeted edits:
  re-read the file right before each edit; never rewrite, reorder or
  reformat it. A new file in an owned directory gets its line in the shared
  `mod.rs` (alphabetical order, as now).
- **A file another unit owns** is changed only by appending what you need
  with its final name and signature, in a block at the end of the file
  marked `// Added by <unit> for <use>; <owner> keeps or completes it.`,
  with a neutral body or `todo!("<owner>: <item name>")`. Before adding,
  grep for the item: two units adding the same item break the build. The
  owner merges such blocks into its code. A unit that must change an
  existing signature in another unit's file (because the contract stub
  deviates from the final design) changes it, fixes every caller and lists it in its
  result. The deviations known now: `Monitor::change_workspace` /
  `set_special_workspace` / `LayoutManager::begin_drag_target` /
  `resize_target` / `InputManager::set_touch_device_configs` /
  `Space::recalculate` have shorter Skeleton-era signatures next to the full
  ones (`*_full`, `*_corner`, `*_for`): the owner keeps the full one under
  the plain name and fixes the callers; `state::monitor_state::MonitorState`
  is the monitor state tracker (rename it); the inherent
  `Window::mapped`, `accepts_input`, `wl_surface`, `metadata` and
  `LayerSurface::mapped`, `alpha(LayerAlpha)` predate the traits of section
  4.1 (the owner removes them and fixes the callers, e.g.
  `animation/workspace_animation_controller.rs` uses
  `IAlphaModifiable::alpha().get(...)`).
- Never run `cargo fmt`; never leave the crate unbuildable (all units
  compile one crate: build often, keep every intermediate state compiling).
- Build directories: `target/<unit>`, `target/<unit>-clippy`,
  `target/<unit>-gnu`, `target/<unit>-hypertk` (HyperTK's check of the
  frozen crates).
- **Globals.** A manager is created at its place (its marker
  in `compositor.rs`, section 4.13) by its owner, who also adds its
  `reset()` to the teardown. Until then the global is unset: code that runs
  before stage 2 and needs it (tests of stage 1) sets the contract stub
  itself (`G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()))`,
  `G_INPUT_MANAGER.set(make_unique(InputManager::new()))`, ...), whose
  methods have the neutral bodies.

### 3.2 Stages

1. **Stage 1** (window, views, rules, desktop-state, workspaces) writes the
   desktop model on the contracts of section 4. Its five units run at once;
   their files call each other heavily, so the hubs' members are fixed
   (section 4.1) and methods missing from a hub are appended as 3.1 says. A
   test that reaches another stage-1 unit's `todo!()` is written, marked in
   the unit's result as waiting for that unit, and run again by the stage's
   completion audit; a test that reaches a stage-2 part uses the neutral
   contract stubs.
2. **Stage 2** (the other twelve units) runs on the finished desktop model.
   Cross-unit types between stage-2 units are pre-declared (devices, seat,
   input manager, pointer manager, keybind manager, session lock manager,
   Monitor, the layout interfaces, the protocol objects and resources other
   units use); anything else follows 3.1.
3. The completion audit runs every test of the crate; the integration
   formats with `cargo fmt -p` per crate.

### 3.3 Files per unit

#### window

Files (under `crates/compositor/src/`): `desktop/view/animation_controllers/window_animation_controller.rs`, `desktop/view/window/floating_offset.rs`, `desktop/view/window/wayland_backend.rs`, `desktop/view/window/window.rs`, `desktop/view/window/window_backend.rs`, `desktop/view/window/window_effects_controller.rs`, `desktop/view/window/window_fullscreen_policy.rs`, `desktop/view/window/window_group_membership.rs`, `desktop/view/window/window_metadata.rs`, `desktop/view/window/window_presentation.rs`, `desktop/view/window/window_state_tracker.rs`, `desktop/view/window/window_swallow_controller.rs`.

Also: the window creation in `protocols/xdg_shell.rs` (`Window::create`, already wired) and `tests/xdg_shell.rs`, `tests/dmabuf_feedback.rs` (their `FLEET(Desktop): window` markers); the uncaching and window updates of `config/manager.rs` (then `config/dconf/config_manager.rs`), `config/supplementary/prop_refresher/prop_refresher.rs` and `config/shared/monitor/monitor_rule_manager.rs` (markers). **Startup duty:** when `Window::create` makes the existing integration tests (xdg-shell, layer-shell, dmabuf feedback, startup) map windows, those tests reach stage-2 globals; window creates each such global at its place in `compositor.rs` with the contract stub's constructor (`G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()))`, ...), marked `// TODO: <owner>: the real constructor`, and the existing tests keep passing. No other stage-1 unit edits those lines.

#### views

Files (under `crates/compositor/src/`): `desktop/view/global_view_methods.rs`, `desktop/view/group.rs`, `desktop/view/layer_surface.rs`, `desktop/view/popup.rs`, `desktop/view/session_lock.rs`, `desktop/view/subsurface.rs`, `desktop/view/view.rs`, `desktop/view/wl_surface.rs`, `desktop/view/animation_controllers/layer_surface_animation_controller.rs`, `desktop/view/animation_controllers/popup_animation_controller.rs`, `desktop/view/focusable/focus_block_reasons.rs`, `desktop/view/focusable/focusable.rs`, `desktop/view/popup/popup_backend.rs`, `desktop/view/popup/wayland_popup_backend.rs`, `desktop/view/surface_tree/popup_owner.rs`, `desktop/view/surface_tree/subsurface_owner.rs`, `desktop/view/types/alpha_modifiable.rs`, `desktop/view/types/client_mappable.rs`, `desktop/view/types/geometric.rs`, `desktop/view/types/geometric_animated.rs`, `desktop/view/types/geometric_movable.rs`, `desktop/view/types/geometric_movable_animated.rs`, `desktop/view/types/geometric_movable_static.rs`, `desktop/view/types/geometric_static.rs`.

The base traits of section 4.1 (`view.rs`, `focusable/`, `types/`, `surface_tree/`) are written in full; views maintains them. Also the layer surface creation in `protocols/layer_shell.rs` (`LayerSurface::create`, already wired).

#### rules

Files (under `crates/compositor/src/`): `desktop/rule/engine.rs`, `desktop/rule/rule.rs`, `desktop/rule/rule_with_effects.rs`, `desktop/rule/effect/effect_container.rs`, `desktop/rule/layer_rule/layer_rule.rs`, `desktop/rule/layer_rule/layer_rule_applicator.rs`, `desktop/rule/layer_rule/layer_rule_effect_container.rs`, `desktop/rule/match_engine/bool_match_engine.rs`, `desktop/rule/match_engine/int_match_engine.rs`, `desktop/rule/match_engine/match_engine.rs`, `desktop/rule/match_engine/regex_match_engine.rs`, `desktop/rule/match_engine/tag_match_engine.rs`, `desktop/rule/match_engine/workspace_match_engine.rs`, `desktop/rule/utils/set_utils.rs`, `desktop/rule/window_rule/window_rule.rs`, `desktop/rule/window_rule/window_rule_applicator.rs`, `desktop/rule/window_rule/window_rule_effect_container.rs`, `desktop/types/multi_animated_variable.rs`, `desktop/types/overridable_var.rs`.

`desktop/types/multi_animated_variable.rs` is written in full (section 4.1). Also the window rule `async_dialog_box.rs` builds (marker) and the window and layer rule lists of the configuration (`config/lists.rs` hands its parsed rules to `desktop::rule::engine`).

#### desktop-state

Files (under `crates/compositor/src/`): `desktop/desktop_types.rs`, `desktop/history/window_history_tracker.rs`, `desktop/history/workspace_history_tracker.rs`, `desktop/reserved/reserved_area.rs`, `desktop/state/fadeout.rs`, `desktop/state/fading_out_state.rs`, `desktop/state/float_state.rs`, `desktop/state/focus_state.rs`, `desktop/state/global_window_controller.rs`, `desktop/state/layer_fadeout.rs`, `desktop/state/layer_state.rs`, `desktop/state/other_view_state.rs`, `desktop/state/popup_fadeout.rs`, `desktop/state/view_hit_tester.rs`, `desktop/state/view_query.rs`, `desktop/state/view_state.rs`, `desktop/state/view_state_tracker.rs`, `desktop/state/window_fadeout.rs`, `desktop/state/window_query.rs`, `desktop/state/window_state.rs`.

Also the history trackers' and view states' creation and `clear()` in `compositor.rs` (markers).

#### workspaces

Files (under `crates/compositor/src/`): `state/fallback_state.rs`, `state/monitor_layout_controller.rs`, `state/monitor_position_controller.rs`, `state/monitor_query.rs`, `state/monitor_query_core.rs`, `state/monitor_state.rs`, `state/monitor_state_tracker.rs`, `state/workspace_placement_controller.rs`, `state/workspace_query.rs`, `state/workspace_state.rs`, `state/workspace_state_tracker.rs`, `state/workspace/lifecycle_policy.rs`, `state/workspace/lifecycle_policy_adapter.rs`, `state/workspace/placement_controller.rs`, `state/workspace/query.rs`, `state/workspace/resolver.rs`, `state/workspace/state.rs`, `state/workspace/state_tracker.rs`, `state/workspace/target.rs`, `workspace/abstract_workspace.rs`, `workspace/workspace.rs`, `workspace/regular_workspace.rs`, `workspace/special_workspace.rs`, `workspace/workspace_utils.rs`, `workspace/workspace_window_focus_tracker.rs`, `workspace/filter/workspace_filter.rs`, `workspace/filter/workspace_filter_source.rs`, `workspace/filter/statement/display_name_prefix_statement.rs`, `workspace/filter/statement/display_name_suffix_statement.rs`, `workspace/filter/statement/fullscreen_statement.rs`, `workspace/filter/statement/id_statement.rs`, `workspace/filter/statement/monitor_statement.rs`, `workspace/filter/statement/named_addressable_name_statement.rs`, `workspace/filter/statement/named_statement.rs`, `workspace/filter/statement/range_statement.rs`, `workspace/filter/statement/special_addressable_name_statement.rs`, `workspace/filter/statement/special_statement.rs`, `workspace/filter/statement/statement.rs`, `workspace/filter/statement/window_count_statement.rs`, `workspace/presentation/workspace_presentable.rs`, `workspace/query/query.rs`.

Also the monitor and workspace state's creation, `monitor_state().add(...)` and teardown in `compositor.rs` (markers), `tests/misc_functions.rs` (its ignored case `specialWorkspaceEmptyNameUsesCanonicalDefaultAddress` becomes a passing test), `tests/runtime_animation.rs` (marker) and the workspace animation controller's stubs it uses. RegularWorkspace and SpecialWorkspace are type-specific parts that `Workspace` holds (`WorkspaceSp` stays `Sp<Workspace>`, the Skeleton's alias; the unit decides the form, with a comment).

#### layout-core-tiled

Files (under `crates/compositor/src/`): `layout/layout_manager.rs`, `layout/algorithm/algorithm.rs`, `layout/algorithm/floating_algorithm.rs`, `layout/algorithm/mode_algorithm.rs`, `layout/algorithm/tiled_algorithm.rs`, `layout/algorithm/tiled/dwindle/dwindle_algorithm.rs`, `layout/algorithm/tiled/master/master_algorithm.rs`, `layout/algorithm/tiled/monocle/monocle_algorithm.rs`, `layout/space/space.rs`, `layout/supplementary/drag_controller.rs`, `layout/supplementary/workspace_algo_matcher.rs`, `layout/target/target.rs`, `layout/target/window_group_target.rs`, `layout/target/window_target.rs`.

Also the layout manager's creation and teardown in `compositor.rs`, the layout calls of `config/shared/actions/config_actions.rs` and `prop_refresher.rs` (markers), and `algo_matcher()`.

#### layout-scrolling-floating

Files (under `crates/compositor/src/`): `layout/algorithm/floating/default/default_floating_algorithm.rs`, `layout/algorithm/tiled/scrolling/scroll_tape_controller.rs`, `layout/algorithm/tiled/scrolling/scrolling_algorithm.rs`, `layout/algorithm/tiled/scrolling/scrolling_fullscreen_handler.rs`.

Also registers its algorithms with the workspace algorithm matcher of layout-core-tiled (`register_tiled_algo`/`register_floating_algo`). ScrollingFullscreenHandler implements session-managers' `IFullscreenHandler` (section 4.2).

#### outputs

Files (under `crates/compositor/src/`): `output/damage_ring.rs`, `output/i_monitor_addressable.rs`, `output/i_monitor_arrangeable.rs`, `output/i_monitor_geometry.rs`, `output/i_monitor_identifiable.rs`, `output/i_monitor_mutable_geometry.rs`, `output/i_monitor_queryable.rs`, `output/monitor.rs`, `output/monitor_frame_scheduler.rs`, `output/monitor_resources.rs`, `output/monitor_types.rs`, `output/monitor_zoom_controller.rs`, `output/output_commit_coordinator.rs`, `output/work_buffer_pool.rs`.

Also the monitor parts of `compositor.rs` (monitor rules on session activation, the image descriptions; markers), `helpers/system_info.rs` and `config` (markers), `protocols/presentation_time.rs`' note, `tests/output.rs`' fixture note, and the FLEET(Picture and tools) stub `render/framebuffer.rs` with the `IFramebuffer` items WorkBufferPool needs (create it; drawing stays Picture and tools').

#### keybinds

Files (under `crates/compositor/src/`): `keybinds/bind.rs`, `keybinds/input_state.rs`, `keybinds/key.rs`, `keybinds/manager.rs`, `keybinds/match_resolver.rs`, `keybinds/registry.rs`, `keybinds/resolver.rs`, `hotkeys/hotkey.rs`, `hotkeys/manager.rs`.

Also `Keybinds::mgr()`'s creation in `compositor.rs` and its use in `config/lists.rs` (markers); HyperDE's patch 0002 as `KeybindManager::on_tablet_mode_switch` (section 4.7).

#### input-core

Files (under `crates/compositor/src/`): `managers/input/eis.rs`, `managers/input/idle_inhibitor.rs`, `managers/input/input_manager.rs`, `managers/input/pointer_constraint_controller.rs`, `managers/input/pointer_constraint_state.rs`, `managers/input/touch.rs`.

Also the device creation calls of `compositor.rs` (new mouse, keyboard, touch device, switch, tablet and tablet pad; markers), the input manager's creation and teardown, the input calls of `config_actions.rs`, `executor.rs` and `prop_refresher.rs` (markers); HyperDE's patches 0001, 0003, 0004, 0006, 0007 (section 6) including the `cancellongpress` dispatcher in hyperwm-config's classic table (`crates/config/src/dispatchers/{mod,parse}.rs`, its tests), the built-ins (`config/dispatchers/builtins.rs`), `config/shared/actions/config_actions.rs` (`cancel_touch_long_press`).

#### input-gestures-tablets-ime

Files (under `crates/compositor/src/`): `managers/input/input_method_popup.rs`, `managers/input/input_method_relay.rs`, `managers/input/tablets.rs`, `managers/input/text_input.rs`, `managers/input/unified_workspace_swipe_gesture.rs`, `managers/input/trackpad/gesture_types.rs`, `managers/input/trackpad/trackpad_gestures.rs`, `managers/input/trackpad/gestures/close_gesture.rs`, `managers/input/trackpad/gestures/cursor_zoom_gesture.rs`, `managers/input/trackpad/gestures/float_gesture.rs`, `managers/input/trackpad/gestures/fullscreen_gesture.rs`, `managers/input/trackpad/gestures/i_trackpad_gesture.rs`, `managers/input/trackpad/gestures/move_gesture.rs`, `managers/input/trackpad/gestures/resize_gesture.rs`, `managers/input/trackpad/gestures/scroll_move_gesture.rs`, `managers/input/trackpad/gestures/special_workspace_gesture.rs`, `managers/input/trackpad/gestures/workspace_swipe_gesture.rs`, `managers/input/gesture_recognition.rs` (HyperWM).

Also `G_GESTURE_RECOGNITION`'s creation in `compositor.rs` (marker), the gesture list of the configuration (`config/lists.rs` hands `gestures` to `TrackpadGestures`), the behaviour and tests of HyperDE's patch 0005 (the one-line change itself is in protocols-input's `text_input_v3.rs`).

#### seat-pointer-devices

Files (under `crates/compositor/src/`): `pointer/pointer_controller.rs`, `pointer/pointer_manager.rs`, `pointer/pointer_transformer.rs`, `pointer/cursor/cursor_manager.rs`, `pointer/cursor/cursor_shape_override_controller.rs`, `devices/i_hid.rs`, `devices/i_keyboard.rs`, `devices/i_pointer.rs`, `devices/i_touch.rs`, `devices/keyboard.rs`, `devices/mouse.rs`, `devices/tablet.rs`, `devices/touch_device.rs`, `devices/virtual_keyboard.rs`, `devices/virtual_pointer.rs`, `managers/seat_manager.rs`, `managers/xcursor_manager.rs`.

Also the seat logic of `protocols/core/{seat,data_device}.rs` and `protocols/xdg_shell.rs` (their markers: serials, grabs, focus), the seat, pointer and cursor managers' creation and teardown and the gsettings sync in `compositor.rs` (markers), the seat and pointer calls of `config_actions.rs` (markers), `tests/compositor.rs`' ignored pointer-manager and wl_surface case. HyperDE's patch 0001 changes the seat manager's `send_touch_cancel` (section 6): the change is in this unit's file, its behaviour test in input-core's.

#### session-managers

Files (under `crates/compositor/src/`): `bell/bell_player.rs`, `bell/impl_/impl_.rs`, `bell/impl_/rotating_player_thread.rs`, `managers/anr_manager.rs`, `managers/session_lock_manager.rs`, `managers/token_manager.rs`, `managers/fullscreen/fullscreen_controller.rs`, `managers/fullscreen/fullscreen_types.rs`, `managers/fullscreen/handler/fullscreen_handler.rs`, `managers/permissions/dynamic_permission_manager.rs`, `managers/tablet_mode_manager.rs` (HyperWM), `managers/rotation_manager.rs` (HyperWM), `managers/per_monitor_workspaces.rs` (HyperWM), `bell/impl_/shell.rs` (HyperWM).

Also the creation and teardown of the session lock, permission, token and ANR managers and of the HyperWM managers in `compositor.rs` (markers), the session lock listeners of the compositor's server initialisation (`compositor.rs` markers at the lock and unlock listeners), the fullscreen controller of `monitor_rule_manager.rs` and the tokens of `executor.rs` (markers).

#### protocols-input

Files (under `crates/compositor/src/`): `protocols/cursor_shape.rs`, `protocols/focus_grab.rs`, `protocols/global_shortcuts.rs`, `protocols/hotkey.rs`, `protocols/idle_inhibit.rs`, `protocols/idle_notify.rs`, `protocols/input_capture.rs`, `protocols/input_method_v2.rs`, `protocols/pointer_constraints.rs`, `protocols/pointer_gestures.rs`, `protocols/pointer_warp.rs`, `protocols/relative_pointer.rs`, `protocols/shortcuts_inhibit.rs`, `protocols/tablet.rs`, `protocols/text_input_v1.rs`, `protocols/text_input_v3.rs`, `protocols/virtual_keyboard.rs`, `protocols/virtual_pointer.rs`, `protocols/xx_hotkey.rs`.

Also each protocol's creation and reset in `managers/protocol_manager.rs` and its globals in `tests/compositor_startup.rs` (section 4.14), the idle-notify, global-shortcuts and input-capture calls of `config_actions.rs` (markers), `tests/compositor.rs`' ignored input-method popup case, and the one-line change of HyperDE's patch 0005 in `text_input_v3.rs` (section 6).

#### protocols-output

Files (under `crates/compositor/src/`): `protocols/alpha_modifier.rs`, `protocols/background_effect.rs`, `protocols/ctm_control.rs`, `protocols/color_management.rs`, `protocols/commit_timing.rs`, `protocols/drm_lease.rs`, `protocols/fifo.rs`, `protocols/gamma_control.rs`, `protocols/hyperwm_surface.rs`, `protocols/mesa_drm.rs`, `protocols/output_management.rs`, `protocols/output_power.rs`, `protocols/tearing_control.rs`, `protocols/xdg_output.rs`.

Also each protocol's creation and reset in `managers/protocol_manager.rs` (including the DRM lease per DRM backend, wl_drm beside linux-dmabuf, the colour-management conditions), its globals in `tests/compositor_startup.rs`, `monitor_rule_manager.rs`' output management state (marker), `tests/output.rs`' ignored XDGOutput and OutputPower cases and `tests/dmabuf.rs`' ignored wl_drm case.

#### protocols-desktop

Files (under `crates/compositor/src/`): `protocols/data_device_wlr.rs`, `protocols/ext_data_device.rs`, `protocols/ext_workspace.rs`, `protocols/foreign_toplevel.rs`, `protocols/foreign_toplevel_wlr.rs`, `protocols/lock_notify.rs`, `protocols/primary_selection.rs`, `protocols/security_context.rs`, `protocols/server_decoration_kde.rs`, `protocols/session_lock.rs`, `protocols/toplevel_mapping.rs`, `protocols/xdg_activation.rs`, `protocols/xdg_bell.rs`, `protocols/xdg_decoration.rs`, `protocols/xdg_dialog.rs`, `protocols/xdg_foreign_v2.rs`, `protocols/xdg_tag.rs`.

Also each protocol's creation and reset in `managers/protocol_manager.rs`, its globals in `tests/compositor_startup.rs`, the security context of `compositor.rs` (marker) and `tests/output.rs`' ignored SessionLock case. ServerDecorationKDE uses HyperWM's own XML (`crates/protocols/protocols/hyperwm/kde-server-decoration.xml`, module `kde_server_decoration`).

#### embed-desktop

Files: `embed/**` of hyperwm-compositor (every FLEET(Desktop) marker there: `events.rs`, `host.rs`, `registration.rs`, `snapshot.rs`) and the new `embed/input.rs`, `embed/gestures.rs`, `embed/scene.rs`; `tests/embed.rs`, `tests/embed_isolation.rs` and its own tests. The contract crate `crates/embed` changes by additions only (section 8); the architect's 1.2 additions are done.

## 4. Contracts

The contract of a file is its types, members and methods as docs/CONVENTIONS.md names them. Section 4 lists
the representation decisions that are not mechanical and the cross-unit
entry points HyperWM adds; the code under the named paths holds the exact
signatures.

### 4.1 The desktop model's types (views, window; stage 1)

- **Base traits, written in full** (`desktop/view/`): `view::IView:
  IFocusable` with `ViewBase` (`wl_surface`, `self_`, `type_`,
  `address`, `initialized`; `init_view`, `view_base_destructor`), the
  pure virtuals `type_`, `mapped`, `desktop_component`, `logical_box`,
  `surface_logical_box`, `cant_lock_cursor` required, `wl_surface` and
  `resource` defaulted; `focusable::focusable::IFocusable` with
  `FocusableBase` and `focus_block_reasons::FocusBlockReasons` (the enum's
  values are the mask's constants); `types::geometric::IGeometric`
  (`position`, `size`, `geometric_box` required, `geometric_children`
  defaulted), `types::geometric_movable::IGeometricMovable`;
  `types::alpha_modifiable::IAlphaModifiable` (`alpha()` returns the
  container by `&`, its slots are `Mut<AnimVarUp<f32>>`);
  `types::client_mappable::IClientMappable`.
- **Concrete base classes are embedded structs**: `GeometricAnimated`,
  `GeometricMovableAnimated`, `GeometricMovableStatic`, `GeometricStatic`
  (each with a macro `impl_geometric_*!(View, field)` that writes the
  delegating trait impls), `surface_tree::popup_owner::PopupOwner` with the
  trait `IPopupOwner`, `surface_tree::subsurface_owner::SubsurfaceOwner` with
  `ISubsurfaceOwner`. A view lists every base in `impl_castable!` (Window:
  `dyn IView, dyn IFocusable, dyn IGeometric, dyn IGeometricMovable, dyn
  IAlphaModifiable, dyn IPopupOwner, dyn ISubsurfaceOwner`), so
  `dynamic_pointer_cast` reaches each.
- `desktop::types::multi_animated_variable::MultiAnimatedVariableContainer`
  (alias `MultiAVarContainer`), written in full, with the traits
  `ContainerKey` (u8, usize) and `AccumulateOperation` (`AddOperation`,
  `MultiplyOperation`).
- **Hubs with fixed members**: `Window` (every member; the
  controllers as `Up` members; `geometric`, `popup_owner`,
  `subsurface_owner` embedded; `WindowHints`, `WindowActiveEvent`,
  `InitialWorkspaceToken`, `ClientFullscreenRequest`, `WindowEvents`),
  `window_fullscreen_policy::WindowFullscreenPolicy`, `LayerSurface`,
  `Popup` (`create_window`, `create_layer`, `create_child`),
  `Subsurface` (`create_window`, `create_popup`, `create_layer`,
  `create_*_child`), `wl_surface::WlSurface` (`assign`,
  `assign_with_owner`, `assign_resource`), `session_lock::SessionLock` (the
  lock-screen view), `popup::popup_backend::IPopupBackend` (with
  `PopupBackendEvents`), the animation controllers, `Group` (the Skeleton's
  methods), `global_view_methods::get_views_for_workspace`.
- **The desktop half of the renderer** (added by views to the FLEET(Picture
  and tools) stub `render/renderer.rs`): `arrange_layers_for_monitor(id)`
  (with `arrange_layer_array` and `apply_exclusive`: layer geometry, the
  configure and the exclusive zones in the monitor's reserved area) and
  `should_render_window(&window)` are free functions that work while
  `G_RENDERER` is unset; the callers of the layer arrangement and of
  `should_render_window` use them. Damage, snapshots
  (`make_snapshot_fb_layer`, `make_snapshot_fb_popup`) and `damage_surface`
  are methods reached through `G_RENDERER.try_pin()`.
- What other stage-1 hubs expose (Workspace, FocusState, the view
  states, the rule applicators, the monitor and workspace state) follows
  their headers; the Skeleton's stub items stay and are completed by their
  owners (3.1).

### 4.2 Layouts (layout-core-tiled, layout-scrolling-floating; session-managers' handler)

- `layout::layout_manager`: `RectCorner` (u8 with `CORNER_*`), `edge_*`,
  `corner_from_box`, `SnapEdge`, `RecalculateMonitorReason`; every public
  method of the layout manager with neutral bodies (stage 1 calls `new_target`,
  `remove_target`, `recalculate_monitor`, `switch_targets`,
  `begin_drag_target`, `bring_target_to_top`, `end_drag_target`,
  `get_next_candidate`, `predict_size_for_new_tiled_target`,
  `drag_controller`).
- `layout::target::target::ITarget` with `TargetBase` (protected members),
  `TargetType`, `GeometryFailure`, `GeometryRequested`, `TargetBox`,
  `TARGET_UPDATE_*`; `WindowTarget` and `WindowGroupTarget` implement it.
  `desired_geometry` returns `Result<GeometryRequested, GeometryFailure>`.
- `layout::space::space::Space` with `RecalculateReason`,
  `recalc_monitor_reason_to_recalc_reason`, `is_hard_recalculate_reason`;
  `layout::algorithm::algorithm::Algorithm` (the overloads
  `move_target` and `move_target_delta`).
- **The algorithm interface** (between layout-core-tiled and
  layout-scrolling-floating): `layout::algorithm::mode_algorithm::IModeAlgorithm`
  with `ModeAlgorithmBase` (`parent: Wp<Algorithm>`,
  `default_fullscreen_handler: Up<dyn IFullscreenHandler>`, set up by
  `ModeAlgorithmBase::new` once the algorithm is held: the handler refers
  back through a `Wp`), `tiled_algorithm::ITiledAlgorithm: IModeAlgorithm`,
  `floating_algorithm::IFloatingAlgorithm: IModeAlgorithm` (its
  `recalculate` override is `i_floating_algorithm_recalculate_base`, called
  from the implementor's `recalculate`). Dwindle, master, monocle, scrolling
  and the default floating algorithm implement them.
- `layout::supplementary::drag_controller::DragStateController` (members
  and methods; "nothing is dragged" until written) and
  `workspace_algo_matcher::{WorkspaceAlgoMatcher, algo_matcher}` (factories
  `Rc<dyn Fn() -> Up<dyn ITiledAlgorithm>>`, type keys `TypeId`).
- **Fullscreen handlers** (session-managers): `managers::fullscreen::handler::fullscreen_handler::IFullscreenHandler`
  with `FullscreenHandlerBase` (`algorithm: Wp<dyn IModeAlgorithm>`, the
  fullscreen targets, the handler kind), `FullscreenRequest`,
  `FullscreenRequestResult`, `FULLSCREEN_HANDLER_*`, and
  `DefaultFullscreenHandler` (the base class on its own, which every
  algorithm creates); ScrollingFullscreenHandler implements the trait.

### 4.3 Devices, seat and pointer (seat-pointer-devices)

- `devices::i_hid::IHID` with `HidBase` (events, names, tags),
  `HidType`, `HidCapabilityType`; `i_keyboard::IKeyboard: IHID` with the
  full `KeyboardBase` (xkb state and keymap as `Option<Rc<hyperwm_xkb::...>>`,
  the keymap fds and strings, LEDs, modifiers, `keyboard_events`) and every
  non-virtual method as a default (`todo!`); `i_pointer::IPointer: IHID`
  with `PointerBase` and `PointerEvents`; `i_touch::ITouch: IHID` with
  `TouchBase` and `TouchEvents`; `tablet::{Tablet, TabletPad, TabletTool}`
  with their members, events and `create`. Each device implements IHID's
  `get_capabilities`/`get_type` with its interface's
  `i_*_get_capabilities_base`/`i_*_get_type_base`.
- `managers::seat_manager::SeatManager`: every member (the stub's plus
  `keyboard_event_handlers`, `mouse`, `seat_grab`), `IKeyboardEventHandler`,
  `KeyboardEventHandlerStack`, `SetCursorEvent` (`events.set_cursor`), and
  every public method with neutral bodies (nothing focused, nothing sent).
- `pointer::pointer_manager::PointerManager` (global through `mgr()`):
  every public method with neutral bodies; `PointerTransformer` is a
  declared type. The software cursor's drawing (rendering the software cursors and getting
  the current cursor texture) is FLEET(Picture and tools).

### 4.4 The input path (input-core, input-gestures-tablets-ime)

The path of an event, with two HyperWM additions:

1. hyperwm-backend devices emit their events; the input
   manager wraps them in this fleet's devices (Mouse, Keyboard,
   TouchDevice, Tablet*, VirtualKeyboard, VirtualPointer) and listens.
2. Touch events go to the gesture recognition first (`G_GESTURE_RECOGNITION.touch_event`,
   section 4.6): every gesture is global.
3. The cancellable event-bus event is emitted
   (`input.mouse.*`, `input.keyboard.key`, `input.touch.*`,
   `input.tablet.*`, `gesture.swipe.*`, `gesture.pinch.*`). **The embedded
   shell sees input here first** (embed-desktop's listeners, section 4.12):
   it may cancel. Touchpad gestures then go to the recognition
   (`touchpad_event`) instead of the trackpad gestures' and pointer gestures'
   own handling.
4. Key bindings, hotkeys (`Keybinds::mgr()`, `Hotkeys::mgr()`), then the
   seat (clients).

`managers::input::input_manager::InputManager` holds every member (the input manager's state: `TouchData` complete, `MATRICES`, `ClickBehaviorMode`,
`BorderIconDirection`, `HeldPointerButton`, `IdleInhibitorEntry`,
`CursorSurfaceInfo`, `ScrollWheelState`, `relay: InputMethodRelay`) and
every public method with neutral bodies; touch, idle inhibitors and
tablets are `impl InputManager` blocks in `touch.rs`,
`idle_inhibitor.rs` (input-core) and `tablets.rs`
(input-gestures-tablets-ime). HyperWM's additions for HyperDE's patches:
`cancel_touch_long_press` (0003), `on_touch_long_press(device, id, origin)`
(0001 and 0007), `touch_bottom_swipe_begin/move/end` (0004),
`cancel_client_touches(device, ids)` (a routed touchscreen gesture took
these points: a touch cancel, and consumed through their up). Patch
0006 is a change of the unified mouse move. `input_method_relay::InputMethodRelay`
holds `input_method`, the text inputs and the popups (`text_input::TextInput`
and `input_method_popup::InputMethodPopup` are declared types; the relay's
raw pointers are `Wp`s).

Shell elements as focus targets: where the surface under
the pointer, a touch or a tablet tool is searched, the input manager first asks
`crate::embed::input::shell_element_at(pos, monitor, layer)` at each
placement of hyperwm-embed's scene (section 4.12): an element there takes
the pointer (the seat's pointer focus is cleared, the cursor shape is the
shell's) and the touch (no client gets it); while
`shell_keyboard_focus()` is some element, no client has the keyboard focus.

The shell is offered pointer, touch and tablet events at step 3, before the
input manager has looked at what lies under the pointer. Its own hit test
sees only its scene, and the desktop (a full-output `Desktop` element with a
full input region, its wallpaper) lies everywhere, so a shell that kept
every event over one of its elements would keep every press over an
application window too: the window lies over the desktop, but the shell
cannot see that. Contract 1.7 closes the gap: `Host::input_layer_at(position)`
(`crate::embed::input_layer::input_layer_at`) names the lowest scene layer
whose elements take input at a position by the compositor's placement, and
the shell keeps an event only over its elements on that layer or above it
(it hit-tests again at a press). The answer mirrors the unified mouse move
from the top down: `None` where no shell element takes input (a client holds
the session lock, the overview takes input there, an input method popup, a
window with focus priority, forced focus, the compositor's window drag, an
output where the shell is not drawn); `Desktop` while the session is locked
(only lock-screen elements count) and where nothing of a client lies;
`Overlay` over layer-shell popups and `overlay` layer surfaces; `Raised` over
anything of a client while an exclusive fullscreen window is on the output's
workspace or open special workspace; `Panel` over `top` layer surfaces,
windows (tiled, floating, pinned, on an open special workspace, floating over
a fullscreen one, their popups and subsurfaces within the input extents) and
`bottom` and `background` layer surfaces. The pointer focus held while a
button is down, a client's pointer constraint and a client's popup grab are
transient holds that follow a press; the shell pairs its own presses, so
they do not count. Positions are global logical coordinates on any output (a
position beyond every output belongs to the nearest one, as for the pointer).
A pointer motion is offered at the cursor position floored to whole logical
units while the unified mouse move hit-tests the exact one, so a position in
the cursor's unit is answered for the exact cursor position: the answer for
an offered motion agrees with the placement at a window's edge on a scaled
output too. The function has no side effects and borrows nothing of
the shell's scene, so the shell calls it from `Shell::input` while the input
manager is inside its offer (`tests/embed_input_layer.rs` checks the answers
against the pointer focus the unified mouse move chooses).

When the shell keeps a pointer motion for itself (it answers `Consume`), the
unified mouse move stops at the cancelled `input.mouse.move`, before the
placement that would drop a window edge's cursor and clear the client's
pointer focus. It hands the pointer to the shell there instead, as a shell
element that takes the pointer below does
(`InputManager::hand_pointer_to_shell`): the window edge's cursor override
goes (the pointer may have left a window across its border, where the edge
cursor shows), the seat's pointer focus is cleared (the client gets its
leave), and the cursor is the shape the shell set. A grab of the shell alone
cancels the motion but leaves the seat's pointer focus where it is (section
4.12). `Host::set_cursor_shape` shows its shape while the pointer is the
shell's: at once, or right after the call into the shell that set it (from
`Shell::input`, the offer), and otherwise when the pointer is next handed to
the shell. The motion that hands the pointer elsewhere, and every placement
of the unified mouse move, first marks the pointer as not the shell's
(`crate::embed::input::pointer_on_shell`).

The monitor focus follows input the shell keeps (round r3): the cancelled
branches of the unified mouse move, `on_mouse_button` and `on_touch_down`
call `crate::overview::input::follow_monitor_focus` (a motion with
`misc:mouse_move_focuses_monitor`, a click or a compositor refocus unless a
window forced the focus, a touch always), as the input manager moves it before
it looks at what is under the pointer; without it new windows, the overview,
home and the shell's own calls went to the monitor focused last by a client. A
motion the shell kept also counts as the last placed position, so a motion
back onto it is not dropped as a repeat.

Key presses and scrolling reach the shell after the hotkeys and key bindings
(contract 1.8: key bindings run before the focused surface sees a key): the
input manager calls `crate::embed::input::offer_key` after the bindings and the
overview's keys, and `offer_axis` after the axis bindings; the bus events
`input.keyboard.key` and `input.mouse.axis` only count the activity for the
shell. A key whose press the shell was offered still gets its release offered
when the bindings, the seat's keyboard handlers or the overview take the
release (`key_taken_elsewhere`), so presses and releases stay paired for it.

A shell element holds the keyboard in a mode (contract 1.8,
`Host::set_keyboard_focus_mode`). `Exclusive` (the meaning of
`set_keyboard_focus`) keeps clients from it as an exclusive layer surface does:
the focus state refuses a window focus and a surface focus meanwhile
(`shell_holds_keyboard_exclusively`), and no pointer refocus gives a client the
keyboard. `OnDemand` lets a click take it (a pointer motion does not:
`shell_keyboard_blocks_refocus(refocus)`), and a click on the focused window
gives that window the keyboard back; a focus change of the compositor (a new
window, a key binding, an activation) takes it too. When a surface gets the
seat's keyboard focus while an element holds it on demand
(`input.keyboard.focus`), HyperWM drops the element's focus, returns nothing,
and sends `Event::KeyboardFocusLost`. The focus state treats a window as
focused already only while the seat's keyboard focus agrees (or no keyboard
exists), so a window the shell took the keyboard from can be focused again. A
window focus the focus state refused while an element held the keyboard
exclusively (a window coming back from home, a new window) is the compositor's
newest decision: it is carried out when the shell lets go, or when the element
turns to holding it on demand, while that window is still a target the
compositor would focus. Otherwise a focus the shell lets go returns only to a
surface the compositor would focus, by the overview's rule
(`crate::overview::input::focus_target`); with none, the last window of the
focused monitor gets it, as when a focused layer surface turns
non-interactive, and a focus on a window out of sight goes when nothing takes
it.

### 4.5 Protocol objects (protocols-input, -output, -desktop)

Every protocol file has its object and `PROTO_*` global
(`PROTO_<NAME>` upper-snake: `PROTO_POINTER_GESTURES`, `PROTO_TABLET`,
`PROTO_IME`, `PROTO_SESSION_LOCK`, `PROTO_XDG_FOREIGN_EXPORTER`, ...;
the DRM lease global is `drm_lease::proto_lease(|map| ...)`). The methods other
units call (measured from their callers) have neutral bodies; the
resources other units use are declared with their public members:
`text_input_v1::TextInputV1` (its friend members `pub(crate)`),
`text_input_v3::{TextInputV3, TextInputV3State}`,
`input_method_v2::{InputMethodV2, InputMethodKeyboardGrabV2,
InputMethodPopupV2}`, `pointer_constraints::PointerConstraint` (with
input-core's `PointerConstraintState`), `idle_inhibit::{IdleInhibitor,
IdleInhibitorResource}`, `virtual_keyboard::VirtualKeyboardV1Resource`,
`virtual_pointer::VirtualPointerV1Resource`, `cursor_shape::SetShapeEvent`
(`client` is the client of the manager), `session_lock::{SessionLock,
SessionLockSurface}`, `output_management::WlrManagerSavedOutputState`.
A global is unset until its owner creates it in `ProtocolManager`; callers
write `PROTO_X.pin()...` (with `try_pin` only where the pointer is
checked).

### 4.6 Gestures (input-gestures-tablets-ime, input-core, embed-desktop)

HyperWM recognises no gestures itself (docs/ARCHITECTURE.md, section 4).

- **Who owns what.** `managers::input::gesture_recognition::GestureRecognition`
  (`G_GESTURE_RECOGNITION`, created right after the input manager) owns one
  `TouchpadRecognizer` (seat-wide), one `TouchscreenRecognizer` per touch
  device (keyed by the device; `OutputInfo` = the bound monitor's logical
  size with `px_per_dp` 1, since HyperDE's patches measure in logical
  pixels), the deadline timer (`next_deadline`, `on_time`) and the held
  touchpad events. `G_TRACKPAD_GESTURES` (`trackpad/trackpad_gestures.rs`) owns the `Router` with its `Bindings` and
  the actions per `BindingId`.
- **Configuration.** The touchpad recogniser keeps hypertk's defaults
  (thresholds 5 and 0.1). A touchscreen recogniser's `TouchConfig`:
  edges left and right enabled with `gestures:workspace_swipe_touch` (zone =
  `general:gaps_out` + `general:border_size`, inward only; top and bottom
  instead for vertical workspace animations, as the left and right
  targets do), the bottom edge with `gestures:bottom_swipe_touch` (zone
  `gestures:bottom_swipe_touch_zone`, fast zone
  `gestures:bottom_swipe_touch_fast_zone`, `fast_time`
  `gestures:bottom_swipe_touch_fast_time`, along the edge too; the bottom edge
  wins over a workspace edge, as `Edge::ALL`), `long_press` with
  `input:touchdevice:long_press_right_click` (timeout
  `input:touchdevice:long_press_time`, slop 10). `set_locked` follows the
  session lock, `set_dragging` drag and drop (the data device's drag-and-drop state).
- **Bindings through the configuration.** Adding a gesture from the `gestures` list (fingers,
  direction, mods, scale, disable_inhibit, action and its fields;
  `dispatcher` + `arg`) becomes
  `Bindings::add` (`Trigger::TouchpadSwipe`/`TouchpadPinch`; the
  `swipe` direction is `DirectionFilter::Any`, `pinchout` is `PinchIn` (scale below
  1) and `pinchin` is `PinchOut`; `modifiers` is the modifier mask);
  `BindError::Shadowed(id)` gives the message with the earlier
  binding's direction. Built-in bindings, registered when their options are
  on: `EdgeSwipe` of the workspace edges (the unified workspace swipe gesture),
  `EdgeSwipe(Bottom)` (patch 0004: `InputManager::touch_bottom_swipe_*`),
  `LongPress` (patches 0001 and 0007: `InputManager::on_touch_long_press`).
- **Routing.** Each recognised event goes to `Router::route` with
  `RouteContext { modifiers: the modifiers of all keyboards, locked:
  whether the session is locked, shortcuts_inhibited: whether shortcuts are inhibited
  && !binds:disable_keybind_grabbing }` and the consumer
  `crate::embed::gestures::ShellGestureConsumer` (the shell first). Owner
  `Consumer`: the shell gets the begin through `Shell::input` (Consume =
  take) and the rest through `deliver`. Owner `Binding(id)`: the action's
  `begin`/`update`/`end` (ITrackpadGesture), fed with the libinput event
  that produced the step, so `distance()` stays the libinput distance. Owner `Nobody`:
  touchpad events reach the focused client (`PROTO_POINTER_GESTURES`);
  held events are replayed. A touchpad gesture owned
  by a binding also reaches the client; one the shell takes ends the
  client's gesture cancelled. `cancel_client_touch` on a touchscreen begin
  calls `InputManager::cancel_client_touches`. A long press of a program that
  answers long presses itself (patch 0007) is not routed: its touch stays
  with the client. A cancelled end decides nothing (hypertk's rule).
- Hold gestures have no binding (they go to clients only); touchscreen
  multi-finger swipes and pinches with no consumer go to `Nobody`.
- HyperTK does not need changes for this (its API document's section 9
  leaves the adapters to the consumers).

### 4.7 Key bindings, switches, tablet mode switch (keybinds, input-core, session-managers)

`keybinds::manager::KeybindManager` gains `on_key_event`, `on_axis_event`,
`on_mouse_event` (true = passes on), `on_switch_event`,
`on_switch_on_event`, `on_switch_off_event`, `on_device_removed`,
`update_xkb_translation_state`, `current_submap`, and HyperDE's patch 0002
as `on_tablet_mode_switch(enable)` (fires the binds of `tablet-mode`,
`on:tablet-mode`, `off:tablet-mode`). `InputManager::new_switch`'s listener
(input-core) calls, for a switch libinput reports as a tablet mode switch,
`Keybinds::mgr().on_tablet_mode_switch(enable)` and
`G_TABLET_MODE_MANAGER.on_switch(enable)`, and, after a switch's
creation and destruction, `set_has_switch(present)` with whether a tablet
mode switch is present (a presence, not a count). The `binds` list of the configuration feeds the registry
(config-manager's `lists.rs`, marker: keybinds).

What the keybinds unit adds to that contract (all in `keybinds::manager`):
`shadow_binds(excluded: Option<&ResolvedKey>, excluded_device: &Sp<dyn IHID>)`
(which `DragController` calls with
`shadow_binds(None, &Sp::null())`), `find_conflicting_bind(keysym, mods)`
(null `PBind` for none), `input_state() -> &Mut<InputState>` (whether a keycode is down
and the other queries), `registry()`, and
`ensure_mgr()` (the first call of `Keybinds::mgr()`, used by
`compositor.rs`). `hotkeys::manager::mgr()` creates its manager on the first
call, and `reset_mgr()` is its teardown;
`HotkeyManager::on_key(&event, keyboard)`, `on_button(&event, pointer)`,
`on_axis()` and `bound()` are called by the input manager before the keybind
manager. One further addition: `bus().events.keybinds.triggered`
(`SignalT<BindMetadata>`), emitted when a bind fires on a press, for the
embedded shell's `BindTriggered` event (embed-desktop).

### 4.8 Outputs (outputs)

`output::monitor::Monitor` keeps the Skeleton's members and gains the ones
other units use (`xwayland_position`, `set_scale`, `short_description`,
`reserved_area`, `scheduled_recalc`, `xwayland_scale`, `force_size`,
`current_mode`, `cursor_swapchain`, `zoom_controller`, `cm_type`,
`mirrors`, `solitary_client`, `scanout_needs_cursor_update`, the special
workspace animations, `cursor_zoom`) and their methods
(`add_damage_region`, `add_damage_box`, `schedule_done`, `set_mirror`,
`get_default_scale`, `change_workspace_full`, `set_special_workspace_full`,
`move_to`, `explicit_position`, `auto_direction`, `set_xwayland_*`,
`set_ctm`, `should_use_software_cursors`, `resources`, ...) with the
answers of a monitor without an output. The interfaces
`IMonitorQueryable`/`IMonitorArrangeable` and the rest of the monitor follow the
module. A monitor is created by the monitor state (`state::monitor_state().add`,
workspaces) and committed through hyperwm-backend's `IOutput`; the render
pass, the work buffers' framebuffers and the screenshots are Picture and
tools'. Tablet-mode rotation changes a monitor through `apply_monitor_rule`
(section 4.10).

### 4.9 The session lock (session-managers, protocols-desktop, embed-desktop)

`managers::session_lock_manager::SessionLockManager`
(`G_SESSION_LOCK_MANAGER`): every member and method of the session lock manager
("not locked" until written) plus the embedded shell's in-process lock:
`shell_lock()`, `shell_unlock()`, `is_shell_locked()`. `is_session_locked()`
is true for a client's lock (ext-session-lock) and for the shell's; both fire
`events.lock`/`events.unlock`, which `compositor.rs`' listeners (watchdog,
the start-locked flag) and embed-desktop follow; `unlock` fires only once neither
lock holds the session (a client's unlock under the shell's lock fires none).
Locking also releases an input capture and cancels a client's touch sequence
under way. `Host::lock`/`unlock` call the
shell lock; embed's `lock_state()` reports `LockOwner::Client` or `Shell`.
While locked only lock-screen elements of the shell and the lock surfaces
of a client receive input (input-core asks the lock manager and
`shell_element_at` with lock-screen elements only).

### 4.10 Tablet mode, rotation, workspaces per monitor (session-managers)

Taken over from HyperDE's `hyperde` script (this project's code), on the
options of section 5:

- `managers::tablet_mode_manager::TabletModeManager`
  (`G_TABLET_MODE_MANAGER`): `TabletModeSetting` (auto, on, off), the
  switch state from `on_switch`/`set_has_switch`, `state()`, the event
  `changed`. Active = on, or auto with a tablet mode switch on.
- `managers::rotation_manager::RotationManager` (`G_ROTATION_MANAGER`):
  `AutoRotateSetting` (off, tablet, always), `Orientation` from
  iio-sensor-proxy (`net.hadess.SensorProxy` on the system bus, zbus in a
  thread with an eventfd and a channel to the event loop), the rotation
  lock (`desktop:rotation_lock` or `Host::set_rotation_lock`), the target
  monitor (`desktop:rotate_output`, else the first `eDP`/`LVDS`/`DSI`),
  `ORIENTATION_TRANSFORMS` (normal 0, left-up 1, bottom-up 2, right-up 3),
  HyperDE's `rotation_target` rules (out of tablet mode the panel goes back
  upright if HyperWM turned it; locked, it stays), applied as a monitor rule
  keeping mode, position and scale; `input_transform_for(output)` gives the
  touch and tablet transform the input manager's touch device and tablet
  configuration use while the panel is rotated (else the options).
  Tests fake iio-sensor-proxy on a private dbus-daemon.
- `managers::per_monitor_workspaces::PerMonitorWorkspaces`
  (`G_PER_MONITOR_WORKSPACES`): with `desktop:workspaces_per_monitor` N > 0,
  HyperDE's monitor order, desk blocks, renumbering (through
  `DESK_TEMPORARY_BASE`) and placements; the workspace rules go to the
  workspace rule manager as rules of their own origin, the order persists in
  a state file (`hyperwm_utils::state`, `$XDG_STATE_HOME`); `update()` runs on
  monitor added/removed and configuration reload.
- The embedding reports both through hyperwm-embed's `TabletModeState`
  (`tablet_mode`, `tablet_mode_switch`, `orientation`,
  `orientation_available`, `rotation_lock`) in the snapshot,
  `Host::tablet_mode` and `Event::TabletModeChanged` (embed-desktop).

### 4.11 The bell (session-managers)

`bell::bell_player::{BellPlayer, player}` creates `bell::impl_::shell::ShellImpl`
in place of a libcanberra player: `play()` reads `misc:bell_sound` ("" and "none":
nothing; "default": `BellSound::Default`; else the file resolved against the
configuration's directory: `BellSound::File`) and forwards hyperwm-embed's
`Event::BellSound` (contract 1.2); the shell's HyperTK side plays it.
Without a shell the bell is silent (standalone HyperWM has no sound player;
libcanberra is LGPL). `RotatingPlayerThread` is written and tested but unused by ShellImpl. The xdg-system-bell `window.bell` event stays
forwarded as `Event::Bell(window)`.

### 4.12 The embedded shell (embed-desktop)

- **Snapshot and events**: windows, workspaces, monitors and layers from the
  desktop model (`snapshot.rs`, `events.rs` markers); focus and its history
  (desktop-state's history trackers); keyboard (seat's keyboard), text input
  (the relay's focused text input), selections (seat), idle and inhibitors
  (idle-notify and the input manager's inhibitors), tablet mode (4.10).
- **Host methods** call the units' APIs: outputs and DPMS (outputs), reserved
  areas (desktop-state's reserved areas, kind "shell"), gamma and CTM
  (protocols-output's gamma and CTM paths with the shell as owner), windows
  (window), keyboard focus, cursor shape, grabs (seat-pointer-devices, with
  `embed/input.rs`), text input (input-gestures-tablets-ime's relay),
  clipboard (seat), idle (protocols-input's idle notify, input-core's
  inhibitors), lock (4.9), tablet mode and rotation lock (4.10). Frames, the
  scene's drawing, the Vulkan device, window textures and transforms stay
  FLEET(Picture and tools).
- **Input first** (`embed/input.rs`): listeners on the cancellable bus
  events while a shell is registered; `InputEvent` conversion; `Consume`
  cancels. `shell_element_at` and `shell_keyboard_focus` from the committed
  scene (`embed/scene.rs`, data only).
- **Input layer** (contract 1.7, `embed/input_layer.rs`):
  `Host::input_layer_at` tells the shell the lowest layer of its scene whose
  elements take pointer, touch and tablet input at a position, by the
  placement of the unified mouse move (section 4.4). The desktop lies under
  the windows: without the answer the shell's full-output `Desktop` elements
  would keep every press over a window. The shell keeps only the events
  over its elements on that layer or above it and passes the rest on, so a
  press over a window reaches the window (`wl_pointer.button`) and a press
  over the bare desktop stays the shell's.
- **Gestures** (`embed/gestures.rs`): `ShellGestureConsumer` and
  `to_embed_gesture` (section 4.6), filling the 1.2 fields (`id`, `origin`,
  `offset`, `direction`, `navigation` from hypertk's `NavigationState`).
- What goes with a shell object (registration.rs marker): its idle timeouts
  and inhibitors, grabs, keyboard focus of its elements, cursor shape,
  window transforms, selections, reserved areas.
- Entry points for other units (embed-desktop): input without a bus event
  is offered with `embed::input::offer(InputEvent)` (switches, tablet pads)
  and `embed::input::offer_modifiers` (the keyboard modifier callback); the input manager
  may hand over a motion's time and deltas with
  `embed::input::note_pointer_motion` before emitting `input.mouse.move`;
  over a shell element the cursor is `embed::input::shell_cursor_shape_name()`;
  `embed::idle::shell_inhibits_idle()` counts in
  the idle-inhibitor recheck, and `embed::idle::{on_activity, set_timers,
  recheck}` follow the idle notify protocol's (`forceidle` calls
  `set_timers`); the keybind manager reports a fired bind with
  `embed::events::forward_bind_triggered(keys, dispatcher, argument)`.
  Workspaces without a numbered id (named, special) get negative ids of
  their own (`embed::model::workspace_id`).
- Done by embed-desktop: the keybind manager's `keybinds.triggered` is
  forwarded as `BindTriggered`; the renderer's `arrange_layers_for_monitor`
  calls `embed::events::layers_arranged` (changed exclusive zones reach the
  shell as `OutputChanged`, which is reported only when an output's info
  changed); presses and releases stay paired for clients (the shell's
  answer to a press decides for its release); while a client holds the
  session lock the shell is offered no input and none of its elements is a
  focus target (`embed::input::client_holds_lock`); gamma ramps and CTMs go
  through protocols-output's `set_shell_gamma` and `set_shell_ctm`; text
  fields of text-input-v1 count as well as v3; `window.minimize` requests
  are reported as `WindowInfo::minimized`.
- **The shell's virtual keyboard** (contract 1.9, 2026-12-29;
  `embed/virtual_keyboard.rs`, `devices/shell_keyboard.rs`):
  `Host::virtual_keyboard_type(text)` and `Host::virtual_keyboard_key(keysym,
  modifiers)` type into clients without text input (Xwayland apps, apps that
  never enable text-input-v3), which `text_input_commit` cannot reach. The
  keys come from a keyboard device of the compositor's own, named
  `hyperwm-shell-keyboard`. It is made when the embedded shell registers
  (round r6) and announced to the input manager with the seat's
  capabilities, so clients hold a `wl_keyboard` before its first key, also
  on a machine without a physical keyboard; a keyboard that was active
  stays active (without one the device is the seat's keyboard until a
  physical one comes), and the device reports no layout (`activelayout`,
  `keyboard.layout`). Its keymap is a US PC layout on the real PC keycodes
  (round r7): a keysym with a key there is typed on that key, with Shift for
  the shifted characters, because clients such as Chromium and Electron take
  the physical key (the DOM `code`) from the keycode, and Return on a spare
  key would be some other key to them. Characters without a US key go on the
  spare keys F13 to F24, at most twelve at a time; a new one rebuilds and
  announces the keymap. No key uses keycode 8 (evdev 0), which clients drop.
  The keymap is built on the system's complete types and compatibility, and
  the configured layout never replaces it (`keymap_overridden`). Line breaks
  type Return, a tab Tab; a character without a keysym is skipped.
  The device's keys skip the hotkeys and key bindings, as the keys of an
  input method's own virtual keyboard do
  (`InputManager::should_ignore_virtual_keyboard`), and then go where a key
  of a physical keyboard goes: to the shell while it holds the keyboard,
  else to the focused client, whose keyboard gets the device's keymap first.
  Modifiers for a named key are depressed around it and its modifiers never
  join another keyboard's (`share_states` off). The device needs no
  permission. The calls queue their keys; they are sent after the running
  call into the shell returns (`embed::isolation`), because a key can be
  offered to the shell again and calls into the shell never nest, and at
  once outside a call. Both refuse with `Locked` while the session is
  locked; an unknown keysym name is `InvalidArgument`. The device also gives
  the seat a keyboard on machines without a physical one.

### 4.13 Startup and teardown (compositor.rs)

Each manager is created at its marker in `init_managers`, in a fixed
order, by its owner; HyperWM's: `G_GESTURE_RECOGNITION` right after the
input manager (input-gestures-tablets-ime), then `G_TABLET_MODE_MANAGER`,
`G_ROTATION_MANAGER`, `G_PER_MONITOR_WORKSPACES` (session-managers).
Teardown resets them at their markers in reverse order (the HyperWM ones
before the input manager). The device and output creation calls of
the server initialisation and the session lock listeners are wired at their markers by
input-core, workspaces and session-managers. The existing startup test keeps
passing after every such change (its owner updates it when a new global
appears, 4.14).

### 4.14 Globals in the startup test

`tests/compositor_startup.rs`' `EXPECTED_GLOBALS` lists the globals in
their creation order and versions (`managers/protocol_manager.rs`). A protocol unit that
creates a global inserts it at its position (and its arm in
`client_interface`), with a targeted edit; the order on the headless
backend is: wl_seat 9, wl_data_device_manager 3, wl_compositor 6,
wl_subcompositor 1, wl_shm 2, wp_viewporter 1, wp_tearing_control_manager_v1 1,
wp_fractional_scale_manager_v1 1, zxdg_output_manager_v1 3,
wp_cursor_shape_manager_v1 2, zwp_idle_inhibit_manager_v1 1,
zwp_relative_pointer_manager_v1 1, zxdg_decoration_manager_v1 2,
wp_alpha_modifier_v1 1, zwlr_gamma_control_manager_v1 1,
ext_foreign_toplevel_list_v1 1, zwp_pointer_gestures_v1 3,
zwlr_foreign_toplevel_manager_v1 3, zwp_keyboard_shortcuts_inhibit_manager_v1 1,
zwp_text_input_manager_v1 1, zwp_text_input_manager_v3 1,
zwp_pointer_constraints_v1 1, zwlr_output_power_manager_v1 1,
xdg_activation_v1 1, ext_idle_notifier_v1 2, hyperwm_lock_notifier_v1 1,
ext_session_lock_manager_v1 1, zwp_input_method_manager_v2 1,
zwp_virtual_keyboard_manager_v1 1, zwlr_virtual_pointer_manager_v1 2,
zwlr_output_manager_v1 4, org_kde_kwin_server_decoration_manager 1,
hyperwm_focus_grab_manager_v1 1, zwp_tablet_manager_v2 1,
zwlr_layer_shell_v1 5, wp_presentation 2, xdg_wm_base 7,
zwlr_data_control_manager_v1 2, zwp_primary_selection_device_manager_v1 1,
hyperwm_toplevel_mapping_manager_v1 1, hyperwm_global_shortcuts_manager_v1 1,
xdg_wm_dialog_v1 1, wp_single_pixel_buffer_manager_v1 1,
wp_security_context_manager_v1 1, hyperwm_ctm_control_manager_v1 2,
hyperwm_input_capture_manager_v1 2, hyperwm_surface_manager_v1 2,
wp_content_type_manager_v1 1, xdg_toplevel_tag_manager_v1 1,
xdg_system_bell_v1 1, vicinae_hotkey_manager_v1 1, xx_hotkey_manager_v1 1,
ext_workspace_manager_v1 1, ext_data_control_manager_v1 1,
wp_pointer_warp_v1 1, wp_fifo_manager_v1 1, zxdg_exporter_v2 1,
zxdg_importer_v2 1, ext_background_effect_manager_v1 1, then
wp_commit_timing_manager_v1 1 (under `render:commit_timing_enabled`), the
capture globals of Picture and tools, wp_color_manager_v1 (1, or 3 with
`experimental:wp_cm_1_2`, under `render:cm_enabled`), the DRM lease per DRM
backend, the DRM syncobj manager, and wl_drm 2 before zwp_linux_dmabuf_v1 5
when the renderer has formats. The protocol units
check this order against the protocol manager; it is the order of the
`FLEET(Desktop)` lines in `managers/protocol_manager.rs`.

### 4.15 The power button (session-managers)

`managers::power_button_manager` takes the power button over from logind on portable machines, as phones and
GNOME on laptops do. `desktop:power_button` decides: `auto` (the default) handles the key on a laptop, tablet,
convertible or phone and leaves a desktop machine to logind; `suspend` handles it on every machine; `logind` never
does. A machine is portable when its SMBIOS chassis type is 8, 9, 10, 11, 14, 30, 31 or 32
(`/sys/class/dmi/id/chassis_type`), when its device tree's `chassis-type` is `laptop`, `tablet`, `handset`,
`convertible` or `watch`, or when a battery powers it (a power supply of type `Battery` whose scope is not
`Device`: a mouse's or a headset's battery does not count).

While it handles the key, the manager holds logind's `handle-power-key` inhibitor (block mode, taken in a thread
over the system bus), so logind's `HandlePowerKey` (power off by default) does nothing; the inhibitor ends with the
compositor, so logind's handling comes back if HyperWM exits or crashes. The input manager gives it every key of a
physical keyboard before the hotkeys and key bindings (virtual keyboards never reach it, so no client can suspend the
machine). A press of `KEY_POWER` (evdev 116) does one thing:

- a display is off (DPMS): every display is turned on;
- else, within 3 s (monotonic) of the last suspend request: nothing, because that is the press that woke the device
  (the monotonic clock stands still during the suspend);
- else: logind's `Suspend(false)`, in a thread. The embedded shell locks the session before the sleep as it does for
  every suspend.

The release of a press it took is taken too. Waking the device from the suspend is the kernel's: the power button is a
wakeup source of the machine (ACPI, or the PMIC's power key on ARM).

## 5. Configuration

The options of HyperDE's patches and HyperWM's own are in
`hyperwm_config::values::hyperwm_values` (`hyperwm_config_values()`;
`all_config_values()` = the 404 base options then these 14), in the schema after
the keys of their section (descriptions start with `Option:` and have an
`Origin:` line), registered by the
configuration manager.
Readers use `ConfigValue<T>` with the name, as for the base options.

| Option | Type, default | Origin |
|---|---|---|
| `input:touchdevice:long_press_right_click` | bool, false | patch 0001 |
| `input:touchdevice:long_press_time` | int 100 to 5000, 500 | patch 0001 |
| `input:touchdevice:long_press_native_selection` | bool, true | patch 0007 |
| `gestures:bottom_swipe_touch` | bool, false | patch 0004 |
| `gestures:bottom_swipe_touch_zone` | int 1 to 500, 32 | patch 0004 |
| `gestures:bottom_swipe_touch_fast_zone` | int 0 to 1000, 0 | patch 0004 |
| `gestures:bottom_swipe_touch_fast_time` | int 1 to 500, 30 | patch 0004 |
| `desktop:tablet_mode` | enum auto (0), on (1), off (2); auto | HyperWM (HyperDE's `tablet_mode`) |
| `desktop:auto_rotate` | enum off (0), tablet (1), always (2); off | HyperWM (HyperDE's `auto_rotate`, whose default `tablet` HyperDE ships) |
| `desktop:rotate_output` | string, "" | HyperWM (HyperDE's `rotate_output`) |
| `desktop:rotation_lock` | bool, false | HyperWM (HyperDE's rotation switch, inverted) |
| `desktop:workspaces_per_monitor` | int 0 to 100, 0 | HyperWM (HyperDE's `DESKS_PER_MONITOR` 10, which HyperDE ships) |
| `desktop:overview` | bool, true | HyperWM (docs/OVERVIEW.md) |
| `desktop:power_button` | enum auto (0), suspend (1), logind (2); auto | HyperWM (section 4.15) |

The defaults keep standalone HyperWM a plain window manager; HyperDE's shipped defaults
(fleet Picture and tools) set its values. The classic dispatcher of patch
0003, `cancellongpress`, is input-core's
(section 3.3). The `gestures` list keeps its fields; touchscreen gestures
bind through the built-in bindings of section 4.6.

## 6. HyperDE's patches

Each is implemented in the code it changes, with tests of its behaviour
(expected values from the patch's text).

| Patch | What | Code (unit) | Tests (unit) |
|---|---|---|---|
| 0001 touch long press right click | a resting finger right-clicks; the seat's touch cancel resets the touch focus and count | recognition: hypertk's `LongPress` configured from the options (input-gestures-tablets-ime); the right click `InputManager::on_touch_long_press` (input-core); `SeatManager::send_touch_cancel`'s reset (seat-pointer-devices) | input-core (the click, the cancel, the slop, second finger, lock, drag); seat-pointer-devices (the reset) |
| 0002 tablet mode switch binds | `switch:tablet-mode`, `switch:on:tablet-mode`, `switch:off:tablet-mode` | `KeybindManager::on_tablet_mode_switch` (keybinds), called from `new_switch` (input-core) | keybinds |
| 0003 long press cancel dispatcher | `cancellongpress` drops the waiting long press | `InputManager::cancel_touch_long_press` → `GestureRecognition::cancel_long_press`, the dispatcher and the action (input-core) | input-core |
| 0004 touch bottom swipe | the bottom edge swipe taken from the client and posted as `bottomswipe>>begin/move/end/cancel` | recognition: hypertk's `EdgeSwipe(Bottom)` with the zones (input-gestures-tablets-ime); the IPC events and the touch cancel `InputManager::touch_bottom_swipe_*` (input-core; posted through the socket2 sender, a FLEET(Picture and tools) stub until that fleet; the event texts come from a function the tests call) | input-core |
| 0005 text-input-v3 enable resets | any enable on an enabled text input is a reset | the condition in `text_input_v3.rs` (protocols-input) | input-gestures-tablets-ime (the relay deactivates and activates the IME) |
| 0006 hold pointer focus without keyboard focus | the held pointer focus follows the pointer surface's mapped state | the unified mouse move (input-core) | input-core |
| 0007 long press native selection | programs mapping Chromium's `chrome_100_percent.pak` or Gecko's `libxul.so` keep the touch | the check whether a program answers long presses, before routing a long press (input-core, called by the recognition) | input-core (a fake `/proc` reader injected; no real process) |

## 7. Test plan

General rules as docs/SKELETON.md section 7, plus: input tests use simulated
devices only (hypertk-evdev's `SimDevice` with hyperwm-backend's fixture
sysfs tree and fake seat, `crates/backend/tests/common`), D-Bus services
(iio-sensor-proxy) are faked on a private dbus-daemon started and stopped
by PID, configuration tests use private `HYPERDE_CONFIG_DIR`, `XDG_CONFIG_HOME` and `XDG_RUNTIME_DIR` directories under
the target dir (dconf tests did before fleet 4), Wayland tests run an in-process server with
hyperwm-test-client clients over socketpairs, files go under
`env!("CARGO_TARGET_TMPDIR")`. Test targets are named after the area
they cover in `crates/compositor/tests/`.

| Unit | Test targets | Tests (at least) |
|---|---|---|
| window | `floating_offset.rs`, `window_backend.rs`, `window_fullscreen_policy.rs`, `window_group_membership.rs`, `window_metadata.rs`; `dmabuf_feedback.rs`' scanout case | window lifecycle through xdg-shell (create, map, commit, unmap, destroy), presentation, effects, swallowing, state tracker, the Wayland backend's requests |
| views | `focusable.rs` | wl_surface assign and damage, subsurface and popup trees (counts, `at`, extents), layer surface map/unmap/commit with layer-shell clients, groups, lock-screen view, the base traits |
| rules | `bool_match_engine.rs`, `int_match_engine.rs`, `regex_match_engine.rs`, `tag_match_engine.rs` | rule parsing from the configuration lists, the engine, window and layer rule application, effect containers, overridable vars, the multi animated variable |
| desktop-state | `reserved.rs`, `fading_out_state.rs` | focus state, hit testing and queries, window state, float state, fadeouts, history trackers |
| workspaces | `query.rs`, `workspace_filter.rs`, `monitor_position_controller.rs`, `monitor_query_core.rs`, `workspace_lifecycle_policy.rs`; `misc_functions.rs`' special workspace case | workspaces (regular, special, rename, change id), filters and statements, the resolver, placement, the monitor state |
| layout-core-tiled | the layout targets | layout manager, spaces, targets, drag controller, algorithm matcher, dwindle, master, monocle (expected geometries from the algorithms' source) |
| layout-scrolling-floating | the layout targets | scrolling (tape, columns, fullscreen handler), default floating |
| outputs | `damage_ring.rs`, `monitor_zoom.rs`, `work_buffer_pool.rs` | monitors on the headless backend and hyperwm-drm-mock (connect, rules, modes, scale, transform, DPMS, mirrors, frame scheduler, commit coordinator) |
| keybinds | `bind.rs`, `input_state.rs`, `match_resolver.rs`, `registry.rs`, `resolver.rs` | key, mouse, axis and switch binds, submaps, long press and repeat, patch 0002, hotkeys |
| input-core | `pointer_constraint_state.rs` | mouse motion and focus, buttons and held focus (patch 0006), axis, keyboard keys and modifiers through the seat, touch through the seat and the recognition, input offered to the shell (with a test shell), constraints, idle inhibitors, EIS, patches 0001, 0003, 0004, 0007 |
| input-gestures-tablets-ime | the gesture, tablet and text input targets | the recognition and routing (shell takes, binding, nobody, inhibited, locked), every gesture action, the workspace swipe on touchpad and touchscreen, tablets, text input v1/v3 and the IME relay (patch 0005) |
| seat-pointer-devices | `cursor_geometry.rs`, `pointer_transformer.rs`, `keyboard_event_handler_stack.rs`; `compositor.rs`' pointer case | seat focus, serials, grabs, selections, devices, keymaps, pointer manager, cursor themes and shapes, XCursor manager |
| session-managers | `rotating_player_thread.rs` | fullscreen controller and handler, permissions, session lock (client and shell), ANR (with the test dialog of hyperwm-test-dialog), tokens, the bell event, tablet mode, rotation on a fake iio-sensor-proxy, workspaces per monitor |
| protocols-input | `compositor.rs`' input-method popup case | each protocol with in-process clients (binds, requests, events, errors) |
| protocols-output | `color_management.rs` (exists for helpers; the protocol's cases join it or `color_management_protocol.rs`); `output.rs`' xdg-output and output-power cases and `dmabuf.rs`' wl_drm case | each protocol with in-process clients; DRM lease on hyperwm-drm-mock |
| protocols-desktop | `output.rs`' session lock case | each protocol with in-process clients |
| embed-desktop | `embed_desktop.rs` | snapshot and events of windows, workspaces, monitors and layers; input offered first and consumed; gestures taken and declined; shell focus targets; lock by the shell; idle; tablet mode; the bell sound event |

Test targets of other fleets: the workspace capture session and source tests
and the render tests except the monitor zoom and work buffer pool tests
(fleet Picture and tools).

## 8. Changes outside the compositor

- **hyperwm-embed** (additions only; contract 1.2): `GestureEvent` fields
  `id`, `origin`, `offset`, `direction`, `navigation` (filled with empty
  values by `GestureEvent::new`); `gesture::GestureDirection`,
  `gesture::NavigationInfo`, `gesture::NavigationPhase`; module `bell` with
  `BellSound`; `Event::BellSound`; `CONTRACT_VERSION` 1.2; the gesture
  module's documentation of the offer at the begin. Test:
  `crates/embed/tests/contract.rs` (`contract_version_rule` updated,
  `contract_1_2_additions`).
- **hyperwm-config**: `values::hyperwm_values` (section 5); the schema
  generator included it (`schema_keys()`, the description label, the
  `Origin` line, the header text) and regenerated
  `data/org.hyperde.hyperwm.gschema.xml` (419 + 12 keys; the generator and the
  schema are gone since fleet 4, and the options are the catalogue of `hyperwm.lua`, docs/CONFIG.md); tests: `tests/schema.rs` counted the extras,
  `tests/hyperwm_values.rs` checks them against the patches.
- **hyperwm-compositor's shared code**: `config/config_manager.rs` and
  `config/manager.rs` register `all_config_values()`;
  `config_actions.rs` calls `assign_to_space(&space, None)`;
  `tests/protocol_core.rs`' test keyboard implements `IHID` and the new
  required methods of `IKeyboard`.
- **Dependencies**: hyperwm-compositor depends on hypertk-gestures
  (read-only path, no `toolkit` feature) and hypertk-libinput (the libinput
  device of a mouse), and on the workspace crates hyperwm-xkb (keymaps),
  hyperwm-eis (the input capture's EIS server) and hyperwm-xcursor (cursor
  themes). Registry crates added: `regex` 1 (1.13.2 with regex-automata,
  regex-syntax and aho-corasick; MIT OR Apache-2.0; window and layer rules,
  permissions, swallowing, in place of RE2) and `zbus` 5 as a normal
  dependency (`default-features = false`, `async-io` and `blocking-api`;
  iio-sensor-proxy for the rotation). The license gate passes.
- The frozen crates: wayland-server, scanner and xkb are unchanged;
  hyperwm-utils gained `Global::try_pin_if_alive` (additive, with a test in
  `tests/memory_idioms.rs`), and HyperTK still builds against them.

## 9. Exclusions (as built)

Each keeps a comment or a `// FLEET(<fleet>):` note:

- A scripted gesture action (the `dispatcher` action covers it; gestures
  bind dispatchers through the configuration); scripted behaviour came later
  with Lua (docs/SCRIPTING.md).
- A libcanberra bell (libcanberra is LGPL; section 4.11).
- Donation, version-keeper and welcome prompts.
- Fleet Picture and tools': X11Backend, XWaylandShell, XWaylandManager, the
  renderer and everything that draws (decorations, the software cursor's
  drawing, the screenshots' pixels, the error and debug overlays, the
  notifications' drawing), IPC and hyperctl (patch 0004's socket events go
  through the FLEET stub of `ipc::s2`), the capture protocols and
  screen sharing, the nested Wayland backend, the portal.
- Fleet Acceptance's compositor tester and packages.
- A plugin API (hyperwm-embed replaces it), tracy and execinfo
  backtraces.
- The trackpad gestures' own recognition (thresholds and matching):
  hypertk-gestures' recognisers and `Bindings` replace it (rule 17); the
  actions are written.
- Test targets of Picture and tools: the render tests except the monitor
  zoom and work buffer pool tests, and the workspace capture session and
  source tests; the 18 renderer cases of `dmabuf.rs` are `#[ignore]`d with
  their reasons.
