// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The headless-only startup of HyperWM's compositor for the acceptance
// harness. `run` performs the same steps as `hyperwm_compositor::main::main`
// (argument parsing, environment checks, the compositor's creation, the
// watchdog, safe mode and locked start, the embedded shell, `init_server`,
// `start_compositor`, cleanup and the final log flush), with these
// differences:
//
// - it refuses to start outside the harness's private environment
//   (HYPERWM_ACCEPTANCE_PRIVATE=1, no WAYLAND_DISPLAY, WAYLAND_SOCKET or
//   DISPLAY) and without lavapipe, which it selects as the only Vulkan
//   driver before any Vulkan instance exists;
// - Xwayland is pointed at a binary that does not exist inside the runtime
//   directory, so no X server is ever started and no system X socket
//   directory is touched; with HYPERWM_ACCEPTANCE_XWAYLAND=1 (set by the
//   groups that test X11 clients) the real Xwayland runs instead, through
//   the stand-in `hyperwm-acceptance-xwayland` (private user, mount and
//   network namespaces, no GPU), with its sockets and lock files in a
//   directory of the runtime directory (see [`XWAYLAND_VAR`]);
// - the backend list is the headless backend alone, with a primary
//   allocator: exportable linear images of a lavapipe device of its own
//   when lavapipe can export dmabufs (headless outputs then render), else an
//   allocator that hands out no buffers (no output can then be created);
// - hooks run after `init_server` (the request socket exists then) and
//   before `start_compositor`, so test-only IPC commands can be registered.

use std::cell::Cell;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::rc::Rc;

use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::backend::{
    Backend, BackendImplementationOptions, BackendOptions, BackendRequestMode, BackendType,
};
use hyperwm_backend::buffer::buffer::{
    BufferBase, BufferType, DmabufAttrs, IBuffer, buffer_base_destructor,
};
use hyperwm_compositor::compositor::{BackendRequest, Compositor, G_COMPOSITOR};
use hyperwm_compositor::main::{ParsedArgs, check_environment, parse_args};
use hyperwm_drm::{DRM_FORMAT_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888};
use hyperwm_utils::memory::{Mut, Sp, Wp, make_shared, make_unique};
use hyperwm_vulkan::{Context, ContextOptions, vk};

/// What the launcher adds to a plain start.
#[derive(Default)]
pub struct LaunchOptions {
    /// The embedded shell the compositor starts with (none for a plain
    /// window manager).
    pub shell: Option<hyperwm_embed::ShellFactory>,
    /// Run in order after `init_server` and before `start_compositor`, on
    /// the compositor's thread; the request socket
    /// (`hyperwm_compositor::ipc::s1::s1::sock()`) exists then.
    pub after_init: Vec<Box<dyn FnOnce()>>,
}

thread_local! {
    /// Whether headless outputs get buffers they can render into; decided
    /// once by `run` before the backend starts.
    static RENDER_AVAILABLE: Cell<bool> = const { Cell::new(false) };
}

/// Whether the running compositor's headless outputs have buffers the
/// renderer draws into (true when the lavapipe allocator is in use). Only
/// meaningful inside the compositor process after `run` chose the
/// allocator.
pub fn render_available() -> bool {
    RENDER_AVAILABLE.with(Cell::get)
}

/// `HYPERWM_ACCEPTANCE_XWAYLAND=1` starts the real Xwayland: the compositor
/// runs `hyperwm-acceptance-xwayland` (next to the compositor binary) as its
/// Xwayland binary, which runs `/usr/bin/Xwayland` in private user, mount
/// and network namespaces with its own `/tmp`, an empty `/dev/dri` and
/// `XWAYLAND_NO_GLAMOR=1`. The X sockets and lock files live in
/// `$XDG_RUNTIME_DIR/xwayland-<compositor pid>/x11` (the display socket is
/// `X<n>` there), the server's private `/tmp` is
/// `$XDG_RUNTIME_DIR/xwayland-<compositor pid>/tmp`. The launcher prints
/// `acceptance: xwayland-dir=<socket directory>` on stdout and, once the
/// compositor chose the display, replaces its `DISPLAY=:<n>` (which in the
/// host's `/tmp` names another X server) with the socket's path and prints
/// `acceptance: xwayland-display=<path>`. Unset or `0` keeps Xwayland off;
/// any other value refuses to start.
pub const XWAYLAND_VAR: &str = "HYPERWM_ACCEPTANCE_XWAYLAND";

/// The stand-in Xwayland binary built with this crate.
pub const XWAYLAND_STAND_IN: &str = "hyperwm-acceptance-xwayland";

/// The variable that names the stand-in's private `/tmp`.
pub const XWAYLAND_TMP_VAR: &str = "HYPERWM_ACCEPTANCE_XWAYLAND_TMP";

/// The real Xwayland the stand-in runs.
pub const XWAYLAND_BINARY: &str = "/usr/bin/Xwayland";

/// The Xwayland environment of this compositor: `Ok(None)` when Xwayland
/// stays off, `Ok(Some((environment, socket directory)))` when the real
/// server is wanted, `Err` with the reason when it is wanted but cannot run.
fn xwayland_environment(
    runtime_dir: &std::path::Path,
) -> Result<
    Option<(
        hyperwm_compositor::xwayland::server::XWaylandEnvironment,
        std::path::PathBuf,
    )>,
    String,
> {
    use std::os::unix::fs::DirBuilderExt;
    match std::env::var(XWAYLAND_VAR).as_deref() {
        Err(_) | Ok("") | Ok("0") => return Ok(None),
        Ok("1") => {}
        Ok(other) => return Err(format!("{XWAYLAND_VAR}={other:?} (expected 0 or 1)")),
    }
    let stand_in = std::env::current_exe()
        .map_err(|e| format!("the compositor's own path: {e}"))?
        .with_file_name(XWAYLAND_STAND_IN);
    if !stand_in.is_file() {
        return Err(format!("{} is missing", stand_in.display()));
    }
    if !std::path::Path::new(XWAYLAND_BINARY).is_file() {
        return Err(format!("{XWAYLAND_BINARY} is not installed"));
    }
    let dir = runtime_dir.join(format!("xwayland-{}", std::process::id()));
    let socket_dir = dir.join("x11");
    let tmp = dir.join("tmp");
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    // the socket directory doubles as the lock directory, which must exist
    // before the compositor creates its sockets (it accepts an existing
    // directory owned by this user that others cannot write)
    for d in [&socket_dir, &tmp] {
        builder
            .create(d)
            .map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let env = hyperwm_compositor::xwayland::server::XWaylandEnvironment {
        socket_dir: socket_dir.clone(),
        lock_dir: socket_dir.clone(),
        binary: stand_in.display().to_string(),
        extra_args: Vec::new(),
        child_env: vec![
            (XWAYLAND_TMP_VAR.to_string(), tmp.display().to_string()),
            ("XWAYLAND_NO_GLAMOR".to_string(), "1".to_string()),
        ],
    };
    Ok(Some((env, socket_dir)))
}

/// Writes `message` to stderr with the launcher's prefix.
fn refuse(message: &str) -> i32 {
    eprintln!("acceptance: refusing to start: {message}");
    2
}

/// Whether the variable is set to a non-empty value.
fn env_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

/// `setenv` during the single-threaded startup.
fn set_env(name: &str, value: &str) {
    // SAFETY: called from `run` before any other thread of this process
    // exists (the compositor creates its threads later).
    unsafe { std::env::set_var(name, value) }
}

/// Makes the kernel reap terminated child processes automatically
/// (SA_NOCLDWAIT), as the compositor's own startup does.
fn reap_zombie_children_automatically() {
    // SAFETY: sigaction with a zeroed struct, the default handler, an empty
    // mask and SA_NOCLDWAIT.
    unsafe {
        let mut act: libc::sigaction = std::mem::zeroed();
        act.sa_sigaction = libc::SIG_DFL;
        libc::sigemptyset(&mut act.sa_mask);
        act.sa_flags = libc::SA_NOCLDWAIT;
        libc::sigaction(libc::SIGCHLD, &act, std::ptr::null_mut());
    }
}

// ---------------------------------------------------------------------------
// Allocators of the headless backend
// ---------------------------------------------------------------------------

/// An allocator that hands out no buffers: the headless backend refuses to
/// start without a primary allocator; outputs then exist without frames.
struct NoBuffersAllocator {
    backend: Wp<Backend>,
}

impl hyperwm_utils::memory::Object for NoBuffersAllocator {}
hyperwm_utils::impl_castable!(NoBuffersAllocator: dyn IAllocator);

impl IAllocator for NoBuffersAllocator {
    fn acquire(
        &self,
        _params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        Sp::null()
    }

    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }

    fn drm_fd(&self) -> i32 {
        -1
    }

    fn type_(&self) -> AllocatorType {
        AllocatorType::DrmDumb
    }
}

/// A swapchain buffer of a headless output: an exportable linear image of
/// the allocator's lavapipe device, handed to the renderer as a dmabuf.
struct LavapipeBuffer {
    base: BufferBase,
    attrs: DmabufAttrs,
    _dmabuf: hyperwm_vulkan::Dmabuf,
    _image: hyperwm_vulkan::image::Image,
}

impl hyperwm_utils::memory::Object for LavapipeBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(LavapipeBuffer: dyn IBuffer);

impl IBuffer for LavapipeBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }
    fn caps(&self) -> u32 {
        0
    }
    fn type_(&self) -> BufferType {
        BufferType::Dmabuf
    }
    fn update(&self, _damage: &hyperwm_utils::math::Region) {}
    fn is_synchronous(&self) -> bool {
        false
    }
    fn good(&self) -> bool {
        true
    }
    fn dmabuf(&self) -> DmabufAttrs {
        self.attrs.clone()
    }
}

/// The headless backend's primary allocator when lavapipe can export
/// dmabufs: linear images of a lavapipe device apart from the renderer's.
/// It has no DRM node.
struct LavapipeAllocator {
    backend: Wp<Backend>,
    ctx: Context,
    buffers: Mut<Vec<Wp<LavapipeBuffer>>>,
}

impl hyperwm_utils::memory::Object for LavapipeAllocator {}
hyperwm_utils::impl_castable!(LavapipeAllocator: dyn IAllocator);

/// The image usage of an output buffer.
fn output_usage() -> vk::ImageUsageFlags {
    vk::ImageUsageFlags::COLOR_ATTACHMENT
        | vk::ImageUsageFlags::TRANSFER_SRC
        | vk::ImageUsageFlags::TRANSFER_DST
        | vk::ImageUsageFlags::SAMPLED
}

/// An exportable linear image of `w` x `h` and its dmabuf.
fn exportable_image(
    ctx: &Context,
    w: u32,
    h: u32,
    format: u32,
) -> Option<(hyperwm_vulkan::image::Image, hyperwm_vulkan::Dmabuf)> {
    let image = hyperwm_vulkan::image::Image::new_exportable(
        ctx,
        w,
        h,
        format,
        &[DRM_FORMAT_MOD_LINEAR],
        output_usage(),
    )
    .ok()?;
    let dmabuf = image.export_dmabuf().ok()?;
    Some((image, dmabuf))
}

impl IAllocator for LavapipeAllocator {
    fn acquire(
        &self,
        params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        let format = if params.format == DRM_FORMAT_INVALID {
            DRM_FORMAT_XRGB8888
        } else {
            params.format
        };
        let (w, h) = (params.size.x as u32, params.size.y as u32);
        let Some((image, dmabuf)) = exportable_image(&self.ctx, w, h, format) else {
            return Sp::null();
        };
        let mut attrs = DmabufAttrs {
            success: true,
            size: params.size,
            format: dmabuf.fourcc,
            modifier: dmabuf.modifier,
            planes: dmabuf.planes.len() as i32,
            ..Default::default()
        };
        for (i, p) in dmabuf.planes.iter().enumerate() {
            attrs.fds[i] = p.fd.as_raw_fd();
            attrs.offsets[i] = p.offset;
            attrs.strides[i] = p.stride;
        }
        let buffer = make_shared(LavapipeBuffer {
            base: BufferBase::default(),
            attrs,
            _dmabuf: dmabuf,
            _image: image,
        });
        buffer.base.size.set(params.size);
        self.buffers.with_mut(|b| {
            b.retain(|w| !w.expired());
            b.push(buffer.downgrade());
        });
        hyperwm_utils::upcast!(buffer, dyn IBuffer)
    }

    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }

    fn drm_fd(&self) -> i32 {
        -1
    }

    fn type_(&self) -> AllocatorType {
        AllocatorType::Vulkan
    }
}

/// A lavapipe device that can allocate and export a small linear image, or
/// `None` (then headless outputs get no buffers, and with none the
/// compositor cannot have an output at all).
fn lavapipe_allocation_context() -> Option<Context> {
    let ctx = Context::new(&ContextOptions {
        application_name: "hyperwm-acceptance allocator".into(),
        allow_software: true,
        ..Default::default()
    })
    .ok()?;
    exportable_image(&ctx, 16, 16, DRM_FORMAT_XRGB8888)?;
    Some(ctx)
}

/// The backend request: the headless backend alone, with the allocator
/// chosen by [`lavapipe_allocation_context`].
fn headless_request(ctx: Option<Context>) -> BackendRequest {
    let primary_allocator: hyperwm_compositor::compositor::PreStartAllocator = match ctx {
        Some(ctx) => Rc::new(move |backend| {
            hyperwm_utils::upcast!(
                make_shared(LavapipeAllocator {
                    backend,
                    ctx: ctx.clone(),
                    buffers: Mut::new(Vec::new()),
                }),
                dyn IAllocator
            )
        }),
        None => Rc::new(|backend| {
            hyperwm_utils::upcast!(make_shared(NoBuffersAllocator { backend }), dyn IAllocator)
        }),
    };
    BackendRequest {
        implementations: vec![BackendImplementationOptions {
            backend_type: BackendType::Headless,
            backend_request_mode: BackendRequestMode::Mandatory,
        }],
        options: BackendOptions::default(),
        primary_allocator: Some(primary_allocator),
    }
}

// ---------------------------------------------------------------------------
// The startup
// ---------------------------------------------------------------------------

/// Starts the compositor on the headless backend only and runs it until it
/// exits; returns the exit code. `args` include the program name.
pub fn run(args: Vec<String>, options: LaunchOptions) -> i32 {
    // `hyperwm kiosk ...` is the kiosk request's client, not the compositor.
    if args.get(1).map(String::as_str) == Some("kiosk") {
        return hyperwm_compositor::kiosk::ipc::kiosk_command(&args[2..]);
    }

    // (a) the private environment and lavapipe, while single-threaded
    if std::env::var("HYPERWM_ACCEPTANCE_PRIVATE").as_deref() != Ok("1") {
        return refuse("HYPERWM_ACCEPTANCE_PRIVATE=1 is not set (run through hyperwm-acceptance)");
    }
    for name in ["WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY"] {
        if env_set(name) {
            return refuse(&format!(
                "{name} is set; the harness never runs inside a session"
            ));
        }
    }
    let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) else {
        return refuse("XDG_RUNTIME_DIR is not set");
    };
    // SAFETY: no other thread exists yet in this process.
    if !unsafe { hyperwm_vulkan::testing::use_lavapipe() } {
        return refuse("lavapipe (the software Vulkan driver) is not installed");
    }

    // the same exports as the compositor's own startup
    let mut cmd = args.first().cloned().unwrap_or_default();
    for a in args.iter().skip(1) {
        cmd += &format!(" {a}");
    }
    set_env("HYPERWM_CMD", &cmd);
    set_env("XDG_BACKEND", "wayland");
    set_env("XDG_SESSION_TYPE", "wayland");
    set_env("_JAVA_AWT_WM_NONREPARENTING", "1");
    set_env("MOZ_ENABLE_WAYLAND", "1");

    let rest = args.get(1..).unwrap_or(&[]);
    let o = match parse_args(rest, &mut std::io::stdout(), &mut std::io::stderr()) {
        ParsedArgs::Run(o) => o,
        ParsedArgs::Exit(code) => return code,
    };
    if let Err(code) = check_environment(&o, &mut std::io::stdout(), &mut std::io::stderr()) {
        return code;
    }

    // (b) Xwayland never starts (its binary does not exist, and its socket
    // and lock directories are private ones), unless the group asked for
    // the real one through the stand-in
    let runtime_dir = std::path::PathBuf::from(runtime_dir);
    let xwayland = match xwayland_environment(&runtime_dir) {
        Ok(found) => found,
        Err(e) => return refuse(&format!("the real Xwayland was requested, but {e}")),
    };
    let xwayland_dir = xwayland.as_ref().map(|(_, dir)| dir.clone());
    hyperwm_compositor::xwayland::server::set_environment(match xwayland {
        Some((env, _)) => env,
        None => hyperwm_compositor::xwayland::server::XWaylandEnvironment {
            socket_dir: runtime_dir.join("acceptance-x11"),
            lock_dir: runtime_dir.join("acceptance-x11"),
            binary: runtime_dir
                .join("acceptance-no-xwayland")
                .display()
                .to_string(),
            ..Default::default()
        },
    });

    // the allocator decides whether headless outputs render
    let ctx = lavapipe_allocation_context();
    // outputs need buffers: without an allocator that can export them the
    // compositor starts without being able to create an output
    let outputs = ctx.is_some();
    // HYPERWM_ACCEPTANCE_RENDER=0 declares rendering unavailable on purpose
    // (the runner's --no-render): outputs keep their buffers, but tests that
    // need rendered frames are skipped
    let render = outputs && std::env::var("HYPERWM_ACCEPTANCE_RENDER").as_deref() != Ok("0");
    RENDER_AVAILABLE.with(|r| r.set(render));

    if !o.verify_config {
        println!("Welcome to HyperWM!");
    }
    println!("acceptance: render={}", u8::from(render));
    println!("acceptance: outputs={}", u8::from(outputs));
    if let Some(dir) = &xwayland_dir {
        println!("acceptance: xwayland-dir={}", dir.display());
    }
    let _ = std::io::stdout().flush();

    hyperwm_compositor::init::init_helpers::lower_ambient_caps();

    match Compositor::try_new(o.verify_config) {
        Ok(c) => {
            G_COMPOSITOR.set(make_unique(c));
            G_COMPOSITOR
                .pin()
                .explicit_config_path
                .set(o.config_path.clone());
        }
        Err(e) => {
            eprintln!("HyperWM threw in ctor: {e}\nCannot continue.");
            return 1;
        }
    }

    reap_zombie_children_automatically();

    if o.watchdog_fd > 0 {
        G_COMPOSITOR.pin().set_watchdog_fd(o.watchdog_fd);
    }
    if o.safe_mode {
        G_COMPOSITOR.pin().safe_mode.set(true);
    }
    if o.start_locked {
        G_COMPOSITOR.pin().start_locked.set(true);
        G_COMPOSITOR
            .pin()
            .start_locked_command
            .set(o.start_locked_command.clone());
    }

    G_COMPOSITOR.pin().embedded_shell.set(options.shell);

    // (c) the headless backend alone
    G_COMPOSITOR
        .pin()
        .backend_request
        .set(Some(headless_request(ctx)));

    G_COMPOSITOR
        .pin()
        .init_server(o.socket_name.clone(), o.socket_fd);

    if o.verify_config {
        let verify = hyperwm_compositor::config::config_manager::mgr()
            .expect("the config manager is not set")
            .config_verif_passed();
        hyperwm_compositor::config::config_manager::set_mgr(hyperwm_utils::memory::Up::null());
        return i32::from(!verify);
    }

    // (b') the compositor exports DISPLAY=:<n> for its children, a name that
    // in the host's /tmp means another X server (the user's, if any). With
    // the real Xwayland on, the variable becomes the socket's path instead:
    // the display of this instance, and a value X libraries without path
    // support reject instead of connecting elsewhere.
    if let Some(dir) = &xwayland_dir
        && let Ok(display) = std::env::var("DISPLAY")
        && let Some(number) = display.strip_prefix(':')
    {
        let path = dir.join(format!("X{number}"));
        // SAFETY: as the compositor's own setenv: on the main thread during
        // startup, before the event loop runs.
        unsafe { std::env::set_var("DISPLAY", &path) };
        println!("acceptance: xwayland-display={}", path.display());
        let _ = std::io::stdout().flush();
    }

    // (d) the test hooks, with the request socket in place
    for hook in options.after_init {
        hook();
    }

    hyperwm_compositor::log!(Debug, "HyperWM init finished.");

    G_COMPOSITOR.pin().start_compositor();
    G_COMPOSITOR.pin().cleanup();
    G_COMPOSITOR.reset();

    hyperwm_compositor::log!(Debug, "HyperWM has reached the end.");
    hyperwm_compositor::debug::log::logger::logger()
        .utils_logger()
        .flush();

    0
}
