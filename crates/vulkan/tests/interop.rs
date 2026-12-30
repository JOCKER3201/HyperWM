// HyperWM: hyperwm-vulkan's dmabuf, sync, syncobj,
// texture, framebuffer and colour-management parts on Mesa's lavapipe and the
// mock DRM device (vulkan-interop). `harness = false`, as tests/core.rs:
// `main` selects lavapipe before any instance exists and runs the cases in
// order. The syncobj cases need no Vulkan and run on the mock DRM device.
//
// The colour-management cases compare the GLSL of shaders/glsl/cm (the colour-management
// helpers) with the Rust counterparts in src/cm.rs, whose
// values are checked against the specifications in src/cm.rs's unit tests.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use hyperwm_drm::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ABGR16161616F, DRM_FORMAT_ARGB8888, DRM_FORMAT_ARGB16161616F,
    DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888, drm_syncobj_query,
};
use hyperwm_drm_mock::{MockDrm, MockDrmConfig, MockFence};
use hyperwm_vulkan::cm::{
    self, CmParams, CmSettings, CmUniforms, IccLut, Mat3, TfRange, TonemapParams, TransferFunction,
    color_primaries,
};
use hyperwm_vulkan::dmabuf::DmabufImport;
use hyperwm_vulkan::implicit_sync;
use hyperwm_vulkan::sync::{merge_sync_files, wait_sync_file};
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, skip, use_lavapipe};
use hyperwm_vulkan::{
    BinarySemaphore, Buffer, Context, ContextOptions, DmabufAccess, DrmSyncobjTimeline, Error,
    Fence, Framebuffer, Image, SyncobjSupport, Texture, TimelineSemaphore, command, shaders, vk,
};

mod pending_work;

// --- helpers ------------------------------------------------------------------------------------

/// The lavapipe context shared by the cases (lavapipe is selected in `main`).
fn context() -> Option<Context> {
    static CONTEXT: OnceLock<Option<Context>> = OnceLock::new();
    if !lavapipe_or_skip() {
        return None;
    }
    CONTEXT
        .get_or_init(|| {
            let options = ContextOptions {
                application_name: "hyperwm-vulkan interop".into(),
                allow_software: true,
                ..Default::default()
            };
            Some(Context::new(&options).expect("a lavapipe context"))
        })
        .clone()
}

/// The context when it can share dmabufs, else a skip line naming the extension.
fn dmabuf_context() -> Option<Context> {
    let ctx = context()?;
    if !ctx.extensions().dmabuf {
        skip("VK_EXT_external_memory_dma_buf");
        return None;
    }
    Some(ctx)
}

const ATTACHMENT_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw()
        | vk::ImageUsageFlags::SAMPLED.as_raw()
        | vk::ImageUsageFlags::TRANSFER_SRC.as_raw()
        | vk::ImageUsageFlags::TRANSFER_DST.as_raw(),
);

/// An exportable linear ARGB8888 image, or a skip line when the driver cannot export one.
fn exportable_image(ctx: &Context, width: u32, height: u32, fourcc: u32) -> Option<Image> {
    match Image::new_exportable(
        ctx,
        width,
        height,
        fourcc,
        &[DRM_FORMAT_MOD_LINEAR],
        ATTACHMENT_USAGE,
    ) {
        Ok(image) => Some(image),
        Err(Error::Unsupported(why)) => {
            skip(&format!(
                "dmabuf export (VK_EXT_external_memory_dma_buf exportable images): {why}"
            ));
            None
        }
        Err(e) => panic!("new_exportable: {e}"),
    }
}

/// A memfd holding `bytes`, standing in for a linear dmabuf (the mock DRM
/// device's dumb buffers are memfds too).
fn memfd_with(bytes: &[u8]) -> OwnedFd {
    let fd = rustix::fs::memfd_create("hyperwm-interop", rustix::fs::MemfdFlags::CLOEXEC)
        .expect("memfd_create");
    let mut written = 0;
    while written < bytes.len() {
        written += rustix::io::write(&fd, &bytes[written..]).expect("write the memfd");
    }
    fd
}

fn import<'a>(
    width: u32,
    height: u32,
    fourcc: u32,
    modifier: u64,
    planes: &'a [(BorrowedFd<'a>, u32, u32)],
) -> DmabufImport<'a> {
    DmabufImport {
        width,
        height,
        fourcc,
        modifier,
        planes,
    }
}

/// IEEE half from a float in the normal range (or zero), rounded to nearest.
fn f32_to_f16(v: f32) -> u16 {
    if v == 0.0 {
        return if v.is_sign_negative() { 0x8000 } else { 0 };
    }
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    assert!(
        (1..31).contains(&exp),
        "{v} is outside the normal half range"
    );
    let mantissa = bits & 0x7f_ffff;
    let mut half = (exp as u32) << 10 | (mantissa >> 13);
    if mantissa & 0x1000 != 0 {
        half += 1; // round half up; a carry into the exponent is the correct result
    }
    sign | half as u16
}

fn f16_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((h >> 10) & 0x1f) as i32;
    let mantissa = (h & 0x3ff) as f32;
    sign * match exp {
        0 => mantissa * 2f32.powi(-24),
        31 => f32::INFINITY,
        _ => (1.0 + mantissa / 1024.0) * 2f32.powi(exp - 15),
    }
}

#[track_caller]
fn assert_near(got: f64, want: f64, abs: f64, rel: f64, what: &str) {
    let tol = abs + rel * want.abs();
    assert!(
        (got - want).abs() <= tol || (got.is_nan() && want.is_nan()),
        "{what}: GPU {got} != {want} (tolerance {tol})"
    );
}

// --- syncobj timelines on the mock DRM device ----------------------------------------------------

fn mock_fd() -> (Arc<MockDrm>, OwnedFd) {
    let gpu = MockDrm::new(MockDrmConfig::single_output());
    let fd = gpu
        .open_render()
        .or_else(|_| gpu.open_primary())
        .expect("open a mock DRM node");
    (gpu, fd)
}

fn readable(fd: BorrowedFd<'_>) -> bool {
    wait_sync_file(fd, Some(Duration::ZERO)).expect("poll")
}

fn errno_of(e: &std::io::Error) -> Option<rustix::io::Errno> {
    e.raw_os_error().map(rustix::io::Errno::from_raw_os_error)
}

fn syncobj_signal_check_query() {
    let (_gpu, fd) = mock_fd();
    let timeline = DrmSyncobjTimeline::create(fd.as_fd()).expect("create");
    assert_ne!(timeline.handle(), 0);
    assert_eq!(timeline.query().expect("query"), 0);
    // A point without a fence: the kernel's timeline wait without
    // WAIT_FOR_SUBMIT fails with EINVAL (SyncTimeline::check's nullopt).
    let e = timeline.check(1, false).expect_err("no fence at point 1");
    assert_eq!(errno_of(&e), Some(rustix::io::Errno::INVAL), "{e}");
    timeline.signal(1).expect("signal 1");
    assert!(timeline.check(1, false).expect("check 1"));
    assert!(timeline.check(1, true).expect("check 1 available"));
    assert_eq!(timeline.query().expect("query"), 1);
    timeline.signal(5).expect("signal 5");
    assert_eq!(timeline.query().expect("query"), 5);
    // Signalling 5 signals every earlier point.
    assert!(timeline.check(3, false).expect("check 3"));
    // Waiting for a point nobody submits times out (WAIT_FOR_SUBMIT).
    assert!(
        !timeline
            .wait(9, Some(Duration::from_millis(20)))
            .expect("wait 9")
    );
    assert!(
        timeline
            .wait(5, Some(Duration::from_millis(20)))
            .expect("wait 5")
    );
    assert!(timeline.wait(4, None).expect("wait 4"));
}

fn syncobj_eventfd_becomes_readable() {
    let (_gpu, fd) = mock_fd();
    let timeline = DrmSyncobjTimeline::create(fd.as_fd()).expect("create");
    let event = timeline.eventfd(2, false).expect("eventfd 2");
    let available = timeline.eventfd(3, true).expect("eventfd 3 available");
    assert!(!readable(event.as_fd()));
    assert!(!readable(available.as_fd()));
    timeline.signal(2).expect("signal 2");
    assert!(readable(event.as_fd()));
    assert!(!readable(available.as_fd()));
    timeline.signal(3).expect("signal 3");
    assert!(readable(available.as_fd()));
    // An already signalled point makes a new eventfd readable at once.
    let late = timeline.eventfd(1, false).expect("eventfd 1");
    assert!(readable(late.as_fd()));
}

fn syncobj_sync_file_round_trip() {
    let (_gpu, fd) = mock_fd();
    let a = DrmSyncobjTimeline::create(fd.as_fd()).expect("create a");
    let b = DrmSyncobjTimeline::create(fd.as_fd()).expect("create b");
    // Exporting a point without a fence fails (the transfer finds none).
    assert!(a.export_sync_file(1).is_err());
    a.signal(1).expect("signal");
    let sync_file = a.export_sync_file(1).expect("export point 1");
    assert!(
        readable(sync_file.as_fd()),
        "the fence of a signalled point has signalled"
    );
    b.import_sync_file(7, sync_file.as_fd())
        .expect("import at 7");
    assert!(b.check(7, false).expect("check 7"));
    // A sync_file of pending work: available at once, signalled later.
    let fence = MockFence::new();
    let pending = fence.sync_file().expect("mock sync_file");
    b.import_sync_file(9, pending.as_fd()).expect("import at 9");
    assert!(!b.check(9, false).expect("check 9"));
    assert!(b.check(9, true).expect("check 9 available"));
    let exported = b.export_sync_file(9).expect("export point 9");
    assert!(!readable(exported.as_fd()));
    fence.signal();
    assert!(b.check(9, false).expect("check 9 after the signal"));
    assert!(b.wait(9, Some(Duration::from_millis(100))).expect("wait 9"));
    assert!(readable(exported.as_fd()));
}

fn syncobj_transfer_and_import() {
    let (gpu, fd) = mock_fd();
    let a = DrmSyncobjTimeline::create(fd.as_fd()).expect("create a");
    let b = DrmSyncobjTimeline::create(fd.as_fd()).expect("create b");
    a.signal(2).expect("signal");
    b.transfer(&a, 2, 10).expect("transfer 2 -> 10");
    assert!(b.check(10, false).expect("check 10"));

    // The syncobj fd imports as another handle of the same syncobj.
    let shared_fd = a.export().expect("export the syncobj");
    let again = DrmSyncobjTimeline::import(fd.as_fd(), shared_fd.as_fd()).expect("import");
    assert_ne!(again.handle(), a.handle());
    assert!(again.check(2, false).expect("check through the import"));
    again.signal(4).expect("signal through the import");
    assert!(a.check(4, false).expect("seen through the first handle"));

    // Timelines of another fd: refused as SyncTimeline::transfer does.
    let other_fd = gpu.open_primary().expect("open the primary node");
    let c = DrmSyncobjTimeline::create(other_fd.as_fd()).expect("create c");
    let e = c.transfer(&a, 2, 3).expect_err("cross-fd transfer");
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput);

    // Dropping destroys the handle.
    let handle = b.handle();
    drop(b);
    assert!(
        drm_syncobj_query(fd.as_fd(), &[handle]).is_err(),
        "handle {handle} is gone"
    );
}

// --- fences and semaphores ----------------------------------------------------------------------

/// Submits no work, waiting for and signalling the given semaphores, with a fence.
fn submit_empty(
    ctx: &Context,
    waits: &[vk::SemaphoreSubmitInfo<'_>],
    signals: &[vk::SemaphoreSubmitInfo<'_>],
    fence: vk::Fence,
) {
    let submit = vk::SubmitInfo2::default()
        .wait_semaphore_infos(waits)
        .signal_semaphore_infos(signals);
    ctx.graphics_queue()
        .submit(&[submit], fence)
        .expect("submit");
}

fn fence_wait_reset() {
    let Some(ctx) = context() else { return };
    let fence = Fence::new(&ctx, true).expect("fence");
    assert!(fence.is_signaled().unwrap());
    assert!(fence.wait(Some(Duration::ZERO)).unwrap());
    fence.reset().unwrap();
    assert!(!fence.is_signaled().unwrap());
    assert!(!fence.wait(Some(Duration::from_millis(1))).unwrap());
    submit_empty(&ctx, &[], &[], fence.raw);
    assert!(fence.wait(Some(Duration::from_secs(5))).unwrap());
    assert!(fence.is_signaled().unwrap());
}

fn timeline_semaphore_counts() {
    let Some(ctx) = context() else { return };
    let timeline = TimelineSemaphore::new(&ctx, 5).expect("timeline");
    assert_eq!(timeline.value().unwrap(), 5);
    assert!(timeline.wait(5, Some(Duration::ZERO)).unwrap());
    assert!(!timeline.wait(6, Some(Duration::from_millis(1))).unwrap());
    timeline.signal(7).unwrap();
    assert_eq!(timeline.value().unwrap(), 7);
    let signal = [vk::SemaphoreSubmitInfo::default()
        .semaphore(timeline.raw)
        .value(9)
        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
    submit_empty(&ctx, &[], &signal, vk::Fence::null());
    assert!(timeline.wait(9, Some(Duration::from_secs(5))).unwrap());
    assert_eq!(timeline.value().unwrap(), 9);
}

fn syncobj_support_follows_the_device_caps() {
    let (_gpu, fd) = mock_fd();
    assert_eq!(
        SyncobjSupport::query(fd.as_fd()),
        SyncobjSupport {
            binary: true,
            timeline: true
        },
        "the mock's default driver has both"
    );
    assert!(DrmSyncobjTimeline::supported(fd.as_fd()));
    for (binary, timeline) in [(true, false), (false, false)] {
        let mut config = MockDrmConfig::single_output();
        config.caps.syncobj = binary;
        config.caps.syncobj_timeline = timeline;
        let gpu = MockDrm::new(config);
        let fd = gpu
            .open_render()
            .or_else(|_| gpu.open_primary())
            .expect("open a mock DRM node");
        assert_eq!(
            SyncobjSupport::query(fd.as_fd()),
            SyncobjSupport { binary, timeline }
        );
        assert_eq!(DrmSyncobjTimeline::supported(fd.as_fd()), timeline);
    }
    let plain = memfd_with(b"no drm device");
    assert_eq!(
        SyncobjSupport::query(plain.as_fd()),
        SyncobjSupport::default()
    );
}

fn binary_semaphore_sync_file() {
    let Some(ctx) = context() else { return };
    if !BinarySemaphore::sync_file_supported(&ctx) {
        assert!(
            matches!(BinarySemaphore::new(&ctx, true), Err(Error::Missing(_)))
                || ctx.extensions().semaphore_sync_fd
        );
        skip("VK_KHR_external_semaphore_fd (SYNC_FD export and import of binary semaphores)");
        return;
    }
    let exported = BinarySemaphore::new(&ctx, true).expect("exportable semaphore");
    let signal = [vk::SemaphoreSubmitInfo::default()
        .semaphore(exported.raw)
        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
    submit_empty(&ctx, &[], &signal, vk::Fence::null());
    let sync_file = match exported.export_sync_file() {
        Ok(fd) => fd,
        Err(Error::Unsupported(why)) if why == hyperwm_vulkan::sync::ALREADY_SIGNALLED => {
            // The driver finished the work and exported fd -1 (allowed for
            // SYNC_FD); without a real sync_file the import half cannot run.
            skip(
                "sync_file import into a binary semaphore (the driver exports finished work as fd -1; tests/interop_real_gpu.rs covers it)",
            );
            return;
        }
        Err(e) => panic!("export: {e}"),
    };
    assert!(
        wait_sync_file(sync_file.as_fd(), Some(Duration::from_secs(5))).unwrap(),
        "the exported sync_file signals"
    );
    // try_export_sync_file gives the same kind of fd, or None for finished
    // work the driver exports as -1.
    let again = BinarySemaphore::new(&ctx, true).expect("exportable semaphore");
    let signal_again = [vk::SemaphoreSubmitInfo::default()
        .semaphore(again.raw)
        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
    submit_empty(&ctx, &[], &signal_again, vk::Fence::null());
    if let Some(fd) = again.try_export_sync_file().expect("try_export_sync_file") {
        assert!(wait_sync_file(fd.as_fd(), Some(Duration::from_secs(5))).unwrap());
    }

    let imported = BinarySemaphore::new(&ctx, false).expect("semaphore");
    imported.import_sync_file(sync_file).expect("import");
    let fence = Fence::new(&ctx, false).unwrap();
    let wait = [vk::SemaphoreSubmitInfo::default()
        .semaphore(imported.raw)
        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
    submit_empty(&ctx, &wait, &[], fence.raw);
    assert!(fence.wait(Some(Duration::from_secs(5))).unwrap());
}

fn timeline_semaphore_as_syncobj() {
    let Some(ctx) = context() else { return };
    // new_exportable asks the driver first: a semaphore may only be created
    // exportable as a handle type the device reports exportable for timelines.
    match TimelineSemaphore::new_exportable(&ctx, 0) {
        Ok(_) => assert!(ctx.external_semaphore_fd().is_some()),
        Err(Error::Missing(what)) => assert!(!TimelineSemaphore::syncobj_supported(&ctx), "{what}"),
        Err(e) => panic!("new_exportable: {e}"),
    }
    if !TimelineSemaphore::syncobj_supported(&ctx) {
        skip(
            "timeline semaphores as DRM syncobj fds (OPAQUE_FD export on a kernel driver; tests/interop_real_gpu.rs)",
        );
        return;
    }
    // A driver with a DRM node: the real-GPU test covers the syncobj side.
    let timeline = TimelineSemaphore::new_exportable(&ctx, 0).expect("exportable timeline");
    let fd = timeline.export_syncobj().expect("export");
    let again = TimelineSemaphore::import_syncobj(&ctx, fd).expect("import");
    timeline.signal(3).unwrap();
    assert!(again.wait(3, Some(Duration::from_secs(5))).unwrap());
}

// --- dmabuf, textures and framebuffers ----------------------------------------------------------

fn modifier_queries() {
    let Some(ctx) = dmabuf_context() else { return };
    let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::COLOR_ATTACHMENT;
    let modifiers = ctx.format_modifiers(DRM_FORMAT_ARGB8888, usage);
    if modifiers.is_empty() {
        skip("dmabuf images of ARGB8888 (no modifier supports sampling and rendering)");
        return;
    }
    for m in &modifiers {
        assert!(m.plane_count >= 1, "{m:?}");
        assert!(
            m.features.contains(
                vk::FormatFeatureFlags2::SAMPLED_IMAGE | vk::FormatFeatureFlags2::COLOR_ATTACHMENT
            ),
            "{m:?}"
        );
        assert!(ctx.supports_dmabuf_image(DRM_FORMAT_ARGB8888, m.modifier, usage, 64, 64));
    }
    if !ctx.extensions().drm_format_modifier {
        // Without VK_EXT_image_drm_format_modifier only linear dmabufs exist.
        assert_eq!(modifiers.len(), 1);
        assert_eq!(modifiers[0].modifier, DRM_FORMAT_MOD_LINEAR);
        assert_eq!(modifiers[0].plane_count, 1);
        skip("VK_EXT_image_drm_format_modifier (only the linear path runs on this driver)");
    }
    // XRGB8888 shares B8G8R8A8_UNORM, so it has the same modifiers.
    assert_eq!(ctx.format_modifiers(DRM_FORMAT_XRGB8888, usage), modifiers);
    // Unknown formats, unknown modifiers, empty and oversized images.
    assert!(ctx.format_modifiers(0x2020_2020, usage).is_empty());
    assert!(!ctx.supports_dmabuf_image(0x2020_2020, DRM_FORMAT_MOD_LINEAR, usage, 64, 64));
    let intel_y_tiled = hyperwm_drm::fourcc_mod_code(hyperwm_drm::DRM_FORMAT_MOD_VENDOR_INTEL, 2);
    if !modifiers.iter().any(|m| m.modifier == intel_y_tiled) {
        assert!(!ctx.supports_dmabuf_image(DRM_FORMAT_ARGB8888, intel_y_tiled, usage, 64, 64));
    }
    let m = modifiers[0].modifier;
    assert!(!ctx.supports_dmabuf_image(DRM_FORMAT_ARGB8888, m, usage, 0, 64));
    assert!(!ctx.supports_dmabuf_image(DRM_FORMAT_ARGB8888, m, usage, 1 << 20, 64));
}

fn exportable_image_round_trip() {
    let Some(ctx) = dmabuf_context() else { return };
    let (width, height) = (64u32, 48u32);
    let Some(image) = exportable_image(&ctx, width, height, DRM_FORMAT_ARGB8888) else {
        return;
    };
    let dmabuf = image.export_dmabuf().expect("export");
    assert_eq!((dmabuf.width, dmabuf.height), (width, height));
    assert_eq!(dmabuf.fourcc, DRM_FORMAT_ARGB8888);
    assert_eq!(image.modifier, Some(dmabuf.modifier));
    assert!(!dmabuf.planes.is_empty());
    assert!(
        dmabuf.planes[0].stride >= width * 4,
        "stride {}",
        dmabuf.planes[0].stride
    );
    if !ctx.extensions().drm_format_modifier {
        assert_eq!(dmabuf.modifier, DRM_FORMAT_MOD_LINEAR);
        assert_eq!(dmabuf.planes.len(), 1);
    }

    // Render into the dmabuf through one import, read it through another.
    let planes = dmabuf.plane_refs();
    let desc = dmabuf.as_import(&planes);
    let framebuffer = Framebuffer::from_dmabuf(&ctx, &desc).expect("framebuffer on the dmabuf");
    assert!(framebuffer.is_dmabuf());
    framebuffer.clear([1.0, 0.0, 0.0, 1.0]).expect("clear red");
    let texture = Texture::from_dmabuf(&ctx, &desc).expect("texture on the dmabuf");
    assert!(texture.is_dmabuf());
    assert!(!texture.opaque);
    let stride = width * 4 + 16;
    let mut pixels = vec![0u8; (stride * height) as usize];
    texture
        .read_pixels(stride, &mut pixels)
        .expect("read back the texture");
    for y in 0..height as usize {
        for x in 0..width as usize {
            let p = &pixels[y * stride as usize + x * 4..][..4];
            // ARGB8888 is B, G, R, A in memory.
            assert_eq!(p, [0, 0, 255, 255], "pixel {x},{y}");
        }
    }
    // The framebuffer reads the same bytes.
    let mut again = vec![0u8; (width * 4 * height) as usize];
    framebuffer
        .read_pixels(width * 4, &mut again)
        .expect("read back the framebuffer");
    assert!(again.chunks(4).all(|p| p == [0, 0, 255, 255]));

    // A linear dmabuf is plain memory: the bytes are at the exported offset and stride.
    if dmabuf.modifier == DRM_FORMAT_MOD_LINEAR {
        let plane = &dmabuf.planes[0];
        let len = plane.offset as usize + plane.stride as usize * height as usize;
        let mut bytes = vec![0u8; len];
        let mut read = 0;
        while read < len {
            let n = rustix::io::pread(&plane.fd, &mut bytes[read..], read as u64).unwrap_or(0);
            if n == 0 {
                break;
            }
            read += n;
        }
        if read == len {
            let row = |y: usize| {
                &bytes[plane.offset as usize + y * plane.stride as usize..][..width as usize * 4]
            };
            assert!((0..height as usize).all(|y| row(y).chunks(4).all(|p| p == [0, 0, 255, 255])));
        } else {
            skip("pread of the exported dmabuf (the driver's dmabuf is not readable as a file)");
        }
    }
}

/// A dmabuf of a new exportable image, or a skip line.
fn exported_dmabuf(ctx: &Context) -> Option<(Image, hyperwm_vulkan::Dmabuf)> {
    let image = exportable_image(ctx, 16, 16, DRM_FORMAT_ARGB8888)?;
    let dmabuf = image.export_dmabuf().expect("export");
    Some((image, dmabuf))
}

/// A sync_file of the dmabuf's current fences, or a skip line on a kernel
/// without DMA_BUF_IOCTL_EXPORT_SYNC_FILE (older than Linux 6.0).
fn dmabuf_sync_file(dmabuf: &hyperwm_vulkan::Dmabuf, access: DmabufAccess) -> Option<OwnedFd> {
    match implicit_sync::export_sync_file(dmabuf.planes[0].fd.as_fd(), access) {
        Ok(fd) => Some(fd),
        Err(e) if implicit_sync::is_unsupported(&e) => {
            skip(&format!(
                "DMA_BUF_IOCTL_EXPORT_SYNC_FILE (Linux 6.0) on lavapipe's dmabuf: {e}"
            ));
            None
        }
        Err(e) => panic!("export_sync_file: {e}"),
    }
}

fn sync_files_merge() {
    let Some(ctx) = dmabuf_context() else { return };
    let Some((_image, dmabuf)) = exported_dmabuf(&ctx) else {
        return;
    };
    let Some(a) = dmabuf_sync_file(&dmabuf, DmabufAccess::Read) else {
        return;
    };
    let b = dmabuf_sync_file(&dmabuf, DmabufAccess::Write).expect("export for writing");
    let merged = merge_sync_files(a.as_fd(), b.as_fd()).expect("merge");
    assert!(
        wait_sync_file(merged.as_fd(), Some(Duration::from_secs(5))).unwrap(),
        "a merge of signalled fences has signalled"
    );
    // A sync_file merges with itself, and merges chain.
    let doubled = merge_sync_files(merged.as_fd(), merged.as_fd()).expect("merge with itself");
    let chained = merge_sync_files(doubled.as_fd(), a.as_fd()).expect("merge again");
    assert!(readable(chained.as_fd()));
    // The inputs stay usable.
    assert!(readable(a.as_fd()) && readable(b.as_fd()));
    // A merged sync_file is a sync_file: a semaphore imports it.
    if BinarySemaphore::sync_file_supported(&ctx) {
        let semaphore = BinarySemaphore::new(&ctx, false).expect("semaphore");
        semaphore
            .import_sync_file(chained.try_clone().unwrap())
            .expect("import the merged sync_file");
        let fence = Fence::new(&ctx, false).unwrap();
        let wait = [vk::SemaphoreSubmitInfo::default()
            .semaphore(semaphore.raw)
            .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
        submit_empty(&ctx, &wait, &[], fence.raw);
        assert!(fence.wait(Some(Duration::from_secs(5))).unwrap());
    }
    // The kernel's refusals: the first fd no sync_file (ENOTTY), the second
    // none (ENOENT).
    let plain = memfd_with(b"no sync_file");
    let e = merge_sync_files(plain.as_fd(), a.as_fd()).expect_err("first fd a memfd");
    assert_eq!(errno_of(&e), Some(rustix::io::Errno::NOTTY), "{e}");
    let e = merge_sync_files(a.as_fd(), plain.as_fd()).expect_err("second fd a memfd");
    assert_eq!(errno_of(&e), Some(rustix::io::Errno::NOENT), "{e}");
}

fn dmabuf_implicit_sync() {
    let Some(ctx) = dmabuf_context() else { return };
    let Some((_image, dmabuf)) = exported_dmabuf(&ctx) else {
        return;
    };
    let fd = dmabuf.planes[0].fd.as_fd();
    let Some(read) = dmabuf_sync_file(&dmabuf, DmabufAccess::Read) else {
        return;
    };
    assert!(implicit_sync::supported(fd));
    // Lavapipe attaches no fences to its dmabufs: nothing to wait for.
    assert!(readable(read.as_fd()), "no pending writes");
    let write =
        implicit_sync::export_sync_file(fd, DmabufAccess::Write).expect("export for writing");
    assert!(readable(write.as_fd()), "no pending access");

    // Fences go back in as read and as write fences; the buffer's fences
    // then include them (all signalled here).
    implicit_sync::import_sync_file(fd, read.as_fd(), DmabufAccess::Read)
        .expect("import a read fence");
    implicit_sync::import_sync_file(fd, write.as_fd(), DmabufAccess::Write)
        .expect("import a write fence");
    let after = implicit_sync::export_sync_file(fd, DmabufAccess::Write).expect("export again");
    assert!(wait_sync_file(after.as_fd(), Some(Duration::from_secs(5))).unwrap());

    // A semaphore's sync_file goes in too (explicit work meeting implicit sync).
    if BinarySemaphore::sync_file_supported(&ctx) {
        let semaphore = BinarySemaphore::new(&ctx, true).expect("exportable semaphore");
        let signal = [vk::SemaphoreSubmitInfo::default()
            .semaphore(semaphore.raw)
            .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
        submit_empty(&ctx, &[], &signal, vk::Fence::null());
        if let Some(render_done) = semaphore.try_export_sync_file().expect("export") {
            implicit_sync::import_sync_file(fd, render_done.as_fd(), DmabufAccess::Write)
                .expect("import the semaphore's fence");
            let reader_waits_for = implicit_sync::export_sync_file(fd, DmabufAccess::Read)
                .expect("export for reading");
            assert!(
                wait_sync_file(reader_waits_for.as_fd(), Some(Duration::from_secs(5))).unwrap(),
                "the reader's fence signals once the render work has"
            );
        }
    }

    // Every plane at once, owned and borrowed.
    let merged = dmabuf
        .export_sync_file(DmabufAccess::Read)
        .expect("export the planes")
        .expect("the dmabuf has planes");
    assert!(readable(merged.as_fd()));
    dmabuf
        .import_sync_file(merged.as_fd(), DmabufAccess::Write)
        .expect("import into the planes");
    let planes = dmabuf.plane_refs();
    let borrowed = dmabuf.as_import(&planes);
    let from_borrowed = borrowed
        .export_sync_file(DmabufAccess::Write)
        .expect("export the borrowed planes")
        .expect("planes");
    assert!(readable(from_borrowed.as_fd()));
    borrowed
        .import_sync_file(from_borrowed.as_fd(), DmabufAccess::Read)
        .expect("import into the borrowed planes");

    // Refusals: a sync_file that is none (EINVAL), a dmabuf that is none (ENOTTY).
    let plain = memfd_with(b"neither");
    let e = implicit_sync::import_sync_file(fd, plain.as_fd(), DmabufAccess::Read)
        .expect_err("a memfd is no sync_file");
    assert_eq!(errno_of(&e), Some(rustix::io::Errno::INVAL), "{e}");
    assert!(!implicit_sync::is_unsupported(&e));
    let e = implicit_sync::export_sync_file(plain.as_fd(), DmabufAccess::Read)
        .expect_err("a memfd is no dmabuf");
    assert!(implicit_sync::is_unsupported(&e), "{e}");
}

/// Implicit sync with a fence that has not signalled yet (tests/pending_work);
/// lavapipe exports a semaphore's fence only once its work finished, so this
/// case skips there and runs in tests/interop_real_gpu.rs.
fn dmabuf_implicit_sync_with_pending_work() {
    let Some(ctx) = dmabuf_context() else { return };
    if let Err(why) = pending_work::implicit_sync_with_pending_work(&ctx) {
        skip(&why);
    }
}

/// Only memory allocated with VkExportMemoryAllocateInfo may be exported
/// (VUID-VkMemoryGetFdInfoKHR-handleType-00671): an ordinary image, whose
/// memory may even be a block shared with other resources, is refused.
fn export_refuses_memory_that_is_not_exportable() {
    let Some(ctx) = dmabuf_context() else { return };
    let desc = hyperwm_vulkan::ImageDesc::new(
        16,
        16,
        vk::Format::B8G8R8A8_UNORM,
        vk::ImageUsageFlags::SAMPLED,
    );
    let image = Image::new(&ctx, &desc).expect("an ordinary image");
    assert_eq!(image.fourcc(), None);
    match image.export_dmabuf() {
        Err(Error::Unsupported(why)) => assert!(why.contains("exportable"), "{why}"),
        Ok(_) => panic!("exported the memory of a non-exportable image"),
        Err(e) => panic!("unexpected error: {e}"),
    }
}

fn texture_from_dmabuf_memory() {
    let Some(ctx) = dmabuf_context() else { return };
    let (width, height) = (16u32, 8u32);
    let modifiers = ctx.format_modifiers(DRM_FORMAT_ABGR8888, vk::ImageUsageFlags::SAMPLED);
    if !modifiers
        .iter()
        .any(|m| m.modifier == DRM_FORMAT_MOD_LINEAR)
    {
        skip("linear dmabuf import of ABGR8888");
        return;
    }
    // The driver's linear layout fixes the stride a linear import must have
    // without VK_EXT_image_drm_format_modifier: take it from an exported image.
    let stride = match Image::new_exportable(
        &ctx,
        width,
        height,
        DRM_FORMAT_ABGR8888,
        &[DRM_FORMAT_MOD_LINEAR],
        vk::ImageUsageFlags::SAMPLED,
    ) {
        Ok(image) => image.export_dmabuf().expect("export").planes[0].stride,
        Err(_) => width * 4,
    };
    let mut bytes = vec![0u8; (stride * height) as usize];
    for y in 0..height {
        for x in 0..width {
            let p = (y * stride + x * 4) as usize;
            bytes[p..p + 4].copy_from_slice(&[x as u8 * 16, y as u8 * 32, 200, 255 - x as u8]);
        }
    }
    let memory = memfd_with(&bytes);
    let planes = [(memory.as_fd(), 0, stride)];
    let texture = match Texture::from_dmabuf(
        &ctx,
        &import(
            width,
            height,
            DRM_FORMAT_ABGR8888,
            DRM_FORMAT_MOD_LINEAR,
            &planes,
        ),
    ) {
        Ok(t) => t,
        Err(Error::Vk(e)) => {
            skip(&format!(
                "importing a memfd as a dmabuf ({e:?} from the driver)"
            ));
            return;
        }
        Err(e) => panic!("import: {e}"),
    };
    assert!(texture.is_dmabuf() && !texture.is_disjoint());
    let mut out = vec![0u8; (width * 4 * height) as usize];
    texture.read_pixels(width * 4, &mut out).expect("read back");
    for y in 0..height {
        for x in 0..width {
            let got = &out[((y * width + x) * 4) as usize..][..4];
            assert_eq!(
                got,
                [x as u8 * 16, y as u8 * 32, 200, 255 - x as u8],
                "pixel {x},{y}"
            );
        }
    }
    // The caller keeps its fd: the import duplicated it.
    assert!(rustix::fs::fstat(&memory).is_ok());
}

fn framebuffer_on_dmabuf_memory() {
    let Some(ctx) = dmabuf_context() else { return };
    let (width, height) = (64u32, 48u32);
    if !ctx.supports_dmabuf_image(
        DRM_FORMAT_XRGB8888,
        DRM_FORMAT_MOD_LINEAR,
        vk::ImageUsageFlags::COLOR_ATTACHMENT,
        width,
        height,
    ) {
        skip("linear dmabuf render targets of XRGB8888");
        return;
    }
    let stride = width * 4;
    let memory = memfd_with(&vec![0x11u8; (stride * height) as usize]);
    let planes = [(memory.as_fd(), 0, stride)];
    let desc = import(
        width,
        height,
        DRM_FORMAT_XRGB8888,
        DRM_FORMAT_MOD_LINEAR,
        &planes,
    );
    let framebuffer = match Framebuffer::from_dmabuf(&ctx, &desc) {
        Ok(f) => f,
        Err(Error::Unsupported(why)) if why.contains("stride") => {
            skip(&format!(
                "a linear dmabuf with the driver's own stride: {why}"
            ));
            return;
        }
        Err(Error::Vk(e)) => {
            skip(&format!(
                "importing a memfd as a dmabuf ({e:?} from the driver)"
            ));
            return;
        }
        Err(e) => panic!("framebuffer on the dmabuf: {e}"),
    };
    assert!(framebuffer.is_dmabuf());
    assert!(!framebuffer.is_disjoint());
    assert_eq!(framebuffer.fourcc, DRM_FORMAT_XRGB8888);
    // The image keeps the dmabuf's fourcc, not the alpha twin that shares B8G8R8A8_UNORM.
    assert_eq!(framebuffer.image.fourcc(), Some(DRM_FORMAT_XRGB8888));
    let plain = Image::import_dmabuf(&ctx, &desc, vk::ImageUsageFlags::COLOR_ATTACHMENT)
        .expect("an Image on the dmabuf");
    assert_eq!(plain.fourcc(), Some(DRM_FORMAT_XRGB8888));
    // Imported memory was not allocated exportable: re-exporting it is refused, not handed to the driver.
    assert!(
        matches!(plain.export_dmabuf(), Err(Error::Unsupported(_))),
        "an imported dmabuf cannot be exported again"
    );
    drop(plain);
    framebuffer.clear([0.0, 0.0, 1.0, 1.0]).expect("clear blue");
    // The rendered pixels are in the dmabuf's memory: XRGB8888 is B, G, R, X.
    let mut bytes = vec![0u8; (stride * height) as usize];
    let mut read = 0;
    while read < bytes.len() {
        let n = rustix::io::pread(&memory, &mut bytes[read..], read as u64).expect("pread");
        assert!(n > 0, "short memfd");
        read += n;
    }
    assert!(
        bytes.chunks(4).all(|p| p[..3] == [255, 0, 0]),
        "{:?}",
        &bytes[..8]
    );
    // And a second import of the same memory samples them.
    let texture = Texture::from_dmabuf(&ctx, &desc).expect("texture on the dmabuf");
    assert!(texture.opaque);
    let mut out = vec![0u8; (stride * height) as usize];
    texture.read_pixels(stride, &mut out).expect("read back");
    assert!(out.chunks(4).all(|p| p[..3] == [255, 0, 0]));
    // Draw again with load (no clear) through begin/end and submit: the memory keeps the contents.
    let pool = command::CommandPool::new(&ctx, ctx.graphics_queue().family()).unwrap();
    let cmd = pool.allocate().unwrap();
    // SAFETY: a fresh primary command buffer of this device.
    unsafe {
        ctx.device()
            .begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default())
            .unwrap()
    };
    framebuffer.begin_rendering(cmd, None);
    framebuffer.end_rendering(cmd);
    // SAFETY: recording command buffer.
    unsafe { ctx.device().end_command_buffer(cmd).unwrap() };
    let fence = Fence::new(&ctx, false).unwrap();
    framebuffer.submit(cmd, &[], fence.raw).unwrap();
    assert!(fence.wait(Some(Duration::from_secs(5))).unwrap());
    let _ = framebuffer.export_release_sync_file().unwrap();
    framebuffer
        .read_pixels(stride, &mut out)
        .expect("read back the framebuffer");
    assert!(out.chunks(4).all(|p| p[..3] == [255, 0, 0]));
    pool.free(&[cmd]);
}

fn dmabuf_import_rejections() {
    let Some(ctx) = dmabuf_context() else { return };
    let memory = memfd_with(&[0u8; 64 * 64 * 4]);
    let one = [(memory.as_fd(), 0, 256)];
    let two = [(memory.as_fd(), 0, 256), (memory.as_fd(), 16384, 256)];
    let usage = vk::ImageUsageFlags::SAMPLED;
    let unknown = Image::import_dmabuf(
        &ctx,
        &import(64, 64, 0x2020_2020, DRM_FORMAT_MOD_LINEAR, &one),
        usage,
    );
    assert!(matches!(unknown, Err(Error::Unsupported(_))));
    let none = Image::import_dmabuf(
        &ctx,
        &import(64, 64, DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, &[]),
        usage,
    );
    assert!(matches!(none, Err(Error::Unsupported(_))));
    let empty = Image::import_dmabuf(
        &ctx,
        &import(0, 64, DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, &one),
        usage,
    );
    assert!(matches!(empty, Err(Error::Unsupported(_))));
    let planes = Image::import_dmabuf(
        &ctx,
        &import(64, 64, DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, &two),
        usage,
    );
    assert!(matches!(
        planes,
        Err(Error::Unsupported(_) | Error::Missing(_))
    ));
    let vendor = hyperwm_drm::fourcc_mod_code(hyperwm_drm::DRM_FORMAT_MOD_VENDOR_INTEL, 2);
    let tiled = Image::import_dmabuf(
        &ctx,
        &import(64, 64, DRM_FORMAT_ARGB8888, vendor, &one),
        usage,
    );
    if ctx.extensions().drm_format_modifier {
        assert!(tiled.is_err());
    } else {
        assert!(matches!(tiled, Err(Error::Missing(_))));
    }
    // Exportable images need a supported modifier.
    let export = Image::new_exportable(&ctx, 64, 64, DRM_FORMAT_ARGB8888, &[vendor], usage);
    assert!(matches!(export, Err(Error::Unsupported(_))));
    let export = Image::new_exportable(&ctx, 64, 64, 0x2020_2020, &[DRM_FORMAT_MOD_LINEAR], usage);
    assert!(matches!(export, Err(Error::Unsupported(_))));
    // Formats whose channel order Vulkan lacks cannot be render targets.
    assert!(matches!(
        Framebuffer::new(&ctx, DRM_FORMAT_ARGB16161616F, 4, 4),
        Err(Error::Unsupported(_))
    ));
}

fn texture_from_pixels_and_updates() {
    let Some(ctx) = context() else { return };
    let (width, height) = (5u32, 3u32);
    let stride = width * 4 + 4; // padded rows
    let pixel = |x: u32, y: u32| [x as u8 * 40, y as u8 * 80, (x + y) as u8, 255 - x as u8];
    let mut pixels = vec![0xeeu8; (stride * height) as usize];
    for y in 0..height {
        for x in 0..width {
            pixels[(y * stride + x * 4) as usize..][..4].copy_from_slice(&pixel(x, y));
        }
    }
    let texture = Texture::from_pixels(&ctx, DRM_FORMAT_ABGR8888, width, height, stride, &pixels)
        .expect("texture");
    assert!(!texture.is_dmabuf());
    assert!(!texture.opaque);
    assert_eq!(texture.image.extent, vk::Extent2D { width, height });
    let read = |t: &Texture| {
        let mut out = vec![0u8; (width * 4 * height) as usize];
        t.read_pixels(width * 4, &mut out).expect("read back");
        out
    };
    let out = read(&texture);
    for y in 0..height {
        for x in 0..width {
            assert_eq!(
                &out[((y * width + x) * 4) as usize..][..4],
                pixel(x, y),
                "pixel {x},{y}"
            );
        }
    }

    // Damage: only the clipped rectangle (3,1)..(5,3) changes; an empty
    // and an outside rectangle change nothing.
    let mut next = pixels.clone();
    for b in next.iter_mut() {
        *b = 7;
    }
    texture
        .update_pixels(
            stride,
            &next,
            &[(3, 1, 10, 10), (0, 0, 0, 3), (-5, -5, 2, 2)],
        )
        .expect("update");
    let out = read(&texture);
    for y in 0..height {
        for x in 0..width {
            let want = if x >= 3 && y >= 1 {
                [7; 4]
            } else {
                pixel(x, y)
            };
            assert_eq!(
                &out[((y * width + x) * 4) as usize..][..4],
                want,
                "pixel {x},{y}"
            );
        }
    }
    texture
        .update_pixels(stride, &pixels, &[])
        .expect("no damage");
    assert_eq!(read(&texture), out);

    // A stride that is not a whole number of pixels is repacked.
    let odd_stride = width * 4 + 3;
    let mut odd = vec![0u8; (odd_stride * (height - 1) + width * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            odd[(y * odd_stride + x * 4) as usize..][..4].copy_from_slice(&pixel(x, y));
        }
    }
    texture
        .update_pixels(odd_stride, &odd, &[(0, 0, width as i32, height as i32)])
        .expect("odd stride");
    let out = read(&texture);
    for y in 0..height {
        for x in 0..width {
            assert_eq!(
                &out[((y * width + x) * 4) as usize..][..4],
                pixel(x, y),
                "pixel {x},{y}"
            );
        }
    }

    // Too little data and too small strides are refused.
    assert!(
        texture
            .update_pixels(stride, &pixels[..10], &[(0, 0, 1, 1)])
            .is_err()
    );
    assert!(texture.update_pixels(4, &pixels, &[(0, 0, 1, 1)]).is_err());
    let mut small = vec![0u8; 4];
    assert!(texture.read_pixels(width * 4, &mut small).is_err());

    // XRGB8888 is opaque: the view forces alpha to 1.
    let opaque = Texture::from_pixels(&ctx, DRM_FORMAT_XRGB8888, width, height, stride, &pixels)
        .expect("opaque texture");
    assert!(opaque.opaque);
    assert!(matches!(
        Texture::from_pixels(&ctx, 0x2020_2020, 1, 1, 4, &[0; 4]),
        Err(Error::Unsupported(_))
    ));
}

fn framebuffer_clear_and_read_back() {
    let Some(ctx) = context() else { return };
    let framebuffer = Framebuffer::new(&ctx, DRM_FORMAT_ABGR8888, 32, 16).expect("framebuffer");
    assert!(!framebuffer.is_dmabuf());
    assert_eq!(
        framebuffer.extent(),
        vk::Extent2D {
            width: 32,
            height: 16
        }
    );
    framebuffer.clear([0.0, 1.0, 0.0, 1.0]).expect("clear");
    let mut out = vec![0u8; 32 * 4 * 16];
    framebuffer
        .read_pixels(32 * 4, &mut out)
        .expect("read back");
    // ABGR8888 is R, G, B, A in memory.
    assert!(out.chunks(4).all(|p| p == [0, 255, 0, 255]));
    // Read twice: the tracked layout survives the read.
    framebuffer
        .clear([0.0, 0.0, 1.0, 0.5])
        .expect("clear again");
    framebuffer
        .read_pixels(32 * 4, &mut out)
        .expect("read back again");
    assert!(
        out.chunks(4).all(|p| p == [0, 0, 255, 128]),
        "{:?}",
        &out[..4]
    );

    // An XRGB8888 target: B, G, R, X in memory.
    let xrgb = Framebuffer::new(&ctx, DRM_FORMAT_XRGB8888, 4, 4).expect("xrgb framebuffer");
    xrgb.clear([1.0, 0.0, 0.0, 1.0]).unwrap();
    let mut out = vec![0u8; 64];
    xrgb.read_pixels(16, &mut out).unwrap();
    assert!(out.chunks(4).all(|p| p[..3] == [0, 0, 255]));
}

fn framebuffer_release_sync_file() {
    let Some(ctx) = context() else { return };
    let framebuffer = Framebuffer::new(&ctx, DRM_FORMAT_ABGR8888, 8, 8).expect("framebuffer");
    assert!(
        framebuffer.export_release_sync_file().unwrap().is_none(),
        "nothing submitted yet"
    );
    let pool = command::CommandPool::new(&ctx, ctx.graphics_queue().family()).unwrap();
    let cmd = pool.allocate().unwrap();
    let device = ctx.device();
    // SAFETY: a fresh primary command buffer of this device.
    unsafe {
        device
            .begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default())
            .unwrap()
    };
    framebuffer.begin_rendering(cmd, Some([0.25, 0.5, 0.75, 1.0]));
    framebuffer.end_rendering(cmd);
    // SAFETY: recording command buffer.
    unsafe { device.end_command_buffer(cmd).unwrap() };
    let fence = Fence::new(&ctx, false).unwrap();
    framebuffer.submit(cmd, &[], fence.raw).expect("submit");
    let sync_file = framebuffer.export_release_sync_file().expect("export");
    if BinarySemaphore::sync_file_supported(&ctx) {
        if let Some(fd) = &sync_file {
            assert!(wait_sync_file(fd.as_fd(), Some(Duration::from_secs(5))).unwrap());
        }
    } else {
        assert!(sync_file.is_none());
        skip("VK_KHR_external_semaphore_fd (release sync_file of a framebuffer)");
    }
    assert!(fence.wait(Some(Duration::from_secs(5))).unwrap());
    assert!(
        framebuffer.export_release_sync_file().unwrap().is_none(),
        "the release point was taken"
    );
    let mut out = vec![0u8; 8 * 8 * 4];
    framebuffer.read_pixels(32, &mut out).unwrap();
    assert!(
        out.chunks(4).all(|p| p == [64, 128, 191, 255]),
        "{:?}",
        &out[..4]
    );
    pool.free(&[cmd]);
}

/// Several submissions without an export in between: a binary semaphore must
/// not get a second signal while one is pending (VUID-vkQueueSubmit2-semaphore-03868),
/// so each submit takes the stale release first and exactly one release, the
/// latest, is left to export.
fn framebuffer_release_survives_submits_without_export() {
    let Some(ctx) = context() else { return };
    let framebuffer = Framebuffer::new(&ctx, DRM_FORMAT_ABGR8888, 4, 4).expect("framebuffer");
    let pool = command::CommandPool::new(&ctx, ctx.graphics_queue().family()).unwrap();
    let device = ctx.device();
    let colours = [
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
    ];
    let mut buffers = Vec::new();
    let mut fences = Vec::new();
    for colour in colours {
        let cmd = pool.allocate().unwrap();
        // SAFETY: a fresh primary command buffer of this device.
        unsafe {
            device
                .begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default())
                .unwrap()
        };
        framebuffer.begin_rendering(cmd, Some(colour));
        framebuffer.end_rendering(cmd);
        // SAFETY: recording command buffer.
        unsafe { device.end_command_buffer(cmd).unwrap() };
        let fence = Fence::new(&ctx, false).unwrap();
        framebuffer
            .submit(cmd, &[], fence.raw)
            .expect("submit without exporting the previous release");
        assert_eq!(
            framebuffer.release_pending(),
            BinarySemaphore::sync_file_supported(&ctx),
            "one release per submission"
        );
        buffers.push(cmd);
        fences.push(fence);
    }
    let sync_file = framebuffer
        .export_release_sync_file()
        .expect("export the latest release");
    if let Some(fd) = &sync_file {
        assert!(wait_sync_file(fd.as_fd(), Some(Duration::from_secs(5))).unwrap());
    }
    assert!(!framebuffer.release_pending());
    assert!(
        framebuffer.export_release_sync_file().unwrap().is_none(),
        "no second release is left"
    );
    for fence in &fences {
        assert!(fence.wait(Some(Duration::from_secs(5))).unwrap());
    }
    let mut out = vec![0u8; 4 * 4 * 4];
    framebuffer.read_pixels(16, &mut out).unwrap();
    assert!(
        out.chunks(4).all(|p| p == [0, 0, 255, 255]),
        "the last submission rendered last: {:?}",
        &out[..4]
    );
    if !BinarySemaphore::sync_file_supported(&ctx) {
        skip("VK_KHR_external_semaphore_fd (release sync_file of a framebuffer)");
    }
    pool.free(&buffers);
}

// --- colour management on the GPU --------------------------------------------------------------

/// The uniform values of the CM checks: sRGB BT.709 content in [0.2, 80] cd/m²
/// to a PQ BT.2020 target in [0.005, 10000] cd/m², tone mapped from 1000 to
/// 400 cd/m² around 200 cd/m², with the SDR modification.
fn cm_settings() -> CmSettings {
    CmSettings {
        source_tf: TransferFunction::Srgb,
        target_tf: TransferFunction::St2084Pq,
        src_tf_range: TfRange {
            min: 0.2,
            max: 80.0,
        },
        dst_tf_range: TfRange {
            min: 0.005,
            max: 10000.0,
        },
        src_ref_luminance: 80.0,
        dst_ref_luminance: 200.0,
        convert_matrix: color_primaries::BT709.convert_matrix(&color_primaries::BT2020),
        needs_tonemap: true,
        tonemap_mode: 1,
        max_luminance: 1000.0,
        dst_max_luminance: 400.0,
        dst_primaries_2_xyz: color_primaries::BT2020.to_xyz(),
        needs_sdr_mod: true,
        sdr_saturation: 1.2,
        sdr_brightness_multiplier: 0.9,
    }
}

/// The Rust parameters for the same values (the matrices as f32 as the GPU sees them).
fn cm_params(
    settings: &CmSettings,
    alt: bool,
    mirror: bool,
    additional_alpha: f64,
) -> CmParams<'static> {
    let f32_mat = |m: &Mat3| m.map(|r| r.map(|v| v as f32 as f64));
    CmParams {
        additional_alpha,
        src_tf: settings.source_tf,
        dst_tf: settings.target_tf,
        convert_matrix: f32_mat(&settings.convert_matrix),
        src_tf_range: [
            settings.src_tf_range.min as f64,
            settings.src_tf_range.max as f64,
        ],
        dst_tf_range: [
            settings.dst_tf_range.min as f64,
            settings.dst_tf_range.max as f64,
        ],
        linear_noise: 0.0,
        icc: None,
        dst_xyz: f32_mat(&settings.dst_primaries_2_xyz),
        tonemap: Some(tonemap_params(settings, alt)),
        sdr_mod: Some((
            settings.sdr_saturation as f64,
            settings.sdr_brightness_multiplier as f64,
        )),
        mirror,
    }
}

fn tonemap_params(settings: &CmSettings, alt: bool) -> TonemapParams {
    TonemapParams {
        max_luminance: settings.max_luminance as f64,
        dst_max_luminance: settings.dst_max_luminance as f64,
        dst_ref_luminance: settings.dst_ref_luminance as f64,
        src_ref_luminance: settings.src_ref_luminance as f64,
        tonemap_mode: settings.tonemap_mode,
        alt_tonemap: alt,
    }
}

/// A 3D LUT for the ICC variant: a sampled image with its view and sampler.
struct Lut3d {
    ctx: Context,
    image: vk::Image,
    memory: vk::DeviceMemory,
    view: vk::ImageView,
    sampler: vk::Sampler,
}

impl Lut3d {
    fn new(ctx: &Context, size: u32, data: &[[f32; 3]]) -> Lut3d {
        let device = ctx.device();
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_3D)
            .format(vk::Format::R32G32B32A32_SFLOAT)
            .extent(vk::Extent3D {
                width: size,
                height: size,
                depth: size,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        // SAFETY: valid creation info.
        let image = unsafe { device.create_image(&info, None).unwrap() };
        // SAFETY: a live image.
        let reqs = unsafe { device.get_image_memory_requirements(image) };
        let type_index = ctx
            .memory_type_index(reqs.memory_type_bits, vk::MemoryPropertyFlags::empty())
            .unwrap();
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(reqs.size)
            .memory_type_index(type_index);
        // SAFETY: valid allocation; bound right away.
        let memory = unsafe { device.allocate_memory(&alloc, None).unwrap() };
        unsafe { device.bind_image_memory(image, memory, 0).unwrap() };
        let bytes: Vec<u8> = data
            .iter()
            .flat_map(|t| [t[0], t[1], t[2], 1.0])
            .flat_map(f32::to_ne_bytes)
            .collect();
        let staging = Buffer::new(
            ctx,
            bytes.len() as u64,
            vk::BufferUsageFlags::TRANSFER_SRC,
            true,
        )
        .unwrap();
        staging.write(0, &bytes);
        let range = vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        command::one_shot(ctx, |cmd| {
            let to_dst = [vk::ImageMemoryBarrier2::default()
                .dst_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .image(image)
                .subresource_range(range)];
            // SAFETY: recording command buffer, valid barrier and copy.
            unsafe {
                device.cmd_pipeline_barrier2(
                    cmd,
                    &vk::DependencyInfo::default().image_memory_barriers(&to_dst),
                );
                let region = vk::BufferImageCopy {
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_extent: vk::Extent3D {
                        width: size,
                        height: size,
                        depth: size,
                    },
                    ..Default::default()
                };
                device.cmd_copy_buffer_to_image(
                    cmd,
                    staging.raw,
                    image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &[region],
                );
            }
            let to_read = [vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
                .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                .dst_access_mask(vk::AccessFlags2::SHADER_READ)
                .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .image(image)
                .subresource_range(range)];
            // SAFETY: as above.
            unsafe {
                device.cmd_pipeline_barrier2(
                    cmd,
                    &vk::DependencyInfo::default().image_memory_barriers(&to_read),
                )
            };
        })
        .unwrap();
        let view_info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_3D)
            .format(vk::Format::R32G32B32A32_SFLOAT)
            .subresource_range(range);
        // SAFETY: valid view of the image.
        let view = unsafe { device.create_image_view(&view_info, None).unwrap() };
        let sampler_info = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::LINEAR)
            .min_filter(vk::Filter::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE);
        // SAFETY: valid sampler.
        let sampler = unsafe { device.create_sampler(&sampler_info, None).unwrap() };
        Lut3d {
            ctx: ctx.clone(),
            image,
            memory,
            view,
            sampler,
        }
    }
}

impl Drop for Lut3d {
    fn drop(&mut self) {
        let device = self.ctx.device();
        // SAFETY: the GPU is idle (every dispatch waited).
        unsafe {
            device.destroy_sampler(self.sampler, None);
            device.destroy_image_view(self.view, None);
            device.destroy_image(self.image, None);
            device.free_memory(self.memory, None);
        }
    }
}

/// Runs a cm_check*.comp variant over `inputs` and returns the outputs
/// (`outputs` entries; the mirror variant writes twice as many).
#[allow(clippy::too_many_arguments)]
fn run_cm_check(
    ctx: &Context,
    shader: &str,
    uniforms: &CmUniforms,
    inputs: &[[f32; 4]],
    outputs: usize,
    mode: i32,
    tf: i32,
    param: f32,
    lut: Option<&Lut3d>,
) -> Vec<[f32; 4]> {
    let device = ctx.device();
    let code = shaders::spirv(shader).unwrap_or_else(|| panic!("{shader} is embedded"));
    let module = shaders::create_module(ctx, code).expect("shader module");

    let mut bindings = vec![
        vk::DescriptorSetLayoutBinding::default()
            .binding(0)
            .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::COMPUTE),
        vk::DescriptorSetLayoutBinding::default()
            .binding(3)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::COMPUTE),
        vk::DescriptorSetLayoutBinding::default()
            .binding(4)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::COMPUTE),
    ];
    if lut.is_some() {
        bindings.push(
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
        );
        bindings.push(
            vk::DescriptorSetLayoutBinding::default()
                .binding(2)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
        );
    }
    // SAFETY: valid creation infos; every object is destroyed below after the GPU finished.
    unsafe {
        let set_layout = device
            .create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )
            .unwrap();
        let push = [vk::PushConstantRange {
            stage_flags: vk::ShaderStageFlags::COMPUTE,
            offset: 0,
            size: 16,
        }];
        let set_layouts = [set_layout];
        let layout = device
            .create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&set_layouts)
                    .push_constant_ranges(&push),
                None,
            )
            .unwrap();
        let stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(module)
            .name(c"main");
        let pipeline = device
            .create_compute_pipelines(
                ctx.pipeline_cache(),
                &[vk::ComputePipelineCreateInfo::default()
                    .stage(stage)
                    .layout(layout)],
                None,
            )
            .map_err(|(_, e)| e)
            .unwrap()[0];
        let sizes = [
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::UNIFORM_BUFFER,
                descriptor_count: 1,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::STORAGE_BUFFER,
                descriptor_count: 2,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLED_IMAGE,
                descriptor_count: 1,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLER,
                descriptor_count: 1,
            },
        ];
        let pool = device
            .create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&sizes),
                None,
            )
            .unwrap();
        let set = device
            .allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(pool)
                    .set_layouts(&set_layouts),
            )
            .unwrap()[0];

        let ubo = Buffer::new(
            ctx,
            CmUniforms::SIZE as u64,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            true,
        )
        .unwrap();
        ubo.write(0, &uniforms.as_bytes());
        let input_bytes: Vec<u8> = inputs
            .iter()
            .flatten()
            .flat_map(|v| v.to_ne_bytes())
            .collect();
        let input = Buffer::new(
            ctx,
            input_bytes.len() as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            true,
        )
        .unwrap();
        input.write(0, &input_bytes);
        let output_size = (outputs * 16) as u64;
        let output =
            Buffer::new(ctx, output_size, vk::BufferUsageFlags::STORAGE_BUFFER, true).unwrap();
        output.write(0, &vec![0u8; outputs * 16]);

        let ubo_info = [vk::DescriptorBufferInfo {
            buffer: ubo.raw,
            offset: 0,
            range: vk::WHOLE_SIZE,
        }];
        let in_info = [vk::DescriptorBufferInfo {
            buffer: input.raw,
            offset: 0,
            range: vk::WHOLE_SIZE,
        }];
        let out_info = [vk::DescriptorBufferInfo {
            buffer: output.raw,
            offset: 0,
            range: vk::WHOLE_SIZE,
        }];
        let mut writes = vec![
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .buffer_info(&ubo_info),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(3)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&in_info),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(4)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&out_info),
        ];
        let lut_image = lut.map(|l| {
            [vk::DescriptorImageInfo {
                sampler: vk::Sampler::null(),
                image_view: l.view,
                image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            }]
        });
        let lut_sampler = lut.map(|l| {
            [vk::DescriptorImageInfo {
                sampler: l.sampler,
                image_view: vk::ImageView::null(),
                image_layout: vk::ImageLayout::UNDEFINED,
            }]
        });
        if let (Some(image), Some(sampler)) = (&lut_image, &lut_sampler) {
            writes.push(
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(1)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .image_info(image),
            );
            writes.push(
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(2)
                    .descriptor_type(vk::DescriptorType::SAMPLER)
                    .image_info(sampler),
            );
        }
        device.update_descriptor_sets(&writes, &[]);

        let mut push_bytes = Vec::new();
        push_bytes.extend(mode.to_ne_bytes());
        push_bytes.extend(tf.to_ne_bytes());
        push_bytes.extend(param.to_ne_bytes());
        push_bytes.extend((inputs.len() as i32).to_ne_bytes());
        command::one_shot(ctx, |cmd| {
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipeline);
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                layout,
                0,
                &[set],
                &[],
            );
            device.cmd_push_constants(cmd, layout, vk::ShaderStageFlags::COMPUTE, 0, &push_bytes);
            device.cmd_dispatch(cmd, (inputs.len() as u32).div_ceil(64), 1, 1);
            let barrier = [vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::HOST)
                .dst_access_mask(vk::AccessFlags2::HOST_READ)];
            device.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().memory_barriers(&barrier),
            );
        })
        .unwrap();
        let mut bytes = vec![0u8; outputs * 16];
        output.read(0, &mut bytes);
        device.destroy_descriptor_pool(pool, None);
        device.destroy_pipeline(pipeline, None);
        device.destroy_pipeline_layout(layout, None);
        device.destroy_descriptor_set_layout(set_layout, None);
        device.destroy_shader_module(module, None);
        bytes
            .as_chunks::<16>()
            .0
            .iter()
            .map(|c| {
                [0, 1, 2, 3].map(|i| f32::from_ne_bytes(c[i * 4..i * 4 + 4].try_into().unwrap()))
            })
            .collect()
    }
}

fn v4(c: [f32; 4]) -> [f64; 4] {
    c.map(f64::from)
}

/// The encoded values every transfer function is checked on, three per input.
fn tf_inputs(signed: bool) -> Vec<[f32; 4]> {
    let mut values: Vec<f32> = vec![
        0.0, 0.0005, 0.002, 0.004, 0.01, 0.017, 0.03, 0.05, 0.08, 0.1, 0.15, 0.2, 0.3, 0.4, 0.5,
        0.6, 0.7, 0.8, 0.9, 0.95, 1.0,
    ];
    if signed {
        values.extend([-0.002, -0.01, -0.05, -0.3, -0.7, -1.0]);
    }
    while !values.len().is_multiple_of(3) {
        values.push(0.25);
    }
    values.chunks(3).map(|c| [c[0], c[1], c[2], 1.0]).collect()
}

/// Transfer functions that accept negative values (mirrored around 0 or linear).
fn signed_tf(tf: TransferFunction) -> bool {
    matches!(
        tf,
        TransferFunction::ExtSrgb
            | TransferFunction::Xvycc
            | TransferFunction::Linear
            | TransferFunction::ExtLinear
    )
}

fn cm_transfer_functions_on_gpu() {
    let Some(ctx) = context() else { return };
    let uniforms = CmUniforms::from_settings(&cm_settings());
    for tf in TransferFunction::ALL {
        let inputs = tf_inputs(signed_tf(tf));
        let decoded = run_cm_check(
            &ctx,
            "cm/cm_check.comp",
            &uniforms,
            &inputs,
            inputs.len(),
            0,
            tf.as_raw(),
            0.0,
            None,
        );
        let encoded = run_cm_check(
            &ctx,
            "cm/cm_check.comp",
            &uniforms,
            &inputs,
            inputs.len(),
            1,
            tf.as_raw(),
            0.0,
            None,
        );
        for (i, input) in inputs.iter().enumerate() {
            let rgb = [input[0], input[1], input[2]].map(f64::from);
            let want_dec = cm::to_linear_rgb(rgb, tf);
            let want_enc = cm::from_linear_rgb(rgb, tf);
            for c in 0..3 {
                let what = format!("{} {:?} channel {c} of {input:?}", tf.name(), "toLinearRGB");
                assert_near(decoded[i][c] as f64, want_dec[c], 2e-6, 2e-4, &what);
                let what = format!(
                    "{} {:?} channel {c} of {input:?}",
                    tf.name(),
                    "fromLinearRGB"
                );
                assert_near(encoded[i][c] as f64, want_enc[c], 2e-6, 2e-4, &what);
            }
            assert_eq!(decoded[i][3], 1.0);
        }
    }
    // A raw value outside the enum takes the sRGB default branch.
    let inputs = tf_inputs(false);
    let out = run_cm_check(
        &ctx,
        "cm/cm_check.comp",
        &uniforms,
        &inputs,
        inputs.len(),
        0,
        42,
        0.0,
        None,
    );
    for (i, input) in inputs.iter().enumerate() {
        let want = cm::tf_inv_srgb([input[0], input[1], input[2]].map(f64::from));
        assert_near(out[i][1] as f64, want[1], 2e-6, 2e-4, "tf 42 as sRGB");
    }
}

fn cm_premultiplied_helpers_on_gpu() {
    let Some(ctx) = context() else { return };
    let uniforms = CmUniforms::from_settings(&cm_settings());
    let inputs: Vec<[f32; 4]> = vec![
        [0.25, 0.1, 0.4, 0.5],
        [0.0, 0.5, 1.0, 1.0],
        [0.0005, 0.0002, 0.0, 0.0005],
        [0.3, 0.3, 0.3, 0.0],
    ];
    for tf in TransferFunction::ALL {
        let lin = run_cm_check(
            &ctx,
            "cm/cm_check.comp",
            &uniforms,
            &inputs,
            inputs.len(),
            2,
            tf.as_raw(),
            0.0,
            None,
        );
        let enc = run_cm_check(
            &ctx,
            "cm/cm_check.comp",
            &uniforms,
            &inputs,
            inputs.len(),
            3,
            tf.as_raw(),
            0.0,
            None,
        );
        for (i, input) in inputs.iter().enumerate() {
            let want_lin = cm::to_linear(v4(*input), tf);
            let want_enc = cm::from_linear(v4(*input), tf);
            for c in 0..4 {
                assert_near(
                    lin[i][c] as f64,
                    want_lin[c],
                    1e-5,
                    5e-4,
                    &format!("toLinear {} {input:?}[{c}]", tf.name()),
                );
                assert_near(
                    enc[i][c] as f64,
                    want_enc[c],
                    1e-5,
                    5e-4,
                    &format!("fromLinear {} {input:?}[{c}]", tf.name()),
                );
            }
        }
    }
    // fromLinearNit over dstTFRange [0.005, 10000] (cd/m², premultiplied).
    let nits: Vec<[f32; 4]> = vec![
        [100.0, 203.0, 1000.0, 1.0],
        [40.0, 0.005, 80.0, 0.5],
        [10000.0, 5000.0, 1.0, 1.0],
    ];
    for tf in [
        TransferFunction::St2084Pq,
        TransferFunction::Linear,
        TransferFunction::Gamma22,
        TransferFunction::Hlg,
    ] {
        let out = run_cm_check(
            &ctx,
            "cm/cm_check.comp",
            &uniforms,
            &nits,
            nits.len(),
            4,
            tf.as_raw(),
            0.0,
            None,
        );
        for (i, input) in nits.iter().enumerate() {
            let want = cm::from_linear_nit(v4(*input), tf, [0.005f32 as f64, 10000.0]);
            for c in 0..4 {
                assert_near(
                    out[i][c] as f64,
                    want[c],
                    1e-5,
                    5e-4,
                    &format!("fromLinearNit {} {input:?}[{c}]", tf.name()),
                );
            }
        }
    }
}

fn cm_tonemap_on_gpu() {
    let Some(ctx) = context() else { return };
    let settings = cm_settings();
    let uniforms = CmUniforms::from_settings(&settings);
    let dst_xyz = settings
        .dst_primaries_2_xyz
        .map(|r| r.map(|v| v as f32 as f64));
    // Premultiplied cd/m² in the target primaries.
    let inputs: Vec<[f32; 4]> = vec![
        [200.0, 200.0, 200.0, 1.0],
        [600.0, 600.0, 600.0, 1.0],
        [1000.0, 300.0, 50.0, 1.0],
        [20.0, 900.0, 400.0, 0.8],
        [5.0, 1.0, 0.5, 1.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    for (shader, alt) in [("cm/cm_check.comp", false), ("cm/cm_check_alt.comp", true)] {
        let outputs = if alt { inputs.len() * 2 } else { inputs.len() };
        let out = run_cm_check(&ctx, shader, &uniforms, &inputs, outputs, 5, 0, 0.0, None);
        let params = tonemap_params(&settings, alt);
        for (i, input) in inputs.iter().enumerate() {
            let want = cm::tonemap(v4(*input), &dst_xyz, &params, settings.target_tf);
            // The PQ round trip (exponent 78.84 in f32) errs relative to the
            // pixel's luminance, so small channels of bright pixels get the
            // tolerance of their brightest channel.
            let scale = want[..3].iter().fold(1.0f64, |m, c| m.max(c.abs()));
            for c in 0..4 {
                assert_near(
                    out[i][c] as f64,
                    want[c],
                    0.02 + 2e-4 * scale,
                    1e-3,
                    &format!("tonemap (alt {alt}) {input:?}[{c}]"),
                );
            }
        }
    }
    // Clamp mode and the pass-through below the threshold.
    for (mode, max) in [(2, 1000.0f32), (1, 300.0)] {
        let s = CmSettings {
            tonemap_mode: mode,
            max_luminance: max,
            ..settings
        };
        let out = run_cm_check(
            &ctx,
            "cm/cm_check.comp",
            &CmUniforms::from_settings(&s),
            &inputs,
            inputs.len(),
            5,
            0,
            0.0,
            None,
        );
        for (i, input) in inputs.iter().enumerate() {
            let want = cm::tonemap(
                v4(*input),
                &dst_xyz,
                &tonemap_params(&s, false),
                s.target_tf,
            );
            for c in 0..4 {
                assert_near(
                    out[i][c] as f64,
                    want[c],
                    1e-4,
                    1e-6,
                    &format!("tonemap mode {mode} {input:?}[{c}]"),
                );
            }
        }
    }
}

/// HyperWM: the settings of an HDR output's work buffer (extended linear,
/// BT.709 primaries, cd/m² over [0, 80] per unit) receiving PQ content with a
/// 10000 cd/m² peak, tone mapped to a 1000 cd/m² panel with BT.2390.
fn bt2390_settings() -> CmSettings {
    CmSettings {
        source_tf: TransferFunction::St2084Pq,
        target_tf: TransferFunction::ExtLinear,
        src_tf_range: TfRange {
            min: 0.005,
            max: 10000.0,
        },
        dst_tf_range: TfRange {
            min: 0.0,
            max: 80.0,
        },
        src_ref_luminance: 203.0,
        dst_ref_luminance: 203.0,
        convert_matrix: color_primaries::BT2020.convert_matrix(&color_primaries::BT709),
        needs_tonemap: true,
        tonemap_mode: cm::constants::CM_TONEMAP_BT2390,
        max_luminance: 10000.0,
        dst_max_luminance: 1000.0,
        dst_primaries_2_xyz: color_primaries::BT709.to_xyz(),
        needs_sdr_mod: false,
        sdr_saturation: 1.0,
        sdr_brightness_multiplier: 1.0,
    }
}

/// HyperWM: BT.2390 tone mapping on the GPU (tonemap.glsl, mode 4): grey
/// below the knee keeps its luminance, the curve is monotonic and puts the
/// content peak on the panel's peak, a saturated BT.2020 colour keeps its hue
/// and its negative BT.709 components in the extended work buffer, and a
/// premultiplied pixel is tone mapped as its straight colour. The GPU also
/// matches the Rust counterpart.
fn cm_bt2390_tonemap_on_gpu() {
    let Some(ctx) = context() else { return };
    let settings = bt2390_settings();
    let uniforms = CmUniforms::from_settings(&settings);
    let dst_xyz = settings
        .dst_primaries_2_xyz
        .map(|r| r.map(|v| v as f32 as f64));
    let params = tonemap_params(&settings, false);

    // A grey sweep from 0 to 12000 cd/m² (beyond the peak).
    let sweep: Vec<f32> = (0..=240).map(|k| k as f32 * 50.0).collect();
    let mut inputs: Vec<[f32; 4]> = sweep.iter().map(|&v| [v, v, v, 1.0]).collect();
    let to_709 = color_primaries::BT2020.convert_matrix(&color_primaries::BT709);
    let green_y = 900.0 / color_primaries::BT2020.to_xyz()[1][1];
    let green = cm::mat3_mul_vec(&to_709, [0.0, green_y, 0.0]);
    let green_index = inputs.len();
    inputs.push([green[0] as f32, green[1] as f32, green[2] as f32, 1.0]);
    let opaque_index = inputs.len();
    inputs.push([3000.0, 1200.0, 300.0, 1.0]);
    let translucent_index = inputs.len();
    inputs.push([1500.0, 600.0, 150.0, 0.5]);

    let out = run_cm_check(
        &ctx,
        "cm/cm_check.comp",
        &uniforms,
        &inputs,
        inputs.len(),
        5,
        0,
        0.0,
        None,
    );
    for (i, input) in inputs.iter().enumerate() {
        let want = cm::tonemap(v4(*input), &dst_xyz, &params, settings.target_tf);
        let scale = want[..3].iter().fold(1.0f64, |m, c| m.max(c.abs()));
        for c in 0..4 {
            assert_near(
                out[i][c] as f64,
                want[c],
                0.02 + 2e-4 * scale,
                1e-3,
                &format!("bt2390 {input:?}[{c}]"),
            );
        }
    }

    // 1:1 below the knee (1.5 * PQ(1000) / PQ(10000) - 0.5 in PQ, about 317 cd/m²).
    let knee = cm::nits_from_pq(1.5 * cm::pq_from_nits(1000.0) - 0.5);
    let mut last = -1.0f64;
    for (i, &v) in sweep.iter().enumerate() {
        let got = out[i][1] as f64;
        if (v as f64) < knee - 1.0 {
            assert_near(
                got,
                v as f64,
                0.02,
                2e-4,
                &format!("grey {v} below the knee"),
            );
        } else {
            assert!(
                got < v as f64,
                "grey {v} above the knee is compressed: {got}"
            );
        }
        // f32 PQ round trips jitter by up to about 2.5e-4 of the value (cm_tonemap_on_gpu's tolerance), and two
        // neighbours jitter independently; the Rust counterpart's monotonicity is exact (cm::tests).
        assert!(
            got >= last - (0.04 + 5e-4 * got),
            "not monotonic at {v}: {got} < {last}"
        );
        assert!(
            got <= 1000.0 * 1.001,
            "grey {v} above the panel's peak: {got}"
        );
        last = got;
    }
    let at_peak = sweep.iter().position(|&v| v == 10000.0).unwrap();
    assert_near(
        out[at_peak][0] as f64,
        1000.0,
        0.5,
        1e-3,
        "content peak on the panel's peak",
    );

    // The saturated colour: negative red and blue kept, hue unchanged, luminance compressed.
    let g = out[green_index];
    assert!(
        g[0] < -1.0 && g[2] < -1.0,
        "BT.2020 green keeps its BT.709 negatives: {g:?}"
    );
    let hue = |c: [f64; 3]| {
        let lms = cm::mat3_mul_vec(&cm::mat3_mul(&cm::BT2020_TO_LMS, &dst_xyz), c)
            .map(|v| v / cm::constants::HDR_MAX_LUMINANCE);
        let ictcp = cm::mat3_mul_vec(&cm::ICTCP_PQ, cm::tf_pq(lms));
        ictcp[2].atan2(ictcp[1])
    };
    let got_hue = hue([g[0] as f64, g[1] as f64, g[2] as f64]);
    assert_near(
        got_hue,
        hue(green),
        2e-3,
        0.0,
        "hue of the saturated colour",
    );
    let y = |c: [f64; 3]| c[0] * dst_xyz[1][0] + c[1] * dst_xyz[1][1] + c[2] * dst_xyz[1][2];
    let y_out = y([g[0] as f64, g[1] as f64, g[2] as f64]);
    assert!(
        y_out < 900.0 && y_out > 100.0,
        "luminance follows the curve: {y_out}"
    );

    // Premultiplied: half alpha gives half the opaque result.
    let (translucent, opaque) = (out[translucent_index], out[opaque_index]);
    for c in 0..3 {
        assert_near(
            translucent[c] as f64,
            opaque[c] as f64 * 0.5,
            0.05,
            1e-3,
            &format!("premultiplied channel {c}"),
        );
    }
    assert_eq!(out[translucent_index][3], 0.5);
}

/// HyperWM: the HLG OOTF in doColorManagement on the GPU: the top of the
/// source range is the display peak; at 1000 cd/m² (system gamma 1.2) the
/// reference signal 0.75 shows at 203 cd/m² (ITU-R BT.2408), at 400 cd/m² the
/// gamma is 1.033. The GPU matches the Rust counterpart.
fn cm_hlg_ootf_on_gpu() {
    let Some(ctx) = context() else { return };
    for peak in [1000.0f32, 400.0] {
        let settings = CmSettings {
            source_tf: TransferFunction::Hlg,
            target_tf: TransferFunction::Linear,
            src_tf_range: TfRange {
                min: 0.0,
                max: peak,
            },
            dst_tf_range: TfRange { min: 0.0, max: 1.0 },
            convert_matrix: cm::IDENTITY,
            needs_tonemap: false,
            max_luminance: peak,
            dst_max_luminance: peak,
            ..bt2390_settings()
        };
        let inputs: Vec<[f32; 4]> = vec![
            [0.75, 0.75, 0.75, 1.0],
            [0.5, 0.5, 0.5, 1.0],
            [0.9, 0.4, 0.2, 1.0],
            [1.0, 1.0, 1.0, 1.0],
        ];
        let out = run_cm_check(
            &ctx,
            "cm/cm_check.comp",
            &CmUniforms::from_settings(&settings),
            &inputs,
            inputs.len(),
            6,
            0,
            1.0,
            None,
        );
        let mut params = cm_params(&settings, false, false, 1.0);
        params.tonemap = None;
        params.sdr_mod = None;
        for (i, input) in inputs.iter().enumerate() {
            let (want, _) = cm::do_color_management(v4(*input), &params);
            for c in 0..4 {
                assert_near(
                    out[i][c] as f64,
                    want[c],
                    0.01,
                    1e-4,
                    &format!("HLG at {peak} {input:?}[{c}]"),
                );
            }
        }
        if peak == 1000.0 {
            assert_near(out[0][0] as f64, 203.0, 0.5, 0.0, "HLG reference white");
        } else {
            let gamma = 1.2 + 0.42 * (0.4f64).log10();
            let scene = cm::tf_inv_hlg([0.5; 3])[0];
            assert_near(
                out[1][0] as f64,
                scene.powf(gamma) * 400.0,
                0.05,
                1e-4,
                "HLG grey at 400",
            );
        }
        // White stays the display's peak.
        assert_near(out[3][1] as f64, peak as f64, 0.05, 1e-4, "HLG white");
    }
}

/// HyperWM: the unmodified copy (USE_MIRROR) on the GPU: PQ content puts
/// 203 cd/m² at sRGB white and keeps lower levels relative to it, a highlight
/// is white with its hue kept, and SDR content (sRGB, Gamma 2.2) comes back
/// exactly as it went in, whatever the output's tone mapping does.
fn cm_capture_copy_on_gpu() {
    let Some(ctx) = context() else { return };
    // PQ content into the work buffer, tone mapped there; the copy ignores that.
    let hdr = CmSettings {
        convert_matrix: cm::IDENTITY,
        ..bt2390_settings()
    };
    let pq = |nits: f32| cm::pq_from_nits(nits as f64) as f32;
    let inputs: Vec<[f32; 4]> = vec![
        [pq(203.0), pq(203.0), pq(203.0), 1.0],
        [pq(20.0), pq(20.0), pq(20.0), 1.0],
        [pq(900.0), pq(300.0), pq(0.0), 1.0],
        [pq(4000.0), pq(4000.0), pq(4000.0), 1.0],
    ];
    let out = run_cm_check(
        &ctx,
        "cm/cm_check_alt.comp",
        &CmUniforms::from_settings(&hdr),
        &inputs,
        inputs.len() * 2,
        6,
        0,
        1.0,
        None,
    );
    let mirror = |i: usize| out[inputs.len() + i];
    for c in 0..3 {
        assert_near(
            mirror(0)[c] as f64,
            1.0,
            2e-4,
            0.0,
            "203 cd/m² is sRGB white",
        );
        assert_near(mirror(3)[c] as f64, 1.0, 2e-4, 0.0, "a highlight is white");
    }
    let want = cm::tf_srgb([20.0 / 203.0; 3])[0];
    assert_near(
        mirror(1)[0] as f64,
        want,
        2e-4,
        1e-3,
        "20 cd/m² relative to 203",
    );
    let lin = cm::tf_inv_srgb([
        mirror(2)[0] as f64,
        mirror(2)[1] as f64,
        mirror(2)[2] as f64,
    ]);
    assert_near(lin[0], 1.0, 1e-3, 0.0, "saturated highlight at white");
    assert_near(
        lin[1] / lin[0],
        1.0 / 3.0,
        2e-3,
        0.0,
        "saturated highlight keeps its hue",
    );
    let params = cm_params(&hdr, true, true, 1.0);
    for (i, input) in inputs.iter().enumerate() {
        let (_, want_mirror) = cm::do_color_management(v4(*input), &params);
        let want_mirror = want_mirror.expect("USE_MIRROR");
        for (c, want) in want_mirror.iter().enumerate() {
            assert_near(
                mirror(i)[c] as f64,
                *want,
                2e-4,
                2e-3,
                &format!("copy of PQ {input:?}[{c}]"),
            );
        }
    }

    // SDR content with SDR luminances of 203 cd/m² on the HDR output, tone mapped there: the copy is exact.
    let codes: Vec<[f32; 4]> = (0..=16)
        .map(|k| {
            let v = k as f32 / 16.0;
            [v, (1.0 - v) * 0.7, v * 0.3, 1.0]
        })
        .collect();
    for tf in [TransferFunction::Srgb, TransferFunction::Gamma22] {
        let sdr = CmSettings {
            source_tf: tf,
            src_tf_range: TfRange {
                min: 0.0,
                max: 203.0,
            },
            src_ref_luminance: 203.0,
            convert_matrix: cm::IDENTITY,
            max_luminance: 4000.0,
            dst_max_luminance: 100.0,
            ..bt2390_settings()
        };
        let out = run_cm_check(
            &ctx,
            "cm/cm_check_alt.comp",
            &CmUniforms::from_settings(&sdr),
            &codes,
            codes.len() * 2,
            6,
            0,
            1.0,
            None,
        );
        for (i, code) in codes.iter().enumerate() {
            for c in 0..4 {
                assert_near(
                    out[codes.len() + i][c] as f64,
                    code[c] as f64,
                    1e-4,
                    0.0,
                    &format!("SDR copy ({}) {code:?}[{c}]", tf.name()),
                );
            }
        }
    }
}

/// HyperWM: the unmodified copy of HLG content on the GPU: the signal 0.75
/// (HLG's reference white) is sRGB white whatever display peak the OOTF
/// used, and the GPU matches the Rust counterpart.
fn cm_capture_copy_of_hlg_on_gpu() {
    let Some(ctx) = context() else { return };
    for peak in [1000.0f32, 600.0, 400.0] {
        let settings = CmSettings {
            source_tf: TransferFunction::Hlg,
            src_tf_range: TfRange {
                min: 0.005,
                max: peak,
            },
            convert_matrix: cm::IDENTITY,
            max_luminance: peak,
            dst_max_luminance: peak,
            ..bt2390_settings()
        };
        let inputs: Vec<[f32; 4]> = vec![
            [0.75, 0.75, 0.75, 1.0],
            [0.5, 0.5, 0.5, 1.0],
            [0.9, 0.6, 0.3, 0.5],
        ];
        let out = run_cm_check(
            &ctx,
            "cm/cm_check_alt.comp",
            &CmUniforms::from_settings(&settings),
            &inputs,
            inputs.len() * 2,
            6,
            0,
            1.0,
            None,
        );
        let mirror = |i: usize| out[inputs.len() + i];
        for c in 0..3 {
            assert_near(
                mirror(0)[c] as f64,
                1.0,
                5e-4,
                0.0,
                &format!("HLG reference white at {peak} is sRGB white"),
            );
        }
        let params = cm_params(&settings, true, true, 1.0);
        for (i, input) in inputs.iter().enumerate() {
            let (_, want) = cm::do_color_management(v4(*input), &params);
            let want = want.expect("USE_MIRROR");
            for (c, want) in want.iter().enumerate() {
                assert_near(
                    mirror(i)[c] as f64,
                    *want,
                    5e-4,
                    2e-3,
                    &format!("copy of HLG at {peak} {input:?}[{c}]"),
                );
            }
        }
    }
}

fn cm_color_management_on_gpu() {
    let Some(ctx) = context() else { return };
    let settings = cm_settings();
    let uniforms = CmUniforms::from_settings(&settings);
    let inputs: Vec<[f32; 4]> = vec![
        [1.0, 1.0, 1.0, 1.0],
        [0.5, 0.5, 0.5, 1.0],
        [1.0, 0.0, 0.0, 1.0],
        [0.2, 0.7, 0.4, 1.0],
        [0.25, 0.1, 0.05, 0.5],
        [0.0, 0.0, 0.0, 1.0],
        [0.9, 0.8, 0.0, 0.25],
    ];
    for (shader, alt, mirror) in [
        ("cm/cm_check.comp", false, false),
        ("cm/cm_check_alt.comp", true, true),
    ] {
        for additional_alpha in [1.0f32, 0.6] {
            let outputs = if mirror {
                inputs.len() * 2
            } else {
                inputs.len()
            };
            let out = run_cm_check(
                &ctx,
                shader,
                &uniforms,
                &inputs,
                outputs,
                6,
                0,
                additional_alpha,
                None,
            );
            let params = cm_params(&settings, alt, mirror, additional_alpha as f64);
            for (i, input) in inputs.iter().enumerate() {
                let (want, want_mirror) = cm::do_color_management(v4(*input), &params);
                for c in 0..4 {
                    assert_near(
                        out[i][c] as f64,
                        want[c],
                        2e-4,
                        2e-3,
                        &format!(
                            "doColorManagement ({shader}, alpha {additional_alpha}) {input:?}[{c}]"
                        ),
                    );
                }
                if mirror {
                    let m = want_mirror.expect("USE_MIRROR");
                    for c in 0..4 {
                        assert_near(
                            out[inputs.len() + i][c] as f64,
                            m[c],
                            2e-4,
                            2e-3,
                            &format!("mirror {input:?}[{c}]"),
                        );
                    }
                }
            }
        }
    }
    // Linear source (no toNit), Gamma 2.2 target without tone mapping.
    let linear = CmSettings {
        source_tf: TransferFunction::Linear,
        target_tf: TransferFunction::Gamma22,
        dst_tf_range: TfRange {
            min: 0.2,
            max: 80.0,
        },
        max_luminance: 80.0,
        dst_max_luminance: 80.0,
        sdr_saturation: 1.0,
        sdr_brightness_multiplier: 1.0,
        ..settings
    };
    let nit_inputs: Vec<[f32; 4]> = vec![[80.0, 40.0, 0.2, 1.0], [10.0, 20.0, 30.0, 0.5]];
    let out = run_cm_check(
        &ctx,
        "cm/cm_check.comp",
        &CmUniforms::from_settings(&linear),
        &nit_inputs,
        nit_inputs.len(),
        6,
        0,
        1.0,
        None,
    );
    let params = cm_params(&linear, false, false, 1.0);
    for (i, input) in nit_inputs.iter().enumerate() {
        let (want, _) = cm::do_color_management(v4(*input), &params);
        for c in 0..4 {
            assert_near(
                out[i][c] as f64,
                want[c],
                2e-4,
                2e-3,
                &format!("linear source {input:?}[{c}]"),
            );
        }
    }
}

fn cm_icc_lut_on_gpu() {
    let Some(ctx) = context() else { return };
    let size = 5usize;
    let data: Vec<[f32; 3]> = (0..size * size * size)
        .map(|i| {
            let (r, g, b) = (i % size, (i / size) % size, i / (size * size));
            let n = (size - 1) as f32;
            [
                (r as f32 / n).powf(0.8),
                0.5 * g as f32 / n + 0.25 * b as f32 / n,
                1.0 - b as f32 / n,
            ]
        })
        .collect();
    let lut = Lut3d::new(&ctx, size as u32, &data);
    let settings = cm_settings();
    let uniforms = CmUniforms::from_settings_icc(&settings, size as f32);
    let inputs: Vec<[f32; 4]> = vec![
        [1.0, 1.0, 1.0, 1.0],
        [0.5, 0.25, 0.75, 1.0],
        [0.0, 0.0, 0.0, 1.0],
        [0.3, 0.6, 0.9, 0.5],
    ];
    let out = run_cm_check(
        &ctx,
        "cm/cm_check_icc.comp",
        &uniforms,
        &inputs,
        inputs.len(),
        6,
        0,
        1.0,
        Some(&lut),
    );
    let icc = IccLut { size, data: &data };
    let params = CmParams {
        icc: Some(icc),
        tonemap: None,
        sdr_mod: None,
        ..cm_params(&settings, false, false, 1.0)
    };
    // Linear filtering weights have subTexelPrecisionBits of precision.
    let weight_step = 0.5f64.powi(ctx.limits().sub_texel_precision_bits as i32);
    for (i, input) in inputs.iter().enumerate() {
        let (want, _) = cm::do_color_management(v4(*input), &params);
        for c in 0..4 {
            assert_near(
                out[i][c] as f64,
                want[c],
                1e-4 + weight_step,
                1e-3,
                &format!("ICC {input:?}[{c}]"),
            );
        }
    }
}

fn cm_gain_saturate_primaries_on_gpu() {
    let Some(ctx) = context() else { return };
    let settings = cm_settings();
    let uniforms = CmUniforms::from_settings(&settings);
    let inputs = tf_inputs(true);
    let out = run_cm_check(
        &ctx,
        "cm/cm_check.comp",
        &uniforms,
        &inputs,
        inputs.len(),
        7,
        0,
        2.5,
        None,
    );
    for (i, input) in inputs.iter().enumerate() {
        let want = cm::gain([input[0], input[1], input[2]].map(f64::from), 2.5);
        for c in 0..3 {
            assert_near(
                out[i][c] as f64,
                want[c],
                2e-6,
                2e-5,
                &format!("gain {input:?}[{c}]"),
            );
        }
    }
    let colors: Vec<[f32; 4]> = vec![[1.0, 0.0, 0.0, 1.0], [0.2, 0.5, 0.9, 0.7]];
    let dst_xyz = settings
        .dst_primaries_2_xyz
        .map(|r| r.map(|v| v as f32 as f64));
    for saturation in [0.5f32, 1.0, 1.7] {
        let out = run_cm_check(
            &ctx,
            "cm/cm_check.comp",
            &uniforms,
            &colors,
            colors.len(),
            8,
            0,
            saturation,
            None,
        );
        for (i, input) in colors.iter().enumerate() {
            let want = cm::saturate(v4(*input), &dst_xyz, saturation as f64);
            for c in 0..4 {
                assert_near(
                    out[i][c] as f64,
                    want[c],
                    2e-6,
                    2e-5,
                    &format!("saturate {saturation} {input:?}[{c}]"),
                );
            }
        }
    }
    // primaries.glsl: DCI-P3 (DCI white) to XYZ, to BT.2020 (D65, Bradford), and xy2xyz.
    let (src, dst) = (color_primaries::DCI_P3, color_primaries::BT2020);
    let xy = |a: cm::Xy, b: cm::Xy| [a.x as f32, a.y as f32, b.x as f32, b.y as f32];
    let prims = vec![
        xy(src.red, src.green),
        xy(src.blue, src.white),
        xy(dst.red, dst.green),
        xy(dst.blue, dst.white),
    ];
    let mut inputs = prims.clone();
    inputs.resize(10, [0.0; 4]);
    let out = run_cm_check(
        &ctx,
        "cm/cm_check.comp",
        &uniforms,
        &inputs,
        inputs.len(),
        9,
        0,
        0.0,
        None,
    );
    let to_xyz = src.to_xyz();
    let convert = src.convert_matrix(&dst);
    let adapt = cm::adapt_white(src.white, dst.white);
    for col in 0..3 {
        for row in 0..3 {
            assert_near(
                out[col][row] as f64,
                to_xyz[row][col],
                1e-5,
                1e-4,
                &format!("primariesToXYZ [{row}][{col}]"),
            );
            assert_near(
                out[3 + col][row] as f64,
                convert[row][col],
                1e-5,
                1e-4,
                &format!("primariesConvertMatrix [{row}][{col}]"),
            );
            assert_near(
                out[6 + col][row] as f64,
                adapt[row][col],
                1e-5,
                1e-4,
                &format!("adaptWhite [{row}][{col}]"),
            );
        }
    }
    let w = cm::xy2xyz(src.red);
    for c in 0..3 {
        assert_near(out[9][c] as f64, w[c], 1e-6, 1e-5, "xy2xyz");
    }
}

/// The colour-management render pass: a texture sampled by cm_pass.frag
/// (a surface shader with USE_CM) into a framebuffer, read back.
fn cm_render_pass_into_framebuffer() {
    let Some(ctx) = context() else { return };
    let device = ctx.device();
    let (width, height) = (4u32, 2u32);
    let texels: [[f32; 4]; 8] = [
        [1.0, 1.0, 1.0, 1.0],
        [0.5, 0.5, 0.5, 1.0],
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [0.25, 0.75, 0.5, 1.0],
        [0.125, 0.0625, 0.03125, 0.5],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let halves: Vec<[u16; 4]> = texels.iter().map(|t| t.map(f32_to_f16)).collect();
    let bytes: Vec<u8> = halves
        .iter()
        .flatten()
        .flat_map(|h| h.to_le_bytes())
        .collect();
    let texture = match Texture::from_pixels(
        &ctx,
        DRM_FORMAT_ABGR16161616F,
        width,
        height,
        width * 8,
        &bytes,
    ) {
        Ok(t) => t,
        Err(Error::Unsupported(why)) => {
            skip(&format!("half-float textures: {why}"));
            return;
        }
        Err(e) => panic!("texture: {e}"),
    };
    let framebuffer = match Framebuffer::new(&ctx, DRM_FORMAT_ABGR16161616F, width, height) {
        Ok(f) => f,
        Err(Error::Unsupported(why)) => {
            skip(&format!("half-float render targets: {why}"));
            return;
        }
        Err(e) => panic!("framebuffer: {e}"),
    };
    let settings = cm_settings();
    let uniforms = CmUniforms::from_settings(&settings);
    let alpha = 0.8f32;

    // SAFETY: valid creation infos; everything is destroyed after the GPU finished.
    unsafe {
        let vert =
            shaders::create_module(&ctx, shaders::spirv("cm/cm_pass.vert").expect("embedded"))
                .unwrap();
        let frag =
            shaders::create_module(&ctx, shaders::spirv("cm/cm_pass.frag").expect("embedded"))
                .unwrap();
        let bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(2)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
        ];
        let set_layout = device
            .create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )
            .unwrap();
        let set_layouts = [set_layout];
        let push = [vk::PushConstantRange {
            stage_flags: vk::ShaderStageFlags::FRAGMENT,
            offset: 0,
            size: 4,
        }];
        let layout = device
            .create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&set_layouts)
                    .push_constant_ranges(&push),
                None,
            )
            .unwrap();
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(vert)
                .name(c"main"),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(frag)
                .name(c"main"),
        ];
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default();
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport_state = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let blend_attachment = [vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)];
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend_attachment);
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let formats = [vk::Format::R16G16B16A16_SFLOAT];
        let mut rendering =
            vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
        let info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&assembly)
            .viewport_state(&viewport_state)
            .rasterization_state(&raster)
            .multisample_state(&multisample)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(layout)
            .push_next(&mut rendering);
        let pipeline = device
            .create_graphics_pipelines(ctx.pipeline_cache(), &[info], None)
            .map_err(|(_, e)| e)
            .unwrap()[0];

        let sizes = [
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::UNIFORM_BUFFER,
                descriptor_count: 1,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLED_IMAGE,
                descriptor_count: 1,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLER,
                descriptor_count: 1,
            },
        ];
        let pool = device
            .create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&sizes),
                None,
            )
            .unwrap();
        let set = device
            .allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(pool)
                    .set_layouts(&set_layouts),
            )
            .unwrap()[0];
        let ubo = Buffer::new(
            &ctx,
            CmUniforms::SIZE as u64,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            true,
        )
        .unwrap();
        ubo.write(0, &uniforms.as_bytes());
        let ubo_info = [vk::DescriptorBufferInfo {
            buffer: ubo.raw,
            offset: 0,
            range: vk::WHOLE_SIZE,
        }];
        let image_info = [vk::DescriptorImageInfo {
            sampler: vk::Sampler::null(),
            image_view: texture.image.view,
            image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        }];
        let sampler_info = [vk::DescriptorImageInfo {
            sampler: texture.sampler,
            image_view: vk::ImageView::null(),
            image_layout: vk::ImageLayout::UNDEFINED,
        }];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .buffer_info(&ubo_info),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(&image_info),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(2)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(&sampler_info),
        ];
        device.update_descriptor_sets(&writes, &[]);

        command::one_shot(&ctx, |cmd| {
            texture.record_acquire(cmd);
            framebuffer.begin_rendering(cmd, Some([0.0; 4]));
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                layout,
                0,
                &[set],
                &[],
            );
            device.cmd_push_constants(
                cmd,
                layout,
                vk::ShaderStageFlags::FRAGMENT,
                0,
                &alpha.to_ne_bytes(),
            );
            device.cmd_set_viewport(
                cmd,
                0,
                &[vk::Viewport {
                    x: 0.0,
                    y: 0.0,
                    width: width as f32,
                    height: height as f32,
                    min_depth: 0.0,
                    max_depth: 1.0,
                }],
            );
            device.cmd_set_scissor(
                cmd,
                0,
                &[vk::Rect2D {
                    offset: vk::Offset2D::default(),
                    extent: framebuffer.extent(),
                }],
            );
            device.cmd_draw(cmd, 3, 1, 0, 0);
            framebuffer.end_rendering(cmd);
            texture.record_release(cmd);
        })
        .unwrap();

        let mut out = vec![0u8; (width * height * 8) as usize];
        framebuffer
            .read_pixels(width * 8, &mut out)
            .expect("read back");
        let params = cm_params(&settings, false, false, alpha as f64);
        for (i, texel) in halves.iter().enumerate() {
            let input = texel.map(|h| f16_to_f32(h) as f64);
            let (want, _) = cm::do_color_management(input, &params);
            for c in 0..4 {
                let got = f16_to_f32(u16::from_le_bytes([
                    out[i * 8 + c * 2],
                    out[i * 8 + c * 2 + 1],
                ])) as f64;
                assert_near(
                    got,
                    want[c],
                    1e-3,
                    2e-3,
                    &format!("CM pass pixel {i} channel {c} (input {input:?})"),
                );
            }
        }
        device.destroy_descriptor_pool(pool, None);
        device.destroy_pipeline(pipeline, None);
        device.destroy_pipeline_layout(layout, None);
        device.destroy_descriptor_set_layout(set_layout, None);
        device.destroy_shader_module(vert, None);
        device.destroy_shader_module(frag, None);
    }
}

fn cm_shaders_are_embedded() {
    for name in [
        "cm/cm_check.comp",
        "cm/cm_check_alt.comp",
        "cm/cm_check_icc.comp",
        "cm/cm_pass.vert",
        "cm/cm_pass.frag",
    ] {
        let code = shaders::spirv(name).unwrap_or_else(|| panic!("{name} is embedded"));
        assert_eq!(code[0], shaders::SPIRV_MAGIC);
    }
}

fn main() {
    // SAFETY: first thing in main, before any other thread exists.
    let _ = unsafe { use_lavapipe() };
    run_cases(&[
        ("syncobj_signal_check_query", &syncobj_signal_check_query),
        (
            "syncobj_eventfd_becomes_readable",
            &syncobj_eventfd_becomes_readable,
        ),
        (
            "syncobj_sync_file_round_trip",
            &syncobj_sync_file_round_trip,
        ),
        ("syncobj_transfer_and_import", &syncobj_transfer_and_import),
        (
            "syncobj_support_follows_the_device_caps",
            &syncobj_support_follows_the_device_caps,
        ),
        ("cm_shaders_are_embedded", &cm_shaders_are_embedded),
        ("fence_wait_reset", &fence_wait_reset),
        ("timeline_semaphore_counts", &timeline_semaphore_counts),
        ("binary_semaphore_sync_file", &binary_semaphore_sync_file),
        (
            "timeline_semaphore_as_syncobj",
            &timeline_semaphore_as_syncobj,
        ),
        ("modifier_queries", &modifier_queries),
        ("exportable_image_round_trip", &exportable_image_round_trip),
        ("sync_files_merge", &sync_files_merge),
        ("dmabuf_implicit_sync", &dmabuf_implicit_sync),
        (
            "dmabuf_implicit_sync_with_pending_work",
            &dmabuf_implicit_sync_with_pending_work,
        ),
        (
            "export_refuses_memory_that_is_not_exportable",
            &export_refuses_memory_that_is_not_exportable,
        ),
        ("texture_from_dmabuf_memory", &texture_from_dmabuf_memory),
        (
            "framebuffer_on_dmabuf_memory",
            &framebuffer_on_dmabuf_memory,
        ),
        ("dmabuf_import_rejections", &dmabuf_import_rejections),
        (
            "texture_from_pixels_and_updates",
            &texture_from_pixels_and_updates,
        ),
        (
            "framebuffer_clear_and_read_back",
            &framebuffer_clear_and_read_back,
        ),
        (
            "framebuffer_release_sync_file",
            &framebuffer_release_sync_file,
        ),
        (
            "framebuffer_release_survives_submits_without_export",
            &framebuffer_release_survives_submits_without_export,
        ),
        (
            "cm_transfer_functions_on_gpu",
            &cm_transfer_functions_on_gpu,
        ),
        (
            "cm_premultiplied_helpers_on_gpu",
            &cm_premultiplied_helpers_on_gpu,
        ),
        ("cm_tonemap_on_gpu", &cm_tonemap_on_gpu),
        ("cm_bt2390_tonemap_on_gpu", &cm_bt2390_tonemap_on_gpu),
        ("cm_hlg_ootf_on_gpu", &cm_hlg_ootf_on_gpu),
        ("cm_capture_copy_on_gpu", &cm_capture_copy_on_gpu),
        (
            "cm_capture_copy_of_hlg_on_gpu",
            &cm_capture_copy_of_hlg_on_gpu,
        ),
        ("cm_color_management_on_gpu", &cm_color_management_on_gpu),
        ("cm_icc_lut_on_gpu", &cm_icc_lut_on_gpu),
        (
            "cm_gain_saturate_primaries_on_gpu",
            &cm_gain_saturate_primaries_on_gpu,
        ),
        (
            "cm_render_pass_into_framebuffer",
            &cm_render_pass_into_framebuffer,
        ),
    ]);
}
