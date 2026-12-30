//! Layout of the uapi structures and the ioctl numbers, checked against values
//! computed from the kernel headers (`include/uapi/drm/drm.h`, `drm_mode.h` of
//! Linux 7.3.4) with the C `sizeof`, `offsetof` and `_IOWR` macros. The numbers
//! are those of the generic ioctl encoding on 64-bit x86, ARM and RISC-V.

#![cfg(all(
    target_pointer_width = "64",
    any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "riscv64"
    )
))]
// `Opcode` is `u32` on the raw Linux backend but `c_int` or `c_ulong` with libc backends.
#![allow(clippy::unnecessary_cast)]

use std::mem::{offset_of, size_of};

use hyperwm_drm::*;

#[test]
fn struct_sizes_match_the_uapi_headers() {
    assert_eq!(size_of::<DrmVersion>(), 64, "DrmVersion");
    assert_eq!(size_of::<DrmAuth>(), 4, "DrmAuth");
    assert_eq!(size_of::<DrmGemClose>(), 8, "DrmGemClose");
    assert_eq!(size_of::<DrmGetCap>(), 16, "DrmGetCap");
    assert_eq!(size_of::<DrmSetClientCap>(), 16, "DrmSetClientCap");
    assert_eq!(size_of::<DrmPrimeHandle>(), 12, "DrmPrimeHandle");
    assert_eq!(size_of::<DrmCrtcGetSequence>(), 24, "DrmCrtcGetSequence");
    assert_eq!(
        size_of::<DrmCrtcQueueSequence>(),
        24,
        "DrmCrtcQueueSequence"
    );
    assert_eq!(size_of::<DrmEvent>(), 8, "DrmEvent");
    assert_eq!(size_of::<DrmEventVblank>(), 32, "DrmEventVblank");
    assert_eq!(
        size_of::<DrmEventCrtcSequence>(),
        32,
        "DrmEventCrtcSequence"
    );
    assert_eq!(size_of::<DrmModeModeInfo>(), 68, "DrmModeModeInfo");
    assert_eq!(size_of::<DrmModeCardRes>(), 64, "DrmModeCardRes");
    assert_eq!(size_of::<DrmModeCrtc>(), 104, "DrmModeCrtc");
    assert_eq!(size_of::<DrmModeSetPlane>(), 48, "DrmModeSetPlane");
    assert_eq!(size_of::<DrmModeGetPlane>(), 32, "DrmModeGetPlane");
    assert_eq!(size_of::<DrmModeGetPlaneRes>(), 16, "DrmModeGetPlaneRes");
    assert_eq!(size_of::<DrmModeGetEncoder>(), 20, "DrmModeGetEncoder");
    assert_eq!(size_of::<DrmModeGetConnector>(), 80, "DrmModeGetConnector");
    assert_eq!(size_of::<DrmModePropertyEnum>(), 40, "DrmModePropertyEnum");
    assert_eq!(size_of::<DrmModeGetProperty>(), 64, "DrmModeGetProperty");
    assert_eq!(
        size_of::<DrmModeConnectorSetProperty>(),
        16,
        "DrmModeConnectorSetProperty"
    );
    assert_eq!(
        size_of::<DrmModeObjGetProperties>(),
        32,
        "DrmModeObjGetProperties"
    );
    assert_eq!(
        size_of::<DrmModeObjSetProperty>(),
        24,
        "DrmModeObjSetProperty"
    );
    assert_eq!(size_of::<DrmModeGetBlob>(), 16, "DrmModeGetBlob");
    assert_eq!(size_of::<DrmModeFbCmd>(), 28, "DrmModeFbCmd");
    assert_eq!(size_of::<DrmModeFbCmd2>(), 104, "DrmModeFbCmd2");
    assert_eq!(size_of::<DrmModeCursor>(), 28, "DrmModeCursor");
    assert_eq!(size_of::<DrmModeCursor2>(), 36, "DrmModeCursor2");
    assert_eq!(size_of::<DrmColorCtm>(), 72, "DrmColorCtm");
    assert_eq!(size_of::<DrmColorLut>(), 8, "DrmColorLut");
    assert_eq!(
        size_of::<HdrMetadataInfoframe>(),
        26,
        "HdrMetadataInfoframe"
    );
    assert_eq!(size_of::<HdrOutputMetadata>(), 32, "HdrOutputMetadata");
    assert_eq!(size_of::<DrmModeCrtcPageFlip>(), 24, "DrmModeCrtcPageFlip");
    assert_eq!(
        size_of::<DrmModeCrtcPageFlipTarget>(),
        24,
        "DrmModeCrtcPageFlipTarget"
    );
    assert_eq!(size_of::<DrmModeCreateDumb>(), 32, "DrmModeCreateDumb");
    assert_eq!(size_of::<DrmModeMapDumb>(), 16, "DrmModeMapDumb");
    assert_eq!(size_of::<DrmModeDestroyDumb>(), 4, "DrmModeDestroyDumb");
    assert_eq!(size_of::<DrmModeAtomic>(), 56, "DrmModeAtomic");
    assert_eq!(
        size_of::<DrmFormatModifierBlob>(),
        24,
        "DrmFormatModifierBlob"
    );
    assert_eq!(size_of::<DrmFormatModifier>(), 24, "DrmFormatModifier");
    assert_eq!(size_of::<DrmModeCreateBlob>(), 16, "DrmModeCreateBlob");
    assert_eq!(size_of::<DrmModeDestroyBlob>(), 4, "DrmModeDestroyBlob");
    assert_eq!(size_of::<DrmModeCreateLease>(), 24, "DrmModeCreateLease");
    assert_eq!(size_of::<DrmModeListLessees>(), 16, "DrmModeListLessees");
    assert_eq!(size_of::<DrmModeGetLease>(), 16, "DrmModeGetLease");
    assert_eq!(size_of::<DrmModeRevokeLease>(), 4, "DrmModeRevokeLease");
    assert_eq!(size_of::<DrmModeRect>(), 16, "DrmModeRect");
    assert_eq!(size_of::<DrmModeClosefb>(), 8, "DrmModeClosefb");
}

#[test]
fn struct_field_offsets_match_the_uapi_headers() {
    assert_eq!(offset_of!(DrmModeCrtc, mode), 36, "DrmModeCrtc.mode");
    assert_eq!(
        offset_of!(DrmModeModeInfo, name),
        36,
        "DrmModeModeInfo.name"
    );
    assert_eq!(
        offset_of!(DrmModeModeInfo, vrefresh),
        24,
        "DrmModeModeInfo.vrefresh"
    );
    assert_eq!(
        offset_of!(DrmModeGetConnector, encoder_id),
        44,
        "DrmModeGetConnector.encoder_id"
    );
    assert_eq!(
        offset_of!(DrmModeGetConnector, subpixel),
        72,
        "DrmModeGetConnector.subpixel"
    );
    assert_eq!(
        offset_of!(DrmModeFbCmd2, modifier),
        72,
        "DrmModeFbCmd2.modifier"
    );
    assert_eq!(
        offset_of!(DrmModeFbCmd2, handles),
        20,
        "DrmModeFbCmd2.handles"
    );
    assert_eq!(
        offset_of!(DrmModeAtomic, user_data),
        48,
        "DrmModeAtomic.user_data"
    );
    assert_eq!(
        offset_of!(DrmEventVblank, sequence),
        24,
        "DrmEventVblank.sequence"
    );
    assert_eq!(
        offset_of!(DrmEventVblank, crtc_id),
        28,
        "DrmEventVblank.crtc_id"
    );
    assert_eq!(
        offset_of!(DrmEventCrtcSequence, sequence),
        24,
        "DrmEventCrtcSequence.sequence"
    );
    assert_eq!(
        offset_of!(DrmFormatModifier, modifier),
        16,
        "DrmFormatModifier.modifier"
    );
    assert_eq!(
        offset_of!(DrmModeGetProperty, name),
        24,
        "DrmModeGetProperty.name"
    );
    assert_eq!(
        offset_of!(DrmModeGetProperty, count_values),
        56,
        "DrmModeGetProperty.count_values"
    );
    assert_eq!(
        offset_of!(HdrOutputMetadata, hdmi_metadata_type1),
        4,
        "HdrOutputMetadata.hdmi_metadata_type1"
    );
    assert_eq!(offset_of!(DrmVersion, name), 24, "DrmVersion.name");
    assert_eq!(offset_of!(DrmVersion, desc_len), 48, "DrmVersion.desc_len");
}

#[test]
fn ioctl_numbers_match_the_uapi_headers() {
    assert_eq!(DRM_IOCTL_VERSION as u32, 0xc0406400, "DRM_IOCTL_VERSION");
    assert_eq!(
        DRM_IOCTL_GET_MAGIC as u32, 0x80046402,
        "DRM_IOCTL_GET_MAGIC"
    );
    assert_eq!(
        DRM_IOCTL_GEM_CLOSE as u32, 0x40086409,
        "DRM_IOCTL_GEM_CLOSE"
    );
    assert_eq!(DRM_IOCTL_GET_CAP as u32, 0xc010640c, "DRM_IOCTL_GET_CAP");
    assert_eq!(
        DRM_IOCTL_SET_CLIENT_CAP as u32, 0x4010640d,
        "DRM_IOCTL_SET_CLIENT_CAP"
    );
    assert_eq!(
        DRM_IOCTL_AUTH_MAGIC as u32, 0x40046411,
        "DRM_IOCTL_AUTH_MAGIC"
    );
    assert_eq!(
        DRM_IOCTL_SET_MASTER as u32, 0x0000641e,
        "DRM_IOCTL_SET_MASTER"
    );
    assert_eq!(
        DRM_IOCTL_DROP_MASTER as u32, 0x0000641f,
        "DRM_IOCTL_DROP_MASTER"
    );
    assert_eq!(
        DRM_IOCTL_PRIME_HANDLE_TO_FD as u32, 0xc00c642d,
        "DRM_IOCTL_PRIME_HANDLE_TO_FD"
    );
    assert_eq!(
        DRM_IOCTL_PRIME_FD_TO_HANDLE as u32, 0xc00c642e,
        "DRM_IOCTL_PRIME_FD_TO_HANDLE"
    );
    assert_eq!(
        DRM_IOCTL_CRTC_GET_SEQUENCE as u32, 0xc018643b,
        "DRM_IOCTL_CRTC_GET_SEQUENCE"
    );
    assert_eq!(
        DRM_IOCTL_CRTC_QUEUE_SEQUENCE as u32, 0xc018643c,
        "DRM_IOCTL_CRTC_QUEUE_SEQUENCE"
    );
    assert_eq!(
        DRM_IOCTL_MODE_GETRESOURCES as u32, 0xc04064a0,
        "DRM_IOCTL_MODE_GETRESOURCES"
    );
    assert_eq!(
        DRM_IOCTL_MODE_GETCRTC as u32, 0xc06864a1,
        "DRM_IOCTL_MODE_GETCRTC"
    );
    assert_eq!(
        DRM_IOCTL_MODE_SETCRTC as u32, 0xc06864a2,
        "DRM_IOCTL_MODE_SETCRTC"
    );
    assert_eq!(
        DRM_IOCTL_MODE_CURSOR as u32, 0xc01c64a3,
        "DRM_IOCTL_MODE_CURSOR"
    );
    assert_eq!(
        DRM_IOCTL_MODE_GETENCODER as u32, 0xc01464a6,
        "DRM_IOCTL_MODE_GETENCODER"
    );
    assert_eq!(
        DRM_IOCTL_MODE_GETCONNECTOR as u32, 0xc05064a7,
        "DRM_IOCTL_MODE_GETCONNECTOR"
    );
    assert_eq!(
        DRM_IOCTL_MODE_GETPROPERTY as u32, 0xc04064aa,
        "DRM_IOCTL_MODE_GETPROPERTY"
    );
    assert_eq!(
        DRM_IOCTL_MODE_SETPROPERTY as u32, 0xc01064ab,
        "DRM_IOCTL_MODE_SETPROPERTY"
    );
    assert_eq!(
        DRM_IOCTL_MODE_GETPROPBLOB as u32, 0xc01064ac,
        "DRM_IOCTL_MODE_GETPROPBLOB"
    );
    assert_eq!(
        DRM_IOCTL_MODE_ADDFB as u32, 0xc01c64ae,
        "DRM_IOCTL_MODE_ADDFB"
    );
    assert_eq!(
        DRM_IOCTL_MODE_RMFB as u32, 0xc00464af,
        "DRM_IOCTL_MODE_RMFB"
    );
    assert_eq!(
        DRM_IOCTL_MODE_PAGE_FLIP as u32, 0xc01864b0,
        "DRM_IOCTL_MODE_PAGE_FLIP"
    );
    assert_eq!(
        DRM_IOCTL_MODE_CREATE_DUMB as u32, 0xc02064b2,
        "DRM_IOCTL_MODE_CREATE_DUMB"
    );
    assert_eq!(
        DRM_IOCTL_MODE_MAP_DUMB as u32, 0xc01064b3,
        "DRM_IOCTL_MODE_MAP_DUMB"
    );
    assert_eq!(
        DRM_IOCTL_MODE_DESTROY_DUMB as u32, 0xc00464b4,
        "DRM_IOCTL_MODE_DESTROY_DUMB"
    );
    assert_eq!(
        DRM_IOCTL_MODE_GETPLANERESOURCES as u32, 0xc01064b5,
        "DRM_IOCTL_MODE_GETPLANERESOURCES"
    );
    assert_eq!(
        DRM_IOCTL_MODE_GETPLANE as u32, 0xc02064b6,
        "DRM_IOCTL_MODE_GETPLANE"
    );
    assert_eq!(
        DRM_IOCTL_MODE_SETPLANE as u32, 0xc03064b7,
        "DRM_IOCTL_MODE_SETPLANE"
    );
    assert_eq!(
        DRM_IOCTL_MODE_ADDFB2 as u32, 0xc06864b8,
        "DRM_IOCTL_MODE_ADDFB2"
    );
    assert_eq!(
        DRM_IOCTL_MODE_OBJ_GETPROPERTIES as u32, 0xc02064b9,
        "DRM_IOCTL_MODE_OBJ_GETPROPERTIES"
    );
    assert_eq!(
        DRM_IOCTL_MODE_OBJ_SETPROPERTY as u32, 0xc01864ba,
        "DRM_IOCTL_MODE_OBJ_SETPROPERTY"
    );
    assert_eq!(
        DRM_IOCTL_MODE_CURSOR2 as u32, 0xc02464bb,
        "DRM_IOCTL_MODE_CURSOR2"
    );
    assert_eq!(
        DRM_IOCTL_MODE_ATOMIC as u32, 0xc03864bc,
        "DRM_IOCTL_MODE_ATOMIC"
    );
    assert_eq!(
        DRM_IOCTL_MODE_CREATEPROPBLOB as u32, 0xc01064bd,
        "DRM_IOCTL_MODE_CREATEPROPBLOB"
    );
    assert_eq!(
        DRM_IOCTL_MODE_DESTROYPROPBLOB as u32, 0xc00464be,
        "DRM_IOCTL_MODE_DESTROYPROPBLOB"
    );
    assert_eq!(
        DRM_IOCTL_MODE_CREATE_LEASE as u32, 0xc01864c6,
        "DRM_IOCTL_MODE_CREATE_LEASE"
    );
    assert_eq!(
        DRM_IOCTL_MODE_LIST_LESSEES as u32, 0xc01064c7,
        "DRM_IOCTL_MODE_LIST_LESSEES"
    );
    assert_eq!(
        DRM_IOCTL_MODE_GET_LEASE as u32, 0xc01064c8,
        "DRM_IOCTL_MODE_GET_LEASE"
    );
    assert_eq!(
        DRM_IOCTL_MODE_REVOKE_LEASE as u32, 0xc00464c9,
        "DRM_IOCTL_MODE_REVOKE_LEASE"
    );
    assert_eq!(
        DRM_IOCTL_MODE_CLOSEFB as u32, 0xc00864d0,
        "DRM_IOCTL_MODE_CLOSEFB"
    );
}
