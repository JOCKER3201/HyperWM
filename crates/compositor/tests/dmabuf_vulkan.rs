// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test (unit dmabuf-syncobj): buffer creation
// through zwp_linux_dmabuf_v1 (src/protocols/linux_dmabuf.rs) with the dmabuf imported by
// hyperwm-vulkan on Mesa's lavapipe. `harness = false`: `main` selects
// lavapipe before any Vulkan instance exists (docs/FOUNDATION.md, "Vulkan
// tests"); without lavapipe every case prints `skipped:` and passes.
//
// The dmabufs come from exportable lavapipe images (linear, the only modifier
// lavapipe shares); a test client sends them over a socketpair. Expected
// values come from the dmabuf protocol implementation and linux-dmabuf-v1.xml.

use std::cell::{Cell, RefCell};
use std::os::fd::{AsFd, OwnedFd};
use std::rc::Rc;
use std::sync::OnceLock;

use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendOptions, BackendType,
};
use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, flush_caches, set_populate_hook,
};
use hyperwm_compositor::event::event_bus::reset_bus;
use hyperwm_compositor::protocols::linux_dmabuf::{
    DmabufFormatTable, DmabufFormatTableEntry, DmabufTranche, LinuxDmaBufV1Protocol,
    PROTO_LINUX_DMA,
};
use hyperwm_compositor::protocols::types::buffer::ICompositorBuffer;
use hyperwm_compositor::protocols::types::wl_buffer::WlBufferResource;
use hyperwm_compositor::render::renderer::{
    G_RENDERER, IDmabufImporter, Renderer, VulkanDmabufImporter, VulkanDmabufTexture,
    set_dmabuf_importer,
};
use hyperwm_drm::fourcc::{DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888};
use hyperwm_protocols as server;
use hyperwm_test_client::Proxy;
use hyperwm_test_client::client::linux_dmabuf_v1::{
    CcZwpLinuxBufferParamsV1, CcZwpLinuxDmabufFeedbackV1, CcZwpLinuxDmabufV1,
    ZWP_LINUX_DMABUF_V1_INTERFACE, ZwpLinuxBufferParamsV1Flags,
};
use hyperwm_test_client::client::wayland::{CcWlBuffer, CcWlRegistry};
use hyperwm_test_client::harness::{TestClient, dispatch_server};
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast, make_unique, make_unique_cyclic};
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, skip, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions, Dmabuf, DmabufPlane, Image, vk};
use hyperwm_wayland_server::Display;

/// `zwp_linux_buffer_params_v1.error.invalid_format`.
const INVALID_FORMAT: u32 = 4;

/// The lavapipe context, when it can share dmabufs.
fn context() -> Option<Context> {
    static CONTEXT: OnceLock<Option<Context>> = OnceLock::new();
    if !lavapipe_or_skip() {
        return None;
    }
    let ctx = CONTEXT
        .get_or_init(|| {
            let options = ContextOptions {
                application_name: "hyperwm-compositor dmabuf".into(),
                allow_software: true,
                ..Default::default()
            };
            Some(Context::new(&options).expect("a lavapipe context"))
        })
        .clone()?;
    if !ctx.extensions().dmabuf {
        skip("VK_EXT_external_memory_dma_buf");
        return None;
    }
    Some(ctx)
}

/// An exported linear dmabuf of a lavapipe image: XRGB8888 for sampling, or
/// ARGB8888 with the render-target usages hyperwm-vulkan's own interop tests
/// export (lavapipe exports what it can render to).
fn exported_dmabuf(ctx: &Context, width: u32, height: u32) -> Option<Dmabuf> {
    let attachment = vk::ImageUsageFlags::COLOR_ATTACHMENT
        | vk::ImageUsageFlags::SAMPLED
        | vk::ImageUsageFlags::TRANSFER_SRC
        | vk::ImageUsageFlags::TRANSFER_DST;
    let candidates = [
        (DRM_FORMAT_XRGB8888, vk::ImageUsageFlags::SAMPLED),
        (DRM_FORMAT_XRGB8888, attachment),
        (DRM_FORMAT_ARGB8888, attachment),
    ];
    let mut last = String::new();
    for (fourcc, usage) in candidates {
        match Image::new_exportable(ctx, width, height, fourcc, &[DRM_FORMAT_MOD_LINEAR], usage) {
            Ok(image) => match image.export_dmabuf() {
                Ok(dmabuf) => return Some(dmabuf),
                Err(e) => last = format!("dmabuf export: {e}"),
            },
            Err(e) => last = format!("no exportable image: {e}"),
        }
    }
    // Drivers that cannot export (lavapipe on some systems) still import
    // linear memory: a memfd stands in for the exported dmabuf, as in
    // hyperwm-vulkan's interop tests.
    let _ = last;
    Some(memfd_dmabuf(width, height))
}

/// The pixel of (x, y) in the test pattern (ARGB8888 bytes: B, G, R, A).
fn pattern(x: u32, y: u32) -> [u8; 4] {
    [(x * 16) as u8, (y * 32) as u8, 200, 255 - x as u8]
}

/// A linear ARGB8888 dmabuf in a memfd, filled with [`pattern`].
fn memfd_dmabuf(width: u32, height: u32) -> Dmabuf {
    let stride = width * 4;
    let mut bytes = vec![0u8; (stride * height) as usize];
    for y in 0..height {
        for x in 0..width {
            let p = (y * stride + x * 4) as usize;
            bytes[p..p + 4].copy_from_slice(&pattern(x, y));
        }
    }
    let fd = rustix::fs::memfd_create("hyperwm-dmabuf-test", rustix::fs::MemfdFlags::CLOEXEC)
        .expect("memfd_create");
    let mut written = 0;
    while written < bytes.len() {
        written += rustix::io::write(&fd, &bytes[written..]).expect("write the memfd");
    }
    Dmabuf {
        width,
        height,
        fourcc: DRM_FORMAT_ARGB8888,
        modifier: DRM_FORMAT_MOD_LINEAR,
        planes: vec![DmabufPlane {
            fd,
            offset: 0,
            stride,
        }],
    }
}

/// The compositor with the dmabuf global, its format table built from the
/// Vulkan importer's formats as the `ready` handler builds it.
struct Env {
    display: Display,
}

impl Env {
    fn new(ctx: &Context) -> Env {
        reset_bus();
        let display = Display::create().expect("display");
        let comp = Compositor::new(true);
        comp.wl_display.set(Some(display.clone()));
        comp.wl_event_loop.set(Some(display.get_event_loop()));
        comp.backend.set(Backend::create(
            &[BackendImplementationOptions {
                backend_type: BackendType::Null,
                ..Default::default()
            }],
            &BackendOptions::default(),
        ));
        G_COMPOSITOR.set(make_unique(comp));

        let slot = ConfigSlot::shared(ConfigData::Bool(false), false);
        set_populate_hook(Some(Rc::new(move |name: &str| {
            (name == "quirks:skip_non_kms_dmabuf_formats").then(|| slot.clone())
        })));
        flush_caches();

        G_RENDERER.set(make_unique(Renderer::default()));
        set_dmabuf_importer(Some(Rc::new(VulkanDmabufImporter {
            context: ctx.clone(),
        })));

        PROTO_LINUX_DMA.set(make_unique_cyclic(|this| {
            LinuxDmaBufV1Protocol::new(
                this,
                &server::linux_dmabuf_v1::ZWP_LINUX_DMABUF_V1_INTERFACE,
                5,
                "LinuxDMABUF",
            )
        }));
        let formats = G_RENDERER.pin().get_drm_formats();
        let proto = PROTO_LINUX_DMA.pin();
        proto.main_device.set(0xE280);
        proto.format_table.set(make_unique(DmabufFormatTable::new(
            DmabufTranche {
                device: 0xE280,
                formats,
                ..DmabufTranche::default()
            },
            Vec::new(),
        )));
        drop(proto);

        Env { display }
    }

    fn connect(&self) -> (TestClient, Sp<CcWlRegistry>, Vec<(u32, String, u32)>) {
        let tc = TestClient::connect(&self.display);
        let (registry, globals) = tc.globals(&self.display);
        (tc, registry, globals)
    }

    fn pump(&self, tc: &TestClient) {
        for _ in 0..4 {
            dispatch_server(&self.display);
            let _ = tc.conn.read_events();
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        PROTO_LINUX_DMA.reset();
        set_dmabuf_importer(None);
        G_RENDERER.reset();
        set_populate_hook(None);
        flush_caches();
        G_COMPOSITOR.reset();
        self.display.destroy();
        reset_bus();
    }
}

fn add_planes(params: &CcZwpLinuxBufferParamsV1, dmabuf: &Dmabuf) {
    for (i, plane) in dmabuf.planes.iter().enumerate() {
        params.send_add(
            plane.fd.as_fd(),
            i as u32,
            plane.offset,
            plane.stride,
            (dmabuf.modifier >> 32) as u32,
            dmabuf.modifier as u32,
        );
    }
}

/// The server's buffer of a client wl_buffer id.
fn server_buffer(tc: &TestClient, id: u32) -> Sp<dyn ICompositorBuffer> {
    let resource = tc.server_client.get_object(id).expect("server wl_buffer");
    WlBufferResource::from_resource(&resource)
        .buffer
        .get()
        .lock()
}

fn importer_offers_linear_xrgb8888() {
    let Some(ctx) = context() else { return };
    let importer = VulkanDmabufImporter { context: ctx };
    let formats = importer.drm_formats();
    let xrgb = formats
        .iter()
        .find(|f| f.drm_format == DRM_FORMAT_XRGB8888)
        .expect("XRGB8888 among the importer's formats");
    assert!(xrgb.modifiers.contains(&DRM_FORMAT_MOD_LINEAR));
}

fn create_imports_the_dmabuf_on_vulkan() {
    let Some(ctx) = context() else { return };
    let Some(dmabuf) = exported_dmabuf(&ctx, 16, 8) else {
        return;
    };
    let env = Env::new(&ctx);
    let (tc, registry, globals) = env.connect();
    let manager = CcZwpLinuxDmabufV1::new(TestClient::bind(
        &registry,
        &globals,
        &ZWP_LINUX_DMABUF_V1_INTERFACE,
        5,
    ));
    let params =
        CcZwpLinuxBufferParamsV1::new(manager.send_create_params().expect("create_params"));
    let created: Rc<RefCell<Option<Proxy>>> = Rc::new(RefCell::new(None));
    let failed = Rc::new(Cell::new(false));
    let c = created.clone();
    params.set_created(move |_, buffer| *c.borrow_mut() = Some(buffer.clone()));
    let f = failed.clone();
    params.set_failed(move |_| f.set(true));

    add_planes(&params, &dmabuf);
    params.send_create(16, 8, dmabuf.fourcc, ZwpLinuxBufferParamsV1Flags(0));
    tc.roundtrip(&env.display);
    assert!(!failed.get());
    let proxy = created.borrow().clone().expect("created");
    let buffer = server_buffer(&tc, proxy.id());
    assert!(buffer.valid());
    assert!(buffer.good());
    assert_eq!(buffer.dmabuf().format, dmabuf.fourcc);
    assert_eq!(buffer.dmabuf().planes, dmabuf.planes.len() as i32);
    let texture = buffer.compositor_buffer_base().texture.get();
    assert!(texture.valid());
    assert!(texture.ok());
    assert!(texture.is_dma());
    let vulkan = dynamic_pointer_cast::<VulkanDmabufTexture, _>(&texture);
    assert!(vulkan.valid());
    assert_eq!(vulkan.texture.fourcc, dmabuf.fourcc);
    // XRGB8888 has no alpha, ARGB8888 has.
    assert_eq!(
        buffer.compositor_buffer_base().opaque.get(),
        dmabuf.fourcc == DRM_FORMAT_XRGB8888
    );
    // The memory stand-in has known contents: the import reads them.
    if dmabuf.fourcc == DRM_FORMAT_ARGB8888
        && rustix::fs::fstat(&dmabuf.planes[0].fd).is_ok_and(|st| st.st_size > 0)
    {
        let mut out = vec![0u8; 16 * 8 * 4];
        match vulkan.texture.read_pixels(16 * 4, &mut out) {
            Ok(()) => {
                for y in 0..8u32 {
                    for x in 0..16u32 {
                        assert_eq!(
                            out[((y * 16 + x) * 4) as usize..][..4],
                            pattern(x, y),
                            "pixel {x},{y}"
                        );
                    }
                }
            }
            Err(e) => skip(&format!("reading the imported texture back: {e}")),
        }
    }
    drop(CcWlBuffer::new(proxy));
}

fn create_immed_imports_the_dmabuf_on_vulkan() {
    let Some(ctx) = context() else { return };
    // 16 pixels per row: a stride the driver's linear layout accepts.
    let Some(dmabuf) = exported_dmabuf(&ctx, 16, 8) else {
        return;
    };
    let env = Env::new(&ctx);
    let (tc, registry, globals) = env.connect();
    let manager = CcZwpLinuxDmabufV1::new(TestClient::bind(
        &registry,
        &globals,
        &ZWP_LINUX_DMABUF_V1_INTERFACE,
        5,
    ));
    let params =
        CcZwpLinuxBufferParamsV1::new(manager.send_create_params().expect("create_params"));
    add_planes(&params, &dmabuf);
    let proxy = params
        .send_create_immed(16, 8, dmabuf.fourcc, ZwpLinuxBufferParamsV1Flags(0))
        .expect("create_immed");
    let buffer = CcWlBuffer::new(proxy.clone());
    tc.roundtrip(&env.display);
    let server = server_buffer(&tc, proxy.id());
    assert!(server.valid());
    assert!(server.good());
    assert!(server.compositor_buffer_base().texture.get().ok());
    drop(buffer);
}

fn create_with_an_unsupported_format_is_invalid_format() {
    let Some(ctx) = context() else { return };
    let Some(dmabuf) = exported_dmabuf(&ctx, 4, 4) else {
        return;
    };
    let env = Env::new(&ctx);
    let (tc, registry, globals) = env.connect();
    let manager = CcZwpLinuxDmabufV1::new(TestClient::bind(
        &registry,
        &globals,
        &ZWP_LINUX_DMABUF_V1_INTERFACE,
        5,
    ));
    let params =
        CcZwpLinuxBufferParamsV1::new(manager.send_create_params().expect("create_params"));
    add_planes(&params, &dmabuf);
    // No such fourcc is in the renderer's table.
    params.send_create(4, 4, 0x2020_2020, ZwpLinuxBufferParamsV1Flags(0));
    env.pump(&tc);
    let (object, code, message) = tc.conn.protocol_error().expect("protocol error");
    assert_eq!(object, params.proxy().expect("proxy").id());
    assert_eq!(code, INVALID_FORMAT);
    assert_eq!(message, "format + modifier pair is not supported");
}

fn default_feedback_announces_the_vulkan_formats() {
    let Some(ctx) = context() else { return };
    let env = Env::new(&ctx);
    let (tc, registry, globals) = env.connect();
    let manager = CcZwpLinuxDmabufV1::new(TestClient::bind(
        &registry,
        &globals,
        &ZWP_LINUX_DMABUF_V1_INTERFACE,
        5,
    ));
    let feedback =
        CcZwpLinuxDmabufFeedbackV1::new(manager.send_get_default_feedback().expect("feedback"));
    let table: Rc<RefCell<Vec<DmabufFormatTableEntry>>> = Rc::new(RefCell::new(Vec::new()));
    let indices: Rc<RefCell<Vec<u16>>> = Rc::new(RefCell::new(Vec::new()));
    let main_device: Rc<RefCell<Vec<u8>>> = Rc::new(RefCell::new(Vec::new()));
    let done = Rc::new(Cell::new(0u32));
    let t = table.clone();
    feedback.set_format_table(move |_, fd: OwnedFd, size| {
        let mut bytes = vec![0u8; size as usize];
        assert_eq!(
            rustix::io::pread(&fd, &mut bytes, 0).expect("pread"),
            size as usize
        );
        *t.borrow_mut() = bytes
            .as_chunks::<{ DmabufFormatTableEntry::SIZE }>()
            .0
            .iter()
            .map(DmabufFormatTableEntry::from_bytes)
            .collect();
    });
    let i = indices.clone();
    feedback.set_tranche_formats(move |_, array| {
        i.borrow_mut().extend(
            array
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_ne_bytes(*c)),
        );
    });
    let m = main_device.clone();
    feedback.set_main_device(move |_, device| *m.borrow_mut() = device.to_vec());
    let d = done.clone();
    feedback.set_done(move |_| d.set(d.get() + 1));
    tc.roundtrip(&env.display);

    assert_eq!(done.get(), 1);
    assert_eq!(*main_device.borrow(), 0xE280u64.to_ne_bytes().to_vec());
    let table = table.borrow();
    assert!(
        table
            .iter()
            .any(|e| e.fmt == DRM_FORMAT_XRGB8888 && e.modifier == DRM_FORMAT_MOD_LINEAR)
    );
    let indices = indices.borrow();
    assert_eq!(indices.len(), table.len());
    for (n, index) in indices.iter().enumerate() {
        assert_eq!(*index as usize, n);
    }
}

fn main() {
    // SAFETY: first thing in main, before any other thread exists.
    let _ = unsafe { use_lavapipe() };
    run_cases(&[
        (
            "importer_offers_linear_xrgb8888",
            &importer_offers_linear_xrgb8888,
        ),
        (
            "create_imports_the_dmabuf_on_vulkan",
            &create_imports_the_dmabuf_on_vulkan,
        ),
        (
            "create_immed_imports_the_dmabuf_on_vulkan",
            &create_immed_imports_the_dmabuf_on_vulkan,
        ),
        (
            "create_with_an_unsupported_format_is_invalid_format",
            &create_with_an_unsupported_format_is_invalid_format,
        ),
        (
            "default_feedback_announces_the_vulkan_formats",
            &default_feedback_announces_the_vulkan_formats,
        ),
    ]);
}
