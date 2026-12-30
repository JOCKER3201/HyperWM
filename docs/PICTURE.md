# Fleet "Picture and tools": layout, ownership and contracts

Note (2026-12-29): fleet 4 moved the settings from dconf to Lua files (docs/CONFIG.md), and moved the zram service into its own
crate. Where this file names dconf, `config/dconf/`, `xtask gschema`, `hyperde compile-defaults` or `crates/hyperde/src/zram/`,
it says what this fleet built; the current layout is below and in docs/MAP.md section 0.

Binding for the units of the fleet Picture and tools (docs/MAP.md, section 8): B13, the render pipeline on Vulkan
(renderer, pass elements, decorations, blur, window transformers, the shader effects, damage, overlays, screen sharing
with the capture protocols, the embedded shell's elements in the render pass, window textures, the overview's pass
element), B14 (Xwayland, IPC, hyperctl and start), the nested Wayland backend, the screen-sharing portal with its PipeWire stream, HyperDE (the session manager in Rust that replaces HyperDE's
script, with background apps and zram), the kiosk outputs (docs/KIOSK.md) and home with hidden windows (docs/HOME.md,
docs/BACKGROUND.md). It fixes the files, which unit owns which file, the contracts between units, the FLEET markers
each unit resolves and the test plan of each unit. docs/CONVENTIONS.md stays binding for the coding conventions,
docs/ARCHITECTURE.md for the roles, docs/SKELETON.md for the conventions and the FLEET markers, docs/FOUNDATION.md and
docs/DESKTOP.md for what earlier fleets built.

Units, all at once (23):

- the picture: **render-core**, **render-vulkan**, **shaders**, **pass-scene**, **blur**, **decorations**,
  **transformers-effects**, **overlays**, **capture**, **embed-render**, **overview-render**, **hidden-windows**,
  **kiosk**;
- the tools: **xwayland**, **ipc**, **ctl-start**, **nested-backend**, **pipewire-stream**, **portal**;
- the session: **hyperde-session**, **hyperde-apps**, **hyperde-zram**.

At the architect's hand-over everything compiled, and every stub that was not on a startup or test path panicked with
`todo!("<unit>: <item name>")` beside a `// TODO: <unit>: ...` line. Stubs on startup and test paths answered
what the callers expect when the part is absent (an error result, a no-op, an empty value), as docs/SKELETON.md section
5 requires.

State at the end of the fleet (licence and hygiene review, 2026-12-28): sections 0, 1 and 6 record the hand-over, not
the end state. No `FLEET(Picture and tools)` marker, no `todo!` stub of this fleet and no `TODO` marker line is left in
`crates/`; the contracts of section 4 and the layout of sections 2 and 3 are those of the code, with the deviations in
section 9.

## 0. Baseline (architect, 2026-12-28)

Recorded before any change of this fleet, with the fleet's build environment (`PATH=/usr/bin:$PATH
CARGO_BUILD_JOBS=3 CARGO_TARGET_DIR=target/architect cargo test --workspace --offline --no-fail-fast`), Vulkan tests on
lavapipe:

| What | Result |
|---|---|
| `cargo test --workspace` | 407 `test result` lines: **5,226 passed, 0 failed, 83 ignored** |
| ignored, of them in `crates/compositor/tests/dmabuf.rs` | 18 (renderer cases, FLEET(Picture and tools); render-core un-ignores them) |
| `FLEET(Picture and tools)` lines | 319 in 110 files (`crates/`), section 6 |

After the architect's changes (section 1) the same command gives 426 `test result` lines: **5,230 passed, 0 failed,
83 ignored**, the baseline plus the architect's 4 new tests (`render::vk::shader_layouts` 2, `xtask` shader include
roots 1, `hyperwm-embed` contract 1.5 1); the 19 further result lines are the new crates' empty targets. Every unit
records its own before and after.

## 1. State left by the architect

- **New crates** (workspace members, version 0.0.1, BSD-3-Clause like the workspace unless a header says otherwise):
  `crates/x11` (hyperwm-x11), `crates/ctl` (hyperwm-ctl), `crates/start`
  (hyperwm-start), `crates/hyperde` (hyperde), `crates/pipewire-stream` (hyperwm-pipewire-stream), `crates/portal`
  (hyperwm-portal). Section 2.1.
- **The renderer's place**: `crates/compositor/src/render` (a separate crate would form a cycle with the compositor's
  types) with its shaders in `crates/compositor/shaders/glsl`, compiled by `cargo xtask shaders` to
  `crates/compositor/shaders/spv` and embedded by `crates/compositor/build.rs`. `xtask shaders` resolves includes
  beside the file, in the crate's `shaders/glsl`, then in `crates/vulkan/shaders/glsl` (`SHARED_INCLUDE_ROOT`), so the
  renderer's shaders include `cm/CM.glsl` from hyperwm-vulkan.
- **Module tree**: every file of the fleet has its Rust file (section 3), with the contract code of section 4
  and `todo!` stubs elsewhere.
- **Contracts as code**: section 4; hyperwm-embed contract 1.5, hyperde-dbus additions (section 5).
- **Dependencies added to the compositor** (so no unit edits its manifest for them): `hyperwm-x11` (xwayland), `naga
  =30.0.1` (render-core's screen-shader compiler), `hyperde-dbus` (hidden-windows' `exec` through HyperDE). New crates
  have only what they use today; each unit adds the dependencies its own crate needs (section 8.3).
- **Licences**: the licence texts are in `LICENSES/`; NOTICE lists the projects the new crates derive from, PipeWire 1.6.12 and the
  further HyperTK crates (wayland-client, protocols, pipewire, core). `cargo xtask license-check` passes.
- **FLEET markers**: 9 resolved by the architect (module trees and file headers that now name their owner), 13 mixed
  lines split so that each line has one owner; the remaining 326 lines are assigned in section 6.
- **Checks**: `cargo check --workspace --all-targets --offline` without warnings; clippy `-D warnings` and the glibc
  check pass for every touched crate (compositor, embed, hyperde-dbus, xtask, ctl, start, hyperde,
  pipewire-stream, portal, x11, backend); `xtask license-check`, `xtask shaders --check` and `xtask gschema --check`
  (replaced by `xtask luameta --check` in fleet 4) pass. Frozen crates (utils, wayland-server, scanner, xkb) are untouched; HyperTK is untouched.

## 2. Layout

### 2.1 New crates and binaries

| Crate | Path | Role | Binaries | Owner(s) |
|---|---|---|---|---|
| hyperwm-x11 | `crates/x11` | Xwayland's X11 layer on x11rb 0.14 (RustConnection, default features: `allow-unsafe-code` off; extensions composite, render, res): atoms, ICCCM/EWMH helpers, cursors, an xcb-errors substitute | none | xwayland |
| hyperwm-ctl | `crates/ctl` | hyperctl: the IPC client library | `hyperctl` | ctl-start |
| hyperwm-start | `crates/start` | start-hyperwm: the watchdog that launches HyperWM, restarts it, falls back to safe mode | `start-hyperwm` | ctl-start |
| hyperde | `crates/hyperde` | HyperDE, the session manager (`session`, `config`, `hyperwm`; `apps`; `zram`) | `hyperde`, `hyperde-zram` | hyperde-session (`session`, `config`, `hyperwm`, `src/bin/hyperde.rs`), hyperde-apps (`apps`), hyperde-zram (`zram`, `src/bin/hyperde-zram.rs`; since fleet 4 the crate `crates/hyperde-zram`, which links no Lua) |
| hyperde-config | `crates/hyperde-config` | the catalogue of `hyperde.lua` (fleet 4) | none | (fleet 4) |
| hyperwm-pipewire-stream | `crates/pipewire-stream` | a PipeWire video source stream on hypertk-pipewire (PipeWire 1.6.12's stream.c and client-node, MIT) | none | pipewire-stream |
| hyperwm-portal | `crates/portal` | the xdg-desktop-portal backend | `xdg-desktop-portal-hyperwm` | portal |

Binary names: `hyperctl`, `start-hyperwm`, `hyperde`,
`hyperde-zram` (the privileged zram service and its `org.hyperde.Memory1` helper), `xdg-desktop-portal-hyperwm` (its
`.portal` file and D-Bus service file are portal's). The default screen-share picker is HyperTK's
`hyperwm-share-picker`, configurable. `hyperwm kiosk ...` is a subcommand of the existing `hyperwm` binary (kiosk).

### 2.2 The renderer

- `render::renderer::Renderer` holds the renderer's data and non-virtual methods; its overridable
  methods are the trait `IRendererImpl`, held as `Renderer::backend` (a global holds a sized type,
  `G_RENDERER`). The Vulkan backend `render::vk_renderer::VkRenderer` is the implementation
  (`RendererType::Vk`).
- `render::vulkan::VulkanImpl` with its global `G_VULKAN` is the drawing implementation:
  the device, primitives, effects, framebuffers.
- `render/vk/` holds `vk_element_renderer`, `vk_framebuffer`, `vk_renderbuffer`, `vk_texture` and
  `blur/`, plus `shader_layouts` (the Rust twin of `shaders/glsl/common/layouts.glsl`).
- The renderer is split by owner: `render/renderer.rs` (render-core) and `render/renderer_assets.rs`
  (overlays: background, assets, text, the lock-dead screen).
- `render/async_resource_gatherer.rs` (overlays) holds the resource gatherer, on hypertk-image and
  hypertk-text.
- The renderer runs on the device hyperwm-vulkan opens for the backend's render node, the same device and queue the
  embedded shell (HyperTK) uses (docs/ARCHITECTURE.md section 2).

### 2.3 Further compositor modules

| Module | Role | Owner |
|---|---|---|
| `kiosk/` (`kiosk_manager`, `policy`, `socket`, `exec`, `ipc`) | kiosk outputs (docs/KIOSK.md) | kiosk |
| `home/` (`hidden_state`, `home_manager`, `background`, `launch`) | home and the background state (docs/HOME.md, docs/BACKGROUND.md) | hidden-windows |
| `embed/render.rs`, `embed/textures.rs`, `embed/transforms.rs`, `embed/event_loop.rs` | the shell's drawing, images, window textures, transforms, fd watches and timers | embed-render |
| `render/pass/overview_pass_element.rs` | the overview's pass element | overview-render |
| `render/screen_shader.rs` | the user's screen shader, compiled at run time | render-core |
| `render/async_resource_gatherer.rs`, `render/renderer_assets.rs` | see 2.2 | overlays |

## 3. Files per unit

Paths are below `crates/compositor/src/` unless they start with `crates/`. A unit writes only its files, the lines of section 6 and the tests of section 7; shared
files take small targeted edits (section 8.2).

- **render-core**: `render/renderer.rs` (without the assets), `render/context.rs`,
  `render/scene_resources.rs`, `render/surface_buffer_use.rs`,
  `render/texture.rs` (the base), `render/framebuffer.rs` (the base), `render/types.rs`,
  `render/screen_shader.rs`, `render/window_render_presentation.rs`, the renderer's creation and teardown in `compositor.rs`; its marker lines (section
  6) in the desktop, layout, input, output, protocol and pointer code (damage, snapshots, cursor drawing, formats,
  explicit sync, scanout); `crates/compositor/tests/dmabuf.rs` (the 18 ignored renderer cases), new tests
  `crates/compositor/tests/render_core.rs` (section 7).
- **render-vulkan**: `render/vulkan.rs`, `render/vk_renderer.rs`,
  `render/shader.rs`, `render/shader_loader.rs`, `render/element_renderer.rs`,
  `render/renderbuffer.rs`, `render/sync_fd_manager.rs`,
  `render/vk/mod.rs`, `render/vk/vk_element_renderer.rs`, `render/vk/vk_framebuffer.rs`,
  `render/vk/vk_renderbuffer.rs`, `render/vk/vk_texture.rs`, additions to `crates/vulkan` (section 5.2),
  new tests `crates/compositor/tests/render_vulkan.rs` (harness = false, lavapipe).
- **shaders**: `crates/compositor/shaders/glsl/**` (every vertex and fragment module of section 4.2), `crates/compositor/shaders/spv/**` (written by `cargo xtask shaders`),
  `render/vk/shader_layouts.rs` (the Rust twin of `common/layouts.glsl`, so that a block changes in one unit).
- **pass-scene**: `render/pass/**` except `overview_pass_element.rs`, `render/scene/**`
  (monitor scene, scene, scene selection).
- **blur**: `render/blur/**`, `render/vk/blur/**` (acrylic, aurora, blur animation clock,
  drops, factory, fluid jar, glass, haze, heat shimmer, Kawase, material, prism, provider, ripple, water).
- **decorations**: `render/decorations/**` (animated decoration gradient, border, drop shadow, group bar and
  inner glow decorations, the decoration positioner, the window decoration trait).
- **transformers-effects**: `render/transformer/**` (motion blur transformer, transformer, transformer list,
  wobble transformer), `desktop/view/window/window_effects_controller.rs` (its marker lines: the pre-render hook and
  the transformed render data).
- **overlays**: `debug/overlay.rs`, `error_overlay/**`,
  `notification/notification_overlay.rs` (the drawing), `render/renderer_assets.rs`,
  `render/async_resource_gatherer.rs`.
- **capture**: `managers/screenshare/**` (screenshare manager, screenshare session, cursor share session, screenshare frame,
  workspace capture source), `protocols/screencopy.rs`, `protocols/toplevel_export.rs`,
  `protocols/image_capture_source.rs`, `protocols/image_copy_capture.rs`.
- **embed-render**: `embed/render.rs`, `embed/textures.rs`, `embed/transforms.rs`, `embed/event_loop.rs`, the marker
  lines of `embed/host.rs`, `embed/events.rs` and `embed/registration.rs` (section 6).
- **overview-render**: `render/pass/overview_pass_element.rs`, the marker lines of `overview/*` and
  `crates/overview/src/scene/*`.
- **hidden-windows**: `home/**`, the marker line of `embed/model.rs` (`info.home`), the hidden state's call sites in
  code no unit of this fleet owns (suspended states, hit testing, focus candidates, layouts, the overview's model),
  `WindowInfo::background` filled in `embed/model.rs`.
- **kiosk**: `kiosk/**`, the `kiosk`/`kiosk_exec` fields of the `monitors` list (crates/config: the option
  table and the list layout; the dconf schema was regenerated then, and is gone since fleet 4), the separation call sites in code no unit of this fleet owns
  (section 4.11), the `hyperwm kiosk` subcommand in `src/bin/hyperwm.rs`.
- **xwayland**: `xwayland/**` (Xwayland, server, XWM, X surface, X data source, DnD), `protocols/xwayland_shell.rs`,
  `managers/xwayland_manager.rs`, `desktop/view/window/x11_backend.rs`, `crates/x11/**`.
- **ipc**: `ipc/**` (s1: commands, impl, s1, unix; s2: impl, s2, unix), the event lines of section 6.
- **ctl-start**: `crates/ctl/**` (the hyperctl client: main, strings, helpers),
  `crates/start/**` (main, core, helpers; a termination test written in Rust).
- **nested-backend**: `crates/backend/src/backend/wayland.rs` (the nested Wayland backend),
  the Wayland branch of `crates/backend/src/backend/backend.rs`, the tests that pinned the refusal before the
  backend existed (`crates/backend/tests/{backend_core,null,headless,simple_window}.rs`, now covering the nested
  backend), `crates/backend/Cargo.toml` (adds
  hypertk-wayland-client and hypertk-protocols).
- **pipewire-stream**: `crates/pipewire-stream/**`.
- **portal**: `crates/portal/**` (the portal's sources, the picker's data protocol, its `.portal` file and
  service file as data).
- **hyperde-session**: `crates/hyperde/src/{session,config.rs,hyperwm.rs,bin/hyperde.rs}`, `crates/hyperde/data/**`
  (the session's default configuration (Lua files since fleet 4), desktop entry, D-Bus service files), `crates/hyperde/Cargo.toml`.
- **hyperde-apps**: `crates/hyperde/src/apps/**`, the servers and proxies of `crates/hyperde-dbus/src/{apps,app_state,
  memory_dialog}.rs` with their introspection XML and tests.
- **hyperde-zram**: `crates/hyperde-zram/src/**` and its `src/main.rs` (they were `crates/hyperde/src/zram/**` and
  `crates/hyperde/src/bin/hyperde-zram.rs` until fleet 4), the server and proxy of
  `crates/hyperde-dbus/src/memory.rs` with its XML and tests, the zram service's packaging data in
  `crates/hyperde-zram/data/zram/` (generic defaults only).

## 4. Contracts

The code is the contract; this section says where it is and what it promises. A unit that finds a contract wrong
records it (section 9) and changes only what it owns; a change to another unit's contract goes through that unit.

### 4.1 The renderer (render-core, render-vulkan; every drawing unit uses it)

- `render::renderer` (render-core): `RendererType`, the trait `IRendererImpl` (every overridable
  method of the renderer, each receiving the renderer as `r`; bodies of overridable methods default to the
  `renderer_*_base` functions), `Renderer { backend, context, assets }` with `new(backend)` and `Default`
  (a null backend: the stub renderer earlier fleets' tests install; their methods keep the absent-renderer answers
  until render-core replaces them without breaking those tests), `TempFramebufferScope`, and the methods other units
  call: `begin_full_fake_render`, `begin_render_to_buffer`, `begin_render` (mode, buffer, framebuffer, options, damage
  transaction), `start_render_pass`, `end_render`, `abort_render`, `add_pass_element`, `current_pass`,
  `redirect_pass`, the `draw_*` overloads, `bind_fb`, `bind_temp_fb`, `element_renderer`, `create_texture_argb`,
  `create_texture_lut3d`, `render_text`, `render_text_resource`, `get_drm_format_modifiers`, `get_blur_texture`,
  `get_work_buffer`, `pre_blur_queued(_ctx)`, `set_projection_type(_size)`, `get_box_projection`,
  `project_box_to_target`, `blur_main_framebuffer`, `begin_backdrop_scope`, `end_backdrop_scope`, `blur_framebuffer`,
  `schedule_frame_for_animated_blur`, `pre_blur_for_current_monitor`, `get_cm_settings`, `clear_cm_settings_cache`,
  `get_converted_color`, `work_buffer_image_description`, `make_snapshot_fb_window(_mode)`, `render_fadeouts`,
  `render_window`, `render_workspace_scene`, `render_lockscreen`, `screencopy_denied_texture`,
  `on_renderbuffer_destroy`, `initiate_manual_crash`, `reload_shaders`, `refresh_blur_provider`. The methods that
  existed before the fleet keep their signatures.
- `render::context` (render-core): `RenderContext` (the render data, the pass, the redirected pass, the mode, the
  current buffer and renderbuffer, async buffers, backdrop captures, the colour settings cache, the snapshot and
  capture flags, the swapchain flag, the backend's session state), `RenderDataScope`, `BackendSessionState`.
- `render::types` (render-core): `RenderData` (all of the render data), `RenderModif`/`RenderModifData`, `RenderMode`
  (`Normal`, `FullFake`, `ToBuffer`, `ToBufferReadOnly`), `RenderPassMode`, `RenderOptions`, `RenderResult`,
  `RenderProjectionType`, `DamageTrackingModes`, `asset_paths()` (the data directory from `HYPERWM_DATAROOTDIR` at
  build time).
- `render::element_renderer` (render-vulkan): `IElementRenderer` (one `draw_*` per element kind) and `draw_element`,
  the dispatch by `PassElementType` (`Custom` elements draw the sub-elements their `draw` returns).
- `render::renderbuffer` (render-vulkan): `IRenderbuffer` with `RenderbufferBase`.
- `render::vulkan` (render-vulkan): `VulkanImpl` (`new() -> Result<_, String>`, `vulkan_context`, `begin`,
  `begin_simple`, `end`, `render_rect`, `render_texture`, `render_texture_mesh`, `render_rounded_shadow(_lerp)`,
  `render_inner_glow(_lerp)`, `render_border(_lerp)`, `render_texture_matte`, `render_texture_primitive`,
  `draw_effect`, `clear`, `bind_framebuffer`, `set_viewport`, `blend`, `blend_enabled`, `disable_scissor`, `scissor`,
  `destroy_monitor_resources`, `save_buffer_for_mirror`, `apply_screen_shader`, `render_off_to_main`,
  `get_drm_formats`, `get_drm_format_modifiers`, `init_shaders`, `explicit_sync_supported`, `fp16_supported`),
  `G_VULKAN`, the draw data `RectRenderData`, `TextureRenderData`, `BorderRenderData`, `BlendMode`,
  `SamplerState`, `CmDraw`, and `EffectDraw` (a fragment module and variant, a std140 parameter block as bytes, up to
  four textures, a sampler, optional colour management, box, UV rectangle, colour, blend): the one entry the blur
  providers and effects draw through.
- `render::vk::vk_texture` (render-vulkan): `ExternalImage` and `ExternalImageSync` (queue order or a timeline
  semaphore), `texture_from_external_image` (the shell's images, embed-render) and `texture_image` (a texture's image
  for window textures and capture).
- `render::vk_renderer::VkRenderer` (render-vulkan) implements `IRendererImpl`; there is no texture-from-cairo-surface call
  (text and images arrive as ARGB8888 pixels) and no EGL unsetting.
- Startup (render-core, `compositor.rs` lines of section 6): `G_VULKAN` from `VulkanImpl::new()` (an error
  aborts startup with its message), then `G_RENDERER` from
  `Renderer::new(make_unique(VkRenderer::new()))`; teardown in reverse order.

### 4.2 Shaders and their variants (shaders, render-vulkan)

- One SPIR-V module per fragment shader and compile-time variant; compile-time features are only the colour
  management level (8 levels: plain, `_cm`, `_cm_tm`, `_cm_tm_alt`, `_cm_sdr`, `_cm_tm_sdr`, `_cm_tm_alt_sdr`,
  `_cm_icc`) and `MIRROR`. RGBA, DISCARD, TINT, ROUNDING, BLUR, BLUR_MATTE, BLUR_ALPHA_MASK, BLUR_PROPORTIONAL and
  MOTION_BLUR are runtime flags in the parameter blocks; transfer functions are runtime values in `CmUniforms`
  (`sourceTF`, `targetTF`). `ext.frag` gets no module.
- `render::shader_loader` (render-vulkan; contract complete): `SH_FEAT_*`, `ShaderVariant` (features, source and
  target TF; `normalized(cm_enabled)`), `FragShader` (the 32 shaders in a fixed order), `module_name(frag, variant)`
  (the module paths, section 4.2.1), `all_modules()`, `spirv(name)`, `embedded_modules()`, `TEX_VERTEX_MODULE`
  (`tex.vert`) and `TEX_MESH_VERTEX_MODULE` (`tex_mesh.vert`). The shaders unit writes exactly the modules
  `all_modules()` names (about 81) and no others; a test in render-vulkan checks that every name has a module.
- Pipeline layout (`shaders/glsl/common/layouts.glsl` and its twin `render::vk::shader_layouts`): set 0 =
  `CmUniforms` (binding 0, std140, dynamic offset; hyperwm-vulkan's `cm/CM.glsl`), `iccLut3D` (1), `iccLutSampler`
  (2); set 1 = the draw's parameter block (0, std140, dynamic offset), textures 1 to 4, the main sampler (5), the
  auxiliary sampler (6); push constants `TexPush` (80 bytes: projection as three vec4 columns, colour, UV rectangle)
  for both stages. Blocks: `SurfaceParams` (144 bytes), `QuadParams` (48), `BorderParams` (384), `ShadowParams` (432),
  `GlowParams` (400), `Blur1Params` (32), `Blur2Params` (16), `BlurPrepareParams` (16), `BlurFinishParams` (16),
  `GlassParams` (96), `HazeParams` (32), `AcrylicParams` (96), `RippleParams` (4144; 256 impulses), `WaterStepParams`
  (288; 16 impulses), `WaterFinishParams` (48), `FluidSimParams` (96), `FluidHistoryParams` (48),
  `FluidFinishParams` (112), `GlitchParams` (16). The tests `blocks_follow_std140` and `bytes_are_the_fields` pin
  sizes and offsets; the blocks keep the shaders' uniform names, so shader bodies stay unchanged.
- The finish effects whose shaders read never-set `sourceTF`/`targetTF` get `effectSourceTF` and
  `effectTargetTF` in their blocks; the shaders unit decides their values and records them.
- `#version 450`, `GL_GOOGLE_include_directive` lines are dropped by xtask; naga 30.0.1 limits (no `#include`, no
  implicit conversions in some built-ins) are the shaders unit's to work around.

#### 4.2.1 Module paths

`quad{_mirror}.frag`, `passthru.frag`, `rgbamatte{_mirror}.frag`, `blur/blur1.frag`, `blur/blur2.frag`,
`blur/blurprepare{_cm}.frag`, `blur/blurfinish{_cm}.frag`, `shadow{_cm}{_mirror}.frag`, `inner_glow{_mirror}.frag`,
`surface/surface{cm}{_mirror}.frag`, `border/border{cm}{_mirror}.frag` (`{cm}` one of the 8 levels), `glitch.frag`,
`blur/<effect>finish{_cm}.frag` (acrylic, aurora, drops, fluidjar, frost, glass, haze, heatshimmer, prism, ripple,
water), `blur/waterstep.frag`, `blur/fluidjar{init,step,graph,track,visual,resample,historyresample,trackingresample}.frag`,
`tex.vert`, `tex_mesh.vert`; `module_name` is the authority.

### 4.3 User screen shaders (render-core, render-vulkan)

`decoration:screen_shader` names a GLSL ES 3.00 (or 3.20) fragment shader written against a GLES interface.
HyperWM compiles it at run time, in process, with naga 30.0.1 (the version xtask uses, now also a compositor
dependency), after `render::screen_shader::adapt` maps the interface onto Vulkan: the loose uniforms become one std140
block at set 1 binding 0 in declaration order (unknown ones stay zero, as unset GLES uniforms do), `tex` a texture at
binding 1 and a sampler at binding 5, `#version 300 es`/`320 es` becomes `#version 450`, the vertex module is
`tex.vert` for both. `ScreenShaderUniform` lists the interface (`proj`, `tex`, `fullSize`/`screen_size`/`screenSize`,
`fullSizeUntransformed`, `time`, `wl_output`, every `pointer_*`), `REQUIRE_NO_DAMAGE` the uniforms that warn
while damage tracking is on, `ScreenShaderError` the error overlay's messages. render-vulkan's
`VulkanImpl::apply_screen_shader` builds the pipeline from `CompiledScreenShader` and the final pass fills the
block from `fields`. A shader that fails is reported on the error overlay and the screen is drawn without it.

### 4.4 Pass elements and scenes (pass-scene)

`render::pass::pass_element` (`PassElementType`, `PassElementBase`, `IPassElement` with base defaults);
the data structs of every element are the architect's (complete: `BorderData`, `ClearData`, the framebuffer, pre-blur,
renderer hints, shadow (`ShadowData`), inner glow and texture matte elements are written in full; `TexRenderData`,
`SurfaceRenderData`, `RectData`, `TransformedWindowData`, `BackdropScope`, `RenderPass` have their fields, pass-scene
writes the bodies). `render::scene` holds `IScene`, `MonitorScene` and the scene selection. Custom elements
(`PassElementType::Custom`: the shell's elements, the overview) return sub-elements from `draw`.

### 4.5 Blur (blur)

`render::blur::provider`: `BlurShape`, `BlurContext`, `IBlurProvider` (`type_`, `is_animated`, `requires_live_blur`,
`expand_damage`, `blur`). Providers draw through `VulkanImpl::draw_effect` with the modules of `shader_loader` and
the blocks of `shader_layouts`; `VkRenderer` holds the provider (`blur`) and forwards `blur_framebuffer`,
`refresh_blur_provider`, `expand_blur_damage`, `blur_provider_is_animated`, `blur_provider_requires_live_blur`. The
blur's framebuffers per monitor (`refreshBlurFB`) are the monitor resources' (render-core) and are requested by the
provider.

### 4.6 Decorations, transformers, window effects (decorations, transformers-effects)

The decoration stubs (`BorderDecoration`, `DropShadowDecoration`, `GroupBarDecoration`,
`InnerGlowDecoration`, castable to `dyn IWindowDecoration`) become the real decorations; their drawing adds pass
elements (`BorderData`, `ShadowData`, the inner glow, the group bar's text through `Renderer::render_text`). The
decoration positioner keeps its existing signatures. Transformers draw through `TransformedWindowPassElement` and
`Renderer::redirect_pass`; the shell's window transforms (embed-render) are transformers in the same list.

### 4.7 Screen sharing and its seams (capture, render-core, kiosk)

- `managers::screenshare::screenshare_manager` (capture): `ScreenshareType` (with `name()`, what socket2's
  `screencast` lines print: `monitor`, `window`, `region`, `workspace`), `ScreenshareError`, `ScreenshareResult`,
  `OutputCopyFbState`, `ScreenshareManager` with the queries the output code reads (`on_output_commit`,
  `is_output_being_ssd`, `is_output_ds_blocked`, `output_needs_copy_fb`, `output_copy_fb_state`,
  `needs_workspace_capture_snapshot`; they answer "nobody shares" while no session exists), `G_SCREENSHARE_MANAGER` and `mgr()`
  (set at startup after the renderer, by capture).
- Seams the renderer offers: `begin_render` with `RenderMode::FullFake`/`ToBuffer`/`ToBufferReadOnly` and a buffer or
  framebuffer, `render_window`, `render_workspace_scene` (eSceneMode), `make_snapshot_fb_window(_mode)`,
  `get_or_create_renderbuffer` and `bind_fb`, `screencopy_denied_texture` ("Permission denied to share screen", made
  by overlays' `init_assets`), `end_render` with a done callback; `texture_image` for dmabuf copies.
- The event bus and hyperwm-embed's `Event::Screencast.kind` carry the `ScreenshareType` value (1 to 4).
- Kiosk outputs are not offered: capture asks `kiosk::kiosk_manager::output_capturable`.

### 4.8 The embedded shell's drawing (embed-render, render-core)

- Hooks render-core calls (`embed::render`): `begin_output_frame` (calls `Shell::render` with a `FrameContext`, takes
  its images and scene, says whether damage follows), `add_shell_layer(ctx, monitor, SceneLayer)` at the places
  hyperwm-embed's `scene` documentation orders (Desktop under windows and layer surfaces; Panel over tiled and floating
  windows and `top` surfaces, under fullscreen; Raised over every window, under `overlay` surfaces; Overlay over
  everything but the cursor; while locked only the lock screen's elements), `shell_draws_wallpaper` (the output's own
  background is left out then), `end_output_frame`. Until embed-render writes them they answer "no shell drawn".
- The shell's frame requests survive the frame's commit. `RenderOutcome::needs_frame` arrives inside
  `begin_output_frame`, and `Host::schedule_frame` may be called at any time, during a frame among them. Both schedule a
  frame of the output (an idle output gets its frame event), but the needs-frame flag that scheduling sets is cleared
  by the commit of the frame that is running, and the monitor's pending frame is set only from the start of the render
  pass on, after `begin_output_frame`. So `embed::render` also keeps a per-output "frame wanted" request:
  `needs_frame` and `Host::schedule_frame` set it, and `begin_output_frame` clears it before anything else (before its
  early returns, so a hidden output or a shell without a scene cannot keep it set) and again right before it calls the
  shell (a request made from the events it delivers first, released images among them, is answered by that render, not
  by an extra frame). The renderer's gate lets a frame through while `embed::render::shell_wants_frame` says so, even
  with no damage and no needs-frame flag. Every backend delivers the next frame event after a committed frame (DRM: the
  page flip; nested Wayland: the `wl_surface.frame` callback; headless: the timer that scheduling armed), so the shell
  is called once per frame for as long as it asks, and frames stop when it stops asking (the frame whose render asks
  for nothing more has nothing to draw and commits nothing, so no further frame event follows).
- Images (`embed::textures`) become textures through `texture_from_external_image`; watched window textures are read
  with `texture_image`; `Event::WindowTextureUpdated` and `Event::ImageReleased` follow the GPU.
- Window transforms and effects (`embed::transforms`) use the transformers' list and the window effects controller.
- The isolation lines of `embed/registration.rs` (drop elements and images, wait for the shared queue, then drop the
  shell) are embed-render's; the lock-dead screen line is overlays'.
- Contract 1.5's `Host::watch_fd`, `update_fd_watch`, `unwatch_fd`, `add_timer`, `remove_timer` are implemented in
  `embed::event_loop` and `embed::host` on the compositor's event loop; callbacks run under the isolation's
  `catch_unwind` and go with the shell object.


The shell's Panel layer and its input follow one predicate,
`crate::render::renderer::shell_panel_covered(monitor)` (round r3): an exclusive
fullscreen window (the mode `Fullscreen`) in reach on the output's open special
workspace or its active one covers the Panel layer; a maximized window does
not (it keeps out of the reserved areas, as with `top` layer surfaces), and
neither does a fullscreen window under the desktop for home or in the
background. The renderer leaves the Panel layer out exactly then, and the
unified mouse move lets a Panel element take the pointer exactly otherwise
(`crate::home::hidden_state::monitor_has_reachable_exclusive_fullscreen`, which
the input manager's and the input layer's fullscreen branches use too).

### 4.9 The overview's drawing (overview-render)

`render/pass/overview_pass_element.rs`: a Custom element that turns `overview::render::scene_for` (in the work area,
over the wallpaper as `background_policy` says) and `card_for` (above the overlay layer) into texture, rectangle,
shadow and border elements; thumbnails are the windows' own textures; text through hypertk-text, icons through
hypertk-image, cached per output. render-core adds it where the workspace would be drawn and calls
`overview::render::send_frame_callbacks` where it sends frame events. While locked, the lock screen comes first
(docs/OVERVIEW.md section 12).

### 4.10 Hidden windows and the background switch (hidden-windows, render-core, embed-render, ipc, hyperde-apps)

- `home::hidden_state`: `HiddenReasons { home, background }`, `hidden_reasons`, `window_hidden`,
  `window_in_background`. Hidden windows are skipped in drawing, damage and frame callbacks; hidden-windows fills
  `WindowInfo::background` from `window_in_background` in `embed/model.rs` (section 3 names the same owner).
- The switch: HyperDE sets the background state at run time, never through a settings file, with the socket1 request
  **`background on`** / **`background off`** (`background` alone answers `on` or `off`), and freezes or thaws a
  client's optional events with **`backgroundfreeze <pid> 1|0`**. `home::background::{background_enabled,
  set_background_enabled}` hold it (off in standalone HyperWM and after a restart until HyperDE sets it again).
  Only a peer that is the compositor's process or one of its ancestors (HyperDE started it) may switch or freeze
  (`home::background::may_switch`); any other peer may read the state.
- Events on socket2: **`backgroundwindow>>ADDRESS,ENTERED,PID,FREEZABLE,APPID`** (ADDRESS in hex as in `openwindow`,
  ENTERED and FREEZABLE `1` or `0`; `background_window_event_data` formats it) when a window enters or leaves the
  background, and **`backgroundthaw>>PID`** when HyperWM needs a frozen client thawed (an activation or a start request
  for it).
- HyperDE gets window pids from `j/clients` after `openwindow`. HyperWM's `exec` and `execr` call HyperDE's
  `org.hyperde.Apps.LaunchCommand` (`home::launch::LAUNCH_DESTINATION`) while HyperDE owns its bus name and spawn
  directly otherwise.
- The `home` dispatcher, the Home outcome, `windowsOut`/`windowsIn` on the live windows and `Event::Home` follow
  docs/HOME.md (proposed defaults, the owner's open points stay open).

### 4.11 Kiosk separation points (kiosk and the units that leave kiosk outputs out)

`kiosk::kiosk_manager`: `is_kiosk_output`, `is_kiosk_window`, `kiosk_output_of_client`, `client_sees_output`,
`output_capturable` (without a kiosk output every client sees every output). Who calls them: capture (capture
sources), ipc (`monitors` lists a kiosk output with `"kiosk": true`; `clients` leaves the kiosk window out),
embed-render (`Host::outputs`, `Event::OutputAdded`, the windows), overview-render (the overview's model leaves them
out), render-core (nothing of the desktop is drawn there). The kiosk unit writes the call sites in code no unit of this
fleet owns: the global filter (`compositor.rs`'s `filter_globals`), focus, the cursor's layout, `focusmonitor` and
the move dispatchers, dragging, foreign-toplevel (ext and wlr), workspace assignment, the window policy
(`kiosk::policy`). The IPC request `kiosk` (`kiosk::ipc::kiosk_request`, registered by ipc) and the subcommands
`hyperwm kiosk run|stop|list` (`kiosk::ipc::kiosk_command`).

### 4.12 IPC (ipc; kiosk and hidden-windows register commands)

- `ipc::s1::s1` (types and registration written by the architect): `OutputFormat`, `CommandMatch`, `ReplyMode`,
  `Request`, `ResponseResult`, `Response` (`text`, `text_with_mode`, `promise`), `Command { name, match_, handler }`,
  `CommandHandler`, `IImplementation`, `Socket1` with **`register_command(Command) -> Sp<Command>`** and
  **`unregister_command(&Sp<Command>)`** (working), `dispatch`, `invoke`, `version`, `system_info`, `sock()`.
- `ipc::s1::commands::register_builtin_commands` registers the 38 standard requests and HyperWM's `kiosk`,
  `background`, `backgroundfreeze`; requests that need a scripting runtime (`eval`, `plugin`, `repl`) answer that none
  is present; `dispatch` takes HyperWM's classic syntax (docs/SKELETON.md).
- `ipc::s2::s2::Socket2::post_event(Event)` keeps its signature; delivery, the 64-event queue, truncation to 1,024
  bytes and newline replacement are fixed. Event names and formats are the 41 standard events plus HyperWM's
  `bottomswipe` (patch 0004), `backgroundwindow` and `backgroundthaw`.
- Socket paths and instance discovery: `$XDG_RUNTIME_DIR/hyperwm/<signature>/.socket.sock`,
  `.socket2.sock`, `hyperwm.lock`; `version` prints HyperWM's version (0.0.1).
- As built (unit ipc): `Socket1::create()` and `Socket2::create()` make the sockets (`compositor.rs` sets them in the
  Late and Priority stages; `Socket1::new()` is the socket without its transport, for tests); `dispatch NAME ARGUMENT`
  runs the dispatcher registry and replies `ok` or the dispatcher's error; `eval` and `repl` replied that scripting is not supported (since Acceptance part 2 they run Lua, docs/SCRIPTING.md); `plugin` answers as an empty plugin system; `monitors` lists a kiosk output
  with `"kiosk": true` (`kiosk: true` in the text), `clients` leaves a kiosk window out. The overview's dev functions
  are the request `overviewdev key|drag|hold|add|state ...`, registered only when `HYPERWM_OVERVIEW_DEV` is set.
  `ipc::s2::s2::format_event` is the line's formatter (bytes: the 1,024 byte cut can split a UTF-8 sequence).

### 4.13 hyperctl and start-hyperwm (ctl-start)

`hyperwm-ctl` is a library (`request`, batch, instance discovery, follow mode, rolling log, exit codes 1 to 8)
plus the binary `hyperctl`, so HyperDE talks to socket1 and socket2 through the same code. Interactive line
reading uses hyperwm-lineedit; a scripting `repl` is refused. `hyperwm-start` is the watchdog library plus `start-hyperwm`; its
termination test is a Rust test that runs a fake compositor binary in a private runtime directory.

### 4.14 (removed)

The wire library and the scanner's wire mode were removed after this fleet; nothing used them.

### 4.15 The nested Wayland backend (nested-backend)

`crates/backend/src/backend/wayland.rs`: CWaylandBackend, CWaylandOutput, CWaylandKeyboard, CWaylandPointer,
CWaylandBuffer on hypertk-wayland-client and hypertk-protocols' client bindings (no libwayland-client, no wayland-*
crates). `Backend::start` creates it for `BackendType::Wayland` instead of refusing; the compositor's backend list
already has the Wayland fallback. Buffers are dmabufs from the backend's allocator, imported by the host compositor
through linux-dmabuf; frame callbacks drive the frame scheduler. Tests run against an in-process Wayland host (the
compositor itself on a private socket or hyperwm-test-client), never the user's compositor.

### 4.16 The portal and its stream (portal, pipewire-stream)

- The stream API (`crates/pipewire-stream/src/lib.rs`, written by the architect): `VideoStream::connect(core,
  StreamParams, StreamEvents)`, `node_id`, `serial`, `state`, `update_formats`, `dequeue_buffer`, `queue_buffer(id,
  &FrameMeta)`, `disconnect`; `VideoFormat` (DRM format, SPA format, modifiers, `dont_fixate`: one modifier offered
  as build_format's enumeration rather than fixed), `StreamParams`, `NegotiatedFormat`,
  `BufferPlane`, `BufferMemory` (memfd or dmabuf), `StreamBuffer`, `DamageRect`, `FrameMeta` (pts, sequence,
  corrupted, transform, damage), `StreamState`, `StreamEvents` with `StateChangedFn`, `FormatChangedFn`,
  `AddBufferFn`, `RemoveBufferFn`. The caller allocates buffers (dmabuf through hyperwm-vulkan's exportable images, or
  memfd) and drives frames (the stream is the driver).
- The portal: D-Bus through zbus (ScreenCast, Screenshot, GlobalShortcuts, InputCapture, `org.freedesktop.impl.portal.*`),
  capture through HyperWM's protocols (ext-image-copy-capture with the output, toplevel and
  workspace image capture sources, hyperwm-toplevel-export, hyperwm-toplevel-mapping, hyperwm-global-shortcuts,
  hyperwm-input-capture, ext-workspace). Protocols hypertk-protocols does not vendor are generated in
  `crates/portal/build.rs` with hyperwm-scanner's client mode from `crates/protocols/protocols`. The picker is a
  configurable program (default `hyperwm-share-picker`) whose `[SELECTION]...` output is parsed by the portal;
  restore tokens follow the portal's own format.

### 4.17 HyperDE (hyperde-session, hyperde-apps, hyperde-zram)

- Two modes: HyperDE with hyper-shell as its required component (the shell is in the compositor's process; a
  compositor crash restarts the session's compositor, the services keep running), and standalone HyperWM (no shell).
- `session` (hyperde-session): supervision translated from HyperDE's script (the `Service` state machine, restart
  policy, `ctl` over its Unix socket, logs, exit codes), the environment (`report-env` from HyperWM's child
  environment, then `dbus-update-activation-environment`'s job without systemd), portals, the accessibility bus, XDG
  autostart, logind's power actions, `org.hyperde.SessionManager` with the inhibitors and the compatibility
  interfaces, the end-session dialog, the settings (`hyperde.lua`, docs/CONFIG.md) and the packaged defaults (`crates/hyperde/data/defaults`; machine-specific
  values never go there). `session::BUS_NAME` is the bus name HyperDE owns.
- `hyperwm` (hyperde-session): HyperWM's sockets as HyperDE uses them, through hyperwm-ctl (requests `j/clients`,
  `background on|off`, `backgroundfreeze`; events `openwindow`, `closewindow`, `backgroundwindow`, `backgroundthaw`).
- `apps` (hyperde-apps): `org.hyperde.Apps` (`AppsHandler`), `org.hyperde.AppState` (`AppStateHandler`), the memory
  dialog proxy (`MemoryDialogHandler` is served by the shell), cgroups, napping, reclaim, protection, the stop policy,
  the state store, the freezer.
- `zram` (hyperde-zram; the crate `crates/hyperde-zram` since fleet 4, `hyperde::zram` re-exports it): the privileged service binary `hyperde-zram` with `org.hyperde.Memory1` on the system bus
  (`MemoryHandler`, polkit action `org.hyperde.memory.configure`), the session's side (the background switch: zram up
  → `background on`; zram missing → a notification and no background state).
- **Power-off and logout sequence** (docs/BACKGROUND.md section 3.3): hyperde-session calls
  `Apps::begin_session_end(grace)` (thaw frozen apps, close requests through HyperWM, kill at once the HyperTK apps
  that report no unsaved changes), waits while `EndProgress::remaining` falls, then `Apps::terminate_remaining(grace)`
  (SIGTERM, then SIGKILL through `cgroup.kill`), then stops its services in reverse order and the compositor last.
  `crates/hyperde/src/apps/mod.rs` holds `Apps`, `EndProgress` and both calls.

### 4.18 Xwayland (xwayland)

`xwayland::xwayland` keeps the stub items others call (`G_XWAYLAND`, `XWayland::server`, `set_cursor`); the unit moves
`XWaylandServer` to `xwayland::server` and `X11DataDevice`/`X11DataOffer` from `protocols::types::data_device` to
`xwayland::dnd`, re-exporting them at the old paths. `xwayland::xwm::XConnection` is x11rb's `RustConnection` over the
WM socketpair. The Xwayland binary comes from `PATH`; the XWM tests run against hyperwm-x11's in-process fake X server
(`crates/x11/src/fake_server.rs`) on a socketpair, and the tests that start the real Xwayland binary do so inside a
private user and mount namespace with its sockets and lock files under the target directory, never on the user's X
display, and skip where the namespaces or the binary are missing.

### 4.19 Overlays (overlays)

The debug overlay, the error overlay, the notification overlay's drawing (the list exists), the background, assets (`resolve_asset_path` in `render::types::asset_paths()`), the missing-asset texture, text
(`TextResourceData` with its defaults, rendered by hypertk-text), the lock-dead screen
(`render_session_lock_missing`, also when the shell is gone while locked) and `RendererAssets`.
`G_ASYNC_RESOURCE_GATHERER` is created and reset in `compositor.rs` (overlays' lines).

## 5. Contract 1.5, hyperwm-vulkan and hyperde-dbus additions

### 5.1 hyperwm-embed 1.5 (done by the architect)

`WindowInfo::background`; the module `event_loop` (`FdInterest`, `FdReadiness`, `FdCallback`, `TimerCallback`); the
ids `FdWatchId`, `TimerId`; defaulted host methods `watch_fd`, `update_fd_watch`, `unwatch_fd`, `add_timer`,
`remove_timer`; the corrected documentation of `Event::Screencast::kind` (eScreenshareType 1 to 4).
`CONTRACT_VERSION` is 1.5; the contract test's "newer" version is 1.6 and `contract_1_5_additions` pins the additions.
Implementations: embed-render (host side). Further additions only through the architect of a later fleet.

### 5.2 hyperwm-vulkan (additions only; written by render-vulkan)

Mip levels on images and views (also HyperTK's gap G1), the formats the renderer needs beyond today's table (RGBA16F
framebuffers, RGBA16UI and depth-stencil attachments with raw `vk::Format`), images with several colour attachments
(the fluid simulation's MRT), partial read-back with format conversion (screencopy into shm buffers), a barrier
helper to sampled layout, a pipeline, descriptor, sampler and uniform-ring layer for the uniform pipeline layout, 3D
LUT textures (ICC), non-blocking uploads. Existing items keep their signatures; HyperTK's gaps G2 to G5 are not this
fleet's.

### 5.3 hyperde-dbus (additions by the architect; servers, proxies, XML and tests by the owners)

Modules `apps` (`AppEntry`, `AppsHandler`: `launch`, `launch_command`, `running_apps`, `force_stop`,
`memory_candidates`, `background_enabled`), `app_state` (`AppStateHandler`: `register`, `push_state`, `restore`,
`disable_sudden_termination`, `enable_sudden_termination`, `begin_activity`, `end_activity`, `acknowledge_freezing`;
signals StateRequested, Freezing, Thawed), `memory` (`MemoryHandler`: `config`, `set_config`, `stats`,
`protect_processes`, `delegate_cgroup` (round 3: a default-bodied method, answering `NotSupported` for a handler that
predates it; the privileged cgroup delegation of docs/BACKGROUND.md section 7), `active`), `memory_dialog` (`MemoryDialogHandler`: `open`, `close`; signals Chosen, NotNow,
Closed); constants `APPS_PATH`, `APPS_INTERFACE`, `APP_STATE_PATH`, `APP_STATE_INTERFACE`, `MEMORY_BUS_NAME`,
`MEMORY_PATH`, `MEMORY_INTERFACE`, `MEMORY_POLKIT_ACTION`, `MEMORY_DIALOG_PATH`, `MEMORY_DIALOG_INTERFACE`; the
who-serves table. Owners: hyperde-apps (`apps`, `app_state`, `memory_dialog`), hyperde-zram (`memory`).

## 6. FLEET marker assignment

At the hand-over 326 `FLEET(Picture and tools)` lines remained in 102 files (319 in 110 before the architect; 9
resolved, 13 mixed lines split into 29); all are resolved now, so the table is the assignment as it was. Line numbers
are those of the architect's tree and moved as units edited; each line names its part. A
unit removes or rewrites its lines (docs/SKELETON.md section 5) and touches no other unit's line.

| Unit | Lines | Files and line numbers |
|---|---|---|
| render-core | 167 | `animation/animation_manager.rs` 10; `compositor.rs` 987, 1005, 1043, 1045, 1155, 1158, 1291, 1479; `config/dconf/config_manager.rs` 760; `config/shared/actions/config_actions.rs` 16, 215; `config/supplementary/prop_refresher/prop_refresher.rs` 113, 161, 205, 215; `desktop/state/focus_state.rs` 128; `desktop/state/layer_fadeout.rs` 80; `desktop/state/popup_fadeout.rs` 48; `desktop/state/window_fadeout.rs` 75; `desktop/state/window_state.rs` 134; `desktop/view/layer_surface.rs` 11; `desktop/view/popup.rs` 13; `desktop/view/subsurface.rs` 11; `desktop/view/window/window.rs` 15, 18, 3156, 3724; `desktop/view/wl_surface.rs` 337; `embed/model.rs` 381; `event/event_bus.rs` 15; `helpers/system_info.rs` 236; `layout/algorithm/algorithm.rs` 10; `layout/algorithm/tiled/master/master_algorithm.rs` 12; `layout/algorithm/tiled/scrolling/scrolling_fullscreen_handler.rs` 303, 318, 766; `layout/supplementary/drag_controller.rs` 10; `layout/target/window_group_target.rs` 12, 91; `layout/target/window_target.rs` 14, 46; `managers/input/input_manager.rs` 435, 443, 986; `managers/input/input_method_popup.rs` 9, 148, 163; `managers/input/trackpad/gestures/close_gesture.rs` 10, 57; `.../float_gesture.rs` 8; `.../fullscreen_gesture.rs` 8; `.../move_gesture.rs` 8; `.../resize_gesture.rs` 8; `.../special_workspace_gesture.rs` 9, 43; `managers/input/unified_workspace_swipe_gesture.rs` 11, 52; `managers/protocol_manager.rs` 834, 861; `output/monitor.rs` 13, 24, 183, 193, 1201; `output/monitor_frame_scheduler.rs` 9; `output/monitor_resources.rs` 9, 13, 15, 38, 148; `output/output_commit_coordinator.rs` 14; `pointer/pointer_manager.rs` 18, 368, 1172, 1282, 1298, 1352, 1766, 2071; `protocols/alpha_modifier.rs` 12, 115; `protocols/background_effect.rs` 12, 49; `protocols/core/data_device.rs` 18, 1565, 1570; `protocols/ctm_control.rs` 12, 280; `protocols/fifo.rs` 14; `protocols/foreign_toplevel_wlr.rs` 15; `protocols/gamma_control.rs` 13, 42; `protocols/hyperwm_surface.rs` 13, 153; `protocols/input_capture.rs` 13, 76; `protocols/mesa_drm.rs` 12, 40; `protocols/session_lock.rs` 12; `protocols/single_pixel.rs` 11, 81; `protocols/types/dma_buffer.rs` 12, 88; `protocols/types/surface_state.rs` 13, 366; `render/framebuffer.rs` 6; `render/renderer.rs` 58, 67, 72, 96, 105, 132, 150, 156, 161, 197, 267, 273, 286, 298, 309, 670, 681, 693, 843, 845, 859, 870, 872, 886, 901, 917, 927, 936, 943, 956, 967, 974, 990, 996, 1011; `render/texture.rs` 6, 37; `state/monitor_state.rs` 12, 214; `state/workspace/placement_controller.rs` 12, 66; `crates/compositor/tests/dmabuf.rs` 19, 549, 553, 557, 561, 565, 569, 573, 579, 583, 587, 591, 597, 603, 607, 611, 615, 621, 625 |
| render-vulkan | 1 | `render/sync_fd_manager.rs` 6 |
| pass-scene | 1 | `render/scene/scene_selection.rs` 6 |
| blur | 3 | `config/supplementary/prop_refresher/prop_refresher.rs` 118, 125; `render/blur/mod.rs` 1 |
| decorations | 24 | `compositor.rs` 1035, 1223; `config/supplementary/prop_refresher/prop_refresher.rs` 227; `desktop/rule/window_rule/window_rule_applicator.rs` 1071; `desktop/view/group.rs` 10, 11, 507, 683; `desktop/view/window/window.rs` 17; `desktop/view/window/window_presentation.rs` 13, 118, 372, 413; `managers/input/trackpad/gestures/close_gesture.rs` 11, 64; `.../float_gesture.rs` 9; `.../fullscreen_gesture.rs` 9; `render/decorations/decoration_positioner.rs` 6, 29, 34, 63; `render/decorations/i_window_decoration.rs` 6, 25, 70 |
| transformers-effects | 14 | `desktop/view/window/window_effects_controller.rs` 10, 71; `render/transformer/mod.rs` 1; `render/transformer/motion_blur_transformer.rs` 6, 35, 42, 47; `render/transformer/transformer.rs` 6; `render/transformer/transformer_list.rs` 6; `render/transformer/wobble_transformer.rs` 6, 34, 42, 47, 50 |
| overlays | 19 | `compositor.rs` 1040, 1051, 1060, 1122, 1151, 1213, 1216, 1451; `config/shared/monitor/monitor_rule_manager.rs` 316; `debug/overlay.rs` 6; `embed/registration.rs` 422; `error_overlay/mod.rs` 1; `error_overlay/overlay.rs` 6; `notification/notification_overlay.rs` 6, 44, 69, 86, 96; `output/monitor.rs` 25 |
| capture | 14 | `managers/protocol_manager.rs` 167, 189, 780, 781, 782, 783; `output/monitor.rs` 23, 3415, 4339; `output/monitor_resources.rs` 16, 252; `output/output_commit_coordinator.rs` 13, 394, 403 |
| embed-render | 12 | `embed/events.rs` 117; `embed/host.rs` 18, 120, 407, 413, 425, 464, 470, 480, 486; `embed/registration.rs` 391, 392 |
| overview-render | 14 | `overview/input.rs` 219; `overview/manager.rs` 19, 392; `overview/mod.rs` 17; `overview/render.rs` 7, 47, 62; `overview/text.rs` 3; `crates/overview/src/scene/build.rs` 19, 266, 361; `crates/overview/src/scene/card.rs` 8; `crates/overview/src/scene/mod.rs` 7, 411 |
| hidden-windows | 1 | `embed/model.rs` 399 |
| xwayland | 30 | `compositor.rs` 1007, 1052, 1210, 1239; `config/dconf/config_manager.rs` 746; `config/shared/actions/config_actions.rs` 17; `desktop/state/focus_state.rs` 77, 85; `desktop/view/window/x11_backend.rs` 8; `managers/protocol_manager.rs` 166, 600; `managers/xwayland_manager.rs` 6, 24, 37; `pointer/cursor/cursor_manager.rs` 598, 611; `protocols/core/data_device.rs` 17, 868, 909, 1336, 1512; `protocols/types/data_device.rs` 12, 32, 37; `protocols/xdg_output.rs` 12, 233; `state/monitor_layout_controller.rs` 10, 133; `xwayland/xwayland.rs` 6, 46 |
| ipc | 26 | `compositor.rs` 1041, 1055, 1134, 1186; `config/dconf/config_manager.rs` 787; `config/shared/actions/config_actions.rs` 18, 204; `desktop/state/focus_state.rs` 66; `desktop/view/group.rs` 12; `desktop/view/layer_surface.rs` 12; `desktop/view/window/window.rs` 16, 389; `ipc/s2/s2.rs` 6, 30; `layout/layout_manager.rs` 10, 126; `managers/input/input_manager.rs` 424; `output/monitor.rs` 172; `protocols/foreign_toplevel_wlr.rs` 14; `protocols/xdg_bell.rs` 9; `state/workspace/placement_controller.rs` 55; `workspace/workspace.rs` 12, 58; `crates/overview/src/dev.rs` 10; `crates/overview/tests/recents_dev.rs` 52, 57 |

Units without lines (shaders, kiosk, ctl-start, nested-backend, pipewire-stream, portal, hyperde-*) work in
their own files. The docs that mention FLEET(Picture and tools) (MAP, SKELETON, DESKTOP, OVERVIEW, ARCHITECTURE) are
updated by integration, not by units.

## 7. Test plan per unit

Every test runs on private resources: a private `XDG_RUNTIME_DIR`, `HOME` and config directories under the test's own
temporary directory, private sockets, a private dbus-daemon where D-Bus is needed, lavapipe for Vulkan (the existing
`HYPERWM_TEST_VK_ICD` policy), the drm-mock device, a fake X server in the process (and the real Xwayland only in a
private namespace) and fake pickers for the portal. Never the user's
session, buses, PipeWire, X display, DRM nodes, `/dev/uinput`, dconf, `$TMPDIR` or `/tmp`; no `pkill`, `killall`,
`pgrep`. The test counts are those of the test targets.

| Unit | Test targets | Tests |
|---|---|---|
| render-core | `render_core.rs`; the 18 ignored cases of `crates/compositor/tests/dmabuf.rs` un-ignored; the surface buffer use, window render presentation, scene resources and render context tests; the monitor zoom and work buffer pool tests stay green | `render_core.rs`: damage and scheduling, snapshots, frame callbacks skip hidden windows, the screen-shader adapter on sample shaders (one per uniform), startup and teardown with the headless backend |
| render-vulkan | `render_vulkan.rs` | `render_vulkan.rs` (harness = false, lavapipe): every `shader_loader::all_modules()` name has a module and builds a pipeline; primitives render known pixels (rect, rounded rect, border, shadow, texture, matte, clear) read back; external images; renderbuffers on drm-mock dmabufs |
| shaders | `xtask shaders --check` | `xtask shaders --check`; render-vulkan's pipeline test; the CM levels match hyperwm-vulkan's `cm_check` reference values |
| pass-scene | the pass-scene targets (backdrop scope, texture pass element, scene selection, monitor scene, popup render eligibility) | pass simplification and opaque regions |
| blur | the blur targets (animation clock, damage, material access, UV); the blur variants test stays green | each provider renders on lavapipe without validation errors |
| decorations | the decoration targets | border size and extents, the positioner's layout of several decorations, group bar geometry (21 px offset) |
| transformers-effects | the transformer list target | wobble and motion blur state machines |
| overlays | the overlay targets | text texture sizes, missing-asset fallback, error overlay height and dismissal, notification layout, the lock-dead screen drawn while locked without a shell |
| capture | the capture targets (capture privacy, workspace capture fadeout, session and source) | screencopy and image-copy-capture against hyperwm-test-client with shm and drm-mock dmabufs; kiosk outputs not offered; the `screencast` events |
| embed-render | `embed_render.rs` | a test shell (as the existing embed tests use) registers, draws on every layer, panics and is restarted with its elements, images and watches dropped; fd watches and timers fire and go with the shell |
| overview-render | `overview_render.rs` | the scene becomes the expected sub-elements; cache invalidation; locked session |
| hidden-windows | `hidden_windows_protocols.rs`, the home targets | the `home` dispatcher and states, hidden windows not drawn and suspended, `background on/off`, `backgroundfreeze`, the socket2 lines, `WindowInfo::background`, `exec` through a fake `org.hyperde.Apps` on a private bus |
| kiosk | the kiosk targets | the global filter, the window policy, `monitors`/`clients` output, `kiosk run/stop/list` on a private runtime directory |
| xwayland | the Xwayland targets | XWM against a fake X server on a socketpair (x11rb's protocol), selection and DnD conversion tables, xwayland-shell pairing |
| ipc | the IPC targets | request parsing, flags, batch, every request's text and JSON on a headless compositor, socket2 queue overflow and truncation, `register_command`/`unregister_command` |
| ctl-start | the ctl and start targets, including a termination test | hyperctl flags, batch, instance discovery, exit codes against a fake socket1 |
| nested-backend | `simple_window.rs` un-ignored | outputs, buffers, input forwarding against an in-process host |
| pipewire-stream | the stream targets | against a fake PipeWire daemon over a socketpair, played by the test as hypertk-pipewire's protocol tests do (PipeWire 1.6.12's protocol-native layouts): connect, negotiate with modifiers, buffers, metadata, renegotiation |
| portal | the picker data test | D-Bus calls on a private bus with fake HyperWM protocol peers; restore tokens |
| hyperde-session | the HyperDE script's 54 test cases as acceptance criteria | ctl, logs, environment, autostart, inhibitors and the power-off sequence with fake services and a private bus |
| hyperde-apps | the HyperDE apps targets | cgroup operations on a fake cgroup tree, the stop policy, the state store, `org.hyperde.Apps` and `AppState` on a private bus |
| hyperde-zram | the HyperDE zram targets | the zram setup order and resize on a fake sysfs tree, `org.hyperde.Memory1` with a fake polkit authority |

## 8. Rules

### 8.1 Frozen and additions-only crates

- `crates/utils`, `crates/wayland-server`, `crates/scanner`, `crates/xkb`: additive changes only, with the HyperTK
  check before and after (`cargo check --workspace --all-targets --offline --locked` in the HyperTK repository with
  its own target directory).
- `crates/embed`, `crates/vulkan`, `crates/hyperde-dbus`: additions only (section 5).
- HyperTK's repository is read-only for every unit.

### 8.2 Shared files

`compositor.rs`, `lib.rs`, the module lists (`mod.rs` files), `managers/protocol_manager.rs`, `Cargo.toml` files of
crates with several owners (`crates/compositor`, `crates/hyperde`) and the docs: small targeted edits, re-read before
each edit, only the unit's lines. Module lists of a unit's own directory are the unit's.

### 8.3 Dependencies

Only permissive licences; no GPL, LGPL or MPL code; no Smithay, wayland-*, drm, gbm, udev, input, libseat, xcb,
pipewire-rs, libspa or Lua crates. New dependencies only from the local registry, offline. zbus `version = "5",
default-features = false, features = ["async-io", "blocking-api"]`; x11rb 0.14 with default features. A unit adds
what its crate needs (`cargo xtask license-check` must pass); the compositor's three new dependencies are in place.

### 8.4 Version and privacy

Version 0.0.1 everywhere (manifests, `--version`, `version` request). No traces of a machine or its user in the
repository: no home paths, user or host names, personal settings or machine-specific values; HyperDE's and the zram
service's defaults are generic.

## 9. Deviations and decisions recorded

- The renderer is Vulkan only (`RendererType::Vk`); no GLES backend is built.
- The user's screen shader is compiled at run time with naga in the compositor (section 4.3); xtask's naga stays the
  build-time compiler of the committed shaders.
- Shader variants: compile-time modules only for the colour-management level and MIRROR; the rest runtime (4.2).
- The shader layout's Rust twin belongs to the shaders unit with the GLSL (4.2).
- cairo and pango are replaced by hypertk-text and hypertk-image (overlays, decorations' group bar, the overview).
- The background switch is an IPC request, not an embed host method: HyperDE is a separate process (4.10).
- `screencast` events print the share type's name; the embed event carries its value (4.7, 5.1).
- Binary names `hyperctl`, `start-hyperwm`, `xdg-desktop-portal-hyperwm`, `hyperde`, `hyperde-zram` (2.1).
- `VulkanImpl::new` returns `Result` instead of crashing inside the constructor; startup aborts with the message.
- Shaders (unit shaders; sources in `crates/compositor/shaders/glsl`, 81 modules built by `cargo xtask shaders`):
  - Every module is a thin variant wrapper (`#version 450`, the `USE_CM`, `USE_TONEMAP`, `USE_ALT_TONEMAP`,
    `USE_SDR_MOD`, `USE_ICC` and `USE_MIRROR` defines, one `#include`) around a body file named `<program>_frag.glsl`
    (or the plain `.glsl` for helpers); programs with a single variant are the module itself. xtask expands
    `#include` textually and once per shader, whatever the `#if` around it, so a body includes `cm/cm_helpers.glsl`
    first and unconditionally and only `cm/CM.glsl` conditionally.
  - Vertex interface: `tex.vert` generates the unit square's strip from `gl_VertexIndex` (no vertex buffer) and maps
    its texture coordinates onto `TexPush.uvRect` (the renderer pushes `(0, 0, 1, 1)` for default UVs); `tex_mesh.vert`
    takes `vec2 pos` and `vec2 texcoord` at locations 0 and 1 (a triangle list). Both write `v_texcoord` (location 0)
    and `v_color` (location 1). `tex320.vert` and `ext.frag` have no module. The module-to-descriptor table is the
    header of `common/layouts.glsl`; a draw binds a valid descriptor for every binding its module declares (a dummy
    texture for the surface's `blurredBG` and `blurAlphaMatte` when the blur flags are off).
  - The finish effects' `sourceTF` and `targetTF` (never set, so always 0, the linear transfer function: the
    colour management then skips the transfer functions) are `effectSourceTF` and `effectTargetTF`, which the renderer
    sets in the `_cm` modules to the finish pass's `CmUniforms.sourceTF` and `targetTF`, the pair `blur/blurfinish_cm`
    uses; the non-`_cm` modules do not read them.
  - Known shader defects avoided: `surface.frag`'s second `float t` in one scope (the blur composition is one function
    for both colours; the mirror's proportional term uses the mirror colour's own alpha rather than the main
    colour's), `inner_glow`'s `vec4` return type with MIRROR (`vec4[2]`), and USE_ICC with USE_MIRROR
    (`cm/cm_helpers.glsl` of hyperwm-vulkan defines the mirror colour in the ICC branch too: the source in linear
    light encoded as sRGB; the only change in crates/vulkan, compiled out of every module built before it).
  - Blocks are read by their member names (`radius`, `topLeft`, ...); functions keep their parameter lists, so a
    parameter shadows the block member of the same name. `usampler2D`/`sampler2D` parameters are a `utexture2D` or
    `texture2D` (plus a `sampler` where the shader filters).
- HyperDE (hyperde-session): the session's settings are `hyperde.lua` and its defaults are Lua files in the defaults directory (HyperDE mode: the overlay `hyperde/hyperwm.lua` over HyperWM's own `hyperwm.lua`; docs/CONFIG.md). This fleet built them as dconf system databases under the user's own, chosen by
  `DCONF_PROFILE` (`crates/hyperde/data/dconf/`, written by `hyperde compile-defaults`); fleet 4 replaced that. A new
  compositor instance keeps the services running (Wayland clients among them come back by their restart policy); the
  session stops its services in reverse order; the standalone mode runs no shell, autostart, portals start,
  accessibility bus, background apps or zram side. HyperWM's requests go through `hyperwm_ctl::request_at`; in a
  HyperDE session (`HYPERDE_SOCKET` set) the compositor leaves the activation environment to HyperDE.
- Decorations (unit decorations; `crates/compositor/src/render/decorations`):
  - `IWindowDecoration` keeps its data members (the window and the self pointer) in `DecorationBase`, reached through
    `decoration_base()`; `get_positioning_info`, `on_positioning_reply`, `draw`, `get_decoration_type`, `update_window` and
    `damage_entire` are required methods, the rest have default bodies. `DecorationLayer` is public (the
    renderer's `seams::DecorationLayer` re-exports it); the positioner's types (`DecorationPositioningInfo`, the
    `DECORATION_EDGE_*` bits, ...) live in `decoration_positioner.rs`.
  - The positioner keeps its signatures (`on_window_update`, `uncache_decoration`, `get_window_decoration_reserved`,
    `get_window_decoration_extents`, `get_window_decoration_box`, `force_recalc_for`); new are `create` (the
    constructor with its two listeners of the window events), `reposition_deco`, `get_box_with_included_decos` and
    `get_edge_defined_point`, which is also a free function (it reads no state of the positioner, so a decoration can
    ask it while no positioner exists, as in tests of other units).
  - Decorations draw through pass elements (`BorderPassElement`, `ShadowPassElement`, `InnerGlowPassElement`,
    `RectPassElement`, `TexPassElement`). `BorderDecoration::border_data` and `GroupBarDecoration::bar_elements`
    are `draw` split before the pass element is added (so tests read the data the pass receives); the shadow's and the glow's
    `render` is what `VkElementRenderer::draw_shadow` and `draw_inner_glow` call.
  - The group bar's gradients are painted on the CPU (`gradient_pixel` per row: a linear pattern over the
    monitor's height with stops `1 - (i + 1) / (n + 1)`, colours interpolated with alpha not premultiplied, the result
    premultiplied ARGB8888) and uploaded with `Renderer::create_texture_argb`; the titles come from
    `Renderer::render_text`.
- Transformers and window effects (unit transformers-effects; `crates/compositor/src/render/transformer`,
  `desktop/view/window/window_effects_controller.rs`):
  - `IWindowTransformer` is a trait: `transform` is required, every other method has a default body
    (`active()` true, `blocks_direct_scanout()` follows `active()`, `allocates_output_buffer()` true, the
    extents and the source box pass through); the plan types (`WindowTransformBuffer`, `Stage`, `Plan`, `Context`) and
    `pixel_box_for_logical` are in `transformer.rs`, and `element_renderer.rs` uses them (its local copy is gone). The
    interface takes `&self`; state lives behind `Mut`. `pre_window_render` takes `&mut SurfaceRenderData`,
    `amend_transformed_render_data` an `Option<&mut MotionBlurData>` (an absent value is tested).
    The shell's window transforms (`embed::transforms`) implement the same trait and join the same list.
  - The list walks a snapshot of its entries; `empty()` means "no active transformer"; `transformed_extents` and
    `transform_box_for_damage` skip inactive ones; `plan`/`transform` are the two passes (forward for the full boxes,
    backward for the required boxes).
  - The wobble's tick listener is a thread-local slot that also remembers the event bus it listens on (the bus can be
    replaced). `damage_window` is skipped without a renderer, as before startup.
  - The motion blur's 110 ms expiry timer exists only while an event loop manager exists; the manager drops the timer
    with the transformer (it holds timers weakly), so the destructor only disarms it.
  - `transform` of the wobble is `render_texture_mesh` on a work buffer in the Export projection under a
    `FramebufferBindingGuard`; the tests compare its output with a CPU rasterisation of the mesh (`transformer_pixels`),
    including the whole path through `TransformedWindowPassElement` and the motion blur's smear (7 samples, the
    shader's own formula).
- Overlays (unit overlays; `debug/overlay.rs`, `error_overlay/overlay.rs`, `notification/notification_overlay.rs`,
  `render/renderer_assets.rs`, `render/async_resource_gatherer.rs`, `render/text_engine.rs`):
  - No default images (`wall0.png` to `wall2.png`, `lockdead.png`, `lockdead2.png`) are shipped: their authorship
    and terms are not stated in the repository. The default background is the plain `misc:background_color`;
    the background request loads `wall<N>.png` from `<data dir>/hyperwm/` when a distributor or the user put one
    there (a missing one is no failed asset), and the image is placed, scaled down and faded in. The
    lock-dead screens are the compositor's own: an opaque dark backdrop, a message drawn with hypertk-text (four: the
    lock screen is gone, with the way out; the lock is alive but not shown on this output; the session started locked;
    the shell holding the lock is gone) and the tty text at the corner. The asset path lookup is in `<data dir>/hyperwm/`.
  - Text: `render::text_engine` draws text with hypertk-text (fontconfig's fonts, shaping,
    layout, glyph coverage, painted premultiplied into ARGB8888): `render_text` takes pixels and its colour's alpha;
    the text resource (`TextResourceData`) takes points at 96 dpi (4/3 px per point), pango markup (invalid markup is shown
    as it is) and ignores the colour's alpha. The gatherer owns one `TextEngineShared` (fonts loaded on
    its worker thread while nothing asks for them yet) that `render_text` also uses on the calling thread; without a
    gatherer both answer a null texture. Pango's hinted metrics have no counterpart (widths can differ by a pixel).
  - The shell that is gone while it holds the lock (`owner_gone`: restarted after a panic, before it takes the lock
    again) leaves the lock to the compositor: `render_lockscreen` draws the lock-dead screen then
    (`renderer_assets::lock_missing_wanted`, `embed::registration::shell_lock_owner_gone`), and the shell's stop damages
    every output.
  - The overlays' `draw` is `draw_elements` (the pass elements, in order, with the damage and the frame they schedule)
    followed by `ctx.pass.add` of each; the tests collect the elements and draw them with the renderer's draw API, and
    one case ends a frame through the pass. The error overlay's animated variable and listeners are made when its first
    bar is (the configuration queues messages before the animations exist); the notification overlay's listener on the
    focused monitor is installed by `overlay()` when it makes the global.
  - Texture elements draw in the blend state the elements before them left, (`VulkanImpl::end` ends
    with `blend(true)`, so every frame after the first starts blended); the tests set it at the start of a frame.
- The overview's drawing (unit overview-render; `render/pass/overview_pass_element.rs`):
  - The element compiles the scene into draw operations without the GPU (`compile`, tested as plain data), then
    realises them: fills become `RectPassElement`s, text, symbols and icons `TexPassElement`s, and borders, shadows,
    window surfaces (with their UV crop to the window geometry and their dmabuf buffers tracked as `preDrawSurface`
    tracks them) and layers the private leaf `OverviewDrawElement`, which draws in its `draw`.
  - A group whose transform is projective relative to its target (a turned cover) draws into a work buffer in its
    local coordinates, at the density of the projection's largest stretch (clamped to 0.25 to 4, layers at most 4096
    px a side), so that the rounded clip, the border and the shadow are evaluated in the cover's coordinates; the
    layer is drawn with `render_texture_mesh` as a grid fine enough (up to 64 cells a side) that the affine
    interpolation inside each triangle stays within a quarter pixel of the perspective mapping. The shaders are not
    changed: `tex.vert` and `tex_mesh.vert` write `w = 1`.
  - A rounded clip is applied directly where it can be (content inside it; a fill or texture of its own rectangle takes
    its rounding; content crossing only straight edges gets a scissor), else its content is drawn into a layer of the
    clip's rectangle (snapped to whole pixels) composited with its rounding. Square clips are scissors; the scene is
    clipped to its work area.
  - Borders use the border shader's whole logical-pixel widths; shadows are a rounded shadow around the shape
    grown by half the blur, the blur as its range, `decoration:shadow:render_power` as its falloff; rounding power 2.
  - The dimming layer (the content group's first fill of the whole work area) blurs what lies beneath it while
    `decoration:blur:enabled` is on (docs/OVERVIEW.md section 13.2 item 9); the element then needs the live blur.
  - Symbols are Material Symbols Rounded glyphs from the shell's icon font (looked up under the XDG data directories'
    `hyper-shell/fonts/material-symbols/MaterialSymbolsRounded.ttf` with the text font, or a system font of that
    family), else plain shapes on Material's 24-unit grid. Rasters and decoded icons are cached per output and content
    (scene or card) while frames use them; the overview manager's teardown drops them before the renderer goes.
  - The renderer (`render_all_clients_for_workspace`): while the overview shows, the work area keeps the background
    the policy names, neither the bottom layer nor the windows are drawn, and the shell's Panel and Raised layers, the
    top and overlay layers and their popups stay above the scene, as above the windows they replace. While the
    overview's content fades (going home or closing) `background_policy` is `None`: the output is drawn as without the
    overview and the scene goes over the windows. The navigation card is added above the shell's Overlay layer on
    every output frame (also while the overview does not show); the manager damages the card's whole output.
- Blur (unit blur; `render/blur/**`, `render/vk/blur/**`):
  - The blur material's finish binding sets the finish program's uniforms as `FinishUniforms`
    (its `shader_layouts` block as `FinishParams` and its four textures), which the material fills and the dual Kawase
    provider draws through `VulkanImpl::draw_effect`. Every pass draws with the context's `transform_damage` off,
    scissoring without the transform. `create_blur_provider` returns `Up<dyn IBlurProvider>` (every
    provider is a `DualKawaseBlurProvider` with its material; the glass, prism, haze, ... provider classes are
    constructor functions).
  - The fluid jar's graph and tracking buffers are RGBA16 unsigned integer images; hyperwm-vulkan maps their fourcc
    (ABGR16161616) to R16G16B16A16_UNORM, so after `alloc` their colour image becomes R16G16B16A16_UINT. Its
    `supported` flag is whether the device renders R16G16B16A16_SFLOAT and _UINT.
  - Pointer-driven materials (ripple, water) split the impulse call into the pointer lookup and `add_impulse_at(position,
    monitor)`; without an input manager the water's window under the pointer is not looked up. The materials' state
    is shared with their listeners (`Rc`) instead of the listeners capturing the object.
  - `VulkanImpl` gained `stencil_state()` and `cm_supported()` (read-only accessors) for the provider's
    stencil state and colour-management support.
- The embedded shell's drawing (unit embed-render; `embed/render.rs`, `textures.rs`, `transforms.rs`,
  `event_loop.rs`):
  - Each shell element is a Custom pass element (`ShellElementPass`) whose sub-elements are a state scope (blending
    on, as the state surfaces leave behind; the source rectangle as the primary surface's texture
    coordinates with `allowCustomUV`), a texture element (box and clip in monitor pixels, `floor(v * scale + 0.5)` per
    edge as HyperTK's fake host, opacity, `blur` for `blur_behind`) and, after a source rectangle, a scope resetting the
    coordinates. Its live and precomputed blur follow CTexPassElement with no layer surface or window owning it. Each
    layer is added once per output frame (render_lockscreen and the workspace path may both ask while locked).
  - `begin_output_frame` adds the damage of what changed (elements that appeared, went, moved or changed, and the
    damaged parts of the elements showing a changed image, one pixel wider) and returns true only when a shell went
    during its call; `Host::commit_scene` damages the same way.
  - The frame clock: a frame the shell was called for is committed when the output's commit signal fires during it
    (or the commit coordinator holds an asynchronous commit at its end) and gets the output's next present event
    (presented or discarded); a frame that reaches no commit is reported discarded at its end. The predicted
    presentation is the next vblank after the call on the grid of the last presentation, else one refresh from now.
  - Images follow the release rule of HyperTK's fake host: at the end of a frame an id is released when a newer image
    replaced it or no element of any output shows it; the release waits for a fence of an empty submission on the
    shared queue (vkQueueSubmit2's fence covers every earlier submission), polled at frame boundaries and by a 1 ms
    timer while any is in flight. A shell object that goes loses its images without events, after
    `VulkanImpl::finish` and the device's wait for idle.
  - Notifications reach the shell when an output frame begins (every notification of the overlay not handed over
    yet); `embed::render::forward_new_notifications` is also callable by the overlay when it adds one, and
    `shell_shows_notifications` tells it to stay off.
  - A window texture is the main surface's texture; its generation counts the buffers committed since the shell first
    asked; announcements wait for the event loop's idle point and flush the renderer first (`ImageSync::QueueOrder`).
  - A window transform is a transformer (priority 50, between wobble and motion blur) drawing the window into its
    output buffer moved, scaled around its centre, with its opacity and its clip (global, moved into the box's space by
    the box's offset from the window's global box).
  - Window effects are offered from the event bus: Map on `window.openLate` (after the open animations started),
    Fullscreen/Unfullscreen and Maximize/Unmaximize on `window.fullscreen` (by the change of the internal mode),
    Minimize/Unminimize on `window.minimize`, WorkspaceSwitch on `workspace.active` (the output's previous workspace
    to the new one, special workspaces excluded). Taking one warps the animated variables involved to their goals.
    Unmap is offered on `window.close` (after `Event::WindowClosed`, before the window's fadeout is made). Taken, the
    fadeout made next is held (`WindowFadeout::hold`: its geometry and opacity stay where they are and it is not done),
    the shell's transforms of that window id go to the fadeout (drawn moved and scaled around the window's centre,
    with the transform's opacity and its clip as the snapshot draw's clip box), and `finish_effect` (or the shell
    going) releases it: the snapshot is done at once and goes with the next cleanup.
  - Descriptor watches are wl_event_loop fd sources (level-triggered; the interest maps bit for bit onto the loop's
    mask); timers are the event loop manager's timers on the monotonic clock. A callback that would run during
    another call into the shell is skipped (watches) or retried on the next iteration (timers).
- Hidden windows (unit hidden-windows; `home/`, docs/HOME.md, docs/BACKGROUND.md):
  - A window has two reasons, home and background, set when the decision is made. From then on it takes no input:
    the new input block `FocusBlockReasons::FOCUS_BLOCK_HIDDEN` makes the hit tester, cycling, directional focus,
    focus that follows the mouse and the renderer's frame events skip it and clears the desktop focus when it had it.
    `window_hidden` (not drawn, no frame callbacks, suspended) turns true only once the window close animation that
    carries it under the desktop has ended, so that the renderer draws that animation; the window's `Fade` opacity
    stays 0 from then on. `window_out_of_reach` is the input side. While the overview is open on its output, a window
    hidden for home alone is shown live (not hidden, input block lifted, opacity 1 for the covers).
  - Focus requests for a window out of reach (`hidden_state::focus_allowed`, called first in `fullWindowFocus` and
    `rawWindowFocus`): the reasons keybind, focuswindow, desktop-state change (activation), switch-to-window and new
    window bring it back (home ends on its output, it leaves the background); every other reason is refused.
  - Transitions end when the windows' position, size and opacity animations stop or at a deadline (the longest of
    the animations' speeds, 1.5 s for springs, plus 150 ms), polled every 16 ms on the event loop. An end at once (a
    workspace switch, a special workspace opened, the overview closed with a launch) sends `Leaving` and `Left`
    together. Ending home by the dispatcher or the Home outcome gives the desktop focus back to the workspace's last
    focused window.
  - The overview's hand-over: `Shared::home_hand_over` (set by the compositor's manager) makes `go_home` leave the
    anchor row's cover boxes in `Shared::home_from` and hide at once; the glue hands them to the home manager with the
    Home outcome. `MonitorInfo::home` keeps a swipe from home from bringing flights in.
  - The background: the overview glue's `Action::CloseWindow` (close button, Clear all, dismissing, Delete) calls
    `background::send_to_background` first and closes only when the switch is off or the window is a kiosk program's.
    A window in the background leaves its group and its layout space, and its fullscreen mode is dropped and restored
    when it comes back.
  - Freezing: a frozen client's buffer limit is 8 MiB (the compositor's default 1 MiB); the queue watch runs every
    250 ms and posts one `backgroundthaw` once a queue passes 4 MiB; configures are held back in
    `WindowTarget::send_window_size` and sent when thawed; a client bound to a global of
    `background::BROADCAST_INTERFACES` is not freezable. hyperwm-wayland-server gained `Client::queued_output_size`
    (additive; HyperTK check before and after).
  - `exec` asks HyperDE only from a running compositor (`Compositor::initialized`) with `HYPERDE_SOCKET` set (tests
    point it at a private bus with `home::launch::set_bus_address`), checks `NameHasOwner` first (no D-Bus
    activation), waits at most 2 s, and passes the child's environment as `environment`; a command spawned by the
    executor itself resets a negative `oom_score_adj` to 0.
- Capture (unit capture; `managers/screenshare/**` and the four capture protocols):
  - `Screenshare::mgr()` is `G_SCREENSHARE_MANAGER`, set right after the renderer at startup and reset right before
    it at teardown; the output code reaches it with `try_pin` (absent in tests of other units).
  - Defects fixed, each with a comment: no format 0 and no duplicates in a session's formats (an
    ARGB8888 output would otherwise offer format 0 first and fail every screencopy and toplevel export frame); the
    500 ms stop timer goes with its session; managed sessions stop when their client is destroyed; `capture_toplevel`
    with an unknown handle (or the kiosk window) creates the frame and answers `failed` instead of creating no object;
    a failing cursor copy sends `failed` once; the cursor session's commit listener does not keep the monitor alive;
    the image-copy-capture protocol is reset with the protocol manager; a managed region session is found by the logical
    box the client asked for (comparing it with the pixel box would make, at a scale other than 1, every
    `capture_output_region` frame made a new session that lived until its client went).
  - Behaviour kept, noted: the ready timestamp is taken at the output commit, not the page flip; the region
    of `capture_output_region` is not clipped; damage is always the full buffer; `create_pointer_cursor_session` with
    the cursor position denied creates no object.
  - Kiosk outputs (docs/KIOSK.md section 3): screencopy, the output image capture source and a frame whose source
    sits on a kiosk output treat it as an output without a monitor (a protocol error at creation, `failed` for a
    frame); the toplevel export treats the kiosk window as an unknown handle; a frame shared before its output
    became a kiosk output fails at the copy instead of being copied.
  - Without linux-dmabuf (no renderer formats) image-copy-capture sends shm constraints only.
- Portal and stream (units portal and pipewire-stream), defects fixed, each with a comment: a
  failed screencopy or toplevel export frame is dropped and the next one queued (keeping it would freeze the stream
  for good) until ten fail in a row; a closed ScreenCast session leaves the portal's list (a later `Start` on its
  handle is refused instead of sharing again); `build_format`'s modifiers stay an enumeration PipeWire leaves to the
  portal also when there is only one (`VideoFormat::dont_fixate`), so that the allocation probe and its memfd fallback
  run.
- Renderer review (unit review-renderer):
  - An external image (the shell's, `ExternalImageSync::QueueOrder`) gets an image barrier (its fixed layout on both
    sides, `ALL_COMMANDS` and memory writes first) at its first sample in each recording, as hyperwm-embed's
    `ImageSync::QueueOrder` promises: submission order alone orders no memory access.
  - An output buffer's render pass that begins again in the same recording (a draw between sampled an image that needed
    a barrier) is ordered after the previous one by a barrier, as owned attachments already were.
  - `ShellImage::premultiplied` false is honoured: the texture is marked straight-alpha and `surface.frag` premultiplies
    it after sampling (`SURFACE_STRAIGHT_ALPHA`, bit 10 of `SurfaceParams.flags`).
  - The shell's layers sit where hyperwm-embed's scene order and the input side put them: Desktop over the compositor's
    background and under the clients' `background` surfaces, Panel over the `top` surfaces (also over the special
    workspace's and the pinned windows, and in the overview). While the overview shows with the shell's wallpaper as the
    work area's background, the clients' `background` surfaces are not drawn there (docs/OVERVIEW.md section 13.1 item 1).
  - Without sync_file export `endRender` waits for the GPU on every device (no Vulkan driver syncs imported dmabufs
    implicitly; `opengl:nvidia_anti_flicker` does not apply).
  - A gradient of more than ten colours is drawn with its first ten (the block's `vec4 gradient[10]`).
  - With `HYPERWM_RENDER_NO_MODIFIERS` a format is advertised (LINEAR only) when the device imports its LINEAR layout,
    not every format of the table.
- Tools review (unit review-tools), Xwayland selections, each with a comment in `xwayland/xwm.rs`:
  - An INCR chunk from an X owner is read without deleting its property and `_WL_SELECTION` is deleted only after the
    chunk was written to the Wayland client in full (ICCCM 2.7.2); deleting it at once would lose the rest of a chunk larger than the
    pipe when the owner sent the next one.
  - An incremental transfer is read only on its chunk's own `PropertyNotify NEW_VALUE` (reading it on `SelectionNotify` could consume the next chunk and end the transfer early).
  - An outgoing INCR transfer (Wayland to X, HyperWM's addition) ends with its requestor window.
  - Kept as is, for the owner to decide: a Wayland primary selection offered to X lists only `TIMESTAMP` and `TARGETS`;
    two concurrent INCR transfers may serve the wrong pipe; the nested backend ignores `wl_keyboard.leave`.
- Session and security review (unit review-session-security):
  - Kiosk: a kiosk program's layer surfaces get keyboard interactivity `NONE` and its `xdg_popup.grab` is denied;
    `kiosk_exec`'s group is signalled through the leader's pidfd (`PIDFD_SIGNAL_PROCESS_GROUP`); every window of a
    process with a kiosk window stays out of the background (docs/KIOSK.md section 7).
  - Hidden windows: a hidden window's popup grab is denied (`hidden_state::refuses_popup_grab`); no focus request
    brings a hidden window back while the session is locked; `background on|off` and `backgroundfreeze` are accepted
    only from the compositor's own process or an ancestor (4.10).
  - HyperDE: AppState registrations link only to the app whose main process or window process made them; signals to
    apps without cgroups go through pidfd-backed handles bound to their main process; an inhibitor of a caller that
    left the bus during its `Inhibit` is refused; at power off a HyperTK app running other programs gets close requests
    instead of `cgroup.kill`; saved states are private (0700 and 0600); `restore_oom` writes only to the app's current
    processes; background events of Xwayland windows adopt nothing; `DelegateCgroup` moves and verifies the caller
    before it gives the cgroup away.
  - Left for the owner (design): `ProtectProcesses` for the caller itself and `DelegateCgroup` ask no polkit action;
    a session-bus client that learns an instance token from `GetRunningApps` can register it after the app exited and
    restore its state; `wl_data_device.set_selection` is accepted from unfocused or hidden clients (by design).

## 10. End state (integration, 2026-12-28)

- Formatting: `cargo fmt -p` of every member this fleet created or changed (backend, compositor, config, ctl, embed,
  hyperde-dbus, hyperde, overview, pipewire-stream, portal, scanner, start, vulkan, x11, xtask), then `cargo fmt -p
  <crate> --check` for every member.
- Tests: `cargo test --workspace --no-fail-fast` gives 542 test binaries (541 `test result` lines and
  `simple_window`, a program with its own harness that prints `simple_window: ok`): **6,956 passed, 0 failed, 64
  ignored**. The ignored ones are older than this fleet: 38 scripting-runtime cases (removed with the runtime) in hyperwm-compositor, 12 real-GPU cases in
  hyperwm-vulkan and 5 in hyperwm-backend, 5 in hyperwm-overview (no captures, no layer windows), 4 doc examples in
  hyperwm-utils. The compositor starts on the headless backend (`compositor_startup`) and nested on an in-process
  Wayland host (`startup_nested_on_a_wayland_host`).
- Gates: clippy `-D warnings` and the x86_64-unknown-linux-gnu check for all targets of the workspace, `cargo xtask
  license-check`, `cargo xtask shaders --check` (91 shaders: the renderer's 81 modules and hyperwm-vulkan's 10),
  `cargo xtask gschema --check` (the schema check of that time), and HyperTK's `cargo check --workspace --all-targets --offline --locked`, all clean.
- Markers: no `FLEET(...)` marker of any fleet is left in code (the string survives only in
  `managers/protocol_manager.rs`' description of the convention); no `todo!` or `unimplemented!` outside the scanner's
  older test mocks; the only `TODO` marker lines are crates/xkb's, from before.
- Open points that need a decision (not changed): `Host::window_texture` hands dmabuf client buffers to the shell in
  `GENERAL` layout while the foreign queue family owns them, and the contract has the shell sample them without an
  ownership acquire (undefined for exclusive-sharing images; compressed modifiers may need the acquire: either the
  shell records acquire and release, or the compositor hands over a copy); the shell's scene elements have no
  counterpart of `no_screen_share`, so monitor and workspace captures always show them (a per-element "private" flag
  would be a contract addition); HyperWM drops X11 iconify requests (`WM_CHANGE_STATE`,
  `_NET_WM_STATE_HIDDEN`); the error overlay says "HyperWM may not work correctly."; the renderer's tests did
  not run under the Khronos validation layer (not installed where the fleet ran), so synchronisation was reviewed by
  reading.

## 11. HDR (fleet HDR, 2026-12-29)

How HyperWM shows HDR content: the content peak the tone mapping assumes, the default curve, the shader rules of the
tone mapping, the encoding of captures of an HDR output, the colour-management protocol, HDR metadata and direct
scanout, night light under HDR and the colours of decorations. Where HyperWM differs from upstream (the compositor it
ports), the difference is deliberate and listed in 11.10. The code: `Renderer::get_cm_settings` with its helpers
`tonemap_content_peak`, `hlg_display_peak`, `hlg_reference_luminance` and `effective_tonemap_mode`
(crates/compositor/src/render/renderer.rs),
`crates/vulkan/shaders/glsl/cm/tonemap.glsl` and `cm_helpers.glsl`, and their Rust counterparts in
`crates/vulkan/src/cm.rs`.

### 11.1 Content peak

The peak (cd/m²) the tone mapping assumes for a source:

- **PQ and HLG:** `max_cll` if the client set it, else the mastering display's maximum luminance if set, else the
  client's `luminances.max` as given, else the transfer function's default (PQ 10000, HLG 1000). The colour-management
  protocol says that a PQ description's maximum luminance is ignored; HyperWM keeps it as the client's peak, so a
  client that passes its real peak in `set_luminances` (a video player that already tone mapped to the display) is
  shown 1:1. A description whose luminances the client did not set carries the transfer function's default, so the
  third step changes nothing for it.
- **The Windows built-ins** of the protocol (scRGB, BT2100) carry luminances of 80 cd/m² that describe their encoding,
  not their content: they skip `luminances.max`, so BT2100 takes PQ's 10000 cd/m² and scRGB the same.
- **Any other source** (SDR, the work buffer as the source of the output pass) keeps upstream's rule:
  `luminances.max`, else the reference luminance.
- **HLG** is scene-referred and rendered for a display peak `Lw`: the target's peak, at least 400 cd/m² (the lower end
  of BT.2100's gamma formula), at most the content peak. `Lw` is the top of the source range (`srcTFRange`) and the
  peak the tone mapping assumes; the shader applies the HLG OOTF for it (11.3). The reference luminance of an HLG
  source is the display light of HLG's reference white for that `Lw`: the signal 0.75 after the OOTF (about 203 cd/m²
  at 1000 cd/m², about 101 at 400), scaled by the client's reference relative to 203. So on an SDR target, where `Lw`
  is 400, the reference-white scaling of 11.2 puts HLG's reference white on SDR white.

The tone mapping runs when the content peak is at least 1.01 times the target's peak, as upstream (the renderer
compares the unscaled peak when it picks the module variant; inside the tone mapping the shader compares the peak
scaled to the target's reference white, 11.2).

### 11.2 Tone-mapping modes and the default curve

`CmUniforms.tonemapMode`, the window rule `tonemap` and the option `render:cm_tonemap` share the values:

| value | name | curve |
|---|---|---|
| 0 | `off` | none |
| 1 | `on` | upstream's extended Reinhard curve (compresses from black up) |
| 2 | `clamp` | each channel clipped at the target's peak |
| 3 | `limited` | upstream's knee curve (the `_alt` module variant) |
| 4 | `bt2390` | the EETF of ITU-R BT.2390 (a run-time branch of the regular `_tm` variant) |

- `render:cm_tonemap` (HyperWM's option, default `bt2390`; it is in the general option table, `config_values()`, so
  that every configuration that serves the render options has it) is the mode of every draw without a `tonemap` window rule:
  windows without the rule, the shell's layers and every other surface that is not a window. The window rule keeps
  working as before, wins over the option and takes the same names (`bt2390` included).
- **BT.2390 EETF:** on the intensity I of ICtCp, which is already PQ: unchanged below the knee
  `KS = 1.5 * PQ(target peak) / PQ(content peak) - 0.5` (relative to the content peak in PQ), a Hermite spline from
  the knee that puts the content peak on the target's peak; values above the content peak go to the target's peak.
  Black stays at 0 (no black-level lift). Ct and Cp are scaled by `min(I1 / I2, I2 / I1)` (BT.2390 section 5.4.1),
  which keeps their ratio, the hue. Where BT.2390's knee would be negative (a target below a third of the content
  peak in PQ) the knee is 0 and the spline's start slope is limited to three times its secant, so the curve stays
  monotonic.
- **Reference white:** BT.2390 first scales the colour by `dstRefLuminance / srcRefLuminance`, so that the source's
  reference white lands on the target's (203 cd/m² of PQ content stays 203 on an HDR output and becomes SDR white on
  an SDR target); the content peak in the uniforms is already scaled so. The modes kept from upstream leave the
  colour unscaled, as upstream.
- Example: PQ content with the protocol's default peak of 10000 cd/m² on a 1000 cd/m² panel is shown 1:1 up to about
  317 cd/m² and compressed from there to 1000; with upstream's curve 203 cd/m² showed at about 110.

### 11.3 Shader rules of the tone mapping

- **No gamut clip in the work buffer.** The tone mapping changes the intensity only. On an extended target (the
  scRGB-like work buffer of an HDR output: extended linear, BT.709 primaries) nothing is clamped, so a wide-gamut
  colour keeps its negative BT.709 components until the output pass encodes it in the output's own primaries, where
  it is clamped. The `clamp` mode still limits each channel to the peak there but keeps negative values. On any other
  target the result is clamped in the target's primaries with the hue kept: negative channels go to 0, then a colour
  whose brightest channel exceeds the target's peak is scaled down as a whole.
- **Premultiplied alpha.** The tone mapping works on the straight colour and premultiplies the result again, so a
  translucent pixel (fades, antialiased edges, window opacity) gets the curve of its own luminance, and the clamp
  limits it to the peak times its alpha.
- **HLG OOTF** (BT.2100, `Lb = 0`): after the inverse OETF, `E * Ys^(gamma - 1)` with the system gamma
  `1.2 + 0.42 * log10(Lw / 1000)` for the display peak `Lw` of 11.1, Ys from the BT.2020 weights; then the source
  range maps 1.0 to `Lw`. At 1000 cd/m² the reference signal 0.75 shows at 203 cd/m² (BT.2408).

### 11.4 Capture encoding

Captures of an HDR output are sRGB SDR images. HyperWM offers no HDR capture.

- The unmodified copy (`USE_MIRROR`, the second colour attachment of a draw) is computed before the output's tone
  mapping, from the colour in cd/m² and the work buffer's primaries (sRGB for the copy).
- **SDR content** (Gamma 2.2, sRGB) is encoded back with its own transfer function over its own range, so it is
  captured exactly as the client drew it.
- **HDR content** (PQ, HLG and every other transfer function) has its reference white (the source's reference
  luminance, 203 cd/m² by default; 203 in a module without the tone-mapping uniforms; for HLG the display light of the
  signal 0.75 for the `Lw` of 11.1, computed in the shader from the source range) at sRGB white, as SDR content's
  white is; lower levels keep their ratio to it. sRGB has no headroom above white, so a highlight is limited to white
  with its hue kept (max(R, G, B) scaled to 1, no channel clips on its own), and colours outside sRGB are clipped to
  it. The result is encoded as sRGB.
- **When the copy is made** (`Monitor::needs_unmodified_copy`): on a PQ or HLG output, in every frame that a mirror or
  a capture reads (`needs_a_copy_fb`), with or without SDR modifications. `render:keep_unmodified_copy` `auto` still
  keeps it in the other frames only with SDR modifications, and `enable` in every frame. `save_buffer_for_mirror`
  then copies the copy into the mirror framebuffer unchanged (sRGB to sRGB, no conversion), and the captures copy that
  framebuffer into the client's buffer, tagged sRGB as before.
- **Clears** write the configured colour (sRGB, premultiplied) into the copy too (`IElementRenderer::draw_clear_copy`;
  the draws write theirs through their shaders), so a background without a wallpaper is captured as its configured
  colour. Before this round the clear wrote only the main attachment, and the copy kept black or the content of an
  earlier frame there.
- **Decorations** in the copy keep their configured colours (11.8).
- **The cursor capture session** draws into a buffer described as sRGB, as the monitor and window copies do;
  without the description the renderer took the work buffer's (linear on an HDR output).
- **Without the copy** (an SDR output with the copy off, or a mirror framebuffer drawn without one) the work buffer is
  drawn into the sRGB mirror framebuffer through the tone mapping of 11.2, which places SDR content by the output's
  SDR luminances, not exactly (about code 131 for an SDR 200 with the default 80 cd/m² SDR white on a 1000 cd/m²
  output). An HDR output never takes this path while a mirror or a capture reads it.
- **Limits:** the copy assumes that the draw's target has sRGB primaries (the FP16 work buffer of an HDR output). With
  `render:use_fp16` set to `disable` on an HDR output the draws go to the BT.2020 framebuffer, and the copy holds
  BT.2020-primaries values encoded as sRGB. A shadow or glow with a multi-stop gradient is captured in its first
  colour (as upstream).

### 11.5 Colour-management protocol

`protocols/color_management.rs` and the commit of `protocols/core/compositor.rs`:

- **Double-buffered state.** A surface's image description and render intent are double-buffered as the protocol's XML
  says. The requests write a pending state, and wl_surface.commit queues it with its content update.
  `WlSurfaceResource::commit_state` makes it current together with that update's buffer. This covers updates held back
  (fences, FIFO, commit timing), merged updates, synchronized subsurfaces at their buffer latch, and a null-buffer
  commit at once. A change of the description damages the whole surface. Destroying the colour management surface
  does the same as unset_image_description: the wl_surface keeps the object, and the description it shows, until the
  next commit applies the unset. A colour management surface created again before that commit takes over the state,
  and surface_exists is not raised. Upstream applied the requests at once and dropped the description on destroy, so a
  client switching between SDR and HDR showed a frame of the old buffer with the new description. A client must
  therefore commit after set_image_description for it to take effect.
- **Readiness.** An image description is ready once ready (or ready2) was sent. Using one that failed is a protocol
  error: image_description in set_image_description, not_ready in get_information. Upstream stored the empty
  description and crashed on the next use.
- **Parametric creator.**
  - create requires the transfer function and the primaries (incomplete_set).
  - set_tf_named accepts only the names the bound version announces: srgb and ext_srgb in version 1,
    compound_power_2_4 from version 2. A version 2 or 3 client that sends the deprecated srgb or ext_srgb gets
    invalid_tf; upstream accepted them.
  - set_tf_named and set_tf_power set one property (already_set). set_tf_power without debug output raises the
    creator's own unsupported_feature.
  - When both are set, max_fall must not exceed max_cll at create (invalid_luminance). set_mastering_luminance
    rejects any max <= min. Repeating set_mastering_luminance, set_max_cll or set_max_fall raises already_set.
  - Primaries that span no colour space make the description fail with the cause unsupported.
  - With debug output, unknown named primaries are taken as sRGB (upstream crashed), and every announced render
    intent is accepted.
  - Deliberately not checked: the version-1 rule that max_cll and max_fall lie within the mastering luminance range.
    Real HDR10 metadata often breaks it, and the protocol error would kill the client. extended_target_volume is
    still advertised and target volumes are not checked (the XML calls the result implementation defined).
  - The parametric creator stores a PQ description's maximum luminance as given (the content peak, 11.1).
- **Primaries.** The RGB to XYZ matrix is built from the chromaticity columns (x, y, 1 - x - y), so the CIE 1931 XYZ
  primaries give the identity (upstream: a singular matrix and NaN colours). Generic film uses the ITU-T H.273 order
  (red 0.681, 0.319); upstream had the coordinates rotated. Primaries that describe no colour space convert as the
  identity instead of producing non-finite values.
- **Registry.** The image description registry is indexed by a hash of the compared fields, with the same equality as
  before. Records are never removed, so identities are never reused. The renderer and the embedded shell's window
  textures use the description a surface holds (`ColorManagementSurface::description`); upstream rebuilt it from its
  data and looked it up again on every draw.
- **Outputs.** A colour management output belongs to the wl_output global: releasing the client's wl_output object
  has no effect, and removing the global makes it inert. image_description_changed is followed by wl_output.done on
  the client's wl_output objects of that global.
- **Surface feedback.** The preferred identity is recorded on get_preferred, get_preferred_parametric and after each
  sent event, so preferred_changed is sent only for a new description; identity 0 is never sent. Requests on a
  colour management surface whose wl_surface is gone raise inert.
- **Image description info.** A description with a power curve sends tf_power instead of tf_named (upstream sent
  both, tf_named with the default gamma 2.2).
- **quirks:prefer_hdr** offers the HDR description of the surface's monitor: its own description while it is in
  HDR, otherwise its HDR description from EDID and monitor rule when it supports HDR, else the compositor-wide one.
  The compositor-wide HDR description uses the EDID of the only monitor with HDR metadata, where upstream required
  exactly one monitor in total.

### 11.6 HDR metadata, direct scanout and outputs

- **The HDR infoframe** (`create_hdr_metadata`) takes the description's mastering display primaries (ST 2086) when it
  has them, else its container primaries; upstream always sends the container. This includes the monitor's own
  metadata in the EDID-primaries HDR preset, so it is a visible change on HDR outputs even without direct scanout.
- **Its luminances:** the mastering luminances when the description has them. Otherwise a Windows built-in description
  (scRGB, BT2100), which has no target volume, sends the monitor's EDID or override values instead of its fixed
  80 cd/m²; any other description sends its own minimum and its content peak by the rule of 11.1 (one function for
  the infoframe and the tone mapping). The monitor fallback's minimum defaults to 0. While a fullscreen surface is
  scanned out directly, only a PQ surface drives the metadata.
- **Direct scanout of HDR surfaces** is blocked, whatever `render:non_shader_cm` says, when the surface needs colour
  management on the output:
  - HLG: there is no HLG infoframe, so the panel would decode the signal as SDR;
  - PQ whose transfer function or primaries differ from the output's: scanned out, the pixels would skip the
    conversion. On an output in the EDID-primaries HDR preset a PQ surface in BT.2020 also counts as having other
    primaries and is composited.
  SDR surfaces keep the option. Upstream lets any non-scRGB HDR surface through while the output is in HDR.
- **HDR support going away** (a rule sets `supports_hdr` or `supports_wide_color` off, or the EDID loses it) while the
  output still carries a PQ infoframe: the fullscreen settings restore the SDR metadata. Upstream skips the metadata
  block entirely, and the display keeps decoding the SDR picture as PQ.
- **Converted colours:** the cache of solid fills (`get_converted_color`) is keyed by the colour, the target
  description, the monitor's image description and its SDR range, brightness and saturation. Upstream keys only the
  colour and the target, so two HDR monitors with one work buffer description, or a runtime change of the SDR range,
  reused stale conversions.
- **Monitor rules:** a rule that changes only `sdr_eotf` is a soft mismatch and is applied. Upstream's comparison
  omits the field.
- **The embedded shell** gets `OutputChanged` when an output's image description changes (monitor rule, automatic
  HDR) or when the renderer puts new HDR metadata into the output state, for outputs it already knows
  (`embed::events::output_color_changed`). HyperWM-specific: upstream has no embedded shell.

### 11.7 Night light and gamma ramps under HDR

On an output whose transfer function is PQ or HLG, every gamma ramp is read as per-channel white-point gains in linear
light. This covers the shell's ramp (`Host::set_gamma`, `set_shell_gamma`) and wlr-gamma-control clients. The gain of
a channel is the ramp's value at full input, and the output gets `LUT[i] = OETF(gain_c * EOTF(i / (n - 1)))` in its
encoding (ST 2084 for PQ, the BT.2100 HLG OETF for HLG; `gamma_control::transfer_aware_gamma_table`). A ramp acting on
code values would not scale light by its factor: 0.67 on PQ takes 1000 cd/m² to about 96. SDR outputs get the ramp
unchanged. Ramps are kept as they arrived and converted again when the output's transfer function changes (HDR
switched on or off, `reapply_for_transfer`); an output whose ICC profile brings VCGT ramps keeps those. Upstream has no
HDR handling in gamma control.

### 11.8 Decoration colours

Borders, shadows and inner glows take their colours from gradients whose stops are stored in OkLab, made from the
configured sRGB colours with sRGB's decoding.

- **Encoding:** the shaders encode a stop with sRGB again (`okLabAToSrgb`), so a single-colour decoration comes back
  as exactly its configured code value. Upstream encodes with gamma 2.2, so a configured 0x1a1a1a border was drawn as
  0x202020.
- **Colour management:** the colour-managed paths then treat that value like any SDR pixel. It is decoded with the
  default SDR description's transfer function (`render:cm_sdr_eotf`) and converted into the framebuffer the
  decoration is drawn into, with the monitor's SDR range, brightness and saturation: the same settings an SDR window
  gets.
- **Borders** pick their colour-management features from that conversion (default description into the work
  buffer), so `sdrbrightness` and `sdrsaturation` apply to borders on HDR outputs as they do to SDR windows.
- **Shadows:** with colour management, the colour-managed shadow variant converts the gradient's colour into the
  framebuffer (`decorationColorToTarget`), the linear FP16 work buffer of an HDR output included. It then
  premultiplies in the framebuffer's linear light.
- **Inner glow:** the glow's module reads the colour-management block in every variant and converts the same way.
  With colour management off the renderer passes an identity block.
- **Push colour:** the push colour of these draws is already converted on the CPU (`get_converted_color`) and is not
  converted again.
- **Unmodified copy:** the copy of shadows and glows keeps the configured sRGB colour with the decoration's alpha;
  borders use the copy rule of 11.4. In both cases a decoration in a capture of an HDR output is the configured
  colour.
- On SDR outputs a shadow is premultiplied in the framebuffer's linear light and a glow in encoded space, as before.
  On HDR outputs both are linear, so a translucent glow edge differs from SDR as linear-light blending always does.

### 11.9 Tests

- `crates/vulkan/src/cm.rs` (unit tests of the Rust counterparts): the BT.2390 EETF (1:1 below the knee, monotonic, the
  content peak on the target's peak), BT.2390 grey through ICtCp, the hue of a saturated BT.2020 colour in every mode,
  premultiplied alpha, negative values kept on an extended target, the straight-colour clamp, the HLG OOTF and the
  unmodified copy.
- `crates/vulkan/tests/interop.rs` on lavapipe: `cm_bt2390_tonemap_on_gpu`, `cm_hlg_ootf_on_gpu` and
  `cm_capture_copy_on_gpu` and `cm_capture_copy_of_hlg_on_gpu` check the same properties on the GPU and against the
  Rust counterparts.
- `crates/compositor/tests/render_tonemap.rs`: every branch of the content-peak rule, the Windows built-ins, the HLG
  display peak and reference luminance, the mode selection, and `get_cm_settings` end to end (the shell's layers get
  the option's mode and the content peak, HLG on HDR and SDR targets); `crates/config/tests/config_values.rs`: the option;
  `window_rule.rs`' unit test: the rule's names.
- `crates/compositor/tests/render_core_scene.rs` on lavapipe: `capture_of_an_hdr_output_is_srgb_with_sdr_content_exact`
  draws an SDR window and a PQ layer surface on a headless monitor in the HDR preset with a mirror and reads the mirror
  framebuffer back: the window exactly (200, 100, 50 with and without SDR modifications), the PQ layer's 101.7 cd/m²
  as sRGB 188 (reference white at sRGB white), the cleared background as configured. Without the copy decision the
  window came back as (131, 62, 27); without the copy's clear the background was black. The other cases of this
  round: the HDR metadata, direct scanout, SDR restore and converted-colour cases there; `monitor.rs` (infoframe
  contents, the copy decision, `sdr_eotf` rules); `output_protocols.rs` (transfer-aware gamma tables and their
  re-application); `embed_input_path.rs` (`OutputChanged` on a colour change).
- Protocol: `color_management_protocol.rs` with real clients (double-buffering, readiness, creator conformance,
  primaries, outputs and feedback, prefer_hdr), `color_management.rs` and `crates/graphics/tests/color.rs`
  (primaries and matrices).
- Decorations: `decorations_pixels.rs` (shadow, glow and border on HDR and SDR outputs, their copy) and
  `shader_pixels.rs` (the decoration modules into a linear target); `shaders.rs` checks that every inner glow module
  reads the colour-management block.

### 11.10 Deviations from upstream (fleet HDR)

- The content peak of PQ and HLG sources follows 11.1 (upstream: `luminances.max`, or the transfer function's maximum
  from HDR to SDR); the Windows built-ins are tone mapped from 10000 cd/m² (upstream: 80, never tone mapped).
- The default tone mapping is BT.2390 (11.2), chosen by HyperWM's option `render:cm_tonemap`; upstream's curve stays
  as `on`. BT.2390 anchors the reference white (11.2).
- No clamp at 0 in the work buffer while tone mapping, and the clamp in the target's primaries keeps the hue (11.3).
- The tone mapping un-premultiplies around the curve and the clamp (11.3).
- HLG is rendered with the BT.2100 OOTF for the target's peak, and its reference luminance follows that peak (11.1,
  11.3); upstream decoded it without the OOTF over 0..1000 cd/m² with a fixed reference of 203 cd/m².
- The unmodified copy maps HDR content with its reference white at sRGB white and is taken before the output's tone
  mapping (11.4); upstream clipped HDR content at 80 cd/m² after it. SDR content is encoded with its own transfer
  function (upstream encoded Gamma 2.2 content as sRGB).
- Captures of PQ and HLG outputs use the unmodified copy whenever a mirror or a capture reads the output, also
  without SDR modifications (11.4); upstream converted the whole HDR frame back through the tone mapping, which dims
  and greys SDR content. A clear writes the configured colour into the copy (upstream: the work buffer's converted
  colour into every attachment). The cursor capture session's buffer is described as sRGB (upstream: no
  description, linear HDR values in an 8-bit buffer).
- The colour-management protocol follows the XML where upstream does not: double-buffered description and intent,
  destroy as a deferred unset, readiness errors, creator validation, version-specific transfer-function names,
  inert surfaces and outputs, wl_output.done after image_description_changed, preferred_changed only for a new
  description, tf_power without tf_named (11.5).
- Primaries: CIE 1931 XYZ gives the identity, generic film follows H.273, degenerate primaries fail instead of giving
  NaN; debug-mode unknown primaries are sRGB (11.5).
- quirks:prefer_hdr offers the HDR description of the surface's own monitor (11.5).
- The renderer and the shell's window textures use the description a surface holds instead of rebuilding and looking
  it up on every draw; the registry is hash-indexed (11.5).
- The HDR infoframe carries the mastering primaries and the content peak of 11.1; Windows built-ins send the
  monitor's luminances instead of 80 cd/m²; the monitor fallback's minimum is 0 (11.6).
- Direct scanout is blocked for HDR surfaces that need colour management on the output, whatever
  `render:non_shader_cm` says (11.6).
- The SDR metadata is restored when HDR support goes away while the output is in HDR (11.6).
- The converted-colour cache is keyed by the monitor's description and SDR settings too (11.6).
- A monitor rule that changes only `sdr_eotf` is applied (11.6).
- Gamma ramps (night light) on PQ and HLG outputs are applied as white-point gains in linear light (11.7).
- Gradients are encoded with sRGB, the inverse of the decoding that made their OkLab stops (upstream: gamma 2.2), so
  configured decoration colours are reproduced exactly (11.8).
- Shadows and inner glows convert their gradient colour into the framebuffer, linear work buffers included, with the
  monitor's SDR range (upstream: the gamma-encoded value is written into the linear FP16 buffer, a grey haze several
  times too bright on HDR outputs; inner glow has no colour management at all) (11.8).
- Borders take their colour-management features from the default-to-work-buffer conversion that their uniforms use
  (upstream: from the reverse conversion, so borders never got the SDR brightness and saturation on HDR outputs)
  (11.8).
- HyperWM-specific, no upstream counterpart: the embedded shell gets `OutputChanged` when an output's colour
  description or HDR metadata changes (11.6).

