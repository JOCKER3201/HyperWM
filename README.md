# HyperWM

Version 0.0.1. HyperWM is a Wayland compositor and window manager in Rust. It
renders with Vulkan and keeps its settings in Lua files. Work in progress: this
tree holds the foundations, the platform libraries, the backend (with the
nested Wayland backend), the Vulkan core, the protocol core and surface model,
the configuration in Lua files (every compositor option and the list-valued
settings, layered from the user's files and the packaged defaults; `docs/CONFIG.md`), the compositor with the desktop model, the layouts, outputs,
keybinds, input and seat with gestures from HyperTK, the session managers,
every protocol the compositor implements, tablet mode, automatic rotation,
workspaces per monitor and the touch and input behaviours HyperDE needs; the
Vulkan renderer (passes, decorations, blur, window transformers, the shaders
compiled to SPIR-V, overlays, colour management and HDR), screen capture and
the screen-sharing portal, Xwayland, IPC, `hyperctl` and `start-hyperwm`; the
window overview (desks as rows over the wallpaper, a
desk's windows as a row of covers, a window menu with "Move to desktop" and a
close button; `docs/OVERVIEW.md`); kiosk outputs for screens that only show
one program (`docs/KIOSK.md`); home with the windows going under the desktop
instead of the desktop rising over them (`docs/HOME.md`); and HyperDE, the
session manager, with background apps that keep running after they leave the
overview, as on macOS, on zram, where only HyperTK apps, whose state is saved,
are stopped by the system (`docs/BACKGROUND.md`); Lua 5.5 as the configuration language, with scripts for
rules, binds that run functions, events and timers, and `hyperctl eval` and
`repl` (`docs/SCRIPTING.md`); `hyperctl keyword`, which changes settings at run
time in a layer above the files (`docs/KEYWORD.md`); and the acceptance harness, the
compositor tester (`docs/ACCEPTANCE.md`). The `hyperwm` binary starts on the
headless, null, DRM and nested Wayland backends and draws; with `--headless` or
`HYPERWM_HEADLESS_ONLY=1` it runs on the headless backend alone.

## What exists

| Crate | What it is |
|---|---|
| `crates/utils` (`hyperwm-utils`) | The pointer model (`Sp`, `Wp`, `Up`, `Mut`, ...), signals, math and regions (native pixman region32), animation, event loop, os, string, cli, i18n, path and state helpers, with their tests |
| `crates/wayland-server` (`hyperwm-wayland-server`) | Pure Rust implementation of the libwayland server API: wire format, fd passing, event loop, display and sockets, clients, resources, globals, shm pools, support for generated wrappers |
| `crates/scanner` (`hyperwm-scanner`) | Generates server and client bindings from protocol XML, as a `build.rs` library and a CLI |
| `crates/drm` (`hyperwm-drm`) | The libdrm API subset the backend uses, on the kernel DRM uapi |
| `crates/protocols` (`hyperwm-protocols`) | Bindings generated at build time from the 65 vendored protocol XML files (wayland, wayland-protocols 1.49, HyperWM's own `hyperwm-*` protocols and the bundled third-party protocols); its tests check the tables against the XML and run a generated client against the generated server over a socketpair |
| `crates/xkb` (`hyperwm-xkb`) | Keymap compiler and dump, rules and RMLVO builder, state, keysyms and Compose, following libxkbcommon 1.13.2; uses the system's xkeyboard-config at runtime |
| `crates/seat` (`hyperwm-seat`) | Seat sessions as libseat from seatd 0.9.3 offers them: the seatd backend, the logind/elogind backend over D-Bus (zbus) and the noop backend |
| `crates/displayinfo` (`hyperwm-displayinfo`) | EDID, CTA-861, DisplayID, CVT and GTF, following libdisplay-info 0.3.0 with the DisplayID v2 data blocks of 0.4.0; PNP vendor names come from the system's hwdata at runtime |
| `crates/icc` (`hyperwm-icc`) | The ICC profile loader with its own matrix/TRC transform engine in place of lcms2 |
| `crates/eis` (`hyperwm-eis`) | The server side of libei 1.6.0 (libeis): the emulated input protocol |
| `crates/backend` (`hyperwm-backend`) | Backend orchestration, frame scheduler, logger, session (libseat, device enumeration and hotplug, libinput glue), input, output and buffer abstractions with attachments, the DRM dumb, GBM and Vulkan allocators and the swapchain, the headless and null backends, the nested Wayland backend on HyperTK's Wayland client core, and the DRM backend (props, connectors, CRTCs and planes, atomic and legacy commits, the commit thread and async commits, page flips, leases, gamma, CTM, HDR, VRR, multi-GPU blits through a Vulkan renderer) |
| `crates/drm-mock` (`hyperwm-drm-mock`) | An in-process mock DRM device behind `hyperwm-drm`'s device hook: it emulates every DRM ioctl the backend uses (resources, properties, dumb buffers, framebuffers, atomic and legacy commits with the kernel's checks, page-flip events, leases, syncobjs), plus fixture sysfs trees, a fake seat and an EDID builder, so the DRM backend's end-to-end tests never open a real device |
| `crates/vulkan` (`hyperwm-vulkan`) | The Vulkan core under the renderer: `ash` with libvulkan opened at run time, device selection by DRM node, queues, memory, images and buffers, dmabuf import and export with DRM format modifiers, explicit sync (sync_file export, import and merging, timeline semaphores, DRM syncobjs and the syncobj capability check), implicit sync on dmabufs, one device for the whole process (the embedded shell takes a clone of the compositor's context or adopts its device), framebuffers, the renderer's layer (barriers and dynamic rendering, pipelines, samplers, uniform rings, descriptor pools, uploads, mip chains, read-back), the pipeline cache, the DRM fourcc format table, the colour-management shader helpers (GLSL compiled to committed SPIR-V by `cargo xtask shaders`) and the NVIDIA static-TLS workaround |
| `crates/graphics` (`hyperwm-graphics`) | Colour code: RGB, HSL, OKLab, XYZ, white-point adaptation and primaries conversion matrices |
| `crates/xcursor` (`hyperwm-xcursor`) | Xcursor file and theme reader with `Inherits` |
| `crates/lineedit` (`hyperwm-lineedit`) | Line editor that replaces GNU readline for hyperctl: `readline`, `add_history`, history and editing keys, terminal restore on exit, Ctrl-C, Ctrl-Z and fatal signals |
| `crates/config` (`hyperwm-config`) | The 417 option definitions with their types, ranges and defaults, the layouts and identities of the list-valued settings (rules, binds, animations, gestures, ...), the catalogue for `hyperwm.lua`, the packaged defaults `data/defaults/hyperwm.lua`, the generated key reference (`cargo xtask luameta`) and the table of dispatchers in the classic syntax |
| `crates/compositor` (`hyperwm-compositor`) | The compositor as a library (protocol implementations, the configuration manager on the Lua files, dispatchers, helpers, logging, event bus, animation, event loop, the compositor object) and the standalone window manager `hyperwm`, which starts on the headless, null and DRM backends; since fleet Desktop also the desktop model (windows, layer surfaces, popups, groups, rules, workspaces, monitors), the layouts (dwindle, master, monocle, scrolling, floating), keybinds and hotkeys, input and seat (devices, pointer and cursor, touch, tablets, constraints, text input and the input method, gestures recognised by HyperTK's `hypertk-gestures`), fullscreen, permissions, the session lock, ANR, the bell, the remaining protocols, tablet mode, automatic rotation and workspaces per monitor (docs/DESKTOP.md); since fleet Overview also the overview's glue in `src/overview/` (model adapter, manager, actions, input route, keyboard focus, the built-in navigation gesture, the `overview` dispatcher, theme, text measurer and app identities; docs/OVERVIEW.md); since fleet Picture and tools the Vulkan renderer in `src/render/` (shaders in `crates/compositor/shaders`, user screen shaders compiled at run time with naga, text on HyperTK's `hypertk-text`), the overview's pass element, the embedded shell's drawing, window textures and transforms, screen capture, Xwayland, IPC (socket1 and socket2), the kiosk outputs, home and the background state (docs/PICTURE.md) |
| `crates/embed` (`hyperwm-embed`) | The interface through which the shell runs inside the compositor: types and traits only, contract version 1.10 (docs/ARCHITECTURE.md, section 2; 1.10 adds `Host::set_shell_theme`, through which the shell hands the overview its theme values; 1.3 adds the overview's element roles, output styles, overlay flags and events, docs/OVERVIEW.md section 7; 1.4 adds home, where the windows go under the desktop, docs/HOME.md section 4; 1.5 adds `WindowInfo::background` and the shell's file descriptor watches and timers on the compositor's event loop; 1.6 adds typed options (`Host::option`), the effective workspace rules (`Host::workspace_rules`) and the shell's transient per-output layout and gaps (`Host::set_output_overrides`), for the shell that runs only embedded); the compositor's side, with panic isolation and restarts, input offered to the shell before clients and shell elements as focus targets, is `crates/compositor/src/embed/` |
| `crates/overview` (`hyperwm-overview`, Apache-2.0) | HyperWM's window overview: begun with hyper-shell's recents and the window side of its gesture navigation (which follow AOSP Launcher3), redesigned by the fleet Overview 2 as HyperWM's own design. The desk model with pending desks and ranges, desks as rows stacked vertically and a desk's windows as a row of covers with a perspective, springs and the windows' flights from their places to their covers, the per-output state machine, pointer and touch input with an axis lock, two wheel axes, the key map, the window menu ("Move to desktop" without following) and the close button, navigation outcomes from hypertk-gestures, and the overview scene as plain data (groups with projective transforms, rounded rectangles, borders, shadows, window surfaces, images, symbols and text runs) that the renderer's pass element draws over the wallpaper (docs/OVERVIEW.md) |
| `crates/hyperde-dbus` (`hyperde-dbus`) | The D-Bus interface between HyperDE and the shell (end-session dialog, inhibitors, screen shield, the memory dialog), the background apps' interfaces (`org.hyperde.Apps`, `org.hyperde.AppState`), the zram helper's `org.hyperde.Memory1`, and the inhibitor interfaces HyperDE answers for applications, with their introspection XML |
| `crates/test-client` (`hyperwm-test-client`) | Test support: the generated client bindings and a minimal client runtime for in-process protocol tests |
| `crates/x11` (`hyperwm-x11`) | Xwayland's X11 layer on x11rb 0.14 (pure Rust): atoms, ICCCM and EWMH helpers, cursors, an xcb-errors substitute, and an in-process fake X server for tests |
| `crates/ctl` (`hyperwm-ctl`) | The IPC client library and the `hyperctl` binary |
| `crates/start` (`hyperwm-start`) | The watchdog that launches HyperWM, restarts it and falls back to safe mode (`start-hyperwm`) |
| `crates/pipewire-stream` (`hyperwm-pipewire-stream`) | A PipeWire video source stream (PipeWire 1.6.12's stream and client-node) on HyperTK's `hypertk-pipewire` |
| `crates/portal` (`hyperwm-portal`) | The ScreenCast, Screenshot, GlobalShortcuts and InputCapture portals for HyperWM (`xdg-desktop-portal-hyperwm`), with a configurable share picker |
| `crates/hyperde` (`hyperde`) | HyperDE, the session manager in Rust (`hyperde`): service supervision, `ctl`, logs, the activation environment without systemd, portals, the accessibility bus, XDG autostart, logout, shutdown and inhibitors over D-Bus, the session's settings in `hyperde.lua` and its packaged defaults, background apps in cgroups with napping, reclaim, a state store and an optional freezer |
| `crates/hyperde-config` (`hyperde-config`) | The catalogue of `hyperde.lua` (keys, types, defaults, live or next-login, the `services` list, the `portal` section), light enough for the portal and the settings application to link without the session manager |
| `crates/hyperde-zram` (`hyperde-zram`) | The privileged zram service `hyperde-zram` with `org.hyperde.Memory1`, its dinit, bus and polkit files; it reads only `/etc/hyperde/zram.conf` and links no Lua (`cargo xtask no-lua-check`) |
| `crates/lua` (`hyperwm-lua`) | The Lua 5.5 engine (mlua with the vendored interpreter, statically linked): the layered loader of `hyperwm.lua` and its modules (one fresh state per generation on the compositor's thread), `eval` and `repl`, the configuration API and a `Host` trait the compositor implements; the API modules on the compositor's state (events, queries, objects, notifications, timers, layouts in Lua) are compiled by the compositor (docs/SCRIPTING.md) |
| `crates/acceptance`, `crates/acceptance-*` (`hyperwm-acceptance*`) | The compositor tester: the runner `hyperwm-acceptance`, the launcher, the test probe, Wayland and X11 test clients, the embedded test shell, and 18 groups of suites, run against the real binaries in a private environment on the software Vulkan driver (docs/ACCEPTANCE.md); test-only, never packaged |
| `xtask` | `cargo xtask license-check`, `cargo xtask shaders [--check]` (GLSL to SPIR-V with naga), `cargo xtask luameta [--check]` (the LuaLS annotations and the key reference of `docs/CONFIG.md`), `cargo xtask no-lua-check` (the root helper links no Lua) and `cargo xtask dist` (the reproducible source tarball of the packages, docs/PACKAGING.md) |

`docs/MAP.md`, section 0, has the numbers, tests and exclusions of
each finished fleet (Foundation, Skeleton, Desktop, Overview, Overview 2, Picture and tools and Acceptance so far). The layout of
the list-valued settings is `crates/config/src/schema/lists.rs`
(docs/SKELETON.md section 4.8), and `docs/CONFIG.md` describes the settings
files and has the generated key reference.

Packages: cports templates for `hyperwm` and `hyperde-rust` (HyperDE, its zram
service and the session entries) live in the cports tree, described in
`docs/PACKAGING.md`; the source tarball is packed with `cargo xtask dist` when a
release is made. The shell (hyper-shell) runs only embedded in HyperWM and ships
in its own package. Not there yet: HyperTK's
side of the embedded desktop (the embedded backend, the shell's scene
elements, the share picker, the settings pages and the memory dialog). The
Wayland client core, the input stack, text and image decoding come from the
separate HyperTK project; D-Bus goes through the `zbus` crate. The input stack
(libevdev 1.13.7 and libinput 1.31.3 and the clean-room libudev
replacement) was written here and moved to HyperTK on 2026-12-26 as
`hypertk-evdev`, `hypertk-libinput` and `hypertk-uevent`; the backend and the
compositor use it by path (docs/ARCHITECTURE.md, section 4).
`docs/MAP.md` maps the crates and lists the fleets;
`docs/CONVENTIONS.md` holds the binding coding conventions and
`docs/API.md` the contract between the Wayland core and the scanner.

The code builds and behaves the same on musl and glibc (Linux only), with
stable Rust 1.99 or newer and no shell scripts or make.

## Build and test

```sh
cargo build
cargo fmt -p <crate> --check   # per workspace member; --all also walks the HyperTK path dependencies
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo xtask license-check
cargo xtask shaders --check
cargo xtask luameta --check
cargo xtask no-lua-check
cargo check --workspace --all-targets --target x86_64-unknown-linux-gnu
```

The input stack's tests, libinput's and libevdev's suites under
their original names, moved with it to HyperTK (`docs/MAP.md`, section 0,
has the numbers and exclusions). At run time hypertk-libinput reads
libinput's hardware quirks from `/usr/share/hypertk/libinput`, which the
`hyperwm` package installs; `LIBINPUT_QUIRKS_DIR` overrides it.

Tests never touch a running Wayland session, X server, PipeWire, D-Bus
session or system bus, real DRM or input devices, /dev/uinput, cgroups or
zram devices; temporary files and sockets live under Cargo's target
directory. D-Bus services run on a private dbus-daemon the test starts,
kernel interfaces of HyperDE on fake trees, Xwayland only against an
in-process compositor in a private namespace. The DRM backend is
tested on the mock DRM device of `hyperwm-drm-mock` with fixture sysfs trees
and a fake seat; nothing opens `/dev/dri` or becomes DRM master.

Vulkan tests run only on lavapipe, Mesa's software driver: the test targets
select it through the loader's environment before any instance exists and
disable implicit layers, so a plain `cargo test --workspace` never loads a
hardware driver. Without lavapipe those cases print
`skipped: lavapipe not installed` and pass; a case that needs an extension
lavapipe lacks prints `skipped: <extension>`. Tests that need a real GPU are
`#[ignore = "real GPU: <what>"]` and run only with
`HYPERWM_TEST_REAL_GPU=1`, on a machine with a GPU (for example
`HYPERWM_TEST_REAL_GPU=1 cargo test -p hyperwm-vulkan -p hyperwm-backend -- --ignored`).

The LuaLS annotations `crates/lua/meta/hyperwm-options.lua` and the key
reference in `docs/CONFIG.md` are generated from hyperwm-config by
`cargo xtask luameta`; `--check` fails when they are stale. Tests that read
settings run on files they write in a private `HYPERDE_CONFIG_DIR`, never on the
user's configuration.

## Acceptance

The compositor tester (`crates/acceptance*`, docs/ACCEPTANCE.md) runs the real
binaries, `hyperwm` headless-only among them, on the software Vulkan driver in a
private environment (`env -i`, private home and XDG directories, private
settings, state and defaults directories, a private session bus, an absent system bus, no seat), drives them over IPC
and with real Wayland and X11 clients, and starts the whole HyperDE session with
an embedded test shell:

```sh
PATH=/usr/bin:/bin cargo build --offline --locked -p hyperwm-acceptance
target/debug/hyperwm-acceptance build
target/debug/hyperwm-acceptance run --jobs 3      # every group; or a group, group:suite, group:suite:test
```

docs/ACCEPTANCE.md section 7 has the groups, the latest numbers and the tests
that carry a fixed skip reason.

## License

BSD-3-Clause, see `LICENSE`, except `crates/overview` (`hyperwm-overview`),
which derives from hyper-shell's own code (Apache-2.0, following AOSP Launcher3) and
is Apache-2.0 (`LICENSES/Apache-2.0.txt`); `NOTICE` names hyper-shell, AOSP,
the other sources it follows and the HyperTK crates HyperWM links. Only
permissively licensed code and dependencies are used. Parts are derived from
BSD-3-Clause, MIT and Apache-2.0 projects and implement the libwayland, libdrm,
pixman and Linux DRM uapi interfaces (MIT); `NOTICE` lists each project with its
licence and copyright, and vendored protocol XML and test data keep their
notices. The input stack in HyperTK derives from libinput and libevdev (MIT) and
vendors libinput's hardware quirks; HyperWM's binaries link it, so `LICENSES/`
keeps both notices. All license texts are in `LICENSES/`.
