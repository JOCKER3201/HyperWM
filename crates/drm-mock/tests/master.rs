//! DRM master, authentication and render nodes on the mock device
//! (DRM_IOCTL_SET_MASTER, DROP_MASTER, GET_MAGIC, AUTH_MAGIC).

mod common;

use common::*;
use hyperwm_drm::*;
use hyperwm_drm_mock::*;
use rustix::io::Errno;

#[test]
fn the_first_opener_is_master() {
    let drm = MockDrm::new(MockDrmConfig::single_output());
    let first = drm.open_primary().unwrap();
    let second = drm.open_primary().unwrap();
    assert!(drm_is_master(&first));
    assert!(!drm_is_master(&second));
    // Master-only requests fail with EACCES for the others.
    let crtc = drm_mode_get_resources(&second).unwrap().crtcs[0];
    assert_errno(
        drm_mode_set_crtc(&second, crtc, 0, 0, 0, &[], None),
        Errno::ACCESS,
    );
    drm_mode_set_crtc(&first, crtc, 0, 0, 0, &[], None).unwrap();
    // Only one master at a time; dropping hands it over.
    assert_errno(drm_set_master(&second), Errno::BUSY);
    assert_errno(drm_drop_master(&second), Errno::INVAL);
    drm_drop_master(&first).unwrap();
    assert!(!drm_is_master(&first));
    drm_set_master(&second).unwrap();
    assert!(drm_is_master(&second));
    drm_set_master(&second).unwrap();
    let state = drm.snapshot();
    assert_eq!(state.master, Some(state.files[1].id));
    assert!(state.files[1].master && !state.files[0].master);
}

#[test]
fn closing_the_master_frees_master_for_the_next_opener() {
    let drm = MockDrm::new(MockDrmConfig::single_output());
    let first = drm.open_primary().unwrap();
    drop(first);
    let second = drm.open_primary().unwrap();
    assert!(drm_is_master(&second));
}

#[test]
fn authentication_by_magic() {
    let drm = MockDrm::new(MockDrmConfig::single_output());
    let master = drm.open_primary().unwrap();
    let client = drm.open_primary().unwrap();
    let magic = drm_get_magic(&client).unwrap();
    assert_ne!(magic, 0);
    assert_eq!(drm_get_magic(&client).unwrap(), magic);
    assert_ne!(drm_get_magic(&master).unwrap(), magic);
    // Only the master authenticates, and only known magics.
    assert_errno(drm_auth_magic(&client, magic), Errno::ACCESS);
    assert_errno(drm_auth_magic(&master, 0xdead), Errno::INVAL);
    assert!(!drm.snapshot().files[1].authenticated);
    drm_auth_magic(&master, magic).unwrap();
    assert!(drm.snapshot().files[1].authenticated);
}

#[test]
fn render_nodes_allow_only_render_requests() {
    let drm = MockDrm::new(MockDrmConfig::single_output());
    let render = drm.open_render().unwrap();
    assert_eq!(drm_get_version(&render).unwrap().name, "i915");
    assert_eq!(
        drm_get_cap(&render, DRM_CAP_PRIME).unwrap(),
        DRM_PRIME_CAP_IMPORT | DRM_PRIME_CAP_EXPORT
    );
    assert!(!drm_is_master(&render));
    assert_errno(drm_set_master(&render), Errno::ACCESS);
    assert_errno(drm_get_magic(&render), Errno::ACCESS);
    assert_errno(
        drm_set_client_cap(&render, DRM_CLIENT_CAP_ATOMIC, 1),
        Errno::ACCESS,
    );
    assert_errno(drm_mode_get_resources(&render), Errno::ACCESS);
    drm_syncobj_create(&render, 0).unwrap();
    // A render node does not become master.
    let primary = drm.open_primary().unwrap();
    assert!(drm_is_master(&primary));

    let mut config = MockDrmConfig::single_output();
    config.render_minor = None;
    let drm = MockDrm::new(config);
    assert_errno(drm.open_render(), Errno::NODEV);
}

#[test]
fn revoking_master_blocks_commits_until_restored() {
    let gpu = Gpu::single();
    gpu.modeset(0, 0);
    gpu.drm.set_master_revoked(true);
    let state = gpu.drm.snapshot();
    assert!(state.master_revoked);
    assert_eq!(state.master, None);
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    let req = gpu.one(gpu.primary(0), "FB_ID", fb as u64);
    assert_errno(drm_mode_atomic_commit(gpu.fd(), &req, 0, 0), Errno::ACCESS);
    assert!(!drm_is_master(gpu.fd()));
    // Queries still work.
    drm_mode_get_resources(gpu.fd()).unwrap();
    gpu.drm.set_master_revoked(false);
    assert!(drm_is_master(gpu.fd()));
    drm_mode_atomic_commit(gpu.fd(), &req, 0, 0).unwrap();
    // A file that took master while it was revoked keeps it.
    gpu.drm.set_master_revoked(true);
    let other = gpu.drm.open_primary().unwrap();
    assert!(drm_is_master(&other));
    gpu.drm.set_master_revoked(false);
    assert!(drm_is_master(&other));
    assert!(!drm_is_master(gpu.fd()));
}
