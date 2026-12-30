// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-output; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrapper is an `Sp` (the generated constructor returns `Sp`).
// - `CtmControlResource` is built with `make_unique_cyclic` because its handlers capture the object; its `Object::destructor` runs when it is destroyed.
// - The CTM table by monitor name is a `HashMap`; the per-monitor data is a `BTreeMap` keyed by `Wp` (ordered on the control block).
// - The animation callbacks capture the protocol's own `Wp` (`self_`); they copy what they read out of the per-monitor data before calling `set_ctm`.
// - `is_nvidia` is read through `G_RENDERER.try_pin()`; without a renderer (none is installed in tests of other units) the GPU counts as not NVIDIA.
// - The embedded shell sets CTMs like the CTM manager client (`set_shell_ctm`, `clear_shell_ctm`; docs/DESKTOP.md, section 4.12). The first manager owns the CTMs; while a client manager that is not blocked exists the shell's CTMs wait, and they are applied when there is none.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use hyperwm_config::shared::types::Integer;
use hyperwm_protocols::hyperwm_ctm_control_v1 as ctm;
use hyperwm_utils::global;
use hyperwm_utils::math::Mat3x3;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique, make_unique_cyclic};
use hyperwm_wayland_server::{Client, Interface};

use crate::animation::animation_manager as animation;
use crate::config::config_value::ConfigValue;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::desktop::desktop_types::MonitorSp;
use crate::helpers::animated_variable::{AVarDamagePolicy, AnimVarUp};
use crate::helpers::misc_functions::is_nvidia_driver_version_at_least;
use crate::log;
use crate::output::monitor::Monitor;
use crate::protocols::core::output::WlOutputResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::render::renderer::G_RENDERER;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The CTM control resource.
pub struct CtmControlResource {
    pub(crate) resource: Sp<ctm::HyperwmCtmControlManagerV1>,
    pub(crate) ctms: Mut<HashMap<String, Mat3x3>>,
    pub(crate) blocked: Mut<bool>,
}

impl CtmControlResource {
    /// Creates the resource for the manager; built with `make_unique_cyclic`.
    pub fn new(
        this: &Wp<CtmControlResource>,
        resource: Sp<ctm::HyperwmCtmControlManagerV1>,
    ) -> CtmControlResource {
        let s = CtmControlResource {
            resource,
            ctms: Mut::new(HashMap::new()),
            blocked: Mut::new(false),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_CTM.pin().destroy_resource(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_CTM.pin().destroy_resource(&this);
            }
        });

        let t = this.clone();
        s.resource.set_set_ctm_for_output(
            move |_r, output, mat0, mat1, mat2, mat3, mat4, mat5, mat6, mat7, mat8| {
                let this = t.pin();
                if this.blocked.get() {
                    return;
                }

                let outputresource = WlOutputResource::from_resource(output);

                if !outputresource.valid() {
                    return; // ?!
                }

                let pmonitor = outputresource.monitor.get().lock();

                if !pmonitor.valid() {
                    return; // ?!?!
                }

                let mat: [f32; 9] = [
                    mat0.to_f64() as f32,
                    mat1.to_f64() as f32,
                    mat2.to_f64() as f32,
                    mat3.to_f64() as f32,
                    mat4.to_f64() as f32,
                    mat5.to_f64() as f32,
                    mat6.to_f64() as f32,
                    mat7.to_f64() as f32,
                    mat8.to_f64() as f32,
                ];

                for el in &mat {
                    if !el.is_finite() || *el < 0.0 {
                        this.resource.error(
                            ctm::HyperwmCtmControlManagerV1Error::INVALID_MATRIX,
                            "a matrix component was invalid",
                        );
                        return;
                    }
                }

                let name = pmonitor.name.get();
                this.ctms
                    .borrow_mut()
                    .insert(name.clone(), Mat3x3::from_array(mat));

                log!(
                    Debug,
                    "CTM set for output {}: {}",
                    name,
                    this.ctms.borrow()[&name].to_string_repr()
                );
            },
        );

        let t = this.clone();
        s.resource.set_commit(move |_r| {
            let this = t.pin();
            if this.blocked.get() {
                return;
            }

            log!(Debug, "Committing ctms to outputs");

            for m in monitor_state().monitors() {
                let ctm = this.ctms.borrow().get(&m.name.get()).copied();
                let Some(ctm) = ctm else {
                    PROTO_CTM.pin().set_ctm(m, &Mat3x3::identity());
                    continue;
                };

                PROTO_CTM.pin().set_ctm(m, &ctm);
            }
        });

        s
    }

    /// Handles block.
    pub fn block(&self) {
        self.blocked.set(true);

        if self.resource.version() >= 2 {
            self.resource.send_blocked();
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

impl Object for CtmControlResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        if self.blocked.get() {
            return;
        }

        let Some(proto) = PROTO_CTM.try_pin() else {
            // The protocol is going away (its own destructor drops the managers), so `PROTO_CTM` must not be dereferenced here.
            return;
        };
        for m in monitor_state().monitors() {
            proto.set_ctm(m, &Mat3x3::identity());
        }
        drop(proto);

        // HyperWM: the shell's CTMs take over when the owning client goes.
        if let Some(proto) = PROTO_CTM.try_pin() {
            proto.reapply_shell_ctms_after(self);
        }
    }
}
hyperwm_utils::impl_castable!(CtmControlResource);

/// The CTM data.
pub struct CtmData {
    pub ctm_from: Mut<Mat3x3>,
    pub ctm_to: Mut<Mat3x3>,
    pub progress: Mut<AnimVarUp<f32>>,
}

impl Object for CtmData {}

impl CtmData {
    /// Creates a new instance.
    pub fn new() -> CtmData {
        let s = CtmData {
            ctm_from: Mut::new(Mat3x3::identity()),
            ctm_to: Mut::new(Mat3x3::identity()),
            progress: Mut::new(Up::null()),
        };
        animation::mgr().pin().create_animation(
            &0.0f32,
            &s.progress,
            animation_tree()
                .pin()
                .get_animation_property_config("__internal_fadeCTM"),
            AVarDamagePolicy::None,
        );
        s
    }
}

impl Default for CtmData {
    fn default() -> Self {
        CtmData::new()
    }
}

/// The CTM control protocol: its global and bound objects.
pub struct CtmControlProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Up<CtmControlResource>>>,
    pub(crate) manager: Mut<Wp<CtmControlResource>>,
    pub(crate) ctm_datas: Mut<BTreeMap<Wp<Monitor>, Up<CtmData>>>,
    /// HyperWM: the CTMs the embedded shell set, by monitor.
    pub(crate) shell_ctms: Mut<BTreeMap<Wp<Monitor>, Mat3x3>>,
    pub(crate) self_: Wp<CtmControlProtocol>,
}

impl Object for CtmControlProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(CtmControlProtocol: dyn IWaylandProtocol);

impl CtmControlProtocol {
    /// Creates the CTM control protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<CtmControlProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> CtmControlProtocol {
        CtmControlProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            manager: Mut::new(Wp::null()),
            ctm_datas: Mut::new(BTreeMap::new()),
            shell_ctms: Mut::new(BTreeMap::new()),
            self_: this.clone(),
        }
    }

    /// Destroys the resource.
    fn destroy_resource(&self, res: &CtmControlResource) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Returns whether it is CTM animation enabled.
    fn is_ctm_animation_enabled(&self) -> bool {
        let penableanim = ConfigValue::<Integer>::new("render:ctm_animation");

        if penableanim.get() == 2
        /* auto */
        {
            let is_nvidia = G_RENDERER.try_pin().is_some_and(|r| r.is_nvidia());
            if !is_nvidia {
                return true;
            }
            // CTM animations are bugged on versions below.
            return is_nvidia_driver_version_at_least(575);
        }
        penableanim.get() != 0
    }

    /// Sets the CTM.
    fn set_ctm(&self, monitor: MonitorSp, ctm: &Mat3x3) {
        if !self.is_ctm_animation_enabled() {
            monitor.set_ctm(ctm);
            return;
        }

        let removed: Vec<Up<CtmData>> = {
            let mut datas = self.ctm_datas.borrow_mut();
            let dead: Vec<Wp<Monitor>> = datas.keys().filter(|k| !k.valid()).cloned().collect();
            dead.iter().filter_map(|k| datas.remove(k)).collect()
        };
        drop(removed);

        let key = monitor.downgrade();
        if !self.ctm_datas.borrow().contains_key(&key) {
            let data = make_unique(CtmData::new());
            self.ctm_datas.borrow_mut().insert(key.clone(), data);
        }

        let data = self.ctm_datas.borrow()[&key].downgrade();
        let data = data.pin();

        data.ctm_from.set(data.ctm_to.get());
        data.ctm_to.set(*ctm);

        data.progress.pin().set_value_and_warp(0.0);
        data.progress.pin().assign(1.0);

        monitor.set_ctm(&data.ctm_from.get());

        let mref = monitor.downgrade();
        let this = self.self_.clone();
        data.progress.pin().set_update_callback(Rc::new(move |_| {
            let Some(this) = this.try_pin() else {
                return;
            };
            let monitor = mref.lock();
            let data = this.ctm_datas.borrow().get(&mref).map(|d| d.downgrade());
            let (true, Some(data)) = (monitor.valid(), data) else {
                return;
            };
            let data = data.pin();
            let from = data.ctm_from.get().get_matrix();
            let to = data.ctm_to.get().get_matrix();
            let progress = data.progress.pin().get_percent();

            let mut mtx = [0.0f32; 9];
            for i in 0..9 {
                mtx[i] = from[i] + (to[i] - from[i]) * progress;
            }

            monitor.set_ctm(&Mat3x3::from_array(mtx));
        }));

        let mref = monitor.downgrade();
        let this = self.self_.clone();
        data.progress.pin().set_callback_on_end(
            Rc::new(move |_| {
                let monitor = mref.lock();
                let data = this
                    .try_pin()
                    .and_then(|this| this.ctm_datas.borrow().get(&mref).map(|d| d.downgrade()));
                let (true, Some(data)) = (monitor.valid(), data) else {
                    if monitor.valid() {
                        monitor.set_ctm(&Mat3x3::identity());
                    }
                    return;
                };
                let to = data.pin().ctm_to.get();
                monitor.set_ctm(&to);
            }),
            true,
        );
    }

    /// The CTMs the manager client set (tests read them), by monitor name.
    pub fn client_ctms(&self) -> HashMap<String, Mat3x3> {
        match self.manager.get().try_pin() {
            Some(m) => m.ctms.get(),
            None => HashMap::new(),
        }
    }

    /// HyperWM addition: sets (`Some`) or resets (`None`) the CTM of
    /// `monitor` for the embedded shell (`Host::set_ctm`). Returns whether it
    /// was applied now (false while a client manager owns the CTMs; it is
    /// applied when that client goes).
    pub fn set_shell_ctm(&self, monitor: &MonitorSp, ctm: Option<Mat3x3>) -> bool {
        match ctm {
            Some(ctm) => {
                self.shell_ctms
                    .borrow_mut()
                    .insert(monitor.downgrade(), ctm);
            }
            None => {
                self.shell_ctms.borrow_mut().remove(&monitor.downgrade());
            }
        }

        if self.client_owns_ctms() {
            return false;
        }

        self.set_ctm(monitor.clone(), &ctm.unwrap_or_else(Mat3x3::identity));
        true
    }

    /// HyperWM addition: resets every CTM the embedded shell set (the shell
    /// went away, as the CTM manager client's destructor does).
    pub fn clear_shell_ctm(&self) {
        let all: Vec<Wp<Monitor>> = self.shell_ctms.borrow().keys().cloned().collect();
        let old = self.shell_ctms.take();
        drop(old);
        if self.client_owns_ctms() {
            return;
        }
        for m in all {
            let m = m.lock();
            if m.valid() {
                self.set_ctm(m, &Mat3x3::identity());
            }
        }
    }

    /// HyperWM: whether a client manager that is not blocked exists.
    fn client_owns_ctms(&self) -> bool {
        self.managers
            .borrow()
            .iter()
            .any(|m| !m.blocked.get() && m.good())
    }

    /// HyperWM: after the manager `gone` reset the CTMs, the shell's CTMs
    /// apply again unless another client manager owns them.
    fn reapply_shell_ctms_after(&self, gone: &CtmControlResource) {
        let owned = self
            .managers
            .borrow()
            .iter()
            .any(|m| !m.points_to(gone) && !m.blocked.get() && m.good());
        if owned {
            return;
        }
        let shell: Vec<(Wp<Monitor>, Mat3x3)> = self
            .shell_ctms
            .borrow()
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        for (m, ctm) in shell {
            let m = m.lock();
            if m.valid() {
                self.set_ctm(m, &ctm);
            }
        }
    }
}

impl IWaylandProtocol for CtmControlProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_unique_cyclic(|this| {
            CtmControlResource::new(this, ctm::HyperwmCtmControlManagerV1::new(client, ver, id))
        });
        let weak = resource.downgrade();
        let good = resource.good();
        self.managers.push(resource);

        if !good {
            client.post_no_memory();
            let removed = self.managers.pop();
            drop(removed);
            return;
        }

        if self.manager.valid() {
            weak.pin().block();
        } else {
            self.manager.set(weak.clone());
        }

        log!(Debug, "New CTM Manager at 0x{:x}", weak.addr());
    }
}

global!(
    /// The process-wide `CtmControlProtocol` instance.
    pub static PROTO_CTM: CtmControlProtocol
);
