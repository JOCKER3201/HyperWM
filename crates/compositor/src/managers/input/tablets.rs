// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// The tablet methods are an `impl InputManager` block (the rest of the manager is unit input-core's).
// Naming a new device cannot fail here.
// The destroy listeners capture the device weakly.
// The shell's elements as focus targets (docs/DESKTOP.md, section 4.4): a tablet tool focuses what the pointer focuses (`refocus_tablet` reads the seat's pointer focus), so a shell element under the pointer, which clears the seat's pointer focus, unfocuses the tool as for no surface.

use hyperwm_backend::input::input::{
    ITablet, ITabletPad, ITabletTool, TabletToolType as BackendTabletToolType,
};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Sp, Wp};
use hyperwm_utils::upcast;

use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::window::window::Window;
use crate::desktop::view::wl_surface::WlSurface;
use crate::devices::i_hid::IHID;
use crate::devices::tablet::{
    Tablet, TabletAxisEvent, TabletButtonEvent, TabletPad, TabletPadButtonEvent,
    TabletPadRingEvent, TabletPadStripEvent, TabletProximityEvent, TabletTipEvent, TabletTool,
    tablet_tool_axes,
};
use crate::event::event_bus::{CallbackInfo, bus};
use crate::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::pointer::pointer_manager::mgr as pointer_mgr;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::data_device::PROTO_DATA;
use crate::protocols::tablet::PROTO_TABLET;

fn unfocus_tool(tool: &Sp<TabletTool>) {
    if !tool.get_surface().valid() {
        return;
    }

    tool.set_surface(Sp::null());
    if tool.is_down.get() {
        PROTO_TABLET.pin().up(tool.clone());
    }
    for b in tool.buttons_down.get() {
        PROTO_TABLET
            .pin()
            .button_tool(tool.clone(), b, u32::from(false));
    }
    PROTO_TABLET.pin().proximity_out(tool.clone());
}

fn focus_tool(tool: &Sp<TabletTool>, tablet: &Sp<Tablet>, surf: Sp<WlSurfaceResource>) {
    if tool.get_surface() == surf || !surf.valid() {
        return;
    }

    if tool.get_surface().valid() && tool.get_surface() != surf {
        unfocus_tool(tool);
    }

    tool.set_surface(surf.clone());
    PROTO_TABLET
        .pin()
        .proximity_in(tool.clone(), tablet.clone(), surf);
    if tool.is_down.get() {
        PROTO_TABLET.pin().down(tool.clone());
    }
    for b in tool.buttons_down.get() {
        PROTO_TABLET
            .pin()
            .button_tool(tool.clone(), b, u32::from(true));
    }
}

/// Refocuses a tablet tool (`motion` tells whether it is a motion).
fn refocus_tablet(tab: &Sp<Tablet>, tool: &Sp<TabletTool>, motion: bool) {
    let pointer_focus = G_SEAT_MANAGER.pin().state.borrow().pointer_focus.lock();
    let lasthlsurface = WlSurface::from_resource(pointer_focus.clone());

    if !lasthlsurface.valid() || !tool.active.get() {
        if tool.get_surface().valid() {
            unfocus_tool(tool);
        }

        return;
    }

    let Some(box_) = lasthlsurface.get_surface_box_global() else {
        if tool.get_surface().valid() {
            unfocus_tool(tool);
        }

        return;
    };

    let cursorpos = G_INPUT_MANAGER.pin().get_mouse_coords_internal();

    focus_tool(tool, tab, pointer_focus);

    if !motion {
        return;
    }

    let window = Window::from_view(&lasthlsurface.view());

    if lasthlsurface.constraint().valid()
        && tool.backend_device().tablet_tool_base().type_.get() != BackendTabletToolType::Mouse
    {
        // cursor logic will completely break here as the cursor will be locked.
        // let's just "map" the desired position to the constraint area.

        // yes, this technically ignores any regions set by the app. Too bad!
        let mut local = if window.valid() {
            tool.absolute_pos.get() * IGeometric::size(&*window, GeometricValueType::Goal)
        } else {
            tool.absolute_pos.get() * box_.size()
        };

        if window.valid() && window.backend().is_x11() {
            local = window.backend().surface_local_to_buffer(local);
        }

        PROTO_TABLET.pin().motion(tool.clone(), local);
        return;
    }

    let mut local = cursorpos - box_.pos();

    if window.valid() && window.backend().is_x11() {
        local = window.backend().surface_local_to_buffer(local);
    }

    PROTO_TABLET.pin().motion(tool.clone(), local);
}

fn transform_to_active_region(pos: Vector2D, active_area: CBox) -> Vector2D {
    let mut new_pos = pos;

    //Calculate transformations if active area is set
    if !active_area.empty() {
        if !pos.x.is_nan() {
            new_pos.x = (pos.x - active_area.x) / (active_area.w - active_area.x);
        }
        if !pos.y.is_nan() {
            new_pos.y = (pos.y - active_area.y) / (active_area.h - active_area.y);
        }
    }

    new_pos
}

impl InputManager {
    pub fn on_tablet_axis(&self, e: TabletAxisEvent) {
        if !e.tablet.enabled.get() {
            return;
        }

        let mut info = (e.clone(), CallbackInfo::default());
        bus().events.input.tablet.axis.emit_ref(&mut info);
        if info.1.cancelled {
            return;
        }

        let ptab = e.tablet.clone();
        let ptool = self.ensure_tablet_tool_present(e.tool.clone());

        if e.updated_axes
            & (tablet_tool_axes::HID_TABLET_TOOL_AXIS_X | tablet_tool_axes::HID_TABLET_TOOL_AXIS_Y)
            != 0
        {
            ptool.active.set(true);

            let x = if e.updated_axes & tablet_tool_axes::HID_TABLET_TOOL_AXIS_X != 0 {
                e.axis.x
            } else {
                f64::NAN
            };
            let dx = if e.updated_axes & tablet_tool_axes::HID_TABLET_TOOL_AXIS_X != 0 {
                e.axis_delta.x
            } else {
                f64::NAN
            };
            let y = if e.updated_axes & tablet_tool_axes::HID_TABLET_TOOL_AXIS_Y != 0 {
                e.axis.y
            } else {
                f64::NAN
            };
            let dy = if e.updated_axes & tablet_tool_axes::HID_TABLET_TOOL_AXIS_Y != 0 {
                e.axis_delta.y
            } else {
                f64::NAN
            };

            let delta = Vector2D::new(
                if dx.is_nan() { 0.0 } else { dx },
                if dy.is_nan() { 0.0 } else { dy },
            );

            match e.tool.tablet_tool_base().type_.get() {
                BackendTabletToolType::Mouse => {
                    pointer_mgr().pin().move_(delta);
                }
                _ => {
                    if !x.is_nan() {
                        ptool.absolute_pos.borrow_mut().x = x;
                    }
                    if !y.is_nan() {
                        ptool.absolute_pos.borrow_mut().y = y;
                    }

                    if ptab.relative_input.get() {
                        pointer_mgr().pin().move_(delta);
                    } else {
                        pointer_mgr().pin().warp_absolute(
                            transform_to_active_region(Vector2D::new(x, y), ptab.active_area.get()),
                            upcast!(ptab.clone(), dyn IHID),
                            Wp::default(),
                        );
                    }
                }
            }

            self.last_input_touch.set(false);
            if !ptool.is_down.get() || PROTO_DATA.try_pin().is_some_and(|d| d.dnd_active()) {
                self.simulate_mouse_movement();
            }
            refocus_tablet(&ptab, &ptool, true);
            self.last_cursor_movement.borrow_mut().reset();
        }

        if e.updated_axes & tablet_tool_axes::HID_TABLET_TOOL_AXIS_PRESSURE != 0 {
            PROTO_TABLET.pin().pressure(ptool.clone(), e.pressure);
        }

        if e.updated_axes & tablet_tool_axes::HID_TABLET_TOOL_AXIS_DISTANCE != 0 {
            PROTO_TABLET.pin().distance(ptool.clone(), e.distance);
        }

        if e.updated_axes & tablet_tool_axes::HID_TABLET_TOOL_AXIS_ROTATION != 0 {
            PROTO_TABLET.pin().rotation(ptool.clone(), e.rotation);
        }

        if e.updated_axes & tablet_tool_axes::HID_TABLET_TOOL_AXIS_SLIDER != 0 {
            PROTO_TABLET.pin().slider(ptool.clone(), e.slider);
        }

        if e.updated_axes & tablet_tool_axes::HID_TABLET_TOOL_AXIS_WHEEL != 0 {
            PROTO_TABLET.pin().wheel(ptool.clone(), e.wheel_delta);
        }

        if e.updated_axes & tablet_tool_axes::HID_TABLET_TOOL_AXIS_TILT_X != 0 {
            ptool.tilt.borrow_mut().x = e.tilt.x;
        }

        if e.updated_axes & tablet_tool_axes::HID_TABLET_TOOL_AXIS_TILT_Y != 0 {
            ptool.tilt.borrow_mut().y = e.tilt.y;
        }

        if e.updated_axes
            & (tablet_tool_axes::HID_TABLET_TOOL_AXIS_TILT_X
                | tablet_tool_axes::HID_TABLET_TOOL_AXIS_TILT_Y)
            != 0
        {
            PROTO_TABLET.pin().tilt(ptool.clone(), ptool.tilt.get());
        }
    }

    pub fn on_tablet_tip(&self, e: TabletTipEvent) {
        if !e.tablet.enabled.get() {
            if !e.in_ {
                let ptool = self.ensure_tablet_tool_present(e.tool.clone());
                if ptool.is_down.get() {
                    PROTO_TABLET.pin().up(ptool.clone());
                }
                ptool.is_down.set(false);
            }
            return;
        }

        let mut info = (e.clone(), CallbackInfo::default());
        bus().events.input.tablet.tip.emit_ref(&mut info);
        if info.1.cancelled {
            return;
        }

        let ptab = e.tablet.clone();
        let ptool = self.ensure_tablet_tool_present(e.tool.clone());
        let pos = e.tip;

        if ptab.relative_input.get() {
            pointer_mgr().pin().move_(Vector2D::new(0.0, 0.0));
        } else {
            pointer_mgr().pin().warp_absolute(
                transform_to_active_region(pos, ptab.active_area.get()),
                upcast!(ptab.clone(), dyn IHID),
                Wp::default(),
            );
        }

        if e.in_ {
            self.refocus(None);
        }

        refocus_tablet(&ptab, &ptool, true);

        if e.in_ {
            PROTO_TABLET.pin().down(ptool.clone());
        } else {
            PROTO_TABLET.pin().up(ptool.clone());
        }

        ptool.is_down.set(e.in_);
    }

    pub fn on_tablet_button(&self, e: TabletButtonEvent) {
        if !e.tablet.enabled.get() {
            if !e.down {
                let ptool = self.ensure_tablet_tool_present(e.tool.clone());
                let before = ptool.buttons_down.len();
                ptool.buttons_down.erase_if(|b| *b == e.button);
                if ptool.buttons_down.len() < before {
                    PROTO_TABLET
                        .pin()
                        .button_tool(ptool.clone(), e.button, u32::from(false));
                }
            }
            return;
        }

        let mut info = (e.clone(), CallbackInfo::default());
        bus().events.input.tablet.button.emit_ref(&mut info);
        if info.1.cancelled {
            return;
        }

        let ptool = self.ensure_tablet_tool_present(e.tool.clone());

        if e.down {
            self.refocus(None);
        }

        PROTO_TABLET
            .pin()
            .button_tool(ptool.clone(), e.button, u32::from(e.down));

        if e.down {
            ptool.buttons_down.push(e.button);
        } else {
            ptool.buttons_down.erase_if(|b| *b == e.button);
        }
    }

    pub fn on_tablet_proximity(&self, e: TabletProximityEvent) {
        if !e.tablet.enabled.get() {
            if !e.in_ {
                let ptool = self.ensure_tablet_tool_present(e.tool.clone());
                if ptool.get_surface().valid() {
                    unfocus_tool(&ptool);
                }
                ptool.active.set(false);
                ptool.is_down.set(false);
                ptool.buttons_down.clear();
                self.last_input_tablet.set(false);
            }
            return;
        }

        let mut info = (e.clone(), CallbackInfo::default());
        bus().events.input.tablet.proximity.emit_ref(&mut info);
        if info.1.cancelled {
            return;
        }

        let ptab = e.tablet.clone();
        let ptool = self.ensure_tablet_tool_present(e.tool.clone());

        ptool.active.set(e.in_);

        if !e.in_ {
            self.last_input_tablet.set(false);
            if ptool.get_surface().valid() {
                unfocus_tool(&ptool);
            }
        } else {
            self.last_input_tablet.set(true);
            self.simulate_mouse_movement();
            refocus_tablet(&ptab, &ptool, false);
        }
    }

    /// HyperWM (docs/DESKTOP.md, section 4.9): the session got locked. Every
    /// tablet tool leaves the client surface it is on (its tip and buttons
    /// released, proximity out), as a tool leaving a surface does; at its
    /// next event it focuses what the pointer focuses then (a lock surface,
    /// or nothing). Otherwise a pen that was down on a window would stay
    /// there, and its strokes would keep reaching that window under the lock
    /// screen.
    pub fn unfocus_tablet_tools(&self) {
        for tool in self.tablet_tools.snapshot() {
            if tool.get_surface().valid() {
                unfocus_tool(&tool);
            }
        }
    }

    pub fn new_tablet(&self, device: Sp<dyn ITablet>) {
        let pnewtablet = Tablet::create(device.clone());
        self.tablets.push(pnewtablet.clone());
        self.hids.push(upcast!(pnewtablet.downgrade(), dyn IHID));

        pnewtablet
            .hid_base()
            .config_name
            .set(self.get_name_for_new_device(&device.get_name()));

        pointer_mgr().pin().attach_tablet(pnewtablet.clone());

        let tablet = pnewtablet.downgrade();
        pnewtablet
            .hid_base()
            .events
            .destroy
            .listen_static(move |_| {
                let tablet = tablet.lock();
                if let Some(im) = G_INPUT_MANAGER.try_pin() {
                    im.destroy_tablet(tablet);
                }
            });

        self.set_tablet_configs();
    }

    pub fn ensure_tablet_tool_present(&self, tool: Sp<dyn ITabletTool>) -> Sp<TabletTool> {
        for t in self.tablet_tools.snapshot() {
            if t.backend_device() == tool {
                return t;
            }
        }

        let ptool = TabletTool::create(tool.clone());
        self.tablet_tools.push(ptool.clone());
        self.hids.push(upcast!(ptool.downgrade(), dyn IHID));

        ptool
            .hid_base()
            .config_name
            .set(self.get_name_for_new_device(&tool.get_name()));

        let weak = ptool.downgrade();
        ptool.hid_base().events.destroy.listen_static(move |_| {
            let tool = weak.lock();
            if let Some(im) = G_INPUT_MANAGER.try_pin() {
                im.destroy_tablet_tool(tool);
            }
        });

        self.set_tablet_tool_configs();

        ptool
    }

    pub fn new_tablet_pad(&self, device: Sp<dyn ITabletPad>) {
        let pnewpad = TabletPad::create(device.clone());
        self.tablet_pads.push(pnewpad.clone());
        self.hids.push(upcast!(pnewpad.downgrade(), dyn IHID));

        pnewpad
            .hid_base()
            .config_name
            .set(self.get_name_for_new_device(&device.get_name()));

        let pad = pnewpad.downgrade();
        pnewpad.hid_base().events.destroy.listen_static({
            let pad = pad.clone();
            move |_| {
                let pad = pad.lock();
                if let Some(im) = G_INPUT_MANAGER.try_pin() {
                    im.destroy_tablet_pad(pad);
                }
            }
        });

        pnewpad.pad_events.button.listen_static({
            let pad = pad.clone();
            move |event: &TabletPadButtonEvent| {
                let ppad = pad.lock();

                PROTO_TABLET
                    .pin()
                    .mode(ppad.clone(), 0, event.mode, event.time_ms);
                PROTO_TABLET.pin().button_pad(
                    ppad,
                    event.button,
                    event.time_ms,
                    u32::from(event.down),
                );
            }
        });

        pnewpad.pad_events.strip.listen_static({
            let pad = pad.clone();
            move |event: &TabletPadStripEvent| {
                let ppad = pad.lock();
                PROTO_TABLET.pin().strip(
                    ppad,
                    event.strip,
                    event.position,
                    event.finger,
                    event.time_ms,
                );
            }
        });

        pnewpad.pad_events.ring.listen_static({
            let pad = pad.clone();
            move |event: &TabletPadRingEvent| {
                let ppad = pad.lock();
                PROTO_TABLET.pin().ring(
                    ppad,
                    event.ring,
                    event.position,
                    event.finger,
                    event.time_ms,
                );
            }
        });

        pnewpad
            .pad_events
            .attach
            .listen_static(move |tool: &Sp<TabletTool>| {
                if let Some(pad) = pad.try_pin() {
                    pad.parent.set(tool.downgrade());
                }
            });
    }
}
