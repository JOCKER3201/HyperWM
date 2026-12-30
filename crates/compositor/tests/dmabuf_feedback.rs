// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Synthetic format lists exercise the feedback policy without a DRM device or
// GPU. The feedback tests install synthetic tables in the protocol,
// send real requests on a raw client socket and decode the
// format table fds and tranche indices the server sends.
//
// The compositor's `quirks:skip_non_kms_dmabuf_formats` option is a slot the test owns, given to hyperwm-config's population hook (the hook the configuration manager installs).
// `make_window` creates the wl_surface resource, the window (`Window::create` with a `WaylandBackend`) and assigns the test monitor to it; the test `rebuilt_scanout_feedback_without_desktop_surface_falls_back_to_the_renderer` uses the surface without a window, where the scanout feedback of a rebuilt table falls back to the renderer tranche.
// The test output is not built: its render formats are read only when a session announces monitors (the `ready` handler), which these tests never emit; the monitor carries a null output.
// The config feedback tests run through the configuration manager on private Lua files (tests/lua_env) and the property refresher.
//
// The cases cover every feedback path, including
// the every-surface-feedback update of the scanout and renderer indices,
// whose window keeps its monitor across the rebuild.

use std::collections::BTreeMap;
use std::io::IoSliceMut;
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::rc::Rc;

use hyperwm_backend::backend::DrmFormat;
use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, MonitorWp};
use hyperwm_compositor::event::event_bus::reset_bus;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::protocols::core::compositor::{
    PROTO_COMPOSITOR, WlCompositorProtocol, WlSurfaceResource,
};
use hyperwm_compositor::protocols::linux_dmabuf::{
    DmabufFormatTable, DmabufFormatTableEntry, DmabufTranche, LinuxDmaBufV1Protocol,
    PROTO_LINUX_DMA,
};
use hyperwm_compositor::protocols::presentation_time::{PROTO_PRESENTATION, PresentationProtocol};
use hyperwm_compositor::protocols::wayland_protocol::IWaylandProtocol;
use hyperwm_drm::fourcc::{
    DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888, I915_FORMAT_MOD_X_TILED,
};
use hyperwm_protocols as server;
use hyperwm_utils::memory::{
    Sp, Up, Wp, make_shared, make_shared_cyclic, make_unique, make_unique_cyclic,
};
use hyperwm_wayland_server::{Client, Display};
use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags};

/// `ZWP_LINUX_DMABUF_FEEDBACK_V1_TRANCHE_FLAGS_SCANOUT`.
const TRANCHE_FLAGS_SCANOUT: u32 = 1;

const OPTION: &str = "quirks:skip_non_kms_dmabuf_formats";

/// `CDMABUFFormatTableTest`.
struct FormatTableTest {
    filtering: ConfigSlotRef,
}

impl FormatTableTest {
    /// `SetUp`.
    fn set_up() -> FormatTableTest {
        G_COMPOSITOR.set(make_unique(Compositor::new(true)));
        // The option's default (false).
        let filtering = ConfigSlot::shared(ConfigData::Bool(false), false);
        let slot = filtering.clone();
        // Every other option with its default, as the
        // configuration manager's values (a window reads them; unit window).
        let defaults: std::collections::HashMap<String, ConfigSlotRef> =
            hyperwm_compositor::config::values::hyperwm_values::all_config_values()
                .iter()
                .map(|v| {
                    (
                        v.name().to_string(),
                        hyperwm_compositor::config::typed_values::from_generic_value(v).slot(),
                    )
                })
                .collect();
        set_populate_hook(Some(Rc::new(move |name: &str| {
            if name == OPTION {
                return Some(slot.clone());
            }
            defaults.get(name).cloned()
        })));
        flush_caches();
        FormatTableTest { filtering }
    }

    /// `set_filtering`.
    fn set_filtering(&self, enabled: bool) {
        self.filtering.set_data(ConfigData::Bool(enabled));
    }

    /// `make_table`.
    fn make_table(&self, with_monitor: bool) -> Up<DmabufFormatTable> {
        let renderer = DmabufTranche {
            device: 1,
            formats: vec![
                DrmFormat {
                    drm_format: DRM_FORMAT_ARGB8888,
                    modifiers: vec![I915_FORMAT_MOD_X_TILED],
                },
                DrmFormat {
                    drm_format: DRM_FORMAT_XRGB8888,
                    modifiers: vec![I915_FORMAT_MOD_X_TILED, DRM_FORMAT_MOD_LINEAR],
                },
            ],
            ..DmabufTranche::default()
        };
        let mut monitors: Vec<(MonitorWp, DmabufTranche)> = Vec::new();
        if with_monitor {
            monitors.push((
                Wp::default(),
                DmabufTranche {
                    device: 1,
                    flags: TRANCHE_FLAGS_SCANOUT,
                    formats: vec![DrmFormat {
                        drm_format: DRM_FORMAT_XRGB8888,
                        modifiers: vec![I915_FORMAT_MOD_X_TILED],
                    }],
                    ..DmabufTranche::default()
                },
            ));
        }
        make_unique(DmabufFormatTable::new(renderer, monitors))
    }
}

impl Drop for FormatTableTest {
    /// `TearDown`.
    fn drop(&mut self) {
        set_populate_hook(None);
        flush_caches();
        G_COMPOSITOR.reset();
    }
}

/// `expect_formats`.
fn expect_formats(table: &DmabufFormatTable, tranche: &DmabufTranche, expected: &[(u32, u64)]) {
    assert!(table.table_fd.is_valid());
    let entries = read_table(&table.table_fd_owned(), table.table_size);
    let mut actual = Vec::new();
    for &index in &tranche.indices {
        assert!((index as usize) < entries.len());
        let entry = entries[index as usize];
        actual.push((entry.fmt, entry.modifier));
    }
    assert_eq!(actual, expected);
}

/// `pread` of a whole format table.
fn read_table(fd: &OwnedFd, size: usize) -> Vec<DmabufFormatTableEntry> {
    let mut bytes = vec![0u8; size];
    let read = rustix::io::pread(fd, &mut bytes, 0).expect("pread");
    assert_eq!(read, size);
    bytes
        .as_chunks::<{ DmabufFormatTableEntry::SIZE }>()
        .0
        .iter()
        .map(DmabufFormatTableEntry::from_bytes)
        .collect()
}

/// A duplicate of the table's read-only descriptor, for `pread`.
trait TableFd {
    fn table_fd_owned(&self) -> OwnedFd;
}

impl TableFd for DmabufFormatTable {
    fn table_fd_owned(&self) -> OwnedFd {
        let fd = self.table_fd.get();
        // SAFETY: the table owns the open descriptor while it lives.
        let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
        rustix::io::fcntl_dupfd_cloexec(borrowed, 0).expect("dup")
    }
}

fn all_renderer_formats() -> Vec<(u32, u64)> {
    vec![
        (DRM_FORMAT_ARGB8888, I915_FORMAT_MOD_X_TILED),
        (DRM_FORMAT_XRGB8888, I915_FORMAT_MOD_X_TILED),
        (DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR),
    ]
}

fn kms_formats() -> Vec<(u32, u64)> {
    vec![(DRM_FORMAT_XRGB8888, I915_FORMAT_MOD_X_TILED)]
}

#[test]
fn dmabuf_format_table_test_default_retains_alpha_for_opaque_only_kms() {
    let t = FormatTableTest::set_up();
    let table = t.make_table(true);
    expect_formats(&table, &table.renderer_tranche, &all_renderer_formats());
    let monitor_tranche = table.monitor_tranches.at(0).1;
    expect_formats(&table, &monitor_tranche, &kms_formats());
}

#[test]
fn dmabuf_format_table_test_explicit_filtering_requires_exact_format_and_modifier() {
    let t = FormatTableTest::set_up();
    t.set_filtering(true);
    let table = t.make_table(true);
    expect_formats(&table, &table.renderer_tranche, &kms_formats());
    let monitor_tranche = table.monitor_tranches.at(0).1;
    expect_formats(&table, &monitor_tranche, &kms_formats());
}

#[test]
fn dmabuf_format_table_test_disabling_filtering_restores_renderer_formats() {
    let t = FormatTableTest::set_up();
    t.set_filtering(true);
    t.set_filtering(false);
    let table = t.make_table(true);
    expect_formats(&table, &table.renderer_tranche, &all_renderer_formats());
}

#[test]
fn dmabuf_format_table_test_filtering_without_monitors_retains_renderer_formats() {
    let t = FormatTableTest::set_up();
    t.set_filtering(true);
    let table = t.make_table(false);
    expect_formats(&table, &table.renderer_tranche, &all_renderer_formats());
}

/// One decoded tranche: flags and (format, modifier) pairs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct FeedbackTranche {
    flags: u32,
    formats: Vec<(u32, u64)>,
}

/// `FeedbackState`.
#[derive(Default)]
struct FeedbackState {
    table: Vec<DmabufFormatTableEntry>,
    tranches: Vec<FeedbackTranche>,
    pending: FeedbackTranche,
    table_events: usize,
    done_events: usize,
}

/// `CDMABUFFeedbackTest`.
struct FeedbackTest {
    format: FormatTableTest,
    feedback: BTreeMap<u32, FeedbackState>,
    monitor: MonitorSp,
    surface: Sp<WlSurfaceResource>,
    window: hyperwm_compositor::desktop::desktop_types::WindowSp,
    display: Display,
    socket: Option<UnixStream>,
    client: Client,
    next_id: u32,
}

impl FeedbackTest {
    /// `SetUp`.
    fn set_up() -> FeedbackTest {
        let format = FormatTableTest::set_up();
        reset_bus();

        let display = Display::create().expect("wl_display_create");
        let compositor = G_COMPOSITOR.pin();
        compositor.wl_display.set(Some(display.clone()));
        compositor.wl_event_loop.set(Some(display.get_event_loop()));
        drop(compositor);
        let (server_socket, socket) = UnixStream::pair().expect("socketpair");
        let client = display
            .create_client(OwnedFd::from(server_socket))
            .expect("wl_client_create");

        let monitor = make_shared(Monitor::new(Sp::default()));
        monitor.self_.set(monitor.downgrade());
        PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
            WlCompositorProtocol::new(
                this,
                &server::wayland::WL_COMPOSITOR_INTERFACE,
                6,
                "compositor-test",
            )
        }));
        PROTO_PRESENTATION.set(make_unique_cyclic(|this| {
            PresentationProtocol::new(
                this,
                &server::presentation_time::WP_PRESENTATION_INTERFACE,
                2,
                "presentation-test",
            )
        }));
        PROTO_LINUX_DMA.set(make_unique_cyclic(|this| {
            LinuxDmaBufV1Protocol::new(
                this,
                &server::linux_dmabuf_v1::ZWP_LINUX_DMABUF_V1_INTERFACE,
                5,
                "dmabuf-feedback-test",
            )
        }));
        let proto = PROTO_LINUX_DMA.pin();
        proto.main_device.set(1);
        proto.format_table.set(format.make_table(true));
        {
            let table = proto.format_table.pin();
            let mut tranches = table.monitor_tranches.borrow_mut();
            tranches[0].0 = monitor.downgrade();
        }
        proto.bind_manager(&client, 5, 2);
        drop(proto);

        FeedbackTest {
            format,
            feedback: BTreeMap::new(),
            monitor,
            surface: Sp::null(),
            window: Sp::null(),
            display,
            socket: Some(socket),
            client,
            next_id: 3,
        }
    }

    /// `make_window`.
    fn make_window(&mut self) {
        use hyperwm_compositor::desktop::view::view::IView;
        use hyperwm_compositor::desktop::view::window::wayland_backend::WaylandBackend;
        use hyperwm_compositor::desktop::view::window::window::Window;
        use hyperwm_compositor::desktop::view::window::window_backend::IWindowBackend;

        self.make_surface();
        self.window = Window::create(hyperwm_utils::upcast!(
            make_unique_cyclic(|b| WaylandBackend::new(b, Sp::null())),
            dyn IWindowBackend
        ));
        self.window.monitor.set(self.monitor.downgrade());
        self.window.wl_surface().assign_with_owner(
            self.surface.clone(),
            hyperwm_utils::upcast!(self.window.clone(), dyn IView),
        );
    }

    /// The surface of `make_window` without its window (HyperWM's own tests).
    fn make_surface(&mut self) {
        let id = self.next_id;
        self.next_id += 1;
        let client = self.client.clone();
        self.surface = make_shared_cyclic(|this| {
            WlSurfaceResource::new(this, server::wayland::WlSurface::new(&client, 6, id))
        });
        self.surface.self_.set(self.surface.downgrade());
    }

    /// `bind_feedback`.
    fn bind_feedback(&mut self, surface: bool) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        let mut request = vec![2u32, 0, id];
        if surface {
            request.push(self.surface.resource_id());
        }
        request[1] = (((request.len() * 4) as u32) << 16) | if surface { 3 } else { 2 };
        let bytes: Vec<u8> = request.iter().flat_map(|w| w.to_ne_bytes()).collect();
        let sent = rustix::net::send(
            self.socket.as_ref().expect("socket"),
            &bytes,
            rustix::net::SendFlags::NOSIGNAL,
        )
        .expect("send");
        assert_eq!(sent, bytes.len());
        self.display.get_event_loop().dispatch(0).expect("dispatch");
        id
    }

    /// `rebuild`.
    fn rebuild(&self) {
        PROTO_LINUX_DMA.pin().reset_format_table();
    }

    /// `remove_monitor`.
    fn remove_monitor(&self) {
        PROTO_LINUX_DMA
            .pin()
            .format_table
            .pin()
            .monitor_tranches
            .clear();
        self.rebuild();
    }

    /// `read_feedback`.
    fn read_feedback(&mut self) {
        self.display.flush_clients();
        let mut wire: Vec<u32> = Vec::new();
        let mut fds: Vec<OwnedFd> = Vec::new();
        let socket = self.socket.as_ref().expect("socket");
        loop {
            let mut data = vec![0u8; 4096 * 4];
            let mut space = [MaybeUninit::<u8>::uninit(); rustix::cmsg_space!(ScmRights(16))];
            let mut control = RecvAncillaryBuffer::new(&mut space);
            let result = rustix::net::recvmsg(
                socket,
                &mut [IoSliceMut::new(&mut data)],
                &mut control,
                RecvFlags::DONTWAIT | RecvFlags::CMSG_CLOEXEC,
            );
            let msg = match result {
                Err(rustix::io::Errno::AGAIN) => break,
                Err(e) => panic!("recvmsg: {e}"),
                Ok(msg) => msg,
            };
            assert!(msg.bytes > 0);
            assert!(!msg.flags.contains(rustix::net::ReturnFlags::TRUNC));
            assert!(!msg.flags.contains(rustix::net::ReturnFlags::CTRUNC));
            assert_eq!(msg.bytes % 4, 0);
            wire.extend(
                data[..msg.bytes]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| u32::from_ne_bytes(*c)),
            );
            for cmsg in control.drain() {
                match cmsg {
                    RecvAncillaryMessage::ScmRights(received) => fds.extend(received),
                    _ => panic!("unexpected control message"),
                }
            }
        }

        let mut next_fd = 0usize;
        let mut offset = 0usize;
        while offset < wire.len() {
            assert!(offset + 2 <= wire.len());
            let id = wire[offset];
            let opcode = wire[offset + 1] & 0xFFFF;
            let words = ((wire[offset + 1] >> 16) / 4) as usize;
            assert!(words >= 2);
            assert!(offset + words <= wire.len());
            assert_ne!(id, 1, "Unexpected wl_display error");
            let feedback = self.feedback.entry(id).or_default();
            match opcode {
                0 => {
                    // done
                    feedback.done_events += 1;
                }
                1 => {
                    // format_table: the fd is delivered separately via SCM_RIGHTS.
                    assert_eq!(words, 3);
                    assert!(next_fd < fds.len());
                    let size = wire[offset + 2] as usize;
                    assert_eq!(size % DmabufFormatTableEntry::SIZE, 0);
                    feedback.table = read_table(&fds[next_fd], size);
                    next_fd += 1;
                    feedback.table_events += 1;
                }
                2 => {
                    // main_device starts a new set of tranches.
                    feedback.tranches.clear();
                    feedback.pending = FeedbackTranche::default();
                }
                3 => {
                    // tranche_done
                    let pending = std::mem::take(&mut feedback.pending);
                    feedback.tranches.push(pending);
                }
                4 => {
                    // tranche_target_device
                }
                5 => {
                    // tranche_formats: an array of uint16_t table indices.
                    assert!(words >= 3);
                    let size = wire[offset + 2] as usize;
                    assert_eq!(size % 2, 0);
                    assert_eq!(words, 3 + size.div_ceil(4));
                    let bytes: Vec<u8> = wire[offset + 3..offset + words]
                        .iter()
                        .flat_map(|w| w.to_ne_bytes())
                        .collect();
                    for i in (0..size).step_by(2) {
                        let index = u16::from_ne_bytes([bytes[i], bytes[i + 1]]) as usize;
                        assert!(index < feedback.table.len());
                        let entry = feedback.table[index];
                        feedback.pending.formats.push((entry.fmt, entry.modifier));
                    }
                }
                6 => {
                    // tranche_flags
                    assert_eq!(words, 3);
                    feedback.pending.flags = wire[offset + 2];
                }
                _ => panic!("Unexpected feedback opcode {opcode}"),
            }
            offset += words;
        }
        assert_eq!(next_fd, fds.len());
    }

    /// `expect_feedback`.
    fn expect_feedback(&self, id: u32, filtered: bool, scanout: bool) {
        let kms = kms_formats();
        let renderer = all_renderer_formats();
        let mut expected = Vec::new();
        if scanout {
            expected.push(FeedbackTranche {
                flags: TRANCHE_FLAGS_SCANOUT,
                formats: kms.clone(),
            });
        }
        expected.push(FeedbackTranche {
            flags: 0,
            formats: if filtered { kms } else { renderer },
        });
        assert_eq!(self.feedback[&id].tranches, expected);
    }

    fn set_filtering(&self, enabled: bool) {
        self.format.set_filtering(enabled);
    }
}

impl Drop for FeedbackTest {
    /// `TearDown`.
    fn drop(&mut self) {
        self.display.destroy_clients();
        self.surface = Sp::null();
        PROTO_LINUX_DMA.reset();
        PROTO_COMPOSITOR.reset();
        PROTO_PRESENTATION.reset();
        self.monitor = Sp::null();
        self.socket = None;
        reset_bus();
    }
}

/// The wl_surface's object id.
trait ResourceId {
    fn resource_id(&self) -> u32;
}

impl ResourceId for Sp<WlSurfaceResource> {
    fn resource_id(&self) -> u32 {
        self.id()
    }
}

#[test]
fn dmabuf_feedback_test_existing_and_new_feedback_use_matching_tables_when_shrinking_and_growing() {
    let mut t = FeedbackTest::set_up();
    let existing = t.bind_feedback(false);
    t.read_feedback();
    t.expect_feedback(existing, false, false);
    for filtered in [true, false] {
        t.set_filtering(filtered);
        t.rebuild();
        t.read_feedback();
        t.expect_feedback(existing, filtered, false);
        let fresh = t.bind_feedback(false);
        t.read_feedback();
        t.expect_feedback(fresh, filtered, false);
        assert_eq!(t.feedback[&existing].tranches, t.feedback[&fresh].tranches);
    }
    assert_eq!(t.feedback[&existing].table_events, 3);
    assert_eq!(t.feedback[&existing].done_events, 3);
}

#[test]
fn dmabuf_feedback_test_every_surface_feedback_gets_updated_scanout_and_renderer_indices() {
    let mut t = FeedbackTest::set_up();
    t.make_window();
    let first = t.bind_feedback(true);
    let second = t.bind_feedback(true);
    PROTO_LINUX_DMA
        .pin()
        .update_scanout_tranche(t.surface.clone(), t.monitor.clone());
    t.read_feedback();
    for id in [first, second] {
        t.expect_feedback(id, false, true);
    }

    for filtered in [true, false] {
        t.set_filtering(filtered);
        t.rebuild();
        t.read_feedback();
        for id in [first, second] {
            t.expect_feedback(id, filtered, true);
        }
    }
    for id in [first, second] {
        assert_eq!(t.feedback[&id].table_events, 3);
        assert_eq!(t.feedback[&id].done_events, 4);
    }
}

#[test]
fn dmabuf_feedback_test_removed_scanout_target_gets_complete_renderer_fallback() {
    let mut t = FeedbackTest::set_up();
    t.make_window();
    let id = t.bind_feedback(true);
    PROTO_LINUX_DMA
        .pin()
        .update_scanout_tranche(t.surface.clone(), t.monitor.clone());
    t.read_feedback();
    t.expect_feedback(id, false, true);
    t.remove_monitor();
    t.read_feedback();
    t.expect_feedback(id, false, false);
    assert_eq!(t.feedback[&id].table_events, 2);
    assert_eq!(t.feedback[&id].done_events, 3);
}

// Further tests (unit dmabuf-syncobj), expected values from the dmabuf protocol implementation.

#[test]
fn every_surface_feedback_gets_the_scanout_tranche() {
    let mut t = FeedbackTest::set_up();
    t.make_window();
    let first = t.bind_feedback(true);
    let second = t.bind_feedback(true);
    let default = t.bind_feedback(false);
    PROTO_LINUX_DMA
        .pin()
        .update_scanout_tranche(t.surface.clone(), t.monitor.clone());
    t.read_feedback();
    for id in [first, second] {
        t.expect_feedback(id, false, true);
        assert_eq!(t.feedback[&id].done_events, 2);
    }
    // The default feedback has no surface: untouched.
    t.expect_feedback(default, false, false);
    assert_eq!(t.feedback[&default].done_events, 1);
}

#[test]
fn rebuilt_scanout_feedback_without_desktop_surface_falls_back_to_the_renderer() {
    let mut t = FeedbackTest::set_up();
    t.make_surface();
    let id = t.bind_feedback(true);
    PROTO_LINUX_DMA
        .pin()
        .update_scanout_tranche(t.surface.clone(), t.monitor.clone());
    t.read_feedback();
    t.set_filtering(true);
    t.rebuild();
    t.read_feedback();
    t.expect_feedback(id, true, false);
    assert_eq!(t.feedback[&id].table_events, 2);
    assert_eq!(t.feedback[&id].done_events, 3);
}

#[test]
fn scanout_feedback_for_no_monitor_or_an_unknown_monitor_is_the_default() {
    let mut t = FeedbackTest::set_up();
    t.make_window();
    let id = t.bind_feedback(true);
    t.read_feedback();
    PROTO_LINUX_DMA
        .pin()
        .update_scanout_tranche(t.surface.clone(), Sp::null());
    t.read_feedback();
    t.expect_feedback(id, false, false);
    let other = make_shared(Monitor::new(Sp::default()));
    PROTO_LINUX_DMA
        .pin()
        .update_scanout_tranche(t.surface.clone(), other);
    t.read_feedback();
    t.expect_feedback(id, false, false);
    assert_eq!(t.feedback[&id].done_events, 3);
    assert_eq!(t.feedback[&id].table_events, 1);
}

#[test]
fn format_table_is_deduplicated_and_skips_linear_and_invalid_scanout_modifiers() {
    let _t = FormatTableTest::set_up();
    let renderer = DmabufTranche {
        device: 7,
        formats: vec![
            DrmFormat {
                drm_format: DRM_FORMAT_XRGB8888,
                modifiers: vec![
                    DRM_FORMAT_MOD_LINEAR,
                    I915_FORMAT_MOD_X_TILED,
                    DRM_FORMAT_MOD_LINEAR,
                ],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_ARGB8888,
                modifiers: vec![DRM_FORMAT_MOD_LINEAR],
            },
        ],
        ..DmabufTranche::default()
    };
    let scanout = DmabufTranche {
        device: 7,
        flags: TRANCHE_FLAGS_SCANOUT,
        formats: vec![
            DrmFormat {
                drm_format: DRM_FORMAT_XRGB8888,
                modifiers: vec![
                    hyperwm_drm::fourcc::DRM_FORMAT_MOD_INVALID,
                    DRM_FORMAT_MOD_LINEAR,
                    I915_FORMAT_MOD_X_TILED,
                ],
            },
            // NV12 is YUV: never re-advertised for scanout.
            DrmFormat {
                drm_format: hyperwm_drm::fourcc::DRM_FORMAT_NV12,
                modifiers: vec![I915_FORMAT_MOD_X_TILED],
            },
        ],
        ..DmabufTranche::default()
    };
    let table = DmabufFormatTable::new(renderer, vec![(Wp::default(), scanout)]);
    // Unique (format, modifier) pairs in insertion order.
    assert_eq!(table.table_size, 3 * DmabufFormatTableEntry::SIZE);
    assert_eq!(table.renderer_tranche.indices, vec![0, 1, 0, 2]);
    assert_eq!(table.monitor_tranches.at(0).1.indices, vec![1]);
    expect_formats(
        &table,
        &table.renderer_tranche,
        &[
            (DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR),
            (DRM_FORMAT_XRGB8888, I915_FORMAT_MOD_X_TILED),
            (DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR),
            (DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR),
        ],
    );
    assert!(!table.skip_non_kms_formats);
}

#[test]
fn format_table_entries_are_packed_sixteen_bytes() {
    let entry = DmabufFormatTableEntry {
        fmt: 0x3432_5258,
        modifier: 0x0100_0000_0000_0001,
    };
    let bytes = entry.to_bytes();
    assert_eq!(bytes.len(), 16);
    assert_eq!(&bytes[0..4], &0x3432_5258u32.to_ne_bytes());
    assert_eq!(&bytes[4..8], &[0, 0, 0, 0]);
    assert_eq!(&bytes[8..16], &0x0100_0000_0000_0001u64.to_ne_bytes());
    assert_eq!(DmabufFormatTableEntry::from_bytes(&bytes), entry);
}

#[test]
fn format_table_records_the_filtering_setting() {
    let t = FormatTableTest::set_up();
    t.set_filtering(true);
    assert!(t.make_table(true).skip_non_kms_formats);
    t.set_filtering(false);
    assert!(!t.make_table(true).skip_non_kms_formats);
}

#[test]
fn config_refresh_rebuilds_only_when_the_setting_changed() {
    let mut t = FeedbackTest::set_up();
    let id = t.bind_feedback(false);
    t.read_feedback();
    // Unchanged: nothing is sent.
    hyperwm_compositor::event::event_bus::bus()
        .events
        .config
        .props_refreshed
        .emit(false);
    t.read_feedback();
    assert_eq!(t.feedback[&id].done_events, 1);
    assert_eq!(t.feedback[&id].table_events, 1);

    t.set_filtering(true);
    hyperwm_compositor::event::event_bus::bus()
        .events
        .config
        .props_refreshed
        .emit(false);
    t.read_feedback();
    t.expect_feedback(id, true, false);
    assert_eq!(t.feedback[&id].done_events, 2);
    assert_eq!(t.feedback[&id].table_events, 2);
}

#[test]
fn config_refresh_before_initialization_and_after_destruction_is_safe() {
    let t = FeedbackTest::set_up();
    let protocol: Up<LinuxDmaBufV1Protocol> = make_unique_cyclic(|this| {
        LinuxDmaBufV1Protocol::new(
            this,
            &server::linux_dmabuf_v1::ZWP_LINUX_DMABUF_V1_INTERFACE,
            5,
            "uninitialized-dmabuf-test",
        )
    });
    let listener = protocol.config_refreshed.get().downgrade();
    assert!(!listener.expired());
    t.set_filtering(true);
    hyperwm_compositor::event::event_bus::bus()
        .events
        .config
        .props_refreshed
        .emit(false);
    drop(protocol);
    assert!(listener.expired());
    t.set_filtering(false);
    hyperwm_compositor::event::event_bus::bus()
        .events
        .config
        .props_refreshed
        .emit(false);
}

#[test]
fn main_device_is_reported() {
    let t = FeedbackTest::set_up();
    let _ = &t.monitor;
    assert_eq!(PROTO_LINUX_DMA.pin().get_main_device(), 1);
    assert!(PROTO_LINUX_DMA.pin().get_global().is_some());
    drop(t);
}

// ---------------------------------------------------------------------------
// The config feedback tests on Lua files: `set_runtime_filtering` writes the
// option into the user's `hyperwm.lua` (as the settings application does);
// the manager's watcher reloads on the change and schedules the property
// refresh, which `dispatch_refresh` runs on the event loop (tests/lua_env:
// private directories under the target's temporary directory).

mod lua_env;

mod config_feedback {
    use super::*;

    use std::time::Duration;

    use super::lua_env::LuaEnv;
    use hyperwm_compositor::config::config_manager::set_mgr;
    use hyperwm_compositor::config::config_value::ConfigValue;
    use hyperwm_compositor::config::manager::LuaConfigManager;
    use hyperwm_compositor::config::supplementary::jeremy::jeremy;
    use hyperwm_compositor::config::supplementary::prop_refresher::prop_refresher::refresher;
    use hyperwm_compositor::managers::event_loop::event_loop_manager::{
        EventLoopManager, G_EVENT_LOOP_MANAGER,
    };
    use hyperwm_utils::memory::Pinned;

    /// `CDMABUFConfigFeedbackTest`.
    struct ConfigFeedbackTest {
        t: FeedbackTest,
        manager: Pinned<LuaConfigManager>,
        env: LuaEnv,
    }

    impl ConfigFeedbackTest {
        /// `SetUp`.
        fn set_up() -> ConfigFeedbackTest {
            let env = LuaEnv::new("dmabuf-feedback");
            env.write_main("hyperwm.config{ quirks = { skip_non_kms_dmabuf_formats = false } }\n");
            let t = FeedbackTest::set_up();
            // The configuration manager replaces the test's storage of the
            // option.
            set_populate_hook(None);
            flush_caches();
            let display = t.display.clone();
            G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(
                &display,
                &display.get_event_loop(),
            ));
            let manager = env.start();
            // Whatever init scheduled runs before the test starts.
            display.get_event_loop().dispatch(0).expect("dispatch");
            assert!(!ConfigValue::<bool>::new(OPTION).get());
            ConfigFeedbackTest { t, manager, env }
        }

        /// `set_runtime_filtering`: writes the option into the user's file
        /// and lets the manager's watcher take the change (one reload) when
        /// the value changes.
        fn set_runtime_filtering(&self, enabled: bool) {
            let changes = ConfigValue::<bool>::new(OPTION).get() != enabled;
            self.env.write_main(&format!(
                "hyperwm.config{{ quirks = {{ skip_non_kms_dmabuf_formats = {enabled} }} }}\n"
            ));
            if changes {
                assert!(self.env.wait_for_watcher_reload(&self.manager));
            } else {
                // An unchanged file may still be reported; take what arrives.
                let _ = self
                    .env
                    .watcher_reloads_within(&self.manager, Duration::from_millis(500));
            }
            assert_eq!(ConfigValue::<bool>::new(OPTION).get(), enabled);
        }

        /// `dispatch_refresh`.
        fn dispatch_refresh(&mut self) {
            self.t
                .display
                .get_event_loop()
                .dispatch(0)
                .expect("dispatch");
            self.t.read_feedback();
        }
    }

    impl Drop for ConfigFeedbackTest {
        /// `TearDown`.
        fn drop(&mut self) {
            set_mgr(Up::null());
            jeremy::flush_cached_cfg_path();
            G_EVENT_LOOP_MANAGER.reset();
            hyperwm_compositor::lua::reset_engine();
        }
    }

    #[test]
    fn dmabuf_config_feedback_test_runtime_config_refreshes_both_directions_and_skips_unchanged_values()
     {
        let mut c = ConfigFeedbackTest::set_up();
        let id = c.t.bind_feedback(false);
        c.t.read_feedback();
        for filtered in [true, false] {
            let count = c.t.feedback[&id].done_events;
            c.set_runtime_filtering(filtered);
            c.dispatch_refresh();
            c.t.expect_feedback(id, filtered, false);
            assert_eq!(c.t.feedback[&id].done_events, count + 1);
            assert_eq!(c.t.feedback[&id].table_events, count + 1);

            c.set_runtime_filtering(filtered);
            c.dispatch_refresh();
            assert_eq!(c.t.feedback[&id].done_events, count + 1);
            assert_eq!(c.t.feedback[&id].table_events, count + 1);

            let fresh = c.t.bind_feedback(false);
            c.t.read_feedback();
            c.t.expect_feedback(fresh, filtered, false);
        }
    }

    #[test]
    fn dmabuf_config_feedback_test_first_reload_property_refresh_applies_changed_setting() {
        let mut c = ConfigFeedbackTest::set_up();
        let id = c.t.bind_feedback(false);
        c.t.read_feedback();
        // The reload completes (parsed values, the reloaded notification) and
        // its deferred property refresh applies the setting.
        c.set_runtime_filtering(true);
        assert!(refresher().pin().scheduled());
        c.dispatch_refresh();
        c.t.expect_feedback(id, true, false);
        assert_eq!(c.t.feedback[&id].done_events, 2);
        assert_eq!(c.t.feedback[&id].table_events, 2);
    }

    #[test]
    fn dmabuf_config_feedback_test_batched_changes_compare_against_applied_table() {
        let mut c = ConfigFeedbackTest::set_up();
        let id = c.t.bind_feedback(false);
        c.t.read_feedback();
        c.set_runtime_filtering(true);
        c.set_runtime_filtering(false);
        c.dispatch_refresh();
        c.t.expect_feedback(id, false, false);
        assert_eq!(c.t.feedback[&id].done_events, 1);
        assert_eq!(c.t.feedback[&id].table_events, 1);
    }

    #[test]
    fn dmabuf_config_feedback_test_monitor_rebuild_records_setting_before_deferred_refresh() {
        let mut c = ConfigFeedbackTest::set_up();
        let id = c.t.bind_feedback(false);
        c.t.read_feedback();
        c.set_runtime_filtering(true);
        c.t.remove_monitor();
        c.t.read_feedback();
        c.t.expect_feedback(id, false, false); // No KMS tranches remain, so retain all renderer formats.
        assert_eq!(c.t.feedback[&id].done_events, 2);
        c.dispatch_refresh();
        assert_eq!(c.t.feedback[&id].done_events, 2);
        assert_eq!(c.t.feedback[&id].table_events, 2);
    }

    #[test]
    fn dmabuf_config_feedback_test_refresh_before_initialization_and_after_destruction_is_safe() {
        let mut c = ConfigFeedbackTest::set_up();
        let protocol: Up<LinuxDmaBufV1Protocol> = make_unique_cyclic(|this| {
            LinuxDmaBufV1Protocol::new(
                this,
                &server::linux_dmabuf_v1::ZWP_LINUX_DMABUF_V1_INTERFACE,
                5,
                "uninitialized-dmabuf-test",
            )
        });
        let listener = protocol.config_refreshed.get().downgrade();
        assert!(!listener.expired());
        c.set_runtime_filtering(true);
        c.dispatch_refresh();
        drop(protocol);
        assert!(listener.expired());
        c.set_runtime_filtering(false);
        c.dispatch_refresh();
    }
}
