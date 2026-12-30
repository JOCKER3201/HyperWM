# HyperWM map

Scope: the crates of HyperWM, what each fleet built and the numbers it finished
with, the third-party libraries HyperWM replaces and the fleets still to come.

Line counts were measured with `wc -l` over the Rust sources (and over the GLSL
for the shaders).

How code is written is fixed in `docs/CONVENTIONS.md`; the Wayland core and
scanner contract is `docs/API.md`.

## 0. Status of the foundations

### This round: the settings move to Lua (fleet 4 of the settings plan, 2026-12-29)

What changed, and why. Until now HyperWM kept its settings in dconf (the 417
options and the twelve lists as GSettings keys), HyperDE kept its own in a TOML
file and in a second dconf schema, and Lua was a side channel that dconf could
not express (a script key, a runtime layer). The owner decided that all desktop
settings are Lua files. The reasons: one place and one syntax for options, lists
and code; a file can be read, versioned, commented and copied without a
database or a D-Bus service; the settings application can show where every value
comes from and edit exactly that literal; and HyperWM no longer needs dconf or
GSettings schemas to start.

- **Files.** `hyperwm.lua`, `hyper-shell.lua` and `hyperde.lua` in
  `~/.config/HyperDE/`, each with a module directory `<file>.d/`. Priority: the
  modules, where the earlier name wins (`00-` beats `99-`), then the main file,
  which is the only file the settings application writes, then the packaged
  mode defaults, the packaged defaults and the built-in values
  (docs/CONFIG.md).
- **hyperwm-config** (`crates/config`) drops the GSettings schema, its generator
  and the first-launch defaults text. It keeps the option table, the list
  layouts and the classic conversion, and adds the catalogue and list identities
  for hypertk-luaconf, and
  the packaged `data/defaults/hyperwm.lua`. `cargo xtask luameta` generates the
  LuaLS annotations and the key reference of docs/CONFIG.md; `cargo xtask gschema`
  is gone.
- **hyperwm-lua** (`crates/lua`) loads the files as layered generations: per-file
  environments, the `require` rules, per-file records, last good settings,
  `remove` and `reset_list`, and a `RecordingHost` for offline checks and tests.
- **hyperwm-compositor** (`crates/compositor`): `config/dconf/` became `config/`
  (`LuaConfigManager`; `hyperctl status` reports `configProvider: lua`); the
  watcher is hypertk-luaconf's; the runtime layer keeps `hyperctl keyword` and
  eval above the files; `configsources` and `configfiles` report where each value
  comes from; the overview reads its theme from the shell's push or leniently
  from `hyper-shell.lua`.
- **hyperde** (`crates/hyperde`) reads `hyperde.lua` (the TOML parser, the dconf
  defaults and `compile-defaults` are gone; HyperDE's defaults for `hyperwm.lua`
  are `data/defaults/hyperde/hyperwm.lua`, and in a HyperDE session they replace
  HyperWM's standalone defaults, as the owner decided after the fleet:
  `hyperwm_config::luaconf::hyperwm_plan` leaves the standalone file out of the
  plan, so a HyperDE login gets none of its binds, decoration or animations),
  and follows it live. The portal reads the
  `portal` section of `hyperde.lua`.
- **New crates:** `hyperde-config` (the catalogue of `hyperde.lua`, light enough for
  the settings application and the portal) and `hyperde-zram` (the root helper,
  which links no Lua; `cargo xtask no-lua-check` guards that).
- **Embedding contract 1.10:** `ShellTheme` and `Host::set_shell_theme`
  (docs/ARCHITECTURE.md).
- **No migration.** Settings kept in dconf or in the TOML files are not read:
  every program starts from the packaged defaults and the user's Lua files
  (docs/CONFIG.md section 12).
- **dconf stays** as a soft dependency: HyperWM writes the GNOME cursor keys; the
  shell bridges its settings to dconf for GTK applications.

- **The integration** (2026-12-30) closed what the units left open: a layout a
  file registers is staged until its generation is committed (the engine's new
  live hook), so a reload no longer refuses it as already registered; the
  `layer-rules` list has open fields for the effects plugins register at run
  time (a `hyperwm.layer_rule` entry carries them; `keyword layerrule` still
  takes only the list's own fields); `remove()` takes the empty key of a
  modifier-only bind identity; `hyperwm_config::values::all_config_values` is
  re-exported as contract C.3 names it; the portal's sample and man page describe
  the `portal` section of `hyperde.lua`; `hyperde-zram.8` moved to its crate. New tests: every identity `j/configsources`
  reports removes its entry (contract C.2), the `configerrors` prefix, the layers,
  `reload` and the last good record in the real binary.

Where the fleet sections below still say dconf, GSettings or the gschema, they
report what that fleet built at the time.

| Crate | Role | State |
|---|---|---|
| `hyperwm-utils` (`crates/utils`) | the pointer model, signals, math, animation, event loop and helpers | complete: animation, cli, event loop (epoll backend), i18n, macros, math (with a native implementation of the pixman region32 code), memory, misc, os, path, signal, state, string, utils; every module has its tests. There is no kqueue backend |
| `hyperwm-wayland-server` (`crates/wayland-server`) | the server half of libwayland (MIT) | wire format, connection (SCM_RIGHTS), event loop, display, sockets, clients, resources, globals and registry, the hand-written `wl_display`/`wl_registry`/`wl_callback`, protocol logger and `WAYLAND_DEBUG`, shm pool with the SIGBUS guard, `wrapper` support for generated code |
| `hyperwm-scanner` (`crates/scanner`) | the protocol code generator | server and client generation (library for `build.rs` plus a CLI), golden files for wayland.xml and xdg-shell.xml, generated server code tested against the real core |
| `hyperwm-drm` (`crates/drm`) | the libdrm API subset the backend uses (MIT), kernel DRM uapi | ioctls through rustix, KMS objects, properties, atomic and legacy commits, events, leases, fourcc and modifiers, sysfs device enumeration; since Foundation also the device hook, `drm_mmap` and the drmSyncobj API. Not exercised against a real device by the tests; the backend tests run it against hyperwm-drm-mock |
| `hyperwm-protocols` (`crates/protocols`) | generated bindings | `build.rs` generates both sides of the 65 vendored protocol XML files (wayland, wayland-protocols, the wlr, KDE and ext protocols, HyperWM's own `hyperwm-*` protocols and the bundled third-party protocols) and of HyperWM's own description of the KDE server decoration protocol (`protocols/hyperwm/kde-server-decoration.xml`); the library exposes the server side and `INTERFACES`, the table of every interface. An integration test runs the generated client against the generated server over a socketpair (registry, binds, surface, shm buffer, commit, sync) |
| `xtask` | - | `cargo xtask license-check` (license allowlist plus the forbidden-crate list); since Foundation also `shaders [--check]` (GLSL to committed SPIR-V with naga); `gschema [--check]` was replaced in fleet 4 by `luameta [--check]` (the LuaLS annotations and the key reference of docs/CONFIG.md) and `no-lua-check` (the root helper links no Lua), and `dist` came with Acceptance |

B1 (platform leaf libraries) is done:

| Crate | Role | State |
|---|---|---|
| `hyperwm-xkb` (`crates/xkb`) | libxkbcommon 1.13.2's role (MIT) | keymap compiler (text v1 and v2, hand-written recursive-descent parser), keymap dump, rules and the RMLVO builder, state, keysyms and case mappings, Compose. Keymap dumps match the reference files. xkeyboard-config is searched at runtime as libxkbcommon does. Not included: the keymap-file-iterator tool and part of libxkbcommon's tests (most of state.c and keyseq.c, about 12 buffercomp.c cases, keymap.c, modifiers.c, merge_modes, utils-text, extensions-directories, introspection) |
| `hyperwm-seat` (`crates/seat`) | libseat from seatd 0.9.3 (MIT) | libseat API with the seatd backend (wire protocol and fd passing), the logind backend on zbus (systemd-logind and elogind) and the noop backend. Not included: the builtin backend (an embedded seatd server, off by default) |
| `hypertk-uevent` (HyperTK's `crates/uevent`; written here in B1 as `hyperwm-uevent`, moved on 2026-12-26) | clean-room libudev replacement | sysfs enumeration and devices, the optional udev database under /run/udev, netlink monitor for kernel and daemon messages, input classification computed from sysfs bitmaps when no udev daemon runs (ID_INPUT, ID_INPUT_MOUSE, _TOUCHPAD, _TOUCHSCREEN, _TABLET, _TABLET_PAD, _JOYSTICK, _KEY, _KEYBOARD, _ACCELEROMETER, _POINTINGSTICK, _SWITCH). Written from kernel and libinput documentation only, except `src/libinput_rules.rs`, which follows libinput's udev/ helpers and rules (MIT) and computes LIBINPUT_DEVICE_GROUP and LIBINPUT_FUZZ_xx without a daemon. Missing without a daemon: ID_PATH, ID_INPUT_TRACKBALL, ID_INPUT_TOUCHPAD_INTEGRATION and the other hwdb-derived properties (size properties) |
| `hyperwm-displayinfo` (`crates/displayinfo`) | libdisplay-info 0.3.0's role (MIT) | EDID, CTA-861, DisplayID 1 and 2 (with the DisplayID v2 data blocks and their CTA-861 data blocks from 0.4.0, where OLED laptop panels declare HDR), CVT, GTF, the info API the backend uses; all EDID print tests. PNP vendor names are read from the system's hwdata pnp.ids at runtime; without it the raw three-letter code is kept. Not included: the di-edid-decode tool |
| `hyperwm-icc` (`crates/icc`) | ICC profile loader with its own matrix/TRC engine in place of lcms2 | ICC v2/v4 parsing, the 3D LUT, primaries, white point and vcgt. Not supported: LUT-based profiles (A2B/B2A), which are rejected with an error |
| `hyperwm-eis` (`crates/eis`) | the server side of libei 1.6.0 (MIT) | EIS context, socket and fd backends, handshake, seats, devices and capabilities, regions, keymap fd passing, ping/pong, the event queue; protocol code generated by `build.rs` from the vendored protocol.xml. Not included: the ei client library and liboeffis |

B2 (libinput) is complete (finished by batch B2b). Since 2026-12-26 its crates live in HyperTK as
`hypertk-evdev` and `hypertk-libinput` (ARCHITECTURE.md section 4); the `crates/...` paths in this part
of section 0 are in that repository:

| Crate | Role | State |
|---|---|---|
| `hypertk-evdev` (HyperTK's `crates/evdev`; written here in B2 as `hyperwm-evdev`) | libevdev 1.13.7's role (MIT) | device state, capabilities, abs info, slots, grab, LEDs, clock id, the read loop with SYN_DROPPED resync, name tables generated from the kernel uapi headers; libevdev's tests are matched by name. `SimDevice` is an in-process simulated device that replaces libevdev-uinput in tests: it emulates the documented behavior of the kernel's input core, uinput, the evdev client buffers and the sysrq input filter (no kernel code involved). Not included: libevdev-uinput (creating /dev/uinput devices) |
| `hypertk-libinput` (HyperTK's `crates/libinput`; written here in B2 as `hyperwm-libinput`) | libinput 1.31.3's role (MIT) | named `hyperwm-libinput`, now `hypertk-libinput`, so it never collides with the denylisted crate name `input`. Context, event queue and the public API, path and udev seats on hypertk-uevent, quirks (libinput's data files are vendored unchanged in `crates/libinput/quirks/`; the runtime default is `/usr/share/hypertk/libinput`, or the build-time `HYPERTK_LIBINPUT_QUIRKS_DIR`, and `LIBINPUT_QUIRKS_DIR` overrides it at runtime as libinput does; tests read the vendored directory), timers, the plugin system with the built-in plugins (button debounce, mouse wheel, low-resolution wheel, tablet double tool, eraser button, forced tool, proximity timer), evdev core and fallback dispatch (keyboard, pointer, buttons, wheels, switches, touch), the touchpad dispatch with tap, edge and two-finger scroll, soft buttons and clickfinger, palm and thumb detection, the gesture state machine and device pairing, middle-button emulation, every pointer acceleration filter (bit-identical to libinput's filters on a golden sequence), the custom acceleration API, tablet, pad and totem dispatches. The litest harness runs on `SimDevice` plus a fixture sysfs tree |

Left out of B2 on purpose (each explained in a comment in the code): the
Lua plugin runtime (libinput-plugin-lua), mtdev (protocol-A touch devices),
libwacom (tablets and touchpads take libinput's no-libwacom branches; no tool
names, no pad LED groups from the database, no rotation of reversible Wacom
touchpads), the debug tools (tools/) and libevdev-uinput.

Quirks: libinput 1.31.3's `quirks/` directory is vendored byte for byte in
HyperTK's `crates/libinput/quirks/` (see `VENDORED.md` there). A HyperTK package installs it as
`/usr/share/hypertk/libinput`, the compiled-in default (a build can change it
with `HYPERTK_LIBINPUT_QUIRKS_DIR`); `LIBINPUT_QUIRKS_DIR` overrides it at
runtime and `/etc/libinput/local-overrides.quirks` is read as libinput does. The
tests read only the vendored directory; nothing reads `/usr/share/libinput`.

libinput's and libevdev's tests, matched by exact START_TEST name in the Rust test target named
after the test file (excluded = present with `#[ignore = "<reason>"]`,
or for test-plugins-lua.c without a target at all):

| Test file | Rust target | Total | Present | Excluded |
|---|---|---|---|---|
| libinput test/litest-selftest.c | `litest_selftest.rs` | 51 | 48 | 3 |
| libinput test/test-device.c | `test_device.rs` | 58 | 58 | 0 |
| libinput test/test-gestures.c | `test_gestures.rs` | 41 | 41 | 0 |
| libinput test/test-keyboard.c | `test_keyboard.rs` | 13 | 13 | 0 |
| libinput test/test-log.c | `test_log.rs` | 5 | 5 | 0 |
| libinput test/test-misc.c | `test_misc.rs` | 16 | 16 | 0 |
| libinput test/test-pad.c | `test_pad.rs` | 31 | 29 | 2 |
| libinput test/test-path.c | `test_path.rs` | 26 | 26 | 0 |
| libinput test/test-plugins-lua.c | none | 25 | 0 | 25 |
| libinput test/test-pointer.c | `test_pointer.rs` | 86 | 86 | 0 |
| libinput test/test-quirks.c | `test_quirks.rs` | 53 | 53 | 0 |
| libinput test/test-switch.c | `test_switch.rs` | 33 | 33 | 0 |
| libinput test/test-tablet.c | `test_tablet.rs` | 133 | 128 | 5 |
| libinput test/test-totem.c | `test_totem.rs` | 15 | 15 | 0 |
| libinput test/test-touch.c | `test_touch.rs` | 35 | 31 | 4 |
| libinput test/test-touchpad-buttons.c | `test_touchpad_buttons.rs` | 58 | 58 | 0 |
| libinput test/test-touchpad-tap.c | `test_touchpad_tap.rs` | 98 | 98 | 0 |
| libinput test/test-touchpad.c | `test_touchpad/` (part_a, part_b) | 179 | 178 | 1 |
| libinput test/test-trackball.c | `test_trackball.rs` | 8 | 8 | 0 |
| libinput test/test-trackpoint.c | `test_trackpoint.rs` | 12 | 12 | 0 |
| libinput test/test-udev.c | `test_udev.rs` | 17 | 17 | 0 |
| libinput test/test-utils.c | `test_utils.rs` | 64 | 49 | 15 |
| **libinput** | | **1057** | **1002** | **55** |
| libevdev test/test-context.c | `test_context.rs` | 6 | 6 | 0 |
| libevdev test/test-event-codes.c | `test_event_codes.rs` | 13 | 13 | 0 |
| libevdev test/test-event-names.c | `test_event_names.rs` | 17 | 17 | 0 |
| libevdev test/test-int-queue.c | `test_int_queue.rs` | 9 | 9 | 0 |
| libevdev test/test-kernel.c | `test_kernel.rs` | 3 | 3 | 0 |
| libevdev test/test-libevdev-events.c | `test_libevdev_events.rs` | 35 | 35 | 0 |
| libevdev test/test-libevdev-has-event.c | `test_libevdev_has_event.rs` | 27 | 27 | 0 |
| libevdev test/test-libevdev-init.c | `test_libevdev_init.rs` | 18 | 18 | 0 |
| libevdev test/test-uinput.c | `test_uinput.rs` | 9 | 3 | 6 |
| **libevdev** | | **137** | **131** | **6** |

libinput's standalone tests outside the START_TEST suites are covered too:
test-builddir-lookup.c (`test_builddir_lookup.rs`), test-library-version.c
(`test_library_version.rs`) and test_quirks_files.py (`test_quirks_files.rs`).
Not covered, because they check C headers, the compiler, the linker, tools or
packaging: build-cxx.cc, build-pedantic.c, test-util-includes.c.in,
symbols-leak-test, the tool tests and check-leftover-udev-rules.sh
(libinput-test-deviceless is only a filtered run of the suites above).

The excluded tests and why:
- test-plugins-lua.c, all 25: there is no Lua plugin runtime.
- test-touch.c touch_protocol_a_init, touch_protocol_a_touch,
  touch_protocol_a_2fg_touch, touch_count_mtdev: need mtdev and protocol-A
  devices (libinput registers them only with HAVE_MTDEV).
- test-tablet.c tablet_rotation_left_handed,
  tablet_rotation_left_handed_while_in_prox,
  tablet_rotation_left_handed_while_touch_down,
  tablet_rotation_left_handed_add_touchpad, tablet_smoothing; test-pad.c
  pad_num_buttons_libwacom, pad_button_libwacom; test-touchpad.c
  touchpad_left_handed_rotation: libwacom only.
- test-utils.c array_for_each, strv_for_each_test, strv_append_test,
  strargv_test, list_test_insert, list_test_append, list_test_chain,
  list_test_foreach, list_test_first_last, streq_test, strneq_test,
  stringbuf_test, newtype_test, attribute_cleanup, macros_expand: tests of C
  utilities that Rust replaces (slice iterators, `Vec`, `String`, `==` and
  `str::get`, `std::env::args`, `std::io::Read`, tuple structs deriving `Ord`,
  `Drop`/`OwnedFd`/`File`, `macro_rules!`); each ignore names the replacement.
- litest-selftest.c zalloc_overflow, zalloc_max_size, zalloc_too_large:
  util-mem.h's zalloc is replaced by `vec![0; n]` and `Box::default()`.
- libevdev test-uinput.c test_uinput_create_device_invalid,
  test_uinput_check_devnode_bsd, test_uinput_check_syspath_bsd (libevdev-uinput
  API and FreeBSD lookups), test_uinput_create_device_from_fd,
  test_uinput_check_syspath_time, test_uinput_check_syspath_name (need
  /dev/uinput itself or the sysfs directory, name file and ctime the kernel
  creates under /sys/devices/virtual/input).

State at the end of B2 (finished by batch B2b):
- Touchpads are handled: `TpDispatch` implements `EvdevDispatch` and
  `evdev_mt_touchpad_create` returns it. Touch tracking, palm and thumb
  detection, tap, edge scroll, soft buttons, acceleration, the gesture state
  machine (hold, 2fg scroll, pinch, swipe, 3fg drag) and device pairing (dwt
  keyboards, trackpoints, lid and tablet-mode switches, external mice, tablet
  arbitration) are in place.
- Tests: the START_TESTs of libinput's test/test-*.c and libevdev's
  test/ are present under their exact names, each in the Rust test target named
  after its test file (table above); there is no `TODO` marker left
  in the three B2 crates. Calls that pass NULL or an
  out-of-range value to the C API are covered through entry points that take
  an `Option` or a raw integer (`libinput_path_create_context_opt`,
  `libinput_udev_create_context_opt`, `libinput_udev_assign_seat_opt`, the
  `quirks_get_*_opt` getters, the `*_raw` setters, `evdev_frame_unref(None)`).
  libinput's test/litest-selftest.c is in
  `crates/libinput/tests/litest_selftest.rs` (its three zalloc tests are
  `#[ignore]`d: `vec!` and `Box` replace util-mem.h); the harness has further
  self-tests of its own in `crates/libinput/tests/test_harness.rs`.
- `SimDevice` approximates a uinput device in-process; its known differences
  are explained in comments in `crates/evdev`: the packet size is estimated, there
  is no autorepeat timer, uinput's absinfo and slot validation is not
  emulated, and blocking reads return EAGAIN.
- The tap, gesture and touchpad tests wait for libinput's real timeouts as
  libinput's own tests do, so each of those targets runs for minutes and can turn flaky
  on a heavily loaded machine.
- hypertk-uevent's input classification matches what libinput expects of
  systemd's input_id for all litest device definitions
  (`crates/libinput/tests/test_input_classification.rs`). It is written from
  kernel and libinput documentation only; systemd's GPL source is never read,
  so exact agreement with input_id beyond those devices is not verified. Tags
  that no capability implies come from rules and data, not from the crate:
  ID_INPUT_TABLET on the touch part of Wacom tablets (libwacom's rules),
  ID_INPUT_TRACKBALL and ID_INPUT_TOUCHPAD_INTEGRATION (hwdb); they exist only
  when a udev database provides them.

The fleet Foundation is done (2026-12-25): the platform libraries HyperTK does not
supply, B4 (the backend core), B5 (the DRM backend), B6 (the Vulkan core) and the
dconf schema of every compositor option. Contracts, ownership and the as-built
notes are in `docs/FOUNDATION.md`.

| Crate | Role | Lines (src + tests) | Tests | State |
|---|---|---|---|---|
| `hyperwm-backend` (`crates/backend`) | backend orchestration, session, DRM/KMS, headless and null backends, allocators and swapchains (no nested Wayland backend yet) | 22,014 + 19,603 | 459 passed, 6 ignored | Backend, FrameScheduler, Logger, Session (libseat on hyperwm-seat, devices and hotplug on hypertk-uevent, libinput glue), Input, Output, OutputTiming, Buffer, Attachment, Shared, FormatUtils; the DRM dumb, GBM (libgbm opened at run time) and Vulkan allocators and the Swapchain; Headless and Null; the DRM backend (props, atomic and legacy commits, async commits, the commit thread, math, leases, gamma, CTM, HDR metadata, VRR, multi-GPU) with a renderer on hyperwm-vulkan |
| `hyperwm-drm-mock` (`crates/drm-mock`) | in-process DRM device | 7,763 + 4,607 | 100 passed | in-process DRM device behind hyperwm-drm's device hook (`crates/drm/src/hook.rs`): every DRM ioctl of hyperwm-drm's uapi is emulated, atomic commits get the kernel's plane and CRTC checks, page-flip and vblank events are delivered deterministically by `complete_page_flips`; fixture sysfs trees, a fake libseat, an EDID builder. Dev-dependency of backend and vulkan only |
| `hyperwm-vulkan` (`crates/vulkan`) | Vulkan core; colour-management shader helpers (BSD-3) | 8,569 + 5,097 (+ 674 GLSL) | 118 passed, 10 ignored | loader through `ash` with `loaded` (libvulkan.so.1 opened at run time), driver policy (System, LavapipeOnly, Forbidden), device selection by DRM node and per-GPU context sharing, queues, memory, images and buffers, dmabuf import and export with DRM format modifiers (disjoint planes included), sync_file, timeline semaphores and DRM syncobj timelines, framebuffers with release fences, the persistent pipeline cache, the DRM fourcc table, CM transfer functions and primaries with their GLSL compiled to committed SPIR-V (`cargo xtask shaders`), and the static-TLS slack for drivers built with initial-exec TLS. The Vulkan core under the later renderer (Picture and tools) |
| `hyperwm-graphics` (`crates/graphics`) | colour types and conversions (BSD-3) | 429 + 1,047 | 42 passed | Color (RGB, HSL, OKLab), XYZ and xy, white adaptation, primaries conversion matrices |
| `hyperwm-xcursor` (`crates/xcursor`) | Xcursor file and theme reader | not counted separately | its own tests | the Xcursor reader with theme inheritance (`Inherits`); the cursor theme format of an earlier fleet was removed |
| `hyperwm-lineedit` (`crates/lineedit`) | HyperWM readline replacement for hyperctl | 2,655 + 2,550 | 160 passed | `readline`, `add_history`, `LineEditor` over injectable input and output, `History`, Emacs editing keys, reverse search, Ctrl-C, Ctrl-Z and terminal restore on fatal signals; tested on ptys. GNU readline (GPL) is never read |
| `hyperwm-config` (`crates/config`) | the option table and, until fleet 4, the dconf schema (BSD-3) | 6,923 + 1,703 | 39 passed | the 407 option definitions with types, defaults, ranges and choices, and the GSettings schema `crates/config/data/org.hyperde.hyperwm.gschema.xml` with 407 keys (36 enums), generated and checked by `cargo xtask gschema [--check]`; it compiles with `glib-compile-schemas --strict` |

This fleet also added to existing crates: `crates/drm` the device hook, `drm_mmap`, the drmSyncobj API and fd based device lookups (tests `hook.rs` and `uapi_additions.rs`; hyperwm-drm now has 42 tests), and `xtask` the `shaders` and `gschema` tasks (xtask now has 20 tests).

Backend tests, each in the Rust target named after the area it covers:

| Rust target | State |
|---|---|
| `crates/backend/tests/attachments.rs` | passes |
| `crates/backend/tests/output.rs` | passes |
| `crates/backend/tests/commit_thread.rs` | passes |
| `crates/backend/tests/simple_window.rs` | `#[ignore]`: needs the nested Wayland backend and a host compositor (passes since Picture and tools, against an in-process host) |

Every unit wrote its own tests; expected values come from the specifications and the kernel
uapi.

Testing without hardware: the DRM backend's end-to-end tests (start,
modeset, page flips, cursor, VT switch, hotplug, leases, gamma, CTM, HDR,
VRR, async commits, multi-GPU blits) run on the mock DRM device with fixture
sysfs trees and a fake seat. Vulkan tests run only on lavapipe, selected
before any instance exists, with implicit layers disabled and a loader of at
least 1.3.234; a case that needs an extension lavapipe lacks prints
`skipped: <name>` (on lavapipe: VK_EXT_image_drm_format_modifier, dmabuf
export, sync_file import, timeline semaphores as syncobj fds, among others).
15 tests need a real GPU: `#[ignore = "real GPU: <what>"]`, run only with
`HYPERWM_TEST_REAL_GPU=1`, and not run by this fleet (5 in
`vulkan/tests/real_gpu.rs`, 5 in `vulkan/tests/interop_real_gpu.rs`, 2 in
`backend/tests/allocator_gbm.rs`, 1 each in
`backend/tests/allocator_vulkan_real_gpu.rs`, `drm_renderer_real_gpu.rs`
and `drm_async_commits_real_gpu.rs`); their success on hardware is
unverified. The 16th fleet ignore is `simple_window.rs`.

Gates at the end of the fleet, for the whole workspace: `cargo fmt --all
--check`, build, `cargo test --workspace --no-fail-fast` (3,283 passed, 0
failed, 56 ignored: 15 of them the fleet's real-GPU tests and 1
simple_window, the other 40 from earlier batches), clippy `-D warnings` for all targets,
the x86_64-unknown-linux-gnu check for all targets, `cargo xtask
license-check`, `cargo xtask shaders --check` (10 shaders) and `cargo xtask
gschema --check`. No `TODO`, `todo!()` or `unimplemented!()` is left
in the fleet's crates.

Exclusions (each explained in a comment in the code):
- the nested Wayland backend and the Wayland branch of
  `Backend::create`/`start` and of Headless' render formats: moved to
  Picture and tools (needs HyperTK's Wayland client core); `simple_window.rs`
  is ignored for the same reason.
- a compiled-in pnp.ids table: replaced by
  hyperwm-displayinfo's run-time pnp.ids lookup (pnp.ids is GPL data).
- image decoders, the text resource, the async resource
  gatherer, EGL and cairo surfaces in the graphics crate: not included (HyperTK supplies decoders and
  text; EGL/GLES is replaced by Vulkan).
- EGL/GLES specifics of the DRM renderer (the EGL context guard, the GL texture,
  the EGL procedure table, the EGL device lookup by DRM fd, the DRM device name check, the throwaway GBM allocator of
  `on_ready`): replaced by the Vulkan path.
- Hardware behaviour the mock and lavapipe cannot show, covered by the 15
  ignored real-GPU tests above: libgbm allocation, vendor DRM format
  modifiers, dmabuf export, disjoint imports, sync_file export of pending
  work, timeline semaphores as DRM syncobjs, multi-GPU commits with a real
  blit fence, hardware pipeline cache data. The mock answers a blocking
  `DRM_IOCTL_WAIT_VBLANK` with EBUSY (the backend never blocks on it) and does
  not make a blocking commit wait for a pending flip (it errs towards more
  EBUSY, never fewer).

Kept deviations, explained in comments: SVG cursors are not drawn by HyperWM (cursor themes
are Xcursor files); the allocators and the DRM renderer behave as described
in docs/FOUNDATION.md; a tiled Vulkan buffer has no CPU mapping (as GBM);
hyperwm-lineedit's fatal-signal restore needs `dlopen(NULL)` (a static
executable without a dynamic loader still restores the terminal on return,
error, panic, Ctrl-C and Ctrl-Z) and leaves an outside SIGTSTP alone.
Dropping a buffer with a KMS framebuffer
attachment after its DrmBackend is gone panics
(`drm_fb.rs`, e.g. GPU unplug while a buffer is still held), and
the atomic request never destroys DEGAMMA_LUT blobs. Tests read the
`HYPERWM_DRM_*` variables from the process environment as the backend does, so a
developer session that exports `HYPERWM_DRM_DEVICES`, `HYPERWM_DRM_NO_ATOMIC` or
`HYPERWM_DRM_NO_MODIFIERS` makes DRM tests fail.

D-Bus goes through the `zbus` crate (MIT, blocking API); there is no own
D-Bus implementation. The Wayland client core is written by the HyperTK
project in a separate repository and is no longer part of B1; the
nested Wayland backend and the portal use it.

Still missing for the foundations at the end of Foundation: the Wayland client core from HyperTK
(until then the generated client code is only exercised through a minimal
runtime inside the protocols tests), the nested Wayland backend (done in
Picture and tools), `cargo xtask lint-idioms`
(docs/CONVENTIONS.md, section 2) and the Miri gate over `utils::memory` and
`utils::signal` (docs/CONVENTIONS.md, section 14).

Source trees: hypertk-evdev (written here as hyperwm-evdev) follows the libevdev 1.13.7 source tree
and libinput the 1.31.3 source tree. The B1 libraries
follow their source trees (libxkbcommon 1.13.2, seatd 0.9.3, libdisplay-info
0.3.0 plus the DisplayID v2 patches of 0.4.0, libei 1.6.0), and the libwayland server half was checked against the
libwayland 1.26.0 source. The fleet Foundation added `ash`,
`naga` (xtask only), `libloading`, `resvg`, `usvg`, `tiny-skia`, `png` and
`miniz_oxide` at fixed versions (the last five went with the cursor theme format and are no
longer used); all pass the license gate.

The fleet Skeleton is done (2026-12-25, 5 h 14 min from the first agent
to the end of the integration): B7 (the protocol core and the
surface model), B8 (the configuration on dconf and the compositor skeleton),
and the two contracts of the desktop architecture,
`hyperwm-embed` and the D-Bus interface between HyperDE and the shell. Its
layout, ownership and contracts are in `docs/SKELETON.md`. The protocol
implementations live in hyperwm-compositor (`src/protocols/`), because they
call into the whole compositor; `crates/protocols` keeps the generated
bindings.

| Crate | Role | Lines (src + tests) | Tests | State |
|---|---|---|---|---|
| `hyperwm-compositor` (`crates/compositor`) | the compositor library and the `hyperwm` binary (BSD-3): protocols (core, types, viewporter, fractional-scale, presentation-time, single-pixel, content-type, xdg-shell, layer-shell, linux-dmabuf, DRM syncobj), the configuration (the manager on dconf, shared, supplementary, values glue), the classic dispatchers, helpers, debug and logging, event, i18n, animation, event loop manager, init, notification (model), the compositor object, main, the protocol manager; `embed/` is the compositor's side of hyperwm-embed | 57,005 + 29,480 | 894 passed, 69 ignored | the library plus the binaries `hyperwm` (starts on the headless, null and DRM backends; `--version`, `--help`) and `hyperwm-test-dialog` (test helper, `test = false`, not packaged). All 75 event-bus signals, all 69 protocols created or behind a FLEET line, every method of the compositor object, the 73 classic dispatchers, i18n's full table. The desktop model, input, layouts, outputs, the renderer and the other later-fleet parts are FLEET stubs that return what the callers expect when the part is absent |
| `hyperwm-embed` (`crates/embed`) | the embedding contract | 3,360 + 275 | 9 passed | the complete embedding contract, `CONTRACT_VERSION` 1.1 (1.0 shells are still served; 1.1 added `Registration::restart_policy`); types and traits only, grows by additions. The compositor serves registration with a snapshot, event forwarding, dispatchers in both directions, the session lock state with the start-hyperwm watchdog, and panic isolation with restarts (tests `embed.rs` 19 and `embed_isolation.rs` 17 in hyperwm-compositor); the other Host methods answer `NotSupported` or empty behind FLEET markers |
| `hyperde-dbus` (`crates/hyperde-dbus`) | the D-Bus interfaces of HyperDE and the shell | 1,386 + 875 | 13 passed | `org.hyperde.SessionManager` with its inhibitor objects (served by HyperDE), `org.hyperde.Shell.EndSessionDialog` and `org.hyperde.Shell.ScreenShield` (served by the shell), and the compat interfaces HyperDE answers (`org.freedesktop.ScreenSaver`, `org.freedesktop.PowerManagement.Inhibit`, the inhibitor methods of `org.gnome.SessionManager`); handler traits, served adapters, proxies, introspection XML in `data/`; one test runs on a private dbus-daemon |
| `hyperwm-test-client` (`crates/test-client`) | test support | 746 + 39 | 1 passed | the generated client bindings of all 65 protocols on a minimal synchronous runtime, with the harness for in-process protocol tests (dev-dependency only) |

Changed crates: `hyperwm-config` (now 9,794 + 2,937 lines, 60 tests) adds
the list layout `org.hyperde.hyperwm.lists` (`src/schema/lists.rs`, twelve
`aa{sv}` keys; the schema has 419 keys: 407 options and 12 lists), the
first-launch defaults (`src/defaults.rs`, `data/example-config.txt`) and the
classic dispatcher table (`src/dispatchers/`); `hyperwm-protocols` (11 tests)
gained `links` metadata so hyperwm-test-client receives its generated client
side. The frozen crates (utils, wayland-server, scanner, xkb) are unchanged.

Vendored protocol XML: 65 files (`crates/protocols/protocols/`: wayland 1.26.0,
wayland-protocols 1.49, HyperWM's own `hyperwm-*` protocols under `hyperwm/` and the
bundled third-party protocols under `bundled/`, license texts in `LICENSES/`). The KDE server decoration
XML is LGPL-2.1-or-later and not vendored. Decided
on 2026-12-26: `protocols/hyperwm/kde-server-decoration.xml` is HyperWM's
own description of that protocol under the project's license, sharing
only the names, order, types, versions and values clients depend on, and
a test checks its tables against the protocol's wire format.

Skeleton's test targets, in `crates/compositor/tests/`:

| Test targets | State |
|---|---|
| `compositor.rs`, `output.rs` | 14 and 14 pass |
| `dmabuf.rs` | 55 pass, 18 ignored (FLEET(Picture and tools): the renderer's context, passes, blur and work buffers; all 73 pass since Picture and tools) |
| `dmabuf_feedback.rs` | 21 pass |
| `blur_variants.rs`, `monitor_parser.rs`, `redirectable_config_value.rs`, `parser_utils.rs`, `workspace_rule_manager.rs` | 8, 22, 10, 6 and 10 pass |
| `config_value_types.rs`, `config_dconf.rs` | the configuration's value types and the dconf configuration on a private bus |
| `event_bus_custom_event.rs` | 9 pass |
| helper targets (byte operations, colour management types, colour, colour management, deformable meshes, directions, DRM, expressions, formats, transform maths, strings, tag keeper, transfer functions) | all pass (5, 4, 8, 8, 11, 4, 2, 9, 16, 14, 8, 22, 6) |
| `misc_functions.rs` | 11 pass |
| `damage_ring.rs`, `keyboard_event_handler_stack.rs`, `pointer_transformer.rs` | all pass (36, 5, 6) |
| `color_management_protocol.rs` (`color_management.rs` holds the helper tests) | 25 pass |
| `reserved.rs` | 7 pass |
| `bool_match_engine.rs`, `int_match_engine.rs`, `regex_match_engine.rs`, `tag_match_engine.rs` | all pass (10, 8, 9, 7) |
| `fading_out_state.rs` | 11 pass |
| `floating_offset.rs`, `focusable.rs`, `window_backend.rs`, `window_fullscreen_policy.rs`, `window_group_membership.rs`, `window_metadata.rs` | all pass (3, 3, 3, 5, 4, 3) |
| `pointer_constraint_state.rs` | 4 pass |
| `bind.rs`, `input_state.rs`, `match_resolver.rs`, `registry.rs`, `resolver.rs` | all pass (31, 16, 11, 9, 6) |
| `cursor_geometry.rs` | 6 pass |
| `monitor_position_controller.rs`, `monitor_query_core.rs`, `workspace_lifecycle_policy.rs` | all pass (11, 17, 15) |
| `query.rs`, `workspace_filter.rs` | all pass (11, 17) |
| `rotating_player_thread.rs` | 5 pass |
| workspace capture session and source, render targets | fleet Picture and tools (managers/screenshare, the renderer) |

Every unit wrote its own tests beyond these (protocol core, surface state and
queue, xdg-shell, layer-shell, DRM syncobj on hyperwm-drm-mock, dmabuf on
lavapipe, the dconf configuration on a private dbus-daemon with
hypertk-dconf's writer service, dispatchers, runtime, startup, embedding and
the panic isolation), and the reviews added
`protocol_review.rs` and further cases.

Gates at the end of the fleet, for the whole workspace: build, `cargo test
--workspace --no-fail-fast` (4,329 passed, 0 failed, 125 ignored: 69 of them
in hyperwm-compositor, the other 56 from earlier batches and Foundation),
clippy `-D warnings` for all targets, the x86_64-unknown-linux-gnu check for
all targets, `cargo xtask license-check`, `cargo xtask shaders --check` (10
shaders), `cargo xtask gschema --check`, and HyperTK's `cargo check
--workspace --all-targets --locked` against the frozen crates. `cargo fmt
--check -p <crate>` passes for all workspace members; `cargo fmt --all
--check` also walks the HyperTK path dependencies and reports four diffs in
HyperTK's own files, which this workspace does not format. No `todo!()` or
`unimplemented!()` and no `TODO` marker is left in the fleet's crates; the
remaining ones are older (two `unimplemented!()` in unused methods of
`crates/scanner/tests/mock/client_runtime.rs`, one in its
`server_runtime.rs`, and the `TODO` notes of `crates/xkb`). FLEET markers
left for the later fleets, after fleet Desktop: no
`FLEET(Desktop)` is left; 299 `FLEET(Picture and tools)` lines in 100 files remain, all
in hyperwm-compositor (the renderer, Xwayland, IPC, screen sharing,
decorations and the notification overlay).

Exclusions (each marked with a comment or `// FLEET(<fleet>):` in the code):
- a scripting runtime and the scripted behaviour without a dconf
  counterpart: user callbacks, event subscriptions, timers, custom layouts and
  keybind callbacks. Function-valued gesture actions become the `dispatcher`
  action.
- a plugin loader: replaced by hyperwm-embed, the shell is linked in.
- tracy and execinfo backtraces.
- the KDE server decoration XML: the XML is LGPL-2.1-or-later and is not
  vendored. Decided on 2026-12-26: HyperWM's own description of the
  protocol (`protocols/hyperwm/kde-server-decoration.xml`) replaces it, so
  the protocol is implemented in Desktop like any other
  protocol. GTK 3 and GTK 4 implement no xdg-decoration and decide on their
  own title bars from this protocol alone.
- Everything section 8 gives to Picture and tools, behind FLEET stubs, and
  the tests of those modules.

Behaviour kept as designed, reported by the reviews: a client that destroys an
xdg_surface and then sends xdg_popup.grab on the live popup crashes the
compositor (the expired surface is dereferenced and panics as
docs/CONVENTIONS.md requires); several protocol errors
(viewporter's bad_value, several xdg-shell errors, syncobj's
unsupported_buffer, the data device's errors) are not raised. Open
for the owner: whether the HPND-sell-variant notice of the wlr and
wayland-drm XMLs counts as permissive (it is MIT-like and wayland-protocols
ships XMLs with the same wording, but it is not among the names of the
license rule). Other notes from the reviews: with a shell embedded, binds and
gestures may name dispatchers the shell registers later, so a misspelt
non-built-in name is only logged at load and fails when the bind runs; the
dconf layout gives defaults to a few fields that must be given (for example
`enabled` of an animation); the classic parser trims whitespace around
selectors and rejects hex-float numbers; HyperDE answering only the
inhibitor methods of `org.gnome.SessionManager` may lead
xdg-desktop-portal-gtk onto its GNOME path (to check when HyperDE is
written); the enum variants of hyperwm-embed have fixed fields (new data
comes as new variants); a panic in a worker thread the shell spawns writes
a crash report although the process keeps running.
`crates/lineedit/tests/readline.rs`
(`the_handlers_exist_only_while_a_line_is_edited`, Foundation) fails when
the test process inherits SIGHUP as ignored (started under nohup); it passes
in a normal run.

The fleet Desktop is done (2026-12-27): B9 (the desktop model: views,
windows, layer surfaces, popups, subsurfaces, groups, view state, focus,
fadeouts, rules, history, reserved areas, workspaces and the monitor and
workspace state), B10 (dwindle, master, monocle, scrolling and floating
layouts with the layout manager, Monitor, damage, the frame scheduler, zoom,
keybinds and hotkeys), B11 (devices, seat, pointer and cursor, the
input manager, touch, tablets, constraints, text input and the input method,
gestures from HyperTK's recognition, fullscreen, permissions, the session
lock, ANR, tokens, the bell, input offered to the embedded shell first and
shell elements as focus targets) and B12 (the remaining 51 protocols), with
tablet mode, automatic rotation, workspaces per monitor and HyperDE's seven
touch and input behaviours (patches 0001 to 0007). Layout, ownership, contracts and the
as-built notes are in `docs/DESKTOP.md` (section 0). No crate was added; the
work is in hyperwm-compositor:

| Crate | Role | Lines (src + tests) | Tests | State |
|---|---|---|---|---|
| `hyperwm-compositor` (`crates/compositor`) | the compositor library, now also desktop, layout, output, state, workspace, keybinds, hotkeys, pointer, devices, bell (without libcanberra), managers (input with trackpad/, fullscreen, permissions, seat, XCursor, session lock, ANR, token), 51 more protocols; HyperDE's patches 0001 to 0007; HyperWM's gesture recognition adapters, tablet mode, rotation, workspaces per monitor, the shell bell player and `embed/{input,gestures,scene}.rs` | 167,139 + 97,808 | 2,678 passed, 56 ignored (157 targets) | the desktop model works without drawing: windows map, tile, float, group and go fullscreen on every layout, and monitors, workspaces, rules, keybinds and the input path run in the tests on the headless backend, hyperwm-drm-mock and simulated input devices; the protocol manager creates all 69 protocols except the five capture and Xwayland-shell ones (Picture and tools); all 48 `Host` methods are served (four answer `NotSupported` until Picture and tools). No `FLEET(Desktop)` is left; 299 `FLEET(Picture and tools)` lines in 100 files remain |
| `hyperwm-embed` (`crates/embed`) | the embedding contract | 3,491 + 314 | 10 passed | contract 1.2 (additions only; 1.0 and 1.1 shells are still served): gesture id, origin, offset, direction and navigation (`GestureDirection`, `NavigationInfo`, `NavigationPhase`), module `bell` with `BellSound`, `Event::BellSound`; ARCHITECTURE.md section 2 |
| `hyperwm-config` (`crates/config`) | as before, plus HyperDE's patch options and HyperWM's desktop options | 10,099 + 3,126 | 66 passed | `values::hyperwm_values`: 7 patch options (long press, its time and native selection; the bottom swipe, its zone, fast zone and fast time) and 5 `desktop:*` options (tablet mode, auto rotate, rotate output, rotation lock, workspaces per monitor), labelled in the regenerated schema (419 + 12 keys) |
| `hyperwm-utils` (`crates/utils`, frozen) | as before | 11,409 + 6,888 | 194 passed, 4 ignored (doc examples) | the additive `Global::try_pin_if_alive` with a test; HyperTK still builds against it |

The fleet's test targets, in `crates/compositor/tests/` (the audit matched all 326 test cases):

| Test targets | State |
|---|---|
| `reserved.rs` | 7 pass |
| `bool_match_engine.rs`, `int_match_engine.rs`, `regex_match_engine.rs`, `tag_match_engine.rs` | 10, 8, 9, 7 pass |
| `fading_out_state.rs` | 11 pass |
| `floating_offset.rs`, `focusable.rs`, `window_backend.rs`, `window_fullscreen_policy.rs`, `window_group_membership.rs`, `window_metadata.rs` | 3, 3, 3, 5, 4, 3 pass |
| `bind.rs`, `input_state.rs`, `match_resolver.rs`, `registry.rs`, `resolver.rs` | 31, 16, 11, 9, 6 pass |
| `pointer_constraint_state.rs` | 4 pass |
| `cursor_geometry.rs` | 6 pass |
| `monitor_position_controller.rs`, `monitor_query_core.rs`, `workspace_lifecycle_policy.rs` | 11, 17, 15 pass |
| `query.rs`, `workspace_filter.rs` | 11, 17 pass |
| `rotating_player_thread.rs` | 5 pass |
| `damage_ring.rs`, `keyboard_event_handler_stack.rs`, `pointer_transformer.rs`, `misc_functions.rs` | 36, 5, 6, 11 pass |
| `monitor_zoom.rs`, `work_buffer_pool.rs` | 3, 22 pass |
| `compositor.rs`, `output.rs`, `dmabuf_feedback.rs`, `color_management_protocol.rs` (the cases that waited for Desktop) | 14, 14, 21, 25 pass |
| `dmabuf.rs` | 55 pass (wl_drm included), 18 ignored (FLEET(Picture and tools): the renderer; all 73 pass since Picture and tools) |
| workspace capture session and source; the render tests except the monitor zoom and work buffer pool tests | fleet Picture and tools |

Every unit wrote its own tests beyond these (in-process Wayland clients over
socketpairs for every protocol, simulated input devices, a private
dbus-daemon with a fake iio-sensor-proxy, a test shell for the embedding),
and the reviews added `desktop_protocol_review.rs`, `lock_input_path.rs`
and further cases.

Gates at the end of the fleet, for the whole workspace: `cargo fmt -p
<crate> --check` for every member (after `cargo fmt -p` of compositor,
config, embed and utils), build, `cargo test --workspace
--no-fail-fast` (4,659 passed, 0 failed, 76 ignored: 56 in
hyperwm-compositor, 6 in hyperwm-backend, 10 in hyperwm-vulkan, 4 doc
examples in hyperwm-utils), clippy `-D warnings` for all targets, the
x86_64-unknown-linux-gnu check for all targets, `cargo xtask
license-check`, `cargo xtask shaders --check` (10 shaders), `cargo xtask
gschema --check`, and HyperTK's `cargo check --workspace --all-targets
--locked`. The compositor starts on the headless backend
(`compositor_startup`, 12 of 12). No `todo!()`, `unimplemented!()` or
`TODO` marker is left in the fleet's code (the remaining ones are older:
the scanner's mock runtimes and `crates/xkb`, both described above). New
registry crates: `regex` 1 (with regex-automata, regex-syntax and
aho-corasick) and `zbus` 5 as a normal dependency of the compositor.

The 56 ignored tests of hyperwm-compositor: 18 in `dmabuf.rs` (the
renderer's context, passes, blur and work buffers; Picture and tools) and
38 in the targets of the removed scripting runtime.

Exclusions (each marked with a comment or `// FLEET(<fleet>):` in the code):
- a scripting runtime and scripted behaviour with no dconf
  counterpart; a scripted gesture action, replaced by the `dispatcher` gesture
  action (gestures bind dispatchers through dconf);
- a plugin API (hyperwm-embed replaces it), tracy, execinfo backtraces;
- donation, version-keeper and welcome prompts;
- a libcanberra bell (libcanberra is LGPL): the bell sends
  `Event::BellSound` to the embedded shell, whose HyperTK side plays it;
  without a shell the bell is silent;
- the trackpad gestures' own recognition (thresholds and matching):
  hypertk-gestures' recognisers and `Bindings`
  replace it; HyperWM recognises no gestures itself;
- fleet Picture and tools: X11 backend, Xwayland shell, Xwayland manager, the
  renderer and everything that draws (decorations, borders, shadows, blur,
  the hardware and software cursor's drawing, the Xwayland cursor, the error
  and debug overlays, the notifications' drawing, the screenshots' pixels,
  the window pre-render hook, the transformed render data, scene resources), IPC and
  hyperctl (socket2 events, patch 0004's `bottomswipe` events among them),
  the capture protocols (screencopy, toplevel export, image capture source,
  image copy capture) with managers/screenshare, the Host methods
  `schedule_frame`, `watch_window_texture`, `set_window_transform` and
  `finish_effect`, the nested Wayland backend and the portal, with
  their tests;
- fleet Acceptance: the compositor tester and the packages.

Behaviour kept as designed, reported by the reviews: panics (a group whose members die
while grouped and mapped, at shutdown;
output management's apply after the committed mode was released; a DRM
lease submit after a requested connector was destroyed; a failed colour
description queried), and protocol errors HyperWM never sends. Fixed by
the reviews with comments: the session lock now keeps keys, touches,
tablet tools, the pointer, input capture and priority dialogs from clients
while locked, and a client's unlock under the shell's lock emits no unlock
event (docs/DESKTOP.md section 0 lists all fixes and the open points).

Added by hand on 2026-12-27, after Desktop and before Picture and tools:
`hyperwm-vulkan` gained what HyperTK needs before its fleet 4 moves its
render, present, video, svc-wayland and hypertk crates onto it and removes
`hypertk-vk` (ARCHITECTURE.md section 4). `implicit_sync` moves fences
between dmabufs and sync_files (`DMA_BUF_IOCTL_EXPORT_SYNC_FILE` and
`DMA_BUF_IOCTL_IMPORT_SYNC_FILE`, Linux 6.0; also per plane on `Dmabuf` and
`DmabufImport`); `sync::merge_sync_files` is `SYNC_IOC_MERGE`;
`BinarySemaphore::try_export_sync_file` reports a finished payload as
`None`; `SyncobjSupport::query` and `DrmSyncobjTimeline::supported` read
`DRM_CAP_SYNCOBJ` and `DRM_CAP_SYNCOBJ_TIMELINE`; `Context::find` gives the
embedded shell a clone of the compositor's context by its device handle
(sharing the queue's lock, the allocator and the pipeline cache), and
`Context::adopt` wraps an `ExternalDevice` (from `Context::external_device`)
without owning it (it refuses a device without the Vulkan 1.3 commands,
and its `wait_idle` waits for its queue only). The new cases run on
lavapipe with real kernel dmabufs and sync_files and on the mock DRM device.
What lavapipe cannot show, a pending fence imported as a read or a write
fence and the render node's syncobj capability, is in
`tests/interop_real_gpu.rs` (ignored, run with `HYPERWM_TEST_REAL_GPU=1`,
not run yet). An independent review found no defect in the sync parts; its
four findings on adoption (the device-wide wait, the queue index, the safety
contract, a lookup that could run another context's teardown under the
registry's lock) are fixed with tests.

Later the same day, at HyperTK's request, `hyperwm-vulkan` took over the
memory policy of HyperTK's fix of the shell's VRAM leak: render targets in
blocks of their own of 8 MiB (above 4 MiB they get memory of their own), and
blocks of device memory freed with their last resource; one empty mapped
block per memory type and kind stays for the next staging buffer, so that
uploads and readbacks do not allocate, map and free memory every frame, until
`Context::trim_memory`. `Context::memory_stats` reports what the allocator
holds, `DrmNode::from_dev_t_bytes` reads dmabuf feedback's device and
`DrmNode::from_path` a device file. An image whose modifier is
`DRM_FORMAT_MOD_LINEAR` now counts as linear. The backend's readback keeps
its conversion framebuffer for the next read of the same size and format, so
a multi-GPU blit through the CPU no longer allocates every frame. A second
independent review found no correctness defect; its test gaps and the
per-frame allocations it pointed out are covered or fixed. With both
additions the crate has 9,489 + 5,965 lines and 134 passed tests (12
ignored, all on a real GPU).

The fleet Overview is done (2026-12-27, in 2 h 30 min): HyperWM's own window overview,
hyper-shell's recents (the desks of a monitor as tiles with their windows in
a carousel) and the window side of its gesture navigation (the live tile that
follows the finger, the settle, the shrink home, the previous and next window,
the feedback card), ported one to one from hyper-shell's Rust code at commit
fd0c645 with only the changes docs/OVERVIEW.md section 1 lists (live window
buffers, no layer window, the overview as keyboard focus target, no long-press
right click, direct calls, a wheel written for HyperWM, outcomes from
hypertk-gestures' `NavigationState`, ranges from HyperWM's workspace rules).
Everything but the drawing: the overview builds its scene as plain data, and
the renderer's pass element that draws it is Picture and tools' (16 new
`FLEET(Picture and tools)` lines). Layout, ownership, contracts and the open
points are in docs/OVERVIEW.md (sections 11 and 12). Contract 1.3 of
`hyperwm-embed`, which the fleet builds on, was added by hand the same day;
the fleet added nothing to it and changed no frozen crate.

| Crate | Role | Lines (src + tests) | Tests | State |
|---|---|---|---|---|
| `hyperwm-overview` (`crates/overview`, new, Apache-2.0) | hyper-shell fd0c645 (Apache-2.0, following AOSP Launcher3): `hyper-shell-logic/src/recents/` (recents_layout, motion, transition), the window side of `navigation/gesture.rs`, `core/workspace_rules.rs`; `hyper-shell/src/recents/` (recents, recents_window, desk_tile, spring, overview_gesture; thumbnails replaced by live buffers), `navigation/` (navigation, navigation_window's card), the parts of `core/shell_state.rs` and `core/screen_profile.rs` the overview uses | 9,500 + 12,760 | 401 passed, 6 ignored (26 targets) | the desk model with pending desks and ranges, layout, springs on `hypertk-anim`, transitions, one state machine per output with a shared store, pointer, touch, wheel and key input with HyperTK's tap and hover rules, navigation (live tile, outcomes, card), the chrome and the scene builder; no `todo!`, no `TODO` marker |
| `hyperwm-compositor` (`crates/compositor`) | as before, plus the overview's glue in `src/overview/` (BSD-3-Clause; theme, text, apps and the decoration reading follow hyper-shell's core/theme.rs, core/fonts.rs, services/desktop_entries.rs and its decoration-options module, see NOTICE) | 170,905 + 101,144 (glue 3,510 + 3,269) | 2,743 passed, 56 ignored (161 targets; overview_glue 36, overview_navigation 11, overview_theme 8, overview_apps_text 8, compositor_startup 12) | `G_OVERVIEW_MANAGER`, the model adapter, actions on the desktop model, `Event::Overview` and `Event::Navigation`, the input route after the session lock and before the shell's elements, the keyboard focus target with the 120 ms hand-back, the built-in bottom-edge navigation, the `overview` dispatcher, frame callbacks to the desks shown (through the renderer's frame events once it exists), the theme from the shell (pushed through `Host::set_shell_theme`, or read leniently from `hyper-shell.lua`) on `hypertk-color`, text on `hypertk-text`, apps on `hypertk-svc-desktop` and `hypertk-image`; targeted edits in the input manager, trackpad gestures, embed input and registration, the renderer stub, focus state, touch, `compositor.rs` and the builtin dispatchers |
| `hyperwm-config` (`crates/config`) | as before | 10,163 + 3,191 | 67 passed | `desktop:overview` (bool, default on) in the regenerated schema; the `overview` dispatcher in the table |

hyper-shell's tests in scope, 201 at fd0c645 (matched by name; each carried-over
test keeps its name and expected values):

| hyper-shell file | Tests | Present | Of them ignored | Excluded (no stand-in) |
|---|---|---|---|---|
| hyper-shell-logic recents/recents_layout.rs | 26 | 25 | 0 | 1: `wheel_notches_as_gnome_takes_them` (GNOME behaviour, section 1 item 6) |
| hyper-shell-logic recents/motion.rs, recents/transition.rs | 9, 12 | 9, 12 | 0 | 0 |
| hyper-shell-logic core/workspace_rules.rs | 4 | 4 | 0 | 0 (the JSON cases as `WorkspaceRule`s) |
| hyper-shell-logic navigation/gesture.rs | 23 | 1 (`overview_actions`) | 0 | 22: the recogniser's 21 tests (hypertk-gestures' recogniser replaces it) and `parse` (text events) |
| recents/recents_window/tests.rs | 32 | 32 | 1 (`revealing_waits_for_the_anchor_desk_s_pictures_or_three_ticks`: no revealing) | 0 |
| recents/recents/tests.rs | 9 | 9 | 1 (`headless_it_makes_no_window_and_no_target`: no layer windows or IPC target) | 0 |
| recents/desk_tile.rs | 10 | 10 | 1 (`a_stopped_picture_restarts_after_300_ms_at_most_five_times`: no captures) | 0 |
| recents/spring.rs, recents/overview_gesture.rs | 3, 1 | 3, 1 | 0 | 0 |
| recents/thumbnails.rs | 3 | 3 | 3 (no captures, no capture handles, no capture factory) | 0 |
| navigation/navigation.rs | 18 | 12 | 0 | 6: replays, text events, dev IPC, the raw `bottomswipe` event and the stale timer stay with the shell |
| navigation/navigation_window.rs | 6 | 3 (the card) | 0 | 3: the handle stays with the shell |
| navigation/navigation_pull.rs | 7 | 0 | 0 | 7: NavigationPull stays with the shell |
| core/theme.rs, services/desktop_entries.rs | 5, 2 | 5, 2 | 0 | 0 |
| the decoration-options module (see NOTICE) | 3 | 2 | 0 | 1: the test that nothing is read outside the compositor (no IPC) |
| core/screen_profile.rs | 8 | 0 | 0 | 8: the shell's screen profile (HyperWM takes `OutputStyle` or its own values) |
| core/shell_state.rs | 20 | 0 | 0 | 20: home screen, overlays, the shell's clock and IPC stay with the shell (the overview uses only `toggle_recents` and `close_all`) |
| total | 201 | 133 | 6 | 68 |

Beyond these every unit wrote its own tests (the transitions T1 to T13,
several outputs, the lock, the wheel, the scene's primitives against the
shell's numbers, the card, the theme on a private dconf, fonts and icons from
fixture directories, and on the headless backend the dispatcher, the input
route, the hand-back, the navigation swipe, the shell's events, styles and
overlay flags); the three reviews (behaviour, compositor, licences) fixed 6,
18 and 4 findings with tests.

Gates at the end of the fleet, for the whole workspace: `cargo fmt -p
<crate> --check` for every member (after `cargo fmt -p` of overview,
compositor and config), build, `cargo test --workspace
--no-fail-fast` (5,144 passed, 0 failed, 84 ignored: 56 in
hyperwm-compositor as before, 6 in hyperwm-overview, 6 in hyperwm-backend,
12 in hyperwm-vulkan, 4 doc examples in hyperwm-utils), clippy `-D warnings`
for all targets, the x86_64-unknown-linux-gnu check for all targets, `cargo
xtask license-check`, `cargo xtask shaders --check` (10 shaders), `cargo
xtask gschema --check`, and HyperTK's `cargo check --workspace --all-targets
--locked`. The compositor starts on the headless backend
(`compositor_startup`, 12 of 12, with `G_OVERVIEW_MANAGER` created and
reset). No `todo!()`, `unimplemented!()`, `TODO` marker or `FLEET(Overview)`
is left; `FLEET(Picture and tools)` lines: 315 (299 before). New
dependencies: hyperwm-overview on hypertk-anim and hypertk-gestures;
hyperwm-compositor on hyperwm-overview, hypertk-color, hypertk-core,
hypertk-image, hypertk-svc-desktop and hypertk-text (read-only path
dependencies); 17 registry crates these use, offline from the local cache and
all permissive (docs/OVERVIEW.md section 12.1). `LICENSES/Apache-2.0.txt`,
`LICENSES/MIT-DankMaterialShell.txt` and the root `NOTICE` are new.

Exclusions (each marked with a comment or `// FLEET(<fleet>):` in the code, or
listed in docs/OVERVIEW.md section 12.6):
- the drawing (fleet Picture and tools): the pass element that draws the
  overview scene instead of the workspace in the work area and the card over
  everything, the renderer's frame events that drive the overview's frames
  and frame callbacks, the cursor's drawing, and the `recents` IPC target
  with its dev functions (`dev.rs` is present, its exposure is not);
- what docs/OVERVIEW.md section 1 replaces: captures, their restart and the
  revealing wait (live buffers); the covering layer window; the
  cancel-long-press dispatch; dispatches through the IPC (direct calls); the shell's
  `wheel_step` (GNOME's behaviour; HyperWM's own wheel); the shell's gesture
  recogniser (hypertk-gestures); reading the workspace rules through the IPC;
- what stays with the shell (section 2): the home screen, overlays, the
  navigation handle, NavigationPull, the navigation's text events, replays,
  stale timer and dev IPC, and the shell's screen profile.

Open points the reviews left (docs/OVERVIEW.md section 11): the card's band
on screens with a bottom dock (needs the shell's bottom band, a contract
addition), client layer surfaces above the overview in the work area that get
its keys but not its clicks (Picture and tools decides), touch ids of two
touchscreens in the input route, the overview's `OnDemand` memo after the
hand-back, and the no-render frame-events path.

The fleet Overview 2 is done (2026-12-27 to 2026-12-28, in 2 h 18 min): the owner's redesign
of the overview (docs/OVERVIEW.md section 13), everything but the drawing,
before Picture and tools draws it. One background (the overview draws none of
its own: the dimming and the rows lie over the wallpaper, which stays in the
work area by `render::background_policy`), desks as rows stacked vertically,
a desk's windows as a horizontal row of covers with a perspective (the
selected window facing the viewer in the middle, four turned covers on each
side), the wheel and Up and Down for desks, Left and Right, a horizontal
wheel and Shift with the wheel for windows, the touch axis lock, the window
menu sliding out of the selected window's top-left corner with "Move to
desktop" (the monitor's desks and "New desktop"; the overview stays on the
row the window left, and neither the focused monitor nor the focused
workspace changes), the close button (a close request, never a kill), the
windows' flights from their places to their covers in the bottom-edge swipe
and the atomic opening, the window order of the layouts that have one
(scrolling's columns, monocle's cycle; `ITiledAlgorithm::window_order`), and
a projective 3×3 transform in the overview scene with inverse hit tests.
The new parts are HyperWM's own design, written from section 13 without
reading KWin's, GNOME Shell's, mutter's or niri's code; the parts that stay
(the desk model, springs, phases, press, slop, long press, carrying, adding
desks, Clear all, the navigation and its card, the glue) keep hyper-shell's
numbers and their tests. The architect, one code stage of six units, one
completion audit with nothing left, three reviews (behaviour, compositor,
licences: 5, 7 and 5 findings fixed, with tests where they change behaviour)
and the integration, which dropped the last monitor focus of the silent move
(docs/OVERVIEW.md section 14.9). Layout, ownership, contracts, the as-built
differences and the open points are in docs/OVERVIEW.md sections 13 and 14.
Contract 1.3 of `hyperwm-embed` is unchanged (only the doc comments of
`ElementRole::Wallpaper` and `ElementRole::OverviewBackground` follow section
13); no frozen crate (utils, wayland-server, scanner, xkb) changed.

| Crate | Role | Lines (src + tests) | Tests | State |
|---|---|---|---|---|
| `hyperwm-overview` (`crates/overview`, Apache-2.0) | as before for the parts that stay; rows, covers, flights, the menu, the wheel and the projective transform are HyperWM's own | 10,740 + 14,671 | 457 passed, 5 ignored (35 targets) | the carousel's layout, live tile, tiles, focus ring, old keys, dismissing drag, throws, backdrop and per-tile wallpaper are gone; new `covers.rs`, `rows.rs`, `flight.rs`, `overview/menu.rs`, `overview/row.rs`; the state machine places rows and covers, selects a row and its window, moves windows from the menu, closes covers; no `todo!`, no `TODO` marker |
| `hyperwm-compositor` (`crates/compositor`) | as before | 171,140 + 102,125 (glue 3,692 + 4,250) | 2,766 passed, 56 ignored (161 targets; overview_glue 56, overview_navigation 14, overview_theme 8, overview_apps_text 8, compositor_startup 12) | `ITiledAlgorithm::window_order` (scrolling, monocle; `None` for dwindle and master), `model::window_order`, the keyboards' modifiers with keys and scrolls, `render::{WorkAreaBackground, background_policy}`, a new number's workspace made on the moved window's monitor, a focus out of sight dropped when the overview lets go and nothing takes the keyboard |
| `hyperwm-config` (`crates/config`) | as before | 10,163 + 3,201 | 68 passed | `desktop:overview`'s description follows the redesign, schema regenerated |
| `hyperwm-embed` (`crates/embed`) | as before | 3,673 + 403 | 11 passed | contract 1.3 unchanged; the two roles' doc comments only |

Tests: no source tests could be carried over this time; every behaviour of section
13 has its own tests with hand-derived expected values (rows, covers, the
projection, the transform's inverse, hit tests, flights, the selection, the
menu, the move, keys, both wheel axes, touch, the scene; on the headless
backend the window order of every layout, the menu's move, "New desktop" on
this and on another monitor, the close request, the wheel axes, natural
scrolling, the keys with Shift, the background policy and the hand-back after
a move). Removed, as docs/OVERVIEW.md section 14.7 lists them by name: 157
tests that pinned the carousel (desk_tile_scene.rs, desk_tile_state.rs and
the old wheel.rs whole, parts of transition.rs, motion.rs, recents_layout.rs,
chrome.rs, scene.rs, recents_window_input.rs, recents_dev.rs, overviews.rs,
one in the compositor's overview_apps_text.rs and four in overview_glue.rs);
four of those names exist again as rewritten tests of the redesign.

Gates at the end of the fleet, for the whole workspace: `cargo fmt -p
<crate> --check` for every member (after `cargo fmt -p` of overview,
compositor, config and embed), build, `cargo test --workspace
--no-fail-fast` (5,223 passed, 1 failed, 83 ignored in 407 test binaries:
56 in hyperwm-compositor, 5 in hyperwm-overview, 6 in hyperwm-backend, 12 in
hyperwm-vulkan, 4 doc examples in hyperwm-utils; the one failure,
hyperwm-utils' `event_loop_fd_dispatch_and_ownership`, is a race in a test
of a frozen crate, outside this fleet: it checks that a closed descriptor
gives `EBADF` while other tests open descriptors that may take its number;
its binary passed three times out of three when run again), clippy `-D
warnings` for all targets, the x86_64-unknown-linux-gnu check for all
targets, `cargo xtask license-check`, `cargo xtask shaders --check` (10
shaders), `cargo xtask gschema --check`, and HyperTK's `cargo check
--workspace --all-targets --locked`. The compositor starts on the headless
backend (`compositor_startup`, 12 of 12). No `todo!()`, `unimplemented!()`,
`TODO` marker or `FLEET(Overview 2)` is left (the only `TODO` marker lines in
the workspace are crates/xkb's, from before); `FLEET(Picture and tools)`
lines: 318 in 110 files (315 before). No new dependency.

Exclusions (each marked with a comment or `// FLEET(<fleet>):` in the code):
- the drawing (fleet Picture and tools): the pass element that draws the
  overview scene over the wallpaper in the work area with the projective
  transform (textures sampled perspective-correctly, rounded clips, borders
  and shadows in local coordinates), the background policy applied by the
  renderer, a blur under the dimming, and the rest of the fleet Overview's
  drawing exclusions;
- the kiosk outputs (docs/KIOSK.md, a unit of Picture and tools), HyperTK's
  side (docs/OVERVIEW.md section 13.4) and the vertical desk switching of
  HyperDE's default configuration (section 13.2 item 11, with Picture and
  tools).

Open points (docs/OVERVIEW.md section 14.9): the rows come in with attach ×
progress rather than attach alone (13.2 item 12; a judgment call the owner
decides), the desktop's focused window stays the moved one while the
overview is still open, `crates/embed/src/overview.rs`' module documentation
still describes the carousel, two visual details for the renderer to check,
and the dbus socket path of `dmabuf_feedback.rs` under a long target
directory name.

The fleet Picture and tools is done (2026-12-28): B13, the render pipeline on Vulkan
(the renderer, the pass system and its elements, decorations, blur, the window
transformers, the shaders as 81 committed SPIR-V modules, damage, the
overlays, the cursor's drawing, colour management and HDR), the embedded
shell's elements in the render pass on the device it shares with HyperTK,
window textures and window transforms for the shell, the overview's pass
element, screen capture (managers/screenshare with screencopy,
hyperwm-toplevel-export, ext-image-capture-source and ext-image-copy-capture);
B14, Xwayland (server, XWM, selections, drag and drop, X11 backend,
Xwayland shell, Xwayland manager) on x11rb, IPC (all 38 socket1 requests and
every socket2 event, plus HyperWM's), `hyperctl` and `start-hyperwm`;
the nested Wayland backend on HyperTK's client core; the screen-sharing portal with its PipeWire video stream; HyperDE, the session manager in
Rust, with background apps and the zram service; the kiosk outputs; home with
the windows under the desktop and the background state of windows. The
compositor draws, runs nested in a window (`startup_nested_on_a_wayland_host`),
and HyperDE can start the session. The architect, one code stage of 23 units,
completion audits until nothing was left, five reviews (renderer: 8 fixes;
capture and portal: 5; tools: 3; session and security: 15; licences: 3; each
with tests where behaviour changed) and the integration. Layout, ownership,
contracts, deviations and the end state are in docs/PICTURE.md; the as-built
differences of the kiosk, home and background apps are in section 0 of
docs/KIOSK.md, docs/HOME.md and docs/BACKGROUND.md. Contract 1.5 of
`hyperwm-embed` (ARCHITECTURE.md section 2) was added by the fleet's architect;
hyperwm-vulkan and hyperde-dbus grew by additions only; of the frozen crates,
hyperwm-wayland-server gained
`Client::queued_output_size` (additions, with HyperTK's check before and after).

| Crate | Role | Lines (src + tests) | Tests | State |
|---|---|---|---|---|
| `hyperwm-compositor` (`crates/compositor`) | as before, plus the render pipeline (`render/` with the shaders in `shaders/glsl`), `xwayland/`, `ipc/`, the debug and error overlays, the notification overlay's drawing, `managers/screenshare`, the Xwayland manager, the capture and Xwayland shell protocols, the X11 backend; HyperWM's own `kiosk/`, `home/`, `embed/{render,textures,transforms,event_loop}.rs` and the overview's pass element | 235,261 + 156,725 (render 38,227; ipc 4,968; xwayland 5,323; screenshare 3,091; home 2,505; kiosk 2,112) | 3,656 passed, 38 ignored (214 binaries) | the Vulkan renderer (`render/`, `VkRenderer`, `VulkanImpl`), on lavapipe in the tests; user screen shaders compiled at run time with naga; text on hypertk-text; the shell's elements and images, window textures and effects; capture with the kiosk exclusion; Xwayland against an in-process fake X server and a real Xwayland in a private namespace; IPC on private sockets; the kiosk outputs, home and the background state; all 55 `Host` methods served; no `FLEET` marker left |
| `hyperwm-x11` (`crates/x11`, new) | the X11 layer on x11rb 0.14 (the roles of xcb, xcb-icccm, -composite, -res, -xfixes, -render and xcb-errors) | 2,504 + 198 | 14 passed | atoms, ICCCM and EWMH helpers, cursors, an error-name substitute, and the in-process fake X server the XWM tests use |
| `hyperwm-ctl` (`crates/ctl`, new) | the IPC client | 1,746 + 2,585 | 128 passed | the library (requests, batch, instances, follow mode, rolling log, exit codes) and `hyperctl`; line editing with hyperwm-lineedit |
| `hyperwm-start` (`crates/start`, new) | the watchdog launcher | 983 + 1,244 | 48 passed | the watchdog library and `start-hyperwm`; the termination test as `termination.rs` |
| `hyperwm-backend` (`crates/backend`) | as before, plus the nested Wayland backend | 24,403 + 22,472 | 499 passed, 5 ignored (30 binaries) | the nested Wayland backend on hypertk-wayland-client and hypertk-protocols, tested against an in-process host; `simple_window.rs` |
| `hyperwm-pipewire-stream` (`crates/pipewire-stream`, new) | PipeWire 1.6.12's stream and client-node (MIT), on hypertk-pipewire | 7,122 + 2,254 | 50 passed | `VideoStream` (connect, formats with modifiers, buffers, metadata, renegotiation), tested against a fake daemon and a private daemon |
| `hyperwm-portal` (`crates/portal`, new) | the xdg-desktop-portal backend (BSD-3) | 10,941 + 3,818 | 70 passed | ScreenCast, Screenshot, GlobalShortcuts and InputCapture on zbus, capture through HyperWM's protocols, the configurable picker (`hyperwm-share-picker` by default), the picker data test |
| `hyperde` (`crates/hyperde`, new) | HyperDE's session script (this project's own, turned into Rust) | 16,373 + 10,354 | 279 passed (19 binaries) | `session`, `config`, `hyperwm`, `apps`, `zram`; binaries `hyperde` and `hyperde-zram`; data: the dconf defaults and profiles, both session entries, the zram service's files (fleet 4: the settings are `hyperde.lua`, the defaults are Lua files, `zram` is the crate `hyperde-zram`) |
| `hyperde-dbus` (`crates/hyperde-dbus`, additions) | as before | 2,494 + 2,132 | 32 passed | `org.hyperde.Apps`, `org.hyperde.AppState`, `org.hyperde.Memory1` and `org.hyperde.Shell.MemoryDialog` with their XML |
| `hyperwm-embed` (`crates/embed`, additions) | as before | 3,905 + 512 | 13 passed | contract 1.5 |
| `hyperwm-vulkan` (`crates/vulkan`, additions) | as before | 11,198 + 6,980 | 150 passed, 12 ignored | the renderer's layer: barriers and dynamic rendering with several attachments, pipelines, samplers, the uniform ring and descriptor pools, uploads, mip chains, 3D images, read-back with conversion, raw and depth-stencil formats |
| `hyperwm-overview` (`crates/overview`) | as before | 10,798 + 14,779 | 460 passed, 5 ignored | the scene's drawing markers resolved; the home hand-over |
| `hyperwm-config` (`crates/config`) | as before | 10,230 + 3,247 | 69 passed | the monitor fields `kiosk`, `kiosk_exec` and `kiosk_over_lock`, the window rule effect `kiosk`, the `home` dispatcher; schema regenerated |
| `hyperwm-wayland-server` (`crates/wayland-server`, frozen: additions) | as before | 5,415 + 2,225 | 103 passed | `Client::queued_output_size` |
| `xtask` | as before | 1,446 | 21 passed | the shared shader include root (hyperwm-vulkan's `cm/`) |

The fleet's test targets, in `crates/compositor/tests/` unless a crate is named, all passing:

| Test target | Cases |
|---|---|
| `backdrop_scope_pass_element.rs` | 8 |
| `blur_animation_clock.rs` | 7 |
| `blur_damage.rs` | 31 |
| `blur_material_access.rs` | 4 |
| `blur_uv.rs` | 4 |
| `capture_privacy.rs` | 2 |
| `context.rs` | 11 |
| `monitor_scene.rs` | 1 |
| `monitor_zoom.rs` (Desktop) | 3 |
| `popup_render_eligibility.rs` | 3 |
| `scene_resources.rs` | 23 |
| `scene_selection.rs` | 16 |
| `surface_buffer_use.rs` | 10 |
| `tex_pass_element.rs` | 4 |
| `transformer_list.rs` | 7 |
| `window_render_presentation.rs` | 9 |
| `work_buffer_pool.rs` (Desktop) | 22 |
| `workspace_capture_fadeout.rs` | 10 |
| `workspace_capture_session.rs` | 30 |
| `workspace_capture_source.rs` | 9 |
| `dmabuf.rs` (the 18 renderer cases un-ignored) | 73 |
| `crates/start/tests/termination.rs` | 4 |
| `crates/backend/tests/simple_window.rs` (own harness) | 1 |
| `crates/portal/tests/picker_data_test.rs` | 2 |
| `crates/hyperde/tests/session.rs` and the other hyperde targets (the 54 acceptance criteria of HyperDE's script) | the behaviour that stays |

Beyond these every unit wrote its own tests: the renderer's pixels on lavapipe
(`render_vulkan`, `shader_pixels`, `render_core`, `render_core_scene`,
`render_pass_pixels`, `transformer_pixels`, `decorations_pixels`,
`blur_pixels`, `overlays`, `embed_render`, `overview_render`,
`capture_lavapipe`, `kiosk_render`), the capture protocols, IPC, Xwayland,
kiosk, home and background on the headless backend, and the portal, HyperDE
and zram on private buses, fake daemons and fake kernel trees.

Gates at the end of the fleet, for the whole workspace: `cargo fmt -p
<crate> --check` for every member (after `cargo fmt -p` of every member the
fleet created or changed), build, `cargo test --workspace --no-fail-fast`
(542 test binaries, 541 `test result` lines plus `simple_window`: 6,956
passed, 0 failed, 64 ignored: 38 in hyperwm-compositor (the scripting runtime
and plugins, since removed), 12 in hyperwm-vulkan and 5 in hyperwm-backend (real GPU), 5 in
hyperwm-overview (no captures, no layer windows), 4 doc examples in
hyperwm-utils, all older than this fleet), clippy `-D warnings` for all
targets, the x86_64-unknown-linux-gnu check for all targets, `cargo xtask
license-check`, `cargo xtask shaders --check` (91 shaders), `cargo xtask
gschema --check`, and HyperTK's `cargo check --workspace --all-targets
--locked`. The compositor starts on the headless backend (`compositor_startup`,
13 of 13, nested on an in-process Wayland host among them). No `FLEET(...)`
marker of any fleet is left in code (0 for Picture and tools, Acceptance and
HyperTK fleet 4), no `todo!()` or `unimplemented!()` outside the scanner's
older test mocks, and the only `TODO` marker lines are crates/xkb's (5, from
before). New dependencies: x11rb 0.14 (MIT OR Apache-2.0; hyperwm-x11), naga
30.0.1 in the compositor (already in the lock through xtask), and the HyperTK
crates hypertk-wayland-client, hypertk-protocols and hypertk-pipewire
(read-only path dependencies); `LICENSES/` gained the texts of the portal's
origins and PipeWire, `NOTICE` their entries.

Exclusions (each marked with a comment in the code or recorded in docs/PICTURE.md
section 9):
- not included: a scripting runtime (`eval` and `repl` answer that scripting
  is not supported; `plugin` answers as an empty plugin system), a plugin API
  (hyperwm-embed replaces it), a plugin manager, tracy, cairo and pango
  (hypertk-text and hypertk-image), glslang and any run-time compiler of the built-in shaders (SPIR-V from
  `cargo xtask shaders`; user screen shaders are compiled with naga at run
  time);
- GL-only parts of the renderer with no Vulkan counterpart: EGL, the GL state
  cache, uniform setters, shader text preprocessing, the FBO id, the swizzle,
  texture creation from a cairo surface, EGL unsetting; `ext.frag` and `tex320.vert`
  get no module;
- no wallpaper or lock-dead images are shipped (their terms are
  not stated); the default background is `misc:background_color` and the
  lock-dead screens are HyperWM's own;
- fleet Acceptance's: the compositor tester suites, packaging (cports templates,
  `hyperde-portals.conf` and `hyperwm-portals.conf`, installed session entries, man pages);
- HyperTK's fleet 4: the embedded backend, the shell's scene elements and
  pictures, the picker program, the settings pages, the memory dialog's
  interface, the dock starting apps through HyperDE, the toolkit's state API;
- not built by the documents' own terms: virtual kiosk outputs for USB case
  displays (docs/KIOSK.md section 5), the D-Bus activation helper of
  docs/BACKGROUND.md section 4 (apps started by dbus-daemon are adopted at
  their first window).

Open points (docs/PICTURE.md section 10): the ownership of dmabuf window
textures handed to the shell (a contract decision), a "private" flag for the
shell's elements in captures, the Panel layer under a maximized window, X11
iconify (dropped), the error overlay's text, and the renderer's
synchronisation not run under the Khronos validation layer.

Acceptance is done (2026-12-28, in two parts; docs/ACCEPTANCE.md has the
details). Part 1 wrote the compositor tester in a workspace of its own; part 2
moved it into this workspace as `crates/acceptance` and 20 crates
`crates/acceptance-*` (all binaries `test = false`, never packaged) and, in the
same fleet, added: the headless-only switch of the real binary
(`HYPERWM_HEADLESS_ONLY=1`, `--headless`, a headless allocator without a DRM
node in `hyperwm-backend`); contract 1.6 of hyperwm-embed for the shell that runs
only embedded (`Host::option`, `Host::workspace_rules`,
`Host::set_output_overrides`); home over IPC (`home>>` events, the `home` field of
`monitors`); `hyperctl keyword` with a runtime layer over dconf
(docs/KEYWORD.md); Lua 5.5 scripting (`crates/lua`, `src/lua/`, the dconf key
`scripting/scripts`, `hyperctl eval` and `repl`; docs/SCRIPTING.md); `cargo
xtask dist`; the fixes of section 5 of docs/ACCEPTANCE.md (pointer constraint
destroyed by its client, `ext_workspace` urgency, the software cursor in
captures without the cursor, the primary selection from X11, `exec`'s
environment in a HyperDE session); the staged man pages, portals files and
packaged session entries; and the HyperDE defaults that bind the embedded
shell's dispatcher `hyper-shell`. Gates at the end of part 2, offline and locked:
build (no warnings, all targets), `cargo fmt -p <crate> --check` for all 51
members, `cargo test --workspace --no-fail-fast` (6,591 passed, 0 failed,
27 ignored), clippy `-D warnings` for all targets, the
x86_64-unknown-linux-gnu check for all targets, `cargo xtask license-check`,
`cargo xtask shaders --check` (91 shaders), `cargo xtask gschema --check`, and
the acceptance runner over its 18 groups twice (382 tests: 377 pass, 5 fixed
skips, two of them the fullscreen tests that the reference skips as
well). New dependencies: mlua 0.12.3 with mlua-sys and the vendored
lua-src (Lua 5.5.1, MIT, statically linked) in hyperwm-lua and the compositor;
flate2 in xtask (already in the lock); `LICENSES/` gained the Lua, mlua and
lua-src texts, `NOTICE` their entries.

Exclusions of Acceptance: the reference's Lua configuration suite (16 cases)
and its Lua layout cases (2, written against its own API), the cursor theme
fixture test (a removed cursor format); two input tests keep a skip reason
(phased Lua gesture callbacks and Lua bind objects, which HyperWM's Lua API does
not have) and one layouts test (no dispatcher moves a fullscreen window into a
group); Xwayland has no lazy start; Miri is not run (no component, a download);
the packages' source tarball is not packed (the trees are not final).

Round r1 (2026-12-29, after the first real logins of the HyperDE session on two
monitors) fixed four problems those logins showed:

- Clicks never reached application windows. HyperWM offers every pointer,
  touch and tablet event to the embedded shell before it places the pointer,
  and a desktop shell has full-output elements on its Desktop layer (desktop,
  wallpaper) that lie under the windows; the shell could not tell that a window
  covered them, so it kept every press. Contract 1.7 of hyperwm-embed (added by
  hand just before the round) gives it `Host::input_layer_at(position)`, the
  lowest scene layer whose elements take input there by the compositor's own
  placement. HyperWM's answer is the new module
  `crates/compositor/src/embed/input_layer.rs` (424 lines): a side-effect-free
  walk over the placements of `mouse_move_unified` in its order (client lock,
  overview, kiosk output, input method popup, focus-priority window, session
  lock, forced focus, a window drag, layer popups and overlay surfaces, top
  layers, windows with the fullscreen branches, bottom and background layers),
  answering `None`, `Overlay`, `Raised` (under an exclusive fullscreen window),
  `Panel` or `Desktop`; it uses the exact cursor position when it is asked at
  the floored one the motion carries (fractional scales). The shell's side
  (HyperTK's hit test) belongs to the HyperTK session. Tests:
  `tests/embed_input_layer.rs` (16) and `contract_1_7_additions`; docs/DESKTOP.md
  sections 4.4 and 4.12.
- An output drew one frame a second while the shell animated. A frame the
  shell asked for during a frame (`RenderOutcome::needs_frame` or
  `Host::schedule_frame`) set the output's needs-frame flag, which the commit of
  the running frame cleared again, so the next frame event found nothing to do.
  `embed::render` now keeps a per-output "frame wanted" state until the shell's
  render for that output is called, and the renderer's gate (and the optional
  new render scheduling's `on_presented`) lets such a frame through; when the
  shell stops asking, frames stop. Tests: `tests/embed_frames.rs` (6);
  docs/PICTURE.md section 4.8.
- The login waited 25 s for the privileged helper's `DelegateCgroup` before the
  compositor started. HyperDE now asks on a thread of its own, waits at most
  500 ms and applies the cgroup layout when a late answer arrives (the helper
  moves the caller's own descendants with it, so the compositor can be placed
  afterwards); the helper bounds its own lock at 3 s and logs each delegation.
  Why the helper did not answer at that login is not proven (its output was
  discarded, docs/BACKGROUND.md section 7).
- The shell's polkit agent failed at the first login ("Passed session and the
  session the caller is in differs"): the helper put the delegated cgroup
  outside the elogind session's top-level cgroup, and elogind names a
  process's session by that first path component. The delegated cgroup is
  now `/<session>/hyperde` when the caller sits in its session's own cgroup.

Smaller changes: `window_surface_at` no longer dereferences a window surface
resource that is already gone (a panic during client teardown);
`embed::render::hidden_output` is shared with the input layer. The acceptance
group `embed` gained `shell_pointer_input` (4) and `shell_animation` (1); its
test shell has a full-output desktop element and a panel strip and keeps input
only on or above `input_layer_at`. Gates at the end of the round, offline and
locked: build (no warnings), `cargo fmt -p <crate> --check` for all 51 members,
`cargo test --workspace --no-fail-fast` (6,633 passed, 27 ignored; 8 more
tests in 4 binaries that bind Unix sockets below the target directory could not run in
the round's working copy, whose longer target path put their socket paths over the
Unix socket path limit; their files are unchanged), clippy `-D warnings` for
all targets, the x86_64-unknown-linux-gnu check for all targets, `cargo xtask
license-check`, `cargo xtask shaders --check` (91 shaders), `cargo xtask gschema
--check`, and the acceptance runner over its 18 groups, with `input`, `focus`,
`window` and `embed` run twice (387 tests: 382 pass, 5 fixed skips). No new dependency; Cargo.lock
is unchanged.

Round r2 (2026-12-29, the cursor after the first round's install): leaving a
window across its border for the desktop left the window edge's cursor
override (`right_side`) on, because the unified mouse move stops at a motion the
shell keeps before the placement that drops it, and the shell's own cursor
shapes never showed. `InputManager::hand_pointer_to_shell` (also behind
`shell_takes_pointer`) drops the edge cursor, clears the seat's pointer focus
and shows the shell's shape when the shell keeps a motion for itself (a grab
alone keeps the pointer focus where it is); `Host::set_cursor_shape` shows its
shape at once while the pointer is the shell's, or right after the call into
the shell that set it. Tests: two in `tests/embed_input_layer.rs`;
docs/DESKTOP.md section 4.4.

Round r3 (2026-12-29, focus and monitors in the real session, from a
read-only review of the session's focus paths) fixed:

- The monitor focus stood still under input the shell keeps: the cancelled
  branches of the unified mouse move, `on_mouse_button` and `on_touch_down`
  returned before the monitor focus moved, so new windows, the overview, home
  and the shell's calls went to the monitor a client last focused. They now
  call the overview's `follow_monitor_focus` (motion, click, touch rules), and a
  motion the shell keeps counts as the last placed position (a motion back
  onto that position was dropped as a repeat).
- Key bindings and wheel bindings could not run while the shell had the
  keyboard or the pointer: keys and scrolls were offered to the shell before
  the bindings. Contract 1.8 offers them after the hotkeys and bindings (and
  the overview's keys), so that bindings run first; a release whose press
  the shell was offered still reaches it.
- The shell's keyboard focus and the clients' drifted apart: compositor-driven
  focus (a new window, a binding, an activation) gave a client the seat while
  the shell still held its element's focus, and a click could not take it.
  Contract 1.8 adds keyboard focus modes: `Exclusive` (the old meaning) vetoes
  window and surface focus as an exclusive layer surface does; `OnDemand` lets a
  click or a focus change of the compositor take the keyboard, drops the
  element's focus and sends `Event::KeyboardFocusLost`. The pointer gives a
  client the keyboard only by a click from an on-demand element; the focus
  state's "already focused" check compares the seat's keyboard focus; the return
  of the keyboard uses the overview's `focus_target`.
- The Panel layer was drawn by one predicate and took input by another (any
  covering fullscreen mode hid it, only an exclusive one kept the pointer from
  it; a fullscreen window under the desktop for home still counted for input).
  `shell_panel_covered` (an exclusive fullscreen window in reach) now serves the
  renderer, the unified mouse move and the input layer; a maximized window keeps
  the panel over it.

HyperDE (same round): the desktop portal ran without XDG_CURRENT_DESKTOP and
WAYLAND_DISPLAY in the real session, so it did not read HyperDE's portal
configuration and offered no Settings (GTK 4 applications got the default
window button layout and color scheme). Under turnstile the session bus
activates services through the user's dinit, which starts them with its own
environment; HyperDE now also runs `activation_env_command` (`dinitctl setenv`
with the session's variables) before it starts the portal, and restarts a
portal left running with another desktop. Tests: the session test
`activation_environment_reaches_the_service_manager`, config and environment
unit tests; hyperde.1.

Open: at home a fullscreen window of the workspace still takes the pointer in
the tests (its hidden reason is set, but not the window's hidden flag the hit
tests read), to be looked at with home's hiding. Tests: 9 new in
`tests/embed_input_layer.rs` and `tests/embed_input_path.rs`,
`contract_1_8_additions`; the key and focus helpers of `tests/embed_input.rs`
follow contract 1.8. Gates of the round in its working copy: `cargo test -p
hyperwm-compositor` (3,748 passed), `-p hyperwm-embed` (16 contract tests),
clippy `-D warnings` for both crates and all targets, `cargo fmt --check`, and
the acceptance groups `embed`, `focus`, `input`, `layouts`, `window` and
`workspaces` (194 pass, 5 fixed skips). No new dependency; Cargo.lock is
unchanged.

HyperDE's default keys (2026-12-29): Super+O runs hyper-shell's `screensaver
toggle`, the shell's screensaver. The shell drops a toggle that comes within
1.5 s of the input that dismissed the screensaver, so the key that wakes the
screen does not start it again. Test: `hyperde_binds_the_shells_keys` in
`crates/hyperde/src/session/defaults.rs`.

Round HDR (2026-12-29, the fleet HDR after a read-only audit of HDR on a real
HDR OLED output; docs/PICTURE.md section 11 has every rule and deviation) fixed
what that audit found on the compositor's side:

- **Tone mapping.** The content peak of a PQ or HLG surface is its `max_cll`,
  else the mastering maximum, else the client's `luminances.max`, else the
  transfer function's default; the Windows built-ins are tone mapped from
  10000 cd/m². The default curve is the BT.2390 EETF (PQ 1:1 below the knee,
  the content peak on the panel's peak), chosen by the new option
  `render:cm_tonemap` (404 options) for windows without a `tonemap` rule and
  for the shell's layers; the rule also takes `bt2390`. Example: 10000-nit PQ
  on a 1000-nit panel is 1:1 up to about 317 cd/m², where 203 cd/m² used to
  show at about 110. No gamut clip in the work buffer, the curve on
  un-premultiplied colour, the BT.2100 OOTF for HLG.
- **Captures of an HDR output** are sRGB SDR images: the unmodified copy is
  made whenever a mirror or a capture reads a PQ or HLG output, holds SDR
  content exactly (it used to come back about a third darker through the
  tone mapping, an SDR 200 as 131) and HDR content with its reference white
  (203 cd/m²) at sRGB white; clears write the copy too; the cursor capture is
  described as sRGB.
- **Night light under HDR:** gamma ramps on PQ and HLG outputs act as
  white-point gains in linear light (a 0.67 ramp took 1000 cd/m² to about 96
  before).
- **Colour-management protocol:** descriptions and render intents latch on
  wl_surface.commit (no wrong-brightness frame when an app switches between
  SDR and HDR), failed descriptions raise protocol errors instead of a
  compositor panic, the creator validates as the XML says, CIE XYZ and generic
  film primaries are right, a hash-indexed registry, wl_output.done after
  image_description_changed, prefer_hdr per monitor.
- **Outputs:** the HDR infoframe carries the mastering primaries and the
  content peak, no 80-nit metadata from the Windows built-ins, direct scanout
  blocked for HDR surfaces that need colour management, the SDR metadata
  restored when HDR support goes away, the converted-colour cache keyed by the
  monitor's SDR settings, `sdr_eotf`-only rules applied, `OutputChanged` to the
  shell on colour changes.
- **Decorations:** shadows and glows converted into the linear work buffer
  (they were a grey haze several times too bright on HDR outputs), borders
  with the SDR brightness and saturation, gradients reproducing their
  configured colours exactly.

The embed contract is unchanged. Tests: `render_tonemap.rs` (new, 14), the
HDR capture case of `render_core_scene.rs`, GPU shader cases in
`crates/vulkan/tests/interop.rs`, protocol cases in
`color_management_protocol.rs` (43), and cases in `monitor.rs`,
`output_protocols.rs`, `decorations_pixels.rs`, `shader_pixels.rs`,
`embed_input_path.rs` and `crates/graphics/tests/color.rs`; 91 shaders
regenerated. Gates in the round's working copy, offline and locked: build (no
warnings), `cargo fmt -p <crate> --check` for all 51 members, `cargo test
--workspace --no-fail-fast` (6,730 passed, 27 ignored, 0 failed), clippy
`-D warnings` for all targets, the x86_64-unknown-linux-gnu check for all
targets, `cargo xtask license-check`, `cargo xtask shaders --check` (91
shaders), `cargo xtask gschema --check`, and the acceptance runner over its 18 groups (387 tests: 382 pass, 5 fixed skips),
with `embed`, `workspaces`, `protocols-a`, `protocols-b`, `protocols-c`, `window` and `smoke` run twice (all pass
again, the same 2 fixed skips).
No new dependency; Cargo.lock is unchanged. Open: the hyper-shell side
(wallpaper metadata, screenshot tagging, night light) belongs to the HyperTK
session; HyperTK must commit after set_image_description.

Round r5 (2026-12-29, from the owner's use of the session and the laptop):

- **Closing means the background.** The owner asked that every close except a
  kill behave like the overview's close button. `killactive`, `closewindow`
  (the dock's close, a console), the touchpad's close gesture, a taskbar's
  close through foreign-toplevel and a group bar's close button now send a
  window to the background while HyperDE's background state is on, through
  one function (`home::background::close_by_user`); dialogs, kiosk programs'
  windows and every window while the state is off still get the close
  request, and kills stay kills. The new dispatcher `requestclose` always
  sends the close request; HyperDE uses it for force stop and the end of the
  session (it used `closewindow`). A window entering or leaving the
  background is now a `WindowChanged` to the shell (its `background` flag was
  right but reached the shell only by chance, through the suspended state),
  so the dock can drop its running indicator. docs/BACKGROUND.md decision 4
  and section 3.1 record the extension.
- **The on-screen keyboard types into every app.** On the laptop the shell's
  keyboard typed nothing into apps without text-input-v3 (the shell logged
  that the contract had no call for it). Contract 1.9 adds the shell's virtual
  keyboard (`Host::virtual_keyboard_type`, `Host::virtual_keyboard_key`,
  `keyboard::HeldModifiers`): a keyboard device of the compositor's own with a
  keymap of the typed keysyms, past the hotkeys and key bindings, sent after
  the running call into the shell returns (docs/DESKTOP.md section 4.12).

Tests: `closes_the_user_asks_for_go_to_the_background_while_dialogs_and_requestclose_still_close`
(`tests/background.rs`), `a_window_going_to_the_background_and_back_reaches_the_shell` and
`the_shells_virtual_keyboard_types_through_a_keyboard_device_of_its_own` (`tests/embed_desktop.rs`),
`contract_1_9_additions`, the dispatcher table and parser cases of `requestclose`, HyperDE's `apps_units`.

Round r6 (2026-12-29): on a machine without a physical keyboard (the shell's
test rig, a tablet without its keyboard) the first key of the shell's virtual
keyboard reached no client: the device appeared with that key, and the seat
did not even announce it (no capabilities update). The device is now made
when the embedded shell registers, the seat's capabilities follow it, the
keyboard that was active stays active, and the device announces no layout.
Test: `the_shells_virtual_keyboard_is_on_the_seat_from_the_start`
(`tests/embed_desktop.rs`).

Round r7 (2026-12-29): the shell's virtual keyboard put every keysym on the
next free keycode, so Return arrived as the key "2" and BackSpace as Escape
for clients that read the physical key (Chromium and Electron derive the DOM
`code` from it). Its keymap is now a US PC layout on the real PC keycodes,
with Shift for the shifted characters; other characters go on the spare keys
F13 to F24. Tests: the unit tests of `devices/shell_keyboard.rs` and the
keycodes in `the_shells_virtual_keyboard_types_through_a_keyboard_device_of_its_own`.

## 1. Totals

Third-party code HyperWM is derived from is listed with its licence in `NOTICE`; the
licence texts are in `LICENSES/`. The Rust workspace has the members listed in
section 2; each fleet's section 0 entry has its line and test counts.

| Component | License | State |
|---|---|---|
| the compositor and its libraries | BSD-3 | done (crates/compositor and the platform crates; Vulkan renderer, dconf configuration; the plugin API became the shell's embedding interface, ARCHITECTURE.md) |
| hyperctl | BSD-3 | done (crates/ctl) |
| start-hyperwm | BSD-3 | done (crates/start; its tests are Rust tests) |
| the backend | BSD-3 | done (crates/backend; the nested Wayland backend since Picture and tools) |
| the utility library | BSD-3 | done (crates/utils) |
| the protocol code generator | BSD-3 | done (crates/scanner) |
| the colour code | BSD-3 | done (crates/graphics; EGL part not included) |
| HyperWM's own protocols | BSD-3 | done (`crates/protocols/protocols/hyperwm/`, license text in LICENSES/) |

## 2. Target Cargo workspace (prefix hyperwm-)

Existing: utils, wayland-server, scanner, drm, protocols, xtask, from
B1 xkb, seat, uevent, displayinfo, icc, eis, from B2 evdev and libinput, and
from the fleet Foundation backend, drm-mock, vulkan, graphics, xcursor,
lineedit and config, and from the fleet Skeleton compositor
(`hyperwm-compositor`), embed (`hyperwm-embed`), hyperde-dbus
and test-client (`hyperwm-test-client`) (section 0).
The fleet Desktop added no crate: it filled hyperwm-compositor's desktop
modules (src/desktop, layout, output, state, workspace, keybinds, hotkeys,
pointer, devices, bell, the input and session managers and 51 protocols)
and grew hyperwm-embed to contract 1.2. Contract 1.3 (the overview's element
roles, output styles, overlay flags and events) was added by hand on
2026-12-27, and the fleet Overview added the crate overview
(`hyperwm-overview`, Apache-2.0) and the compositor's module
`src/overview/` (section 0, docs/OVERVIEW.md). Contract 1.4 (home: the
module `home`, `Event::Home`, `OutputInfo::home`) was added by hand on
2026-12-28 (docs/HOME.md). The fleet Picture and tools added the crates x11
(`hyperwm-x11`), ctl (`hyperwm-ctl`, binary `hyperctl`),
start (`hyperwm-start`, binary `start-hyperwm`), hyperde (binaries `hyperde`
and `hyperde-zram`), pipewire-stream (`hyperwm-pipewire-stream`) and portal
(`hyperwm-portal`, binary `xdg-desktop-portal-hyperwm`), the compositor's
modules `render/` (the Vulkan renderer, with its shaders in
`crates/compositor/shaders`), `xwayland/`, `ipc/`, `managers/screenshare/`,
`kiosk/`, `home/` and the embed host's `render`, `textures`, `transforms` and
`event_loop`, and the backend's `backend::wayland`,
and contract 1.5 of hyperwm-embed (section 0, docs/PICTURE.md). Acceptance
added the crates lua (`hyperwm-lua`) and the compositor tester
(`hyperwm-acceptance` and `hyperwm-acceptance-*` in `crates/acceptance` and
`crates/acceptance-*`), the compositor's modules `src/lua/`,
`config/dconf/runtime.rs` (now `config/runtime.rs`) and `embed/settings.rs`, the backend's
`allocator/headless.rs`, `cargo xtask dist`, and contract 1.6 of hyperwm-embed
(section 0, docs/ACCEPTANCE.md).

Outside this workspace: the Wayland client core (client half of libwayland,
needed because the nested Wayland backend is a client) comes from
the HyperTK project's separate repository, and so do the input stack (evdev,
libinput, uevent; moved there on 2026-12-26) and gesture recognition
(ARCHITECTURE.md section 4). D-Bus (seat's logind backend, the
dconf writer, optional portals) goes through the `zbus` crate.

Crates (leaf first):
- `libinput` (done in B2 as `hyperwm-libinput`, with `hyperwm-evdev` below it); moved to HyperTK with evdev and uevent on 2026-12-26 as `hypertk-libinput`, `hypertk-evdev` and `hypertk-uevent` (ARCHITECTURE.md section 4).
- `x11`: x11rb-based (MIT/Apache, pure Rust) wrappers for xcb, xcb-icccm, xcb-composite, xcb-res, xcb-xfixes, xcb-render and an xcb-errors substitute; done in Picture and tools as `hyperwm-x11`, with an in-process fake X server for tests.
- `text`: not a crate here; HyperTK's `hypertk-text` replaces cairo and pango (the compositor's `render::text_engine` draws with it since Picture and tools).
- `graphics`: done in Foundation as `hyperwm-graphics` with the colour code only; the image decoders and the text resource come from HyperTK, EGL and cairo are dropped.
- `xcursor`: the Xcursor file and theme reader (with `Inherits`), `hyperwm-xcursor`.
- `lineedit`: done in Foundation as `hyperwm-lineedit`, the readline replacement for hyperctl.
- `dconf`: not a crate here; GVariant, GVDB and dconf with its writer service come from HyperTK (`hypertk-gvariant`, `hypertk-gvdb`, `hypertk-dconf`, read-only path dependencies of hyperwm-compositor since Skeleton). Since fleet 4 the compositor uses them only to sync the cursor theme; the settings files are read by `hypertk-luaconf` and edited by `hypertk-luaedit`.
- `config` (schema, typed values, the configuration manager, rules, keybind tables): Foundation built `hyperwm-config` with the typed option values and the dconf schema of all 407 options; Skeleton adds the list layout (`org.hyperde.hyperwm.lists`), the first-launch defaults and the classic dispatcher table there, while the configuration manager, the rule managers, the executor and the dispatchers' implementations live in `compositor::config` (they call into the compositor; docs/SKELETON.md, section 2).
- `backend`: done in Foundation as `hyperwm-backend` (DRM, headless and null backends, session, swapchain, allocators); the nested Wayland backend (`backend::wayland`) was added in Picture and tools.
- `drm-mock`: done in Foundation as `hyperwm-drm-mock`, the in-process DRM device, sysfs fixtures, fake seat and EDID builder that the backend and Vulkan tests use (dev-dependency only).
- `vulkan`: done in Foundation as `hyperwm-vulkan`, the Vulkan core under the later renderer (loader opened at run time, device selection by DRM node, memory, images, dmabuf import and export, explicit sync, framebuffers, pipeline cache, format table, colour-management shader helpers, the NVIDIA static-TLS workaround); the backend's DRM renderer already runs on it. Added by hand on 2026-12-27, for HyperTK's move onto it: implicit sync on dmabufs, sync_file merging, the DRM syncobj capability check and the shared device of the embedded shell (ARCHITECTURE.md section 4).
- `protocols` (exists: generated bindings of every XML); the protocol implementations are `compositor::protocols` (docs/SKELETON.md, section 2).
- `render` (Vulkan via ash on top of `hyperwm-vulkan`, SPIR-V built in xtask): done in Picture and tools as the compositor's module `render/` (a crate of its own would form a cycle with the compositor's types), with the shaders in `crates/compositor/shaders`.
- `compositor` (library: everything not above) + `hyperwm` bin (the standalone window manager): done in Skeleton as `hyperwm-compositor` with B7 and B8 and FLEET stubs for the rest; the desktop model, layouts, outputs, keybinds, input, seat, the session managers and the remaining protocols done in Desktop (B9 to B12), with HyperWM's gesture adapters, tablet mode, rotation and workspaces per monitor in `managers/`; the renderer (`render/`, on Vulkan), Xwayland, IPC, screen capture, the kiosk outputs, home and the background state done in Picture and tools; `ctl` and `start` below.
- `embed` (`hyperwm-embed`, `crates/embed`): the shell's embedding interface, types and traits only, done in Skeleton (ARCHITECTURE.md section 2; contract version 1.1, 1.2 since Desktop, 1.3 and 1.4 by hand, 1.5 since Picture and tools); the compositor's side is `crates/compositor/src/embed/`, which serves every Host method since Picture and tools (the four that needed the renderer and 1.5's event-loop methods included). The `hyper-shell` binary, which links `hyperwm-compositor` with HyperTK and the shell, lives in the shell's repository.
- `overview` (`hyperwm-overview`, `crates/overview`, Apache-2.0): hyper-shell's window overview (recents) and the window side of its gesture navigation as plain logic that builds the overview scene, done in Overview, then redesigned in Overview 2 (desks as rows, windows as covers, a window menu and a close button, a projective scene transform); the compositor's glue is `compositor::overview` and the drawing is the renderer's pass element (Picture and tools; docs/OVERVIEW.md).
- `hyperde-dbus` (`crates/hyperde-dbus`): the D-Bus interface between HyperDE and the shell and the inhibitor interfaces HyperDE answers, done in Skeleton (ARCHITECTURE.md section 5).
- `test-client` (`hyperwm-test-client`, `crates/test-client`): client bindings and runtime for in-process protocol tests, done in Skeleton.
- `hyperde`: the session manager (ARCHITECTURE.md section 5), done in Picture and tools with the binaries `hyperde` and `hyperde-zram`.
- `ctl`, `start`: the IPC client and the watchdog launcher, done in Picture and tools as `hyperwm-ctl` (`hyperctl`) and `hyperwm-start` (`start-hyperwm`).
- `pipewire-stream`, `portal`: the PipeWire video stream on hypertk-pipewire and the screen-sharing portal, done in Picture and tools as `hyperwm-pipewire-stream` and `hyperwm-portal` (`xdg-desktop-portal-hyperwm`).

## 3. External dependency replacements

| Dependency | License | Used by | Plan |
|---|---|---|---|
| libwayland-server/client | MIT | everything | crates/wayland-server (done); the client core comes from HyperTK (separate repository) |
| wayland-protocols and the wlr, KDE and ext XML | MIT / BSD-3 | protocols | vendor XML into crates/protocols/protocols with license texts in LICENSES/, generate with the scanner (done: 65 XML in crates/protocols/protocols/<origin>/; the KDE server decoration XML is LGPL-2.1-or-later and is not vendored, HyperWM's own description of it is in `protocols/hyperwm/` under the project's license) |
| libdrm | MIT | the backend | crates/drm (done) |
| gbm (mesa) | MIT | the backend's allocator, the pointer manager | runtime dlopen of the driver's libgbm.so.1 as the primary path; Vulkan-native dmabuf allocation (VK_EXT_image_drm_format_modifier + external_memory_dma_buf) as the fallback when libgbm is missing, or first with `HYPERWM_ALLOCATOR=vulkan`. Seen on NVIDIA's driver: the display does not show what is drawn into scanout buffers allocated through Vulkan (a 3840x2160 output kept the memory's earlier contents on screen, while reads through the GPU saw the frame); buffers from the driver's libgbm show correctly. Headless only (`HYPERWM_HEADLESS_ONLY=1` or `hyperwm --headless`): `init_server` creates the headless backend alone (no seat session, no DRM node, no nested Wayland backend), and since the backend creates an allocator only for a DRM node, the compositor gives it the headless allocator (`crates/backend/src/allocator/headless.rs`): linear Vulkan images of the device the renderer picks without a DRM node (lavapipe included), exported as dmabufs, so headless outputs render; the driver's export descriptors (lavapipe's /dev/udmabuf and its memfds) are made close-on-exec after each allocation. `main` removes the variable from its environment, so the programs the compositor starts do not inherit the switch. A `BackendRequest` of an embedder or a test takes precedence |
| libinput, libevdev | MIT | the backend | HyperTK's crates/libinput and crates/evdev (done here, moved on 2026-12-26; no mtdev, libwacom or Lua plugins; quirks stay runtime data) |
| libxkbcommon | MIT | the compositor, the backend | crates/xkb (done; xkeyboard-config data stays a runtime data dependency) |
| libseat | MIT | the backend session | crates/seat (done; logind through zbus) |
| libudev | LGPL-2.1 | the backend session, DRM and props | HyperTK's crates/uevent (done here, moved on 2026-12-26; clean-room, never copy) |
| libdisplay-info + hwdata pnp.ids | MIT / GPL data (pnp.ids) | the DRM backend | crates/displayinfo (done); pnp.ids is read from the system at runtime when present and never bundled; without it the raw three-letter code is kept |
| pixman | MIT | the utility library's regions, the backend | region32 native in `utils::math::pixman_region` (done, LICENSES/pixman-MIT.txt); CPU blits in the compositor if needed |
| EGL/GLES3, glslang | various | the renderer | dropped; Vulkan (ash, MIT/Apache) with SPIR-V compiled in xtask (naga, MIT/Apache) |
| cairo, pango, pangocairo | LGPL/MPL | text and images | HyperTK's `hypertk-text` and `hypertk-image` |
| libXcursor | MIT-style | the XCursor manager, the cursor manager | own Xcursor file parser in crates/xcursor |
| gio-2.0 (GSettings) | LGPL | the XCursor manager only | dconf reader (cursor theme/size keys) |
| sd-bus (via libseat's logind backend) | LGPL | the backend session | `zbus` crate (MIT), blocking API |
| re2 | BSD-3 | window rule regex, permissions, swallow | `regex` crate (MIT/Apache; both linear-time, no backreferences) |
| muparser | MIT-like | config expressions | small own expression evaluator (+ - * / functions) |
| lcms2 | MIT | the ICC loader | crates/icc (done; matrix/TRC profiles only) |
| libcanberra | LGPL | the bell | dropped; the bell plays nothing by default (see section 7) |
| libeis | MIT | input capture | crates/eis (done) |
| libuuid | BSD-3 | the token manager | `uuid` crate or own v4 from getrandom |
| xcb, xcb-icccm/composite/res/xfixes/render, xcb-errors | MIT | xwayland | crates/x11 on x11rb |
| a scripting language runtime | MIT | a scripted configuration | dropped with the dconf switch, then back as Lua 5.5 (mlua) in Acceptance part 2; since fleet 4 it is the configuration language (docs/CONFIG.md) |
| glaze (JSON) | MIT | a few modules | serde_json (MIT/Apache) or a small own JSON writer |
| a function hook library | BSD-2 | the plugin system | dropped |
| tracy | BSD-3 | debug | dropped |
| libpng/jpeg/webp/giflib/libheif/libjxl/librsvg | mixed | image decoding | HyperTK's `hypertk-image`; AVIF/JPEG-XL deferred; SVG deferred (resvg is MPL-2.0 in old releases, forbidden) |
| readline | GPL | hyperctl | small permissive line editor in-tree |
| epoll-shim, kqueue backend | - | the utility library | dropped (Linux only) |
| systemd (sd-daemon) | - | the SD daemon helper | generic NOTIFY_SOCKET datagram, works without systemd; no logind-only paths |

## 4. Compositor modules

Format: module - purpose - external dependencies - target.

| Module | Purpose | Ext. deps | Target |
|---|---|---|---|
| top (compositor, main, defs, macros) | startup, global state, main loop | utils | compositor::{main,compositor} |
| animation/ | animation manager, workspace animation controller, controllers | utils animation | compositor::animation |
| bell/ | system bell, rotating player thread | none | compositor::bell (no sound backend) |
| config/ | option registry, rule parsers, animation tree, monitor and workspace rules, executor | Lua files (hypertk-luaconf; dconf before fleet 4) | values in the `config` crate; the manager on the Lua files, shared, supplementary in compositor::config |
| debug/ | logger, crash reporter, debug overlay | none | compositor::debug |
| desktop/ | windows, layers, popups, subsurfaces, groups, lock surfaces, rules, focus, hit testing, view state | regex (rules) | compositor::desktop |
| devices/ | keyboard, mouse, tablet, touch, virtual devices | libinput (HyperTK), xkb | compositor::devices |
| error_overlay/ | config error overlay | hypertk-text | compositor::error_overlay |
| event/ | event bus | utils signal | compositor::event |
| helpers/ | colours, formats, DRM, colour management, SD daemon, system info, misc | icc | compositor::helpers, `icc` |
| hotkeys/ | vicinae/xx hotkey manager | - | compositor::hotkeys |
| i18n/ | translations | utils i18n | compositor::i18n |
| init/, input/, macros/ | startup helpers, keys, macros | - | compositor::{init,input} |
| ipc/ (s1, s2) | the IPC socket protocols (commands, events) | serde_json | compositor::ipc |
| keybinds/ | bind registry, resolver, match, input state | xkb | compositor::keybinds |
| layout/ | window placement: dwindle, master, monocle, scrolling, floating; targets; supplementary; spaces | - | compositor::layout |
| managers/ | seat, input handling, gestures, screenshare, fullscreen, permissions, tokens, protocol manager | eis, uuid | compositor::managers |
| notification/ | in-compositor notifications | hypertk-text | compositor::notification |
| output/ | Monitor, damage ring, frame scheduler, zoom, work buffers, commit coordinator | backend | compositor::output |
| pointer/ | cursor, pointer manager, shape overrides | xcursor, gbm | compositor::pointer |
| protocols/ | all Wayland protocol implementations | wayland-server, protocols | compositor::protocols (bindings: `protocols` crate) |
| render/ | Vulkan renderer, passes, decorations, blur, shader effects | ash, naga | `render` (Vulkan); shaders GLSL to SPIR-V |
| state/ | monitor and workspace state/query controllers | - | compositor::state |
| workspace/ | regular/special workspaces, trackers | - | compositor::workspace |
| xwayland/ | Xwayland server, XWM, selection/DND | x11rb | compositor::xwayland + `x11` |
| kiosk/, home/, overview/ | kiosk outputs, home and background state, overview glue | - | compositor::{kiosk,home,overview} |
| tests | unit and integration tests | - | Rust tests next to each module |

## 5. Platform libraries

- `backend` (`crates/backend`): backend orchestration and scheduling, the session (libseat, udev enumeration and hotplug), the DRM backend (connectors, CRTCs, planes, modes, EDID, leases, gamma, VRR, atomic and legacy commits, the commit thread, the renderer), the nested Wayland backend, the headless and null backends, the allocators and the swapchain, the input, output and buffer abstractions.
- `utils` (`crates/utils`, done): math (vectors, boxes, edges, regions on the native pixman region code, matrices), memory (the pointer model: `Sp`, `Wp`, `Up`, `Asp`, `Awp`, `Pinned`, `Mut`, `Global`, docs/CONVENTIONS.md section 1), signals with RAII listeners, the event loop (epoll), animation (animated variables, bezier curves, springs), os (file descriptors, processes, proc locks, semaphores, files), string helpers (with the `stoi` family), cli, i18n, path, state (the key-value state file) and the scope guard.
- `xcursor` (`crates/xcursor`): the Xcursor file and theme reader (theme search with `Inherits`, loading by nominal size).
- `graphics` (`crates/graphics`): colour conversions (RGB, HSL, OKLab, XYZ, primaries), white adaptation.
- `scanner` (`crates/scanner`, done): server and client modes, Rust enums as open newtypes, generated code checked by golden files and compiled against the real core.

## 6. Portability notes (musl + glibc, no -isms)

Constructs that must not be used:
- `execinfo`/backtrace and `__GLIBC__` branches in the crash reporter, the signal-safe writer and the helper functions. Use `std::backtrace` from a panic hook, a signal-safe frame-pointer walker, or nothing; never `backtrace()`.
- `dlopen` with RTLD_DEEPBIND: there is no plugin loader; the embedded shell is linked in, never loaded. The libgbm dlopen (the primary allocator) uses plain RTLD_NOW and works on both libcs.
- `prctl`/`pthread_setname_np` in several files: use rustix `prctl` (Linux) only.
- libudev, systemd (the SD daemon helper): replaced by the uevent crate and a generic NOTIFY_SOCKET datagram.
- Anything under `target_env`: avoid; if needed, implement and test both. The foundations have none.
- NVIDIA userspace (GBM/EGL/Vulkan) is glibc-only. On a musl host the Vulkan loader and driver ICD are resolved at runtime, so the compositor must not link libvulkan: ash with the `loaded` feature (libloading), plus documentation for running with a glibc driver userspace on musl hosts. To be settled in B6.

Every crate is checked on the musl host with `cargo check --target x86_64-unknown-linux-gnu`.

## 7. Open decisions and risks

1. Scripting features without a dconf analog: user callbacks, event subscriptions, timers, custom layouts, keybind callbacks. Decided first: dispatcher strings and exec commands for binds, built-in Rust layouts only, no event scripting. Changed by the owner on 2026-12-28: Lua 5.5 for rules and what dconf cannot express, and `hyperctl eval` and `repl` run Lua (docs/SCRIPTING.md). Changed again on 2026-12-29 (fleet 4): the settings themselves are Lua files (`hyperwm.lua` and its modules, docs/CONFIG.md), with a runtime layer for `hyperctl keyword` and eval (docs/KEYWORD.md).
2. dconf: the GVariant file format and the D-Bus writer are implemented from the public format description, not from LGPL dconf code (they remain for the cursor sync). The key layout for lists was decided in Skeleton and has since moved to Lua entries with the same fields: `org.hyperde.hyperwm.lists`, one `aa{sv}` key per list (docs/SKELETON.md section 4.8, `crates/config/src/schema/lists.rs`).
3. Allocation on NVIDIA without gbm: needs a test on real hardware; mock path for CI tests.
4. Shader toolchain: naga's GLSL frontend coverage (~50 shader files) was a risk; settled in Picture and tools: every built-in shader compiles with naga 30.0.1 into 81 committed SPIR-V modules (docs/PICTURE.md section 9 has the workarounds), and user screen shaders compile with naga at run time.
5. libinput is covered (B2, finished by B2b) including touchpads: the gesture state machine, the touchpad dispatch wired into evdev and device pairing (see section 0). What stays missing by design: no libwacom (tablet tools have no names, pad LED mode groups and button counts are not read from the database, Wacom touchpads do not rotate for left-handed use), no mtdev (protocol-A touchscreens are unsupported), no Lua plugins, no debug tools, and no libevdev-uinput (SimDevice replaces it in tests only). Residual risk: hypertk-uevent's input classification is verified only against the litest devices, not against systemd's input_id on real hardware.
6. Cursor themes are Xcursor themes only; SVG cursors are not drawn by HyperWM. AVIF and JPEG-XL are deferred until permissive decoders are chosen.
7. Bell sound without libcanberra: decided in Desktop. `bell::impl_::shell::ShellImpl` sends hyperwm-embed's `Event::BellSound` (`Default` or a file) to the embedded shell, whose HyperTK side plays it; standalone HyperWM has no sound player, so its bell is silent.
8. Test harness: the compositor tester runs the compositor on the headless backend and drives it with hyperctl; real DRM devices and a running desktop session are never touched. Built in Acceptance parts 1 and 2 (docs/ACCEPTANCE.md): the real `hyperwm` binary runs headless-only on the software Vulkan driver (`HYPERWM_HEADLESS_ONLY=1` or `--headless`).
9. Earlier Vulkan experiments outside this repository were not consulted; nothing may be copied from them without a license review.
10. The fleets below run one at a time, in their order; each is decided on its own once the one before it is verified.
11. The desktop architecture (decided 2026-12-25, ARCHITECTURE.md) follows GNOME's division of roles. HyperDE is the session manager (gnome-session); hyper-shell is one process with the compositor (gnome-shell with libmutter), through `hyperwm-embed`; HyperWM also runs standalone as a complete window manager; the input stack and gesture recognition live in HyperTK. Risks: a panic in the shell must not end the session (every call into the shell runs under `catch_unwind`), and the shell's frame time adds to the compositor's. The extra work is a first rough figure, not yet counted from the plan.

## 8. Fleets

B1 and B2 (finished by B2b) are done (section 0), and so are the fleets Foundation and Skeleton (2026-12-25), Desktop
(2026-12-27), Overview (2026-12-27), Overview 2 (2026-12-27 to 2026-12-28), Picture and tools (2026-12-28) and Acceptance (2026-12-28, two parts; section 0 has each). What remains is one test on real hardware; the five original fleets were merged on 2026-12-25 from the former batches B3 to
B17 and from the session layer the batches did not cover. The desktop architecture (ARCHITECTURE.md, GNOME's division
of roles) adds to them what its section 6 lists; the bullets below include it. Inside a fleet the
stages run in dependency order, independent ones at once (at most 14 agents at a time); each fleet has completion
criteria instead of time budgets, a completion audit with finishers (at most three rounds), a review after each layer
and one integration at the end. The unit tests of each module are written with that module.

Shared with HyperTK, which builds them as crates without UI and HyperWM uses: GVariant, GVDB and dconf with its writer
service, text shaping and fonts, the image decoders and SVG, the Wayland client core, the input stack with gesture
recognition, and one low-level Vulkan crate, since the compositor and the embedded shell share one device.
The shell's own applications on top of the compositor are HyperTK's work too: the dialogs (polkit, Wi-Fi secrets,
Bluetooth pairing, "application not responding", permission prompts, which replace `hyperwm-dialog`), the screenshot
selection and colour picker, the settings application and the greeter that replaces greetd (GPL). The shared Wayland
connection code moves into a crate of its own (`hyperwm-wayland-wire`) between two HyperTK fleets, as connection.c is one
file for both sides in libwayland.

Estimates in wall-clock hours are sums of the stage times measured in Foundation (5 h 9 min), Skeleton (5 h 14 min),
Desktop (7 h 32 min over two runs), Overview (2 h 30 min) and Overview 2 (2 h 18 min): the architect 50-65 min
(Overview 37 min, Overview 2 46 min), each code stage 55-80 min (one more wave when a stage has more units than the 14
agents that run at once; Desktop's second stage of 12 larger units ran 91 min until the stop and 68 min after the
resume), the completion loop of four audits and three rounds of finishers 1 h 40 min to 1 h 55 min (Desktop 1 h 39
min: audits 7-14 min, the first round of finishers 38 min, the later ones 7-11 min), but a single audit of about 10
min when it finds nothing left (Overview: the architect assigned every test by name), the
reviews 30-60 min (Desktop 35-61 min) and the integration 15-25 min (Desktop 16.5 min). The ranges below include the
desktop architecture's additions. The least certain are the Vulkan renderer (new design) and the time two large fleets
on one machine take together.

- **Foundation** (5-8 h; done 2026-12-25 in 5 h 9 min; section 0 has the numbers and exclusions; the nested
  Wayland backend moved to Picture and tools): B3 without the parts HyperTK supplies (colour management, the line editor, cursor themes), B4 backend core (session wiring, input glue,
  output/buffer/allocator/swapchain, frame scheduler, headless, null, nested Wayland, mock DRM ioctl layer), then B5 DRM
  backend (props, connector/CRTC/plane state, atomic, legacy, commit thread, scanout, leases, gamma, CTM, VRR, HDR) and
  B6 Vulkan core (loader, device and queues, dmabuf import and export, explicit sync, textures and framebuffers, pipeline
  cache, shader build in xtask, colour-management shader helpers) at once. Also the dconf schema of every compositor
  option, which HyperTK's settings application needs early.
- **Skeleton** (6-9 h; done 2026-12-25 in 5 h 14 min; section 0 has the numbers and exclusions; the KDE server decoration XML
  is replaced by HyperWM's own description, decided 2026-12-26): B7 protocol core and surface model (bindings for every XML including HyperWM's own protocols,
  core protocols, surface state queue, buffer types, xdg-shell, layer-shell, dmabuf, syncobj, viewporter,
  fractional-scale, presentation), then B8 config and compositor skeleton (config on dconf for the 407 options,
  dispatchers in the classic syntax, helpers, debug and logging, event bus,
  i18n, animation, event loop, init and the compositor object, notification model). Its architect also writes `hyperwm-embed`, the shell's
  embedding interface covering the shell's needs (ARCHITECTURE.md section 2), and the D-Bus interface between HyperDE
  and the shell (section 5), with the event bus and dispatcher hooks they need, so that HyperTK builds its embedded
  backend against them while the next fleets run; `hyperwm-embed` then changes only by additions.
- **Desktop** (5-6.5 h, two code stages; done 2026-12-27 in 7 h 32 min over two runs: 3 h 28 min until the usage
  limit stopped it on 2026-12-26, 4 h 4 min after the resume; section 0 has the numbers and exclusions, docs/DESKTOP.md
  section 0 the as-built notes): before it, HyperTK's gesture crate is done (fleet 3, verified on 2026-12-26) and the
  input stack moved to HyperTK on 2026-12-26 (ARCHITECTURE.md section 4). B9 desktop model (views, windows, layers, popups, groups, state, rules, history,
  workspaces), then at once B10 layouts, outputs and keybinds (dwindle, master, monocle, scrolling, floating, Monitor,
  damage, scheduler, zoom), B11 input and seat (devices, pointer and cursor, the input manager, gestures taken from HyperTK's
  recognition with no recognizers of its own, tablets, constraints, input method, fullscreen, permissions, session lock,
  input offered to the embedded shell before clients, focus targets for shell elements) and B12 the remaining protocols
  (foreign toplevel, output management, gamma, DRM lease, wl_drm, colour management, tablet, text input,
  activation, idle; the capture protocols go with screen sharing to Picture and tools). Tablet mode, automatic rotation and workspaces per monitor land here too, as mutter does them in GNOME. The
  seven patches HyperDE carries land here: touch long press as a right click and its cancel dispatcher,
  tablet-mode switch binds, the bottom-edge touch swipe, text-input-v3 enable resets, the pointer held on its
  surface without keyboard focus, and the long press left to programs that select text themselves. Its layout,
  ownership and contracts are in `docs/DESKTOP.md` (the fleet's architect, 2026-12-26).
- **Overview** (4.5-5.5 h, one code stage; decided and done 2026-12-27 in 2 h 30 min: the architect 37 min, the code
  stage 48 min, one audit of 9 min with nothing left, the reviews 45 min, the integration 11 min; section 0 has the
  numbers and exclusions, docs/OVERVIEW.md the decision, the contracts and the open points): HyperWM draws
  hyper-shell's recents and the window side of its gesture navigation itself. This fleet does everything but the
  drawing: `hyperwm-overview` (Apache-2.0: the desk model, layout, springs, transitions, the state machine, input,
  navigation, the chrome and the overview scene, carried over from hyper-shell's own code), the compositor's glue (model,
  input route, keyboard focus, actions, frame callbacks to the desks shown, the built-in navigation gesture, the
  `overview` dispatcher, the configuration, the shell's styles and overlay flags), and contract 1.3 of
  `hyperwm-embed`, which is in place since 2026-12-27. It can run beside HyperTK's fleet 4.
- **Overview 2** (2 h 30 min to 4 h 40 min, counted from the Overview fleet's measured stages: those times with one
  audit at the lower end, each stage a quarter longer and three rounds of finishers at the upper, since no source
  tests can be carried over; decided 2026-12-27, done 2026-12-27 to 2026-12-28 in 2 h 18 min: the architect 46 min, the code
  stage 35 min, one audit of 13 min that found nothing left, the reviews 34 min, the integration 11 min; section 0 has
  the numbers and exclusions, docs/OVERVIEW.md sections 13 and 14 the decisions, contracts, as-built differences and
  open points): the owner's redesign of the overview before Picture and tools draws it. It brings one background (the
  wallpaper itself, still or video with a switch, HDR either way), desks as vertical rows and a desk's windows as a
  horizontal row of covers. Its input puts the wheel and Up and Down on desks and Left and Right on windows. A window
  gets a menu with "Move to desktop" that leaves the focus on the current desk, and a close button. It adds a
  projective transform to the overview scene and replaces the carousel's layout, transitions, tiles, keys and scene.
  The desk model, the phases, the glue and the gesture stay.
- **Picture and tools** (4.5-6.5 h; done 2026-12-28; section 0 has the numbers, exclusions and open points, docs/PICTURE.md the layout, contracts, deviations and end state): B13 render pipeline on Vulkan (renderer, pass elements, decorations, blur, window
  transformers, about 50 shader effects, damage, overlays, screen sharing: managers/screenshare and the capture
  protocols in front of it, screencopy, toplevel export, image capture source and image copy capture), with the embedded shell's elements in the
  render pass on the device it shares with HyperTK, window textures for the shell's thumbnails and effects, and the
  overview's pass element (docs/OVERVIEW.md), and B14 Xwayland, IPC, hyperctl
  and start at once; the nested Wayland backend (on HyperTK's Wayland client core), moved here from
  Foundation; the screen-sharing portal (screen and window
  selection, the PipeWire stream); and HyperDE, the session manager in Rust that replaces
  HyperDE's script (ARCHITECTURE.md section 5): service supervision, `ctl`, logs, the accessibility bus, the activation
  environment without systemd, XDG autostart, logout, shutdown and inhibitors over D-Bus, and the session's default
  configuration. The idle policy (lock, DPMS, suspend) and the lock screen belong to hyper-shell. One unit adds the
  kiosk outputs (docs/KIOSK.md): an output marked `kiosk` cut off from the desktop, one program's window on it through
  its own socket, and its dialogs on the focused desk without focus. Another unit adds home with the windows under the
  desktop (docs/HOME.md; the owner decided that the windows go under the desktop with the window close animation and
  come back with the open animation, the rest is proposed): the `home` dispatcher, the close animation (`windowsOut`) away and the open animation back, hidden
  windows neither drawn nor given input and marked `suspended`,
  and `Event::Home` with `OutputInfo::home` (contract 1.4, in place since 2026-12-28). Units for background apps
  (docs/BACKGROUND.md; the owner decided that apps out of the overview keep running and keep their state, that some are
  never stopped, that the overview's close button sends windows to the background, that this applies only to apps not
  visible in the overview, that every app follows macOS's model and the system stops on its own only HyperTK apps,
  whose state is saved, that memory pressure is handled in layers with a dialog that asks before an app not built with
  HyperTK is closed, and that zram is a hard dependency without which the close button closes as usual; the rest is
  proposed): HyperWM's background action, and HyperDE's launching into cgroups, napping, memory reclaim and
  protection, stop policy, state store, never-stop list, the optional freezer for HyperTK apps ("Freeze background
  apps"), and the zram service with its privileged helper. These units run beside the others, and the estimate is not
  recounted for them. After this fleet the compositor runs nested in a window.
- **Acceptance** (5-7 h, two code stages; done 2026-12-28 in two parts; section 0 has the numbers and exclusions,
  docs/ACCEPTANCE.md the harness and the findings): B15 acceptance harness, then B16 the compositor tester suites
  (47 source suites triaged, 18 groups, 382 tests), the full session on the headless backend with an embedded test
  shell (the group `session`; the real hyper-shell runs in it by changing one path), X11 programs through the real
  Xwayland (the group `xwayland`), and packaging (cports templates for hyperwm and hyperde-rust with both session
  entries, HyperDE and standalone HyperWM, `hyperde-portals.conf` and `hyperwm-portals.conf`, schemas, the libinput
  quirks, man pages; docs/PACKAGING.md; the tarball is packed with `cargo xtask dist` when the trees are final). Part 2
  also brought the owner's decisions of 2026-12-28: the shell runs only embedded (contract 1.6), home over IPC,
  `hyperctl keyword`, and Lua scripting.
- **Lua settings** (fleet 4 of the settings plan, which is not HyperTK's fleet 4; 2026-12-29; section 0, "This round",
  has what changed and docs/CONFIG.md the result): the settings of HyperWM and HyperDE move from dconf and a TOML file to
  the layered Lua files `hyperwm.lua`, `hyperde.lua` and their modules. Its units: the Lua loader (`hyperwm-lua`), the
  configuration manager on it (`hyperwm-compositor`), the option catalogue and packaged defaults (`hyperwm-config`),
  HyperDE and the portal on `hyperde.lua` (with the new crate `hyperde-config`), the zram helper in its own crate, the overview's theme and contract 1.10, the tests and these documents. It is
  built on HyperTK's `hypertk-luaconf` and `hypertk-luaedit` (the settings plan's fleet 3).
- **Test on real hardware**: the full session on DRM, run by a person at the machine; then license, privacy and musl and
  glibc checks across all crates.

Decided on 2026-12-26: `hyperwm-vulkan` becomes the shared Vulkan crate (ARCHITECTURE.md section 4); what
it lacked for HyperTK was added by hand on 2026-12-27, before Picture and tools and HyperTK's fleet 4.
Decisions taken at their fleets: whether HyperWM's dconf writer service replaces the system's dconf service, which
every GTK application talks to (Acceptance); a Miri run, which needs a nightly toolchain (Acceptance); and the
greeter's form, the shell in a greeter mode as GDM runs gnome-shell, before HyperTK builds it.
