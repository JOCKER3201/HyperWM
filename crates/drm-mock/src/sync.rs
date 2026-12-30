// HyperWM (mock-drm): fences, sync_file
// fds and DRM syncobjs as the kernel uapi documents them (include/uapi/drm/
// drm.h: DRM_IOCTL_SYNCOBJ_*; include/uapi/linux/sync_file.h: SYNC_IOC_FILE_INFO;
// MIT). No kernel code is translated.
//
// Fences and syncobjs live in one process-wide table, so that a sync_file or
// syncobj fd exported by one mock device imports into another, as files do
// between real devices.

//! Fences, sync files and syncobjs of the mock devices.

use std::collections::BTreeMap;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

use hyperwm_drm::{
    DRM_SYNCOBJ_QUERY_FLAGS_LAST_SUBMITTED, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_ALL,
    DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_DEADLINE,
    DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT,
};
use rustix::io::Errno;
use rustix::ioctl::{Updater, ioctl, opcode};

use crate::user::{FileKey, file_key, monotonic_ns, peer_closed, readable, seqpacket_pair};

pub(crate) type FenceId = u64;
pub(crate) type SyncobjId = u64;

struct Fence {
    signaled: bool,
    /// A real sync_file this fence stands for (it signals when it polls readable).
    foreign: Option<OwnedFd>,
}

#[derive(Default)]
struct Syncobj {
    /// Handles and exported fds referring to it.
    refs: usize,
    /// The binary fence (the syncobj's fence slot; for a timeline, its newest point).
    fence: Option<FenceId>,
    /// Timeline points.
    timeline: BTreeMap<u64, FenceId>,
    /// `DRM_IOCTL_SYNCOBJ_EVENTFD` registrations: (point, flags, eventfd).
    eventfds: Vec<(u64, u32, OwnedFd)>,
}

enum Target {
    Fence(FenceId),
    Syncobj(SyncobjId),
}

/// An fd handed out by the mock (a sync_file or a syncobj fd): the client
/// end of a socket pair whose other end the mock keeps.
struct Export {
    key: FileKey,
    keeper: OwnedFd,
    target: Target,
}

struct World {
    next_id: u64,
    fences: BTreeMap<FenceId, Fence>,
    syncobjs: BTreeMap<SyncobjId, Syncobj>,
    exports: Vec<Export>,
}

static WORLD: Mutex<World> = Mutex::new(World {
    next_id: 1,
    fences: BTreeMap::new(),
    syncobjs: BTreeMap::new(),
    exports: Vec::new(),
});
static CHANGED: Condvar = Condvar::new();

fn world() -> MutexGuard<'static, World> {
    WORLD.lock().unwrap_or_else(|e| e.into_inner())
}

/// `struct sync_file_info` (include/uapi/linux/sync_file.h).
#[repr(C)]
#[derive(Clone, Copy)]
struct SyncFileInfo {
    name: [u8; 32],
    status: i32,
    flags: u32,
    num_fences: u32,
    pad: u32,
    sync_fence_info: u64,
}

/// `SYNC_IOC_FILE_INFO`: `_IOWR('>', 4, struct sync_file_info)`.
const SYNC_IOC_FILE_INFO: rustix::ioctl::Opcode = opcode::read_write::<SyncFileInfo>(b'>', 4);

/// Whether `fd` is a real (kernel) sync_file.
fn is_kernel_sync_file(fd: BorrowedFd<'_>) -> bool {
    let mut info = SyncFileInfo {
        name: [0; 32],
        status: 0,
        flags: 0,
        num_fences: 0,
        pad: 0,
        sync_fence_info: 0,
    };
    // SAFETY: SYNC_IOC_FILE_INFO takes a `struct sync_file_info`; with
    // `num_fences == 0` the kernel writes only into the structure itself.
    unsafe {
        ioctl(
            fd,
            Updater::<SYNC_IOC_FILE_INFO, SyncFileInfo>::new(&mut info),
        )
    }
    .is_ok()
}

impl World {
    fn alloc(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn prune(&mut self) {
        let mut dropped = Vec::new();
        self.exports.retain(|e| {
            let keep = !peer_closed(e.keeper.as_fd());
            if !keep && let Target::Syncobj(id) = e.target {
                dropped.push(id);
            }
            keep
        });
        for id in dropped {
            self.unref_syncobj(id);
        }
    }

    fn fence_signaled(&mut self, id: FenceId) -> bool {
        let Some(fence) = self.fences.get_mut(&id) else {
            return true;
        };
        if !fence.signaled
            && let Some(foreign) = &fence.foreign
            && readable(foreign.as_fd())
        {
            fence.signaled = true;
        }
        fence.signaled
    }

    fn new_fence(&mut self, signaled: bool) -> FenceId {
        let id = self.alloc();
        self.fences.insert(
            id,
            Fence {
                signaled,
                foreign: None,
            },
        );
        id
    }

    fn signal_fence(&mut self, id: FenceId) {
        if let Some(fence) = self.fences.get_mut(&id) {
            fence.signaled = true;
        }
        for export in &self.exports {
            if matches!(export.target, Target::Fence(f) if f == id) {
                let _ = crate::user::send_packet(&export.keeper, &[1u8]);
            }
        }
        self.check_eventfds();
        CHANGED.notify_all();
    }

    fn export(&mut self, target: Target) -> Result<OwnedFd, Errno> {
        self.prune();
        let (client, keeper) = seqpacket_pair()?;
        let key = file_key(client.as_fd())?;
        if let Target::Fence(id) = target
            && self.fence_signaled(id)
        {
            let _ = crate::user::send_packet(&keeper, &[1u8]);
        }
        if let Target::Syncobj(id) = target
            && let Some(obj) = self.syncobjs.get_mut(&id)
        {
            obj.refs += 1;
        }
        self.exports.push(Export {
            key,
            keeper,
            target,
        });
        Ok(client)
    }

    fn lookup_export(&mut self, fd: BorrowedFd<'_>) -> Option<&Target> {
        self.prune();
        let key = file_key(fd).ok()?;
        self.exports
            .iter()
            .find(|e| e.key == key)
            .map(|e| &e.target)
    }

    fn unref_syncobj(&mut self, id: SyncobjId) {
        if let Some(obj) = self.syncobjs.get_mut(&id) {
            obj.refs = obj.refs.saturating_sub(1);
            if obj.refs == 0 {
                self.syncobjs.remove(&id);
            }
        }
    }

    /// The highest point up to which every timeline fence has signaled.
    fn signaled_point(&mut self, id: SyncobjId) -> u64 {
        let fences: Vec<(u64, FenceId)> = match self.syncobjs.get(&id) {
            Some(obj) => obj.timeline.iter().map(|(p, f)| (*p, *f)).collect(),
            None => return 0,
        };
        let mut point = 0;
        for (p, f) in fences {
            if !self.fence_signaled(f) {
                break;
            }
            point = p;
        }
        point
    }

    fn last_point(&self, id: SyncobjId) -> u64 {
        self.syncobjs
            .get(&id)
            .and_then(|o| o.timeline.keys().next_back().copied())
            .unwrap_or(0)
    }

    fn point_available(&self, id: SyncobjId, point: u64) -> bool {
        let Some(obj) = self.syncobjs.get(&id) else {
            return false;
        };
        if point == 0 {
            obj.fence.is_some()
        } else {
            self.last_point(id) >= point
        }
    }

    fn point_signaled(&mut self, id: SyncobjId, point: u64) -> bool {
        if point == 0 {
            match self.syncobjs.get(&id).and_then(|o| o.fence) {
                Some(f) => self.fence_signaled(f),
                None => false,
            }
        } else {
            self.point_available(id, point) && self.signaled_point(id) >= point
        }
    }

    /// The fence standing for `point` (the first timeline fence at or after
    /// it; the binary fence for point 0).
    fn fence_for_point(&self, id: SyncobjId, point: u64) -> Option<FenceId> {
        let obj = self.syncobjs.get(&id)?;
        if point == 0 {
            obj.fence
        } else {
            obj.timeline.range(point..).next().map(|(_, f)| *f)
        }
    }

    fn replace_fence(&mut self, id: SyncobjId, fence: Option<FenceId>) {
        if let Some(obj) = self.syncobjs.get_mut(&id) {
            obj.fence = fence;
            obj.timeline.clear();
        }
        self.check_eventfds();
        CHANGED.notify_all();
    }

    fn add_point(&mut self, id: SyncobjId, point: u64, fence: FenceId) {
        if point == 0 {
            self.replace_fence(id, Some(fence));
            return;
        }
        if let Some(obj) = self.syncobjs.get_mut(&id) {
            obj.timeline.insert(point, fence);
            obj.fence = Some(fence);
        }
        self.check_eventfds();
        CHANGED.notify_all();
    }

    fn check_eventfds(&mut self) {
        let ids: Vec<SyncobjId> = self
            .syncobjs
            .iter()
            .filter(|(_, o)| !o.eventfds.is_empty())
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            let waits =
                std::mem::take(&mut self.syncobjs.get_mut(&id).expect("listed above").eventfds);
            let mut keep = Vec::new();
            for (point, flags, fd) in waits {
                let ready = if flags & DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE != 0 {
                    self.point_available(id, point)
                } else {
                    self.point_signaled(id, point)
                };
                if ready {
                    let _ = rustix::io::write(&fd, &1u64.to_ne_bytes());
                } else {
                    keep.push((point, flags, fd));
                }
            }
            if let Some(obj) = self.syncobjs.get_mut(&id) {
                obj.eventfds = keep;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Fences
// ---------------------------------------------------------------------------

/// A new fence.
pub(crate) fn new_fence(signaled: bool) -> FenceId {
    world().new_fence(signaled)
}

/// Fires the eventfds whose points signaled meanwhile (kernel sync_files
/// signal without telling the mock; every mock ioctl looks again).
pub(crate) fn refresh() {
    let mut w = world();
    if w.syncobjs.values().any(|o| !o.eventfds.is_empty()) {
        w.check_eventfds();
    }
}

/// Signals a fence.
pub(crate) fn signal_fence(id: FenceId) {
    world().signal_fence(id);
}

/// Whether a fence has signaled.
pub(crate) fn fence_signaled(id: FenceId) -> bool {
    world().fence_signaled(id)
}

/// A sync_file fd for a fence (a mock fd: it polls readable once the fence
/// signals and only the mock imports it back).
pub(crate) fn export_sync_file(id: FenceId) -> Result<OwnedFd, Errno> {
    world().export(Target::Fence(id))
}

/// The fence behind a sync_file fd: a mock sync_file, or a kernel sync_file
/// (tracked by polling it). Anything else is `EINVAL`.
pub(crate) fn import_sync_file(fd: BorrowedFd<'_>) -> Result<FenceId, Errno> {
    let mut w = world();
    match w.lookup_export(fd) {
        Some(Target::Fence(id)) => return Ok(*id),
        Some(Target::Syncobj(_)) => return Err(Errno::INVAL),
        None => {}
    }
    if !is_kernel_sync_file(fd) {
        return Err(Errno::INVAL);
    }
    let dup = rustix::io::fcntl_dupfd_cloexec(fd, 0)?;
    let id = w.alloc();
    let signaled = readable(dup.as_fd());
    w.fences.insert(
        id,
        Fence {
            signaled,
            foreign: Some(dup),
        },
    );
    Ok(id)
}

/// A fence a test controls, with sync_file fds for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MockFence {
    id: FenceId,
}

impl MockFence {
    /// A new unsignaled fence.
    pub fn new() -> MockFence {
        MockFence {
            id: new_fence(false),
        }
    }

    /// A new sync_file fd for this fence (polls readable once it signals;
    /// usable as `IN_FENCE_FD` or for syncobj imports on any mock device).
    pub fn sync_file(&self) -> std::io::Result<OwnedFd> {
        Ok(export_sync_file(self.id)?)
    }

    /// Signals the fence.
    pub fn signal(&self) {
        signal_fence(self.id);
    }

    /// Whether the fence has signaled.
    pub fn is_signaled(&self) -> bool {
        fence_signaled(self.id)
    }

    /// The fence behind a sync_file fd the mock exported (an `OUT_FENCE_PTR`
    /// fence, a syncobj export) or a kernel sync_file.
    pub fn from_sync_file(fd: impl AsFd) -> std::io::Result<MockFence> {
        Ok(MockFence {
            id: import_sync_file(fd.as_fd())?,
        })
    }
}

impl Default for MockFence {
    fn default() -> Self {
        MockFence::new()
    }
}

// ---------------------------------------------------------------------------
// Syncobjs
// ---------------------------------------------------------------------------

/// A new syncobj (one reference); `signaled` gives it a signaled fence.
pub(crate) fn syncobj_create(signaled: bool) -> SyncobjId {
    let mut w = world();
    let id = w.alloc();
    let fence = signaled.then(|| w.new_fence(true));
    w.syncobjs.insert(
        id,
        Syncobj {
            refs: 1,
            fence,
            ..Default::default()
        },
    );
    id
}

/// Drops one reference.
pub(crate) fn syncobj_unref(id: SyncobjId) {
    world().unref_syncobj(id);
}

/// A syncobj fd (`DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD` without flags).
pub(crate) fn syncobj_export(id: SyncobjId) -> Result<OwnedFd, Errno> {
    world().export(Target::Syncobj(id))
}

/// The syncobj behind a syncobj fd, with a new reference.
pub(crate) fn syncobj_import(fd: BorrowedFd<'_>) -> Result<SyncobjId, Errno> {
    let mut w = world();
    let id = match w.lookup_export(fd) {
        Some(Target::Syncobj(id)) => *id,
        _ => return Err(Errno::INVAL),
    };
    match w.syncobjs.get_mut(&id) {
        Some(obj) => obj.refs += 1,
        None => return Err(Errno::INVAL),
    }
    Ok(id)
}

/// The fence at `point` as a sync_file (`EXPORT_SYNC_FILE`); `EINVAL` when
/// there is none.
pub(crate) fn syncobj_export_sync_file(id: SyncobjId, point: u64) -> Result<OwnedFd, Errno> {
    let mut w = world();
    let fence = w.fence_for_point(id, point).ok_or(Errno::INVAL)?;
    w.export(Target::Fence(fence))
}

/// Replaces the fence at `point` with the one of a sync_file (`IMPORT_SYNC_FILE`).
pub(crate) fn syncobj_import_sync_file(
    id: SyncobjId,
    point: u64,
    fd: BorrowedFd<'_>,
) -> Result<(), Errno> {
    let fence = import_sync_file(fd)?;
    world().add_point(id, point, fence);
    Ok(())
}

/// `DRM_IOCTL_SYNCOBJ_RESET`.
pub(crate) fn syncobj_reset(id: SyncobjId) {
    world().replace_fence(id, None);
}

/// `DRM_IOCTL_SYNCOBJ_SIGNAL` (point 0) and `DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL`.
pub(crate) fn syncobj_signal(id: SyncobjId, point: u64) {
    let mut w = world();
    let fence = w.new_fence(true);
    w.add_point(id, point, fence);
}

/// `DRM_IOCTL_SYNCOBJ_QUERY`.
pub(crate) fn syncobj_query(id: SyncobjId, flags: u32) -> u64 {
    let mut w = world();
    if flags & DRM_SYNCOBJ_QUERY_FLAGS_LAST_SUBMITTED != 0 {
        w.last_point(id)
    } else {
        w.signaled_point(id)
    }
}

/// `DRM_IOCTL_SYNCOBJ_TRANSFER`: the fence at `src_point` of `src` becomes
/// `dst_point` of `dst`.
pub(crate) fn syncobj_transfer(
    src: SyncobjId,
    src_point: u64,
    dst: SyncobjId,
    dst_point: u64,
) -> Result<(), Errno> {
    let mut w = world();
    let fence = w.fence_for_point(src, src_point).ok_or(Errno::INVAL)?;
    w.add_point(dst, dst_point, fence);
    Ok(())
}

/// `DRM_IOCTL_SYNCOBJ_EVENTFD`.
pub(crate) fn syncobj_eventfd(
    id: SyncobjId,
    point: u64,
    flags: u32,
    eventfd: BorrowedFd<'_>,
) -> Result<(), Errno> {
    let dup = rustix::io::fcntl_dupfd_cloexec(eventfd, 0)?;
    let mut w = world();
    match w.syncobjs.get_mut(&id) {
        Some(obj) => obj.eventfds.push((point, flags, dup)),
        None => return Err(Errno::INVAL),
    }
    w.check_eventfds();
    Ok(())
}

/// `DRM_IOCTL_SYNCOBJ_WAIT` / `DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT`: waits until
/// the points (0 for binary waits) are signaled (or, with `WAIT_AVAILABLE`,
/// submitted), all of them with `WAIT_ALL`, or until the absolute
/// `CLOCK_MONOTONIC` timeout. Returns the index of the first signaled point.
pub(crate) fn syncobj_wait(
    ids: &[SyncobjId],
    points: &[u64],
    timeout_nsec: i64,
    flags: u32,
) -> Result<u32, Errno> {
    let allowed = DRM_SYNCOBJ_WAIT_FLAGS_WAIT_ALL
        | DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT
        | DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE
        | DRM_SYNCOBJ_WAIT_FLAGS_WAIT_DEADLINE;
    if flags & !allowed != 0 || ids.is_empty() {
        return Err(Errno::INVAL);
    }
    let wait_all = flags & DRM_SYNCOBJ_WAIT_FLAGS_WAIT_ALL != 0;
    let available_only = flags & DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE != 0;
    let for_submit = flags
        & (DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT | DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE)
        != 0;
    let mut w = world();
    // Unsubmitted points are an error unless the caller waits for submission.
    for (id, point) in ids.iter().zip(points) {
        if !w.point_available(*id, *point) && !for_submit {
            return Err(Errno::INVAL);
        }
    }
    loop {
        let mut first = None;
        let mut all = true;
        for (i, (id, point)) in ids.iter().zip(points).enumerate() {
            let done = if available_only {
                w.point_available(*id, *point)
            } else {
                w.point_signaled(*id, *point)
            };
            if done {
                first.get_or_insert(i as u32);
            } else {
                all = false;
            }
        }
        if (wait_all && all) || (!wait_all && first.is_some()) {
            return Ok(first.unwrap_or(0));
        }
        let remaining = timeout_nsec.saturating_sub(monotonic_ns());
        if remaining <= 0 {
            return Err(Errno::TIME);
        }
        // Kernel sync_files signal without telling the mock: look again at
        // least every 10 ms.
        let slice = Duration::from_nanos(remaining.min(10_000_000) as u64);
        w = CHANGED
            .wait_timeout(w, slice)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
}
