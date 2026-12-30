// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-core; docs/PICTURE.md.
//
// The release callback is a `Box<dyn FnOnce()>` (called at most once).

use hyperwm_utils::memory::Wp;
use hyperwm_utils::os::FileDescriptor;

use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::types::buffer::CompositorBufferReference;

/// A client buffer the GPU samples until the frame's fence signals.
#[derive(Clone)]
pub struct SurfaceBufferUse {
    pub surface: Wp<WlSurfaceResource>,
    pub buffer: CompositorBufferReference,
}

/// Deduplicates (surface, buffer) pairs.
#[allow(clippy::ptr_arg)] // the vector grows
pub fn add_surface_buffer_use(
    uses: &mut Vec<SurfaceBufferUse>,
    surface: Wp<WlSurfaceResource>,
    buffer: &CompositorBufferReference,
) {
    if !uses
        .iter()
        .any(|u| u.surface == surface && u.buffer == *buffer)
    {
        uses.push(SurfaceBufferUse {
            surface,
            buffer: buffer.clone(),
        });
    }
}

/// Merges the pending uses with `uses`.
#[allow(clippy::ptr_arg)] // swaps, grows and clears the vectors
pub fn merge_surface_buffer_uses(
    pending: &mut Vec<SurfaceBufferUse>,
    uses: &mut Vec<SurfaceBufferUse>,
) {
    if pending.is_empty() {
        std::mem::swap(pending, uses);
        return;
    }

    for u in uses.iter() {
        add_surface_buffer_use(pending, u.surface.clone(), &u.buffer);
    }
    uses.clear();
}

#[allow(clippy::ptr_arg)] // drops the uses whose release points took the fence
pub fn attach_surface_buffer_release_fences(
    uses: &mut Vec<SurfaceBufferUse>,
    fd: &FileDescriptor,
) -> bool {
    for u in uses.iter() {
        if !u.buffer.valid() {
            continue;
        }
        let buffer = u.buffer.buffer();
        let base = buffer.compositor_buffer_base();
        for i in 0..base.sync_releasers.len() {
            let ok = base
                .sync_releasers
                .with(|releasers| releasers[i].add_sync_file_fd(fd));
            if !ok {
                return false; // Keep every lock until the caller synchronizes the GPU.
            }
        }
    }

    // Release points now own synchronization, even if the surface has disappeared.
    let removed: Vec<SurfaceBufferUse> = uses
        .extract_if(.., |u| {
            u.buffer.valid()
                && !u
                    .buffer
                    .buffer()
                    .compositor_buffer_base()
                    .sync_releasers
                    .is_empty()
        })
        .collect();
    drop(removed);
    true
}

/// Keeps the buffers until the fence descriptor is readable, then runs `callback`.
pub fn release_surface_buffers_on_readable(
    fd: FileDescriptor,
    uses: Vec<SurfaceBufferUse>,
    callback: Box<dyn FnOnce()>,
) {
    let mut buffers = uses;
    G_EVENT_LOOP_MANAGER.pin().do_on_readable(fd, move || {
        buffers.clear();
        callback();
    });
}
