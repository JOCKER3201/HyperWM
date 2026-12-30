// HyperWM (vulkan-interop): fences and semaphores, with sync_file export and
// import (VK_KHR_external_semaphore_fd, SYNC_FD), the Vulkan side of explicit
// synchronisation (the counterpart of EGL native fence syncs). merge_sync_files
// is SYNC_IOC_MERGE of the kernel's uapi linux/sync_file.h.

//! Fences and semaphores, and sync_files.
//!
//! [`BinarySemaphore`] moves GPU work in and out of sync_files (the
//! `IN_FENCE_FD`/`OUT_FENCE_PTR` of atomic commits and the acquire/release
//! points of `wp_linux_drm_syncobj_v1` after a syncobj transfer).
//! [`TimelineSemaphore`] counts submissions; on drivers whose opaque
//! semaphore fds are DRM syncobjs (Mesa's kernel drivers) it is exported and
//! imported as a syncobj fd ([`TimelineSemaphore::export_syncobj`],
//! [`TimelineSemaphore::import_syncobj`]) that
//! [`crate::DrmSyncobjTimeline::import`] opens.
//!
//! [`wait_sync_file`] waits for a sync_file and [`merge_sync_files`] joins
//! two into one that signals when both have.
//!
//! Destroying a fence or semaphore that pending GPU work still uses is the
//! caller's error (wait first), as in Vulkan.

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, IntoRawFd, OwnedFd};
use std::time::Duration;

use ash::vk;
use rustix::ioctl::{Opcode, opcode};

use crate::context::Context;
use crate::error::Error;

/// The [`Error::Unsupported`] message of [`BinarySemaphore::export_sync_file`]
/// for a payload the driver reports as already signalled.
pub const ALREADY_SIGNALLED: &str =
    "the semaphore payload has already signalled (the driver exported fd -1)";

/// A Vulkan timeout in nanoseconds (`u64::MAX`: forever).
fn timeout_ns(timeout: Option<Duration>) -> u64 {
    timeout.map_or(u64::MAX, |t| {
        u64::try_from(t.as_nanos()).unwrap_or(u64::MAX)
    })
}

/// A fence.
pub struct Fence {
    pub raw: vk::Fence,
    context: Context,
}

impl Fence {
    pub fn new(context: &Context, signaled: bool) -> crate::Result<Fence> {
        let flags = if signaled {
            vk::FenceCreateFlags::SIGNALED
        } else {
            vk::FenceCreateFlags::empty()
        };
        let info = vk::FenceCreateInfo::default().flags(flags);
        // SAFETY: valid creation info for this device.
        let raw = unsafe { context.device().create_fence(&info, None)? };
        Ok(Fence {
            raw,
            context: context.clone(),
        })
    }

    /// Waits; `false` on timeout.
    pub fn wait(&self, timeout: Option<Duration>) -> crate::Result<bool> {
        // SAFETY: the fence belongs to this device.
        match unsafe {
            self.context
                .device()
                .wait_for_fences(&[self.raw], true, timeout_ns(timeout))
        } {
            Ok(()) => Ok(true),
            Err(vk::Result::TIMEOUT) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    pub fn is_signaled(&self) -> crate::Result<bool> {
        // SAFETY: the fence belongs to this device.
        Ok(unsafe { self.context.device().get_fence_status(self.raw)? })
    }

    pub fn reset(&self) -> crate::Result<()> {
        // SAFETY: the fence belongs to this device; resetting a fence that a
        // pending submission uses is the caller's error, as in Vulkan.
        unsafe { self.context.device().reset_fences(&[self.raw])? };
        Ok(())
    }
}

impl Drop for Fence {
    fn drop(&mut self) {
        // SAFETY: the fence belongs to this device and is no longer used.
        unsafe { self.context.device().destroy_fence(self.raw, None) };
    }
}

/// Whether the device can export (`export`) or import a semaphore of
/// `semaphore_type` as `handle_type` (`vkGetPhysicalDeviceExternalSemaphoreProperties`).
fn external_semaphore_features(
    context: &Context,
    semaphore_type: vk::SemaphoreType,
    handle_type: vk::ExternalSemaphoreHandleTypeFlags,
) -> vk::ExternalSemaphoreFeatureFlags {
    let mut type_info = vk::SemaphoreTypeCreateInfo::default().semaphore_type(semaphore_type);
    let info = vk::PhysicalDeviceExternalSemaphoreInfo::default()
        .handle_type(handle_type)
        .push_next(&mut type_info);
    let mut props = vk::ExternalSemaphoreProperties::default();
    // SAFETY: valid query on this context's physical device (Vulkan 1.1 core).
    unsafe {
        context
            .instance()
            .get_physical_device_external_semaphore_properties(
                context.physical_device(),
                &info,
                &mut props,
            )
    };
    props.external_semaphore_features
}

/// A binary semaphore, optionally exportable as a sync_file.
pub struct BinarySemaphore {
    pub raw: vk::Semaphore,
    context: Context,
}

impl BinarySemaphore {
    /// A binary semaphore; `exportable` ones can give their pending signal
    /// away as a sync_file (needs [`crate::Extensions::semaphore_sync_fd`]).
    pub fn new(context: &Context, exportable: bool) -> crate::Result<BinarySemaphore> {
        if exportable && !context.extensions().semaphore_sync_fd {
            return Err(Error::Missing("VK_KHR_external_semaphore_fd with SYNC_FD"));
        }
        let mut export = vk::ExportSemaphoreCreateInfo::default()
            .handle_types(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
        let mut info = vk::SemaphoreCreateInfo::default();
        if exportable {
            info = info.push_next(&mut export);
        }
        // SAFETY: valid creation info; the export info only with the extension.
        let raw = unsafe { context.device().create_semaphore(&info, None)? };
        Ok(BinarySemaphore {
            raw,
            context: context.clone(),
        })
    }

    /// Whether binary semaphores can export and import sync_files on this device.
    pub fn sync_file_supported(context: &Context) -> bool {
        let needed = vk::ExternalSemaphoreFeatureFlags::EXPORTABLE
            | vk::ExternalSemaphoreFeatureFlags::IMPORTABLE;
        context.extensions().semaphore_sync_fd
            && external_semaphore_features(
                context,
                vk::SemaphoreType::BINARY,
                vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD,
            )
            .contains(needed)
    }

    fn semaphore_fd(&self) -> crate::Result<&ash::khr::external_semaphore_fd::Device> {
        self.context
            .external_semaphore_fd()
            .ok_or(Error::Missing("VK_KHR_external_semaphore_fd"))
    }

    /// Exports the pending signal as a sync_file (after a submit that signals it).
    /// The export resets the semaphore, as `VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_SYNC_FD_BIT` defines.
    ///
    /// The semaphore must be signalled or have a signal operation submitted
    /// (VUID-VkSemaphoreGetFdInfoKHR-handleType-03254): exporting a semaphore
    /// nothing signals is invalid usage, not an error the driver reports.
    /// [`crate::Framebuffer`] tracks this for its release semaphore.
    /// A driver that reports the payload as already signalled (fd -1) makes
    /// this fail with [`Error::Unsupported`] and the message
    /// [`ALREADY_SIGNALLED`]: there is nothing to wait for.
    /// [`BinarySemaphore::try_export_sync_file`] reports that case as `None`.
    pub fn export_sync_file(&self) -> crate::Result<OwnedFd> {
        self.try_export_sync_file()?
            .ok_or_else(|| Error::Unsupported(ALREADY_SIGNALLED.into()))
    }

    /// [`BinarySemaphore::export_sync_file`], with `None` for a payload the
    /// driver reports as already signalled (fd -1): there is nothing to wait
    /// for, so the caller can go on without a fence. The export resets the
    /// semaphore either way, and the same rule about a pending signal holds.
    pub fn try_export_sync_file(&self) -> crate::Result<Option<OwnedFd>> {
        let loader = self.semaphore_fd()?;
        let info = vk::SemaphoreGetFdInfoKHR::default()
            .semaphore(self.raw)
            .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
        // SAFETY: the semaphore was created exportable as SYNC_FD; the caller
        // submitted a signal operation for it (see export_sync_file).
        let fd = unsafe { loader.get_semaphore_fd(&info)? };
        if fd < 0 {
            // The SYNC_FD rules let a driver return -1 for a payload that has already signalled: nothing to wait for.
            return Ok(None);
        }
        // SAFETY: the driver returned a new fd that nobody else owns.
        Ok(Some(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    /// Imports a sync_file as the semaphore's payload (temporary import); the
    /// next wait on the semaphore waits for the sync_file.
    pub fn import_sync_file(&self, fd: OwnedFd) -> crate::Result<()> {
        let loader = self.semaphore_fd()?;
        let raw_fd = fd.into_raw_fd();
        let info = vk::ImportSemaphoreFdInfoKHR::default()
            .semaphore(self.raw)
            .flags(vk::SemaphoreImportFlags::TEMPORARY)
            .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD)
            .fd(raw_fd);
        // SAFETY: a sync_file fd for a SYNC_FD temporary import; on success the
        // driver owns the fd.
        match unsafe { loader.import_semaphore_fd(&info) } {
            Ok(()) => Ok(()),
            Err(e) => {
                // SAFETY: the import failed, so the fd is still ours.
                drop(unsafe { OwnedFd::from_raw_fd(raw_fd) });
                Err(e.into())
            }
        }
    }
}

impl Drop for BinarySemaphore {
    fn drop(&mut self) {
        // SAFETY: the semaphore belongs to this device and is no longer used.
        unsafe { self.context.device().destroy_semaphore(self.raw, None) };
    }
}

/// A timeline semaphore.
pub struct TimelineSemaphore {
    pub raw: vk::Semaphore,
    context: Context,
}

impl TimelineSemaphore {
    fn create(context: &Context, initial: u64, export: bool) -> crate::Result<TimelineSemaphore> {
        let mut type_info = vk::SemaphoreTypeCreateInfo::default()
            .semaphore_type(vk::SemaphoreType::TIMELINE)
            .initial_value(initial);
        let mut export_info = vk::ExportSemaphoreCreateInfo::default()
            .handle_types(vk::ExternalSemaphoreHandleTypeFlags::OPAQUE_FD);
        let mut info = vk::SemaphoreCreateInfo::default().push_next(&mut type_info);
        if export {
            info = info.push_next(&mut export_info);
        }
        // SAFETY: valid creation info (timeline semaphores are Vulkan 1.2 core).
        let raw = unsafe { context.device().create_semaphore(&info, None)? };
        Ok(TimelineSemaphore {
            raw,
            context: context.clone(),
        })
    }

    pub fn new(context: &Context, initial: u64) -> crate::Result<TimelineSemaphore> {
        TimelineSemaphore::create(context, initial, false)
    }

    /// Whether timeline semaphores can be exported and imported as opaque fds
    /// on this device; on Mesa's kernel drivers these are DRM syncobj fds.
    pub fn syncobj_supported(context: &Context) -> bool {
        let needed = vk::ExternalSemaphoreFeatureFlags::EXPORTABLE
            | vk::ExternalSemaphoreFeatureFlags::IMPORTABLE;
        context.external_semaphore_fd().is_some()
            && (context.info().primary_node.is_some() || context.info().render_node.is_some())
            && external_semaphore_features(
                context,
                vk::SemaphoreType::TIMELINE,
                vk::ExternalSemaphoreHandleTypeFlags::OPAQUE_FD,
            )
            .contains(needed)
    }

    /// A timeline semaphore whose payload can be exported with
    /// [`TimelineSemaphore::export_syncobj`].
    ///
    /// Fails with [`Error::Missing`] when the device cannot export timeline
    /// semaphores as opaque fds: `VkExportSemaphoreCreateInfo` may only name
    /// handle types that `vkGetPhysicalDeviceExternalSemaphoreProperties`
    /// reports exportable for the semaphore type (VUID-VkExportSemaphoreCreateInfo-handleTypes-01124).
    pub fn new_exportable(context: &Context, initial: u64) -> crate::Result<TimelineSemaphore> {
        if context.external_semaphore_fd().is_none() {
            return Err(Error::Missing("VK_KHR_external_semaphore_fd"));
        }
        let features = external_semaphore_features(
            context,
            vk::SemaphoreType::TIMELINE,
            vk::ExternalSemaphoreHandleTypeFlags::OPAQUE_FD,
        );
        if !features.contains(vk::ExternalSemaphoreFeatureFlags::EXPORTABLE) {
            return Err(Error::Missing("exportable OPAQUE_FD timeline semaphores"));
        }
        TimelineSemaphore::create(context, initial, true)
    }

    /// The payload as an opaque fd: a DRM syncobj fd on drivers that back
    /// semaphores with syncobjs ([`TimelineSemaphore::syncobj_supported`]
    /// and a kernel driver; open it with [`crate::DrmSyncobjTimeline::import`]).
    pub fn export_syncobj(&self) -> crate::Result<OwnedFd> {
        let loader = self
            .context
            .external_semaphore_fd()
            .ok_or(Error::Missing("VK_KHR_external_semaphore_fd"))?;
        let info = vk::SemaphoreGetFdInfoKHR::default()
            .semaphore(self.raw)
            .handle_type(vk::ExternalSemaphoreHandleTypeFlags::OPAQUE_FD);
        // SAFETY: the semaphore was created exportable as OPAQUE_FD.
        let fd = unsafe { loader.get_semaphore_fd(&info)? };
        // SAFETY: the driver returned a new fd that nobody else owns.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// A timeline semaphore that shares the payload of an opaque fd (a DRM
    /// syncobj fd on syncobj-backed drivers, see [`TimelineSemaphore::export_syncobj`];
    /// permanent import, the driver keeps the fd).
    pub fn import_syncobj(context: &Context, fd: OwnedFd) -> crate::Result<TimelineSemaphore> {
        let loader = context
            .external_semaphore_fd()
            .ok_or(Error::Missing("VK_KHR_external_semaphore_fd"))?;
        let semaphore = TimelineSemaphore::create(context, 0, false)?;
        let raw_fd = fd.into_raw_fd();
        let info = vk::ImportSemaphoreFdInfoKHR::default()
            .semaphore(semaphore.raw)
            .handle_type(vk::ExternalSemaphoreHandleTypeFlags::OPAQUE_FD)
            .fd(raw_fd);
        // SAFETY: an opaque semaphore fd of this driver; on success the driver owns the fd.
        match unsafe { loader.import_semaphore_fd(&info) } {
            Ok(()) => Ok(semaphore),
            Err(e) => {
                // SAFETY: the import failed, so the fd is still ours.
                drop(unsafe { OwnedFd::from_raw_fd(raw_fd) });
                Err(e.into())
            }
        }
    }

    pub fn value(&self) -> crate::Result<u64> {
        // SAFETY: a timeline semaphore of this device.
        Ok(unsafe {
            self.context
                .device()
                .get_semaphore_counter_value(self.raw)?
        })
    }

    /// Waits until the value reaches `value`; `false` on timeout.
    pub fn wait(&self, value: u64, timeout: Option<Duration>) -> crate::Result<bool> {
        let semaphores = [self.raw];
        let values = [value];
        let info = vk::SemaphoreWaitInfo::default()
            .semaphores(&semaphores)
            .values(&values);
        // SAFETY: a timeline semaphore of this device.
        match unsafe {
            self.context
                .device()
                .wait_semaphores(&info, timeout_ns(timeout))
        } {
            Ok(()) => Ok(true),
            Err(vk::Result::TIMEOUT) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    pub fn signal(&self, value: u64) -> crate::Result<()> {
        let info = vk::SemaphoreSignalInfo::default()
            .semaphore(self.raw)
            .value(value);
        // SAFETY: a timeline semaphore of this device; `value` must exceed the
        // current one (a smaller value is the caller's error, as in Vulkan).
        unsafe { self.context.device().signal_semaphore(&info)? };
        Ok(())
    }
}

impl Drop for TimelineSemaphore {
    fn drop(&mut self) {
        // SAFETY: the semaphore belongs to this device and is no longer used.
        unsafe { self.context.device().destroy_semaphore(self.raw, None) };
    }
}

/// Waits until a sync_file signals (it polls readable then); `Ok(false)` on
/// timeout, `None` waits forever.
pub fn wait_sync_file(fd: BorrowedFd<'_>, timeout: Option<Duration>) -> io::Result<bool> {
    use rustix::event::{PollFd, PollFlags, poll};
    let deadline = timeout.map(|t| std::time::Instant::now() + t);
    loop {
        let remaining = deadline.map(|d| d.saturating_duration_since(std::time::Instant::now()));
        let ts = remaining.map(|r| rustix::time::Timespec {
            tv_sec: r.as_secs() as _,
            tv_nsec: r.subsec_nanos() as _,
        });
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        match poll(&mut fds, ts.as_ref()) {
            Ok(0) => return Ok(false),
            Ok(_) => {
                if fds[0]
                    .revents()
                    .intersects(PollFlags::ERR | PollFlags::NVAL)
                {
                    return Err(io::Error::from_raw_os_error(
                        rustix::io::Errno::INVAL.raw_os_error(),
                    ));
                }
                return Ok(true);
            }
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
        }
    }
}

/// `struct sync_merge_data` (linux/sync_file.h).
#[repr(C)]
struct SyncMergeData {
    /// The name of the new fence, NUL-terminated.
    name: [u8; 32],
    /// The second sync_file.
    fd2: i32,
    /// Out: the merged sync_file.
    fence: i32,
    /// Must be zero.
    flags: u32,
    /// Must be zero.
    pad: u32,
}

/// `SYNC_IOC_MERGE`: `_IOWR(SYNC_IOC_MAGIC, 3, struct sync_merge_data)` with
/// `SYNC_IOC_MAGIC` `'>'`.
const SYNC_IOC_MERGE: Opcode = opcode::read_write::<SyncMergeData>(b'>', 3);

/// The name the merged fences carry (`sync_file_info.name`, for debugging).
const MERGED_FENCE_NAME: &[u8] = b"hyperwm merged fence";

/// A sync_file that signals once both `a` and `b` have signalled
/// (`SYNC_IOC_MERGE`); neither input is consumed. Either may be the same
/// sync_file as the other.
///
/// Fails with `ENOTTY` when `a` is no sync_file and with `ENOENT` when `b`
/// is none (the kernel's answers).
pub fn merge_sync_files(a: BorrowedFd<'_>, b: BorrowedFd<'_>) -> io::Result<OwnedFd> {
    let mut name = [0u8; 32];
    name[..MERGED_FENCE_NAME.len()].copy_from_slice(MERGED_FENCE_NAME);
    let mut data = SyncMergeData {
        name,
        fd2: b.as_raw_fd(),
        fence: -1,
        flags: 0,
        pad: 0,
    };
    // SAFETY: `SyncMergeData` is the argument SYNC_IOC_MERGE encodes; it
    // holds no pointers.
    unsafe { hyperwm_drm::drm_ioctl(a, SYNC_IOC_MERGE, &mut data)? };
    if data.fence < 0 {
        return Err(io::Error::from_raw_os_error(
            rustix::io::Errno::INVAL.raw_os_error(),
        ));
    }
    // SAFETY: the kernel created this sync_file for the caller, who becomes
    // its only owner.
    Ok(unsafe { OwnedFd::from_raw_fd(data.fence) })
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsFd;

    use super::*;

    #[test]
    fn the_merge_request_matches_the_uapi() {
        // linux/sync_file.h: struct sync_merge_data is 48 bytes, and
        // SYNC_IOC_MERGE is _IOWR('>', 3, ...) = 0xc0303e03.
        assert_eq!(std::mem::size_of::<SyncMergeData>(), 48);
        assert_eq!(SYNC_IOC_MERGE, 0xc030_3e03);
        assert!(MERGED_FENCE_NAME.len() < 32, "the name keeps its NUL");
    }

    #[test]
    fn merging_refuses_fds_that_are_no_sync_files() {
        let memfd = rustix::fs::memfd_create("hyperwm-sync-test", rustix::fs::MemfdFlags::CLOEXEC)
            .expect("memfd_create");
        let e =
            merge_sync_files(memfd.as_fd(), memfd.as_fd()).expect_err("a memfd is no sync_file");
        assert_eq!(
            e.raw_os_error(),
            Some(rustix::io::Errno::NOTTY.raw_os_error()),
            "{e}"
        );
    }
}
