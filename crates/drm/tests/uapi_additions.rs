//! Layout and ioctl numbers of the uapi additions made for the mock device
//! (legacy gamma, GETFB/GETFB2, WAIT_VBLANK), checked against the sizes and
//! `DRM_IOWR` encodings of include/uapi/drm/drm.h and drm_mode.h on 64-bit
//! targets.

#![cfg(target_pointer_width = "64")]
// `Opcode` is `u32` on the raw Linux backend but `c_int` or `c_ulong` with libc backends.
#![allow(clippy::unnecessary_cast)]

use std::mem::{offset_of, size_of};

use hyperwm_drm::*;

/// `_IOWR('d', nr, size)`: direction 3 in bits 30..31, size in bits 16..29.
fn iowr(nr: u32, size: usize) -> u32 {
    (3 << 30) | ((size as u32) << 16) | ((b'd' as u32) << 8) | nr
}

#[test]
fn struct_layouts() {
    // struct drm_mode_crtc_lut: two __u32 and three __u64 user pointers.
    assert_eq!(size_of::<DrmModeCrtcLut>(), 32);
    assert_eq!(offset_of!(DrmModeCrtcLut, red), 8);
    assert_eq!(offset_of!(DrmModeCrtcLut, blue), 24);
    // union drm_wait_vblank: the reply (two unsigned ints, two longs) is the larger member.
    assert_eq!(size_of::<DrmWaitVblank>(), 24);
    assert_eq!(offset_of!(DrmWaitVblank, tval_sec), 8);
    assert_eq!(offset_of!(DrmWaitVblank, tval_usec), 16);
}

#[test]
fn ioctl_numbers() {
    assert_eq!(DRM_IOCTL_MODE_GETGAMMA as u32, iowr(0xA4, 32));
    assert_eq!(DRM_IOCTL_MODE_SETGAMMA as u32, iowr(0xA5, 32));
    assert_eq!(
        DRM_IOCTL_MODE_GETFB as u32,
        iowr(0xAD, size_of::<DrmModeFbCmd>())
    );
    assert_eq!(
        DRM_IOCTL_MODE_GETFB2 as u32,
        iowr(0xCE, size_of::<DrmModeFbCmd2>())
    );
    assert_eq!(DRM_IOCTL_WAIT_VBLANK as u32, iowr(0x3a, 24));
    assert_eq!(DRM_IOCTL_MODE_GETGAMMA as u32, 0xc020_64a4);
    assert_eq!(DRM_IOCTL_WAIT_VBLANK as u32, 0xc018_643a);
    assert_eq!(DRM_IOCTL_MODE_GETFB2 as u32, 0xc068_64ce);
}

#[test]
fn vblank_flags() {
    assert_eq!(DRM_VBLANK_EVENT, 0x0400_0000);
    assert_eq!(DRM_VBLANK_NEXTONMISS, 0x1000_0000);
    assert_eq!(
        DRM_VBLANK_HIGH_CRTC_MASK >> DRM_VBLANK_HIGH_CRTC_SHIFT,
        0x1f
    );
    assert_eq!(DRM_VBLANK_FLAGS_MASK, 0x7400_0000 & !DRM_VBLANK_FLIP);
}
