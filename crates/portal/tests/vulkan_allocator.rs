// HyperWM test of the portal's dmabuf allocator. Runs on
// lavapipe only (hyperwm-vulkan's test policy); a real GPU is never
// selected. Expected values: a linear XRGB8888 buffer has one plane whose
// stride holds a row of 4-byte pixels (DRM fourcc and modifier semantics).

use hyperwm_drm::{DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888};
use hyperwm_portal::shared::dmabuf_allocator::{IDmabufAllocator, VulkanAllocator};
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, skip, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions};

fn allocator() -> Option<(VulkanAllocator, Context)> {
    if !lavapipe_or_skip() {
        return None;
    }
    let options = ContextOptions {
        application_name: "hyperwm-portal allocator".into(),
        allow_software: true,
        ..Default::default()
    };
    let context = Context::new(&options).expect("a lavapipe context");
    if !context.extensions().dmabuf {
        skip("VK_EXT_external_memory_dma_buf");
        return None;
    }
    Some((VulkanAllocator::with_context(context.clone()), context))
}

fn linear_buffers_export_one_plane() {
    let Some((allocator, _)) = allocator() else {
        return;
    };
    let bo = allocator
        .create(64, 32, DRM_FORMAT_XRGB8888, Some(&[DRM_FORMAT_MOD_LINEAR]))
        .expect("a linear XRGB8888 buffer");
    assert_eq!(
        (bo.width, bo.height, bo.format),
        (64, 32, DRM_FORMAT_XRGB8888)
    );
    assert_eq!(bo.modifier, DRM_FORMAT_MOD_LINEAR);
    assert_eq!(bo.planes.len(), 1);
    assert!(bo.planes[0].stride >= 64 * 4);
    assert!(rustix::fs::fstat(&bo.planes[0].fd).is_ok());
    assert!(allocator.plane_count(DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR) >= 1);
}

fn the_drivers_choice_is_a_real_modifier() {
    let Some((allocator, _)) = allocator() else {
        return;
    };
    let bo = allocator
        .create(16, 16, DRM_FORMAT_XRGB8888, None)
        .expect("an XRGB8888 buffer of the driver's choice");
    assert_ne!(bo.modifier, DRM_FORMAT_MOD_INVALID);
}

fn unknown_modifiers_fail() {
    let Some((allocator, _)) = allocator() else {
        return;
    };
    assert!(
        allocator
            .create(16, 16, DRM_FORMAT_XRGB8888, Some(&[0x00ff_0000_dead_beef]))
            .is_none()
    );
    assert!(allocator.plane_count(DRM_FORMAT_XRGB8888, 0x00ff_0000_dead_beef) <= 0);
}

fn devices_match_by_node() {
    let Some((allocator, context)) = allocator() else {
        return;
    };
    // 0:0 is no DRM node of any device.
    assert!(!allocator.device_matches(0));
    match context.info().render_node.or(context.info().primary_node) {
        Some(node) => assert!(allocator.device_matches(node.dev_t())),
        None => skip("the device reports no DRM node"),
    }
}

fn main() {
    // SAFETY: first thing in main, before any other thread exists.
    let _ = unsafe { use_lavapipe() };
    run_cases(&[
        (
            "linear_buffers_export_one_plane",
            &linear_buffers_export_one_plane,
        ),
        (
            "the_drivers_choice_is_a_real_modifier",
            &the_drivers_choice_is_a_real_modifier,
        ),
        ("unknown_modifiers_fail", &unknown_modifiers_fail),
        ("devices_match_by_node", &devices_match_by_node),
    ]);
}
