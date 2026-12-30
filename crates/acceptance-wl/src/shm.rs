// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Shared-memory buffers.

use std::cell::Cell;
use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;
use std::rc::Rc;

use rustix::fs::{MemfdFlags, memfd_create};

use crate::Sp;
use crate::client::wayland::{CcWlBuffer, CcWlShm, CcWlShmPool, WlShmFormat};

/// A `wl_buffer` backed by a memfd, filled with one ARGB colour.
pub struct ShmBuffer {
    buffer: Sp<CcWlBuffer>,
    file: File,
    width: i32,
    height: i32,
    released: Rc<Cell<bool>>,
}

impl ShmBuffer {
    /// Creates a `width` x `height` ARGB8888 buffer filled with `argb`
    /// (`0xAARRGGBB`). The pool is destroyed right away; the buffer keeps the
    /// memory alive on the compositor's side.
    pub fn new(shm: &CcWlShm, width: i32, height: i32, argb: u32) -> io::Result<ShmBuffer> {
        if width <= 0 || height <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid buffer size {width}x{height}"),
            ));
        }
        let stride = width.checked_mul(4).ok_or_else(too_large)?;
        let size = stride.checked_mul(height).ok_or_else(too_large)?;
        let fd =
            memfd_create("hyperwm-test-buffer", MemfdFlags::CLOEXEC).map_err(io::Error::from)?;
        let file = File::from(fd);
        file.set_len(size as u64)?;
        let pool_proxy = shm.send_create_pool(file.as_fd(), size).ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "wl_shm.create_pool failed")
        })?;
        let pool = CcWlShmPool::new(pool_proxy);
        let buffer_proxy = pool
            .send_create_buffer(0, width, height, stride, WlShmFormat::ARGB8888)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "wl_shm_pool.create_buffer failed",
                )
            })?;
        pool.send_destroy();
        let buffer = CcWlBuffer::new(buffer_proxy);
        let released = Rc::new(Cell::new(false));
        let flag = released.clone();
        buffer.set_release(move |_| flag.set(true));
        let this = ShmBuffer {
            buffer,
            file,
            width,
            height,
            released,
        };
        this.fill(argb)?;
        Ok(this)
    }

    /// Rewrites every pixel with `argb`.
    pub fn fill(&self, argb: u32) -> io::Result<()> {
        let row: Vec<u8> = (0..self.width).flat_map(|_| argb.to_le_bytes()).collect();
        for y in 0..self.height {
            self.file.write_all_at(&row, y as u64 * row.len() as u64)?;
        }
        Ok(())
    }

    /// The `wl_buffer`, for `wl_surface.attach`.
    pub fn buffer(&self) -> &CcWlBuffer {
        &self.buffer
    }

    /// Width in pixels.
    pub fn width(&self) -> i32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> i32 {
        self.height
    }

    /// Whether the compositor sent `wl_buffer.release` since the buffer was
    /// created or last marked in use.
    pub fn is_released(&self) -> bool {
        self.released.get()
    }

    /// Forgets a previous release; call when attaching the buffer again.
    pub fn mark_in_use(&self) {
        self.released.set(false);
    }
}

fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "buffer too large")
}
