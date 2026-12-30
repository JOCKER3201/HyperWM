// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp`; `on_manager_resource_destroy` compares the wrappers by identity (a resource the client destroyed has no handle left).
// - The resource classes are built with `make_shared_cyclic` because their handlers capture the object; the protocol's handlers use `PROTO_TABLET`.
// - Registration and destruction carry the type in their names (`register_device_tablet`, `destroy_resource_seat`, ...).
// - `frame_source` is a `Mut<Option<EventSource>>`; the idle callback captures the tool resource weakly.
// - The pad group's `buttons` array is the native-endian bytes of `i32`s.

use hyperwm_backend::input::input::{TabletPadGroup, TabletToolType};
use hyperwm_protocols::tablet_v2;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_wayland_server::{Client, EventSource, Fixed, Interface, Resource};

use crate::compositor::G_COMPOSITOR;
use crate::devices::i_hid::IHID;
use crate::devices::tablet::{Tablet, TabletPad, TabletTool, tablet_tool_capabilities};
use crate::helpers::time::time;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::seat_manager::{G_SEAT_MANAGER, SetCursorEvent};
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The tablet pad strip v2 resource.
pub struct TabletPadStripV2Resource {
    /// The ID.
    pub id: u32,
    resource: Sp<tablet_v2::ZwpTabletPadStripV2>,
}

impl Object for TabletPadStripV2Resource {}
hyperwm_utils::impl_castable!(TabletPadStripV2Resource);

impl TabletPadStripV2Resource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<TabletPadStripV2Resource>,
        resource: Sp<tablet_v2::ZwpTabletPadStripV2>,
        id: u32,
    ) -> TabletPadStripV2Resource {
        let s = TabletPadStripV2Resource { id, resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TABLET.pin().destroy_resource_strip(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TABLET.pin().destroy_resource_strip(&this);
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The tablet pad ring v2 resource.
pub struct TabletPadRingV2Resource {
    /// The ID.
    pub id: u32,
    resource: Sp<tablet_v2::ZwpTabletPadRingV2>,
}

impl Object for TabletPadRingV2Resource {}
hyperwm_utils::impl_castable!(TabletPadRingV2Resource);

impl TabletPadRingV2Resource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<TabletPadRingV2Resource>,
        resource: Sp<tablet_v2::ZwpTabletPadRingV2>,
        id: u32,
    ) -> TabletPadRingV2Resource {
        let s = TabletPadRingV2Resource { id, resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TABLET.pin().destroy_resource_ring(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TABLET.pin().destroy_resource_ring(&this);
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The tablet pad group v2 resource.
pub struct TabletPadGroupV2Resource {
    /// The idx.
    pub idx: usize,
    resource: Sp<tablet_v2::ZwpTabletPadGroupV2>,
}

impl Object for TabletPadGroupV2Resource {}
hyperwm_utils::impl_castable!(TabletPadGroupV2Resource);

impl TabletPadGroupV2Resource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<TabletPadGroupV2Resource>,
        resource: Sp<tablet_v2::ZwpTabletPadGroupV2>,
        idx: usize,
    ) -> TabletPadGroupV2Resource {
        let s = TabletPadGroupV2Resource { idx, resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TABLET.pin().destroy_resource_group(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TABLET.pin().destroy_resource_group(&this);
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the data event.
    pub fn send_data(&self, _pad: Sp<TabletPad>, group: Sp<TabletPadGroup>) {
        self.resource.send_modes(group.modes as u32);

        let mut button_arr: Vec<u8> = Vec::with_capacity(group.buttons.len() * 4);
        for b in &group.buttons {
            button_arr.extend_from_slice(&(*b as i32).to_ne_bytes());
        }
        self.resource.send_buttons(&button_arr);
        drop(button_arr);

        let proto = PROTO_TABLET.pin();
        for i in 0..group.strips.len() {
            let resource = make_shared_cyclic(|this| {
                TabletPadStripV2Resource::new(
                    this,
                    tablet_v2::ZwpTabletPadStripV2::new(
                        &self.resource.client(),
                        self.resource.version(),
                        0,
                    ),
                    i as u32,
                )
            });
            proto.strips.push(resource.clone());

            if !resource.good() {
                self.resource.no_memory();
                let popped = proto.strips.pop();
                drop(popped);
                return;
            }

            self.resource.send_strip(&resource.resource);
        }

        for i in 0..group.rings.len() {
            let resource = make_shared_cyclic(|this| {
                TabletPadRingV2Resource::new(
                    this,
                    tablet_v2::ZwpTabletPadRingV2::new(
                        &self.resource.client(),
                        self.resource.version(),
                        0,
                    ),
                    i as u32,
                )
            });
            proto.rings.push(resource.clone());

            if !resource.good() {
                self.resource.no_memory();
                let popped = proto.rings.pop();
                drop(popped);
                return;
            }

            self.resource.send_ring(&resource.resource);
        }

        self.resource.send_done();
    }
}

/// The tablet pad v2 resource.
pub struct TabletPadV2Resource {
    /// The groups.
    pub groups: Mut<Vec<Wp<TabletPadGroupV2Resource>>>,
    /// The pad.
    pub pad: Mut<Wp<TabletPad>>,
    /// The seat.
    pub seat: Mut<Wp<TabletSeat>>,
    /// Whether `removed` was sent.
    pub inert: Mut<bool>,
    resource: Sp<tablet_v2::ZwpTabletPadV2>,
}

impl Object for TabletPadV2Resource {}
hyperwm_utils::impl_castable!(TabletPadV2Resource);

impl TabletPadV2Resource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<TabletPadV2Resource>,
        resource: Sp<tablet_v2::ZwpTabletPadV2>,
        pad: Sp<TabletPad>,
        seat: Sp<TabletSeat>,
    ) -> TabletPadV2Resource {
        let s = TabletPadV2Resource {
            groups: Mut::new(Vec::new()),
            pad: Mut::new(pad.downgrade()),
            seat: Mut::new(seat.downgrade()),
            inert: Mut::new(false),
            resource,
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TABLET.pin().destroy_resource_pad(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TABLET.pin().destroy_resource_pad(&this);
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the data event.
    pub fn send_data(&self) {
        let backend_pad = self.pad.pin().backend_device();
        let base = backend_pad.tablet_pad_base();
        for p in base.paths.get() {
            self.resource.send_path(&p);
        }

        self.resource.send_buttons(base.buttons.get() as u32);

        let groups = base.groups.get();
        for (i, group) in groups.into_iter().enumerate() {
            self.create_group(group, i);
        }

        self.resource.send_done();
    }

    /// Creates the group.
    fn create_group(&self, group: Sp<TabletPadGroup>, idx: usize) {
        let proto = PROTO_TABLET.pin();
        let resource = make_shared_cyclic(|this| {
            TabletPadGroupV2Resource::new(
                this,
                tablet_v2::ZwpTabletPadGroupV2::new(
                    &self.resource.client(),
                    self.resource.version(),
                    0,
                ),
                idx,
            )
        });
        proto.groups.push(resource.clone());

        if !resource.good() {
            self.resource.no_memory();
            let popped = proto.groups.pop();
            drop(popped);
            return;
        }

        self.resource.send_group(&resource.resource);

        resource.send_data(self.pad.lock(), group);
    }
}

/// The tablet v2 resource.
pub struct TabletV2Resource {
    /// The tablet.
    pub tablet: Mut<Wp<Tablet>>,
    /// The seat.
    pub seat: Mut<Wp<TabletSeat>>,
    /// Whether `removed` was sent.
    pub inert: Mut<bool>,
    resource: Sp<tablet_v2::ZwpTabletV2>,
}

impl Object for TabletV2Resource {}
hyperwm_utils::impl_castable!(TabletV2Resource);

impl TabletV2Resource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<TabletV2Resource>,
        resource: Sp<tablet_v2::ZwpTabletV2>,
        tablet: Sp<Tablet>,
        seat: Sp<TabletSeat>,
    ) -> TabletV2Resource {
        let s = TabletV2Resource {
            tablet: Mut::new(tablet.downgrade()),
            seat: Mut::new(seat.downgrade()),
            inert: Mut::new(false),
            resource,
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TABLET.pin().destroy_resource_tablet(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TABLET.pin().destroy_resource_tablet(&this);
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the data event.
    pub fn send_data(&self) {
        let tablet = self.tablet.pin();
        self.resource
            .send_name(&tablet.hid_base().device_name.get());
        let backend_tablet = tablet.backend_device();
        let base = backend_tablet.tablet_base();
        self.resource.send_id(
            base.usb_vendor_id.get() as u32,
            base.usb_product_id.get() as u32,
        );

        for p in base.paths.get() {
            self.resource.send_path(&p);
        }

        self.resource.send_done();
    }
}

/// The tablet tool v2 resource.
pub struct TabletToolV2Resource {
    /// The current.
    pub current: Mut<bool>,
    /// The last surf.
    pub last_surf: Mut<Wp<WlSurfaceResource>>,
    /// The tool.
    pub tool: Mut<Wp<TabletTool>>,
    /// The seat.
    pub seat: Mut<Wp<TabletSeat>>,
    /// The frame source.
    pub frame_source: Mut<Option<EventSource>>,
    /// Whether `removed` was sent.
    pub inert: Mut<bool>,
    resource: Sp<tablet_v2::ZwpTabletToolV2>,
    /// The weak handle to this resource, which the frame's idle callback captures.
    self_: Wp<TabletToolV2Resource>,
}

impl Object for TabletToolV2Resource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        let source = self.frame_source.take();
        if let Some(source) = source {
            source.remove();
        }
    }
}
hyperwm_utils::impl_castable!(TabletToolV2Resource);

impl TabletToolV2Resource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<TabletToolV2Resource>,
        resource: Sp<tablet_v2::ZwpTabletToolV2>,
        tool: Sp<TabletTool>,
        seat: Sp<TabletSeat>,
    ) -> TabletToolV2Resource {
        let s = TabletToolV2Resource {
            current: Mut::new(false),
            last_surf: Mut::new(Wp::default()),
            tool: Mut::new(tool.downgrade()),
            seat: Mut::new(seat.downgrade()),
            frame_source: Mut::new(None),
            inert: Mut::new(false),
            resource,
            self_: this.clone(),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TABLET.pin().destroy_resource_tool(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TABLET.pin().destroy_resource_tool(&this);
            }
        });

        s.resource.set_set_cursor(|r, _serial, surf, hot_x, hot_y| {
            let focus = G_SEAT_MANAGER
                .pin()
                .state
                .borrow()
                .pointer_focus_resource
                .lock();
            if !focus.valid() || focus.client() != Some(r.client()) {
                return;
            }

            G_INPUT_MANAGER
                .pin()
                .process_mouse_request(&SetCursorEvent {
                    surf: match surf {
                        Some(surf) => WlSurfaceResource::from_resource(surf),
                        None => Sp::null(),
                    },
                    hotspot: Vector2D::new(hot_x as f64, hot_y as f64),
                });
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the data event.
    pub fn send_data(&self) {
        let tool_type_to_proto = |tool_type: TabletToolType| -> tablet_v2::ZwpTabletToolV2Type {
            match tool_type {
                TabletToolType::Pen => tablet_v2::ZwpTabletToolV2Type::PEN,
                TabletToolType::Eraser => tablet_v2::ZwpTabletToolV2Type::ERASER,
                TabletToolType::Brush => tablet_v2::ZwpTabletToolV2Type::BRUSH,
                TabletToolType::Pencil => tablet_v2::ZwpTabletToolV2Type::PENCIL,
                TabletToolType::Airbrush => tablet_v2::ZwpTabletToolV2Type::AIRBRUSH,
                TabletToolType::Mouse => tablet_v2::ZwpTabletToolV2Type::MOUSE,
                TabletToolType::Lens => tablet_v2::ZwpTabletToolV2Type::LENS,
                _ => {
                    crate::assert_or_abort!(false);
                    unreachable!()
                }
            }
        };

        let tool = self.tool.pin();
        let backend_tool = tool.backend_device();
        let base = backend_tool.tablet_tool_base();
        self.resource
            .send_type(tool_type_to_proto(base.type_.get()));
        let serial = base.serial.get();
        self.resource
            .send_hardware_serial((serial >> 32) as u32, (serial & 0xFFFF_FFFF) as u32);
        let id = base.id.get();
        self.resource
            .send_hardware_id_wacom((id >> 32) as u32, (id & 0xFFFF_FFFF) as u32);
        let caps = tool.tool_capabilities.get();
        use tablet_tool_capabilities::*;
        if caps & HID_TABLET_TOOL_CAPABILITY_DISTANCE != 0 {
            self.resource
                .send_capability(tablet_v2::ZwpTabletToolV2Capability::DISTANCE);
        }
        if caps & HID_TABLET_TOOL_CAPABILITY_PRESSURE != 0 {
            self.resource
                .send_capability(tablet_v2::ZwpTabletToolV2Capability::PRESSURE);
        }
        if caps & HID_TABLET_TOOL_CAPABILITY_ROTATION != 0 {
            self.resource
                .send_capability(tablet_v2::ZwpTabletToolV2Capability::ROTATION);
        }
        if caps & HID_TABLET_TOOL_CAPABILITY_SLIDER != 0 {
            self.resource
                .send_capability(tablet_v2::ZwpTabletToolV2Capability::SLIDER);
        }
        if caps & HID_TABLET_TOOL_CAPABILITY_TILT != 0 {
            self.resource
                .send_capability(tablet_v2::ZwpTabletToolV2Capability::TILT);
        }
        if caps & HID_TABLET_TOOL_CAPABILITY_WHEEL != 0 {
            self.resource
                .send_capability(tablet_v2::ZwpTabletToolV2Capability::WHEEL);
        }
        self.resource.send_done();
    }

    /// Handles queue frame.
    pub fn queue_frame(&self) {
        if self.frame_source.borrow().is_some() {
            return;
        }

        let t = self.self_.clone();
        let event_loop = G_COMPOSITOR
            .pin()
            .wl_event_loop
            .get()
            .expect("g_pCompositor->m_wlEventLoop");
        self.frame_source.set(Some(event_loop.add_idle(move || {
            if let Some(this) = t.try_pin() {
                this.send_frame(false);
            }
        })));
    }

    /// Sends a frame event; `remove_source` also removes the pending idle source (the usual call passes `true`).
    pub fn send_frame(&self, remove_source: bool) {
        let source = self.frame_source.take();
        if let Some(source) = source
            && remove_source
        {
            source.remove();
        }

        if !self.current.get() {
            return;
        }

        self.resource
            .send_frame(time::millis_steady(&time::steady_now()) as u32);
    }
}

/// The tablet seat.
pub struct TabletSeat {
    /// The tools.
    pub tools: Mut<Vec<Wp<TabletToolV2Resource>>>,
    /// The pads.
    pub pads: Mut<Vec<Wp<TabletPadV2Resource>>>,
    /// The tablets.
    pub tablets: Mut<Vec<Wp<TabletV2Resource>>>,
    resource: Sp<tablet_v2::ZwpTabletSeatV2>,
    self_: Mut<Wp<TabletSeat>>,
}

impl Object for TabletSeat {}
hyperwm_utils::impl_castable!(TabletSeat);

impl TabletSeat {
    /// Creates a new instance.
    pub fn new(this: &Wp<TabletSeat>, resource: Sp<tablet_v2::ZwpTabletSeatV2>) -> TabletSeat {
        let s = TabletSeat {
            tools: Mut::new(Vec::new()),
            pads: Mut::new(Vec::new()),
            tablets: Mut::new(Vec::new()),
            resource,
            self_: Mut::new(Wp::default()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TABLET.pin().destroy_resource_seat(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TABLET.pin().destroy_resource_seat(&this);
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the tool event.
    pub fn send_tool(&self, tool: Sp<TabletTool>) {
        let proto = PROTO_TABLET.pin();
        let seat = self.self_.lock();
        let resource = make_shared_cyclic(|this| {
            TabletToolV2Resource::new(
                this,
                tablet_v2::ZwpTabletToolV2::new(
                    &self.resource.client(),
                    self.resource.version(),
                    0,
                ),
                tool,
                seat,
            )
        });
        proto.tools.push(resource.clone());

        if !resource.good() {
            self.resource.no_memory();
            let popped = proto.tools.pop();
            drop(popped);
            return;
        }

        self.resource.send_tool_added(&resource.resource);

        resource.send_data();
        self.tools.push(resource.downgrade());
    }

    /// Sends the pad event.
    pub fn send_pad(&self, pad: Sp<TabletPad>) {
        let proto = PROTO_TABLET.pin();
        let seat = self.self_.lock();
        let resource = make_shared_cyclic(|this| {
            TabletPadV2Resource::new(
                this,
                tablet_v2::ZwpTabletPadV2::new(&self.resource.client(), self.resource.version(), 0),
                pad,
                seat,
            )
        });
        proto.pads.push(resource.clone());

        if !resource.good() {
            self.resource.no_memory();
            let popped = proto.pads.pop();
            drop(popped);
            return;
        }

        self.resource.send_pad_added(&resource.resource);

        resource.send_data();
        self.pads.push(resource.downgrade());
    }

    /// Sends the tablet event.
    pub fn send_tablet(&self, tablet: Sp<Tablet>) {
        let proto = PROTO_TABLET.pin();
        let seat = self.self_.lock();
        let resource = make_shared_cyclic(|this| {
            TabletV2Resource::new(
                this,
                tablet_v2::ZwpTabletV2::new(&self.resource.client(), self.resource.version(), 0),
                tablet,
                seat,
            )
        });
        proto.tablets.push(resource.clone());

        if !resource.good() {
            self.resource.no_memory();
            let popped = proto.tablets.pop();
            drop(popped);
            return;
        }

        self.resource.send_tablet_added(&resource.resource);

        resource.send_data();
        self.tablets.push(resource.downgrade());
    }

    /// Sends the data event.
    pub fn send_data(&self) {
        let proto = PROTO_TABLET.pin();
        for tw in proto.tablet_devices.snapshot() {
            if tw.expired() {
                continue;
            }

            self.send_tablet(tw.lock());
        }

        for tw in proto.tool_devices.snapshot() {
            if tw.expired() {
                continue;
            }

            self.send_tool(tw.lock());
        }

        for tw in proto.pad_devices.snapshot() {
            if tw.expired() {
                continue;
            }

            self.send_pad(tw.lock());
        }
    }
}

/// The tablet v2 protocol: its global and bound objects.
pub struct TabletV2Protocol {
    pub(crate) base: WaylandProtocolBase,
    /// The managers.
    managers: Mut<Vec<Sp<tablet_v2::ZwpTabletManagerV2>>>,
    /// The seats.
    seats: Mut<Vec<Sp<TabletSeat>>>,
    /// The tools.
    tools: Mut<Vec<Sp<TabletToolV2Resource>>>,
    /// The tablets.
    tablets: Mut<Vec<Sp<TabletV2Resource>>>,
    /// The pads.
    pads: Mut<Vec<Sp<TabletPadV2Resource>>>,
    /// The groups.
    groups: Mut<Vec<Sp<TabletPadGroupV2Resource>>>,
    /// The rings.
    rings: Mut<Vec<Sp<TabletPadRingV2Resource>>>,
    /// The strips.
    strips: Mut<Vec<Sp<TabletPadStripV2Resource>>>,
    /// The tablet devices.
    tablet_devices: Mut<Vec<Wp<Tablet>>>,
    /// The tool devices.
    tool_devices: Mut<Vec<Wp<TabletTool>>>,
    /// The pad devices.
    pad_devices: Mut<Vec<Wp<TabletPad>>>,
}

impl Object for TabletV2Protocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(TabletV2Protocol: dyn IWaylandProtocol);

impl TabletV2Protocol {
    /// Creates the tablet v2 protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<TabletV2Protocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> TabletV2Protocol {
        TabletV2Protocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            seats: Mut::new(Vec::new()),
            tools: Mut::new(Vec::new()),
            tablets: Mut::new(Vec::new()),
            pads: Mut::new(Vec::new()),
            groups: Mut::new(Vec::new()),
            rings: Mut::new(Vec::new()),
            strips: Mut::new(Vec::new()),
            tablet_devices: Mut::new(Vec::new()),
            tool_devices: Mut::new(Vec::new()),
            pad_devices: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &tablet_v2::ZwpTabletManagerV2) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the resource seat.
    fn destroy_resource_seat(&self, resource: &TabletSeat) {
        self.seats.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource tool.
    fn destroy_resource_tool(&self, resource: &TabletToolV2Resource) {
        self.tools.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource tablet.
    fn destroy_resource_tablet(&self, resource: &TabletV2Resource) {
        self.tablets.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource pad.
    fn destroy_resource_pad(&self, resource: &TabletPadV2Resource) {
        self.pads.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource group.
    fn destroy_resource_group(&self, resource: &TabletPadGroupV2Resource) {
        self.groups.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource ring.
    fn destroy_resource_ring(&self, resource: &TabletPadRingV2Resource) {
        self.rings.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource strip.
    fn destroy_resource_strip(&self, resource: &TabletPadStripV2Resource) {
        self.strips.erase_if(|other| other.points_to(resource));
    }

    /// Handles get seat.
    fn on_get_seat(&self, p_mgr: &tablet_v2::ZwpTabletManagerV2, id: u32, _seat: &Resource) {
        let resource = make_shared_cyclic(|this| {
            TabletSeat::new(
                this,
                tablet_v2::ZwpTabletSeatV2::new(&p_mgr.client(), p_mgr.version(), id),
            )
        });
        self.seats.push(resource.clone());

        if !resource.good() {
            p_mgr.no_memory();
            let popped = self.seats.pop();
            drop(popped);
            return;
        }

        resource.self_.set(resource.downgrade());
        resource.send_data();
    }

    /// Registers the device tablet.
    pub fn register_device_tablet(&self, tablet: Sp<Tablet>) {
        for s in self.seats.snapshot() {
            s.send_tablet(tablet.clone());
        }

        self.tablet_devices.push(tablet.downgrade());
    }

    /// Registers the device tool.
    pub fn register_device_tool(&self, tool: Sp<TabletTool>) {
        for s in self.seats.snapshot() {
            s.send_tool(tool.clone());
        }

        self.tool_devices.push(tool.downgrade());
    }

    /// Registers the device pad.
    pub fn register_device_pad(&self, pad: Sp<TabletPad>) {
        for s in self.seats.snapshot() {
            s.send_pad(pad.clone());
        }

        self.pad_devices.push(pad.downgrade());
    }

    /// Handles unregister device tablet.
    pub fn unregister_device_tablet(&self, tablet: Sp<Tablet>) {
        for t in self.tablets.snapshot() {
            if t.tablet.get() == tablet {
                t.resource.send_removed();
                t.inert.set(true);
            }
        }
        self.tablet_devices
            .erase_if(|e| e.expired() || *e == tablet);
    }

    /// Handles unregister device tool.
    pub fn unregister_device_tool(&self, tool: Sp<TabletTool>) {
        for t in self.tools.snapshot() {
            if t.tool.get() == tool {
                t.resource.send_removed();
                t.inert.set(true);
            }
        }
        self.tool_devices.erase_if(|e| e.expired() || *e == tool);
    }

    /// Handles unregister device pad.
    pub fn unregister_device_pad(&self, pad: Sp<TabletPad>) {
        for t in self.pads.snapshot() {
            if t.pad.get() == pad {
                t.resource.send_removed();
                t.inert.set(true);
            }
        }
        self.pad_devices.erase_if(|e| e.expired() || *e == pad);
    }

    /// Rechecks the registered devices.
    pub fn recheck_registered_devices(&self) {
        self.tablet_devices.erase_if(|e| e.expired());
        self.tool_devices.erase_if(|e| e.expired());
        self.pad_devices.erase_if(|e| e.expired());

        // now we need to send removed events
        for t in self.tablets.snapshot() {
            if !t.tablet.expired() || t.inert.get() {
                continue;
            }

            t.resource.send_removed();
            t.inert.set(true);
        }

        for t in self.tools.snapshot() {
            if !t.tool.expired() || t.inert.get() {
                continue;
            }

            if t.current.get() {
                t.resource.send_proximity_out();
                t.send_frame(true);
                t.last_surf.reset();
            }

            t.resource.send_removed();
            t.inert.set(true);
        }

        for t in self.pads.snapshot() {
            if !t.pad.expired() || t.inert.get() {
                continue;
            }

            t.resource.send_removed();
            t.inert.set(true);
        }
    }

    /// The current tool resources of `tool` (resources of that tool that are still current).
    fn current_tools(&self, tool: &Sp<TabletTool>) -> Vec<Sp<TabletToolV2Resource>> {
        self.tools
            .snapshot()
            .into_iter()
            .filter(|t| t.tool.get() == *tool && t.current.get())
            .collect()
    }

    /// Handles pressure.
    pub fn pressure(&self, tool: Sp<TabletTool>, value: f64) {
        for t in self.current_tools(&tool) {
            t.resource
                .send_pressure((value * 65535.0).clamp(0.0, 65535.0) as u32);
            t.queue_frame();
        }
    }

    /// Handles distance.
    pub fn distance(&self, tool: Sp<TabletTool>, value: f64) {
        for t in self.current_tools(&tool) {
            t.resource
                .send_distance((value * 65535.0).clamp(0.0, 65535.0) as u32);
            t.queue_frame();
        }
    }

    /// Handles rotation.
    pub fn rotation(&self, tool: Sp<TabletTool>, value: f64) {
        for t in self.current_tools(&tool) {
            t.resource.send_rotation(Fixed::from_f64(value));
            t.queue_frame();
        }
    }

    /// Handles slider.
    pub fn slider(&self, tool: Sp<TabletTool>, value: f64) {
        for t in self.current_tools(&tool) {
            t.resource
                .send_slider((value * 65535.0).clamp(-65535.0, 65535.0) as i32);
            t.queue_frame();
        }
    }

    /// Handles wheel.
    pub fn wheel(&self, tool: Sp<TabletTool>, value: f64) {
        for t in self.current_tools(&tool) {
            t.resource.send_wheel(Fixed::from_f64(value), 0);
            t.queue_frame();
        }
    }

    /// Handles tilt.
    pub fn tilt(&self, tool: Sp<TabletTool>, value: Vector2D) {
        for t in self.current_tools(&tool) {
            t.resource
                .send_tilt(Fixed::from_f64(value.x), Fixed::from_f64(value.y));
            t.queue_frame();
        }
    }

    /// Handles up.
    pub fn up(&self, tool: Sp<TabletTool>) {
        for t in self.current_tools(&tool) {
            t.resource.send_up();
            t.queue_frame();
        }
    }

    /// Handles down.
    pub fn down(&self, tool: Sp<TabletTool>) {
        for t in self.current_tools(&tool) {
            let serial = G_SEAT_MANAGER.pin().next_serial(
                G_SEAT_MANAGER
                    .pin()
                    .seat_resource_for_client(&t.resource.client()),
                false,
            );
            t.resource.send_down(serial);
            t.queue_frame();
        }
    }

    /// Handles proximity in.
    pub fn proximity_in(
        &self,
        tool: Sp<TabletTool>,
        tablet: Sp<Tablet>,
        surf: Sp<WlSurfaceResource>,
    ) {
        self.proximity_out(tool.clone());
        let client = surf.client();

        let mut tool_resource: Sp<TabletToolV2Resource> = Sp::null();
        let mut tablet_resource: Sp<TabletV2Resource> = Sp::null();

        for t in self.tools.snapshot() {
            if t.tool.get() != tool || Some(t.resource.client()) != client {
                continue;
            }

            if t.seat.expired() {
                crate::log!(Err, "proximityIn on a tool without a seat parent");
                return;
            }

            if t.last_surf.get() == surf {
                return;
            }

            tool_resource = t.clone();

            for tab in self.tablets.snapshot() {
                if tab.tablet.get() != tablet {
                    continue;
                }

                if tab.seat.get() != t.seat.get() || !tab.seat.valid() {
                    continue;
                }

                tablet_resource = tab;
                break;
            }
        }

        if !tablet_resource.valid() || !tool_resource.valid() {
            crate::log!(
                Err,
                "proximityIn on a tool and tablet without valid resource(s)??"
            );
            return;
        }

        tool_resource.current.set(true);
        tool_resource.last_surf.set(surf.downgrade());

        let serial = G_SEAT_MANAGER.pin().next_serial(
            G_SEAT_MANAGER
                .pin()
                .seat_resource_for_client(&tool_resource.resource.client()),
            false,
        );
        tool_resource.resource.send_proximity_in(
            serial,
            &tablet_resource.resource,
            &surf.get_resource(),
        );
        tool_resource.queue_frame();

        crate::log!(Err, "proximity_in: found no resource to send enter");
    }

    /// Handles proximity out.
    pub fn proximity_out(&self, tool: Sp<TabletTool>) {
        for t in self.current_tools(&tool) {
            t.last_surf.reset();
            t.resource.send_proximity_out();
            t.send_frame(true);
            t.current.set(false);
        }
    }

    /// Handles button tool.
    pub fn button_tool(&self, tool: Sp<TabletTool>, button: u32, state: u32) {
        for t in self.current_tools(&tool) {
            let serial = G_SEAT_MANAGER.pin().next_serial(
                G_SEAT_MANAGER
                    .pin()
                    .seat_resource_for_client(&t.resource.client()),
                false,
            );
            t.resource
                .send_button(serial, button, tablet_v2::ZwpTabletToolV2ButtonState(state));
            t.queue_frame();
        }
    }

    /// Handles motion.
    pub fn motion(&self, tool: Sp<TabletTool>, value: Vector2D) {
        for t in self.current_tools(&tool) {
            t.resource
                .send_motion(Fixed::from_f64(value.x), Fixed::from_f64(value.y));
            t.queue_frame();
        }
    }

    /// Handles mode.
    pub fn mode(&self, pad: Sp<TabletPad>, group: u32, mode: u32, time_ms: u32) {
        for t in self.pads.snapshot() {
            if t.pad.get() != pad {
                continue;
            }
            if t.groups.len() <= group as usize {
                crate::log!(Err, "BUG THIS: group >= t->groups.size()");
                return;
            }
            let serial = G_SEAT_MANAGER.pin().next_serial(
                G_SEAT_MANAGER
                    .pin()
                    .seat_resource_for_client(&t.resource.client()),
                false,
            );
            t.groups
                .at(group as usize)
                .pin()
                .resource
                .send_mode_switch(time_ms, serial, mode);
        }
    }

    /// Handles button pad.
    pub fn button_pad(&self, pad: Sp<TabletPad>, button: u32, time_ms: u32, state: u32) {
        for t in self.pads.snapshot() {
            if t.pad.get() != pad {
                continue;
            }
            t.resource
                .send_button(time_ms, button, tablet_v2::ZwpTabletPadV2ButtonState(state));
        }
    }

    /// Handles strip.
    pub fn strip(
        &self,
        _pad: Sp<TabletPad>,
        _strip: u32,
        _position: f64,
        _finger: bool,
        _time_ms: u32,
    ) {
        crate::log!(Err, "FIXME: STUB: TabletV2Protocol::strip not implemented");
    }

    /// Handles ring.
    pub fn ring(
        &self,
        _pad: Sp<TabletPad>,
        _ring: u32,
        _position: f64,
        _finger: bool,
        _time_ms: u32,
    ) {
        crate::log!(Err, "FIXME: STUB: TabletV2Protocol::ring not implemented");
    }
}

impl IWaylandProtocol for TabletV2Protocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = tablet_v2::ZwpTabletManagerV2::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_TABLET.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p_mgr| PROTO_TABLET.pin().on_manager_resource_destroy(p_mgr));
        resource
            .set_get_tablet_seat(|p_mgr, id, seat| PROTO_TABLET.pin().on_get_seat(p_mgr, id, seat));
    }
}

global!(
    /// The process-wide `TabletV2Protocol` instance.
    pub static PROTO_TABLET: TabletV2Protocol
);
