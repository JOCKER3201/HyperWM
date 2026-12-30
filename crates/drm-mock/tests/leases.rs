//! DRM leases on the mock device: the empty lease the backend takes
//! when it reopens a DRM node, leases restricting the lessee's view, listing, revoking
//! and closing (DRM_IOCTL_MODE_CREATE_LEASE, LIST_LESSEES, GET_LEASE,
//! REVOKE_LEASE).

mod common;

use std::os::fd::AsFd;

use common::*;
use hyperwm_drm::*;
use hyperwm_drm_mock::*;
use rustix::io::Errno;

#[test]
fn the_empty_lease_is_an_fd_without_mode_objects() {
    let gpu = Gpu::single();
    let (fd, lessee) = drm_mode_create_lease(gpu.fd(), &[], DRM_CLOEXEC).unwrap();
    assert_eq!(lessee, 1);
    let res = drm_mode_get_resources(&fd).unwrap();
    assert!(res.crtcs.is_empty() && res.connectors.is_empty());
    assert!(drm_mode_get_lease(&fd).unwrap().is_empty());
    // It is its own master: buffers and framebuffers work, mode objects do not.
    assert!(drm_is_master(&fd));
    let dumb = drm_mode_create_dumb_buffer(&fd, 16, 16, 32, 0).unwrap();
    let prime = drm_prime_handle_to_fd(&fd, dumb.handle, DRM_CLOEXEC).unwrap();
    assert_eq!(drm_prime_fd_to_handle(gpu.fd(), &prime).unwrap(), 1);
    assert_errno(drm_mode_get_crtc(&fd, gpu.crtc(0)), Errno::NOENT);
    // The lease fd describes the primary node.
    assert_eq!(drm_fd_rdev(&fd).unwrap(), gpu.drm.primary_rdev());
    assert_eq!(drm_mode_list_lessees(gpu.fd()).unwrap(), vec![lessee]);
    let state = gpu.drm.snapshot();
    assert_eq!(state.leases.len(), 1);
    assert_eq!(state.files[1].node, MockNode::Lease(lessee));

    // Kernels without empty leases refuse them with EINVAL.
    let mut config = MockDrmConfig::single_output();
    config.caps.empty_lease = false;
    let old = Gpu::new(config);
    assert_errno(
        drm_mode_create_lease(old.fd(), &[], DRM_CLOEXEC),
        Errno::INVAL,
    );
    drm_mode_create_lease(
        old.fd(),
        &[old.crtc(0), old.connector(0), old.primary(0)],
        DRM_CLOEXEC,
    )
    .unwrap();
}

#[test]
fn a_lease_restricts_the_lessee_to_its_objects() {
    let gpu = Gpu::dual();
    let crtc1 = gpu.crtc(1);
    let conn1 = gpu.connector(1);
    let primary1 = gpu.primary(1);
    let (fd, lessee) =
        drm_mode_create_lease(gpu.fd(), &[crtc1, conn1, primary1], DRM_CLOEXEC).unwrap();
    let res = drm_mode_get_resources(&fd).unwrap();
    assert_eq!(res.crtcs, vec![crtc1]);
    assert_eq!(res.connectors, vec![conn1]);
    let mut leased = drm_mode_get_lease(&fd).unwrap();
    leased.sort_unstable();
    let mut expected = vec![crtc1, conn1, primary1];
    expected.sort_unstable();
    assert_eq!(leased, expected);
    // Masks are renumbered to the lessee's CRTCs.
    drm_set_client_cap(&fd, DRM_CLIENT_CAP_ATOMIC, 1).unwrap();
    let planes = drm_mode_get_plane_resources(&fd).unwrap().planes;
    assert_eq!(planes, vec![primary1]);
    assert_eq!(
        drm_mode_get_plane(&fd, primary1).unwrap().possible_crtcs,
        0b1
    );
    let encoder = drm_mode_get_connector(&fd, conn1).unwrap().encoders[0];
    assert_eq!(
        drm_mode_get_encoder(&fd, encoder).unwrap().possible_crtcs,
        0b1
    );
    assert_errno(drm_mode_get_connector(&fd, gpu.connector(0)), Errno::NOENT);
    assert_errno(
        drm_mode_object_get_properties(&fd, gpu.crtc(0), DRM_MODE_OBJECT_CRTC),
        Errno::NOENT,
    );

    // The lessee modesets its output.
    let lessee_gpu = Gpu {
        drm: gpu.drm.clone(),
        fd,
    };
    lessee_gpu.modeset(0, 0);
    assert!(gpu.drm.snapshot().crtcs[1].active);
    // It cannot reach other objects, nor sub-lease.
    let other_crtc = gpu.crtc(0);
    let req = {
        let mut r = drm_mode_atomic_alloc();
        drm_mode_atomic_add_property(&mut r, other_crtc, gpu.prop(other_crtc, "ACTIVE"), 0)
            .unwrap();
        r
    };
    assert_errno(
        drm_mode_atomic_commit(lessee_gpu.fd(), &req, DRM_MODE_ATOMIC_ALLOW_MODESET, 0),
        Errno::NOENT,
    );
    assert_errno(
        drm_mode_create_lease(lessee_gpu.fd(), &[], DRM_CLOEXEC),
        Errno::INVAL,
    );
    // The owner still sees every object.
    let all = drm_mode_get_lease(gpu.fd()).unwrap();
    assert!(all.contains(&gpu.crtc(0)) && all.contains(&crtc1));
    assert_eq!(drm_mode_list_lessees(gpu.fd()).unwrap(), vec![lessee]);
}

#[test]
fn lease_creation_rules() {
    let gpu = Gpu::dual();
    let crtc1 = gpu.crtc(1);
    let conn1 = gpu.connector(1);
    let primary1 = gpu.primary(1);
    // A lease needs a CRTC, a connector and (with universal planes) a plane.
    assert_errno(
        drm_mode_create_lease(gpu.fd(), &[crtc1], DRM_CLOEXEC),
        Errno::INVAL,
    );
    assert_errno(
        drm_mode_create_lease(gpu.fd(), &[crtc1, conn1], DRM_CLOEXEC),
        Errno::INVAL,
    );
    // Objects that are not leasable or do not exist; duplicates.
    let encoder = gpu.resources().encoders[1];
    assert_errno(
        drm_mode_create_lease(gpu.fd(), &[crtc1, conn1, primary1, encoder], DRM_CLOEXEC),
        Errno::INVAL,
    );
    assert_errno(
        drm_mode_create_lease(gpu.fd(), &[crtc1, conn1, 0xdead], DRM_CLOEXEC),
        Errno::NOENT,
    );
    assert_errno(
        drm_mode_create_lease(gpu.fd(), &[crtc1, crtc1, conn1, primary1], DRM_CLOEXEC),
        Errno::BUSY,
    );
    // Flags other than O_CLOEXEC and O_NONBLOCK.
    assert_errno(drm_mode_create_lease(gpu.fd(), &[], DRM_RDWR), Errno::INVAL);
    let (_fd, _) = drm_mode_create_lease(gpu.fd(), &[crtc1, conn1, primary1], DRM_CLOEXEC).unwrap();
    // An object is leased once.
    assert_errno(
        drm_mode_create_lease(gpu.fd(), &[crtc1, conn1, primary1], DRM_CLOEXEC),
        Errno::BUSY,
    );
    // Only the master leases.
    let client = gpu.drm.open_primary().unwrap();
    assert_errno(
        drm_mode_create_lease(&client, &[], DRM_CLOEXEC),
        Errno::ACCESS,
    );
    assert_errno(drm_mode_list_lessees(&client), Errno::ACCESS);
}

#[test]
fn revoking_and_closing_end_a_lease() {
    let gpu = Gpu::dual();
    let objects = [gpu.crtc(1), gpu.connector(1), gpu.primary(1)];
    let (fd, lessee) = drm_mode_create_lease(gpu.fd(), &objects, DRM_CLOEXEC).unwrap();
    drm_mode_revoke_lease(gpu.fd(), lessee).unwrap();
    assert!(drm_mode_get_lease(&fd).unwrap().is_empty());
    assert!(drm_mode_get_resources(&fd).unwrap().crtcs.is_empty());
    assert!(!drm_is_master(&fd));
    assert!(drm_mode_list_lessees(gpu.fd()).unwrap().is_empty());
    assert_errno(drm_mode_revoke_lease(gpu.fd(), lessee), Errno::NOENT);
    assert_errno(drm_mode_revoke_lease(gpu.fd(), 77), Errno::NOENT);
    // The objects can be leased again.
    let (fd2, lessee2) = drm_mode_create_lease(gpu.fd(), &objects, DRM_CLOEXEC).unwrap();
    assert_ne!(lessee2, lessee);
    // Closing the lessee ends its lease.
    drop(fd2);
    assert!(drm_mode_list_lessees(gpu.fd()).unwrap().is_empty());
    let (_fd3, _) = drm_mode_create_lease(gpu.fd(), &objects, DRM_CLOEXEC).unwrap();
    drop(fd);
    // The lessee loses its master with its lessor's.
    let (fd4, _) = drm_mode_create_lease(gpu.fd(), &[], DRM_CLOEXEC).unwrap();
    assert!(drm_is_master(fd4.as_fd()));
    gpu.drm.set_master_revoked(true);
    assert!(!drm_is_master(fd4.as_fd()));
    gpu.drm.set_master_revoked(false);
    assert!(drm_is_master(fd4.as_fd()));
}

#[test]
fn closing_the_lessor_revokes_its_leases() {
    let gpu = Gpu::single();
    let (fd, _) = drm_mode_create_lease(
        gpu.fd(),
        &[gpu.crtc(0), gpu.connector(0), gpu.primary(0)],
        DRM_CLOEXEC,
    )
    .unwrap();
    drop(gpu.fd);
    assert!(drm_mode_get_lease(&fd).unwrap().is_empty());
    assert!(gpu.drm.snapshot().leases.iter().all(|l| l.revoked));
}
