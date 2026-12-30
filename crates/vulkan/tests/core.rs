// HyperWM: hyperwm-vulkan's core on Mesa's lavapipe
// (vulkan-core). `harness = false`: `main` selects lavapipe before any
// instance exists (hyperwm_vulkan::testing::use_lavapipe) and runs the cases
// in order with hyperwm_vulkan::testing::run_cases. Without lavapipe every
// case prints `skipped: lavapipe not installed` and passes.
//
// Expected values come from the Vulkan specification (format layouts,
// pipeline cache header), the kernel uapi drm_fourcc.h (the bit layout of
// every DRM format, quoted below) and lavapipe's documented identity
// (VK_DRIVER_ID_MESA_LLVMPIPE, a CPU device).

use std::ffi::c_void;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ash::vk;
use hyperwm_drm::{DrmDeviceHook, DrmRoots, drm_hook_register};
use hyperwm_vulkan::format::{self, FormatInfo};
use hyperwm_vulkan::image::COLOR_RANGE;
use hyperwm_vulkan::memory::{DedicatedTo, MemoryRequest, MemoryStats, ResourceKind};
use hyperwm_vulkan::pipeline_cache::{self, HEADER_VERSION_ONE, HEADER_VERSION_ONE_SIZE};
use hyperwm_vulkan::testing::{self, DriverPolicy};
use hyperwm_vulkan::{
    Buffer, CommandPool, Context, ContextOptions, DrmNode, Error, Image, ImageDesc, command,
    shaders,
};

// ---------------------------------------------------------------------------
// Helpers

fn options() -> ContextOptions {
    ContextOptions {
        application_name: "hyperwm-vulkan core test".to_owned(),
        allow_software: true,
        ..Default::default()
    }
}

fn lavapipe_context() -> Context {
    Context::new(&options()).expect("a context on lavapipe")
}

fn tmp_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("vulkan-core")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the test directory");
    dir
}

/// An image layout transition with a full pipeline dependency (tests favour
/// simplicity over overlap).
fn transition(
    context: &Context,
    cb: vk::CommandBuffer,
    image: vk::Image,
    old: vk::ImageLayout,
    new: vk::ImageLayout,
) {
    let barrier = [vk::ImageMemoryBarrier2::default()
        .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
        .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
        .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
        .dst_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE)
        .old_layout(old)
        .new_layout(new)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .image(image)
        .subresource_range(COLOR_RANGE)];
    let dependency = vk::DependencyInfo::default().image_memory_barriers(&barrier);
    // SAFETY: recording into a command buffer of this device.
    unsafe { context.device().cmd_pipeline_barrier2(cb, &dependency) };
}

/// Whether `f` panics, without printing the expected panic message.
fn panics(f: impl FnOnce()) -> bool {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    std::panic::set_hook(hook);
    result.is_err()
}

fn whole_image_copy(width: u32, height: u32) -> vk::BufferImageCopy {
    vk::BufferImageCopy {
        buffer_offset: 0,
        buffer_row_length: 0,
        buffer_image_height: 0,
        image_subresource: vk::ImageSubresourceLayers {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            mip_level: 0,
            base_array_layer: 0,
            layer_count: 1,
        },
        image_offset: vk::Offset3D::default(),
        image_extent: vk::Extent3D {
            width,
            height,
            depth: 1,
        },
    }
}

/// Copies an image in `layout` into a new host-visible buffer and returns
/// its bytes (tightly packed rows of `bytes_per_pixel`).
fn read_back(
    context: &Context,
    image: &Image,
    layout: vk::ImageLayout,
    bytes_per_pixel: u32,
) -> Vec<u8> {
    let size = u64::from(image.extent.width * image.extent.height * bytes_per_pixel);
    let buffer = Buffer::new(context, size, vk::BufferUsageFlags::TRANSFER_DST, true).unwrap();
    command::one_shot(context, |cb| {
        transition(
            context,
            cb,
            image.raw,
            layout,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        );
        // SAFETY: recording; the image is in TRANSFER_SRC_OPTIMAL.
        unsafe {
            context.device().cmd_copy_image_to_buffer(
                cb,
                image.raw,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                buffer.raw,
                &[whole_image_copy(image.extent.width, image.extent.height)],
            )
        };
    })
    .unwrap();
    let mut out = vec![0u8; size as usize];
    buffer.read(0, &mut out);
    out
}

/// Uploads tightly packed pixels into an image in `UNDEFINED` layout and
/// leaves it in `SHADER_READ_ONLY_OPTIMAL`.
fn upload(context: &Context, image: &Image, pixels: &[u8]) {
    let buffer = Buffer::new(
        context,
        pixels.len() as u64,
        vk::BufferUsageFlags::TRANSFER_SRC,
        true,
    )
    .unwrap();
    buffer.write(0, pixels);
    command::one_shot(context, |cb| {
        transition(
            context,
            cb,
            image.raw,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        );
        // SAFETY: recording; the image is in TRANSFER_DST_OPTIMAL.
        unsafe {
            context.device().cmd_copy_buffer_to_image(
                cb,
                buffer.raw,
                image.raw,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[whole_image_copy(image.extent.width, image.extent.height)],
            )
        };
        transition(
            context,
            cb,
            image.raw,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        );
    })
    .unwrap();
}

/// A graphics pipeline from the crate's shaders for dynamic rendering into
/// one colour attachment of `format`, with dynamic viewport and scissor.
struct Pipeline {
    context: Context,
    layout: vk::PipelineLayout,
    raw: vk::Pipeline,
    set_layout: vk::DescriptorSetLayout,
}

impl Pipeline {
    fn new(context: &Context, fragment: &str, format: vk::Format) -> Pipeline {
        let device = context.device();
        let vertex =
            shaders::create_module(context, shaders::spirv("fullscreen.vert").unwrap()).unwrap();
        let fragment_module =
            shaders::create_module(context, shaders::spirv(fragment).unwrap()).unwrap();
        let bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
        ];
        let set_layout_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        // SAFETY: valid creation infos; the modules are destroyed after the
        // pipeline exists.
        unsafe {
            let set_layout = device
                .create_descriptor_set_layout(&set_layout_info, None)
                .unwrap();
            let ranges = [vk::PushConstantRange {
                stage_flags: vk::ShaderStageFlags::FRAGMENT,
                offset: 0,
                size: 16,
            }];
            let set_layouts = [set_layout];
            let layout_info = vk::PipelineLayoutCreateInfo::default()
                .set_layouts(&set_layouts)
                .push_constant_ranges(&ranges);
            let layout = device.create_pipeline_layout(&layout_info, None).unwrap();
            let stages = [
                vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::VERTEX)
                    .module(vertex)
                    .name(c"main"),
                vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::FRAGMENT)
                    .module(fragment_module)
                    .name(c"main"),
            ];
            let vertex_input = vk::PipelineVertexInputStateCreateInfo::default();
            let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
                .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
            let viewport = vk::PipelineViewportStateCreateInfo::default()
                .viewport_count(1)
                .scissor_count(1);
            let raster = vk::PipelineRasterizationStateCreateInfo::default()
                .polygon_mode(vk::PolygonMode::FILL)
                .cull_mode(vk::CullModeFlags::NONE)
                .front_face(vk::FrontFace::COUNTER_CLOCKWISE)
                .line_width(1.0);
            let multisample = vk::PipelineMultisampleStateCreateInfo::default()
                .rasterization_samples(vk::SampleCountFlags::TYPE_1);
            let attachments = [vk::PipelineColorBlendAttachmentState::default()
                .color_write_mask(vk::ColorComponentFlags::RGBA)];
            let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&attachments);
            let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
            let dynamic =
                vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
            let formats = [format];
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
            let raw = device
                .create_graphics_pipelines(context.pipeline_cache(), &[info], None)
                .map_err(|(_, e)| e)
                .expect("the pipeline")[0];
            device.destroy_shader_module(vertex, None);
            device.destroy_shader_module(fragment_module, None);
            Pipeline {
                context: context.clone(),
                layout,
                raw,
                set_layout,
            }
        }
    }

    /// Draws the full-screen triangle into `target` (left in
    /// `TRANSFER_SRC_OPTIMAL`), with `push` as push constants and an
    /// optional descriptor set.
    fn draw(&self, target: &Image, push: &[f32; 4], set: Option<vk::DescriptorSet>) {
        let context = &self.context;
        let device = context.device();
        let extent = target.extent;
        command::one_shot(context, |cb| {
            transition(
                context,
                cb,
                target.raw,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            );
            let attachments = [vk::RenderingAttachmentInfo::default()
                .image_view(target.view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(vk::ClearValue {
                    color: vk::ClearColorValue { float32: [0.0; 4] },
                })];
            let rendering = vk::RenderingInfo::default()
                .render_area(vk::Rect2D {
                    offset: vk::Offset2D::default(),
                    extent,
                })
                .layer_count(1)
                .color_attachments(&attachments);
            let bytes: Vec<u8> = push.iter().flat_map(|f| f.to_ne_bytes()).collect();
            // SAFETY: recording with objects of this device; the target is
            // in COLOR_ATTACHMENT_OPTIMAL.
            unsafe {
                device.cmd_begin_rendering(cb, &rendering);
                device.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, self.raw);
                device.cmd_set_viewport(
                    cb,
                    0,
                    &[vk::Viewport {
                        x: 0.0,
                        y: 0.0,
                        width: extent.width as f32,
                        height: extent.height as f32,
                        min_depth: 0.0,
                        max_depth: 1.0,
                    }],
                );
                device.cmd_set_scissor(
                    cb,
                    0,
                    &[vk::Rect2D {
                        offset: vk::Offset2D::default(),
                        extent,
                    }],
                );
                device.cmd_push_constants(
                    cb,
                    self.layout,
                    vk::ShaderStageFlags::FRAGMENT,
                    0,
                    &bytes,
                );
                if let Some(set) = set {
                    device.cmd_bind_descriptor_sets(
                        cb,
                        vk::PipelineBindPoint::GRAPHICS,
                        self.layout,
                        0,
                        &[set],
                        &[],
                    );
                }
                device.cmd_draw(cb, 3, 1, 0, 0);
                device.cmd_end_rendering(cb);
            }
            transition(
                context,
                cb,
                target.raw,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            );
        })
        .unwrap();
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        let device = self.context.device();
        // SAFETY: one_shot waited for every use of the pipeline.
        unsafe {
            device.destroy_pipeline(self.raw, None);
            device.destroy_pipeline_layout(self.layout, None);
            device.destroy_descriptor_set_layout(self.set_layout, None);
        }
    }
}

/// A fake in-process DRM device that only answers `fstat().st_rdev`
/// (through the hyperwm-drm hook), standing in for a GPU node.
struct FakeNode {
    rdev: u64,
}

impl DrmDeviceHook for FakeNode {
    unsafe fn ioctl(
        &self,
        _fd: BorrowedFd<'_>,
        _request: rustix::ioctl::Opcode,
        _arg: *mut c_void,
    ) -> Result<(), rustix::io::Errno> {
        Err(rustix::io::Errno::NOTTY)
    }

    fn rdev(&self, _fd: BorrowedFd<'_>) -> u64 {
        self.rdev
    }

    fn roots(&self) -> DrmRoots {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("vulkan-core")
            .join("no-sysfs");
        DrmRoots {
            sysfs: base.join("sys"),
            dev_dri: base.join("dev/dri"),
        }
    }

    fn mmap_target(
        &self,
        _fd: BorrowedFd<'_>,
        _offset: u64,
        _len: usize,
    ) -> Result<(OwnedFd, u64), rustix::io::Errno> {
        Err(rustix::io::Errno::NODEV)
    }

    fn is_open(&self, _fd: BorrowedFd<'_>) -> bool {
        true
    }
}

/// An fd whose `st_rdev` reads as `node`, and the node `DrmNode::from_fd` sees.
fn fake_node_fd(
    major: u32,
    minor: u32,
) -> (
    UnixStream,
    UnixStream,
    hyperwm_drm::DrmHookRegistration,
    Arc<dyn DrmDeviceHook>,
) {
    let (client, server) = UnixStream::pair().unwrap();
    let hook: Arc<dyn DrmDeviceHook> = Arc::new(FakeNode {
        rdev: rustix::fs::makedev(major, minor),
    });
    let registration = drm_hook_register(client.as_fd(), &hook).unwrap();
    (client, server, registration, hook)
}

// ---------------------------------------------------------------------------
// Cases

fn lavapipe_icd_search() {
    let dir = tmp_dir("icd");
    let (first, second) = (dir.join("first"), dir.join("second"));
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(first.join("nvidia_icd.json"), "{}").unwrap();
    for name in [
        "radeon_icd.x86_64.json",
        "lvp_icd.x86_64.json",
        "lvp_icd.i686.json",
    ] {
        std::fs::write(second.join(name), "{}").unwrap();
    }
    let missing = dir.join("missing");
    assert_eq!(
        testing::find_lavapipe_icd(&[&missing, &first, &second]),
        Some(second.join("lvp_icd.i686.json")),
        "the first manifest by name in the first directory that has one"
    );
    assert_eq!(testing::find_lavapipe_icd(&[&first]), None);
    if testing::driver_policy() == DriverPolicy::LavapipeOnly {
        let icd = testing::lavapipe_icd().expect("use_lavapipe found an ICD");
        assert_eq!(
            std::env::var_os("VK_DRIVER_FILES"),
            Some(icd.into_os_string())
        );
        assert_eq!(
            std::env::var_os("VK_LOADER_LAYERS_DISABLE").as_deref(),
            Some(std::ffi::OsStr::new("~implicit~"))
        );
    }
}

fn loader_follows_the_driver_policy() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    assert!(
        testing::environment_selects_lavapipe(),
        "use_lavapipe restricts the loader to lavapipe"
    );
    assert!(hyperwm_vulkan::loader::load_entry().is_ok());

    testing::set_driver_policy(DriverPolicy::Forbidden);
    let refused = hyperwm_vulkan::loader::load_entry();
    let context = Context::new(&options());
    testing::set_driver_policy(DriverPolicy::LavapipeOnly);
    match refused {
        Err(Error::Loader(why)) => assert!(why.contains("Forbidden"), "{why}"),
        Err(e) => panic!("unexpected error {e}"),
        Ok(_) => panic!("the loader opened under DriverPolicy::Forbidden"),
    }
    assert!(
        matches!(context, Err(Error::Loader(_))),
        "no context under DriverPolicy::Forbidden"
    );

    // The system policy opens the loader too (the environment still limits
    // it to lavapipe in this process).
    testing::set_driver_policy(DriverPolicy::System);
    let system = hyperwm_vulkan::loader::load_entry();
    testing::set_driver_policy(DriverPolicy::LavapipeOnly);
    assert!(system.is_ok());
    assert_eq!(testing::driver_policy(), DriverPolicy::LavapipeOnly);
}

fn context_on_lavapipe_reports_the_device() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let context = lavapipe_context();
    let info = context.info();
    assert_eq!(info.driver_id, vk::DriverId::MESA_LLVMPIPE);
    assert_eq!(info.device_type, vk::PhysicalDeviceType::CPU);
    assert!(info.api_version >= vk::API_VERSION_1_3);
    assert!(info.name.contains("llvmpipe"), "{}", info.name);
    assert_eq!(info.primary_node, None, "lavapipe has no DRM node");
    assert_eq!(info.render_node, None);

    // The queue family has graphics and compute.
    let queue = context.graphics_queue();
    // SAFETY: plain query.
    let families = unsafe {
        context
            .instance()
            .get_physical_device_queue_family_properties(context.physical_device())
    };
    let flags = families[queue.family() as usize].queue_flags;
    assert!(flags.contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE));
    assert_ne!(queue.raw(), vk::Queue::null());
    queue.wait_idle().unwrap();

    // The specification guarantees a host-visible, host-coherent type and a
    // device-local type.
    let all = (1u32 << context.memory_properties().memory_type_count) - 1;
    let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
    assert!(context.memory_type_index(all, host).is_some());
    assert!(
        context
            .memory_type_index(all, vk::MemoryPropertyFlags::DEVICE_LOCAL)
            .is_some()
    );
    assert_eq!(
        context.memory_type_index(0, vk::MemoryPropertyFlags::empty()),
        None
    );
    assert!(
        context.limits().max_image_dimension2_d >= 4096,
        "the Vulkan 1.3 minimum"
    );

    // Lavapipe offers dmabuf memory and sync_file semaphores but no DRM
    // modifiers or node reports.
    let extensions = context.extensions();
    assert!(extensions.dmabuf);
    assert!(extensions.queue_family_foreign);
    assert!(extensions.external_memory_host);
    assert_eq!(extensions.dmabuf, context.external_memory_fd().is_some());
    assert_eq!(
        extensions.semaphore_sync_fd,
        context.external_semaphore_fd().is_some()
    );
    assert_eq!(
        extensions.drm_format_modifier,
        context.drm_format_modifier().is_some()
    );
    assert!(!extensions.physical_device_drm);

    let clone = context.clone();
    assert!(clone.same_device(&context));
    assert!(
        !lavapipe_context().same_device(&context),
        "Context::new makes a new device"
    );
    let threaded = std::thread::spawn(move || clone.info().name.clone())
        .join()
        .unwrap();
    assert_eq!(threaded, context.info().name, "contexts cross threads");
    context.wait_idle().unwrap();
    assert!(format!("{context:?}").contains("llvmpipe"));
}

fn selection_by_drm_node_needs_allow_software_without_a_match() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let node = DrmNode::from_major_minor(226, 128);
    let strict = ContextOptions {
        drm_node: Some(node),
        allow_software: false,
        ..options()
    };
    assert!(
        matches!(Context::new(&strict), Err(Error::NoDevice)),
        "lavapipe reports no node and is software"
    );
    let software = ContextOptions {
        drm_node: Some(node),
        allow_software: true,
        ..options()
    };
    let context = Context::new(&software).expect("lavapipe as the software fallback");
    assert_eq!(context.info().device_type, vk::PhysicalDeviceType::CPU);
    let no_software = ContextOptions {
        allow_software: false,
        ..options()
    };
    assert!(
        matches!(Context::new(&no_software), Err(Error::NoDevice)),
        "only a CPU device exists"
    );
    let dmabuf = ContextOptions {
        require_dmabuf: true,
        ..options()
    };
    assert!(Context::new(&dmabuf).is_ok(), "lavapipe has dmabuf memory");
}

fn drm_node_from_an_in_process_device_fd() {
    let (client, _server, registration, _hook) = fake_node_fd(226, 129);
    let node = DrmNode::from_fd(client.as_fd()).unwrap();
    assert_eq!((node.major(), node.minor()), (226, 129));
    assert!(node.is_render());
    drop(registration);

    let (other, _server, _registration, _hook) = fake_node_fd(8, 0);
    assert!(
        DrmNode::from_fd(other.as_fd()).is_err(),
        "a block device is no DRM node"
    );
    let (plain, _peer) = UnixStream::pair().unwrap();
    assert!(
        DrmNode::from_fd(plain.as_fd()).is_err(),
        "a socket without a hook is no DRM node"
    );
}

fn for_drm_node_shares_one_context_per_device() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let (client, _server, _registration, _hook) = fake_node_fd(226, 128);
    let node = DrmNode::from_fd(client.as_fd()).unwrap();
    let first =
        Context::for_drm_node(node).expect("lavapipe accepted for a node no device reports");
    let second = Context::for_drm_node(node).unwrap();
    assert!(first.same_device(&second));
    assert_eq!(first.info().device_type, vk::PhysicalDeviceType::CPU);
    assert!(
        first.extensions().dmabuf,
        "for_drm_node requires dmabuf memory"
    );
    assert_eq!(
        first.pipeline_cache_path(),
        None,
        "no persistent cache under a test policy"
    );
    // Another node that resolves to the same physical device shares it too.
    let other = Context::for_drm_node(DrmNode::from_major_minor(226, 1)).unwrap();
    assert!(other.same_device(&first));
    // Shared across threads.
    let node_copy = node;
    let from_thread = std::thread::spawn(move || Context::for_drm_node(node_copy).unwrap())
        .join()
        .unwrap();
    assert!(from_thread.same_device(&first));
    drop((first, second, other, from_thread));
    let fresh = Context::for_drm_node(node).expect("a new context after the last clone is gone");
    assert_eq!(fresh.info().driver_id, vk::DriverId::MESA_LLVMPIPE);
}

/// Fills a new 64-byte host-visible buffer of `context` with `pattern` on
/// its queue and returns the last word read back.
fn fill_on_queue(context: &Context, pattern: u32) -> u32 {
    let buffer = Buffer::new(context, 64, vk::BufferUsageFlags::TRANSFER_DST, true).unwrap();
    command::one_shot(context, |cb| {
        // SAFETY: recording with a buffer of this device.
        unsafe {
            context
                .device()
                .cmd_fill_buffer(cb, buffer.raw, 0, 64, pattern)
        };
    })
    .unwrap();
    let mut word = [0u8; 4];
    buffer.read(60, &mut word);
    u32::from_le_bytes(word)
}

fn contexts_are_found_by_their_device() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let context = lavapipe_context();
    let handle = context.device().handle();
    let found = Context::find(handle).expect("a live context is found by its device");
    assert!(
        found.same_device(&context),
        "find gives a clone, not a new context"
    );
    assert!(found.owns_device());
    assert_eq!(fill_on_queue(&found, 0x1111_2222), 0x1111_2222);
    assert!(Context::find(vk::Device::null()).is_none());
    // Another context is found by its own device, not this one's.
    let other = lavapipe_context();
    let found_other = Context::find(other.device().handle()).unwrap();
    assert!(found_other.same_device(&other));
    assert!(!found_other.same_device(&context));
    // From another thread, as a shell on a worker thread would ask.
    let from_thread =
        std::thread::spawn(move || Context::find(handle).map(|c| c.info().name.clone()))
            .join()
            .unwrap();
    assert_eq!(from_thread.as_deref(), Some(context.info().name.as_str()));
    // Contexts of for_drm_node are found too.
    let (client, _server, _registration, _hook) = fake_node_fd(226, 130);
    let shared = Context::for_drm_node(DrmNode::from_fd(client.as_fd()).unwrap()).unwrap();
    assert!(
        Context::find(shared.device().handle())
            .unwrap()
            .same_device(&shared)
    );
    // Once every clone is gone the device is gone, and nothing is found.
    drop((found, found_other, other));
    drop(context);
    assert!(
        Context::find(handle).is_none(),
        "a destroyed device is not found"
    );
}

fn an_adopted_context_leaves_the_device_alive() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let owner = lavapipe_context();
    let external = owner.external_device();
    assert_eq!(external.instance, owner.instance().handle());
    assert_eq!(external.physical_device, owner.physical_device());
    assert_eq!(external.device, owner.device().handle());
    assert_eq!(external.queue, owner.graphics_queue().raw());
    assert_eq!(external.queue_family_index, owner.graphics_queue().family());
    assert_eq!(external.queue_index, 0);
    assert!(external.api_version >= vk::API_VERSION_1_3);
    assert!(
        external.instance_extensions.is_empty(),
        "no validation, so no instance extension"
    );
    assert!(
        external
            .device_extensions
            .iter()
            .any(|e| e.as_c_str() == ash::khr::external_memory_fd::NAME),
        "lavapipe's dmabuf memory is enabled: {:?}",
        external.device_extensions
    );

    // SAFETY: the owner keeps the device alive for the whole test, and the
    // handles are its own.
    let adopted = unsafe { Context::adopt(&external) }.expect("adopt the owner's device");
    assert!(!adopted.owns_device());
    assert!(owner.owns_device());
    assert!(
        !adopted.same_device(&owner),
        "an adopted context is a context of its own"
    );
    assert_eq!(adopted.device().handle(), owner.device().handle());
    assert_eq!(adopted.info().device_uuid, owner.info().device_uuid);
    assert_eq!(adopted.extensions(), owner.extensions());
    assert_eq!(
        adopted.external_memory_fd().is_some(),
        owner.extensions().dmabuf
    );
    assert_eq!(
        adopted.graphics_queue().family(),
        owner.graphics_queue().family()
    );
    assert_eq!(adopted.pipeline_cache_path(), None);
    assert_ne!(
        adopted.pipeline_cache(),
        owner.pipeline_cache(),
        "a cache of its own"
    );
    let again = adopted.external_device();
    assert_eq!(again.device, external.device);
    assert_eq!(again.queue, external.queue);
    assert_eq!(again.queue_index, external.queue_index);
    assert_eq!(adopted.graphics_queue().index(), external.queue_index);
    assert_eq!(owner.graphics_queue().index(), 0);
    // find knows the owner, never the adopted context.
    let found = Context::find(external.device).unwrap();
    assert!(found.same_device(&owner));
    drop(found);

    // Work on the adopted context runs on the shared queue.
    assert_eq!(fill_on_queue(&adopted, 0x5a5a_0001), 0x5a5a_0001);
    adopted.graphics_queue().wait_idle().unwrap();
    adopted
        .wait_idle()
        .expect("an adopted context waits for its queue");
    drop(adopted);
    // The owner's device survived the adopted context.
    assert_eq!(fill_on_queue(&owner, 0x0bad_cafe), 0x0bad_cafe);
    owner.wait_idle().unwrap();

    // Refusals.
    let mut old = external.clone();
    old.api_version = vk::API_VERSION_1_2;
    // SAFETY: refused before any handle is used.
    assert!(matches!(
        unsafe { Context::adopt(&old) },
        Err(Error::Missing(_))
    ));
    let mut null = external.clone();
    null.device = vk::Device::null();
    // SAFETY: refused before any handle is used.
    assert!(matches!(
        unsafe { Context::adopt(&null) },
        Err(Error::Unsupported(_))
    ));
    let mut no_such_queue = external.clone();
    no_such_queue.queue_index = 99;
    // SAFETY: the other handles are the owner's; the queue index is refused.
    assert!(matches!(
        unsafe { Context::adopt(&no_such_queue) },
        Err(Error::Unsupported(_))
    ));
    // Without the dmabuf extensions in the list, the adopted context does
    // not use them.
    let mut plain = external.clone();
    plain.device_extensions.clear();
    // SAFETY: as above; the list names fewer extensions than were enabled.
    let bare = unsafe { Context::adopt(&plain) }.unwrap();
    assert_eq!(bare.extensions(), hyperwm_vulkan::Extensions::default());
    assert!(bare.external_memory_fd().is_none());
    drop(bare);
    assert_eq!(fill_on_queue(&owner, 7), 7);
}

fn adoption_refuses_a_device_without_vulkan_1_3_commands() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    // A device made through an instance for Vulkan 1.2 has no core 1.3
    // commands, even on lavapipe (a 1.3 device): vkGetDeviceProcAddr answers
    // NULL for vkQueueSubmit2. Claiming 1.3 for it must not get past adopt.
    let entry = hyperwm_vulkan::loader::load_entry().expect("the loader");
    let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_2);
    // SAFETY: valid creation info.
    let instance = unsafe {
        entry.create_instance(
            &vk::InstanceCreateInfo::default().application_info(&app),
            None,
        )
    }
    .expect("a Vulkan 1.2 instance");
    // SAFETY: plain queries of the new instance.
    let physical_device = unsafe { instance.enumerate_physical_devices() }.unwrap()[0];
    // SAFETY: as above.
    let family = unsafe { instance.get_physical_device_queue_family_properties(physical_device) }
        .iter()
        .position(|f| {
            f.queue_flags
                .contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE)
        })
        .expect("a graphics and compute family") as u32;
    let priorities = [1.0f32];
    let queues = [vk::DeviceQueueCreateInfo::default()
        .queue_family_index(family)
        .queue_priorities(&priorities)];
    // SAFETY: valid creation info without extensions or features.
    let device = unsafe {
        instance.create_device(
            physical_device,
            &vk::DeviceCreateInfo::default().queue_create_infos(&queues),
            None,
        )
    }
    .expect("a device");
    // SAFETY: queue 0 of the family was requested.
    let queue = unsafe { device.get_device_queue(family, 0) };
    let external = hyperwm_vulkan::ExternalDevice {
        get_instance_proc_addr: entry.static_fn().get_instance_proc_addr,
        instance: instance.handle(),
        physical_device,
        device: device.handle(),
        api_version: vk::API_VERSION_1_3,
        instance_extensions: Vec::new(),
        device_extensions: Vec::new(),
        queue_family_index: family,
        queue_index: 0,
        queue,
    };
    // SAFETY: valid handles of this test; adopt must refuse them before it
    // uses a 1.3 command.
    let refused = unsafe { Context::adopt(&external) };
    assert!(
        matches!(refused, Err(Error::Missing(what)) if what.contains("vkQueueSubmit2")),
        "{:?}",
        refused.map(|c| c.info().name.clone())
    );
    // SAFETY: nothing made from them is left.
    unsafe {
        device.destroy_device(None);
        instance.destroy_instance(None);
    }
}

fn buffers_are_written_and_read() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let context = lavapipe_context();
    let buffer = Buffer::new(
        &context,
        256,
        vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST,
        true,
    )
    .unwrap();
    assert_eq!(buffer.size, 256);
    let data: Vec<u8> = (0..=255u8).collect();
    buffer.write(0, &data);
    let mut back = vec![0u8; 256];
    buffer.read(0, &mut back);
    assert_eq!(back, data);
    let mut part = [0u8; 4];
    buffer.read(252, &mut part);
    assert_eq!(part, [252, 253, 254, 255]);

    // A GPU copy between two buffers.
    let copy = Buffer::new(&context, 256, vk::BufferUsageFlags::TRANSFER_DST, true).unwrap();
    command::one_shot(&context, |cb| {
        let region = [vk::BufferCopy {
            src_offset: 16,
            dst_offset: 0,
            size: 32,
        }];
        // SAFETY: recording with buffers of this device.
        unsafe {
            context
                .device()
                .cmd_copy_buffer(cb, buffer.raw, copy.raw, &region)
        };
    })
    .unwrap();
    let mut copied = [0u8; 32];
    copy.read(0, &mut copied);
    assert_eq!(copied.to_vec(), (16..48u8).collect::<Vec<_>>());

    assert!(
        panics(|| buffer.write(250, &[0; 8])),
        "writes beyond the end panic"
    );
    let device_only = Buffer::new(&context, 64, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
    assert!(
        panics(|| device_only.read(0, &mut [0; 4])),
        "device-only buffers are not mapped"
    );
    assert!(matches!(
        Buffer::new(&context, 0, vk::BufferUsageFlags::TRANSFER_DST, true),
        Err(Error::Unsupported(_))
    ));
}

fn images_round_trip_through_buffers() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let context = lavapipe_context();
    let usage = vk::ImageUsageFlags::TRANSFER_SRC
        | vk::ImageUsageFlags::TRANSFER_DST
        | vk::ImageUsageFlags::SAMPLED;
    let image = Image::new(
        &context,
        &ImageDesc::new(7, 5, vk::Format::R8G8B8A8_UNORM, usage),
    )
    .unwrap();
    assert_eq!(
        image.extent,
        vk::Extent2D {
            width: 7,
            height: 5
        }
    );
    assert_eq!(image.format, vk::Format::R8G8B8A8_UNORM);
    assert_eq!(image.modifier, None);
    assert_ne!(
        image.view,
        vk::ImageView::null(),
        "sampled images get a view"
    );
    assert!(image.mapped().is_none(), "optimal images are not mapped");
    let pixels: Vec<u8> = (0..7 * 5 * 4).map(|i| (i * 7 % 251) as u8).collect();
    upload(&context, &image, &pixels);
    assert_eq!(
        read_back(
            &context,
            &image,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            4
        ),
        pixels
    );

    let transfer_only = Image::new(
        &context,
        &ImageDesc::new(
            4,
            4,
            vk::Format::B8G8R8A8_UNORM,
            vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST,
        ),
    )
    .unwrap();
    assert_eq!(
        transfer_only.view,
        vk::ImageView::null(),
        "no view without a view usage"
    );
    assert!(transfer_only.context().same_device(&context));
}

fn host_visible_linear_images_are_mapped() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let context = lavapipe_context();
    let desc = ImageDesc {
        tiling: vk::ImageTiling::LINEAR,
        host_visible: true,
        ..ImageDesc::new(
            3,
            2,
            vk::Format::R8G8B8A8_UNORM,
            vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC,
        )
    };
    let image = Image::new(&context, &desc).unwrap();
    // Fill it on the GPU with a clear, then read the mapping on the CPU.
    command::one_shot(&context, |cb| {
        transition(
            &context,
            cb,
            image.raw,
            vk::ImageLayout::PREINITIALIZED,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        );
        let colour = vk::ClearColorValue {
            float32: [1.0, 0.0, 1.0, 0.0],
        };
        // SAFETY: recording; the image is in TRANSFER_DST_OPTIMAL.
        unsafe {
            context.device().cmd_clear_color_image(
                cb,
                image.raw,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &colour,
                &[COLOR_RANGE],
            )
        };
        transition(
            &context,
            cb,
            image.raw,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::ImageLayout::GENERAL,
        );
    })
    .unwrap();
    let (bytes, pitch) = image.mapped().expect("host-visible images are mapped");
    assert!(pitch >= 3 * 4);
    assert!(bytes.len() >= pitch + 3 * 4);
    for row in 0..2 {
        for x in 0..3 {
            let at = row * pitch + x * 4;
            assert_eq!(&bytes[at..at + 4], &[255, 0, 255, 0]);
        }
    }

    let optimal_mapped = ImageDesc {
        tiling: vk::ImageTiling::OPTIMAL,
        ..desc.clone()
    };
    assert!(matches!(
        Image::new(&context, &optimal_mapped),
        Err(Error::Unsupported(_))
    ));
    let empty = ImageDesc {
        width: 0,
        ..desc.clone()
    };
    assert!(matches!(
        Image::new(&context, &empty),
        Err(Error::Unsupported(_))
    ));
}

fn image_requests_the_device_cannot_serve_fail_cleanly() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let context = lavapipe_context();
    let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
    let modifier_tiling = ImageDesc {
        tiling: vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT,
        modifiers: vec![hyperwm_drm::DRM_FORMAT_MOD_LINEAR],
        ..ImageDesc::new(16, 16, vk::Format::B8G8R8A8_UNORM, usage)
    };
    if context.extensions().drm_format_modifier {
        let image = Image::new(&context, &modifier_tiling).unwrap();
        assert_eq!(image.modifier, Some(hyperwm_drm::DRM_FORMAT_MOD_LINEAR));
        let none = ImageDesc {
            modifiers: Vec::new(),
            ..modifier_tiling
        };
        assert!(matches!(
            Image::new(&context, &none),
            Err(Error::Unsupported(_))
        ));
    } else {
        assert!(matches!(
            Image::new(&context, &modifier_tiling),
            Err(Error::Missing("VK_EXT_image_drm_format_modifier"))
        ));
        testing::skip("VK_EXT_image_drm_format_modifier (images with modifier tiling)");
    }
    // A linear exportable image carries DRM_FORMAT_MOD_LINEAR.
    let exportable = ImageDesc {
        tiling: vk::ImageTiling::LINEAR,
        exportable: true,
        ..ImageDesc::new(16, 16, vk::Format::B8G8R8A8_UNORM, usage)
    };
    match Image::new(&context, &exportable) {
        Ok(image) => {
            assert_eq!(image.modifier, Some(hyperwm_drm::DRM_FORMAT_MOD_LINEAR));
            assert!(
                image.allocation().unwrap().dedicated,
                "exportable memory is dedicated"
            );
        }
        Err(e) => testing::skip(&format!("exportable linear images on this driver ({e})")),
    }
}

fn memory_is_suballocated_and_returned() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let context = lavapipe_context();
    assert_eq!(context.memory_block_count(), 0);
    assert_eq!(context.memory_stats(), MemoryStats::default());
    let usage = vk::BufferUsageFlags::TRANSFER_SRC;
    let small: Vec<Buffer> = (0..8)
        .map(|_| Buffer::new(&context, 4096, usage, true).unwrap())
        .collect();
    assert_eq!(
        context.memory_block_count(),
        1,
        "small buffers share one block"
    );
    let stats = context.memory_stats();
    assert_eq!((stats.blocks, stats.suballocations), (1, 8));
    assert!(
        stats.block_bytes > 0 && stats.block_bytes <= hyperwm_vulkan::memory::MAPPED_BLOCK_SIZE
    );
    assert_eq!(
        stats.suballocated_bytes,
        small
            .iter()
            .map(|b| b.allocation().unwrap().size)
            .sum::<u64>()
    );
    assert_eq!((stats.dedicated, stats.dedicated_bytes), (0, 0));
    assert_eq!(stats.total_bytes(), stats.block_bytes);
    let memories: Vec<vk::DeviceMemory> = small
        .iter()
        .map(|b| b.allocation().unwrap().memory)
        .collect();
    assert!(memories.iter().all(|m| *m == memories[0]));
    let mut ranges: Vec<(u64, u64)> = small
        .iter()
        .map(|b| (b.allocation().unwrap().offset, b.allocation().unwrap().size))
        .collect();
    ranges.sort();
    for pair in ranges.windows(2) {
        assert!(
            pair[0].0 + pair[0].1 <= pair[1].0,
            "sub-allocations never overlap"
        );
    }
    // Each buffer sees its own bytes.
    for (i, buffer) in small.iter().enumerate() {
        buffer.write(0, &[i as u8; 4096]);
    }
    for (i, buffer) in small.iter().enumerate() {
        let mut back = [0u8; 4096];
        buffer.read(0, &mut back);
        assert!(back.iter().all(|&b| b == i as u8));
    }
    // Device-local buffers go to another block than mapped ones.
    let device_local = Buffer::new(&context, 4096, usage, false).unwrap();
    assert!(!device_local.allocation().unwrap().dedicated);
    assert_eq!(context.memory_block_count(), 2);
    // Large requests get memory of their own.
    let large = Buffer::new(
        &context,
        hyperwm_vulkan::memory::MAPPED_BLOCK_SIZE,
        usage,
        true,
    )
    .unwrap();
    assert!(large.allocation().unwrap().dedicated);
    assert_eq!(context.memory_block_count(), 2);
    let stats = context.memory_stats();
    assert_eq!(stats.dedicated, 1);
    assert_eq!(stats.dedicated_bytes, large.allocation().unwrap().size);
    assert_eq!(
        stats.total_bytes(),
        stats.block_bytes + stats.dedicated_bytes
    );
    drop(large);
    assert_eq!(context.memory_stats().dedicated, 0);
    let both_blocks = context.memory_stats().block_bytes;
    drop(device_local);
    assert_eq!(
        context.memory_block_count(),
        1,
        "the device-local block went back to the driver with its last buffer"
    );
    drop(small);
    let stats = context.memory_stats();
    assert_eq!(
        (stats.blocks, stats.suballocations, stats.dedicated),
        (1, 0, 0),
        "one empty mapped block stays for the next staging buffer"
    );
    assert!(
        stats.block_bytes < both_blocks,
        "the device-local block is gone"
    );
    // The next small mapped buffer reuses it.
    let again = Buffer::new(&context, 4096, usage, true).unwrap();
    assert_eq!(context.memory_stats().blocks, 1);
    drop(again);
    context.trim_memory();
    assert_eq!(
        context.memory_stats(),
        MemoryStats::default(),
        "trim frees the kept block"
    );

    // Context::allocate directly, with a dedicated request.
    let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
    let all = (1u32 << context.memory_properties().memory_type_count) - 1;
    let request = MemoryRequest {
        requirements: vk::MemoryRequirements {
            size: 1024,
            alignment: 256,
            memory_type_bits: all,
        },
        required: host,
        preferred: vk::MemoryPropertyFlags::empty(),
        kind: ResourceKind::Linear,
        mapped: true,
        dedicated: true,
        dedicated_to: DedicatedTo::Nothing,
    };
    let allocation = context.allocate(&request).unwrap();
    assert!(allocation.dedicated);
    assert_eq!(allocation.offset, 0);
    assert!(context.mapped_ptr(&allocation).is_some());
    assert_eq!(
        (
            context.memory_stats().dedicated,
            context.memory_stats().dedicated_bytes
        ),
        (1, 1024)
    );
    context.free(allocation);
    assert_eq!(context.memory_stats(), MemoryStats::default());
    let shared = context
        .allocate(&MemoryRequest {
            dedicated: false,
            ..request
        })
        .unwrap();
    assert_eq!(shared.offset % 256, 0, "alignment is honoured");
    assert!(context.mapped_ptr(&shared).is_some());
    assert_eq!(context.memory_stats().suballocations, 1);
    context.free(shared);
    context.trim_memory();
    assert_eq!(context.memory_stats(), MemoryStats::default());

    // Dedicated memory another module allocated itself (a dmabuf import) is
    // given back through the context but was never counted.
    let host_type = context
        .memory_type_index(all, host)
        .expect("a host-visible type");
    // SAFETY: a plain allocation of this device, freed below.
    let foreign = unsafe {
        context.device().allocate_memory(
            &vk::MemoryAllocateInfo::default()
                .allocation_size(4096)
                .memory_type_index(host_type),
            None,
        )
    }
    .unwrap();
    context.free(hyperwm_vulkan::memory::Allocation {
        memory: foreign,
        offset: 0,
        size: 4096,
        dedicated: true,
    });
    assert_eq!(context.memory_stats(), MemoryStats::default());
    let impossible = MemoryRequest {
        requirements: vk::MemoryRequirements {
            memory_type_bits: 0,
            ..request.requirements
        },
        ..request
    };
    assert!(matches!(
        context.allocate(&impossible),
        Err(Error::Unsupported(_))
    ));
}

fn render_targets_get_blocks_of_their_own() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let context = lavapipe_context();
    let format = vk::Format::R8G8B8A8_UNORM;
    let sampled = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
    let attachment = vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::SAMPLED;
    let texture = Image::new(&context, &ImageDesc::new(64, 64, format, sampled)).unwrap();
    let target = Image::new(&context, &ImageDesc::new(256, 256, format, attachment)).unwrap();
    let second = Image::new(&context, &ImageDesc::new(256, 256, format, attachment)).unwrap();
    fn memory(image: &Image) -> &hyperwm_vulkan::memory::Allocation {
        image.allocation().expect("image memory")
    }
    if [&texture, &target, &second]
        .iter()
        .any(|i| memory(i).dedicated)
    {
        testing::skip("the driver asks for dedicated image memory (no blocks to compare)");
        return;
    }
    // A texture and a render target never share a block; render targets do.
    assert_ne!(memory(&texture).memory, memory(&target).memory);
    assert_eq!(memory(&target).memory, memory(&second).memory);
    let stats = context.memory_stats();
    assert_eq!((stats.blocks, stats.suballocations), (2, 3));
    let heap_cap = |size: u64| {
        let props = context.memory_properties();
        let biggest = props.memory_heaps[..props.memory_heap_count as usize]
            .iter()
            .map(|heap| heap.size)
            .max()
            .unwrap_or(0);
        size.min((biggest / 8).max(1))
    };
    assert_eq!(
        stats.block_bytes,
        heap_cap(hyperwm_vulkan::memory::BLOCK_SIZE)
            + heap_cap(hyperwm_vulkan::memory::RENDER_TARGET_BLOCK_SIZE),
        "one texture block and one smaller render-target block"
    );
    // A render target above half a render-target block (4 MiB) gets memory
    // of its own: 1920x1080 RGBA8 is about 7.9 MiB.
    let fullscreen = Image::new(&context, &ImageDesc::new(1920, 1080, format, attachment)).unwrap();
    assert!(memory(&fullscreen).dedicated);
    assert_eq!(context.memory_stats().dedicated, 1);
    assert_eq!(context.memory_stats().blocks, 2);
    // A depth buffer is a render target too and shares their block.
    let depth = Image::new(
        &context,
        &ImageDesc::new(
            64,
            64,
            vk::Format::D32_SFLOAT,
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
        ),
    )
    .unwrap();
    assert_eq!(memory(&depth).memory, memory(&target).memory);
    // A linear image with an attachment usage stays with the linear
    // resources, never next to optimal images (bufferImageGranularity).
    let linear_desc = ImageDesc {
        tiling: vk::ImageTiling::LINEAR,
        ..ImageDesc::new(
            64,
            64,
            format,
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
        )
    };
    match Image::new(&context, &linear_desc) {
        Ok(linear) => {
            let blocks = context.memory_stats().blocks;
            assert!(!memory(&linear).dedicated);
            assert_ne!(memory(&linear).memory, memory(&target).memory);
            assert_ne!(memory(&linear).memory, memory(&texture).memory);
            drop(linear);
            assert_eq!(
                context.memory_stats().blocks,
                blocks - 1,
                "its device block went back"
            );
        }
        Err(e) => testing::skip(&format!("linear colour attachments on this driver ({e})")),
    }
    drop(depth);
    // Transient render targets give their memory back; the texture's block stays.
    drop((target, second, fullscreen));
    let stats = context.memory_stats();
    assert_eq!(
        (stats.blocks, stats.suballocations, stats.dedicated),
        (1, 1, 0)
    );
    assert_eq!(
        stats.block_bytes,
        heap_cap(hyperwm_vulkan::memory::BLOCK_SIZE)
    );
    drop(texture);
    assert_eq!(context.memory_stats(), MemoryStats::default());

    // A mapped render-target request takes a mapped block of the render
    // target size, kept empty for reuse until trimmed.
    let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
    let all = (1u32 << context.memory_properties().memory_type_count) - 1;
    let mapped_target = context
        .allocate(&MemoryRequest {
            requirements: vk::MemoryRequirements {
                size: 1 << 20,
                alignment: 256,
                memory_type_bits: all,
            },
            required: host,
            preferred: vk::MemoryPropertyFlags::empty(),
            kind: ResourceKind::RenderTarget,
            mapped: true,
            dedicated: false,
            dedicated_to: DedicatedTo::Nothing,
        })
        .unwrap();
    assert!(!mapped_target.dedicated);
    assert!(context.mapped_ptr(&mapped_target).is_some());
    assert_eq!(
        context.memory_stats().block_bytes,
        heap_cap(hyperwm_vulkan::memory::RENDER_TARGET_BLOCK_SIZE)
    );
    context.free(mapped_target);
    assert_eq!(
        context.memory_stats().blocks,
        1,
        "an empty mapped block stays"
    );
    context.trim_memory();
    assert_eq!(context.memory_stats(), MemoryStats::default());
}

fn command_pools_and_queue_submission() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let context = lavapipe_context();
    let device = context.device();
    let pool = CommandPool::new(&context, context.graphics_queue().family()).unwrap();
    assert!(pool.context().same_device(&context));
    let cb = pool.allocate().unwrap();
    let buffer = Buffer::new(&context, 64, vk::BufferUsageFlags::TRANSFER_DST, true).unwrap();
    // SAFETY: recording into a fresh command buffer of the pool, submitting
    // it with a fence and waiting before it is freed.
    unsafe {
        device
            .begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default())
            .unwrap();
        device.cmd_fill_buffer(cb, buffer.raw, 0, 64, 0xa5a5_a5a5);
        device.end_command_buffer(cb).unwrap();
        let fence = device
            .create_fence(&vk::FenceCreateInfo::default(), None)
            .unwrap();
        let buffers = [vk::CommandBufferSubmitInfo::default().command_buffer(cb)];
        let submits = [vk::SubmitInfo2::default().command_buffer_infos(&buffers)];
        context.graphics_queue().submit(&submits, fence).unwrap();
        device.wait_for_fences(&[fence], true, u64::MAX).unwrap();
        device.destroy_fence(fence, None);
    }
    let mut back = [0u8; 64];
    buffer.read(0, &mut back);
    assert!(back.iter().all(|&b| b == 0xa5));
    // A reset buffer can be recorded again (RESET_COMMAND_BUFFER pool).
    // SAFETY: the buffer finished executing.
    unsafe {
        device
            .reset_command_buffer(cb, vk::CommandBufferResetFlags::empty())
            .unwrap();
        device
            .begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default())
            .unwrap();
        device.end_command_buffer(cb).unwrap();
    }
    pool.free(&[cb]);
    pool.free(&[]);

    // one_shot returns what the closure returns, after the work finished.
    let value = command::one_shot(&context, |cb| {
        // SAFETY: recording.
        unsafe { device.cmd_fill_buffer(cb, buffer.raw, 0, 64, 0x0102_0304) };
        42
    })
    .unwrap();
    assert_eq!(value, 42);
    buffer.read(0, &mut back);
    assert_eq!(&back[..4], &0x0102_0304u32.to_le_bytes());
    // Concurrent one_shots on one context serialise on the queue.
    std::thread::scope(|scope| {
        for i in 0..4u32 {
            let context = &context;
            scope.spawn(move || {
                let target =
                    Buffer::new(context, 16, vk::BufferUsageFlags::TRANSFER_DST, true).unwrap();
                command::one_shot(context, |cb| {
                    // SAFETY: recording.
                    unsafe { context.device().cmd_fill_buffer(cb, target.raw, 0, 16, i) };
                })
                .unwrap();
                let mut word = [0u8; 4];
                target.read(12, &mut word);
                assert_eq!(u32::from_le_bytes(word), i);
            });
        }
    });
}

fn embedded_shaders_create_modules() {
    let names: Vec<&str> = shaders::names().collect();
    for name in ["fullscreen.vert", "solid.frag", "blit.frag"] {
        assert!(names.contains(&name), "{name} is embedded");
    }
    if !testing::lavapipe_or_skip() {
        return;
    }
    let context = lavapipe_context();
    for name in names {
        let code = shaders::spirv(name).unwrap();
        assert_eq!(code[0], shaders::SPIRV_MAGIC);
        let module =
            shaders::create_module(&context, code).unwrap_or_else(|e| panic!("{name}: {e}"));
        // SAFETY: the module is unused.
        unsafe { context.device().destroy_shader_module(module, None) };
    }
}

fn solid_colour_is_rendered() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let context = lavapipe_context();
    let format = vk::Format::R8G8B8A8_UNORM;
    let pipeline = Pipeline::new(&context, "solid.frag", format);
    let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC;
    let target = Image::new(&context, &ImageDesc::new(16, 9, format, usage)).unwrap();
    // 0.2 * 255 = 51 exactly; 1.0 and 0.0 are exact.
    pipeline.draw(&target, &[1.0, 0.2, 0.0, 1.0], None);
    let pixels = read_back(&context, &target, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, 4);
    assert_eq!(pixels.len(), 16 * 9 * 4);
    for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        assert_eq!(
            *pixel,
            [255, 51, 0, 255],
            "pixel {i}: the triangle covers the whole viewport"
        );
    }
}

fn blit_samples_a_texture() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let context = lavapipe_context();
    let device = context.device();
    let format = vk::Format::R8G8B8A8_UNORM;
    let (width, height) = (4u32, 3u32);
    let texture = Image::new(
        &context,
        &ImageDesc::new(
            width,
            height,
            format,
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
        ),
    )
    .unwrap();
    let pixels: Vec<u8> = (0..width * height)
        .flat_map(|i| [i as u8 * 20, 255 - i as u8 * 10, (i % 2) as u8 * 255, 255])
        .collect();
    upload(&context, &texture, &pixels);
    let target = Image::new(
        &context,
        &ImageDesc::new(
            width,
            height,
            format,
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
        ),
    )
    .unwrap();
    let pipeline = Pipeline::new(&context, "blit.frag", format);
    // SAFETY: objects of this device, destroyed after one_shot waited.
    unsafe {
        let sampler_info = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::NEAREST)
            .min_filter(vk::Filter::NEAREST)
            .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .max_lod(0.0);
        let sampler = device.create_sampler(&sampler_info, None).unwrap();
        let sizes = [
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
        let layouts = [pipeline.set_layout];
        let set = device
            .allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(pool)
                    .set_layouts(&layouts),
            )
            .unwrap()[0];
        let image_info = [vk::DescriptorImageInfo::default()
            .image_view(texture.view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let sampler_info = [vk::DescriptorImageInfo::default().sampler(sampler)];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(&image_info),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(&sampler_info),
        ];
        device.update_descriptor_sets(&writes, &[]);
        pipeline.draw(&target, &[0.0; 4], Some(set));
        device.destroy_descriptor_pool(pool, None);
        device.destroy_sampler(sampler, None);
    }
    // Pixel centres sample texel centres one to one with nearest filtering,
    // and texture coordinate (0, 0) is the top-left texel.
    assert_eq!(
        read_back(&context, &target, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, 4),
        pixels
    );
}

fn pipeline_cache_is_saved_loaded_and_rejected() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let dir = tmp_dir("pipeline-cache");
    let path = dir.join("nested").join("pipeline-cache.bin");
    let with_cache = ContextOptions {
        pipeline_cache_path: Some(path.clone()),
        ..options()
    };

    let context = Context::new(&with_cache).unwrap();
    assert_eq!(context.pipeline_cache_path(), Some(path.as_path()));
    assert_ne!(context.pipeline_cache(), vk::PipelineCache::null());
    drop(Pipeline::new(
        &context,
        "solid.frag",
        vk::Format::B8G8R8A8_UNORM,
    ));
    context.save_pipeline_cache().unwrap();
    let saved = std::fs::read(&path).expect("the cache was written, creating its directory");
    let info = context.info().clone();
    assert!(saved.len() >= HEADER_VERSION_ONE_SIZE);
    assert!(
        u32::from_le_bytes(saved[0..4].try_into().unwrap()) as usize >= HEADER_VERSION_ONE_SIZE
    );
    assert_eq!(
        u32::from_le_bytes(saved[4..8].try_into().unwrap()),
        HEADER_VERSION_ONE
    );
    assert_eq!(
        u32::from_le_bytes(saved[8..12].try_into().unwrap()),
        info.vendor_id
    );
    assert_eq!(
        u32::from_le_bytes(saved[12..16].try_into().unwrap()),
        info.device_id
    );
    assert_eq!(&saved[16..32], &info.pipeline_cache_uuid);
    assert!(pipeline_cache::header_matches(
        &saved,
        info.vendor_id,
        info.device_id,
        &info.pipeline_cache_uuid
    ));
    assert!(
        !dir.join("nested").read_dir().unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".tmp-"))
    );
    drop(context);

    // A matching file is loaded: the new cache starts with the saved data.
    let reloaded = Context::new(&with_cache).unwrap();
    // SAFETY: the cache belongs to the device.
    let initial = unsafe {
        reloaded
            .device()
            .get_pipeline_cache_data(reloaded.pipeline_cache())
            .unwrap()
    };
    assert!(pipeline_cache::header_matches(
        &initial,
        info.vendor_id,
        info.device_id,
        &info.pipeline_cache_uuid
    ));
    let fresh = Context::new(&options()).unwrap();
    // SAFETY: as above.
    let empty = unsafe {
        fresh
            .device()
            .get_pipeline_cache_data(fresh.pipeline_cache())
            .unwrap()
    };
    if saved.len() > empty.len() {
        assert!(
            initial.len() > empty.len(),
            "the saved pipelines were loaded"
        );
    } else {
        testing::skip("lavapipe keeps no pipeline data in its cache (load not observable)");
    }
    drop(Pipeline::new(
        &reloaded,
        "solid.frag",
        vk::Format::B8G8R8A8_UNORM,
    ));
    drop(reloaded);

    // A cache of another device or driver is rejected: the context starts
    // with an empty cache.
    let mut foreign = saved.clone();
    foreign[16] ^= 0xff;
    std::fs::write(&path, &foreign).unwrap();
    let rejected = Context::new(&with_cache).unwrap();
    // SAFETY: as above.
    let after_rejection = unsafe {
        rejected
            .device()
            .get_pipeline_cache_data(rejected.pipeline_cache())
            .unwrap()
    };
    assert_eq!(
        after_rejection.len(),
        empty.len(),
        "the foreign cache was not loaded"
    );
    rejected.save_pipeline_cache().unwrap();
    let rewritten = std::fs::read(&path).unwrap();
    assert!(pipeline_cache::header_matches(
        &rewritten,
        info.vendor_id,
        info.device_id,
        &info.pipeline_cache_uuid
    ));
    drop(rejected);

    // Garbage and truncated files are ignored too.
    std::fs::write(&path, b"not a pipeline cache").unwrap();
    assert!(Context::new(&with_cache).is_ok());
    std::fs::write(&path, &saved[..HEADER_VERSION_ONE_SIZE - 1]).unwrap();
    assert!(Context::new(&with_cache).is_ok());

    // Without a path nothing is written.
    let without = Context::new(&options()).unwrap();
    assert_eq!(without.pipeline_cache_path(), None);
    without.save_pipeline_cache().unwrap();
}

/// A context with a cache path writes the cache when its last clone goes
/// away (nothing else in the compositor calls `save_pipeline_cache`), and
/// saves from several threads at once never share a temporary file.
fn pipeline_cache_is_saved_when_the_context_goes_away() {
    if !testing::lavapipe_or_skip() {
        return;
    }
    let dir = tmp_dir("pipeline-cache-on-drop");
    let path = dir.join("pipeline-cache.bin");
    let context = Context::new(&ContextOptions {
        pipeline_cache_path: Some(path.clone()),
        ..options()
    })
    .unwrap();
    drop(Pipeline::new(
        &context,
        "solid.frag",
        vk::Format::B8G8R8A8_UNORM,
    ));
    let info = context.info().clone();

    std::thread::scope(|scope| {
        let saves: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| context.save_pipeline_cache()))
            .collect();
        for save in saves {
            save.join().unwrap().expect("concurrent saves succeed");
        }
    });
    std::fs::remove_file(&path).unwrap();

    let clone = context.clone();
    drop(context);
    assert!(!path.exists(), "a clone still holds the device");
    drop(clone);
    let saved = std::fs::read(&path).expect("the last drop wrote the cache");
    assert!(pipeline_cache::header_matches(
        &saved,
        info.vendor_id,
        info.device_id,
        &info.pipeline_cache_uuid
    ));
    let leftovers: Vec<_> = dir
        .read_dir()
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n.to_string_lossy().contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "temporary files left: {leftovers:?}");
}

/// The bit layout of a DRM format, as drm_fourcc.h describes it in the
/// comment of its definition (`[31:0] A:R:G:B 8:8:8:8 little endian`).
const DRM_LAYOUTS: [(u32, &str); 34] = [
    (hyperwm_drm::DRM_FORMAT_ARGB8888, "[31:0] A:R:G:B 8:8:8:8"),
    (hyperwm_drm::DRM_FORMAT_XRGB8888, "[31:0] x:R:G:B 8:8:8:8"),
    (hyperwm_drm::DRM_FORMAT_ABGR8888, "[31:0] A:B:G:R 8:8:8:8"),
    (hyperwm_drm::DRM_FORMAT_XBGR8888, "[31:0] x:B:G:R 8:8:8:8"),
    (hyperwm_drm::DRM_FORMAT_BGR888, "[23:0] B:G:R"),
    (hyperwm_drm::DRM_FORMAT_RGB888, "[23:0] R:G:B"),
    (hyperwm_drm::DRM_FORMAT_RGBA4444, "[15:0] R:G:B:A 4:4:4:4"),
    (hyperwm_drm::DRM_FORMAT_RGBX4444, "[15:0] R:G:B:x 4:4:4:4"),
    (hyperwm_drm::DRM_FORMAT_BGRA4444, "[15:0] B:G:R:A 4:4:4:4"),
    (hyperwm_drm::DRM_FORMAT_BGRX4444, "[15:0] B:G:R:x 4:4:4:4"),
    (hyperwm_drm::DRM_FORMAT_RGBA5551, "[15:0] R:G:B:A 5:5:5:1"),
    (hyperwm_drm::DRM_FORMAT_RGBX5551, "[15:0] R:G:B:x 5:5:5:1"),
    (hyperwm_drm::DRM_FORMAT_BGRA5551, "[15:0] B:G:R:A 5:5:5:1"),
    (hyperwm_drm::DRM_FORMAT_BGRX5551, "[15:0] B:G:R:x 5:5:5:1"),
    (hyperwm_drm::DRM_FORMAT_ARGB1555, "[15:0] A:R:G:B 1:5:5:5"),
    (hyperwm_drm::DRM_FORMAT_XRGB1555, "[15:0] x:R:G:B 1:5:5:5"),
    (hyperwm_drm::DRM_FORMAT_RGB565, "[15:0] R:G:B 5:6:5"),
    (hyperwm_drm::DRM_FORMAT_BGR565, "[15:0] B:G:R 5:6:5"),
    (
        hyperwm_drm::DRM_FORMAT_ABGR2101010,
        "[31:0] A:B:G:R 2:10:10:10",
    ),
    (
        hyperwm_drm::DRM_FORMAT_XBGR2101010,
        "[31:0] x:B:G:R 2:10:10:10",
    ),
    (
        hyperwm_drm::DRM_FORMAT_ARGB2101010,
        "[31:0] A:R:G:B 2:10:10:10",
    ),
    (
        hyperwm_drm::DRM_FORMAT_XRGB2101010,
        "[31:0] x:R:G:B 2:10:10:10",
    ),
    (
        hyperwm_drm::DRM_FORMAT_ABGR16161616F,
        "[63:0] A:B:G:R 16:16:16:16",
    ),
    (
        hyperwm_drm::DRM_FORMAT_XBGR16161616F,
        "[63:0] x:B:G:R 16:16:16:16",
    ),
    (
        hyperwm_drm::DRM_FORMAT_ARGB16161616F,
        "[63:0] A:R:G:B 16:16:16:16",
    ),
    (
        hyperwm_drm::DRM_FORMAT_XRGB16161616F,
        "[63:0] x:R:G:B 16:16:16:16",
    ),
    (
        hyperwm_drm::DRM_FORMAT_ABGR16161616,
        "[63:0] A:B:G:R 16:16:16:16",
    ),
    (
        hyperwm_drm::DRM_FORMAT_XBGR16161616,
        "[63:0] x:B:G:R 16:16:16:16",
    ),
    (
        hyperwm_drm::DRM_FORMAT_ARGB16161616,
        "[63:0] A:R:G:B 16:16:16:16",
    ),
    (
        hyperwm_drm::DRM_FORMAT_XRGB16161616,
        "[63:0] x:R:G:B 16:16:16:16",
    ),
    (hyperwm_drm::DRM_FORMAT_R8, "[7:0] R"),
    (hyperwm_drm::DRM_FORMAT_GR88, "[15:0] G:R 8:8"),
    (hyperwm_drm::DRM_FORMAT_R16, "[15:0] R"),
    (hyperwm_drm::DRM_FORMAT_GR1616, "[31:0] G:R 16:16"),
];

/// The formats whose channels are 16-bit floats (the `F` suffix of their
/// drm_fourcc.h names).
const HALF_FLOAT_FORMATS: [u32; 4] = [
    hyperwm_drm::DRM_FORMAT_ABGR16161616F,
    hyperwm_drm::DRM_FORMAT_XBGR16161616F,
    hyperwm_drm::DRM_FORMAT_ARGB16161616F,
    hyperwm_drm::DRM_FORMAT_XRGB16161616F,
];

/// The 16-bit float encoding of 1.0 (IEEE 754 binary16).
const HALF_ONE: u64 = 0x3c00;

/// One channel of a DRM layout: its name, lowest bit and width.
#[derive(Clone, Copy, Debug)]
struct Channel {
    name: char,
    shift: u32,
    bits: u32,
}

/// Parses `[hi:0] N:N:N w:w:w` (channels listed from the most significant bit).
fn parse_layout(layout: &str) -> (u32, Vec<Channel>) {
    let mut parts = layout.split_whitespace();
    let range = parts.next().unwrap();
    let high: u32 = range
        .trim_start_matches('[')
        .split(':')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let total = high + 1;
    let names: Vec<char> = parts
        .next()
        .unwrap()
        .split(':')
        .map(|n| n.chars().next().unwrap())
        .collect();
    let widths: Vec<u32> = match parts.next() {
        Some(widths) => widths.split(':').map(|w| w.parse().unwrap()).collect(),
        None => vec![total / names.len() as u32; names.len()],
    };
    assert_eq!(widths.iter().sum::<u32>(), total, "{layout}");
    let mut shift = total;
    let channels = names
        .iter()
        .zip(&widths)
        .map(|(&name, &bits)| {
            shift -= bits;
            Channel { name, shift, bits }
        })
        .collect();
    (total, channels)
}

fn format_name(info: &FormatInfo) -> String {
    info.drm
        .to_le_bytes()
        .iter()
        .map(|&b| b as char)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn format_table_matches_the_drm_layouts() {
    // Every table entry has a layout above, and its sizes agree.
    for info in format::formats() {
        let (_, layout) = DRM_LAYOUTS
            .iter()
            .find(|(drm, _)| *drm == info.drm)
            .unwrap_or_else(|| panic!("{} has no layout", format_name(info)));
        let (bits, channels) = parse_layout(layout);
        assert_eq!(bits, info.bytes_per_pixel * 8, "{}", format_name(info));
        assert_eq!(
            channels.iter().any(|c| c.name == 'A'),
            info.has_alpha,
            "{}",
            format_name(info)
        );
        assert_eq!(format::format_info(info.drm), Some(*info));
    }
    if !testing::lavapipe_or_skip() {
        return;
    }
    let context = lavapipe_context();
    let wanted = vk::FormatFeatureFlags::TRANSFER_SRC | vk::FormatFeatureFlags::TRANSFER_DST;
    let mut checked = 0;
    for info in format::formats() {
        let name = format_name(info);
        // SAFETY: plain query.
        let properties = unsafe {
            context
                .instance()
                .get_physical_device_format_properties(context.physical_device(), info.vk)
        };
        if !properties.optimal_tiling_features.contains(wanted) {
            testing::skip(&format!(
                "{name} ({:?}) cannot be cleared and copied on this driver",
                info.vk
            ));
            continue;
        }
        let (_, layout) = DRM_LAYOUTS
            .iter()
            .find(|(drm, _)| *drm == info.drm)
            .unwrap();
        let (_, channels) = parse_layout(layout);
        let half = HALF_FLOAT_FORMATS.contains(&info.drm);
        let image = Image::new(
            &context,
            &ImageDesc::new(
                1,
                1,
                info.vk,
                vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST,
            ),
        )
        .unwrap();
        for channel in channels.iter().filter(|c| c.name != 'x') {
            // The DRM colour with only this channel at full value.
            let drm_colour: [f32; 4] =
                ['R', 'G', 'B', 'A'].map(|n| if n == channel.name { 1.0 } else { 0.0 });
            // The Vulkan texel whose view (the table's swizzle) shows that
            // colour: invert the component mapping.
            let mut texel = [0.0f32; 4];
            for (out, swizzle) in info.swizzle.iter().enumerate() {
                let source = match *swizzle {
                    vk::ComponentSwizzle::R => 0,
                    vk::ComponentSwizzle::G => 1,
                    vk::ComponentSwizzle::B => 2,
                    vk::ComponentSwizzle::A => 3,
                    vk::ComponentSwizzle::IDENTITY => out,
                    _ => continue,
                };
                texel[source] = drm_colour[out];
            }
            command::one_shot(&context, |cb| {
                transition(
                    &context,
                    cb,
                    image.raw,
                    vk::ImageLayout::UNDEFINED,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                );
                let colour = vk::ClearColorValue { float32: texel };
                // SAFETY: recording; the image is in TRANSFER_DST_OPTIMAL.
                unsafe {
                    context.device().cmd_clear_color_image(
                        cb,
                        image.raw,
                        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        &colour,
                        &[COLOR_RANGE],
                    )
                };
            })
            .unwrap();
            let bytes = read_back(
                &context,
                &image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                info.bytes_per_pixel,
            );
            let mut word = [0u8; 8];
            word[..bytes.len()].copy_from_slice(&bytes);
            let value = u64::from_le_bytes(word);
            // Compare every channel except padding.
            let mut mask = 0u64;
            let mut expected = 0u64;
            for c in channels.iter().filter(|c| c.name != 'x') {
                let field_mask = if c.bits == 64 {
                    u64::MAX
                } else {
                    (1u64 << c.bits) - 1
                } << c.shift;
                mask |= field_mask;
                if c.name == channel.name {
                    let full = if half { HALF_ONE } else { (1u64 << c.bits) - 1 };
                    expected |= full << c.shift;
                }
            }
            assert_eq!(
                value & mask,
                expected,
                "{name} ({:?}): channel {} alone, got {value:#x}",
                info.vk,
                channel.name
            );
        }
        checked += 1;
    }
    println!(
        "checked {checked} of {} formats on lavapipe",
        format::formats().len()
    );
    assert!(
        checked >= 10,
        "most formats are checked on lavapipe ({checked})"
    );
}

/// Where `main` points every cache of this test process.
fn cache_root() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("vulkan-core-cache")
}

fn caches_are_isolated_below_the_target_directory() {
    // The variables hyperwm (XDG Base Directory specification), Mesa and the
    // NVIDIA driver read for their cache directories.
    let names: Vec<&str> = testing::CACHE_VARIABLES
        .iter()
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(
        names,
        [
            "XDG_CACHE_HOME",
            "MESA_SHADER_CACHE_DIR",
            "__GL_SHADER_DISK_CACHE_PATH"
        ]
    );
    for (name, subdirectory) in testing::CACHE_VARIABLES {
        let value =
            PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is set")));
        assert_eq!(value, cache_root().join(subdirectory), "{name}");
        assert!(value.is_dir(), "{name} names a created directory");
    }
    // The persistent pipeline cache follows XDG_CACHE_HOME.
    let expected = cache_root()
        .join("xdg-cache")
        .join("hyperwm")
        .join("pipeline-cache.bin");
    assert_eq!(
        pipeline_cache::default_pipeline_cache_path(),
        Some(expected)
    );
    // A second call (another directory) changes nothing.
    // SAFETY: the cases run on this thread; no Vulkan thread reads the
    // environment, and the call returns without touching it.
    unsafe { testing::isolate_caches(&cache_root().join("ignored")) };
    assert_eq!(
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
        Some(cache_root().join("xdg-cache"))
    );
    assert!(!cache_root().join("ignored").exists());
}

fn main() {
    // SAFETY: the first statement of main; no other thread exists yet.
    unsafe { testing::use_lavapipe() };
    // SAFETY: still single-threaded. Keeps Mesa's shader cache (and any
    // other XDG cache) out of the real home.
    unsafe { testing::isolate_caches(&cache_root()) };
    testing::run_cases(&[
        (
            "caches_are_isolated_below_the_target_directory",
            &caches_are_isolated_below_the_target_directory,
        ),
        ("lavapipe_icd_search", &lavapipe_icd_search),
        (
            "loader_follows_the_driver_policy",
            &loader_follows_the_driver_policy,
        ),
        (
            "context_on_lavapipe_reports_the_device",
            &context_on_lavapipe_reports_the_device,
        ),
        (
            "selection_by_drm_node_needs_allow_software_without_a_match",
            &selection_by_drm_node_needs_allow_software_without_a_match,
        ),
        (
            "drm_node_from_an_in_process_device_fd",
            &drm_node_from_an_in_process_device_fd,
        ),
        (
            "for_drm_node_shares_one_context_per_device",
            &for_drm_node_shares_one_context_per_device,
        ),
        (
            "contexts_are_found_by_their_device",
            &contexts_are_found_by_their_device,
        ),
        (
            "an_adopted_context_leaves_the_device_alive",
            &an_adopted_context_leaves_the_device_alive,
        ),
        (
            "adoption_refuses_a_device_without_vulkan_1_3_commands",
            &adoption_refuses_a_device_without_vulkan_1_3_commands,
        ),
        (
            "buffers_are_written_and_read",
            &buffers_are_written_and_read,
        ),
        (
            "images_round_trip_through_buffers",
            &images_round_trip_through_buffers,
        ),
        (
            "host_visible_linear_images_are_mapped",
            &host_visible_linear_images_are_mapped,
        ),
        (
            "image_requests_the_device_cannot_serve_fail_cleanly",
            &image_requests_the_device_cannot_serve_fail_cleanly,
        ),
        (
            "memory_is_suballocated_and_returned",
            &memory_is_suballocated_and_returned,
        ),
        (
            "render_targets_get_blocks_of_their_own",
            &render_targets_get_blocks_of_their_own,
        ),
        (
            "command_pools_and_queue_submission",
            &command_pools_and_queue_submission,
        ),
        (
            "embedded_shaders_create_modules",
            &embedded_shaders_create_modules,
        ),
        ("solid_colour_is_rendered", &solid_colour_is_rendered),
        ("blit_samples_a_texture", &blit_samples_a_texture),
        (
            "pipeline_cache_is_saved_loaded_and_rejected",
            &pipeline_cache_is_saved_loaded_and_rejected,
        ),
        (
            "pipeline_cache_is_saved_when_the_context_goes_away",
            &pipeline_cache_is_saved_when_the_context_goes_away,
        ),
        (
            "format_table_matches_the_drm_layouts",
            &format_table_matches_the_drm_layouts,
        ),
    ]);
}
