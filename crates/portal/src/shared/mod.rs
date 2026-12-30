// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// dmabuf_allocator and stream_backend are the dmabuf allocation and the calls into PipeWire, behind traits (hyperwm-vulkan and hyperwm-pipewire-stream implement them; the tests fake them).

pub mod dmabuf_allocator;
pub mod image_copy_capture;
pub mod screencopy_shared;
pub mod session;
pub mod stream_backend;
pub mod toplevel_manager;
pub mod toplevel_mapping_manager;
pub mod workspace_tracker;
