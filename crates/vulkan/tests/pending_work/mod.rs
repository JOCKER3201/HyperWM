// HyperWM (vulkan-interop): implicit synchronisation
// on dmabufs with a fence that has not signalled yet, shared by
// tests/interop.rs (lavapipe) and tests/interop_real_gpu.rs (the real GPU).
// The expected behaviour is the kernel's, as linux/dma-buf.h documents
// DMA_BUF_IOCTL_EXPORT_SYNC_FILE and DMA_BUF_IOCTL_IMPORT_SYNC_FILE.

use std::cell::Cell;
use std::os::fd::{AsFd, BorrowedFd};
use std::time::Duration;

use hyperwm_drm::{DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR};
use hyperwm_vulkan::implicit_sync;
use hyperwm_vulkan::sync::wait_sync_file;
use hyperwm_vulkan::{
    BinarySemaphore, Context, Dmabuf, DmabufAccess, Error, Fence, Image, TimelineSemaphore, vk,
};

fn readable(fd: BorrowedFd<'_>) -> bool {
    wait_sync_file(fd, Some(Duration::ZERO)).expect("poll")
}

/// A dmabuf of a new exportable 16x16 linear ARGB8888 image (the image keeps
/// the memory alive), or why the device cannot export one.
fn exported_dmabuf(ctx: &Context) -> Result<(Image, Dmabuf), String> {
    let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::SAMPLED;
    let image = match Image::new_exportable(
        ctx,
        16,
        16,
        DRM_FORMAT_ARGB8888,
        &[DRM_FORMAT_MOD_LINEAR],
        usage,
    ) {
        Ok(image) => image,
        Err(Error::Unsupported(why)) => return Err(format!("dmabuf export: {why}")),
        Err(e) => panic!("new_exportable: {e}"),
    };
    let dmabuf = image.export_dmabuf().expect("export");
    Ok((image, dmabuf))
}

/// Imports a fence that has not signalled into two dmabufs, as a read fence
/// into one and as a write fence into the other, and checks what readers and
/// writers then wait for: a read fence holds back writers only, a write
/// fence every user, and both signal once the work has.
///
/// The fence comes from work that waits for a timeline value the CPU sets
/// later and signals an exportable binary semaphore. `Err` names why the
/// device cannot show this (a driver that exports a semaphore's fence only
/// once its work finished, no dmabuf export, a kernel older than Linux 6.0);
/// the caller prints it as a skip.
pub fn implicit_sync_with_pending_work(ctx: &Context) -> Result<(), String> {
    if !BinarySemaphore::sync_file_supported(ctx) {
        return Err("VK_KHR_external_semaphore_fd (SYNC_FD export of binary semaphores)".into());
    }
    let (_read_image, read_target) = exported_dmabuf(ctx)?;
    let (_write_image, write_target) = exported_dmabuf(ctx)?;
    let read_fd = read_target.planes[0].fd.as_fd();
    let write_fd = write_target.planes[0].fd.as_fd();
    if let Err(e) = implicit_sync::export_sync_file(read_fd, DmabufAccess::Read) {
        assert!(implicit_sync::is_unsupported(&e), "export_sync_file: {e}");
        return Err(format!(
            "DMA_BUF_IOCTL_EXPORT_SYNC_FILE (Linux 6.0) on the device's dmabuf: {e}"
        ));
    }

    let gate = TimelineSemaphore::new(ctx, 0).expect("timeline semaphore");
    let semaphore = BinarySemaphore::new(ctx, true).expect("exportable semaphore");
    let done = Fence::new(ctx, false).expect("fence");
    let waits = [vk::SemaphoreSubmitInfo::default()
        .semaphore(gate.raw)
        .value(1)
        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
    let signals = [vk::SemaphoreSubmitInfo::default()
        .semaphore(semaphore.raw)
        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
    let submit = vk::SubmitInfo2::default()
        .wait_semaphore_infos(&waits)
        .signal_semaphore_infos(&signals);
    ctx.graphics_queue()
        .submit(&[submit], done.raw)
        .expect("submit");
    // Signalling a timeline value twice is invalid, so the gate opens once.
    let released = Cell::new(false);
    let release = || {
        if !released.replace(true) {
            gate.signal(1).expect("open the gate");
        }
    };

    // A driver may export only once the work finished, which needs the
    // gate: export on a helper thread and open the gate if it blocks.
    let (sender, receiver) = std::sync::mpsc::channel();
    let exported = std::thread::scope(|scope| {
        let semaphore = &semaphore;
        scope.spawn(move || {
            let _ = sender.send(semaphore.try_export_sync_file());
        });
        let exported = receiver.recv_timeout(Duration::from_secs(2));
        if exported.is_err() {
            release();
        }
        exported
    });
    let outcome = match exported {
        Ok(Ok(Some(render_done))) if !readable(render_done.as_fd()) => {
            implicit_sync::import_sync_file(read_fd, render_done.as_fd(), DmabufAccess::Read)
                .expect("import a pending read fence");
            let reader = implicit_sync::export_sync_file(read_fd, DmabufAccess::Read).unwrap();
            let writer = implicit_sync::export_sync_file(read_fd, DmabufAccess::Write).unwrap();
            assert!(readable(reader.as_fd()), "a read fence holds back no reader");
            assert!(!readable(writer.as_fd()), "a read fence holds back writers");
            implicit_sync::import_sync_file(write_fd, render_done.as_fd(), DmabufAccess::Write)
                .expect("import a pending write fence");
            let later_reader =
                implicit_sync::export_sync_file(write_fd, DmabufAccess::Read).unwrap();
            assert!(
                !readable(later_reader.as_fd()),
                "a write fence holds back readers"
            );
            release();
            assert!(done.wait(Some(Duration::from_secs(10))).unwrap());
            for (what, fd) in [("writer", &writer), ("reader", &later_reader)] {
                assert!(
                    wait_sync_file(fd.as_fd(), Some(Duration::from_secs(10))).unwrap(),
                    "the {what}'s fence signals once the work has"
                );
            }
            Ok(())
        }
        Ok(Ok(_)) | Err(_) => Err(
            "pending sync_files from a semaphore (the driver exports its fence only after the work finished)"
                .to_owned(),
        ),
        Ok(Err(e)) => panic!("try_export_sync_file: {e}"),
    };
    release();
    assert!(
        done.wait(Some(Duration::from_secs(10))).unwrap(),
        "the held-back work finishes once the gate opens"
    );
    outcome
}
