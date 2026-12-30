# Fleet "Foundation": layout, ownership and contracts

Note (2026-12-26): the input stack this file names `hyperwm-evdev`, `hyperwm-libinput` and
`hyperwm-uevent` (`crates/evdev`, `crates/libinput`, `crates/uevent`) moved to HyperTK as
`hypertk-evdev`, `hypertk-libinput` and `hypertk-uevent`; those `crates/...` paths are now in
HyperTK's repository (ARCHITECTURE.md section 4).

Note (2026-12-29): fleet 4 moved the settings from dconf to Lua files (docs/CONFIG.md). The dconf schema this fleet
built, its generator `cargo xtask gschema` (`xtask/src/gschema.rs`) and `crates/config/data/org.hyperde.hyperwm.gschema.xml`
are gone; the option definitions of `crates/config/src/values/` stayed and are the catalogue of `hyperwm.lua`. Where
this file names the schema, it says what the fleet built.

Binding for the 14 units of the Foundation fleet (docs/MAP.md, section 8).
It fixes the crates and files of the fleet, which unit owns which file, the
public contracts between units, the order in which their work meets and the
test plan of each unit. docs/CONVENTIONS.md stays binding for the coding
conventions; this file only adds what the fleet needs on top.

Scope: the colour code (hyperwm-graphics), an Xcursor reader, the line
editor for hyperctl, B4 (the backend core, session, allocators, swapchain,
headless and null backends, a mock DRM device), B5 (the DRM backend), B6 (the
Vulkan core) and the dconf schema of the 407 options (until fleet 4; now the option table).

Not in this fleet: the nested Wayland backend (needs HyperTK's Wayland client
core), done later by the fleet Picture and tools (MAP.md section 0,
docs/PICTURE.md). Not included
at all: image decoders, a text resource, an async resource gatherer, an EGL
helper and a cairo surface in the graphics crate. No crate depends on a HyperTK crate.

## 1. State left by the architect

Every crate below exists, is a workspace member and builds
(`cargo check --workspace --all-targets`, clippy `-D warnings` and the glibc
check pass). Stub files contain the **contract**: types, fields, trait and
method signatures. Bodies that a unit has to write are `todo!("<unit>: <item name>")`;
files and parts that are still missing are marked `// TODO: <unit> ...`.
Stub files carry `#![allow(unused_variables, dead_code)]` (or a subset): the
owner removes the attribute when the file is complete; the integration agent
removes the one in `drm.rs`.

Written in full (owned and maintained by the unit named in section 3):

- `crates/drm`: the device hook (`hook.rs`), `drm_mmap` (`mmap.rs`), the
  drmSyncobj* API (`syncobj.rs`), the hook-aware `drm_fd_rdev` and fd based
  device lookups (`device.rs`, `ioctl.rs`), with tests (`tests/hook.rs`).
- `crates/backend`: `utils/shared.rs`, `utils/format_utils.rs`,
  `backend/misc.rs`, `backend/session_environment.rs`, and every type
  definition of the contract files listed in section 4.

Dependencies already in the manifests (rule 3 versions): `ash =0.38.0`
(features `loaded`, `debug`, `std`) in hyperwm-vulkan, `libloading =0.8.9`
in hyperwm-backend, `naga =30.0.1` (features `glsl-in`, `wgsl-in`,
`spv-out`; naga 30.0.1 does not compile its GLSL frontend without a second
frontend) in xtask.
`cargo xtask license-check` passes with them. Cargo 1.100 prints
`unused dependency` warnings for the ones no code uses yet; they disappear
when the owner uses them and fail no gate.

## 2. Crate layout

| Crate | Path | Holds | Units |
|---|---|---|---|
| `hyperwm-backend` | `crates/backend` | backend orchestration, session, DRM/KMS, headless and null backends, allocators and swapchains (no nested Wayland backend) | backend-core, backend-session, backend-allocator, headless-null, drm-devices, drm-commits, drm-renderer |
| `hyperwm-drm-mock` | `crates/drm-mock` | HyperWM: in-process DRM device, sysfs fixtures, fake seat, EDID builder | mock-drm |
| `hyperwm-vulkan` | `crates/vulkan` | HyperWM Vulkan core; the colour-management shader helpers | vulkan-core, vulkan-interop |
| `hyperwm-graphics` | `crates/graphics` | colour types and conversions | graphics-color |
| `hyperwm-xcursor` | `crates/xcursor` | Xcursor file and theme reader | xcursor |
| `hyperwm-lineedit` | `crates/lineedit` | HyperWM readline replacement for hyperctl | lineedit |
| `hyperwm-config` | `crates/config` | the option table and (until fleet 4) the dconf schema | config-schema |

Dependency direction (no cycles): `backend -> {vulkan, drm, seat, uevent,
displayinfo, libinput, utils}`; `vulkan -> drm`; `drm-mock -> {drm, seat,
uevent}`; `backend` and `vulkan` use `drm-mock` as a dev-dependency only.
`graphics`, `xcursor`, `lineedit` and `config` depend on nothing in this
fleet.

`crates/backend/src` has one `.rs` file per area (backend, output, buffer,
input, allocators, session, DRM). The DRM backend is split by owner
(section 3, drm units). The directory `impl` is the module `impl_`.

## 3. Ownership

A unit edits only the files it owns, plus small targeted edits in shared
files (re-read right before each edit; never rewrite, reorder or reformat).
Shared files: every `Cargo.toml`, every `lib.rs` and `mod.rs` module list,
`docs/FOUNDATION.md`, everything in `crates/drm`, `xtask/src/main.rs` and
`xtask/Cargo.toml`, `crates/backend/src/backend/drm/drm.rs` and
`crates/backend/tests/common/mod.rs`. A unit may add new files inside the
directories it owns (with the module line in the shared `mod.rs`). Never run
`cargo fmt`. Never touch `crates/utils`, `crates/wayland-server`,
`crates/scanner`, `crates/xkb`, `crates/protocols`.

Build directories: each unit uses `target/<unit>`, `target/<unit>-clippy`
and `target/<unit>-gnu` (rule 8 of the fleet prompt).

### backend-core

The backend object, the frame scheduler, the logger, the input, output and
buffer abstractions, attachments, misc helpers.

Owns: `crates/backend/src/lib.rs` (maintainer; shared module list),
`src/backend/mod.rs` (maintainer; shared), `src/backend/backend.rs`,
`src/backend/misc.rs`, `src/backend/frame_scheduler.rs`,
`src/backend/logger.rs`, `src/buffer/mod.rs`, `src/buffer/buffer.rs`,
`src/input/mod.rs`, `src/input/input.rs`, `src/misc/mod.rs`,
`src/misc/attachment.rs`, `src/output/mod.rs`, `src/output/output.rs`,
`src/output/output_timing.rs`, `src/utils/mod.rs`,
`src/utils/format_utils.rs`, `src/utils/shared.rs`; tests
`crates/backend/tests/attachments.rs`, `tests/output.rs`,
`tests/simple_window.rs`, `tests/backend_core.rs`,
`tests/frame_scheduler.rs`.

### backend-session

The session: libseat through hyperwm-seat, enumeration and
hotplug through hyperwm-uevent, libinput devices through hyperwm-libinput.

Owns: `src/backend/session.rs`, `src/backend/session_environment.rs`;
`crates/backend/tests/common/mod.rs` (maintainer; other units append
helpers), `tests/session.rs`, `tests/session_input.rs`.

### backend-allocator

The allocators: swapchain, DRM dumb buffers, GBM through a run-time
`dlopen` of `libgbm.so.1` (primary), and the Vulkan-native
dmabuf allocator (fallback without libgbm, docs/MAP.md section 3).

Owns: `src/allocator/mod.rs`, `allocator.rs`, `swapchain.rs`,
`drm_dumb.rs`, `gbm.rs`, `gbm_loader.rs`, `vulkan.rs`; tests
`tests/swapchain.rs`, `tests/allocator_dumb.rs`, `tests/allocator_gbm.rs`,
`tests/allocator_vulkan.rs` (`harness = false`),
`tests/allocator_vulkan_real_gpu.rs` (ignored real-GPU cases).

### mock-drm

The simulated DRM device everything DRM-related is tested on.

Owns: `crates/drm-mock/**`; in `crates/drm`: `src/hook.rs`, `src/mmap.rs`,
`src/syncobj.rs`, `tests/hook.rs`, and any targeted addition to
`crates/drm` the device needs (uapi structures and opcodes). In
`crates/seat`: the targeted addition `pub fn Libseat::from_impl(impl_: Rc<dyn SeatImpl>) -> Libseat`
(the fake seat needs it; keep crates/seat's tests passing).

### headless-null

The headless and null backends.

Owns: `src/backend/headless.rs`, `src/backend/null.rs`; tests
`tests/headless.rs`, `tests/null.rs`.

### vulkan-core

Loader through ash `loaded`, the NVIDIA TLS workaround, instance and
physical device selection by DRM node, queues, memory, command pools,
pipeline cache, formats, images and buffers, the shader build in xtask with
naga, the lavapipe testing helper and the driver policy.

Owns: `crates/vulkan/src/lib.rs` (maintainer; shared), `command.rs`,
`context.rs`, `drm_node.rs`, `error.rs`, `format.rs`, `image.rs`,
`loader.rs`, `memory.rs`, `pipeline_cache.rs`, `shaders.rs`,
`static_tls.rs`, `testing.rs`; `crates/vulkan/shaders/glsl/*` outside
`cm/` and their `.spv`; tests `crates/vulkan/tests/core.rs`
(`harness = false`), `tests/static_tls.rs`, `tests/real_gpu.rs`;
`crates/vulkan/build.rs` (embeds the `.spv` files); `xtask/src/shaders.rs`.

### vulkan-interop

dmabuf import and export (`VK_EXT_image_drm_format_modifier`, external
memory), explicit sync with DRM syncobjs and sync_file, textures and
framebuffers, the colour-management shader helpers
(`CM.glsl`, `cm_helpers.glsl`, `tonemap.glsl`, `gain.glsl`,
`constants.h`, `defines.h`, and the uniform layout of the colour-management pass).

Owns: `crates/vulkan/src/cm.rs`, `dmabuf.rs`, `framebuffer.rs`, `sync.rs`,
`syncobj.rs`, `texture.rs`; `crates/vulkan/shaders/glsl/cm/**` and their
`.spv`; tests `crates/vulkan/tests/interop.rs` (`harness = false`),
`tests/interop_real_gpu.rs`.

### graphics-color

The colour types and conversions.

Owns: `crates/graphics/**`.

### xcursor

The Xcursor file and theme reader.

Owns: `crates/xcursor/**`.

### lineedit

The readline replacement for hyperctl's REPL (`readline`, `add_history`).

Owns: `crates/lineedit/**`.

### config-schema

The dconf schema of the 407 options
(`crates/config/src/values/`; the option table remains, the schema and its generator were removed in fleet 4).

Owns: `crates/config/**`; `xtask/src/gschema.rs` (and the targeted
`hyperwm-config` dependency in `xtask/Cargo.toml`).

### drm-devices

The DRM backend core: device discovery, props, connectors, CRTCs, planes, modes, EDID
through hyperwm-displayinfo, hotplug.

Owns: `src/backend/drm/drm.rs` (maintainer of the shared header types),
`src/backend/drm/mod.rs` (maintainer; shared), `drm_backend.rs`,
`drm_plane.rs`, `drm_connector.rs`, `drm_output.rs`, `props.rs`; tests
`tests/drm_devices.rs`, `tests/drm_props.rs`, `tests/drm_hotplug.rs`,
`tests/drm_devices_mgpu.rs` (`harness = false`, the multi-GPU cursor blit on
lavapipe).

### drm-commits

The atomic and legacy implementations, async commits, the commit thread,
the math helpers, and the commit and page-flip parts of the DRM backend.

Owns: `src/backend/drm/drm_commit.rs`, `drm_output_commit.rs`,
`async_commit.rs`, `commit_thread.rs`, `math.rs`, `impl_/mod.rs`,
`impl_/atomic.rs`, `impl_/legacy.rs`; tests `tests/commit_thread.rs`,
`tests/drm_commits.rs`,
`tests/drm_async_commits.rs` and their shared helper
`tests/drm_commit_support/mod.rs`, `tests/drm_async_commits_mgpu.rs`
(`harness = false`, lavapipe), `tests/drm_async_commits_real_gpu.rs`
(ignored real-GPU case: the queued multi-GPU commit with an explicit blit
fence).

### drm-renderer

The DRM renderer on hyperwm-vulkan (scanout
composition, dmabuf import, blits), plus leases, gamma, CTM, VRR and HDR
metadata, KMS framebuffers and multi-GPU.

Owns: `src/backend/drm/renderer.rs`, `drm_fb.rs`, `drm_lease.rs`,
`drm_mgpu.rs`, `drm_color.rs`; `crates/backend/shaders/**` (the
renderer's GLSL and `.spv`); tests `tests/drm_renderer.rs`
(`harness = false`), `tests/drm_leases.rs`, `tests/drm_color.rs`,
`tests/drm_renderer_real_gpu.rs` (ignored real-GPU cases). As built:
`DrmFb` gained `self_` (the weak self its buffer-destroy listener
captures, also on `reimport`); the renderer's shaders are
`crates/backend/shaders/glsl/drm_blit.{vert,frag}`.

### DRM backend split

| Part | file | unit |
|---|---|---|
| the types | `drm.rs` | drm-devices (shared) |
| the backend object: construction, GPU scanning, resources, CRTC rechecks, formats, start, polling, cursor, allocators | `drm_backend.rs` | drm-devices |
| plane initialisation | `drm_plane.rs` | drm-devices |
| connectors: current CRTC, modes, refresh, EDID, tiles, connect and disconnect | `drm_connector.rs` | drm-devices |
| outputs: cursor, frame scheduling, vblank, formats, page flip state | `drm_output.rs` | drm-devices |
| the commit thread, async owner ids, queue pause and resume, async commit events, page flip arming and dispatching | `drm_commit.rs` | drm-commits |
| connector and output commits, tests, async commit preparation, mode calculation | `drm_output_commit.rs` | drm-commits |
| framebuffers and the buffer attachment | `drm_fb.rs` | drm-renderer |
| lease scanning and leases | `drm_lease.rs` | drm-renderer |
| multi-GPU blit decisions and secondary renderer state | `drm_mgpu.rs` | drm-renderer |
| CTM submission, gamma and degamma sizes | `drm_color.rs` | drm-renderer |

Each split file's header says which part of the DRM backend it holds and
that the backend is split by owner (see `drm.rs`). Where gamma, CTM, VRR, HDR or blit logic
sits inside a commit function (the output's commit state, the atomic implementation), the
code belongs to drm-commits; drm-renderer owns the colour helper functions
and tests that behaviour end to end on the mock.

## 4. Contracts

### 4.1 Conventions for the whole fleet

- Naming as docs/CONVENTIONS.md section 12: the types are `Backend`,
  `DrmConnector` and `IOutput` (traits keep the `I` prefix). Events and
  options are module-level types with their owner as prefix where needed
  (`PointerMoveEvent`, `CommitOptions`). Overloads get a suffix (`DrmRenderer::attempt_allocator`).
- Flag sets used as `u32` masks (output state properties, output commit
  capabilities, buffer capabilities, tablet tool axes, ...)
  are module-level `pub const` items (`OUTPUT_STATE_DAMAGE`); the fields stay `u32`. Other enums are Rust
  enums with stripped variants. `bitflags` is not a dependency (rule 3).
- Classes in `Sp`/`Wp`/`Up`: every member written after construction is
  `Mut<T>`. `Mut` has no `Default` (and crates/utils is frozen), so structs
  with `Mut` fields implement `Default` by hand.
- Abstract bases: trait + `*Base` struct (docs/CONVENTIONS.md section 6). The
  base destructor is a free function (`output_base_destructor`,
  `buffer_base_destructor`, `keyboard_base_destructor`, ...) that concrete
  types call last in `Object::destructor`.
- `impl Object` (the destructor) lives in the file that defines the
  destruction logic. Types without a destructor get `impl Object for X {}` next to
  their definition.
- Trait impls of `DrmBackend` (`IBackendImplementation`) and `DrmOutput`
  (`IOutput`) live in `drm.rs` and delegate to inherent methods of the same
  name in the owner files (`fn start(&self) -> bool { DrmBackend::start(self) }`).
  An inherent method takes precedence in `Type::method` paths, so this never
  recurses.
- File descriptors: owned fds are `FileDescriptor`/`OwnedFd` (in `Mut` inside
  shared objects); non-owning fds stay `RawFd` (`-1` =
  none). Raw fds reach hyperwm-drm through `utils::shared::borrow_fd`
  (`None` for negative fds), the one audited `unsafe` for that.
  `SessionDevice::fd` keeps the raw value; the owning
  `OwnedFd` is `SessionDevice::owned_fd`.
- Monotonic time points are `utils::shared::SteadyTimePoint`
  (`Duration` since the CLOCK_MONOTONIC epoch, as hyperwm-utils);
  durations that may be negative are `i64` nanoseconds.
- The backend's assertions and tracing are `backend_rassert!`, `backend_assert!`
  and `backend_trace!` (crate root of hyperwm-backend).
- Environment variables the backend reads (`HYPERWM_BACKEND_TRACE`,
  `HYPERWM_DRM_DEVICES`, `HYPERWM_DRM_NO_ATOMIC`, `HYPERWM_DRM_NO_MODIFIERS`,
  `HYPERWM_NO_KMS_REQUIREMENT`, `HYPERWM_MGPU_NO_EXPLICIT`,
  `HYPERWM_FORCE_LINEAR_BLIT`, `HYPERWM_LIBINPUT_NO_PLUGINS`,
  `XDG_CURRENT_DESKTOP`). Tests never set them (process-global); behaviour behind them
  is tested through the functions that take the value.

### 4.2 hyperwm-drm: the device hook, mmap, syncobj

`crates/drm/src/hook.rs`: an in-process device registers a
`DrmDeviceHook` for each fd it hands out with `drm_hook_register(fd, &hook)`
(a socket; the returned `DrmHookRegistration` unregisters on drop).
`drm_ioctl`/`drm_ioctl_noarg`, `drm_mmap`, `drm_fd_rdev` and the fd based
device lookups (`drm_get_node_type_from_fd`, `drm_get_device_name_from_fd2`,
`drm_get_primary/render_device_name_from_fd`, `drm_get_device2`,
`drm_get_device`) consult `drm_hook_lookup(fd)` first:

```rust
pub trait DrmDeviceHook: Send + Sync {
    unsafe fn ioctl(&self, fd: BorrowedFd<'_>, request: Opcode, arg: *mut c_void) -> Result<(), Errno>;
    fn rdev(&self, fd: BorrowedFd<'_>) -> u64;
    fn roots(&self) -> DrmRoots;
    fn mmap_target(&self, fd: BorrowedFd<'_>, offset: u64, len: usize) -> Result<(OwnedFd, u64), Errno>;
    fn is_open(&self, fd: BorrowedFd<'_>) -> bool;
}
```

The registry is process-global (the commit thread commits from a second
thread). Real DRM nodes are character devices and never match. `read(2)`
and polling go to the socket itself, where the device writes its events
(whole events per read, never split). `EINTR`/`EAGAIN` from a hook are
retried as libdrm's `drmIoctl` does.

`drm_mmap(fd, len, offset) -> io::Result<DrmMapping>`: the `mmap`
of a dumb buffer (unmapped on drop). `drm_fd_rdev(fd)`: `fstat().st_rdev`
of a DRM fd, or the hook's value. `syncobj.rs`: `drm_syncobj_create`,
`_destroy`, `_handle_to_fd`, `_fd_to_handle`, `_import_sync_file`,
`_export_sync_file`, `_wait`, `_reset`, `_signal`, `_timeline_signal`,
`_timeline_wait`, `_query`, `_query2`, `_transfer`, `_eventfd` with the
uapi structures and opcodes (libdrm's `drmSyncobj*` with output parameters
as return values).

### 4.3 Mock DRM device (hyperwm-drm-mock)

How tests create one:

```rust
let gpu = MockDrm::new(MockDrmConfig::single_output());      // Arc<MockDrm>
let fixture = MockFixture::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "my-test");
fixture.add_drm_device(&gpu, MockBus::Pci { vendor: 0x8086, device: 0x46a6, slot: "0000:00:02.0".into() });
let fd = gpu.open_primary()?;          // an open file of card0, served in-process
```

Required behaviour (the kernel uapi as documented):

- Every ioctl the backend and hyperwm-drm issue: `VERSION`, `GET_CAP`
  (dumb buffers, prime, cursor size, addfb2 modifiers, timestamp monotonic,
  async page flip, atomic async page flip, crtc in vblank event, syncobj,
  syncobj timeline), `SET_CLIENT_CAP` (universal planes, atomic, cursor
  plane hotspot), master (`SET_MASTER`, `DROP_MASTER`, the first opener is
  master), `GET_MAGIC`/`AUTH_MAGIC`, `MODE_GETRESOURCES`,
  `GETPLANERESOURCES`, `GETPLANE`, `GETCRTC`, `GETENCODER`, `GETCONNECTOR`
  (with and without probe), `GETPROPERTY` (range, enum, bitmask, blob,
  object types), `OBJ_GETPROPERTIES`, `OBJ_SETPROPERTY`, `SETPROPERTY`,
  `GETPROPBLOB`, `CREATEPROPBLOB`, `DESTROYPROPBLOB`, `ADDFB`, `ADDFB2` (with
  modifiers and per-plane handles, pitches and offsets), `RMFB`, `CLOSEFB`,
  `SETCRTC`, `PAGE_FLIP` (event, async, target), `CURSOR`, `CURSOR2`,
  `SETPLANE`, `ATOMIC` (TEST_ONLY validation, ALLOW_MODESET rules,
  NONBLOCK, PAGE_FLIP_EVENT, PAGE_FLIP_ASYNC, EBUSY while a flip is pending,
  OUT_FENCE_PTR, IN_FENCE_FD), `CREATE_DUMB`/`MAP_DUMB`/`DESTROY_DUMB`
  (memfd-backed, mappable through `mmap_target`), `PRIME_HANDLE_TO_FD`/
  `PRIME_FD_TO_HANDLE` (any fd imports; memfd-backed buffers can be read
  back), `GEM_CLOSE`, `CRTC_GET_SEQUENCE`/`CRTC_QUEUE_SEQUENCE`, leases
  (`CREATE_LEASE` including the empty lease of `reopen_drm_node`,
  `LIST_LESSEES`, `GET_LEASE`, `REVOKE_LEASE`; lease fds are open files
  that see only their objects), legacy gamma, `GAMMA_LUT`/`DEGAMMA_LUT`/
  `CTM` blobs, `VRR_ENABLED`, `HDR_OUTPUT_METADATA`, `Colorspace`,
  `max bpc`, `content type`, `link-status`, `TILE`, the syncobj ioctls
  (binary and timeline points; exported sync_files are mock fds that only
  the mock imports back).
- Events: page-flip and vblank events (`DrmEventVblank` with user data,
  sequence, timestamp and CRTC id) and sequence events are queued per open
  file and written to its socket by `complete_page_flips()`, never by a
  background thread, so tests are deterministic.
- Test controls and inspection: `connect`/`disconnect`, `fail_next_commits`,
  `set_master_revoked`, `snapshot() -> MockState`, `commits() -> Vec<MockCommitRecord>`,
  `read_fb(fb_id)`. mock-drm completes `MockState` and `MockCommitRecord`
  with every field the DRM units' tests assert on.
- Fixtures: `MockFixture` writes `/sys` (class/drm, dev/char, the bus
  parent, `uevent` files with `DEVNAME`, `DEVTYPE=drm_minor`, `MAJOR`,
  `MINOR`), `/dev/dri` names and an empty `/run/udev`;
  `drm_hotplug_uevent`, `drm_lease_uevent` and `drm_card_uevent` build kernel
  uevent messages for a hyperwm-uevent `Monitor` made with `Monitor::from_fd`
  on a socket pair.
- `FakeSeat` implements `hyperwm_seat::SeatImpl`: `add_device(path, opener)`
  makes a path openable (mock DRM nodes, `SimDevice` evdev clients),
  `open(listener)` replaces `libseat_open_seat`, `queue_active(bool)` queues
  enable/disable events (VT switches) delivered by `dispatch`.
- `edid::build(&EdidSpec)`: EDIDs built from VESA E-EDID 1.4 and CTA-861
  (checksums included), with HDR static metadata, BT.2020 colorimetry,
  range limits and chromaticity, for connectors and `parse_edid` tests.

As built (mock-drm), beyond the list above: one read with libdrm's
1024-byte buffer returns every event of a vblank (whole events, never
split); `fail_next_commits` skips atomic `TEST_ONLY` commits, which
`fail_next_test_commits` covers; `ALLOW_MODESET` is required when
`MODE_ID` (a new blob id, even with the same mode), `ACTIVE`, connector
routing, `max bpc` or `Colorspace` change; a probing `GETCONNECTOR` by the
master refreshes the mode list after `connect`/`disconnect` (status and
`EDID` change at once); `MockCaps::empty_lease = false` makes the empty
lease fail with `EINVAL` (the fallback of `reopen_drm_node`);
`MockDrm::set_property` changes a property as the hardware would
(`link-status`); `MockFence` makes sync_files a test signals;
`FakeSeat::add_mock_drm` ties a GPU's master to the seat's disable and
enable; `MockFixture::primary_node`/`render_node` give the node paths, which
`drm_get_device_name_from_fd2` also reports (DEVNAME resolved against
`DrmRoots::dev_dri`). A blocking `WAIT_VBLANK` for a future vblank fails
with `EBUSY` (vblanks happen only in `complete_page_flips`).
Added by review-backend-drm: the plane checks of `drm_atomic_plane_check`
(damage clips must be rectangles inside the framebuffer; a plane cannot
move from one CRTC to another in one commit), and
`MockPlaneConfig::can_position` (default `true`): `false` is a plane checked
with `can_position = false` and no scaling, as virtio-gpu's primary plane
(a visible plane, clipped to the mode, must cover the whole mode at 1:1,
else `EINVAL`, `ERANGE` when scaled). Known simplification: a blocking
commit does not wait for a pending flip (the kernel stalls until it is
done), so the `EBUSY` of a later non-blocking commit lasts until
`complete_page_flips`.

### 4.4 Backend core types (backend-core)

`backend/backend.rs`: `BackendType`, `BackendGpuDriver`,
`BackendRequestMode`, `BackendLogLevel`, `BackendImplementationOptions`,
`BackendOptions { log_function, log_connection, session_environment, primary_allocator_factory }`,
`PollFd { fd, on_signal }`, `IdleFn` (= `Mut<Option<Rc<dyn Fn()>>>`, shared
as `Sp<IdleFn>`, compared by identity), `make_idle_fn`, the trait
`IBackendImplementation` and `Backend` (`create`, `start`, `log`,
`get_poll_fds`, `has_session`, `drm_fd`, `drm_render_node_fd`,
`get_primary_render_formats`, `get_implementations`, `add_idle_event`,
`remove_idle_event`, `reopen_drm_node`, `on_new_gpu`,
`session_environment`). `Backend::start` creates the primary allocator:
`primary_allocator_factory` when set (tests), else
`create_native_allocator`: `GbmAllocator::create`, else
`VulkanAllocator::create`, the other way round with
`HYPERWM_ALLOCATOR=vulkan` (the multi-GPU allocator of
`init_mgpu` uses the same function). The Wayland branch of `create` logs an error and skips
(the nested Wayland backend, fleet "Picture and tools").

`output/output.rs`: `OutputMode` (plain struct in `Sp`), the state
constants, `InternalState`, `Snapshot`, `OutputState` (all setters take
`&self`; `state()` returns a clone), commit options/submission/result,
`ScheduleFrameReason`, EDID types, present/state events, `OutputEvents`,
`OutputBase`, trait `IOutput` with base-body functions `i_output_*_base`.
`output/output_timing.rs`: `predict_next_vblank`, `to_steady_clock`.
`buffer/buffer.rs`: `IBuffer` + `BufferBase`, `DmabufAttrs`, `ShmAttrs`.
`input/input.rs`: the seven device traits with their bases and events.
`misc/attachment.rs`: `IAttachment`, `AttachmentManager` (keyed by the
concrete type's `TypeId`). `backend/frame_scheduler.rs`: `FrameScheduler`
(state in `Mut`, lives by value in `DrmConnector`) and `FrameRunningGuard`.
`backend/logger.rs`: `Logger`.

### 4.5 Session (backend-session)

`backend/session.rs`: `SessionDevice` (`new`, `open_if_kms`,
`supports_kms`, `resolve_matching_render_node`; events `change`
(`SessionDeviceChangeEvent`: hotplug connector/property ids, or lease) and
`remove`), the `Libinput*` device types implementing the input traits,
`LibinputDevice`, and `Session` (`attempt`, `poll_fds`,
`dispatch_pending_events_async`, `switch_vt`, `on_ready`,
`dispatch_udev_events`, `dispatch_libinput_events`,
`dispatch_libseat_events`, `environment`; events `change_active`,
`add_drm_card`, `destroy`). Fields that drm-devices reads: `active`,
`session_devices`, `udev_handle`, `events`, and on `SessionDevice`: `fd`,
`dev`, `path`, `render_node_fd`, `device_id`, `events`.

`backend/session_environment.rs` (written): everything the session and the
DRM backend take from the system, injectable:

```rust
pub struct SessionEnvironment {
    pub udev: Udev,                        // sysfs/dev/run roots
    pub drm_roots: DrmRoots,               // dev_t based drm lookups
    pub open_seat: OpenSeatFn,             // libseat_open_seat
    pub new_monitor: NewMonitorFn,         // udev_monitor_new_from_netlink
    pub libinput_monitor: Option<MonitorFactory>,
    pub open_node: OpenNodeFn,             // open(2) of render nodes, reopenDRMNode
    pub init_libinput_quirks: Option<InitLibinputQuirksFn>, // libinput_init_quirks (tests: crates/libinput/quirks)
}
```

`SessionEnvironment::system()` is the real system. Every `udev_new`,
`libseat_open_seat`, monitor creation and `open(2)` of a device node in
the session, the DRM backend and the backend object goes through it; `fstat().st_rdev` of a
device fd goes through `hyperwm_drm::drm_fd_rdev`. libinput in tests reads
its quirks from `crates/libinput/quirks` as libinput's own tests do, never
from the system.

`crates/backend/tests/common/mod.rs`: `TestEnv { fixture, gpus, seat, environment }`
with `new(name, gpu_configs)`, `backend_options(dumb_allocator)`,
`drm_only()`, `inject_uevent(bytes)`, `complete_frames(&backend)`, plus
`logs`/`logged(text)` (the backend's log lines), `add_gpu(config)` and
`card_path(index)` (hotplugged cards), `add_input_device(&InputDeviceSpec)`
and `remove_input_device` (simulated evdev devices with their sysfs entries,
`st_rdev` and libinput hotplug messages). Every backend integration test
builds its world through it.

### 4.6 Allocators and swapchain (backend-allocator)

`allocator/allocator.rs`: `AllocatorBufferParams`, `AllocatorType`
(`Gbm`, `DrmDumb`, HyperWM `Vulkan`), trait `IAllocator { acquire,
get_backend, drm_fd, type_, destroy_buffers }`. `allocator/swapchain.rs`:
`SwapchainOptions`, `Swapchain { create, reconfigure, contains, next,
current_options, get_allocator, rollback }` (the GBM and Vulkan allocators
read `swapchain.backend_impl` and `current_options().scanout_output` for
format selection).
`DrmDumbAllocator::create(fd, backend)`, `GbmAllocator::create(fd, backend)`,
`VulkanAllocator::create(fd, backend)` (null on failure);
`VulkanAllocator::context()` shares the device with the DRM renderer.
`gbm_loader::GbmLibrary::get()` opens `libgbm.so.1` once (plain RTLD_NOW)
and returns `None` when it is missing or when
`hyperwm_vulkan::testing::driver_policy()` is not `System`.

New buffers are cleared through `DrmRenderer::clear_buffer`. The Vulkan
allocator applies the format guess and the modifier filtering of the GBM
allocator to the modifiers
`Context::format_modifiers` reports (render-target usage for scanout and
multi-GPU, linear for cursors and multi-GPU).

### 4.7 DRM backend (drm-devices, drm-commits, drm-renderer)

`drm.rs` defines every DRM backend type with all members:
`DrmBufferAttachment`, `DrmBufferUnimportable`, `DrmLease`, `DrmFb`,
`DrmLayer`, `DrmPlane` (+ `DrmPlaneProps`, `DrmPlaneColorRange`), `DrmCrtc`
(+ pending flip, legacy, atomic, `DrmCrtcProps`), `DrmOutput`,
`DrmConnectorCommitData`, `DrmConnector` (+ `TileInfo`, atomic cache,
`DrmConnectorProps`, `DrmConnectorColorspace`), `IDrmImplementation`,
`DrmBackend` (+ renderer state, props, listeners). The property unions are
`#[repr(C)]` structs (`props.values.fb_id`) with array views
(`props.props()[i]`, `props.props_mut()[i]`) for the property index tables.

Cross-unit entry points (signatures fixed in the stubs): drm-devices calls
`DrmAtomicImpl::new`/`DrmLegacyImpl::new` (drm-commits),
`DrmRenderer::attempt`, `init_mgpu`, `update_secondary_renderer_state`,
`build_gl_formats`, `scan_leases`, `DrmFb::create` (drm-renderer);
drm-commits calls `DrmFb::create`, `should_submit_ctm`,
`DrmRenderer::blit`, the connector and output methods of drm-devices;
drm-renderer calls `IDrmImplementation::commit` and the connector methods.
A unit that needs a signature changed changes it in its own file and fixes
the callers with targeted edits, noting it in its result.

Commit thread: it queues data that must be `Send`
(`Box<dyn IDrmCommitThreadData + Send>`, `Box<dyn IDrmCommitSubmitter + Send>`).
drm-commits splits the async commit data into the part that crosses to the
thread (the `DrmModeAtomicReq`, flags, flip id, cursor plane and property
ids, hotspot, `Asp<DrmCursorPositionMailbox>`) and the main-thread part
(output, connector, buffers, snapshot, mgpu swapchain and fence, pins),
kept by commit id until the result returns. The thread
calls only hyperwm-drm (whose hook registry is process-global), never
`Sp`/`Wp` objects.

As built (drm-commits): the thread part is `async_commit::DrmAsyncCommitSubmission`,
the main-thread part `async_commit::DrmAsyncCommitData`, kept in the field
`DrmBackend::async_commits: Mut<HashMap<u64, DrmAsyncCommitData>>` (drm.rs;
`DrmBackend::new` initializes it empty). `DrmCommitThread::enqueue` returns
`Err(request)` when it refuses a request.

As built (drm-devices): `DrmBackend::new(this, backend)` and
`DrmOutput::new(this, name, backend, connector)` are built with
`make_shared_cyclic` (their listeners capture `this`). Read accessors for
the friend-only members (HyperWM additions): `DrmBackend::{connectors,
crtcs, planes, drm_props, is_atomic, gpu, renderer_required, primary,
implementation}` and `DrmOutput::connector`. `DrmConnector::parse_edid_with`
takes the PNP table explicitly (`parse_edid` uses the system's pnp.ids).
The backend's destructor resets the members that call out on drop (listeners, dumb
allocator, async commits, commit thread, connectors, planes, CRTCs, impl,
gpu) at its end, in reverse declaration order, so framebuffers
on the planes still reach the backend. `on_ready` makes no throwaway GBM
allocator before `DrmRenderer::attempt`.
Without a renderer (`DriverPolicy::Forbidden`) `connect` does not announce a
hotplugged output, as when `update_secondary_renderer_state` fails;
the evdi driver needs no renderer. `tests/common/mod.rs` has
`TestEnv::intercept_card(index, interceptor)`: the card of a GPU opened
through an `InterceptHook` fd that forwards to the mock except for the
ioctls the interceptor answers (refused client caps, vanishing connectors).

### 4.8 Vulkan core API (vulkan-core, vulkan-interop)

What backend-allocator and drm-renderer call (signatures in the stubs):

- `Context::for_drm_node(DrmNode::from_fd(fd)?)`: the shared per-GPU
  context (device chosen by `VK_EXT_physical_device_drm`, lavapipe accepted
  when nothing matches, dmabuf memory required: `VK_KHR_external_memory_fd`
  and `VK_EXT_external_memory_dma_buf`; `VK_EXT_image_drm_format_modifier`
  and `VK_EXT_queue_family_foreign` are enabled when present, so lavapipe,
  which lacks the modifier extension, shares linear dmabufs only);
  `Context::new` for explicit options. Accessors: `device()`, `instance()`,
  `info()` (with `pipeline_cache_uuid`), `extensions()`, `graphics_queue()`,
  `memory_type_index`, `pipeline_cache`, extension loaders. Memory:
  `Context::allocate(&MemoryRequest)`, `Context::free(Allocation)` (also for
  dedicated memory a module allocated itself, wrapped with
  `dedicated: true`), `Context::mapped_ptr`, `image::allocate_exportable`.
  Messages go to `context::set_log_handler` (the backend's logger).
- `CommandPool`, `command::one_shot`, `Image`/`ImageDesc`/`Buffer`,
  `format::{format_info, fourcc_for_vk_format}`, `shaders::{spirv, words}`.
- dmabuf: `Context::format_modifiers(fourcc, usage) -> Vec<ModifierProperties>`,
  `Context::supports_dmabuf_image`, `Image::new_exportable(ctx, w, h, fourcc, modifiers, usage)`,
  `Image::export_dmabuf() -> Dmabuf`, `Image::import_dmabuf(ctx, &DmabufImport, usage)`.
- `Texture::{from_dmabuf, from_pixels, update_pixels}`,
  `Framebuffer::{from_dmabuf, new, read_pixels, export_release_sync_file}`.
- Sync: `Fence`, `BinarySemaphore::{export_sync_file, import_sync_file}`,
  `TimelineSemaphore`, `DrmSyncobjTimeline` (create, import, check, wait,
  eventfd, export/import sync_file, transfer, signal) on hyperwm-drm's
  syncobj API; the compositor's sync timeline helper is written
  with the compositor's helpers in a later fleet. Added on 2026-12-27:
  `BinarySemaphore::try_export_sync_file`, `sync::merge_sync_files`,
  `implicit_sync::{export_sync_file, import_sync_file, is_unsupported,
  supported}` with `DmabufAccess` (and `Dmabuf`/`DmabufImport::{export_sync_file,
  import_sync_file}` over the planes), `SyncobjSupport::query` and
  `DrmSyncobjTimeline::supported`.
- One device per process (added on 2026-12-27): `Context::find(vk::Device)`
  gives a clone of the live context that created the device;
  `Context::external_device() -> ExternalDevice` gives the raw handles and
  `unsafe Context::adopt(&ExternalDevice)` wraps a device it does not own
  (it refuses a device without the Vulkan 1.3 commands; its `wait_idle`
  waits for its queue only); `Context::owns_device`, `Queue::index`.
- Memory policy (changed on 2026-12-27, for HyperTK's VRAM-leak fix):
  `ResourceKind::RenderTarget` (optimal or modifier-tiled images with an
  attachment usage) has blocks of `RENDER_TARGET_BLOCK_SIZE` (8 MiB), so
  render targets above 4 MiB get memory of their own; an image whose
  modifier is `DRM_FORMAT_MOD_LINEAR` counts as linear; a block of device
  memory is freed with its last resource, one empty mapped block per memory
  type and kind stays for the next staging buffer until
  `Context::trim_memory`; `Context::memory_stats() -> MemoryStats` (blocks,
  block bytes, sub-allocations and their bytes, dedicated allocations and
  their bytes, `total_bytes`). `DrmNode::{from_dev_t_bytes, from_path}`.
- `cm::CmUniforms` (std140) and the GLSL in `shaders/glsl/cm/`.
- `loader::load_entry()` opens `libvulkan.so.1` at run time after
  `static_tls::reserve()`; nothing links the loader.

The NVIDIA TLS workaround: one thread-local with alignment 128 raises the
`PT_TLS` alignment of every program linking hyperwm-vulkan, so a driver
loaded with initial-exec TLS lands in padding when a libc reserves less
static TLS than it hands out (the defect measured in a musl variant for the
NVIDIA driver); written from that description, verified by a test reading
the test executable's `PT_TLS` alignment. HyperTK's `crates/vk` is a
reference for patterns only (same owner, Apache-2.0), never a dependency.

Shaders: GLSL sources live under `crates/<crate>/shaders/glsl/`; `cargo
xtask shaders` compiles them with naga to the committed
`crates/<crate>/shaders/spv/<name>.spv`, `--check` fails on stale output
(also the xtask test `committed_spirv_is_current`); paths after the options
restrict the task to the shaders below them. Crates embed their `.spv`
with `include_bytes!`; hyperwm-vulkan's build script (`crates/vulkan/build.rs`,
vulkan-core) embeds every `.spv` under `crates/vulkan/shaders/spv` for
`shaders::spirv`. A shader naga cannot
compile is rewritten in WGSL (naga's `wgsl-in`) with a comment saying why
(docs/MAP.md section 7.4).

### 4.9 Vulkan tests and the driver policy

`hyperwm_vulkan::testing::DriverPolicy` (`System`, `LavapipeOnly`,
`Forbidden`) is process-wide. `loader::load_entry` fails under `Forbidden`,
and under `LavapipeOnly` unless the environment still selects lavapipe only
(`testing::environment_selects_lavapipe`) and the loader is at least 1.3.234
(older loaders ignore `VK_LOADER_LAYERS_DISABLE`); hyperwm-vulkan's own unit
tests start under `Forbidden`. The backend's GBM loader opens nothing unless
the policy is `System`.

- Every test target that may create a Vulkan context (directly, or through
  `Backend::start` with DRM, `DrmBackend::on_ready`, the Vulkan allocator,
  the renderer) is `harness = false` and calls
  `unsafe { hyperwm_vulkan::testing::use_lavapipe() }` first in `main`
  (lavapipe only, through `VK_DRIVER_FILES`, implicit layers disabled), then
  runs its cases with `testing::run_cases`. Without lavapipe each case prints
  `skipped: lavapipe not installed` and passes.
- Every ordinary test that builds a backend calls
  `testing::set_driver_policy(DriverPolicy::Forbidden)` first (`TestEnv::new`
  does), so no code path can load a hardware driver; the DRM backend then
  runs without renderer, and the primary allocator comes from
  `primary_allocator_factory` (the dumb allocator on the mock).
- A test needing an extension lavapipe lacks checks for it and prints
  `skipped: <extension>` by name.
- Real-GPU tests are libtest tests with `#[ignore = "real GPU: <what>"]`
  that also return early unless `HYPERWM_TEST_REAL_GPU=1`.

`harness = false` targets already declared: `crates/vulkan/tests/core.rs`,
`crates/vulkan/tests/interop.rs`, `crates/backend/tests/allocator_vulkan.rs`,
`crates/backend/tests/drm_renderer.rs`. A unit that needs another adds it to
its crate's `Cargo.toml` with a targeted edit.

### 4.10 Independent crates

- hyperwm-graphics: `Color` (`from_rgb`, `from_hsl`, `from_oklab`, `as_*`),
  `Srgb`, `Hsl`, `OkLab`, `Xy`, `Xyz`, `Matrix3`, `xy2xyz`, `adapt_white`,
  `PcPrimaries { to_xyz, convert_matrix }`.
- hyperwm-xcursor: theme search with `Inherits` and file loading by
  nominal size: `library_path()`, `file_load_images()` /
  `filename_load_images()`, `shape_load_images()` and
  `ThemeSearch::from_env()`. Theme search directories are injectable so
  tests never read the real `$HOME` or `/usr/share/icons`.
- hyperwm-lineedit: `readline(prompt) -> Option<String>`,
  `add_history(line)`, `LineEditor` over injectable input/output,
  `ReadResult`, `History`. GNU readline (GPL) is never read.
- hyperwm-config: `values` holds the option definitions and their types, with
  what they need (the shared types, the complex data types, the refresh flags
  and the colour data type, each under its module path inside
  `crates/config/src`); `schema`
  generated (until fleet 4) the GSettings schema `crates/config/data/org.hyperde.hyperwm.gschema.xml`
  (key naming within GSettings' rules: lowercase, digits, `-`, at most 32
  characters; one schema per option section path, e.g.
  `org.hyperde.hyperwm.decoration.blur` at `/org/hyperde/hyperwm/decoration/blur/`; the
  GVariant type, default, range, choices and summary of every option), `cargo xtask
  gschema [--check]` (now `cargo xtask luameta [--check]`, which generates docs/CONFIG.md's key reference).

## 5. How the work meets

All 14 units start at once; every contract they call already compiles.

1. Runtime foundations, needed by most integration tests: backend-core
   (`OutputState`, `IBuffer` bases, attachments, `FrameScheduler`,
   `Backend::create`/`start`/idle), mock-drm (device, fixture, fake seat,
   `Libseat::from_impl`), vulkan-core (context, testing helper, driver
   policy).
2. On top: backend-session (`Session`, `TestEnv`), vulkan-interop (dmabuf,
   sync), headless-null, backend-allocator (dumb and swapchain on mock-drm
   and backend-core; Vulkan allocator on vulkan-interop).
3. The DRM backend: drm-devices (attempt, resources, connectors, outputs)
   with drm-commits (atomic, legacy, async commits, page flips) and
   drm-renderer (KMS framebuffers, leases, colour, renderer, multi-GPU).
   Their end-to-end tests (start, modeset, page flip, cursor, VT switch,
   hotplug, leases, gamma/CTM/HDR/VRR, mgpu blit) pass once all three, the
   session and the allocators are in.
4. Independent: graphics-color, xcursor, lineedit, config-schema.

A unit does not wait idle on another: it writes its code and its unit-level
tests (with local fakes where a dependency is unfinished) first, and its
integration tests against the contracts; the completion audit runs every
test of the fleet again. A unit is done when its own tests pass with the
others' real code.

## 6. Test plan

General: expected values come from specifications or
the kernel uapi, never from running the code under test. Temporary files go
under `env!("CARGO_TARGET_TMPDIR")`. No test opens `/dev/dri/*`, real input
devices or `/dev/uinput`, talks to the real seatd or logind, or writes to
`/sys`, `/dev`, the real `$HOME`, `$XDG_RUNTIME_DIR`, `/tmp` or `$TMPDIR`.

| Unit | Test targets | Tests (at least) |
|---|---|---|
| backend-core | `attachments.rs`, `output.rs`, `simple_window.rs` `#[ignore = "needs the nested Wayland backend (fleet Picture and tools) and a host compositor"]`, `backend_core.rs`, `frame_scheduler.rs` | snapshot/consume/rearm generations, every setter's committed bit, `needs_reconfig`, explicit fence duplication, `IBuffer` lock/unlock/backend pins, idle events through the timerfd, `Backend::create` with headless and null, request modes (mandatory failure, fallback), poll fd collection, `reopen_drm_node` on the mock (empty lease, render node via `open_node`, auth), logger routing, `FrameScheduler` and `FrameRunningGuard` reschedule, `predict_next_vblank`/`to_steady_clock` edge cases |
| backend-session | `session.rs`, `session_input.rs` | session on `TestEnv`: seat name, `active`, enable/disable through the fake seat (libinput suspend/resume, `change_active`), GPU enumeration and `open_if_kms`, render node matching (parent match, sole renderD fallback, refusal with several), udev hotplug (`add` of a new card -> `on_new_gpu`, `change` with HOTPLUG/CONNECTOR/PROPERTY, LEASE, `remove`), libinput devices on `SimDevice` (keyboard, mouse, touch, switch, tablet, tool, pad: every libinput event mapping, seat button counts, natural scroll, v120), device removal |
| backend-allocator | `swapchain.rs`, `allocator_dumb.rs`, `allocator_gbm.rs`, `allocator_vulkan.rs` | swapchain reconfigure (clear, resize only, full), `next` rotation and age, `rollback`, `contains`; dumb allocator on the mock (primary-node check, `DRM_CAP_DUMB_BUFFER`, mapping cleared to 0xFF, prime fd, attrs); GBM refusal under the policy plus `#[ignore = "real GPU: libgbm"]` cases; the format guess and modifier filtering of the GBM allocator; Vulkan allocator on lavapipe (format choice, modifiers, export, import into the mock as a framebuffer) |
| mock-drm | the crate's own tests | every ioctl listed in 4.3 against the uapi semantics, TEST_ONLY never changing state, modeset rules, events written whole, leases restricting objects, prime round trips, syncobj points, fixture trees read back by hyperwm-uevent and hyperwm-drm's `_in` lookups, fake seat events, EDIDs parsed by hyperwm-displayinfo |
| headless-null | `headless.rs`, `null.rs` | output naming (`HEADLESS-N`, duplicates refused, explicit names skipped), modes, frame pacing through timers and idle events, `commit`/`present`, `destroy`, render formats fallback table and reuse of DRM renderable formats, null backend formats and no outputs |
| vulkan-core | `core.rs`, `static_tls.rs`, `real_gpu.rs` | loader under each driver policy, context on lavapipe (device info, queues, memory types), selection by DRM node (no match -> lavapipe only with `allow_software`), `for_drm_node` sharing, images and buffers, command submission, pipeline cache save/load/header rejection, format table against the DRM fourcc and Vulkan definitions, `PT_TLS` alignment, the shader build (`xtask shaders --check` on the committed files), `run_cases` |
| vulkan-interop | `interop.rs`, `interop_real_gpu.rs` | modifier queries, exportable image -> dmabuf -> import round trip on lavapipe (skipped by name without the extensions), textures from pixels and dmabufs with read-back, framebuffers rendered and read back, fences and semaphores, sync_file export/import when supported, `DrmSyncobjTimeline` on the mock DRM device, the CM GLSL compiled and a CM pass checked against values computed from the colour-management formulas |
| graphics-color | the crate's tests | conversions sRGB<->HSL<->OkLab against reference values, `xy2xyz`, matrix inverse and products, `adapt_white` (Bradford) and `to_xyz`/`convert_matrix` for sRGB, BT.2020, Display P3 primaries against the published matrices |
| xcursor | `xcursor.rs` (on a theme the test builds under `CARGO_TARGET_TMPDIR`) | theme search and fallback, Xcursor files (header, TOC, images, nominal sizes, `Inherits`) |
| lineedit | the crate's tests | editing keys (insert, backspace, delete, left/right, home/end, Ctrl-A/E/B/F/K/U/W/D/L), UTF-8 and wide characters, history navigation and `add_history`, Ctrl-C/Ctrl-D, non-tty input, redraw output against expected escape sequences, raw mode restored |
| config-schema | the crate's tests | all 407 options in table order with type, default, range, map, description and refresh flags; validators; JSON dump format; key name rules and uniqueness; GVariant types; the committed schema equals the generator output |
| drm-devices | `drm_devices.rs`, `drm_props.rs`, `drm_hotplug.rs`, `drm_devices_mgpu.rs` | attempt on one and two mock GPUs (primary choice, `HYPERWM_DRM_DEVICES`-free path), features (atomic vs legacy by caps, driver detection for i915/amdgpu/nvidia-drm/nouveau/evdi), resources and plane assignment, formats from `IN_FORMATS`, connectors (connect, modes and preferred mode, refresh calculation, EDID make/model/serial/HDR/chromaticity, VRR capable, non-desktop, subpixel, max bpc bounds, tiles and redundant tiles), outputs and `new_output`, hotplug through injected uevents, CRTC rechecks, VT restore, cursor plane size and moves, `next_vblank` |
| drm-commits | `commit_thread.rs`, `drm_commits.rs`, `drm_async_commits.rs` | atomic commits (modeset, page flip, TEST_ONLY, blob lifetimes and rollback, max bpc retry, cached connector state, cursor), legacy commits, async commits (capabilities, ENOTSUP rejections, timed submission, late cursor, cancellation, results before presentation, missed target), page-flip handling and present events, `on_present` FB rotation, `calculate_mode`, matrix helpers |
| drm-renderer | `drm_renderer.rs`, `drm_leases.rs`, `drm_color.rs` | KMS framebuffers (import, reuse through the attachment, unimportable marking, drop and reimport, handle closing), leases (create, revoke, terminate, outputs marked), gamma and degamma sizes and LUT blobs, CTM submission rule, HDR metadata blobs, VRR enable, colorspace; on lavapipe: renderer attempt, formats, clear, blit between dmabufs (pixels read back), multi-GPU path end to end |

## 7. Exclusions known now

Each keeps a comment and is listed by its unit:

- The nested Wayland backend and the Wayland branch of `Backend::create`:
  fleet "Picture and tools".
- The simple-window test: needs that backend and a host
  compositor (ignored target).
- A compiled-in pnp.ids table: replaced by
  hyperwm-displayinfo's run-time pnp.ids lookup (pnp.ids is GPL data, never
  bundled).
- Image decoders, resources, EGL and cairo surfaces in the graphics crate: not included.
- EGL/GLES specifics of the DRM renderer (the context guard, the GL texture,
  the EGL procedure table): replaced by the Vulkan path.

## 8. Changes requested in frozen crates

- crates/utils: `impl<T: Default> Default for Mut<T>` would let the
  contract structs derive `Default` instead of writing it by hand.
- crates/utils: `LoggerConnection` mutates through `&mut self`, so
  `BackendOptions::log_connection` is `Sp<Mut<LoggerConnection>>`; interior
  mutability inside `LoggerConnection` would allow `Sp<LoggerConnection>`.
