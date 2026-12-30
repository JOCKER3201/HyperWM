// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.
//
// The `IWindowBackend` trait's events live in `WindowBackendBase`, which each backend embeds (docs/CONVENTIONS.md, section 6).
// The `attach` method is called by `Window::create` only.
// The backend traits' one-bit fields are plain `bool`s.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Castable, Sp};
use hyperwm_utils::signal::SignalT;

use crate::desktop::desktop_types::{MonitorSp, WindowSp, WindowWp};
use crate::desktop::view::popup::popup_backend::IPopupBackend;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::shared_defs::MonitorId;

/// The backend type.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackendType {
    #[default]
    Wayland = 0,
    X11,
}

/// The backend state.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackendState {
    #[default]
    Current = 0,
    Pending,
}

/// The backend resize edge.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackendResizeEdge {
    #[default]
    None = 0,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// The client geometry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClientGeometry {
    pub box_: CBox,
    pub position_authoritative: bool,
}

/// The geometry hints.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GeometryHints {
    pub min_size: Option<Vector2D>,
    pub max_size: Option<Vector2D>,
}

/// The backend metadata.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackendMetadata {
    pub title: String,
    pub app_id: String,
    pub tag: Option<String>,
    pub description: Option<String>,
}

/// The backend traits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackendTraits {
    pub override_redirect: bool,
    pub modal: bool,
    pub has_modal_child: bool,
    pub transient: bool,
    pub wants_focus: bool,
    pub suggests_float: bool,
    pub suggests_no_initial_focus: bool,
    pub prevents_focus: bool,
    pub suggests_no_border: bool,
    pub fullscreen: bool,
}

impl Default for BackendTraits {
    fn default() -> Self {
        BackendTraits {
            override_redirect: false,
            modal: false,
            has_modal_child: false,
            transient: false,
            wants_focus: true,
            suggests_float: false,
            suggests_no_initial_focus: false,
            prevents_focus: false,
            suggests_no_border: false,
            fullscreen: false,
        }
    }
}

/// The backend state request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BackendStateRequest {
    pub fullscreen: Option<bool>,
    pub fullscreen_monitor: Option<MonitorId>,
    pub maximized: Option<bool>,
    pub minimized: Option<bool>,
}

/// The backend client id.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct BackendClientId {
    pub type_: BackendType,
    pub id: u64,
}

/// The window configure ack tracker.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowConfigureAckTracker {
    /// The pending.
    pending: Vec<(u32, Vector2D)>,
}

impl WindowConfigureAckTracker {
    /// Adds it.
    pub fn add(&mut self, serial: u32, size: Vector2D) {
        self.pending.push((serial, size));
    }

    /// The acknowledge.
    pub fn acknowledge(&mut self, serial: u32) -> Option<Vector2D> {
        let ack = self
            .pending
            .iter()
            .rev()
            .find(|configure| configure.0 <= serial)?;

        let acked_serial = ack.0;
        let acked_size = ack.1;
        hyperwm_utils::memory::erase_if(&mut self.pending, |configure| configure.0 <= acked_serial);
        Some(acked_size)
    }

    /// The empty.
    pub fn empty(&self) -> bool {
        self.pending.is_empty()
    }
}

/// The events of a window backend.
#[derive(Default)]
pub struct WindowBackendEvents {
    pub map: SignalT<()>,
    pub unmap: SignalT<()>,
    pub commit: SignalT<bool>,
    pub destroy: SignalT<()>,
    pub surface_changed: SignalT<Sp<WlSurfaceResource>>,
    pub metadata_changed: SignalT<BackendMetadata>,
    pub traits_changed: SignalT<BackendTraits>,
    pub state_request: SignalT<BackendStateRequest>,
    pub configure_request: SignalT<CBox>,
    pub geometry_changed: SignalT<CBox>,
    pub activation_request: SignalT<()>,
    pub move_request: SignalT<()>,
    pub resize_request: SignalT<BackendResizeEdge>,
    pub pong: SignalT<()>,
    pub new_popup: SignalT<Sp<dyn IPopupBackend>>,
}

/// The data members of `IWindowBackend`.
#[derive(Default)]
pub struct WindowBackendBase {
    /// The events.
    pub events: WindowBackendEvents,
}

impl WindowBackendBase {
    /// Creates the window backend base.
    pub fn new() -> WindowBackendBase {
        WindowBackendBase::default()
    }
}

/// The window backend.
pub trait IWindowBackend: Castable {
    /// The embedded data members of `IWindowBackend`.
    fn window_backend_base(&self) -> &WindowBackendBase;

    /// The events.
    fn events(&self) -> &WindowBackendEvents {
        &self.window_backend_base().events
    }

    /// The valid.
    fn valid(&self) -> bool;
    /// Whether mapped.
    fn is_mapped(&self) -> bool;
    /// The type .
    fn type_(&self) -> BackendType;

    /// Whether the backend is X11.
    /// Never override.
    fn is_x11(&self) -> bool {
        self.type_() == BackendType::X11
    }

    /// The pid.
    fn pid(&self) -> i32;
    /// The surface.
    fn surface(&self) -> Sp<WlSurfaceResource>;
    /// The parent.
    fn parent(&self) -> WindowSp;
    /// The client id.
    fn client_id(&self) -> BackendClientId;

    /// The initial commit.
    fn initial_commit(&self) -> bool;
    /// The geometry.
    fn geometry(&self) -> ClientGeometry;
    /// The geometry hints.
    fn geometry_hints(&self, state: BackendState) -> GeometryHints;
    /// The metadata.
    fn metadata(&self) -> BackendMetadata;
    /// The traits.
    fn traits(&self) -> BackendTraits;
    /// HyperWM: whether the client marked the window
    /// as a dialog (xdg-dialog-v1), modal or not (docs/KIOSK.md section 2).
    fn marked_dialog(&self) -> bool {
        false
    }
    /// The surface scale.
    fn surface_scale(&self) -> f64;
    /// The reported size.
    fn reported_size(&self) -> Vector2D;

    /// The client to logical.
    fn client_to_logical(&self, box_: &CBox, preferred_monitor: MonitorSp) -> CBox;
    /// The logical to client.
    fn logical_to_client(&self, box_: &CBox, preferred_monitor: MonitorSp) -> CBox;
    /// The surface local to buffer.
    fn surface_local_to_buffer(&self, local: Vector2D) -> Vector2D;
    /// The buffer to surface local.
    fn buffer_to_surface_local(&self, buffer: Vector2D) -> Vector2D;

    /// The configure.
    fn configure(&self, logical_box: &CBox, preferred_monitor: MonitorSp, force: bool);
    /// The acknowledge configure.
    fn acknowledge_configure(&self, client_box: &CBox);
    /// Sets the active.
    fn set_active(&self, active: bool);
    /// Sets the fullscreen.
    fn set_fullscreen(&self, fullscreen: bool);
    /// Sets the maximized.
    fn set_maximized(&self, maximized: bool);
    /// Sets the resizing.
    fn set_resizing(&self, resizing: bool);
    /// Sets the suspended.
    fn set_suspended(&self, suspended: bool) -> bool;
    /// Sets the minimized.
    fn set_minimized(&self, minimized: bool);
    /// The restack to top.
    fn restack_to_top(&self);
    /// Closes it.
    fn close(&self);
    /// The ping.
    fn ping(&self);

    /// The attach.
    fn attach(&self, window: WindowWp);
}
