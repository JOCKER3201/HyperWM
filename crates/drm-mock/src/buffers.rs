// HyperWM (mock-drm): GEM buffer
// objects, dumb buffers, PRIME and framebuffers as the uapi documents them
// (include/uapi/drm/drm.h: DRM_IOCTL_GEM_CLOSE, DRM_IOCTL_PRIME_*;
// include/uapi/drm/drm_mode.h: DRM_IOCTL_MODE_CREATE_DUMB/MAP_DUMB/
// DESTROY_DUMB, ADDFB/ADDFB2/RMFB/CLOSEFB/GETFB/GETFB2). Dumb buffers are
// memfds. No kernel code is translated.

//! Buffer objects and framebuffers of the mock device.

use std::os::fd::{AsFd, BorrowedFd, IntoRawFd, OwnedFd};

use hyperwm_drm::*;
use rustix::fs::{MemfdFlags, SeekFrom, fstat, ftruncate, memfd_create, seek};
use rustix::io::Errno;

use crate::formats::{format_info, legacy_format};
use crate::inner::{Bo, Fb, File, Inner};
use crate::user::file_key;

const PAGE_SIZE: u64 = 4096;

/// Reads `len` bytes at `offset` of a buffer's file: `pread` for memfds and
/// regular files, a read-only mapping for dma-bufs.
fn read_file(file: BorrowedFd<'_>, offset: u64, len: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; len];
    let mut done = 0;
    while done < len {
        match rustix::io::pread(file, &mut out[done..], offset + done as u64) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(Errno::INTR) => continue,
            Err(_) => break,
        }
    }
    if done == len {
        return Some(out);
    }
    let page_offset = offset / PAGE_SIZE * PAGE_SIZE;
    let skip = (offset - page_offset) as usize;
    let map_len = skip + len;
    // SAFETY: a fresh private read-only mapping chosen by the kernel; it is
    // only read within its length and unmapped below.
    let ptr = unsafe {
        rustix::mm::mmap(
            std::ptr::null_mut(),
            map_len,
            rustix::mm::ProtFlags::READ,
            rustix::mm::MapFlags::SHARED,
            file,
            page_offset,
        )
    }
    .ok()?;
    // SAFETY: the mapping is `map_len` bytes long.
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>().add(skip), len) }.to_vec();
    // SAFETY: unmaps the mapping made above.
    let _ = unsafe { rustix::mm::munmap(ptr, map_len) };
    Some(bytes)
}

/// The `depth` `DRM_IOCTL_MODE_GETFB` reports for a format.
fn legacy_depth(format: u32) -> u32 {
    match format {
        DRM_FORMAT_C8 => 8,
        DRM_FORMAT_XRGB1555 => 15,
        DRM_FORMAT_RGB565 => 16,
        DRM_FORMAT_RGB888 | DRM_FORMAT_XRGB8888 | DRM_FORMAT_XBGR8888 => 24,
        DRM_FORMAT_XRGB2101010
        | DRM_FORMAT_XBGR2101010
        | DRM_FORMAT_ARGB2101010
        | DRM_FORMAT_ABGR2101010 => 30,
        DRM_FORMAT_ARGB8888 | DRM_FORMAT_ABGR8888 => 32,
        _ => 0,
    }
}

impl Inner {
    fn new_bo(&mut self, bo: Bo) -> u64 {
        let id = self.next_bo;
        self.next_bo += 1;
        self.bos.insert(id, bo);
        id
    }

    fn add_handle(&mut self, file_index: usize, bo: u64) -> u32 {
        let file = &mut self.files[file_index];
        if let Some((h, _)) = file.gem.iter().find(|(_, b)| **b == bo) {
            return *h;
        }
        let handle = File::free_handle(&file.gem);
        file.gem.insert(handle, bo);
        handle
    }

    /// `DRM_IOCTL_MODE_CREATE_DUMB`.
    pub fn create_dumb(
        &mut self,
        file_index: usize,
        req: &mut DrmModeCreateDumb,
    ) -> Result<(), Errno> {
        if !self.config.caps.dumb_buffer {
            return Err(Errno::NOSYS);
        }
        if req.flags != 0 || req.width == 0 || req.height == 0 || req.bpp == 0 {
            return Err(Errno::INVAL);
        }
        let cpp = req.bpp.div_ceil(8) as u64;
        let align = self.config.dumb_pitch_alignment.max(1) as u64;
        let pitch = (req.width as u64)
            .checked_mul(cpp)
            .ok_or(Errno::INVAL)?
            .next_multiple_of(align);
        let size = pitch
            .checked_mul(req.height as u64)
            .ok_or(Errno::INVAL)?
            .next_multiple_of(PAGE_SIZE);
        if pitch > u32::MAX as u64 {
            return Err(Errno::INVAL);
        }
        let memfd = memfd_create("hyperwm-mock-dumb", MemfdFlags::CLOEXEC)?;
        ftruncate(&memfd, size)?;
        let key = file_key(memfd.as_fd())?;
        let map_offset = self.next_map_offset;
        self.next_map_offset += size.next_multiple_of(PAGE_SIZE) + PAGE_SIZE;
        let bo = self.new_bo(Bo {
            size,
            file: Some(memfd),
            key: Some(key),
            dumb: Some((req.width, req.height, req.bpp, pitch as u32)),
            imported: false,
            map_offset,
        });
        req.handle = self.add_handle(file_index, bo);
        req.pitch = pitch as u32;
        req.size = size;
        Ok(())
    }

    /// `DRM_IOCTL_MODE_MAP_DUMB`.
    pub fn map_dumb(&mut self, file_index: usize, req: &mut DrmModeMapDumb) -> Result<(), Errno> {
        let bo_id = *self.files[file_index]
            .gem
            .get(&req.handle)
            .ok_or(Errno::NOENT)?;
        let bo = &self.bos[&bo_id];
        if bo.imported {
            return Err(Errno::INVAL);
        }
        req.offset = bo.map_offset;
        Ok(())
    }

    /// `DRM_IOCTL_GEM_CLOSE` and `DRM_IOCTL_MODE_DESTROY_DUMB`.
    pub fn gem_close(&mut self, file_index: usize, handle: u32) -> Result<(), Errno> {
        if self.files[file_index].gem.remove(&handle).is_none() {
            return Err(Errno::INVAL);
        }
        self.collect_garbage();
        Ok(())
    }

    /// `DRM_IOCTL_PRIME_HANDLE_TO_FD`.
    pub fn prime_handle_to_fd(
        &mut self,
        file_index: usize,
        req: &mut DrmPrimeHandle,
    ) -> Result<(), Errno> {
        if !self.config.caps.prime_export {
            return Err(Errno::OPNOTSUPP);
        }
        if req.flags & !(DRM_CLOEXEC | DRM_RDWR) != 0 {
            return Err(Errno::INVAL);
        }
        let bo_id = *self.files[file_index]
            .gem
            .get(&req.handle)
            .ok_or(Errno::NOENT)?;
        let file = self.bos[&bo_id].file.as_ref().ok_or(Errno::INVAL)?;
        let fd = if req.flags & DRM_CLOEXEC != 0 {
            rustix::io::fcntl_dupfd_cloexec(file, 0)?
        } else {
            rustix::io::dup(file)?
        };
        req.fd = fd.into_raw_fd();
        Ok(())
    }

    /// `DRM_IOCTL_PRIME_FD_TO_HANDLE`: any fd imports; a buffer already
    /// known (by file identity) gets its existing handle.
    pub fn prime_fd_to_handle(
        &mut self,
        file_index: usize,
        req: &mut DrmPrimeHandle,
    ) -> Result<(), Errno> {
        if !self.config.caps.prime_import {
            return Err(Errno::OPNOTSUPP);
        }
        if req.fd < 0 {
            return Err(Errno::BADF);
        }
        // SAFETY: the fd belongs to the caller, who keeps it open for the
        // duration of the ioctl.
        let fd = unsafe { BorrowedFd::borrow_raw(req.fd) };
        let key = file_key(fd).map_err(|_| Errno::BADF)?;
        let existing = self
            .bos
            .iter()
            .find(|(_, bo)| bo.key == Some(key))
            .map(|(id, _)| *id);
        let bo = match existing {
            Some(id) => id,
            None => {
                let size = match fstat(fd) {
                    Ok(st) if st.st_size > 0 => st.st_size as u64,
                    _ => seek(fd, SeekFrom::End(0)).unwrap_or(0),
                };
                let dup: OwnedFd = rustix::io::fcntl_dupfd_cloexec(fd, 0)?;
                let map_offset = self.next_map_offset;
                self.next_map_offset += size.next_multiple_of(PAGE_SIZE) + PAGE_SIZE;
                self.new_bo(Bo {
                    size,
                    file: Some(dup),
                    key: Some(key),
                    dumb: None,
                    imported: true,
                    map_offset,
                })
            }
        };
        req.handle = self.add_handle(file_index, bo);
        Ok(())
    }

    /// The checks and creation shared by `ADDFB` and `ADDFB2`.
    pub fn add_fb(&mut self, file_index: usize, req: &DrmModeFbCmd2) -> Result<u32, Errno> {
        if req.width == 0
            || req.height == 0
            || req.width > self.config.max_width
            || req.height > self.config.max_height
        {
            return Err(Errno::INVAL);
        }
        if req.flags & !(DRM_MODE_FB_INTERLACED | DRM_MODE_FB_MODIFIERS) != 0 {
            return Err(Errno::INVAL);
        }
        let with_modifiers = req.flags & DRM_MODE_FB_MODIFIERS != 0;
        if with_modifiers && !self.config.caps.addfb2_modifiers {
            return Err(Errno::INVAL);
        }
        let info = *format_info(req.pixel_format).ok_or(Errno::INVAL)?;
        let mut bos = [None; 4];
        for (i, bo) in bos.iter_mut().enumerate() {
            if i >= info.num_planes {
                if req.handles[i] != 0
                    || req.pitches[i] != 0
                    || req.offsets[i] != 0
                    || (with_modifiers && req.modifier[i] != 0)
                {
                    return Err(Errno::INVAL);
                }
                continue;
            }
            if req.handles[i] == 0 {
                return Err(Errno::INVAL);
            }
            if req.modifier[i] != 0 && !with_modifiers {
                return Err(Errno::INVAL);
            }
            if with_modifiers && req.modifier[i] != req.modifier[0] {
                return Err(Errno::INVAL);
            }
            let bo_id = *self.files[file_index]
                .gem
                .get(&req.handles[i])
                .ok_or(Errno::NOENT)?;
            let width = info.plane_width(i, req.width) as u64;
            let height = info.plane_height(i, req.height) as u64;
            let min_pitch = width * info.cpp[i] as u64;
            let pitch = req.pitches[i] as u64;
            if pitch < min_pitch || height * pitch + req.offsets[i] as u64 > u32::MAX as u64 {
                return Err(Errno::INVAL);
            }
            let min_size = (height - 1) * pitch + min_pitch + req.offsets[i] as u64;
            if self.bos[&bo_id].size < min_size {
                return Err(Errno::INVAL);
            }
            *bo = Some(bo_id);
        }
        let modifier = if with_modifiers {
            req.modifier[0]
        } else {
            DRM_FORMAT_MOD_INVALID
        };
        let supported = self.planes.iter().any(|pl| {
            pl.config.formats.iter().any(|(f, mods)| {
                *f == req.pixel_format
                    && (!with_modifiers
                        || mods.contains(&modifier)
                        || (mods.is_empty() && modifier == DRM_FORMAT_MOD_LINEAR))
            })
        });
        if !supported {
            return Err(Errno::INVAL);
        }
        let id = self.alloc_id();
        let owner = self.files[file_index].id;
        self.fbs.insert(
            id,
            Fb {
                width: req.width,
                height: req.height,
                format: req.pixel_format,
                modifier,
                flags: req.flags,
                handles: req.handles,
                pitches: req.pitches,
                offsets: req.offsets,
                bos,
                owner: Some(owner),
            },
        );
        Ok(id)
    }

    /// `DRM_IOCTL_MODE_ADDFB`.
    pub fn add_fb_legacy(
        &mut self,
        file_index: usize,
        req: &mut DrmModeFbCmd,
    ) -> Result<(), Errno> {
        let format = legacy_format(req.bpp, req.depth).ok_or(Errno::INVAL)?;
        let cmd = DrmModeFbCmd2 {
            width: req.width,
            height: req.height,
            pixel_format: format,
            handles: [req.handle, 0, 0, 0],
            pitches: [req.pitch, 0, 0, 0],
            ..Default::default()
        };
        req.fb_id = self.add_fb(file_index, &cmd)?;
        Ok(())
    }

    /// `DRM_IOCTL_MODE_RMFB` (`disable`) and `DRM_IOCTL_MODE_CLOSEFB`.
    pub fn rm_fb(&mut self, file_index: usize, fb_id: u32, disable: bool) -> Result<(), Errno> {
        let owner = self.files[file_index].id;
        match self.fbs.get(&fb_id) {
            Some(fb) if fb.owner == Some(owner) => {}
            _ => return Err(Errno::NOENT),
        }
        self.remove_fb(fb_id, disable);
        Ok(())
    }

    /// `DRM_IOCTL_MODE_GETFB` / `GETFB2`: the framebuffer, with handles only
    /// for the DRM master.
    pub fn get_fb2(&mut self, file_index: usize, req: &mut DrmModeFbCmd2) -> Result<(), Errno> {
        let fb = self.fbs.get(&req.fb_id).ok_or(Errno::NOENT)?;
        let (width, height, format, flags, pitches, offsets, modifier, bos) = (
            fb.width,
            fb.height,
            fb.format,
            fb.flags,
            fb.pitches,
            fb.offsets,
            fb.modifier,
            fb.bos,
        );
        let privileged = self.is_master(&self.files[file_index]);
        let mut handles = [0u32; 4];
        if privileged {
            for (i, bo) in bos.iter().enumerate() {
                if let Some(bo) = bo {
                    handles[i] = self.add_handle(file_index, *bo);
                }
            }
        }
        req.width = width;
        req.height = height;
        req.pixel_format = format;
        req.flags = flags & DRM_MODE_FB_MODIFIERS;
        req.handles = handles;
        req.pitches = pitches;
        req.offsets = offsets;
        req.modifier = if flags & DRM_MODE_FB_MODIFIERS != 0 {
            let n = format_info(format).map(|i| i.num_planes).unwrap_or(1);
            let mut m = [0u64; 4];
            m[..n].fill(modifier);
            m
        } else {
            [0; 4]
        };
        Ok(())
    }

    /// `DRM_IOCTL_MODE_GETFB`.
    pub fn get_fb(&mut self, file_index: usize, req: &mut DrmModeFbCmd) -> Result<(), Errno> {
        let mut cmd = DrmModeFbCmd2 {
            fb_id: req.fb_id,
            ..Default::default()
        };
        self.get_fb2(file_index, &mut cmd)?;
        let cpp = format_info(cmd.pixel_format).map(|i| i.cpp[0]).unwrap_or(0);
        req.width = cmd.width;
        req.height = cmd.height;
        req.pitch = cmd.pitches[0];
        req.bpp = cpp * 8;
        req.depth = legacy_depth(cmd.pixel_format);
        req.handle = cmd.handles[0];
        Ok(())
    }

    /// The file and offset behind a `MAP_DUMB` offset of `file_index`.
    pub fn mmap_target(
        &self,
        file_index: usize,
        offset: u64,
        len: usize,
    ) -> Result<(OwnedFd, u64), Errno> {
        let file = &self.files[file_index];
        let bo = file
            .gem
            .values()
            .filter_map(|id| self.bos.get(id))
            .find(|bo| bo.map_offset == offset && !bo.imported)
            .ok_or(Errno::INVAL)?;
        if len as u64 > bo.size {
            return Err(Errno::INVAL);
        }
        let backing = bo.file.as_ref().ok_or(Errno::NODEV)?;
        Ok((rustix::io::fcntl_dupfd_cloexec(backing, 0)?, 0))
    }

    /// The bytes of plane 0 of a framebuffer.
    pub fn read_fb(&self, fb_id: u32) -> Option<Vec<u8>> {
        let fb = self.fbs.get(&fb_id)?;
        let bo = self.bos.get(&fb.bos[0]?)?;
        let start = fb.offsets[0] as u64;
        let len = (fb.pitches[0] as u64 * fb.height as u64).min(bo.size.saturating_sub(start));
        read_file(bo.file.as_ref()?.as_fd(), start, len as usize)
    }
}
