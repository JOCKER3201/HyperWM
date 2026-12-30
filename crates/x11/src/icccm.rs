// The ICCCM property layouts the window manager reads through xcb-icccm
// (`xcb_icccm_get_wm_hints_from_reply`, `xcb_icccm_get_wm_size_hints_from_reply`,
// `xcb_icccm_wm_hints_t`, `xcb_size_hints_t`), written from the ICCCM 2.0
// specification (sections 4.1.2.3 WM_NORMAL_HINTS, 4.1.2.4 WM_HINTS and
// 4.1.3.1 WM_STATE) on x11rb's `GetPropertyReply`.

//! ICCCM properties: `WM_HINTS`, `WM_NORMAL_HINTS` and `WM_STATE`.

use x11rb::protocol::xproto::{AtomEnum, GetPropertyReply};

/// `XCB_ICCCM_NUM_WM_HINTS_ELEMENTS`: the CARD32 fields of `WM_HINTS`.
pub const NUM_WM_HINTS_ELEMENTS: u32 = 9;
/// `XCB_ICCCM_NUM_WM_SIZE_HINTS_ELEMENTS`: the CARD32 fields of
/// `WM_NORMAL_HINTS` (ICCCM version 1).
pub const NUM_WM_SIZE_HINTS_ELEMENTS: u32 = 18;

/// `XCB_ICCCM_WM_HINT_*` flags of `WM_HINTS`.
pub mod wm_hint {
    pub const INPUT: i32 = 1 << 0;
    pub const STATE: i32 = 1 << 1;
    pub const ICON_PIXMAP: i32 = 1 << 2;
    pub const ICON_WINDOW: i32 = 1 << 3;
    pub const ICON_POSITION: i32 = 1 << 4;
    pub const ICON_MASK: i32 = 1 << 5;
    pub const WINDOW_GROUP: i32 = 1 << 6;
    pub const X_URGENCY: i32 = 1 << 8;
}

/// `XCB_ICCCM_SIZE_HINT_*` flags of `WM_NORMAL_HINTS`.
pub mod size_hint {
    pub const US_POSITION: u32 = 1 << 0;
    pub const US_SIZE: u32 = 1 << 1;
    pub const P_POSITION: u32 = 1 << 2;
    pub const P_SIZE: u32 = 1 << 3;
    pub const P_MIN_SIZE: u32 = 1 << 4;
    pub const P_MAX_SIZE: u32 = 1 << 5;
    pub const P_RESIZE_INC: u32 = 1 << 6;
    pub const P_ASPECT: u32 = 1 << 7;
    pub const BASE_SIZE: u32 = 1 << 8;
    pub const P_WIN_GRAVITY: u32 = 1 << 9;
}

/// `XCB_ICCCM_WM_STATE_*` values of `WM_STATE`.
pub mod wm_state {
    pub const WITHDRAWN: u32 = 0;
    pub const NORMAL: u32 = 1;
    pub const ICONIC: u32 = 3;
}

/// `xcb_icccm_wm_hints_t`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WmHints {
    pub flags: i32,
    pub input: u32,
    pub initial_state: i32,
    pub icon_pixmap: u32,
    pub icon_window: u32,
    pub icon_x: i32,
    pub icon_y: i32,
    pub icon_mask: u32,
    pub window_group: u32,
}

/// `xcb_size_hints_t`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SizeHints {
    pub flags: u32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub min_width: i32,
    pub min_height: i32,
    pub max_width: i32,
    pub max_height: i32,
    pub width_inc: i32,
    pub height_inc: i32,
    pub min_aspect_num: i32,
    pub min_aspect_den: i32,
    pub max_aspect_num: i32,
    pub max_aspect_den: i32,
    pub base_width: i32,
    pub base_height: i32,
    pub win_gravity: u32,
}

/// The CARD32 values of a format-32 property.
pub fn values32(reply: &GetPropertyReply) -> Vec<u32> {
    if reply.format != 32 {
        return Vec::new();
    }
    reply
        .value
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_ne_bytes(*c))
        .collect()
}

/// `xcb_get_property_value_length`: the value's length in bytes.
pub fn value_length(reply: &GetPropertyReply) -> usize {
    reply.value.len()
}

/// `xcb_icccm_get_wm_hints_from_reply`: `WM_HINTS` of type `WM_HINTS` and
/// format 32 with at least the 8 fields of the pre-ICCCM-1 form; a missing
/// `window_group` is `None` (ICCCM 4.1.2.4).
pub fn wm_hints_from_reply(reply: &GetPropertyReply) -> Option<WmHints> {
    if reply.type_ != u32::from(AtomEnum::WM_HINTS) || reply.format != 32 {
        return None;
    }
    let v = values32(reply);
    if (v.len() as u32) < NUM_WM_HINTS_ELEMENTS - 1 {
        return None;
    }
    Some(WmHints {
        flags: v[0] as i32,
        input: v[1],
        initial_state: v[2] as i32,
        icon_pixmap: v[3],
        icon_window: v[4],
        icon_x: v[5] as i32,
        icon_y: v[6] as i32,
        icon_mask: v[7],
        window_group: v.get(8).copied().unwrap_or(0),
    })
}

/// `xcb_icccm_get_wm_size_hints_from_reply`: `WM_NORMAL_HINTS` of type
/// `WM_SIZE_HINTS` and format 32. A short (pre-ICCCM-1, fewer than 18 fields)
/// value has no base size and no gravity: those fields are 0 and their flags
/// are cleared (ICCCM 4.1.2.3).
pub fn wm_size_hints_from_reply(reply: &GetPropertyReply) -> Option<SizeHints> {
    if reply.type_ != u32::from(AtomEnum::WM_SIZE_HINTS) || reply.format != 32 {
        return None;
    }
    let mut v = values32(reply);
    let length = v.len().min(NUM_WM_SIZE_HINTS_ELEMENTS as usize);
    v.resize(NUM_WM_SIZE_HINTS_ELEMENTS as usize, 0);

    let mut hints = SizeHints {
        flags: v[0],
        x: v[1] as i32,
        y: v[2] as i32,
        width: v[3] as i32,
        height: v[4] as i32,
        min_width: v[5] as i32,
        min_height: v[6] as i32,
        max_width: v[7] as i32,
        max_height: v[8] as i32,
        width_inc: v[9] as i32,
        height_inc: v[10] as i32,
        min_aspect_num: v[11] as i32,
        min_aspect_den: v[12] as i32,
        max_aspect_num: v[13] as i32,
        max_aspect_den: v[14] as i32,
        base_width: v[15] as i32,
        base_height: v[16] as i32,
        win_gravity: v[17],
    };

    let mut flags = size_hint::US_POSITION
        | size_hint::US_SIZE
        | size_hint::P_POSITION
        | size_hint::P_SIZE
        | size_hint::P_MIN_SIZE
        | size_hint::P_MAX_SIZE
        | size_hint::P_RESIZE_INC
        | size_hint::P_ASPECT;
    if length >= NUM_WM_SIZE_HINTS_ELEMENTS as usize {
        flags |= size_hint::BASE_SIZE | size_hint::P_WIN_GRAVITY;
    } else {
        hints.base_width = 0;
        hints.base_height = 0;
        hints.win_gravity = 0;
    }
    hints.flags &= flags;

    Some(hints)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply32(type_: u32, values: &[u32]) -> GetPropertyReply {
        GetPropertyReply {
            format: 32,
            sequence: 0,
            length: values.len() as u32,
            type_,
            bytes_after: 0,
            value_len: values.len() as u32,
            value: values.iter().flat_map(|v| v.to_ne_bytes()).collect(),
        }
    }

    #[test]
    fn wm_hints_need_the_wm_hints_type_and_eight_fields() {
        let full = reply32(35, &[wm_hint::INPUT as u32, 0, 1, 2, 3, 4, 5, 6, 7]);
        let hints = wm_hints_from_reply(&full).expect("hints");
        assert_eq!(hints.flags, wm_hint::INPUT);
        assert_eq!(hints.input, 0);
        assert_eq!(hints.window_group, 7);

        let short = reply32(35, &[0, 1, 1, 2, 3, 4, 5, 6]);
        assert_eq!(wm_hints_from_reply(&short).expect("hints").window_group, 0);

        assert!(wm_hints_from_reply(&reply32(35, &[0; 7])).is_none());
        assert!(wm_hints_from_reply(&reply32(31, &[0; 9])).is_none());
    }

    #[test]
    fn size_hints_short_form_has_no_base_size() {
        let mut values = [0u32; 18];
        values[0] = size_hint::P_MIN_SIZE | size_hint::BASE_SIZE | size_hint::P_WIN_GRAVITY;
        values[5] = 100;
        values[6] = 50;
        values[15] = 200;
        values[16] = 150;
        values[17] = 5;
        let full = wm_size_hints_from_reply(&reply32(41, &values)).expect("hints");
        assert_eq!((full.min_width, full.min_height), (100, 50));
        assert_eq!((full.base_width, full.base_height), (200, 150));
        assert_eq!(full.flags, values[0]);

        let short = wm_size_hints_from_reply(&reply32(41, &values[..15])).expect("hints");
        assert_eq!(
            (short.base_width, short.base_height, short.win_gravity),
            (0, 0, 0)
        );
        assert_eq!(short.flags, size_hint::P_MIN_SIZE);

        assert!(wm_size_hints_from_reply(&reply32(40, &values)).is_none());
    }
}
