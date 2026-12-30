// HyperWM test (fleet HDR, unit tonemap): the renderer's tone-mapping inputs
// (docs/PICTURE.md section 11): the content peak of a source description,
// the display peak an HLG source is rendered for, and the tone-mapping mode
// of a draw (the window rule, else `render:cm_tonemap`).

use hyperwm_compositor::helpers::cm::color_management::{
    ImageDescriptionData, PcLuminances, PcMasteringLuminances, TransferFunction,
    bt2100_image_description, scrgb_image_description,
};
use hyperwm_compositor::render::renderer::Renderer;

/// A description with the given transfer function and luminances.max, and
/// no mastering data or content light level.
fn desc(transfer_function: TransferFunction, max: u32) -> ImageDescriptionData {
    ImageDescriptionData {
        transfer_function,
        luminances: PcLuminances {
            min: 0.005,
            max,
            reference: 203,
        },
        ..ImageDescriptionData::default()
    }
}

#[test]
fn content_peak_prefers_max_cll() {
    let mut d = desc(TransferFunction::St2084Pq, 10000);
    d.max_cll = 600;
    d.mastering_luminances = PcMasteringLuminances {
        min: 0.0001,
        max: 1000,
    };
    assert_eq!(Renderer::tonemap_content_peak(&d, false), 600.0);
}

#[test]
fn content_peak_takes_the_mastering_maximum_without_max_cll() {
    let mut d = desc(TransferFunction::St2084Pq, 10000);
    d.mastering_luminances = PcMasteringLuminances {
        min: 0.0001,
        max: 1000,
    };
    assert_eq!(Renderer::tonemap_content_peak(&d, false), 1000.0);
}

#[test]
fn content_peak_takes_the_clients_luminances_without_metadata() {
    // A client such as mpv passes its real peak in set_luminances: shown 1:1.
    let d = desc(TransferFunction::St2084Pq, 800);
    assert_eq!(Renderer::tonemap_content_peak(&d, false), 800.0);
    // The protocol's default fill of a PQ description is 10000.
    let d = desc(TransferFunction::St2084Pq, 10000);
    assert_eq!(Renderer::tonemap_content_peak(&d, false), 10000.0);
    let d = desc(TransferFunction::Hlg, 1000);
    assert_eq!(Renderer::tonemap_content_peak(&d, false), 1000.0);
}

#[test]
fn content_peak_falls_back_to_the_transfer_function() {
    let d = desc(TransferFunction::St2084Pq, 0);
    assert_eq!(Renderer::tonemap_content_peak(&d, false), 10000.0);
    let d = desc(TransferFunction::Hlg, 0);
    assert_eq!(Renderer::tonemap_content_peak(&d, false), 1000.0);
}

#[test]
fn content_peak_of_the_windows_built_ins() {
    // BT2100 and scRGB have luminances.max 80, which is no peak: BT2100 takes
    // PQ's 10000 cd/m², scRGB too (upstream took 80 and never tone mapped them).
    let bt2100 = bt2100_image_description();
    let bt2100 = bt2100.pin();
    assert_eq!(bt2100.value().luminances.max, 80);
    assert_eq!(
        Renderer::tonemap_content_peak(bt2100.value(), true),
        10000.0
    );
    let scrgb = scrgb_image_description();
    let scrgb = scrgb.pin();
    assert_eq!(scrgb.value().transfer_function, TransferFunction::ExtLinear);
    assert_eq!(Renderer::tonemap_content_peak(scrgb.value(), true), 10000.0);
}

#[test]
fn content_peak_of_other_sources_keeps_the_luminances() {
    // SDR sources and the work buffer (extended linear, the output's luminances).
    let d = desc(TransferFunction::Gamma22, 80);
    assert_eq!(Renderer::tonemap_content_peak(&d, false), 80.0);
    let d = desc(TransferFunction::ExtLinear, 1000);
    assert_eq!(Renderer::tonemap_content_peak(&d, false), 1000.0);
    let mut d = desc(TransferFunction::Srgb, 0);
    d.luminances.reference = 120;
    assert_eq!(Renderer::tonemap_content_peak(&d, false), 120.0);
    // max_cll does not apply outside PQ and HLG.
    let mut d = desc(TransferFunction::Gamma22, 80);
    d.max_cll = 400;
    assert_eq!(Renderer::tonemap_content_peak(&d, false), 80.0);
}

#[test]
fn hlg_is_rendered_for_the_target_peak() {
    assert_eq!(Renderer::hlg_display_peak(1000.0, 600.0), 600.0);
    assert_eq!(Renderer::hlg_display_peak(1000.0, 1000.0), 1000.0);
    // Never above the content peak, never below 400 cd/m² (an SDR target).
    assert_eq!(Renderer::hlg_display_peak(1000.0, 4000.0), 1000.0);
    assert_eq!(Renderer::hlg_display_peak(1000.0, 80.0), 400.0);
    assert_eq!(Renderer::hlg_display_peak(300.0, 80.0), 300.0);
}

#[test]
fn tonemap_mode_rule_then_option() {
    // A window rule wins, whatever the option says (0 off, 1 on, 2 clamp, 3 limited).
    for rule in 0..=3 {
        assert_eq!(Renderer::effective_tonemap_mode(Some(rule), 4), rule as i32);
    }
    // Without a rule (and for the shell's layers, which have no window) the option applies.
    assert_eq!(Renderer::effective_tonemap_mode(None, 4), 4);
    assert_eq!(Renderer::effective_tonemap_mode(None, 1), 1);
}

// --- get_cm_settings end to end -------------------------------------------------------------------

use std::cell::RefCell;
use std::rc::Rc;

use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, flush_caches, set_populate_hook,
};
use hyperwm_compositor::helpers::cm::color_management::{ImageDescription, PImageDescription};
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::types::CmSettings;
use hyperwm_config::values::config_values::config_values;
use hyperwm_config::values::types::bool_value::BoolValue;
use hyperwm_config::values::types::float_value::FloatValue;
use hyperwm_config::values::types::int_value::IntValue;
use hyperwm_config::values::types::string_value::StringValue;
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};

thread_local! {
    /// The value of render:cm_tonemap a case sets (None: the table's default).
    static TONEMAP_OPTION: RefCell<Option<i64>> = const { RefCell::new(None) };
}

/// The options get_cm_settings reads, at their table defaults
/// (render:cm_tonemap overridable), for the length of a case.
struct Options;

impl Options {
    fn new(tonemap: Option<i64>) -> Options {
        TONEMAP_OPTION.with(|t| *t.borrow_mut() = tonemap);
        set_populate_hook(Some(Rc::new(|name: &str| {
            if name == "render:cm_tonemap"
                && let Some(mode) = TONEMAP_OPTION.with(|t| *t.borrow())
            {
                return Some(ConfigSlot::shared(ConfigData::Int(mode), false));
            }
            let values = config_values();
            let v = values.iter().find(|v| v.name() == name)?;
            let data = if let Some(i) = dynamic_pointer_cast::<IntValue, _>(v).try_deref() {
                ConfigData::Int(i.default_val())
            } else if let Some(b) = dynamic_pointer_cast::<BoolValue, _>(v).try_deref() {
                ConfigData::Bool(b.default_val())
            } else if let Some(f) = dynamic_pointer_cast::<FloatValue, _>(v).try_deref() {
                ConfigData::Float(f.default_val())
            } else {
                ConfigData::String(
                    dynamic_pointer_cast::<StringValue, _>(v)
                        .try_deref()?
                        .default_val(),
                )
            };
            Some(ConfigSlot::shared(data, false))
        })));
        flush_caches();
        Options
    }
}

impl Drop for Options {
    fn drop(&mut self) {
        set_populate_hook(None);
        flush_caches();
    }
}

/// The work buffer of an HDR output whose panel peaks at `peak` cd/m²
/// (extended linear, the output's luminances).
fn hdr_work_buffer(peak: u32) -> PImageDescription {
    ImageDescription::from_data(&ImageDescriptionData {
        transfer_function: TransferFunction::ExtLinear,
        luminances: PcLuminances {
            min: 0.005,
            max: peak,
            reference: 203,
        },
        ..ImageDescriptionData::default()
    })
}

/// get_cm_settings for a draw that is not a window's (the shell's layers).
fn settings_of(src: PImageDescription, dst: PImageDescription) -> CmSettings {
    let renderer = Renderer::default();
    let ctx = RenderContext::new();
    renderer.get_cm_settings(&ctx, src, dst, Sp::null(), false, -1.0, -1, false)
}

#[test]
fn shell_layers_get_bt2390_and_the_content_peak() {
    let _options = Options::new(None);
    // PQ with the protocol's default fill and a content light level of 600 cd/m².
    let mut d = desc(TransferFunction::St2084Pq, 10000);
    d.max_cll = 600;
    let s = settings_of(ImageDescription::from_data(&d), hdr_work_buffer(1000));
    assert_eq!(s.tonemap_mode, 4, "render:cm_tonemap defaults to bt2390");
    assert_eq!(s.max_luminance, 600.0, "max_cll, not luminances.max");
    assert!(
        !s.needs_tonemap,
        "600 cd/m² content fits a 1000 cd/m² panel"
    );

    // Without metadata the protocol's 10000 applies and the curve runs.
    let d = desc(TransferFunction::St2084Pq, 10000);
    let s = settings_of(ImageDescription::from_data(&d), hdr_work_buffer(1000));
    assert_eq!(s.max_luminance, 10000.0);
    assert!(s.needs_tonemap);
    assert_eq!(s.dst_max_luminance, 1000.0);
}

#[test]
fn the_option_sets_the_default_mode() {
    let _options = Options::new(Some(1));
    let d = desc(TransferFunction::St2084Pq, 10000);
    let s = settings_of(ImageDescription::from_data(&d), hdr_work_buffer(1000));
    assert_eq!(s.tonemap_mode, 1);
    let _options = Options::new(Some(0));
    let s = settings_of(ImageDescription::from_data(&d), hdr_work_buffer(1000));
    assert_eq!(s.tonemap_mode, 0);
    assert!(!s.needs_tonemap, "off never tone maps");
}

#[test]
fn windows_bt2100_is_tone_mapped_from_pq_peak() {
    let _options = Options::new(None);
    let s = settings_of(bt2100_image_description(), hdr_work_buffer(1000));
    assert_eq!(s.max_luminance, 10000.0, "not its luminances.max of 80");
    assert!(s.needs_tonemap);
}

#[test]
fn hlg_source_range_is_the_display_peak() {
    let _options = Options::new(None);
    let d = desc(TransferFunction::Hlg, 0);
    let s = settings_of(ImageDescription::from_data(&d), hdr_work_buffer(600));
    // The OOTF in the shader reads the top of the source range as Lw.
    assert_eq!(s.src_tf_range.max, 600.0);
    // The peak in the curve's terms: Lw scaled by dst_ref / src_ref, with HLG's reference white at 600 cd/m².
    let reference = Renderer::hlg_reference_luminance(600.0, 0.005, 203.0);
    assert_eq!(s.src_ref_luminance, reference);
    assert!((s.max_luminance - 600.0 * 203.0 / reference).abs() < 1e-3);
    assert!(
        !s.needs_tonemap,
        "HLG rendered for the panel needs no curve"
    );
}

#[test]
fn hlg_reference_white_follows_the_display_peak() {
    // BT.2408: HLG's signal 0.75 shows at 203 cd/m² on a 1000 cd/m² display.
    let at_1000 = Renderer::hlg_reference_luminance(1000.0, 0.005, 203.0);
    assert!((at_1000 - 203.0).abs() < 0.5, "{at_1000}");
    // System gamma 1.033 at 400 cd/m²: 400 * 0.265^1.033, about 101 cd/m².
    let at_400 = Renderer::hlg_reference_luminance(400.0, 0.0, 203.0);
    let want =
        400.0 * hyperwm_vulkan::cm::tf_inv_hlg([0.75; 3])[1].powf(1.2 + 0.42 * 0.4f64.log10());
    assert!(
        (f64::from(at_400) - want).abs() < 0.01,
        "{at_400} != {want}"
    );
    // A client reference other than 203 scales it.
    let half = Renderer::hlg_reference_luminance(1000.0, 0.005, 101.5);
    assert!((half * 2.0 - at_1000).abs() < 1e-3);
}

#[test]
fn hlg_on_an_sdr_output_maps_reference_white_to_sdr_white() {
    let _options = Options::new(None);
    let sdr = ImageDescription::from_data(&ImageDescriptionData {
        transfer_function: TransferFunction::Srgb,
        luminances: PcLuminances {
            min: 0.2,
            max: 80,
            reference: 80,
        },
        ..ImageDescriptionData::default()
    });
    let d = desc(TransferFunction::Hlg, 0);
    let s = settings_of(ImageDescription::from_data(&d), sdr);
    assert_eq!(s.src_tf_range.max, 400.0, "Lw at least 400 cd/m²");
    let reference = Renderer::hlg_reference_luminance(400.0, 0.005, 203.0);
    assert_eq!(s.src_ref_luminance, reference);
    assert!(s.src_ref_luminance < 110.0, "{}", s.src_ref_luminance);
    // BT.2390 scales by dst_ref / src_ref: the signal 0.75 lands on the SDR white of 80 cd/m², and the peak
    // the curve sees is scaled the same way.
    assert!((s.max_luminance - 400.0 * 80.0 / reference).abs() < 1e-3);
    assert!(s.needs_tonemap);
}
