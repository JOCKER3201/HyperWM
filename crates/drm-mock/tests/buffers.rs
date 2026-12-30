//! Buffers on the mock device: dumb buffers (create, map, destroy), GEM
//! handles, PRIME export and import, framebuffers with ADDFB/ADDFB2 and their
//! checks, GETFB/GETFB2 and read-back (include/uapi/drm/drm.h, drm_mode.h).

mod common;

use std::os::fd::AsFd;

use common::*;
use hyperwm_drm::*;
use hyperwm_drm_mock::*;
use rustix::io::Errno;

#[test]
fn dumb_buffers_are_mappable_memory() {
    let gpu = Gpu::single();
    let dumb = drm_mode_create_dumb_buffer(gpu.fd(), 100, 10, 32, 0).unwrap();
    // 100 * 4 bytes rounded to the 64-byte pitch alignment; pages for the size.
    assert_eq!(dumb.pitch, 448);
    assert_eq!(dumb.size, 8192);
    assert_eq!(dumb.handle, 1);
    let offset = drm_mode_map_dumb_buffer(gpu.fd(), dumb.handle).unwrap();
    let mut map = drm_mmap(gpu.fd(), dumb.size as usize, offset).unwrap();
    // New dumb buffers are zeroed.
    assert!(map.as_slice().iter().all(|b| *b == 0));
    map.as_mut_slice()[..4].copy_from_slice(&[1, 2, 3, 4]);
    let fb = drm_mode_add_fb(gpu.fd(), 100, 10, 24, 32, dumb.pitch, dumb.handle).unwrap();
    let bytes = gpu.drm.read_fb(fb).unwrap();
    assert_eq!(bytes.len(), 448 * 10);
    assert_eq!(&bytes[..4], &[1, 2, 3, 4]);
    // A mapping past the end, and an offset the file does not own.
    assert!(drm_mmap(gpu.fd(), dumb.size as usize + 4096, offset).is_err());
    let other = gpu.drm.open_primary().unwrap();
    assert!(drm_mmap(&other, dumb.size as usize, offset).is_err());
    let state = gpu.drm.snapshot();
    assert_eq!(state.buffers[0].dumb, Some((100, 10, 32, 448)));
    assert_eq!(state.buffers[0].handles, vec![(state.files[0].id, 1)]);

    drop(map);
    drm_mode_destroy_dumb_buffer(gpu.fd(), dumb.handle).unwrap();
    // The framebuffer keeps the memory alive.
    assert_eq!(gpu.drm.snapshot().buffers.len(), 1);
    assert_errno(
        drm_mode_map_dumb_buffer(gpu.fd(), dumb.handle),
        Errno::NOENT,
    );
    assert_errno(drm_close_buffer_handle(gpu.fd(), dumb.handle), Errno::INVAL);
    drm_mode_rm_fb(gpu.fd(), fb).unwrap();
    assert!(gpu.drm.snapshot().buffers.is_empty());
    // Handles are reused from the lowest free one.
    assert_eq!(
        drm_mode_create_dumb_buffer(gpu.fd(), 4, 4, 32, 0)
            .unwrap()
            .handle,
        1
    );
}

#[test]
fn dumb_buffer_arguments() {
    let gpu = Gpu::single();
    assert_errno(
        drm_mode_create_dumb_buffer(gpu.fd(), 0, 10, 32, 0),
        Errno::INVAL,
    );
    assert_errno(
        drm_mode_create_dumb_buffer(gpu.fd(), 10, 10, 0, 0),
        Errno::INVAL,
    );
    assert_errno(
        drm_mode_create_dumb_buffer(gpu.fd(), 10, 10, 32, 1),
        Errno::INVAL,
    );
    assert_errno(
        drm_mode_create_dumb_buffer(gpu.fd(), u32::MAX, u32::MAX, 32, 0),
        Errno::INVAL,
    );
    // Render nodes have no dumb buffers or framebuffers.
    let render = gpu.drm.open_render().unwrap();
    assert_errno(
        drm_mode_create_dumb_buffer(&render, 10, 10, 32, 0),
        Errno::ACCESS,
    );
    assert_errno(drm_mode_get_resources(&render), Errno::ACCESS);
    let mut config = MockDrmConfig::single_output();
    config.caps.dumb_buffer = false;
    let gpu = Gpu::new(config);
    assert_errno(
        drm_mode_create_dumb_buffer(gpu.fd(), 10, 10, 32, 0),
        Errno::NOSYS,
    );
}

#[test]
fn prime_round_trips() {
    let gpu = Gpu::single();
    let dumb = drm_mode_create_dumb_buffer(gpu.fd(), 16, 16, 32, 0).unwrap();
    let fd = drm_prime_handle_to_fd(gpu.fd(), dumb.handle, DRM_CLOEXEC | DRM_RDWR).unwrap();
    // Importing it back names the same buffer.
    assert_eq!(drm_prime_fd_to_handle(gpu.fd(), &fd).unwrap(), dumb.handle);
    // Another file gets its own handle for the same buffer.
    let render = gpu.drm.open_render().unwrap();
    let h = drm_prime_fd_to_handle(&render, &fd).unwrap();
    let state = gpu.drm.snapshot();
    assert_eq!(state.buffers.len(), 1);
    assert_eq!(state.buffers[0].handles.len(), 2);
    assert_eq!(h, 1);
    // The exported fd is the memory: write through it, read the framebuffer.
    rustix::io::pwrite(&fd, &[9, 8, 7, 6], 0).unwrap();
    let fb = drm_mode_add_fb2(
        gpu.fd(),
        16,
        16,
        DRM_FORMAT_XRGB8888,
        &[dumb.handle, 0, 0, 0],
        &[dumb.pitch, 0, 0, 0],
        &[0; 4],
        0,
    )
    .unwrap();
    assert_eq!(&gpu.drm.read_fb(fb).unwrap()[..4], &[9, 8, 7, 6]);
    assert_errno(
        drm_prime_handle_to_fd(gpu.fd(), dumb.handle, 0x10),
        Errno::INVAL,
    );
    assert_errno(drm_prime_handle_to_fd(gpu.fd(), 77, 0), Errno::NOENT);
}

#[test]
fn prime_imports_into_another_device_and_any_memfd() {
    let a = Gpu::single();
    let b = Gpu::new(MockDrmConfig {
        primary_minor: 1,
        render_minor: Some(129),
        ..MockDrmConfig::single_output()
    });
    let dumb = drm_mode_create_dumb_buffer(a.fd(), 8, 8, 32, 0).unwrap();
    let offset = drm_mode_map_dumb_buffer(a.fd(), dumb.handle).unwrap();
    let mut map = drm_mmap(a.fd(), dumb.size as usize, offset).unwrap();
    map.as_mut_slice()[..2].copy_from_slice(&[0xaa, 0x55]);
    let fd = drm_prime_handle_to_fd(a.fd(), dumb.handle, DRM_CLOEXEC).unwrap();
    let handle = drm_prime_fd_to_handle(b.fd(), &fd).unwrap();
    let fb = drm_mode_add_fb2(
        b.fd(),
        8,
        8,
        DRM_FORMAT_XRGB8888,
        &[handle, 0, 0, 0],
        &[dumb.pitch, 0, 0, 0],
        &[0; 4],
        0,
    )
    .unwrap();
    assert_eq!(&b.drm.read_fb(fb).unwrap()[..2], &[0xaa, 0x55]);
    let state = b.drm.snapshot();
    assert!(state.buffers[0].imported);
    assert_eq!(state.buffers[0].size, dumb.size);
    // Imported buffers cannot be mapped through MAP_DUMB.
    assert_errno(drm_mode_map_dumb_buffer(b.fd(), handle), Errno::INVAL);

    // A memfd made by the test imports too.
    let memfd = rustix::fs::memfd_create("test-buffer", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
    rustix::fs::ftruncate(&memfd, 64 * 4 * 4).unwrap();
    rustix::io::pwrite(&memfd, &[1, 2, 3], 0).unwrap();
    let handle = drm_prime_fd_to_handle(b.fd(), &memfd).unwrap();
    let fb = drm_mode_add_fb2(
        b.fd(),
        64,
        4,
        DRM_FORMAT_ARGB8888,
        &[handle, 0, 0, 0],
        &[256, 0, 0, 0],
        &[0; 4],
        0,
    )
    .unwrap();
    assert_eq!(&b.drm.read_fb(fb).unwrap()[..3], &[1, 2, 3]);
    let mut raw = DrmPrimeHandle {
        fd: -1,
        ..Default::default()
    };
    // SAFETY: `DrmPrimeHandle` is the argument of DRM_IOCTL_PRIME_FD_TO_HANDLE.
    assert_errno(
        unsafe { drm_ioctl(b.fd(), DRM_IOCTL_PRIME_FD_TO_HANDLE, &mut raw) },
        Errno::BADF,
    );
}

#[test]
fn prime_needs_authentication_on_the_primary_node() {
    let gpu = Gpu::single();
    let dumb = drm_mode_create_dumb_buffer(gpu.fd(), 8, 8, 32, 0).unwrap();
    let fd = drm_prime_handle_to_fd(gpu.fd(), dumb.handle, DRM_CLOEXEC).unwrap();
    let client = gpu.drm.open_primary().unwrap();
    assert_errno(drm_prime_fd_to_handle(&client, &fd), Errno::ACCESS);
    let magic = drm_get_magic(&client).unwrap();
    drm_auth_magic(gpu.fd(), magic).unwrap();
    drm_prime_fd_to_handle(&client, &fd).unwrap();
    // Render nodes need no authentication.
    let render = gpu.drm.open_render().unwrap();
    drm_prime_fd_to_handle(&render, &fd).unwrap();

    let mut config = MockDrmConfig::single_output();
    config.caps.prime_import = false;
    let other = Gpu::new(config);
    assert_errno(drm_prime_fd_to_handle(other.fd(), &fd), Errno::OPNOTSUPP);
}

#[test]
fn addfb2_checks() {
    let gpu = Gpu::single();
    let dumb = drm_mode_create_dumb_buffer(gpu.fd(), 64, 64, 32, 0).unwrap();
    let h = [dumb.handle, 0, 0, 0];
    let p = [dumb.pitch, 0, 0, 0];
    let add = |w,
               h_: u32,
               format,
               handles: &[u32; 4],
               pitches: &[u32; 4],
               offsets: &[u32; 4],
               modifiers: Option<&[u64; 4]>| {
        drm_mode_add_fb2_with_modifiers(
            gpu.fd(),
            w,
            h_,
            format,
            handles,
            pitches,
            offsets,
            modifiers,
            0,
        )
    };
    let linear = [DRM_FORMAT_MOD_LINEAR, 0, 0, 0];
    let fb = add(64, 64, DRM_FORMAT_XRGB8888, &h, &p, &[0; 4], Some(&linear)).unwrap();
    let state = gpu.drm.snapshot();
    let info = state.framebuffer(fb).unwrap();
    assert_eq!(
        (info.width, info.height, info.format, info.modifier),
        (64, 64, DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR)
    );
    assert_eq!(info.flags, DRM_MODE_FB_MODIFIERS);
    // Without modifiers the modifier is unknown (implicit).
    let fb2 = add(64, 64, DRM_FORMAT_XRGB8888, &h, &p, &[0; 4], None).unwrap();
    assert_eq!(
        gpu.drm.snapshot().framebuffer(fb2).unwrap().modifier,
        DRM_FORMAT_MOD_INVALID
    );
    // Size, flags, format and modifier checks.
    assert_errno(
        add(0, 64, DRM_FORMAT_XRGB8888, &h, &p, &[0; 4], None),
        Errno::INVAL,
    );
    assert_errno(
        add(16385, 64, DRM_FORMAT_XRGB8888, &h, &p, &[0; 4], None),
        Errno::INVAL,
    );
    assert_errno(
        add(64, 64, 0x2020_2020, &h, &p, &[0; 4], None),
        Errno::INVAL,
    );
    assert_errno(
        add(64, 64, DRM_FORMAT_NV12, &h, &p, &[0; 4], None),
        Errno::INVAL,
    );
    assert_errno(
        add(64, 64, DRM_FORMAT_XRGB8888, &[0; 4], &p, &[0; 4], None),
        Errno::INVAL,
    );
    assert_errno(
        add(
            64,
            64,
            DRM_FORMAT_XRGB8888,
            &[99, 0, 0, 0],
            &p,
            &[0; 4],
            None,
        ),
        Errno::NOENT,
    );
    // Pitch below width * cpp; memory too small; values in unused planes.
    assert_errno(
        add(
            64,
            64,
            DRM_FORMAT_XRGB8888,
            &h,
            &[64 * 4 - 1, 0, 0, 0],
            &[0; 4],
            None,
        ),
        Errno::INVAL,
    );
    assert_errno(
        add(64, 65, DRM_FORMAT_XRGB8888, &h, &p, &[0; 4], None),
        Errno::INVAL,
    );
    assert_errno(
        add(64, 64, DRM_FORMAT_XRGB8888, &h, &p, &[4096, 0, 0, 0], None),
        Errno::INVAL,
    );
    assert_errno(
        add(
            64,
            64,
            DRM_FORMAT_XRGB8888,
            &[dumb.handle, dumb.handle, 0, 0],
            &p,
            &[0; 4],
            None,
        ),
        Errno::INVAL,
    );
    assert_errno(
        add(
            64,
            64,
            DRM_FORMAT_XRGB8888,
            &h,
            &p,
            &[0; 4],
            Some(&[DRM_FORMAT_MOD_LINEAR, 5, 0, 0]),
        ),
        Errno::INVAL,
    );
    // A modifier no plane supports.
    assert_errno(
        add(
            64,
            64,
            DRM_FORMAT_XRGB8888,
            &h,
            &p,
            &[0; 4],
            Some(&[I915_FORMAT_MOD_Y_TILED, 0, 0, 0]),
        ),
        Errno::INVAL,
    );
    add(
        64,
        64,
        DRM_FORMAT_XRGB8888,
        &h,
        &p,
        &[0; 4],
        Some(&[I915_FORMAT_MOD_X_TILED, 0, 0, 0]),
    )
    .unwrap();
    // A modifier on a format offered without modifiers only works linear.
    assert_errno(
        add(
            64,
            64,
            DRM_FORMAT_RGB565,
            &h,
            &p,
            &[0; 4],
            Some(&[I915_FORMAT_MOD_X_TILED, 0, 0, 0]),
        ),
        Errno::INVAL,
    );

    let mut config = MockDrmConfig::single_output();
    config.caps.addfb2_modifiers = false;
    let gpu = Gpu::new(config);
    let dumb = drm_mode_create_dumb_buffer(gpu.fd(), 64, 64, 32, 0).unwrap();
    assert_errno(
        drm_mode_add_fb2_with_modifiers(
            gpu.fd(),
            64,
            64,
            DRM_FORMAT_XRGB8888,
            &[dumb.handle, 0, 0, 0],
            &[dumb.pitch, 0, 0, 0],
            &[0; 4],
            Some(&linear),
            0,
        ),
        Errno::INVAL,
    );
}

#[test]
fn multi_planar_framebuffers() {
    let mut config = MockDrmConfig::dual_output();
    config.planes[4]
        .formats
        .push((DRM_FORMAT_NV12, vec![DRM_FORMAT_MOD_LINEAR]));
    let gpu = Gpu::new(config);
    // NV12 64x64: a 64x64 luma plane and a 32x32 plane of 2-byte chroma pairs.
    let dumb = drm_mode_create_dumb_buffer(gpu.fd(), 64, 96, 8, 0).unwrap();
    let pitch = dumb.pitch;
    let fb = drm_mode_add_fb2(
        gpu.fd(),
        64,
        64,
        DRM_FORMAT_NV12,
        &[dumb.handle, dumb.handle, 0, 0],
        &[pitch, pitch, 0, 0],
        &[0, pitch * 64, 0, 0],
        0,
    )
    .unwrap();
    let state = gpu.drm.snapshot();
    let info = state.framebuffer(fb).unwrap();
    assert_eq!(info.handles, [dumb.handle, dumb.handle, 0, 0]);
    assert_eq!(info.offsets, [0, pitch * 64, 0, 0]);
    // The chroma plane must fit the buffer (8192 bytes: 64 * 96 rounded to pages).
    assert_eq!(dumb.size, 8192);
    assert_errno(
        drm_mode_add_fb2(
            gpu.fd(),
            64,
            64,
            DRM_FORMAT_NV12,
            &[dumb.handle, dumb.handle, 0, 0],
            &[pitch, pitch, 0, 0],
            &[0, pitch * 100, 0, 0],
            0,
        ),
        Errno::INVAL,
    );
    assert_errno(
        drm_mode_add_fb2(
            gpu.fd(),
            64,
            64,
            DRM_FORMAT_NV12,
            &[dumb.handle, 0, 0, 0],
            &[pitch, 0, 0, 0],
            &[0; 4],
            0,
        ),
        Errno::INVAL,
    );
}

#[test]
fn getfb_reports_handles_only_to_the_master() {
    let gpu = Gpu::single();
    let (fb, dumb) = gpu.dumb_fb(32, 32);
    let mut cmd = DrmModeFbCmd2 {
        fb_id: fb,
        ..Default::default()
    };
    // SAFETY: `DrmModeFbCmd2` is the argument of DRM_IOCTL_MODE_GETFB2.
    unsafe { drm_ioctl(gpu.fd(), DRM_IOCTL_MODE_GETFB2, &mut cmd).unwrap() };
    assert_eq!(
        (cmd.width, cmd.height, cmd.pixel_format, cmd.flags),
        (32, 32, DRM_FORMAT_XRGB8888, 0)
    );
    assert_eq!(cmd.pitches[0], dumb.pitch);
    assert_eq!(cmd.handles[0], dumb.handle);
    let client = gpu.drm.open_primary().unwrap();
    let mut cmd = DrmModeFbCmd2 {
        fb_id: fb,
        ..Default::default()
    };
    // SAFETY: as above.
    unsafe { drm_ioctl(&client, DRM_IOCTL_MODE_GETFB2, &mut cmd).unwrap() };
    assert_eq!(cmd.handles, [0; 4]);
    let mut legacy = DrmModeFbCmd {
        fb_id: fb,
        ..Default::default()
    };
    // SAFETY: `DrmModeFbCmd` is the argument of DRM_IOCTL_MODE_GETFB.
    unsafe { drm_ioctl(gpu.fd(), DRM_IOCTL_MODE_GETFB, &mut legacy).unwrap() };
    assert_eq!(
        (legacy.bpp, legacy.depth, legacy.pitch, legacy.handle),
        (32, 24, dumb.pitch, dumb.handle)
    );
    let mut missing = DrmModeFbCmd2 {
        fb_id: 0xdead,
        ..Default::default()
    };
    // SAFETY: as above.
    assert_errno(
        unsafe { drm_ioctl(gpu.fd(), DRM_IOCTL_MODE_GETFB2, &mut missing) },
        Errno::NOENT,
    );
}

#[test]
fn legacy_addfb_maps_depth_to_formats() {
    let gpu = Gpu::single();
    let dumb = drm_mode_create_dumb_buffer(gpu.fd(), 16, 16, 32, 0).unwrap();
    let xrgb = drm_mode_add_fb(gpu.fd(), 16, 16, 24, 32, dumb.pitch, dumb.handle).unwrap();
    let argb = drm_mode_add_fb(gpu.fd(), 16, 16, 32, 32, dumb.pitch, dumb.handle).unwrap();
    let x2101010 = drm_mode_add_fb(gpu.fd(), 16, 16, 30, 32, dumb.pitch, dumb.handle).unwrap();
    let state = gpu.drm.snapshot();
    assert_eq!(state.framebuffer(xrgb).unwrap().format, DRM_FORMAT_XRGB8888);
    assert_eq!(state.framebuffer(argb).unwrap().format, DRM_FORMAT_ARGB8888);
    assert_eq!(
        state.framebuffer(x2101010).unwrap().format,
        DRM_FORMAT_XRGB2101010
    );
    assert_errno(
        drm_mode_add_fb(gpu.fd(), 16, 16, 17, 32, dumb.pitch, dumb.handle),
        Errno::INVAL,
    );
}

#[test]
fn closing_a_file_drops_its_handles() {
    let gpu = Gpu::single();
    let render = gpu.drm.open_render().unwrap();
    let dumb = drm_mode_create_dumb_buffer(gpu.fd(), 8, 8, 32, 0).unwrap();
    let fd = drm_prime_handle_to_fd(gpu.fd(), dumb.handle, DRM_CLOEXEC).unwrap();
    drm_prime_fd_to_handle(&render, &fd).unwrap();
    assert_eq!(gpu.drm.snapshot().buffers[0].handles.len(), 2);
    drop(render);
    assert_eq!(gpu.drm.snapshot().buffers[0].handles.len(), 1);
    // A duplicate keeps the open file alive.
    let dup = gpu.fd.try_clone().unwrap();
    drop(gpu.fd);
    assert_eq!(gpu.drm.snapshot().files.len(), 1);
    assert_eq!(drm_get_cap(dup.as_fd(), DRM_CAP_DUMB_BUFFER).unwrap(), 1);
    drop(dup);
    let state = gpu.drm.snapshot();
    assert!(state.files.is_empty() && state.buffers.is_empty());
}
