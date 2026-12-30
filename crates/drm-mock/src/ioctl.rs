// HyperWM (mock-drm): the DRM ioctls of
// include/uapi/drm/drm.h and drm_mode.h served for one open file of a mock
// device, with the permission rules the uapi documents (render nodes, DRM
// master, authentication) and the "report the count, copy what fits"
// conventions of the query ioctls. No kernel code is translated.

//! Ioctl handlers of the mock device.

use std::ffi::c_void;

use hyperwm_drm::*;
use rustix::io::Errno;
use rustix::ioctl::Opcode;

use crate::commit::CommitOpts;
use crate::config::MockPlaneType;
use crate::inner::{Fb, File, Inner, LegacyCursor, Obj, SeqRequest, pget, pset};
use crate::state::{MockCommitKind, MockCommitRecord, MockPropValue};
use crate::sync;
use crate::user::{arg_mut, read_array, write_array, write_up_to};

/// What an ioctl requires of the open file, after the kernel's ioctl table.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Perm {
    pub render_allow: bool,
    pub master: bool,
    pub auth: bool,
}

/// The permissions of a DRM ioctl; `None` for requests the mock does not know.
pub(crate) fn permission(request: Opcode) -> Option<Perm> {
    let render = Perm {
        render_allow: true,
        ..Perm::default()
    };
    let open = Perm::default();
    let master = Perm {
        master: true,
        ..Perm::default()
    };
    let prime = Perm {
        render_allow: true,
        auth: true,
        master: false,
    };
    Some(match request {
        DRM_IOCTL_VERSION | DRM_IOCTL_GET_CAP | DRM_IOCTL_GEM_CLOSE => render,
        DRM_IOCTL_PRIME_HANDLE_TO_FD | DRM_IOCTL_PRIME_FD_TO_HANDLE => prime,
        DRM_IOCTL_SYNCOBJ_CREATE
        | DRM_IOCTL_SYNCOBJ_DESTROY
        | DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD
        | DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE
        | DRM_IOCTL_SYNCOBJ_WAIT
        | DRM_IOCTL_SYNCOBJ_RESET
        | DRM_IOCTL_SYNCOBJ_SIGNAL
        | DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT
        | DRM_IOCTL_SYNCOBJ_QUERY
        | DRM_IOCTL_SYNCOBJ_TRANSFER
        | DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL
        | DRM_IOCTL_SYNCOBJ_EVENTFD => render,
        DRM_IOCTL_GET_MAGIC
        | DRM_IOCTL_SET_CLIENT_CAP
        | DRM_IOCTL_SET_MASTER
        | DRM_IOCTL_DROP_MASTER
        | DRM_IOCTL_CRTC_GET_SEQUENCE
        | DRM_IOCTL_CRTC_QUEUE_SEQUENCE
        | DRM_IOCTL_WAIT_VBLANK
        | DRM_IOCTL_MODE_GETRESOURCES
        | DRM_IOCTL_MODE_GETCRTC
        | DRM_IOCTL_MODE_GETENCODER
        | DRM_IOCTL_MODE_GETCONNECTOR
        | DRM_IOCTL_MODE_GETPROPERTY
        | DRM_IOCTL_MODE_GETPROPBLOB
        | DRM_IOCTL_MODE_GETPLANERESOURCES
        | DRM_IOCTL_MODE_GETPLANE
        | DRM_IOCTL_MODE_OBJ_GETPROPERTIES
        | DRM_IOCTL_MODE_GETGAMMA
        | DRM_IOCTL_MODE_GETFB
        | DRM_IOCTL_MODE_GETFB2
        | DRM_IOCTL_MODE_ADDFB
        | DRM_IOCTL_MODE_ADDFB2
        | DRM_IOCTL_MODE_RMFB
        | DRM_IOCTL_MODE_CLOSEFB
        | DRM_IOCTL_MODE_CREATE_DUMB
        | DRM_IOCTL_MODE_MAP_DUMB
        | DRM_IOCTL_MODE_DESTROY_DUMB
        | DRM_IOCTL_MODE_CREATEPROPBLOB
        | DRM_IOCTL_MODE_DESTROYPROPBLOB
        | DRM_IOCTL_MODE_GET_LEASE => open,
        DRM_IOCTL_AUTH_MAGIC
        | DRM_IOCTL_MODE_SETCRTC
        | DRM_IOCTL_MODE_CURSOR
        | DRM_IOCTL_MODE_CURSOR2
        | DRM_IOCTL_MODE_SETGAMMA
        | DRM_IOCTL_MODE_SETPROPERTY
        | DRM_IOCTL_MODE_OBJ_SETPROPERTY
        | DRM_IOCTL_MODE_PAGE_FLIP
        | DRM_IOCTL_MODE_SETPLANE
        | DRM_IOCTL_MODE_ATOMIC
        | DRM_IOCTL_MODE_CREATE_LEASE
        | DRM_IOCTL_MODE_LIST_LESSEES
        | DRM_IOCTL_MODE_REVOKE_LEASE => master,
        _ => return None,
    })
}

/// Copies a string field of `struct drm_version`: at most `*len` bytes, then
/// `*len` becomes the full length.
///
/// # Safety
///
/// `ptr` must be writable for `*len` bytes (or null with `*len == 0`).
unsafe fn copy_field(ptr: *mut u8, len: &mut usize, value: &str) -> Result<(), Errno> {
    let n = (*len).min(value.len());
    if n > 0 {
        if ptr.is_null() {
            return Err(Errno::FAULT);
        }
        // SAFETY: the caller guarantees `*len >= n` writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(value.as_ptr(), ptr, n) };
    }
    *len = value.len();
    Ok(())
}

impl Inner {
    /// Checks an ioctl's permissions for the file.
    pub fn permit(&self, file_index: usize, perm: Perm) -> Result<(), Errno> {
        let file = &self.files[file_index];
        if file.is_render() && !perm.render_allow {
            return Err(Errno::ACCESS);
        }
        if perm.master && !self.is_master(file) {
            return Err(Errno::ACCESS);
        }
        if perm.auth
            && !file.is_render()
            && !(file.authenticated || self.is_master(file) || file.lessee().is_some())
        {
            return Err(Errno::ACCESS);
        }
        Ok(())
    }

    /// The injected failure for the next commit, if any.
    fn take_failure(&mut self, test_only: bool) -> Option<Errno> {
        let slot = if test_only {
            &mut self.fail_tests
        } else {
            &mut self.fail_commits
        };
        if slot.0 > 0 {
            slot.0 -= 1;
            Some(slot.1)
        } else {
            None
        }
    }

    fn record(
        &mut self,
        mut record: MockCommitRecord,
        result: Result<(), Errno>,
    ) -> Result<(), Errno> {
        record.error = result.err();
        self.commits.push(record);
        result
    }

    /// Serves one ioctl (everything but leases' file creation and syncobj
    /// waits, which the device handles without holding its lock).
    ///
    /// # Safety
    ///
    /// The hook contract: `arg` points to the request's structure and its
    /// user pointers are valid.
    pub unsafe fn ioctl(
        &mut self,
        fi: usize,
        request: Opcode,
        arg: *mut c_void,
    ) -> Result<(), Errno> {
        // SAFETY (all `arg_mut` and user pointer accesses below): forwarded
        // from the caller's contract.
        unsafe {
            match request {
                DRM_IOCTL_VERSION => self.version(arg_mut(arg)?),
                DRM_IOCTL_GET_CAP => self.get_cap(arg_mut(arg)?),
                DRM_IOCTL_SET_CLIENT_CAP => self.set_client_cap(fi, arg_mut(arg)?),
                DRM_IOCTL_SET_MASTER => self.set_master(fi),
                DRM_IOCTL_DROP_MASTER => self.drop_master(fi),
                DRM_IOCTL_GET_MAGIC => {
                    let auth: &mut DrmAuth = arg_mut(arg)?;
                    if self.files[fi].magic == 0 {
                        self.files[fi].magic = self.next_magic;
                        self.next_magic += 1;
                    }
                    auth.magic = self.files[fi].magic;
                    Ok(())
                }
                DRM_IOCTL_AUTH_MAGIC => {
                    let auth: &mut DrmAuth = arg_mut(arg)?;
                    let magic = auth.magic;
                    match self
                        .files
                        .iter_mut()
                        .find(|f| magic != 0 && f.magic == magic)
                    {
                        Some(f) => {
                            f.authenticated = true;
                            Ok(())
                        }
                        None => Err(Errno::INVAL),
                    }
                }
                DRM_IOCTL_MODE_GETRESOURCES => self.get_resources(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_GETCRTC => self.get_crtc(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_GETENCODER => self.get_encoder(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_GETCONNECTOR => self.get_connector(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_GETPROPERTY => self.get_property(arg_mut(arg)?),
                DRM_IOCTL_MODE_GETPROPBLOB => {
                    let req: &mut DrmModeGetBlob = arg_mut(arg)?;
                    let blob = self.blobs.get(&req.blob_id).ok_or(Errno::NOENT)?;
                    if req.length as usize == blob.data.len() {
                        write_array(req.data, &blob.data)?;
                    }
                    req.length = blob.data.len() as u32;
                    Ok(())
                }
                DRM_IOCTL_MODE_CREATEPROPBLOB => {
                    let req: &mut DrmModeCreateBlob = arg_mut(arg)?;
                    if req.length == 0 {
                        return Err(Errno::INVAL);
                    }
                    let data = read_array::<u8>(req.data, req.length as usize)?;
                    let owner = self.files[fi].id;
                    req.blob_id = self.add_blob(data, Some(owner));
                    if let Some(b) = self.blobs.get_mut(&req.blob_id) {
                        b.removable = false;
                    }
                    Ok(())
                }
                DRM_IOCTL_MODE_DESTROYPROPBLOB => {
                    let req: &mut DrmModeDestroyBlob = arg_mut(arg)?;
                    let owner = self.files[fi].id;
                    let blob = self.blobs.get_mut(&req.blob_id).ok_or(Errno::NOENT)?;
                    if blob.owner != Some(owner) {
                        return Err(Errno::PERM);
                    }
                    blob.owner = None;
                    blob.removable = true;
                    self.collect_garbage();
                    Ok(())
                }
                DRM_IOCTL_MODE_GETPLANERESOURCES => self.get_plane_resources(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_GETPLANE => self.get_plane(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_OBJ_GETPROPERTIES => self.obj_get_properties(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_OBJ_SETPROPERTY => {
                    let req: &mut DrmModeObjSetProperty = arg_mut(arg)?;
                    let (obj, ty, prop, value) = (req.obj_id, req.obj_type, req.prop_id, req.value);
                    self.set_property(fi, obj, ty, prop, value)
                }
                DRM_IOCTL_MODE_SETPROPERTY => {
                    let req: &mut DrmModeConnectorSetProperty = arg_mut(arg)?;
                    let (obj, prop, value) = (req.connector_id, req.prop_id, req.value);
                    self.set_property(fi, obj, DRM_MODE_OBJECT_CONNECTOR, prop, value)
                }
                DRM_IOCTL_MODE_ADDFB => self.add_fb_legacy(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_ADDFB2 => {
                    let req: &mut DrmModeFbCmd2 = arg_mut(arg)?;
                    req.fb_id = self.add_fb(fi, req)?;
                    Ok(())
                }
                DRM_IOCTL_MODE_RMFB => {
                    let id: &mut u32 = arg_mut(arg)?;
                    self.rm_fb(fi, *id, true)
                }
                DRM_IOCTL_MODE_CLOSEFB => {
                    let req: &mut DrmModeClosefb = arg_mut(arg)?;
                    if req.pad != 0 {
                        return Err(Errno::INVAL);
                    }
                    self.rm_fb(fi, req.fb_id, false)
                }
                DRM_IOCTL_MODE_GETFB => self.get_fb(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_GETFB2 => self.get_fb2(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_SETCRTC => self.setcrtc(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_PAGE_FLIP => self.page_flip(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_SETPLANE => {
                    let req: &mut DrmModeSetPlane = arg_mut(arg)?;
                    let record = MockCommitRecord {
                        kind: MockCommitKind::SetPlane,
                        file: self.files[fi].id,
                        plane_id: req.plane_id,
                        crtc_id: req.crtc_id,
                        fb_id: req.fb_id,
                        flags: req.flags,
                        x: req.crtc_x,
                        y: req.crtc_y,
                        width: req.crtc_w,
                        height: req.crtc_h,
                        ..Default::default()
                    };
                    let result = self.legacy_setplane(fi, req);
                    self.record(record, result)
                }
                DRM_IOCTL_MODE_CURSOR => {
                    let req: &mut DrmModeCursor = arg_mut(arg)?;
                    let req2 = DrmModeCursor2 {
                        flags: req.flags,
                        crtc_id: req.crtc_id,
                        x: req.x,
                        y: req.y,
                        width: req.width,
                        height: req.height,
                        handle: req.handle,
                        hot_x: 0,
                        hot_y: 0,
                    };
                    self.cursor(fi, &req2)
                }
                DRM_IOCTL_MODE_CURSOR2 => {
                    let req: &mut DrmModeCursor2 = arg_mut(arg)?;
                    let copy = *req;
                    self.cursor(fi, &copy)
                }
                DRM_IOCTL_MODE_SETGAMMA => {
                    let req: &mut DrmModeCrtcLut = arg_mut(arg)?;
                    let n = req.gamma_size as usize;
                    let ramps = [
                        read_array::<u16>(req.red, n)?,
                        read_array::<u16>(req.green, n)?,
                        read_array::<u16>(req.blue, n)?,
                    ];
                    let record = MockCommitRecord {
                        kind: MockCommitKind::SetGamma,
                        file: self.files[fi].id,
                        crtc_id: req.crtc_id,
                        ..Default::default()
                    };
                    let result = self.legacy_set_gamma(fi, req.crtc_id, ramps);
                    self.record(record, result)
                }
                DRM_IOCTL_MODE_GETGAMMA => {
                    let req: &mut DrmModeCrtcLut = arg_mut(arg)?;
                    let ci = self.crtc_index(req.crtc_id).ok_or(Errno::NOENT)?;
                    if !self.holds(&self.files[fi], Obj::Crtc(ci)) {
                        return Err(Errno::NOENT);
                    }
                    if req.gamma_size != self.config.gamma_size || req.gamma_size == 0 {
                        return Err(Errno::INVAL);
                    }
                    let ramps = &self.crtcs[ci].legacy_gamma;
                    write_array(req.red, &ramps[0])?;
                    write_array(req.green, &ramps[1])?;
                    write_array(req.blue, &ramps[2])?;
                    Ok(())
                }
                DRM_IOCTL_MODE_ATOMIC => self.atomic(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_CREATE_DUMB => self.create_dumb(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_MAP_DUMB => self.map_dumb(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_DESTROY_DUMB => {
                    let req: &mut DrmModeDestroyDumb = arg_mut(arg)?;
                    self.gem_close(fi, req.handle)
                }
                DRM_IOCTL_GEM_CLOSE => {
                    let req: &mut DrmGemClose = arg_mut(arg)?;
                    self.gem_close(fi, req.handle)
                }
                DRM_IOCTL_PRIME_HANDLE_TO_FD => self.prime_handle_to_fd(fi, arg_mut(arg)?),
                DRM_IOCTL_PRIME_FD_TO_HANDLE => self.prime_fd_to_handle(fi, arg_mut(arg)?),
                DRM_IOCTL_CRTC_GET_SEQUENCE => {
                    let req: &mut DrmCrtcGetSequence = arg_mut(arg)?;
                    let ci = self.crtc_index(req.crtc_id).ok_or(Errno::NOENT)?;
                    if !self.holds(&self.files[fi], Obj::Crtc(ci)) {
                        return Err(Errno::NOENT);
                    }
                    let crtc = &self.crtcs[ci];
                    req.active = u32::from(pget(&crtc.props, self.p.active) == Some(1));
                    req.sequence = crtc.seq;
                    req.sequence_ns = crtc.last_vblank_ns;
                    Ok(())
                }
                DRM_IOCTL_CRTC_QUEUE_SEQUENCE => self.queue_sequence(fi, arg_mut(arg)?),
                DRM_IOCTL_WAIT_VBLANK => self.wait_vblank(fi, arg_mut(arg)?),
                DRM_IOCTL_MODE_LIST_LESSEES => {
                    let req: &mut DrmModeListLessees = arg_mut(arg)?;
                    if req.pad != 0 {
                        return Err(Errno::INVAL);
                    }
                    let list = self.list_lessees(fi);
                    write_up_to(req.lessees_ptr, req.count_lessees, &list)?;
                    req.count_lessees = list.len() as u32;
                    Ok(())
                }
                DRM_IOCTL_MODE_GET_LEASE => {
                    let req: &mut DrmModeGetLease = arg_mut(arg)?;
                    if req.pad != 0 {
                        return Err(Errno::INVAL);
                    }
                    let list = self.get_lease(fi);
                    write_up_to(req.objects_ptr, req.count_objects, &list)?;
                    req.count_objects = list.len() as u32;
                    Ok(())
                }
                DRM_IOCTL_MODE_REVOKE_LEASE => {
                    let req: &mut DrmModeRevokeLease = arg_mut(arg)?;
                    self.revoke_lease(fi, req.lessee_id)
                }
                _ => self.syncobj_ioctl(fi, request, arg),
            }
        }
    }

    fn version(&self, v: &mut DrmVersion) -> Result<(), Errno> {
        let c = &self.config;
        v.version_major = c.driver_version.0;
        v.version_minor = c.driver_version.1;
        v.version_patchlevel = c.driver_version.2;
        // SAFETY: the version structure's buffers are valid for their lengths
        // (ioctl contract).
        unsafe {
            copy_field(v.name, &mut v.name_len, &c.driver)?;
            copy_field(v.date, &mut v.date_len, &c.driver_date)?;
            copy_field(v.desc, &mut v.desc_len, &c.driver_desc)?;
        }
        Ok(())
    }

    fn get_cap(&self, cap: &mut DrmGetCap) -> Result<(), Errno> {
        let c = &self.config.caps;
        cap.value = match cap.capability {
            DRM_CAP_DUMB_BUFFER => u64::from(c.dumb_buffer),
            DRM_CAP_VBLANK_HIGH_CRTC => 1,
            DRM_CAP_DUMB_PREFERRED_DEPTH => c.dumb_preferred_depth,
            DRM_CAP_DUMB_PREFER_SHADOW => u64::from(c.dumb_prefer_shadow),
            DRM_CAP_PRIME => {
                (if c.prime_import {
                    DRM_PRIME_CAP_IMPORT
                } else {
                    0
                }) | (if c.prime_export {
                    DRM_PRIME_CAP_EXPORT
                } else {
                    0
                })
            }
            DRM_CAP_TIMESTAMP_MONOTONIC => u64::from(c.timestamp_monotonic),
            DRM_CAP_ASYNC_PAGE_FLIP => u64::from(c.async_page_flip),
            DRM_CAP_CURSOR_WIDTH => c.cursor_width,
            DRM_CAP_CURSOR_HEIGHT => c.cursor_height,
            DRM_CAP_ADDFB2_MODIFIERS => u64::from(c.addfb2_modifiers),
            DRM_CAP_PAGE_FLIP_TARGET => u64::from(c.page_flip_target),
            DRM_CAP_CRTC_IN_VBLANK_EVENT => u64::from(c.crtc_in_vblank_event),
            DRM_CAP_SYNCOBJ => u64::from(c.syncobj),
            DRM_CAP_SYNCOBJ_TIMELINE => u64::from(c.syncobj_timeline),
            DRM_CAP_ATOMIC_ASYNC_PAGE_FLIP => u64::from(c.atomic && c.atomic_async_page_flip),
            _ => return Err(Errno::INVAL),
        };
        Ok(())
    }

    fn set_client_cap(&mut self, fi: usize, cap: &mut DrmSetClientCap) -> Result<(), Errno> {
        let caps = self.config.caps.clone();
        let file = &mut self.files[fi];
        let value = cap.value;
        match cap.capability {
            DRM_CLIENT_CAP_STEREO_3D => {
                if value > 1 {
                    return Err(Errno::INVAL);
                }
                file.stereo = value == 1;
            }
            DRM_CLIENT_CAP_UNIVERSAL_PLANES => {
                if !caps.universal_planes {
                    return Err(Errno::OPNOTSUPP);
                }
                if value > 1 {
                    return Err(Errno::INVAL);
                }
                file.universal_planes = value == 1;
            }
            DRM_CLIENT_CAP_ATOMIC => {
                if !caps.atomic {
                    return Err(Errno::OPNOTSUPP);
                }
                if value > 2 {
                    return Err(Errno::INVAL);
                }
                file.atomic = value != 0;
                file.universal_planes |= value != 0;
                file.aspect_ratio |= value != 0;
            }
            DRM_CLIENT_CAP_ASPECT_RATIO => {
                if value > 1 {
                    return Err(Errno::INVAL);
                }
                file.aspect_ratio = value == 1;
            }
            DRM_CLIENT_CAP_WRITEBACK_CONNECTORS => {
                if !file.atomic || value > 1 {
                    return Err(Errno::INVAL);
                }
                file.writeback = value == 1;
            }
            DRM_CLIENT_CAP_CURSOR_PLANE_HOTSPOT => {
                if !caps.cursor_plane_hotspot {
                    return Err(Errno::OPNOTSUPP);
                }
                if !file.atomic || value > 1 {
                    return Err(Errno::INVAL);
                }
                file.cursor_hotspot = value == 1;
            }
            DRM_CLIENT_CAP_PLANE_COLOR_PIPELINE => return Err(Errno::OPNOTSUPP),
            _ => return Err(Errno::INVAL),
        }
        Ok(())
    }

    fn set_master(&mut self, fi: usize) -> Result<(), Errno> {
        let file = &self.files[fi];
        if file.lessee().is_some() {
            return Err(Errno::INVAL);
        }
        if self.master == Some(file.id) {
            return Ok(());
        }
        if self.master.is_some() {
            return Err(Errno::BUSY);
        }
        let id = file.id;
        self.master = Some(id);
        self.master_revoked = false;
        self.revoked_master = None;
        self.files[fi].was_master = true;
        Ok(())
    }

    fn drop_master(&mut self, fi: usize) -> Result<(), Errno> {
        let file = &self.files[fi];
        if file.lessee().is_some() || self.master != Some(file.id) {
            return Err(Errno::INVAL);
        }
        self.master = None;
        Ok(())
    }

    fn get_resources(&self, fi: usize, res: &mut DrmModeCardRes) -> Result<(), Errno> {
        let file = &self.files[fi];
        let fbs: Vec<u32> = self
            .fbs
            .iter()
            .filter(|(_, fb)| fb.owner == Some(file.id))
            .map(|(id, _)| *id)
            .collect();
        let crtcs: Vec<u32> = (0..self.crtcs.len())
            .filter(|i| self.holds(file, Obj::Crtc(*i)))
            .map(|i| self.crtcs[i].id)
            .collect();
        let connectors: Vec<u32> = (0..self.connectors.len())
            .filter(|i| self.holds(file, Obj::Connector(*i)))
            .map(|i| self.connectors[i].id)
            .collect();
        let encoders: Vec<u32> = self.encoders.iter().map(|e| e.id).collect();
        // SAFETY: the id buffers hold the counts the caller passed (ioctl contract).
        unsafe {
            write_up_to(res.fb_id_ptr, res.count_fbs, &fbs)?;
            write_up_to(res.crtc_id_ptr, res.count_crtcs, &crtcs)?;
            write_up_to(res.connector_id_ptr, res.count_connectors, &connectors)?;
            write_up_to(res.encoder_id_ptr, res.count_encoders, &encoders)?;
        }
        res.count_fbs = fbs.len() as u32;
        res.count_crtcs = crtcs.len() as u32;
        res.count_connectors = connectors.len() as u32;
        res.count_encoders = encoders.len() as u32;
        res.min_width = 0;
        res.min_height = 0;
        res.max_width = self.config.max_width;
        res.max_height = self.config.max_height;
        Ok(())
    }

    fn get_crtc(&self, fi: usize, req: &mut DrmModeCrtc) -> Result<(), Errno> {
        let ci = self.crtc_index(req.crtc_id).ok_or(Errno::NOENT)?;
        if !self.holds(&self.files[fi], Obj::Crtc(ci)) {
            return Err(Errno::NOENT);
        }
        let p = &self.p;
        let crtc = &self.crtcs[ci];
        req.gamma_size = self.config.gamma_size;
        match crtc.primary {
            Some(pi) => {
                let props = &self.planes[pi].props;
                let on_crtc = pget(props, p.crtc_id) == Some(crtc.id as u64);
                req.fb_id = if on_crtc {
                    pget(props, p.fb_id).unwrap_or(0) as u32
                } else {
                    0
                };
                req.x = (pget(props, p.src_x).unwrap_or(0) >> 16) as u32;
                req.y = (pget(props, p.src_y).unwrap_or(0) >> 16) as u32;
            }
            None => {
                req.fb_id = 0;
                req.x = 0;
                req.y = 0;
            }
        }
        match self.blob_mode(pget(&crtc.props, p.mode_id).unwrap_or(0)) {
            Some(mode) => {
                req.mode = mode;
                req.mode_valid = 1;
            }
            None => {
                req.mode = DrmModeModeInfo::default();
                req.mode_valid = 0;
            }
        }
        Ok(())
    }

    fn get_encoder(&self, fi: usize, req: &mut DrmModeGetEncoder) -> Result<(), Errno> {
        let ei = match self.object(req.encoder_id) {
            Some(Obj::Encoder(i)) => i,
            _ => return Err(Errno::NOENT),
        };
        let file = &self.files[fi];
        let encoder = &self.encoders[ei];
        let crtc = self
            .connectors
            .iter()
            .find(|c| c.encoder == ei)
            .and_then(|c| pget(&c.props, self.p.crtc_id))
            .unwrap_or(0) as u32;
        let crtc_visible = self
            .crtc_index(crtc)
            .is_some_and(|ci| self.holds(file, Obj::Crtc(ci)));
        req.encoder_type = encoder.encoder_type;
        req.crtc_id = if crtc_visible { crtc } else { 0 };
        req.possible_crtcs = self.filter_crtcs(file, encoder.possible_crtcs);
        req.possible_clones = 0;
        Ok(())
    }

    /// The (property, value) pairs `file` sees on an object.
    fn visible_props(&self, file: &File, props: &[(u32, u64)]) -> Vec<(u32, u64)> {
        props
            .iter()
            .filter(|(id, _)| file.atomic || !self.props.get(id).is_some_and(|d| d.atomic))
            .copied()
            .collect()
    }

    fn get_connector(&mut self, fi: usize, req: &mut DrmModeGetConnector) -> Result<(), Errno> {
        let ci = match self.object(req.connector_id) {
            Some(Obj::Connector(i)) if self.holds(&self.files[fi], Obj::Connector(i)) => i,
            _ => return Err(Errno::NOENT),
        };
        if req.count_modes == 0 && self.is_master(&self.files[fi]) {
            // A forced probe: the modes the hardware offers now.
            let connector = &mut self.connectors[ci];
            connector.probed_modes = if connector.connected {
                connector.hw_modes.clone()
            } else {
                Vec::new()
            };
        }
        let file = &self.files[fi];
        let connector = &self.connectors[ci];
        let p = &self.p;
        let props = self.visible_props(file, &connector.props);
        let ids: Vec<u32> = props.iter().map(|(i, _)| *i).collect();
        let values: Vec<u64> = props.iter().map(|(_, v)| *v).collect();
        let encoders = [self.encoders[connector.encoder].id];
        let modes = &connector.probed_modes;
        // SAFETY: the buffers hold the counts the caller passed (ioctl contract).
        unsafe {
            if req.count_modes as usize >= modes.len() && !modes.is_empty() {
                write_array(req.modes_ptr, modes)?;
            }
            if req.count_encoders >= 1 {
                write_array(req.encoders_ptr, &encoders)?;
            }
            write_up_to(req.props_ptr, req.count_props, &ids)?;
            write_up_to(req.prop_values_ptr, req.count_props, &values)?;
        }
        let crtc = pget(&connector.props, p.crtc_id).unwrap_or(0);
        req.count_modes = modes.len() as u32;
        req.count_encoders = 1;
        req.count_props = ids.len() as u32;
        req.encoder_id = if crtc != 0 { encoders[0] } else { 0 };
        req.connector_type = connector.config.connector_type;
        req.connector_type_id = connector.type_id;
        req.connection = if connector.connected {
            DRM_MODE_CONNECTED
        } else {
            DRM_MODE_DISCONNECTED
        };
        req.mm_width = if connector.connected {
            connector.config.mm_width
        } else {
            0
        };
        req.mm_height = if connector.connected {
            connector.config.mm_height
        } else {
            0
        };
        req.subpixel = connector.config.subpixel;
        req.pad = 0;
        Ok(())
    }

    fn get_property(&self, req: &mut DrmModeGetProperty) -> Result<(), Errno> {
        let def = self.props.get(&req.prop_id).ok_or(Errno::NOENT)?;
        let values = def.values();
        let enums = def.enums();
        // SAFETY: the buffers hold the counts the caller passed (ioctl contract).
        unsafe {
            if req.count_values as usize >= values.len() && !values.is_empty() {
                write_array(req.values_ptr, &values)?;
            }
            if req.count_enum_blobs as usize >= enums.len() && !enums.is_empty() {
                write_array(req.enum_blob_ptr, &enums)?;
            }
        }
        req.flags = def.flags();
        req.name = [0; DRM_PROP_NAME_LEN];
        let len = def.name.len().min(DRM_PROP_NAME_LEN - 1);
        req.name[..len].copy_from_slice(&def.name.as_bytes()[..len]);
        req.count_values = values.len() as u32;
        req.count_enum_blobs = enums.len() as u32;
        Ok(())
    }

    /// Whether `file` sees plane `index` in `GETPLANERESOURCES`.
    fn plane_listed(&self, file: &File, index: usize) -> bool {
        let plane = &self.planes[index];
        if !self.holds(file, Obj::Plane(index)) {
            return false;
        }
        if plane.config.type_ != MockPlaneType::Overlay && !file.universal_planes {
            return false;
        }
        // Virtualized drivers hide cursor planes from atomic clients that
        // cannot place hotspots.
        !(plane.config.type_ == MockPlaneType::Cursor
            && self.config.caps.cursor_plane_hotspot
            && file.atomic
            && !file.cursor_hotspot)
    }

    fn get_plane_resources(&self, fi: usize, req: &mut DrmModeGetPlaneRes) -> Result<(), Errno> {
        let file = &self.files[fi];
        let ids: Vec<u32> = (0..self.planes.len())
            .filter(|i| self.plane_listed(file, *i))
            .map(|i| self.planes[i].id)
            .collect();
        // SAFETY: the buffer holds `count_planes` ids (ioctl contract).
        unsafe { write_up_to(req.plane_id_ptr, req.count_planes, &ids)? };
        req.count_planes = ids.len() as u32;
        Ok(())
    }

    fn get_plane(&self, fi: usize, req: &mut DrmModeGetPlane) -> Result<(), Errno> {
        let pi = match self.object(req.plane_id) {
            Some(Obj::Plane(i)) if self.holds(&self.files[fi], Obj::Plane(i)) => i,
            _ => return Err(Errno::NOENT),
        };
        let plane = &self.planes[pi];
        let formats: Vec<u32> = plane.config.formats.iter().map(|(f, _)| *f).collect();
        // SAFETY: the buffer holds `count_format_types` entries (ioctl contract).
        unsafe {
            if req.count_format_types as usize >= formats.len() && !formats.is_empty() {
                write_array(req.format_type_ptr, &formats)?;
            }
        }
        let fb = pget(&plane.props, self.p.fb_id).unwrap_or(0) as u32;
        let crtc = pget(&plane.props, self.p.crtc_id).unwrap_or(0) as u32;
        req.crtc_id = if fb != 0 { crtc } else { 0 };
        req.fb_id = fb;
        req.possible_crtcs = self.filter_crtcs(&self.files[fi], plane.config.possible_crtcs);
        req.gamma_size = 0;
        req.count_format_types = formats.len() as u32;
        Ok(())
    }

    fn obj_get_properties(
        &self,
        fi: usize,
        req: &mut DrmModeObjGetProperties,
    ) -> Result<(), Errno> {
        let file = &self.files[fi];
        let obj = self.object(req.obj_id).ok_or(Errno::NOENT)?;
        if req.obj_type != DRM_MODE_OBJECT_ANY && req.obj_type != obj.type_() {
            return Err(Errno::NOENT);
        }
        if !self.holds(file, obj) {
            return Err(Errno::NOENT);
        }
        let props = self
            .obj_props(obj)
            .map(|p| self.visible_props(file, p))
            .unwrap_or_default();
        let ids: Vec<u32> = props.iter().map(|(i, _)| *i).collect();
        let values: Vec<u64> = props.iter().map(|(_, v)| *v).collect();
        // SAFETY: both buffers hold `count_props` entries (ioctl contract).
        unsafe {
            write_up_to(req.props_ptr, req.count_props, &ids)?;
            write_up_to(req.prop_values_ptr, req.count_props, &values)?;
        }
        req.count_props = ids.len() as u32;
        Ok(())
    }

    fn set_property(
        &mut self,
        fi: usize,
        obj: u32,
        obj_type: u32,
        prop: u32,
        value: u64,
    ) -> Result<(), Errno> {
        let record = MockCommitRecord {
            kind: MockCommitKind::SetProperty,
            file: self.files[fi].id,
            props: vec![MockPropValue {
                object_id: obj,
                property_id: prop,
                name: self.prop_name(prop),
                value,
            }],
            ..Default::default()
        };
        let result = self.legacy_set_property(fi, obj, obj_type, prop, value);
        self.record(record, result)
    }

    fn setcrtc(&mut self, fi: usize, req: &mut DrmModeCrtc) -> Result<(), Errno> {
        // SAFETY: `set_connectors_ptr` holds `count_connectors` ids (ioctl contract).
        let connectors =
            unsafe { read_array::<u32>(req.set_connectors_ptr, req.count_connectors as usize)? };
        let record = MockCommitRecord {
            kind: MockCommitKind::SetCrtc,
            file: self.files[fi].id,
            crtc_id: req.crtc_id,
            fb_id: req.fb_id,
            connectors: connectors.clone(),
            mode: (req.mode_valid != 0).then_some(req.mode),
            x: req.x as i32,
            y: req.y as i32,
            ..Default::default()
        };
        let result = match self.take_failure(false) {
            Some(e) => Err(e),
            None => self.legacy_setcrtc(fi, req, &connectors),
        };
        self.record(record, result)
    }

    fn page_flip(&mut self, fi: usize, req: &mut DrmModeCrtcPageFlip) -> Result<(), Errno> {
        let record = MockCommitRecord {
            kind: MockCommitKind::PageFlip,
            file: self.files[fi].id,
            crtc_id: req.crtc_id,
            fb_id: req.fb_id,
            flags: req.flags,
            user_data: req.user_data,
            sequence: req.reserved,
            ..Default::default()
        };
        let result = self.page_flip_checked(fi, req);
        self.record(record, result)
    }

    fn page_flip_checked(&mut self, fi: usize, req: &DrmModeCrtcPageFlip) -> Result<(), Errno> {
        if let Some(e) = self.take_failure(false) {
            return Err(e);
        }
        let flags = req.flags;
        if flags == 0 || flags & !DRM_MODE_PAGE_FLIP_FLAGS != 0 {
            return Err(Errno::INVAL);
        }
        if flags & DRM_MODE_PAGE_FLIP_ASYNC != 0 && !self.config.caps.async_page_flip {
            return Err(Errno::INVAL);
        }
        let target = flags & DRM_MODE_PAGE_FLIP_TARGET;
        if target == DRM_MODE_PAGE_FLIP_TARGET {
            return Err(Errno::INVAL);
        }
        if target != 0 {
            if !self.config.caps.page_flip_target {
                return Err(Errno::INVAL);
            }
            let ci = self.crtc_index(req.crtc_id).ok_or(Errno::NOENT)?;
            let current = self.crtcs[ci].seq as u32;
            let wanted = if target == DRM_MODE_PAGE_FLIP_TARGET_ABSOLUTE {
                req.reserved
            } else {
                current.wrapping_add(req.reserved)
            };
            // Only the current or the next vblank can be targeted.
            if wanted.wrapping_sub(current) as i32 > 1 {
                return Err(Errno::INVAL);
            }
        } else if req.reserved != 0 {
            return Err(Errno::INVAL);
        }
        self.legacy_page_flip(fi, req.crtc_id, req.fb_id, flags, req.user_data)
    }

    fn cursor(&mut self, fi: usize, req: &DrmModeCursor2) -> Result<(), Errno> {
        let record = MockCommitRecord {
            kind: MockCommitKind::Cursor,
            file: self.files[fi].id,
            flags: req.flags,
            crtc_id: req.crtc_id,
            x: req.x,
            y: req.y,
            width: req.width,
            height: req.height,
            handle: req.handle,
            hot_x: req.hot_x,
            hot_y: req.hot_y,
            ..Default::default()
        };
        let result = self.cursor_checked(fi, req);
        self.record(record, result)
    }

    fn cursor_checked(&mut self, fi: usize, req: &DrmModeCursor2) -> Result<(), Errno> {
        if req.flags == 0 || req.flags & !DRM_MODE_CURSOR_FLAGS != 0 {
            return Err(Errno::INVAL);
        }
        let ci = self.crtc_index(req.crtc_id).ok_or(Errno::NOENT)?;
        if !self.holds(&self.files[fi], Obj::Crtc(ci)) {
            return Err(Errno::NOENT);
        }
        let previous = self.crtcs[ci].cursor.clone();
        let previous_pos = self.crtcs[ci].cursor_pos;
        if req.flags & DRM_MODE_CURSOR_BO != 0 {
            if req.handle == 0 {
                self.crtcs[ci].cursor = None;
            } else {
                let bo = *self.files[fi].gem.get(&req.handle).ok_or(Errno::NOENT)?;
                let caps = &self.config.caps;
                if req.width == 0
                    || req.height == 0
                    || req.width as u64 > caps.cursor_width
                    || req.height as u64 > caps.cursor_height
                {
                    return Err(Errno::INVAL);
                }
                let (x, y) = self.crtcs[ci].cursor_pos;
                self.crtcs[ci].cursor = Some(LegacyCursor {
                    handle: req.handle,
                    bo,
                    width: req.width,
                    height: req.height,
                    x,
                    y,
                    hot_x: req.hot_x,
                    hot_y: req.hot_y,
                });
            }
        }
        if req.flags & DRM_MODE_CURSOR_MOVE != 0 {
            self.crtcs[ci].cursor_pos = (req.x, req.y);
            if let Some(cursor) = &mut self.crtcs[ci].cursor {
                cursor.x = req.x;
                cursor.y = req.y;
            }
        }
        let result = self.sync_cursor_plane(fi, ci, req.flags & DRM_MODE_CURSOR_BO != 0);
        if result.is_err() {
            self.crtcs[ci].cursor = previous;
            self.crtcs[ci].cursor_pos = previous_pos;
        }
        self.collect_garbage();
        result
    }

    /// Mirrors the legacy cursor of CRTC `ci` on its cursor plane, as
    /// atomic drivers implement the cursor ioctls: a new buffer becomes an
    /// ARGB8888 framebuffer of the device (`pitch = width * 4`) at the cursor
    /// position, a move changes `CRTC_X`/`CRTC_Y`, hiding disables the plane.
    fn sync_cursor_plane(&mut self, fi: usize, ci: usize, new_buffer: bool) -> Result<(), Errno> {
        let bit = 1u32 << ci;
        let Some(pi) = self.planes.iter().position(|pl| {
            pl.config.type_ == MockPlaneType::Cursor && pl.config.possible_crtcs & bit != 0
        }) else {
            return Ok(());
        };
        let p = self.p.clone();
        let crtc_id = self.crtcs[ci].id;
        let cursor = self.crtcs[ci].cursor.clone();
        let mut fb_id = None;
        if new_buffer && let Some(c) = &cursor {
            let id = self.alloc_id();
            self.fbs.insert(
                id,
                Fb {
                    width: c.width,
                    height: c.height,
                    format: DRM_FORMAT_ARGB8888,
                    modifier: DRM_FORMAT_MOD_INVALID,
                    flags: 0,
                    handles: [c.handle, 0, 0, 0],
                    pitches: [c.width * 4, 0, 0, 0],
                    offsets: [0; 4],
                    bos: [Some(c.bo), None, None, None],
                    owner: None,
                },
            );
            fb_id = Some(id);
        }
        let mut st = self.stage();
        st.planes_in.insert(pi);
        let props = &mut st.planes[pi];
        match &cursor {
            Some(c) => {
                if let Some(fb) = fb_id {
                    for (prop, v) in [
                        (p.fb_id, fb as u64),
                        (p.crtc_id, crtc_id as u64),
                        (p.src_x, 0),
                        (p.src_y, 0),
                        (p.src_w, (c.width as u64) << 16),
                        (p.src_h, (c.height as u64) << 16),
                        (p.crtc_w, c.width as u64),
                        (p.crtc_h, c.height as u64),
                    ] {
                        pset(props, prop, v);
                    }
                }
                pset(props, p.crtc_x, c.x as i64 as u64);
                pset(props, p.crtc_y, c.y as i64 as u64);
            }
            None => {
                pset(props, p.fb_id, 0);
                pset(props, p.crtc_id, 0);
            }
        }
        let file_id = self.files[fi].id;
        self.check_and_commit(file_id, st, &CommitOpts::legacy())
    }

    fn atomic(&mut self, fi: usize, req: &mut DrmModeAtomic) -> Result<(), Errno> {
        let flags = req.flags;
        // SAFETY: the four arrays hold the counts the request describes
        // (ioctl contract).
        let (objs, counts) = unsafe {
            (
                read_array::<u32>(req.objs_ptr, req.count_objs as usize)?,
                read_array::<u32>(req.count_props_ptr, req.count_objs as usize)?,
            )
        };
        let total: usize = counts.iter().map(|c| *c as usize).sum();
        // SAFETY: as above.
        let (props, values) = unsafe {
            (
                read_array::<u32>(req.props_ptr, total)?,
                read_array::<u64>(req.prop_values_ptr, total)?,
            )
        };
        let mut items = Vec::with_capacity(total);
        let mut k = 0;
        for (obj, count) in objs.iter().zip(&counts) {
            for _ in 0..*count {
                items.push(MockPropValue {
                    object_id: *obj,
                    property_id: props[k],
                    name: self.prop_name(props[k]),
                    value: values[k],
                });
                k += 1;
            }
        }
        let record = MockCommitRecord {
            kind: MockCommitKind::Atomic,
            file: self.files[fi].id,
            flags,
            props: items.clone(),
            user_data: req.user_data,
            ..Default::default()
        };
        let result = self.atomic_checked(fi, flags, req.reserved, req.user_data, &items);
        self.record(record, result)
    }

    fn atomic_checked(
        &mut self,
        fi: usize,
        flags: u32,
        reserved: u64,
        user_data: u64,
        items: &[MockPropValue],
    ) -> Result<(), Errno> {
        let test_only = flags & DRM_MODE_ATOMIC_TEST_ONLY != 0;
        if let Some(e) = self.take_failure(test_only) {
            return Err(e);
        }
        if !self.config.caps.atomic {
            return Err(Errno::OPNOTSUPP);
        }
        if !self.files[fi].atomic {
            return Err(Errno::INVAL);
        }
        if flags & !DRM_MODE_ATOMIC_FLAGS != 0 || reserved != 0 {
            return Err(Errno::INVAL);
        }
        if test_only && flags & DRM_MODE_PAGE_FLIP_EVENT != 0 {
            return Err(Errno::INVAL);
        }
        if flags & DRM_MODE_PAGE_FLIP_ASYNC != 0 && !self.config.caps.atomic_async_page_flip {
            return Err(Errno::INVAL);
        }
        let opts = CommitOpts::from_atomic_flags(flags, user_data);
        let mut st = self.stage();
        for item in items {
            if let Err(e) = self.stage_prop(
                &self.files[fi],
                &mut st,
                item.object_id,
                item.property_id,
                item.value,
                &opts,
            ) {
                for (_, ptr) in &st.out_fences {
                    // SAFETY: `OUT_FENCE_PTR` points to a writable `s32`.
                    let _ = unsafe { write_array::<i32>(*ptr, &[-1]) };
                }
                return Err(e);
            }
        }
        let file_id = self.files[fi].id;
        self.check_and_commit(file_id, st, &opts)
    }

    fn queue_sequence(&mut self, fi: usize, req: &mut DrmCrtcQueueSequence) -> Result<(), Errno> {
        if req.flags & !(DRM_CRTC_SEQUENCE_RELATIVE | DRM_CRTC_SEQUENCE_NEXT_ON_MISS) != 0 {
            return Err(Errno::INVAL);
        }
        let ci = self.crtc_index(req.crtc_id).ok_or(Errno::NOENT)?;
        if !self.holds(&self.files[fi], Obj::Crtc(ci)) {
            return Err(Errno::NOENT);
        }
        let crtc = &self.crtcs[ci];
        if pget(&crtc.props, self.p.active) != Some(1) {
            return Err(Errno::INVAL);
        }
        let mut target = if req.flags & DRM_CRTC_SEQUENCE_RELATIVE != 0 {
            crtc.seq + req.sequence
        } else {
            req.sequence
        };
        if req.flags & DRM_CRTC_SEQUENCE_NEXT_ON_MISS != 0 && target <= crtc.seq {
            target = crtc.seq + 1;
        }
        self.seq_requests.push(SeqRequest {
            file: self.files[fi].id,
            crtc: ci,
            target,
            user_data: req.user_data,
            sequence_event: true,
        });
        req.sequence = target;
        Ok(())
    }

    fn wait_vblank(&mut self, fi: usize, req: &mut DrmWaitVblank) -> Result<(), Errno> {
        let type_ = req.type_;
        if type_ & !(DRM_VBLANK_TYPES_MASK | DRM_VBLANK_FLAGS_MASK | DRM_VBLANK_HIGH_CRTC_MASK) != 0
            || type_ & DRM_VBLANK_SIGNAL != 0
        {
            return Err(Errno::INVAL);
        }
        let high = (type_ & DRM_VBLANK_HIGH_CRTC_MASK) >> DRM_VBLANK_HIGH_CRTC_SHIFT;
        let index = if high != 0 {
            high as usize
        } else if type_ & DRM_VBLANK_SECONDARY != 0 {
            1
        } else {
            0
        };
        if index >= self.crtcs.len() || !self.holds(&self.files[fi], Obj::Crtc(index)) {
            return Err(Errno::INVAL);
        }
        let crtc = &self.crtcs[index];
        if pget(&crtc.props, self.p.active) != Some(1) {
            return Err(Errno::INVAL);
        }
        let current = crtc.seq;
        let mut target = if type_ & DRM_VBLANK_RELATIVE != 0 {
            current + req.sequence as u64
        } else {
            req.sequence as u64
        };
        if type_ & DRM_VBLANK_NEXTONMISS != 0 && target <= current {
            target = current + 1;
        }
        if type_ & DRM_VBLANK_EVENT != 0 {
            self.seq_requests.push(SeqRequest {
                file: self.files[fi].id,
                crtc: index,
                target,
                user_data: req.tval_sec as u64,
                sequence_event: false,
            });
            req.sequence = target as u32;
            return Ok(());
        }
        if target > current {
            // PORT: a blocking wait for a future vblank cannot be served: the mock's vblanks happen only in complete_page_flips().
            return Err(Errno::BUSY);
        }
        req.sequence = current as u32;
        req.tval_sec = (crtc.last_vblank_ns / 1_000_000_000) as std::ffi::c_long;
        req.tval_usec = ((crtc.last_vblank_ns % 1_000_000_000) / 1000) as std::ffi::c_long;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Syncobjs (the waits are served by the device)
    // -----------------------------------------------------------------------

    /// The syncobj ids of `handles` in the file's table (`ENOENT` for unknown ones).
    pub fn syncobj_ids(&self, fi: usize, handles: &[u32]) -> Result<Vec<sync::SyncobjId>, Errno> {
        handles
            .iter()
            .map(|h| self.files[fi].syncobjs.get(h).copied().ok_or(Errno::NOENT))
            .collect()
    }

    fn require_syncobj(&self, timeline: bool) -> Result<(), Errno> {
        let caps = &self.config.caps;
        if !caps.syncobj || (timeline && !caps.syncobj_timeline) {
            return Err(Errno::OPNOTSUPP);
        }
        Ok(())
    }

    /// # Safety
    ///
    /// The hook contract (see [`Inner::ioctl`]).
    unsafe fn syncobj_ioctl(
        &mut self,
        fi: usize,
        request: Opcode,
        arg: *mut c_void,
    ) -> Result<(), Errno> {
        // SAFETY (whole body): forwarded from the caller's contract.
        unsafe {
            match request {
                DRM_IOCTL_SYNCOBJ_CREATE => {
                    self.require_syncobj(false)?;
                    let req: &mut DrmSyncobjCreate = arg_mut(arg)?;
                    if req.flags & !DRM_SYNCOBJ_CREATE_SIGNALED != 0 {
                        return Err(Errno::INVAL);
                    }
                    let id = sync::syncobj_create(req.flags & DRM_SYNCOBJ_CREATE_SIGNALED != 0);
                    let file = &mut self.files[fi];
                    let handle = File::free_handle(&file.syncobjs);
                    file.syncobjs.insert(handle, id);
                    req.handle = handle;
                    Ok(())
                }
                DRM_IOCTL_SYNCOBJ_DESTROY => {
                    self.require_syncobj(false)?;
                    let req: &mut DrmSyncobjDestroy = arg_mut(arg)?;
                    if req.pad != 0 {
                        return Err(Errno::INVAL);
                    }
                    let id = self.files[fi]
                        .syncobjs
                        .remove(&req.handle)
                        .ok_or(Errno::INVAL)?;
                    sync::syncobj_unref(id);
                    Ok(())
                }
                DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD => {
                    self.require_syncobj(false)?;
                    let req: &mut DrmSyncobjHandle = arg_mut(arg)?;
                    let allowed = DRM_SYNCOBJ_HANDLE_TO_FD_FLAGS_EXPORT_SYNC_FILE
                        | DRM_SYNCOBJ_HANDLE_TO_FD_FLAGS_TIMELINE;
                    if req.flags & !allowed != 0 || req.pad != 0 {
                        return Err(Errno::INVAL);
                    }
                    let timeline = req.flags & DRM_SYNCOBJ_HANDLE_TO_FD_FLAGS_TIMELINE != 0;
                    if timeline {
                        self.require_syncobj(true)?;
                    }
                    let id = self.syncobj_ids(fi, &[req.handle])?[0];
                    let fd = if req.flags & DRM_SYNCOBJ_HANDLE_TO_FD_FLAGS_EXPORT_SYNC_FILE != 0 {
                        sync::syncobj_export_sync_file(id, if timeline { req.point } else { 0 })?
                    } else if timeline {
                        return Err(Errno::INVAL);
                    } else {
                        sync::syncobj_export(id)?
                    };
                    req.fd = std::os::fd::IntoRawFd::into_raw_fd(fd);
                    Ok(())
                }
                DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE => {
                    self.require_syncobj(false)?;
                    let req: &mut DrmSyncobjHandle = arg_mut(arg)?;
                    let allowed = DRM_SYNCOBJ_FD_TO_HANDLE_FLAGS_IMPORT_SYNC_FILE
                        | DRM_SYNCOBJ_FD_TO_HANDLE_FLAGS_TIMELINE;
                    if req.flags & !allowed != 0 || req.pad != 0 || req.fd < 0 {
                        return Err(Errno::INVAL);
                    }
                    let timeline = req.flags & DRM_SYNCOBJ_FD_TO_HANDLE_FLAGS_TIMELINE != 0;
                    if timeline {
                        self.require_syncobj(true)?;
                    }
                    // SAFETY: the fd belongs to the caller for the duration of the ioctl.
                    let fd = std::os::fd::BorrowedFd::borrow_raw(req.fd);
                    if req.flags & DRM_SYNCOBJ_FD_TO_HANDLE_FLAGS_IMPORT_SYNC_FILE != 0 {
                        let id = self.syncobj_ids(fi, &[req.handle])?[0];
                        return sync::syncobj_import_sync_file(
                            id,
                            if timeline { req.point } else { 0 },
                            fd,
                        );
                    }
                    if timeline {
                        return Err(Errno::INVAL);
                    }
                    let id = sync::syncobj_import(fd)?;
                    let file = &mut self.files[fi];
                    let handle = File::free_handle(&file.syncobjs);
                    file.syncobjs.insert(handle, id);
                    req.handle = handle;
                    Ok(())
                }
                DRM_IOCTL_SYNCOBJ_RESET | DRM_IOCTL_SYNCOBJ_SIGNAL => {
                    self.require_syncobj(false)?;
                    let req: &mut DrmSyncobjArray = arg_mut(arg)?;
                    if req.pad != 0 || req.count_handles == 0 {
                        return Err(Errno::INVAL);
                    }
                    let handles = read_array::<u32>(req.handles, req.count_handles as usize)?;
                    let ids = self.syncobj_ids(fi, &handles)?;
                    for id in ids {
                        if request == DRM_IOCTL_SYNCOBJ_RESET {
                            sync::syncobj_reset(id);
                        } else {
                            sync::syncobj_signal(id, 0);
                        }
                    }
                    Ok(())
                }
                DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL | DRM_IOCTL_SYNCOBJ_QUERY => {
                    self.require_syncobj(true)?;
                    let req: &mut DrmSyncobjTimelineArray = arg_mut(arg)?;
                    if req.count_handles == 0 {
                        return Err(Errno::INVAL);
                    }
                    let n = req.count_handles as usize;
                    let handles = read_array::<u32>(req.handles, n)?;
                    let ids = self.syncobj_ids(fi, &handles)?;
                    if request == DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL {
                        if req.flags != 0 {
                            return Err(Errno::INVAL);
                        }
                        let points = read_array::<u64>(req.points, n)?;
                        for (id, point) in ids.iter().zip(points) {
                            sync::syncobj_signal(*id, point);
                        }
                        Ok(())
                    } else {
                        if req.flags & !DRM_SYNCOBJ_QUERY_FLAGS_LAST_SUBMITTED != 0 {
                            return Err(Errno::INVAL);
                        }
                        let points: Vec<u64> = ids
                            .iter()
                            .map(|id| sync::syncobj_query(*id, req.flags))
                            .collect();
                        write_array(req.points, &points)
                    }
                }
                DRM_IOCTL_SYNCOBJ_TRANSFER => {
                    self.require_syncobj(true)?;
                    let req: &mut DrmSyncobjTransfer = arg_mut(arg)?;
                    if req.pad != 0 || req.flags & !DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT != 0 {
                        return Err(Errno::INVAL);
                    }
                    let ids = self.syncobj_ids(fi, &[req.src_handle, req.dst_handle])?;
                    sync::syncobj_transfer(ids[0], req.src_point, ids[1], req.dst_point)
                }
                DRM_IOCTL_SYNCOBJ_EVENTFD => {
                    self.require_syncobj(true)?;
                    let req: &mut DrmSyncobjEventfd = arg_mut(arg)?;
                    if req.pad != 0
                        || req.flags & !DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE != 0
                        || req.fd < 0
                    {
                        return Err(Errno::INVAL);
                    }
                    let id = self.syncobj_ids(fi, &[req.handle])?[0];
                    // SAFETY: the eventfd belongs to the caller for the duration of the ioctl.
                    let fd = std::os::fd::BorrowedFd::borrow_raw(req.fd);
                    sync::syncobj_eventfd(id, req.point, req.flags, fd)
                }
                _ => Err(Errno::INVAL),
            }
        }
    }
}
