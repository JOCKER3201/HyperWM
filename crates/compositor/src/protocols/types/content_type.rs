// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - The name table is a slice of pairs (each value appears once, so the lookup by value does not depend on the order).
// - The conversion to DRM has no branch for values outside the enum, since a Rust enum cannot hold them.

use hyperwm_drm::uapi::{
    DRM_MODE_CONTENT_TYPE_CINEMA, DRM_MODE_CONTENT_TYPE_GAME, DRM_MODE_CONTENT_TYPE_GRAPHICS,
    DRM_MODE_CONTENT_TYPE_PHOTO,
};
use hyperwm_protocols::content_type_v1;
use hyperwm_utils::string::stoi::stoi;
use hyperwm_utils::string::string::is_number;

/// The content type values.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ContentType {
    #[default]
    None = 0,
    Photo = 1,
    Video = 2,
    Game = 3,
}

/// The table constant.
const TABLE: [(&str, ContentType); 4] = [
    ("none", ContentType::None),
    ("photo", ContentType::Photo),
    ("video", ContentType::Video),
    ("game", ContentType::Game),
];

/// Builds the object from the string.
pub fn from_string(name: &str) -> ContentType {
    if is_number(name, false) {
        match stoi(name) {
            Ok(n) => {
                if (0..=3).contains(&n) {
                    return match n {
                        0 => ContentType::None,
                        1 => ContentType::Photo,
                        2 => ContentType::Video,
                        _ => ContentType::Game,
                    };
                }
            }
            Err(_) => {
                crate::log!(
                    Err,
                    "content_type::from_string: invalid number {}, need to be between 0 and 3",
                    name
                );
            }
        }
    }
    match TABLE.iter().find(|(k, _)| *k == name) {
        Some((_, v)) => *v,
        None => ContentType::None,
    }
}

/// Converts the value to the string.
pub fn to_string(content_type: ContentType) -> String {
    for (k, v) in TABLE {
        if v == content_type {
            return k.to_string();
        }
    }
    String::new()
}

/// Builds the object from the wp.
pub fn from_wp(content_type: content_type_v1::WpContentTypeV1Type) -> ContentType {
    match content_type {
        content_type_v1::WpContentTypeV1Type::NONE => ContentType::None,
        content_type_v1::WpContentTypeV1Type::PHOTO => ContentType::Photo,
        content_type_v1::WpContentTypeV1Type::VIDEO => ContentType::Video,
        content_type_v1::WpContentTypeV1Type::GAME => ContentType::Game,
        _ => ContentType::None,
    }
}

/// Converts the value to the DRM.
pub fn to_drm(content_type: ContentType) -> u16 {
    (match content_type {
        ContentType::None => DRM_MODE_CONTENT_TYPE_GRAPHICS,
        ContentType::Photo => DRM_MODE_CONTENT_TYPE_PHOTO,
        ContentType::Video => DRM_MODE_CONTENT_TYPE_CINEMA,
        ContentType::Game => DRM_MODE_CONTENT_TYPE_GAME,
    }) as u16
}
