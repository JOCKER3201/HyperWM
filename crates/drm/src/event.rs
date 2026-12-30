// libdrm's event reader drmHandleEvent / drmEventContext (xf86drm.c, MIT, see
// LICENSES/libdrm-MIT.txt).

use std::io;
use std::os::fd::AsFd;

use rustix::io::{Errno, read};

use crate::uapi::*;

/// `vblank_handler` and the version 2 `page_flip_handler`:
/// `(sequence, tv_sec, tv_usec, user_data)`.
pub type DrmTimedHandler<'a> = Box<dyn FnMut(u32, u32, u32, u64) + 'a>;
/// `page_flip_handler2`: `(sequence, tv_sec, tv_usec, crtc_id, user_data)`.
pub type DrmPageFlipHandler2<'a> = Box<dyn FnMut(u32, u32, u32, u32, u64) + 'a>;
/// `sequence_handler`: `(user_data, time_ns, sequence)`.
pub type DrmSequenceHandler<'a> = Box<dyn FnMut(u64, u64, u64) + 'a>;

/// `drmEventContext`: the handlers called by [`drm_handle_event`]. The
/// `version` field of libdrm is implied by which handlers are set.
#[derive(Default)]
pub struct DrmEventContext<'a> {
    /// `vblank_handler(fd, sequence, tv_sec, tv_usec, user_data)`.
    pub vblank_handler: Option<DrmTimedHandler<'a>>,
    /// `page_flip_handler(sequence, tv_sec, tv_usec, user_data)`, version 2.
    pub page_flip_handler: Option<DrmTimedHandler<'a>>,
    /// `page_flip_handler2(sequence, tv_sec, tv_usec, crtc_id, user_data)`,
    /// version 3; preferred over `page_flip_handler`.
    pub page_flip_handler2: Option<DrmPageFlipHandler2<'a>>,
    /// `sequence_handler(user_data, time_ns, sequence)`, version 4.
    pub sequence_handler: Option<DrmSequenceHandler<'a>>,
}

fn read_unaligned<T: Copy>(bytes: &[u8]) -> Option<T> {
    if bytes.len() < std::mem::size_of::<T>() {
        return None;
    }
    // SAFETY: the slice holds at least `size_of::<T>()` bytes and `T` is a
    // plain `#[repr(C)]` integer structure, valid for any bit pattern.
    Some(unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast::<T>()) })
}

/// Dispatches the events in `buffer` (the part of the stream libdrm calls one
/// `read`). Returns an error for a malformed stream.
pub fn drm_dispatch_events(buffer: &[u8], context: &mut DrmEventContext<'_>) -> io::Result<()> {
    let header_size = std::mem::size_of::<DrmEvent>();
    let mut i = 0usize;
    while i < buffer.len() {
        let Some(header) = read_unaligned::<DrmEvent>(&buffer[i..]) else {
            return Err(io::Error::from_raw_os_error(Errno::INVAL.raw_os_error()));
        };
        let length = header.length as usize;
        if length < header_size || i + length > buffer.len() {
            return Err(io::Error::from_raw_os_error(Errno::INVAL.raw_os_error()));
        }
        let body = &buffer[i..i + length];
        match header.type_ {
            DRM_EVENT_VBLANK => {
                if let Some(handler) = context.vblank_handler.as_mut()
                    && let Some(e) = read_unaligned::<DrmEventVblank>(body)
                {
                    handler(e.sequence, e.tv_sec, e.tv_usec, e.user_data);
                }
            }
            DRM_EVENT_FLIP_COMPLETE => {
                if let Some(e) = read_unaligned::<DrmEventVblank>(body) {
                    if let Some(handler) = context.page_flip_handler2.as_mut() {
                        handler(e.sequence, e.tv_sec, e.tv_usec, e.crtc_id, e.user_data);
                    } else if let Some(handler) = context.page_flip_handler.as_mut() {
                        handler(e.sequence, e.tv_sec, e.tv_usec, e.user_data);
                    }
                }
            }
            DRM_EVENT_CRTC_SEQUENCE => {
                if let Some(handler) = context.sequence_handler.as_mut()
                    && let Some(e) = read_unaligned::<DrmEventCrtcSequence>(body)
                {
                    handler(e.user_data, e.time_ns as u64, e.sequence);
                }
            }
            _ => {}
        }
        i += length;
    }
    Ok(())
}

/// `drmHandleEvent`: reads the pending events from the DRM fd (one `read`, as
/// libdrm does) and calls the handlers. An empty read is not an error.
pub fn drm_handle_event(fd: impl AsFd, context: &mut DrmEventContext<'_>) -> io::Result<()> {
    let mut buffer = [0u8; 1024];
    let len = loop {
        match read(fd.as_fd(), &mut buffer) {
            Ok(len) => break len,
            Err(Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
        }
    };
    if len == 0 {
        return Ok(());
    }
    if len < std::mem::size_of::<DrmEvent>() {
        return Err(io::Error::from_raw_os_error(Errno::INVAL.raw_os_error()));
    }
    drm_dispatch_events(&buffer[..len], context)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn flip_event(user_data: u64, sequence: u32, crtc_id: u32) -> Vec<u8> {
        let e = DrmEventVblank {
            base: DrmEvent {
                type_: DRM_EVENT_FLIP_COMPLETE,
                length: std::mem::size_of::<DrmEventVblank>() as u32,
            },
            user_data,
            tv_sec: 12,
            tv_usec: 345,
            sequence,
            crtc_id,
        };
        struct_bytes(&e).to_vec()
    }

    #[test]
    fn page_flip_events_reach_handler2() {
        let mut stream = flip_event(0xdead_beef_0000_0001, 7, 41);
        stream.extend(flip_event(2, 8, 42));
        let seen = RefCell::new(Vec::new());
        let mut ctx = DrmEventContext {
            page_flip_handler2: Some(Box::new(|seq, sec, usec, crtc, data| {
                seen.borrow_mut().push((seq, sec, usec, crtc, data));
            })),
            ..Default::default()
        };
        drm_dispatch_events(&stream, &mut ctx).unwrap();
        drop(ctx);
        assert_eq!(
            seen.into_inner(),
            vec![(7, 12, 345, 41, 0xdead_beef_0000_0001), (8, 12, 345, 42, 2)]
        );
    }

    #[test]
    fn page_flip_falls_back_to_the_version_2_handler() {
        let seen = RefCell::new(Vec::new());
        let mut ctx = DrmEventContext {
            page_flip_handler: Some(Box::new(|seq, _, _, data| {
                seen.borrow_mut().push((seq, data))
            })),
            ..Default::default()
        };
        drm_dispatch_events(&flip_event(9, 3, 1), &mut ctx).unwrap();
        drop(ctx);
        assert_eq!(seen.into_inner(), vec![(3, 9)]);
    }

    #[test]
    fn vblank_and_sequence_events() {
        let vblank = DrmEventVblank {
            base: DrmEvent {
                type_: DRM_EVENT_VBLANK,
                length: 32,
            },
            user_data: 5,
            tv_sec: 1,
            tv_usec: 2,
            sequence: 3,
            crtc_id: 4,
        };
        let seq = DrmEventCrtcSequence {
            base: DrmEvent {
                type_: DRM_EVENT_CRTC_SEQUENCE,
                length: 32,
            },
            user_data: 6,
            time_ns: 1_000_000_007,
            sequence: 99,
        };
        let mut stream = struct_bytes(&vblank).to_vec();
        stream.extend_from_slice(struct_bytes(&seq));
        let seen = RefCell::new(Vec::new());
        let seen2 = RefCell::new(Vec::new());
        let mut ctx = DrmEventContext {
            vblank_handler: Some(Box::new(|s, sec, usec, d| {
                seen.borrow_mut().push((s, sec, usec, d))
            })),
            sequence_handler: Some(Box::new(|d, ns, s| seen2.borrow_mut().push((d, ns, s)))),
            ..Default::default()
        };
        drm_dispatch_events(&stream, &mut ctx).unwrap();
        drop(ctx);
        assert_eq!(seen.into_inner(), vec![(3, 1, 2, 5)]);
        assert_eq!(seen2.into_inner(), vec![(6, 1_000_000_007, 99)]);
    }

    #[test]
    fn unknown_events_are_skipped_and_bad_lengths_rejected() {
        let mut ctx = DrmEventContext::default();
        let unknown = DrmEvent {
            type_: 0x77,
            length: 12,
        };
        let mut stream = struct_bytes(&unknown).to_vec();
        stream.extend_from_slice(&[0, 0, 0, 0]);
        drm_dispatch_events(&stream, &mut ctx).unwrap();

        let too_short = DrmEvent {
            type_: DRM_EVENT_VBLANK,
            length: 4,
        };
        assert!(drm_dispatch_events(struct_bytes(&too_short), &mut ctx).is_err());
        let too_long = DrmEvent {
            type_: DRM_EVENT_VBLANK,
            length: 64,
        };
        assert!(drm_dispatch_events(struct_bytes(&too_long), &mut ctx).is_err());
        assert!(drm_dispatch_events(&[1, 2, 3], &mut ctx).is_err());
    }
}
