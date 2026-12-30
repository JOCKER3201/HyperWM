// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: compositor-init. The constructor creates the globals of this fleet's
// protocols in their order and versions; every other protocol is a
// `// FLEET(<fleet>): <protocol>` line at its place.
//
// The listeners on the event bus are members (`monitor_listeners`): one ProtocolManager exists per compositor, and a static would outlive the bus the compositor resets at teardown.
// `Global` handles are compared as handles; the global of an absent protocol is `None`.

use std::collections::HashMap;

use hyperwm_protocols::{
    content_type_v1, fractional_scale_v1, linux_dmabuf_v1, linux_drm_syncobj_v1, presentation_time,
    single_pixel_buffer_v1, viewporter, wayland, wlr_layer_shell_unstable_v1, xdg_shell,
};
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, make_shared_cyclic, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::Global;

use crate::compositor::G_COMPOSITOR;
use crate::desktop::desktop_types::MonitorSp;
use crate::log;
use crate::protocols::content_type::{ContentTypeProtocol, PROTO_CONTENT_TYPE};
use crate::protocols::core::compositor::{PROTO_COMPOSITOR, WlCompositorProtocol};
use crate::protocols::core::data_device::{PROTO_DATA, WlDataDeviceProtocol};
use crate::protocols::core::output::{WlOutputProtocol, proto_defunct_outputs, proto_outputs};
use crate::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol};
use crate::protocols::core::shm::{PROTO_SHM, WlShmProtocol};
use crate::protocols::core::subcompositor::{PROTO_SUBCOMPOSITOR, WlSubcompositorProtocol};
use crate::protocols::drm_syncobj::{DrmSyncobjProtocol, PROTO_SYNC};
use crate::protocols::fractional_scale::{FractionalScaleProtocol, PROTO_FRACTIONAL};
use crate::protocols::layer_shell::{LayerShellProtocol, PROTO_LAYER_SHELL};
use crate::protocols::linux_dmabuf::{LinuxDmaBufV1Protocol, PROTO_LINUX_DMA};
use crate::protocols::presentation_time::{PROTO_PRESENTATION, PresentationProtocol};
use crate::protocols::single_pixel::{PROTO_SINGLE_PIXEL, SinglePixelProtocol};
use crate::protocols::viewporter::{PROTO_VIEWPORT, ViewporterProtocol};
use crate::protocols::wayland_protocol::IWaylandProtocol;
use crate::protocols::xdg_shell::{PROTO_XDG_SHELL, XdgShellProtocol};
// protocols-output (fleet Desktop): the protocols of the unit.
use crate::config::config_value::ConfigValue;
use crate::protocols::alpha_modifier::{AlphaModifierProtocol, PROTO_ALPHA_MODIFIER};
use crate::protocols::background_effect::{BackgroundEffectProtocol, PROTO_BACKGROUND_EFFECT};
use crate::protocols::color_management::{ColorManagementProtocol, PROTO_COLOR_MANAGEMENT};
use crate::protocols::commit_timing::{CommitTimingProtocol, PROTO_COMMIT_TIMING};
use crate::protocols::ctm_control::{CtmControlProtocol, PROTO_CTM};
use crate::protocols::drm_lease::{DrmLeaseProtocol, proto_lease};
use crate::protocols::fifo::{FifoProtocol, PROTO_FIFO};
use crate::protocols::gamma_control::{GammaControlProtocol, PROTO_GAMMA};
use crate::protocols::hyperwm_surface::{HyperwmSurfaceProtocol, PROTO_HYPERWM_SURFACE};
use crate::protocols::mesa_drm::{MesaDrmProtocol, PROTO_MESA_DRM};
use crate::protocols::output_management::{OutputManagementProtocol, PROTO_OUTPUT_MANAGEMENT};
use crate::protocols::output_power::{OutputPowerProtocol, PROTO_OUTPUT_POWER};
use crate::protocols::tearing_control::{PROTO_TEARING, TearingControlProtocol};
use crate::protocols::xdg_output::{PROTO_XDG_OUTPUT, XdgOutputProtocol};
use crate::render::renderer::G_RENDERER;
use hyperwm_config::shared::types::Integer;

// ********************************************************************************************
// * IMPORTANT: make sure to .reset() any protocol UP's you create! (put reset in destructor) *
// * otherwise HyperWM might crash when exiting.                                              *
// ********************************************************************************************

/// The bus listeners of the constructor (monitor added
/// and monitor removed).
#[derive(Default)]
pub(crate) struct MonitorListeners {
    pub(crate) added: ListenerHandle,
    pub(crate) removed: ListenerHandle,
}

/// The protocol manager.
pub struct ProtocolManager {
    pub(crate) mode_change_listeners: Mut<HashMap<String, ListenerHandle>>,
    pub(crate) monitor_listeners: Mut<MonitorListeners>,
}

/// Retires the old wl_output global for `name` before a
/// new one takes its map slot.
///
/// It must NOT be destroyed while clients still hold resources bound to it:
/// destroying them server-side makes each client's in-flight
/// wl_output.release an "invalid object" protocol error, fatally
/// disconnecting every bound client (mass client kill on a fast monitor
/// unplug/replug, e.g. a power blip on an external screen).
fn retire_output_global(name: &str) {
    let Some(old) = proto_outputs(|o| o.remove(name)) else {
        return;
    };

    if !old.is_defunct() {
        old.remove();
    }

    if old.has_bound_resources() {
        proto_defunct_outputs(|d| d.push(old.clone()));
    }
    drop(old);
}

fn new_output_global(monitor: &MonitorSp) -> Sp<WlOutputProtocol> {
    let name = format!("WLOutput ({})", monitor.name.get());
    let self_monitor = monitor.self_.lock();
    make_shared_cyclic(|this| {
        WlOutputProtocol::new(this, &wayland::WL_OUTPUT_INTERFACE, 4, &name, self_monitor)
    })
}

impl Object for ProtocolManager {
    /// Releases the resources of the object.
    fn destructor(&self) {
        // this is dumb but i don't want to replace all 600 PROTO with the right thing

        // Output
        let outputs = proto_outputs(std::mem::take);
        drop(outputs);
        let defunct = proto_defunct_outputs(std::mem::take);
        drop(defunct);

        // Core
        PROTO_SEAT.reset();
        PROTO_DATA.reset();
        PROTO_COMPOSITOR.reset();
        PROTO_SUBCOMPOSITOR.reset();
        PROTO_SHM.reset();

        // Extensions
        PROTO_VIEWPORT.reset();
        PROTO_TEARING.reset();
        PROTO_FRACTIONAL.reset();
        PROTO_XDG_OUTPUT.reset();
        PROTO_ALPHA_MODIFIER.reset();
        PROTO_GAMMA.reset();
        PROTO_OUTPUT_POWER.reset();
        PROTO_OUTPUT_MANAGEMENT.reset();
        crate::protocols::cursor_shape::PROTO_CURSOR_SHAPE.reset();
        crate::protocols::idle_inhibit::PROTO_IDLE_INHIBIT.reset();
        crate::protocols::relative_pointer::PROTO_RELATIVE_POINTER.reset();
        crate::protocols::pointer_gestures::PROTO_POINTER_GESTURES.reset();
        crate::protocols::shortcuts_inhibit::PROTO_SHORTCUTS_INHIBIT.reset();
        crate::protocols::text_input_v1::PROTO_TEXT_INPUT_V1.reset();
        crate::protocols::text_input_v3::PROTO_TEXT_INPUT_V3.reset();
        crate::protocols::pointer_constraints::PROTO_CONSTRAINTS.reset();
        crate::protocols::idle_notify::PROTO_IDLE.reset();
        crate::protocols::input_method_v2::PROTO_IME.reset();
        crate::protocols::virtual_keyboard::PROTO_VIRTUAL_KEYBOARD.reset();
        crate::protocols::virtual_pointer::PROTO_VIRTUAL_POINTER.reset();
        crate::protocols::focus_grab::PROTO_FOCUS_GRAB.reset();
        crate::protocols::tablet::PROTO_TABLET.reset();
        crate::protocols::xdg_decoration::PROTO_XDG_DECORATION.reset();
        crate::protocols::foreign_toplevel::PROTO_FOREIGN_TOPLEVEL.reset();
        crate::protocols::foreign_toplevel_wlr::PROTO_FOREIGN_TOPLEVEL_WLR.reset();
        crate::protocols::xdg_activation::PROTO_ACTIVATION.reset();
        crate::protocols::lock_notify::PROTO_LOCK_NOTIFY.reset();
        crate::protocols::session_lock::PROTO_SESSION_LOCK.reset();
        crate::protocols::server_decoration_kde::PROTO_SERVER_DECORATION_KDE.reset();
        PROTO_LAYER_SHELL.reset();
        PROTO_PRESENTATION.reset();
        PROTO_XDG_SHELL.reset();
        crate::protocols::data_device_wlr::PROTO_DATA_WLR.reset();
        crate::protocols::primary_selection::PROTO_PRIMARY_SELECTION.reset();
        crate::protocols::xwayland_shell::PROTO_XWAYLAND_SHELL.reset();
        crate::protocols::screencopy::PROTO_SCREENCOPY.reset();
        crate::protocols::toplevel_export::PROTO_TOPLEVEL_EXPORT.reset();
        crate::protocols::toplevel_mapping::PROTO_TOPLEVEL_MAPPING.reset();
        crate::protocols::xdg_dialog::PROTO_XDG_DIALOG.reset();
        crate::protocols::global_shortcuts::PROTO_GLOBAL_SHORTCUTS.reset();
        PROTO_SINGLE_PIXEL.reset();
        crate::protocols::security_context::PROTO_SECURITY_CONTEXT.reset();
        PROTO_CTM.reset();
        PROTO_HYPERWM_SURFACE.reset();
        crate::protocols::input_capture::PROTO_INPUT_CAPTURE.reset();
        PROTO_CONTENT_TYPE.reset();
        PROTO_COLOR_MANAGEMENT.reset();
        PROTO_FIFO.reset();
        PROTO_COMMIT_TIMING.reset();
        crate::protocols::xdg_tag::PROTO_XDG_TAG.reset();
        crate::protocols::xdg_bell::PROTO_XDG_BELL.reset();
        crate::protocols::ext_workspace::PROTO_EXT_WORKSPACE.reset();
        crate::protocols::ext_data_device::PROTO_EXT_DATA_DEVICE.reset();
        crate::protocols::xdg_foreign_v2::PROTO_XDG_FOREIGN_EXPORTER.reset();
        crate::protocols::xdg_foreign_v2::PROTO_XDG_FOREIGN_IMPORTER.reset();
        crate::protocols::hotkey::PROTO_HOTKEY.reset();
        crate::protocols::xx_hotkey::PROTO_XX_HOTKEY.reset();
        crate::protocols::pointer_warp::PROTO_POINTER_WARP.reset();
        crate::protocols::image_capture_source::PROTO_IMAGE_CAPTURE_SOURCE.reset();
        // the image copy capture protocol is reset with the image capture sources (it would otherwise live until exit), so a later compositor in the same process starts without it.
        crate::protocols::image_copy_capture::PROTO_IMAGE_COPY_CAPTURE.reset();
        PROTO_BACKGROUND_EFFECT.reset();

        // every lease protocol is reset and the map is emptied, so no lookup finds a null protocol.
        let leases = proto_lease(std::mem::take);
        drop(leases);
        PROTO_SYNC.reset();
        PROTO_MESA_DRM.reset();
        PROTO_LINUX_DMA.reset();
    }
}
hyperwm_utils::impl_castable!(ProtocolManager);

impl Default for ProtocolManager {
    fn default() -> Self {
        ProtocolManager::new()
    }
}

impl ProtocolManager {
    fn on_monitor_mode_change(&self, monitor: MonitorSp) {
        let ismirror = monitor.is_mirror();

        // onModeChanged we check if the current mirror status matches the global.
        // mirrored outputs should have their global removed, as they are not physical parts of the
        // layout.

        let name = monitor.name.get();
        let existing = proto_outputs(|o| o.get(&name).cloned());
        if ismirror && existing.is_some() {
            if let Some(o) = existing {
                o.remove();
            }
        } else if !ismirror && existing.as_ref().is_none_or(|o| o.is_defunct()) {
            drop(existing);
            retire_output_global(&name);
            let p = new_output_global(&monitor);
            proto_outputs(|o| o.insert(name.clone(), p.clone()));
            p.self_.set(p.downgrade());
        }

        if let Some(color_management) = PROTO_COLOR_MANAGEMENT.try_pin()
            && G_COMPOSITOR
                .pin()
                .should_change_preferred_image_description()
        {
            log!(
                Err,
                "FIXME: color management protocol is enabled, need a preferred image description id"
            );
            color_management.on_image_preferred_changed(0);
        }
    }

    pub fn new() -> ProtocolManager {
        let s = ProtocolManager {
            mode_change_listeners: Mut::new(HashMap::new()),
            monitor_listeners: Mut::new(MonitorListeners::default()),
        };

        let penablecm = ConfigValue::<Integer>::new("render:cm_enabled");
        let pdebugcm = ConfigValue::<Integer>::new("debug:full_cm_proto");
        let pcmv1_2 = ConfigValue::<Integer>::new("experimental:wp_cm_1_2");
        let penablect = ConfigValue::<Integer>::new("render:commit_timing_enabled");

        // Outputs are a bit dumb, we have to agree.
        // the listener is `G_PROTOCOL_MANAGER`, fetched when the event arrives (the manager is created with `make_unique` and then assigned).
        s.monitor_listeners.borrow_mut().added = crate::event::event_bus::bus()
            .events
            .monitor
            .added
            .listen(|m| {
                // ignore mirrored outputs. I don't think this will ever be hit as mirrors are applied after
                // this event is emitted iirc.
                if m.is_mirror() {
                    return;
                }

                let name = m.name.get();
                retire_output_global(&name);

                let ref_ = new_output_global(m);
                proto_outputs(|o| o.insert(name.clone(), ref_.clone()));
                ref_.self_.set(ref_.downgrade());

                let monitor = m.clone();
                let listener = m.events.mode_changed.listen(move |_| {
                    if let Some(this) = G_PROTOCOL_MANAGER.try_pin() {
                        this.on_monitor_mode_change(monitor.clone());
                    }
                });
                if let Some(this) = G_PROTOCOL_MANAGER.try_pin() {
                    let old = this
                        .mode_change_listeners
                        .borrow_mut()
                        .insert(name, listener);
                    drop(old);
                }
            });

        s.monitor_listeners.borrow_mut().removed = crate::event::event_bus::bus()
            .events
            .monitor
            .removed
            .listen(|m| {
                let name = m.name.get();
                let Some(output) = proto_outputs(|o| o.get(&name).cloned()) else {
                    return;
                };
                output.remove();
                if let Some(this) = G_PROTOCOL_MANAGER.try_pin() {
                    let old = this.mode_change_listeners.borrow_mut().remove(&name);
                    drop(old);
                }
            });

        // Core
        PROTO_SEAT.set(make_unique_cyclic(|this| {
            WlSeatProtocol::new(this, &wayland::WL_SEAT_INTERFACE, 9, "WLSeat")
        }));
        PROTO_DATA.set(make_unique_cyclic(|this| {
            WlDataDeviceProtocol::new(
                this,
                &wayland::WL_DATA_DEVICE_MANAGER_INTERFACE,
                3,
                "WLDataDevice",
            )
        }));
        PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
            WlCompositorProtocol::new(this, &wayland::WL_COMPOSITOR_INTERFACE, 6, "WLCompositor")
        }));
        PROTO_SUBCOMPOSITOR.set(make_unique_cyclic(|this| {
            WlSubcompositorProtocol::new(
                this,
                &wayland::WL_SUBCOMPOSITOR_INTERFACE,
                1,
                "WLSubcompositor",
            )
        }));
        PROTO_SHM.set(make_unique_cyclic(|this| {
            WlShmProtocol::new(this, &wayland::WL_SHM_INTERFACE, 2, "WLSHM")
        }));

        // Extensions
        PROTO_VIEWPORT.set(make_unique_cyclic(|this| {
            ViewporterProtocol::new(this, &viewporter::WP_VIEWPORTER_INTERFACE, 1, "Viewporter")
        }));
        PROTO_TEARING.set(make_unique_cyclic(|this| {
            TearingControlProtocol::new(
                this,
                &hyperwm_protocols::tearing_control_v1::WP_TEARING_CONTROL_MANAGER_V1_INTERFACE,
                1,
                "TearingControl",
            )
        }));
        PROTO_FRACTIONAL.set(make_unique_cyclic(|this| {
            FractionalScaleProtocol::new(
                this,
                &fractional_scale_v1::WP_FRACTIONAL_SCALE_MANAGER_V1_INTERFACE,
                1,
                "FractionalScale",
            )
        }));
        PROTO_XDG_OUTPUT.set(make_unique_cyclic(|this| {
            XdgOutputProtocol::new(
                this,
                &hyperwm_protocols::xdg_output_unstable_v1::ZXDG_OUTPUT_MANAGER_V1_INTERFACE,
                3,
                "XDGOutput",
            )
        }));
        crate::protocols::cursor_shape::PROTO_CURSOR_SHAPE.set(make_unique_cyclic(|this| {
            crate::protocols::cursor_shape::CursorShapeProtocol::new(
                this,
                &hyperwm_protocols::cursor_shape_v1::WP_CURSOR_SHAPE_MANAGER_V1_INTERFACE,
                2,
                "CursorShape",
            )
        }));
        crate::protocols::idle_inhibit::PROTO_IDLE_INHIBIT.set(make_unique_cyclic(|this| {
            crate::protocols::idle_inhibit::IdleInhibitProtocol::new(
                this,
                &hyperwm_protocols::idle_inhibit_unstable_v1::ZWP_IDLE_INHIBIT_MANAGER_V1_INTERFACE,
                1,
                "IdleInhibit",
            )
        }));
        crate::protocols::relative_pointer::PROTO_RELATIVE_POINTER.set(make_unique_cyclic(|this| {
            crate::protocols::relative_pointer::RelativePointerProtocol::new(
                this,
                &hyperwm_protocols::relative_pointer_unstable_v1::ZWP_RELATIVE_POINTER_MANAGER_V1_INTERFACE,
                1,
                "RelativePointer",
            )
        }));
        crate::protocols::xdg_decoration::PROTO_XDG_DECORATION.set(make_unique_cyclic(|this| {
            crate::protocols::xdg_decoration::XdgDecorationProtocol::new(
                this,
                &hyperwm_protocols::xdg_decoration_unstable_v1::ZXDG_DECORATION_MANAGER_V1_INTERFACE,
                2,
                "XDGDecoration",
            )
        }));
        PROTO_ALPHA_MODIFIER.set(make_unique_cyclic(|this| {
            AlphaModifierProtocol::new(
                this,
                &hyperwm_protocols::alpha_modifier_v1::WP_ALPHA_MODIFIER_V1_INTERFACE,
                1,
                "AlphaModifier",
            )
        }));
        PROTO_GAMMA.set(make_unique_cyclic(|this| {
            GammaControlProtocol::new(
                this,
                &hyperwm_protocols::wlr_gamma_control_unstable_v1::ZWLR_GAMMA_CONTROL_MANAGER_V1_INTERFACE,
                1,
                "GammaControl",
            )
        }));
        crate::protocols::foreign_toplevel::PROTO_FOREIGN_TOPLEVEL.set(make_unique_cyclic(|this| {
            crate::protocols::foreign_toplevel::ForeignToplevelProtocol::new(
                this,
                &hyperwm_protocols::ext_foreign_toplevel_list_v1::EXT_FOREIGN_TOPLEVEL_LIST_V1_INTERFACE,
                1,
                "ForeignToplevel",
            )
        }));
        crate::protocols::pointer_gestures::PROTO_POINTER_GESTURES.set(make_unique_cyclic(
            |this| {
                crate::protocols::pointer_gestures::PointerGesturesProtocol::new(
                this,
                &hyperwm_protocols::pointer_gestures_unstable_v1::ZWP_POINTER_GESTURES_V1_INTERFACE,
                3,
                "PointerGestures",
            )
            },
        ));
        crate::protocols::foreign_toplevel_wlr::PROTO_FOREIGN_TOPLEVEL_WLR.set(make_unique_cyclic(|this| {
            crate::protocols::foreign_toplevel_wlr::ForeignToplevelWlrProtocol::new(
                this,
                &hyperwm_protocols::wlr_foreign_toplevel_management_unstable_v1::ZWLR_FOREIGN_TOPLEVEL_MANAGER_V1_INTERFACE,
                3,
                "ForeignToplevelWlr",
            )
        }));
        crate::protocols::shortcuts_inhibit::PROTO_SHORTCUTS_INHIBIT.set(make_unique_cyclic(|this| {
            crate::protocols::shortcuts_inhibit::KeyboardShortcutsInhibitProtocol::new(
                this,
                &hyperwm_protocols::keyboard_shortcuts_inhibit_unstable_v1::ZWP_KEYBOARD_SHORTCUTS_INHIBIT_MANAGER_V1_INTERFACE,
                1,
                "ShortcutsInhibit",
            )
        }));
        crate::protocols::text_input_v1::PROTO_TEXT_INPUT_V1.set(make_unique_cyclic(|this| {
            crate::protocols::text_input_v1::TextInputV1Protocol::new(
                this,
                &hyperwm_protocols::text_input_unstable_v1::ZWP_TEXT_INPUT_MANAGER_V1_INTERFACE,
                1,
                "TextInputV1",
            )
        }));
        crate::protocols::text_input_v3::PROTO_TEXT_INPUT_V3.set(make_unique_cyclic(|this| {
            crate::protocols::text_input_v3::TextInputV3Protocol::new(
                this,
                &hyperwm_protocols::text_input_unstable_v3::ZWP_TEXT_INPUT_MANAGER_V3_INTERFACE,
                1,
                "TextInputV3",
            )
        }));
        crate::protocols::pointer_constraints::PROTO_CONSTRAINTS.set(make_unique_cyclic(|this| {
            crate::protocols::pointer_constraints::PointerConstraintsProtocol::new(
                this,
                &hyperwm_protocols::pointer_constraints_unstable_v1::ZWP_POINTER_CONSTRAINTS_V1_INTERFACE,
                1,
                "PointerConstraints",
            )
        }));
        PROTO_OUTPUT_POWER.set(make_unique_cyclic(|this| {
            OutputPowerProtocol::new(
                this,
                &hyperwm_protocols::wlr_output_power_management_unstable_v1::ZWLR_OUTPUT_POWER_MANAGER_V1_INTERFACE,
                1,
                "OutputPower",
            )
        }));
        crate::protocols::xdg_activation::PROTO_ACTIVATION.set(make_unique_cyclic(|this| {
            crate::protocols::xdg_activation::XdgActivationProtocol::new(
                this,
                &hyperwm_protocols::xdg_activation_v1::XDG_ACTIVATION_V1_INTERFACE,
                1,
                "XDGActivation",
            )
        }));
        crate::protocols::idle_notify::PROTO_IDLE.set(make_unique_cyclic(|this| {
            crate::protocols::idle_notify::IdleNotifyProtocol::new(
                this,
                &hyperwm_protocols::ext_idle_notify_v1::EXT_IDLE_NOTIFIER_V1_INTERFACE,
                2,
                "IdleNotify",
            )
        }));
        crate::protocols::lock_notify::PROTO_LOCK_NOTIFY.set(make_unique_cyclic(|this| {
            crate::protocols::lock_notify::LockNotifyProtocol::new(
                this,
                &hyperwm_protocols::hyperwm_lock_notify_v1::HYPERWM_LOCK_NOTIFIER_V1_INTERFACE,
                1,
                "IdleNotify",
            )
        }));
        crate::protocols::session_lock::PROTO_SESSION_LOCK.set(make_unique_cyclic(|this| {
            crate::protocols::session_lock::SessionLockProtocol::new(
                this,
                &hyperwm_protocols::ext_session_lock_v1::EXT_SESSION_LOCK_MANAGER_V1_INTERFACE,
                1,
                "SessionLock",
            )
        }));
        crate::protocols::input_method_v2::PROTO_IME.set(make_unique_cyclic(|this| {
            crate::protocols::input_method_v2::InputMethodV2Protocol::new(
                this,
                &hyperwm_protocols::input_method_unstable_v2::ZWP_INPUT_METHOD_MANAGER_V2_INTERFACE,
                1,
                "IMEv2",
            )
        }));
        crate::protocols::virtual_keyboard::PROTO_VIRTUAL_KEYBOARD.set(make_unique_cyclic(|this| {
            crate::protocols::virtual_keyboard::VirtualKeyboardProtocol::new(
                this,
                &hyperwm_protocols::virtual_keyboard_unstable_v1::ZWP_VIRTUAL_KEYBOARD_MANAGER_V1_INTERFACE,
                1,
                "VirtualKeyboard",
            )
        }));
        crate::protocols::virtual_pointer::PROTO_VIRTUAL_POINTER.set(make_unique_cyclic(|this| {
            crate::protocols::virtual_pointer::VirtualPointerProtocol::new(
                this,
                &hyperwm_protocols::wlr_virtual_pointer_unstable_v1::ZWLR_VIRTUAL_POINTER_MANAGER_V1_INTERFACE,
                2,
                "VirtualPointer",
            )
        }));
        PROTO_OUTPUT_MANAGEMENT.set(make_unique_cyclic(|this| {
            OutputManagementProtocol::new(
                this,
                &hyperwm_protocols::wlr_output_management_unstable_v1::ZWLR_OUTPUT_MANAGER_V1_INTERFACE,
                4,
                "OutputManagement",
            )
        }));
        // the bindings are HyperWM's own description of the protocol (hyperwm_protocols::kde_server_decoration, docs/SKELETON.md section 9).
        crate::protocols::server_decoration_kde::PROTO_SERVER_DECORATION_KDE.set(make_unique_cyclic(|this| {
            crate::protocols::server_decoration_kde::ServerDecorationKdeProtocol::new(
                this,
                &hyperwm_protocols::kde_server_decoration::ORG_KDE_KWIN_SERVER_DECORATION_MANAGER_INTERFACE,
                1,
                "ServerDecorationKDE",
            )
        }));
        crate::protocols::focus_grab::PROTO_FOCUS_GRAB.set(make_unique_cyclic(|this| {
            crate::protocols::focus_grab::FocusGrabProtocol::new(
                this,
                &hyperwm_protocols::hyperwm_focus_grab_v1::HYPERWM_FOCUS_GRAB_MANAGER_V1_INTERFACE,
                1,
                "FocusGrab",
            )
        }));
        crate::protocols::tablet::PROTO_TABLET.set(make_unique_cyclic(|this| {
            crate::protocols::tablet::TabletV2Protocol::new(
                this,
                &hyperwm_protocols::tablet_v2::ZWP_TABLET_MANAGER_V2_INTERFACE,
                1,
                "TabletV2",
            )
        }));
        PROTO_LAYER_SHELL.set(make_unique_cyclic(|this| {
            LayerShellProtocol::new(
                this,
                &wlr_layer_shell_unstable_v1::ZWLR_LAYER_SHELL_V1_INTERFACE,
                5,
                "LayerShell",
            )
        }));
        PROTO_PRESENTATION.set(make_unique_cyclic(|this| {
            PresentationProtocol::new(
                this,
                &presentation_time::WP_PRESENTATION_INTERFACE,
                2,
                "Presentation",
            )
        }));
        PROTO_XDG_SHELL.set(make_unique_cyclic(|this| {
            XdgShellProtocol::new(this, &xdg_shell::XDG_WM_BASE_INTERFACE, 7, "XDGShell")
        }));
        crate::protocols::data_device_wlr::PROTO_DATA_WLR.set(make_unique_cyclic(|this| {
            crate::protocols::data_device_wlr::DataDeviceWlrProtocol::new(
                this,
                &hyperwm_protocols::wlr_data_control_unstable_v1::ZWLR_DATA_CONTROL_MANAGER_V1_INTERFACE,
                2,
                "DataDeviceWlr",
            )
        }));
        crate::protocols::primary_selection::PROTO_PRIMARY_SELECTION.set(make_unique_cyclic(|this| {
            crate::protocols::primary_selection::PrimarySelectionProtocol::new(
                this,
                &hyperwm_protocols::primary_selection_unstable_v1::ZWP_PRIMARY_SELECTION_DEVICE_MANAGER_V1_INTERFACE,
                1,
                "PrimarySelection",
            )
        }));
        crate::protocols::xwayland_shell::PROTO_XWAYLAND_SHELL.set(make_unique_cyclic(|this| {
            crate::protocols::xwayland_shell::XWaylandShellProtocol::new(
                this,
                &hyperwm_protocols::xwayland_shell_v1::XWAYLAND_SHELL_V1_INTERFACE,
                1,
                "XWaylandShell",
            )
        }));
        crate::protocols::toplevel_mapping::PROTO_TOPLEVEL_MAPPING.set(make_unique_cyclic(|this| {
            crate::protocols::toplevel_mapping::ToplevelMappingProtocol::new(
                this,
                &hyperwm_protocols::hyperwm_toplevel_mapping_v1::HYPERWM_TOPLEVEL_MAPPING_MANAGER_V1_INTERFACE,
                1,
                "ToplevelMapping",
            )
        }));
        crate::protocols::global_shortcuts::PROTO_GLOBAL_SHORTCUTS.set(make_unique_cyclic(|this| {
            crate::protocols::global_shortcuts::GlobalShortcutsProtocol::new(
                this,
                &hyperwm_protocols::hyperwm_global_shortcuts_v1::HYPERWM_GLOBAL_SHORTCUTS_MANAGER_V1_INTERFACE,
                1,
                "GlobalShortcuts",
            )
        }));
        crate::protocols::xdg_dialog::PROTO_XDG_DIALOG.set(make_unique_cyclic(|this| {
            crate::protocols::xdg_dialog::XdgDialogProtocol::new(
                this,
                &hyperwm_protocols::xdg_dialog_v1::XDG_WM_DIALOG_V1_INTERFACE,
                1,
                "XDGDialog",
            )
        }));
        PROTO_SINGLE_PIXEL.set(make_unique_cyclic(|this| {
            SinglePixelProtocol::new(
                this,
                &single_pixel_buffer_v1::WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE,
                1,
                "SinglePixel",
            )
        }));
        crate::protocols::security_context::PROTO_SECURITY_CONTEXT.set(make_unique_cyclic(
            |this| {
                crate::protocols::security_context::SecurityContextProtocol::new(
                this,
                &hyperwm_protocols::security_context_v1::WP_SECURITY_CONTEXT_MANAGER_V1_INTERFACE,
                1,
                "SecurityContext",
            )
            },
        ));
        PROTO_CTM.set(make_unique_cyclic(|this| {
            CtmControlProtocol::new(
                this,
                &hyperwm_protocols::hyperwm_ctm_control_v1::HYPERWM_CTM_CONTROL_MANAGER_V1_INTERFACE,
                2,
                "CTMControl",
            )
        }));
        crate::protocols::input_capture::PROTO_INPUT_CAPTURE.set(make_unique_cyclic(|this| {
            crate::protocols::input_capture::InputCaptureProtocol::new(
                this,
                &hyperwm_protocols::hyperwm_input_capture_v1::HYPERWM_INPUT_CAPTURE_MANAGER_V1_INTERFACE,
                2,
                "InputCapture",
            )
        }));
        PROTO_HYPERWM_SURFACE.set(make_unique_cyclic(|this| {
            HyperwmSurfaceProtocol::new(
                this,
                &hyperwm_protocols::hyperwm_surface_v1::HYPERWM_SURFACE_MANAGER_V1_INTERFACE,
                2,
                "HyperwmSurface",
            )
        }));
        PROTO_CONTENT_TYPE.set(make_unique_cyclic(|this| {
            ContentTypeProtocol::new(
                this,
                &content_type_v1::WP_CONTENT_TYPE_MANAGER_V1_INTERFACE,
                1,
                "ContentType",
            )
        }));
        crate::protocols::xdg_tag::PROTO_XDG_TAG.set(make_unique_cyclic(|this| {
            crate::protocols::xdg_tag::XdgToplevelTagProtocol::new(
                this,
                &hyperwm_protocols::xdg_toplevel_tag_v1::XDG_TOPLEVEL_TAG_MANAGER_V1_INTERFACE,
                1,
                "XDGTag",
            )
        }));
        crate::protocols::xdg_bell::PROTO_XDG_BELL.set(make_unique_cyclic(|this| {
            crate::protocols::xdg_bell::XdgSystemBellProtocol::new(
                this,
                &hyperwm_protocols::xdg_system_bell_v1::XDG_SYSTEM_BELL_V1_INTERFACE,
                1,
                "XDGBell",
            )
        }));
        crate::protocols::hotkey::PROTO_HOTKEY.set(make_unique_cyclic(|this| {
            crate::protocols::hotkey::HotkeyProtocol::new(
                this,
                &hyperwm_protocols::vicinae_hotkey_v1::VICINAE_HOTKEY_MANAGER_V1_INTERFACE,
                1,
                "Hotkey",
            )
        }));
        crate::protocols::xx_hotkey::PROTO_XX_HOTKEY.set(make_unique_cyclic(|this| {
            crate::protocols::xx_hotkey::XxHotkeyProtocol::new(
                this,
                &hyperwm_protocols::xx_hotkey_v1::XX_HOTKEY_MANAGER_V1_INTERFACE,
                1,
                "XXHotkey",
            )
        }));
        crate::protocols::ext_workspace::PROTO_EXT_WORKSPACE.set(make_unique_cyclic(|this| {
            crate::protocols::ext_workspace::ExtWorkspaceProtocol::new(
                this,
                &hyperwm_protocols::ext_workspace_v1::EXT_WORKSPACE_MANAGER_V1_INTERFACE,
                1,
                "ExtWorkspace",
            )
        }));
        crate::protocols::ext_data_device::PROTO_EXT_DATA_DEVICE.set(make_unique_cyclic(|this| {
            crate::protocols::ext_data_device::ExtDataDeviceProtocol::new(
                this,
                &hyperwm_protocols::ext_data_control_v1::EXT_DATA_CONTROL_MANAGER_V1_INTERFACE,
                1,
                "ExtDataDevice",
            )
        }));
        crate::protocols::pointer_warp::PROTO_POINTER_WARP.set(make_unique_cyclic(|this| {
            crate::protocols::pointer_warp::PointerWarpProtocol::new(
                this,
                &hyperwm_protocols::pointer_warp_v1::WP_POINTER_WARP_V1_INTERFACE,
                1,
                "PointerWarp",
            )
        }));
        PROTO_FIFO.set(make_unique_cyclic(|this| {
            FifoProtocol::new(
                this,
                &hyperwm_protocols::fifo_v1::WP_FIFO_MANAGER_V1_INTERFACE,
                1,
                "Fifo",
            )
        }));
        crate::protocols::xdg_foreign_v2::PROTO_XDG_FOREIGN_EXPORTER.set(make_unique_cyclic(
            |this| {
                crate::protocols::xdg_foreign_v2::XdgForeignExporterProtocolV2::new(
                    this,
                    &hyperwm_protocols::xdg_foreign_unstable_v2::ZXDG_EXPORTER_V2_INTERFACE,
                    1,
                    "XDGForeignExporter",
                )
            },
        ));
        crate::protocols::xdg_foreign_v2::PROTO_XDG_FOREIGN_IMPORTER.set(make_unique_cyclic(
            |this| {
                crate::protocols::xdg_foreign_v2::XdgForeignImporterProtocolV2::new(
                    this,
                    &hyperwm_protocols::xdg_foreign_unstable_v2::ZXDG_IMPORTER_V2_INTERFACE,
                    1,
                    "XDGForeignImporter",
                )
            },
        ));
        PROTO_BACKGROUND_EFFECT.set(make_unique_cyclic(|this| {
            BackgroundEffectProtocol::new(
                this,
                &hyperwm_protocols::ext_background_effect_v1::EXT_BACKGROUND_EFFECT_MANAGER_V1_INTERFACE,
                1,
                "BackgroundEffect",
            )
        }));

        if penablect.get() != 0 {
            PROTO_COMMIT_TIMING.set(make_unique_cyclic(|this| {
                CommitTimingProtocol::new(
                    this,
                    &hyperwm_protocols::commit_timing_v1::WP_COMMIT_TIMING_MANAGER_V1_INTERFACE,
                    1,
                    "CommitTiming",
                )
            }));
        }

        // Screensharing Protocols
        crate::protocols::screencopy::PROTO_SCREENCOPY.set(make_unique_cyclic(|this| {
            crate::protocols::screencopy::ScreencopyProtocol::new(
                this,
                &hyperwm_protocols::wlr_screencopy_unstable_v1::ZWLR_SCREENCOPY_MANAGER_V1_INTERFACE,
                3,
                "Screencopy",
            )
        }));
        crate::protocols::toplevel_export::PROTO_TOPLEVEL_EXPORT.set(make_unique_cyclic(|this| {
            crate::protocols::toplevel_export::ToplevelExportProtocol::new(
                this,
                &hyperwm_protocols::hyperwm_toplevel_export_v1::HYPERWM_TOPLEVEL_EXPORT_MANAGER_V1_INTERFACE,
                2,
                "ToplevelExport",
            )
        }));
        // ctor inits actual protos, output and toplevel
        crate::protocols::image_capture_source::PROTO_IMAGE_CAPTURE_SOURCE.set(
            hyperwm_utils::memory::make_unique(
                crate::protocols::image_capture_source::ImageCaptureSourceProtocol::new(),
            ),
        );
        crate::protocols::image_copy_capture::PROTO_IMAGE_COPY_CAPTURE.set(make_unique_cyclic(
            |this| {
                crate::protocols::image_copy_capture::ImageCopyCaptureProtocol::new(
                    this,
                    &hyperwm_protocols::ext_image_copy_capture_v1::EXT_IMAGE_COPY_CAPTURE_MANAGER_V1_INTERFACE,
                    1,
                    "ImageCopyCapture",
                )
            },
        ));

        if penablecm.get() != 0 {
            PROTO_COLOR_MANAGEMENT.set(make_unique_cyclic(|this| {
                ColorManagementProtocol::new_debug(
                    this,
                    &hyperwm_protocols::color_management_v1::WP_COLOR_MANAGER_V1_INTERFACE,
                    if pcmv1_2.get() != 0 { 3 } else { 1 },
                    "ColorManagement",
                    pdebugcm.get() != 0,
                )
            }));
        }

        // ! please read the top of this file before adding another protocol

        let backend = G_COMPOSITOR.pin().backend.get();
        let implementations = if backend.valid() {
            backend.get_implementations()
        } else {
            Vec::new()
        };
        for b in implementations {
            if b.type_() != hyperwm_backend::backend::backend::BackendType::Drm {
                continue;
            }

            let lease = make_shared_cyclic(|this| {
                DrmLeaseProtocol::new(
                    this,
                    &hyperwm_protocols::drm_lease_v1::WP_DRM_LEASE_DEVICE_V1_INTERFACE,
                    1,
                    "DRMLease",
                    b.clone(),
                )
            });
            if lease.good() {
                let name = lease.get_device_name();
                let old = proto_lease(|map| match map.entry(name) {
                    // `emplace` keeps an existing entry
                    std::collections::hash_map::Entry::Occupied(_) => Some(lease),
                    std::collections::hash_map::Entry::Vacant(v) => {
                        v.insert(lease);
                        None
                    }
                });
                drop(old);
            } else {
                drop(lease);
            }

            // the renderer is reached through `try_pin` (no renderer in tests that create none: explicit sync stays off).
            let explicit_sync_supported = G_RENDERER
                .try_pin()
                .is_some_and(|r| r.explicit_sync_supported());
            if explicit_sync_supported && !PROTO_SYNC.valid() {
                if G_COMPOSITOR.pin().supports_drm_syncobj_timeline() {
                    PROTO_SYNC.set(make_unique_cyclic(|this| {
                        DrmSyncobjProtocol::new(
                            this,
                            &linux_drm_syncobj_v1::WP_LINUX_DRM_SYNCOBJ_MANAGER_V1_INTERFACE,
                            1,
                            "DRMSyncobj",
                        )
                    }));
                    log!(
                        Debug,
                        "DRM Syncobj Timeline support detected, enabling explicit sync protocol"
                    );
                } else {
                    log!(
                        Warn,
                        "DRM Syncobj Timeline not supported, skipping explicit sync protocol"
                    );
                }
            }
        }

        // the renderer is reached through `try_pin`; without a renderer (tests that create none) the formats of an installed dmabuf importer (render::renderer's seam; none: no formats).
        let drm_formats = match G_RENDERER.try_pin() {
            Some(renderer) => renderer.get_drm_formats(),
            None => crate::render::renderer::dmabuf_importer()
                .map(|i| i.drm_formats())
                .unwrap_or_default(),
        };
        if !drm_formats.is_empty() {
            PROTO_MESA_DRM.set(make_unique_cyclic(|this| {
                MesaDrmProtocol::new(
                    this,
                    &hyperwm_protocols::wayland_drm::WL_DRM_INTERFACE,
                    2,
                    "MesaDRM",
                )
            }));
            PROTO_LINUX_DMA.set(make_unique_cyclic(|this| {
                LinuxDmaBufV1Protocol::new(
                    this,
                    &linux_dmabuf_v1::ZWP_LINUX_DMABUF_V1_INTERFACE,
                    5,
                    "LinuxDMABUF",
                )
            }));
        } else {
            log!(
                Warn,
                "ProtocolManager: Not binding linux-dmabuf and MesaDRM: DMABUF not available"
            );
        }

        s
    }

    /// Whether global privileged.
    pub fn is_global_privileged(&self, global: &Global) -> bool {
        let outputs: Vec<Sp<WlOutputProtocol>> = proto_outputs(|o| o.values().cloned().collect());
        for v in &outputs {
            if v.get_global().as_ref() == Some(global) {
                return false;
            }
        }
        drop(outputs);

        // this is a static whitelist of allowed protocols,
        // outputs are dynamic so we checked them above
        // the whitelist is built on each call (a function static would capture the globals of the first call); the protocols of later fleets are absent (`None`) until those fleets create them.
        let allowed_whitelist: Vec<Option<Global>> = vec![
            PROTO_SEAT.try_pin().and_then(|p| p.get_global()),
            PROTO_DATA.try_pin().and_then(|p| p.get_global()),
            PROTO_COMPOSITOR.try_pin().and_then(|p| p.get_global()),
            PROTO_SUBCOMPOSITOR.try_pin().and_then(|p| p.get_global()),
            PROTO_SHM.try_pin().and_then(|p| p.get_global()),
            PROTO_VIEWPORT.try_pin().and_then(|p| p.get_global()),
            PROTO_TEARING.try_pin().and_then(|p| p.get_global()),
            PROTO_FRACTIONAL.try_pin().and_then(|p| p.get_global()),
            crate::protocols::cursor_shape::PROTO_CURSOR_SHAPE
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::idle_inhibit::PROTO_IDLE_INHIBIT
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::relative_pointer::PROTO_RELATIVE_POINTER
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::pointer_gestures::PROTO_POINTER_GESTURES
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::shortcuts_inhibit::PROTO_SHORTCUTS_INHIBIT
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::text_input_v1::PROTO_TEXT_INPUT_V1
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::text_input_v3::PROTO_TEXT_INPUT_V3
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::pointer_constraints::PROTO_CONSTRAINTS
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::idle_notify::PROTO_IDLE
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::tablet::PROTO_TABLET
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::xdg_decoration::PROTO_XDG_DECORATION
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::xdg_activation::PROTO_ACTIVATION
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::server_decoration_kde::PROTO_SERVER_DECORATION_KDE
                .try_pin()
                .and_then(|p| p.get_global()),
            PROTO_ALPHA_MODIFIER.try_pin().and_then(|p| p.get_global()),
            PROTO_PRESENTATION.try_pin().and_then(|p| p.get_global()),
            PROTO_XDG_SHELL.try_pin().and_then(|p| p.get_global()),
            crate::protocols::xdg_dialog::PROTO_XDG_DIALOG
                .try_pin()
                .and_then(|p| p.get_global()),
            PROTO_SINGLE_PIXEL.try_pin().and_then(|p| p.get_global()),
            crate::protocols::primary_selection::PROTO_PRIMARY_SELECTION
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::xdg_tag::PROTO_XDG_TAG
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::xdg_bell::PROTO_XDG_BELL
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::xdg_foreign_v2::PROTO_XDG_FOREIGN_EXPORTER
                .try_pin()
                .and_then(|p| p.get_global()),
            crate::protocols::xdg_foreign_v2::PROTO_XDG_FOREIGN_IMPORTER
                .try_pin()
                .and_then(|p| p.get_global()),
            PROTO_HYPERWM_SURFACE.try_pin().and_then(|p| p.get_global()),
            PROTO_FIFO.try_pin().and_then(|p| p.get_global()),
            PROTO_COMMIT_TIMING.try_pin().and_then(|p| p.get_global()),
            PROTO_BACKGROUND_EFFECT
                .try_pin()
                .and_then(|p| p.get_global()),
            PROTO_SYNC.try_pin().and_then(|p| p.get_global()),
            PROTO_MESA_DRM.try_pin().and_then(|p| p.get_global()),
            PROTO_LINUX_DMA.try_pin().and_then(|p| p.get_global()),
            PROTO_COLOR_MANAGEMENT
                .try_pin()
                .and_then(|p| p.get_global()),
        ];

        !allowed_whitelist.iter().any(|g| g.as_ref() == Some(global))
    }
}

global!(
    pub static G_PROTOCOL_MANAGER: ProtocolManager
);
