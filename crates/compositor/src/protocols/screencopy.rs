// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section
// "Screen sharing".
//
// Notes:
// - Clients and frames capture the object, so they are built with `make_shared_cyclic`; `destroy_client` and `destroy_frame` compare by address.
// - `error(-1, ...)` posts the error code `u32::MAX` (the same bits); client handles are the generated resource's `Client`.
// - HyperWM leaves kiosk outputs out of capture (docs/KIOSK.md section 3): `capture_output` and `capture_output_region` on a kiosk output answer as for an output without a monitor.
// - The region of `capture_output_region` is passed on unclipped (it is not clipped to the output).
// - `overlay_cursor` 0 means a picture without the software cursor: the monitor's frame draws the software cursor after the copy the capture reads (`Renderer::draw_deferred_elements`), and a capture with `overlay_cursor` 1 draws the cursor itself (`ScreenshareFrame::render_monitor`).

use hyperwm_protocols::wayland::WlShmFormat;
use hyperwm_protocols::wlr_screencopy_unstable_v1 as screencopy;
use hyperwm_utils::global;
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared_cyclic};
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::helpers::format::{drm_to_shm, get_pixel_format_from_drm, min_stride};
use crate::helpers::time::time::{SteadyTp, sec_nsec_steady, steady_now};
use crate::kiosk::kiosk_manager::output_capturable;
use crate::log;
use crate::managers::screenshare::screenshare_frame::ScreenshareFrame;
use crate::managers::screenshare::screenshare_manager::{ScreenshareError, ScreenshareResult, mgr};
use crate::managers::screenshare::screenshare_session::ScreenshareSession;
use crate::protocols::core::output::WlOutputResource;
use crate::protocols::types::buffer::CompositorBufferReference;
use crate::protocols::types::wl_buffer::WlBufferResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::render::renderer::G_RENDERER;

/// The screencopy client.
pub struct ScreencopyClient {
    resource: Sp<screencopy::ZwlrScreencopyManagerV1>,
    self_: Mut<Wp<ScreencopyClient>>,

    saved_client: Mut<Option<Client>>,
}

impl Object for ScreencopyClient {}
hyperwm_utils::impl_castable!(ScreencopyClient);

impl ScreencopyClient {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ScreencopyClient>,
        resource: Sp<screencopy::ZwlrScreencopyManagerV1>,
    ) -> ScreencopyClient {
        let s = ScreencopyClient {
            resource,
            self_: Mut::new(Wp::null()),
            saved_client: Mut::new(None),
        };
        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_SCREENCOPY.pin().destroy_client(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_SCREENCOPY.pin().destroy_client(&this);
            }
        });
        let t = this.clone();
        s.resource
            .set_capture_output(move |_, frame, overlay_cursor, output| {
                t.pin()
                    .capture_output(frame, overlay_cursor, output, CBox::default());
            });
        let t = this.clone();
        s.resource.set_capture_output_region(
            move |_, frame, overlay_cursor, output, x, y, w, h| {
                t.pin().capture_output(
                    frame,
                    overlay_cursor,
                    output,
                    CBox::new(x as f64, y as f64, w as f64, h as f64),
                );
            },
        );

        s.saved_client.set(Some(s.resource.client()));
        s
    }

    /// Captures an output (or a box of it) into the frame `frame`, with or without the cursor overlaid.
    fn capture_output(&self, frame: u32, overlay_cursor: i32, output: &Resource, box_: CBox) {
        let pmonitorres = WlOutputResource::from_resource(output);
        let pmonitor = if pmonitorres.valid() {
            pmonitorres.monitor.get().lock()
        } else {
            Sp::null()
        };
        // Kiosk outputs are not offered for capture (see the file header).
        if !pmonitor.valid() || !output_capturable(&pmonitor) {
            log!(
                Err,
                "Tried to capture invalid output/monitor in {:x}",
                self as *const Self as usize
            );
            self.resource.error(u32::MAX, "invalid output");
            return;
        }

        let client = Some(self.resource.client());
        let session = if box_.w == 0.0 && box_.h == 0.0 {
            mgr().pin().get_managed_session_monitor(client, pmonitor)
        } else {
            mgr()
                .pin()
                .get_managed_session_region(client, pmonitor, box_)
        };

        let resource = screencopy::ZwlrScreencopyFrameV1::new(
            &self.resource.client(),
            self.resource.version(),
            frame,
        );
        let pframe = make_shared_cyclic(|this| {
            ScreencopyFrame::new(this, resource, session, overlay_cursor != 0)
        });
        PROTO_SCREENCOPY.pin().frames.push(pframe.clone());

        if !pframe.good() {
            log!(Err, "Couldn't alloc frame for sharing! (no memory)");
            self.resource.no_memory();
            PROTO_SCREENCOPY.pin().destroy_frame(&pframe);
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

/// The screencopy frame.
pub struct ScreencopyFrame {
    resource: Sp<screencopy::ZwlrScreencopyFrameV1>,
    self_: Mut<Wp<ScreencopyFrame>>,
    client: Mut<Wp<ScreencopyClient>>,

    session: Wp<ScreenshareSession>,
    frame: Mut<Up<ScreenshareFrame>>,

    buffer: Mut<CompositorBufferReference>,
    timestamp: Mut<SteadyTp>,
    overlay_cursor: bool,
}

impl Object for ScreencopyFrame {}
hyperwm_utils::impl_castable!(ScreencopyFrame);

impl ScreencopyFrame {
    /// Creates a frame for `session`, with or without the cursor overlaid.
    pub fn new(
        this: &Wp<ScreencopyFrame>,
        resource: Sp<screencopy::ZwlrScreencopyFrameV1>,
        session: Wp<ScreenshareSession>,
        overlay_cursor: bool,
    ) -> ScreencopyFrame {
        let s = ScreencopyFrame {
            resource,
            self_: Mut::new(Wp::null()),
            client: Mut::new(Wp::null()),
            session,
            frame: Mut::new(Up::null()),
            buffer: Mut::new(CompositorBufferReference::default()),
            timestamp: Mut::new(SteadyTp::default()),
            overlay_cursor,
        };
        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_SCREENCOPY.pin().destroy_frame(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_SCREENCOPY.pin().destroy_frame(&this);
            }
        });
        let t = this.clone();
        s.resource.set_copy(move |_, res| {
            ScreencopyFrame::share_frame(&t, res, false);
        });
        let t = this.clone();
        s.resource.set_copy_with_damage(move |_, res| {
            ScreencopyFrame::share_frame(&t, res, true);
        });

        if !s.session.valid() || !s.session.pin().is_active() {
            s.resource.send_failed();
            return s;
        }

        s.frame.set(s.session.pin().next_frame(s.overlay_cursor));

        let formats = s.session.pin().allowed_formats();
        if formats.is_empty() {
            log!(
                Err,
                "No format supported by renderer in screencopy protocol"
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

        if s.resource.version() >= 3 {
            if format != hyperwm_drm::DRM_FORMAT_INVALID {
                s.resource
                    .send_linux_dmabuf(format, buf_size.x as u32, buf_size.y as u32);
            }

            s.resource.send_buffer_done();
        }

        s
    }

    /// Shares the frame into `buffer`, with or without damage.
    fn share_frame(this: &Wp<ScreencopyFrame>, buffer: &Resource, with_damage: bool) {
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
                screencopy::ZwlrScreencopyFrameV1Error::ALREADY_USED,
                "frame already used",
            );
            s.resource.send_failed();
            return;
        }

        let pbufferres = WlBufferResource::from_resource(buffer);
        if !pbufferres.valid() || !pbufferres.buffer.get().valid() {
            log!(Err, "Invalid buffer in {:x}", s.addr());
            s.resource.error(
                screencopy::ZwlrScreencopyFrameV1Error::INVALID_BUFFER,
                "invalid buffer",
            );
            s.resource.send_failed();
            return;
        }

        let pbuffer = pbufferres.buffer.get().lock();

        if !with_damage && let Some(renderer) = G_RENDERER.try_pin() {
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
                        .send_flags(screencopy::ZwlrScreencopyFrameV1Flags(0));
                    if with_damage {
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
                screencopy::ZwlrScreencopyFrameV1Error::INVALID_BUFFER,
                "invalid buffer",
            ),
            ScreenshareError::BufferSize | ScreenshareError::BufferFormat => {
                s.resource.send_failed()
            }
            ScreenshareError::Unknown | ScreenshareError::Stopped => s.resource.send_failed(),
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.valid() && self.resource.resource().is_some()
    }
}

/// The screencopy protocol: its global and bound objects.
pub struct ScreencopyProtocol {
    pub(crate) base: WaylandProtocolBase,

    frames: Mut<Vec<Sp<ScreencopyFrame>>>,
    clients: Mut<Vec<Sp<ScreencopyClient>>>,
}

impl Object for ScreencopyProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(ScreencopyProtocol: dyn IWaylandProtocol);

impl ScreencopyProtocol {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ScreencopyProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> ScreencopyProtocol {
        ScreencopyProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            frames: Mut::new(Vec::new()),
            clients: Mut::new(Vec::new()),
        }
    }

    /// Destroys the client.
    pub fn destroy_client(&self, client: &ScreencopyClient) {
        self.frames
            .erase_if(|other| other.client.get().points_to(client));
        self.clients.erase_if(|other| other.points_to(client));
    }

    /// Destroys the frame.
    pub fn destroy_frame(&self, frame: &ScreencopyFrame) {
        self.frames.erase_if(|other| other.points_to(frame));
    }

    /// The number of live frames (for tests).
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// The number of bound managers (for tests).
    pub fn client_count(&self) -> usize {
        self.clients.len()
    }
}

impl IWaylandProtocol for ScreencopyProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let pclient = make_shared_cyclic(|this| {
            ScreencopyClient::new(
                this,
                screencopy::ZwlrScreencopyManagerV1::new(client, ver, id),
            )
        });
        self.clients.push(pclient.clone());

        if !pclient.good() {
            log!(Debug, "Failed to bind client! (out of memory)");
            pclient.resource.no_memory();
            self.clients.pop();
            return;
        }

        pclient.self_.set(pclient.downgrade());

        log!(Debug, "Bound client successfully!");
    }
}

global!(
    /// The process-wide `ScreencopyProtocol` instance.
    pub static PROTO_SCREENCOPY: ScreencopyProtocol
);
