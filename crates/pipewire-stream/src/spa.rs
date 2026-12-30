// Ported from PipeWire 1.6.12 (MIT):
//   spa/include/spa/utils/type.h, spa/include/spa/utils/defs.h
//   spa/include/spa/param/param.h, spa/include/spa/param/buffers.h,
//   spa/include/spa/param/format.h, spa/include/spa/param/latency.h,
//   spa/include/spa/param/video/raw.h
//   spa/include/spa/buffer/buffer.h, spa/include/spa/buffer/meta.h
//   spa/include/spa/node/node.h, spa/include/spa/node/io.h,
//   spa/include/spa/node/command.h, spa/include/spa/node/event.h
//   spa/include/spa/pod/pod.h (property flags)
//   spa/include/spa/debug/types.h (the names in error messages)
// See LICENSES/pipewire-MIT.txt.
//
// PORT: only the constants the stream and its client node use; the names
// PORT: of the type tables are kept for the parameter ids that appear in
// PORT: error messages sent to the daemon.
// PORT: spa_strerror is a fixed table of the errno values the client node
// PORT: reports (glibc's wording), so the messages are the same on musl.
//
// Owner (fleet Picture and tools): unit pipewire-stream; docs/PICTURE.md.

//! SPA's constants as the stream uses them.

/// `SPA_ID_INVALID`.
pub const ID_INVALID: u32 = 0xffff_ffff;

/// `enum spa_direction`.
pub mod direction {
    /// `SPA_DIRECTION_INPUT`.
    pub const INPUT: u32 = 0;
    /// `SPA_DIRECTION_OUTPUT`.
    pub const OUTPUT: u32 = 1;
}

/// `SPA_TYPE_*` (`utils/type.h`).
pub mod types {
    /// `SPA_TYPE_EVENT_Node`.
    pub const EVENT_NODE: u32 = 0x20002;
    /// `SPA_TYPE_COMMAND_Node`.
    pub const COMMAND_NODE: u32 = 0x30002;
    /// `SPA_TYPE_OBJECT_Format`.
    pub const OBJECT_FORMAT: u32 = 0x40003;
    /// `SPA_TYPE_OBJECT_ParamBuffers`.
    pub const OBJECT_PARAM_BUFFERS: u32 = 0x40004;
    /// `SPA_TYPE_OBJECT_ParamMeta`.
    pub const OBJECT_PARAM_META: u32 = 0x40005;
    /// `SPA_TYPE_OBJECT_ParamIO`.
    pub const OBJECT_PARAM_IO: u32 = 0x40006;
    /// `SPA_TYPE_OBJECT_ParamLatency`.
    pub const OBJECT_PARAM_LATENCY: u32 = 0x4000b;
}

/// `enum spa_param_type`.
pub mod param {
    /// `SPA_PARAM_Invalid`.
    pub const INVALID: u32 = 0;
    /// `SPA_PARAM_PropInfo`.
    pub const PROP_INFO: u32 = 1;
    /// `SPA_PARAM_Props`.
    pub const PROPS: u32 = 2;
    /// `SPA_PARAM_EnumFormat`.
    pub const ENUM_FORMAT: u32 = 3;
    /// `SPA_PARAM_Format`.
    pub const FORMAT: u32 = 4;
    /// `SPA_PARAM_Buffers`.
    pub const BUFFERS: u32 = 5;
    /// `SPA_PARAM_Meta`.
    pub const META: u32 = 6;
    /// `SPA_PARAM_IO`.
    pub const IO: u32 = 7;
    /// `SPA_PARAM_Latency`.
    pub const LATENCY: u32 = 15;
    /// `SPA_PARAM_ProcessLatency`.
    pub const PROCESS_LATENCY: u32 = 16;
    /// `SPA_PARAM_Tag`.
    pub const TAG: u32 = 17;
    /// `SPA_PARAM_Capability`.
    pub const CAPABILITY: u32 = 19;
    /// `SPA_PARAM_PeerCapability`.
    pub const PEER_CAPABILITY: u32 = 20;

    /// `SPA_PARAM_INFO_SERIAL`.
    pub const INFO_SERIAL: u32 = 1 << 0;
    /// `SPA_PARAM_INFO_READ`.
    pub const INFO_READ: u32 = 1 << 1;
    /// `SPA_PARAM_INFO_WRITE`.
    pub const INFO_WRITE: u32 = 1 << 2;
    /// `SPA_PARAM_INFO_READWRITE`.
    pub const INFO_READWRITE: u32 = INFO_READ | INFO_WRITE;

    /// `spa_debug_type_find_name(spa_type_param, id)`.
    pub fn name(id: u32) -> String {
        let short = match id {
            INVALID => "Invalid",
            PROP_INFO => "PropInfo",
            PROPS => "Props",
            ENUM_FORMAT => "EnumFormat",
            FORMAT => "Format",
            BUFFERS => "Buffers",
            META => "Meta",
            IO => "IO",
            8 => "EnumProfile",
            9 => "Profile",
            10 => "EnumPortConfig",
            11 => "PortConfig",
            12 => "EnumRoute",
            13 => "Route",
            14 => "Control",
            LATENCY => "Latency",
            PROCESS_LATENCY => "ProcessLatency",
            TAG => "Tag",
            18 => "PeerEnumFormat",
            CAPABILITY => "Capability",
            PEER_CAPABILITY => "PeerCapability",
            _ => return "(null)".to_string(),
        };
        format!("Spa:Enum:ParamId:{short}")
    }
}

/// `enum spa_param_buffers`.
pub mod buffers {
    /// `SPA_PARAM_BUFFERS_buffers`.
    pub const BUFFERS: u32 = 1;
    /// `SPA_PARAM_BUFFERS_blocks`.
    pub const BLOCKS: u32 = 2;
    /// `SPA_PARAM_BUFFERS_size`.
    pub const SIZE: u32 = 3;
    /// `SPA_PARAM_BUFFERS_stride`.
    pub const STRIDE: u32 = 4;
    /// `SPA_PARAM_BUFFERS_align`.
    pub const ALIGN: u32 = 5;
    /// `SPA_PARAM_BUFFERS_dataType`.
    pub const DATA_TYPE: u32 = 6;
}

/// `enum spa_param_meta`.
pub mod meta_param {
    /// `SPA_PARAM_META_type`.
    pub const TYPE: u32 = 1;
    /// `SPA_PARAM_META_size`.
    pub const SIZE: u32 = 2;
}

/// `enum spa_param_io`.
pub mod io_param {
    /// `SPA_PARAM_IO_id`.
    pub const ID: u32 = 1;
    /// `SPA_PARAM_IO_size`.
    pub const SIZE: u32 = 2;
}

/// `enum spa_param_latency`.
pub mod latency {
    /// `SPA_PARAM_LATENCY_direction`.
    pub const DIRECTION: u32 = 1;
}

/// `enum spa_format` (the keys the video formats use).
pub mod format {
    /// `SPA_FORMAT_mediaType`.
    pub const MEDIA_TYPE: u32 = 1;
    /// `SPA_FORMAT_mediaSubtype`.
    pub const MEDIA_SUBTYPE: u32 = 2;
    /// `SPA_FORMAT_VIDEO_format`.
    pub const VIDEO_FORMAT: u32 = 0x20001;
    /// `SPA_FORMAT_VIDEO_modifier`.
    pub const VIDEO_MODIFIER: u32 = 0x20002;
    /// `SPA_FORMAT_VIDEO_size`.
    pub const VIDEO_SIZE: u32 = 0x20003;
    /// `SPA_FORMAT_VIDEO_framerate`.
    pub const VIDEO_FRAMERATE: u32 = 0x20004;
    /// `SPA_FORMAT_VIDEO_maxFramerate`.
    pub const VIDEO_MAX_FRAMERATE: u32 = 0x20005;

    /// `SPA_MEDIA_TYPE_video`.
    pub const MEDIA_TYPE_VIDEO: u32 = 2;
    /// `SPA_MEDIA_SUBTYPE_raw`.
    pub const MEDIA_SUBTYPE_RAW: u32 = 1;
}

/// `enum spa_video_format`, the values the portal maps
/// DRM fourccs to. The enum counts from `UNKNOWN = 0`, `ENCODED = 1`,
/// `I420 = 2` in declaration order (`param/video/raw.h`).
pub mod video_format {
    /// `SPA_VIDEO_FORMAT_UNKNOWN`.
    pub const UNKNOWN: u32 = 0;
    /// `SPA_VIDEO_FORMAT_RGBx`.
    pub const RGBX: u32 = 7;
    /// `SPA_VIDEO_FORMAT_BGRx`.
    pub const BGRX: u32 = 8;
    /// `SPA_VIDEO_FORMAT_xRGB`.
    pub const XRGB: u32 = 9;
    /// `SPA_VIDEO_FORMAT_xBGR`.
    pub const XBGR: u32 = 10;
    /// `SPA_VIDEO_FORMAT_RGBA`.
    pub const RGBA: u32 = 11;
    /// `SPA_VIDEO_FORMAT_BGRA`.
    pub const BGRA: u32 = 12;
    /// `SPA_VIDEO_FORMAT_ARGB`.
    pub const ARGB: u32 = 13;
    /// `SPA_VIDEO_FORMAT_ABGR`.
    pub const ABGR: u32 = 14;
    /// `SPA_VIDEO_FORMAT_BGR`.
    pub const BGR: u32 = 16;
    /// `SPA_VIDEO_FORMAT_NV12`.
    pub const NV12: u32 = 23;
    /// `SPA_VIDEO_FORMAT_xRGB_210LE`.
    pub const XRGB_210LE: u32 = 80;
    /// `SPA_VIDEO_FORMAT_xBGR_210LE`.
    pub const XBGR_210LE: u32 = 81;
    /// `SPA_VIDEO_FORMAT_RGBx_102LE`.
    pub const RGBX_102LE: u32 = 82;
    /// `SPA_VIDEO_FORMAT_BGRx_102LE`.
    pub const BGRX_102LE: u32 = 83;
    /// `SPA_VIDEO_FORMAT_ARGB_210LE`.
    pub const ARGB_210LE: u32 = 84;
    /// `SPA_VIDEO_FORMAT_ABGR_210LE`.
    pub const ABGR_210LE: u32 = 85;
    /// `SPA_VIDEO_FORMAT_RGBA_102LE`.
    pub const RGBA_102LE: u32 = 86;
    /// `SPA_VIDEO_FORMAT_BGRA_102LE`.
    pub const BGRA_102LE: u32 = 87;

    /// The format without alpha, as the portal announces it: `UNKNOWN` when
    /// the format has no alpha channel.
    pub fn strip_alpha(format: u32) -> u32 {
        match format {
            BGRA => BGRX,
            ABGR => XBGR,
            RGBA => RGBX,
            ARGB => XRGB,
            ARGB_210LE => XRGB_210LE,
            ABGR_210LE => XBGR_210LE,
            RGBA_102LE => RGBX_102LE,
            BGRA_102LE => BGRX_102LE,
            _ => UNKNOWN,
        }
    }
}

/// `enum spa_choice_type`.
pub mod choice {
    /// `SPA_CHOICE_None`.
    pub const NONE: u32 = 0;
    /// `SPA_CHOICE_Range`.
    pub const RANGE: u32 = 1;
    /// `SPA_CHOICE_Enum`.
    pub const ENUM: u32 = 3;
    /// `SPA_CHOICE_Flags`.
    pub const FLAGS: u32 = 4;
}

/// `SPA_POD_PROP_FLAG_*`.
pub mod prop_flag {
    /// `SPA_POD_PROP_FLAG_MANDATORY`.
    pub const MANDATORY: u32 = 1 << 3;
    /// `SPA_POD_PROP_FLAG_DONT_FIXATE`.
    pub const DONT_FIXATE: u32 = 1 << 4;
}

/// `enum spa_data_type` and the data flags (`buffer/buffer.h`).
pub mod data {
    /// `SPA_DATA_Invalid`.
    pub const INVALID: u32 = 0;
    /// `SPA_DATA_MemPtr`.
    pub const MEM_PTR: u32 = 1;
    /// `SPA_DATA_MemFd`.
    pub const MEM_FD: u32 = 2;
    /// `SPA_DATA_DmaBuf`.
    pub const DMA_BUF: u32 = 3;
    /// `SPA_DATA_MemId`.
    pub const MEM_ID: u32 = 4;

    /// `SPA_DATA_FLAG_READABLE`.
    pub const FLAG_READABLE: u32 = 1 << 0;
    /// `SPA_DATA_FLAG_WRITABLE`.
    pub const FLAG_WRITABLE: u32 = 1 << 1;
    /// `SPA_DATA_FLAG_MAPPABLE`.
    pub const FLAG_MAPPABLE: u32 = 1 << 3;

    /// `SPA_CHUNK_FLAG_NONE`.
    pub const CHUNK_FLAG_NONE: u32 = 0;
    /// `SPA_CHUNK_FLAG_CORRUPTED`.
    pub const CHUNK_FLAG_CORRUPTED: u32 = 1 << 0;
}

/// `enum spa_meta_type` and the sizes of the metadata structs
/// (`buffer/meta.h`).
pub mod meta {
    /// `SPA_META_Header`.
    pub const HEADER: u32 = 1;
    /// `SPA_META_VideoCrop`.
    pub const VIDEO_CROP: u32 = 2;
    /// `SPA_META_VideoDamage`.
    pub const VIDEO_DAMAGE: u32 = 3;
    /// `SPA_META_Cursor`.
    pub const CURSOR: u32 = 5;
    /// `SPA_META_Busy`.
    pub const BUSY: u32 = 7;
    /// `SPA_META_VideoTransform`.
    pub const VIDEO_TRANSFORM: u32 = 8;

    /// `sizeof(struct spa_meta_header)`: `u32 flags`, `u32 offset`,
    /// `i64 pts`, `i64 dts_offset`, `u64 seq`.
    pub const HEADER_SIZE: u32 = 32;
    /// `sizeof(struct spa_meta_region)`: `i32 x`, `i32 y`, `u32 width`,
    /// `u32 height`.
    pub const REGION_SIZE: u32 = 16;
    /// `sizeof(struct spa_meta_videotransform)`: `u32 transform`.
    pub const VIDEO_TRANSFORM_SIZE: u32 = 4;
    /// `sizeof(struct spa_meta_busy)`: `u32 flags`, `u32 count`.
    pub const BUSY_SIZE: u32 = 8;

    /// `SPA_META_HEADER_FLAG_CORRUPTED`.
    pub const HEADER_FLAG_CORRUPTED: u32 = 1 << 1;
}

/// `enum spa_io_type`, `struct spa_io_buffers` and the status bits
/// (`node/io.h`).
pub mod io {
    /// `SPA_IO_Buffers`.
    pub const BUFFERS: u32 = 1;
    /// `SPA_IO_Clock`.
    pub const CLOCK: u32 = 3;
    /// `SPA_IO_Position`.
    pub const POSITION: u32 = 7;
    /// `SPA_IO_RateMatch`.
    pub const RATE_MATCH: u32 = 8;
    /// `SPA_IO_AsyncBuffers`.
    pub const ASYNC_BUFFERS: u32 = 10;

    /// `sizeof(struct spa_io_buffers)`: `i32 status`, `u32 buffer_id`.
    pub const BUFFERS_SIZE: u32 = 8;
    /// `sizeof(struct spa_io_async_buffers)`: two `spa_io_buffers`.
    pub const ASYNC_BUFFERS_SIZE: u32 = 16;

    /// `SPA_STATUS_OK`.
    pub const STATUS_OK: i32 = 0;
    /// `SPA_STATUS_NEED_DATA`.
    pub const STATUS_NEED_DATA: i32 = 1 << 0;
    /// `SPA_STATUS_HAVE_DATA`.
    pub const STATUS_HAVE_DATA: i32 = 1 << 1;
    /// `SPA_STATUS_DRAINED`.
    pub const STATUS_DRAINED: i32 = 1 << 3;
}

/// `SPA_NODE_FLAG_*`, `SPA_PORT_FLAG_*`, the change masks and
/// `SPA_NODE_BUFFERS_FLAG_ALLOC` (`node/node.h`).
pub mod node {
    /// `SPA_NODE_CHANGE_MASK_FLAGS`.
    pub const CHANGE_MASK_FLAGS: u64 = 1 << 0;
    /// `SPA_NODE_CHANGE_MASK_PROPS`.
    pub const CHANGE_MASK_PROPS: u64 = 1 << 1;
    /// `SPA_NODE_CHANGE_MASK_PARAMS`.
    pub const CHANGE_MASK_PARAMS: u64 = 1 << 2;

    /// `SPA_NODE_FLAG_RT`.
    pub const FLAG_RT: u64 = 1 << 0;
    /// `SPA_NODE_FLAG_ASYNC`.
    pub const FLAG_ASYNC: u64 = 1 << 6;

    /// `SPA_PORT_CHANGE_MASK_FLAGS`.
    pub const PORT_CHANGE_MASK_FLAGS: u64 = 1 << 0;
    /// `SPA_PORT_CHANGE_MASK_RATE`.
    pub const PORT_CHANGE_MASK_RATE: u64 = 1 << 1;
    /// `SPA_PORT_CHANGE_MASK_PROPS`.
    pub const PORT_CHANGE_MASK_PROPS: u64 = 1 << 2;
    /// `SPA_PORT_CHANGE_MASK_PARAMS`.
    pub const PORT_CHANGE_MASK_PARAMS: u64 = 1 << 3;

    /// `SPA_PORT_FLAG_CAN_ALLOC_BUFFERS`.
    pub const PORT_FLAG_CAN_ALLOC_BUFFERS: u64 = 1 << 2;
    /// `SPA_PORT_FLAG_DYNAMIC_DATA`.
    pub const PORT_FLAG_DYNAMIC_DATA: u64 = 1 << 8;

    /// `SPA_NODE_BUFFERS_FLAG_ALLOC`.
    pub const BUFFERS_FLAG_ALLOC: u32 = 1 << 0;
}

/// `enum spa_node_command` (`node/command.h`).
pub mod command {
    /// `SPA_NODE_COMMAND_Suspend`.
    pub const SUSPEND: u32 = 0;
    /// `SPA_NODE_COMMAND_Pause`.
    pub const PAUSE: u32 = 1;
    /// `SPA_NODE_COMMAND_Start`.
    pub const START: u32 = 2;
    /// `SPA_NODE_COMMAND_Flush`.
    pub const FLUSH: u32 = 5;
}

/// `SPA_NSEC_PER_SEC`.
pub const NSEC_PER_SEC: u64 = 1_000_000_000;

/// The errno values the client node reports.
pub mod errno {
    /// `ENOENT`.
    pub const ENOENT: i32 = 2;
    /// `EIO`.
    pub const EIO: i32 = 5;
    /// `ENOMEM`.
    pub const ENOMEM: i32 = 12;
    /// `EBUSY`.
    pub const EBUSY: i32 = 16;
    /// `EEXIST`.
    pub const EEXIST: i32 = 17;
    /// `ENODEV`.
    pub const ENODEV: i32 = 19;
    /// `EINVAL`.
    pub const EINVAL: i32 = 22;
    /// `ENOSPC`.
    pub const ENOSPC: i32 = 28;
    /// `EPIPE`.
    pub const EPIPE: i32 = 32;
    /// `ENOTSUP` (`EOPNOTSUPP` on Linux).
    pub const ENOTSUP: i32 = 95;
    /// `EOVERFLOW`.
    pub const EOVERFLOW: i32 = 75;

    /// `spa_strerror(res)` of a negative errno.
    pub fn strerror(res: i32) -> String {
        let text = match -res {
            ENOENT => "No such file or directory",
            EIO => "Input/output error",
            ENOMEM => "Cannot allocate memory",
            EBUSY => "Device or resource busy",
            EEXIST => "File exists",
            ENODEV => "No such device",
            EINVAL => "Invalid argument",
            ENOSPC => "No space left on device",
            EPIPE => "Broken pipe",
            ENOTSUP => "Operation not supported",
            EOVERFLOW => "Value too large for defined data type",
            other => return format!("Unknown error {other}"),
        };
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_alpha_follows_the_portal() {
        // The eight alpha formats map to their x variants, everything else
        // to UNKNOWN.
        assert_eq!(
            video_format::strip_alpha(video_format::BGRA),
            video_format::BGRX
        );
        assert_eq!(
            video_format::strip_alpha(video_format::ARGB_210LE),
            video_format::XRGB_210LE
        );
        assert_eq!(
            video_format::strip_alpha(video_format::BGRX),
            video_format::UNKNOWN
        );
        assert_eq!(
            video_format::strip_alpha(video_format::NV12),
            video_format::UNKNOWN
        );
    }

    #[test]
    fn param_names() {
        assert_eq!(param::name(param::BUFFERS), "Spa:Enum:ParamId:Buffers");
        assert_eq!(param::name(99), "(null)");
    }

    #[test]
    fn error_texts() {
        assert_eq!(errno::strerror(-errno::ENOTSUP), "Operation not supported");
        assert_eq!(errno::strerror(-1000), "Unknown error 1000");
    }
}
