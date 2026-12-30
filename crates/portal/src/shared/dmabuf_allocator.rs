// The dmabuf allocator: the portal's buffers are exportable images on the
// render node of the compositor's main device, with a modifier list, a plane
// count per format and modifier, and a check that two DRM devices are the
// same.
//
// `VulkanAllocator` allocates exportable images with hyperwm-vulkan on the
// device that owns the DRM node the compositor names; the tests use a fake.

use std::any::Any;
use std::os::fd::OwnedFd;

use hyperwm_drm::DRM_FORMAT_MOD_LINEAR;
use hyperwm_vulkan::{Context, DrmNode, Image, vk};

use crate::log;

/// One plane of an allocated buffer.
#[derive(Debug)]
pub struct BoPlane {
    pub fd: OwnedFd,
    pub offset: u32,
    pub stride: u32,
}

/// `gbm_bo`: an allocated buffer, its modifier and planes. The memory lives
/// as long as the planes' fds and `keep`.
pub struct BufferObject {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub modifier: u64,
    pub planes: Vec<BoPlane>,
    /// The allocator's own object (the Vulkan image).
    pub keep: Option<Box<dyn Any>>,
}

/// GBM as the portal uses it.
pub trait IDmabufAllocator {
    /// Whether the device `dev` is the allocator's device.
    fn device_matches(&self, dev: u64) -> bool;
    /// `gbm_device_get_format_modifier_plane_count`: the planes of
    /// `format` with `modifier`, 0 or less when unknown.
    fn plane_count(&self, format: u32, modifier: u64) -> i32;
    /// `gbm_bo_create_with_modifiers2(modifiers)` with `Some`, `gbm_bo_create`
    /// with `None` (the driver's choice) and `Some(&[LINEAR])` for
    /// `GBM_BO_USE_LINEAR`; always `GBM_BO_USE_RENDERING`.
    fn create(
        &self,
        width: u32,
        height: u32,
        format: u32,
        modifiers: Option<&[u64]>,
    ) -> Option<BufferObject>;
}

/// What the compositor renders into a buffer with (`GBM_BO_USE_RENDERING`).
const USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw() | vk::ImageUsageFlags::TRANSFER_DST.as_raw(),
);

/// The allocator on hyperwm-vulkan.
pub struct VulkanAllocator {
    context: Context,
}

impl VulkanAllocator {
    /// The Vulkan device of the DRM node `dev`.
    pub fn for_dev_t(dev: u64) -> Option<VulkanAllocator> {
        match Context::for_drm_node(DrmNode::from_dev_t(dev)) {
            Ok(context) => {
                log!(
                    Trace,
                    "[core] createGBMDevice: device {}",
                    context.info().name
                );
                Some(VulkanAllocator { context })
            }
            Err(e) => {
                log!(Err, "[core] Couldn't find a render node ({})", e);
                None
            }
        }
    }

    /// An allocator on an existing context (tests on lavapipe).
    pub fn with_context(context: Context) -> VulkanAllocator {
        VulkanAllocator { context }
    }
}

impl IDmabufAllocator for VulkanAllocator {
    fn device_matches(&self, dev: u64) -> bool {
        self.context.info().has_node(DrmNode::from_dev_t(dev))
    }

    fn plane_count(&self, format: u32, modifier: u64) -> i32 {
        self.context
            .format_modifiers(format, USAGE)
            .iter()
            .find(|m| m.modifier == modifier)
            .map_or(0, |m| m.plane_count as i32)
    }

    fn create(
        &self,
        width: u32,
        height: u32,
        format: u32,
        modifiers: Option<&[u64]>,
    ) -> Option<BufferObject> {
        let candidates: Vec<u64> = match modifiers {
            Some(list) => list.to_vec(),
            None => {
                let mut all: Vec<u64> = self
                    .context
                    .format_modifiers(format, USAGE)
                    .iter()
                    .map(|m| m.modifier)
                    .collect();
                if all.is_empty() {
                    all.push(DRM_FORMAT_MOD_LINEAR);
                }
                all
            }
        };
        let image =
            match Image::new_exportable(&self.context, width, height, format, &candidates, USAGE) {
                Ok(image) => image,
                Err(e) => {
                    log!(Trace, "[pw] allocation failed: {}", e);
                    return None;
                }
            };
        let dmabuf = match image.export_dmabuf() {
            Ok(dmabuf) => dmabuf,
            Err(e) => {
                log!(Trace, "[pw] export failed: {}", e);
                return None;
            }
        };
        Some(BufferObject {
            width: dmabuf.width,
            height: dmabuf.height,
            format: dmabuf.fourcc,
            modifier: dmabuf.modifier,
            planes: dmabuf
                .planes
                .into_iter()
                .map(|p| BoPlane {
                    fd: p.fd,
                    offset: p.offset,
                    stride: p.stride,
                })
                .collect(),
            keep: Some(Box::new(image)),
        })
    }
}
