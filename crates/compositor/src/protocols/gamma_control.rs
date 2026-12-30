// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-output; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp` (their constructors return `Sp`).
// - `GammaControl` is built with `make_unique_cyclic` because its handlers capture the object; its `Object::destructor` runs when it is destroyed.
// - The constructor reads the protocol's list of gamma controllers before the new controller is in it (the vector is appended after construction).
// - `fcntl` flag access and `read` are rustix's `fcntl_getfl`, `fcntl_setfl` and `read`; the table is read as bytes into the `u16` vector's memory (native endianness).
// - `on_manager_resource_destroy` compares wrappers by identity, because a resource the client destroyed has no handle left.
// - Monitor damage goes through `G_RENDERER.try_pin()`: no damage without a renderer (none is installed in tests of other units).
// - The embedded shell owns gamma ramps like a gamma control client (`set_shell_gamma`, `clear_shell_gamma`; docs/DESKTOP.md, section 4.12). A monitor has one owner: a client's controller for a monitor the shell set fails as a second client's does, the shell cannot set a monitor a client controls, and `apply_gamma_to_state` re-applies the shell's table where no client applies one.
// - HyperWM: on an output whose transfer function is PQ or HLG every table (the shell's and a client's) reaches the output as a transfer-aware table (`transfer_aware_gamma_table`, docs/PICTURE.md): the ramp's value at full input is a per-channel gain applied in linear light. The tables are kept as they arrived and converted whenever they are put into the output state; `reapply_for_transfer` converts them again when the output's transfer function changes.

use std::collections::HashMap;
use std::os::fd::OwnedFd;

use hyperwm_protocols::wlr_gamma_control_unstable_v1 as gamma;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface, Resource};
use rustix::fs::OFlags;

use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::helpers::cm::color_management::TransferFunction;
use crate::log;
use crate::output::monitor::Monitor;
use crate::protocols::core::output::WlOutputResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::render::renderer::G_RENDERER;

/// The signal listeners of the gamma control.
#[derive(Default)]
pub struct GammaControlListeners {
    pub monitor_disconnect: ListenerHandle,
    pub monitor_destroy: ListenerHandle,
}

/// Damages `monitor` on the renderer; no damage without a renderer.
fn damage_monitor(monitor: &MonitorSp) {
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.damage_monitor(monitor);
    }
}

/// Converts the planar `[r..., g..., b...]` table of the protocol into the interleaved `[r, g, b]+` table the backend takes.
fn interleave(table: &mut [u16]) {
    let third = table.len() / 3;
    let mut red = vec![0u16; third];
    let mut green = vec![0u16; third];
    let mut blue = vec![0u16; third];
    for i in 0..third {
        red[i] = table[i];
        green[i] = table[third + i];
        blue[i] = table[third * 2 + i];
    }

    for i in 0..third {
        table[i * 3] = red[i];
        table[i * 3 + 1] = green[i];
        table[i * 3 + 2] = blue[i];
    }
}

/// HyperWM: the table that reaches an output whose transfer function is
/// `transfer` for the interleaved `[r, g, b]+` gamma table `table`.
///
/// SDR transfer functions get the table unchanged. For PQ and HLG a ramp
/// that acts on the code values would not scale light by its factors (a
/// 0.67 factor on a PQ code takes 1000 nits to about 96), so the ramp is
/// read as per-channel white-point gains, `gain_c` = the channel's value at
/// full input, applied in linear light:
/// `table[i] = OETF(gain_c * EOTF(i / (n - 1)))` in the output's encoding.
pub fn transfer_aware_gamma_table(transfer: TransferFunction, table: &[u16]) -> Vec<u16> {
    use hyperwm_vulkan::cm::{tf_hlg, tf_inv_hlg, tf_inv_pq, tf_pq};

    type Curve = fn([f64; 3]) -> [f64; 3];
    let (decode, encode): (Curve, Curve) = match transfer {
        TransferFunction::St2084Pq => (tf_inv_pq, tf_pq),
        TransferFunction::Hlg => (tf_inv_hlg, tf_hlg),
        _ => return table.to_vec(),
    };

    let size = table.len() / 3;
    if size < 2 {
        return table.to_vec();
    }

    let last = (size - 1) * 3;
    let gains = [
        f64::from(table[last]) / f64::from(u16::MAX),
        f64::from(table[last + 1]) / f64::from(u16::MAX),
        f64::from(table[last + 2]) / f64::from(u16::MAX),
    ];

    let mut out = Vec::with_capacity(size * 3);
    for i in 0..size {
        let code = i as f64 / (size - 1) as f64;
        let linear = decode([code; 3]);
        let encoded = encode([
            gains[0] * linear[0],
            gains[1] * linear[1],
            gains[2] * linear[2],
        ]);
        out.extend(
            encoded
                .iter()
                .map(|c| (c.clamp(0.0, 1.0) * f64::from(u16::MAX)).round() as u16),
        );
    }
    out
}

/// HyperWM: the table `monitor`'s output gets for the interleaved `table`
/// (see [`transfer_aware_gamma_table`]).
fn output_gamma_table(monitor: &MonitorSp, table: &[u16]) -> Vec<u16> {
    let description = monitor.image_description.get();
    let transfer = match description.try_pin() {
        Some(description) => description.value().transfer_function,
        None => return table.to_vec(),
    };
    transfer_aware_gamma_table(transfer, table)
}

/// The gamma control.
pub struct GammaControl {
    pub(crate) resource: Sp<gamma::ZwlrGammaControlV1>,
    pub(crate) monitor: Mut<MonitorWp>,
    pub(crate) gamma_size: Mut<usize>,
    pub(crate) gamma_table_set: Mut<bool>,
    /// The gamma table.
    pub(crate) gamma_table: Mut<Vec<u16>>,
    pub(crate) listeners: Mut<GammaControlListeners>,
}

impl GammaControl {
    /// Creates the gamma control for an output; built with `make_unique_cyclic`.
    pub fn new(
        this: &Wp<GammaControl>,
        resource: Sp<gamma::ZwlrGammaControlV1>,
        output: &Resource,
    ) -> GammaControl {
        let s = GammaControl {
            resource,
            monitor: Mut::new(Wp::null()),
            gamma_size: Mut::new(0),
            gamma_table_set: Mut::new(false),
            gamma_table: Mut::new(Vec::new()),
            listeners: Mut::new(GammaControlListeners::default()),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        let outputres = WlOutputResource::from_resource(output);

        if !outputres.valid() {
            log!(Err, "No output in GammaControl");
            s.resource.send_failed();
            return s;
        }

        s.monitor.set(outputres.monitor.get());

        let monitor = s.monitor.get().lock();
        if !monitor.valid() || !monitor.output.get().valid() {
            log!(Err, "No Monitor");
            s.resource.send_failed();
            return s;
        }

        let proto = PROTO_GAMMA.pin();
        for g in proto.controllers() {
            if g.pin().monitor.get() == s.monitor.get() {
                s.resource.send_failed();
                return s;
            }
        }

        // HyperWM: the embedded shell owns this monitor's gamma (see the file header).
        // The refused controller forgets the monitor, so it does not keep later
        // clients out once the shell restores the ramp.
        if proto.shell_gamma.borrow().contains_key(&s.monitor.get()) {
            s.monitor.set(Wp::null());
            s.resource.send_failed();
            return s;
        }
        drop(proto);

        s.gamma_size.set(monitor.output.get().get_gamma_size());

        if s.gamma_size.get() == 0 {
            log!(Err, "Output {} doesn't support gamma", monitor.name.get());
            s.resource.send_failed();
            return s;
        }

        s.gamma_table.set(vec![0u16; s.gamma_size.get() * 3]);

        let t = this.clone();
        s.resource.set_destroy(move |_gamma| {
            if let Some(this) = t.try_pin() {
                PROTO_GAMMA.pin().destroy_gamma_control(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_gamma| {
            if let Some(this) = t.try_pin() {
                PROTO_GAMMA.pin().destroy_gamma_control(&this);
            }
        });

        let t = this.clone();
        s.resource.set_set_gamma(move |gamma_res, fd| {
            t.pin().set_gamma(gamma_res, fd);
        });

        s.resource.send_gamma_size(s.gamma_size.get() as u32);

        let t = this.clone();
        let monitor_destroy = monitor.events.destroy.listen(move |_| {
            t.pin().on_monitor_destroy();
        });
        let t = this.clone();
        let monitor_disconnect = monitor.events.disconnect.listen(move |_| {
            t.pin().on_monitor_destroy();
        });
        {
            let mut listeners = s.listeners.borrow_mut();
            listeners.monitor_destroy = monitor_destroy;
            listeners.monitor_disconnect = monitor_disconnect;
        }

        s
    }

    /// The body of the `set_gamma` handler.
    fn set_gamma(&self, gamma_res: &gamma::ZwlrGammaControlV1, gamma_fd: OwnedFd) {
        let monitor = self.monitor.get().lock();
        if !monitor.valid() {
            log!(Err, "setGamma for a dead monitor");
            self.resource.send_failed();
            return;
        }

        log!(Debug, "setGamma for {}", monitor.name.get());

        if monitor.gamma_ramps_in_use() {
            log!(Err, "Monitor has gamma ramps in use (ICC?)");
            self.resource.send_failed();
            return;
        }

        // TODO: let the file descriptor wrapper query the flags (F_GETFL) itself.
        let Ok(fd_flags) = rustix::fs::fcntl_getfl(&gamma_fd) else {
            log!(Err, "Failed to get fd flags");
            self.resource.send_failed();
            return;
        };

        // TODO: let the file descriptor wrapper set the flags (F_SETFL) itself.
        if rustix::fs::fcntl_setfl(&gamma_fd, fd_flags | OFlags::NONBLOCK).is_err() {
            log!(Err, "Failed to set fd flags");
            self.resource.send_failed();
            return;
        }

        let wanted = self.gamma_table.borrow().len() * std::mem::size_of::<u16>();
        let mut bytes = vec![0u8; wanted];
        let read_bytes: isize = match rustix::io::read(&gamma_fd, &mut bytes) {
            Ok(n) => n as isize,
            Err(_) => -1,
        };

        let more_bytes: isize = {
            const BUF_SIZE: usize = 1;
            let mut buf = [0u8; BUF_SIZE];
            match rustix::io::read(&gamma_fd, &mut buf) {
                Ok(n) => n as isize,
                Err(_) => -1,
            }
        };

        if read_bytes >= 0 {
            // The bytes that arrived land in the gamma table.
            let mut table = self.gamma_table.borrow_mut();
            let (chunks, _) = bytes[..read_bytes as usize].as_chunks::<2>();
            for (i, chunk) in chunks.iter().enumerate() {
                table[i] = u16::from_ne_bytes(*chunk);
            }
        }

        if read_bytes < 0 || read_bytes as usize != wanted || more_bytes != 0 {
            log!(Err, "Failed to read bytes");

            if read_bytes as usize != wanted || more_bytes > 0 {
                gamma_res.error(
                    gamma::ZwlrGammaControlV1Error::INVALID_GAMMA,
                    "Gamma ramps size mismatch",
                );
                return;
            }

            self.resource.send_failed();
            return;
        }

        self.gamma_table_set.set(true);

        // translate the table to the backend format
        interleave(&mut self.gamma_table.borrow_mut());

        self.apply_to_monitor();
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Applies the to monitor.
    pub fn apply_to_monitor(&self) {
        let monitor = self.monitor.get().lock();
        if !monitor.valid() || !monitor.output.get().valid() {
            return; // ??
        }

        log!(Debug, "setting to monitor {}", monitor.name.get());

        let output = monitor.output.get();
        if !self.gamma_table_set.get() {
            output.output_base().state.set_gamma_lut(&[]);
            return;
        }

        let table = output_gamma_table(&monitor, &self.gamma_table.borrow());
        output.output_base().state.set_gamma_lut(&table);

        if !monitor.bound_state().test() {
            log!(Debug, "setting to monitor {} failed", monitor.name.get());
            output.output_base().state.set_gamma_lut(&[]);
        }

        damage_monitor(&monitor);
    }

    /// Returns the monitor.
    pub fn get_monitor(&self) -> MonitorSp {
        self.monitor.get().lock()
    }

    /// Handles monitor destroy.
    fn on_monitor_destroy(&self) {
        log!(
            Debug,
            "Destroying gamma control for {}",
            self.monitor.pin().name.get()
        );
        self.resource.send_failed();
    }
}

impl Object for GammaControl {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        let monitor = self.monitor.get().lock();
        if !self.gamma_table_set.get() || !monitor.valid() || !monitor.output.get().valid() {
            return;
        }

        // reset the LUT if the client dies for whatever reason and doesn't unset the gamma
        monitor.output.get().output_base().state.set_gamma_lut(&[]);
    }
}
hyperwm_utils::impl_castable!(GammaControl);

/// The gamma control protocol: its global and bound objects.
pub struct GammaControlProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Sp<gamma::ZwlrGammaControlManagerV1>>>,
    pub(crate) gamma_controllers: Mut<Vec<Up<GammaControl>>>,
    /// HyperWM: the interleaved tables the embedded shell set, by monitor,
    /// as they arrived (before [`transfer_aware_gamma_table`]).
    pub(crate) shell_gamma: Mut<HashMap<Wp<Monitor>, Vec<u16>>>,
}

impl Object for GammaControlProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(GammaControlProtocol: dyn IWaylandProtocol);

/// Why the embedded shell's gamma ramp was refused (HyperWM addition).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellGammaError {
    /// The monitor has no output.
    NoOutput,
    /// The output has no gamma ramp (its gamma size is 0).
    NotSupported,
    /// The ramp's channels do not have the output's gamma size.
    SizeMismatch,
    /// A gamma control client controls this monitor.
    Owned,
    /// The monitor uses its gamma ramps itself (ICC).
    InUse,
    /// The output rejected the table (the state test failed).
    Rejected,
}

impl GammaControlProtocol {
    /// Creates the gamma control protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<GammaControlProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> GammaControlProtocol {
        GammaControlProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            gamma_controllers: Mut::new(Vec::new()),
            shell_gamma: Mut::new(HashMap::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &gamma::ZwlrGammaControlManagerV1) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the gamma control.
    fn destroy_gamma_control(&self, gamma: &GammaControl) {
        self.gamma_controllers
            .erase_if(|other| other.points_to(gamma));
    }

    /// Handles get gamma control.
    fn on_get_gamma_control(
        &self,
        p_mgr: &gamma::ZwlrGammaControlManagerV1,
        id: u32,
        output: &Resource,
    ) {
        let client = p_mgr.client();
        let resource = make_unique_cyclic(|this| {
            GammaControl::new(
                this,
                gamma::ZwlrGammaControlV1::new(&client, p_mgr.version(), id),
                output,
            )
        });
        let good = resource.good();
        self.gamma_controllers.push(resource);

        if !good {
            p_mgr.no_memory();
            let removed = self.gamma_controllers.pop();
            drop(removed);
        }
    }

    /// Applies the gamma to state.
    pub fn apply_gamma_to_state(&self, p_monitor: MonitorSp) {
        for g in self.controllers() {
            let g = g.pin();
            if g.get_monitor() != p_monitor {
                continue;
            }

            g.apply_to_monitor();
            return;
        }

        // HyperWM: the embedded shell's table, where no client applies one.
        self.apply_shell_gamma(&p_monitor);
    }

    /// The controllers, by weak reference (an `Up` cannot be cloned; the
    /// tests read them too).
    pub fn controllers(&self) -> Vec<Wp<GammaControl>> {
        self.gamma_controllers
            .borrow()
            .iter()
            .map(|g| g.downgrade())
            .collect()
    }

    /// HyperWM addition: sets (`Some`) or restores (`None`) the gamma ramp
    /// of `monitor` for the embedded shell (`Host::set_gamma`). The channels
    /// have as many entries as the output's gamma size.
    pub fn set_shell_gamma(
        &self,
        monitor: &MonitorSp,
        ramp: Option<(&[u16], &[u16], &[u16])>,
    ) -> Result<(), ShellGammaError> {
        let output = monitor.output.get();
        if !output.valid() {
            return Err(ShellGammaError::NoOutput);
        }

        let Some((red, green, blue)) = ramp else {
            let removed = self.shell_gamma.borrow_mut().remove(&monitor.downgrade());
            if removed.is_some() {
                output.output_base().state.set_gamma_lut(&[]);
                damage_monitor(monitor);
            }
            return Ok(());
        };

        // a controller that failed in its constructor has no gamma size and
        // controls nothing
        if self.controllers().iter().any(|g| {
            let g = g.pin();
            g.gamma_size.get() > 0 && g.get_monitor() == *monitor
        }) {
            return Err(ShellGammaError::Owned);
        }

        let size = output.get_gamma_size();
        if size == 0 {
            return Err(ShellGammaError::NotSupported);
        }
        if red.len() != size || green.len() != size || blue.len() != size {
            return Err(ShellGammaError::SizeMismatch);
        }
        if monitor.gamma_ramps_in_use() {
            return Err(ShellGammaError::InUse);
        }

        let mut table = Vec::with_capacity(size * 3);
        table.extend_from_slice(red);
        table.extend_from_slice(green);
        table.extend_from_slice(blue);
        interleave(&mut table);

        output
            .output_base()
            .state
            .set_gamma_lut(&output_gamma_table(monitor, &table));
        if !monitor.bound_state().test() {
            output.output_base().state.set_gamma_lut(&[]);
            return Err(ShellGammaError::Rejected);
        }

        self.shell_gamma
            .borrow_mut()
            .insert(monitor.downgrade(), table);
        damage_monitor(monitor);
        Ok(())
    }

    /// HyperWM addition: restores every gamma ramp the embedded shell set
    /// (the shell went away, as a gamma control client's destructor does).
    pub fn clear_shell_gamma(&self) {
        let all: Vec<Wp<Monitor>> = self.shell_gamma.borrow().keys().cloned().collect();
        let old = self.shell_gamma.take();
        drop(old);
        for m in all {
            let m = m.lock();
            if m.valid() && m.output.get().valid() {
                m.output.get().output_base().state.set_gamma_lut(&[]);
                damage_monitor(&m);
            }
        }
    }

    /// HyperWM: puts the shell's table for `monitor` (if any) into the
    /// output state again.
    fn apply_shell_gamma(&self, monitor: &MonitorSp) {
        let table = self.shell_gamma.borrow().get(&monitor.downgrade()).cloned();
        let Some(table) = table else {
            return;
        };
        let output = monitor.output.get();
        if !output.valid() {
            return;
        }

        output
            .output_base()
            .state
            .set_gamma_lut(&output_gamma_table(monitor, &table));
        if !monitor.bound_state().test() {
            output.output_base().state.set_gamma_lut(&[]);
        }
        damage_monitor(monitor);
    }

    /// HyperWM: converts the table of `monitor`'s owner (a client's
    /// controller or the shell) again after the output's transfer function
    /// changed (HDR switched on or off), so night light keeps its tint in
    /// linear light. The table has the size the output already accepted, so
    /// the output state is not tested again.
    pub fn reapply_for_transfer(&self, monitor: &MonitorSp) {
        let output = monitor.output.get();
        if !output.valid() || monitor.gamma_ramps_in_use() {
            return;
        }

        let client_table = self.controllers().iter().find_map(|g| {
            let g = g.pin();
            (g.gamma_size.get() > 0 && g.get_monitor() == *monitor)
                .then(|| g.gamma_table_set.get().then(|| g.gamma_table.get()))
        });
        let table = match client_table {
            Some(table) => table,
            None => self.shell_gamma.borrow().get(&monitor.downgrade()).cloned(),
        };
        let Some(table) = table else {
            return;
        };

        output
            .output_base()
            .state
            .set_gamma_lut(&output_gamma_table(monitor, &table));
        damage_monitor(monitor);
    }
}

impl IWaylandProtocol for GammaControlProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = gamma::ZwlrGammaControlManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_GAMMA.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p_mgr| PROTO_GAMMA.pin().on_manager_resource_destroy(p_mgr));
        resource.set_get_gamma_control(|p_mgr, id, output| {
            PROTO_GAMMA.pin().on_get_gamma_control(p_mgr, id, output)
        });
    }
}

global!(
    /// The process-wide `GammaControlProtocol` instance.
    pub static PROTO_GAMMA: GammaControlProtocol
);
