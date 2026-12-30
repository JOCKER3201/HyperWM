// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-output; docs/DESKTOP.md.
//
// Notes:
// - The generated wrappers are held as `Sp` (their constructors return `Sp`).
// - `FifoResource` and `FifoManagerResource` are built with `make_unique_cyclic` because their handlers capture the object; `set_data` stores the `Wp`.
// - `destroy_resource_manager` and `destroy_resource_fifo` remove one kind of resource each.
// - The bus listener installed by the constructor is a member (`monitor_added`): a static would outlive the protocol and the bus the compositor resets. The per-monitor `presented` listeners it adds are kept in `monitor_presented`, so they go with the protocol; each checks `PROTO_FIFO`.
// - `set_get_fifo` has no null-surface check: the surface argument is not nullable in fifo-v1.xml, so the core rejects a null one before the handler runs.
// - `error(-1, ...)` posts the error code `u32::MAX` (the same bits).
// - Window visibility uses the free function `should_render_window_on_monitor` of render/renderer.rs (desktop logic that works without a renderer).

use hyperwm_config::shared::types::Integer;
use hyperwm_protocols::fifo_v1;
use hyperwm_utils::global;
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, dynamic_pointer_cast, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface};

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::MonitorSp;
use crate::desktop::view::types::alpha_modifiable::IAlphaModifiable;
use crate::desktop::view::view::ViewType;
use crate::desktop::view::window::window::Window;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::subcompositor::SubsurfaceRole;
use crate::protocols::types::surface_role::SurfaceRole;
use crate::protocols::types::surface_state::LockReason;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::render::renderer::should_render_window_on_monitor;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

// what nvidia says about the empty extra barrier commit.
/*
 * If the window is not visible (occluded, monitor on standby,
 * etc), then we could be waiting for an indefinite amount of time
 * for the compositor to send a wp_presentation_feedback::presented
 * or discarded event.
 *
 * But, wp_fifo_v1 is required to unblock in finite time, so we can
 * send an extra dummy commit with a wp_fifo_v1::wait_barrier.
 *
 * If the window is visible, then the compositor will send a
 * presented event as normal, and if the window is not visible,
 * then the second commit will trigger a discarded event.
 *
 * Note that the compositor may trigger a discarded event
 * immediately, so we use wp_commit_timer_v1 above to try to
 * throttle things to a sane rate.
 *
 * Ugly as this is, Mesa relies on the same behavior, so it's
 * probably safe to treat this as the "intended" behavior.
*/

/// The signal listeners of the fifo resource.
#[derive(Default)]
pub struct FifoResourceListeners {
    pub surface_state_commit: ListenerHandle,
}

/// The fifo resource.
pub struct FifoResource {
    pub(crate) resource: Sp<fifo_v1::WpFifoV1>,
    pub(crate) surface: Wp<WlSurfaceResource>,
    pub(crate) listeners: Mut<FifoResourceListeners>,
}

impl Object for FifoResource {}
hyperwm_utils::impl_castable!(FifoResource);

impl FifoResource {
    /// Creates the fifo resource; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<FifoResource>,
        resource: Sp<fifo_v1::WpFifoV1>,
        surface: Sp<WlSurfaceResource>,
    ) -> FifoResource {
        let s = FifoResource {
            resource,
            surface: surface.downgrade(),
            listeners: Mut::new(FifoResourceListeners::default()),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        s.resource.set_data(this.clone());
        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_FIFO.pin().destroy_resource_fifo(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_FIFO.pin().destroy_resource_fifo(&this);
            }
        });

        let t = this.clone();
        s.resource.set_set_barrier(move |r| {
            let this = t.pin();
            let Some(surface) = this.surface.try_pin() else {
                r.error(
                    fifo_v1::WpFifoV1Error::SURFACE_DESTROYED,
                    "Surface was gone",
                );
                return;
            };

            surface.pending.borrow_mut().barrier_set = true;
        });

        let t = this.clone();
        s.resource.set_wait_barrier(move |r| {
            let this = t.pin();
            let Some(surface) = this.surface.try_pin() else {
                r.error(
                    fifo_v1::WpFifoV1Error::SURFACE_DESTROYED,
                    "Surface was gone",
                );
                return;
            };

            surface.pending.borrow_mut().barrier_wait = true;
        });

        let t = this.clone();
        let listener = surface.events.state_commit.listen(move |state_ref| {
            let this = t.pin();
            let Some(state) = state_ref.try_pin() else {
                return;
            };

            let (barrier_set, barrier_wait) = {
                let st = state.borrow();
                (st.barrier_set, st.barrier_wait)
            };
            if !barrier_set && !barrier_wait {
                return;
            }

            let surface = this.surface.pin();

            // the barrier constraint must be ignored for a subsurface in synchronized mode.
            if surface.role.pin().role() == SurfaceRole::Subsurface {
                let sub = dynamic_pointer_cast::<SubsurfaceRole, _>(&surface.role.get());
                if sub.valid() {
                    let subsurface = sub.subsurface.lock();
                    if subsurface.valid() && subsurface.sync.get() {
                        return;
                    }
                }
            }

            // check if entered outputs yet, and they are not tearing.
            if !this.check_monitors() {
                return;
            }

            // only lock once its mapped and visible and actually has something waiting for a presentation.
            if surface.mapped.get() && surface.current.borrow().waiting_on_presentation {
                let mut should_lock = false;
                if barrier_set && barrier_wait {
                    let pinvis = ConfigValue::<Integer>::new("render:not_shown_fifo_lock");
                    let pinvis = pinvis.get();
                    let desktop_surface = surface.desktop_surface.lock();
                    should_lock = pinvis == 0 || !desktop_surface.valid(); // always && unknown
                    if !should_lock && desktop_surface.valid() {
                        let view = desktop_surface.view();
                        if view.valid() {
                            let window: Sp<Window> = if view.type_() == ViewType::Window {
                                dynamic_pointer_cast::<Window, _>(&view)
                            } else {
                                Sp::null()
                            };
                            let alpha_modifier =
                                dynamic_pointer_cast::<dyn IAlphaModifiable, _>(&view);
                            let is_visible = view.mapped()
                                && view.accepts_input()
                                && (!alpha_modifier.valid() || alpha_modifier.alpha_non_zero())
                                && (!window.valid()
                                    || crate::kiosk::kiosk_manager::monitors_with_kiosk()
                                        .iter()
                                        .any(|mon| should_render_window_on_monitor(&window, mon)));
                            if is_visible {
                                should_lock = true;
                            } else if pinvis == 2 {
                                // never
                                should_lock = false;
                            } else if window.valid()
                                && window
                                    .rule_applicator
                                    .render_unfocused()
                                    .borrow()
                                    .value_or(false)
                            {
                                should_lock = false; // ignore render_unfocused
                            } else {
                                should_lock = true;
                            }
                        } else {
                            should_lock = true;
                        }
                    }
                }

                if should_lock {
                    state.borrow_mut().updated.fifo = true;
                    surface.state_queue.lock(state_ref, LockReason::FIFO);
                }
            }
        });
        s.listeners.borrow_mut().surface_state_commit = listener;

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Handles presented.
    fn presented(&self) {
        let surface = self.surface.pin();
        surface.current.borrow_mut().waiting_on_presentation = false;
        surface.state_queue.unlock_first(LockReason::FIFO);
    }

    /// Checks the monitors.
    fn check_monitors(&self) -> bool {
        let surface = self.surface.pin();
        let mut allow_fifo = false;
        let entered = surface.entered_outputs.get();
        let desktop_surface = surface.desktop_surface.lock();
        if entered.is_empty() && desktop_surface.valid() {
            for m in monitor_state().monitors() {
                if !m.valid() || !m.enabled.get() {
                    continue;
                }

                let box_ = desktop_surface.get_surface_box_global();
                if let Some(box_) = box_
                    && !box_
                        .intersection(&CBox::from_pos_size(m.position.get(), m.size.get()))
                        .empty()
                {
                    if m.tearing_state.borrow().actively_tearing {
                        return false; // dont fifo lock on tearing.
                    }

                    allow_fifo = true; // intersects.
                }
            }
        } else {
            for m in entered {
                let Some(m) = m.try_pin() else {
                    continue;
                };

                if m.tearing_state.borrow().actively_tearing {
                    return false; // dont fifo lock on tearing.
                }

                allow_fifo = true;
            }
        }

        allow_fifo
    }
}

/// The fifo manager resource.
pub struct FifoManagerResource {
    pub(crate) resource: Sp<fifo_v1::WpFifoManagerV1>,
}

impl Object for FifoManagerResource {}
hyperwm_utils::impl_castable!(FifoManagerResource);

impl FifoManagerResource {
    /// Creates the fifo manager resource; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<FifoManagerResource>,
        resource: Sp<fifo_v1::WpFifoManagerV1>,
    ) -> FifoManagerResource {
        let s = FifoManagerResource { resource };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_FIFO.pin().destroy_resource_manager(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_FIFO.pin().destroy_resource_manager(&this);
            }
        });

        s.resource.set_get_fifo(|r, id, surf_resource| {
            let surf = WlSurfaceResource::from_resource(surf_resource);

            if !surf.valid() {
                r.error(u32::MAX, "No surface for fifo");
                return;
            }

            if surf.fifo.valid() {
                r.error(
                    fifo_v1::WpFifoManagerV1Error::ALREADY_EXISTS,
                    "Surface already has a fifo",
                );
                return;
            }

            let resource = make_unique_cyclic(|this| {
                FifoResource::new(
                    this,
                    fifo_v1::WpFifoV1::new(&r.client(), r.version(), id),
                    surf.clone(),
                )
            });
            let weak = resource.downgrade();
            let good = resource.good();
            PROTO_FIFO.pin().fifos.push(resource);

            if !good {
                r.no_memory();
                let removed = PROTO_FIFO.pin().fifos.pop();
                drop(removed);
                return;
            }

            surf.fifo.set(weak.clone());
            crate::log!(
                Debug,
                "New fifo at {:x} for surface {:x}",
                weak.addr(),
                surf.addr()
            );
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The fifo protocol: its global and bound objects.
pub struct FifoProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Up<FifoManagerResource>>>,
    pub(crate) fifos: Mut<Vec<Up<FifoResource>>>,
    pub(crate) monitor_added: Mut<ListenerHandle>,
    pub(crate) monitor_presented: Mut<Vec<ListenerHandle>>,
}

impl Object for FifoProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(FifoProtocol: dyn IWaylandProtocol);

impl FifoProtocol {
    /// Creates the fifo protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<FifoProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> FifoProtocol {
        let s = FifoProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            fifos: Mut::new(Vec::new()),
            monitor_added: Mut::new(ListenerHandle::default()),
            monitor_presented: Mut::new(Vec::new()),
        };

        let t = this.clone();
        s.monitor_added.set(
            crate::event::event_bus::bus()
                .events
                .monitor
                .added
                .listen(move |m| {
                    let Some(this) = t.try_pin() else {
                        return;
                    };
                    let mref = m.downgrade();
                    let listener = m.events.presented.listen(move |_| {
                        let m = mref.lock();
                        if !m.valid() {
                            return;
                        }
                        let Some(proto) = PROTO_FIFO.try_pin() else {
                            return;
                        };

                        proto.on_monitor_present(m);
                    });
                    this.monitor_presented.push(listener);
                }),
        );

        s
    }

    /// Destroys the resource manager.
    fn destroy_resource_manager(&self, res: &FifoManagerResource) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the resource fifo.
    fn destroy_resource_fifo(&self, res: &FifoResource) {
        self.fifos.erase_if(|other| other.points_to(res));
    }

    /// Handles monitor present.
    pub fn on_monitor_present(&self, m: MonitorSp) {
        if m.tearing_state.borrow().actively_tearing {
            return; // fifo isnt locked on tearing.
        }

        let fifos: Vec<Wp<FifoResource>> =
            self.fifos.borrow().iter().map(|f| f.downgrade()).collect();
        for fifo in fifos {
            let Some(fifo) = fifo.try_pin() else {
                continue;
            };
            let Some(surface) = fifo.surface.try_pin() else {
                continue;
            };

            if !surface.mapped.get() {
                fifo.presented();
                continue;
            }

            if surface.entered_outputs.any(|mon| *mon == m) {
                fifo.presented();
                continue;
            }

            let desktop_surface = surface.desktop_surface.lock();
            if desktop_surface.valid() {
                let box_ = desktop_surface.get_surface_box_global();
                if let Some(box_) = box_
                    && !box_
                        .intersection(&CBox::from_pos_size(m.position.get(), m.size.get()))
                        .empty()
                {
                    fifo.presented();
                    continue;
                }
            }
        }
    }
}

impl IWaylandProtocol for FifoProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_unique_cyclic(|this| {
            FifoManagerResource::new(this, fifo_v1::WpFifoManagerV1::new(client, ver, id))
        });
        let good = resource.good();
        self.managers.push(resource);

        if !good {
            client.post_no_memory();
            let removed = self.managers.pop();
            drop(removed);
        }
    }
}

global!(
    /// The process-wide `FifoProtocol` instance.
    pub static PROTO_FIFO: FifoProtocol
);
