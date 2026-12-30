# HyperWM acceptance: the compositor tester

The acceptance harness runs HyperWM as a process on its headless backend, drives it over its IPC and its Wayland
socket, and checks what it does. It is an integration suite: a test starts a compositor, opens windows and layer
surfaces with small test clients, injects input through a test-only probe, and compares the replies of `hyperctl`-style
requests, the events of the test clients and the log. The unit tests of the crates stay where they are (docs/MAP.md);
this suite covers what only a whole running compositor shows.

Real DRM devices, the user's session, the user's session bus and the user's GPU are never touched: every compositor
and every process a test starts runs in a private environment on the headless backend with the software Vulkan driver
(section 2.4).

## 0. Status

Part 1 built the harness and the suites in a workspace of their own beside HyperWM (16 groups, 352 tests). Part 2
(2026-12-28) moved them into this repository as the crates `crates/acceptance` and `crates/acceptance-*`, pointed the
`Plain` kind at the real `hyperwm` binary, which runs headless-only now (section 2.2), added the groups `xwayland`
(section 2.11) and `session` (section 2.10) and the suites for home, `hyperctl keyword`, Lua and contract 1.6, and
fixed the HyperWM bugs the suites found (section 5). There are 18 groups with 382 registered tests. The final runs
(section 7): 377 pass and 5 fixed skips, two of them the fullscreen tests that the reference skips as well
(section 5).

Round r1 (2026-12-29) added five tests to the group `embed` for the first real logins' two display problems: clicks
that never reached application windows, and an output that drew one frame per second (section 2.6). There are 387
registered tests since; the numbers of that round are in section 7.

Fleet 4 (2026-12-29) moved the settings from dconf to Lua files. The harness now writes the instances' `hyperwm.lua` in a
private `HYPERDE_CONFIG_DIR` (section 2.4), and the session group lays out the packaged defaults in a private
`HYPERDE_DEFAULTS_DIR` (section 2.10); no group needs a dconf profile or service any more. The numbers of section 7 are
those of the last full run before that change and were not measured again by the docs unit.

## 1. Purpose

- A test is a Rust function in a suite; a suite starts one fresh compositor with its own configuration; a group is one
  binary that runs several suites. Every group runs on its own, so the runner can start groups side by side.
- What a test checks, it checks through interfaces that a user or a shell has too: the request socket, the event
  socket, the log, the Wayland protocols and, for what no interface shows, the probe (section 2.3).
- A failing test is a finding, never an expectation to adjust: a check is not weakened to make a test pass. A test that
  fails because HyperWM misbehaves is recorded with its first failing assertion and its log.
- A test that cannot run in the environment is present and skipped with a reason (section 2.8), never left out.

## 2. The harness

### 2.1 Crates

The harness is part of HyperWM's workspace: the crate `x` of the table lives in `crates/acceptance-x`
(`acceptance` itself in `crates/acceptance`). Every binary of these crates is marked `test = false` and `doc = false`;
no package ships them.

| Crate | Role |
|---|---|
| `acceptance` (`hyperwm-acceptance`) | The library with `Instance` (one running compositor), `Config` (settings written to Lua files), `Client` (a test client process), the `check_*`/`require_*` macros, `Suite`/`TestCase` and `group_main`; and the runner binary `hyperwm-acceptance` with the commands `build`, `list`, `run` and `sweep`. It depends on `hyperwm-ctl`, `hyperwm-config` and `hyperwm-utils` only, not on the compositor; it converts classic option names and values to Lua with `hyperwm_config::schema::classic`, the code `hyperctl keyword` uses. |
| `launch` (`hyperwm-acceptance-launch`) | `run(args, options)`, the headless-only startup of the probe and shell compositors, and `render_available()`. It repeats `hyperwm_compositor::main::main` step by step with the headless backend as the only backend (section 2.2); its option to start the real Xwayland through a namespace stand-in (`hyperwm-acceptance-xwayland`) serves the group `xwayland`. |
| `probe` (`hyperwm-acceptance-probe`) | The in-process test probe: the IPC request `probe <function>` inside the compositor `hyperwm-acceptance-compositor`, with the test devices `test-mouse-1`, `test-keyboard-1` and `test-keyboard-2` (section 2.3). |
| `wl` (`hyperwm-acceptance-wl`) | A small Wayland client runtime on `hyperwm-test-client`: connect, registry, bind, round trips with timeouts, shm buffers, toplevel, layer surface and seat helpers, a stdin line reader. |
| `clients` (`hyperwm-acceptance-clients`) | The generic test clients `hyperwm-test-window` and `hyperwm-test-layer` and the group `clients` that tests them (section 2.5). |
| `test-shell` (`hyperwm-acceptance-test-shell`) | A shell written against the embedding interface (`hyperwm-embed`), the compositor `hyperwm-acceptance-shell-compositor` that embeds it, and the group `embed` (section 2.6). |
| `suites-smoke`, `suites-window`, `suites-scrolling-a`, `suites-scrolling-b`, `suites-workspaces`, `suites-tiling`, `suites-layouts`, `suites-input`, `suites-focus`, `suites-ipc` | One crate per group of suites; the group binary is `hyperwm-acceptance-group-<group>` (`smoke`, `window`, `scrolling-a`, ...). `suites-focus` also builds the helper client `hyperwm-test-window-tree` for the swallow tests. |
| `client-suites-a`, `-b`, `-c` | The scenario clients (`hyperwm-test-<scenario>`) with their suites; the groups `protocols-a`, `protocols-b` and `protocols-c`. |
| `suites-xwayland` | The group `xwayland`: X11 programs through the real Xwayland, with the X11 test clients `hyperwm-test-x11-window` and `hyperwm-test-clipboard` (x11rb). |
| `session` (`hyperwm-acceptance-session`) | The group `session`: the HyperDE session from login to logout on the headless backend, with the embedded test shell binary `hyperwm-acceptance-session-shell` (section 2.10). |

The packer of the source tarball, a crate of the acceptance workspace in part 1, is `cargo xtask dist` now
(`xtask/src/dist.rs`, docs/PACKAGING.md section 6).

The groups, with the suites they run and the number of registered tests (section 7 has the totals):

| Group | Suites (tests) |
|---|---|
| `smoke` | `harness` (14): start and stop leave no process, `version` and `monitors`, output create and remove, configuration through Lua files, list and bind changes, reset, the `hyperctl` binary, JSON, a skipped test; `watchdog` (2): a test that overruns is reported as `timeout` and the next test still runs |
| `probe` | `probe_commands` (11): every probe command |
| `clients` | `window_client` (11), `layer_client` (4): the two generic test clients; two tests need the probe |
| `embed` | `shell_embedding` (8), `shell_panic_restart` (1), `shell_restart_limit` (1), `shell_exit` (1), `shell_contract_1_6` (2), `shell_output_overrides` (1), `shell_pointer_input` (4: where a press goes with a desktop element, a panel and windows), `shell_animation` (1: frames for a shell that keeps asking); one suite each because the shell's restart policy is a property of the compositor started for the suite |
| `window` | `window` (43) |
| `scrolling-a` | `scrolling_a` (25) |
| `scrolling-b` | `scrolling_b` (24) |
| `workspaces` | `workspaces` (20), `persistent` (2), `monitor_rules` (2), `monitor_reconnect` (1), `monitor_colors` (1), `fallback_state` (1) |
| `tiling` | `dwindle` (17), `master` (12) |
| `layouts` | `monocle` (7), `layout` (6), `groups` (19), `move_into_or_create_group` (2), `tags` (2) |
| `input` | `keybinds` (7), `keyboard_input` (7), `gestures` (6), `workspace_swipe` (17), `special_workspace_swipe` (8) |
| `focus` | `layer` (10), `focus` (4), `follow_mouse_shrink` (1), `drag` (6), `snap` (1), `placement_state` (5), `swallow` (1) |
| `ipc` | `hyperctl` (12), `misc` (2), `exec` (1), `animations` (1), `solitary` (1), `home` (2: the `home>>` events and the `home` field of `monitors`), `keyword` (6: an option, a bind that fires, a monitor rule dropped alone, reload, a workspace rule, a device option), `lua` (4: eval, repl, a script's window rule, a function bind and unbind) |
| `protocols-a` | `child_window` (1), `fullscreen_output` (3), `keyboard_modifiers` (1), `pointer_constraints` (4), `pointer_scroll` (1) |
| `protocols-b` | `pointer_warp` (2), `shortcut_inhibitor` (1), `scale_transform` (1), `popup` (3), `foreign_toplevel` (1) |
| `protocols-c` | `toplevel_capture` (1), `activation` (2), `initial_maximize` (2), `interactive` (1) |
| `xwayland` | `server` (2), `x11_window` (6), `selection` (5) (section 2.11) |
| `session` | `hyperde` (1), `standalone` (1) (section 2.10) |

### 2.2 Starting a compositor

The real `hyperwm` binary runs on the headless backend alone when `HYPERWM_HEADLESS_ONLY=1` is set (or with
`--headless`): the backend list of `init_server` is then the headless backend only, and its outputs get a primary
allocator without a DRM node (`hyperwm_backend::allocator::headless`, exportable linear images of the software Vulkan
driver, `Running on DRMFD: -1`). It opens no seat, no `/dev/dri` node and no nested Wayland display; the driver's export
descriptors are close-on-exec, and the variable is removed from the environment the compositor's children inherit.

Three kinds of compositor are started, chosen by `InstanceOptions::compositor`:

| Kind | Binary | Use |
|---|---|---|
| `Probe` (default) | `hyperwm-acceptance-compositor` | the launch plus the probe (section 2.3) |
| `Plain` | `hyperwm` with `HYPERWM_HEADLESS_ONLY=1` | the product binary itself |
| `Shell` | `hyperwm-acceptance-shell-compositor` | the launch, the probe and the test shell |

`Plain` falls back to the launcher without the probe (`hyperwm-acceptance-compositor-plain`) only where the real binary
cannot serve: when a group sets `HYPERWM_ACCEPTANCE_XWAYLAND=1` (the launcher starts the real Xwayland through its
stand-in) and with `--no-render`. If the real binary cannot create headless outputs, the instance fails to start with
"cannot render" and the compositor's log line, instead of failing every test.

The probe and shell kinds go through `hyperwm-acceptance-launch`, a library built from HyperWM's own sources whose
`run()` repeats the steps of `hyperwm_compositor::main::main` and differs only in:

- it refuses to start, with status 2, unless `HYPERWM_ACCEPTANCE_PRIVATE=1` and `WAYLAND_DISPLAY`, `WAYLAND_SOCKET`
  and `DISPLAY` are unset, and unless the software Vulkan driver is selected (`hyperwm_vulkan::testing::use_lavapipe`);
- it points Xwayland at a program that does not exist, so no X server starts (the group `xwayland` excepted);
- before `init_server` it sets the backend request to the headless backend only, with a primary allocator: the
  Vulkan allocator on the software driver when it can allocate linear, exportable images without a DRM node (it then
  prints `acceptance: render=1`), otherwise an allocator without buffers (`acceptance: render=0`).
  `HYPERWM_ACCEPTANCE_RENDER=0` forces the second choice; `hyperwm-acceptance run --no-render` sets it for every
  group. On the machines of parts 1 and 2 the software driver exports the images, so `render_available()` is true;
- after `init_server` it runs the hooks of `LaunchOptions::after_init`, which register the probe's and the test
  shell's IPC commands, and then calls `start_compositor`.

The compositor binaries are taken from the build's binary directory (`HYPERWM_ACCEPTANCE_BIN_DIR`). Outputs are created
over IPC (`output create headless <name>`; the backend creates none of its own,
so `InstanceOptions::create_outputs`, default `HEADLESS-2`, decides what `monitors all` lists).

`hyperctl` for the suites that test the binary is the one built next to the runner (`hyperwm-acceptance build` builds
it with the harness).

### 2.3 The probe

The probe is a test-only part of the compositor binary: it registers the IPC request `probe <command> <arguments>`.
It owns three input devices, `test-mouse-1`, `test-keyboard-1` and `test-keyboard-2`, and implements on HyperWM's
internals what a test cannot do from outside: injecting button, scroll, key and gesture events, setting modifiers,
reading the keyboard and pointer focus, driving workspace and special-workspace swipes, dragging windows, and
recording keyboard events and rendering. The reply is `ok` or the error text (never starting with `ok`); commands that
return data answer one
`key=value` per line; an unknown command answers `unknown probe command: <name>`. Commands that need rendering answer
`render unavailable` when `render_available()` is false.

Some checks reach renderer state HyperWM does not make public (the elements of a render pass, the slide-state flag
of an animated variable). The probe checks those through what is public instead: it renders offscreen with the
renderer's own paths and reads the pixels back (popup opacity in every presentation mode, the cursor image and its
position, the workspace background stage), and it derives the workspace swipe session from public state. A command
that still cannot check something answers `not supported: <reason>` instead of guessing; no test of the final runs
depends on such a reply. `refresh_properties_now` runs a pending deferred window-property refresh at once (the
scrolling suite's scheduled refresh test). Keycodes of the keyboard commands are xkb keycodes (evdev plus 8), while the test window reports
evdev codes.

A test that uses it is marked `Need::Probe`; it is skipped when the probe compositor is missing.

### 2.4 Isolation

The runner starts every group binary like this:

- `env -i` plus a fresh private environment: `HOME`, `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME`,
  `XDG_STATE_HOME` and `XDG_RUNTIME_DIR` (mode 0700) in a private tree under `target/r/<id>`. The tree is short because
  the instance's event socket `<runtime>/hyperwm/<signature>/.socket2.sock` must stay under the 108 bytes of a Unix
  socket address; the runner refuses an id that makes the path longer.
- `HYPERDE_CONFIG_DIR`, `HYPERDE_STATE_DIR` and `HYPERDE_DEFAULTS_DIR` name private directories of the group's tree, so
  the configuration is written to files there and never to the user's; the defaults directory is empty, so no packaged layer
  adds anything (the base configuration below is the head of the instance's main file), and no dconf database is involved.
- `PATH` is the binary directory of the build plus the system's `/usr/bin:/bin`, `LANG=C.UTF-8`.
- The software Vulkan driver only: `VK_DRIVER_FILES` and `VK_ICD_FILENAMES` name its ICD file, and
  `VK_LOADER_LAYERS_DISABLE=~implicit~`. The runner refuses to run when the driver is not installed. No test sets the
  variable that would allow a real GPU.
- `HYPERWM_NO_CRASHREPORTER=1`, `HYPERWM_NO_SD_NOTIFY=1`, `HYPERWM_NO_SD_VARS=1` and `LIBSEAT_BACKEND=noop`: no crash
  report, no notification of a service manager, no update of the activation environment, no seat.
- `HYPERWM_ACCEPTANCE_PRIVATE=1` (the launcher and the group binary refuse to run without it),
  `HYPERWM_ACCEPTANCE_RUN=<group id>` (the marker of the sweep: the 4-character run id plus one character that numbers
  the group, which is also the name of the group's private tree), and the paths of the binary directory
  (`HYPERWM_ACCEPTANCE_BIN_DIR`), of `hyperctl` (`HYPERWM_ACCEPTANCE_HYPERCTL`) and of the log directory, the filter
  and the timeout scale. Each instance also gets a scratch directory, exported to the compositor as
  `HYPERWM_ACCEPTANCE_SCRATCH`; binds that write flag files write there.
- `DBUS_SYSTEM_BUS_ADDRESS` names a socket in the group's private runtime directory that does not exist
  (`<root>/x/no-system-bus`), so nothing reaches the real system bus (no logind, elogind or polkit call); the group
  binary checks it. An `strace` of every group's `connect()` calls at the start of part 2 showed no system bus use
  before the change either.
- The command is `dbus-run-session -- <group binary>`: a session bus of its own for the group, in a process group of
  its own, with `PR_SET_PDEATHSIG` so that the group dies with the runner.

The group binary refuses to run (status 2, except for `--list`) unless the private environment is present: the
marker variable, a runtime directory under the workspace's `target/r/`, a session bus address, the absent system
bus, and no `WAYLAND_DISPLAY` or `DISPLAY`.

**Configuration.** HyperWM keeps its settings in Lua files (docs/CONFIG.md). The harness writes the instance's main
`hyperwm.lua` in the group's private configuration directory (`HYPERDE_CONFIG_DIR`). At the start of an instance it writes
the base configuration (`crates/acceptance/data/base-config.lua`) alone; every write of a test (`Config::set`, the list
functions, `Config::add_lua`, `Config::write_module` for a file of `hyperwm.lua.d/`) is appended in order, so the file
always reads as the base followed by what the test changed, and `reset_to_base` writes the base again. A change of a file
makes the compositor reload on its own, unless `misc:disable_autoreload` is set; `Config::apply` sends `reload` and waits as
well, so a test never depends on the watcher's timing. `Config::set` takes the classic option name and value (for example
`general:gaps_in` and `5`) and converts both with the classic parsers of `hyperwm-config`; list entries (binds, window
rules, workspace rules, monitor rules, gestures, devices) are Lua tables typed by the field table of the list.

**Cleanup.** Every client is killed when its handle is dropped. A group binary is a child subreaper and kills every
descendant that is left after each suite. When a group ends, the runner kills its process group (SIGTERM, 2 s,
SIGKILL) and then looks for every process of the user whose environment carries
`HYPERWM_ACCEPTANCE_RUN` starting with this run id, which also finds the session bus and compositor
children. It kills them and reports their number as a warning. `hyperwm-acceptance sweep --run <id>` does the same
afterwards. `sweep --all-own` takes the runs whose runner is gone and leaves runs that are still going alone;
`--include-live` takes those too. The private trees are removed unless `--keep` is given.

### 2.5 Test clients

The clients are separate processes, started by the harness with the instance's `WAYLAND_DISPLAY` and
`PR_SET_PDEATHSIG`; they refuse to start without `WAYLAND_DISPLAY` and `XDG_RUNTIME_DIR`. They take commands on
standard input and write one event per line to standard output.

`hyperwm-test-window` (a toplevel) takes `--class`, `--title`, `--size WxH`, `--min-size`, `--max-size`,
`--fullscreen`, `--maximized`, `--ignore-close` and `--color`. Its lines: `ready`, `configure <w> <h> <states>`,
`close`, `keyboard-enter`, `keyboard-leave`, `key <code> pressed|released`, `modifiers <depressed> <latched> <locked>
<group>`, `pointer-enter <x> <y>`, `pointer-leave`, `motion <x> <y>`, `button <code> pressed|released`,
`axis <axis> <value>`, `axis-value120 <axis> <value>` and `child <pid>`. Its commands are `title`, `app-id`,
`size`, `fullscreen`, `unfullscreen`, `maximize`, `unmaximize`, `minimize`, `min-size`, `max-size`, `spawn-child
<arguments>` (another test window as a child process) and `quit`. The window ends on `quit` or on a close request
(unless `--ignore-close`); the end of standard input does not end it, because windows started by binds have no
controlling pipe.

`hyperwm-test-layer` (a layer surface) takes `--namespace`, `--layer`, `--anchor`, `--size`, `--exclusive-zone`,
`--margin`, `--keyboard` and `--output`, writes the same event lines, and takes the commands `size`, `exclusive-zone`,
`keyboard`, `layer` and `quit`.

The swallow tests use `hyperwm-test-window-tree` (built by `suites-focus`): a window that starts controllable child
windows (`spawn`, `window`, `to <index> <command>`) whose process survives its parent, because a swallowed window must
be able to outlive the window it replaced.

The scenario clients `hyperwm-test-<scenario>` of the `protocols-*` groups (`child-window`, `fullscreen-output`,
`keyboard-modifiers`, `pointer-constraints`, `pointer-scroll`, `pointer-warp`, `shortcut-inhibitor`, `scale-transform`,
`popup`, `foreign-toplevel`, `toplevel-capture`, `activation`, `initial-maximize` and `interactive`) keep their own line
protocols, documented in their sources, and are started through `Instance::spawn_client`.

### 2.6 The shell embedding suite

HyperWM has no plugins; a shell is embedded through `hyperwm-embed`. The `test-shell` crate holds a shell that
records what it sees in a journal that survives its restarts, registers dispatchers (`testshell:echo`,
`testshell:panic`, `testshell:consume-key`, `testshell:host`, `testshell:dispatch`, `testshell:fail`,
`testshell:overrides`, `testshell:animate`) and an IPC command `testshell` for the journal and its state. The group
has four suites, each with a compositor of its own: `shell_embedding` (the
steady state), `shell_panic_restart` (one panic, one restart), `shell_restart_limit` (panics beyond the restart policy)
and `shell_exit` (`unregistering` at exit). Together they check over IPC: the shell registers once at startup with the
host's contract version and a snapshot
that names the first output; a shell dispatcher answers through `dispatch`; window events reach the shell with the
window's class; window effects and presented frames are offered to it; input is offered to the shell before the clients;
a panic in a dispatcher leaves the compositor and the
windows running and restarts the shell, registered with one restart; panics beyond the restart policy leave the shell
down while IPC and windows keep working; `unregistering` is called at exit; and the host's answers about outputs,
windows and workspaces agree with the `monitors` and `clients` requests. Two more suites cover contract 1.6:
`shell_contract_1_6` (`Host::option` against `j/getoption`; a workspace rule written to the Lua file, the following
`config-reloaded` event and `Host::workspace_rules` against `j/workspacerules`) and `shell_output_overrides` (a
transient monocle layout without gaps on an output, never written to a file, refused for an unknown layout, cleared on
request and set again after a shell panic).

**The test shell has what a desktop shell has** (contract 1.7). On every output it commits two elements without an
image (input catchers): one on `SceneLayer::Desktop` that covers the whole output with a full input region, as a desktop
and its wallpaper do, and a `SceneLayer::Panel` strip of 48 logical pixels along the top edge, as a panel does. It
keeps pointer, touch and tablet input only over those of its elements that lie on or above the layer
`Host::input_layer_at` names for the position (a button has no position of its own, so the cursor's is used), and
passes everything else on. Its journal line for a button is `input <n> button <code> pressed|released
consumed|passed floor=<layer|none>` plus `element=desktop|panel` for a consumed one, and `scene <n> output=<id>
width=<w> height=<h>` marks each commit. `testshell:animate <ms>` makes every render for that long return
`RenderOutcome::needs_frame` and nothing else (the first frame is asked for with `Host::schedule_frame`); the
`testshell` state reports `animating` and `animation_renders` (the renders that asked, counted per output, the
largest one reported). The session group runs the same shell, so a real client window under the shell's desktop
element is what the real shell's embedded binary meets as well.

Two suites check the two problems the first real logins showed:

- `shell_pointer_input` (4 tests, each needs the probe and rendering; the windows are floating test windows so that
  the places with and without a window are known; before it presses, each test waits until the shell's host query
  `input-layer:<x>,<y>` (`testshell:host`) names the layer the test expects at the press position, because the
  compositor places a window's input a moment after the IPC reports that it moved, and a press made at once could meet
  the old placement): `press_over_window_reaches_window` (a window over the desktop
  element receives `wl_pointer.button` press and release, the shell is offered the press and passes it, and
  `input_layer_at` there is the panel layer, the lowest one not covered by the window);
  `press_on_bare_desktop_is_shells` (with no window under the cursor the desktop element keeps press and release, the
  floor is the desktop layer, and the window elsewhere on the output receives no button);
  `press_on_panel_over_window_is_shells` (the panel strip lies over a window that reaches under it: the panel keeps the
  press and the window gets none); `press_where_panel_would_be_reaches_fullscreen_client` (with a client that is
  fullscreen on the whole output, a press at the strip's position reaches the client, the shell passes it and the
  floor is the raised layer, and the shell kept no button at all). Until HyperWM answers `input_layer_at` by its own
  placement, the contract's default (the desktop layer everywhere) makes the shell keep every press, and the first
  and the last of the four tests fail exactly as the first logins did (clicks never reached a window); the panel
  test fails on its `floor` check too.
- `shell_animation` (1 test, needs rendering): `animation_gets_frames_and_stops` runs `testshell:animate 1000` on the
  idle output and requires at least 30 renders that asked for another frame within that second (the first login drew
  one frame per second on a 240 Hz output with an animating shell), and after the animation's time runs out,
  after 300 ms of settling, no render in the next 500 ms. It dismisses the compositor's startup notifications first,
  which ask for every frame while they are shown (15 s).

### 2.7 Timeouts

| What | Default |
|---|---|
| a request on the socket | 5 s |
| a wait (a window or layer appears, a state changes) | 5 s |
| compositor start | 20 s |
| a test | 60 s |
| a group | 45 min |

`--timeout-scale F` multiplies all of them. When a test overruns, the watchdog kills the compositor so that blocking
calls return, the test is marked `timeout`, and the compositor is started again for the next test. The group timeout
is `--group-timeout SECONDS`.

### 2.8 Tests that do not run

A test carries `skip(reason)` when it cannot run, and `needs(...)` for what it requires: `Need::Probe` (the probe
compositor), `Need::Render` (`render_available()`) and `Need::Shell` (the shell compositor kind). A skipped test is
written to the results with its reason. `hyperwm-acceptance list` and a group binary's `--list` print the reason after
the test name.

The tests that carry a fixed `skip` reason at the end of part 2 (3): one in `layouts`
(`groups_fullscreen_source_membership`: no dispatcher moves a fullscreen window into a group) and two in `input`
(`live_gesture_callbacks`: phased Lua gesture callbacks with start, update and finish, where a HyperWM gesture's Lua
action is one function; `lua_dispatcher_strings`: the reference's Lua bind objects with a handler field and an unbind
method, which HyperWM's Lua binds do not return). Part 1's fourth, `window_update_state_callback_mutation`, runs since
part 2 through Lua (`hyperwm.on("window.update_state", ...)` set up with `eval`). `Need`-based skips come on top when
the probe, the rendering or the shell kind is missing.

### 2.9 Logs and results

```
target/acceptance-logs/<stamp>-<run id>/
    summary.txt                      counts per group, the tests that did not pass, swept processes
    <group>/
        results.jsonl
        group.stdout, group.stderr   what the group binary printed
        <suite>/
            <test>.log               the checks, the clients' standard error, the slice of the compositor log
            compositor-<n>.stdout    per started instance (n counts restarts): the live log (see below)
            compositor-<n>.stderr
            hyperwm-<n>.log          the whole log of that instance
target/acceptance-logs/latest        link to the newest finished run
target/acceptance-logs/by-id/<run id>  link to the directory of a run
```

`hyperwm-acceptance logs [run id]` prints the directory of a run.

The base configuration sets `debug:enable_stdout_logs` (without colours) and `debug:disable_time` false, so every
log line carries the time of day and also goes to the compositor's standard output, which is flushed after every line.
`hyperwm.log` holds the same lines but is written through a buffer, so a line can reach it seconds late. The harness
therefore reads the live log in `compositor-<n>.stdout` (`Instance::live_log_path`, `log_offset`, `log_since`) both for
a test's log slice and for waits on log lines, for example the wait for the reload that the watcher
starts after a configuration write.

A line of `results.jsonl`: `{"group", "suite", "test", "status", "duration_ms", "reason"}`, with `status` one of
`pass`, `fail`, `skip`, `timeout` and `error`. Every check writes `OK: ...` or `FAILED: ... at <file>:<line>` to the
test's log; a check on a string logs the haystack.

### 2.10 The session group

The group `session` starts the whole HyperDE session, headless. Each test builds a link farm `root/` in the private
runtime directory with the component prefixes HyperDE expects (`hyperde/bin/hyperde`, `hyperwm/bin/{hyperwm,
start-hyperwm,hyperctl}`, `hyper-shell/bin/hyper-shell`) and starts `hyperde` with `HYPERDE_ROOT` pointing at it and
`HYPERWM_HEADLESS_ONLY=1`. HyperDE starts its own session bus on a private socket that activates nothing; the system bus is the absent private
socket, the cgroup root and the autostart directories are private, and Xwayland is off in the user's `hyperwm.lua`. The
settings are Lua files in private directories: `HYPERDE_CONFIG_DIR` has the user's `hyperwm.lua` and `hyperde.lua`, and
`HYPERDE_DEFAULTS_DIR` has the packaged defaults of both modes (`hyperwm.lua`, `hyperde.lua` and HyperDE's
`hyperde/hyperwm.lua`, which replaces `hyperwm.lua` in a HyperDE session), copied from the workspace in their
installed layout.

`hyper-shell` is the embedded test shell `hyperwm-acceptance-session-shell`: it calls
`hyperwm_compositor::main::main(args, Some(<test shell factory>))`, exactly as the real shell's binary starts. It is one
path (`farm::shell_binary()`, or `HYPERWM_ACCEPTANCE_SESSION_SHELL`), so the same group can run with the real
hyper-shell's embedded binary.

`session_with_embedded_shell_from_login_to_logout` (HyperDE mode) and `standalone_session_from_login_to_logout` (`hyperde --standalone`,
HyperWM without the shell) check about 42 points each: the processes (`hyperde`, then `start-hyperwm --path
hyper-shell` or `--path hyperwm`, then the compositor), the compositor's environment, both IPC sockets and the Wayland
socket, a test window seen by `j/clients` and by the shell, the shell's registration and dispatcher, HyperWM's
environment report to HyperDE, a command started with `exec` getting the compositor's environment, `hyperde ctl`, the
session's packaged defaults (HyperDE's in HyperDE mode) with the user's value winning, and the logout: `hyperde` exits 0 and every
recorded process (bus, compositor, shell, services) is gone.

### 2.11 The Xwayland group

The group `xwayland` runs X11 programs through the real Xwayland, only for this group's instances (through the
suite's per-instance configuration). Xwayland runs through the stand-in `hyperwm-acceptance-xwayland` in private user,
mount and network namespaces: its X socket directory is in the group's private runtime directory, nothing appears in
`/tmp/.X11-unix`, no abstract X socket exists in the host's network namespace, `/dev/dri` is an empty directory
(`XWAYLAND_NO_GLAMOR=1`), and `DISPLAY` and `WAYLAND_DISPLAY` come only from the instance. The suites: `server` (2:
the isolation, checked in every run, and Xwayland ending with the instance), `x11_window` (6: an X11 window is managed
and shown as xwayland with class and title, takes the focus and receives keys, moves and resizes, goes fullscreen and
back, `killactive` closes it through `WM_DELETE_WINDOW`, an override-redirect popup is above it and unmanaged) and
`selection` (5: the clipboard and the primary selection both ways between a Wayland and an X11 client, and the X11
selection source guard ported from the source suite). HyperWM starts Xwayland with the compositor (it has no lazy
mode), so "on demand" is checked as "starts with the instance and is gone after it".

## 3. Building and running

All commands run in HyperWM's workspace, offline; the runner takes the binaries from the target directory it sits in.

```
cargo build --offline --locked -p hyperwm-acceptance   # the runner and the library
target/debug/hyperwm-acceptance build                  # every harness package, hyperctl, hyperwm, hyperde, start-hyperwm
target/debug/hyperwm-acceptance list                   # group:suite:test, with skip reasons
target/debug/hyperwm-acceptance run --jobs 3           # every group, three at a time
target/debug/hyperwm-acceptance run window             # one group
target/debug/hyperwm-acceptance run input:keybinds     # one suite
target/debug/hyperwm-acceptance run ipc:exec:process_spawning   # one test
target/debug/hyperwm-acceptance run --jobs 1 --timeout-scale 2 --keep
target/debug/hyperwm-acceptance run --no-render        # headless outputs without buffers
target/debug/hyperwm-acceptance logs                   # the newest log directory
target/debug/hyperwm-acceptance sweep --run <run id>   # kill what a run left behind
```

`build` builds the harness packages, `hyperwm-ctl`, `hyperwm-compositor` (`hyperwm`), `hyperde` and `hyperwm-start`
(`start-hyperwm`) in one offline cargo invocation into the runner's target directory, lists the packages that failed,
and checks that the binaries every run needs are next to the runner. Run cargo with `PATH=/usr/bin:/bin` (the system
toolchain links the proc-macro crates). Logs go to the workspace's `target/acceptance-logs`, private trees to
`target/r`. A suite binary is never started by hand: it refuses to run outside the private environment the runner
makes. After a run, check that nothing is left (`pgrep -fa` for the workspace path); the sweep does that for its own run.

## 4. The triage of the suites

Every suite of the integration suite this harness is written from was triaged; the list below is complete. "Source"
counts the test cases of the original file, "Here" the tests registered in HyperWM's harness; a test added here
covers a HyperWM feature that the original does not reach (the settings in Lua files, the `hyperctl` binary).

**Ported or adapted** (47 rows; 310 of part 1's 352 tests; the other 42 are the harness's own groups `smoke`, `probe`
and `clients`; part 2's additions are listed below the table):

| Suite | Group | Source | Here | Note |
|---|---|---|---|---|
| `animations` | `ipc` | 1 | 1 |  |
| `monitor_colors` | `workspaces` | 1 | 1 | monitor settings through the `monitors` list in the Lua file |
| `drag` | `focus` | 6 | 6 |  |
| `dwindle` | `tiling` | 17 | 17 |  |
| `exec` | `ipc` | 1 | 1 | adapted: a marker file in the scratch directory instead of a system-wide process search; the process must be a descendant of the compositor and be reaped |
| `focus` | `focus` | 4 | 4 |  |
| `follow_mouse_shrink` | `focus` | 1 | 1 |  |
| `gestures` | `input` | 4 | 6 | gestures from the `gestures` list; actions that were Lua functions are dispatchers; added: `gesture_dispatcher_actions`, `gesture_scale_validation` |
| `groups` | `layouts` | 19 | 20 | the tests of the scripting layer's group object API are dispatcher tests; its fullscreen test is split in two, and the half that moves a fullscreen window into a group is skipped (no dispatcher does that) |
| `hyperctl` | `ipc` | 9 | 12 | tests the request socket and the `hyperctl` binary; `eval` and `repl` run Lua (`print(type(hyperwm))` gives `table`); added: `hyperctl_batch_escapes`, `hyperctl_cli_usage_and_flags`, `hyperctl_cli_batch` |
| `keybinds` | `input` | 6 | 7 | binds from the `binds` list; key delivery is read from the test window's event lines; the Lua bind handler test is skipped; added: `bind_listing_dispatcher_strings` |
| `keyboard_input` | `input` | 7 | 7 | includes the virtual keyboard key state |
| `layer` | `focus` | 10 | 10 |  |
| `layout` | `layouts` | 6 | 6 |  |
| `master` | `tiling` | 12 | 12 |  |
| `misc` | `ipc` | 2 | 2 |  |
| `monitor_reconnect` | `workspaces` | 1 | 1 |  |
| `monitor_rules` | `workspaces` | 2 | 2 | the workspace background stage is checked from read-back pixels (section 2.3) |
| `monocle` | `layouts` | 7 | 7 |  |
| `move_into_or_create_group` | `layouts` | 2 | 2 |  |
| `persistent` | `workspaces` | 2 | 2 |  |
| `placement_state` | `focus` | 5 | 5 |  |
| `scrolling` | `scrolling-a`, `scrolling-b` | 49 | 49 | two groups, the tests in file order split 25 and 24 |
| `snap` | `focus` | 1 | 1 |  |
| `solitary` | `ipc` | 1 | 1 |  |
| `special_workspace_swipe` | `input` | 8 | 8 |  |
| `fallback_state` | `workspaces` | 1 | 1 |  |
| `swallow` | `focus` | 1 | 1 | adapted: a test window starts the child window (`hyperwm-test-window-tree`) |
| `tags` | `layouts` | 2 | 2 |  |
| `window` | `window` | 43 | 43 | `window_update_state_callback_mutation` runs through a Lua subscriber since part 2 |
| `workspace_swipe` | `input` | 17 | 17 | a recognised touchscreen edge swipe cancels the client's touch sequence (HyperWM's documented behaviour, asserted as such) |
| `workspaces` | `workspaces` | 20 | 20 | the scripted workspace calls and the create-event handler are dispatcher, workspace-rule and event-socket tests |
| `child_window` | `protocols-a` | 1 | 1 |  |
| `fullscreen_output` | `protocols-a` | 3 | 3 |  |
| `keyboard_modifiers` | `protocols-a` | 1 | 1 |  |
| `pointer_constraints` | `protocols-a` | 3 | 4 | added: `confine_rule_without_native_constraint` |
| `pointer_scroll` | `protocols-a` | 1 | 1 |  |
| `pointer_warp` | `protocols-b` | 1 | 2 | added: `pointer_warp_margin` |
| `shortcut_inhibitor` | `protocols-b` | 1 | 1 |  |
| `scale_transform` | `protocols-b` | 1 | 1 |  |
| `popup` | `protocols-b` | 2 | 3 | the opacity checks read rendered pixels (`Need::Render`); added: `popup_scenario_maps` |
| `foreign_toplevel` | `protocols-b` | 1 | 1 |  |
| `toplevel_capture` | `protocols-c` | 1 | 1 | the pixel checks need rendering (`Need::Render`) |
| `activation` | `protocols-c` | 1 | 2 | added: `xdg_activation_workspace_urgent` (the urgent state through `ext_workspace_v1`) |
| `initial_maximize` | `protocols-c` | 2 | 2 |  |
| `interactive` | `protocols-c` | 1 | 1 |  |
| `shell_embedding` | `embed` | 1 | 11 | replaces the plugin test; four suites, eleven tests (section 2.6) |

The X11 selection suite, not ported in part 1, is ported in part 2 as `xwayland:selection:x11_selection_source_guard`
(section 2.11). Part 2 also adds suites of its own: `ipc:home` (2), `ipc:keyword` (6), `ipc:lua` (4), the contract
1.6 suites of `embed` (3 tests), and the groups `xwayland` (13) and `session` (2).

**Not ported** (19 test cases of the original files, in three places):

| Suite | Test cases | Reason |
|---|---|---|
| the cursor theme fixture test | 1 | it drives a fixture in a cursor format that was removed; HyperWM reads Xcursor themes only |
| custom layouts in Lua | 2 | written against the reference's layout API; HyperWM's Lua layouts (`hyperwm.layout`, part 2) are tested in `crates/compositor/tests/lua_api.rs` |
| the Lua configuration suite | 16 | it tests the reference's own Lua configuration API; HyperWM's Lua (part 2, and since fleet 4 the settings themselves) is tested by `ipc:lua` and the compositor's `lua_scripting` and `lua_api` tests |

Individual tests that need Lua scripting are kept, with a skip reason, in the suites that otherwise run (section 2.8).

## 5. Part 2: fixes, findings and limits

HyperWM changes made for the suites in part 2, each with its root cause:

- **Headless-only binary.** The switch in `init_server` was a TODO and `Backend::start` made a primary allocator only
  for a backend with a DRM node, so the real binary always tried a seat, `/dev/dri` and nested Wayland. Now
  `HYPERWM_HEADLESS_ONLY=1` or `--headless` selects the headless backend alone with the headless allocator (section
  2.2). The no-buffers case that part 1 saw abort did not reproduce; `crates/compositor/tests/headless_only.rs` keeps
  a test that it survives an output, a window, a capture and every mode retry.
- **Pointer constraints.** The client's destroy handler held a pin on the constraint, so when
  `destroy_pointer_constraint` refreshed the controller the destroyed lock was still reachable and active and shadowed
  the `confine_pointer` rule; it is now detached before the refresh.
- **`ext_workspace` urgency.** The workspace state was sent only on creation and on an active change; it now follows
  every change of the urgent flag (set, cleared by focus, window closed or moved).
- **The keybind flake** was the harness's own race: its flag check tested for the file and then removed it, losing a
  flag written in between. The removal is the check now (also in `client-suites-b`); 24 of 24 runs of
  `input:keybinds` with four in parallel passed afterwards.
- **Primary selection from X11.** A new primary selection was cleared when the pointer-focused client had no primary
  selection device, which Xwayland never binds, so an X11 client's primary selection never reached Wayland clients. It
  now stays the seat's and goes to the next focused client with a device, as the clipboard does (a deliberate
  difference from the reference, which clears it).
- **`exec` in a HyperDE session.** The command went through HyperDE's `LaunchCommand` with only the launch variables,
  so the child missed `HYPERWM_INSTANCE_SIGNATURE`, `HYPERDE_SOCKET` and the session's `PATH`; it now gets the
  compositor's whole environment, as a direct spawn does.
- **Software cursor in captures.** A capture without the cursor still showed a software cursor, which was drawn into
  the frame before the mirror copy; it is drawn after the copy now.

Kept as the reference behaves (owner's decision): the fullscreen dispatcher on a window without the focus leaves no
window focused (the covered window is input-blocked and loses the focus, and nothing focuses the new fullscreen window
until the pointer moves). The reference skips `window_that_goes_fullscreen_becomes_active` and
`window_goes_fullscreen_and_receives_cursor_focus` ("This functionality seems broken"); the harness skips them with
that reason, and the compositor test in `crates/compositor/tests/fullscreen.rs` pins the behaviour. Also the owner's: the 1 px margin of `wp_pointer_warp`
(`pointer_warp_margin` asserts it) and the seat-wide cancellation of client touches by a touchscreen edge swipe
(`workspace_swipe_touch_consumed_after_cancel` asserts it).

Limits:

- Rendering: the software driver of the machine exports linear images, so headless outputs have buffers and every
  `Need::Render` test runs. Where it cannot, or with `--no-render`, those tests are skipped with their reason, and the
  real binary refuses to start its instance with "cannot render".
- The probe still works around non-public items (section 2.3): the input manager's modifier field, the keyboard's state
  sharing flag, the special swipe's session fields, the elements of a render pass and the slide-state flag of an
  animated variable.
- HyperWM starts Xwayland with the compositor (no lazy mode); X11 drag and drop is not covered.
- Miri is not run: the toolchain has no Miri component and adding it is a download.
- The compositor's own tests open Unix sockets under the target directory; a checkout or target directory with a
  long path can exceed the 108 bytes of a socket address (the tests then fail with `SUN_LEN` or "dbus-daemon printed
  no address"). The runner refuses such a private root itself.

## 6. Licence

The harness and the suites are written from an integration suite under the BSD-3-Clause licence. Its notices are in
`NOTICE` and `LICENSES/`, and a file written from it starts with `SPDX-License-Identifier: BSD-3-Clause` and
`Copyright notices: see NOTICE and LICENSES/.` in its comment syntax. `cargo xtask license-check` covers the files.

## 7. Numbers

The integration runs at the end of part 2: the workspace built offline and locked into one target directory (clippy
clean with `-D warnings`, every other gate green), then every group run by one `hyperwm-acceptance run --jobs 3`
invocation, twice in a row (run ids `qzwn` and `ny58`), with identical results.

| Group | Registered | Pass | Fail | Skip | Timeout | Error |
|---|---|---|---|---|---|---|
| `smoke` | 16 | 16 | 0 | 0 | 0 | 0 |
| `probe` | 11 | 11 | 0 | 0 | 0 | 0 |
| `clients` | 15 | 15 | 0 | 0 | 0 | 0 |
| `embed` | 14 | 14 | 0 | 0 | 0 | 0 |
| `window` | 43 | 41 | 0 | 2 | 0 | 0 |
| `scrolling-a` | 25 | 25 | 0 | 0 | 0 | 0 |
| `scrolling-b` | 24 | 24 | 0 | 0 | 0 | 0 |
| `workspaces` | 27 | 27 | 0 | 0 | 0 | 0 |
| `tiling` | 29 | 29 | 0 | 0 | 0 | 0 |
| `layouts` | 37 | 36 | 0 | 1 | 0 | 0 |
| `input` | 45 | 43 | 0 | 2 | 0 | 0 |
| `focus` | 28 | 28 | 0 | 0 | 0 | 0 |
| `ipc` | 29 | 29 | 0 | 0 | 0 | 0 |
| `protocols-a` | 10 | 10 | 0 | 0 | 0 | 0 |
| `protocols-b` | 8 | 8 | 0 | 0 | 0 | 0 |
| `protocols-c` | 6 | 6 | 0 | 0 | 0 | 0 |
| `xwayland` | 13 | 13 | 0 | 0 | 0 | 0 |
| `session` | 2 | 2 | 0 | 0 | 0 | 0 |
| **Total** | **382** | **377** | **0** | **5** | **0** | **0** |

Every skip is a fixed `skip` reason (section 2.8); no test was skipped for a missing need, so every `Need::Render`
test ran. The two fullscreen tests of section 5 failed in the two full runs and are fixed skips since (the reference
skips them too); a run of the `window` group afterwards gives 41 pass and 2 skips. Part 1's other two failures (`native_pointer_lock_overrides_confine_rule`,
`xdg_activation_workspace_urgent`) pass, and so does part 1's fourth skip (`window_update_state_callback_mutation`).
The keybind flake did not recur. No run summary reports a swept process, and `pgrep -fa` for the workspace path is
empty after the runs.

Part 1's final runs (`rh4c`, `o26c`) for comparison: 352 registered, 344 pass, 4 fail, 4 skip.

**Round r1.** The group `embed` has 19 registered tests since, 387 in all. The integration of the round ran every
group with one `hyperwm-acceptance run --jobs 3` (run id `xhzs`) and the groups `input`, `focus`, `window` and `embed` a
second time (run id `mkxz`), with identical results:

| Group | Registered | Pass | Fail | Skip | Timeout | Error |
|---|---|---|---|---|---|---|
| `embed` | 19 | 19 | 0 | 0 | 0 | 0 |
| every other group | 368 | 363 | 0 | 5 | 0 | 0 |
| **Total** | **387** | **382** | **0** | **5** | **0** | **0** |

The other groups give the numbers of the table above. In run `xhzs` the group process of `scrolling-a` ended without
an exit code after all its 25 tests had passed (the session bus wrapper ended by a signal); a run of that group on its
own gave exit 0 and 25 passes.

What the round's checks showed while they were written. The four tests of `shell_pointer_input` fail exactly as the
first logins did when `input_layer_at` answers the contract's default (the desktop layer everywhere): the press over a
window and the press to the fullscreen client fail, and the panel test fails on its `floor` check. Under load,
`press_on_panel_over_window_is_shells` once met the window's placement before the move of `moveactive` had reached it
(the floating window's input follows its animated position), so the four tests wait for the layer they expect before
they press. `shell_animation` first failed on its second half: the output kept rendering at its refresh rate after the
shell stopped asking. A trace of the frame requests showed the compositor's notification overlay as the cause: the
compositor's own startup notifications (no session desktop name, no dialog helper and no watchdog in this
environment) are drawn for 15 s and ask for every frame while they are shown, as they should. The test now dismisses
them first (`dismissnotify`); after that the idle output renders nothing, the animating shell gets 60 renders in
1000 ms (30 are wanted; 58 under 32 busy loops on 16 cores), and the renders stop when it stops asking. With the
renderer's gate check of the frame fix removed, the same test fails with 1 render in 1000 ms, the first login's one
frame a second, so the check tells the bug from its fix.

**Lua settings (fleet 4 of the settings plan, 2026-12-30).** The groups run on Lua settings files (section 2): no
session bus, no dconf and no `DCONF_PROFILE` beside them. `focus:layer:layer_rule_extra_effect` writes its rule with
the plugin effect as a field of a `hyperwm.layer_rule` entry (the `layer-rules` list has open fields for the effects
plugins register at run time). The integration ran every group with one `hyperwm-acceptance run --jobs 3` (run id
`mjjl`): 387 registered, 382 pass, 0 fail, 5 skips (the fixed skips of section 2.8), no timeout and no error; every
group exited with 0.
