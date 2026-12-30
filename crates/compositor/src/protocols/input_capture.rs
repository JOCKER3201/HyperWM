// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - `InputCaptureResource` is built with `make_shared_cyclic` because its handlers, timer callback and bus listener capture the object; the protocol's handlers use `PROTO_INPUT_CAPTURE`.
// - The session's destructor reaches `PROTO_INPUT_CAPTURE` through `try_pin`: the protocol's own destruction drops its sessions after the global slot is cleared.
// - The EIS session counter is a process-wide atomic counter.
// - The protocol's `fixed` arguments are `Fixed` (converted with `wl_fixed_from_double`/`wl_fixed_to_double` semantics).
// - The key state and axis arguments convert to the session's `bool` parameters as C does (non-zero is true).
// - `ensure_cursor_rendering_mode` goes through `try_pin` (nothing to switch without a renderer; none is installed in tests of other units).

use std::rc::Rc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use hyperwm_config::config_value::ConfigValue;
use hyperwm_config::shared::types::Integer;
use hyperwm_protocols::hyperwm_input_capture_v1 as input_capture;
use hyperwm_protocols::wayland;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{
    Mut, Object, Sp, Up, Wp, make_shared, make_shared_cyclic, make_unique_cyclic,
};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Fixed, Interface};
use hyperwm_xkb::keymap::xkb_keymap_key_repeats;

use crate::desktop::desktop_types::MonitorSp;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::managers::input::eis::Eis;
use crate::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionAllowMode, DynamicPermissionType, G_DYNAMIC_PERMISSION_MANAGER,
};
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::render::renderer::G_RENDERER;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The process-wide `AtomicI32` instance.
static EIS_COUNTER: AtomicI32 = AtomicI32::new(0);

/// The client status values.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClientStatus {
    /// Is ready to be activated
    Created,
    /// Is ready for receiving inputs
    Enabled,
    /// Currently receiving inputs
    Activated,
    /// Can no longer be activated
    #[allow(dead_code)] // never assigned
    Stopped,
}

/// The key repeat.
#[derive(Clone, Copy, Debug, Default)]
struct KeyRepeat {
    active: bool,
    key: u32,
    rate: i32,
}

/// Ensures the cursor rendering mode.
fn ensure_cursor_rendering_mode() {
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.ensure_cursor_rendering_mode();
    }
}

/// The input capture resource.
pub struct InputCaptureResource {
    /// Listener for the session ID signal.
    pub session_id: String,
    resource: Sp<input_capture::HyperwmInputCaptureV1>,
    eis: Mut<Up<Eis>>,
    key_repeat_timer: Mut<Sp<EventLoopTimer>>,
    activation_id: Mut<u32>,
    status: Mut<ClientStatus>,
    monitor_callback: Mut<ListenerHandle>,
    key_repeat: Mut<KeyRepeat>,
}

impl Object for InputCaptureResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.stop_key_repeat();

        let timer = self.key_repeat_timer.get();
        if timer.valid()
            && let Some(elm) = G_EVENT_LOOP_MANAGER.try_pin()
        {
            elm.remove_timer(timer);
            self.key_repeat_timer.reset();
        }

        crate::log!(
            Info,
            "[input-capture]({}) session destroyed",
            self.session_id
        );
        if let Some(proto) = PROTO_INPUT_CAPTURE.try_pin() {
            proto.clear_barriers(&self.session_id);
        }
    }
}
hyperwm_utils::impl_castable!(InputCaptureResource);

/// The valid result values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ValidResult {
    Invalid,
    Partial,
    Valid,
}

/// Returns whether it is barrier valid against monitor.
fn is_barrier_valid_against_monitor(
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    monitor: &MonitorSp,
) -> ValidResult {
    let position = monitor.position.get();
    let size = monitor.size.get();
    let mx1 = position.x as i32;
    let my1 = position.y as i32;

    let width = size.x as i32;
    let height = size.y as i32;

    let mx2 = mx1 + width - 1;
    let my2 = my1 + height - 1;

    if x1 == x2 {
        // If zone is vertical
        if x1 != mx1 && x1 != mx2 + 1 {
            // If the zone don't touch the left or right side
            return ValidResult::Invalid;
        }

        if y1 != my1 || y2 != my2 {
            // If the zone is shorter than the height of the screen
            if (my1 <= y1 && y1 <= my2) || (my1 <= y2 && y2 <= my2) {
                // Maybe the segments are overlapping
                return ValidResult::Partial;
            }
            return ValidResult::Invalid;
        }
    } else {
        if y1 != my1 && y1 != my2 + 1 {
            // If the zone don't touch the bottom or top side
            return ValidResult::Invalid;
        }

        if x1 != mx1 || x2 != mx2 {
            // If the zone is shorter than the height of the screen
            if (mx1 <= x1 && x1 <= mx2) || (mx1 <= x2 && x2 <= mx2) {
                // Maybe the segments are overlapping
                return ValidResult::Partial;
            }
            return ValidResult::Invalid;
        }
    }

    ValidResult::Valid
}

/// Returns whether it is barrier valid.
fn is_barrier_valid(mut x1: i32, mut y1: i32, mut x2: i32, mut y2: i32) -> bool {
    if x1 != x2 && y1 != y2 {
        // At least one axis should be aligned
        return false;
    }

    if x1 == x2 && y1 == y2 {
        // The barrier should have non-null area
        return false;
    }

    if x1 > x2 {
        std::mem::swap(&mut x1, &mut x2);
    }

    if y1 > y2 {
        std::mem::swap(&mut y1, &mut y2);
    }

    let mut valid = 0;
    // Used to detect if a barrier is placed on the side of two monitors
    let mut partial = 0;
    for o in monitor_state().monitors() {
        match is_barrier_valid_against_monitor(x1, y1, x2, y2, &o) {
            ValidResult::Valid => valid += 1,
            ValidResult::Partial => partial += 1,
            ValidResult::Invalid => {}
        }
    }

    valid == 1 && partial == 0
}

/// Returns whether it is line intersect.
#[allow(clippy::too_many_arguments)]
fn is_line_intersect(
    p0_x: f64,
    p0_y: f64,
    p1_x: f64,
    p1_y: f64,
    p2_x: f64,
    p2_y: f64,
    p3_x: f64,
    p3_y: f64,
) -> bool {
    let s1_x = (p1_x - p0_x) as f32;
    let s1_y = (p1_y - p0_y) as f32;
    let s2_x = (p3_x - p2_x) as f32;
    let s2_y = (p3_y - p2_y) as f32;
    // float * double promotes to double; the float denominator is promoted
    // for the division; the quotient is stored as float (C++'s conversions).
    let s = ((-s1_y as f64 * (p0_x - p2_x) + s1_x as f64 * (p0_y - p2_y))
        / (-s2_x * s1_y + s1_x * s2_y) as f64) as f32;
    let t = ((s2_x as f64 * (p0_y - p2_y) - s2_y as f64 * (p0_x - p2_x))
        / (-s2_x * s1_y + s1_x * s2_y) as f64) as f32;

    (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&t)
}

impl InputCaptureResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<InputCaptureResource>,
        resource: Sp<input_capture::HyperwmInputCaptureV1>,
        handle: String,
    ) -> InputCaptureResource {
        let s = InputCaptureResource {
            session_id: handle,
            resource,
            eis: Mut::new(Up::null()),
            key_repeat_timer: Mut::new(Sp::null()),
            activation_id: Mut::new(0),
            status: Mut::new(ClientStatus::Created),
            monitor_callback: Mut::new(ListenerHandle::default()),
            key_repeat: Mut::new(KeyRepeat::default()),
        };

        if !s.good() {
            return s;
        }
        crate::log!(Info, "[input-capture]({}) new session", s.session_id);

        // Remove & free this session
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_INPUT_CAPTURE.pin().destroy_resource(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_INPUT_CAPTURE.pin().destroy_resource(&this);
            }
        });

        let t = this.clone();
        s.resource.set_enable(move |_r| t.pin().on_enable());
        let t = this.clone();
        s.resource
            .set_add_barrier(move |_r, zone_set, id, x1, y1, x2, y2| {
                t.pin().on_add_barrier(zone_set, id, x1, y1, x2, y2)
            });
        let t = this.clone();
        s.resource.set_disable(move |_r| t.pin().disable());
        let t = this.clone();
        s.resource.set_release(move |_r, activation_id, x, y| {
            t.pin().on_release(activation_id, x.to_f64(), y.to_f64())
        });
        let t = this.clone();
        s.resource
            .set_clear_barriers(move |_r| t.pin().on_clear_barriers());

        let counter = EIS_COUNTER.fetch_add(1, Ordering::Relaxed);
        s.eis.set(make_unique_cyclic(|e| {
            Eis::new(e, format!("eis-{}", counter))
        }));

        // SAFETY: `get_file_descriptor` hands over a new descriptor (or -1) that
        // nothing else owns, so the wrapper takes it over.
        let eis_fd = unsafe { FileDescriptor::from_raw(s.eis.pin().get_file_descriptor()) };
        if eis_fd.is_valid() {
            // SAFETY: `eis_fd` stays open for this call.
            let bfd = unsafe { std::os::fd::BorrowedFd::borrow_raw(eis_fd.get()) };
            s.resource.send_eis_fd(bfd);
        } else {
            crate::log!(
                Err,
                "[input-capture]({}) failed to create EIS client fd",
                s.session_id
            );
        }
        drop(eis_fd);

        let t = this.clone();
        s.key_repeat_timer.set(make_shared(EventLoopTimer::new(
            None,
            Rc::new(move |self_: Sp<EventLoopTimer>| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                let key_repeat = this.key_repeat.get();
                if !key_repeat.active
                    || this.status.get() != ClientStatus::Activated
                    || !this.eis.valid()
                {
                    return;
                }

                this.eis.pin().send_key(key_repeat.key, false);
                this.eis.pin().send_key(key_repeat.key, true);

                if key_repeat.rate > 0 {
                    self_.update_timeout(Some(Duration::from_millis(
                        (1000 / key_repeat.rate) as u64,
                    )));
                }
            }),
        )));

        if let Some(elm) = G_EVENT_LOOP_MANAGER.try_pin() {
            elm.add_timer(s.key_repeat_timer.get());
        }

        let t = this.clone();
        s.monitor_callback.set(
            crate::event::event_bus::bus()
                .events
                .monitor
                .layout_changed
                .listen(move |_| {
                    let this = t.pin();
                    this.on_clear_barriers();
                    this.disable();
                    this.eis.pin().reset_pointer();
                }),
        );

        s
    }

    /// Returns whether enabled.
    pub fn enabled(&self) -> bool {
        self.status.get() == ClientStatus::Enabled
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Handles enable.
    fn on_enable(&self) {
        crate::log!(Info, "[input-capture]({}) session enabled", self.session_id);
        self.status.set(ClientStatus::Enabled);
    }

    /// Handles add barrier.
    fn on_add_barrier(&self, _zone_set: u32, id: u32, x1: u32, y1: u32, x2: u32, y2: u32) {
        let penforcebarriers = ConfigValue::<Integer>::new("input-capture:enforce_barriers");
        // Protocol coordinates are transported as uint32_t. Negative global-space
        // coordinates are encoded via two's complement and must be reinterpreted.
        let sx1 = x1 as i32;
        let sy1 = y1 as i32;
        let sx2 = x2 as i32;
        let sy2 = y2 as i32;

        let valid = is_barrier_valid(sx1, sy1, sx2, sy2);

        if !valid {
            crate::log!(
                Info,
                "[input-capture]({}) Barrier {} is invalid [{}, {}], [{}, {}]",
                self.session_id,
                id,
                sx1,
                sy1,
                sx2,
                sy2
            );

            if penforcebarriers.get() != 0 {
                self.resource.error(
                    input_capture::HyperwmInputCaptureV1Error::INVALID_BARRIER,
                    &format!("The barrier id {} is invalid", id),
                );
                return;
            }
        }

        crate::log!(
            Info,
            "[input-capture]({}) Barrier {} [{}, {}], [{}, {}] added",
            self.session_id,
            id,
            sx1,
            sy1,
            sx2,
            sy2
        );

        PROTO_INPUT_CAPTURE.pin().add_barrier(Barrier {
            session_id: self.session_id.clone(),
            id,
            x1: sx1,
            y1: sy1,
            x2: sx2,
            y2: sy2,
        });
    }

    /// Handles disable.
    #[allow(dead_code)] // the disable request calls `disable()` directly
    fn on_disable(&self) {
        self.disable();
    }

    /// Handles release.
    fn on_release(&self, activation_id: u32, x: f64, y: f64) {
        if activation_id != self.activation_id.get() {
            // If id is invalid we still want to release the mouse to avoid any issue
            crate::log!(
                Warn,
                "[input-capture]({}) Invalid activation id {} expected {}",
                self.session_id,
                activation_id,
                self.activation_id.get()
            );
        }

        self.deactivate();

        if x != -1.0 && y != -1.0 {
            crate::pointer::pointer_manager::mgr()
                .pin()
                .warp_to(Vector2D::new(x, y));
        }
        ensure_cursor_rendering_mode();
    }

    /// Handles clear barriers.
    fn on_clear_barriers(&self) {
        PROTO_INPUT_CAPTURE.pin().clear_barriers(&self.session_id);
    }

    /// Activates the object state.
    pub fn activate(&self, x: f64, y: f64, border_id: u32) -> bool {
        if self.status.get() != ClientStatus::Enabled {
            return false;
        }

        let perm = G_DYNAMIC_PERMISSION_MANAGER.pin().client_permission_mode(
            Some(&self.resource.client()),
            DynamicPermissionType::InputCapture,
        );
        if perm != DynamicPermissionAllowMode::Allow {
            return false;
        }

        self.activation_id
            .set(self.activation_id.get().wrapping_add(5));
        self.status.set(ClientStatus::Activated);
        crate::log!(
            Info,
            "[input-capture]({}) Input captured, activationId: {}, borderId: {}, x: {}, y: {}",
            self.session_id,
            self.activation_id.get(),
            border_id,
            x,
            y
        );
        self.eis
            .pin()
            .start_emulating(self.activation_id.get() as i32);
        ensure_cursor_rendering_mode();
        self.resource.send_activated(
            self.activation_id.get(),
            Fixed::from_f64(x),
            Fixed::from_f64(y),
            border_id,
        );

        true
    }

    /// Deactivates the object state.
    pub fn deactivate(&self) {
        if self.status.get() != ClientStatus::Activated {
            return;
        }

        crate::log!(Info, "[input-capture]({}) Input released", self.session_id);
        self.stop_key_repeat();
        self.status.set(ClientStatus::Enabled);
        self.eis.pin().stop_emulating();
        PROTO_INPUT_CAPTURE.pin().release();

        self.resource.send_deactivated(self.activation_id.get());
    }

    /// Disables the object state.
    pub fn disable(&self) {
        self.stop_key_repeat();

        if self.status.get() == ClientStatus::Activated {
            self.deactivate();
        }
        if self.status.get() != ClientStatus::Enabled {
            return;
        }
        self.status.set(ClientStatus::Created);

        self.resource.send_disabled();
    }

    /// Handles motion.
    pub fn motion(&self, dx: f64, dy: f64) {
        self.eis.pin().send_motion(dx, dy);
    }

    /// Handles key.
    pub fn key(&self, key: u32, pressed: bool) {
        self.eis.pin().send_key(key, pressed);

        if pressed {
            self.start_key_repeat(key);
        } else if self.key_repeat.get().active && self.key_repeat.get().key == key {
            self.stop_key_repeat();
        }
    }

    /// Handles modifiers.
    pub fn modifiers(&self, mods_depressed: u32, mods_latched: u32, mods_locked: u32, group: u32) {
        self.eis
            .pin()
            .send_modifiers(mods_depressed, mods_latched, mods_locked, group);
    }

    /// Handles button.
    pub fn button(&self, button: u32, pressed: bool) {
        self.eis.pin().send_button(button, pressed);
    }

    /// Handles axis.
    pub fn axis(&self, axis: bool, value: f64) {
        let mut x: i32 = 0;
        let mut y: i32 = 0;

        if axis {
            x = value as i32;
        } else {
            y = value as i32;
        }

        self.eis.pin().send_scroll_delta(x as f64, y as f64);
    }

    /// Handles axis value120.
    pub fn axis_value120(&self, axis: bool, value120: i32) {
        let mut x: i32 = 0;
        let mut y: i32 = 0;

        if axis {
            x = value120;
        } else {
            y = value120;
        }

        self.eis.pin().send_scroll_discrete(x, y);
    }

    /// Handles axis stop.
    pub fn axis_stop(&self, axis: bool) {
        self.eis.pin().send_scroll_stop(axis, !axis);
    }

    /// Handles frame.
    pub fn frame(&self) {
        self.eis.pin().send_pointer_frame();
    }

    /// Updates the keymap.
    pub fn update_keymap(&self) {
        crate::log!(Info, "[input-capture] Got new keymap, reseting keyboard");
        self.stop_key_repeat();
        self.eis.pin().reset_keyboard();
    }

    /// Returns whether key repeats.
    fn key_repeats(&self, key: u32) -> bool {
        let keyboard = G_SEAT_MANAGER.pin().keyboard.get().lock();
        if !keyboard.valid() {
            return false;
        }
        let kb = keyboard.keyboard_base();
        let keymap = kb.xkb_keymap.get();
        let Some(keymap) = keymap else {
            return false;
        };
        if kb.repeat_rate.get() <= 0 {
            return false;
        }

        xkb_keymap_key_repeats(&keymap, key + 8)
    }

    /// Starts the key repeat.
    fn start_key_repeat(&self, key: u32) {
        let keyboard = G_SEAT_MANAGER.pin().keyboard.get().lock();
        if !keyboard.valid() || keyboard.keyboard_base().repeat_rate.get() <= 0 {
            self.stop_key_repeat();
            return;
        }

        if !self.key_repeats(key) {
            return;
        }

        let kb = keyboard.keyboard_base();
        self.key_repeat.set(KeyRepeat {
            active: true,
            key,
            rate: kb.repeat_rate.get(),
        });

        let timer = self.key_repeat_timer.get();
        if timer.valid() {
            timer.update_timeout(Some(Duration::from_millis(
                kb.repeat_delay.get().max(0) as u64
            )));
        }
    }

    /// Stops the key repeat.
    fn stop_key_repeat(&self) {
        self.key_repeat.borrow_mut().active = false;

        let timer = self.key_repeat_timer.get();
        if timer.valid() {
            timer.update_timeout(None);
        }
    }
}

/// The barrier.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Barrier {
    pub session_id: String,
    pub id: u32,
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

/// The input capture protocol: its global and bound objects.
pub struct InputCaptureProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The managers.
    managers: Mut<Vec<Sp<input_capture::HyperwmInputCaptureManagerV1>>>,
    /// The sessions.
    sessions: Mut<Vec<Sp<InputCaptureResource>>>,
    /// The active.
    active: Mut<Sp<InputCaptureResource>>,
    /// The barriers.
    barriers: Mut<Vec<Barrier>>,
}

impl Object for InputCaptureProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(InputCaptureProtocol: dyn IWaylandProtocol);

impl InputCaptureProtocol {
    /// Creates the input capture protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<InputCaptureProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> InputCaptureProtocol {
        InputCaptureProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            sessions: Mut::new(Vec::new()),
            active: Mut::new(Sp::null()),
            barriers: Mut::new(Vec::new()),
        }
    }

    /// Returns whether it is colliding.
    fn is_colliding(&self, px: f64, py: f64, nx: f64, ny: f64) -> Option<Barrier> {
        for barrier in self.barriers.snapshot() {
            let Some(session) = self.get_session(&barrier.session_id) else {
                continue;
            };
            if !session.enabled() {
                continue;
            }

            if is_line_intersect(
                barrier.x1 as f64,
                barrier.y1 as f64,
                barrier.x2 as f64,
                barrier.y2 as f64,
                px,
                py,
                nx,
                ny,
            ) {
                return Some(barrier);
            }
        }

        None
    }

    /// Handles create session.
    fn on_create_session(
        &self,
        p_mgr: &input_capture::HyperwmInputCaptureManagerV1,
        id: u32,
        handle: String,
    ) {
        let resource = make_shared_cyclic(|this| {
            InputCaptureResource::new(
                this,
                input_capture::HyperwmInputCaptureV1::new(&p_mgr.client(), p_mgr.version(), id),
                handle,
            )
        });
        self.sessions.push(resource.clone());

        if !resource.good() {
            p_mgr.no_memory();
            let popped = self.sessions.pop();
            drop(popped);
            return;
        }

        crate::log!(Info, "New InputCapture at id {}", id);
    }

    /// Destroys the resource.
    pub fn destroy_resource(&self, resource: &InputCaptureResource) {
        //`active` holds a strong ref, so the erase alone would not destroy the session
        if self.active.valid() && self.active.get().points_to(resource) {
            self.force_release();
        }

        self.sessions.erase_if(|other| other.points_to(resource));
    }

    /// Returns whether it is captured.
    pub fn is_captured(&self) -> bool {
        self.active.valid()
    }

    /// Updates the keymap.
    pub fn update_keymap(&self) {
        for session in self.sessions.snapshot() {
            session.update_keymap();
        }
    }

    /// Handles motion.
    pub fn motion(&self, absolute_position: Vector2D, delta: Vector2D) {
        let (x, y) = (absolute_position.x, absolute_position.y);
        let (dx, dy) = (delta.x, delta.y);

        let matched = self.is_colliding(x, y, x - dx, y - dy);
        if let Some(matched) = matched {
            let Some(session) = self.get_session(&matched.session_id) else {
                crate::log!(
                    Err,
                    "Cannot find session {} for triggering barrier {}",
                    matched.id,
                    matched.session_id
                );
                return;
            };
            if session.activate(x, y, matched.id) {
                self.active.set(session);
            }
        }

        let active = self.active.get();
        if active.valid() {
            active.motion(dx, dy);
        }
    }

    /// Returns the session.
    fn get_session(&self, session_id: &str) -> Option<Sp<InputCaptureResource>> {
        self.sessions.find(|elem| session_id == elem.session_id)
    }

    /// Adds the barrier.
    pub fn add_barrier(&self, barrier: Barrier) {
        self.barriers.push(barrier);
    }

    /// Clears the barriers.
    pub fn clear_barriers(&self, session_id: &str) {
        self.barriers.erase_if(|b| b.session_id == session_id);
        crate::log!(Info, "[input-capture]({}) Barriers cleared", session_id);
    }

    /// Releases the object state.
    pub fn release(&self) {
        self.active.reset();
    }

    /// Handles force release.
    pub fn force_release(&self) {
        crate::log!(Info, "[input-capture] Force release input capture");
        let active = self.active.get();
        if active.valid() {
            // Because deactivate clears `active`
            let cpy = active;
            cpy.deactivate();
            cpy.disable();
        }
        self.release();
    }

    /// Handles key.
    pub fn key(&self, key_code: u32, state: wayland::WlKeyboardKeyState) {
        let active = self.active.get();
        if active.valid() {
            active.key(key_code, state.0 != 0);
        }
    }

    /// Handles modifiers.
    pub fn modifiers(&self, mods_depressed: u32, mods_latched: u32, mods_locked: u32, group: u32) {
        let active = self.active.get();
        if active.valid() {
            active.modifiers(mods_depressed, mods_latched, mods_locked, group);
        }
    }

    /// Handles button.
    pub fn button(&self, button: u32, state: wayland::WlPointerButtonState) {
        let active = self.active.get();
        if active.valid() {
            active.button(button, state.0 != 0);
        }
    }

    /// Handles axis.
    pub fn axis(&self, axis: wayland::WlPointerAxis, value: f64) {
        let active = self.active.get();
        if active.valid() {
            active.axis(axis.0 != 0, value);
        }
    }

    /// Handles axis value120.
    pub fn axis_value120(&self, axis: wayland::WlPointerAxis, value120: i32) {
        let active = self.active.get();
        if active.valid() {
            active.axis_value120(axis.0 != 0, value120);
        }
    }

    /// Handles axis stop.
    pub fn axis_stop(&self, axis: wayland::WlPointerAxis) {
        let active = self.active.get();
        if active.valid() {
            active.axis_stop(axis.0 != 0);
        }
    }

    /// Handles frame.
    pub fn frame(&self) {
        let active = self.active.get();
        if active.valid() {
            active.frame();
        }
    }
}

impl IWaylandProtocol for InputCaptureProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = input_capture::HyperwmInputCaptureManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());

        resource.set_on_destroy(|p| {
            PROTO_INPUT_CAPTURE
                .pin()
                .managers
                .erase_if(|other| other.points_to(p));
        });

        resource.set_create_session(|p_mgr, id, handle| {
            PROTO_INPUT_CAPTURE
                .pin()
                .on_create_session(p_mgr, id, handle.to_owned())
        });
    }
}

global!(
    /// The process-wide `InputCaptureProtocol` instance.
    pub static PROTO_INPUT_CAPTURE: InputCaptureProtocol
);
