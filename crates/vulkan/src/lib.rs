// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM: crate root of the Vulkan core. It replaces the EGL/GLES parts of the
// backend and of the colour code and is the base of the Vulkan renderer. The
// colour-management helpers are derived from shader includes under
// BSD-3-Clause.

//! Vulkan core for HyperWM: loader, instance and device selection by DRM
//! node, queues, memory, pipeline cache, formats, dmabuf import and export,
//! explicit and implicit synchronisation, textures and framebuffers, and the
//! colour-management shader helpers.
//!
//! The Vulkan loader (`libvulkan.so.1`) is opened at run time through ash's
//! `loaded` feature ([`loader`]); nothing links against it, so the crate
//! builds and runs on musl and glibc alike, with whatever driver userspace
//! the system provides. [`static_tls`] reserves static TLS for drivers loaded
//! with initial-exec TLS (the proprietary NVIDIA driver).
//!
//! Vulkan 1.3 is required (dynamic rendering, synchronization2, timeline
//! semaphores). [`Context`] is `Send + Sync`. A shell running in the
//! compositor's process uses the compositor's device through a clone of its
//! context ([`Context::find`]) or, failing that, adopts the device without
//! owning it ([`Context::adopt`]).
//!
//! The public interface and which unit owns which module are fixed in
//! docs/FOUNDATION.md.

#![deny(unsafe_op_in_unsafe_fn)]

// vulkan-core
pub mod command;
pub mod context;
pub mod drm_node;
pub mod error;
pub mod format;
pub mod image;
pub mod loader;
pub mod memory;
pub mod pipeline_cache;
pub mod shaders;
pub mod static_tls;
pub mod testing;

// vulkan-interop
pub mod cm;
pub mod dmabuf;
pub mod framebuffer;
pub mod implicit_sync;
pub mod sync;
pub mod syncobj;
pub mod texture;

// render-vulkan (fleet Picture and tools): the renderer's layer
pub mod barrier;
pub mod pipeline;
pub mod transfer;

pub use ash;
pub use ash::vk;
pub use command::CommandPool;
pub use context::{Context, ContextOptions, DeviceInfo, Extensions, ExternalDevice, Queue};
pub use dmabuf::{Dmabuf, DmabufImport, DmabufPlane, ModifierProperties};
pub use drm_node::DrmNode;
pub use error::{Error, Result};
pub use framebuffer::Framebuffer;
pub use image::{Buffer, Image, ImageDesc};
pub use implicit_sync::DmabufAccess;
pub use memory::MemoryStats;
pub use sync::{BinarySemaphore, Fence, TimelineSemaphore};
pub use syncobj::{DrmSyncobjTimeline, SyncobjSupport};
pub use texture::Texture;
