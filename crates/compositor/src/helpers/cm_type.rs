// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The name table is a slice of pairs; `to_string` searches it by value, and every value occurs once, so the iteration order is not observable.

/// The colour management mode of a monitor.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CmType {
    /// subject to change. srgb for 8bpc, wide for 10bpc if supported
    #[default]
    Auto = 0,
    /// default, sRGB primaries
    Srgb,
    /// wide color gamut, BT2020 primaries
    Wide,
    /// primaries from edid (known to be inaccurate)
    Edid,
    /// wide color gamut and HDR PQ transfer function
    Hdr,
    /// same as CM_HDR with edid primaries
    HdrEdid,
    /// movie theatre with greenish white point
    Dcip3,
    /// applle P3 variant with blueish white point
    Dp3,
    /// adobe colorspace
    Adobe,
}

const TABLE: [(&str, CmType); 9] = [
    ("auto", CmType::Auto),
    ("srgb", CmType::Srgb),
    ("wide", CmType::Wide),
    ("edid", CmType::Edid),
    ("hdr", CmType::Hdr),
    ("hdredid", CmType::HdrEdid),
    ("dcip3", CmType::Dcip3),
    ("dp3", CmType::Dp3),
    ("adobe", CmType::Adobe),
];

/// Creates a value from string.
pub fn from_string(cm_type: &str) -> Option<CmType> {
    TABLE
        .iter()
        .find(|(key, _)| *key == cm_type)
        .map(|(_, value)| *value)
}

/// Converts to string.
pub fn to_string(cm_type: CmType) -> String {
    for (key, value) in TABLE {
        if value == cm_type {
            return key.to_string();
        }
    }
    String::new()
}
