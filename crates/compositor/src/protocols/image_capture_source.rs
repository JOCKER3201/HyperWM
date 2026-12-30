// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section
// "Screen sharing".
//
// Notes:
// - The three constructors of `ImageCaptureSource` capture the object, so sources are built with `make_shared_cyclic` (`new_monitor`, `new_window`, `new_workspace`); `set_data` stores the weak pointer.
// - `destroy_output_manager`, `destroy_toplevel_manager`, `destroy_workspace_manager` and `destroy_source` compare by address (`points_to`).
// - `error(-1, ...)` posts the error code `u32::MAX` (the same bits).
// - HyperWM leaves kiosk outputs out of capture (docs/KIOSK.md section 3): `create_source` on a kiosk output answers as for an output without a monitor.

use hyperwm_protocols::ext_image_capture_source_v1 as ics;
use hyperwm_protocols::hyperwm_workspace_image_capture_source_v1 as wics;
use hyperwm_utils::global;
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared_cyclic, make_unique_cyclic};
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::desktop_types::{MonitorSp, MonitorWp, WindowSp, WindowWp, WorkspaceSp};
use crate::kiosk::kiosk_manager::output_capturable;
use crate::log;
use crate::managers::screenshare::workspace_capture_source::WorkspaceCaptureSource;
use crate::protocols::core::output::WlOutputResource;
use crate::protocols::ext_workspace::PROTO_EXT_WORKSPACE;
use crate::protocols::foreign_toplevel::PROTO_FOREIGN_TOPLEVEL;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The image capture source.
pub struct ImageCaptureSource {
    /// Weak handle to this object, used by handlers that outlive a borrow.
    pub self_: Mut<Wp<ImageCaptureSource>>,

    resource: Sp<ics::ExtImageCaptureSourceV1>,

    /// The monitor.
    pub(crate) monitor: MonitorWp,
    /// The window.
    pub(crate) window: WindowWp,
    /// The workspace.
    pub(crate) workspace: Sp<WorkspaceCaptureSource>,
}

impl Object for ImageCaptureSource {}
hyperwm_utils::impl_castable!(ImageCaptureSource);

impl ImageCaptureSource {
    /// The resource's handlers every constructor installs.
    fn install(this: &Wp<ImageCaptureSource>, resource: &ics::ExtImageCaptureSourceV1) {
        resource.set_data(this.clone());
        let t = this.clone();
        resource.set_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_IMAGE_CAPTURE_SOURCE.pin().destroy_source(&this);
            }
        });
        let t = this.clone();
        resource.set_on_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_IMAGE_CAPTURE_SOURCE.pin().destroy_source(&this);
            }
        });
    }

    /// Creates a source capturing `monitor`.
    pub fn new_monitor(
        this: &Wp<ImageCaptureSource>,
        resource: Sp<ics::ExtImageCaptureSourceV1>,
        monitor: MonitorSp,
    ) -> ImageCaptureSource {
        let s = ImageCaptureSource {
            self_: Mut::new(Wp::null()),
            resource,
            monitor: monitor.downgrade(),
            window: Wp::null(),
            workspace: Sp::null(),
        };
        if !s.good() {
            return s;
        }

        Self::install(this, &s.resource);
        s
    }

    /// Creates a source capturing `window`.
    pub fn new_window(
        this: &Wp<ImageCaptureSource>,
        resource: Sp<ics::ExtImageCaptureSourceV1>,
        window: WindowSp,
    ) -> ImageCaptureSource {
        let s = ImageCaptureSource {
            self_: Mut::new(Wp::null()),
            resource,
            monitor: Wp::null(),
            window: window.downgrade(),
            workspace: Sp::null(),
        };
        if !s.good() {
            return s;
        }

        Self::install(this, &s.resource);
        s
    }

    /// Creates a source capturing `workspace` in the given capture `mode`.
    pub fn new_workspace(
        this: &Wp<ImageCaptureSource>,
        resource: Sp<ics::ExtImageCaptureSourceV1>,
        workspace: WorkspaceSp,
        mode: u32,
    ) -> ImageCaptureSource {
        let mut s = ImageCaptureSource {
            self_: Mut::new(Wp::null()),
            resource,
            monitor: Wp::null(),
            window: Wp::null(),
            workspace: Sp::null(),
        };
        if !s.good() {
            return s;
        }

        s.workspace = WorkspaceCaptureSource::create(workspace, mode);
        Self::install(this, &s.resource);
        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.valid() && self.resource.resource().is_some()
    }

    /// Returns the name.
    pub fn get_name(&self) -> String {
        if !self.monitor.expired() {
            return self.monitor.pin().name.get();
        }
        if !self.window.expired() {
            return self.window.pin().metadata().title();
        }
        if self.workspace.valid() {
            return self.workspace.name();
        }

        "error".to_string()
    }

    /// Returns the type name.
    pub fn get_type_name(&self) -> String {
        if !self.monitor.expired() {
            return "monitor".to_string();
        }
        if !self.window.expired() {
            return "window".to_string();
        }
        if self.workspace.valid() {
            return "workspace".to_string();
        }

        "error".to_string()
    }

    /// Returns the logical box.
    pub fn logical_box(&self) -> CBox {
        if !self.monitor.expired() {
            return self.monitor.pin().logical_box();
        }
        if !self.window.expired() {
            return self.window.pin().get_full_window_bounding_box();
        }
        if self.workspace.valid() {
            let monitor = self.workspace.monitor();
            if monitor.valid() {
                return monitor.logical_box();
            }
        }
        CBox::default()
    }

    /// The workspace capture state (for tests and the copy capture).
    pub fn workspace_source(&self) -> Sp<WorkspaceCaptureSource> {
        self.workspace.clone()
    }
}

/// The output image capture source protocol: its global and bound objects.
pub struct OutputImageCaptureSourceProtocol {
    pub(crate) base: WaylandProtocolBase,
}

impl Object for OutputImageCaptureSourceProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(OutputImageCaptureSourceProtocol: dyn IWaylandProtocol);

impl OutputImageCaptureSourceProtocol {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<OutputImageCaptureSourceProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> OutputImageCaptureSourceProtocol {
        OutputImageCaptureSourceProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
        }
    }
}

impl IWaylandProtocol for OutputImageCaptureSourceProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let proto = PROTO_IMAGE_CAPTURE_SOURCE.pin();
        let resource = ics::ExtOutputImageCaptureSourceManagerV1::new(client, ver, id);
        proto.output_managers.push(resource.clone());

        if resource.resource().is_none() {
            client.post_no_memory();
            proto.output_managers.pop();
            return;
        }

        resource.set_destroy(|mgr| PROTO_IMAGE_CAPTURE_SOURCE.pin().destroy_output_manager(mgr));
        resource.set_on_destroy(|mgr| PROTO_IMAGE_CAPTURE_SOURCE.pin().destroy_output_manager(mgr));
        resource.set_create_source(|mgr, id, output| {
            let output = WlOutputResource::from_resource(output);
            if !output.valid() {
                log!(
                    Err,
                    "Client tried to create source from invalid output resource"
                );
                mgr.error(u32::MAX, "invalid output resource");
                return;
            }

            let pmonitor = output.monitor.get().lock();
            // Kiosk outputs are not offered for capture (see the file header).
            if !pmonitor.valid() || !output_capturable(&pmonitor) {
                log!(
                    Err,
                    "Client tried to create source from invalid output resource"
                );
                mgr.error(u32::MAX, "invalid output resource");
                return;
            }

            let resource = ics::ExtImageCaptureSourceV1::new(&mgr.client(), mgr.version(), id);
            let psource = make_shared_cyclic(|this| {
                ImageCaptureSource::new_monitor(this, resource, pmonitor.clone())
            });
            PROTO_IMAGE_CAPTURE_SOURCE
                .pin()
                .sources
                .push(psource.clone());
            psource.self_.set(psource.downgrade());

            log!(
                Info,
                "New capture source for monitor: {}",
                pmonitor.name.get()
            );
        });
    }
}

/// The toplevel image capture source protocol: its global and bound objects.
pub struct ToplevelImageCaptureSourceProtocol {
    pub(crate) base: WaylandProtocolBase,
}

impl Object for ToplevelImageCaptureSourceProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(ToplevelImageCaptureSourceProtocol: dyn IWaylandProtocol);

impl ToplevelImageCaptureSourceProtocol {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ToplevelImageCaptureSourceProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> ToplevelImageCaptureSourceProtocol {
        ToplevelImageCaptureSourceProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
        }
    }
}

impl IWaylandProtocol for ToplevelImageCaptureSourceProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let proto = PROTO_IMAGE_CAPTURE_SOURCE.pin();
        let resource = ics::ExtForeignToplevelImageCaptureSourceManagerV1::new(client, ver, id);
        proto.toplevel_managers.push(resource.clone());

        if resource.resource().is_none() {
            resource.no_memory();
            proto.toplevel_managers.pop();
            return;
        }

        resource.set_destroy(|mgr| {
            PROTO_IMAGE_CAPTURE_SOURCE
                .pin()
                .destroy_toplevel_manager(mgr)
        });
        resource.set_on_destroy(|mgr| {
            PROTO_IMAGE_CAPTURE_SOURCE
                .pin()
                .destroy_toplevel_manager(mgr)
        });
        resource.set_create_source(|mgr, id, handle| {
            let pwindow = match PROTO_FOREIGN_TOPLEVEL.try_pin() {
                Some(proto) => proto.window_from_handle_resource(handle),
                None => WindowSp::null(),
            };
            if !pwindow.valid() {
                log!(
                    Err,
                    "Client tried to create source from invalid foreign toplevel handle resource"
                );
                mgr.error(u32::MAX, "invalid foreign toplevel resource");
                return;
            }

            let resource = ics::ExtImageCaptureSourceV1::new(&mgr.client(), mgr.version(), id);
            let psource = make_shared_cyclic(|this| {
                ImageCaptureSource::new_window(this, resource, pwindow.clone())
            });
            PROTO_IMAGE_CAPTURE_SOURCE
                .pin()
                .sources
                .push(psource.clone());
            psource.self_.set(psource.downgrade());

            log!(
                Info,
                "New capture source for foreign toplevel: {}",
                pwindow.metadata().title()
            );
        });
    }
}

/// The workspace capture source protocol: its global and bound objects.
pub struct WorkspaceCaptureSourceProtocol {
    pub(crate) base: WaylandProtocolBase,
}

impl Object for WorkspaceCaptureSourceProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(WorkspaceCaptureSourceProtocol: dyn IWaylandProtocol);

impl WorkspaceCaptureSourceProtocol {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<WorkspaceCaptureSourceProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> WorkspaceCaptureSourceProtocol {
        WorkspaceCaptureSourceProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
        }
    }
}

impl IWaylandProtocol for WorkspaceCaptureSourceProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let proto = PROTO_IMAGE_CAPTURE_SOURCE.pin();
        let resource = wics::HyperwmWorkspaceImageCaptureSourceManagerV1::new(client, ver, id);
        proto.workspace_managers.push(resource.clone());

        if resource.resource().is_none() {
            client.post_no_memory();
            proto.workspace_managers.pop();
            return;
        }

        resource.set_destroy(|mgr| {
            PROTO_IMAGE_CAPTURE_SOURCE
                .pin()
                .destroy_workspace_manager(mgr)
        });
        resource.set_on_destroy(|mgr| {
            PROTO_IMAGE_CAPTURE_SOURCE
                .pin()
                .destroy_workspace_manager(mgr)
        });
        resource.set_create_source(|mgr, id, res, mode| {
            if mode != wics::HyperwmWorkspaceImageCaptureSourceManagerV1CaptureMode::WINDOWS_ONLY
                && mode != wics::HyperwmWorkspaceImageCaptureSourceManagerV1CaptureMode::EVERYTHING
            {
                mgr.error(
                    wics::HyperwmWorkspaceImageCaptureSourceManagerV1Error::INVALID_MODE,
                    "invalid workspace capture mode",
                );
                return;
            }

            let ws = match PROTO_EXT_WORKSPACE.try_pin() {
                Some(proto) => proto.workspace_from_handle(res),
                None => WorkspaceSp::null(),
            };
            if !ws.valid() {
                log!(
                    Err,
                    "Client tried to create source from invalid workspace handle resource"
                );
                mgr.error(u32::MAX, "invalid workspace resource");
                return;
            }

            let resource = ics::ExtImageCaptureSourceV1::new(&mgr.client(), mgr.version(), id);
            let psource = make_shared_cyclic(|this| {
                ImageCaptureSource::new_workspace(this, resource, ws.clone(), mode.0)
            });
            PROTO_IMAGE_CAPTURE_SOURCE
                .pin()
                .sources
                .push(psource.clone());
            if !psource.good() {
                mgr.no_memory();
                PROTO_IMAGE_CAPTURE_SOURCE.pin().sources.pop();
                return;
            }
            psource.self_.set(psource.downgrade());

            log!(
                Info,
                "New capture source for workspace: {}",
                ws.addressable_name()
            );
        });
    }
}

/// The image capture source protocol: its global and bound objects.
pub struct ImageCaptureSourceProtocol {
    output: Up<OutputImageCaptureSourceProtocol>,
    toplevel: Up<ToplevelImageCaptureSourceProtocol>,
    workspace: Up<WorkspaceCaptureSourceProtocol>,

    output_managers: Mut<Vec<Sp<ics::ExtOutputImageCaptureSourceManagerV1>>>,
    toplevel_managers: Mut<Vec<Sp<ics::ExtForeignToplevelImageCaptureSourceManagerV1>>>,
    workspace_managers: Mut<Vec<Sp<wics::HyperwmWorkspaceImageCaptureSourceManagerV1>>>,

    sources: Mut<Vec<Sp<ImageCaptureSource>>>,
}

impl Object for ImageCaptureSourceProtocol {}
hyperwm_utils::impl_castable!(ImageCaptureSourceProtocol);

impl Default for ImageCaptureSourceProtocol {
    fn default() -> Self {
        ImageCaptureSourceProtocol::new()
    }
}

impl ImageCaptureSourceProtocol {
    /// Creates the protocol: the output, toplevel and workspace image capture source globals.
    pub fn new() -> ImageCaptureSourceProtocol {
        ImageCaptureSourceProtocol {
            output: make_unique_cyclic(|this| {
                OutputImageCaptureSourceProtocol::new(
                    this,
                    &ics::EXT_OUTPUT_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE,
                    1,
                    "OutputImageCaptureSource",
                )
            }),
            toplevel: make_unique_cyclic(|this| {
                ToplevelImageCaptureSourceProtocol::new(
                    this,
                    &ics::EXT_FOREIGN_TOPLEVEL_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE,
                    1,
                    "ForeignToplevelImageCaptureSource",
                )
            }),
            workspace: make_unique_cyclic(|this| {
                WorkspaceCaptureSourceProtocol::new(
                    this,
                    &wics::HYPERWM_WORKSPACE_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE,
                    1,
                    "HyperwmWorkspaceImageCaptureSource",
                )
            }),
            output_managers: Mut::new(Vec::new()),
            toplevel_managers: Mut::new(Vec::new()),
            workspace_managers: Mut::new(Vec::new()),
            sources: Mut::new(Vec::new()),
        }
    }

    /// Returns the source from resource.
    pub fn source_from_resource(&self, res: &Resource) -> Sp<ImageCaptureSource> {
        let wrapper = ics::ExtImageCaptureSourceV1::from_resource(res);
        if !wrapper.valid() {
            return Sp::null();
        }
        match wrapper.data::<Wp<ImageCaptureSource>>() {
            Some(data) => match data.try_pin() {
                Some(data) if data.self_.valid() => data.self_.lock(),
                _ => Sp::null(),
            },
            None => Sp::null(),
        }
    }

    /// Destroys the output manager.
    pub fn destroy_output_manager(&self, resource: &ics::ExtOutputImageCaptureSourceManagerV1) {
        self.output_managers
            .erase_if(|other| other.points_to(resource));
    }

    /// Destroys the toplevel manager.
    pub fn destroy_toplevel_manager(
        &self,
        resource: &ics::ExtForeignToplevelImageCaptureSourceManagerV1,
    ) {
        self.toplevel_managers
            .erase_if(|other| other.points_to(resource));
    }

    /// Destroys the workspace manager.
    pub fn destroy_workspace_manager(
        &self,
        resource: &wics::HyperwmWorkspaceImageCaptureSourceManagerV1,
    ) {
        self.workspace_managers
            .erase_if(|other| other.points_to(resource));
    }

    /// Destroys the source.
    pub fn destroy_source(&self, resource: &ImageCaptureSource) {
        self.sources.erase_if(|other| other.points_to(resource));
    }

    /// The number of live sources (for tests).
    pub fn source_count(&self) -> usize {
        self.sources.len()
    }

    /// The live sources (for tests).
    pub fn sources(&self) -> Vec<Sp<ImageCaptureSource>> {
        self.sources.snapshot()
    }

    /// The globals of the three managers (output, toplevel, workspace), for
    /// tests.
    pub fn protocols(
        &self,
    ) -> (
        &OutputImageCaptureSourceProtocol,
        &ToplevelImageCaptureSourceProtocol,
        &WorkspaceCaptureSourceProtocol,
    ) {
        (&self.output, &self.toplevel, &self.workspace)
    }
}

global!(
    /// The process-wide `ImageCaptureSourceProtocol` instance.
    pub static PROTO_IMAGE_CAPTURE_SOURCE: ImageCaptureSourceProtocol
);
