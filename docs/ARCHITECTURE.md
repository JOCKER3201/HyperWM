# Desktop architecture: HyperDE, hyper-shell, HyperWM and HyperTK

Decided on 2026-12-25. The desktop follows GNOME's division of roles. MAP.md sections 2, 7 and 8 follow this
document.

## 1. Roles

| Component | Role | GNOME counterpart |
|---|---|---|
| HyperDE (`hyperde`) | the session manager | gnome-session |
| hyper-shell (`hyper-shell`) | the desktop shell, one process with the compositor | gnome-shell |
| HyperWM (`hyperwm-compositor` library, `hyperwm` binary) | the compositor: a library the shell embeds, and a window manager of its own | libmutter and mutter |
| HyperTK | the UI toolkit and the shell's services; also the input stack and gesture recognition | St and Clutter, with mutter's input handling |

## 2. HyperWM

One codebase runs two ways:

- **Standalone**, the `hyperwm` binary: a complete window manager. Layer-shell clients provide any bar or
  shell, hyperctl and the IPC sockets work, and the configuration lives in Lua files (docs/CONFIG.md). The compositor's
  tests check this mode.
- **Embedded**, the `hyperwm-compositor` library linked into `hyper-shell`: the same compositor with the shell
  registered through the embedding interface. Everything the standalone mode offers keeps working (layer-shell, the IPC
  sockets, hyperctl), so third-party clients and scripts run on both.

hyper-shell itself runs only embedded (owner's decision, 2026-12-28): there is no client variant of the shell any more.
What that variant got from the IPC sockets or by writing the compositor's settings, the embedded shell gets from the embedding interface
(contract 1.6, below); layer-shell and the IPC stay for other clients, such as docks, panels and scripts.

The embedding interface is a crate of its own, `hyperwm-embed`, with types and traits only, so that HyperTK's side can
be built against it before the compositor implements it. It offers what a plugin API offers (event
callbacks that can cancel, dispatchers, render-stage hooks, window decorations) without dlopen, a binary plugin ABI or function
hooking: the shell is linked in, never loaded. It covers what the shell needs, as HyperTK lists it from what its client backend
uses:

- registration: the shell registers with a snapshot of the current state (windows, workspaces, monitors, focus, lock)
  and gets the same snapshot when it registers again after a restart;
- events: windows, workspaces, monitors, layers, focus, configuration reloads and keybinds, from the event bus (B8);
- dispatchers: the shell calls HyperWM's dispatchers (the classic syntax) and registers its own;
- outputs: mode, fractional scale, transform, physical size, colour description and HDR metadata; reserved areas (the
  shell's exclusive zones, which windows keep clear of) and the exclusive zones of other layer clients; gamma ramps and
  CTM (night light, screen effects); display power;
- the scene: the shell's elements on each output, placed relative to the windows: under them (the desktop), over them
  (the panel and the frame), the whole shell raised over them, and an overlay (the shade, the lock screen). The shell
  owns this order; no layer rules are involved;
- rendering: one Vulkan device for the compositor and the shell. The shell draws into images the compositor composites
  in its render pass. Each image carries its format, colour description (sRGB, or PQ for an HDR wallpaper) and damage;
  synchronisation on the shared device uses timeline semaphores or a queue order the contract states; the frame clock
  of each output gives presentation timestamps (animations, video pacing);
- windows: app id, title, PID, workspace, monitor, geometry, states (fullscreen, maximized, minimized, urgent) and
  focus order; window textures with size, format, synchronisation and an update notification, readable directly for
  the overview and thumbnails, with no screencopy;
- window effects: hooks that animate windows (transform, opacity, clip) on map, unmap, minimize, fullscreen and
  workspace switches, as mutter's MetaPlugin does;
- input: pointer, touch, tablet, keyboard and gesture events reach the shell before clients, and the shell may consume
  them; the keymap and modifier state come through hyperwm-xkb. One recogniser, HyperTK's gesture crate, runs in the
  compositor; its gestures go to the shell first, then to the gesture bindings. Shell elements take keyboard
  focus (text fields), set the cursor shape over them and grab input for popups, which a click outside dismisses;
- text input: the focused text-input client's content type, surrounding text and cursor rectangle, to show and place
  the on-screen keyboard (a shell element), and committing text and preedit to that client;
- clipboard: reading and setting the selection, and its change events;
- idle: notifications after timeouts, and the active inhibitors (the clients' and the shell's own);
- tablet mode and orientation: the state, its events and the rotation lock setting;
- the session lock, in process: while locked, only the shell's lock elements are drawn or receive input. If the shell
  is gone while locked, the compositor draws its own locked screen, the lock-dead screen;
- isolation: every call into the shell runs under `catch_unwind`. A panic drops the shell's elements and restarts the
  shell's part, while clients keep running and the lock state survives. In GNOME a crash of the shell ends the Wayland
  session with all its windows; this is what the isolation prevents. Panics unwind in every profile, no global state
  is left that cannot be reset, Vulkan objects are released on drop, and a test injects a panic and checks the restart
  and that the lock holds.

While HyperTK builds its embedded backend, `hyperwm-embed` changes only by additions.

The renderer as built (fleet Picture and tools, 2026-12-28; docs/PICTURE.md has the layout, the contracts and the
deviations):

- It lives in `crates/compositor/src/render` (a crate of its own would form a cycle with the compositor's types) and
  is Vulkan only: `Renderer` holds its backend as `Up<dyn IRendererImpl>`, `VkRenderer` is the Vulkan
  implementation (`RendererType::Vk`) and `VulkanImpl` (`G_VULKAN`) draws
  on hyperwm-vulkan's device for the backend's render node: the same device and queue the embedded shell
  uses. The pass system, its elements, decorations, the window transformers, the blur providers, damage, the overlays
  (debug, error bar, notifications, the lock-dead screen), the cursor's drawing and colour management with HDR are
  described in docs/PICTURE.md; there is no EGL, GL state cache, uniform setters or run-time shader
  preprocessing.
- Shaders: the GLSL in `crates/compositor/shaders/glsl` and compiled by `cargo xtask shaders` with
  naga 30.0.1 into 81 committed SPIR-V modules (one per fragment shader and compile-time variant: the eight colour
  management levels and MIRROR; everything else is a runtime flag of one uniform pipeline layout). The user's screen
  shader (`decoration:screen_shader`, GLSL ES) is compiled at run time with naga after an adapter maps its loose
  uniforms onto one std140 block; no glslang.
- Text is drawn with hypertk-text and images decoded with hypertk-image (no cairo or pango).
  No wallpaper or lock-dead images are shipped; the default background is `misc:background_color`.
- The embedded shell's elements are Custom pass elements at the scene's places (Desktop over the compositor's
  background and under the `background` layer surfaces, Panel over the `top` surfaces, Raised over every window,
  Overlay over everything but the cursor; only the lock elements while locked); its images are imported as external
  images with an image barrier at their first use in each recording, window textures are the windows' own textures,
  and window transforms are transformers in the same list as wobble and motion blur.
- Screen capture: managers/screenshare with screencopy, hyperwm-toplevel-export, ext-image-capture-source and
  ext-image-copy-capture, copies at the output's commit; kiosk outputs and the kiosk window are never offered.
The window overview is HyperWM's own (owner's decision, 2026-12-27; docs/OVERVIEW.md): HyperWM draws it with the live
windows, as KWin's Overview and niri's overview are parts of their compositors, and it works without a shell too. It
began as hyper-shell's recents (desks as tiles in a carousel); since the owner's redesign (fleet Overview 2) the desks
are rows stacked vertically over the wallpaper and a desk's windows a horizontal row of covers, and the bottom-edge
swipe flies the running desk's windows to their covers. The shell styles it per output, hands it its wallpaper as a
scene element with the role `Wallpaper` (`OverviewBackground` stays in the contract but nothing uses it), says when its
overlays are open and acts on the overview's and navigation's events (contract 1.3). The window textures and window
transforms of the list above stay for the shell's other uses (thumbnails, window effects).

The overview as built (fleet Overview, 2026-12-27, redesigned by the fleet Overview 2 the same day; docs/OVERVIEW.md
sections 12 and 14 have the details):

- `crates/overview` (`hyperwm-overview`, Apache-2.0; the parts that stay port hyper-shell's code, the rows, covers,
  flights, menu, wheel and projective transform are HyperWM's own) is plain logic with no compositor types: the desk
  model, the rows and covers (the selected window facing the viewer in the middle, the others turned towards it on both
  sides with a perspective), springs (`hypertk-anim`), the windows' flights from their places to their covers, one
  state machine per output (`Overview`, driven by `Overviews` with a shared desk store), the selection of a row and its
  window, pointer and touch input (axis lock, long press, carrying to another row), two wheel axes (desks and windows),
  the key map, the window menu ("Move to desktop" without following) and the close button, the window side of
  navigation (outcomes from hypertk-gestures' `NavigationState`) and the scene builder. Every entry point takes the
  time; the output is effects (`Action`s on the desktop, `Notice`s for the shell) and a `Scene` per output and frame:
  groups with projective 3×3 transforms, opacity and rounded clips in local coordinates, fills, borders, shadows, live
  window surfaces, images, symbols and text runs, in output-local logical coordinates, with no background of its own
  (the dimming and the rows lie over the wallpaper, which stays in the work area).
- `crates/compositor/src/overview/` (BSD-3-Clause) is the glue: `G_OVERVIEW_MANAGER` (created after HyperWM's managers)
  builds the model from the desktop (work areas, workspaces, windows in client order with focus history and buffer
  sizes, the window order of the layouts that have one through `ITiledAlgorithm::window_order` (scrolling's columns,
  monocle's cycle), decoration options, workspace rules, the shell's output styles and overlay flags), ticks on the
  event loop,
  runs the actions as direct calls on the desktop model and sends the notices as `Event::Overview` and
  `Event::Navigation`. In the input path the overview comes after the session lock and before the shell's elements;
  while open it holds the keyboard (keys and scrolls arrive with the keyboards' modifiers) and hands it back 120 ms
  after it is gone. A move from the window menu is `movetoworkspacesilent`'s path, a new desk's workspace is made on
  the window's monitor, and neither the focused monitor nor the focused workspace changes. The bottom-edge swipe drives
  the windows' flights through the recogniser HyperWM already runs; the `overview` dispatcher (`toggle`, `open`, `close`) serves binds,
  gesture bindings, `hyperctl dispatch` and `Host::dispatch`; `desktop:overview` turns it off. The theme comes from the
  shell's settings (the shell's push, section 2 contract 1.10, or `hyper-shell.lua`) through `hypertk-color`, text measurement from `hypertk-text`, app names and icons from
  `hypertk-svc-desktop` and `hypertk-image`.
- The drawing is the fleet Picture and tools' pass element (`render/pass/overview_pass_element.rs`, built 2026-12-28),
  which draws the scene in that output's work area over the wallpaper it keeps there (`render::background_policy`:
  the shell's `Wallpaper` elements, in standalone HyperWM the output's `background` layer surfaces; the rest of the
  Desktop layer, the `bottom` layer and the workspace are not drawn there while the overview shows), draws a turned
  cover into a work buffer in its own coordinates and maps it with a fine mesh, so that its texture is sampled
  perspective-correctly and its corners stay round under the projection, and blurs under the dimming while
  `decoration:blur:enabled` is on (docs/PICTURE.md section 9).

The owner's redesign (docs/OVERVIEW.md section 13), built by the fleet Overview 2 on 2026-12-27 except the drawing:
- one background, the wallpaper itself: a still image or a video, with HDR either way (both wallpaper managers stay,
  with a switch; HyperTK's side, section 13.4);
- desks as rows stacked vertically, a desk's windows as a horizontal row of covers;
- the wheel and Up and Down for desks, Left and Right (and a horizontal wheel or Shift with the wheel) for windows;
- a window menu with "Move to desktop" that leaves the focus on the current desk, and a close button (a close
  request, never a kill).

The desk model, the phases, the glue and the gesture stayed; the carousel's layout, the live tile, the tiles, the old
keys and scene were replaced, and the scene gained a projective transform for the covers.

Kiosk outputs are HyperWM's own as well (owner's decision, 2026-12-27; docs/KIOSK.md). An output marked `kiosk` in its
monitor rule is cut off from the desktop: no desktop workspace, no cursor, no overview, not in the shell's output list,
and its `wl_output` is hidden from other clients. It shows one window of a program started there through its own socket
(`hyperwm kiosk run`, a GUI of HyperTK's, or `kiosk_exec`). That program's dialogs, and any second window, open on the
focused monitor's current workspace without taking the focus. Built by the fleet Picture and tools on 2026-12-28
(`crates/compositor/src/kiosk/`, docs/KIOSK.md section 7).

Home is HyperWM's as well (owner's decisions, 2026-12-28; docs/HOME.md): going home sends the windows under the desktop
with the window close animation (`windowsOut`) instead of the shell raising its desktop over them, and they come back
with the window open animation (`windowsIn`). The desktop (the shell's wallpaper and icons on the Desktop layer, or the
`background` and `bottom` layer surfaces in standalone HyperWM) stays at the bottom. Proposed, and built that way by
the fleet Picture and tools on 2026-12-28 (`crates/compositor/src/home/`, docs/HOME.md section 0): HyperWM stops
drawing the hidden windows once the close animation has ended, gives them no input and marks them `suspended`, tells
the shell with `Event::Home` and `OutputInfo::home` (contract 1.4), and lists them as minimized in
wlr-foreign-toplevel; the `home` dispatcher (`toggle`, `show`, `hide`) serves the shell's home button and "show
desktop".

Background apps (owner's decisions, 2026-12-28; docs/BACKGROUND.md): an app that is no longer in the overview keeps
running until the user stops it in the settings or the computer is turned off; when the system has to stop one, it comes
back where it was; a list in the settings names apps that are never stopped; the overview's close button sends the
window to the background (hidden as under home) instead of closing it; all of this applies only to apps that are
not visible in the overview. Every app follows macOS's model (napped, memory paged out, not frozen by default); like
macOS's automatic termination, the system stops on its own only apps built with HyperTK, whose state is saved, and
brings them back. Memory pressure is handled in layers so that the kernel's OOM killer practically never acts, and a
dialog asks the user before any app that is not built with HyperTK is closed automatically. zram is a hard dependency
of HyperDE with its settings in ours; without zram the close button closes windows as usual. Proposed, not decided:
- HyperDE starts apps in cgroups of their own, naps background apps with lower CPU and I/O weights and a CPU cap as
  macOS's App Nap (sparing those that play media or hold a session), and reclaims background memory into zram;
- `memory.low` protects the apps in front and the session, `memory.high` caps the background, and the background's
  `oom_score_adj` is raised;
- a HyperTK app's state is saved when it leaves for the background (as Android saves it when an activity stops), so
  HyperDE can stop it at a memory-pressure threshold without loss;
- freezing HyperTK background apps (cgroup v2 freezer) is an option, "Freeze background apps", off by default.
HyperWM's and HyperDE's parts were built by the fleet Picture and tools on 2026-12-28, the zram service and its
privileged helper included (docs/BACKGROUND.md section 0 lists the as-built choices): HyperWM's background action and
hidden state in `crates/compositor/src/home/` (the switch is the socket1 request `background on|off`, which only the
compositor's own process or an ancestor, HyperDE, may send; the socket2 events `backgroundwindow` and
`backgroundthaw`; `WindowInfo::background` of contract 1.5), and HyperDE's `apps` and `zram` modules with the
`hyperde-zram` binary.

Where it lives (done in Skeleton):

- The contract: `crates/embed` (crate `hyperwm-embed`, types and traits only, `CONTRACT_VERSION` 1.9; `Shell`,
  `Host`, `Registration`, `RestartPolicy` and the value types; docs/SKELETON.md section 4.11). The compositor's side is
  `crates/compositor/src/embed/` (registration, host, events, isolation); the embedding binary starts the compositor
  with `hyperwm_compositor::main::main(args, Some(shell_factory))`. Its tests are `crates/embed/tests/contract.rs` and
  `crates/compositor/tests/{embed,embed_isolation}.rs`.
- Contract 1.2 (fleet Desktop, 2026-12-26/27; additions only, 1.0 and 1.1 shells are still served):
  `gesture::GestureEvent` gains `id` (u64), `origin`, `offset`, `direction` (`Option<GestureDirection>`) and
  `navigation` (`Option<NavigationInfo>`), which `GestureEvent::new` fills empty; new `#[non_exhaustive]` types
  `gesture::GestureDirection` (Left, Right, Up, Down, PinchIn, PinchOut), `gesture::NavigationInfo` (mirrors
  hypertk-gestures' `NavigationState`: offset, velocity, height above the edge, along the edge, paused, ever paused,
  samples, phase, overview shown) and `gesture::NavigationPhase` (AlongEdge, Short, Resting, Slow, Quick); a module
  `bell` with `BellSound` (`Default`, `File(PathBuf)`) and the variant `Event::BellSound`; the gesture module documents
  that the shell is offered a gesture at its begin only (`Consume` takes the whole gesture, `Pass` declines). Test:
  `crates/embed/tests/contract.rs` (`contract_version_rule`, `contract_1_2_additions`). The compositor overrides
  all 48 `Host` methods (`crates/compositor/src/embed/host.rs`); only `schedule_frame`, `watch_window_texture`,
  `set_window_transform` and `finish_effect` answered `NotSupported` until Picture and tools (served since), and
  `set_gamma` and `set_ctm` when the output cannot do it. Nothing else was added to the contract in Desktop.
- Contract 1.3 (by hand, 2026-12-27, for the overview; additions only): `scene::ElementRole` (`Plain`, `Wallpaper`,
  `OverviewBackground`) and `scene::Element::role`; module `overview` with `OutputStyle` (`px_per_dp`,
  `frame_radius`, `touch_first`), `OverviewState` (`Opened`, `Closed { launched }`) and `NavigationOutcome` (`Home`,
  `Overview`, `Previous`, `Next`); `Host::set_output_style` and `Host::set_shell_overlay`; `Event::Overview` and
  `Event::Navigation` (docs/OVERVIEW.md section 7). The fleet Overview added nothing to the contract.
- Contract 1.4 (by hand, 2026-12-28, for home; additions only): module `home` with `HomeState` (`Entering`,
  `Entered`, `Leaving`, `Left`), `Event::Home` and `OutputInfo::home`; `NavigationOutcome::Home` now asks HyperWM to send
  the windows under the desktop instead of the shell raising its home screen (docs/HOME.md section 4). The compositor
  emits them since the fleet Picture and tools.
- Contract 1.5 (fleet Picture and tools' architect, 2026-12-28; additions only, 1.0 to 1.4 shells are still served):
  `WindowInfo::background` (docs/BACKGROUND.md section 4); the module `event_loop` with `FdInterest`, `FdReadiness`,
  `FdCallback` and `TimerCallback`, the ids `FdWatchId` and `TimerId`, and the host methods `watch_fd`,
  `update_fd_watch`, `unwatch_fd`, `add_timer` and `remove_timer`, which default to `NotSupported` (the shell's event
  sources on the compositor's loop: callbacks under `catch_unwind`, never during another call into the shell, gone
  with the shell object); the corrected documentation of `Event::Screencast::kind` (the screenshare type, 1
  to 4). Test: `contract_1_5_additions`. The compositor serves all 55 `Host` methods;
  only `set_gamma` and `set_ctm` answer `NotSupported` when the output cannot do it.
- Contract 1.6 (2026-12-28, for the shell that runs embedded only: what its client variant got over IPC or by writing
  the compositor's settings; additions only, 1.0 to 1.5 shells are still served): the module `options` with `OptionValue` (`Int`, `Float`,
  `Bool`, `String`, `Vec2`, `Color`, `Gradient`, `Gaps`, `Text` for other types), `Rgba` (0 to 1 per channel,
  `from_argb`, `to_argb`), `Gradient` (`colors`, `angle` in radians) and `Gaps` (top, right, bottom, left in logical
  pixels, the type of the gap options and workspace rules); `output::OutputOverrides` (`layout`, `gaps_in`,
  `gaps_out`, all optional; `new`, `is_empty`); `workspace::WorkspaceRuleInfo` (selector, monitor, enabled, default,
  persistent, layout and its options, gaps in, out and floating, border size, border, rounding, decorate, shadow,
  default name, on-created-empty command, animation style); and the host methods `set_output_overrides(output,
  Option<OutputOverrides>)`, `option(name) -> Option<OptionValue>` and `workspace_rules() -> Vec<WorkspaceRuleInfo>`,
  which default to `NotSupported` or empty values. The overrides are transient: never written to a file, gone with the
  shell object and with the output, and for that output's workspaces they win over the workspace rules and the options
  (the compositor keeps them as partial rules per monitor in the workspace rule manager and merges them after every
  rule; `crates/compositor/src/embed/settings.rs`). They follow the output: a workspace moved onto or off it (or a
  special workspace opened on it) takes its new layout and gaps at once. `option` reads the effective value as the IPC request `getoption`
  does (the configuration files and run-time changes included) and tells colour options from integers by the option's type; `workspace_rules`
  lists what `j/workspacerules` lists, plus `layout`, its options, `float_gaps` and the animation style. The
  documentation now says that `Event::ConfigReloaded` (unchanged) follows every configuration reload and that home
  needs nothing new: the `home` dispatcher through `Host::dispatch`, `Event::Home` and `OutputInfo::home` (1.4). Tests:
  `contract_1_6_additions` (the "newer" version is 1.7) and `crates/compositor/tests/embed_contract_1_6.rs`. The
  compositor serves all 58 `Host` methods.
- Contract 1.7 (2026-12-29, round r1, for the first real logins, where clicks never reached application windows;
  additions only, 1.0 to 1.6 shells are still served): the host method `input_layer_at(position) ->
  Option<SceneLayer>`, the lowest layer of the shell's scene whose elements take input at a position by the
  compositor's own placement (`None` where the compositor's overview takes it, `Desktop` while the session is locked);
  its default body answers `Some(Desktop)`. The `input` module documents that the shell keeps input only over its
  elements on that layer or above it, so a press over a window that covers the desktop reaches the window. The
  compositor's side is `crates/compositor/src/embed/input_layer.rs` (docs/DESKTOP.md sections 4.4 and 4.12). Tests:
  `contract_1_7_additions` and `crates/compositor/tests/embed_input_layer.rs`. The compositor serves all 59 `Host`
  methods.
- Contract 1.8 (2026-12-29, round r3, for the focus and monitor problems of the real session; additions only, 1.0 to
  1.7 shells are still served): `input::KeyboardFocusMode` (`Exclusive`, the meaning of `set_keyboard_focus`, or
  `OnDemand`), the host method `set_keyboard_focus_mode(element, mode)` (its default body calls
  `set_keyboard_focus`) and `Event::KeyboardFocusLost(element)`, sent when a client takes the keyboard from an element
  that held it on demand (a click on its window, a focus change of the compositor). The `input` module documents that
  key presses and scrolling reach the shell after the compositor's hotkeys and key bindings, as clients get them.
  Tests: `contract_1_8_additions`; `crates/compositor/tests/embed_input_layer.rs` and `embed_input_path.rs`. The
  compositor serves all 60 `Host` methods.
- Contract 1.9 (2026-12-29, round r5, because the on-screen keyboard could type only into text-input-v3 fields;
  additions only, 1.0 to 1.8 shells are still served): `keyboard::HeldModifiers` and the host methods
  `virtual_keyboard_type(text)` and `virtual_keyboard_key(keysym, modifiers)`: keys of a keyboard device of the
  compositor's own whose keymap holds the typed keysyms, past the hotkeys and key bindings, to the shell while it holds
  the keyboard or else to the focused client, sent after the running call into the shell returns (docs/DESKTOP.md
  section 4.12). Tests: `contract_1_9_additions`; `crates/compositor/tests/embed_desktop.rs`. The compositor serves
  all 62 `Host` methods.
- Contract 1.10 (2026-12-29, fleet 4, the settings in Lua files; additions only, 1.0 to 1.9 shells are still served):
  the module `overview` gains `ShellTheme` (`wallpaper`, `draw_wallpaper`, `seed_color`, `dark_mode`, `color_scheme`,
  `theme_source`, `theme_wallpaper` from the shell's state file, and `icon_theme`; a complete struct with `Default`, not
  `#[non_exhaustive]`, because its fields mirror names the settings files fix)
  and the host method `Host::set_shell_theme(theme) -> Result<(), HostError>`, which defaults to `NotSupported`. The
  shell evaluates `hyper-shell.lua` and its state file once, and hands the values over after it registers and at
  every change; while a shell is registered, the compositor evaluates no file of the shell for the overview's
  colours and app icons (docs/OVERVIEW.md section 6). Without a shell, or with a shell built before 1.10, the overview
  reads the keys itself, leniently. The documentation of `Host::option` and `Host::workspace_rules` now says that the
  values come from the Lua configuration files. Tests: `contract_1_10_additions`. The compositor serves all 63
  `Host` methods.
- The configuration: the 417 options of `hyperwm_config::values` are the keys of `hyperwm.config{...}` (docs/CONFIG.md
  has the generated key reference); the list-valued settings (monitors, devices, binds, curves, animations, gestures,
  window, layer and workspace rules, env, exec, permissions) are entries made by `hyperwm.bind{...}` and the other list
  functions. The layout is defined in `crates/config/src/schema/lists.rs` (`LIST_KEYS`) and described in
  docs/SKELETON.md section 4.8; their identities for the merge across files are `hyperwm_config::luaconf::list_specs()`.
  Until fleet 4 the options were the keys of the dconf schema `org.hyperde.hyperwm`; HyperTK's settings application
  now reads `values::all_config_values()` and `schema::lists::{ListKey, ListField, LIST_KEYS, list_key}`, and the
  compositor's reports of the request socket (`j/configsources`, `j/configfiles`), instead of dconf.

HyperWM also takes over from HyperDE's current script what mutter does in GNOME: tablet mode, automatic rotation (the
accelerometer comes from HyperTK's sensor service) and workspaces per monitor. As built in Desktop:
`managers/tablet_mode_manager.rs` (the tablet mode switch and `desktop:tablet_mode`), `managers/rotation_manager.rs`
(the accelerometer read from iio-sensor-proxy's documented D-Bus interface `net.hadess.SensorProxy` on the system bus
through zbus, as HyperDE's script does, since HyperTK has no sensor service HyperWM could call in process yet;
`desktop:auto_rotate`, `desktop:rotate_output`, `desktop:rotation_lock`) and `managers/per_monitor_workspaces.rs`
(`desktop:workspaces_per_monitor`); the shell sees them as hyperwm-embed's `TabletModeState`.

HyperWM recognises no gestures itself. It takes input devices and gesture events from HyperTK (section 4) and maps them
to the gesture configuration and dispatchers, and to the touch behaviour of HyperDE's patches: a long press as a
right click with its cancel dispatcher, and the bottom-edge swipe.

Input and gestures as built (fleet Desktop; docs/DESKTOP.md sections 4.4, 4.6, 4.9 and 4.12 have the details):

- Devices: hyperwm-backend reads the session's devices through `hypertk-libinput` (its udev seat on
  `hypertk-uevent`; the tests use `hypertk-evdev`'s `SimDevice` with fixture sysfs trees and a fake seat). The input
  manager wraps them as devices (mouse, keyboard, touch device, switch, tablet, pad and tool, virtual
  keyboard and pointer) and configures them through hypertk-libinput's device API; keymaps and keyboard state are
  hyperwm-xkb's.
- The path of an event: the backend's device; for touch, the device's `TouchscreenRecognizer` first, before the event
  bus, so every touchscreen gesture is global; the cancellable event-bus event (`input.mouse.*`,
  `input.keyboard.key`, `input.touch.*`, `input.tablet.*`, `gesture.swipe.*`, `gesture.pinch.*`), where the embedded
  shell is offered the event before anyone else (`crates/compositor/src/embed/input.rs`; `Consume` cancels it, and a
  press and its release stay paired); touchpad gesture events then go to the seat-wide `TouchpadRecognizer` instead of
  CTrackpadGestures' threshold code; then key bindings and hotkeys; then the seat, that is the clients.
- Shell elements are focus targets: the input manager asks `embed::input::shell_element_at` before its own surface
  search for the pointer, touch and tablet tools; while a shell element holds the keyboard focus no client has it;
  the shell's popup grabs keep pointer events (relative motion included) from clients; over an element the cursor is
  the shell's.
- Gestures: `G_GESTURE_RECOGNITION` (`managers/input/gesture_recognition.rs`) owns the recognisers and their deadline
  timer; `G_TRACKPAD_GESTURES` owns hypertk-gestures' `Router` with its `Bindings`. The `gestures` list becomes
  bindings (the `dispatcher` action replaces scripted functions); built-in bindings are the touchscreen edge swipes of
  `gestures:workspace_swipe_touch`, the bottom-edge swipe (patch 0004) and the long press (patches 0001 and 0007).
  Every recognised begin goes to `Router::route` with `embed::gestures::ShellGestureConsumer`: the shell is offered
  it first (`Shell::input` with a 1.2 `GestureEvent`), then the binding's action runs (workspace swipe, special
  workspace, close, move, resize, float, fullscreen, cursor zoom, scroll move, dispatcher, unset), fed the libinput
  event of each step; with no owner, touchpad gestures reach the focused client through pointer-gestures
  (held events are replayed). Touch points a touchscreen gesture takes are cancelled for the client.
- The session lock: while locked only the lock surfaces of a client's lock and the shell's lock elements receive
  input; locking releases an input capture, cancels a client's touch sequence, takes tablet tools from clients and
  moves the pointer off them; while a client holds the lock the shell is offered no input.
- HyperTK's crates are used as they are; nothing in HyperTK was changed for Desktop.

## 3. hyper-shell

- One process with the compositor: the `hyper-shell` binary links `hyperwm-compositor`, HyperTK and the shell, and is
  the session's compositor.
- It draws in the compositor's scene through `hyperwm-embed`, with HyperTK's embedded backend, instead of layer-shell
  windows. It talks to the compositor in process instead of through the IPC sockets and the Wayland protocols its
  former client variant used (toplevels, capture, outputs, gamma, idle, lock).
- It owns the idle policy (dimming, locking, display power, suspend) and the lock screen, as gnome-shell does together
  with gnome-settings-daemon's power plugin.
- Its code stays in hyper-shell-rust. The port's UI, logic, services and settings stay as they are; only the layer that
  makes windows and receives input moves to the embedded backend. The exception is the overview: once embedded, the
  shell drops its recents and the window side of its gesture navigation, which HyperWM draws (section 2,
  docs/OVERVIEW.md).
- The greeter, if it is confirmed: in GNOME the greeter is the shell itself in a greeter mode (GDM runs gnome-shell in
  its `gdm` session mode). HyperTK builds it that way, on its embedded backend, with a display manager daemon in place
  of greetd (GPL: ideas only).
- HyperTK builds the shell's new parts that touch the compositor (the session lock, the idle source and display power,
  the keyboard's text output, the wallpaper's surface and video frames, gesture input) behind interfaces without
  Wayland types, so that the embedded backend only adds its implementation.

## 4. HyperTK

- Two backends: the Wayland client backend, as now (for applications: settings, dialogs, screenshots; and the client
  core the nested Wayland backend uses), and the embedded backend inside HyperWM through `hyperwm-embed` (the
  compositor's Vulkan device, input straight from the compositor, services in process).
- The input stack: the libinput port (crates `evdev`, `libinput` and `uevent`, done in B1, B2 and B2b) moved from
  HyperWM into HyperTK on 2026-12-26 as `hypertk-evdev`, `hypertk-libinput` and `hypertk-uevent`, by hand after
  HyperTK's fleet 3 and before Desktop, with no fleet running in either repository. The crates keep HyperWM's
  BSD-3-Clause license. HyperWM's backend, drm-mock and compositor depend on them by path
  (`../../../hypertk/crates/...`), and they depend on HyperWM's `hyperwm-utils` only, so the crate graph across the
  two repositories stays acyclic. Their quirks install as `/usr/share/hypertk/libinput`, from the `hyperwm` package, since
  HyperWM is their only user (docs/PACKAGING.md).
  After the move HyperWM passed 2865 tests (89 ignored) and the three crates 1465 (36 ignored) in HyperTK, with
  clippy, the glibc check, rustfmt and both license gates clean.
- Gesture recognition, complete: touchpad gestures from libinput (swipe, pinch, hold) followed to their end with
  velocity, and touchscreen gestures (edge swipes, swipes with several fingers, pinch, long press with cancel), in a
  crate without UI shared by the embedded shell and the compositor, the standalone one too. It takes over
  hypertk-input's velocity tracker and gesture detectors (the Android ports), matches the touch behaviour of HyperDE's
  patches, and is done before Desktop, which takes its gestures from it.
- Ownership (owner's decision, 2026-12-26): HyperTK is responsible for input (keyboard, pointer, touch, touchpad,
  tablet, the on-screen keyboard's input method), for output as the shell sees it (screens: list, scale, rotation,
  DPMS, gamma) and for recognising every gesture (`hypertk-gestures`); the shell reads no devices and recognises no
  gestures itself. In the embedded backend the libinput events of the compositor's session reach HyperTK's
  recognition unfiltered, so every gesture is global. HyperTK's standalone build (`alone`, a Wayland client on
  another window manager) gets input only over its own surfaces, so that compositor forwards global gestures to
  it, and takes screens, windows and workspaces from standard protocols where the compositor has them.
- Vulkan: with one device for the compositor and the shell, one low-level crate serves both. Decided on 2026-12-26
  (owner), after comparing the two: `hyperwm-vulkan` stays. It gains what only `hypertk-vk` has and HyperTK uses
  (implicit-sync helpers for dmabufs, sync_file merging, the DRM syncobj capability check; HyperTK uses neither
  descriptor indexing nor buffer device addresses, so those requirements are dropped) and a way for the embedded
  shell to use the compositor's device without
  destroying it, preferably a clone of the compositor's `Context` in the same process, so that both sides share the
  queue's lock. HyperWM's side was added by hand on 2026-12-27, before Picture and tools: `implicit_sync` (export and
  import of a dmabuf's fences, also per plane on `Dmabuf` and `DmabufImport`), `sync::merge_sync_files`,
  `BinarySemaphore::try_export_sync_file`, `SyncobjSupport` and `DrmSyncobjTimeline::supported`, and
  `Context::find`, which gives the shell a clone of the context that created the device whose handle
  `Host::vulkan_device` names, with `Context::adopt` as the fallback that wraps the handles (`ExternalDevice`)
  without owning the device. At HyperTK's request it also took over the memory policy of HyperTK's fix of the
  shell's VRAM leak (render targets in 8 MiB blocks of their own, device blocks freed with their last resource,
  `Context::memory_stats`) and the dmabuf-feedback helpers of `DrmNode`. HyperTK's render, present, video,
  svc-wayland and hypertk crates move to it in HyperTK's fleet 4, which then removes `hypertk-vk`. The static-TLS workaround (PT_TLS
  alignment 0x80), which every binary that loads the NVIDIA driver on musl needs, `hyperwm` and `hyper-shell`
  included, stays once, in `hyperwm-vulkan`.

## 5. HyperDE

- A session manager only, as gnome-session; with docs/BACKGROUND.md it also launches apps into cgroups, applies the
  background policy and keeps the state store (proposed), while the zram service and its privileged helper are separate
  processes in its package. The display manager starts it from the session entry. It starts
  hyper-shell as its required component and waits for the Wayland socket, updates the D-Bus activation environment
  without systemd, starts the portals, the accessibility bus and the XDG autostart entries, supervises and restarts its
  helpers, offers logout, shutdown, reboot and inhibitors over D-Bus with the end-session dialog shown by the shell,
  and keeps `ctl`, the logs and the session's default configuration.
- Two session entries: HyperDE (the full desktop) and HyperWM (standalone, a plain window-manager session).
- Its code is a crate in this workspace (`hyperde`, with the binary `hyperde`; the root
  helper `hyperde-zram` is the crate `hyperde-zram`, which links no Lua), built by the fleet
  Picture and tools on 2026-12-28 by translating HyperDE's session script. As built (docs/PICTURE.md sections 4.17
  and 9):
  - `session`: service supervision (the script's state machine and restart policy), `ctl` over a Unix socket, logs,
    the activation environment without systemd, portals, the accessibility bus, XDG autostart,
    `org.hyperde.SessionManager` with its inhibitors and the compatibility interfaces, logind's power actions and the
    end-session dialog. The session's settings are `hyperde.lua` (docs/CONFIG.md section 11); its defaults are packaged
    Lua files in `<datadir>/HyperDE/defaults` (HyperDE's `hyperde/hyperwm.lua`, which replaces HyperWM's standalone
    defaults in a HyperDE session).
    Settings kept in dconf or in the old TOML files are not read (docs/CONFIG.md section 12).
    A crashed compositor is restarted while the services keep running; at the end the services stop in reverse order
    and the compositor last.
  - Two modes: HyperDE with the shell in the compositor's process, and standalone HyperWM (no shell, autostart,
    portals, accessibility bus, background apps or zram side).
  - `hyperwm`: HyperWM's sockets through `hyperwm-ctl` (requests `j/clients`, `background on|off`,
    `backgroundfreeze`; events `openwindow`, `closewindow`, `backgroundwindow`, `backgroundthaw`).
  - `apps`: `org.hyperde.Apps` and `org.hyperde.AppState`, leaf cgroups per app, napping, reclaim, protection, the
    stop policy, the state store, the optional freezer, the PipeWire watcher that spares apps playing media, and the
    power-off sequence (`Apps::begin_session_end`, then `Apps::terminate_remaining`).
  - `zram` and `hyperde-zram`: the privileged zram service with `org.hyperde.Memory1` on the system bus (polkit action
    `org.hyperde.memory.configure`; `ProtectProcesses` and `DelegateCgroup` for the caller's own user and process).
- The D-Bus interface between HyperDE and the shell (the end-session dialog and the inhibitors) is defined on this side
  by Skeleton's architect, before HyperTK moves the shell onto the embedded backend. HyperDE also answers the inhibitor
  interfaces applications already call; the architect lists which. Done: crate `hyperde-dbus` in `crates/hyperde-dbus` (SKELETON.md, section
  4.12; introspection XML in `crates/hyperde-dbus/data/`): `org.hyperde.SessionManager` and its inhibitor objects (HyperDE), `org.hyperde.Shell.EndSessionDialog` and
  `org.hyperde.Shell.ScreenShield` (the shell), and HyperDE answers `org.freedesktop.ScreenSaver`,
  `org.freedesktop.PowerManagement.Inhibit` and the inhibitor methods of `org.gnome.SessionManager`.

## 6. Order of the work

- Skeleton: the architect writes `hyperwm-embed` (the contract HyperTK builds against, covering section 2's list) and
  the D-Bus interface between HyperDE and the shell, with the event bus and the dispatcher hooks they need; the library
  and binary split stays as MAP.md section 2 plans it. Beside it, HyperTK builds the gesture crate, the idle policy,
  the lock, the keyboard and the video wallpaper behind interfaces without Wayland types, and ends before Desktop.
- Before Desktop: the input stack moved to HyperTK on 2026-12-26 (section 4).
- Desktop: input offered to the shell first, focus targets for shell elements, tablet mode, automatic rotation and
  workspaces per monitor, gestures from HyperTK.
- Overview (decided 2026-12-27, done the same day): HyperWM's overview without drawing (the logic, the model, input,
  gestures, the dispatcher; contract 1.3 was added by hand before it), beside HyperTK's fleet 4 (docs/OVERVIEW.md
  section 10).
- Overview 2 (decided 2026-12-27, done the same day): the overview's redesign without drawing (docs/OVERVIEW.md
  sections 13 and 14), before Picture and tools.
- Before HyperTK's fleet 4: contract 1.4 by hand (`Event::Home`, `OutputInfo::home`; docs/HOME.md section 4), done
  2026-12-28.
- Picture and tools (done 2026-12-28; MAP.md section 0): the renderer on the shared Vulkan device with the shell's
  elements in its render pass and window textures for the shell's thumbnails and effects, the overview's pass
  element, screen capture and the portal, Xwayland, IPC, hyperctl and start, the nested backend, the
  kiosk outputs (docs/KIOSK.md), home with the windows under the desktop (docs/HOME.md), background apps
  (docs/BACKGROUND.md), contract 1.5, and HyperDE as the session manager in Rust (section 5).
- Contract 1.6 (2026-12-28, for the shell that runs embedded only, agreed with HyperTK's side, which hooks it up in
  the shell afterwards): typed options, the workspace rules and the shell's transient output overrides of layout and
  gaps (section 2).
- Contract 1.7 (2026-12-29, round r1): the shell's input layer at a position (section 2); HyperTK's side changes its
  embedded backend's hit test to use it.
- Contract 1.8 (2026-12-29, round r3): keyboard focus modes and the focus-lost event, keys and scrolls after the key
  bindings (section 2); HyperTK's side adopts the modes.
- Contract 1.9 (2026-12-29, round r5): the shell's virtual keyboard (section 2); HyperTK's side types through it where
  no text-input-v3 field is focused.
- Acceptance: the full session on the headless backend with the shell embedded; packages for hyperwm, hyper-shell and
  hyperde, and both session entries.
- HyperTK, after Skeleton and beside Desktop and Picture and tools (its own plan decides the fleets): the embedded
  backend with the in-process services, the shell moved onto it, parity between its two backends on a fake host, and
  the greeter if it is confirmed.
- HyperTK's fleet 4 (done 2026-12-28) builds by path against hyperwm-vulkan, hyperwm-drm, hyperwm-embed, hyperde-dbus
  and `hyperwm_compositor::main::main(args, shell)` with the shell's registration. Its embedded binary also runs its
  event loop on `hyperwm_compositor::embed::isolation::{call_shell, in_shell_call}`, `G_EVENT_LOOP_MANAGER` and
  `EventLoopManager::{do_on_readable, remove_readable_waiter, add_timer}` until the host serves contract 1.5's
  `watch_fd`, `update_fd_watch`, `unwatch_fd`, `add_timer` and `remove_timer`. Picture and tools changed all of these
  only additively and kept those compositor items public (HyperTK's `cargo check --workspace --all-targets --locked`
  passed at the fleet's end); the host now serves contract 1.5's event-loop methods (`embed::event_loop`), so the
  embedded binary can move onto them.
- Estimates per fleet, counted from the measured stages, are in MAP.md section 8; HyperTK's side runs beside them on
  its own plan.
