// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario client for the toplevel export protocol
//! (`hyperwm_toplevel_export_manager_v1`): captures one frame of the window
//! whose application id is given on the command line.
//!
//! Usage: `hyperwm-test-toplevel-capture <app-id>`. The window is found
//! through `zwlr_foreign_toplevel_manager_v1`, then captured with
//! `capture_toplevel_with_wlr_toplevel_handle` into a shared-memory buffer
//! of the size and format the compositor announces.
//!
//! Standard output:
//!
//! * `target <app-id>` once the window was found;
//! * `frame <format> <width> <height> <stride>` for the announced buffer
//!   (`format` is the numeric `wl_shm` format);
//! * `ready` when the compositor copied the frame, followed by
//!   `pixel <0xAARRGGBB>` with the centre pixel of the frame (only for the
//!   formats ARGB8888 and XRGB8888, little-endian words);
//! * `failed` when the compositor answered `failed`.
//!
//! Exit status: 0 when a frame was received, 1 otherwise (the reason is on
//! standard error). The whole capture has a deadline of five seconds.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_acceptance_client_suites_c::clientkit::connect;
use hyperwm_acceptance_wl::client::hyperwm_toplevel_export_v1::{
    CcHyperwmToplevelExportFrameV1, CcHyperwmToplevelExportManagerV1,
};
use hyperwm_acceptance_wl::client::wayland::{CcWlBuffer, CcWlShm, CcWlShmPool, WlShmFormat};
use hyperwm_acceptance_wl::client::wlr_foreign_toplevel_management_unstable_v1::{
    CcZwlrForeignToplevelHandleV1, CcZwlrForeignToplevelManagerV1,
};
use hyperwm_acceptance_wl::{Sp, Wl, bind, emit};
use rustix::fs::{MemfdFlags, ftruncate, memfd_create};

const NAME: &str = "hyperwm-test-toplevel-capture";
const DEADLINE: Duration = Duration::from_secs(5);

/// A foreign toplevel handle and what the compositor said about it.
struct Handle {
    resource: Sp<CcZwlrForeignToplevelHandleV1>,
    app_id: RefCell<String>,
}

/// Collects the announced toplevels and picks the one with the wanted id.
fn find_target(wl: &Wl, app_id: &str) -> Result<Sp<CcZwlrForeignToplevelHandleV1>, String> {
    let manager = bind!(wl, CcZwlrForeignToplevelManagerV1, 3)
        .ok_or("the compositor does not announce zwlr_foreign_toplevel_manager_v1")?;
    let handles: Rc<RefCell<Vec<Rc<Handle>>>> = Rc::default();
    let target: Rc<RefCell<Option<Sp<CcZwlrForeignToplevelHandleV1>>>> = Rc::default();
    let wanted = app_id.to_owned();
    let (list, found) = (handles.clone(), target.clone());
    manager.set_toplevel(move |_, proxy| {
        let handle = Rc::new(Handle {
            resource: CcZwlrForeignToplevelHandleV1::new(proxy.clone()),
            app_id: RefCell::new(String::new()),
        });
        let current = Rc::downgrade(&handle);
        handle.resource.set_app_id(move |_, id| {
            if let Some(handle) = current.upgrade() {
                *handle.app_id.borrow_mut() = id.to_owned();
            }
        });
        let current = Rc::downgrade(&handle);
        let (done_found, wanted) = (found.clone(), wanted.clone());
        handle.resource.set_done(move |_| {
            if let Some(handle) = current.upgrade()
                && *handle.app_id.borrow() == wanted
            {
                *done_found.borrow_mut() = Some(handle.resource.clone());
            }
        });
        let current = Rc::downgrade(&handle);
        let found = found.clone();
        handle.resource.set_closed(move |_| {
            if let Some(handle) = current.upgrade() {
                let mut target = found.borrow_mut();
                if target
                    .as_ref()
                    .is_some_and(|t| t.addr() == handle.resource.addr())
                {
                    *target = None;
                }
            }
        });
        list.borrow_mut().push(handle);
    });
    manager.set_finished(|_| {});
    // The announcements arrive within a few round trips.
    for _ in 0..3 {
        wl.roundtrip(DEADLINE).map_err(|e| e.to_string())?;
        if target.borrow().is_some() {
            break;
        }
    }
    let found = target.borrow().clone();
    // The handles must outlive the capture: they stay alive in `handles`,
    // which is leaked on purpose together with the manager.
    std::mem::forget(handles);
    std::mem::forget(manager);
    found.ok_or_else(|| format!("no foreign toplevel found for app id '{app_id}'"))
}

/// What the compositor announced for the frame.
#[derive(Clone, Copy, Default)]
struct BufferInfo {
    format: u32,
    width: u32,
    height: u32,
    stride: u32,
}

/// A memfd-backed buffer of the announced size and format.
struct CaptureBuffer {
    file: File,
    buffer: Sp<CcWlBuffer>,
    info: BufferInfo,
}

fn create_capture_buffer(shm: &CcWlShm, info: BufferInfo) -> Result<CaptureBuffer, String> {
    let size = u64::from(info.stride) * u64::from(info.height);
    if size == 0 {
        return Err("the announced buffer is empty".to_owned());
    }
    let fd = memfd_create("hyperwm-test-capture", MemfdFlags::CLOEXEC)
        .map_err(|e| format!("memfd_create: {e}"))?;
    ftruncate(&fd, size).map_err(|e| format!("ftruncate: {e}"))?;
    let file = File::from(fd);
    let pool = CcWlShmPool::new(
        shm.send_create_pool(file.as_fd(), size as i32)
            .ok_or("wl_shm.create_pool failed")?,
    );
    let buffer = CcWlBuffer::new(
        pool.send_create_buffer(
            0,
            info.width as i32,
            info.height as i32,
            info.stride as i32,
            WlShmFormat(info.format),
        )
        .ok_or("wl_shm_pool.create_buffer failed")?,
    );
    pool.send_destroy();
    Ok(CaptureBuffer { file, buffer, info })
}

/// The centre pixel of the buffer as `0xAARRGGBB`, for the 32-bit formats.
fn centre_pixel(buffer: &CaptureBuffer) -> Option<u32> {
    let info = buffer.info;
    // ARGB8888 is 0 and XRGB8888 is 1 in the `wl_shm` format enumeration.
    if info.format > 1 || info.width == 0 || info.height == 0 {
        return None;
    }
    let offset =
        u64::from(info.height / 2) * u64::from(info.stride) + u64::from(info.width / 2) * 4;
    let mut word = [0u8; 4];
    buffer.file.read_exact_at(&mut word, offset).ok()?;
    let pixel = u32::from_le_bytes(word);
    Some(if info.format == 1 {
        pixel | 0xff00_0000
    } else {
        pixel
    })
}

fn capture(wl: &Wl, app_id: &str) -> Result<(), String> {
    let shm = bind!(wl, CcWlShm, 1).ok_or("the compositor does not announce wl_shm")?;
    let export = bind!(wl, CcHyperwmToplevelExportManagerV1, 2)
        .ok_or("the compositor does not announce hyperwm_toplevel_export_manager_v1")?;
    let target = find_target(wl, app_id)?;
    emit(&format!("target {app_id}"));

    let frame = CcHyperwmToplevelExportFrameV1::new(
        export
            .send_capture_toplevel_with_wlr_toplevel_handle(0, &target)
            .ok_or("capture_toplevel_with_wlr_toplevel_handle failed")?,
    );
    let info = Rc::new(Cell::new(BufferInfo::default()));
    let result: Rc<RefCell<Option<Result<(), String>>>> = Rc::default();
    let capture_buffer: Rc<RefCell<Option<CaptureBuffer>>> = Rc::default();

    let announced = info.clone();
    frame.set_buffer(move |_, format, width, height, stride| {
        announced.set(BufferInfo {
            format: format.0,
            width,
            height,
            stride,
        });
        emit(&format!("frame {} {width} {height} {stride}", format.0));
    });
    frame.set_damage(|_, _, _, _, _| {});
    frame.set_flags(|_, _| {});
    frame.set_linux_dmabuf(|_, _, _, _| {});
    let (done, buffer_slot) = (result.clone(), capture_buffer.clone());
    frame.set_ready(move |_, _, _, _| {
        emit("ready");
        if let Some(buffer) = buffer_slot.borrow().as_ref()
            && let Some(pixel) = centre_pixel(buffer)
        {
            emit(&format!("pixel {pixel:#010x}"));
        }
        *done.borrow_mut() = Some(Ok(()));
    });
    let failed = result.clone();
    frame.set_failed(move |_| {
        emit("failed");
        *failed.borrow_mut() = Some(Err(
            "capture failed (the compositor sent 'failed')".to_owned()
        ));
    });
    let (announced, buffer_slot, failed, shm_for_copy) = (
        info.clone(),
        capture_buffer.clone(),
        result.clone(),
        shm.clone(),
    );
    frame.set_buffer_done(move |frame| {
        match create_capture_buffer(&shm_for_copy, announced.get()) {
            Ok(buffer) => {
                frame.send_copy(&buffer.buffer, 1);
                *buffer_slot.borrow_mut() = Some(buffer);
            }
            Err(error) => *failed.borrow_mut() = Some(Err(error)),
        }
    });

    let finished = result.clone();
    wl.dispatch_until(DEADLINE, move || finished.borrow().is_some())
        .map_err(|e| format!("did not receive a captured frame: {e}"))?;

    result.borrow_mut().take().unwrap_or(Ok(()))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [app_id] = args.as_slice() else {
        eprintln!("usage: {NAME} <app-id>");
        std::process::exit(1);
    };
    let wl = match connect(NAME) {
        Ok(wl) => wl,
        Err(code) => std::process::exit(code),
    };
    match capture(&wl, app_id) {
        Ok(()) => std::process::exit(0),
        Err(message) => {
            eprintln!("{NAME}: {message}");
            std::process::exit(1);
        }
    }
}
