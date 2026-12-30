// HyperWM (mock-drm): DRM leases as the
// uapi documents them (include/uapi/drm/drm_mode.h: DRM_IOCTL_MODE_CREATE_LEASE,
// LIST_LESSEES, GET_LEASE, REVOKE_LEASE and the kernel's lease documentation).
// No kernel code is translated.

//! Leases of the mock device.

use std::collections::BTreeSet;

use rustix::io::Errno;

use crate::inner::{Inner, Lease, Obj};

impl Inner {
    /// Validates `DRM_IOCTL_MODE_CREATE_LEASE` and records the lease; the
    /// device then opens the lessee's file. An empty object list makes the
    /// empty lease (an fd that sees no mode objects).
    pub fn create_lease(
        &mut self,
        file_index: usize,
        objects: &[u32],
        flags: u32,
    ) -> Result<u32, Errno> {
        let file = &self.files[file_index];
        if file.lessee().is_some() {
            // Lessees cannot sub-lease.
            return Err(Errno::INVAL);
        }
        let allowed = rustix::fs::OFlags::CLOEXEC.bits() | rustix::fs::OFlags::NONBLOCK.bits();
        if flags & !allowed != 0 {
            return Err(Errno::INVAL);
        }
        if objects.is_empty() && !self.config.caps.empty_lease {
            return Err(Errno::INVAL);
        }
        let mut set = BTreeSet::new();
        let (mut crtcs, mut connectors, mut planes) = (0, 0, 0);
        for id in objects {
            match self.object(*id) {
                Some(Obj::Crtc(_)) => crtcs += 1,
                Some(Obj::Connector(_)) => connectors += 1,
                Some(Obj::Plane(_)) => planes += 1,
                Some(_) => return Err(Errno::INVAL),
                None => return Err(Errno::NOENT),
            }
            if !set.insert(*id) {
                return Err(Errno::BUSY);
            }
            if self
                .leases
                .values()
                .any(|l| !l.revoked && l.objects.contains(id))
            {
                return Err(Errno::BUSY);
            }
        }
        if !objects.is_empty()
            && (crtcs == 0 || connectors == 0 || (file.universal_planes && planes == 0))
        {
            return Err(Errno::INVAL);
        }
        let lessee_id = self.next_lessee;
        self.next_lessee += 1;
        self.leases.insert(
            lessee_id,
            Lease {
                lessor: file.id,
                file: None,
                objects: set,
                revoked: false,
            },
        );
        Ok(lessee_id)
    }

    /// `DRM_IOCTL_MODE_LIST_LESSEES`: the standing lessees of this file.
    pub fn list_lessees(&self, file_index: usize) -> Vec<u32> {
        let id = self.files[file_index].id;
        self.leases
            .iter()
            .filter(|(_, l)| l.lessor == id && !l.revoked)
            .map(|(lessee, _)| *lessee)
            .collect()
    }

    /// `DRM_IOCTL_MODE_GET_LEASE`: a lessee's objects, or every mode object
    /// for the owner of the device.
    pub fn get_lease(&self, file_index: usize) -> Vec<u32> {
        let file = &self.files[file_index];
        match file.lessee() {
            Some(lessee) => match self.leases.get(&lessee) {
                Some(l) if !l.revoked => l.objects.iter().copied().collect(),
                _ => Vec::new(),
            },
            None => {
                let mut all: Vec<u32> = self
                    .crtcs
                    .iter()
                    .map(|c| c.id)
                    .chain(self.planes.iter().map(|p| p.id))
                    .chain(self.connectors.iter().map(|c| c.id))
                    .chain(self.encoders.iter().map(|e| e.id))
                    .chain(self.fbs.keys().copied())
                    .chain(self.blobs.keys().copied())
                    .chain(self.props.keys().copied())
                    .collect();
                all.sort_unstable();
                all
            }
        }
    }

    /// `DRM_IOCTL_MODE_REVOKE_LEASE`.
    pub fn revoke_lease(&mut self, file_index: usize, lessee_id: u32) -> Result<(), Errno> {
        let id = self.files[file_index].id;
        let lease = self.leases.get_mut(&lessee_id).ok_or(Errno::NOENT)?;
        if lease.lessor != id {
            return Err(Errno::ACCESS);
        }
        if lease.revoked {
            return Err(Errno::NOENT);
        }
        lease.revoked = true;
        Ok(())
    }
}
