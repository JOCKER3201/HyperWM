// HyperWM (vulkan-core).

//! Command pools and one-shot command buffers.

use std::sync::Mutex;

use ash::vk;

use crate::context::Context;

/// A command pool of one queue family.
///
/// Allocation and freeing are serialised internally. Recording into two
/// command buffers of one pool at the same time is not allowed by Vulkan;
/// a renderer that records on several threads keeps one pool per thread.
pub struct CommandPool {
    raw: vk::CommandPool,
    context: Context,
    lock: Mutex<()>,
}

impl CommandPool {
    /// A resettable pool for `queue_family`.
    pub fn new(context: &Context, queue_family: u32) -> crate::Result<CommandPool> {
        let info = vk::CommandPoolCreateInfo::default()
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER)
            .queue_family_index(queue_family);
        // SAFETY: valid creation info for this device.
        let raw = unsafe { context.device().create_command_pool(&info, None)? };
        Ok(CommandPool {
            raw,
            context: context.clone(),
            lock: Mutex::new(()),
        })
    }

    /// The raw pool (externally synchronised).
    pub fn raw(&self) -> vk::CommandPool {
        self.raw
    }

    /// A primary command buffer.
    pub fn allocate(&self) -> crate::Result<vk::CommandBuffer> {
        let info = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.raw)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // SAFETY: the pool is externally synchronised by the lock.
        let buffers = unsafe { self.context.device().allocate_command_buffers(&info)? };
        Ok(buffers[0])
    }

    /// Frees command buffers of this pool.
    pub fn free(&self, buffers: &[vk::CommandBuffer]) {
        if buffers.is_empty() {
            return;
        }
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // SAFETY: the buffers come from this pool and are not pending (the
        // caller's responsibility, as in Vulkan).
        unsafe {
            self.context
                .device()
                .free_command_buffers(self.raw, buffers)
        };
    }

    /// The context of the pool.
    pub fn context(&self) -> &Context {
        &self.context
    }
}

impl Drop for CommandPool {
    fn drop(&mut self) {
        // SAFETY: no command buffer of the pool may be pending when the pool
        // is dropped (as in Vulkan); destroying the pool frees them.
        unsafe { self.context.device().destroy_command_pool(self.raw, None) };
    }
}

/// A transient pool, a fence and a command buffer that are destroyed even
/// when recording panics.
struct OneShot<'a> {
    context: &'a Context,
    pool: vk::CommandPool,
    fence: vk::Fence,
}

impl Drop for OneShot<'_> {
    fn drop(&mut self) {
        let device = self.context.device();
        // SAFETY: the command buffer finished (the fence was waited for) or
        // was never submitted; destroying the pool frees it.
        unsafe {
            if self.fence != vk::Fence::null() {
                device.destroy_fence(self.fence, None);
            }
            device.destroy_command_pool(self.pool, None);
        }
    }
}

/// Records with `record`, submits to the graphics queue and waits.
pub fn one_shot<R>(
    context: &Context,
    record: impl FnOnce(vk::CommandBuffer) -> R,
) -> crate::Result<R> {
    let device = context.device();
    let queue = context.graphics_queue();
    let pool_info = vk::CommandPoolCreateInfo::default()
        .flags(vk::CommandPoolCreateFlags::TRANSIENT)
        .queue_family_index(queue.family());
    // SAFETY: valid creation info.
    let pool = unsafe { device.create_command_pool(&pool_info, None)? };
    let mut shot = OneShot {
        context,
        pool,
        fence: vk::Fence::null(),
    };
    // SAFETY: valid creation info.
    shot.fence = unsafe { device.create_fence(&vk::FenceCreateInfo::default(), None)? };
    let allocate_info = vk::CommandBufferAllocateInfo::default()
        .command_pool(pool)
        .level(vk::CommandBufferLevel::PRIMARY)
        .command_buffer_count(1);
    // SAFETY: the pool is used by this function only.
    let command_buffer = unsafe { device.allocate_command_buffers(&allocate_info)? }[0];
    let begin =
        vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
    // SAFETY: a fresh command buffer of this pool.
    unsafe { device.begin_command_buffer(command_buffer, &begin)? };
    let result = record(command_buffer);
    // SAFETY: the buffer is in the recording state.
    unsafe { device.end_command_buffer(command_buffer)? };
    let buffers = [vk::CommandBufferSubmitInfo::default().command_buffer(command_buffer)];
    let submit = [vk::SubmitInfo2::default().command_buffer_infos(&buffers)];
    queue.submit(&submit, shot.fence)?;
    // SAFETY: the fence belongs to this device and was submitted.
    unsafe { device.wait_for_fences(&[shot.fence], true, u64::MAX)? };
    Ok(result)
}
