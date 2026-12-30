// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section
// "Screen sharing".
//
// Notes:
// - Clients and frames capture the object, so they are built with `make_shared_cyclic`; `destroy_client` and `destroy_frame` compare by address.
// - `capture_toplevel` with an unknown handle creates the frame without a session; it answers `failed`, as for a session that stopped, so the client's new id always has an object behind it.
// - HyperWM does not offer the kiosk window for capture (docs/KIOSK.md section 3): a kiosk window's handle answers as an unknown one.

use hyperwm_protocols::hyperwm_toplevel_export_v1 as export;
use hyperwm_protocols::wayland::WlShmFormat;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared_cyclic};
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::desktop_types::WindowSp;
use crate::desktop::state::view_state::view_state;
use crate::helpers::format::{drm_to_shm, get_pixel_format_from_drm, min_stride};
use crate::helpers::time::time::{SteadyTp, sec_nsec_steady, steady_now};
use crate::kiosk::kiosk_manager::is_kiosk_window;
use crate::log;
use crate::managers::screenshare::screenshare_frame::ScreenshareFrame;
use crate::managers::screenshare::screenshare_manager::{ScreenshareError, ScreenshareResult, mgr};
use crate::managers::screenshare::screenshare_session::ScreenshareSession;
use crate::protocols::foreign_toplevel_wlr::PROTO_FOREIGN_TOPLEVEL_WLR;
use crate::protocols::types::buffer::CompositorBufferReference;
use crate::protocols::types::wl_buffer::WlBufferResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::render::renderer::G_RENDERER;

/// The toplevel export client.
pub struct ToplevelExportClient {
    resource: Sp<export::HyperwmToplevelExportManagerV1>,
    self_: Mut<Wp<ToplevelExportClient>>,

    saved_client: Mut<Option<Client>>,
}

impl Object for ToplevelExportClient {}
hyperwm_utils::impl_castable!(ToplevelExportClient);

impl ToplevelExportClient {
    /// Creates the client for the manager resource.
    pub fn new(
        this: &Wp<ToplevelExportClient>,
        resource: Sp<export::HyperwmToplevelExportManagerV1>,
    ) -> ToplevelExportClient {
        let s = ToplevelExportClient {
            resource,
            self_: Mut::new(Wp::null()),
            saved_client: Mut::new(None),
        };
        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_TOPLEVEL_EXPORT.pin().destroy_client(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_TOPLEVEL_EXPORT.pin().destroy_client(&this);
            }
        });
        let t = this.clone();
        s.resource
            .set_capture_toplevel(move |_, frame, overlay_cursor, handle| {
                let window = view_state().query().handle(handle).run_window();
                t.pin().capture_toplevel(frame, overlay_cursor, window);
            });
        let t = this.clone();
        s.resource.set_capture_toplevel_with_wlr_toplevel_handle(
            move |_, frame, overlay_cursor, handle| {
                let window = match PROTO_FOREIGN_TOPLEVEL_WLR.try_pin() {
                    Some(proto) => proto.window_from_handle_resource(handle),
                    None => WindowSp::null(),
                };
                t.pin().capture_toplevel(frame, overlay_cursor, window);
            },
        );

        s.saved_client.set(Some(s.resource.client()));
        s
    }

    /// Captures the toplevel `handle` into the frame `frame`, with or without the cursor overlaid.
    fn capture_toplevel(&self, frame: u32, overlay_cursor: i32, handle: WindowSp) {
        // An unknown handle and the kiosk window get a failed frame (see the file header).
        let session = if !handle.valid() || is_kiosk_window(&handle) {
            log!(Err, "Couldn't capture (window doesn't exist)");
            Wp::null()
        } else {
            mgr()
                .pin()
                .get_managed_session_window(Some(self.resource.client()), handle)
        };

        // create a frame
        let resource = export::HyperwmToplevelExportFrameV1::new(
            &self.resource.client(),
            self.resource.version(),
            frame,
        );
        let pframe = make_shared_cyclic(|this| {
            ToplevelExportFrame::new(this, resource, session, overlay_cursor != 0)
        });
        PROTO_TOPLEVEL_EXPORT.pin().frames.push(pframe.clone());

        if !pframe.good() {
            log!(Err, "Couldn't alloc frame for sharing! (no memory)");
            self.resource.no_memory();
            PROTO_TOPLEVEL_EXPORT.pin().destroy_frame(&pframe);
            return;
        }

        pframe.client.set(self.self_.get());
        pframe.self_.set(pframe.downgrade());
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.valid() && self.resource.resource().is_some()
    }
}

/// The toplevel export frame.
pub struct ToplevelExportFrame {
    resource: Sp<export::HyperwmToplevelExportFrameV1>,
    self_: Mut<Wp<ToplevelExportFrame>>,
    client: Mut<Wp<ToplevelExportClient>>,

    session: Wp<ScreenshareSession>,
    frame: Mut<Up<ScreenshareFrame>>,

    buffer: Mut<CompositorBufferReference>,
    timestamp: Mut<SteadyTp>,
}

impl Object for ToplevelExportFrame {}
hyperwm_utils::impl_castable!(ToplevelExportFrame);

impl ToplevelExportFrame {
    /// Creates a frame for `session`, with or without the cursor overlaid.
    pub fn new(
        this: &Wp<ToplevelExportFrame>,
        resource: Sp<export::HyperwmToplevelExportFrameV1>,
        session: Wp<ScreenshareSession>,
        overlay_cursor: bool,
    ) -> ToplevelExportFrame {
        let s = ToplevelExportFrame {
            resource,
            self_: Mut::new(Wp::null()),
            client: Mut::new(Wp::null()),
            session,
            frame: Mut::new(Up::null()),
            buffer: Mut::new(CompositorBufferReference::default()),
            timestamp: Mut::new(SteadyTp::default()),
        };
        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_TOPLEVEL_EXPORT.pin().destroy_frame(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_TOPLEVEL_EXPORT.pin().destroy_frame(&this);
            }
        });
        let t = this.clone();
        s.resource.set_copy(move |_, res, ignore_damage| {
            ToplevelExportFrame::share_frame(&t, res, ignore_damage != 0);
        });

        if !s.session.valid() || !s.session.pin().is_active() {
            s.resource.send_failed();
            return s;
        }

        s.frame.set(s.session.pin().next_frame(overlay_cursor));

        let formats = s.session.pin().allowed_formats();
        if formats.is_empty() {
            log!(
                Err,
                "No format supported by renderer in toplevel export protocol"
            );
            s.resource.send_failed();
            return s;
        }

        let format = formats[0];
        let buf_size = s.frame.pin().buffer_size();

        let Some(pshminfo) = get_pixel_format_from_drm(format) else {
            log!(Err, "No pixel format for drm format");
            s.resource.send_failed();
            return s;
        };

        let stride = min_stride(pshminfo, buf_size.x as i32);
        s.resource.send_buffer(
            WlShmFormat(drm_to_shm(format)),
            buf_size.x as u32,
            buf_size.y as u32,
            stride as u32,
        );

        if format != hyperwm_drm::DRM_FORMAT_INVALID {
            s.resource
                .send_linux_dmabuf(format, buf_size.x as u32, buf_size.y as u32);
        }

        s.resource.send_buffer_done();
        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.valid() && self.resource.resource().is_some()
    }

    /// Handles share frame.
    fn share_frame(this: &Wp<ToplevelExportFrame>, buffer: &Resource, ignore_damage: bool) {
        let s = this.pin();
        if !s.good() {
            log!(Err, "No frame in shareFrame??");
            return;
        }

        if s.session.expired() || !s.session.pin().monitor().valid() {
            log!(Err, "Session stopped for frame {:x}", s.addr());
            s.resource.send_failed();
            return;
        }

        if s.buffer.borrow().buffer.valid() {
            log!(Err, "Buffer used in {:x}", s.addr());
            s.resource.error(
                export::HyperwmToplevelExportFrameV1Error::ALREADY_USED,
                "frame already used",
            );
            s.resource.send_failed();
            return;
        }

        let pbufferres = WlBufferResource::from_resource(buffer);
        if !pbufferres.valid() || !pbufferres.buffer.get().valid() {
            log!(Err, "Invalid buffer in {:x}", s.addr());
            s.resource.error(
                export::HyperwmToplevelExportFrameV1Error::INVALID_BUFFER,
                "invalid buffer",
            );
            s.resource.send_failed();
            return;
        }

        let pbuffer = pbufferres.buffer.get().lock();

        if ignore_damage && let Some(renderer) = G_RENDERER.try_pin() {
            renderer.damage_monitor(&s.session.pin().monitor());
        }

        let t = this.clone();
        let callback = ScreenshareFrame::make_callback(move |result| {
            let Some(s) = t.try_pin() else { return };
            if s.self_.expired() || !s.good() {
                return;
            }
            match result {
                ScreenshareResult::Copied => {
                    s.resource
                        .send_flags(export::HyperwmToplevelExportFrameV1Flags(0));
                    if !ignore_damage {
                        let damage = s.frame.pin().damage();
                        damage.for_each_rect(|rect| {
                            s.resource.send_damage(
                                rect.x1 as u32,
                                rect.y1 as u32,
                                (rect.x2 - rect.x1) as u32,
                                (rect.y2 - rect.y1) as u32,
                            );
                        });
                    }

                    let (sec, nsec) = sec_nsec_steady(&s.timestamp.get());
                    let tv_sec_hi = (sec >> 32) as u32;
                    let tv_sec_lo = (sec & 0xFFFF_FFFF) as u32;
                    s.resource.send_ready(tv_sec_hi, tv_sec_lo, nsec as u32);
                }
                ScreenshareResult::NotCopied => {
                    log!(Err, "Frame share failed in {:x}", s.addr());
                    s.resource.send_failed();
                }
                ScreenshareResult::Timestamp => s.timestamp.set(steady_now()),
            }
        });
        let error = s
            .frame
            .pin()
            .share(pbuffer.clone(), &Default::default(), callback);

        match error {
            ScreenshareError::None => s.buffer.set(CompositorBufferReference::new(pbuffer)),
            ScreenshareError::NoBuffer => s.resource.error(
                export::HyperwmToplevelExportFrameV1Error::INVALID_BUFFER,
                "invalid buffer",
            ),
            ScreenshareError::BufferSize | ScreenshareError::BufferFormat => {
                s.resource.send_failed()
            }
            ScreenshareError::Unknown | ScreenshareError::Stopped => s.resource.send_failed(),
        }
    }
}

/// The toplevel export protocol: its global and bound objects.
pub struct ToplevelExportProtocol {
    pub(crate) base: WaylandProtocolBase,

    clients: Mut<Vec<Sp<ToplevelExportClient>>>,
    frames: Mut<Vec<Sp<ToplevelExportFrame>>>,
}

impl Object for ToplevelExportProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(ToplevelExportProtocol: dyn IWaylandProtocol);

impl ToplevelExportProtocol {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ToplevelExportProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> ToplevelExportProtocol {
        ToplevelExportProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            clients: Mut::new(Vec::new()),
            frames: Mut::new(Vec::new()),
        }
    }

    /// Destroys the client.
    pub fn destroy_client(&self, client: &ToplevelExportClient) {
        self.frames
            .erase_if(|other| other.client.get().points_to(client));
        self.clients.erase_if(|other| other.points_to(client));
    }

    /// Destroys the frame.
    pub fn destroy_frame(&self, frame: &ToplevelExportFrame) {
        self.frames.erase_if(|other| other.points_to(frame));
    }

    /// The number of live frames (for tests).
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }
}

impl IWaylandProtocol for ToplevelExportProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let pclient = make_shared_cyclic(|this| {
            ToplevelExportClient::new(
                this,
                export::HyperwmToplevelExportManagerV1::new(client, ver, id),
            )
        });
        self.clients.push(pclient.clone());

        if !pclient.good() {
            log!(Debug, "Failed to bind client! (out of memory)");
            client.post_no_memory();
            self.clients.pop();
            return;
        }

        pclient.self_.set(pclient.downgrade());

        log!(Debug, "Bound client successfully!");
    }
}

global!(
    /// The process-wide `ToplevelExportProtocol` instance.
    pub static PROTO_TOPLEVEL_EXPORT: ToplevelExportProtocol
);
