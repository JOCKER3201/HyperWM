// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Float equality is within 4 ULPs of `f32`; the checks below compare
// the `f64` channels after narrowing to `f32`, which is that comparison for
// these values.

use hyperwm_compositor::helpers::color::{ColorRgba, colors};

fn near(a: f64, b: f64, e: f64) -> bool {
    (a - b).abs() <= e
}

fn float_eq(a: f64, b: f64) -> bool {
    a as f32 == b as f32
}

#[test]
fn helpers_color_constructor_default() {
    let c = ColorRgba::default();
    assert_eq!(c.r, 0.0);
    assert_eq!(c.g, 0.0);
    assert_eq!(c.b, 0.0);
    assert_eq!(c.a, 0.0);
}

#[test]
fn helpers_color_constructor_floats() {
    let c = ColorRgba::new(0.5, 0.25, 0.75, 1.0);
    assert!(float_eq(c.r, 0.5));
    assert!(float_eq(c.g, 0.25));
    assert!(float_eq(c.b, 0.75));
    assert!(float_eq(c.a, 1.0));
}

#[test]
fn helpers_color_constructor_hex() {
    // Format: 0xAARRGGBB
    let white = ColorRgba::from_hex(0xFFFFFFFF);
    assert!(near(white.r, 1.0, 0.01));
    assert!(near(white.g, 1.0, 0.01));
    assert!(near(white.b, 1.0, 0.01));
    assert!(near(white.a, 1.0, 0.01));

    let red = ColorRgba::from_hex(0xFFFF0000);
    assert!(near(red.r, 1.0, 0.01));
    assert!(near(red.g, 0.0, 0.01));
    assert!(near(red.b, 0.0, 0.01));
    assert!(near(red.a, 1.0, 0.01));

    let transparent = ColorRgba::from_hex(0x00000000);
    assert!(near(transparent.r, 0.0, 0.01));
    assert!(near(transparent.g, 0.0, 0.01));
    assert!(near(transparent.b, 0.0, 0.01));
    assert!(near(transparent.a, 0.0, 0.01));
}

#[test]
fn helpers_color_get_as_hex() {
    let white = ColorRgba::new(1.0, 1.0, 1.0, 1.0);
    assert_eq!(white.get_as_hex(), 0xFFFFFFFF);

    let black = ColorRgba::new(0.0, 0.0, 0.0, 1.0);
    assert_eq!(black.get_as_hex(), 0xFF000000);

    let transparent = ColorRgba::new(0.0, 0.0, 0.0, 0.0);
    assert_eq!(transparent.get_as_hex(), 0x00000000);
}

#[test]
fn helpers_color_strip_a() {
    let c = ColorRgba::new(0.5, 0.25, 0.75, 0.3);
    let stripped = c.strip_a();

    assert!(float_eq(stripped.r, 0.5));
    assert!(float_eq(stripped.g, 0.25));
    assert!(float_eq(stripped.b, 0.75));
    assert!(float_eq(stripped.a, 1.0));

    // original unchanged
    assert!(float_eq(c.a, 0.3));
}

#[test]
fn helpers_color_modify_a() {
    let c = ColorRgba::new(0.5, 0.25, 0.75, 1.0);
    let modified = c.modify_a(0.5);

    assert!(float_eq(modified.r, 0.5));
    assert!(float_eq(modified.g, 0.25));
    assert!(float_eq(modified.b, 0.75));
    assert!(float_eq(modified.a, 0.5));

    // original unchanged
    assert!(float_eq(c.a, 1.0));
}

#[test]
fn helpers_color_equality() {
    let a = ColorRgba::new(1.0, 0.0, 0.0, 1.0);
    let b = ColorRgba::new(1.0, 0.0, 0.0, 1.0);
    let c = ColorRgba::new(0.0, 1.0, 0.0, 1.0);
    let d = ColorRgba::new(1.0, 0.0, 0.0, 0.5);

    assert_eq!(a, b);
    assert_ne!(a, c);
    assert_ne!(a, d); // different alpha
}

#[test]
fn helpers_color_constants() {
    assert_eq!(*colors::WHITE, ColorRgba::new(1.0, 1.0, 1.0, 1.0));
    assert_eq!(*colors::BLACK, ColorRgba::new(0.0, 0.0, 0.0, 1.0));
    assert_eq!(*colors::RED, ColorRgba::new(1.0, 0.0, 0.0, 1.0));
    assert_eq!(*colors::GREEN, ColorRgba::new(0.0, 1.0, 0.0, 1.0));
    assert_eq!(*colors::BLUE, ColorRgba::new(0.0, 0.0, 1.0, 1.0));
}
