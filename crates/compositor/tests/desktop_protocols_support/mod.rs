// HyperWM test support for the unit protocols-desktop's tests: the protocols of this unit on top of tests/common's
// in-process compositor, a monitor with a test output and its wl_output
// global, and small helpers for the generated client bindings. Nothing
// touches the user's session, $XDG_RUNTIME_DIR or /tmp.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.

// Each test target uses part of the support.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use hyperwm_backend::backend::backend::IBackendImplementation;
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::output::output::{IOutput, OutputBase};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::typed_values::from_generic_value;
use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::protocols::core::output::{WlOutputProtocol, proto_outputs};
use hyperwm_compositor::protocols::data_device_wlr::{DataDeviceWlrProtocol, PROTO_DATA_WLR};
use hyperwm_compositor::protocols::ext_data_device::{
    ExtDataDeviceProtocol, PROTO_EXT_DATA_DEVICE,
};
use hyperwm_compositor::protocols::ext_workspace::{ExtWorkspaceProtocol, PROTO_EXT_WORKSPACE};
use hyperwm_compositor::protocols::foreign_toplevel::{
    ForeignToplevelProtocol, PROTO_FOREIGN_TOPLEVEL,
};
use hyperwm_compositor::protocols::foreign_toplevel_wlr::{
    ForeignToplevelWlrProtocol, PROTO_FOREIGN_TOPLEVEL_WLR,
};
use hyperwm_compositor::protocols::fractional_scale::{FractionalScaleProtocol, PROTO_FRACTIONAL};
use hyperwm_compositor::protocols::lock_notify::{LockNotifyProtocol, PROTO_LOCK_NOTIFY};
use hyperwm_compositor::protocols::primary_selection::{
    PROTO_PRIMARY_SELECTION, PrimarySelectionProtocol,
};
use hyperwm_compositor::protocols::security_context::{
    PROTO_SECURITY_CONTEXT, SecurityContextProtocol,
};
use hyperwm_compositor::protocols::server_decoration_kde::{
    PROTO_SERVER_DECORATION_KDE, ServerDecorationKdeProtocol,
};
use hyperwm_compositor::protocols::session_lock::{PROTO_SESSION_LOCK, SessionLockProtocol};
use hyperwm_compositor::protocols::toplevel_mapping::{
    PROTO_TOPLEVEL_MAPPING, ToplevelMappingProtocol,
};
use hyperwm_compositor::protocols::xdg_activation::{PROTO_ACTIVATION, XdgActivationProtocol};
use hyperwm_compositor::protocols::xdg_bell::{PROTO_XDG_BELL, XdgSystemBellProtocol};
use hyperwm_compositor::protocols::xdg_decoration::{PROTO_XDG_DECORATION, XdgDecorationProtocol};
use hyperwm_compositor::protocols::xdg_dialog::{PROTO_XDG_DIALOG, XdgDialogProtocol};
use hyperwm_compositor::protocols::xdg_foreign_v2::{
    PROTO_XDG_FOREIGN_EXPORTER, PROTO_XDG_FOREIGN_IMPORTER, XdgForeignExporterProtocolV2,
    XdgForeignImporterProtocolV2,
};
use hyperwm_compositor::protocols::xdg_tag::{PROTO_XDG_TAG, XdgToplevelTagProtocol};
use hyperwm_protocols as server;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, make_shared, make_shared_cyclic, make_unique_cyclic};
use hyperwm_utils::upcast;

/// The protocols of this unit, created at the protocol manager's versions and names
/// and reset in reverse order when dropped.
#[derive(Default)]
pub struct Protocols {
    pub session_lock: bool,
    pub lock_notify: bool,
    pub fractional: bool,
    pub security_context: bool,
    pub xdg_decoration: bool,
    pub server_decoration_kde: bool,
    pub activation: bool,
    pub xdg_dialog: bool,
    pub xdg_tag: bool,
    pub xdg_bell: bool,
    pub xdg_foreign: bool,
    pub foreign_toplevel: bool,
    pub foreign_toplevel_wlr: bool,
    pub toplevel_mapping: bool,
    pub ext_workspace: bool,
    pub primary_selection: bool,
    pub data_wlr: bool,
    pub ext_data_device: bool,
}

/// Resets every protocol of this unit (and the fractional-scale protocol the
/// lock surfaces use) when dropped.
pub struct ProtocolGuard;

impl Drop for ProtocolGuard {
    fn drop(&mut self) {
        PROTO_EXT_DATA_DEVICE.reset();
        PROTO_DATA_WLR.reset();
        PROTO_PRIMARY_SELECTION.reset();
        PROTO_EXT_WORKSPACE.reset();
        PROTO_TOPLEVEL_MAPPING.reset();
        PROTO_FOREIGN_TOPLEVEL_WLR.reset();
        PROTO_FOREIGN_TOPLEVEL.reset();
        PROTO_XDG_FOREIGN_IMPORTER.reset();
        PROTO_XDG_FOREIGN_EXPORTER.reset();
        PROTO_XDG_BELL.reset();
        PROTO_XDG_TAG.reset();
        PROTO_XDG_DIALOG.reset();
        PROTO_ACTIVATION.reset();
        PROTO_SERVER_DECORATION_KDE.reset();
        PROTO_XDG_DECORATION.reset();
        PROTO_SECURITY_CONTEXT.reset();
        PROTO_FRACTIONAL.reset();
        PROTO_LOCK_NOTIFY.reset();
        PROTO_SESSION_LOCK.reset();
    }
}

impl Protocols {
    /// Creates the requested globals; keep the guard until the end of the
    /// test (drop it before the display).
    pub fn create(&self) -> ProtocolGuard {
        if self.session_lock {
            PROTO_SESSION_LOCK.set(make_unique_cyclic(|this| {
                SessionLockProtocol::new(
                    this,
                    &server::ext_session_lock_v1::EXT_SESSION_LOCK_MANAGER_V1_INTERFACE,
                    1,
                    "SessionLock",
                )
            }));
        }
        if self.lock_notify {
            PROTO_LOCK_NOTIFY.set(make_unique_cyclic(|this| {
                LockNotifyProtocol::new(
                    this,
                    &server::hyperwm_lock_notify_v1::HYPERWM_LOCK_NOTIFIER_V1_INTERFACE,
                    1,
                    "IdleNotify",
                )
            }));
        }
        if self.fractional {
            PROTO_FRACTIONAL.set(make_unique_cyclic(|this| {
                FractionalScaleProtocol::new(
                    this,
                    &server::fractional_scale_v1::WP_FRACTIONAL_SCALE_MANAGER_V1_INTERFACE,
                    1,
                    "FractionalScale",
                )
            }));
        }
        if self.security_context {
            PROTO_SECURITY_CONTEXT.set(make_unique_cyclic(|this| {
                SecurityContextProtocol::new(
                    this,
                    &server::security_context_v1::WP_SECURITY_CONTEXT_MANAGER_V1_INTERFACE,
                    1,
                    "SecurityContext",
                )
            }));
        }
        if self.xdg_decoration {
            PROTO_XDG_DECORATION.set(make_unique_cyclic(|this| {
                XdgDecorationProtocol::new(
                    this,
                    &server::xdg_decoration_unstable_v1::ZXDG_DECORATION_MANAGER_V1_INTERFACE,
                    2,
                    "XDGDecoration",
                )
            }));
        }
        if self.server_decoration_kde {
            PROTO_SERVER_DECORATION_KDE.set(make_unique_cyclic(|this| {
                ServerDecorationKdeProtocol::new(
                    this,
                    &server::kde_server_decoration::ORG_KDE_KWIN_SERVER_DECORATION_MANAGER_INTERFACE,
                    1,
                    "ServerDecorationKDE",
                )
            }));
        }
        if self.activation {
            PROTO_ACTIVATION.set(make_unique_cyclic(|this| {
                XdgActivationProtocol::new(
                    this,
                    &server::xdg_activation_v1::XDG_ACTIVATION_V1_INTERFACE,
                    1,
                    "XDGActivation",
                )
            }));
        }
        if self.xdg_dialog {
            PROTO_XDG_DIALOG.set(make_unique_cyclic(|this| {
                XdgDialogProtocol::new(
                    this,
                    &server::xdg_dialog_v1::XDG_WM_DIALOG_V1_INTERFACE,
                    1,
                    "XDGDialog",
                )
            }));
        }
        if self.xdg_tag {
            PROTO_XDG_TAG.set(make_unique_cyclic(|this| {
                XdgToplevelTagProtocol::new(
                    this,
                    &server::xdg_toplevel_tag_v1::XDG_TOPLEVEL_TAG_MANAGER_V1_INTERFACE,
                    1,
                    "XDGTag",
                )
            }));
        }
        if self.xdg_bell {
            PROTO_XDG_BELL.set(make_unique_cyclic(|this| {
                XdgSystemBellProtocol::new(
                    this,
                    &server::xdg_system_bell_v1::XDG_SYSTEM_BELL_V1_INTERFACE,
                    1,
                    "XDGBell",
                )
            }));
        }
        if self.xdg_foreign {
            PROTO_XDG_FOREIGN_EXPORTER.set(make_unique_cyclic(|this| {
                XdgForeignExporterProtocolV2::new(
                    this,
                    &server::xdg_foreign_unstable_v2::ZXDG_EXPORTER_V2_INTERFACE,
                    1,
                    "XDGForeignExporter",
                )
            }));
            PROTO_XDG_FOREIGN_IMPORTER.set(make_unique_cyclic(|this| {
                XdgForeignImporterProtocolV2::new(
                    this,
                    &server::xdg_foreign_unstable_v2::ZXDG_IMPORTER_V2_INTERFACE,
                    1,
                    "XDGForeignImporter",
                )
            }));
        }
        if self.foreign_toplevel {
            PROTO_FOREIGN_TOPLEVEL.set(make_unique_cyclic(|this| {
                ForeignToplevelProtocol::new(
                    this,
                    &server::ext_foreign_toplevel_list_v1::EXT_FOREIGN_TOPLEVEL_LIST_V1_INTERFACE,
                    1,
                    "ForeignToplevel",
                )
            }));
        }
        if self.foreign_toplevel_wlr {
            PROTO_FOREIGN_TOPLEVEL_WLR.set(make_unique_cyclic(|this| {
                ForeignToplevelWlrProtocol::new(
                    this,
                    &server::wlr_foreign_toplevel_management_unstable_v1::ZWLR_FOREIGN_TOPLEVEL_MANAGER_V1_INTERFACE,
                    3,
                    "ForeignToplevelWlr",
                )
            }));
        }
        if self.toplevel_mapping {
            PROTO_TOPLEVEL_MAPPING.set(make_unique_cyclic(|this| {
                ToplevelMappingProtocol::new(
                    this,
                    &server::hyperwm_toplevel_mapping_v1::HYPERWM_TOPLEVEL_MAPPING_MANAGER_V1_INTERFACE,
                    1,
                    "ToplevelMapping",
                )
            }));
        }
        if self.ext_workspace {
            PROTO_EXT_WORKSPACE.set(make_unique_cyclic(|this| {
                ExtWorkspaceProtocol::new(
                    this,
                    &server::ext_workspace_v1::EXT_WORKSPACE_MANAGER_V1_INTERFACE,
                    1,
                    "ExtWorkspace",
                )
            }));
        }
        if self.primary_selection {
            PROTO_PRIMARY_SELECTION.set(make_unique_cyclic(|this| {
                PrimarySelectionProtocol::new(
                    this,
                    &server::primary_selection_unstable_v1::ZWP_PRIMARY_SELECTION_DEVICE_MANAGER_V1_INTERFACE,
                    1,
                    "PrimarySelection",
                )
            }));
        }
        if self.data_wlr {
            PROTO_DATA_WLR.set(make_unique_cyclic(|this| {
                DataDeviceWlrProtocol::new(
                    this,
                    &server::wlr_data_control_unstable_v1::ZWLR_DATA_CONTROL_MANAGER_V1_INTERFACE,
                    2,
                    "DataDeviceWlr",
                )
            }));
        }
        if self.ext_data_device {
            PROTO_EXT_DATA_DEVICE.set(make_unique_cyclic(|this| {
                ExtDataDeviceProtocol::new(
                    this,
                    &server::ext_data_control_v1::EXT_DATA_CONTROL_MANAGER_V1_INTERFACE,
                    1,
                    "ExtDataDevice",
                )
            }));
        }
        ProtocolGuard
    }
}

/// An output that never commits.
pub struct TestOutput {
    pub base: OutputBase,
}

impl Object for TestOutput {}
hyperwm_utils::impl_castable!(TestOutput: dyn IOutput);

impl IOutput for TestOutput {
    fn output_base(&self) -> &OutputBase {
        &self.base
    }

    fn commit(&self) -> bool {
        panic!("Unexpected output commit");
    }

    fn test(&self) -> bool {
        panic!("Unexpected output test");
    }

    fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        Sp::null()
    }

    fn get_render_formats(&self) -> Vec<DrmFormat> {
        Vec::new()
    }

    fn pending_page_flip(&self) -> bool {
        false
    }

    fn pending_idle_frame(&self) -> bool {
        false
    }
}

/// A monitor named `name` of `w` x `h` on a [`TestOutput`], with its
/// wl_output global (version 4) in `PROTO::outputs`.
pub fn monitor_with_output(name: &str, w: f64, h: f64) -> (MonitorSp, Sp<WlOutputProtocol>) {
    let output = make_shared(TestOutput {
        base: OutputBase::default(),
    });
    output.base.name.set(name.to_owned());
    let monitor = make_shared(Monitor::new(upcast!(output, dyn IOutput)));
    monitor.self_.set(monitor.downgrade());
    monitor.name.set(name.to_owned());
    monitor.position.set(Vector2D::new(0.0, 0.0));
    let size = Vector2D::new(w, h);
    monitor.size.set(size);
    monitor.pixel_size.set(size);
    monitor.transformed_size.set(size);
    let m = monitor.clone();
    let protocol = make_shared_cyclic(|this| {
        WlOutputProtocol::new(
            this,
            &server::wayland::WL_OUTPUT_INTERFACE,
            4,
            &format!("WLOutput ({name})"),
            m,
        )
    });
    protocol.self_.set(protocol.downgrade());
    let p = protocol.clone();
    proto_outputs(|o| o.insert(name.to_owned(), p));
    (monitor, protocol)
}

/// Serves every option of the configuration with its default
/// (`all_config_values()`, as the configuration manager registers them) and
/// `overrides` on top; keep the returned slots alive for the test.
pub fn serve_options(overrides: &[(&'static str, ConfigData)]) -> HashMap<String, ConfigSlotRef> {
    let mut slots: HashMap<String, ConfigSlotRef> = HashMap::new();
    for v in all_config_values() {
        let value = from_generic_value(&v);
        slots.insert(v.name().to_string(), value.slot());
    }
    for (name, data) in overrides {
        slots.insert(name.to_string(), ConfigSlot::shared(data.clone(), false));
    }
    let served = slots.clone();
    set_populate_hook(Some(Rc::new(move |name: &str| served.get(name).cloned())));
    flush_caches();
    slots
}

/// A log shared with event handlers.
pub type Log<T> = Rc<RefCell<Vec<T>>>;

/// A new, empty log.
pub fn log<T>() -> Log<T> {
    Rc::new(RefCell::new(Vec::new()))
}

/// The pairs of a `wl_array` of native-endian `uint32_t`.
pub fn u32_array(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks(4)
        .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}
