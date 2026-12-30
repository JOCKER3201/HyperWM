// HyperWM (vulkan-interop): the interop paths that
// lavapipe cannot show, on the real GPU. Every test is ignored and also
// returns at once unless HYPERWM_TEST_REAL_GPU=1, so a plain `cargo test`
// never loads a hardware driver:
//
//     HYPERWM_TEST_REAL_GPU=1 cargo test -p hyperwm-vulkan --test interop_real_gpu -- --ignored
//
// Covered here: VK_EXT_image_drm_format_modifier (vendor modifiers, several
// memory planes, the driver's modifier choice), sync_file export of pending
// work and its import, timeline semaphores shared with DRM syncobjs, the
// render node's syncobj capability, and implicit sync on dmabufs with pending
// work (tests/pending_work).

use std::os::fd::{AsFd, OwnedFd};
use std::time::Duration;

use hyperwm_drm::{DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888};
use hyperwm_vulkan::sync::{ALREADY_SIGNALLED, wait_sync_file};
use hyperwm_vulkan::testing::real_gpu_allowed;
use hyperwm_vulkan::{
    BinarySemaphore, Context, ContextOptions, DrmSyncobjTimeline, Error, Fence, Framebuffer, Image,
    SyncobjSupport, Texture, TimelineSemaphore, command, vk,
};

mod pending_work;

/// The real GPU's context (the first discrete, then integrated device), or
/// `None` without HYPERWM_TEST_REAL_GPU=1. Every test isolates the driver
/// caches below the target directory before calling this.
fn real_context() -> Option<Context> {
    if !real_gpu_allowed() {
        println!("skipped: HYPERWM_TEST_REAL_GPU is not 1");
        return None;
    }
    let options = ContextOptions {
        application_name: "hyperwm-vulkan interop (real GPU)".into(),
        require_dmabuf: true,
        ..Default::default()
    };
    Some(Context::new(&options).expect("a context on the real GPU"))
}

/// The device's render node, opened read-write (no DRM master involved).
fn open_render_node(ctx: &Context) -> Option<OwnedFd> {
    let node = ctx.info().render_node?;
    let path = format!("/dev/dri/renderD{}", node.minor());
    rustix::fs::open(
        path.as_str(),
        rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .ok()
}

const USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw()
        | vk::ImageUsageFlags::SAMPLED.as_raw()
        | vk::ImageUsageFlags::TRANSFER_SRC.as_raw(),
);

/// Renders red into an exported image through a dmabuf import and reads it
/// back through a second import.
fn round_trip(ctx: &Context, image: &Image, width: u32, height: u32) {
    let dmabuf = image.export_dmabuf().expect("export");
    assert_eq!(dmabuf.modifier, image.modifier.expect("modifier"));
    let planes = dmabuf.plane_refs();
    let desc = dmabuf.as_import(&planes);
    let framebuffer = Framebuffer::from_dmabuf(ctx, &desc).expect("framebuffer on the dmabuf");
    framebuffer.clear([1.0, 0.0, 0.0, 1.0]).expect("clear");
    let texture = Texture::from_dmabuf(ctx, &desc).expect("texture on the dmabuf");
    let mut out = vec![0u8; (width * height * 4) as usize];
    match texture.read_pixels(width * 4, &mut out) {
        Ok(()) => assert!(
            out.chunks(4).all(|p| p == [0, 0, 255, 255]),
            "modifier {:#x}: {:?}",
            dmabuf.modifier,
            &out[..8]
        ),
        Err(Error::Unsupported(why)) => println!(
            "skipped: read-back with modifier {:#x}: {why}",
            dmabuf.modifier
        ),
        Err(e) => panic!("read back: {e}"),
    }
}

#[test]
#[ignore = "real GPU: VK_EXT_image_drm_format_modifier export and import with the driver's modifiers"]
fn real_gpu_modifier_round_trips() {
    // SAFETY: every test of this target runs this first, before any code
    // that reads the environment; isolate_caches makes concurrent first
    // callers wait until the environment is set.
    unsafe {
        hyperwm_vulkan::testing::isolate_caches(
            &std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join("vulkan-interop-real-gpu-cache"),
        )
    }
    let Some(ctx) = real_context() else { return };
    assert!(
        ctx.extensions().drm_format_modifier,
        "a real GPU driver offers VK_EXT_image_drm_format_modifier"
    );
    let (width, height) = (256u32, 128u32);
    let modifiers = ctx.format_modifiers(DRM_FORMAT_ARGB8888, USAGE);
    assert!(!modifiers.is_empty());
    for m in &modifiers {
        println!(
            "ARGB8888 modifier {:#018x}: {} plane(s), {:?}",
            m.modifier, m.plane_count, m.features
        );
        let image = match Image::new_exportable(
            &ctx,
            width,
            height,
            DRM_FORMAT_ARGB8888,
            &[m.modifier],
            USAGE,
        ) {
            Ok(image) => image,
            Err(Error::Unsupported(why)) => {
                println!(
                    "skipped: modifier {:#x} is not exportable: {why}",
                    m.modifier
                );
                continue;
            }
            Err(e) => panic!("new_exportable({:#x}): {e}", m.modifier),
        };
        let dmabuf = image.export_dmabuf().expect("export");
        assert_eq!(dmabuf.planes.len() as u32, m.plane_count);
        round_trip(&ctx, &image, width, height);
    }
    // The driver picks from the whole list.
    let all: Vec<u64> = modifiers.iter().map(|m| m.modifier).collect();
    let image = Image::new_exportable(&ctx, width, height, DRM_FORMAT_XRGB8888, &all, USAGE)
        .expect("any modifier");
    assert!(all.contains(&image.modifier.unwrap()));
    // The export names the fourcc the image was made as, not ARGB8888 (same Vulkan format).
    assert_eq!(
        image.export_dmabuf().expect("export").fourcc,
        DRM_FORMAT_XRGB8888
    );
    // Linear is always offered for scanout and multi-GPU copies.
    let linear = Image::new_exportable(
        &ctx,
        width,
        height,
        DRM_FORMAT_ARGB8888,
        &[DRM_FORMAT_MOD_LINEAR],
        USAGE,
    )
    .expect("linear");
    round_trip(&ctx, &linear, width, height);
}

#[test]
#[ignore = "real GPU: disjoint dmabuf imports (planes in different buffers, a multi-plane modifier with VK_FORMAT_FEATURE_2_DISJOINT_BIT)"]
fn real_gpu_disjoint_import() {
    // SAFETY: every test of this target runs this first, before any code
    // that reads the environment; isolate_caches makes concurrent first
    // callers wait until the environment is set.
    unsafe {
        hyperwm_vulkan::testing::isolate_caches(
            &std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join("vulkan-interop-real-gpu-cache"),
        )
    }
    let Some(ctx) = real_context() else { return };
    let (width, height) = (256u32, 128u32);
    let usage = vk::ImageUsageFlags::SAMPLED;
    let Some(m) = ctx
        .format_modifiers(DRM_FORMAT_ARGB8888, usage)
        .into_iter()
        .find(|m| m.plane_count > 1 && m.features.contains(vk::FormatFeatureFlags2::DISJOINT))
    else {
        println!("skipped: no ARGB8888 modifier with several memory planes allows disjoint images");
        return;
    };
    // Plane 0 from one exported image, the other planes from a second one:
    // the planes now live in different buffers.
    let a = Image::new_exportable(
        &ctx,
        width,
        height,
        DRM_FORMAT_ARGB8888,
        &[m.modifier],
        usage,
    )
    .unwrap()
    .export_dmabuf()
    .unwrap();
    let b = Image::new_exportable(
        &ctx,
        width,
        height,
        DRM_FORMAT_ARGB8888,
        &[m.modifier],
        usage,
    )
    .unwrap()
    .export_dmabuf()
    .unwrap();
    let mut planes = a.plane_refs();
    for (i, plane) in b.plane_refs().into_iter().enumerate().skip(1) {
        planes[i] = plane;
    }
    let desc = a.as_import(&planes);
    assert!(
        matches!(
            Image::import_dmabuf(&ctx, &desc, usage),
            Err(Error::Unsupported(_))
        ),
        "an Image cannot own several memory objects"
    );
    let texture = Texture::from_dmabuf(&ctx, &desc).expect("disjoint texture");
    assert!(texture.is_disjoint());
}

#[test]
#[ignore = "real GPU: sync_file export of pending work and import (VK_KHR_external_semaphore_fd SYNC_FD)"]
fn real_gpu_sync_file_export_import() {
    // SAFETY: every test of this target runs this first, before any code
    // that reads the environment; isolate_caches makes concurrent first
    // callers wait until the environment is set.
    unsafe {
        hyperwm_vulkan::testing::isolate_caches(
            &std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join("vulkan-interop-real-gpu-cache"),
        )
    }
    let Some(ctx) = real_context() else { return };
    assert!(BinarySemaphore::sync_file_supported(&ctx));
    // Work that waits for a timeline value the CPU sets later stays pending.
    let gate = TimelineSemaphore::new(&ctx, 0).unwrap();
    let exported = BinarySemaphore::new(&ctx, true).unwrap();
    let waits = [vk::SemaphoreSubmitInfo::default()
        .semaphore(gate.raw)
        .value(1)
        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
    let signals = [vk::SemaphoreSubmitInfo::default()
        .semaphore(exported.raw)
        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
    let submit = vk::SubmitInfo2::default()
        .wait_semaphore_infos(&waits)
        .signal_semaphore_infos(&signals);
    ctx.graphics_queue()
        .submit(&[submit], vk::Fence::null())
        .unwrap();
    gate.signal(1).unwrap();
    let sync_file = match exported.export_sync_file() {
        Ok(fd) => fd,
        Err(Error::Unsupported(why)) if why == ALREADY_SIGNALLED => {
            println!("skipped: the driver finished the work before the export");
            return;
        }
        Err(e) => panic!("export: {e}"),
    };
    assert!(wait_sync_file(sync_file.as_fd(), Some(Duration::from_secs(5))).unwrap());
    let imported = BinarySemaphore::new(&ctx, false).unwrap();
    imported.import_sync_file(sync_file).unwrap();
    let fence = Fence::new(&ctx, false).unwrap();
    let waits = [vk::SemaphoreSubmitInfo::default()
        .semaphore(imported.raw)
        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
    let submit = vk::SubmitInfo2::default().wait_semaphore_infos(&waits);
    ctx.graphics_queue().submit(&[submit], fence.raw).unwrap();
    assert!(fence.wait(Some(Duration::from_secs(5))).unwrap());
}

#[test]
#[ignore = "real GPU: timeline semaphores shared with DRM syncobjs on the render node"]
fn real_gpu_timeline_semaphore_and_syncobj() {
    // SAFETY: every test of this target runs this first, before any code
    // that reads the environment; isolate_caches makes concurrent first
    // callers wait until the environment is set.
    unsafe {
        hyperwm_vulkan::testing::isolate_caches(
            &std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join("vulkan-interop-real-gpu-cache"),
        )
    }
    let Some(ctx) = real_context() else { return };
    if !TimelineSemaphore::syncobj_supported(&ctx) {
        println!("skipped: the driver cannot export timeline semaphores as opaque fds");
        return;
    }
    let Some(drm) = open_render_node(&ctx) else {
        println!("skipped: the device reports no render node");
        return;
    };
    // Vulkan -> syncobj.
    let semaphore = TimelineSemaphore::new_exportable(&ctx, 0).unwrap();
    let fd = semaphore.export_syncobj().unwrap();
    let timeline =
        DrmSyncobjTimeline::import(drm.as_fd(), fd.as_fd()).expect("the opaque fd is a syncobj fd");
    semaphore.signal(5).unwrap();
    assert!(timeline.wait(5, Some(Duration::from_secs(5))).unwrap());
    timeline.signal(7).unwrap();
    assert!(semaphore.wait(7, Some(Duration::from_secs(5))).unwrap());
    // syncobj -> Vulkan, and a point moved through a sync_file.
    let other = DrmSyncobjTimeline::create(drm.as_fd()).unwrap();
    let imported = TimelineSemaphore::import_syncobj(&ctx, other.export().unwrap()).unwrap();
    other.signal(3).unwrap();
    assert!(imported.wait(3, Some(Duration::from_secs(5))).unwrap());
    let sync_file = timeline.export_sync_file(7).unwrap();
    other.import_sync_file(9, sync_file.as_fd()).unwrap();
    assert!(imported.wait(9, Some(Duration::from_secs(5))).unwrap());
}

#[test]
#[ignore = "real GPU: a framebuffer's release sync_file attached to a DRM syncobj point"]
fn real_gpu_framebuffer_release_into_syncobj() {
    // SAFETY: every test of this target runs this first, before any code
    // that reads the environment; isolate_caches makes concurrent first
    // callers wait until the environment is set.
    unsafe {
        hyperwm_vulkan::testing::isolate_caches(
            &std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join("vulkan-interop-real-gpu-cache"),
        )
    }
    let Some(ctx) = real_context() else { return };
    let Some(drm) = open_render_node(&ctx) else {
        println!("skipped: the device reports no render node");
        return;
    };
    let framebuffer = Framebuffer::new(&ctx, DRM_FORMAT_XRGB8888, 512, 512).unwrap();
    let pool = command::CommandPool::new(&ctx, ctx.graphics_queue().family()).unwrap();
    let cmd = pool.allocate().unwrap();
    // SAFETY: a fresh primary command buffer of this device.
    unsafe {
        ctx.device()
            .begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default())
            .unwrap()
    };
    framebuffer.begin_rendering(cmd, Some([0.0, 1.0, 0.0, 1.0]));
    framebuffer.end_rendering(cmd);
    // SAFETY: recording command buffer.
    unsafe { ctx.device().end_command_buffer(cmd).unwrap() };
    let fence = Fence::new(&ctx, false).unwrap();
    framebuffer.submit(cmd, &[], fence.raw).unwrap();
    let timeline = DrmSyncobjTimeline::create(drm.as_fd()).unwrap();
    match framebuffer.export_release_sync_file().unwrap() {
        Some(sync_file) => {
            timeline.import_sync_file(1, sync_file.as_fd()).unwrap();
            assert!(timeline.wait(1, Some(Duration::from_secs(5))).unwrap());
        }
        None => println!("skipped: the release was already signalled at export"),
    }
    assert!(fence.wait(Some(Duration::from_secs(5))).unwrap());
    pool.free(&[cmd]);
}

#[test]
#[ignore = "real GPU: implicit sync on dmabufs with pending work (DMA_BUF_IOCTL_EXPORT_SYNC_FILE and DMA_BUF_IOCTL_IMPORT_SYNC_FILE)"]
fn real_gpu_implicit_sync_with_pending_work() {
    // SAFETY: every test of this target runs this first, before any code
    // that reads the environment; isolate_caches makes concurrent first
    // callers wait until the environment is set.
    unsafe {
        hyperwm_vulkan::testing::isolate_caches(
            &std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join("vulkan-interop-real-gpu-cache"),
        )
    }
    let Some(ctx) = real_context() else { return };
    if let Err(why) = pending_work::implicit_sync_with_pending_work(&ctx) {
        println!("skipped: {why}");
    }
}

#[test]
#[ignore = "real GPU: the render node's syncobj capability (DRM_CAP_SYNCOBJ, DRM_CAP_SYNCOBJ_TIMELINE)"]
fn real_gpu_syncobj_support_on_the_render_node() {
    // SAFETY: as in every test of this target.
    unsafe {
        hyperwm_vulkan::testing::isolate_caches(
            &std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join("vulkan-interop-real-gpu-cache"),
        )
    }
    let Some(ctx) = real_context() else { return };
    let Some(node) = open_render_node(&ctx) else {
        println!("skipped: the device reports no render node that can be opened");
        return;
    };
    let support = SyncobjSupport::query(node.as_fd());
    println!("syncobj support of the render node: {support:?}");
    assert!(
        support.binary || !support.timeline,
        "a timeline syncobj driver has binary syncobjs"
    );
    assert_eq!(
        DrmSyncobjTimeline::supported(node.as_fd()),
        support.timeline
    );
    if support.timeline {
        let timeline = DrmSyncobjTimeline::create(node.as_fd()).expect("a timeline syncobj");
        timeline.signal(1).expect("signal");
        assert!(timeline.check(1, false).expect("check"));
    }
}
