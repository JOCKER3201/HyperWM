// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The DRM backend is split by owner; see drm.rs.
// The lease fd from drmModeCreateLease is kept as the raw fd handed to the
// compositor (`lease_fd`).
// When `create` gives up after allocating the lease ("has no crtc", "drm rejected
// a lease"), a lease that is still `active` and has no backend is dropped, and
// dropping it calls terminate(), which dereferences the null backend. That path
// ends in the panic of `Wp::pin` ("null or expired Wp dereference") after the
// error is logged; tests/drm_leases.rs covers both paths with `catch_unwind`.

//! DRM leases (`wp_drm_lease_device_v1`).

use std::os::fd::IntoRawFd;

use hyperwm_drm::{drm_mode_create_lease, drm_mode_list_lessees, drm_mode_revoke_lease};
use hyperwm_utils::memory::{Object, Sp, make_shared, reinterpret_pointer_cast};

use crate::backend::backend::{BackendLogLevel, BackendType};
use crate::backend::drm::drm::{DrmBackend, DrmLease, DrmOutput};
use crate::output::output::IOutput;
use crate::utils::shared::borrow_fd;

impl Object for DrmLease {
    fn destructor(&self) {
        if self.active.get() {
            self.terminate();
        } else {
            self.destroy();
        }
    }
}

impl DrmLease {
    /// `create`: leases the outputs' connectors, RTCs and primary planes.
    pub fn create(outputs: Vec<Sp<dyn IOutput>>) -> Sp<DrmLease> {
        if outputs.is_empty() {
            return Sp::null();
        }

        if outputs[0].get_backend().type_() != BackendType::Drm {
            return Sp::null();
        }

        let backend = reinterpret_pointer_cast::<DrmBackend, _>(&outputs[0].get_backend())
            .self_
            .lock();

        for o in &outputs {
            if o.get_backend() != backend {
                backend.log(BackendLogLevel::Error, "drm lease: Mismatched backends");
                return Sp::null();
            }
        }

        let mut objects: Vec<u32> = Vec::new();

        let lease = make_shared(DrmLease::new());

        for o in &outputs {
            let drmo = reinterpret_pointer_cast::<DrmOutput, _>(o).self_.lock();
            let connector = drmo.connector.get();
            backend.log(
                BackendLogLevel::Debug,
                &format!(
                    "drm lease: output {}, connector {}",
                    drmo.output.name.get(),
                    connector.id.get()
                ),
            );

            // FIXME: do we have to alloc a crtc here?
            let crtc = connector.crtc.get();
            if !crtc.valid() {
                backend.log(
                    BackendLogLevel::Error,
                    &format!("drm lease: output {} has no crtc", drmo.output.name.get()),
                );
                return Sp::null();
            }

            backend.log(
                BackendLogLevel::Debug,
                &format!(
                    "drm lease: crtc {}, primary {}",
                    crtc.id.get(),
                    crtc.primary.pin().id.get()
                ),
            );

            objects.push(connector.id.get());
            objects.push(crtc.id.get());
            objects.push(crtc.primary.pin().id.get());
            let cursor = crtc.cursor.get();
            if cursor.valid() {
                objects.push(cursor.id.get());
            }

            lease.outputs.push(drmo.downgrade());
        }

        backend.log(BackendLogLevel::Debug, "drm lease: issuing a lease");

        let result = match borrow_fd(backend.gpu.pin().fd.get()) {
            Some(fd) => drm_mode_create_lease(fd, &objects, rustix::fs::OFlags::CLOEXEC.bits()),
            None => Err(std::io::Error::from_raw_os_error(
                rustix::io::Errno::BADF.raw_os_error(),
            )),
        };
        let lease_fd = match result {
            Ok((lease_fd, lessee_id)) => {
                lease.lessee_id.set(lessee_id);
                lease_fd.into_raw_fd()
            }
            Err(_) => {
                backend.log(BackendLogLevel::Error, "drm lease: drm rejected a lease");
                return Sp::null();
            }
        };

        for o in lease.outputs.snapshot() {
            o.pin().lease.set(lease.downgrade());
        }

        lease.lease_fd.set(lease_fd);
        lease.backend.set(backend.downgrade());

        backend.log(
            BackendLogLevel::Debug,
            &format!(
                "drm lease: lease granted with lessee id {}",
                lease.lessee_id.get()
            ),
        );

        lease
    }

    pub fn terminate(&self) {
        self.active.set(false);

        let backend = self.backend.get();
        let revoked = borrow_fd(backend.pin().gpu.pin().fd.get())
            .map(|fd| drm_mode_revoke_lease(fd, self.lessee_id.get()));
        if !matches!(revoked, Some(Ok(()))) {
            backend
                .pin()
                .log(BackendLogLevel::Error, "drm lease: Failed to revoke lease");
        }

        self.destroy();
    }

    pub(crate) fn destroy(&self) {
        self.events.destroy.emit(());
    }
}

impl DrmBackend {
    pub(crate) fn scan_leases(&self) {
        let lessees = match borrow_fd(self.gpu.pin().fd.get()).map(drm_mode_list_lessees) {
            Some(Ok(lessees)) => lessees,
            _ => {
                self.backend
                    .pin()
                    .log(BackendLogLevel::Error, "drmModeListLessees failed");
                return;
            }
        };

        for c in self.connectors.snapshot() {
            let output = c.output.get();
            if !output.valid() || !output.lease.valid() {
                continue;
            }

            let lease = output.lease.get();
            let lessee_id = lease.pin().lessee_id.get();
            let has = lessees.contains(&lessee_id);

            if has {
                continue;
            }

            self.backend.pin().log(
                BackendLogLevel::Debug,
                &format!("lessee {} gone, removing", lessee_id),
            );

            // don't terminate
            lease.pin().active.set(false);

            let l = lease.clone();

            for c2 in self.connectors.snapshot() {
                let output2 = c2.output.get();
                if !output2.valid() || output2.lease.get() != lease {
                    continue;
                }

                output2.lease.reset();
            }

            l.pin().destroy();
        }
    }
}
