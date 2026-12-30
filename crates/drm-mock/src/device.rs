// HyperWM (mock-drm): the simulated
// device behind hyperwm-drm's device hook (crates/drm/src/hook.rs). Each open
// file is one end of a SOCK_SEQPACKET pair: hyperwm-drm routes the ioctls,
// mmaps and device lookups of that fd here, and DRM events are written to the
// other end, one whole event per message.

//! The simulated device and its open files.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::c_void;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, IntoRawFd, OwnedFd};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use hyperwm_drm::*;
use rustix::io::Errno;
use rustix::ioctl::Opcode;

use crate::config::MockDrmConfig;
use crate::inner::{File, Inner, pset};
use crate::ioctl::permission;
use crate::state::{MockCommitRecord, MockNode, MockState};
use crate::sync;
use crate::user::{
    arg_mut, file_key, peer_closed, read_array, seqpacket_pair, set_nonblocking, socket_key,
};

/// The kernel side of one simulated DRM device. `Send + Sync`: the backend's
/// commit thread commits from a second thread.
pub struct MockDrm {
    inner: Mutex<Inner>,
    this: Weak<MockDrm>,
}

impl std::fmt::Debug for MockDrm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let inner = self.lock();
        f.debug_struct("MockDrm")
            .field("driver", &inner.config.driver)
            .field("primary_minor", &inner.config.primary_minor)
            .field("open_files", &inner.files.len())
            .finish()
    }
}

impl MockDrm {
    /// A device as `config` describes it: every CRTC off, the connectors as
    /// configured (connected ones probed), no open files.
    pub fn new(config: MockDrmConfig) -> Arc<MockDrm> {
        Arc::new_cyclic(|this| MockDrm {
            inner: Mutex::new(Inner::new(config)),
            this: this.clone(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The configuration the device was made from.
    pub fn config(&self) -> MockDrmConfig {
        self.lock().config.clone()
    }

    /// A new open file on `node`.
    fn open_file(&self, node: MockNode, nonblock: bool) -> io::Result<(OwnedFd, u64)> {
        let (client, peer) = seqpacket_pair()?;
        if nonblock {
            set_nonblocking(&client)?;
        }
        let key = file_key(client.as_fd())?;
        let hook: Arc<dyn DrmDeviceHook> = self
            .this
            .upgrade()
            .ok_or_else(|| io::Error::from_raw_os_error(Errno::NODEV.raw_os_error()))?;
        let registration = drm_hook_register(client.as_fd(), &hook)?;
        let mut inner = self.lock();
        inner.reap();
        let id = inner.next_file;
        inner.next_file += 1;
        let mut file = File {
            id,
            key,
            peer,
            registration: Some(registration),
            node,
            was_master: false,
            magic: 0,
            authenticated: matches!(node, MockNode::Lease(_)),
            atomic: false,
            universal_planes: false,
            aspect_ratio: false,
            cursor_hotspot: false,
            writeback: false,
            stereo: false,
            gem: BTreeMap::new(),
            syncobjs: BTreeMap::new(),
            backlog: VecDeque::new(),
        };
        // The first opener of the primary node becomes master while there is none.
        if node == MockNode::Primary && inner.master.is_none() {
            inner.master = Some(id);
            file.was_master = true;
            file.authenticated = true;
        }
        inner.files.push(file);
        Ok((client, id))
    }

    /// Opens the primary node (one open file; the first open file becomes
    /// DRM master while no other file is master, as the kernel does).
    pub fn open_primary(self: &Arc<Self>) -> io::Result<OwnedFd> {
        Ok(self.open_file(MockNode::Primary, false)?.0)
    }

    /// Opens the render node (`ENODEV` when the config has none).
    pub fn open_render(self: &Arc<Self>) -> io::Result<OwnedFd> {
        if self.lock().config.render_minor.is_none() {
            return Err(io::Error::from_raw_os_error(Errno::NODEV.raw_os_error()));
        }
        Ok(self.open_file(MockNode::Render, false)?.0)
    }

    /// `makedev(226, primary_minor)`.
    pub fn primary_rdev(&self) -> u64 {
        rustix::fs::makedev(DRM_MAJOR, self.lock().config.primary_minor)
    }

    /// `makedev(226, render_minor)`.
    pub fn render_rdev(&self) -> Option<u64> {
        self.lock()
            .config
            .render_minor
            .map(|m| rustix::fs::makedev(DRM_MAJOR, m))
    }

    /// The sysfs and `/dev/dri` roots its fds report (set by [`crate::fixture::MockFixture::add_drm_device`]).
    pub fn set_roots(&self, roots: DrmRoots) {
        self.lock().roots = roots;
    }

    /// The roots its fds report.
    pub fn roots(&self) -> DrmRoots {
        self.lock().roots.clone()
    }

    /// Plugs a monitor into connector `index` (status, EDID blob, modes);
    /// the caller injects the hotplug uevent through the fixture. The modes
    /// show up in the next probing `GETCONNECTOR`, as after a real hotplug.
    pub fn connect(&self, index: usize, edid: Option<Vec<u8>>, modes: Vec<DrmModeModeInfo>) {
        let mut inner = self.lock();
        let edid_prop = inner.p.edid;
        let blob = match edid {
            Some(data) => inner.add_blob(data, None),
            None => 0,
        };
        let connector = &mut inner.connectors[index];
        connector.connected = true;
        connector.hw_modes = modes;
        pset(&mut connector.props, edid_prop, blob as u64);
        inner.collect_garbage();
    }

    /// Unplugs connector `index`.
    pub fn disconnect(&self, index: usize) {
        let mut inner = self.lock();
        let edid_prop = inner.p.edid;
        let connector = &mut inner.connectors[index];
        connector.connected = false;
        connector.hw_modes.clear();
        pset(&mut connector.props, edid_prop, 0);
        inner.collect_garbage();
    }

    /// Sets property `name` of a CRTC, plane or connector the way the
    /// hardware or driver would (`link-status` going bad, `vrr_capable`
    /// changing), bypassing every userspace check. Returns false when the
    /// object has no such property.
    pub fn set_property(&self, object_id: u32, name: &str, value: u64) -> bool {
        let mut inner = self.lock();
        let Some(obj) = inner.object(object_id) else {
            return false;
        };
        let Some(prop) = inner.obj_props(obj).and_then(|props| {
            props
                .iter()
                .map(|(p, _)| *p)
                .find(|p| inner.prop_name(*p) == name)
        }) else {
            return false;
        };
        let props = match obj {
            crate::inner::Obj::Crtc(i) => &mut inner.crtcs[i].props,
            crate::inner::Obj::Plane(i) => &mut inner.planes[i].props,
            crate::inner::Obj::Connector(i) => &mut inner.connectors[i].props,
            _ => return false,
        };
        pset(props, prop, value)
    }

    /// The current value of property `name` of an object.
    pub fn property(&self, object_id: u32, name: &str) -> Option<u64> {
        let inner = self.lock();
        let obj = inner.object(object_id)?;
        let props = inner.obj_props(obj)?;
        props
            .iter()
            .find(|(p, _)| inner.prop_name(*p) == name)
            .map(|(_, v)| *v)
    }

    /// The id of property `name` on an object.
    pub fn property_id(&self, object_id: u32, name: &str) -> Option<u32> {
        let inner = self.lock();
        let obj = inner.object(object_id)?;
        let props = inner.obj_props(obj)?;
        props
            .iter()
            .map(|(p, _)| *p)
            .find(|p| inner.prop_name(*p) == name)
    }

    /// Delivers every pending page-flip and vblank event now (one vblank on
    /// every active CRTC); returns how many events were queued.
    pub fn complete_page_flips(&self) -> usize {
        sync::refresh();
        self.lock().complete_page_flips()
    }

    /// Makes the next `count` commits (atomic, legacy modeset or page flip)
    /// fail with `errno` before they are validated. Atomic `TEST_ONLY`
    /// commits are not counted (see [`MockDrm::fail_next_test_commits`]).
    pub fn fail_next_commits(&self, count: usize, errno: Errno) {
        self.lock().fail_commits = (count, errno);
    }

    /// Makes the next `count` atomic `TEST_ONLY` commits fail with `errno`.
    pub fn fail_next_test_commits(&self, count: usize, errno: Errno) {
        self.lock().fail_tests = (count, errno);
    }

    /// Drops or restores master for every open file (a VT switch as libseat
    /// performs it), so that commits fail with `EACCES` while dropped.
    pub fn set_master_revoked(&self, revoked: bool) {
        let mut inner = self.lock();
        inner.reap();
        if revoked {
            if !inner.master_revoked {
                inner.revoked_master = inner.master.take();
                inner.master_revoked = true;
            }
        } else if inner.master_revoked {
            if inner.master.is_none() {
                inner.master = inner.revoked_master;
            }
            inner.revoked_master = None;
            inner.master_revoked = false;
        }
    }

    /// The current device state.
    pub fn snapshot(&self) -> MockState {
        let mut inner = self.lock();
        inner.reap();
        inner.snapshot()
    }

    /// Every commit request so far, in order.
    pub fn commits(&self) -> Vec<MockCommitRecord> {
        self.lock().commits.clone()
    }

    /// Forgets the recorded commits.
    pub fn clear_commits(&self) {
        self.lock().commits.clear();
    }

    /// The bytes behind framebuffer `fb_id` (dumb buffers and imported
    /// memfd-backed buffers), plane 0.
    pub fn read_fb(&self, fb_id: u32) -> Option<Vec<u8>> {
        self.lock().read_fb(fb_id)
    }

    /// The refresh rate of the mode on CRTC `index` in mHz (0 when off).
    pub fn crtc_refresh_mhz(&self, index: usize) -> u32 {
        self.lock().crtc_refresh_mhz(index)
    }

    fn file_of(inner: &mut Inner, fd: BorrowedFd<'_>) -> Result<usize, Errno> {
        let key = socket_key(fd).ok_or(Errno::BADF)?;
        inner.reap();
        inner.file_index_by_key(key).ok_or(Errno::BADF)
    }

    /// `DRM_IOCTL_MODE_CREATE_LEASE`: validates under the lock, then opens
    /// the lessee's file.
    unsafe fn create_lease(
        &self,
        mut inner: MutexGuard<'_, Inner>,
        fi: usize,
        arg: *mut c_void,
    ) -> Result<(), Errno> {
        // SAFETY: the hook contract: `arg` is a `DrmModeCreateLease` whose
        // object array holds `object_count` ids.
        let req: &mut DrmModeCreateLease = unsafe { arg_mut(arg)? };
        let objects = unsafe { read_array::<u32>(req.object_ids, req.object_count as usize)? };
        let lessee = inner.create_lease(fi, &objects, req.flags)?;
        drop(inner);
        let nonblock = req.flags & rustix::fs::OFlags::NONBLOCK.bits() != 0;
        let (fd, file_id) = match self.open_file(MockNode::Lease(lessee), nonblock) {
            Ok(v) => v,
            Err(e) => {
                self.lock().leases.remove(&lessee);
                return Err(Errno::from_io_error(&e).unwrap_or(Errno::NOMEM));
            }
        };
        if let Some(lease) = self.lock().leases.get_mut(&lessee) {
            lease.file = Some(file_id);
        }
        req.lessee_id = lessee;
        req.fd = fd.into_raw_fd() as u32;
        Ok(())
    }

    /// `DRM_IOCTL_SYNCOBJ_WAIT` / `TIMELINE_WAIT`, waiting without the lock.
    unsafe fn syncobj_wait(
        &self,
        inner: MutexGuard<'_, Inner>,
        fi: usize,
        request: Opcode,
        arg: *mut c_void,
    ) -> Result<(), Errno> {
        let caps = inner.config.caps.clone();
        if !caps.syncobj || (request == DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT && !caps.syncobj_timeline) {
            return Err(Errno::OPNOTSUPP);
        }
        if request == DRM_IOCTL_SYNCOBJ_WAIT {
            // SAFETY: the hook contract.
            let req: &mut DrmSyncobjWait = unsafe { arg_mut(arg)? };
            if req.count_handles == 0 || req.pad != 0 {
                return Err(Errno::INVAL);
            }
            let handles = unsafe { read_array::<u32>(req.handles, req.count_handles as usize)? };
            let ids = inner.syncobj_ids(fi, &handles)?;
            drop(inner);
            let points = vec![0u64; ids.len()];
            req.first_signaled = sync::syncobj_wait(&ids, &points, req.timeout_nsec, req.flags)?;
        } else {
            // SAFETY: the hook contract.
            let req: &mut DrmSyncobjTimelineWait = unsafe { arg_mut(arg)? };
            if req.count_handles == 0 || req.pad != 0 {
                return Err(Errno::INVAL);
            }
            let n = req.count_handles as usize;
            let handles = unsafe { read_array::<u32>(req.handles, n)? };
            let points = unsafe { read_array::<u64>(req.points, n)? };
            let ids = inner.syncobj_ids(fi, &handles)?;
            drop(inner);
            req.first_signaled = sync::syncobj_wait(&ids, &points, req.timeout_nsec, req.flags)?;
        }
        Ok(())
    }
}

impl DrmDeviceHook for MockDrm {
    unsafe fn ioctl(
        &self,
        fd: BorrowedFd<'_>,
        request: Opcode,
        arg: *mut c_void,
    ) -> Result<(), Errno> {
        let perm = permission(request).ok_or(Errno::INVAL)?;
        sync::refresh();
        let mut inner = self.lock();
        let fi = MockDrm::file_of(&mut inner, fd)?;
        inner.permit(fi, perm)?;
        // SAFETY (all branches): forwarded from the caller's contract.
        unsafe {
            match request {
                DRM_IOCTL_MODE_CREATE_LEASE => self.create_lease(inner, fi, arg),
                DRM_IOCTL_SYNCOBJ_WAIT | DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT => {
                    self.syncobj_wait(inner, fi, request, arg)
                }
                _ => inner.ioctl(fi, request, arg),
            }
        }
    }

    fn rdev(&self, fd: BorrowedFd<'_>) -> u64 {
        let mut inner = self.lock();
        let node = MockDrm::file_of(&mut inner, fd)
            .map(|fi| inner.files[fi].node)
            .unwrap_or_default();
        let minor = match (node, inner.config.render_minor) {
            (MockNode::Render, Some(m)) => m,
            _ => inner.config.primary_minor,
        };
        rustix::fs::makedev(DRM_MAJOR, minor)
    }

    fn roots(&self) -> DrmRoots {
        self.lock().roots.clone()
    }

    fn mmap_target(
        &self,
        fd: BorrowedFd<'_>,
        offset: u64,
        len: usize,
    ) -> Result<(OwnedFd, u64), Errno> {
        let mut inner = self.lock();
        let fi = MockDrm::file_of(&mut inner, fd)?;
        inner.mmap_target(fi, offset, len)
    }

    fn is_open(&self, fd: BorrowedFd<'_>) -> bool {
        let Some(key) = socket_key(fd) else {
            return false;
        };
        let mut inner = self.lock();
        let Some(fi) = inner.file_index_by_key(key) else {
            return false;
        };
        if peer_closed(inner.files[fi].peer.as_fd()) {
            let id = inner.files[fi].id;
            inner.close_file(id);
            return false;
        }
        true
    }
}
