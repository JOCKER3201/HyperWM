// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// The event structs of the tablet and the tablet pad are module-level `Tablet*Event` and `TabletPad*Event` types.
// The tablet protocol's `register_device` for a tablet, a tool and a pad are `register_device_tablet`, `register_device_tool` and `register_device_pad`.
// `TabletPad::groups()` reads the backend pad's groups for the tablet protocol.

use hyperwm_backend::input::input::{
    ITablet, ITabletPad, ITabletTool, TABLET_TOOL_AXIS_DISTANCE, TABLET_TOOL_AXIS_PRESSURE,
    TABLET_TOOL_AXIS_ROTATION, TABLET_TOOL_AXIS_SLIDER, TABLET_TOOL_AXIS_TILT_X,
    TABLET_TOOL_AXIS_TILT_Y, TABLET_TOOL_AXIS_WHEEL, TABLET_TOOL_AXIS_X, TABLET_TOOL_AXIS_Y,
    TABLET_TOOL_CAPABILITY_DISTANCE, TABLET_TOOL_CAPABILITY_PRESSURE,
    TABLET_TOOL_CAPABILITY_ROTATION, TABLET_TOOL_CAPABILITY_SLIDER, TABLET_TOOL_CAPABILITY_TILT,
    TABLET_TOOL_CAPABILITY_WHEEL, TabletPadGroup, TabletPadRingSource, TabletPadStripSource,
};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::{ListenerHandle, SignalT};

use crate::devices::i_hid::{HidBase, HidCapabilityType, HidType, IHID};
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::tablet::PROTO_TABLET;

/// The tablet tool axes constants.
pub mod tablet_tool_axes {
    pub const HID_TABLET_TOOL_AXIS_X: u32 = 1 << 0;
    pub const HID_TABLET_TOOL_AXIS_Y: u32 = 1 << 1;
    pub const HID_TABLET_TOOL_AXIS_TILT_X: u32 = 1 << 2;
    pub const HID_TABLET_TOOL_AXIS_TILT_Y: u32 = 1 << 3;
    pub const HID_TABLET_TOOL_AXIS_DISTANCE: u32 = 1 << 4;
    pub const HID_TABLET_TOOL_AXIS_PRESSURE: u32 = 1 << 5;
    pub const HID_TABLET_TOOL_AXIS_ROTATION: u32 = 1 << 6;
    pub const HID_TABLET_TOOL_AXIS_SLIDER: u32 = 1 << 7;
    pub const HID_TABLET_TOOL_AXIS_WHEEL: u32 = 1 << 8;
}

/// The tablet events.
#[derive(Default)]
pub struct TabletEvents {
    pub axis: SignalT<TabletAxisEvent>,
    pub proximity: SignalT<TabletProximityEvent>,
    pub tip: SignalT<TabletTipEvent>,
    pub button: SignalT<TabletButtonEvent>,
}

/// The listeners of the tablet.
#[derive(Default)]
pub struct TabletListeners {
    pub destroy: ListenerHandle,
    pub axis: ListenerHandle,
    pub proximity: ListenerHandle,
    pub tip: ListenerHandle,
    pub button: ListenerHandle,
}

/// A tablet device. Tablets don't have an interface for now, if
/// there will be a need it's trivial to do.
pub struct Tablet {
    hid: HidBase,
    pub tablet_events: TabletEvents,
    pub self_: Mut<Wp<Tablet>>,
    pub relative_input: Mut<bool>,
    pub absolute_pos: Mut<bool>,
    pub enabled: Mut<bool>,
    pub bound_output: Mut<String>,
    pub active_area: Mut<CBox>,
    pub bound_box: Mut<CBox>,
    tablet: Mut<Wp<dyn ITablet>>,
    listeners: Mut<TabletListeners>,
}

impl Object for Tablet {
    /// Releases the resources of the object.
    fn destructor(&self) {
        PROTO_TABLET.pin().recheck_registered_devices();
    }
}

/// Maps the backend's axis bits to the tablet tool axes.
fn backend_axes_to_tablet_axes(axes: u32) -> u32 {
    use tablet_tool_axes::*;
    let mut result = 0;
    if axes & TABLET_TOOL_AXIS_X != 0 {
        result |= HID_TABLET_TOOL_AXIS_X;
    }
    if axes & TABLET_TOOL_AXIS_Y != 0 {
        result |= HID_TABLET_TOOL_AXIS_Y;
    }
    if axes & TABLET_TOOL_AXIS_DISTANCE != 0 {
        result |= HID_TABLET_TOOL_AXIS_DISTANCE;
    }
    if axes & TABLET_TOOL_AXIS_PRESSURE != 0 {
        result |= HID_TABLET_TOOL_AXIS_PRESSURE;
    }
    if axes & TABLET_TOOL_AXIS_TILT_X != 0 {
        result |= HID_TABLET_TOOL_AXIS_TILT_X;
    }
    if axes & TABLET_TOOL_AXIS_TILT_Y != 0 {
        result |= HID_TABLET_TOOL_AXIS_TILT_Y;
    }
    if axes & TABLET_TOOL_AXIS_ROTATION != 0 {
        result |= HID_TABLET_TOOL_AXIS_ROTATION;
    }
    if axes & TABLET_TOOL_AXIS_SLIDER != 0 {
        result |= HID_TABLET_TOOL_AXIS_SLIDER;
    }
    if axes & TABLET_TOOL_AXIS_WHEEL != 0 {
        result |= HID_TABLET_TOOL_AXIS_WHEEL;
    }
    result
}

impl IHID for Tablet {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }

    /// The capabilities of the device.
    fn get_capabilities(&self) -> u32 {
        HidCapabilityType::Pointer as u32 | HidCapabilityType::Tablet as u32
    }

    /// The type of the device.
    fn get_type(&self) -> HidType {
        HidType::Tablet
    }
}

hyperwm_utils::impl_castable!(Tablet: dyn IHID);

impl Tablet {
    pub fn create(tablet: Sp<dyn ITablet>) -> Sp<Tablet> {
        let p_tab = make_shared_cyclic(|this| Tablet::new(this, tablet));

        p_tab.self_.set(p_tab.downgrade());

        PROTO_TABLET.pin().register_device_tablet(p_tab.clone());

        p_tab
    }

    /// The backend device.
    pub fn backend_device(&self) -> Sp<dyn ITablet> {
        self.tablet.lock()
    }

    fn new(this: &Wp<Tablet>, tablet_: Sp<dyn ITablet>) -> Tablet {
        let s = Tablet {
            hid: HidBase::default(),
            tablet_events: TabletEvents::default(),
            self_: Mut::new(Wp::null()),
            relative_input: Mut::new(false),
            absolute_pos: Mut::new(false),
            enabled: Mut::new(true),
            bound_output: Mut::new(String::new()),
            active_area: Mut::new(CBox::default()),
            bound_box: Mut::new(CBox::default()),
            tablet: Mut::new(tablet_.downgrade()),
            listeners: Mut::new(TabletListeners::default()),
        };

        let tablet = s.tablet.lock();
        if tablet.is_null() {
            return s;
        }

        let events = &tablet.tablet_base().events;
        let mut l = s.listeners.borrow_mut();

        let t = this.clone();
        l.destroy = events.destroy.listen(move |_| {
            let this = t.pin();
            this.tablet.reset();
            this.hid.events.destroy.emit(());
        });

        let t = this.clone();
        l.axis = events.axis.listen(move |event| {
            let this = t.pin();
            this.tablet_events.axis.emit(TabletAxisEvent {
                tool: event.tool.clone(),
                tablet: this.self_.lock(),
                time_ms: event.time_ms,
                updated_axes: backend_axes_to_tablet_axes(event.updated_axes),
                axis: event.absolute,
                axis_delta: event.delta,
                tilt: event.tilt,
                pressure: event.pressure,
                distance: event.distance,
                rotation: event.rotation,
                slider: event.slider,
                wheel_delta: event.wheel_delta,
            });
        });

        let t = this.clone();
        l.proximity = events.proximity.listen(move |event| {
            let this = t.pin();
            this.tablet_events.proximity.emit(TabletProximityEvent {
                tool: event.tool.clone(),
                tablet: this.self_.lock(),
                time_ms: event.time_ms,
                proximity: event.absolute,
                in_: event.in_,
            });
        });

        let t = this.clone();
        l.tip = events.tip.listen(move |event| {
            let this = t.pin();
            this.tablet_events.tip.emit(TabletTipEvent {
                tool: event.tool.clone(),
                tablet: this.self_.lock(),
                time_ms: event.time_ms,
                tip: event.absolute,
                in_: event.down,
            });
        });

        let t = this.clone();
        l.button = events.button.listen(move |event| {
            let this = t.pin();
            this.tablet_events.button.emit(TabletButtonEvent {
                tool: event.tool.clone(),
                tablet: this.self_.lock(),
                time_ms: event.time_ms,
                button: event.button,
                down: event.down,
            });
        });

        drop(l);

        s.hid.device_name.set(tablet.get_name());

        s
    }
}

/// The tablet pad button event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabletPadButtonEvent {
    pub time_ms: u32,
    pub button: u32,
    pub down: bool,
    pub mode: u32,
    pub group: u32,
}

/// The tablet pad ring event.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TabletPadRingEvent {
    pub time_ms: u32,
    pub finger: bool,
    pub ring: u32,
    pub position: f64,
    pub mode: u32,
}

/// The tablet pad strip event.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TabletPadStripEvent {
    pub time_ms: u32,
    pub finger: bool,
    pub strip: u32,
    pub position: f64,
    pub mode: u32,
}

/// The tablet pad events.
#[derive(Default)]
pub struct TabletPadEvents {
    pub button: SignalT<TabletPadButtonEvent>,
    pub ring: SignalT<TabletPadRingEvent>,
    pub strip: SignalT<TabletPadStripEvent>,
    pub attach: SignalT<Sp<TabletTool>>,
}

/// The listeners of the tablet pad.
#[derive(Default)]
pub struct TabletPadListeners {
    pub destroy: ListenerHandle,
    pub ring: ListenerHandle,
    pub strip: ListenerHandle,
    pub button: ListenerHandle,
    pub attach: ListenerHandle,
}

/// The tablet pad.
pub struct TabletPad {
    hid: HidBase,
    pub pad_events: TabletPadEvents,
    pub self_: Mut<Wp<TabletPad>>,
    pub parent: Mut<Wp<TabletTool>>,
    pad: Mut<Wp<dyn ITabletPad>>,
    listeners: Mut<TabletPadListeners>,
}

impl Object for TabletPad {
    /// Releases the resources of the object.
    fn destructor(&self) {
        PROTO_TABLET.pin().recheck_registered_devices();
    }
}

impl IHID for TabletPad {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }

    /// The capabilities of the device.
    fn get_capabilities(&self) -> u32 {
        HidCapabilityType::Tablet as u32
    }

    /// The type of the device.
    fn get_type(&self) -> HidType {
        HidType::TabletPad
    }
}

hyperwm_utils::impl_castable!(TabletPad: dyn IHID);

impl TabletPad {
    pub fn create(pad: Sp<dyn ITabletPad>) -> Sp<TabletPad> {
        let p_tab = make_shared_cyclic(|this| TabletPad::new(this, pad));

        p_tab.self_.set(p_tab.downgrade());

        PROTO_TABLET.pin().register_device_pad(p_tab.clone());

        p_tab
    }

    fn new(this: &Wp<TabletPad>, pad_: Sp<dyn ITabletPad>) -> TabletPad {
        let s = TabletPad {
            hid: HidBase::default(),
            pad_events: TabletPadEvents::default(),
            self_: Mut::new(Wp::null()),
            parent: Mut::new(Wp::null()),
            pad: Mut::new(pad_.downgrade()),
            listeners: Mut::new(TabletPadListeners::default()),
        };

        let pad = s.pad.lock();
        if pad.is_null() {
            return s;
        }

        let events = &pad.tablet_pad_base().events;
        let mut l = s.listeners.borrow_mut();

        let t = this.clone();
        l.destroy = events.destroy.listen(move |_| {
            let this = t.pin();
            this.pad.reset();
            this.hid.events.destroy.emit(());
        });

        let t = this.clone();
        l.button = events.button.listen(move |event| {
            t.pin().pad_events.button.emit(TabletPadButtonEvent {
                time_ms: event.time_ms,
                button: event.button,
                down: event.down,
                mode: u32::from(event.mode),
                group: u32::from(event.group),
            });
        });

        let t = this.clone();
        l.ring = events.ring.listen(move |event| {
            t.pin().pad_events.ring.emit(TabletPadRingEvent {
                time_ms: event.time_ms,
                finger: event.source == TabletPadRingSource::Finger,
                ring: u32::from(event.ring),
                position: event.pos,
                mode: u32::from(event.mode),
            });
        });

        let t = this.clone();
        l.strip = events.strip.listen(move |event| {
            t.pin().pad_events.strip.emit(TabletPadStripEvent {
                time_ms: event.time_ms,
                finger: event.source == TabletPadStripSource::Finger,
                strip: u32::from(event.strip),
                position: event.pos,
                mode: u32::from(event.mode),
            });
        });

        l.attach = events.attach.listen(|_| {
            // TODO: this doesn't do anything in the backend yet
        });

        drop(l);

        s.hid.device_name.set(pad.get_name());

        s
    }

    /// The backend device.
    pub fn backend_device(&self) -> Sp<dyn ITabletPad> {
        self.pad.lock()
    }

    /// The groups of the backend pad, used by the tablet
    /// protocol's pad groups.
    pub fn groups(&self) -> Vec<Sp<TabletPadGroup>> {
        let pad = self.backend_device();
        if pad.is_null() {
            return Vec::new();
        }
        pad.tablet_pad_base().groups.get()
    }
}

/// The tablet tool type.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TabletToolType {
    #[default]
    Pen = 1,
    Eraser,
    Brush,
    Pencil,
    Airbrush,
    Mouse,
    Lens,
    Totem,
}

/// The tablet tool capabilities constants.
pub mod tablet_tool_capabilities {
    pub const HID_TABLET_TOOL_CAPABILITY_TILT: u32 = 1 << 0;
    pub const HID_TABLET_TOOL_CAPABILITY_PRESSURE: u32 = 1 << 1;
    pub const HID_TABLET_TOOL_CAPABILITY_DISTANCE: u32 = 1 << 2;
    pub const HID_TABLET_TOOL_CAPABILITY_ROTATION: u32 = 1 << 3;
    pub const HID_TABLET_TOOL_CAPABILITY_SLIDER: u32 = 1 << 4;
    pub const HID_TABLET_TOOL_CAPABILITY_WHEEL: u32 = 1 << 5;
}

/// The listeners of the tablet tool.
#[derive(Default)]
pub struct TabletToolListeners {
    pub destroy_surface: ListenerHandle,
    pub destroy_tool: ListenerHandle,
}

/// The tablet tool.
pub struct TabletTool {
    hid: HidBase,
    pub self_: Mut<Wp<TabletTool>>,
    pub tilt: Mut<Vector2D>,
    /// True if the tool is in proximity.
    pub active: Mut<bool>,
    pub tool_capabilities: Mut<u32>,
    pub is_down: Mut<bool>,
    pub buttons_down: Mut<Vec<u32>>,
    /// The last known absolute position.
    pub absolute_pos: Mut<Vector2D>,
    surface: Mut<Wp<WlSurfaceResource>>,
    tool: Mut<Wp<dyn ITabletTool>>,
    listeners: Mut<TabletToolListeners>,
}

impl Object for TabletTool {
    /// Releases the resources of the object.
    fn destructor(&self) {
        PROTO_TABLET.pin().recheck_registered_devices();
    }
}

impl IHID for TabletTool {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }

    /// The capabilities of the device.
    fn get_capabilities(&self) -> u32 {
        HidCapabilityType::Pointer as u32 | HidCapabilityType::Tablet as u32
    }

    /// The type of the device.
    fn get_type(&self) -> HidType {
        HidType::TabletTool
    }
}

hyperwm_utils::impl_castable!(TabletTool: dyn IHID);

impl TabletTool {
    pub fn create(tool: Sp<dyn ITabletTool>) -> Sp<TabletTool> {
        let p_tab = make_shared_cyclic(|this| TabletTool::new(this, tool));

        p_tab.self_.set(p_tab.downgrade());

        PROTO_TABLET.pin().register_device_tool(p_tab.clone());

        p_tab
    }

    fn new(this: &Wp<TabletTool>, tool_: Sp<dyn ITabletTool>) -> TabletTool {
        let s = TabletTool {
            hid: HidBase::default(),
            self_: Mut::new(Wp::null()),
            tilt: Mut::new(Vector2D::default()),
            active: Mut::new(false),
            tool_capabilities: Mut::new(0),
            is_down: Mut::new(false),
            buttons_down: Mut::new(Vec::new()),
            absolute_pos: Mut::new(Vector2D::default()),
            surface: Mut::new(Wp::null()),
            tool: Mut::new(tool_.downgrade()),
            listeners: Mut::new(TabletToolListeners::default()),
        };

        let tool = s.tool.lock();
        if tool.is_null() {
            return s;
        }

        let t = this.clone();
        s.listeners.borrow_mut().destroy_tool =
            tool.tablet_tool_base().events.destroy.listen(move |_| {
                let this = t.pin();
                this.tool.reset();
                this.hid.events.destroy.emit(());
            });

        use tablet_tool_capabilities::*;
        let caps = tool.tablet_tool_base().capabilities.get();
        let mut tool_capabilities = s.tool_capabilities.get();
        if caps & TABLET_TOOL_CAPABILITY_TILT != 0 {
            tool_capabilities |= HID_TABLET_TOOL_CAPABILITY_TILT;
        }
        if caps & TABLET_TOOL_CAPABILITY_PRESSURE != 0 {
            tool_capabilities |= HID_TABLET_TOOL_CAPABILITY_PRESSURE;
        }
        if caps & TABLET_TOOL_CAPABILITY_DISTANCE != 0 {
            tool_capabilities |= HID_TABLET_TOOL_CAPABILITY_DISTANCE;
        }
        if caps & TABLET_TOOL_CAPABILITY_ROTATION != 0 {
            tool_capabilities |= HID_TABLET_TOOL_CAPABILITY_ROTATION;
        }
        if caps & TABLET_TOOL_CAPABILITY_SLIDER != 0 {
            tool_capabilities |= HID_TABLET_TOOL_CAPABILITY_SLIDER;
        }
        if caps & TABLET_TOOL_CAPABILITY_WHEEL != 0 {
            tool_capabilities |= HID_TABLET_TOOL_CAPABILITY_WHEEL;
        }
        s.tool_capabilities.set(tool_capabilities);

        s.hid.device_name.set(format!(
            "{:x}-{:x}",
            tool.tablet_tool_base().serial.get(),
            tool.tablet_tool_base().id.get()
        ));

        s
    }

    /// The backend device.
    pub fn backend_device(&self) -> Sp<dyn ITabletTool> {
        self.tool.lock()
    }

    /// The surface.
    pub fn get_surface(&self) -> Sp<WlSurfaceResource> {
        self.surface.lock()
    }

    /// Sets the surface.
    pub fn set_surface(&self, surf: Sp<WlSurfaceResource>) {
        if surf == self.surface.get() {
            return;
        }

        if self.surface.valid() {
            let old = std::mem::take(&mut self.listeners.borrow_mut().destroy_surface);
            drop(old);
            self.surface.reset();
        }

        self.surface.set(surf.downgrade());

        if surf.valid() {
            let this = self.self_.get();
            let listener = surf.events.destroy.listen(move |_| {
                let this = this.pin();
                PROTO_TABLET.pin().proximity_out(this.self_.lock());
                this.surface.reset();
                let old = std::mem::take(&mut this.listeners.borrow_mut().destroy_surface);
                drop(old);
            });
            self.listeners.borrow_mut().destroy_surface = listener;
        }
    }
}

/// The tablet axis event.
#[derive(Clone, Default)]
pub struct TabletAxisEvent {
    pub tool: Sp<dyn ITabletTool>,
    pub tablet: Sp<Tablet>,
    pub time_ms: u32,
    pub updated_axes: u32,
    pub axis: Vector2D,
    pub axis_delta: Vector2D,
    pub tilt: Vector2D,
    pub pressure: f64,
    pub distance: f64,
    pub rotation: f64,
    pub slider: f64,
    pub wheel_delta: f64,
}

/// The tablet proximity event.
#[derive(Clone, Default)]
pub struct TabletProximityEvent {
    pub tool: Sp<dyn ITabletTool>,
    pub tablet: Sp<Tablet>,
    pub time_ms: u32,
    pub proximity: Vector2D,
    pub in_: bool,
}

/// The tablet tip event.
#[derive(Clone, Default)]
pub struct TabletTipEvent {
    pub tool: Sp<dyn ITabletTool>,
    pub tablet: Sp<Tablet>,
    pub time_ms: u32,
    pub tip: Vector2D,
    pub in_: bool,
}

/// The tablet button event.
#[derive(Clone, Default)]
pub struct TabletButtonEvent {
    pub tool: Sp<dyn ITabletTool>,
    pub tablet: Sp<Tablet>,
    pub time_ms: u32,
    pub button: u32,
    pub down: bool,
}
