//! The DRM/KMS backend.
//!
//! The backend is split by owner (docs/FOUNDATION.md): the shared types are
//! in [`drm`]; device discovery, resources, connectors, planes and outputs in
//! [`drm_backend`], [`drm_plane`], [`drm_connector`] and [`drm_output`];
//! commits and page flips in [`drm_commit`] and [`drm_output_commit`];
//! KMS framebuffers, leases, multi-GPU and colour state in [`drm_fb`],
//! [`drm_lease`], [`drm_mgpu`] and [`drm_color`].

#[allow(clippy::module_inception)]
pub mod drm;

pub mod async_commit;
pub mod commit_thread;
pub mod drm_backend;
pub mod drm_color;
pub mod drm_commit;
pub mod drm_connector;
pub mod drm_fb;
pub mod drm_lease;
pub mod drm_mgpu;
pub mod drm_output;
pub mod drm_output_commit;
pub mod drm_plane;
pub mod impl_;
pub mod math;
pub mod props;
pub mod renderer;

pub use drm::*;
