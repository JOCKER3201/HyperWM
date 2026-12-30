# Fleet "Skeleton": layout, ownership and contracts

Binding for the units of the Skeleton fleet (docs/MAP.md, section 8): B7 (the
protocol core and the surface model), B8 (the configuration manager and the
compositor skeleton), and the two contracts of the
desktop architecture (docs/ARCHITECTURE.md): `hyperwm-embed` and the D-Bus
interface between HyperDE and the shell. It fixes the crates and files, which
unit owns which file, the contracts between units, the order in which their
work meets and the test plan of each unit. docs/CONVENTIONS.md stays binding for
the coding conventions; this file adds what the fleet needs on top.

Units: protocol-bindings (done before the architect), protocol-core,
surface-buffers, xdg-layer-shell, dmabuf-syncobj, config-manager,
dispatchers, helpers, runtime, compositor-init, embed.

The fleet is done (2026-12-25). Section 1 describes the state the architect
left; every `todo!()` and `TODO` marker it names has since been written.
Fleet 4 (2026-12-29) moved the configuration from dconf to Lua files: section
4.8 is rewritten, and where the other sections still say dconf they describe
what this fleet built at the time (docs/CONFIG.md is current).
docs/MAP.md section 0 has the final numbers, the tests and the
exclusions.

## 1. State left by the architect

Every crate below exists, is a workspace member and builds:
`cargo check --workspace --all-targets --offline` passes, and clippy
`-D warnings` and the x86_64-unknown-linux-gnu check pass for the new and
changed crates.

- Stub files contain the contract: types, fields, trait and method
  signatures. Bodies a unit writes are `todo!("<unit>: <item name>")`;
  files and parts still missing are marked `// TODO: <unit>: ...`.
- Stub files with unread members carry `#![allow(dead_code)]` under a
  comment; the owner removes the attribute when the file is complete.
- Every file's header carries its licence line and its owner.

Written in full (the owner named in section 3 maintains them):

- `crates/embed` (hyperwm-embed): the complete contract with its test
  (`tests/contract.rs`).
- `crates/hyperde-dbus`: the D-Bus definitions, the introspection XML in
  `data/`, and the tests (`tests/introspection.rs` without a bus,
  `tests/bus.rs` on a private dbus-daemon).
- `crates/config/src/schema/lists.rs`: the layout of the list-valued
  settings (section 4.8; it fed the dconf schema generator until fleet 4).
- the first-launch defaults: now `crates/config/data/defaults/hyperwm.lua`
  (section 4.8).
- `crates/test-client`: the client bindings and runtime for protocol tests,
  with its harness (section 8).
- In `crates/compositor`, because every unit calls them from the first line
  on: `macros.rs` (`rassert!`, `assert_or_abort!`, the constants),
  `debug/log/logger.rs` (the `log!` macro and the log path; runtime writes
  `init_is`, `init_callbacks`, `recheck_cfg`, `rolling`),
  `debug/log/rolling_log_follow.rs`, `helpers/env/env.rs`,
  `helpers/memory/memory.rs`, `helpers/signal/signal.rs`, `shared_defs.rs`,
  `input/keys.rs`, `macros/{class,enums}.rs`, `version.rs`, `defines.rs`,
  `protocols/types/surface_role.rs`, and the FLEET stubs of section 5.

## 2. Crate layout

| Crate | Path | Holds | Units |
|---|---|---|---|
| `hyperwm-compositor` | `crates/compositor` | the compositor's sources except what has a crate of its own: `protocols` (the protocol implementations), `config` (ConfigManager on the Lua files, shared, supplementary, dispatchers), `helpers`, `debug`, `event`, `i18n`, `animation`, `managers/event_loop`, `init`, `notification`, `compositor`, `main`, `embed` (the compositor's side of hyperwm-embed); FLEET stubs of later fleets; the binary `hyperwm` | protocol-core, surface-buffers, xdg-layer-shell, dmabuf-syncobj, config-manager, dispatchers, helpers, runtime, compositor-init, embed |
| `hyperwm-embed` | `crates/embed` | the embedding contract, types and traits only | architect (complete); additions only |
| `hyperde-dbus` | `crates/hyperde-dbus` | the D-Bus interface between HyperDE and the shell | architect (complete); additions only |
| `hyperwm-test-client` | `crates/test-client` | test support: client bindings, runtime, harness (dev-dependency only) | protocol-core (maintainer) |
| `hyperwm-config` (exists) | `crates/config` | adds `schema::lists`, the packaged defaults, `dispatchers` (the classic table) | config-manager, dispatchers (section 3) |
| `hyperwm-protocols` (exists) | `crates/protocols` | generated bindings only; `links = "hyperwm-protocols"` passes its OUT_DIR to hyperwm-test-client | protocol-bindings (fixes) |

**Where the protocol implementations live, and why.** The protocol
implementations reach into the whole compositor (the compositor global, the
seat and input managers, the renderer, desktop views, monitors, the event
bus, configuration values, other protocols' globals). In `crates/protocols`
they would need `hyperwm-protocols -> hyperwm-compositor`, while the
compositor depends on the bindings: a cycle. So `crates/protocols` keeps the
generated bindings only (and is unchanged for HyperTK, which does not use
it), and the implementations live in `hyperwm-compositor` under
`src/protocols/`, one file per protocol (docs/CONVENTIONS.md, section 13). The same
reasoning puts ConfigManager, the rule managers, the executor and the
PropRefresher in `hyperwm-compositor::config` (they call into monitors,
workspaces, layouts and the renderer), while `hyperwm-config` keeps what has
no compositor dependency: the option table, the list layout, the
packaged defaults and the classic dispatcher table, which
HyperTK's settings application uses without linking the compositor.

Dependency direction (no cycles): `compositor -> {utils, wayland-server,
protocols, backend, drm, vulkan, xkb, config, graphics, icc, embed,
hypertk-gvariant, hypertk-luaconf, hypertk-dconf}`; `embed -> ash`; `hyperde-dbus -> zbus`; `test-client ->
{utils, wayland-server, protocols}`; `compositor` dev-depends on
`test-client`. The HyperTK crates are read-only path dependencies
(`../../../hypertk/crates/{gvariant,gvdb,dconf,luaconf}`); nothing here is edited
there. No HyperTK crate depends on anything new here except, later,
`hyperwm-embed` and `hyperde-dbus`.

**The compositor's module tree** (snake case,
`mod.rs` per directory, the namesake rule of docs/CONVENTIONS.md section 13):

```
compositor.rs main.rs (lib module; binary: bin/hyperwm.rs) defines.rs macros.rs (+ macros/) shared_defs.rs version.rs
animation/ config/ debug/ embed/ event/ helpers/ i18n/ init/ input/ managers/ notification/ protocols/
desktop/ devices/ keybinds/ layout/ output/ pointer/ render/ state/ workspace/ xwayland/   (FLEET stubs only)
```

The fleet read the configuration from dconf (`config/dconf/`) and had no scripting runtime; Lua scripting came with
Acceptance part 2 and, in fleet 4, became the configuration itself (`config/`, `crates/lua`, `src/lua/`,
docs/CONFIG.md, docs/SCRIPTING.md).
There is no plugin loader; `embed/` serves the shell. `main.rs` is the library
module `main` (`main(args, shell)`); the binary target is
`src/bin/hyperwm.rs` (`autobins = false`). Inside `protocols`, a module is
named `core`: write `::core::...` for the core crate
there.

## 3. Ownership

A unit edits only the files it owns, plus small targeted edits in shared
files: every `Cargo.toml`, every `lib.rs` and `mod.rs` module list,
`docs/SKELETON.md`, `crates/protocols/build.rs`, `xtask`, and the FLEET stub
files (section 5). Re-read a shared file right before each edit; never
rewrite, reorder or reformat it. A unit may add new files inside the
directories it owns (with the module line in the shared `mod.rs`). Never run
`cargo fmt`. A unit never leaves its files in a state that breaks the
crate's build: all units compile one crate, so build often and keep every
intermediate state compiling. A unit that needs a signature in another
unit's file changed changes it with a targeted edit, fixes every caller, and
notes it in its result (as in Foundation).

Build directories: `target/<unit>`, `target/<unit>-clippy`,
`target/<unit>-gnu`, and `target/<unit>-hypertk` for the HyperTK check of the
frozen crates.

### protocol-core

The protocol base (`protocols/wayland_protocol.rs`) and `protocols/core/`
without the seat and input managers.

Owns in `crates/compositor/src/`: `protocols/mod.rs` (maintainer; shared),
`protocols/wayland_protocol.rs`, `protocols/core/mod.rs`,
`protocols/core/{compositor,subcompositor,shm,output,seat,data_device}.rs`;
`crates/test-client/**` (maintainer). Tests: `crates/compositor/tests/compositor.rs`,
`tests/output.rs`, `tests/protocol_core.rs`, `tests/common/mod.rs` (maintainer; other units
append helpers).

### surface-buffers

`protocols/types/` and the protocols viewporter, fractional scale,
presentation time, single pixel and content type.

Owns: `protocols/types/mod.rs` (maintainer; shared),
`protocols/types/{buffer,wl_buffer,dma_buffer,surface_state,surface_state_queue,surface_role,content_type,data_device}.rs`,
`protocols/{viewporter,fractional_scale,presentation_time,single_pixel,content_type}.rs`.
Tests: `tests/surface_state.rs`, `tests/surface_protocols.rs`.

### xdg-layer-shell

XDG shell (xdg_wm_base, positioner, surface, toplevel, popup, configure
serials, the state machine) and layer shell.

Owns: `protocols/{xdg_shell,layer_shell}.rs`. Tests: `tests/xdg_shell.rs`,
`tests/layer_shell.rs`.

### dmabuf-syncobj

Linux dmabuf (formats and modifiers from the backend and hyperwm-vulkan, the
feedback with tranches and the format table, params, buffer creation) and
DRM syncobj (timelines, acquire and release points on hyperwm-drm's syncobj
API).

Owns: `protocols/{linux_dmabuf,drm_syncobj}.rs`. Tests: `tests/dmabuf.rs`,
`tests/dmabuf_feedback.rs`, `tests/drm_syncobj.rs`. `hyperwm-drm-mock` may be
added as a dev-dependency of hyperwm-compositor (targeted edit).

### config-manager

The configuration manager, `config_value` and `redirectable_config_value`,
`config/shared/` (types, config errors, animation, inotify, monitor,
parser utils, workspace) and `config/supplementary/` (executor, jeremy,
prop refresher), on the Lua files (it was dconf when the fleet ran).

Owns: `config/mod.rs` (maintainer; shared), `config/config_manager.rs`,
`config/config_value.rs`, `config/redirectable_config_value.rs`,
`config/manager.rs`, `config/lists.rs` and `config/runtime.rs` (the IConfigManager implementation, renamed from `config/dconf/**` by fleet 4),
`config/shared/mod.rs` (maintainer; shared), `config/shared/{config_errors,types}.rs`,
`config/shared/{animation,inotify,monitor,parser_utils,workspace}/**`,
`config/supplementary/**`. In `crates/config`: `src/schema/lists.rs`
(maintainer after the architect), targeted additions for the
`ConfigValue` population hook (`src/config_value.rs`), and the PropRefresher
part of `src/supplementary/prop_refresher/prop_refresher.rs` if it moves
there (it stays in the compositor otherwise). Tests: `tests/blur_variants.rs`,
`tests/monitor_parser.rs`, `tests/redirectable_config_value.rs`,
`tests/parser_utils.rs`, `tests/workspace_rule_manager.rs`, the
configuration tests (section 7), `tests/config_lua*.rs`.

### dispatchers

The dispatchers in the classic syntax.

Owns: `config/shared/actions/**` (config actions: the implementations),
`config/dispatchers/**` (the registry and the built-ins). In
`crates/config`: `src/dispatchers/**` (the classic table and `validate`).
Tests: `crates/config/tests/dispatchers.rs`, `crates/compositor/tests/dispatchers.rs`.

### helpers

`helpers/` with all files and subdirectories.

Owns: `helpers/**`. In `crates/config`: targeted change of
`src/helpers/color.rs` to hyperwm-graphics' `Color` (see the comment there), with
`hyperwm-graphics` as a dependency of hyperwm-config if needed (it is
permissive and in the workspace). Tests: the helper tests
listed in section 7, plus `tests/helpers_time.rs`,
`tests/helpers_sync.rs`, `tests/helpers_misc.rs` (names free).

### runtime

`debug/log`, `debug/crash` (without execinfo: a panic hook and a
signal-safe report), `event/` (the event bus), `i18n/` (the engine),
`animation/`, `managers/event_loop/`, `notification/`.

Owns: `debug/**`, `event/**`, `i18n/**`, `animation/**`,
`managers/event_loop/**`, `notification/**` (`debug/overlay.rs` and
`notification/notification_overlay.rs` stay FLEET(Picture and tools)
stubs). Tests: `tests/event_bus_custom_event.rs`, `tests/runtime_*.rs`.

### compositor-init

The compositor object, `main`, the init helpers, `defines`,
`macros`, `shared_defs`, `input/keys`, `version`,
`managers/protocol_manager`.

Owns: `lib.rs` (maintainer; shared), `compositor.rs`, `main.rs`,
`bin/hyperwm.rs`, `defines.rs`, `macros.rs`, `macros/**`, `shared_defs.rs`,
`version.rs`, `init/**`, `input/**`, `managers/mod.rs` (maintainer; shared),
`managers/protocol_manager.rs`. Tests: `tests/compositor_startup.rs`,
`tests/main_args.rs`.

### embed

The parts of hyperwm-embed this fleet can serve.

Owns: `embed/**` in the compositor. Tests: `tests/embed.rs` (with a test
shell), `tests/embed_isolation.rs`. `crates/embed` and `crates/hyperde-dbus`
change only by additions; a needed addition is made by embed with a targeted
edit and noted in its result.

### protocol-bindings

Owns `crates/protocols/protocols/**`, `crates/protocols/build.rs` and
`LICENSES/` for fixes only.

## 4. Contracts

### 4.1 Conventions

- Protocol bindings (crates/protocols): the module name is the XML file stem
  in snake case (`linux_dmabuf_v1`, `wlr_layer_shell_unstable_v1`,
  `presentation_time`, `tablet_v2`), as crates/protocols/src/lib.rs says.
- Naming and pointers as docs/CONVENTIONS.md. Protocol globals are
  `PROTO_<NAME>` (`PROTO_COMPOSITOR`, `PROTO_XDG_SHELL`), manager globals
  `G_<NAME>` (`G_COMPOSITOR`, `G_EVENT_LOOP_MANAGER`, `G_PROTOCOL_MANAGER`,
  `G_RENDERER`, `G_EMBED_MANAGER`), declared with
  `hyperwm_utils::global!` in the file that defines their type.
- Manager accessors (`animation::mgr()`) are `mgr() -> &'static
  Global<T>`; for trait objects (`config::mgr()`) a thread-local slot with
  `mgr() -> Option<Pinned<dyn T>>` and `set_mgr(Up<dyn T>)`. Function
  statics (`event::bus()`, the logger) are thread-local, created on first
  use.
- Constructors that capture `this` take `this: &Wp<Self>` and are called
  through `make_shared_cyclic`/`make_unique_cyclic`. Every protocol has
  `new(this, iface, ver, name)` and implements `IWaylandProtocol`.
- `Mut` has no `Default` (crates/utils is frozen): structs with `Mut` fields
  implement `Default` by hand.
- Time: `helpers::time::time::SteadyTp` is a `Duration` since the
  CLOCK_MONOTONIC epoch (as hyperwm-backend's `SteadyTimePoint`),
  `SteadyDur` a `Duration`, `SystemTp` a `SystemTime`.
- Default arguments are written at the call sites; overloads get a
  suffix naming the differing parameter.

### 4.2 Logging and asserts (written in full)

`log!(Debug, "LayerSurface {:x} on {}", r.addr(), name)` with the levels
`Debug`, `Info`, `Warn`, `Err`, `Crit`, `Trace`
(`crate::debug::log::logger::levels`), formatting `[module path] message`
into the thread's `Logger` (on hyperwm-utils' cli logger, stdout by default
until `init_is`). `rassert!(expr, "fmt", args)` logs and aborts;
`assert_or_abort!(expr)` asserts with a generic message. Panics unwind in every profile
(docs/ARCHITECTURE.md, section 2: the embedded shell's isolation needs it);
the crash reporter is a panic hook (runtime).

### 4.3 The protocol base and resources (protocol-core)

`protocols::wayland_protocol`: `trait IWaylandProtocol: Castable {
protocol_base, on_display_destroy, remove_global, get_global, bind_manager }`,
`WaylandProtocolBase::new(this: Wp<P>, iface, ver, name)` with `P:
IWaylandProtocol + ?Sized` (pass the constructor's own `this.clone()`: a
`Wp` under construction cannot be upcast; creates the global on
`G_COMPOSITOR.pin().display()`; a bind pins the protocol and calls
`bind_manager(client, ver, id)`), and
`wayland_protocol_base_destructor`, called last by every protocol's
`Object::destructor`. Every protocol file has the same shape: `pub struct
FooProtocol { pub(crate) base: WaylandProtocolBase, ... }`, `new`,
`impl IWaylandProtocol`, `impl_castable!(FooProtocol: dyn IWaylandProtocol)`
and its `PROTO_*` global; resources own their generated wrapper (`Sp<wayland::WlSurface>`)
as docs/API.md section 8 describes.

Cross-unit resources (fields and signatures in the stubs):
`core::compositor::{WlSurfaceResource, WlCallbackResource, WlRegionResource,
WlCompositorProtocol, PROTO_COMPOSITOR}`, `core::output::{WlOutputResource,
WlOutputProtocol, proto_outputs(), proto_defunct_outputs()}` (one global per
monitor, keyed by name), `core::subcompositor::WlSubsurfaceResource`,
`core::data_device::{WlDataOfferResource, WlDataDeviceResource}`.

### 4.4 The surface model (surface-buffers with protocol-core)

`WlSurfaceResource` keeps `current` and `pending` as `Mut<SurfaceState>` and
a `SurfaceStateQueue` of `Up<Mut<SurfaceState>>`; a weak reference to a
state is `SurfaceStateRef = Wp<Mut<SurfaceState>>`. Its events: `precommit`,
`state_commit`, `state_commit2` (carry the queued state), `commit`, `map`,
`unmap`, `new_subsurface`, `destroy`, `enter`, `leave`. Roles implement
`ISurfaceRole` (`role() -> SurfaceRole`) and sit in `role: Mut<Sp<dyn
ISurfaceRole>>`; the protocols that attach state refer back through
`syncobj`, `fifo`, `commit_timer`, `color_management`, `content_type` (the
last four are FLEET(Desktop) types except `content_type`).

`SurfaceState` holds `updated:
SurfaceStateUpdated` (bools with `any()`/`clear()`), buffer
(`CompositorBufferReference`), damage and buffer damage, opaque and input regions,
transform, scale, sizes and offset, frame callbacks
(`Vec<Sp<WlCallbackResource>>`), presentation feedbacks
(`Vec<Wp<PresentationFeedback>>`), viewport, acquire point
(`DrmSyncPointState`) and its waiter, `lock_mask: LockReason`, texture
(`Sp<dyn ITexture>`, null before the renderer), fifo and commit-timing
fields. Buffers implement `ICompositorBuffer: IBuffer` (hyperwm-backend) with
`CompositorBufferBase`; `CompositorBufferReference` locks on `new`/`clone` and unlocks on
drop. `DrmSyncPointState` (dmabuf-syncobj) is part of the state.
`commit_state` takes `&Mut<SurfaceState>` (the pending state or a queued
one; protocol-core changed it from `&mut SurfaceState` because the commit
events it emits reach listeners that touch `pending`); it borrows the state
only for `update_from`.

`protocols::types::data_device` defines `IDataSource` (with
`DataSourceBase`), `IDataOffer`, `IDataDevice` and `DataSourceType`;
protocol-core implements them for `wl_data_device`.

### 4.5 Helpers used across units (helpers)

`helpers::time::time` (`steady_now`, `system_now`, `from_timespec`,
`to_timespec`, `till`, `millis_steady`, `millis_system`,
`sec_nsec_steady`, `sec_nsec_system`), `helpers::math::math` (re-exports
hyperwm-utils' math; `transform_from_wl`, `invert_transform_wl`,
`invert_transform`, `compose_transform`, `transform_normalized`,
`map_normalized_to_box`, `VECTOR2D_MAX`), `helpers::format`
(`DrmFormatCode`, `ShmFormat`, `DrmFormat`, `drm_to_shm`, `shm_to_drm`,
`is_format_yuv`, `is_shm_buffer_layout_valid`, `drm_format_name`,
`drm_modifier_name`, `alpha_format`), `helpers::sync::{sync_timeline::SyncTimeline,
sync_releaser::SyncReleaser}`, `helpers::cm::color_management::{ImageDescription,
PImageDescription}`, `helpers::color` (re-export of hyperwm-config's
`ColorRgba`), `helpers::cm::icc` (re-export of hyperwm-icc),
`helpers::env::env` (written). The rest of helpers/ is free for the unit.

### 4.6 The event loop (runtime)

`managers::event_loop::event_loop_manager::{EventLoopManager,
G_EVENT_LOOP_MANAGER, ReadableWaiter, EventLoopDoLaterLock}`:
`new(this, display, event_loop)`, `enter_loop`, `add_timer`, `remove_timer`,
`on_timer_fire`, `schedule_recalc`, `do_later(impl FnOnce) -> u64`,
`remove_do_later`, `do_later_lock`, `do_on_readable(fd, impl FnOnce) ->
Wp<ReadableWaiter>`, `remove_readable_waiter`. `event_loop_timer::EventLoopTimer::new(Option<SteadyDur>,
Rc<dyn Fn(Sp<EventLoopTimer>)>)` with `update_timeout`, `cancel`, `passed`,
`armed`, `left_us`, `cancelled`, `call`. All on hyperwm-wayland-server's
`EventLoop` (docs/CONVENTIONS.md, section 11).

### 4.7 The event bus (runtime)

`event::event_bus::bus()` returns a pin of the thread's `EventBus`;
`bus().events.<group>.<event>` holds every event of the
bus (ready, tick, start, exit; window, layer, view, input (mouse,
keyboard, tablet, touch), render, screenshare, gesture (swipe, pinch),
monitor, workspace, config, keybinds; the custom event,
`ValidVariant`). Cancellable events are `SignalT<(Args..., CallbackInfo)>`,
listened to with `listen_mut` and emitted with `emit_ref`. The device event
types are FLEET(Desktop) stubs with their fields. `reset_bus()`
drops the bus at teardown and in tests.

### 4.8 Configuration on Lua files (config-manager)

The fleet built this section on dconf. Fleet 4 (2026-12-29) moved the settings
to layered Lua files; this section describes the result. The files, the
layers and the rules are in docs/CONFIG.md, the key reference is generated
there, and the Lua API is docs/SCRIPTING.md.

**Interface.** `config::config_manager`: `trait IConfigManager` (type,
init, reload, verify, the device getters, `get_config_value(name) ->
ConfigOptionReply { value: Sp<dyn IValue>, set_by_user }`, paths, errors,
`generate_default_config` (it writes the comments-only skeleton main file),
deprecations), `ConfigManagerType::Lua` (`hyperctl status` reports
`configProvider: lua`), `init_config_manager()`, `mgr()`, `set_mgr()`. Readers
keep using hyperwm-config's `ConfigValue<T>` (`config::config_value`
re-exports it); config-manager adds the population hook in hyperwm-config that
binds it to the manager. The implementation is `LuaConfigManager`
(`config/manager.rs`).

**Options.** The 417 options of `hyperwm_config::values` are the keys of
`hyperwm.config{...}`; their names, types, ranges and built-in defaults are the
option table, which `hyperwm_config::luaconf::catalogue()` turns into the
catalogue of hypertk-luaconf. The manager reads no database: it builds a plan of
the files (hypertk-luaconf), evaluates them in one generation (hyperwm-lua's
loader), converts every option's Lua value to its classic text form and parses
it as the option's typed value (`hyperwm_config::schema::classic`, the same
conversion `hyperctl keyword` uses). A hypertk-luaconf `Watcher` on the
compositor's event loop (an fd and a debounce timer) reloads when a file
changes, unless `misc:disable_autoreload` is set.

**Lists.** The list-valued settings are the entries made by `hyperwm.bind{}`,
`hyperwm.window_rule{}` and the other list functions. Each entry is a table of
the fields listed below; the layouts are
`hyperwm_config::schema::lists::LIST_KEYS` (every field with type, default and
description), and `hyperwm_config::luaconf::list_specs()` adds the identity of
each list for the merge across files (docs/CONFIG.md section 6). Field types:
string, boolean, integer, number, gaps (one integer or four), vector, string
lists, vector lists and string maps; an empty string is the empty value. An
entry that misses a required field, or has a field the list does not know, is
a configuration error with file and line and is skipped.

| Key | Entry | Order |
|---|---|---|
| `monitors` | `output` (required), `mode`, `position`, `scale`, `reserved`, `reserved_area`, `disabled`, `transform`, `mirror`, `bitdepth`, `cm`, `sdr_eotf`, `sdrbrightness`, `sdrsaturation`, `vrr`, `icc`, `supports_wide_color`, `supports_hdr`, `sdr_min_luminance`, `sdr_max_luminance`, `min_luminance`, `max_luminance`, `max_avg_luminance` | a later entry for the same output updates the earlier rule (the fields it sets win, the others are kept) |
| `devices` | `name` (required) and the 43 device fields (sensitivity, kb_*, repeat_*, touchpad and tablet fields, ...) | later entry overrides the fields it sets |
| `binds` | `keys`, `dispatcher` (required; classic name, or a dispatcher the embedded shell registers), `arg`, `enabled`, `submap`, `submap_reset`, the flags (repeating, locked, release, non_consuming, auto_consuming, transparent, ignore_mods, dont_inhibit, long_press, submap_universal, mouse, click, drag, allow_input_capture), `description`, `device_list`, `device_inclusive` | registered in order |
| `curves` | `name`, `type` (required: bezier, spring), `points` (bezier), `stiffness`, `damping`, `mass` (spring) | later curve of the same name replaces |
| `animations` | `leaf` (required), `enabled`, `speed`, `bezier`, `spring`, `style` | applied in order |
| `gestures` | `fingers`, `direction`, `action` (required), `mods`, `scale`, `disable_inhibit`, `workspace_name`, `mode`, `zoom_level`, and for action `dispatcher`: `dispatcher`, `arg` | registered in order |
| `window_rules` | `name`, `enabled`, `match` (a table of match properties), plus effect fields (float, size, workspace, opacity, ...: string, boolean, integer or number) | evaluated in order; same name merges |
| `layer_rules` | `name`, `enabled`, `match`, and the layer effects (no_anim, blur, blur_popups, ignore_alpha, dim_around, xray, animation, order, above_lock, no_screen_share) | evaluated in order |
| `workspace_rules` | `workspace` (required), `enabled`, `monitor`, `default`, `persistent`, `gaps_in`, `gaps_out`, `float_gaps`, `border_size`, `no_border`, `no_rounding`, `decorate`, `no_shadow`, `on_created_empty`, `default_name`, `layout`, `animation`, `layout_opts` | merged in order |
| `env` | `name`, `value` (required), `dbus` | set in order |
| `exec` | `command` (required), `name`, `when` (start, reload, shutdown), `rules` (a table of window rule effects) | run in order |
| `permissions` | `binary`, `type`, `mode` (required) | first match decides |

(The old dashed names `window-rules`, `layer-rules` and `workspace-rules` are
accepted as aliases.) The settings application edits `hyperwm.lua` itself,
through the reports of the request socket (docs/CONFIG.md section 13); the
compositor never writes a user file except the skeleton. The results of a
generation go to the FLEET(Desktop) stubs where later fleets implemented the
behaviour (`desktop::rule::engine` for window and layer rules,
`keybinds::manager` for binds, the trackpad gesture manager, the layout
manager, the permission manager), and to this fleet's code (monitor and
workspace rule managers, the animation tree, the executor, the environment).

**First-launch defaults.** There is no database to fill. The packaged defaults
are `crates/config/data/defaults/hyperwm.lua` (installed as
`<datadir>/HyperDE/defaults/hyperwm.lua`), which sits below the user's files;
the built-in values (the option table, empty lists) sit below it. At the first
start the manager writes a comments-only skeleton `hyperwm.lua` for the user
(docs/CONFIG.md section 10).

**Scripting.** Lua is the configuration language: user callbacks, event
subscriptions, timers, custom layouts and bind and gesture functions are
written in the same files (docs/SCRIPTING.md). The files are the only entry
points; the old key that listed scripts is gone.

### 4.9 Dispatchers (dispatchers)

- `hyperwm_config::dispatchers`: `DispatcherSpec { name, arg,
  description }`, `DISPATCHERS` (every classic dispatcher with its argument
  grammar), `lookup`,
  `validate(name, arg) -> Result<(), String>` (syntax only).
- `compositor::config::dispatchers::registry`: `DispatcherRegistry`
  (`register(name, f, origin)`, `unregister`, `unregister_origin`,
  `contains`, `names`, `dispatch(name, arg) -> DispatchResult`),
  `DispatcherFn = Rc<dyn Fn(&str) -> DispatchResult>`,
  `DispatcherOrigin::{Builtin, Shell}`, `registry()`.
  `builtins::register_builtins(&registry)` registers the table, each
  built-in parsing its argument string and calling
  `config::shared::actions::config_actions`. `DispatchResult` is
  `shared_defs::DispatchResult`. Binds, gestures,
  `hyperctl dispatch` (fleet Picture and tools) and hyperwm-embed call
  `registry().dispatch(name, arg)`.
- Actions that need the desktop model, layouts or input call FLEET(Desktop)
  stubs and return the result for "nothing there" (an
  `Err("No window found")` style error where the dispatcher reports one, a
  successful no-op where it does nothing).

### 4.10 The Compositor object and startup (compositor-init)

`compositor::{Compositor, G_COMPOSITOR}` with the compositor's state
(`wl_display`/`wl_event_loop` as `Option` handles with `display()` and
`event_loop()` accessors, `backend: Mut<Sp<Backend>>`, `drm`,
`drm_render_node`, the flags and paths) plus `embedded_shell`.
`main::main(args, shell) -> i32` is the entry point of both binaries.
`managers::protocol_manager::{ProtocolManager, G_PROTOCOL_MANAGER}` creates
this fleet's globals in a fixed order (wl_seat 9, wl_data_device_manager
3, wl_compositor 6, wl_subcompositor 1, wl_shm 2, wp_viewporter 1,
wp_fractional_scale_manager_v1 1, zwlr_layer_shell_v1 5, wp_presentation 2,
xdg_wm_base 7, wp_single_pixel_buffer_manager_v1 1,
wp_content_type_manager_v1 1; wp_linux_drm_syncobj_manager_v1 1 and
zwp_linux_dmabuf_v1 5 under their conditions, which need the renderer:
FLEET(Picture and tools) on the headless backend), with a `// FLEET(<fleet>):
<protocol>` line for every other protocol in its place. Startup runs on
hyperwm-backend's headless, null and DRM backends; managers of later fleets
are FLEET stubs. With a shell factory, `crate::embed::registration::start_shell`
runs once the compositor is up.

### 4.11 hyperwm-embed (the contract) and what this fleet serves (embed)

The contract, complete in `crates/embed` (every item documented): `Shell`
(registration, registered with host and snapshot, events, input offered
first, render per output frame, window effects, unregistering), `Host`
(dispatchers, exec, outputs with reserved areas, gamma, CTM and power, the
shared Vulkan device, frames and the scene, windows and window textures,
window transforms and effects, keyboard focus, cursor shape and grabs, text
input, clipboard, idle timeouts and inhibitors, the session lock, tablet mode
and the rotation lock), the snapshot and info types, events, input and
gesture events, the scene (four placements relative to windows and
layer-shell surfaces), rendering (one device, `ImageSync::QueueOrder` or
`Timeline`, `ImageReleased`), isolation (`catch_unwind`, restart with a
snapshot, the lock survives, `RestartPolicy`), and the additive-only rules
(non-exhaustive types, defaulted trait methods, `ContractVersion`).

This fleet serves (unit embed): registration and restarts with a snapshot of
what exists (host info, lock state, submap; outputs, workspaces, windows,
layers and focus are empty FLEET(Desktop) lists), event forwarding from the
event bus with queueing during shell calls, dispatcher calls both ways
through the registry (shell dispatchers registered with origin `Shell`,
dropped on restart), `exec` through the executor, panic isolation around
every call into the shell (the shell's parts are dropped before the shell
object; the restart policy the shell registers with replaces the
compositor's), the `event` dispatcher's socket event as `Event::Custom`, a
session started locked (`--locked`) reported to a shell with a lock screen,
and the shell's lock and unlock written to the watchdog from the
session lock listeners. Every other `Host` method answers
`HostError::NotSupported` (or an empty value) behind a `// FLEET(<fleet>):
<what>` marker.

### 4.12 The D-Bus interface between HyperDE and the shell

Complete in `crates/hyperde-dbus` (zbus definitions for both sides: handler
traits plus served adapters, proxies with blocking variants, `emit_*`
helpers for blocking connections, and the introspection XML in `data/`, kept
equal to what the definitions serve by a test):

| Bus name | Object | Interface | Served by |
|---|---|---|---|
| `org.hyperde.SessionManager` | `/org/hyperde/SessionManager` | `org.hyperde.SessionManager`: Logout(mode), Shutdown, Reboot, Suspend, CanShutdown, CanReboot, CanSuspend, Inhibit(app_id, reason, flags) → cookie, Uninhibit, IsInhibited, GetInhibitors; InhibitorAdded/Removed; properties InhibitedActions, Running | HyperDE |
| `org.hyperde.SessionManager` | `/org/hyperde/SessionManager/Inhibitor<N>` | `org.hyperde.SessionManager.Inhibitor`: AppId, Reason, Flags, Source, Pid | HyperDE |
| `org.hyperde.Shell` | `/org/hyperde/Shell/EndSessionDialog` | `org.hyperde.Shell.EndSessionDialog`: Open(action, seconds_to_stay_open, inhibitors), Close; ConfirmedLogout/Shutdown/Reboot/Suspend, Canceled, Closed | the shell |
| `org.hyperde.Shell` | `/org/hyperde/Shell/ScreenShield` | `org.hyperde.Shell.ScreenShield`: Lock, GetActive, SetActive, GetActiveTime, GetSessionIdleTime, SimulateUserActivity; ActiveChanged | the shell |
| `org.freedesktop.ScreenSaver` | `/org/freedesktop/ScreenSaver`, `/ScreenSaver` | Inhibit/UnInhibit (idle inhibitors), Lock, GetActive, SetActive, GetActiveTime, GetSessionIdleTime, SimulateUserActivity (relayed to ScreenShield); ActiveChanged | HyperDE |
| `org.freedesktop.PowerManagement` | `/org/freedesktop/PowerManagement/Inhibit` | Inhibit/UnInhibit (suspend inhibitors), HasInhibit; HasInhibitChanged | HyperDE |
| `org.gnome.SessionManager` | `/org/gnome/SessionManager` | Inhibit, Uninhibit, IsInhibited only (GTK's gtk_application_inhibit, xdg-desktop-portal-gtk/-gnome) | HyperDE |

Flags: 1 logout, 2 switch user, 4 suspend, 8 idle (GTK's values). Logout
modes: 0 through the dialog, 1 no dialog unless inhibited, 2 force. Dialog
actions: 0 logout, 1 shutdown, 2 reboot, 3 suspend. Not answered by us:
logind's inhibitors (logind/elogind; read by HyperDE and the shell), the
Wayland idle-inhibit protocol (the compositor; reported to the shell through
hyperwm-embed), `org.freedesktop.portal.Inhibit` (xdg-desktop-portal, whose
gtk backend calls what HyperDE answers). HyperDE's implementation is fleet
Picture and tools; the shell's is HyperTK's.

## 5. The FLEET marker convention

- Code of this fleet that calls into a later fleet calls a stub at the
  path the later fleet fills (`crate::output::monitor::Monitor`,
  `crate::desktop::rule::engine`, `crate::render::renderer::G_RENDERER`)
  that compiles and returns what the caller expects when that part is absent:
  an error result, a no-op, an empty value, an unset global
  (`G_RENDERER.valid()` is false). The call site or the stub carries
  `// FLEET(<fleet name>): <what>` (`Desktop` or `Picture and tools`).
- Never `todo!()` or `unimplemented!()` on a path that startup or a test
  reaches.
- Stub files (created by the architect, header `FLEET(<fleet>): stub ...`):
  `desktop/{desktop_types,view/{view,wl_surface,layer_surface,popup,window/{window,window_state_tracker}},state/focus_state,rule/engine}.rs`,
  `devices/{i_hid,i_keyboard,i_pointer,i_touch,tablet}.rs`,
  `output/monitor.rs`, `workspace/workspace.rs`,
  `state/{monitor_state,workspace_state}.rs`, `keybinds/manager.rs`,
  `managers/{seat_manager,session_lock_manager}.rs`,
  `managers/input/input_manager.rs`, `layout/layout_manager.rs`,
  `pointer/pointer_manager.rs`, `protocols/{fifo,commit_timing,color_management}.rs`
  (Desktop); `render/{renderer,texture}.rs`, `xwayland/xwayland.rs`,
  `debug/overlay.rs`, `notification/notification_overlay.rs` and the X11
  data types in `protocols/types/data_device.rs` (Picture and tools).
  Added by xdg-layer-shell (Desktop): `desktop/view/window/{window_backend,wayland_backend}.rs`,
  `protocols/xdg_dialog.rs`.
- Stub files are shared: any unit adds the items it needs with their final
  names and signatures (append only; never change or remove an existing
  item without fixing every user). Before creating a new stub file at its
  final path, check whether it exists; create it only if absent, with the
  FLEET header, and add its module line.
- Data-only types of later fleets that this fleet's contracts carry (the
  device event structs, `WindowStateUpdate`, `FocusReason`, `ViewType`,
  `DesktopTypes` aliases) are complete; the later fleet keeps them.
- Stub files runtime added (for the animation manager, the workspace
  animation controller and the notification list): `managers/fullscreen/*`,
  `desktop/state/window_state.rs`, `desktop/view/types/geometric.rs`,
  `desktop/view/window/{window_effects_controller,window_presentation}.rs`,
  `desktop/rule/{window_rule,layer_rule}/*_applicator.rs`; items in
  `workspace/workspace.rs` (`new`, `init`, the animated variables),
  `desktop/view/{window/window,layer_surface}.rs`, `output/monitor.rs`
  (`layer_surface_layers`, `schedule_frame_reason`), `state/monitor_query.rs`
  (`vec`), `render/renderer.rs` (the damage calls) and
  `notification/notification_overlay.rs` (the list; drawing is Picture and
  tools).
- Stub files helpers added (Picture and tools): `render/types.rs`
  (`TfRange`, `CmSettings`: data-only and complete, carried by
  `helpers::cm::color_management::convert_color`) and
  `render/decorations/i_window_decoration.rs` (`IWindowDecoration`,
  named by `helpers::animated_variable::AnimationContext`).
- Owners of protocols that could read as either fleet (MAP.md section 8
  states the same): wl_drm (`protocols/mesa_drm.rs`) is a remaining
  protocol of fleet Desktop (B12); it is created next to linux-dmabuf and
  needs only the renderer's DRM formats, as linux-dmabuf does. The capture
  protocols (screencopy, toplevel export, image capture source and image
  copy capture) are front ends of `managers/screenshare` and belong
  with screen sharing to fleet Picture and tools (B13). Every marker for
  them, in `managers/protocol_manager.rs` and `tests/dmabuf.rs`, names
  that owner.

## 6. How the work meets

All units start at once; every contract compiles.

1. Foundations every unit's tests touch: runtime (event loop manager and
   timers, the event bus bodies), helpers (time, math, format, sync), and
   protocol-core (`WaylandProtocolBase::new`, the surface). Until one is
   done, a unit writes its code and unit-level tests with local fakes, and
   its integration tests against the contracts; the completion audit runs
   every test again.
2. On top: surface-buffers (state, queue, buffers, small protocols),
   xdg-layer-shell, dmabuf-syncobj (needs the surface and buffers),
   config-manager (needs the event loop for change notifications),
   dispatchers (needs the registry and the executor of config-manager for
   `exec`).
3. compositor-init joins everything into startup and the startup test;
   embed serves the shell on top of the event bus, the registry and startup.

## 7. Test plan

General: expected values come from the protocol XMLs or
the specifications, never from running the code under test. Temporary files
and sockets go under `env!("CARGO_TARGET_TMPDIR")`. Wayland tests run an
in-process server with hyperwm-test-client clients over socketpairs.
Configuration tests use a private `HYPERDE_CONFIG_DIR`, `HYPERDE_STATE_DIR`
and `HYPERDE_DEFAULTS_DIR` under the target dir (the files are written by the
test), and tests that need a bus start a private dbus-daemon and stop it by PID
(as `crates/hyperde-dbus/tests/bus.rs`); HyperTK's own test helpers use /tmp and
are not reused. Vulkan only on lavapipe through
hyperwm-vulkan's testing helper; DRM only on hyperwm-drm-mock. Test
targets are named after the area they cover in
`crates/compositor/tests/` (or `crates/config/tests/`).

| Unit | Test targets | Tests (at least) |
|---|---|---|
| protocol-core | `compositor.rs`, `output.rs` | wl_compositor and wl_surface (attach with offset errors by version, damage and buffer damage, frame callbacks, commit through the queue, roles and role errors, scale and transform errors, preferred scale and transform events), wl_region add and subtract, wl_subcompositor (sync and desync, place above and below, bad parent and role errors), wl_shm (pool create and resize, formats announced, buffer layout errors), wl_seat resources (capabilities, release), wl_data_device_manager (sources, offers, selection), wl_output (bound per monitor, defunct globals) |
| surface-buffers | `surface_state.rs`, `surface_protocols.rs` | SurfaceState (update_from, merge_from, reset, accumulate_buffer_damage with transforms and viewport, effective input region), the queue (lock and unlock reasons, fences, unlock_first, try_process order), buffer references (lock counts on clone and drop, drop without release), wl_buffer release, viewporter (destination and source rules and errors), fractional scale (preferred scale events), presentation feedback (presented and discarded with times and flags), single-pixel buffers (values, opaque), content type (mapping and errors) |
| xdg-layer-shell | `xdg_shell.rs`, `layer_shell.rs` | ping and pong, positioner rules and constraint adjustment against xdg-shell's text, configure and ack serials, toplevel requests and events (title, app id, parent loops, min and max size, states), popup grabs, reposition and dismissal, xdg_surface errors; layer shell anchors, sizes, margins, exclusive zones and edges, keyboard interactivity, layer changes, errors |
| dmabuf-syncobj | `dmabuf.rs`, `dmabuf_feedback.rs`, `drm_syncobj.rs` | format table (memfd contents and size), feedback tranches from the mock DRM device's formats, params (plane index, duplicate, missing, offset and stride overflow, flags), buffer creation; syncobj timelines on hyperwm-drm-mock (import, acquire and release points, waits, errors) |
| config-manager | `blur_variants.rs`, `monitor_parser.rs`, `redirectable_config_value.rs`, `parser_utils.rs`, `workspace_rule_manager.rs`, `config_lua*.rs` (value parsing, device values, rule values) | options read from private Lua files, file changes reload (once per change set), every list key parsed with its errors, device values, the skeleton written once, verify and errors, deprecations |
| dispatchers | `dispatchers.rs` | the classic table (every name once, grammar, validate accepts and rejects each form), the registry (register, collisions, shell origin dropped, unknown name error text, re-entrant registration during dispatch), built-ins that work without the desktop (exec, execr, submap, event, exit, forcerendererreload as no-op, dpms through FLEET) |
| helpers | `helpers_*.rs` targets for byte operations, colour management types, colour, colour management, deformable meshes, directions, DRM, expressions, formats, transform maths, miscellaneous functions, strings, tag keeper and transfer functions; the damage ring (output/), the keyboard event handler stack (managers/input) and the pointer transformer (pointer/) belong to fleet Desktop | Time and Timer, SyncTimeline and SyncReleaser on hyperwm-drm-mock, SdDaemon (datagrams to a socket under the target dir), FsUtils, Env, MainLoopExecutor, SystemInfo without machine data in assertions, AsyncDialogBox with a test `hyperwm-dialog` (the hyperwm-test-dialog helper) in a private PATH |
| runtime | `event_bus_custom_event.rs` | logger (levels, trace, rolling log, file under the target dir, the follow queue), crash reporter (report text, signal-safe writer, panic hook), i18n (lookup, fallback, every key of the table present), animation manager (ticks, bezier and spring curves, the workspace animation controller with FLEET workspaces), event loop manager (timer order, do-later and its removal, the do-later lock, readable waiters on pipes), notification model |
| compositor-init | `compositor_startup.rs`, `main_args.rs` | `compositor_startup.rs`: the compositor starts on the headless backend in process, a client connects over a socketpair, binds every global this fleet provides (the list of 4.10) at their versions, and the compositor shuts down cleanly; argument parsing of main; the version and init helpers |
| embed | `embed.rs`, `embed_isolation.rs` | a test shell registers and gets the snapshot, receives forwarded events (config reloaded, submap, custom), calls dispatchers and registers its own (callable through the registry), events raised during a shell call arrive after it, a panic in a shell call restarts the shell with `restarts` counted and the lock state intact, the restart policy ends restarts |

Tests of later fleets (exclusions; each fleet writes its own): the colour
management protocol, desktop, keybinds, managers, pointer, state, workspace
and bell tests (fleet Desktop); the workspace capture session and source
tests (they drive managers/screenshare, which goes with the capture
protocols to fleet Picture and tools, section 5) and the render tests (fleet
Picture and tools).

## 8. Testing infrastructure

- `hyperwm-test-client`: `client::*` are the generated client bindings of
  all 65 vendored protocols (the same module names as hyperwm-protocols,
  wrappers `CcWlSurface`, ...), on a minimal synchronous runtime
  (`Connection`, `Proxy`). `harness::TestClient::connect(&display)`,
  `roundtrip`, `globals`, `bind`, and `dispatch_server` cover the usual
  steps. Its build script copies hyperwm-protocols' generated client side
  (announced as `DEP_HYPERWM_PROTOCOLS_OUT_DIR`). It replaces nothing yet:
  hyperwm-protocols keeps its own copy of the runtime for its tests.
- Globals are thread-local: every `#[test]` starts with empty `G_*` and
  `PROTO_*` slots; tests reset what they set (`reset_bus()`,
  `G_COMPOSITOR.reset()`).

## 9. Exclusions known now

Each keeps a comment or a `// FLEET(<fleet>):` note and is listed by its
unit:

- A plugin loader
  (hyperwm-embed replaces it); tracy; execinfo backtraces. There are no
  loadable plugins.
- kde-server-decoration.xml (LGPL XML, not vendored). Decided on
  2026-12-26: `crates/protocols/protocols/hyperwm/kde-server-decoration.xml`
  is HyperWM's own description of the protocol (module
  `kde_server_decoration`), and fleet Desktop implements
  the protocol against it.
- Everything docs/MAP.md section 8 assigns to Desktop and Picture and tools,
  behind FLEET stubs.

## 10. Frozen crates and shared changes

No change was made to crates/utils, crates/wayland-server, crates/scanner or
crates/xkb. Changes outside the new crates: `Cargo.toml` (members),
`crates/protocols/Cargo.toml` (`links`) and `build.rs` (one metadata line),
`crates/config` (`schema::lists`, the generator's list schema and its tests,
`defaults`, `dispatchers`, the regenerated schema file; fleet 4 replaced the schema and the defaults reader with the Lua catalogue and the packaged `hyperwm.lua`), README.md,
docs/MAP.md, docs/ARCHITECTURE.md (section 5) and docs/CONVENTIONS.md (section
10, unwinding) with targeted lines.

Dependencies: no crate from the registry that was not locked before. The new
crates use ash 0.38 (as hyperwm-vulkan), zbus 5 (as hyperwm-seat), libc and
rustix (as the existing crates), quick-xml 0.41 (dev-dependency of
hyperde-dbus, already locked) and the read-only path
dependencies hypertk-gvariant, hypertk-gvdb and hypertk-dconf (Apache-2.0; fleet 4 added hypertk-luaconf and hypertk-luaedit;
`cargo xtask license-check` passes).
