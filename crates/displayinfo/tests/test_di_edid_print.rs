// Ported from libdisplay-info 0.3.0 (MIT):
//   test/di-edid-print.c
//   test/edid-print-check.sh
//   test/meson.build (the list of test cases)
// with the asus-ux3405 case of libdisplay-info 0.4.0 (upstream commit 0dee020f
// "test: add asus-ux3405", expected output as of commit 73ec53d8 "info: search
// CTA blocks in DisplayID v2 extensions").
// See LICENSES/libdisplay-info-MIT.txt.
//
// Prints the high-level information of every EDID in tests/data in the format
// of di-edid-print and compares it with the expected output next to it.
//
// PORT: upstream's expected output holds the vendor names of the hwdata
// `pnp.ids` file in the `make:` line. That file is not bundled, so the table
// handed to `get_make_with()` is built from the expected `make:` line itself:
// the test covers the lookup path and the `PNP(...)` fallback, and everything
// else is compared as printed upstream.

use std::fmt::Write as _;
use std::path::PathBuf;

use hyperwm_displayinfo::info::{ChromaticityCie1931, Info};
use hyperwm_displayinfo::pnp::PnpIds;

const TEST_CASES: &[&str] = &[
    "acer-p1276",
    "amazon-fire-tv-48",
    "apple-xdr-dp",
    "asus-ux3405",
    "ayaneo-wxga",
    "cta-timings",
    "cta-vfpdb",
    "custom-uncommon-cta-vesa",
    "cvt",
    "dell-2408wfp-dp",
    "goldstar-37lg5000",
    "goldstar-e2441",
    "goldstar-ite6604-hdmi",
    "hisense-55u8k",
    "hitachi-55r6+",
    "hp-5dq99aa-hdmi",
    "jdi-lpm135m467-edp",
    "lenovo-t27p10",
    "msi-mag321curv-dp",
    "panasonic-mei96a2-dp",
    "philips-4k-2023",
    "philips-ftv-2017",
    "philips-ftv-490",
    "qemu",
    "samsung-odyssey-g60sd",
    "samsung-q800t-hdmi2.0",
    "samsung-qn900b-8k",
    "samsung-s27a950d-dp",
    "sun-gh19ps-dvi",
    "tcl-smart-tv-5655",
    "viewsonic-vp2768-dp",
    "vizio-d40fj09",
];

fn data_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data")
}

fn str_or_null(s: &Option<String>) -> &str {
    s.as_deref().unwrap_or("{null}")
}

fn yes_no(cond: bool) -> &'static str {
    if cond { "yes" } else { "no" }
}

fn print_chromaticity(out: &mut String, prefix: &str, c: &ChromaticityCie1931) {
    writeln!(
        out,
        "{}: {:.3}, {:.3}",
        prefix,
        f64::from(c.x),
        f64::from(c.y)
    )
    .unwrap();
}

fn print_info(out: &mut String, info: &Info, pnp_ids: &PnpIds) {
    writeln!(out, "make: {}", str_or_null(&info.get_make_with(pnp_ids))).unwrap();
    writeln!(out, "model: {}", str_or_null(&info.get_model())).unwrap();
    writeln!(out, "serial: {}", str_or_null(&info.get_serial())).unwrap();

    let hdr_static = info.get_hdr_static_metadata();
    write!(
        out,
        "HDR static metadata:\n\
         luminance {:.6}-{:.6}, maxFALL {:.6}\n\
         metadata type1={}\n\
         EOTF tSDR={}, tHDR={}, PQ={}, HLG={}\n",
        f64::from(hdr_static.desired_content_min_luminance),
        f64::from(hdr_static.desired_content_max_luminance),
        f64::from(hdr_static.desired_content_max_frame_avg_luminance),
        yes_no(hdr_static.type1),
        yes_no(hdr_static.traditional_sdr),
        yes_no(hdr_static.traditional_hdr),
        yes_no(hdr_static.pq),
        yes_no(hdr_static.hlg),
    )
    .unwrap();

    let primaries = info.get_default_color_primaries();
    writeln!(out, "default color primaries:").unwrap();
    print_chromaticity(out, "    red", &primaries.primary[0]);
    print_chromaticity(out, "  green", &primaries.primary[1]);
    print_chromaticity(out, "   blue", &primaries.primary[2]);
    print_chromaticity(out, "default white", &primaries.default_white);

    writeln!(
        out,
        "default gamma: {:.2}",
        f64::from(info.get_default_gamma())
    )
    .unwrap();

    let ssc = info.get_supported_signal_colorimetry();
    write!(out, "signal colorimetry:").unwrap();
    if ssc.bt2020_cycc {
        write!(out, " BT2020_cYCC").unwrap();
    }
    if ssc.bt2020_ycc {
        write!(out, " BT2020_YCC").unwrap();
    }
    if ssc.bt2020_rgb {
        write!(out, " BT2020_RGB").unwrap();
    }
    if ssc.st2113_rgb {
        write!(out, " P3D65+P3DCI").unwrap();
    }
    if ssc.ictcp {
        write!(out, " ICtCp").unwrap();
    }
    writeln!(out).unwrap();
}

fn check(name: &str) {
    let edid = std::fs::read(data_dir().join(format!("{name}.edid"))).unwrap();
    let expected = std::fs::read_to_string(data_dir().join(format!("{name}.print"))).unwrap();

    let info = Info::parse_edid(&edid).expect("di_info_parse_edid failed");

    // Build the PNP table from the expected output, see the header comment.
    let make = expected
        .lines()
        .next()
        .and_then(|l| l.strip_prefix("make: "))
        .unwrap();
    let pnp_ids = if make.starts_with("PNP(") {
        PnpIds::empty()
    } else {
        let m = info.get_edid().get_vendor_product().manufacturer;
        PnpIds::parse(&format!("{}\t{}\n", std::str::from_utf8(&m).unwrap(), make))
    };

    let mut out = String::new();
    print_info(&mut out, &info, &pnp_ids);
    assert_eq!(out, expected, "{name}");
}

macro_rules! print_tests {
    ($($fn_name:ident => $file:expr),* $(,)?) => {
        $(
            #[test]
            fn $fn_name() {
                check($file);
            }
        )*
    };
}

print_tests! {
    print_acer_p1276 => "acer-p1276",
    print_amazon_fire_tv_48 => "amazon-fire-tv-48",
    print_apple_xdr_dp => "apple-xdr-dp",
    print_asus_ux3405 => "asus-ux3405",
    print_ayaneo_wxga => "ayaneo-wxga",
    print_cta_timings => "cta-timings",
    print_cta_vfpdb => "cta-vfpdb",
    print_custom_uncommon_cta_vesa => "custom-uncommon-cta-vesa",
    print_cvt => "cvt",
    print_dell_2408wfp_dp => "dell-2408wfp-dp",
    print_goldstar_37lg5000 => "goldstar-37lg5000",
    print_goldstar_e2441 => "goldstar-e2441",
    print_goldstar_ite6604_hdmi => "goldstar-ite6604-hdmi",
    print_hisense_55u8k => "hisense-55u8k",
    print_hitachi_55r6_plus => "hitachi-55r6+",
    print_hp_5dq99aa_hdmi => "hp-5dq99aa-hdmi",
    print_jdi_lpm135m467_edp => "jdi-lpm135m467-edp",
    print_lenovo_t27p10 => "lenovo-t27p10",
    print_msi_mag321curv_dp => "msi-mag321curv-dp",
    print_panasonic_mei96a2_dp => "panasonic-mei96a2-dp",
    print_philips_4k_2023 => "philips-4k-2023",
    print_philips_ftv_2017 => "philips-ftv-2017",
    print_philips_ftv_490 => "philips-ftv-490",
    print_qemu => "qemu",
    print_samsung_odyssey_g60sd => "samsung-odyssey-g60sd",
    print_samsung_q800t_hdmi2_0 => "samsung-q800t-hdmi2.0",
    print_samsung_qn900b_8k => "samsung-qn900b-8k",
    print_samsung_s27a950d_dp => "samsung-s27a950d-dp",
    print_sun_gh19ps_dvi => "sun-gh19ps-dvi",
    print_tcl_smart_tv_5655 => "tcl-smart-tv-5655",
    print_viewsonic_vp2768_dp => "viewsonic-vp2768-dp",
    print_vizio_d40fj09 => "vizio-d40fj09",
}

#[test]
fn every_edid_in_the_data_directory_is_covered() {
    let mut files: Vec<String> = std::fs::read_dir(data_dir())
        .unwrap()
        .filter_map(|e| {
            let name = e.unwrap().file_name().into_string().unwrap();
            name.strip_suffix(".edid").map(str::to_owned)
        })
        .collect();
    files.sort();

    let mut expected: Vec<String> = TEST_CASES.iter().map(|s| (*s).to_owned()).collect();
    expected.sort();
    assert_eq!(files, expected);
}
