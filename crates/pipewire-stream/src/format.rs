// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Ported from PipeWire 1.6.12 (MIT):
//   spa/include/spa/param/video/raw-utils.h (spa_format_video_raw_parse)
//   spa/include/spa/param/format-utils.h (spa_format_parse)
//   spa/include/spa/pod/iter.h (spa_pod_is_fixated)
// See LICENSES/pipewire-MIT.txt.
//
// PORT: the portal's params moved into the stream (its contract takes
// PORT: formats, a size and a frame rate instead of PODs), so the POD
// PORT: builders of the portal live here; a format with
// PORT: exactly one modifier is written as fixate_format writes it (the
// PORT: fixed modifier after a probe) unless VideoFormat::dont_fixate asks
// PORT: for build_format's form, more modifiers as build_format's
// PORT: DONT_FIXATE choice.
//
// Owner (fleet Picture and tools): unit pipewire-stream; docs/PICTURE.md.

//! The PODs of video formats, buffers and metadata.

use hypertk_pipewire::{Pod, PodBuilder, PodChoice, PodObject};

use crate::spa::{self, buffers, choice, format, meta, meta_param, param, prop_flag, video_format};
use crate::{BufferLayout, VideoFormat};

/// The alignment of buffer data in bytes.
pub const BUFFER_ALIGN: i32 = 16;

/// The bytes of a POD built by `build`.
fn built(build: impl FnOnce(&mut PodBuilder)) -> Pod {
    let mut builder = PodBuilder::new();
    build(&mut builder);
    let bytes = builder.finish();
    Pod::parse(&bytes)
        .map(|(pod, _)| pod)
        .expect("a POD this crate built parses")
}

/// `build_format` (more than one modifier, none, or one with
/// [`VideoFormat::dont_fixate`]) and `fixate_format` (exactly one modifier):
/// an `EnumFormat` object for `format` at `width`x`height` with frame rates
/// up to `framerate`.
pub fn enum_format(video: &VideoFormat, width: u32, height: u32, framerate: u32) -> Pod {
    built(|b| {
        let format_without_alpha = video_format::strip_alpha(video.spa_format);
        let object = b.push_object(spa::types::OBJECT_FORMAT, param::ENUM_FORMAT);
        b.prop(format::MEDIA_TYPE, 0);
        b.id(format::MEDIA_TYPE_VIDEO);
        b.prop(format::MEDIA_SUBTYPE, 0);
        b.id(format::MEDIA_SUBTYPE_RAW);
        // format: modifiers are defined only in combination with their
        // format, so the format without alpha is not announced then.
        b.prop(format::VIDEO_FORMAT, 0);
        if !video.modifiers.is_empty() || format_without_alpha == video_format::UNKNOWN {
            b.id(video.spa_format);
        } else {
            let frame = b.push_choice(choice::ENUM, 0);
            b.id(video.spa_format);
            b.id(video.spa_format);
            b.id(format_without_alpha);
            b.pop(frame);
        }
        match video.modifiers.as_slice() {
            [] => {}
            [modifier] if !video.dont_fixate => {
                // fixate_format: the implicit (fixed) modifier.
                b.prop(format::VIDEO_MODIFIER, prop_flag::MANDATORY);
                b.long(*modifier as i64);
            }
            modifiers => {
                // build_format: an enumeration of modifiers, the first one
                // as default.
                b.prop(
                    format::VIDEO_MODIFIER,
                    prop_flag::MANDATORY | prop_flag::DONT_FIXATE,
                );
                let frame = b.push_choice(choice::ENUM, 0);
                for (index, modifier) in modifiers.iter().enumerate() {
                    b.long(*modifier as i64);
                    if index == 0 {
                        b.long(*modifier as i64);
                    }
                }
                b.pop(frame);
            }
        }
        b.prop(format::VIDEO_SIZE, 0);
        b.rectangle(width, height);
        // variable framerate
        b.prop(format::VIDEO_FRAMERATE, 0);
        b.fraction(0, 1);
        b.prop(format::VIDEO_MAX_FRAMERATE, 0);
        let frame = b.push_choice(choice::RANGE, 0);
        b.fraction(framerate, 1);
        b.fraction(1, 1);
        b.fraction(framerate, 1);
        b.pop(frame);
        b.pop(object);
    })
}

/// `build_buffer`: the `Buffers` param.
pub fn buffers_param(buffer_counts: (u32, u32, u32), layout: &BufferLayout, data_type: u32) -> Pod {
    built(|b| {
        let object = b.push_object(spa::types::OBJECT_PARAM_BUFFERS, param::BUFFERS);
        b.prop(buffers::BUFFERS, 0);
        let frame = b.push_choice(choice::RANGE, 0);
        b.int(buffer_counts.0 as i32);
        b.int(buffer_counts.1 as i32);
        b.int(buffer_counts.2 as i32);
        b.pop(frame);
        b.prop(buffers::BLOCKS, 0);
        b.int(layout.blocks.max(1) as i32);
        if layout.size > 0 {
            b.prop(buffers::SIZE, 0);
            b.int(layout.size as i32);
        }
        if layout.stride > 0 {
            b.prop(buffers::STRIDE, 0);
            b.int(layout.stride as i32);
        }
        b.prop(buffers::ALIGN, 0);
        b.int(BUFFER_ALIGN);
        b.prop(buffers::DATA_TYPE, 0);
        let frame = b.push_choice(choice::FLAGS, 0);
        b.int(data_type as i32);
        b.pop(frame);
        b.pop(object);
    })
}

/// A `Meta` param of `meta_type` with a fixed size.
pub fn meta_param(meta_type: u32, size: u32) -> Pod {
    built(|b| {
        let object = b.push_object(spa::types::OBJECT_PARAM_META, param::META);
        b.prop(meta_param::TYPE, 0);
        b.id(meta_type);
        b.prop(meta_param::SIZE, 0);
        b.int(size as i32);
        b.pop(object);
    })
}

/// The `Meta` param of `VideoDamage`: room for one to four regions,
/// default four.
pub fn damage_meta_param() -> Pod {
    built(|b| {
        let object = b.push_object(spa::types::OBJECT_PARAM_META, param::META);
        b.prop(meta_param::TYPE, 0);
        b.id(meta::VIDEO_DAMAGE);
        b.prop(meta_param::SIZE, 0);
        let frame = b.push_choice(choice::RANGE, 0);
        b.int((meta::REGION_SIZE * 4) as i32);
        b.int(meta::REGION_SIZE as i32);
        b.int((meta::REGION_SIZE * 4) as i32);
        b.pop(frame);
        b.pop(object);
    })
}

/// The params the portal sets once the format is fixed:
/// `Buffers`, then `Meta` of `Header`, `VideoTransform` and `VideoDamage`.
pub fn buffer_params(
    buffer_counts: (u32, u32, u32),
    layout: &BufferLayout,
    data_type: u32,
) -> Vec<Pod> {
    vec![
        buffers_param(buffer_counts, layout, data_type),
        meta_param(meta::HEADER, meta::HEADER_SIZE),
        meta_param(meta::VIDEO_TRANSFORM, meta::VIDEO_TRANSFORM_SIZE),
        damage_meta_param(),
    ]
}

/// A `Format` as `spa_format_video_raw_parse` reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawVideoFormat {
    /// `SPA_FORMAT_mediaType`.
    pub media_type: u32,
    /// `SPA_FORMAT_mediaSubtype`.
    pub media_subtype: u32,
    /// `SPA_FORMAT_VIDEO_format`.
    pub format: u32,
    /// Whether a modifier property is present (dmabufs).
    pub has_modifier: bool,
    /// The modifier (the choice's default when not fixed).
    pub modifier: u64,
    /// The modifier property carries `SPA_POD_PROP_FLAG_DONT_FIXATE`.
    pub dont_fixate: bool,
    /// The values of a modifier choice (the default included first), as
    /// `SPA_POD_CHOICE_VALUES` gives them.
    pub modifier_choice: Vec<u64>,
    /// `SPA_FORMAT_VIDEO_size`.
    pub size: (u32, u32),
    /// `SPA_FORMAT_VIDEO_framerate`.
    pub framerate: (u32, u32),
    /// `SPA_FORMAT_VIDEO_maxFramerate`.
    pub max_framerate: (u32, u32),
}

/// The fixed value of a property: itself, or the default of a choice.
fn value(pod: &Pod) -> &Pod {
    match pod {
        Pod::Choice(PodChoice { items, .. }) => items.first().unwrap_or(pod),
        other => other,
    }
}

/// `spa_format_parse` and `spa_format_video_raw_parse`.
pub fn parse_raw_video(object: &PodObject) -> RawVideoFormat {
    let mut parsed = RawVideoFormat::default();
    for property in &object.properties {
        let fixed = value(&property.value);
        match property.key {
            format::MEDIA_TYPE => parsed.media_type = fixed.as_id().unwrap_or(0),
            format::MEDIA_SUBTYPE => parsed.media_subtype = fixed.as_id().unwrap_or(0),
            format::VIDEO_FORMAT => parsed.format = fixed.as_id().unwrap_or(0),
            format::VIDEO_MODIFIER => {
                parsed.has_modifier = true;
                parsed.dont_fixate = property.flags & prop_flag::DONT_FIXATE != 0;
                if let Pod::Long(value) = fixed {
                    parsed.modifier = *value as u64;
                }
                if let Pod::Choice(choice) = &property.value {
                    parsed.modifier_choice = choice
                        .items
                        .iter()
                        .filter_map(|item| match item {
                            Pod::Long(value) => Some(*value as u64),
                            _ => None,
                        })
                        .collect();
                }
            }
            format::VIDEO_SIZE => {
                if let Pod::Rectangle { width, height } = fixed {
                    parsed.size = (*width, *height);
                }
            }
            format::VIDEO_FRAMERATE => {
                if let Pod::Fraction { num, denom } = fixed {
                    parsed.framerate = (*num, *denom);
                }
            }
            format::VIDEO_MAX_FRAMERATE => {
                if let Pod::Fraction { num, denom } = fixed {
                    parsed.max_framerate = (*num, *denom);
                }
            }
            _ => {}
        }
    }
    parsed
}

/// `spa_pod_is_fixated`: no property holds a choice other than `None`.
pub fn is_fixated(object: &PodObject) -> bool {
    !object.properties.iter().any(|property| {
        matches!(&property.value, Pod::Choice(choice) if choice.choice_type != choice::NONE)
    })
}

/// The bytes per pixel of the first plane of a DRM format, for the
/// default stride of memfd buffers (0 when unknown).
pub fn bytes_per_pixel(drm_format: u32) -> u32 {
    const fn fourcc(code: &[u8; 4]) -> u32 {
        (code[0] as u32) | (code[1] as u32) << 8 | (code[2] as u32) << 16 | (code[3] as u32) << 24
    }
    match drm_format {
        f if f == fourcc(b"AR24")
            || f == fourcc(b"XR24")
            || f == fourcc(b"RA24")
            || f == fourcc(b"RX24")
            || f == fourcc(b"AB24")
            || f == fourcc(b"XB24")
            || f == fourcc(b"BA24")
            || f == fourcc(b"BX24")
            || f == fourcc(b"XR30")
            || f == fourcc(b"XB30")
            || f == fourcc(b"RX30")
            || f == fourcc(b"BX30")
            || f == fourcc(b"AR30")
            || f == fourcc(b"AB30")
            || f == fourcc(b"RA30")
            || f == fourcc(b"BA30") =>
        {
            4
        }
        f if f == fourcc(b"BG24") || f == fourcc(b"RG24") => 3,
        f if f == fourcc(b"NV12") => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spa::video_format::{BGRA, BGRX};

    fn prop(pod: &Pod, key: u32) -> &hypertk_pipewire::PodProperty {
        pod.as_object()
            .unwrap()
            .properties
            .iter()
            .find(|property| property.key == key)
            .unwrap()
    }

    #[test]
    fn shm_format_offers_the_format_without_alpha() {
        // build_format with modifier_count 0: format is an enum choice of
        // (format, format, format_without_alpha), no modifier property.
        let pod = enum_format(
            &VideoFormat {
                drm_format: 0x3432_5241,
                spa_format: BGRA,
                modifiers: Vec::new(),
                dont_fixate: false,
            },
            1920,
            1080,
            60,
        );
        let object = pod.as_object().unwrap();
        assert_eq!(object.object_type, spa::types::OBJECT_FORMAT);
        assert_eq!(object.object_id, param::ENUM_FORMAT);
        match &prop(&pod, format::VIDEO_FORMAT).value {
            Pod::Choice(choice) => {
                assert_eq!(choice.choice_type, choice::ENUM);
                assert_eq!(
                    choice.items,
                    vec![Pod::Id(BGRA), Pod::Id(BGRA), Pod::Id(BGRX)]
                );
            }
            other => panic!("format {other:?}"),
        }
        assert!(object.get(format::VIDEO_MODIFIER).is_none());
        assert_eq!(
            prop(&pod, format::VIDEO_SIZE).value,
            Pod::Rectangle {
                width: 1920,
                height: 1080
            }
        );
        assert_eq!(
            prop(&pod, format::VIDEO_FRAMERATE).value,
            Pod::Fraction { num: 0, denom: 1 }
        );
        match &prop(&pod, format::VIDEO_MAX_FRAMERATE).value {
            Pod::Choice(choice) => {
                assert_eq!(choice.choice_type, choice::RANGE);
                assert_eq!(
                    choice.items,
                    vec![
                        Pod::Fraction { num: 60, denom: 1 },
                        Pod::Fraction { num: 1, denom: 1 },
                        Pod::Fraction { num: 60, denom: 1 }
                    ]
                );
            }
            other => panic!("max framerate {other:?}"),
        }
        assert!(!is_fixated(object));
    }

    #[test]
    fn dmabuf_format_enumerates_modifiers() {
        // build_format: the modifier property is MANDATORY | DONT_FIXATE,
        // an enum choice with the first modifier twice (default + value).
        let pod = enum_format(
            &VideoFormat {
                drm_format: 0x3432_5241,
                spa_format: BGRA,
                modifiers: vec![7, 0],
                dont_fixate: true,
            },
            64,
            32,
            30,
        );
        assert_eq!(prop(&pod, format::VIDEO_FORMAT).value, Pod::Id(BGRA));
        let modifier = prop(&pod, format::VIDEO_MODIFIER);
        assert_eq!(
            modifier.flags,
            prop_flag::MANDATORY | prop_flag::DONT_FIXATE
        );
        match &modifier.value {
            Pod::Choice(choice) => {
                assert_eq!(choice.choice_type, choice::ENUM);
                assert_eq!(choice.items, vec![Pod::Long(7), Pod::Long(7), Pod::Long(0)]);
            }
            other => panic!("modifier {other:?}"),
        }
    }

    #[test]
    fn one_modifier_is_fixed() {
        // fixate_format: a plain Long with MANDATORY only.
        let pod = enum_format(
            &VideoFormat {
                drm_format: 0x3432_5241,
                spa_format: BGRA,
                modifiers: vec![0x0100_0000_0000_0001],
                dont_fixate: false,
            },
            64,
            32,
            30,
        );
        let modifier = prop(&pod, format::VIDEO_MODIFIER);
        assert_eq!(modifier.flags, prop_flag::MANDATORY);
        assert_eq!(modifier.value, Pod::Long(0x0100_0000_0000_0001));
    }

    #[test]
    fn one_modifier_left_to_the_producer_is_an_enumeration() {
        // build_format with modifier_count 1 (the portal):
        // the format alone, the modifier MANDATORY | DONT_FIXATE as an enum
        // choice of the default and the one value.
        let pod = enum_format(
            &VideoFormat {
                drm_format: 0x3432_5241,
                spa_format: BGRA,
                modifiers: vec![0x0100_0000_0000_0001],
                dont_fixate: true,
            },
            64,
            32,
            30,
        );
        assert_eq!(prop(&pod, format::VIDEO_FORMAT).value, Pod::Id(BGRA));
        let modifier = prop(&pod, format::VIDEO_MODIFIER);
        assert_eq!(
            modifier.flags,
            prop_flag::MANDATORY | prop_flag::DONT_FIXATE
        );
        match &modifier.value {
            Pod::Choice(choice) => {
                assert_eq!(choice.choice_type, choice::ENUM);
                assert_eq!(
                    choice.items,
                    vec![
                        Pod::Long(0x0100_0000_0000_0001),
                        Pod::Long(0x0100_0000_0000_0001)
                    ]
                );
            }
            other => panic!("modifier {other:?}"),
        }
        assert!(!is_fixated(pod.as_object().unwrap()));
    }

    #[test]
    fn buffers_param_matches_build_buffer() {
        let pod = buffers_param(
            (4, 2, 32),
            &BufferLayout {
                blocks: 1,
                size: 1024,
                stride: 256,
            },
            1 << spa::data::MEM_FD,
        );
        let object = pod.as_object().unwrap();
        assert_eq!(object.object_type, spa::types::OBJECT_PARAM_BUFFERS);
        let keys: Vec<u32> = object.properties.iter().map(|p| p.key).collect();
        assert_eq!(
            keys,
            vec![
                buffers::BUFFERS,
                buffers::BLOCKS,
                buffers::SIZE,
                buffers::STRIDE,
                buffers::ALIGN,
                buffers::DATA_TYPE
            ]
        );
        assert_eq!(object.get(buffers::ALIGN), Some(&Pod::Int(16)));
        match object.get(buffers::DATA_TYPE).unwrap() {
            Pod::Choice(choice) => {
                assert_eq!(choice.choice_type, choice::FLAGS);
                assert_eq!(choice.items, vec![Pod::Int(4)]);
            }
            other => panic!("data type {other:?}"),
        }
        // dmabufs: no size and stride.
        let pod = buffers_param(
            (4, 2, 32),
            &BufferLayout::default(),
            1 << spa::data::DMA_BUF,
        );
        let keys: Vec<u32> = pod
            .as_object()
            .unwrap()
            .properties
            .iter()
            .map(|p| p.key)
            .collect();
        assert_eq!(
            keys,
            vec![
                buffers::BUFFERS,
                buffers::BLOCKS,
                buffers::ALIGN,
                buffers::DATA_TYPE
            ]
        );
    }

    #[test]
    fn metas_follow_the_portal() {
        let params = buffer_params((4, 2, 32), &BufferLayout::default(), 8);
        assert_eq!(params.len(), 4);
        let header = params[1].as_object().unwrap();
        assert_eq!(header.get(meta_param::TYPE), Some(&Pod::Id(meta::HEADER)));
        assert_eq!(header.get(meta_param::SIZE), Some(&Pod::Int(32)));
        let transform = params[2].as_object().unwrap();
        assert_eq!(transform.get(meta_param::SIZE), Some(&Pod::Int(4)));
        let damage = params[3].as_object().unwrap();
        match damage.get(meta_param::SIZE).unwrap() {
            Pod::Choice(choice) => {
                assert_eq!(choice.items, vec![Pod::Int(64), Pod::Int(16), Pod::Int(64)])
            }
            other => panic!("damage size {other:?}"),
        }
    }

    #[test]
    fn parse_reads_fixed_and_dont_fixate_formats() {
        let pod = built(|b| {
            let object = b.push_object(spa::types::OBJECT_FORMAT, param::FORMAT);
            b.prop(format::MEDIA_TYPE, 0);
            b.id(format::MEDIA_TYPE_VIDEO);
            b.prop(format::MEDIA_SUBTYPE, 0);
            b.id(format::MEDIA_SUBTYPE_RAW);
            b.prop(format::VIDEO_FORMAT, 0);
            b.id(BGRX);
            b.prop(
                format::VIDEO_MODIFIER,
                prop_flag::MANDATORY | prop_flag::DONT_FIXATE,
            );
            let frame = b.push_choice(choice::ENUM, 0);
            b.long(5);
            b.long(5);
            b.long(6);
            b.pop(frame);
            b.prop(format::VIDEO_SIZE, 0);
            b.rectangle(640, 480);
            b.prop(format::VIDEO_MAX_FRAMERATE, 0);
            b.fraction(30, 1);
            b.pop(object);
        });
        let object = pod.as_object().unwrap();
        let parsed = parse_raw_video(object);
        assert_eq!(parsed.format, BGRX);
        assert!(parsed.has_modifier);
        assert!(parsed.dont_fixate);
        assert_eq!(parsed.modifier_choice, vec![5, 5, 6]);
        assert_eq!(parsed.size, (640, 480));
        assert_eq!(parsed.max_framerate, (30, 1));
        assert!(!is_fixated(object));
    }

    #[test]
    fn bytes_per_pixel_of_common_formats() {
        // DRM_FORMAT_XRGB8888 is fourcc_code('X', 'R', '2', '4').
        assert_eq!(bytes_per_pixel(0x3432_5258), 4);
        assert_eq!(bytes_per_pixel(0x3432_4742), 3);
        assert_eq!(bytes_per_pixel(0), 0);
    }
}
