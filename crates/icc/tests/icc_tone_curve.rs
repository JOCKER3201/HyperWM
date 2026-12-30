// HyperWM tests of the decoding of `curv`/`para` tags.
mod support;

use hyperwm_icc::tone_curve::{CurveError, ToneCurve};
use support::*;

#[test]
fn tone_curve_curv_identity_and_gamma() {
    let id = ToneCurve::from_tag_data(&curv_identity()).unwrap();
    assert_eq!(id.eval(0.3), 0.3);
    let g = ToneCurve::from_tag_data(&curv_gamma(2.2)).unwrap();
    assert!((g.eval(0.5) - 0.5f64.powf(2.1992)).abs() < 1e-3);
}

#[test]
fn tone_curve_curv_table() {
    let c = ToneCurve::from_tag_data(&curv_table(&[0, 65535])).unwrap();
    assert!((c.eval(0.25) - 0.25).abs() < 1e-9);
    assert!((c.eval_reverse(0.75) - 0.75).abs() < 1e-9);
}

#[test]
fn tone_curve_para_srgb() {
    let c = ToneCurve::from_tag_data(&srgb_para()).unwrap();
    assert!((c.eval(0.5) - 0.214041).abs() < 1e-3);
    assert!((c.eval(0.02) - 0.02 / 12.92).abs() < 1e-4);
}

#[test]
fn tone_curve_errors() {
    assert_eq!(
        ToneCurve::from_tag_data(&[1, 2]),
        Err(CurveError::Truncated)
    );
    assert!(matches!(
        ToneCurve::from_tag_data(b"XYZ \0\0\0\0\0\0\0\0"),
        Err(CurveError::UnknownType(_))
    ));
    let mut t = curv_table(&[0, 1, 2, 3]);
    t.truncate(14);
    assert_eq!(ToneCurve::from_tag_data(&t), Err(CurveError::Truncated));
    assert_eq!(
        ToneCurve::from_tag_data(&para(7, &[1.0])),
        Err(CurveError::UnknownFunction(7))
    );
    assert_eq!(
        ToneCurve::from_tag_data(&para(3, &[2.4, 1.0])),
        Err(CurveError::Truncated)
    );
}
