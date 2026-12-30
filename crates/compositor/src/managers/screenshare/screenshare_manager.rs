// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section
// "Screen sharing".
//
// `mgr()` returns the global manager: the compositor's startup sets `G_SCREENSHARE_MANAGER` right after the renderer and teardown resets it right before the renderer (unset before startup and after teardown).
// The event socket's `screencast` lines print `ScreenshareType` with `name()`; the event bus and hyperwm-embed's `Event::Screencast` carry its value.
// The new session variants for a monitor, a monitor and region, a window and a workspace are `new_session_monitor`, `new_session_region`, `new_session_window`, `new_session_workspace`; the managed session lookups are `get_managed_session_*` likewise.
// A managed session is an `Up<ManagedSession>`; its stopped listener captures a weak pointer to the entry.
// A managed session also stops when its client is destroyed, so the entry, its stop timer and its temporary framebuffer go with the client.
// A client is an `Option<Client>`; no client is `None`.
// A managed region session is found by comparing the requested logical box with the session's capture box; comparing with the capture box that `init()` has scaled to pixels would never match on an output whose scale is not 1: every `capture_output_region` frame would make a new managed session that lives until its client goes (a session, a timer and a full monitor redraw per frame, `screencast` start and stop events for each); the session keeps the box it was asked for and is found by it.

use std::rc::Rc;

use hyperwm_utils::global;
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Global, Mut, Object, Up, Wp, make_unique, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::Client;

use crate::desktop::desktop_types::{MonitorSp, WindowSp};
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric as _};
use crate::desktop::view::window::window::WindowState;
use crate::log;
use crate::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionAllowMode, DynamicPermissionType, G_DYNAMIC_PERMISSION_MANAGER,
};
use crate::managers::screenshare::cursorshare_session::CursorshareSession;
use crate::managers::screenshare::screenshare_frame::ScreenshareFrame;
use crate::managers::screenshare::screenshare_session::ScreenshareSession;
use crate::managers::screenshare::workspace_capture_source::WorkspaceCaptureSource;
use crate::protocols::core::seat::WlPointerResource;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

/// The screenshare type.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScreenshareType {
    /// No share.
    #[default]
    None = 0,
    /// A monitor.
    Monitor,
    /// A window.
    Window,
    /// A region of a monitor.
    Region,
    /// A workspace.
    Workspace,
}

impl ScreenshareType {
    pub fn name(self) -> &'static str {
        match self {
            ScreenshareType::Monitor => "monitor",
            ScreenshareType::Window => "window",
            ScreenshareType::Region => "region",
            ScreenshareType::Workspace => "workspace",
            ScreenshareType::None => "ERR NONE",
        }
    }
}

impl std::fmt::Display for ScreenshareType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// The screenshare error.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreenshareError {
    /// No error.
    #[default]
    None = 0,
    /// An unknown error.
    Unknown,
    /// The session stopped.
    Stopped,
    /// There is no buffer.
    NoBuffer,
    /// The buffer size does not fit.
    BufferSize,
    /// The buffer format does not fit.
    BufferFormat,
}

/// The screenshare result.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenshareResult {
    /// The frame was copied.
    Copied = 0,
    /// The frame was not copied.
    NotCopied,
    /// The frame's ready timestamp.
    Timestamp,
}

/// The callback of a screenshare frame (see screenshare_frame.rs).
pub type ScreenshareCallback = Rc<dyn Fn(ScreenshareResult)>;
/// The source box callback.
pub type SourceBoxCallback = Rc<dyn Fn() -> CBox>;

/// The output copy fb state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutputCopyFbState {
    pub active_sessions: u32,
    pub sharing_sessions: u32,
    pub pending_frames: u32,
    pub monitor_sessions: u32,
    pub region_sessions: u32,
    pub pending_monitor_frames: u32,
    pub pending_region_frames: u32,
    pub pending_window_frames: u32,
}

impl OutputCopyFbState {
    pub fn needs_copy_fb(&self) -> bool {
        self.pending_frames > 0
    }
}

/// The managed session.
pub struct ManagedSession {
    pub session: Up<ScreenshareSession>,
    stopped_listener: Mut<ListenerHandle>,
    /// The client's destroy listener (see the file header).
    client_destroyed: Mut<ListenerHandle>,
}

impl Object for ManagedSession {}
hyperwm_utils::impl_castable!(ManagedSession);

impl ManagedSession {
    fn new(session: Up<ScreenshareSession>) -> ManagedSession {
        ManagedSession {
            session,
            stopped_listener: Mut::new(ListenerHandle::default()),
            client_destroyed: Mut::new(ListenerHandle::default()),
        }
    }
}

/// The screenshare manager.
#[derive(Default)]
pub struct ScreenshareManager {
    pub sessions: Mut<Vec<Wp<ScreenshareSession>>>,
    pub cursor_sessions: Mut<Vec<Wp<CursorshareSession>>>,
    pub pending_frames: Mut<Vec<Wp<ScreenshareFrame>>>,
    pub managed_sessions: Mut<Vec<Up<ManagedSession>>>,
}

impl Object for ScreenshareManager {}
hyperwm_utils::impl_castable!(ScreenshareManager);

impl ScreenshareManager {
    pub fn new() -> ScreenshareManager {
        ScreenshareManager::default()
    }

    pub fn on_output_commit(&self, monitor: &MonitorSp, copy_fb_prepared: bool) {
        self.sessions.erase_if(|session| session.expired());

        // if no pending frames, and no sessions are sharing, then unblock ds
        if self.pending_frames.is_empty() {
            for session in self.sessions.snapshot() {
                let session = session.pin();
                if !session.stopped.get() && session.sharing.get() {
                    return;
                }
            }

            return; // nothing to share
        }

        for frame in self.pending_frames.snapshot() {
            if frame.expired() {
                continue;
            }
            let frame = frame.pin();
            if !frame.shared.get() || frame.done() {
                continue;
            }

            let session = frame.session.pin();
            if session.monitor() != *monitor {
                continue;
            }

            if !copy_fb_prepared && session.type_ != ScreenshareType::Workspace {
                continue;
            }

            if session.type_ == ScreenshareType::Window {
                let geometry = session
                    .window
                    .pin()
                    .geometric_box(GeometricValueType::Current);
                if geometry
                    .intersection(&CBox::from_pos_size(
                        monitor.position.get(),
                        monitor.size.get(),
                    ))
                    .empty()
                {
                    continue;
                }
            }
            drop(session);

            frame.copy();
        }

        let finished: Vec<Wp<ScreenshareFrame>> = self
            .pending_frames
            .snapshot()
            .into_iter()
            .filter(|frame| frame.expired() || frame.pin().done())
            .collect();
        self.pending_frames
            .erase_if(|frame| finished.iter().any(|f| f == frame));
    }

    pub fn new_session_monitor(
        &self,
        client: Option<Client>,
        monitor: MonitorSp,
    ) -> Up<ScreenshareSession> {
        if !monitor.valid() || !monitor_state().contains(&monitor) {
            log!(Err, "Client requested sharing of a monitor that is gone");
            return Up::null();
        }

        let session =
            make_unique_cyclic(|this| ScreenshareSession::new_monitor(this, monitor, client));

        session.self_.set(session.downgrade());
        self.sessions.push(session.downgrade());

        session
    }

    /// Creates a session for a region of a monitor.
    pub fn new_session_region(
        &self,
        client: Option<Client>,
        monitor: MonitorSp,
        capture_region: CBox,
    ) -> Up<ScreenshareSession> {
        if !monitor.valid() || !monitor_state().contains(&monitor) {
            log!(Err, "Client requested sharing of a monitor that is gone");
            return Up::null();
        }

        let session = make_unique_cyclic(|this| {
            ScreenshareSession::new_region(this, monitor, capture_region, client)
        });

        session.self_.set(session.downgrade());
        self.sessions.push(session.downgrade());

        session
    }

    pub fn new_session_window(
        &self,
        client: Option<Client>,
        window: WindowSp,
    ) -> Up<ScreenshareSession> {
        if !window.valid() || !window.mapped() {
            log!(
                Err,
                "Client requested sharing of window that is gone or not shareable!"
            );
            return Up::null();
        }

        let session =
            make_unique_cyclic(|this| ScreenshareSession::new_window(this, window, client));

        session.self_.set(session.downgrade());
        self.sessions.push(session.downgrade());

        session
    }

    /// Creates a session for a workspace.
    pub fn new_session_workspace(
        &self,
        client: Option<Client>,
        workspace: hyperwm_utils::memory::Sp<WorkspaceCaptureSource>,
    ) -> Up<ScreenshareSession> {
        if !workspace.valid() {
            log!(
                Err,
                "Client requested sharing of workspace that is gone or not shareable!"
            );
            return Up::null();
        }

        let session =
            make_unique_cyclic(|this| ScreenshareSession::new_workspace(this, workspace, client));

        session.self_.set(session.downgrade());
        self.sessions.push(session.downgrade());

        session
    }

    pub fn new_cursor_session(
        &self,
        client: Option<Client>,
        pointer: Wp<WlPointerResource>,
    ) -> Up<CursorshareSession> {
        let session = make_unique_cyclic(|this| CursorshareSession::new(this, client, pointer));

        session.self_.set(session.downgrade());
        self.cursor_sessions.push(session.downgrade());

        session
    }

    pub fn get_managed_session_monitor(
        &self,
        client: Option<Client>,
        monitor: MonitorSp,
    ) -> Wp<ScreenshareSession> {
        self.get_managed_session(
            ScreenshareType::Monitor,
            client,
            monitor,
            WindowSp::null(),
            hyperwm_utils::memory::Sp::null(),
            CBox::default(),
        )
    }

    /// Gets the managed session of a region of a monitor.
    pub fn get_managed_session_region(
        &self,
        client: Option<Client>,
        monitor: MonitorSp,
        capture_box: CBox,
    ) -> Wp<ScreenshareSession> {
        self.get_managed_session(
            ScreenshareType::Region,
            client,
            monitor,
            WindowSp::null(),
            hyperwm_utils::memory::Sp::null(),
            capture_box,
        )
    }

    pub fn get_managed_session_window(
        &self,
        client: Option<Client>,
        window: WindowSp,
    ) -> Wp<ScreenshareSession> {
        self.get_managed_session(
            ScreenshareType::Window,
            client,
            MonitorSp::null(),
            window,
            hyperwm_utils::memory::Sp::null(),
            CBox::default(),
        )
    }

    /// Gets the managed session of a workspace.
    pub fn get_managed_session_workspace(
        &self,
        client: Option<Client>,
        workspace: hyperwm_utils::memory::Sp<WorkspaceCaptureSource>,
    ) -> Wp<ScreenshareSession> {
        self.get_managed_session(
            ScreenshareType::Workspace,
            client,
            MonitorSp::null(),
            WindowSp::null(),
            workspace,
            CBox::default(),
        )
    }

    /// Gets the managed session of a share type, client and source (private).
    fn get_managed_session(
        &self,
        type_: ScreenshareType,
        client: Option<Client>,
        monitor: MonitorSp,
        window: WindowSp,
        ws: hyperwm_utils::memory::Sp<WorkspaceCaptureSource>,
        capture_box: CBox,
    ) -> Wp<ScreenshareSession> {
        if type_ == ScreenshareType::None {
            return Wp::null();
        }

        let found = self.managed_sessions.with(|managed_sessions| {
            managed_sessions
                .iter()
                .find(|managed| {
                    Self::managed_matches(
                        managed,
                        type_,
                        &client,
                        &monitor,
                        &window,
                        &ws,
                        &capture_box,
                    )
                })
                .map(|managed| managed.session.downgrade())
        });
        if let Some(found) = found {
            return found;
        }

        let session = match type_ {
            ScreenshareType::Monitor => make_unique_cyclic(|this| {
                ScreenshareSession::new_monitor(this, monitor, client.clone())
            }),
            ScreenshareType::Window => make_unique_cyclic(|this| {
                ScreenshareSession::new_window(this, window, client.clone())
            }),
            ScreenshareType::Workspace => make_unique_cyclic(|this| {
                ScreenshareSession::new_workspace(this, ws, client.clone())
            }),
            ScreenshareType::Region => make_unique_cyclic(|this| {
                ScreenshareSession::new_region(this, monitor, capture_box, client.clone())
            }),
            ScreenshareType::None => return Wp::null(),
        };

        if !session.is_active() {
            return Wp::null();
        }

        session.self_.set(session.downgrade());
        self.sessions.push(session.downgrade());

        let managed = make_unique(ManagedSession::new(session));
        let managed_ref = managed.downgrade();
        self.managed_sessions.push(managed);

        let m = managed_ref.clone();
        let stopped_listener = managed_ref.pin().session.events.stopped.listen(move |_| {
            let Some(managed) = m.try_pin() else { return };
            let session = managed.session.downgrade();
            drop(managed);
            if let Some(mgr) = mgr().try_pin() {
                mgr.managed_sessions
                    .erase_if(|s| s.valid() && s.session == session);
            }
        });
        managed_ref.pin().stopped_listener.set(stopped_listener);

        // see the file header (managed sessions stop with their client).
        if let Some(client) = &client {
            let session = managed_ref.pin().session.downgrade();
            let client_destroyed = client.events().destroy.listen(move |_| {
                if let Some(session) = session.try_pin() {
                    session.stop();
                }
            });
            managed_ref.pin().client_destroyed.set(client_destroyed);
        }

        managed_ref.pin().session.downgrade()
    }

    /// The predicate that finds a managed session.
    fn managed_matches(
        managed: &ManagedSession,
        type_: ScreenshareType,
        client: &Option<Client>,
        monitor: &MonitorSp,
        window: &WindowSp,
        ws: &hyperwm_utils::memory::Sp<WorkspaceCaptureSource>,
        capture_box: &CBox,
    ) -> bool {
        let session = &managed.session;
        if session.client != *client || session.type_ != type_ {
            return false;
        }

        match type_ {
            ScreenshareType::Monitor => session.monitor == *monitor,
            ScreenshareType::Window => session.window == *window,
            ScreenshareType::Workspace => session.workspace == *ws,
            // see the file header (a region is found by the box the client asked for).
            ScreenshareType::Region => {
                session.monitor == *monitor && session.requested_capture_box == *capture_box
            }
            ScreenshareType::None => false,
        }
    }

    /// Whether output being ssd.
    pub fn is_output_being_ssd(&self, monitor: &MonitorSp) -> bool {
        self.sessions.snapshot().iter().any(|s| {
            let Some(s) = s.try_pin() else {
                return false;
            };
            s.is_active()
                && (s.type_ == ScreenshareType::Monitor || s.type_ == ScreenshareType::Region)
                && s.monitor == *monitor
        })
    }

    /// Whether recording blocks direct scanout on the monitor.
    pub fn is_output_ds_blocked(&self, monitor: &MonitorSp) -> bool {
        if self.pending_frames.snapshot().iter().any(|frame| {
            let Some(frame) = frame.try_pin() else {
                return false;
            };
            !frame.done()
                && frame.shared.get()
                && frame.session.pin().type_ == ScreenshareType::Workspace
                && frame.session.pin().monitor() == *monitor
        }) {
            return true;
        }

        self.sessions.snapshot().iter().any(|s| {
            let Some(s) = s.try_pin() else {
                return false;
            };
            s.is_active() && !s.is_stale() && s.monitor() == *monitor
        })
    }

    pub fn output_needs_copy_fb(&self, monitor: &MonitorSp) -> bool {
        self.output_copy_fb_state(monitor).needs_copy_fb()
    }

    pub fn output_copy_fb_state(&self, monitor: &MonitorSp) -> OutputCopyFbState {
        let mut state = OutputCopyFbState::default();

        for session in self.sessions.snapshot() {
            let Some(session) = session.try_pin() else {
                continue;
            };
            if !session.is_active()
                || (session.type_ != ScreenshareType::Monitor
                    && session.type_ != ScreenshareType::Region)
                || session.monitor != *monitor
            {
                continue;
            }

            state.active_sessions += 1;
            if session.sharing.get() {
                state.sharing_sessions += 1;
            }

            if session.type_ == ScreenshareType::Monitor {
                state.monitor_sessions += 1;
            } else if session.type_ == ScreenshareType::Region {
                state.region_sessions += 1;
            }
        }

        for frame in self.pending_frames.snapshot() {
            let Some(frame) = frame.try_pin() else {
                continue;
            };
            if frame.done() || !frame.shared.get() || frame.session.pin().monitor() != *monitor {
                continue;
            }

            match frame.session.pin().type_ {
                ScreenshareType::Monitor => {
                    state.pending_frames += 1;
                    state.pending_monitor_frames += 1;
                }
                ScreenshareType::Region => {
                    state.pending_frames += 1;
                    state.pending_region_frames += 1;
                }
                ScreenshareType::Window => {
                    state.pending_frames += 1;
                    state.pending_window_frames += 1;
                }
                _ => {}
            }
        }

        state
    }

    pub fn needs_workspace_capture_snapshot(&self, window: &WindowSp) -> bool {
        use hyperwm_protocols::hyperwm_workspace_image_capture_source_v1::HyperwmWorkspaceImageCaptureSourceManagerV1CaptureMode as CaptureMode;

        if !window.valid()
            || !window.mapped()
            || window.is_hidden()
            || window
                .rule_applicator
                .no_screen_share()
                .borrow()
                .value_or_default()
        {
            return false;
        }

        let monitor = window.monitor.get().lock();
        if !monitor.valid() {
            return false;
        }

        let includes_window = |session: &Wp<ScreenshareSession>| {
            let Some(session) = session.try_pin() else {
                return false;
            };
            if !session.is_active()
                || session.type_ != ScreenshareType::Workspace
                || !session.workspace.valid()
            {
                return false;
            }

            let workspace = session.workspace.workspace();
            if !workspace.valid() || session.monitor() != monitor {
                return false;
            }

            if window.workspace.get() != workspace
                && !(session.workspace.mode() == CaptureMode::EVERYTHING.0
                    && (window.state.get() & WindowState::PINNED).any()
                    && window.is_floating())
            {
                return false;
            }

            G_DYNAMIC_PERMISSION_MANAGER.try_pin().is_some_and(|p| {
                p.client_permission_mode(session.client.as_ref(), DynamicPermissionType::Screencopy)
                    == DynamicPermissionAllowMode::Allow
            })
        };

        // Fresh sessions are not stale yet, but only actual copies set the sharing flag.
        for session in self.sessions.snapshot() {
            if session.try_pin().is_some_and(|s| s.sharing.get()) && includes_window(&session) {
                return true;
            }
        }

        self.pending_frames.snapshot().iter().any(|frame| {
            frame.try_pin().is_some_and(|frame| {
                frame.shared.get() && !frame.done() && includes_window(&frame.session)
            })
        })
    }
}

global!(
    /// `Screenshare::mgr()`'s manager.
    pub static G_SCREENSHARE_MANAGER: ScreenshareManager
);

/// The global screenshare manager (see the note at the top of the file).
pub fn mgr() -> &'static Global<ScreenshareManager> {
    &G_SCREENSHARE_MANAGER
}
