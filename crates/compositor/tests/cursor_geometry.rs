// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// The matrix is the pointer manager's `CairoMatrix` (six coefficients and a point transform; there is no cairo library), so the sampling cases run.
// The cursor transform tests are parameterized over the eight transforms: each test loops over the parameters.

use hyperwm_compositor::pointer::pointer_manager::{CairoMatrix, CursorImageData};
use hyperwm_protocols::wayland::WlOutputTransform;
use hyperwm_utils::math::{CBox, Vector2D};

fn expect_point(actual: Vector2D, expected: Vector2D) {
    assert!(
        (actual.x - expected.x).abs() <= 1e-6,
        "x: {} != {}",
        actual.x,
        expected.x
    );
    assert!(
        (actual.y - expected.y).abs() <= 1e-6,
        "y: {} != {}",
        actual.y,
        expected.y
    );
}

fn sample(matrix: CairoMatrix, point: Vector2D) -> Vector2D {
    matrix.transform_point(point)
}

fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

fn image(hotspot: Vector2D, size: Vector2D, scale: f32) -> CursorImageData {
    CursorImageData {
        hotspot,
        size,
        scale,
        ..CursorImageData::default()
    }
}

#[test]
fn cursor_geometry_native_mixed_scales_use_returned_pixels_rather_than_requested_size() {
    let unit = image(v(3.0, 5.0), v(24.0, 18.0), 1.0);
    // A nominal 24px cursor requests 30px at 1.25x, but this theme returns a 32px image.
    let fractional = image(v(7.0 / 1.25, 11.0 / 1.25), v(32.0, 24.0), 1.25);

    expect_point(unit.logical_size(), v(24.0, 18.0));
    expect_point(fractional.logical_size(), v(25.6, 19.2));
    expect_point(unit.output_size(1.0), v(24.0, 18.0));
    expect_point(fractional.output_size(1.25), v(32.0, 24.0));
    expect_point(
        fractional.plane_hotspot(1.25, WlOutputTransform::NORMAL, &v(80.0, 64.0)),
        v(7.0, 11.0),
    );

    let b = fractional.logical_box(&v(100.0, 200.0));
    expect_point(b.pos(), v(94.4, 191.2));
    expect_point(b.size(), v(25.6, 19.2));

    // The output's own image determines overlap, even when its logical extent differs from the representative.
    let neighboring_output = CBox::new(120.5, 0.0, 100.0, 100.0);
    assert!(
        unit.logical_box(&v(100.0, 50.0))
            .overlaps(&neighboring_output)
    );
    assert!(
        !fractional
            .logical_box(&v(100.0, 50.0))
            .overlaps(&neighboring_output)
    );
}

struct TransformExpectation {
    transform: WlOutputTransform,
    footprint: Vector2D,
    hotspot: Vector2D,
    origin: Vector2D,
    corner: Vector2D,
}

// A 32x24 image and asymmetric (7,11) pixel hotspot in an 80x64 padded plane.
// Coordinates are explicit so neither the CPU matrix nor the hotspot transform serves as the other's oracle.
fn transforms() -> [TransformExpectation; 8] {
    let t = |transform, footprint, hotspot, origin, corner| TransformExpectation {
        transform,
        footprint,
        hotspot,
        origin,
        corner,
    };
    [
        t(
            WlOutputTransform::NORMAL,
            v(32.0, 24.0),
            v(7.0, 11.0),
            v(0.0, 0.0),
            v(32.0, 24.0),
        ),
        t(
            WlOutputTransform::_90,
            v(24.0, 32.0),
            v(11.0, 57.0),
            v(0.0, 64.0),
            v(24.0, 32.0),
        ),
        t(
            WlOutputTransform::_180,
            v(32.0, 24.0),
            v(73.0, 53.0),
            v(80.0, 64.0),
            v(48.0, 40.0),
        ),
        t(
            WlOutputTransform::_270,
            v(24.0, 32.0),
            v(69.0, 7.0),
            v(80.0, 0.0),
            v(56.0, 32.0),
        ),
        t(
            WlOutputTransform::FLIPPED,
            v(32.0, 24.0),
            v(73.0, 11.0),
            v(80.0, 0.0),
            v(48.0, 24.0),
        ),
        t(
            WlOutputTransform::FLIPPED_90,
            v(24.0, 32.0),
            v(11.0, 7.0),
            v(0.0, 0.0),
            v(24.0, 32.0),
        ),
        t(
            WlOutputTransform::FLIPPED_180,
            v(32.0, 24.0),
            v(7.0, 53.0),
            v(0.0, 64.0),
            v(32.0, 40.0),
        ),
        t(
            WlOutputTransform::FLIPPED_270,
            v(24.0, 32.0),
            v(69.0, 57.0),
            v(80.0, 64.0),
            v(56.0, 32.0),
        ),
    ]
}

#[test]
fn all_output_transforms_cursor_transform_test_footprint_and_hotspot_use_output_pixels_and_padded_plane()
 {
    for expected in transforms() {
        for scale in [1.0_f32, 1.25] {
            let image = image(v(7.0, 11.0) / f64::from(scale), v(32.0, 24.0), scale);

            expect_point(
                image.plane_size(scale, expected.transform),
                expected.footprint,
            );
            expect_point(
                image.plane_hotspot(scale, expected.transform, &v(80.0, 64.0)),
                expected.hotspot,
            );
        }
    }
}

#[test]
fn all_output_transforms_cursor_transform_test_cairo_samples_expected_source_points_for_every_transform()
 {
    for expected in transforms() {
        let image = image(v(5.6, 8.8), v(32.0, 24.0), 1.25);
        let native = image.cairo_matrix(&v(32.0, 24.0), 1.25, expected.transform, &v(80.0, 64.0));

        expect_point(sample(native, expected.origin), v(0.0, 0.0));
        expect_point(sample(native, expected.hotspot), v(7.0, 11.0));
        expect_point(sample(native, expected.corner), v(32.0, 24.0));

        // Nonuniform source scaling catches swapped X/Y factors on quarter-turns.
        let scaled = image.cairo_matrix(&v(64.0, 72.0), 1.25, expected.transform, &v(80.0, 64.0));
        expect_point(sample(scaled, expected.origin), v(0.0, 0.0));
        expect_point(sample(scaled, expected.hotspot), v(14.0, 33.0));
        expect_point(sample(scaled, expected.corner), v(64.0, 72.0));
    }
}

#[test]
fn cursor_geometry_client_buffer_scale_can_differ_from_output_scale() {
    // Client surfaces retain their buffer scale rather than adopting the output's scale.
    let client = image(v(3.5, 5.5), v(48.0, 32.0), 2.0);

    expect_point(client.logical_size(), v(24.0, 16.0));
    expect_point(client.logical_box(&v(100.0, 200.0)).pos(), v(96.5, 194.5));
    expect_point(client.output_size(1.25), v(30.0, 20.0));
    expect_point(
        client.plane_size(1.25, WlOutputTransform::_90),
        v(20.0, 30.0),
    );
    expect_point(
        client.plane_hotspot(1.25, WlOutputTransform::_90, &v(80.0, 64.0)),
        v(6.875, 59.625),
    );

    let matrix = client.cairo_matrix(&v(48.0, 32.0), 1.25, WlOutputTransform::_90, &v(80.0, 64.0));
    expect_point(sample(matrix, v(0.0, 64.0)), v(0.0, 0.0));
    expect_point(sample(matrix, v(6.875, 59.625)), v(7.0, 11.0));
    expect_point(sample(matrix, v(20.0, 34.0)), v(48.0, 32.0));
}

#[test]
fn cursor_geometry_cairo_uses_the_same_rounded_destination_as_hardware_rendering() {
    let image = image(v(0.0, 0.0), v(31.0, 21.0), 2.0);
    expect_point(image.output_size(1.25), v(19.0, 13.0));
    expect_point(
        image.plane_size(1.25, WlOutputTransform::_270),
        v(13.0, 19.0),
    );

    let matrix = image.cairo_matrix(
        &v(31.0, 21.0),
        1.25,
        WlOutputTransform::_270,
        &v(80.0, 64.0),
    );
    expect_point(sample(matrix, v(80.0, 0.0)), v(0.0, 0.0));
    expect_point(sample(matrix, v(67.0, 19.0)), v(31.0, 21.0));
}

#[test]
fn cursor_geometry_plane_footprint_uses_scaled_destination_rather_than_source_dimensions() {
    let downscaled = image(v(0.0, 0.0), v(96.0, 64.0), 2.0);
    let upscaled = image(v(0.0, 0.0), v(48.0, 32.0), 1.0);

    // The large source fits a 64x64 plane after downscaling; the smaller source does not after upscaling.
    expect_point(
        downscaled.plane_size(1.0, WlOutputTransform::_90),
        v(32.0, 48.0),
    );
    expect_point(
        upscaled.plane_size(2.0, WlOutputTransform::_90),
        v(64.0, 96.0),
    );
}
