// HyperWM: rendering on the one Vulkan device the
// compositor and the shell share (docs/ARCHITECTURE.md, section 2). The frame
// timing follows wp_presentation.

//! The shared Vulkan device, the shell's images, frames and window textures.
//!
//! # The device
//!
//! The compositor creates the Vulkan instance and device and hands their
//! handles to the shell ([`VulkanDevice`], from [`crate::Host::vulkan_device`]);
//! the shell loads its function tables from them (`ash::Instance::load`,
//! `ash::Device::load`) and never destroys them. Both use the same queue; it
//! is used only on the compositor's thread, so no further locking is needed.
//! A shell built on hyperwm-vulkan takes a clone of the compositor's context
//! instead (`hyperwm_vulkan::Context::find` with [`VulkanDevice::device`]),
//! which also shares the queue's lock, the memory allocator and the pipeline
//! cache, and wraps the handles with `hyperwm_vulkan::Context::adopt` only
//! when no context of its copy of that crate created the device.
//!
//! # The shell's images
//!
//! The shell creates and owns its images on that device. For each output
//! frame the compositor calls [`crate::Shell::render`] before it records its
//! own commands for that frame; the shell records and submits its drawing on
//! the shared queue inside that call and returns the images it changed
//! ([`ShellImage`]) together with its scene ([`RenderOutcome::commit`]).
//!
//! Synchronisation ([`ImageSync`]):
//!
//! - [`ImageSync::QueueOrder`]: the shell's work was submitted to the shared
//!   queue before the compositor's frame, and it leaves the image in
//!   [`ShellImage::layout`]. The compositor's submission begins with an image
//!   memory barrier whose first synchronisation scope covers all earlier
//!   submissions on that queue (color attachment output and transfer writes,
//!   queue submission order), so no semaphore is needed;
//! - [`ImageSync::Timeline`]: the compositor waits for the timeline
//!   semaphore to reach the value before it samples the image (work from
//!   another queue, or video frames decoded elsewhere).
//!
//! The compositor records no queue family ownership transfer: an image
//! written on a queue of another family is created with
//! `VK_SHARING_MODE_CONCURRENT` over both families. The compositor only
//! samples the image and leaves it in [`ShellImage::layout`]; it never
//! transitions it.
//!
//! The compositor samples an image until the shell replaces it in a later
//! [`ShellImage`] update or removes every element that shows it; it then
//! reports [`crate::Event::ImageReleased`] once its last use has completed on
//! the GPU, and only then may the shell destroy or overwrite the image (with
//! [`ImageSync::QueueOrder`], overwriting work submitted later on the same
//! queue is ordered after the compositor's reads by the barrier the shell
//! records itself).
//!
//! # Window textures
//!
//! [`crate::Host::window_texture`] returns the current buffer of a window as
//! an image on the shared device ([`WindowTexture`]), readable directly for
//! the overview and thumbnails without screencopy. While the shell watches a
//! window ([`crate::Host::watch_window_texture`]) each new buffer is
//! announced with [`crate::Event::WindowTextureUpdated`].
//!
//! The shell only reads a window texture (sampling, or as a transfer source)
//! in [`WindowTexture::layout`] and never transitions it, after waiting for
//! its [`WindowTexture::sync`]. Reads the shell submits on the shared queue
//! before the compositor's next frame after a newer generation is announced
//! (or after the window closed) stay valid: the compositor releases the
//! client's buffer only once that frame has completed on the GPU, which
//! orders it after every earlier submission on the queue.
//!
//! # The frame clock
//!
//! Each [`crate::Shell::render`] call carries the output's frame counter and
//! the predicted presentation time ([`FrameContext`]); for every frame the
//! shell was called for, [`crate::Event::Presented`] reports when it turned
//! into light, or that it was discarded, with the same
//! [`FrameContext::sequence`]. [`crate::Host::schedule_frame`] and
//! [`RenderOutcome::needs_frame`] ask for further frames (animations, video
//! pacing).

use std::ffi::CString;
use std::time::Duration;

use ash::vk;

use crate::color::ColorDescription;
use crate::geometry::{PixelRect, Transform};
use crate::ids::{ImageId, OutputId, WindowId};
use crate::scene::SceneCommit;

/// Handles of the shared Vulkan device.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct VulkanDevice {
    /// `vkGetInstanceProcAddr` of the loader the compositor uses.
    pub get_instance_proc_addr: vk::PFN_vkGetInstanceProcAddr,
    /// The instance.
    pub instance: vk::Instance,
    /// The physical device.
    pub physical_device: vk::PhysicalDevice,
    /// The logical device.
    pub device: vk::Device,
    /// API version the instance was created with.
    pub api_version: u32,
    /// Enabled instance extensions.
    pub instance_extensions: Vec<CString>,
    /// Enabled device extensions.
    pub device_extensions: Vec<CString>,
    /// Queue family of the shared queue.
    pub queue_family_index: u32,
    /// Index of the shared queue in its family.
    pub queue_index: u32,
    /// The shared queue.
    pub queue: vk::Queue,
    /// Whether timeline semaphores are enabled.
    pub timeline_semaphores: bool,
    /// The DRM render node of the device (major, minor), when known.
    pub drm_render_node: Option<(u32, u32)>,
}

impl VulkanDevice {
    /// The handles of a device without extensions, timeline semaphores or
    /// render node information (assign those fields afterwards).
    pub fn new(
        get_instance_proc_addr: vk::PFN_vkGetInstanceProcAddr,
        instance: vk::Instance,
        physical_device: vk::PhysicalDevice,
        device: vk::Device,
        queue_family_index: u32,
        queue_index: u32,
        queue: vk::Queue,
    ) -> VulkanDevice {
        VulkanDevice {
            get_instance_proc_addr,
            instance,
            physical_device,
            device,
            api_version: vk::API_VERSION_1_3,
            instance_extensions: Vec::new(),
            device_extensions: Vec::new(),
            queue_family_index,
            queue_index,
            queue,
            timeline_semaphores: false,
            drm_render_node: None,
        }
    }
}

/// How the compositor orders its reads of an image after the shell's writes.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ImageSync {
    /// The writes were submitted earlier on the shared queue (see the module
    /// documentation).
    #[default]
    QueueOrder,
    /// Wait until the timeline semaphore reaches `value`.
    Timeline {
        /// A timeline semaphore of the shared device.
        semaphore: vk::Semaphore,
        /// The value that signals completion.
        value: u64,
    },
}

/// An image of the shell, new or changed.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct ShellImage {
    /// The image, chosen by the shell (elements refer to it).
    pub id: ImageId,
    /// The Vulkan image (2D, one layer, one mip level, sampled usage).
    pub image: vk::Image,
    /// Its format.
    pub format: vk::Format,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Layout the image is in when the compositor reads it
    /// (`SHADER_READ_ONLY_OPTIMAL` unless the shell says otherwise).
    pub layout: vk::ImageLayout,
    /// How its pixel values are interpreted.
    pub color: ColorDescription,
    /// Whether the colour channels are premultiplied by alpha.
    pub premultiplied: bool,
    /// The part that changed, in image pixels; `None` means all of it.
    pub damage: Option<Vec<PixelRect>>,
    /// Synchronisation of the shell's writes.
    pub sync: ImageSync,
}

impl ShellImage {
    /// A fully damaged sRGB image in `SHADER_READ_ONLY_OPTIMAL`,
    /// premultiplied, ordered by the queue.
    pub fn new(
        id: ImageId,
        image: vk::Image,
        format: vk::Format,
        width: u32,
        height: u32,
    ) -> ShellImage {
        ShellImage {
            id,
            image,
            format,
            width,
            height,
            layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            color: ColorDescription::srgb(),
            premultiplied: true,
            damage: None,
            sync: ImageSync::QueueOrder,
        }
    }
}

/// One frame of one output, handed to [`crate::Shell::render`].
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameContext {
    /// The output.
    pub output: OutputId,
    /// Frame counter of the output.
    pub sequence: u64,
    /// When the frame is expected on screen (`CLOCK_MONOTONIC`).
    pub predicted_presentation: Duration,
    /// Refresh interval of the output (zero when unknown).
    pub refresh_interval: Duration,
    /// Size of the output in pixels.
    pub size_px: (u32, u32),
    /// Fractional scale.
    pub scale: f64,
    /// Transform.
    pub transform: Transform,
    /// The colour description the compositor renders the output in.
    pub target_color: ColorDescription,
}

/// What the shell returns from [`crate::Shell::render`].
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RenderOutcome {
    /// Images that are new or changed since the last frame.
    pub images: Vec<ShellImage>,
    /// The shell's scene on this output, when it changed.
    pub commit: Option<SceneCommit>,
    /// Whether the shell wants another frame of this output (animations).
    pub needs_frame: bool,
}

/// Presentation of a frame (wp_presentation feedback of the output).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Presentation {
    /// The output.
    pub output: OutputId,
    /// The frame's [`FrameContext::sequence`].
    pub sequence: u64,
    /// When it turned into light (`CLOCK_MONOTONIC`).
    pub time: Duration,
    /// Refresh interval (zero when unknown).
    pub refresh: Duration,
    /// The frame was synchronised to vertical blanking.
    pub vsync: bool,
    /// The time came from the display hardware's clock.
    pub hw_clock: bool,
    /// The hardware signalled completion.
    pub hw_completion: bool,
    /// The frame was shown without a copy (direct scanout).
    pub zero_copy: bool,
    /// The frame was never shown.
    pub discarded: bool,
}

/// The current buffer of a window as an image on the shared device.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowTexture {
    /// The window.
    pub window: WindowId,
    /// The image (owned by the compositor; valid until a later generation is
    /// announced or the window closes).
    pub image: vk::Image,
    /// Its format.
    pub format: vk::Format,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Layout the image is in for reading.
    pub layout: vk::ImageLayout,
    /// How its pixel values are interpreted.
    pub color: ColorDescription,
    /// Synchronisation of the client's (or the compositor's) writes.
    pub sync: ImageSync,
    /// Increments with every new buffer.
    pub generation: u64,
}
