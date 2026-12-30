// HyperWM (vulkan-core). The Vulkan replacement of the EGL display and context
// setup of a GLES renderer.

//! Instance, physical device chosen by DRM node, logical device and queues.
//!
//! The instance enables no WSI extension: the compositor renders into
//! dmabufs and hands them to KMS (or, nested, to a parent compositor as
//! `wl_buffer`s), so only `VK_EXT_debug_utils` is enabled, when validation
//! is requested. The device needs Vulkan 1.3 with dynamic rendering,
//! synchronization2 and timeline semaphores, one queue family with graphics
//! and compute, and enables the optional extensions of [`Extensions`] it
//! has.
//!
//! One device serves the whole process. [`Context::for_drm_node`] shares a
//! context per GPU between the backend and the renderer, and a shell that
//! runs in the compositor's process (hyperwm-embed) takes the compositor's
//! device by its handle: [`Context::find`] gives a clone of the context that
//! created it, so both sides share the queue's lock, the memory allocator and
//! the pipeline cache. When this copy of the crate did not create the device,
//! [`Context::adopt`] wraps its handles ([`ExternalDevice`], from
//! [`Context::external_device`]) without owning them.

use std::ffi::{CStr, CString, c_char};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, MutexGuard, RwLock, Weak};

use ash::vk;

use crate::drm_node::DrmNode;
use crate::error::{Error, Result};
use crate::memory::{Allocation, Allocator, MemoryRequest, MemoryStats};
use crate::pipeline_cache;
use crate::testing::{DriverPolicy, driver_policy};

/// The severity of a message of the crate or of the validation layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    /// Something failed.
    Error,
    /// Something is wrong but work continues (a fallback was taken).
    Warning,
    /// Which device was chosen, what was enabled.
    Info,
    /// Details.
    Debug,
}

/// Where messages go.
pub type LogHandler = Arc<dyn Fn(LogLevel, &str) + Send + Sync>;

static LOG_HANDLER: RwLock<Option<LogHandler>> = RwLock::new(None);

/// Routes the crate's messages (device choice, fallbacks, validation
/// layer output) to `handler`; `None` (the default) drops them. The backend
/// installs its logger here.
pub fn set_log_handler(handler: Option<LogHandler>) {
    *LOG_HANDLER
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = handler;
}

/// Sends a message to the installed handler.
pub fn log(level: LogLevel, message: &str) {
    let handler = LOG_HANDLER
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if let Some(handler) = handler {
        handler(level, message);
    }
}

/// How to create a [`Context`].
#[derive(Clone, Debug, Default)]
pub struct ContextOptions {
    /// The application name given to the instance.
    pub application_name: String,
    /// Selects the physical device whose primary or render node
    /// (`VK_EXT_physical_device_drm`) equals this node. `None`: the first
    /// discrete, then integrated, then any device.
    ///
    /// When no device reports the node, a hardware device that cannot
    /// report nodes (no `VK_EXT_physical_device_drm`) is taken in the same
    /// preference order; else a CPU device when `allow_software` is set;
    /// else creation fails with [`Error::NoDevice`].
    pub drm_node: Option<DrmNode>,
    /// Enables `VK_LAYER_KHRONOS_validation` when it is installed.
    pub validation: bool,
    /// Where the pipeline cache is loaded from and saved to; `None`: no
    /// persistent cache.
    pub pipeline_cache_path: Option<PathBuf>,
    /// Accepts a CPU device (lavapipe) when no other device matches.
    pub allow_software: bool,
    /// Fails instead of continuing when dmabuf memory is missing
    /// (`VK_KHR_external_memory_fd` and `VK_EXT_external_memory_dma_buf`).
    /// `VK_EXT_image_drm_format_modifier` and `VK_EXT_queue_family_foreign`
    /// are enabled when present but not required: without the modifier
    /// extension only linear dmabufs (`DRM_FORMAT_MOD_LINEAR`) can be
    /// shared, which is what lavapipe offers.
    pub require_dmabuf: bool,
}

/// Properties of the chosen physical device.
#[derive(Clone, Debug)]
pub struct DeviceInfo {
    /// `deviceName`.
    pub name: String,
    /// PCI vendor id.
    pub vendor_id: u32,
    /// PCI device id.
    pub device_id: u32,
    /// The driver (`VkDriverId`).
    pub driver_id: vk::DriverId,
    /// `apiVersion`.
    pub api_version: u32,
    /// `deviceUUID`, also the pipeline cache's key.
    pub device_uuid: [u8; 16],
    /// `pipelineCacheUUID`: the cache data of this device and driver
    /// version carries it in its header.
    pub pipeline_cache_uuid: [u8; 16],
    /// Discrete, integrated, CPU, ...
    pub device_type: vk::PhysicalDeviceType,
    /// The DRM primary node, when the device reports it.
    pub primary_node: Option<DrmNode>,
    /// The DRM render node, when the device reports it.
    pub render_node: Option<DrmNode>,
}

impl DeviceInfo {
    /// Whether the device reports `node` as its primary or render node.
    pub fn has_node(&self, node: DrmNode) -> bool {
        self.primary_node == Some(node) || self.render_node == Some(node)
    }
}

/// Which optional extensions were enabled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extensions {
    /// `VK_KHR_external_memory_fd` + `VK_EXT_external_memory_dma_buf`.
    pub dmabuf: bool,
    /// `VK_EXT_image_drm_format_modifier`.
    pub drm_format_modifier: bool,
    /// `VK_EXT_queue_family_foreign`.
    pub queue_family_foreign: bool,
    /// `VK_KHR_external_semaphore_fd` with `SYNC_FD` export and import.
    pub semaphore_sync_fd: bool,
    /// `VK_EXT_physical_device_drm`.
    pub physical_device_drm: bool,
    /// `VK_EXT_external_memory_host`.
    pub external_memory_host: bool,
}

/// A queue; submissions are serialised internally, so it can be shared.
pub struct Queue {
    raw: vk::Queue,
    family: u32,
    index: u32,
    lock: Mutex<()>,
    device: ash::Device,
}

impl Queue {
    /// The queue family index.
    pub fn family(&self) -> u32 {
        self.family
    }

    /// The index of the queue in its family (0 unless an adopted device
    /// named another, [`Context::adopt`]).
    pub fn index(&self) -> u32 {
        self.index
    }

    /// The raw handle (externally synchronised: use [`Queue::submit`]).
    pub fn raw(&self) -> vk::Queue {
        self.raw
    }

    /// Holds the queue's lock, for calls on [`Queue::raw`] that ash wraps
    /// elsewhere (`vkQueueBindSparse`, debug labels).
    pub fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// `vkQueueSubmit2`.
    pub fn submit(&self, submits: &[vk::SubmitInfo2<'_>], fence: vk::Fence) -> crate::Result<()> {
        let _guard = self.lock();
        // SAFETY: the queue is externally synchronised by the lock; the
        // caller passes submit structures and a fence of this device.
        unsafe { self.device.queue_submit2(self.raw, submits, fence)? };
        Ok(())
    }

    /// `vkQueueWaitIdle`.
    pub fn wait_idle(&self) -> crate::Result<()> {
        let _guard = self.lock();
        // SAFETY: the queue is externally synchronised by the lock.
        unsafe { self.device.queue_wait_idle(self.raw)? };
        Ok(())
    }
}

/// The validation layer's messenger.
struct DebugMessenger {
    loader: ash::ext::debug_utils::Instance,
    messenger: vk::DebugUtilsMessengerEXT,
}

/// The shared state behind a [`Context`].
pub struct ContextInner {
    entry: ash::Entry,
    instance: ash::Instance,
    debug: Option<DebugMessenger>,
    physical_device: vk::PhysicalDevice,
    device: ash::Device,
    info: DeviceInfo,
    extensions: Extensions,
    queue: Queue,
    external_memory_fd: Option<ash::khr::external_memory_fd::Device>,
    external_semaphore_fd: Option<ash::khr::external_semaphore_fd::Device>,
    drm_format_modifier: Option<ash::ext::image_drm_format_modifier::Device>,
    limits: vk::PhysicalDeviceLimits,
    pipeline_cache: vk::PipelineCache,
    pipeline_cache_path: Option<PathBuf>,
    allocator: Mutex<Allocator>,
    /// Whether this context created the instance and the device and destroys
    /// them; `false` for [`Context::adopt`].
    owns_device: bool,
    /// The `apiVersion` the instance was created with.
    api_version: u32,
    /// The enabled instance and device extensions.
    instance_extensions: Vec<CString>,
    device_extensions: Vec<CString>,
}

impl Drop for ContextInner {
    fn drop(&mut self) {
        if !self.owns_device {
            // SAFETY: an adopted device (Context::adopt) stays its owner's;
            // only what this context created goes away. Every resource made
            // from it holds a Context clone, so all of them are destroyed,
            // and the work that used them has completed (the crate's rule
            // for destroying resources).
            unsafe {
                self.device
                    .destroy_pipeline_cache(self.pipeline_cache, None);
                self.allocator
                    .get_mut()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .destroy(&self.device);
            }
            return;
        }
        // SAFETY: this is the last reference to the device and the instance;
        // every resource made from them holds a Context clone, so all of
        // them are destroyed. The device is idle before it is destroyed.
        unsafe {
            let _ = self.device.device_wait_idle();
            // The persistent cache is written when the device goes away, so
            // the next start finds the pipelines this run compiled.
            if let Some(path) = self.pipeline_cache_path.as_deref() {
                let saved = self
                    .device
                    .get_pipeline_cache_data(self.pipeline_cache)
                    .map_err(|e| e.to_string())
                    .and_then(|data| {
                        pipeline_cache::write_cache_file(path, &data).map_err(|e| e.to_string())
                    });
                if let Err(e) = saved {
                    log(
                        LogLevel::Warning,
                        &format!(
                            "vulkan: cannot save the pipeline cache {}: {e}",
                            path.display()
                        ),
                    );
                }
            }
            self.device
                .destroy_pipeline_cache(self.pipeline_cache, None);
            self.allocator
                .get_mut()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .destroy(&self.device);
            self.device.destroy_device(None);
            if let Some(debug) = self.debug.take() {
                debug
                    .loader
                    .destroy_debug_utils_messenger(debug.messenger, None);
            }
            self.instance.destroy_instance(None);
        }
    }
}

/// A Vulkan instance and logical device on one physical device. Cloning is
/// cheap and shares the device; it is `Send + Sync`.
#[derive(Clone)]
pub struct Context {
    inner: Arc<ContextInner>,
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Context>();
    assert_send_sync::<Queue>();
};

impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("device", &self.inner.info.name)
            .field("type", &self.inner.info.device_type)
            .field("extensions", &self.inner.extensions)
            .finish()
    }
}

const VALIDATION_LAYER: &CStr = c"VK_LAYER_KHRONOS_validation";

/// The contexts of [`Context::for_drm_node`], by every node of their device.
static SHARED: Mutex<Vec<(DrmNode, Weak<ContextInner>)>> = Mutex::new(Vec::new());

/// Every live context that owns its device, by its device handle, for
/// [`Context::find`]. Only the entries of the requested device are upgraded,
/// so a lookup never ends up running another context's last drop (and its
/// device teardown) while it holds the lock.
static LIVE: Mutex<Vec<(vk::Device, Weak<ContextInner>)>> = Mutex::new(Vec::new());

/// Makes `context` findable by its device handle ([`Context::find`]).
fn register(context: &Context) {
    let mut live = LIVE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    live.retain(|(_, weak)| weak.strong_count() > 0);
    live.push((
        context.inner.device.handle(),
        Arc::downgrade(&context.inner),
    ));
}

/// The raw handles of a device: what [`Context::external_device`] gives and
/// [`Context::adopt`] takes. These are the fields of hyperwm-embed's
/// `VulkanDevice`, which the compositor hands to the shell.
#[derive(Clone, Debug)]
pub struct ExternalDevice {
    /// `vkGetInstanceProcAddr` of the loader the instance was created through.
    pub get_instance_proc_addr: vk::PFN_vkGetInstanceProcAddr,
    /// The instance.
    pub instance: vk::Instance,
    /// The physical device.
    pub physical_device: vk::PhysicalDevice,
    /// The logical device.
    pub device: vk::Device,
    /// The `apiVersion` the instance was created with.
    pub api_version: u32,
    /// The enabled instance extensions.
    pub instance_extensions: Vec<CString>,
    /// The enabled device extensions.
    pub device_extensions: Vec<CString>,
    /// The queue family of the queue to use.
    pub queue_family_index: u32,
    /// The index of the queue in its family.
    pub queue_index: u32,
    /// The queue.
    pub queue: vk::Queue,
}

/// What a physical device offers, gathered while choosing.
struct Candidate {
    physical_device: vk::PhysicalDevice,
    info: DeviceInfo,
    extensions: Vec<CString>,
    queue_family: u32,
    limits: vk::PhysicalDeviceLimits,
}

impl Candidate {
    fn has(&self, name: &CStr) -> bool {
        self.extensions.iter().any(|e| e.as_c_str() == name)
    }
}

/// The order devices are preferred in: discrete, integrated, virtual,
/// other, CPU.
pub fn device_type_rank(device_type: vk::PhysicalDeviceType) -> u32 {
    match device_type {
        vk::PhysicalDeviceType::DISCRETE_GPU => 0,
        vk::PhysicalDeviceType::INTEGRATED_GPU => 1,
        vk::PhysicalDeviceType::VIRTUAL_GPU => 2,
        vk::PhysicalDeviceType::CPU => 4,
        _ => 3,
    }
}

/// What [`select_device`] needs to know about a usable physical device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionCandidate {
    /// The device type.
    pub device_type: vk::PhysicalDeviceType,
    /// Whether the device has `VK_EXT_physical_device_drm`.
    pub reports_nodes: bool,
    /// Its primary node.
    pub primary_node: Option<DrmNode>,
    /// Its render node.
    pub render_node: Option<DrmNode>,
}

/// Device selection: the index of the chosen candidate, by the rules of
/// [`ContextOptions::drm_node`] and [`ContextOptions::allow_software`];
/// candidates of equal rank keep their enumeration order.
pub fn select_device(
    candidates: &[SelectionCandidate],
    node: Option<DrmNode>,
    allow_software: bool,
) -> Option<usize> {
    let is_cpu = |c: &SelectionCandidate| c.device_type == vk::PhysicalDeviceType::CPU;
    let best = |filter: &dyn Fn(&SelectionCandidate) -> bool| {
        candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| filter(c))
            .min_by_key(|(i, c)| (device_type_rank(c.device_type), *i))
            .map(|(i, _)| i)
    };
    match node {
        Some(node) => candidates
            .iter()
            .position(|c| c.primary_node == Some(node) || c.render_node == Some(node))
            .or_else(|| best(&|c| !is_cpu(c) && !c.reports_nodes))
            .or_else(|| if allow_software { best(&is_cpu) } else { None }),
        None => best(&|c| allow_software || !is_cpu(c)),
    }
}

unsafe extern "system" fn debug_callback(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    _types: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    _user: *mut std::ffi::c_void,
) -> vk::Bool32 {
    // SAFETY: the layer passes a valid callback structure whose message is a
    // NUL-terminated string or null.
    let message = unsafe {
        data.as_ref()
            .and_then(|d| d.message_as_c_str())
            .map(|m| m.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let level = if severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR) {
        LogLevel::Error
    } else if severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::WARNING) {
        LogLevel::Warning
    } else {
        LogLevel::Debug
    };
    log(level, &format!("vulkan validation: {message}"));
    vk::FALSE
}

impl Context {
    /// Creates the instance and the device as `options` asks.
    pub fn new(options: &ContextOptions) -> crate::Result<Context> {
        let context = Context::create(options)?;
        register(&context);
        Ok(context)
    }

    /// [`Context::new`] without registering the context for [`Context::find`].
    fn create(options: &ContextOptions) -> crate::Result<Context> {
        let entry = crate::loader::load_entry()?;
        // SAFETY: plain query of the loader.
        let instance_version =
            unsafe { entry.try_enumerate_instance_version()? }.unwrap_or(vk::API_VERSION_1_0);
        if instance_version < vk::API_VERSION_1_3 {
            return Err(Error::Missing("Vulkan 1.3 instance (the loader is older)"));
        }
        let (instance, debug, instance_extensions) = create_instance(&entry, options)?;
        let mut cleanup = InstanceGuard {
            instance: Some(instance.clone()),
            debug,
        };
        let inner = create_device(
            entry,
            &instance,
            cleanup.debug.take(),
            instance_extensions,
            options,
        )
        .map_err(|(error, debug)| {
            cleanup.debug = debug;
            error
        })?;
        cleanup.instance = None;
        Ok(Context {
            inner: Arc::new(inner),
        })
    }

    /// The process-wide context of the device behind a DRM node, created on
    /// first use (`allow_software` and `require_dmabuf` set, the default
    /// pipeline cache path) and shared while any clone lives, so that the
    /// backend's allocator and renderer and the compositor's renderer use one
    /// device per GPU.
    ///
    /// The pipeline cache file is named after the node
    /// (`pipeline-cache-<major>-<minor>.bin` next to
    /// [`pipeline_cache::default_pipeline_cache_path`]), so that several GPUs
    /// do not overwrite each other's cache. Under a test
    /// [`DriverPolicy`] the context has no persistent cache, so tests never
    /// write to the user's cache directory.
    pub fn for_drm_node(node: DrmNode) -> crate::Result<Context> {
        let mut shared = SHARED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        shared.retain(|(_, weak)| weak.strong_count() > 0);
        if let Some(inner) = shared
            .iter()
            .find(|(n, _)| *n == node)
            .and_then(|(_, weak)| weak.upgrade())
        {
            return Ok(Context { inner });
        }
        let pipeline_cache_path = if driver_policy() == DriverPolicy::System {
            pipeline_cache::default_pipeline_cache_path().map(|path| {
                path.with_file_name(format!(
                    "pipeline-cache-{}-{}.bin",
                    node.major(),
                    node.minor()
                ))
            })
        } else {
            None
        };
        let options = ContextOptions {
            application_name: "HyperWM".to_owned(),
            drm_node: Some(node),
            validation: false,
            pipeline_cache_path,
            allow_software: true,
            require_dmabuf: true,
        };
        let context = Context::create(&options)?;
        // A device found through another node of it already has a context:
        // share that one instead of keeping two devices for one GPU.
        let uuid = context.info().device_uuid;
        let existing = shared
            .iter()
            .filter_map(|(_, weak)| weak.upgrade())
            .find(|inner| inner.info.device_uuid == uuid);
        let context = match existing {
            Some(inner) => {
                // The duplicate device goes away unused: it must not write
                // its cache file (named after `node`) next to the shared one.
                let mut duplicate = context;
                if let Some(duplicate) = Arc::get_mut(&mut duplicate.inner) {
                    duplicate.pipeline_cache_path = None;
                }
                Context { inner }
            }
            None => {
                register(&context);
                context
            }
        };
        let weak = Arc::downgrade(&context.inner);
        let mut nodes = vec![node];
        nodes.extend(context.info().primary_node);
        nodes.extend(context.info().render_node);
        for n in nodes {
            if !shared
                .iter()
                .any(|(known, w)| *known == n && w.strong_count() > 0)
            {
                shared.push((n, weak.clone()));
            }
        }
        Ok(context)
    }

    /// Whether two contexts share one device (one is a clone of the other,
    /// or both came from [`Context::for_drm_node`] for the same GPU, or one
    /// was found with [`Context::find`] by the other's device). An adopted
    /// context ([`Context::adopt`]) uses its owner's device but is a context
    /// of its own (its own allocator and queue lock), so it is not the same
    /// here; compare `device().handle()` for the device alone.
    pub fn same_device(&self, other: &Context) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// The live context of this process that created the logical device
    /// `device`, as a clone: it shares the device, the queue's lock, the
    /// memory allocator and the pipeline cache with every other clone. This
    /// is how a shell running in the compositor's process takes the
    /// compositor's device after hyperwm-embed's `Host::vulkan_device` gave
    /// it the handles. `None` when no live context of this copy of the crate
    /// created `device` (adopted contexts are not found); [`Context::adopt`]
    /// is the fallback then.
    pub fn find(device: vk::Device) -> Option<Context> {
        if device == vk::Device::null() {
            return None;
        }
        let mut live = LIVE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        live.retain(|(_, weak)| weak.strong_count() > 0);
        // A handle value can come back for a later device once the earlier
        // one is destroyed; only a live entry counts.
        live.iter()
            .filter(|(handle, _)| *handle == device)
            .find_map(|(_, weak)| weak.upgrade())
            .map(|inner| Context { inner })
    }

    /// Whether this context created its device and destroys it when its
    /// last clone goes away (`false` for [`Context::adopt`]).
    pub fn owns_device(&self) -> bool {
        self.inner.owns_device
    }

    /// The raw handles of the device and its queue, for code that does not
    /// use this crate (hyperwm-embed's `VulkanDevice`, which the compositor
    /// gives the shell) or for [`Context::adopt`].
    pub fn external_device(&self) -> ExternalDevice {
        ExternalDevice {
            get_instance_proc_addr: self.inner.entry.static_fn().get_instance_proc_addr,
            instance: self.inner.instance.handle(),
            physical_device: self.inner.physical_device,
            device: self.inner.device.handle(),
            api_version: self.inner.api_version,
            instance_extensions: self.inner.instance_extensions.clone(),
            device_extensions: self.inner.device_extensions.clone(),
            queue_family_index: self.inner.queue.family,
            queue_index: self.inner.queue.index,
            queue: self.inner.queue.raw,
        }
    }

    /// A context on a device that another part of the process created and
    /// keeps owning, from its raw handles: the embedded shell's fallback when
    /// [`Context::find`] knows no context for the compositor's device (the
    /// device came from another copy of this crate, or from other code).
    ///
    /// The context loads its own function tables and creates its own memory
    /// allocator, pipeline cache (with no file behind it) and queue lock. It
    /// destroys only those: dropping its last clone never destroys the
    /// device or the instance, and does not wait for the device;
    /// [`Context::wait_idle`] waits for its queue only. Its [`Extensions`]
    /// follow the enabled extensions in [`ExternalDevice::device_extensions`].
    ///
    /// Fails with [`Error::Missing`] for an instance older than Vulkan 1.3 or
    /// a device without the Vulkan 1.3 commands this crate records and
    /// submits with, and with [`Error::Unsupported`] for a null handle, a
    /// physical device this crate cannot use or a queue family without
    /// graphics and compute.
    ///
    /// # Safety
    ///
    /// - The handles must be valid and belong together: the physical device
    ///   to the instance, the device to the physical device, the queue to the
    ///   device at `queue_family_index` and `queue_index`. They must stay
    ///   valid until the last clone of the returned context, and everything
    ///   made from it, has been dropped.
    /// - `get_instance_proc_addr` must be the entry point of the loader the
    ///   instance was created through.
    /// - `api_version` must be the `apiVersion` the instance was created
    ///   with. The device must have been created with the features
    ///   [`Context::new`] enables (the Vulkan 1.3 features dynamic rendering
    ///   and synchronization2, the Vulkan 1.2 feature timeline semaphores),
    ///   and `device_extensions` must name only extensions it enabled.
    /// - The queue's lock is not shared with the owner's: while the returned
    ///   context or anything made from it lives, nothing may use the queue,
    ///   or wait for the device, through the owner at the same time as
    ///   through this context. In practice both sides use them from one
    ///   thread, as hyperwm-embed's contract keeps the shared queue on the
    ///   compositor's thread.
    pub unsafe fn adopt(external: &ExternalDevice) -> crate::Result<Context> {
        if external.api_version < vk::API_VERSION_1_3 {
            return Err(Error::Missing("a Vulkan 1.3 instance"));
        }
        if external.instance == vk::Instance::null()
            || external.physical_device == vk::PhysicalDevice::null()
            || external.device == vk::Device::null()
            || external.queue == vk::Queue::null()
        {
            return Err(Error::Unsupported(
                "the external device has a null handle".to_owned(),
            ));
        }
        let static_fn = ash::StaticFn {
            get_instance_proc_addr: external.get_instance_proc_addr,
        };
        // SAFETY: the caller passes the entry point of the loader the
        // instance was created through, valid for the context's lifetime.
        let entry = unsafe { ash::Entry::from_static_fn(static_fn) };
        // SAFETY: a valid instance of that loader (the caller's guarantee).
        let instance = unsafe { ash::Instance::load(entry.static_fn(), external.instance) };
        let pd = external.physical_device;
        let candidate = inspect(&instance, pd).map_err(Error::Unsupported)?;
        // SAFETY: plain query of a valid physical device.
        let families = unsafe { instance.get_physical_device_queue_family_properties(pd) };
        let wanted = vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE;
        let family_fits = families
            .get(external.queue_family_index as usize)
            .is_some_and(|family| {
                family.queue_flags.contains(wanted) && external.queue_index < family.queue_count
            });
        if !family_fits {
            return Err(Error::Unsupported(format!(
                "queue family {} index {} has no graphics and compute queue",
                external.queue_family_index, external.queue_index
            )));
        }
        // A device of an older API version has no core 1.3 commands even when
        // its instance was created for 1.3 (vkGetDeviceProcAddr answers NULL
        // for core commands above the device's version), and this crate
        // submits, synchronises and renders with them.
        for name in [
            c"vkQueueSubmit2",
            c"vkCmdPipelineBarrier2",
            c"vkCmdBeginRendering",
        ] {
            // SAFETY: a valid device of this instance (the caller's
            // guarantee) and a NUL-terminated name.
            if unsafe { instance.get_device_proc_addr(external.device, name.as_ptr()) }.is_none() {
                return Err(Error::Missing(
                    "Vulkan 1.3 device commands (vkQueueSubmit2, vkCmdBeginRendering)",
                ));
            }
        }
        // SAFETY: a valid device of that physical device (the caller's guarantee).
        let device = unsafe { ash::Device::load(instance.fp_v1_0(), external.device) };

        let has = |name: &CStr| {
            external
                .device_extensions
                .iter()
                .any(|e| e.as_c_str() == name)
        };
        let mut extensions = Extensions {
            dmabuf: has(ash::khr::external_memory_fd::NAME)
                && has(ash::ext::external_memory_dma_buf::NAME),
            queue_family_foreign: has(ash::ext::queue_family_foreign::NAME),
            semaphore_sync_fd: has(ash::khr::external_semaphore_fd::NAME)
                && semaphore_supports_sync_fd(&instance, pd),
            physical_device_drm: has(ash::ext::physical_device_drm::NAME),
            external_memory_host: has(ash::ext::external_memory_host::NAME),
            ..Extensions::default()
        };
        extensions.drm_format_modifier =
            extensions.dmabuf && has(ash::ext::image_drm_format_modifier::NAME);
        let external_memory_fd = extensions
            .dmabuf
            .then(|| ash::khr::external_memory_fd::Device::new(&instance, &device));
        let external_semaphore_fd = extensions
            .semaphore_sync_fd
            .then(|| ash::khr::external_semaphore_fd::Device::new(&instance, &device));
        let drm_format_modifier = extensions
            .drm_format_modifier
            .then(|| ash::ext::image_drm_format_modifier::Device::new(&instance, &device));

        // SAFETY: plain query.
        let memory_properties = unsafe { instance.get_physical_device_memory_properties(pd) };
        // SAFETY: an empty cache of this device.
        let pipeline_cache =
            unsafe { device.create_pipeline_cache(&vk::PipelineCacheCreateInfo::default(), None)? };
        let queue = Queue {
            raw: external.queue,
            family: external.queue_family_index,
            index: external.queue_index,
            lock: Mutex::new(()),
            device: device.clone(),
        };
        log(
            LogLevel::Info,
            &format!(
                "vulkan: adopted {} ({:?}, {:?}), extensions {:?}",
                candidate.info.name,
                candidate.info.device_type,
                candidate.info.driver_id,
                extensions
            ),
        );
        Ok(Context {
            inner: Arc::new(ContextInner {
                entry,
                instance,
                debug: None,
                physical_device: pd,
                device,
                info: candidate.info,
                extensions,
                queue,
                external_memory_fd,
                external_semaphore_fd,
                drm_format_modifier,
                limits: candidate.limits,
                pipeline_cache,
                pipeline_cache_path: None,
                allocator: Mutex::new(Allocator::new(memory_properties)),
                owns_device: false,
                api_version: external.api_version,
                instance_extensions: external.instance_extensions.clone(),
                device_extensions: external.device_extensions.clone(),
            }),
        })
    }

    /// The loader entry points.
    pub fn entry(&self) -> &ash::Entry {
        &self.inner.entry
    }

    /// The instance.
    pub fn instance(&self) -> &ash::Instance {
        &self.inner.instance
    }

    /// The chosen physical device.
    pub fn physical_device(&self) -> vk::PhysicalDevice {
        self.inner.physical_device
    }

    /// The logical device.
    pub fn device(&self) -> &ash::Device {
        &self.inner.device
    }

    /// Properties of the chosen physical device.
    pub fn info(&self) -> &DeviceInfo {
        &self.inner.info
    }

    /// The device limits.
    pub fn limits(&self) -> &vk::PhysicalDeviceLimits {
        &self.inner.limits
    }

    /// The enabled optional extensions.
    pub fn extensions(&self) -> Extensions {
        self.inner.extensions
    }

    /// The graphics (and compute and transfer) queue.
    pub fn graphics_queue(&self) -> &Queue {
        &self.inner.queue
    }

    /// `VK_KHR_external_memory_fd`, when enabled.
    pub fn external_memory_fd(&self) -> Option<&ash::khr::external_memory_fd::Device> {
        self.inner.external_memory_fd.as_ref()
    }

    /// `VK_KHR_external_semaphore_fd`, when enabled.
    pub fn external_semaphore_fd(&self) -> Option<&ash::khr::external_semaphore_fd::Device> {
        self.inner.external_semaphore_fd.as_ref()
    }

    /// `VK_EXT_image_drm_format_modifier`, when enabled.
    pub fn drm_format_modifier(&self) -> Option<&ash::ext::image_drm_format_modifier::Device> {
        self.inner.drm_format_modifier.as_ref()
    }

    /// The memory types and heaps of the device.
    pub fn memory_properties(&self) -> vk::PhysicalDeviceMemoryProperties {
        *self.allocator().properties()
    }

    /// The index of a memory type allowed by `type_bits` with all of `flags`.
    pub fn memory_type_index(&self, type_bits: u32, flags: vk::MemoryPropertyFlags) -> Option<u32> {
        crate::memory::find_memory_type(self.allocator().properties(), type_bits, flags)
    }

    /// Allocates memory as `request` asks (shared block or dedicated).
    pub fn allocate(&self, request: &MemoryRequest) -> crate::Result<Allocation> {
        self.allocator().allocate(&self.inner.device, request)
    }

    /// Returns memory from [`Context::allocate`], or dedicated memory that
    /// the caller allocated itself (wrapped with `dedicated: true`). The
    /// resource using it must be destroyed first.
    pub fn free(&self, allocation: Allocation) {
        self.allocator().free(&self.inner.device, allocation);
    }

    /// The CPU address of memory allocated with `mapped` set.
    pub fn mapped_ptr(&self, allocation: &Allocation) -> Option<NonNull<u8>> {
        self.allocator()
            .mapped_address(allocation)
            .and_then(|address| NonNull::new(address as *mut u8))
    }

    /// The number of shared memory blocks (tests and diagnostics).
    pub fn memory_block_count(&self) -> usize {
        self.allocator().block_count()
    }

    /// What the memory allocator holds: its blocks, the resources in them
    /// and the dedicated allocations it made (tests and diagnostics, such as
    /// checking that transient render targets give their memory back).
    pub fn memory_stats(&self) -> MemoryStats {
        self.allocator().stats()
    }

    /// Frees the memory blocks nothing uses: the empty mapped block the
    /// allocator keeps for the next staging buffer (for an idle timer, or
    /// before measuring memory).
    pub fn trim_memory(&self) {
        self.allocator().trim(&self.inner.device);
    }

    fn allocator(&self) -> MutexGuard<'_, Allocator> {
        self.inner
            .allocator
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The pipeline cache.
    pub fn pipeline_cache(&self) -> vk::PipelineCache {
        self.inner.pipeline_cache
    }

    /// The file the pipeline cache is saved to, if any.
    pub fn pipeline_cache_path(&self) -> Option<&Path> {
        self.inner.pipeline_cache_path.as_deref()
    }

    /// Writes the pipeline cache to `ContextOptions::pipeline_cache_path`
    /// now; the context also writes it when its last clone is dropped.
    pub fn save_pipeline_cache(&self) -> crate::Result<()> {
        let Some(path) = self.inner.pipeline_cache_path.as_deref() else {
            return Ok(());
        };
        // SAFETY: the cache belongs to this device; the driver synchronises
        // access to pipeline caches internally.
        let data = unsafe {
            self.inner
                .device
                .get_pipeline_cache_data(self.inner.pipeline_cache)?
        };
        pipeline_cache::write_cache_file(path, &data)?;
        Ok(())
    }

    /// `vkDeviceWaitIdle`; on an adopted context ([`Context::adopt`]) only
    /// its queue's `vkQueueWaitIdle`, since the owner may use other queues of
    /// the device, which this context cannot lock.
    pub fn wait_idle(&self) -> crate::Result<()> {
        if !self.inner.owns_device {
            return self.inner.queue.wait_idle();
        }
        // vkDeviceWaitIdle needs every queue externally synchronised.
        let _guard = self.inner.queue.lock();
        // SAFETY: the device was created with this one queue, which is locked.
        unsafe { self.inner.device.device_wait_idle()? };
        Ok(())
    }
}

/// Destroys the instance (and messenger) when device creation fails.
struct InstanceGuard {
    instance: Option<ash::Instance>,
    debug: Option<DebugMessenger>,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        // SAFETY: nothing created from the instance is left (device creation
        // destroys what it made before failing).
        unsafe {
            if let Some(debug) = self.debug.take() {
                debug
                    .loader
                    .destroy_debug_utils_messenger(debug.messenger, None);
            }
            if let Some(instance) = self.instance.take() {
                instance.destroy_instance(None);
            }
        }
    }
}

/// The instance, its debug messenger and the enabled instance extensions.
type CreatedInstance = (ash::Instance, Option<DebugMessenger>, Vec<CString>);

fn create_instance(entry: &ash::Entry, options: &ContextOptions) -> Result<CreatedInstance> {
    let app_name = CString::new(options.application_name.replace('\0', "")).unwrap_or_default();
    let version = vk::make_api_version(0, 0, 0, 1);
    let app_info = vk::ApplicationInfo::default()
        .application_name(&app_name)
        .application_version(version)
        .engine_name(c"HyperWM")
        .engine_version(version)
        .api_version(vk::API_VERSION_1_3);

    let mut layers: Vec<*const c_char> = Vec::new();
    let mut extensions: Vec<*const c_char> = Vec::new();
    if options.validation {
        // SAFETY: plain queries of the loader.
        let has_layer = unsafe { entry.enumerate_instance_layer_properties()? }
            .iter()
            .any(|layer| layer.layer_name_as_c_str() == Ok(VALIDATION_LAYER));
        // SAFETY: as above.
        let has_debug_utils = unsafe { entry.enumerate_instance_extension_properties(None)? }
            .iter()
            .any(|ext| ext.extension_name_as_c_str() == Ok(ash::ext::debug_utils::NAME));
        if has_layer {
            layers.push(VALIDATION_LAYER.as_ptr());
            if has_debug_utils {
                extensions.push(ash::ext::debug_utils::NAME.as_ptr());
            }
        } else {
            log(
                LogLevel::Warning,
                "validation requested but VK_LAYER_KHRONOS_validation is not installed",
            );
        }
    }
    let info = vk::InstanceCreateInfo::default()
        .application_info(&app_info)
        .enabled_layer_names(&layers)
        .enabled_extension_names(&extensions);
    // SAFETY: valid creation info; the strings outlive the call.
    let instance = unsafe { entry.create_instance(&info, None)? };

    let debug = if !extensions.is_empty() {
        let loader = ash::ext::debug_utils::Instance::new(entry, &instance);
        let messenger_info = vk::DebugUtilsMessengerCreateInfoEXT::default()
            .message_severity(
                vk::DebugUtilsMessageSeverityFlagsEXT::ERROR
                    | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING,
            )
            .message_type(
                vk::DebugUtilsMessageTypeFlagsEXT::GENERAL
                    | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                    | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE,
            )
            .pfn_user_callback(Some(debug_callback));
        // SAFETY: the extension is enabled on this instance.
        match unsafe { loader.create_debug_utils_messenger(&messenger_info, None) } {
            Ok(messenger) => Some(DebugMessenger { loader, messenger }),
            Err(e) => {
                log(
                    LogLevel::Warning,
                    &format!("cannot create the debug messenger: {e}"),
                );
                None
            }
        }
    } else {
        None
    };
    // SAFETY: the names point at the extension constants of ash, which are
    // NUL-terminated and 'static.
    let enabled = extensions
        .iter()
        .map(|&name| unsafe { CStr::from_ptr(name) }.to_owned())
        .collect();
    Ok((instance, debug, enabled))
}

/// A physical device's properties, or why it cannot be used.
fn inspect(
    instance: &ash::Instance,
    pd: vk::PhysicalDevice,
) -> std::result::Result<Candidate, String> {
    // SAFETY: plain query of a valid physical device.
    let extensions: Vec<CString> = unsafe { instance.enumerate_device_extension_properties(pd) }
        .map_err(|e| format!("cannot list extensions: {e}"))?
        .iter()
        .filter_map(|e| e.extension_name_as_c_str().ok().map(CStr::to_owned))
        .collect();
    let reports_nodes = extensions
        .iter()
        .any(|e| e.as_c_str() == ash::ext::physical_device_drm::NAME);

    let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
    let mut driver = vk::PhysicalDeviceDriverProperties::default();
    let mut id = vk::PhysicalDeviceIDProperties::default();
    let mut props = vk::PhysicalDeviceProperties2::default()
        .push_next(&mut driver)
        .push_next(&mut id);
    if reports_nodes {
        props = props.push_next(&mut drm);
    }
    // SAFETY: the chained structures are core in 1.2 (driver, ID); the DRM
    // one is chained only when the device has its extension.
    unsafe { instance.get_physical_device_properties2(pd, &mut props) };
    let p = props.properties;
    let name = p
        .device_name_as_c_str()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let info = DeviceInfo {
        name: name.clone(),
        vendor_id: p.vendor_id,
        device_id: p.device_id,
        driver_id: driver.driver_id,
        api_version: p.api_version,
        device_uuid: id.device_uuid,
        pipeline_cache_uuid: p.pipeline_cache_uuid,
        device_type: p.device_type,
        primary_node: (reports_nodes && drm.has_primary != vk::FALSE)
            .then(|| DrmNode::from_vk(drm.primary_major, drm.primary_minor))
            .flatten(),
        render_node: (reports_nodes && drm.has_render != vk::FALSE)
            .then(|| DrmNode::from_vk(drm.render_major, drm.render_minor))
            .flatten(),
    };
    if p.api_version < vk::API_VERSION_1_3 {
        return Err(format!(
            "{name}: Vulkan {}.{} (1.3 required)",
            vk::api_version_major(p.api_version),
            vk::api_version_minor(p.api_version)
        ));
    }

    let mut f12 = vk::PhysicalDeviceVulkan12Features::default();
    let mut f13 = vk::PhysicalDeviceVulkan13Features::default();
    let mut features = vk::PhysicalDeviceFeatures2::default()
        .push_next(&mut f12)
        .push_next(&mut f13);
    // SAFETY: valid 1.3 feature query.
    unsafe { instance.get_physical_device_features2(pd, &mut features) };
    let missing: Vec<&str> = [
        (f13.dynamic_rendering, "dynamicRendering"),
        (f13.synchronization2, "synchronization2"),
        (f12.timeline_semaphore, "timelineSemaphore"),
    ]
    .into_iter()
    .filter(|(supported, _)| *supported == vk::FALSE)
    .map(|(_, feature)| feature)
    .collect();
    if !missing.is_empty() {
        return Err(format!("{name}: missing features {}", missing.join(", ")));
    }

    // SAFETY: plain query.
    let families = unsafe { instance.get_physical_device_queue_family_properties(pd) };
    let wanted = vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE;
    let queue_family = families
        .iter()
        .position(|family| family.queue_flags.contains(wanted) && family.queue_count > 0)
        .ok_or_else(|| format!("{name}: no queue family with graphics and compute"))?
        as u32;

    Ok(Candidate {
        physical_device: pd,
        info,
        extensions,
        queue_family,
        limits: p.limits,
    })
}

fn choose_device(instance: &ash::Instance, options: &ContextOptions) -> Result<Candidate> {
    // SAFETY: plain query of a valid instance.
    let devices = unsafe { instance.enumerate_physical_devices()? };
    let mut candidates = Vec::new();
    for pd in devices {
        match inspect(instance, pd) {
            Ok(candidate) => candidates.push(candidate),
            Err(reason) => log(
                LogLevel::Info,
                &format!("vulkan: skipping a device: {reason}"),
            ),
        }
    }
    let summary: Vec<SelectionCandidate> = candidates
        .iter()
        .map(|c| SelectionCandidate {
            device_type: c.info.device_type,
            reports_nodes: c.has(ash::ext::physical_device_drm::NAME),
            primary_node: c.info.primary_node,
            render_node: c.info.render_node,
        })
        .collect();
    let Some(index) = select_device(&summary, options.drm_node, options.allow_software) else {
        return Err(Error::NoDevice);
    };
    let chosen = candidates.swap_remove(index);
    if let Some(node) = options.drm_node
        && !chosen.info.has_node(node)
    {
        log(
            LogLevel::Warning,
            &format!(
                "vulkan: no device reports DRM node {node}; using {} ({:?})",
                chosen.info.name, chosen.info.device_type
            ),
        );
    }
    Ok(chosen)
}

/// Whether binary semaphores can be exported to and imported from sync files.
fn semaphore_supports_sync_fd(instance: &ash::Instance, pd: vk::PhysicalDevice) -> bool {
    let info = vk::PhysicalDeviceExternalSemaphoreInfo::default()
        .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
    let mut props = vk::ExternalSemaphoreProperties::default();
    // SAFETY: valid query (core in 1.1).
    unsafe { instance.get_physical_device_external_semaphore_properties(pd, &info, &mut props) };
    props.external_semaphore_features.contains(
        vk::ExternalSemaphoreFeatureFlags::EXPORTABLE
            | vk::ExternalSemaphoreFeatureFlags::IMPORTABLE,
    )
}

/// Creates the device on the chosen candidate. On failure the debug
/// messenger is handed back so that the caller destroys it with the instance.
fn create_device(
    entry: ash::Entry,
    instance: &ash::Instance,
    debug: Option<DebugMessenger>,
    instance_extensions: Vec<CString>,
    options: &ContextOptions,
) -> std::result::Result<ContextInner, (Error, Option<DebugMessenger>)> {
    let candidate = match choose_device(instance, options) {
        Ok(candidate) => candidate,
        Err(e) => return Err((e, debug)),
    };

    let mut enabled: Vec<&CStr> = Vec::new();
    let mut extensions = Extensions::default();
    if candidate.has(ash::khr::external_memory_fd::NAME)
        && candidate.has(ash::ext::external_memory_dma_buf::NAME)
    {
        enabled.push(ash::khr::external_memory_fd::NAME);
        enabled.push(ash::ext::external_memory_dma_buf::NAME);
        extensions.dmabuf = true;
    }
    if extensions.dmabuf && candidate.has(ash::ext::image_drm_format_modifier::NAME) {
        enabled.push(ash::ext::image_drm_format_modifier::NAME);
        extensions.drm_format_modifier = true;
    }
    if candidate.has(ash::ext::queue_family_foreign::NAME) {
        enabled.push(ash::ext::queue_family_foreign::NAME);
        extensions.queue_family_foreign = true;
    }
    if candidate.has(ash::khr::external_semaphore_fd::NAME)
        && semaphore_supports_sync_fd(instance, candidate.physical_device)
    {
        enabled.push(ash::khr::external_semaphore_fd::NAME);
        extensions.semaphore_sync_fd = true;
    }
    if candidate.has(ash::ext::physical_device_drm::NAME) {
        enabled.push(ash::ext::physical_device_drm::NAME);
        extensions.physical_device_drm = true;
    }
    if candidate.has(ash::ext::external_memory_host::NAME) {
        enabled.push(ash::ext::external_memory_host::NAME);
        extensions.external_memory_host = true;
    }
    if options.require_dmabuf && !extensions.dmabuf {
        return Err((
            Error::Missing("VK_KHR_external_memory_fd and VK_EXT_external_memory_dma_buf"),
            debug,
        ));
    }

    let mut features12 = vk::PhysicalDeviceVulkan12Features::default().timeline_semaphore(true);
    let mut features13 = vk::PhysicalDeviceVulkan13Features::default()
        .dynamic_rendering(true)
        .synchronization2(true);
    let priorities = [1.0f32];
    let queue_info = [vk::DeviceQueueCreateInfo::default()
        .queue_family_index(candidate.queue_family)
        .queue_priorities(&priorities)];
    let extension_names: Vec<*const c_char> = enabled.iter().map(|e| e.as_ptr()).collect();
    let device_info = vk::DeviceCreateInfo::default()
        .queue_create_infos(&queue_info)
        .enabled_extension_names(&extension_names)
        .push_next(&mut features12)
        .push_next(&mut features13);
    // SAFETY: the physical device belongs to the instance; the extensions
    // and features were checked to be supported.
    let device =
        match unsafe { instance.create_device(candidate.physical_device, &device_info, None) } {
            Ok(device) => device,
            Err(e) => return Err((e.into(), debug)),
        };
    // SAFETY: queue 0 of the family was requested at device creation.
    let raw_queue = unsafe { device.get_device_queue(candidate.queue_family, 0) };
    let queue = Queue {
        raw: raw_queue,
        family: candidate.queue_family,
        index: 0,
        lock: Mutex::new(()),
        device: device.clone(),
    };

    // SAFETY: plain query.
    let memory_properties =
        unsafe { instance.get_physical_device_memory_properties(candidate.physical_device) };

    let pipeline_cache_path = options.pipeline_cache_path.clone();
    let initial = pipeline_cache_path.as_deref().and_then(|path| {
        let data = pipeline_cache::read_cache_file(path)?;
        let usable = pipeline_cache::header_matches(
            &data,
            candidate.info.vendor_id,
            candidate.info.device_id,
            &candidate.info.pipeline_cache_uuid,
        );
        if !usable {
            log(
                LogLevel::Info,
                &format!(
                    "vulkan: the pipeline cache {} is for another device or driver; starting empty",
                    path.display()
                ),
            );
        }
        usable.then_some(data)
    });
    let cache_info =
        vk::PipelineCacheCreateInfo::default().initial_data(initial.as_deref().unwrap_or(&[]));
    // SAFETY: the initial data's header was checked against this device; the
    // driver validates the rest.
    let pipeline_cache = match unsafe { device.create_pipeline_cache(&cache_info, None) } {
        Ok(cache) => cache,
        Err(_) => {
            log(
                LogLevel::Warning,
                "vulkan: the driver rejected the pipeline cache data; starting empty",
            );
            let empty = vk::PipelineCacheCreateInfo::default();
            // SAFETY: as above, without data.
            match unsafe { device.create_pipeline_cache(&empty, None) } {
                Ok(cache) => cache,
                Err(e) => {
                    // SAFETY: nothing else was created from the device.
                    unsafe { device.destroy_device(None) };
                    return Err((e.into(), debug));
                }
            }
        }
    };

    let external_memory_fd = extensions
        .dmabuf
        .then(|| ash::khr::external_memory_fd::Device::new(instance, &device));
    let external_semaphore_fd = extensions
        .semaphore_sync_fd
        .then(|| ash::khr::external_semaphore_fd::Device::new(instance, &device));
    let drm_format_modifier = extensions
        .drm_format_modifier
        .then(|| ash::ext::image_drm_format_modifier::Device::new(instance, &device));

    log(
        LogLevel::Info,
        &format!(
            "vulkan: using {} ({:?}, {:?}), extensions {:?}",
            candidate.info.name, candidate.info.device_type, candidate.info.driver_id, extensions
        ),
    );
    Ok(ContextInner {
        entry,
        instance: instance.clone(),
        debug,
        physical_device: candidate.physical_device,
        device,
        info: candidate.info,
        extensions,
        queue,
        external_memory_fd,
        external_semaphore_fd,
        drm_format_modifier,
        limits: candidate.limits,
        pipeline_cache,
        pipeline_cache_path,
        allocator: Mutex::new(Allocator::new(memory_properties)),
        owns_device: true,
        api_version: vk::API_VERSION_1_3,
        instance_extensions,
        device_extensions: enabled.iter().map(|&name| name.to_owned()).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(device_type: vk::PhysicalDeviceType, nodes: Option<(u32, u32)>) -> SelectionCandidate {
        SelectionCandidate {
            device_type,
            reports_nodes: nodes.is_some(),
            primary_node: nodes.map(|(primary, _)| DrmNode::from_major_minor(226, primary)),
            render_node: nodes.map(|(_, render)| DrmNode::from_major_minor(226, render)),
        }
    }

    const DISCRETE: vk::PhysicalDeviceType = vk::PhysicalDeviceType::DISCRETE_GPU;
    const INTEGRATED: vk::PhysicalDeviceType = vk::PhysicalDeviceType::INTEGRATED_GPU;
    const CPU: vk::PhysicalDeviceType = vk::PhysicalDeviceType::CPU;

    #[test]
    fn device_types_rank_discrete_first() {
        assert!(device_type_rank(DISCRETE) < device_type_rank(INTEGRATED));
        assert!(
            device_type_rank(INTEGRATED) < device_type_rank(vk::PhysicalDeviceType::VIRTUAL_GPU)
        );
        assert!(
            device_type_rank(vk::PhysicalDeviceType::VIRTUAL_GPU)
                < device_type_rank(vk::PhysicalDeviceType::OTHER)
        );
        assert!(device_type_rank(vk::PhysicalDeviceType::OTHER) < device_type_rank(CPU));
    }

    #[test]
    fn without_a_node_the_preferred_type_wins() {
        let devices = [
            gpu(CPU, None),
            gpu(INTEGRATED, Some((1, 129))),
            gpu(DISCRETE, Some((0, 128))),
        ];
        assert_eq!(select_device(&devices, None, false), Some(2));
        assert_eq!(select_device(&devices[..2], None, false), Some(1));
        assert_eq!(
            select_device(&devices[..1], None, false),
            None,
            "software needs allow_software"
        );
        assert_eq!(select_device(&devices[..1], None, true), Some(0));
        assert_eq!(select_device(&[], None, true), None);
    }

    #[test]
    fn a_node_selects_its_device_by_primary_or_render_node() {
        let devices = [
            gpu(DISCRETE, Some((0, 128))),
            gpu(INTEGRATED, Some((1, 129))),
            gpu(CPU, None),
        ];
        assert_eq!(
            select_device(&devices, Some(DrmNode::from_major_minor(226, 1)), false),
            Some(1)
        );
        assert_eq!(
            select_device(&devices, Some(DrmNode::from_major_minor(226, 129)), false),
            Some(1)
        );
        assert_eq!(
            select_device(&devices, Some(DrmNode::from_major_minor(226, 128)), false),
            Some(0)
        );
    }

    #[test]
    fn an_unmatched_node_falls_back_to_software_only_when_allowed() {
        let devices = [gpu(DISCRETE, Some((0, 128))), gpu(CPU, None)];
        let unknown = Some(DrmNode::from_major_minor(226, 5));
        assert_eq!(select_device(&devices, unknown, false), None);
        assert_eq!(select_device(&devices, unknown, true), Some(1));
        // lavapipe alone (the test configuration).
        assert_eq!(select_device(&devices[1..], unknown, false), None);
        assert_eq!(select_device(&devices[1..], unknown, true), Some(0));
    }

    #[test]
    fn an_unmatched_node_prefers_hardware_that_cannot_report_nodes() {
        let devices = [
            gpu(DISCRETE, Some((0, 128))),
            gpu(CPU, None),
            gpu(INTEGRATED, None),
        ];
        let unknown = Some(DrmNode::from_major_minor(226, 5));
        assert_eq!(select_device(&devices, unknown, false), Some(2));
        assert_eq!(select_device(&devices, unknown, true), Some(2));
    }
}
