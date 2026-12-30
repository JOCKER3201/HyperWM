// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::helpers::cm_type::{CmType, from_string, to_string};

#[test]
fn helpers_cm_type_from_string_valid() {
    assert_eq!(from_string("auto"), Some(CmType::Auto));
    assert_eq!(from_string("srgb"), Some(CmType::Srgb));
    assert_eq!(from_string("wide"), Some(CmType::Wide));
    assert_eq!(from_string("edid"), Some(CmType::Edid));
    assert_eq!(from_string("hdr"), Some(CmType::Hdr));
    assert_eq!(from_string("hdredid"), Some(CmType::HdrEdid));
    assert_eq!(from_string("dcip3"), Some(CmType::Dcip3));
    assert_eq!(from_string("dp3"), Some(CmType::Dp3));
    assert_eq!(from_string("adobe"), Some(CmType::Adobe));
}

#[test]
fn helpers_cm_type_from_string_invalid() {
    assert_eq!(from_string(""), None);
    assert_eq!(from_string("invalid"), None);
    assert_eq!(from_string("SRGB"), None);
    assert_eq!(from_string("HDR"), None);
    assert_eq!(from_string("Auto"), None);
}

#[test]
fn helpers_cm_type_to_string() {
    assert_eq!(to_string(CmType::Auto), "auto");
    assert_eq!(to_string(CmType::Srgb), "srgb");
    assert_eq!(to_string(CmType::Wide), "wide");
    assert_eq!(to_string(CmType::Edid), "edid");
    assert_eq!(to_string(CmType::Hdr), "hdr");
    assert_eq!(to_string(CmType::HdrEdid), "hdredid");
    assert_eq!(to_string(CmType::Dcip3), "dcip3");
    assert_eq!(to_string(CmType::Dp3), "dp3");
    assert_eq!(to_string(CmType::Adobe), "adobe");
}

#[test]
fn helpers_cm_type_round_trip() {
    for t in [
        CmType::Auto,
        CmType::Srgb,
        CmType::Wide,
        CmType::Edid,
        CmType::Hdr,
        CmType::HdrEdid,
        CmType::Dcip3,
        CmType::Dp3,
        CmType::Adobe,
    ] {
        assert_eq!(from_string(&to_string(t)), Some(t));
    }
}
