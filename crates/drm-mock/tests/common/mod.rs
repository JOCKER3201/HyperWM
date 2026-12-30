// HyperWM test helper (mock-drm): shared setup of
// the mock device tests.

#![allow(dead_code)]

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::Arc;

use hyperwm_drm::*;
use hyperwm_drm_mock::{MockDrm, MockDrmConfig};

/// The errno of an io::Error.
pub fn errno(e: std::io::Error) -> i32 {
    e.raw_os_error().unwrap_or(0)
}

/// Asserts that `result` failed with `expected`.
#[track_caller]
pub fn assert_errno<T: std::fmt::Debug>(result: std::io::Result<T>, expected: rustix::io::Errno) {
    match result {
        Ok(v) => panic!("expected {expected:?}, got Ok({v:?})"),
        Err(e) => assert_eq!(
            e.raw_os_error(),
            Some(expected.raw_os_error()),
            "expected {expected:?}, got {e}"
        ),
    }
}

/// A device and its master fd with the atomic and universal planes caps.
pub struct Gpu {
    pub drm: Arc<MockDrm>,
    pub fd: OwnedFd,
}

impl Gpu {
    pub fn new(config: MockDrmConfig) -> Gpu {
        let drm = MockDrm::new(config);
        let fd = drm.open_primary().unwrap();
        drm_set_client_cap(&fd, DRM_CLIENT_CAP_ATOMIC, 1).unwrap();
        Gpu { drm, fd }
    }

    pub fn single() -> Gpu {
        Gpu::new(MockDrmConfig::single_output())
    }

    pub fn dual() -> Gpu {
        Gpu::new(MockDrmConfig::dual_output())
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    pub fn resources(&self) -> DrmModeRes {
        drm_mode_get_resources(&self.fd).unwrap()
    }

    pub fn crtc(&self, index: usize) -> u32 {
        self.resources().crtcs[index]
    }

    pub fn connector(&self, index: usize) -> u32 {
        self.resources().connectors[index]
    }

    /// The id of property `name` on `object`.
    pub fn prop(&self, object: u32, name: &str) -> u32 {
        let props = drm_mode_object_get_properties(&self.fd, object, DRM_MODE_OBJECT_ANY).unwrap();
        for id in props.props {
            if drm_mode_get_property(&self.fd, id).unwrap().name == name {
                return id;
            }
        }
        panic!("object {object} has no property {name}");
    }

    /// The current value of property `name` on `object`.
    pub fn value(&self, object: u32, name: &str) -> u64 {
        let props = drm_mode_object_get_properties(&self.fd, object, DRM_MODE_OBJECT_ANY).unwrap();
        for (id, value) in props.props.iter().zip(&props.prop_values) {
            if drm_mode_get_property(&self.fd, *id).unwrap().name == name {
                return *value;
            }
        }
        panic!("object {object} has no property {name}");
    }

    /// The planes of type `type_` (DRM_PLANE_TYPE_*) that can drive CRTC `index`.
    pub fn planes(&self, type_: u64, crtc_index: usize) -> Vec<u32> {
        drm_mode_get_plane_resources(&self.fd)
            .unwrap()
            .planes
            .into_iter()
            .filter(|p| {
                let plane = drm_mode_get_plane(&self.fd, *p).unwrap();
                plane.possible_crtcs & (1 << crtc_index) != 0 && self.value(*p, "type") == type_
            })
            .collect()
    }

    pub fn primary(&self, crtc_index: usize) -> u32 {
        self.planes(DRM_PLANE_TYPE_PRIMARY, crtc_index)[0]
    }

    pub fn cursor(&self, crtc_index: usize) -> u32 {
        self.planes(DRM_PLANE_TYPE_CURSOR, crtc_index)[0]
    }

    /// A dumb buffer and an XRGB8888 framebuffer on it.
    pub fn dumb_fb(&self, width: u32, height: u32) -> (u32, DrmDumbBuffer) {
        self.dumb_fb_format(width, height, DRM_FORMAT_XRGB8888)
    }

    pub fn dumb_fb_format(&self, width: u32, height: u32, format: u32) -> (u32, DrmDumbBuffer) {
        let dumb = drm_mode_create_dumb_buffer(&self.fd, width, height, 32, 0).unwrap();
        let fb = drm_mode_add_fb2(
            &self.fd,
            width,
            height,
            format,
            &[dumb.handle, 0, 0, 0],
            &[dumb.pitch, 0, 0, 0],
            &[0; 4],
            0,
        )
        .unwrap();
        (fb, dumb)
    }

    /// A MODE_ID blob for connector `index`'s first mode.
    pub fn mode_blob(&self, connector_index: usize) -> (u32, DrmModeModeInfo) {
        let conn = drm_mode_get_connector(&self.fd, self.connector(connector_index)).unwrap();
        let mode = conn.modes[0];
        (
            drm_mode_create_property_blob(&self.fd, struct_bytes(&mode)).unwrap(),
            mode,
        )
    }

    /// The properties of a full modeset of connector `ci` on CRTC `crtc_index`
    /// showing a new framebuffer.
    pub fn modeset_req(
        &self,
        connector_index: usize,
        crtc_index: usize,
    ) -> (DrmModeAtomicReq, u32) {
        let (blob, mode) = self.mode_blob(connector_index);
        let (fb, _) = self.dumb_fb(mode.hdisplay as u32, mode.vdisplay as u32);
        let crtc = self.crtc(crtc_index);
        let conn = self.connector(connector_index);
        let plane = self.primary(crtc_index);
        let mut req = drm_mode_atomic_alloc();
        let mut add = |obj: u32, name: &str, value: u64| {
            drm_mode_atomic_add_property(&mut req, obj, self.prop(obj, name), value).unwrap();
        };
        add(crtc, "MODE_ID", blob as u64);
        add(crtc, "ACTIVE", 1);
        add(conn, "CRTC_ID", crtc as u64);
        add(plane, "FB_ID", fb as u64);
        add(plane, "CRTC_ID", crtc as u64);
        add(plane, "SRC_X", 0);
        add(plane, "SRC_Y", 0);
        add(plane, "SRC_W", (mode.hdisplay as u64) << 16);
        add(plane, "SRC_H", (mode.vdisplay as u64) << 16);
        add(plane, "CRTC_X", 0);
        add(plane, "CRTC_Y", 0);
        add(plane, "CRTC_W", mode.hdisplay as u64);
        add(plane, "CRTC_H", mode.vdisplay as u64);
        (req, fb)
    }

    /// Performs the modeset of `modeset_req` (blocking, ALLOW_MODESET).
    pub fn modeset(&self, connector_index: usize, crtc_index: usize) -> u32 {
        let (req, fb) = self.modeset_req(connector_index, crtc_index);
        drm_mode_atomic_commit(&self.fd, &req, DRM_MODE_ATOMIC_ALLOW_MODESET, 0).unwrap();
        fb
    }

    /// A one-property atomic request.
    pub fn one(&self, obj: u32, name: &str, value: u64) -> DrmModeAtomicReq {
        let mut req = drm_mode_atomic_alloc();
        drm_mode_atomic_add_property(&mut req, obj, self.prop(obj, name), value).unwrap();
        req
    }
}

/// Reads the pending messages of `fd` (one `read` each, with libdrm's
/// 1024-byte buffer).
pub fn read_messages(fd: impl AsFd) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let mut pfd = [rustix::event::PollFd::new(
            &fd,
            rustix::event::PollFlags::IN,
        )];
        let zero = rustix::time::Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        if rustix::event::poll(&mut pfd, Some(&zero)).unwrap() == 0 {
            return out;
        }
        let mut buf = [0u8; 1024];
        let n = rustix::io::read(&fd, &mut buf).unwrap();
        out.push(buf[..n].to_vec());
    }
}

/// Reads the pending DRM events of `fd`, split at their headers; every read
/// must hold whole events.
pub fn read_events(fd: impl AsFd) -> Vec<Vec<u8>> {
    let mut events = Vec::new();
    for message in read_messages(fd) {
        let mut at = 0;
        while at < message.len() {
            assert!(message.len() - at >= 8, "a partial event header");
            let length = u32::from_ne_bytes(message[at + 4..at + 8].try_into().unwrap()) as usize;
            assert!(
                length >= 8 && at + length <= message.len(),
                "an event split across reads"
            );
            events.push(message[at..at + length].to_vec());
            at += length;
        }
    }
    events
}

/// Decodes a `DrmEventVblank`.
pub fn vblank_event(bytes: &[u8]) -> DrmEventVblank {
    assert_eq!(bytes.len(), std::mem::size_of::<DrmEventVblank>());
    // SAFETY: the length matches and the structure is plain integers.
    unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast()) }
}

/// Whether `fd` polls readable.
pub fn readable(fd: impl AsFd) -> bool {
    let mut pfd = [rustix::event::PollFd::new(
        &fd,
        rustix::event::PollFlags::IN,
    )];
    let zero = rustix::time::Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    rustix::event::poll(&mut pfd, Some(&zero)).unwrap() > 0
}

/// The test's temporary directory.
pub fn tmp() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("drm-mock")
}
