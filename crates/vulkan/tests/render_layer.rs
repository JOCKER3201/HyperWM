// HyperWM (fleet Picture and tools, unit
// render-vulkan): the renderer's layer of hyperwm-vulkan on Mesa's lavapipe:
// mip chains, 3D images, depth-stencil attachments, several colour
// attachments, clears and scissors, premultiplied blending, the stencil
// test, uploads of damaged rectangles, read-back of a sub-rectangle with
// format conversion, the uniform ring and descriptor pools.
// `harness = false`: `main` selects lavapipe before any Vulkan instance
// exists (docs/FOUNDATION.md, "Vulkan tests"); without lavapipe every case
// prints `skipped:` and passes.
//
// Expected pixels are derived in the comments from the Vulkan
// specification's rules (UNORM conversion: round(c * 255); blending
// src * 1 + dst * (1 - src.a); linear blits average the covered texels),
// never taken from the code under test.

use std::path::{Path, PathBuf};

use ash::vk;
use hyperwm_vulkan::barrier::{self, AttachmentLoad, RenderingAttachment};
use hyperwm_vulkan::image::{COLOR_RANGE, ImageOptions, mip_level_count};
use hyperwm_vulkan::pipeline::{
    self, DescriptorPool, GraphicsPipelineDesc, NO_BLEND, PREMULTIPLIED_BLEND, StencilState,
    UniformRing,
};
use hyperwm_vulkan::testing;
use hyperwm_vulkan::transfer::{self, ReadSource, TexelRect};
use hyperwm_vulkan::{Buffer, Context, ContextOptions, Image, ImageDesc, command, shaders};

fn context() -> Option<Context> {
    if !testing::lavapipe_or_skip() {
        return None;
    }
    Some(
        Context::new(&ContextOptions {
            application_name: "hyperwm-vulkan render layer test".to_owned(),
            allow_software: true,
            ..Default::default()
        })
        .expect("a context on lavapipe"),
    )
}

fn cache_root() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("vulkan-render-layer-cache")
}

const W: u32 = 8;
const H: u32 = 8;

/// A colour render target that can be read back.
fn target(ctx: &Context, format: vk::Format) -> Image {
    Image::new(
        ctx,
        &ImageDesc::new(
            W,
            H,
            format,
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
        ),
    )
    .expect("a render target")
}

/// The solid-colour pipeline (fullscreen.vert + solid.frag: the push
/// constant's vec4 at offset 0) for `formats`, with `blends` and an optional
/// depth-stencil format.
struct Solid {
    ctx: Context,
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    modules: [vk::ShaderModule; 2],
}

impl Solid {
    fn new(
        ctx: &Context,
        formats: &[vk::Format],
        blends: &[vk::PipelineColorBlendAttachmentState],
        ds: vk::Format,
    ) -> Solid {
        let vert =
            shaders::create_module(ctx, shaders::spirv("fullscreen.vert").expect("embedded"))
                .expect("module");
        let frag = shaders::create_module(ctx, shaders::spirv("solid.frag").expect("embedded"))
            .expect("module");
        let layout = pipeline::create_pipeline_layout(
            ctx,
            &[],
            &[vk::PushConstantRange {
                stage_flags: vk::ShaderStageFlags::FRAGMENT,
                offset: 0,
                size: 16,
            }],
        )
        .expect("layout");
        let pipeline = pipeline::create_graphics_pipeline(
            ctx,
            &GraphicsPipelineDesc {
                vertex: vert,
                fragment: frag,
                layout,
                color_formats: formats,
                depth_stencil_format: ds,
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                vertex_layout: None,
                blends,
            },
        )
        .expect("pipeline");
        Solid {
            ctx: ctx.clone(),
            layout,
            pipeline,
            modules: [vert, frag],
        }
    }

    /// Records a full-viewport triangle of `rgba` under `scissor`.
    fn draw(&self, cmd: vk::CommandBuffer, rgba: [f32; 4], scissor: vk::Rect2D) {
        self.draw_with(cmd, rgba, scissor, None);
    }

    /// [`Solid::draw`] with the dynamic stencil state of a pipeline made
    /// with a depth-stencil attachment.
    fn draw_with(
        &self,
        cmd: vk::CommandBuffer,
        rgba: [f32; 4],
        scissor: vk::Rect2D,
        stencil: Option<&StencilState>,
    ) {
        let device = self.ctx.device();
        let mut bytes = [0u8; 16];
        for (i, c) in rgba.iter().enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&c.to_ne_bytes());
        }
        barrier::set_viewport(&self.ctx, cmd, 0.0, 0.0, W as f32, H as f32);
        barrier::set_scissor(&self.ctx, cmd, scissor);
        // SAFETY: recording inside a render pass instance whose formats the
        // pipeline was made for.
        unsafe {
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.pipeline);
            device.cmd_push_constants(cmd, self.layout, vk::ShaderStageFlags::FRAGMENT, 0, &bytes);
        }
        if let Some(state) = stencil {
            pipeline::record_stencil_state(&self.ctx, cmd, state);
        }
        // SAFETY: as above, with every dynamic state set.
        unsafe { device.cmd_draw(cmd, 3, 1, 0, 0) };
    }
}

impl Drop for Solid {
    fn drop(&mut self) {
        let device = self.ctx.device();
        // SAFETY: every submission using them finished (one_shot waits).
        unsafe {
            device.destroy_pipeline(self.pipeline, None);
            device.destroy_pipeline_layout(self.layout, None);
            for m in self.modules {
                device.destroy_shader_module(m, None);
            }
        }
    }
}

fn full() -> vk::Rect2D {
    vk::Rect2D {
        offset: vk::Offset2D::default(),
        extent: vk::Extent2D {
            width: W,
            height: H,
        },
    }
}

fn rect(x: i32, y: i32, w: u32, h: u32) -> vk::Rect2D {
    vk::Rect2D {
        offset: vk::Offset2D { x, y },
        extent: vk::Extent2D {
            width: w,
            height: h,
        },
    }
}

fn color_attachment(image: &Image, load: AttachmentLoad) -> RenderingAttachment {
    RenderingAttachment {
        view: image.view,
        layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        load,
        store: true,
    }
}

/// Reads the whole level 0 of a colour image left in `layout` as tightly
/// packed texels of its format.
fn read_all(ctx: &Context, image: &Image, layout: vk::ImageLayout, bpp: usize) -> Vec<u8> {
    let mut out = vec![0u8; W as usize * H as usize * bpp];
    transfer::read_region(
        ctx,
        image.raw,
        image.format,
        ReadSource::Local(layout),
        TexelRect {
            x: 0,
            y: 0,
            width: W,
            height: H,
        },
        image.format,
        W as usize * bpp,
        &mut out,
    )
    .expect("read-back");
    out
}

fn px(data: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = (y * W + x) as usize * 4;
    [data[i], data[i + 1], data[i + 2], data[i + 3]]
}

fn near(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter()
        .zip(b)
        .all(|(x, y)| (*x as i32 - y as i32).abs() <= 1)
}

fn image_options_are_checked() {
    let Some(ctx) = context() else { return };
    // floor(log2(max(w, h))) + 1.
    assert_eq!(mip_level_count(1, 1), 1);
    assert_eq!(mip_level_count(4, 4), 3);
    assert_eq!(mip_level_count(5, 3), 3);
    assert_eq!(mip_level_count(1024, 16), 11);

    let desc = ImageDesc::new(
        4,
        4,
        vk::Format::R8G8B8A8_UNORM,
        vk::ImageUsageFlags::SAMPLED,
    );
    let zero = ImageOptions {
        mip_levels: 0,
        depth: 1,
    };
    assert!(Image::new_with(&ctx, &desc, &zero).is_err());
    let too_many = ImageOptions {
        mip_levels: 4,
        depth: 1,
    };
    assert!(Image::new_with(&ctx, &desc, &too_many).is_err());
    let mut linear = desc.clone();
    linear.tiling = vk::ImageTiling::LINEAR;
    let mips = ImageOptions {
        mip_levels: 2,
        depth: 1,
    };
    assert!(Image::new_with(&ctx, &linear, &mips).is_err());
    let image = Image::new_with(&ctx, &desc, &mips).expect("two levels");
    assert_eq!(image.mip_levels(), 2);
    assert_eq!(image.subresource_range().level_count, 2);
    let plain = Image::new(&ctx, &desc).expect("one level");
    assert_eq!(plain.mip_levels(), 1);
    assert_eq!(plain.depth(), 1);
}

fn mip_chain_averages_each_level() {
    let Some(ctx) = context() else { return };
    let format = vk::Format::R8G8B8A8_UNORM;
    let usage = vk::ImageUsageFlags::SAMPLED
        | vk::ImageUsageFlags::TRANSFER_SRC
        | vk::ImageUsageFlags::TRANSFER_DST;
    let image = Image::new_with(
        &ctx,
        &ImageDesc::new(4, 4, format, usage),
        &ImageOptions {
            mip_levels: 3,
            depth: 1,
        },
    )
    .expect("a mip chain");
    // Level 0: columns 0-1 red, columns 2-3 blue.
    let mut pixels = Vec::new();
    for _y in 0..4 {
        for x in 0..4 {
            pixels.extend_from_slice(if x < 2 {
                &[255, 0, 0, 255]
            } else {
                &[0, 0, 255, 255]
            });
        }
    }
    let levels_out = command::one_shot(&ctx, |cmd| {
        barrier::record_transition(
            &ctx,
            cmd,
            image.raw,
            vk::ImageSubresourceRange {
                level_count: 3,
                ..COLOR_RANGE
            },
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        );
        let staging =
            transfer::record_upload(&ctx, cmd, image.raw, 4, 4, 4, 16, &pixels, &[(0, 0, 4, 4)])
                .expect("upload")
                .expect("a staging buffer");
        transfer::record_generate_mips(
            &ctx,
            cmd,
            image.raw,
            4,
            4,
            3,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        );
        // Copy levels 1 (2x2) and 2 (1x1) out.
        let out = Buffer::new(&ctx, 20, vk::BufferUsageFlags::TRANSFER_DST, true).expect("buffer");
        let region = |level: u32, offset: u64, size: u32| vk::BufferImageCopy {
            buffer_offset: offset,
            buffer_row_length: 0,
            buffer_image_height: 0,
            image_subresource: vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: level,
                base_array_layer: 0,
                layer_count: 1,
            },
            image_offset: vk::Offset3D::default(),
            image_extent: vk::Extent3D {
                width: size,
                height: size,
                depth: 1,
            },
        };
        // SAFETY: every level is in TRANSFER_SRC_OPTIMAL.
        unsafe {
            ctx.device().cmd_copy_image_to_buffer(
                cmd,
                image.raw,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                out.raw,
                &[region(1, 0, 2), region(2, 16, 1)],
            )
        };
        let host = [vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
            .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::HOST)
            .dst_access_mask(vk::AccessFlags2::HOST_READ)];
        // SAFETY: recording.
        unsafe {
            ctx.device()
                .cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&host))
        };
        (out, staging)
    })
    .expect("submission");
    let mut bytes = [0u8; 20];
    levels_out.0.read(0, &mut bytes);
    // Level 1: each texel averages a 2x2 block of one colour.
    assert_eq!(&bytes[0..4], &[255, 0, 0, 255]);
    assert_eq!(&bytes[4..8], &[0, 0, 255, 255]);
    assert_eq!(&bytes[8..12], &[255, 0, 0, 255]);
    assert_eq!(&bytes[12..16], &[0, 0, 255, 255]);
    // Level 2: the average of red and blue, 255 / 2 = 127.5 -> 127 or 128.
    let l2 = [bytes[16], bytes[17], bytes[18], bytes[19]];
    assert!(
        near(l2, [128, 0, 128, 255]) || near(l2, [127, 0, 127, 255]),
        "{l2:?}"
    );
}

fn clears_and_scissors_touch_only_their_rectangles() {
    let Some(ctx) = context() else { return };
    let format = vk::Format::R8G8B8A8_UNORM;
    let image = target(&ctx, format);
    let solid = Solid::new(&ctx, &[format], &[NO_BLEND], vk::Format::UNDEFINED);
    command::one_shot(&ctx, |cmd| {
        barrier::record_transition(
            &ctx,
            cmd,
            image.raw,
            COLOR_RANGE,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        );
        barrier::begin_rendering(
            &ctx,
            cmd,
            full(),
            &[color_attachment(
                &image,
                AttachmentLoad::ClearColor([0.0, 0.0, 0.0, 1.0]),
            )],
            None,
        );
        barrier::clear_color_rects(
            &ctx,
            cmd,
            0,
            vk::ClearColorValue {
                float32: [0.0, 1.0, 0.0, 1.0],
            },
            &[rect(1, 1, 2, 3)],
        );
        solid.draw(cmd, [1.0, 0.0, 0.0, 1.0], rect(5, 5, 2, 2));
        barrier::end_rendering(&ctx, cmd);
    })
    .expect("submission");
    let data = read_all(&ctx, &image, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, 4);
    for y in 0..H {
        for x in 0..W {
            let expected = if (1..3).contains(&x) && (1..4).contains(&y) {
                [0, 255, 0, 255]
            } else if (5..7).contains(&x) && (5..7).contains(&y) {
                [255, 0, 0, 255]
            } else {
                [0, 0, 0, 255]
            };
            assert_eq!(px(&data, x, y), expected, "pixel {x},{y}");
        }
    }
}

fn premultiplied_blending_is_over() {
    let Some(ctx) = context() else { return };
    let format = vk::Format::R8G8B8A8_UNORM;
    let image = target(&ctx, format);
    let solid = Solid::new(
        &ctx,
        &[format],
        &[PREMULTIPLIED_BLEND],
        vk::Format::UNDEFINED,
    );
    command::one_shot(&ctx, |cmd| {
        barrier::record_transition(
            &ctx,
            cmd,
            image.raw,
            COLOR_RANGE,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        );
        barrier::begin_rendering(
            &ctx,
            cmd,
            full(),
            &[color_attachment(
                &image,
                AttachmentLoad::ClearColor([0.0, 0.0, 1.0, 1.0]),
            )],
            None,
        );
        // Premultiplied red at half opacity.
        solid.draw(cmd, [0.5, 0.0, 0.0, 0.5], full());
        barrier::end_rendering(&ctx, cmd);
    })
    .expect("submission");
    let data = read_all(&ctx, &image, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, 4);
    // src + dst * (1 - 0.5): r = 0.5, g = 0, b = 0.5, a = 0.5 + 0.5 = 1.
    assert!(
        near(px(&data, 3, 3), [128, 0, 128, 255]),
        "{:?}",
        px(&data, 3, 3)
    );
}

fn second_attachment_keeps_its_contents_when_masked() {
    let Some(ctx) = context() else { return };
    let format = vk::Format::R8G8B8A8_UNORM;
    let first = target(&ctx, format);
    let second = target(&ctx, format);
    let mut masked = NO_BLEND;
    masked.color_write_mask = vk::ColorComponentFlags::empty();
    let solid = Solid::new(
        &ctx,
        &[format, format],
        &[NO_BLEND, masked],
        vk::Format::UNDEFINED,
    );
    command::one_shot(&ctx, |cmd| {
        for image in [&first, &second] {
            barrier::record_transition(
                &ctx,
                cmd,
                image.raw,
                COLOR_RANGE,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            );
        }
        barrier::begin_rendering(
            &ctx,
            cmd,
            full(),
            &[
                color_attachment(&first, AttachmentLoad::ClearColor([0.0, 0.0, 0.0, 0.0])),
                color_attachment(&second, AttachmentLoad::ClearColor([0.0, 0.0, 1.0, 1.0])),
            ],
            None,
        );
        solid.draw(cmd, [1.0, 1.0, 0.0, 1.0], full());
        barrier::end_rendering(&ctx, cmd);
    })
    .expect("submission");
    let a = read_all(&ctx, &first, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, 4);
    let b = read_all(&ctx, &second, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, 4);
    assert_eq!(px(&a, 2, 6), [255, 255, 0, 255]);
    assert_eq!(px(&b, 2, 6), [0, 0, 255, 255]);
}

fn stencil_test_limits_draws() {
    let Some(ctx) = context() else { return };
    let Some(ds_format) = hyperwm_vulkan::format::depth_stencil_format(&ctx) else {
        testing::skip("a depth-stencil format");
        return;
    };
    let format = vk::Format::R8G8B8A8_UNORM;
    let image = target(&ctx, format);
    let ds = Image::new(
        &ctx,
        &ImageDesc::new(
            W,
            H,
            ds_format,
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
        ),
    )
    .expect("a depth-stencil image");
    assert_eq!(
        ds.aspects(),
        vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL
    );
    let solid = Solid::new(&ctx, &[format], &[NO_BLEND], ds_format);
    command::one_shot(&ctx, |cmd| {
        barrier::record_transition(
            &ctx,
            cmd,
            image.raw,
            COLOR_RANGE,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        );
        barrier::record_transition(
            &ctx,
            cmd,
            ds.raw,
            ds.subresource_range(),
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
        );
        let ds_attachment = RenderingAttachment {
            view: ds.view,
            layout: vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
            load: AttachmentLoad::ClearDepthStencil(1.0, 0),
            store: true,
        };
        barrier::begin_rendering(
            &ctx,
            cmd,
            full(),
            &[color_attachment(
                &image,
                AttachmentLoad::ClearColor([0.0, 0.0, 0.0, 1.0]),
            )],
            Some(&ds_attachment),
        );
        // Stencil 1 in the left half (glClear(GL_STENCIL_BUFFER_BIT) under a scissor).
        barrier::clear_stencil_rects(&ctx, cmd, 1, &[rect(0, 0, W / 2, H)]);
        // White with the test off (GL's initial state) in the bottom row,
        // then red where the stencil is 1 (glStencilFunc(GL_EQUAL, 1, 0xFF)).
        solid.draw_with(
            cmd,
            [1.0, 1.0, 1.0, 1.0],
            rect(0, H as i32 - 1, W, 1),
            Some(&StencilState::default()),
        );
        solid.draw_with(
            cmd,
            [1.0, 0.0, 0.0, 1.0],
            full(),
            Some(&StencilState {
                enabled: true,
                compare: vk::CompareOp::EQUAL,
                reference: 1,
                write_mask: 0,
                ..Default::default()
            }),
        );
        barrier::end_rendering(&ctx, cmd);
    })
    .expect("submission");
    let data = read_all(&ctx, &image, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, 4);
    assert_eq!(px(&data, 1, 4), [255, 0, 0, 255]);
    assert_eq!(px(&data, 6, 4), [0, 0, 0, 255]);
    // The bottom row: red over white on the left, white on the right.
    assert_eq!(px(&data, 1, H - 1), [255, 0, 0, 255]);
    assert_eq!(px(&data, 6, H - 1), [255, 255, 255, 255]);
}

fn read_region_converts_and_keeps_padding() {
    let Some(ctx) = context() else { return };
    let format = vk::Format::B8G8R8A8_UNORM;
    let image = target(&ctx, format);
    command::one_shot(&ctx, |cmd| {
        barrier::record_transition(
            &ctx,
            cmd,
            image.raw,
            COLOR_RANGE,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        );
        barrier::begin_rendering(
            &ctx,
            cmd,
            full(),
            &[color_attachment(
                &image,
                AttachmentLoad::ClearColor([0.0, 0.0, 1.0, 1.0]),
            )],
            None,
        );
        barrier::clear_color_rects(
            &ctx,
            cmd,
            0,
            vk::ClearColorValue {
                float32: [1.0, 0.0, 0.0, 1.0],
            },
            &[rect(2, 3, 2, 1)],
        );
        barrier::end_rendering(&ctx, cmd);
    })
    .expect("submission");
    // A 3x2 rectangle at (1, 3) into rows of 16 bytes (12 used, 4 padding).
    let r = TexelRect {
        x: 1,
        y: 3,
        width: 3,
        height: 2,
    };
    let mut same = vec![0xeeu8; 32];
    transfer::read_region(
        &ctx,
        image.raw,
        format,
        ReadSource::Local(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL),
        r,
        format,
        16,
        &mut same,
    )
    .expect("read-back");
    // B8G8R8A8 stores blue, green, red, alpha: blue is [255, 0, 0, 255],
    // red [0, 0, 255, 255]. Row 0: blue, red, red; row 1: blue x3.
    assert_eq!(
        &same[0..12],
        &[255, 0, 0, 255, 0, 0, 255, 255, 0, 0, 255, 255]
    );
    assert_eq!(&same[12..16], &[0xee; 4]);
    assert_eq!(
        &same[16..28],
        &[255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255]
    );
    let mut converted = vec![0xeeu8; 32];
    match transfer::read_region(
        &ctx,
        image.raw,
        format,
        ReadSource::Local(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL),
        r,
        vk::Format::R8G8B8A8_UNORM,
        16,
        &mut converted,
    ) {
        Ok(()) => {
            // R8G8B8A8 stores red first: blue is [0, 0, 255, 255], red [255, 0, 0, 255].
            assert_eq!(
                &converted[0..12],
                &[0, 0, 255, 255, 255, 0, 0, 255, 255, 0, 0, 255]
            );
            assert_eq!(&converted[12..16], &[0xee; 4]);
        }
        Err(hyperwm_vulkan::Error::Unsupported(why)) => testing::skip(&why),
        Err(e) => panic!("read-back with conversion: {e}"),
    }
    // The rectangle must lie inside the output.
    let mut small = vec![0u8; 8];
    assert!(
        transfer::read_region(
            &ctx,
            image.raw,
            format,
            ReadSource::Local(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL),
            r,
            format,
            16,
            &mut small
        )
        .is_err()
    );
}

fn uploads_touch_only_the_damage() {
    let Some(ctx) = context() else { return };
    let format = vk::Format::R8G8B8A8_UNORM;
    let image = Image::new(
        &ctx,
        &ImageDesc::new(
            W,
            H,
            format,
            vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_DST
                | vk::ImageUsageFlags::TRANSFER_SRC,
        ),
    )
    .expect("an image");
    let zeros = vec![0u8; (W * H * 4) as usize];
    // Rows of 40 bytes (32 used): the stride is honoured.
    let marked = vec![0xabu8; 40 * H as usize];
    let _staging = command::one_shot(&ctx, |cmd| {
        barrier::record_transition(
            &ctx,
            cmd,
            image.raw,
            COLOR_RANGE,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        );
        let a = transfer::record_upload(
            &ctx,
            cmd,
            image.raw,
            4,
            W,
            H,
            W * 4,
            &zeros,
            &[(0, 0, W as i32, H as i32)],
        )
        .expect("upload");
        barrier::record_transition(
            &ctx,
            cmd,
            image.raw,
            COLOR_RANGE,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        );
        // Damage (1, 1, 2x1) and a rectangle partly outside the image.
        let b = transfer::record_upload(
            &ctx,
            cmd,
            image.raw,
            4,
            W,
            H,
            40,
            &marked,
            &[(1, 1, 2, 1), (7, 7, 5, 5)],
        )
        .expect("upload");
        barrier::record_transition(
            &ctx,
            cmd,
            image.raw,
            COLOR_RANGE,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        );
        (a, b)
    })
    .expect("submission");
    let data = read_all(&ctx, &image, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, 4);
    for y in 0..H {
        for x in 0..W {
            let touched = (y == 1 && (1..3).contains(&x)) || (x == 7 && y == 7);
            let expected = if touched { [0xab; 4] } else { [0; 4] };
            assert_eq!(px(&data, x, y), expected, "pixel {x},{y}");
        }
    }
    // Nothing left after clipping: no staging buffer.
    let none = command::one_shot(&ctx, |cmd| {
        transfer::record_upload(
            &ctx,
            cmd,
            image.raw,
            4,
            W,
            H,
            W * 4,
            &zeros,
            &[(9, 9, 2, 2)],
        )
        .expect("clipped upload")
    })
    .expect("submission");
    assert!(none.is_none());
}

fn images_3d_upload_and_view() {
    let Some(ctx) = context() else { return };
    let format = vk::Format::R16G16B16A16_SFLOAT;
    let image = Image::new_with(
        &ctx,
        &ImageDesc::new(
            2,
            2,
            format,
            vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_DST
                | vk::ImageUsageFlags::TRANSFER_SRC,
        ),
        &ImageOptions {
            mip_levels: 1,
            depth: 2,
        },
    )
    .expect("a 3D image");
    assert_eq!(image.depth(), 2);
    assert_ne!(image.view, vk::ImageView::null());
    let data: Vec<u8> = (0..64u8).collect();
    let out = Buffer::new(&ctx, 64, vk::BufferUsageFlags::TRANSFER_DST, true).expect("buffer");
    let _staging = command::one_shot(&ctx, |cmd| {
        barrier::record_transition(
            &ctx,
            cmd,
            image.raw,
            COLOR_RANGE,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        );
        let s = transfer::record_upload_3d(
            &ctx,
            cmd,
            image.raw,
            8,
            vk::Extent3D {
                width: 2,
                height: 2,
                depth: 2,
            },
            &data,
        )
        .expect("upload");
        barrier::record_transition(
            &ctx,
            cmd,
            image.raw,
            COLOR_RANGE,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        );
        let region = vk::BufferImageCopy {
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
                width: 2,
                height: 2,
                depth: 2,
            },
        };
        // SAFETY: the image is in TRANSFER_SRC_OPTIMAL.
        unsafe {
            ctx.device().cmd_copy_image_to_buffer(
                cmd,
                image.raw,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                out.raw,
                &[region],
            )
        };
        let host = [vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
            .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::HOST)
            .dst_access_mask(vk::AccessFlags2::HOST_READ)];
        // SAFETY: recording.
        unsafe {
            ctx.device()
                .cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&host))
        };
        s
    })
    .expect("submission");
    let mut back = [0u8; 64];
    out.read(0, &mut back);
    assert_eq!(back.to_vec(), data);
    // Too little data is refused.
    let refused = command::one_shot(&ctx, |cmd| {
        transfer::record_upload_3d(
            &ctx,
            cmd,
            image.raw,
            8,
            vk::Extent3D {
                width: 2,
                height: 2,
                depth: 2,
            },
            &data[..10],
        )
        .is_err()
    })
    .expect("submission");
    assert!(refused);
}

fn uniform_ring_aligns_and_resets() {
    let Some(ctx) = context() else { return };
    let mut ring = UniformRing::new(&ctx, 1024).expect("a ring");
    let alignment = ring.alignment();
    assert!(alignment >= 16 && alignment.is_power_of_two());
    let a = ring.push(&[1u8; 20], 32).expect("room");
    let b = ring.push(&[2u8; 4], 16).expect("room");
    assert_eq!(a, 0);
    // The second block starts at the first aligned offset after 32 bytes.
    assert_eq!(u64::from(b), 32u64.div_ceil(alignment) * alignment);
    while ring.push(&[3u8; 16], 16).is_some() {}
    assert!(ring.used() <= ring.size());
    ring.reset();
    assert_eq!(ring.push(&[4u8; 4], 16), Some(0));
}

fn descriptor_pool_hands_out_sets_and_resets() {
    let Some(ctx) = context() else { return };
    let layout = pipeline::create_descriptor_set_layout(
        &ctx,
        &[vk::DescriptorSetLayoutBinding::default()
            .binding(0)
            .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)],
    )
    .expect("a layout");
    let pool = DescriptorPool::new(
        &ctx,
        2,
        &[vk::DescriptorPoolSize {
            ty: vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC,
            descriptor_count: 2,
        }],
    )
    .expect("a pool");
    let a = pool.allocate(layout).expect("a set");
    let b = pool.allocate(layout).expect("a second set");
    assert_ne!(a, b);
    // Allocating beyond maxSets may fail or succeed (implementation
    // dependent); after a reset the pool hands out sets again.
    let _ = pool.allocate(layout);
    pool.reset().expect("reset");
    assert!(pool.allocate(layout).is_some());
    drop(pool);
    // SAFETY: no set of the layout is in use.
    unsafe { ctx.device().destroy_descriptor_set_layout(layout, None) };
}

fn main() {
    // SAFETY: the first statement of main; no other thread exists yet.
    unsafe { testing::use_lavapipe() };
    // SAFETY: still single-threaded.
    unsafe { testing::isolate_caches(&cache_root()) };
    testing::run_cases(&[
        ("image_options_are_checked", &image_options_are_checked),
        (
            "mip_chain_averages_each_level",
            &mip_chain_averages_each_level,
        ),
        (
            "clears_and_scissors_touch_only_their_rectangles",
            &clears_and_scissors_touch_only_their_rectangles,
        ),
        (
            "premultiplied_blending_is_over",
            &premultiplied_blending_is_over,
        ),
        (
            "second_attachment_keeps_its_contents_when_masked",
            &second_attachment_keeps_its_contents_when_masked,
        ),
        ("stencil_test_limits_draws", &stencil_test_limits_draws),
        (
            "read_region_converts_and_keeps_padding",
            &read_region_converts_and_keeps_padding,
        ),
        (
            "uploads_touch_only_the_damage",
            &uploads_touch_only_the_damage,
        ),
        ("images_3d_upload_and_view", &images_3d_upload_and_view),
        (
            "uniform_ring_aligns_and_resets",
            &uniform_ring_aligns_and_resets,
        ),
        (
            "descriptor_pool_hands_out_sets_and_resets",
            &descriptor_pool_hands_out_sets_and_resets,
        ),
    ]);
}
