// HyperWM (vulkan-core): hyperwm-vulkan's core on
// the machine's real GPU. Every test is ignored and also returns early
// unless HYPERWM_TEST_REAL_GPU=1, so `cargo test` never loads a hardware
// driver. Run with
// `HYPERWM_TEST_REAL_GPU=1 cargo test -p hyperwm-vulkan --test real_gpu -- --ignored`.
//
// They cover what lavapipe cannot show: device selection by a DRM node that
// a driver reports through VK_EXT_physical_device_drm, the dmabuf modifier
// extension, and instance creation with a driver that uses initial-exec TLS
// (the proprietary NVIDIA driver, see hyperwm_vulkan::static_tls).

use ash::vk;
use hyperwm_vulkan::testing::{DriverPolicy, driver_policy, isolate_caches, real_gpu_allowed};
use hyperwm_vulkan::{Buffer, Context, ContextOptions, DrmNode, Image, ImageDesc, shaders};

/// The first statement of every test: keeps every cache (hyperwm's pipeline
/// cache, which Context::for_drm_node writes under DriverPolicy::System, and
/// the drivers' shader caches) below the target directory, then reports
/// whether real-GPU tests may run.
fn allowed() -> bool {
    // SAFETY: every test of this target calls this first, before any code
    // that reads the environment; isolate_caches makes concurrent first
    // callers wait until the environment is set.
    unsafe {
        isolate_caches(
            &std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("vulkan-core-real-gpu-cache"),
        )
    };
    assert_eq!(
        driver_policy(),
        DriverPolicy::System,
        "real-GPU tests run under the system policy"
    );
    if !real_gpu_allowed() {
        println!("skipped: HYPERWM_TEST_REAL_GPU is not 1");
        return false;
    }
    true
}

/// The DRM nodes every hardware device reports, without opening any node.
fn reported_nodes() -> Vec<(String, Option<DrmNode>, Option<DrmNode>)> {
    let entry = hyperwm_vulkan::loader::load_entry().expect("the Vulkan loader");
    let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
    let info = vk::InstanceCreateInfo::default().application_info(&app);
    // SAFETY: plain instance creation and queries; the instance is destroyed
    // before returning.
    unsafe {
        let instance = entry.create_instance(&info, None).expect("an instance");
        let mut nodes = Vec::new();
        for pd in instance.enumerate_physical_devices().expect("devices") {
            let has_drm = instance
                .enumerate_device_extension_properties(pd)
                .expect("extensions")
                .iter()
                .any(|e| e.extension_name_as_c_str() == Ok(ash::ext::physical_device_drm::NAME));
            let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
            let mut props = vk::PhysicalDeviceProperties2::default();
            if has_drm {
                props = props.push_next(&mut drm);
            }
            instance.get_physical_device_properties2(pd, &mut props);
            let name = props
                .properties
                .device_name_as_c_str()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if props.properties.device_type == vk::PhysicalDeviceType::CPU {
                continue;
            }
            let primary = (has_drm && drm.has_primary != 0)
                .then(|| DrmNode::from_vk(drm.primary_major, drm.primary_minor))
                .flatten();
            let render = (has_drm && drm.has_render != 0)
                .then(|| DrmNode::from_vk(drm.render_major, drm.render_minor))
                .flatten();
            nodes.push((name, primary, render));
        }
        instance.destroy_instance(None);
        nodes
    }
}

#[test]
#[ignore = "real GPU: instance and device creation with the system's drivers (initial-exec TLS drivers included)"]
fn context_on_the_preferred_hardware_device() {
    if !allowed() {
        return;
    }
    let context = Context::new(&ContextOptions {
        application_name: "hyperwm-vulkan real GPU test".into(),
        ..Default::default()
    })
    .expect("a hardware Vulkan device");
    let info = context.info();
    assert_ne!(info.device_type, vk::PhysicalDeviceType::CPU);
    assert!(info.api_version >= vk::API_VERSION_1_3);
    // Work on more threads than the loading one: the driver's thread-local
    // block must not overwrite neighbouring memory on any of them.
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let buffer =
                    Buffer::new(&context, 4096, vk::BufferUsageFlags::TRANSFER_DST, true).unwrap();
                buffer.write(0, &[0x5a; 4096]);
                let mut back = [0u8; 4096];
                buffer.read(0, &mut back);
                assert!(back.iter().all(|&b| b == 0x5a));
            });
        }
    });
    context.wait_idle().unwrap();
}

#[test]
#[ignore = "real GPU: selection by the DRM node a driver reports (VK_EXT_physical_device_drm)"]
fn device_selection_by_reported_drm_node() {
    if !allowed() {
        return;
    }
    let nodes = reported_nodes();
    let Some((name, primary, render)) = nodes
        .into_iter()
        .find(|(_, p, r)| p.is_some() || r.is_some())
    else {
        println!("skipped: no hardware device reports DRM nodes");
        return;
    };
    for node in [primary, render].into_iter().flatten() {
        let context = Context::new(&ContextOptions {
            drm_node: Some(node),
            ..Default::default()
        })
        .expect("the device of the node");
        assert_eq!(context.info().name, name);
        assert!(context.info().has_node(node));
        assert!(context.extensions().physical_device_drm);
    }
    if let Some(render) = render {
        let a = Context::for_drm_node(render).unwrap();
        let b = Context::for_drm_node(render).unwrap();
        assert!(a.same_device(&b));
        if let Some(primary) = primary {
            assert!(
                Context::for_drm_node(primary).unwrap().same_device(&a),
                "one context per GPU"
            );
        }
    }
}

#[test]
#[ignore = "real GPU: dmabuf extensions with DRM format modifiers"]
fn hardware_device_offers_dmabuf_modifiers() {
    if !allowed() {
        return;
    }
    let context = Context::new(&ContextOptions {
        require_dmabuf: true,
        ..Default::default()
    })
    .expect("a device with dmabuf memory");
    let extensions = context.extensions();
    assert!(extensions.dmabuf);
    assert!(
        extensions.drm_format_modifier,
        "hardware drivers offer VK_EXT_image_drm_format_modifier"
    );
    assert!(context.drm_format_modifier().is_some());
    assert!(context.external_memory_fd().is_some());
}

/// Creates (and destroys) a graphics pipeline from the crate's shaders,
/// which fills the pipeline cache.
fn build_pipeline(context: &Context) {
    let device = context.device();
    let vertex =
        shaders::create_module(context, shaders::spirv("fullscreen.vert").unwrap()).unwrap();
    let fragment = shaders::create_module(context, shaders::spirv("solid.frag").unwrap()).unwrap();
    // SAFETY: valid creation infos on this device; everything is destroyed
    // before returning and nothing was submitted.
    unsafe {
        let ranges = [vk::PushConstantRange {
            stage_flags: vk::ShaderStageFlags::FRAGMENT,
            offset: 0,
            size: 16,
        }];
        let layout = device
            .create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&ranges),
                None,
            )
            .unwrap();
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(vertex)
                .name(c"main"),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(fragment)
                .name(c"main"),
        ];
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default();
        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default().line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let attachments = [vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)];
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&attachments);
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let formats = [vk::Format::B8G8R8A8_UNORM];
        let mut rendering =
            vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
        let info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&input_assembly)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&multisample)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(layout)
            .push_next(&mut rendering);
        let pipeline = device
            .create_graphics_pipelines(context.pipeline_cache(), &[info], None)
            .map_err(|(_, e)| e)
            .unwrap()[0];
        device.destroy_pipeline(pipeline, None);
        device.destroy_pipeline_layout(layout, None);
        device.destroy_shader_module(vertex, None);
        device.destroy_shader_module(fragment, None);
    }
}

#[test]
#[ignore = "real GPU: pipeline cache data written and loaded back by the hardware driver"]
fn pipeline_cache_round_trip_on_hardware() {
    if !allowed() {
        return;
    }
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("vulkan-core-real-gpu")
        .join("pipeline-cache.bin");
    let _ = std::fs::remove_file(&path);
    let options = ContextOptions {
        pipeline_cache_path: Some(path.clone()),
        ..Default::default()
    };
    let context = Context::new(&options).unwrap();
    // SAFETY: the cache belongs to the device.
    let empty = unsafe {
        context
            .device()
            .get_pipeline_cache_data(context.pipeline_cache())
            .unwrap()
    };
    build_pipeline(&context);
    context.save_pipeline_cache().unwrap();
    let data = std::fs::read(&path).unwrap();
    let info = context.info().clone();
    assert!(hyperwm_vulkan::pipeline_cache::header_matches(
        &data,
        info.vendor_id,
        info.device_id,
        &info.pipeline_cache_uuid
    ));
    drop(context);
    let reloaded = Context::new(&options).expect("the saved cache is accepted");
    // SAFETY: as above.
    let initial = unsafe {
        reloaded
            .device()
            .get_pipeline_cache_data(reloaded.pipeline_cache())
            .unwrap()
    };
    if data.len() > empty.len() {
        assert!(
            initial.len() > empty.len(),
            "the saved pipelines were loaded"
        );
    } else {
        println!("skipped: this driver keeps no pipeline data in its cache");
    }
}

#[test]
#[ignore = "real GPU: images with DRM format modifier tiling and exportable linear images"]
fn modifier_tiling_and_exportable_images_on_hardware() {
    if !allowed() {
        return;
    }
    let context = Context::new(&ContextOptions {
        require_dmabuf: true,
        ..Default::default()
    })
    .unwrap();
    let format = vk::Format::B8G8R8A8_UNORM;
    let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
        | vk::ImageUsageFlags::SAMPLED
        | vk::ImageUsageFlags::TRANSFER_SRC;
    let linear = Image::new(
        &context,
        &ImageDesc {
            tiling: vk::ImageTiling::LINEAR,
            exportable: true,
            ..ImageDesc::new(256, 64, format, vk::ImageUsageFlags::TRANSFER_SRC)
        },
    )
    .expect("an exportable linear image");
    assert_eq!(linear.modifier, Some(hyperwm_drm::DRM_FORMAT_MOD_LINEAR));
    assert!(linear.allocation().unwrap().dedicated);

    if context.drm_format_modifier().is_none() {
        println!("skipped: VK_EXT_image_drm_format_modifier");
        return;
    }
    // The modifiers the driver offers for the format with these features.
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
    let mut properties = vk::FormatProperties2::default().push_next(&mut list);
    // SAFETY: plain queries; the second call has room for `count` entries.
    let modifiers: Vec<u64> = unsafe {
        context.instance().get_physical_device_format_properties2(
            context.physical_device(),
            format,
            &mut properties,
        );
        let count = list.drm_format_modifier_count as usize;
        let mut entries = vec![vk::DrmFormatModifierPropertiesEXT::default(); count];
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default()
            .drm_format_modifier_properties(&mut entries);
        let mut properties = vk::FormatProperties2::default().push_next(&mut list);
        context.instance().get_physical_device_format_properties2(
            context.physical_device(),
            format,
            &mut properties,
        );
        entries
            .iter()
            .filter(|e| {
                e.drm_format_modifier_plane_count == 1
                    && e.drm_format_modifier_tiling_features.contains(
                        vk::FormatFeatureFlags::COLOR_ATTACHMENT
                            | vk::FormatFeatureFlags::SAMPLED_IMAGE
                            | vk::FormatFeatureFlags::TRANSFER_SRC,
                    )
            })
            .map(|e| e.drm_format_modifier)
            .collect()
    };
    assert!(
        !modifiers.is_empty(),
        "the driver offers single-plane modifiers for {format:?}"
    );
    let desc = ImageDesc {
        tiling: vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT,
        modifiers: modifiers.clone(),
        exportable: true,
        ..ImageDesc::new(256, 64, format, usage)
    };
    let image = Image::new(&context, &desc).expect("an image with a driver-chosen modifier");
    let chosen = image
        .modifier
        .expect("modifier tiling reports the chosen modifier");
    assert!(modifiers.contains(&chosen));
    assert_ne!(image.view, vk::ImageView::null());
}
