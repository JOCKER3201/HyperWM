// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section
// "Screen sharing".
//
// The private constructors capture `this`, so the manager builds sessions with `make_unique_cyclic` and the four constructors are `new_monitor`, `new_region`, `new_window` and `new_workspace`; `init()` and the listeners get the weak `this` of the constructor.
// The client is an `Option<Client>` (identity and the permission subject); no client is `None`.
// The 500 ms stop timer's callback holds a weak pointer and the destructor removes the timer from the event loop.
// `calculate_constraints` leaves out an alpha format of 0 (the alpha format of a format has no alpha variant, e.g. for an ARGB8888 output) and the duplicates the 10-bit flip makes; advertising format 0 first would be wrong, since screencopy and toplevel export cannot describe it (every frame of such an output fails).
// The event socket's `screencast`/`screencastv2` lines print the type by name, the event bus carries its value (1 to 4).

use hyperwm_drm::{
    DRM_FORMAT_ARGB8888, DRM_FORMAT_ARGB2101010, DRM_FORMAT_XBGR2101010, DRM_FORMAT_XRGB2101010,
};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared, make_unique};
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_wayland_server::Client;

use crate::desktop::desktop_types::{MonitorSp, MonitorWp, WindowSp, WindowWp};
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric as _};
use crate::event::event_bus::bus;
use crate::helpers::format::{DrmFormatCode, alpha_format};
use crate::helpers::time::time::SteadyDur;
use crate::ipc::s2::s2 as socket2;
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::managers::screenshare::screenshare_frame::ScreenshareFrame;
use crate::managers::screenshare::screenshare_manager::{ScreenshareType, mgr};
use crate::managers::screenshare::workspace_capture_source::WorkspaceCaptureSource;
use crate::render::framebuffer::IFramebuffer;
use crate::render::renderer::G_RENDERER;
use crate::render::scene_resources::SceneResources;

/// The screenshare session events.
#[derive(Default)]
pub struct ScreenshareSessionEvents {
    pub stopped: SignalT<()>,
    pub constraints_changed: SignalT<()>,
}

/// The listeners of the screenshare session.
#[derive(Default)]
struct ScreenshareSessionListeners {
    monitor_destroyed: ListenerHandle,
    monitor_mode_changed: ListenerHandle,
    window_destroyed: ListenerHandle,
    window_size_changed: ListenerHandle,
    window_monitor_changed: ListenerHandle,
    workspace_changed: ListenerHandle,
}

/// The screenshare session.
pub struct ScreenshareSession {
    pub events: ScreenshareSessionEvents,

    pub(crate) self_: Mut<Wp<ScreenshareSession>>,
    pub(crate) stopped: Mut<bool>,

    pub(crate) type_: ScreenshareType,
    pub(crate) monitor: MonitorWp,
    pub(crate) window: WindowWp,
    pub(crate) workspace: Sp<WorkspaceCaptureSource>,
    /// The given capture area in logical coordinates (see
    /// xdg_output), scaled to pixels by `init()`.
    pub(crate) capture_box: Mut<CBox>,
    /// The capture area as the client asked for it, in logical coordinates
    /// (what the manager finds a managed region session by; see the
    /// manager's file header).
    pub(crate) requested_capture_box: CBox,

    pub(crate) client: Option<Client>,
    pub(crate) name: Mut<String>,

    pub(crate) formats: Mut<Vec<DrmFormatCode>>,
    pub(crate) buffer_size: Mut<Vector2D>,

    pub(crate) temp_fb: Mut<Sp<dyn IFramebuffer>>,
    pub(crate) scene_resources: Mut<Sp<SceneResources>>,

    pub(crate) share_stop_timer: Mut<Sp<EventLoopTimer>>,
    pub(crate) sharing: Mut<bool>,
    pub(crate) stale: Mut<bool>,

    listeners: Mut<ScreenshareSessionListeners>,
}

impl Object for ScreenshareSession {
    /// Releases the resources of the object.
    fn destructor(&self) {
        self.stop();
        let ptr = if self.type_ == ScreenshareType::Window && !self.window.expired() {
            self.window.addr()
        } else if self.monitor.expired() {
            0
        } else {
            self.monitor.addr()
        };
        log!(
            Trace,
            "Destroyed screenshare session for ({}): {}, {:x}",
            self.type_.name(),
            self.name.get(),
            ptr
        );

        // see the file header (the stop timer is removed with its session).
        let timer = self.share_stop_timer.get();
        if timer.valid()
            && let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin()
        {
            event_loop.remove_timer(timer);
        }
    }
}
hyperwm_utils::impl_castable!(ScreenshareSession);

impl ScreenshareSession {
    /// The member initialisers every constructor shares.
    fn base(type_: ScreenshareType, client: Option<Client>) -> ScreenshareSession {
        ScreenshareSession {
            events: ScreenshareSessionEvents::default(),
            self_: Mut::new(Wp::null()),
            stopped: Mut::new(false),
            type_,
            monitor: Wp::null(),
            window: Wp::null(),
            workspace: Sp::null(),
            capture_box: Mut::new(CBox::default()),
            requested_capture_box: CBox::default(),
            client,
            name: Mut::new(String::new()),
            formats: Mut::new(Vec::new()),
            buffer_size: Mut::new(Vector2D::new(0.0, 0.0)),
            temp_fb: Mut::new(Sp::null()),
            scene_resources: Mut::new(Sp::null()),
            share_stop_timer: Mut::new(Sp::null()),
            sharing: Mut::new(false),
            stale: Mut::new(false),
            listeners: Mut::new(ScreenshareSessionListeners::default()),
        }
    }

    pub(crate) fn new_monitor(
        this: &Wp<ScreenshareSession>,
        monitor: MonitorSp,
        client: Option<Client>,
    ) -> ScreenshareSession {
        let mut s = Self::base(ScreenshareType::Monitor, client);
        s.monitor = monitor.downgrade();
        if !s.monitor.valid() {
            return s;
        }

        s.init(this);
        s
    }

    pub(crate) fn new_window(
        this: &Wp<ScreenshareSession>,
        window: WindowSp,
        client: Option<Client>,
    ) -> ScreenshareSession {
        let mut s = Self::base(ScreenshareType::Window, client);
        s.window = window.downgrade();
        if !s.window.valid() {
            return s;
        }

        let t = this.clone();
        let window_destroyed = window.events.unmap.listen(move |_| {
            if let Some(this) = t.try_pin() {
                this.stop();
            }
        });
        let t = this.clone();
        let window_size_changed = window.events.resize.listen(move |_| {
            let Some(this) = t.try_pin() else { return };
            this.calculate_constraints();
            this.events.constraints_changed.emit(());
        });
        let t = this.clone();
        let window_monitor_changed = window.events.monitor_changed.listen(move |_| {
            let Some(this) = t.try_pin() else { return };
            let pmonitor = this.monitor();
            if !pmonitor.valid() {
                this.stop();
                return;
            }

            let tt = t.clone();
            let monitor_destroyed = pmonitor.events.disconnect.listen(move |_| {
                if let Some(this) = tt.try_pin() {
                    this.stop();
                }
            });
            let tt = t.clone();
            let monitor_mode_changed = pmonitor.events.mode_changed.listen(move |_| {
                let Some(this) = tt.try_pin() else { return };
                this.calculate_constraints();
                this.events.constraints_changed.emit(());
            });
            let old = {
                let mut l = this.listeners.borrow_mut(); // leaf
                (
                    std::mem::replace(&mut l.monitor_destroyed, monitor_destroyed),
                    std::mem::replace(&mut l.monitor_mode_changed, monitor_mode_changed),
                )
            };
            drop(old);

            this.calculate_constraints();
            this.events.constraints_changed.emit(());
        });
        {
            let mut l = s.listeners.borrow_mut(); // leaf
            l.window_destroyed = window_destroyed;
            l.window_size_changed = window_size_changed;
            l.window_monitor_changed = window_monitor_changed;
        }

        s.init(this);
        s
    }

    /// Creates a session for a region of a monitor.
    pub(crate) fn new_region(
        this: &Wp<ScreenshareSession>,
        monitor: MonitorSp,
        capture_region: CBox,
        client: Option<Client>,
    ) -> ScreenshareSession {
        let mut s = Self::base(ScreenshareType::Region, client);
        s.monitor = monitor.downgrade();
        s.capture_box.set(capture_region);
        s.requested_capture_box = capture_region;
        if !s.monitor.valid() {
            return s;
        }

        s.init(this);
        s
    }

    /// Creates a session for a workspace.
    pub(crate) fn new_workspace(
        this: &Wp<ScreenshareSession>,
        workspace: Sp<WorkspaceCaptureSource>,
        client: Option<Client>,
    ) -> ScreenshareSession {
        let mut s = Self::base(ScreenshareType::Workspace, client);
        s.workspace = workspace;

        let t = this.clone();
        let workspace_changed = s.workspace.changed.listen(move |_| {
            let Some(this) = t.try_pin() else { return };
            if this.stopped.get() {
                return;
            }

            let pmonitor = this.monitor();
            if !pmonitor.valid() {
                this.stop();
                return;
            }

            let tt = t.clone();
            let monitor_destroyed = pmonitor.events.disconnect.listen(move |_| {
                if let Some(this) = tt.try_pin() {
                    this.stop();
                }
            });
            let old = std::mem::replace(
                &mut this.listeners.borrow_mut().monitor_destroyed,
                monitor_destroyed,
            );
            drop(old);
            let old_size = this.buffer_size.get();
            this.calculate_constraints();
            if old_size != this.buffer_size.get() {
                this.events.constraints_changed.emit(());
            }

            pmonitor.schedule_frame_reason(
                hyperwm_backend::output::output::ScheduleFrameReason::NeedsFrame,
            );
            if let Some(renderer) = G_RENDERER.try_pin() {
                renderer.damage_monitor(&pmonitor);
            }
        });
        s.listeners.borrow_mut().workspace_changed = workspace_changed;

        s.init(this);
        s
    }

    pub fn stop(&self) {
        if self.stopped.get() {
            return;
        }
        self.stopped.set(true);

        self.screenshare_events(false);
        self.events.stopped.emit(());
    }

    /// Whether active.
    pub fn is_active(&self) -> bool {
        !self.stopped.get()
    }

    /// Whether stale.
    pub fn is_stale(&self) -> bool {
        self.stale.get()
    }

    fn init(&self, this: &Wp<ScreenshareSession>) {
        let pmonitor = self.monitor();
        if !pmonitor.valid() {
            self.stop();
            return;
        }

        let ptr = if self.type_ == ScreenshareType::Window && !self.window.expired() {
            self.window.addr()
        } else if self.monitor.expired() {
            0
        } else {
            self.monitor.addr()
        };
        log!(
            Trace,
            "Created screenshare session for ({}): {}, {:x}",
            self.type_.name(),
            self.name.get(),
            ptr
        );

        let t = this.clone();
        self.share_stop_timer.set(make_shared(EventLoopTimer::new(
            Some(SteadyDur::from_millis(500)),
            std::rc::Rc::new(move |_| {
                // if this fires, then it's been half a second since the last frame, so we aren't sharing
                if let Some(this) = t.try_pin() {
                    this.screenshare_events(false);
                }
            }),
        )));

        if let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() {
            event_loop.add_timer(self.share_stop_timer.get());
        }

        // scale capture box since it's in logical coords; round to integer pixel
        // dims so the buffer size matches the int32 size we send to the client
        self.capture_box
            .borrow_mut()
            .scale(pmonitor.scale.get() as f64)
            .round();

        let t = this.clone();
        let monitor_destroyed = pmonitor.events.disconnect.listen(move |_| {
            if let Some(this) = t.try_pin() {
                this.stop();
            }
        });
        let old = std::mem::replace(
            &mut self.listeners.borrow_mut().monitor_destroyed,
            monitor_destroyed,
        );
        drop(old);
        if self.type_ != ScreenshareType::Workspace {
            let t = this.clone();
            let monitor_mode_changed = pmonitor.events.mode_changed.listen(move |_| {
                let Some(this) = t.try_pin() else { return };
                this.calculate_constraints();
                this.events.constraints_changed.emit(());
            });
            let old = std::mem::replace(
                &mut self.listeners.borrow_mut().monitor_mode_changed,
                monitor_mode_changed,
            );
            drop(old);
        }

        self.calculate_constraints();
    }

    fn calculate_constraints(&self) {
        if self.type_ == ScreenshareType::Workspace {
            // Keep alpha available before removal so existing buffers can represent an empty source.
            self.formats.set(vec![DRM_FORMAT_ARGB8888]);
            self.buffer_size.set(self.workspace.buffer_size());
            self.name.set(self.workspace.name());
            let size = self.buffer_size.get();
            if size.x <= 0.0 || size.y <= 0.0 {
                self.stop();
            }
            return;
        }

        let pmonitor = self.monitor();
        if !pmonitor.valid() {
            self.stop();
            return;
        }

        // TODO: maybe support more that just monitor format in the future?
        let preferred = pmonitor.get_preferred_read_format();
        let mut formats = vec![alpha_format(preferred), preferred]; // some clients don't like alpha formats

        // TODO: hack, we can't bit flip so we'll format flip heh, GL_BGRA_EXT won't work here
        for format in &mut formats {
            if *format == DRM_FORMAT_XRGB2101010 || *format == DRM_FORMAT_ARGB2101010 {
                *format = DRM_FORMAT_XBGR2101010;
            }
        }

        // see the file header (no format 0, no duplicates).
        let mut unique: Vec<DrmFormatCode> = Vec::with_capacity(formats.len());
        for format in formats {
            if format != 0 && !unique.contains(&format) {
                unique.push(format);
            }
        }
        self.formats.set(unique);

        match self.type_ {
            ScreenshareType::Monitor => {
                self.buffer_size.set(pmonitor.transformed_size.get());
                self.name.set(pmonitor.name.get());
            }
            ScreenshareType::Window => {
                let window = self.window.pin();
                self.buffer_size.set(
                    (window.size(GeometricValueType::Current) * pmonitor.scale.get() as f64)
                        .round(),
                );
                self.name.set(window.metadata().title());
            }
            ScreenshareType::Region => {
                self.buffer_size.set(self.capture_box.get().size());
                self.name.set(pmonitor.name.get());
            }
            _ => {
                log!(Err, "Invalid share type?? This shouldn't happen");
                self.stop();
                return;
            }
        }

        log!(Trace, "constraints changed for {}", self.name.get());
    }

    pub(crate) fn screenshare_events(&self, start_sharing: bool) {
        self.stale.set(!start_sharing);
        if start_sharing && !self.sharing.get() {
            self.sharing.set(true);
            post_event("screencast", format!("1,{}", self.type_.name()));
            post_event(
                "screencastv2",
                format!("1,{},{}", self.type_.name(), self.name.get()),
            );
            log!(
                Info,
                "Started screenshare session for ({}): {}",
                self.type_.name(),
                self.name.get()
            );

            bus()
                .events
                .screenshare
                .state
                .emit((true, self.type_ as u8, self.name.get()));
        } else if !start_sharing && self.sharing.get() {
            self.sharing.set(false);
            post_event("screencast", format!("0,{}", self.type_.name()));
            post_event(
                "screencastv2",
                format!("0,{},{}", self.type_.name(), self.name.get()),
            );
            log!(
                Info,
                "Stopped screenshare session for ({}): {}",
                self.type_.name(),
                self.name.get()
            );

            bus()
                .events
                .screenshare
                .state
                .emit((false, self.type_ as u8, self.name.get()));
        }
    }

    pub fn allowed_formats(&self) -> Vec<DrmFormatCode> {
        self.formats.get()
    }

    pub fn buffer_size(&self) -> Vector2D {
        self.buffer_size.get()
    }

    /// The correct monitor based on the type.
    pub fn monitor(&self) -> MonitorSp {
        if self.type_ == ScreenshareType::Workspace {
            return self.workspace.monitor();
        }

        if self.type_ == ScreenshareType::Window && self.window.expired() {
            return Sp::null();
        }
        let mon = if self.type_ == ScreenshareType::Window {
            self.window.pin().monitor.get()
        } else {
            self.monitor.clone()
        };
        if mon.expired() {
            Sp::null()
        } else {
            mon.lock()
        }
    }

    pub fn next_frame(&self, overlay_cursor: bool) -> Up<ScreenshareFrame> {
        let frame = make_unique(ScreenshareFrame::new(
            self.self_.get(),
            overlay_cursor,
            !self.sharing.get(),
        ));
        frame.self_.set(frame.downgrade());

        mgr().pin().pending_frames.push(frame.downgrade());

        frame
    }

    /// The client that shares (read by the protocols).
    pub fn client(&self) -> Option<Client> {
        self.client.clone()
    }

    /// The share type (read by the protocols and tests).
    pub fn type_(&self) -> ScreenshareType {
        self.type_
    }

    /// Whether a copy started sharing and the stop timer has not fired since
    pub fn sharing(&self) -> bool {
        self.sharing.get()
    }
}

fn post_event(event: &str, data: String) {
    // the event socket is created at startup; `try_pin()` posts nothing where there is none (tests).
    if let Some(s) = socket2::sock().try_pin() {
        s.post_event(socket2::Event {
            event: event.to_string(),
            data,
        });
    }
}
