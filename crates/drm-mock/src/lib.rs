// HyperWM: an in-process simulated
// DRM/KMS device for tests (batch B4). It emulates the documented behaviour
// of the kernel's DRM uapi (include/uapi/drm, MIT; see
// LICENSES/linux-drm-uapi-MIT.txt) at the ioctl level; no kernel code is
// translated.

//! An in-process simulated DRM/KMS device for HyperWM tests.
//!
//! [`MockDrm`] is the kernel side of one DRM device. Every [`MockDrm::open_primary`]
//! or [`MockDrm::open_render`] is one open file: one end of a Unix
//! `SOCK_SEQPACKET` pair registered with [`hyperwm_drm::drm_hook_register`], so
//! every hyperwm-drm call on it (ioctls, `drm_mmap`, device lookups) is served
//! in-process, and the socket becomes readable when DRM events (page flips,
//! vblanks, sequence events) are written for that file, one whole event per
//! read. Events are written only by [`MockDrm::complete_page_flips`], never by
//! a background thread, so tests are deterministic. Tests never open
//! `/dev/dri`, never become DRM master of a real device and never touch real
//! hardware.
//!
//! What the device models, after the uapi documentation:
//!
//! - mode objects (CRTCs, planes, encoders, connectors) with their properties,
//!   property blobs, framebuffers with modifiers, GEM handles per open file,
//!   memfd-backed dumb buffers and PRIME import/export;
//! - atomic commits (`TEST_ONLY` never changes state; `ALLOW_MODESET` is
//!   required when `MODE_ID`, `ACTIVE`, the routing of connectors, `max bpc` or
//!   `Colorspace` change; `EBUSY` for a non-blocking commit while a flip is
//!   pending; out-fences signal and flip events are delivered at the next
//!   vblank), the legacy `SETCRTC`, `PAGE_FLIP`, `SETPLANE`, cursor, gamma and
//!   property requests as atomic drivers implement them;
//! - DRM master, authentication, render nodes, leases (lessees see only their
//!   objects);
//! - syncobjs (binary and timeline) and sync_file fds, shared by every mock
//!   device of the process ([`MockFence`] makes fences a test controls).
//!
//! Next to the device: [`fixture`] writes the sysfs and `/dev` trees that
//! describe mock devices (for hypertk-uevent and hyperwm-drm's device
//! lookups), [`seat`] is a fake libseat backend that opens mock nodes and
//! other test fds, and [`edid`] builds EDIDs from the specification.
//!
//! The contract with the backend's tests is fixed in docs/FOUNDATION.md
//! ("Mock DRM device").

pub mod config;
pub mod device;
pub mod edid;
pub mod fixture;
pub mod formats;
pub mod seat;
pub mod state;

mod buffers;
mod commit;
mod inner;
mod ioctl;
mod lease;
mod props;
mod sync;
mod user;

pub use config::{
    MockCaps, MockConnectorConfig, MockDrmConfig, MockPlaneConfig, MockPlaneType, cvt_rb_mode,
    mode_refresh_mhz,
};
pub use device::MockDrm;
pub use edid::EdidSpec;
pub use fixture::{MockBus, MockFixture};
pub use seat::FakeSeat;
pub use state::{
    MockBlobState, MockBufferState, MockCommitKind, MockCommitRecord, MockConnectorState,
    MockCrtcState, MockCursorState, MockEncoderState, MockFbState, MockFileState, MockLeaseState,
    MockNode, MockPlaneState, MockPropValue, MockState, MockSyncobjState,
};
pub use sync::MockFence;
