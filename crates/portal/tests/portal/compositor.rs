// The fake compositor of the portal's tests: HyperWM's Wayland server core
// with the server bindings of the protocol XML the portal uses, on its own
// thread, talking to the portal over a socketpair. It offers one output
// (DP-1, 64x32 at 60 Hz), two windows (kitty "Terminal", firefox "Web"),
// two workspaces ("1" and "dev") on DP-1, and answers every capture with
// frames whose first pixel tells which source and frame they are:
// 0xff000000 | (source << 16) | frame for outputs (source 1), regions (2),
// windows (3) and workspaces (4). What it receives is recorded in a shared
// log; commands from the test (key presses, input capture events, stopping
// a capture, failing copies or captures) arrive over a channel. Expected values in the tests come from
// the protocol XML and these fixed answers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use hyperwm_protocols::{
    ext_image_capture_source_v1 as ics, ext_image_copy_capture_v1 as icc, ext_workspace_v1 as ews,
    hyperwm_global_shortcuts_v1 as gs, hyperwm_input_capture_v1 as ic,
    hyperwm_toplevel_export_v1 as te, hyperwm_toplevel_mapping_v1 as tm,
    hyperwm_workspace_image_capture_source_v1 as wsrc, linux_dmabuf_v1 as dmabuf, wayland,
    wlr_foreign_toplevel_management_unstable_v1 as ftl, wlr_screencopy_unstable_v1 as sc,
    xdg_output_unstable_v1 as xo,
};
use hyperwm_utils::memory::{Object, Sp};
use hyperwm_wayland_server::shm::{self, ShmPool};
use hyperwm_wayland_server::{Display, Fixed, Global, Resource};

pub const OUTPUT_W: u32 = 64;
pub const OUTPUT_H: u32 = 32;
pub const WINDOW_W: u32 = 32;
pub const WINDOW_H: u32 = 16;
pub const WORKSPACE_W: u32 = 48;
pub const WORKSPACE_H: u32 = 24;
/// `wl_output.mode`'s refresh in mHz.
pub const REFRESH_MHZ: i32 = 60_000;
pub const WINDOWS: [(&str, &str); 2] = [("kitty", "Terminal"), ("firefox", "Web")];
/// The window addresses the toplevel mapping answers.
pub const WINDOW_ADDRESSES: [u64; 2] = [0x1_0000_5500, 0x5501];
pub const WORKSPACES: [&str; 2] = ["1", "dev"];
/// `DRM_FORMAT_XRGB8888`.
pub const XRGB8888: u32 = 0x3432_5258;
/// The fake DRM device of the dmabuf feedback (226:128).
pub const DMABUF_DEV: u64 = (226 << 8) | 128;
/// The modifiers the dmabuf feedback lists for XRGB8888.
pub const DMABUF_MODIFIERS: [u64; 2] = [0x0100_0000_0000_0001, 0];

/// The source numbers in the frames' first pixel.
pub const SOURCE_OUTPUT: u32 = 1;
pub const SOURCE_REGION: u32 = 2;
pub const SOURCE_WINDOW: u32 = 3;
pub const SOURCE_WORKSPACE: u32 = 4;

/// What the compositor saw.
#[derive(Default, Debug)]
pub struct ServerLog {
    pub output_captures: Vec<i32>,
    pub region_captures: Vec<(i32, i32, i32, i32, i32)>,
    pub window_captures: Vec<(i32, usize)>,
    pub workspace_sources: Vec<String>,
    pub icc_sessions: Vec<u32>,
    pub copies: u32,
    /// Copies answered with `failed` (Command::FailCopies).
    pub failed_copies: u32,
    /// Screencopy and toplevel export frames answered with `failed` when
    /// they were created (Command::FailCaptures).
    pub failed_captures: u32,
    pub dmabuf_buffers: Vec<(i32, i32, u32, u64)>,
    pub shortcuts: Vec<(String, String, String, String)>,
    pub ic_sessions: Vec<String>,
    pub ic_requests: Vec<String>,
    pub toplevel_binds: u32,
    pub toplevel_stops: u32,
}

pub type SharedServerLog = Arc<Mutex<ServerLog>>;

/// What the test can make the compositor do.
pub enum Command {
    PressShortcut(usize),
    ReleaseShortcut(usize),
    InputActivate {
        x: f64,
        y: f64,
    },
    InputDeactivate(u32),
    InputDisable,
    StopWorkspaceSession,
    OutputDone,
    /// The next n copies of screencopy and toplevel export frames answer
    /// `failed` (as HyperWM does when the source's size changed between the
    /// frame's `buffer` event and the copy).
    FailCopies(u32),
    /// The next n screencopy and toplevel export frames answer `failed`
    /// when they are created, without buffer events (as HyperWM does for a
    /// source whose capture stopped).
    FailCaptures(u32),
    Quit,
}

/// Options of the fake.
#[derive(Clone, Copy, Default)]
pub struct Features {
    pub dmabuf: bool,
    /// The dmabuf feedback's tranche lists only the first of
    /// DMABUF_MODIFIERS.
    pub single_modifier: bool,
    pub no_screencopy: bool,
}

pub struct FakeCompositor {
    pub log: SharedServerLog,
    commands: Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl FakeCompositor {
    /// Starts the compositor; returns it and the portal's end of the socket.
    pub fn start(features: Features) -> (FakeCompositor, OwnedFd) {
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let log: SharedServerLog = Arc::default();
        let (tx, rx) = channel();
        let l = log.clone();
        let fd: OwnedFd = ours.into();
        let thread = std::thread::Builder::new()
            .name("fake-compositor".into())
            .spawn(move || serve(fd, l, rx, features))
            .unwrap();
        (
            FakeCompositor {
                log,
                commands: tx,
                thread: Some(thread),
            },
            theirs.into(),
        )
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

impl Drop for FakeCompositor {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Pool(RefCell<ShmPool>);

struct ShmBuffer {
    pool: Rc<Pool>,
    offset: i32,
    width: i32,
    height: i32,
    stride: i32,
}

/// Every wrapper the compositor keeps alive (dropping one destroys its
/// resource), and the counters of its answers.
#[derive(Default)]
struct State {
    keep: RefCell<Vec<Rc<dyn std::any::Any>>>,
    outputs: RefCell<Vec<Sp<wayland::WlOutput>>>,
    toplevels: RefCell<Vec<(Sp<ftl::ZwlrForeignToplevelHandleV1>, usize)>>,
    workspaces: RefCell<Vec<(Sp<ews::ExtWorkspaceHandleV1>, usize)>>,
    sources: RefCell<HashMap<u32, String>>,
    icc_sessions: RefCell<Vec<Sp<icc::ExtImageCopyCaptureSessionV1>>>,
    shortcuts: RefCell<Vec<Sp<gs::HyperwmGlobalShortcutV1>>>,
    captures: RefCell<Vec<Sp<ic::HyperwmInputCaptureV1>>>,
    last_barrier: RefCell<u32>,
    frames: RefCell<u32>,
    fail_copies: RefCell<u32>,
    fail_captures: RefCell<u32>,
}

impl State {
    fn keep<T: Object>(&self, sp: Sp<T>) -> Sp<T> {
        self.keep.borrow_mut().push(Rc::new(sp.clone()));
        sp
    }

    fn next_frame(&self) -> u32 {
        let mut f = self.frames.borrow_mut();
        *f += 1;
        *f
    }

    /// Takes one of the failures `counter` still owes.
    fn take_failure(counter: &RefCell<u32>) -> bool {
        let mut left = counter.borrow_mut();
        if *left == 0 {
            return false;
        }
        *left -= 1;
        true
    }
}

fn fill(buffer: &Resource, value: u32) -> bool {
    let wrapper = wayland::WlBuffer::from_resource(buffer);
    let Some(info) = wrapper.data::<Rc<ShmBuffer>>() else {
        return false;
    };
    let pool = info.pool.0.borrow();
    shm::begin_access(&pool);
    for y in 0..info.height {
        for x in 0..info.width {
            let at = (info.offset + y * info.stride + x * 4) as usize;
            if at + 4 <= pool.len() {
                // SAFETY: inside the mapping (checked above), guarded
                // against truncation by begin_access.
                unsafe { std::ptr::write_unaligned(pool.data().add(at).cast::<u32>(), value) };
            }
        }
    }
    shm::end_access(&pool);
    true
}

fn pixel(source: u32, frame: u32) -> u32 {
    0xff00_0000 | (source << 16) | (frame & 0xffff)
}

#[allow(clippy::too_many_lines)]
fn install(
    display: &Display,
    state: &Rc<State>,
    log: &SharedServerLog,
    features: Features,
) -> Vec<Global> {
    let mut globals = Vec::new();

    // wl_output
    let s = state.clone();
    globals.push(
        Global::create(
            display,
            &wayland::WL_OUTPUT_INTERFACE,
            4,
            move |client, version, id| {
                let output = s.keep(wayland::WlOutput::new(client, version, id));
                output.send_geometry(
                    0,
                    0,
                    0,
                    0,
                    wayland::WlOutputSubpixel(0),
                    "make",
                    "model",
                    wayland::WlOutputTransform(0),
                );
                output.send_mode(
                    wayland::WlOutputMode(1),
                    OUTPUT_W as i32,
                    OUTPUT_H as i32,
                    REFRESH_MHZ,
                );
                output.send_scale(1);
                output.send_name("DP-1");
                output.send_done();
                s.outputs.borrow_mut().push(output);
            },
        )
        .unwrap(),
    );

    // zxdg_output_manager_v1
    let s = state.clone();
    globals.push(
        Global::create(
            display,
            &xo::ZXDG_OUTPUT_MANAGER_V1_INTERFACE,
            3,
            move |client, version, id| {
                let manager = s.keep(xo::ZxdgOutputManagerV1::new(client, version, id));
                let s2 = s.clone();
                manager.set_get_xdg_output(move |m, id, _output| {
                    let xdg = s2.keep(xo::ZxdgOutputV1::new(&m.client(), m.version(), id));
                    xdg.send_logical_position(0, 0);
                    xdg.send_logical_size(OUTPUT_W as i32, OUTPUT_H as i32);
                });
            },
        )
        .unwrap(),
    );

    // wl_shm
    let s = state.clone();
    globals.push(
        Global::create(
            display,
            &wayland::WL_SHM_INTERFACE,
            1,
            move |client, version, id| {
                let shm = s.keep(wayland::WlShm::new(client, version, id));
                let s2 = s.clone();
                shm.set_create_pool(move |r, id, fd, size| {
                    let pool = s2.keep(wayland::WlShmPool::new(&r.client(), r.version(), id));
                    let Ok(mapping) = ShmPool::map(fd, size as usize) else {
                        return;
                    };
                    let mapping = Rc::new(Pool(RefCell::new(mapping)));
                    let s3 = s2.clone();
                    pool.set_create_buffer(move |p, id, offset, width, height, stride, _format| {
                        let buffer = s3.keep(wayland::WlBuffer::new(&p.client(), p.version(), id));
                        buffer.set_data(Rc::new(ShmBuffer {
                            pool: mapping.clone(),
                            offset,
                            width,
                            height,
                            stride,
                        }));
                    });
                });
                shm.send_format(wayland::WlShmFormat::ARGB8888);
                shm.send_format(wayland::WlShmFormat::XRGB8888);
            },
        )
        .unwrap(),
    );

    // zwlr_foreign_toplevel_manager_v1
    let s = state.clone();
    let l = log.clone();
    globals.push(
        Global::create(
            display,
            &ftl::ZWLR_FOREIGN_TOPLEVEL_MANAGER_V1_INTERFACE,
            3,
            move |client, version, id| {
                l.lock().unwrap().toplevel_binds += 1;
                let manager = s.keep(ftl::ZwlrForeignToplevelManagerV1::new(client, version, id));
                let l2 = l.clone();
                manager.set_stop(move |_| l2.lock().unwrap().toplevel_stops += 1);
                for (index, (app_id, title)) in WINDOWS.iter().enumerate() {
                    let handle = s.keep(ftl::ZwlrForeignToplevelHandleV1::new(client, version, 0));
                    manager.send_toplevel(&handle);
                    handle.send_title(title);
                    handle.send_app_id(app_id);
                    handle.send_done();
                    s.toplevels.borrow_mut().push((handle, index));
                }
            },
        )
        .unwrap(),
    );

    // hyperwm_toplevel_mapping_manager_v1
    let s = state.clone();
    globals.push(
        Global::create(
            display,
            &tm::HYPERWM_TOPLEVEL_MAPPING_MANAGER_V1_INTERFACE,
            1,
            move |client, version, id| {
                let manager = s.keep(tm::HyperwmToplevelMappingManagerV1::new(
                    client, version, id,
                ));
                let s2 = s.clone();
                manager.set_get_window_for_toplevel_wlr(move |m, id, toplevel| {
                    let handle = s2.keep(tm::HyperwmToplevelWindowMappingHandleV1::new(
                        &m.client(),
                        m.version(),
                        id,
                    ));
                    let index = s2
                        .toplevels
                        .borrow()
                        .iter()
                        .find(|(h, _)| h.resource().is_some_and(|r| r.id() == toplevel.id()))
                        .map(|(_, i)| *i);
                    match index {
                        Some(i) => {
                            let address = WINDOW_ADDRESSES[i];
                            handle.send_window_address((address >> 32) as u32, address as u32);
                        }
                        None => handle.send_failed(),
                    }
                });
            },
        )
        .unwrap(),
    );

    if !features.no_screencopy {
        // zwlr_screencopy_manager_v1
        let s = state.clone();
        let l = log.clone();
        globals.push(
            Global::create(
                display,
                &sc::ZWLR_SCREENCOPY_MANAGER_V1_INTERFACE,
                3,
                move |client, version, id| {
                    let manager = s.keep(sc::ZwlrScreencopyManagerV1::new(client, version, id));
                    let s2 = s.clone();
                    let l2 = l.clone();
                    manager.set_capture_output(move |m, frame_id, overlay_cursor, _output| {
                        l2.lock().unwrap().output_captures.push(overlay_cursor);
                        capture_frame(&s2, &l2, m, frame_id, OUTPUT_W, OUTPUT_H, SOURCE_OUTPUT);
                    });
                    let s2 = s.clone();
                    let l2 = l.clone();
                    manager.set_capture_output_region(
                        move |m, frame_id, overlay_cursor, _output, x, y, w, h| {
                            l2.lock()
                                .unwrap()
                                .region_captures
                                .push((overlay_cursor, x, y, w, h));
                            capture_frame(&s2, &l2, m, frame_id, w as u32, h as u32, SOURCE_REGION);
                        },
                    );
                },
            )
            .unwrap(),
        );
    }

    // hyperwm_toplevel_export_manager_v1
    let s = state.clone();
    let l = log.clone();
    globals.push(
        Global::create(
            display,
            &te::HYPERWM_TOPLEVEL_EXPORT_MANAGER_V1_INTERFACE,
            2,
            move |client, version, id| {
                let manager = s.keep(te::HyperwmToplevelExportManagerV1::new(client, version, id));
                let s2 = s.clone();
                let l2 = l.clone();
                manager.set_capture_toplevel_with_wlr_toplevel_handle(
                    move |m, frame_id, overlay_cursor, handle| {
                        let index = s2
                            .toplevels
                            .borrow()
                            .iter()
                            .find(|(h, _)| h.resource().is_some_and(|r| r.id() == handle.id()))
                            .map_or(usize::MAX, |(_, i)| *i);
                        l2.lock()
                            .unwrap()
                            .window_captures
                            .push((overlay_cursor, index));
                        let frame = s2.keep(te::HyperwmToplevelExportFrameV1::new(
                            &m.client(),
                            m.version(),
                            frame_id,
                        ));
                        if State::take_failure(&s2.fail_captures) {
                            l2.lock().unwrap().failed_captures += 1;
                            frame.send_failed();
                            return;
                        }
                        frame.send_buffer(
                            wayland::WlShmFormat::XRGB8888,
                            WINDOW_W,
                            WINDOW_H,
                            WINDOW_W * 4,
                        );
                        frame.send_linux_dmabuf(XRGB8888, WINDOW_W, WINDOW_H);
                        frame.send_buffer_done();
                        let s3 = s2.clone();
                        let l3 = l2.clone();
                        frame.set_copy(move |f, buffer, _ignore_damage| {
                            if State::take_failure(&s3.fail_copies) {
                                l3.lock().unwrap().failed_copies += 1;
                                f.send_failed();
                                return;
                            }
                            let n = s3.next_frame();
                            fill(buffer, pixel(SOURCE_WINDOW, n));
                            l3.lock().unwrap().copies += 1;
                            f.send_damage(0, 0, WINDOW_W, WINDOW_H);
                            f.send_flags(te::HyperwmToplevelExportFrameV1Flags(0));
                            f.send_ready(0, n, 250);
                        });
                    },
                );
            },
        )
        .unwrap(),
    );

    // ext_workspace_manager_v1
    let s = state.clone();
    globals.push(
        Global::create(
            display,
            &ews::EXT_WORKSPACE_MANAGER_V1_INTERFACE,
            1,
            move |client, version, id| {
                let manager = s.keep(ews::ExtWorkspaceManagerV1::new(client, version, id));
                let group = s.keep(ews::ExtWorkspaceGroupHandleV1::new(client, version, 0));
                manager.send_workspace_group(&group);
                // One client: every output is the portal's.
                for output in s.outputs.borrow().iter() {
                    group.send_output_enter(output);
                }
                for (index, name) in WORKSPACES.iter().enumerate() {
                    let ws = s.keep(ews::ExtWorkspaceHandleV1::new(client, version, 0));
                    manager.send_workspace(&ws);
                    ws.send_id(&format!("ws-{index}"));
                    ws.send_name(name);
                    group.send_workspace_enter(&ws);
                    s.workspaces.borrow_mut().push((ws, index));
                }
                manager.send_done();
            },
        )
        .unwrap(),
    );

    // hyperwm_workspace_image_capture_source_manager_v1
    let s = state.clone();
    let l = log.clone();
    globals.push(
        Global::create(
            display,
            &wsrc::HYPERWM_WORKSPACE_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE,
            1,
            move |client, version, id| {
                let manager = s.keep(wsrc::HyperwmWorkspaceImageCaptureSourceManagerV1::new(
                    client, version, id,
                ));
                let s2 = s.clone();
                let l2 = l.clone();
                manager.set_create_source(move |m, source_id, workspace, _mode| {
                    let name = s2
                        .workspaces
                        .borrow()
                        .iter()
                        .find(|(w, _)| w.resource().is_some_and(|r| r.id() == workspace.id()))
                        .map_or(String::new(), |(_, i)| WORKSPACES[*i].to_owned());
                    let source = s2.keep(ics::ExtImageCaptureSourceV1::new(
                        &m.client(),
                        m.version(),
                        source_id,
                    ));
                    if let Some(r) = source.resource() {
                        s2.sources.borrow_mut().insert(r.id(), name.clone());
                    }
                    l2.lock().unwrap().workspace_sources.push(name);
                });
            },
        )
        .unwrap(),
    );

    // ext_image_copy_capture_manager_v1
    let s = state.clone();
    let l = log.clone();
    globals.push(
        Global::create(
            display,
            &icc::EXT_IMAGE_COPY_CAPTURE_MANAGER_V1_INTERFACE,
            1,
            move |client, version, id| {
                let manager = s.keep(icc::ExtImageCopyCaptureManagerV1::new(client, version, id));
                let s2 = s.clone();
                let l2 = l.clone();
                manager.set_create_session(move |m, session_id, _source, options| {
                    l2.lock().unwrap().icc_sessions.push(options.0);
                    let session = s2.keep(icc::ExtImageCopyCaptureSessionV1::new(
                        &m.client(),
                        m.version(),
                        session_id,
                    ));
                    session.send_buffer_size(WORKSPACE_W, WORKSPACE_H);
                    session.send_shm_format(wayland::WlShmFormat::XRGB8888);
                    session.send_done();
                    s2.icc_sessions.borrow_mut().push(session.clone());
                    let s3 = s2.clone();
                    let l3 = l2.clone();
                    session.set_create_frame(move |sess, frame_id| {
                        let frame = s3.keep(icc::ExtImageCopyCaptureFrameV1::new(
                            &sess.client(),
                            sess.version(),
                            frame_id,
                        ));
                        let attached: Rc<RefCell<Option<Resource>>> = Rc::default();
                        let a = attached.clone();
                        frame.set_attach_buffer(move |_, buffer| {
                            *a.borrow_mut() = Some(buffer.clone())
                        });
                        let s4 = s3.clone();
                        let l4 = l3.clone();
                        frame.set_capture(move |f| {
                            let n = s4.next_frame();
                            if let Some(buffer) = attached.borrow().as_ref() {
                                fill(buffer, pixel(SOURCE_WORKSPACE, n));
                            }
                            l4.lock().unwrap().copies += 1;
                            f.send_transform(wayland::WlOutputTransform(0));
                            f.send_damage(0, 0, WORKSPACE_W as i32, WORKSPACE_H as i32);
                            f.send_presentation_time(0, n, 125);
                            f.send_ready();
                        });
                    });
                });
            },
        )
        .unwrap(),
    );

    // hyperwm_global_shortcuts_manager_v1
    let s = state.clone();
    let l = log.clone();
    globals.push(
        Global::create(
            display,
            &gs::HYPERWM_GLOBAL_SHORTCUTS_MANAGER_V1_INTERFACE,
            1,
            move |client, version, id| {
                let manager = s.keep(gs::HyperwmGlobalShortcutsManagerV1::new(
                    client, version, id,
                ));
                let s2 = s.clone();
                let l2 = l.clone();
                manager.set_register_shortcut(
                    move |m, shortcut_id, sid, app_id, description, trigger| {
                        l2.lock().unwrap().shortcuts.push((
                            sid.to_owned(),
                            app_id.to_owned(),
                            description.to_owned(),
                            trigger.to_owned(),
                        ));
                        let shortcut = s2.keep(gs::HyperwmGlobalShortcutV1::new(
                            &m.client(),
                            m.version(),
                            shortcut_id,
                        ));
                        s2.shortcuts.borrow_mut().push(shortcut);
                    },
                );
            },
        )
        .unwrap(),
    );

    // hyperwm_input_capture_manager_v1
    let s = state.clone();
    let l = log.clone();
    globals.push(
        Global::create(
            display,
            &ic::HYPERWM_INPUT_CAPTURE_MANAGER_V1_INTERFACE,
            2,
            move |client, version, id| {
                let manager = s.keep(ic::HyperwmInputCaptureManagerV1::new(client, version, id));
                let s2 = s.clone();
                let l2 = l.clone();
                manager.set_create_session(move |m, session_id, handle| {
                    l2.lock().unwrap().ic_sessions.push(handle.to_owned());
                    let capture = s2.keep(ic::HyperwmInputCaptureV1::new(
                        &m.client(),
                        m.version(),
                        session_id,
                    ));
                    let l3 = l2.clone();
                    capture.set_clear_barriers(move |_| {
                        l3.lock().unwrap().ic_requests.push("clear".into())
                    });
                    let l3 = l2.clone();
                    let s3 = s2.clone();
                    capture.set_add_barrier(move |_, zone_set, id, x1, y1, x2, y2| {
                        *s3.last_barrier.borrow_mut() = id;
                        l3.lock()
                            .unwrap()
                            .ic_requests
                            .push(format!("add {zone_set} {id} {x1} {y1} {x2} {y2}"));
                    });
                    let l3 = l2.clone();
                    capture
                        .set_enable(move |_| l3.lock().unwrap().ic_requests.push("enable".into()));
                    let l3 = l2.clone();
                    capture.set_disable(move |_| {
                        l3.lock().unwrap().ic_requests.push("disable".into())
                    });
                    let l3 = l2.clone();
                    capture.set_release(move |_, activation, x, y| {
                        l3.lock().unwrap().ic_requests.push(format!(
                            "release {activation} {} {}",
                            x.to_f64(),
                            y.to_f64()
                        ));
                    });
                    let eis = rustix::fs::memfd_create("fake-eis", rustix::fs::MemfdFlags::CLOEXEC)
                        .unwrap();
                    capture.send_eis_fd(std::os::fd::AsFd::as_fd(&eis));
                    s2.captures.borrow_mut().push(capture);
                });
            },
        )
        .unwrap(),
    );

    if features.dmabuf {
        let s = state.clone();
        let l = log.clone();
        globals.push(
            Global::create(
                display,
                &dmabuf::ZWP_LINUX_DMABUF_V1_INTERFACE,
                4,
                move |client, version, id| {
                    let manager = s.keep(dmabuf::ZwpLinuxDmabufV1::new(client, version, id));
                    let s2 = s.clone();
                    manager.set_get_default_feedback(move |m, feedback_id| {
                        let feedback = s2.keep(dmabuf::ZwpLinuxDmabufFeedbackV1::new(
                            &m.client(),
                            m.version(),
                            feedback_id,
                        ));
                        let mut table = Vec::new();
                        for modifier in DMABUF_MODIFIERS {
                            table.extend_from_slice(&XRGB8888.to_ne_bytes());
                            table.extend_from_slice(&0u32.to_ne_bytes());
                            table.extend_from_slice(&modifier.to_ne_bytes());
                        }
                        let fd = rustix::fs::memfd_create(
                            "fake-format-table",
                            rustix::fs::MemfdFlags::CLOEXEC,
                        )
                        .unwrap();
                        rustix::io::write(&fd, &table).unwrap();
                        feedback
                            .send_format_table(std::os::fd::AsFd::as_fd(&fd), table.len() as u32);
                        feedback.send_main_device(&DMABUF_DEV.to_ne_bytes());
                        feedback.send_tranche_target_device(&DMABUF_DEV.to_ne_bytes());
                        let listed: &[u16] = if features.single_modifier {
                            &[0]
                        } else {
                            &[0, 1]
                        };
                        let indices: Vec<u8> =
                            listed.iter().flat_map(|i| i.to_ne_bytes()).collect();
                        feedback.send_tranche_formats(&indices);
                        feedback
                            .send_tranche_flags(dmabuf::ZwpLinuxDmabufFeedbackV1TrancheFlags(0));
                        feedback.send_tranche_done();
                        feedback.send_done();
                    });
                    let s2 = s.clone();
                    let l2 = l.clone();
                    manager.set_create_params(move |m, params_id| {
                        let params = s2.keep(dmabuf::ZwpLinuxBufferParamsV1::new(
                            &m.client(),
                            m.version(),
                            params_id,
                        ));
                        let modifier: Rc<RefCell<u64>> = Rc::default();
                        let md = modifier.clone();
                        params.set_add(move |_, _fd, _plane, _offset, _stride, hi, lo| {
                            *md.borrow_mut() = ((hi as u64) << 32) | lo as u64;
                        });
                        let s3 = s2.clone();
                        let l3 = l2.clone();
                        params.set_create_immed(
                            move |p, buffer_id, width, height, format, _flags| {
                                l3.lock().unwrap().dmabuf_buffers.push((
                                    width,
                                    height,
                                    format,
                                    *modifier.borrow(),
                                ));
                                s3.keep(wayland::WlBuffer::new(&p.client(), 1, buffer_id));
                            },
                        );
                    });
                },
            )
            .unwrap(),
        );
    }

    globals
}

fn capture_frame(
    state: &Rc<State>,
    log: &SharedServerLog,
    manager: &sc::ZwlrScreencopyManagerV1,
    frame_id: u32,
    width: u32,
    height: u32,
    source: u32,
) {
    let frame = state.keep(sc::ZwlrScreencopyFrameV1::new(
        &manager.client(),
        manager.version(),
        frame_id,
    ));
    if State::take_failure(&state.fail_captures) {
        log.lock().unwrap().failed_captures += 1;
        frame.send_failed();
        return;
    }
    frame.send_buffer(wayland::WlShmFormat::XRGB8888, width, height, width * 4);
    frame.send_linux_dmabuf(XRGB8888, width, height);
    frame.send_buffer_done();
    let s = state.clone();
    let l = log.clone();
    let copy = move |f: &sc::ZwlrScreencopyFrameV1, buffer: &Resource| {
        if State::take_failure(&s.fail_copies) {
            l.lock().unwrap().failed_copies += 1;
            f.send_failed();
            return;
        }
        let n = s.next_frame();
        fill(buffer, pixel(source, n));
        l.lock().unwrap().copies += 1;
        f.send_flags(sc::ZwlrScreencopyFrameV1Flags(0));
        f.send_damage(0, 0, width, height);
        f.send_ready(0, n, 500);
    };
    let c = copy.clone();
    frame.set_copy(move |f, buffer| c(f, buffer));
    frame.set_copy_with_damage(move |f, buffer| copy(f, buffer));
}

fn serve(fd: OwnedFd, log: SharedServerLog, commands: Receiver<Command>, features: Features) {
    let display = Display::create().unwrap();
    let state = Rc::new(State::default());
    let _globals = install(&display, &state, &log, features);
    let _client = display.create_client(fd).unwrap();

    loop {
        let _ = display.get_event_loop().dispatch(5);
        display.flush_clients();
        while let Ok(command) = commands.try_recv() {
            match command {
                Command::PressShortcut(i) => {
                    if let Some(s) = state.shortcuts.borrow().get(i) {
                        s.send_pressed(0, 7, 0);
                    }
                }
                Command::ReleaseShortcut(i) => {
                    if let Some(s) = state.shortcuts.borrow().get(i) {
                        s.send_released(0, 8, 0);
                    }
                }
                Command::InputActivate { x, y } => {
                    let barrier = *state.last_barrier.borrow();
                    if let Some(c) = state.captures.borrow().last() {
                        c.send_activated(9, Fixed::from_f64(x), Fixed::from_f64(y), barrier);
                    }
                }
                Command::InputDeactivate(id) => {
                    if let Some(c) = state.captures.borrow().last() {
                        c.send_deactivated(id);
                    }
                }
                Command::InputDisable => {
                    if let Some(c) = state.captures.borrow().last() {
                        c.send_disabled();
                    }
                }
                Command::StopWorkspaceSession => {
                    if let Some(s) = state.icc_sessions.borrow().last() {
                        s.send_stopped();
                    }
                }
                Command::OutputDone => {
                    for o in state.outputs.borrow().iter() {
                        o.send_done();
                    }
                }
                Command::FailCopies(n) => *state.fail_copies.borrow_mut() = n,
                Command::FailCaptures(n) => *state.fail_captures.borrow_mut() = n,
                Command::Quit => {
                    // Closes the portal's socket.
                    display.destroy_clients();
                    display.destroy();
                    return;
                }
            }
            display.flush_clients();
        }
    }
}
