// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperDE's touch features (this project's code): the long press's right click
// (`on_touch_long_press`), `cancel_touch_long_press`, the bottomswipe events and
// the touch cancel, and the native selection check (`touched_process`,
// `answers_long_press`).
//
// Owner (fleet Desktop): unit input-core; docs/DESKTOP.md.
//
// Every touch event goes to hypertk-gestures' recognition first (`G_GESTURE_RECOGNITION.touch_event`, before the event bus: every gesture is global; docs/DESKTOP.md, section 4.4), in the bound monitor's logical pixels; the device's frames follow from the new-touch-device listener.
// The workspace swipe from the screen's edges on touch down is recognised by hypertk-gestures (an `EdgeSwipe` of the left and right edges, the built-in binding of the unified workspace swipe gesture, unit input-gestures-tablets-ime); the touches a routed gesture takes come back through `cancel_client_touches` and stay consumed through their up or cancel, as the swipe's fingers.
// The long press and the bottom swipe recognise in hypertk-gestures (its `LongPress` and the bottom `EdgeSwipe`, with their timer, slop and zones); `on_touch_long_press` and `touch_bottom_swipe_*` are their actions, called by the recognition's built-in bindings; the long press, bottom swipe and held touches state and the long press timer live in the recogniser.

use std::cell::RefCell;
use std::rc::Rc;

use hypertk_gestures::OutputInfo;
use hyperwm_protocols::wayland;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::Sp;

use crate::desktop::desktop_types::MonitorSp;
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::view_state::view_state;
use crate::desktop::view::layer_surface::valid_mapped as valid_mapped_ls;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::window::window::valid_mapped as valid_mapped_window;
use crate::devices::i_pointer::PointerButtonEvent;
use crate::devices::i_touch::{
    ITouch, TouchCancelEvent, TouchDownEvent, TouchMotionEvent, TouchUpEvent,
};
use crate::event::event_bus::{CallbackInfo, bus};
use crate::managers::input::gesture_recognition::{G_GESTURE_RECOGNITION, GestureRecognition};
use crate::managers::input::input_manager::{
    ClickBehaviorMode, ConsumedTouch, InputManager, now_ms, post_event,
};
use crate::managers::input::unified_workspace_swipe_gesture::unified_workspace_swipe;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::overview::input::{MonitorFocus, follow_monitor_focus};
use crate::pointer::pointer_manager;
use crate::protocols::core::data_device::PROTO_DATA;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// `BTN_RIGHT` (linux/input-event-codes.h).
const BTN_RIGHT: u32 = 0x111;

fn dnd_active() -> bool {
    PROTO_DATA.try_pin().is_some_and(|d| d.dnd_active())
}

fn config_int(name: &str) -> i64 {
    crate::config::config_value::ConfigValue::<hyperwm_config::shared::types::Integer>::new(name)
        .get()
}

/// The output a touchscreen recogniser measures in (docs/DESKTOP.md,
/// section 4.6): the bound monitor's logical size, `px_per_dp` 1; `None`
/// without a monitor.
pub(crate) fn touch_output_info(device: &Sp<dyn ITouch>) -> Option<OutputInfo> {
    let pmonitor = GestureRecognition::touch_monitor(device);
    if !pmonitor.valid() {
        return None;
    }
    Some(GestureRecognition::output_info(&pmonitor))
}

/// A reader of `/proc/<pid>/maps` (`None`: no such process).
pub type ProcMapsReader = Rc<dyn Fn(i32) -> Option<String>>;

thread_local! {
    /// The reader of `/proc/<pid>/maps` (tests inject one; no real process
    /// is read by them).
    static PROC_MAPS_READER: RefCell<Option<ProcMapsReader>> = const { RefCell::new(None) };
}

/// HyperWM test hook: replaces the reader of `/proc/<pid>/maps` that patch
/// 0007's check uses (`None` restores the real one).
pub fn set_proc_maps_reader(reader: Option<ProcMapsReader>) {
    PROC_MAPS_READER.with(|r| *r.borrow_mut() = reader);
}

fn read_proc_maps(pid: i32) -> Option<String> {
    let injected = PROC_MAPS_READER.with(|r| r.borrow().clone());
    match injected {
        Some(reader) => reader(pid),
        None => std::fs::read_to_string(format!("/proc/{pid}/maps")).ok(),
    }
}

/// The process behind the
/// surface a finger touches. The surface of an X11 window belongs to
/// Xwayland, so a window's process comes from the window.
fn touched_process(touch: &crate::managers::input::input_manager::TouchData) -> i32 {
    let window = touch.touch_focus_window.lock();
    if window.valid() {
        return window.backend().pid();
    }

    let mut pid = -1;
    let surface = touch.touch_focus_surface.lock();
    if surface.valid() {
        if let Some(client) = surface.client() {
            pid = client.get_credentials().0;
        }
    }

    pid
}

/// Whether a program answers
/// a resting finger itself, as Android's apps do: one built on Chromium
/// (Chrome, Brave, Electron, CEF) or on Gecko (Firefox, Thunderbird) selects
/// the word under it, with handles and a menu to copy it, or opens its own
/// context menu. Such a program maps a file of its engine: Chromium the
/// chrome_100_percent.pak of its resources, Gecko libxul.so.
pub fn answers_long_press(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }

    const DELETED: &str = " (deleted)";

    let Some(maps) = read_proc_maps(pid) else {
        return false;
    };
    for line in maps.lines() {
        let mut path = line;
        // A file replaced on disk since the program mapped it, as by an update of the program, still counts.
        if let Some(stripped) = path.strip_suffix(DELETED) {
            path = stripped;
        }

        let Some(slash) = path.rfind('/') else {
            continue;
        };

        let name = &path[slash + 1..];
        if name == "chrome_100_percent.pak" || name == "libxul.so" {
            return true;
        }
    }

    false
}

/// The data of `bottomswipe>>begin,MONITOR,TIME,X,Y`
/// (where the finger went down, local to the monitor).
pub fn bottom_swipe_begin_data(monitor: &str, time_ms: u32, local: Vector2D) -> String {
    format!(
        "begin,{},{},{:.0},{:.0}",
        monitor, time_ms, local.x, local.y
    )
}

/// The data of `bottomswipe>>move,TIME,DX,DY` (the
/// finger's offset from where it went down).
pub fn bottom_swipe_move_data(time_ms: u32, delta: Vector2D) -> String {
    format!("move,{},{:.1},{:.1}", time_ms, delta.x, delta.y)
}

/// The data of `bottomswipe>>end,TIME,DX,DY`, or of
/// `bottomswipe>>cancel` when the touch was cancelled.
pub fn bottom_swipe_end_data(time_ms: u32, delta: Vector2D, cancelled: bool) -> String {
    if cancelled {
        "cancel".to_string()
    } else {
        format!("end,{},{:.1},{:.1}", time_ms, delta.x, delta.y)
    }
}

impl InputManager {
    pub fn on_touch_down(&self, e: TouchDownEvent) {
        self.last_input_touch.set(true);

        // the recognition sees the touch first (docs/DESKTOP.md, section 4.4).
        if let Some(recognition) = G_GESTURE_RECOGNITION.try_pin() {
            recognition.on_touch_down(&e);
        }

        let mut ev = (e.clone(), CallbackInfo::default());
        bus().events.input.touch.down.emit_ref(&mut ev);
        if ev.1.cancelled {
            // HyperWM: a touch the embedded shell keeps still focuses the monitor of the touchscreen, as below
            // (docs/DESKTOP.md, section 4.4).
            if e.device.valid() {
                let bound = e.device.touch_base().bound_output.get();
                if !bound.is_empty() {
                    let pmonitor = monitor_state().query().name(&bound).run();
                    follow_monitor_focus(&pmonitor, MonitorFocus::Touch);
                }
            }
            return;
        }

        if !e.device.valid() {
            return;
        }

        self.touch_data
            .borrow_mut()
            .consumed_touches
            .retain(|touch| !touch.device.expired());

        // Keep every suppressed finger consumed through its up or hardware cancel, even if the swipe is cancelled internally.
        let suppressing = {
            let data = self.touch_data.borrow();
            data.workspace_swipe.is_some() || !data.consumed_touches.is_empty()
        } || unified_swipe_in_progress();
        if suppressing {
            let mut data = self.touch_data.borrow_mut();
            if !data
                .consumed_touches
                .iter()
                .any(|touch| touch.device == e.device && touch.id == e.touch_id)
            {
                data.consumed_touches.push(ConsumedTouch {
                    device: e.device.downgrade(),
                    id: e.touch_id,
                });
            }
            return;
        }

        let bound = e.device.touch_base().bound_output.get();
        let mut pmonitor = monitor_state()
            .query()
            .name(if !bound.is_empty() { &bound } else { "" })
            .run();

        if !pmonitor.valid() {
            pmonitor = focus_state().monitor();
        }

        if !pmonitor.valid()
            || !pmonitor.active_workspace.get().valid()
            || pmonitor.size.get().x <= 0.0
            || pmonitor.size.get().y <= 0.0
        {
            return;
        }

        if pmonitor != focus_state().monitor() {
            focus_state().raw_monitor_focus(pmonitor.clone());
        }

        let touch_coords = pmonitor.position.get() + (e.pos * pmonitor.size.get());

        self.touch_data.borrow_mut().last_touch_pos = touch_coords;

        self.refocus(Some(touch_coords));

        // a shell element under the finger takes the touch; no client gets it (docs/DESKTOP.md, section 4.4).
        if self.shell_focus_found.get() {
            let mut data = self.touch_data.borrow_mut();
            data.touch_focus_lock_surface.reset();
            data.touch_focus_window.reset();
            data.touch_focus_surface.reset();
            data.touch_focus_ls.reset();
            return;
        }

        if self.click_behavior.get() == ClickBehaviorMode::Kill {
            let e = PointerButtonEvent {
                state: wayland::WlPointerButtonState::PRESSED,
                ..PointerButtonEvent::default()
            };
            self.process_mouse_down_kill(&e);
            return;
        }

        // TODO: Don't swipe if you touched a floating window.
        // the edges' workspace swipe begins in hypertk-gestures' recognition (its EdgeSwipe of the left and right edges, the zone gaps_out + border_size, the built-in binding of the unified workspace swipe gesture; docs/DESKTOP.md, section 4.6), which then takes the touch through cancel_client_touches.

        // could have abovelock surface, thus only use lock if no ls found
        let locked = G_SESSION_LOCK_MANAGER.pin().is_session_locked();
        if locked && self.found_ls_to_focus.borrow().expired() {
            let lock_surface = G_SESSION_LOCK_MANAGER
                .pin()
                .get_session_lock_surface_for_monitor(pmonitor.id.get() as u64);
            // the window, layer surface and surface of the previous touch are dropped here: otherwise, without a mapped lock surface (the embedded shell's lock, a locker that has not mapped one yet or has crashed), the touch would go to the window touched before the lock; while locked a touch reaches nothing but a lock surface.
            {
                let mut data = self.touch_data.borrow_mut();
                data.touch_focus_window.reset();
                data.touch_focus_ls.reset();
                data.touch_focus_surface.reset();
                data.touch_focus_lock_surface = lock_surface.clone();
            }
            match lock_surface.try_pin() {
                None => crate::log!(Warn, "The session is locked but can't find a lock surface"),
                Some(lock) => {
                    let surface = lock
                        .surface
                        .get()
                        .try_pin()
                        .map(|s| s.surface())
                        .unwrap_or_default();
                    self.touch_data.borrow_mut().touch_focus_surface = surface.downgrade();
                }
            }
        } else {
            let mut data = self.touch_data.borrow_mut();
            data.touch_focus_lock_surface.reset();
            data.touch_focus_window = self.found_window_to_focus.get();
            data.touch_focus_surface = self.found_surface_to_focus.get();
            data.touch_focus_ls = self.found_ls_to_focus.get();
        }

        let mut local = Vector2D::default();

        let (lock_surface, focus_window, focus_ls) = {
            let data = self.touch_data.borrow();
            (
                data.touch_focus_lock_surface.clone(),
                data.touch_focus_window.clone(),
                data.touch_focus_ls.clone(),
            )
        };

        if lock_surface.valid() {
            local = touch_coords - pmonitor.position.get();
            self.touch_data.borrow_mut().touch_surface_origin = touch_coords - local;
        } else if !focus_window.expired() {
            let window = focus_window.lock();
            if window.backend().is_x11() {
                local = window.backend().surface_local_to_buffer(
                    touch_coords - window.position(GeometricValueType::Goal),
                );
                self.touch_data.borrow_mut().touch_surface_origin =
                    window.position(GeometricValueType::Goal);
            } else {
                view_state()
                    .hit_test()
                    .window_surface_at(&touch_coords, &window, &mut local);
                self.touch_data.borrow_mut().touch_surface_origin = touch_coords - local;
            }
        } else if !focus_ls.expired() {
            let mut found_surf = Sp::null();
            let mut found_coords = Vector2D::default();
            let surf = view_state().hit_test().layer_popup_surface_at(
                &touch_coords,
                &pmonitor,
                &mut found_coords,
                &mut found_surf,
            );
            if surf.valid() {
                local = found_coords;
                self.touch_data.borrow_mut().touch_focus_surface = surf.downgrade();
            } else {
                local = touch_coords - focus_ls.pin().geometry.get().pos();
            }

            self.touch_data.borrow_mut().touch_surface_origin = touch_coords - local;
        } else {
            return; // oops, nothing found.
        }

        let surface = self.touch_data.borrow().touch_focus_surface.lock();
        G_SEAT_MANAGER
            .pin()
            .send_touch_down(surface, e.time_ms, e.touch_id, local);
        // the long press starts here, after `send_touch_down`: the point whose long press may become a right click.
        self.touch_data.borrow_mut().client_touch = Some(ConsumedTouch {
            device: e.device.downgrade(),
            id: e.touch_id,
        });
    }

    /// HyperWM: the touch point `id` of `device` ended (up or cancel): it is
    /// no longer the one whose down went to a client.
    fn forget_client_touch(&self, device: &Sp<dyn ITouch>, id: i32) {
        let mut data = self.touch_data.borrow_mut();
        if data
            .client_touch
            .as_ref()
            .is_some_and(|t| t.device == *device && t.id == id)
        {
            data.client_touch = None;
        }
    }

    pub fn on_touch_up(&self, e: TouchUpEvent, device: Sp<dyn ITouch>) {
        self.last_input_touch.set(true);

        // the recognition sees the touch first (docs/DESKTOP.md, section 4.4).
        if let Some(recognition) = G_GESTURE_RECOGNITION.try_pin() {
            recognition.on_touch_up(&e, &device);
        }
        self.forget_client_touch(&device, e.touch_id);

        let mut ev = (e, CallbackInfo::default());
        bus().events.input.touch.up.emit_ref(&mut ev);
        let info = ev.1;
        let consumed = {
            let mut data = self.touch_data.borrow_mut();
            let before = data.consumed_touches.len();
            data.consumed_touches
                .retain(|touch| !(touch.device == device && touch.id == e.touch_id));
            before != data.consumed_touches.len()
        };
        if consumed {
            let session = {
                let data = self.touch_data.borrow();
                match data.workspace_swipe.as_ref() {
                    Some(swipe) if swipe.device == device && swipe.id == e.touch_id => {
                        Some(swipe.session_id)
                    }
                    _ => None,
                }
            };
            if let Some(session) = session {
                let old = self.touch_data.borrow_mut().workspace_swipe.take();
                drop(old);
                if session == unified_swipe_session_id() {
                    if info.cancelled {
                        unified_swipe_cancel();
                    } else {
                        unified_swipe_end();
                    }
                }
            }
            return;
        }

        if info.cancelled {
            return;
        }

        if self.touch_data.borrow().touch_focus_surface.valid() {
            G_SEAT_MANAGER.pin().send_touch_up(e.time_ms, e.touch_id);
        }
    }

    pub fn on_touch_cancel(&self, e: TouchCancelEvent, device: Sp<dyn ITouch>) {
        if !device.valid() {
            return;
        }

        // the recognition sees the touch first (docs/DESKTOP.md, section 4.4).
        if let Some(recognition) = G_GESTURE_RECOGNITION.try_pin() {
            recognition.on_touch_cancel(&e, &device);
        }
        self.forget_client_touch(&device, e.touch_id);
        // HyperWM: a touch the overview has ends cancelled (docs/OVERVIEW.md section 4).
        crate::overview::input::touch_cancelled(e.touch_id);

        // The backend forwards libinput's seat slot for cancel, so this terminates one contact, just like up.
        self.touch_data
            .borrow_mut()
            .consumed_touches
            .retain(|touch| !(touch.device == device && touch.id == e.touch_id));
        let session = {
            let data = self.touch_data.borrow();
            match data.workspace_swipe.as_ref() {
                Some(swipe) if swipe.device == device && swipe.id == e.touch_id => swipe.session_id,
                _ => return,
            }
        };

        let old = self.touch_data.borrow_mut().workspace_swipe.take();
        drop(old);
        if session != 0 && session == unified_swipe_session_id() {
            unified_swipe_cancel();
        }
    }

    pub fn on_touch_move(&self, e: TouchMotionEvent, device: Sp<dyn ITouch>) {
        self.last_input_touch.set(true);

        // the recognition sees the touch first (docs/DESKTOP.md, section 4.4).
        if let Some(recognition) = G_GESTURE_RECOGNITION.try_pin() {
            recognition.on_touch_move(&e, &device);
        }

        self.last_cursor_movement.borrow_mut().reset();

        // Cache the global touch position so listeners (in particular the dnd
        // touch move listener emitted just below) and renderers can resolve where
        // the finger currently is in layout coordinates.
        let swipe_monitor = {
            let data = self.touch_data.borrow();
            match data.workspace_swipe.as_ref() {
                Some(swipe) if swipe.device == device && swipe.id == e.touch_id => {
                    Some(swipe.monitor.lock())
                }
                _ => None,
            }
        };
        let pmonitor = swipe_monitor.unwrap_or_else(|| focus_state().monitor());
        if pmonitor.valid() {
            self.touch_data.borrow_mut().last_touch_pos =
                pmonitor.position.get() + (e.pos * pmonitor.size.get());
        }

        let mut ev = (e, CallbackInfo::default());
        bus().events.input.touch.motion.emit_ref(&mut ev);
        if ev.1.cancelled {
            return;
        }

        let consumed = self
            .touch_data
            .borrow()
            .consumed_touches
            .iter()
            .any(|touch| touch.device == device && touch.id == e.touch_id);
        if consumed {
            let from_end = {
                let data = self.touch_data.borrow();
                match data.workspace_swipe.as_ref() {
                    Some(swipe)
                        if swipe.device == device
                            && swipe.id == e.touch_id
                            && swipe.session_id == unified_swipe_session_id() =>
                    {
                        swipe.from_end
                    }
                    _ => return,
                }
            };

            let animstyle = unified_swipe_begin_style();
            let vertanims = animstyle == "slidevert" || animstyle.starts_with("slidefadevert");
            let pswipeinvr = config_int("gestures:workspace_swipe_touch_invert");
            let pswipedist = config_int("gestures:workspace_swipe_distance");
            let swipedistance = hyperwm_utils::math::clamp(pswipedist, 1, u32::MAX as i64);
            let position = if vertanims { e.pos.y } else { e.pos.x };
            let delta = if from_end { 1.0 - position } else { -position };
            unified_swipe_update(
                swipedistance as f64 * delta * if pswipeinvr != 0 { -1.0 } else { 1.0 },
            );
            return;
        }
        // During a drag-and-drop session, repick the surface under the finger so
        // wl_data_device enter/leave/offer follow the touch point, the same way
        // cursor motion drives pointer focus during mouse drags. Touch events are
        // not delivered to surfaces during the drag (mouse drags work likewise).
        if dnd_active() {
            let pos = self.touch_data.borrow().last_touch_pos;
            self.refocus(Some(pos));
            return;
        }

        let (lock_surface, focus_window, focus_ls, origin) = {
            let data = self.touch_data.borrow();
            (
                data.touch_focus_lock_surface.clone(),
                data.touch_focus_window.lock(),
                data.touch_focus_ls.lock(),
                data.touch_surface_origin,
            )
        };

        if let Some(lock) = lock_surface.try_pin() {
            let pmonitor = monitor_state()
                .query()
                .id(lock.i_monitor_id.get() as i64)
                .run();
            let touch_coords = pmonitor.position.get() + (e.pos * pmonitor.size.get());
            let local = touch_coords - pmonitor.position.get();
            G_SEAT_MANAGER
                .pin()
                .send_touch_motion(e.time_ms, e.touch_id, local);
        } else if valid_mapped_window(&focus_window) {
            let pmonitor = focus_window.monitor.get().lock();
            let touch_coords = pmonitor.position.get() + (e.pos * pmonitor.size.get());
            let mut local = touch_coords - origin;
            if focus_window.backend().is_x11() {
                local = focus_window.backend().surface_local_to_buffer(local);
            }

            G_SEAT_MANAGER
                .pin()
                .send_touch_motion(e.time_ms, e.touch_id, local);
        } else if valid_mapped_ls(&focus_ls) {
            let pmonitor = focus_ls.monitor.get().lock();
            let touch_coords = pmonitor.position.get() + (e.pos * pmonitor.size.get());
            let local = touch_coords - origin;

            G_SEAT_MANAGER
                .pin()
                .send_touch_motion(e.time_ms, e.touch_id, local);
        }
    }

    /// HyperWM: a touch device's frame (libinput's `LIBINPUT_EVENT_TOUCH_FRAME`)
    /// to the recognition, which evaluates its multi-finger state there.
    pub fn on_touch_frame(&self, device: Sp<dyn ITouch>) {
        if !device.valid() {
            return;
        }
        if let Some(recognition) = G_GESTURE_RECOGNITION.try_pin() {
            recognition.on_touch_frame(&device);
        }
    }
}

// HyperWM additions of fleet Desktop: the actions of HyperDE's touch features
// (the long press right click, its cancel, the bottom swipe and the native
// selection check), whose recognition moved into hypertk-gestures
// (docs/DESKTOP.md, sections 4.6 and 6).
impl InputManager {
    /// Drops the long
    /// press waiting for the finger now resting on the screen (the
    /// `cancellongpress` dispatcher); asks the touchscreen recognisers
    /// (`GestureRecognition::cancel_long_press`). With no long press waiting
    /// it does nothing.
    pub fn cancel_touch_long_press(&self) {
        if let Some(recognition) = G_GESTURE_RECOGNITION.try_pin() {
            recognition.cancel_long_press();
        }
    }

    /// Whether the resting finger stays with its
    /// program (`input:touchdevice:long_press_native_selection` and a program
    /// that answers a long press itself). The recognition asks this before it
    /// routes a long press (docs/DESKTOP.md, section 4.6).
    pub fn long_press_left_to_client(&self) -> bool {
        let pnativeselection = config_int("input:touchdevice:long_press_native_selection");
        let pid = touched_process(&self.touch_data.borrow());
        pnativeselection != 0 && answers_long_press(pid)
    }

    /// The long press right click: the long press
    /// of a finger of `device` (`id`) at `origin` (global logical
    /// coordinates) became a right click: the native-selection check,
    /// the client's touch cancelled and consumed, the cursor warped there and
    /// a right button press and release. Called by the gesture recognition
    /// for a `LongPress` begin owned by the built-in long-press binding.
    pub fn on_touch_long_press(&self, device: Sp<dyn ITouch>, id: i32, origin: Vector2D) {
        // the long press exists only for a touch whose down went to a client (`client_touch`); the recogniser here sees every touch, the ones the embedded shell keeps too, and the touch focus surface may still name the surface of an earlier touch.
        let client_touch = self
            .touch_data
            .borrow()
            .client_touch
            .as_ref()
            .is_some_and(|t| t.device == device && t.id == id);
        if !device.valid()
            || !client_touch
            || self.touch_data.borrow().touch_focus_surface.expired()
            || G_SESSION_LOCK_MANAGER.pin().is_session_locked()
            || dnd_active()
        {
            return;
        }

        // A program that answers a resting finger itself keeps the touch, so that it can select the text under the finger.
        if self.long_press_left_to_client() {
            return;
        }

        // The client must see neither a tap nor a drag when the finger lifts: its touch sequence ends here, and the rest of the
        // finger's events go nowhere.
        self.cancel_client_touches(device, &[id]);

        // The click lands where the finger rests, not where the mouse cursor was. The cursor stays hidden, as after any touch.
        if let Some(p) = pointer_manager::mgr().try_pin() {
            p.warp_to(origin);
        }
        self.simulate_mouse_movement();
        G_SEAT_MANAGER.pin().send_pointer_frame();

        let now = now_ms();
        for state in [
            wayland::WlPointerButtonState::PRESSED,
            wayland::WlPointerButtonState::RELEASED,
        ] {
            self.on_mouse_button(
                PointerButtonEvent {
                    time_ms: now,
                    button: BTN_RIGHT,
                    state,
                    ..PointerButtonEvent::default()
                },
                Sp::null(),
            );
            G_SEAT_MANAGER.pin().send_pointer_frame();
        }
    }

    /// The bottom edge swipe began (owned by the
    /// built-in bottom-swipe binding): the client's touch is cancelled and
    /// consumed and `bottomswipe>>begin,MONITOR,TIME,X,Y` is posted. The first `move` is
    /// posted in the same step: the recognition calls
    /// `touch_bottom_swipe_move` with the begin's offset right after this.
    pub fn touch_bottom_swipe_begin(
        &self,
        device: Sp<dyn ITouch>,
        id: i32,
        monitor: MonitorSp,
        time_ms: u32,
        origin: Vector2D,
    ) {
        if !monitor.valid() {
            return;
        }

        // The client saw the finger go down and sees no more of it, so it makes neither a tap nor a drag of it.
        // the recogniser has dropped the finger's long press already (an edge swipe starting from it).
        self.cancel_client_touches(device, &[id]);

        let local = origin - monitor.position.get();
        post_event(
            "bottomswipe",
            bottom_swipe_begin_data(&monitor.name.get(), time_ms, local),
        );
    }

    /// Posts `bottomswipe>>move,TIME,DX,DY`.
    pub fn touch_bottom_swipe_move(&self, time_ms: u32, delta: Vector2D) {
        post_event("bottomswipe", bottom_swipe_move_data(time_ms, delta));
    }

    /// Posts `bottomswipe>>end,TIME,DX,DY` or
    /// `bottomswipe>>cancel`.
    pub fn touch_bottom_swipe_end(&self, time_ms: u32, delta: Vector2D, cancelled: bool) {
        post_event(
            "bottomswipe",
            bottom_swipe_end_data(time_ms, delta, cancelled),
        );
    }

    /// HyperWM (docs/DESKTOP.md, section 4.9): the session got locked. A
    /// touch sequence a client has under way ends cancelled (`send_touch_cancel`)
    /// and the touch focus is dropped, so the rest of its fingers' motions and
    /// ups reach nobody: while locked no input reaches clients but the lock
    /// surfaces, which only touches that go down after the lock can reach.
    pub fn cancel_client_touches_for_lock(&self) {
        {
            let mut data = self.touch_data.borrow_mut();
            data.client_touch = None;
            data.touch_focus_lock_surface.reset();
            data.touch_focus_window.reset();
            data.touch_focus_ls.reset();
            data.touch_focus_surface.reset();
        }

        let seat = G_SEAT_MANAGER.pin();
        if seat.touch_down() {
            seat.send_touch_cancel();
        } else {
            seat.forget_touch_focus();
        }
    }

    /// A routed touchscreen gesture took these touch points from the client
    /// (`Routed::cancel_client_touch`): `send_touch_cancel` and the points are
    /// consumed through their up or cancel, as the long press and the bottom swipe do.
    pub fn cancel_client_touches(&self, device: Sp<dyn ITouch>, ids: &[i32]) {
        G_SEAT_MANAGER.pin().send_touch_cancel();
        // HyperWM: a touch the overview has ends there too (docs/OVERVIEW.md section 4).
        crate::overview::input::touches_taken(ids);

        let mut data = self.touch_data.borrow_mut();
        for &id in ids {
            if data
                .consumed_touches
                .iter()
                .any(|touch| touch.device == device && touch.id == id)
            {
                continue;
            }
            data.consumed_touches.push(ConsumedTouch {
                device: device.downgrade(),
                id,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// the unified workspace swipe (unit input-gestures-tablets-ime's object)
// ---------------------------------------------------------------------------

fn unified_swipe_in_progress() -> bool {
    unified_workspace_swipe().pin().is_gesture_in_progress()
}

fn unified_swipe_session_id() -> u64 {
    unified_workspace_swipe().pin().session_id()
}

fn unified_swipe_end() {
    unified_workspace_swipe().pin().end();
}

fn unified_swipe_cancel() {
    unified_workspace_swipe().pin().cancel();
}

fn unified_swipe_update(delta: f64) {
    unified_workspace_swipe().pin().update(delta);
}

fn unified_swipe_begin_style() -> String {
    unified_workspace_swipe()
        .pin()
        .workspace_begin()
        .render_offset
        .pin()
        .get_style()
}
