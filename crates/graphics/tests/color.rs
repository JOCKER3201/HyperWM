// HyperWM tests of the colour module.
// Expected values come from the specifications of the colour spaces and from
// published reference matrices, never from running the code under test:
//   - HSL: the HSL to RGB algorithm of CSS Color Module Level 4, section 7,
//     worked by hand for each case.
//   - OkLab: Bjorn Ottosson's "A perceptual color space for image processing"
//     and the sRGB primaries/white in CSS Color Module Level 4.
//   - Matrices: IEC 61966-2-1 (sRGB), ITU-R BT.2020 / BT.2087 / BT.2407,
//     Display P3 (CSS Color 4), Bradford adaptation (Lindbloom). The
//     high-precision values are the exact solution of the primaries and white
//     point chromaticities, worked with exact rational arithmetic.

use hyperwm_graphics::color::{
    Color, Hsl, Matrix3, OkLab, PcPrimaries, Srgb, Xy, Xyz, adapt_white, xy2xyz,
};

fn near(a: f64, b: f64, eps: f64, what: &str) {
    assert!((a - b).abs() <= eps, "{what}: {a} vs {b} (eps {eps})");
}

fn near_matrix(m: &Matrix3, expected: &[[f64; 3]; 3], eps: f64, what: &str) {
    for (i, (row, expected_row)) in m.mat().iter().zip(expected).enumerate() {
        for (j, (value, expected_value)) in row.iter().zip(expected_row).enumerate() {
            near(*value, *expected_value, eps, &format!("{what}[{i}][{j}]"));
        }
    }
}

fn near_rgb(c: &Color, r: f64, g: f64, b: f64, eps: f64, what: &str) {
    let rgb = c.as_rgb();
    near(rgb.r, r, eps, &format!("{what}.r"));
    near(rgb.g, g, eps, &format!("{what}.g"));
    near(rgb.b, b, eps, &format!("{what}.b"));
}

fn near_hsl(c: &Color, h: f64, s: f64, l: f64, eps: f64, what: &str) {
    let hsl = c.as_hsl();
    near(hsl.h, h, eps, &format!("{what}.h"));
    near(hsl.s, s, eps, &format!("{what}.s"));
    near(hsl.l, l, eps, &format!("{what}.l"));
}

fn near_lab(c: &Color, l: f64, a: f64, b: f64, eps: f64, what: &str) {
    let lab = c.as_oklab();
    near(lab.l, l, eps, &format!("{what}.l"));
    near(lab.a, a, eps, &format!("{what}.a"));
    near(lab.b, b, eps, &format!("{what}.b"));
}

const D65: Xy = Xy {
    x: 0.3127,
    y: 0.3290,
};
const D50: Xy = Xy {
    x: 0.3457,
    y: 0.3585,
};

const SRGB: PcPrimaries = PcPrimaries {
    red: Xy { x: 0.64, y: 0.33 },
    green: Xy { x: 0.30, y: 0.60 },
    blue: Xy { x: 0.15, y: 0.06 },
    white: D65,
};
const BT2020: PcPrimaries = PcPrimaries {
    red: Xy { x: 0.708, y: 0.292 },
    green: Xy { x: 0.170, y: 0.797 },
    blue: Xy { x: 0.131, y: 0.046 },
    white: D65,
};
const DISPLAY_P3: PcPrimaries = PcPrimaries {
    red: Xy { x: 0.68, y: 0.32 },
    green: Xy { x: 0.265, y: 0.69 },
    blue: Xy { x: 0.15, y: 0.06 },
    white: D65,
};

// ---- Color ----

#[test]
fn color_default_is_black() {
    assert_eq!(
        Color::new().as_rgb(),
        Srgb {
            r: 0.0,
            g: 0.0,
            b: 0.0
        }
    );
    assert_eq!(Color::default(), Color::new());
    near_hsl(&Color::new(), 0.0, 0.0, 0.0, 0.0, "black hsl");
    near_lab(&Color::new(), 0.0, 0.0, 0.0, 0.0, "black oklab");
}

#[test]
fn color_rgb_is_stored_verbatim() {
    let rgb = Srgb {
        r: 0.1,
        g: 0.55,
        b: 1.25,
    };
    let c = Color::from_rgb(&rgb);
    assert_eq!(c.as_rgb(), rgb);
    assert_eq!(c, Color::from_rgb(&rgb));
    assert_ne!(
        c,
        Color::from_rgb(&Srgb {
            r: 0.1,
            g: 0.55,
            b: 1.0
        })
    );
}

#[test]
fn color_from_hsl_primary_and_secondary_colors() {
    // CSS Color 4: hsl(0 100% 50%) = red, 120 = lime, 240 = blue, 60 = yellow, 180 = cyan, 300 = magenta.
    let cases = [
        (0.0, [1.0, 0.0, 0.0]),
        (60.0, [1.0, 1.0, 0.0]),
        (120.0, [0.0, 1.0, 0.0]),
        (180.0, [0.0, 1.0, 1.0]),
        (240.0, [0.0, 0.0, 1.0]),
        (300.0, [1.0, 0.0, 1.0]),
    ];
    for (deg, rgb) in cases {
        let c = Color::from_hsl(&Hsl {
            h: deg / 360.0,
            s: 1.0,
            l: 0.5,
        });
        near_rgb(&c, rgb[0], rgb[1], rgb[2], 1e-12, &format!("hsl({deg})"));
    }
}

#[test]
fn color_from_hsl_worked_examples() {
    // hsl(210 50% 50%): q = 0.75, p = 0.25 -> rgb(0.25, 0.5, 0.75) (CSS: rgb(64 128 191)).
    let c = Color::from_hsl(&Hsl {
        h: 210.0 / 360.0,
        s: 0.5,
        l: 0.5,
    });
    near_rgb(&c, 0.25, 0.5, 0.75, 1e-12, "hsl(210 50% 50%)");

    // hsl(120 100% 25%) -> rgb(0, 0.5, 0) ("green" darkened).
    let c = Color::from_hsl(&Hsl {
        h: 1.0 / 3.0,
        s: 1.0,
        l: 0.25,
    });
    near_rgb(&c, 0.0, 0.5, 0.0, 1e-12, "hsl(120 100% 25%)");

    // l >= 0.5 branch: hsl(0 100% 75%) -> q = 1, p = 0.5 -> rgb(1, 0.5, 0.5).
    let c = Color::from_hsl(&Hsl {
        h: 0.0,
        s: 1.0,
        l: 0.75,
    });
    near_rgb(&c, 1.0, 0.5, 0.5, 1e-12, "hsl(0 100% 75%)");

    // Wikipedia HSL table: olive-yellow #BFBF00 is hsl(60, 1, 0.375).
    let c = Color::from_hsl(&Hsl {
        h: 60.0 / 360.0,
        s: 1.0,
        l: 0.375,
    });
    near_rgb(&c, 0.75, 0.75, 0.0, 1e-12, "hsl(60 100% 37.5%)");
}

#[test]
fn color_from_hsl_without_saturation_is_gray() {
    for s in [0.0, -0.5] {
        let c = Color::from_hsl(&Hsl { h: 0.7, s, l: 0.3 });
        assert_eq!(
            c.as_rgb(),
            Srgb {
                r: 0.3,
                g: 0.3,
                b: 0.3
            }
        );
    }
}

#[test]
fn color_from_hsl_wraps_the_hue_once() {
    let a = Color::from_hsl(&Hsl {
        h: 0.9,
        s: 0.6,
        l: 0.4,
    });
    let b = Color::from_hsl(&Hsl {
        h: -0.1,
        s: 0.6,
        l: 0.4,
    });
    let c = Color::from_hsl(&Hsl {
        h: 1.9,
        s: 0.6,
        l: 0.4,
    });
    let ra = a.as_rgb();
    near_rgb(&b, ra.r, ra.g, ra.b, 1e-12, "hue -0.1");
    // A hue offset is folded by at most one turn: 1.9 is not wrapped back to 0.9.
    assert_ne!(c, a);
}

#[test]
fn color_as_hsl_known_values() {
    near_hsl(
        &Color::from_rgb(&Srgb {
            r: 1.0,
            g: 0.0,
            b: 0.0,
        }),
        0.0,
        1.0,
        0.5,
        1e-12,
        "red",
    );
    near_hsl(
        &Color::from_rgb(&Srgb {
            r: 1.0,
            g: 1.0,
            b: 0.0,
        }),
        1.0 / 6.0,
        1.0,
        0.5,
        1e-12,
        "yellow",
    );
    near_hsl(
        &Color::from_rgb(&Srgb {
            r: 0.0,
            g: 1.0,
            b: 0.0,
        }),
        1.0 / 3.0,
        1.0,
        0.5,
        1e-12,
        "lime",
    );
    near_hsl(
        &Color::from_rgb(&Srgb {
            r: 0.0,
            g: 1.0,
            b: 1.0,
        }),
        0.5,
        1.0,
        0.5,
        1e-12,
        "cyan",
    );
    near_hsl(
        &Color::from_rgb(&Srgb {
            r: 0.0,
            g: 0.0,
            b: 1.0,
        }),
        2.0 / 3.0,
        1.0,
        0.5,
        1e-12,
        "blue",
    );
    near_hsl(
        &Color::from_rgb(&Srgb {
            r: 1.0,
            g: 0.0,
            b: 1.0,
        }),
        5.0 / 6.0,
        1.0,
        0.5,
        1e-12,
        "magenta",
    );
    // l > 0.5: s = d / (2 - max - min): rgb(1, 0.5, 0.5) = hsl(0, 1, 0.75).
    near_hsl(
        &Color::from_rgb(&Srgb {
            r: 1.0,
            g: 0.5,
            b: 0.5,
        }),
        0.0,
        1.0,
        0.75,
        1e-12,
        "salmon",
    );
    // g < b adds a full turn: rgb(1, 0, 0.5) = hsl(330 deg, 1, 0.5).
    near_hsl(
        &Color::from_rgb(&Srgb {
            r: 1.0,
            g: 0.0,
            b: 0.5,
        }),
        330.0 / 360.0,
        1.0,
        0.5,
        1e-12,
        "rose",
    );
    // rgb(0.25, 0.5, 0.75) = hsl(210 deg, 0.5, 0.5).
    near_hsl(
        &Color::from_rgb(&Srgb {
            r: 0.25,
            g: 0.5,
            b: 0.75,
        }),
        210.0 / 360.0,
        0.5,
        0.5,
        1e-12,
        "steel",
    );
    // #BFBF00
    near_hsl(
        &Color::from_rgb(&Srgb {
            r: 0.75,
            g: 0.75,
            b: 0.0,
        }),
        1.0 / 6.0,
        1.0,
        0.375,
        1e-12,
        "olive-yellow",
    );
}

#[test]
fn color_as_hsl_gray_has_no_hue_or_saturation() {
    let hsl = Color::from_rgb(&Srgb {
        r: 0.3,
        g: 0.3,
        b: 0.3,
    })
    .as_hsl();
    assert_eq!(
        hsl,
        Hsl {
            h: 0.0,
            s: 0.0,
            l: 0.3
        }
    );
    let hsl = Color::from_rgb(&Srgb {
        r: 1.0,
        g: 1.0,
        b: 1.0,
    })
    .as_hsl();
    assert_eq!(
        hsl,
        Hsl {
            h: 0.0,
            s: 0.0,
            l: 1.0
        }
    );
}

#[test]
fn color_hsl_round_trip() {
    for ri in 0..=8 {
        for gi in 0..=8 {
            for bi in 0..=8 {
                let rgb = Srgb {
                    r: ri as f64 / 8.0,
                    g: gi as f64 / 8.0,
                    b: bi as f64 / 8.0,
                };
                let c = Color::from_rgb(&rgb);
                let back = Color::from_hsl(&c.as_hsl());
                near_rgb(
                    &back,
                    rgb.r,
                    rgb.g,
                    rgb.b,
                    1e-9,
                    &format!("rgb {ri} {gi} {bi}"),
                );
            }
        }
    }
}

#[test]
fn color_as_oklab_reference_values() {
    // CSS Color 4 / Ottosson reference values for the sRGB primaries (5 digits).
    let eps = 1e-4;
    near_lab(
        &Color::from_rgb(&Srgb {
            r: 1.0,
            g: 1.0,
            b: 1.0,
        }),
        1.0,
        0.0,
        0.0,
        eps,
        "white",
    );
    near_lab(
        &Color::from_rgb(&Srgb {
            r: 1.0,
            g: 0.0,
            b: 0.0,
        }),
        0.62796,
        0.22486,
        0.12585,
        eps,
        "red",
    );
    near_lab(
        &Color::from_rgb(&Srgb {
            r: 0.0,
            g: 1.0,
            b: 0.0,
        }),
        0.86644,
        -0.23389,
        0.17950,
        eps,
        "green",
    );
    near_lab(
        &Color::from_rgb(&Srgb {
            r: 0.0,
            g: 0.0,
            b: 1.0,
        }),
        0.45201,
        -0.03246,
        -0.31153,
        eps,
        "blue",
    );
}

#[test]
fn color_as_oklab_gray_axis() {
    // Gray: a = b = 0 and L = cbrt(linear) = ((v + 0.055) / 1.055)^(2.4 / 3).
    let lab = Color::from_rgb(&Srgb {
        r: 0.5,
        g: 0.5,
        b: 0.5,
    })
    .as_oklab();
    near(lab.l, 0.5981807305268475, 1e-6, "gray.l");
    near(lab.a, 0.0, 1e-6, "gray.a");
    near(lab.b, 0.0, 1e-6, "gray.b");
}

#[test]
fn color_as_oklab_linear_segment_of_the_transfer_function() {
    // v < 0.04045 uses v / 12.92, then L = cbrt(v / 12.92) on the gray axis.
    let v = 0.04_f64;
    let expected = (v / 12.92).cbrt();
    let lab = Color::from_rgb(&Srgb { r: v, g: v, b: v }).as_oklab();
    near(lab.l, expected, 1e-6, "dark gray.l");
}

#[test]
fn color_from_oklab_reference_values() {
    let eps = 2e-3;
    near_rgb(
        &Color::from_oklab(&OkLab {
            l: 1.0,
            a: 0.0,
            b: 0.0,
        }),
        1.0,
        1.0,
        1.0,
        eps,
        "white",
    );
    near_rgb(
        &Color::from_oklab(&OkLab {
            l: 0.0,
            a: 0.0,
            b: 0.0,
        }),
        0.0,
        0.0,
        0.0,
        eps,
        "black",
    );
    near_rgb(
        &Color::from_oklab(&OkLab {
            l: 0.62796,
            a: 0.22486,
            b: 0.12585,
        }),
        1.0,
        0.0,
        0.0,
        eps,
        "red",
    );
    near_rgb(
        &Color::from_oklab(&OkLab {
            l: 0.86644,
            a: -0.23389,
            b: 0.17950,
        }),
        0.0,
        1.0,
        0.0,
        eps,
        "green",
    );
    near_rgb(
        &Color::from_oklab(&OkLab {
            l: 0.45201,
            a: -0.03246,
            b: -0.31153,
        }),
        0.0,
        0.0,
        1.0,
        eps,
        "blue",
    );
}

#[test]
fn color_from_oklab_gray_axis() {
    // L = cbrt(linear) on the gray axis: pick L = 0.5 -> linear 0.125 -> sRGB 1.055 * 0.125^(1/2.4) - 0.055.
    let c = Color::from_oklab(&OkLab {
        l: 0.5,
        a: 0.0,
        b: 0.0,
    });
    let expected = 1.055 * 0.125_f64.powf(1.0 / 2.4) - 0.055;
    near_rgb(&c, expected, expected, expected, 1e-6, "L=0.5");
    // Linear segment: L = cbrt(0.001) = 0.1 -> linear 0.001 < 0.0031308 -> 12.92 * 0.001.
    let c = Color::from_oklab(&OkLab {
        l: 0.1,
        a: 0.0,
        b: 0.0,
    });
    near_rgb(&c, 0.01292, 0.01292, 0.01292, 1e-6, "L=0.1");
}

#[test]
fn color_oklab_round_trip() {
    // asOkLab narrows to float (cbrtf), so the round trip is exact to about 1e-6.
    for ri in 0..=5 {
        for gi in 0..=5 {
            for bi in 0..=5 {
                let rgb = Srgb {
                    r: ri as f64 / 5.0,
                    g: gi as f64 / 5.0,
                    b: bi as f64 / 5.0,
                };
                let back = Color::from_oklab(&Color::from_rgb(&rgb).as_oklab());
                near_rgb(
                    &back,
                    rgb.r,
                    rgb.g,
                    rgb.b,
                    2e-4,
                    &format!("rgb {ri} {gi} {bi}"),
                );
            }
        }
    }
}

// ---- xy2xyz ----

#[test]
fn xy2xyz_formula() {
    // X = x / y, Y = 1, Z = (1 - x - y) / y
    assert_eq!(
        xy2xyz(&Xy { x: 0.5, y: 0.25 }),
        Xyz {
            x: 2.0,
            y: 1.0,
            z: 1.0
        }
    );
    assert_eq!(
        xy2xyz(&Xy { x: 0.25, y: 0.5 }),
        Xyz {
            x: 0.5,
            y: 1.0,
            z: 0.5
        }
    );
    // Equal-energy white E: x = y = 1/3 -> (1, 1, 1).
    let e = xy2xyz(&Xy {
        x: 1.0 / 3.0,
        y: 1.0 / 3.0,
    });
    near(e.x, 1.0, 1e-12, "E.x");
    near(e.y, 1.0, 1e-12, "E.y");
    near(e.z, 1.0, 1e-12, "E.z");
}

#[test]
fn xy2xyz_d65_white() {
    // D65 (0.3127, 0.3290) -> (0.9504559..., 1, 1.0890578...); the commonly quoted 0.95047, 1.08883 is rounded from a different xy.
    let w = xy2xyz(&D65);
    near(w.x, 0.950455927051672, 1e-12, "D65.x");
    near(w.y, 1.0, 0.0, "D65.y");
    near(w.z, 1.089057750759878, 1e-12, "D65.z");
}

#[test]
fn xy2xyz_zero_y_is_zero() {
    assert_eq!(
        xy2xyz(&Xy { x: 0.3, y: 0.0 }),
        Xyz {
            x: 0.0,
            y: 0.0,
            z: 0.0
        }
    );
}

#[test]
fn xyz_divides_per_component() {
    let q = Xyz {
        x: 6.0,
        y: 9.0,
        z: 1.0,
    } / Xyz {
        x: 2.0,
        y: 3.0,
        z: 4.0,
    };
    assert_eq!(
        q,
        Xyz {
            x: 3.0,
            y: 3.0,
            z: 0.25
        }
    );
}

// ---- Matrix3 ----

#[test]
fn matrix_default_is_zero_and_identity_is_identity() {
    assert_eq!(Matrix3::default().mat(), &[[0.0; 3]; 3]);
    assert_eq!(
        Matrix3::identity().mat(),
        &[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
    );
    let v = Xyz {
        x: 0.2,
        y: 0.4,
        z: 0.8,
    };
    assert_eq!(Matrix3::identity().mul_xyz(&v), v);
}

#[test]
fn matrix_invert_diagonal() {
    let m = Matrix3::new([[2.0, 0.0, 0.0], [0.0, 4.0, 0.0], [0.0, 0.0, 8.0]]);
    assert_eq!(
        m.invert().mat(),
        &[[0.5, 0.0, 0.0], [0.0, 0.25, 0.0], [0.0, 0.0, 0.125]]
    );
}

#[test]
fn matrix_invert_textbook_example() {
    // det = 1, inverse is integral (classic adjugate example).
    let m = Matrix3::new([[1.0, 2.0, 3.0], [0.0, 1.0, 4.0], [5.0, 6.0, 0.0]]);
    near_matrix(
        &m.invert(),
        &[[-24.0, 18.0, 5.0], [20.0, -15.0, -4.0], [-5.0, 4.0, 1.0]],
        1e-12,
        "inverse",
    );
}

#[test]
fn matrix_times_inverse_is_identity() {
    let m = Matrix3::new([[0.4, -0.2, 0.7], [1.5, 0.3, -0.9], [0.1, 2.2, 0.6]]);
    near_matrix(
        &m.mul_matrix(&m.invert()),
        Matrix3::identity().mat(),
        1e-12,
        "m * m^-1",
    );
    near_matrix(
        &m.invert().mul_matrix(&m),
        Matrix3::identity().mat(),
        1e-12,
        "m^-1 * m",
    );
}

#[test]
fn matrix_invert_singular_is_not_finite() {
    // Inverting divides by a zero determinant and returns inf/NaN entries.
    let m = Matrix3::new([[1.0, 2.0, 3.0], [2.0, 4.0, 6.0], [7.0, 8.0, 9.0]]);
    assert!(m.invert().mat().iter().flatten().any(|v| !v.is_finite()));
}

#[test]
fn matrix_product_known_values() {
    let a = Matrix3::new([[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]]);
    let b = Matrix3::new([[9.0, 8.0, 7.0], [6.0, 5.0, 4.0], [3.0, 2.0, 1.0]]);
    let expected = [[30.0, 24.0, 18.0], [84.0, 69.0, 54.0], [138.0, 114.0, 90.0]];
    assert_eq!(a.mul_matrix(&b).mat(), &expected);
    assert_eq!((a * b).mat(), &expected);
    // Not commutative: b * a differs.
    assert_ne!(b.mul_matrix(&a).mat(), &expected);
    // Identity is neutral on both sides.
    assert_eq!(a.mul_matrix(Matrix3::identity()), a);
    assert_eq!(Matrix3::identity().mul_matrix(&a), a);
}

#[test]
fn matrix_times_xyz_known_values() {
    let a = Matrix3::new([[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]]);
    let v = Xyz {
        x: 1.0,
        y: 0.5,
        z: 0.25,
    };
    let expected = Xyz {
        x: 2.75,
        y: 8.0,
        z: 13.25,
    };
    assert_eq!(a.mul_xyz(&v), expected);
    assert_eq!(a * v, expected);
}

#[test]
fn matrix_product_is_associative_with_xyz() {
    let a = Matrix3::new([[0.5, 0.1, 0.0], [0.2, 0.9, 0.3], [0.0, 0.4, 0.6]]);
    let b = Matrix3::new([[1.1, 0.0, 0.2], [0.3, 0.7, 0.0], [0.1, 0.1, 0.8]]);
    let v = Xyz {
        x: 0.3,
        y: 0.6,
        z: 0.9,
    };
    let l = a.mul_matrix(&b).mul_xyz(&v);
    let r = a.mul_xyz(&b.mul_xyz(&v));
    near(l.x, r.x, 1e-12, "x");
    near(l.y, r.y, 1e-12, "y");
    near(l.z, r.z, 1e-12, "z");
}

// ---- adapt_white ----

#[test]
fn adapt_white_same_white_is_identity() {
    assert_eq!(adapt_white(&D65, &D65), *Matrix3::identity());
    assert_eq!(adapt_white(&D50, &D50), *Matrix3::identity());
}

#[test]
fn adapt_white_bradford_d65_to_d50() {
    // Exact solution for xy white points (0.3127, 0.3290) -> (0.3457, 0.3585).
    let exact = [
        [
            1.0479297925449966,
            0.022946870601609527,
            -0.050192266289205194,
        ],
        [0.029627808770055674, 0.99043442675388, -0.01707379906341879],
        [
            -0.009243040646204521,
            0.015055191490298164,
            0.751874281428137,
        ],
    ];
    near_matrix(&adapt_white(&D65, &D50), &exact, 1e-12, "D65->D50");
    // Lindbloom's published matrix uses XYZ white points rounded to 5 digits.
    let lindbloom = [
        [1.0478112, 0.0228866, -0.0501270],
        [0.0295424, 0.9904844, -0.0170491],
        [-0.0092345, 0.0150436, 0.7521316],
    ];
    near_matrix(
        &adapt_white(&D65, &D50),
        &lindbloom,
        5e-4,
        "D65->D50 (Lindbloom)",
    );
}

#[test]
fn adapt_white_bradford_d50_to_d65() {
    let exact = [
        [
            0.9554734214880752,
            -0.023098454948764523,
            0.06325924320057066,
        ],
        [
            -0.028369709333863583,
            1.0099953980813041,
            0.021041441191917306,
        ],
        [
            0.012314014864481996,
            -0.02050764929889898,
            1.330365926242124,
        ],
    ];
    near_matrix(&adapt_white(&D50, &D65), &exact, 1e-12, "D50->D65");
    // Lindbloom's published D50 -> D65 matrix.
    let lindbloom = [
        [0.9555766, -0.0230393, 0.0631636],
        [-0.0282895, 1.0099416, 0.0210077],
        [0.0122982, -0.0204830, 1.3299098],
    ];
    near_matrix(
        &adapt_white(&D50, &D65),
        &lindbloom,
        5e-4,
        "D50->D65 (Lindbloom)",
    );
}

#[test]
fn adapt_white_maps_the_source_white_to_the_destination_white() {
    let m = adapt_white(&D65, &D50);
    let mapped = m.mul_xyz(&xy2xyz(&D65));
    let dst = xy2xyz(&D50);
    near(mapped.x, dst.x, 1e-12, "x");
    near(mapped.y, dst.y, 1e-12, "y");
    near(mapped.z, dst.z, 1e-12, "z");
}

#[test]
fn adapt_white_round_trip_is_identity() {
    let there = adapt_white(&D65, &D50);
    let back = adapt_white(&D50, &D65);
    near_matrix(
        &back.mul_matrix(&there),
        Matrix3::identity().mat(),
        1e-12,
        "round trip",
    );
}

// ---- PcPrimaries ----

#[test]
fn primaries_equality_compares_every_chromaticity() {
    assert_eq!(SRGB, SRGB);
    assert_ne!(SRGB, BT2020);
    let mut other = SRGB;
    other.white = D50;
    assert_ne!(SRGB, other);
    assert_eq!(PcPrimaries::default().red, Xy { x: 0.0, y: 0.0 });
}

#[test]
fn primaries_srgb_to_xyz() {
    // Exact solution for the IEC 61966-2-1 primaries and white (0.3127, 0.3290).
    let exact = [
        [0.4123907992659595, 0.35758433938387796, 0.1804807884018343],
        [0.21263900587151036, 0.7151686787677559, 0.07219231536073371],
        [0.01933081871559185, 0.11919477979462599, 0.9505321522496606],
    ];
    near_matrix(&SRGB.to_xyz(), &exact, 1e-12, "sRGB");
    // IEC 61966-2-1 prints four digits.
    let iec = [
        [0.4124, 0.3576, 0.1805],
        [0.2126, 0.7152, 0.0722],
        [0.0193, 0.1192, 0.9505],
    ];
    near_matrix(&SRGB.to_xyz(), &iec, 1e-4, "sRGB (IEC)");
}

#[test]
fn primaries_bt2020_to_xyz() {
    let exact = [
        [0.6369580483012913, 0.14461690358620838, 0.16888097516417205],
        [0.26270021201126703, 0.677998071518871, 0.059301716469861945],
        [0.0, 0.028072693049087508, 1.0609850577107909],
    ];
    near_matrix(&BT2020.to_xyz(), &exact, 1e-12, "BT.2020");
    // ITU-R BT.2087 / BT.2407 (six digits).
    let itu = [
        [0.636958, 0.144617, 0.168881],
        [0.262700, 0.677998, 0.059302],
        [0.000000, 0.028073, 1.060985],
    ];
    near_matrix(&BT2020.to_xyz(), &itu, 2e-6, "BT.2020 (ITU)");
}

#[test]
fn primaries_display_p3_to_xyz() {
    let exact = [
        [0.48657094864821626, 0.26566769316909294, 0.1982172852343625],
        [0.22897456406974884, 0.6917385218365062, 0.079286914093745],
        [0.0, 0.045113381858902575, 1.0439443689009757],
    ];
    near_matrix(&DISPLAY_P3.to_xyz(), &exact, 1e-12, "Display P3");
    // CSS Color 4 sample code (ten digits).
    let css = [
        [0.4865709486, 0.2656676932, 0.1982172852],
        [0.2289745641, 0.6917385218, 0.0792869141],
        [0.0, 0.0451133819, 1.0439443689],
    ];
    near_matrix(&DISPLAY_P3.to_xyz(), &css, 1e-9, "Display P3 (CSS)");
}

#[test]
fn primaries_to_xyz_maps_white_to_the_white_point() {
    for p in [SRGB, BT2020, DISPLAY_P3] {
        let w = p.to_xyz().mul_xyz(&Xyz {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        });
        let expected = xy2xyz(&p.white);
        near(w.x, expected.x, 1e-12, "x");
        near(w.y, expected.y, 1e-12, "y");
        near(w.z, expected.z, 1e-12, "z");
    }
}

#[test]
fn primaries_convert_matrix_srgb_to_bt2020() {
    let exact = [
        [0.627403895934699, 0.3292830383778837, 0.043313065687417225],
        [
            0.06909728935823208,
            0.9195403950754587,
            0.011362315566309178,
        ],
        [0.01639143887515028, 0.08801330787722575, 0.895595253247624],
    ];
    near_matrix(
        &SRGB.convert_matrix(&BT2020),
        &exact,
        1e-12,
        "sRGB->BT.2020",
    );
    // ITU-R BT.2407 (four digits).
    let itu = [
        [0.6274, 0.3293, 0.0433],
        [0.0691, 0.9195, 0.0114],
        [0.0164, 0.0880, 0.8956],
    ];
    near_matrix(
        &SRGB.convert_matrix(&BT2020),
        &itu,
        1e-4,
        "sRGB->BT.2020 (ITU)",
    );
}

#[test]
fn primaries_convert_matrix_srgb_to_display_p3() {
    let exact = [
        [0.8224619687143623, 0.17753803128563775, 0.0],
        [0.03319419885096162, 0.9668058011490384, 0.0],
        [
            0.017082630721120033,
            0.07239744066396347,
            0.9105199286149165,
        ],
    ];
    near_matrix(&SRGB.convert_matrix(&DISPLAY_P3), &exact, 1e-12, "sRGB->P3");
    // Widely published seven-digit matrix (Apple, colour-science).
    let published = [
        [0.8224621, 0.1775380, 0.0],
        [0.0331941, 0.9668058, 0.0],
        [0.0170827, 0.0723974, 0.9105199],
    ];
    near_matrix(
        &SRGB.convert_matrix(&DISPLAY_P3),
        &published,
        1e-6,
        "sRGB->P3 (published)",
    );
}

#[test]
fn primaries_convert_matrix_to_itself_is_identity() {
    for p in [SRGB, BT2020, DISPLAY_P3] {
        near_matrix(
            &p.convert_matrix(&p),
            Matrix3::identity().mat(),
            1e-12,
            "self",
        );
    }
}

#[test]
fn primaries_convert_matrix_round_trip_and_white_preservation() {
    let there = SRGB.convert_matrix(&BT2020);
    let back = BT2020.convert_matrix(&SRGB);
    near_matrix(
        &back.mul_matrix(&there),
        Matrix3::identity().mat(),
        1e-12,
        "round trip",
    );
    // White maps to white when both share the white point: every row sums to 1.
    let w = there.mul_xyz(&Xyz {
        x: 1.0,
        y: 1.0,
        z: 1.0,
    });
    near(w.x, 1.0, 1e-12, "white.r");
    near(w.y, 1.0, 1e-12, "white.g");
    near(w.z, 1.0, 1e-12, "white.b");
}

#[test]
fn primaries_convert_matrix_adapts_between_white_points() {
    // sRGB primaries with a D50 white versus the D65 sRGB: white (1,1,1) must
    // land on (1,1,1) in the destination, whatever the source white.
    let d50_srgb = PcPrimaries { white: D50, ..SRGB };
    let m = d50_srgb.convert_matrix(&SRGB);
    let w = m.mul_xyz(&Xyz {
        x: 1.0,
        y: 1.0,
        z: 1.0,
    });
    near(w.x, 1.0, 1e-12, "white.r");
    near(w.y, 1.0, 1e-12, "white.g");
    near(w.z, 1.0, 1e-12, "white.b");
    // convertMatrix = inv(dst.toXYZ) * adaptWhite * src.toXYZ, spelled out.
    let expected = SRGB
        .to_xyz()
        .invert()
        .mul_matrix(&adapt_white(&D50, &D65))
        .mul_matrix(&d50_srgb.to_xyz());
    near_matrix(&m, expected.mat(), 0.0, "composition");
}

// ---- Degenerate and axis-aligned primaries ----

/// The CIE 1931 XYZ "primaries" of ITU-T H.273 (colour primaries 10): red
/// (1, 0), green (0, 1), blue (0, 0) and the equal-energy white E.
const CIE1931_XYZ: PcPrimaries = PcPrimaries {
    red: Xy { x: 1.0, y: 0.0 },
    green: Xy { x: 0.0, y: 1.0 },
    blue: Xy { x: 0.0, y: 0.0 },
    white: Xy {
        x: 1.0 / 3.0,
        y: 1.0 / 3.0,
    },
};

#[test]
fn primaries_cie1931_xyz_to_xyz_is_identity() {
    // RGB with these primaries is XYZ itself, so the matrix is the identity.
    assert!(CIE1931_XYZ.is_valid());
    near_matrix(
        &CIE1931_XYZ.to_xyz(),
        Matrix3::identity().mat(),
        1e-12,
        "XYZ",
    );
    // XYZ to sRGB is the inverse of the sRGB matrix.
    near_matrix(
        &CIE1931_XYZ.convert_matrix(&SRGB),
        SRGB.to_xyz()
            .invert()
            .mul_matrix(&adapt_white(&CIE1931_XYZ.white, &SRGB.white))
            .mat(),
        1e-12,
        "XYZ->sRGB",
    );
}

#[test]
fn primaries_cie1931_xyz_with_another_white_scales_the_axes() {
    // With white D65 the axes scale by the white's XYZ (Y normalised to 1).
    let p = PcPrimaries {
        white: D65,
        ..CIE1931_XYZ
    };
    let w = xy2xyz(&D65);
    near_matrix(
        &p.to_xyz(),
        &[[w.x, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, w.z]],
        1e-12,
        "XYZ/D65",
    );
}

#[test]
fn primaries_that_span_no_colour_space_are_rejected() {
    let collinear = PcPrimaries {
        red: Xy { x: 0.1, y: 0.1 },
        green: Xy { x: 0.2, y: 0.2 },
        blue: Xy { x: 0.3, y: 0.3 },
        white: D65,
    };
    let zero_white = PcPrimaries {
        white: Xy { x: 0.3, y: 0.0 },
        ..SRGB
    };
    // white on the red-green edge: the blue column scales to zero
    let white_on_edge = PcPrimaries {
        white: Xy {
            x: (SRGB.red.x + SRGB.green.x) / 2.0,
            y: (SRGB.red.y + SRGB.green.y) / 2.0,
        },
        ..SRGB
    };
    for (p, what) in [
        (collinear, "collinear"),
        (zero_white, "white y = 0"),
        (white_on_edge, "white on an edge"),
        (PcPrimaries::default(), "zeros"),
    ] {
        assert!(p.try_to_xyz().is_none(), "{what}");
        assert!(!p.is_valid(), "{what}");
        // no non-finite values reach the shaders
        assert_eq!(p.to_xyz(), *Matrix3::identity(), "{what}");
        assert_eq!(p.convert_matrix(&SRGB), *Matrix3::identity(), "{what}");
        assert_eq!(SRGB.convert_matrix(&p), *Matrix3::identity(), "{what}");
    }
}

#[test]
fn matrix_try_invert_rejects_singular_matrices() {
    let singular = Matrix3::new([[1.0, 2.0, 3.0], [2.0, 4.0, 6.0], [0.0, 0.0, 1.0]]);
    assert_eq!(singular.determinant(), 0.0);
    assert!(singular.try_invert().is_none());
    let m = SRGB.to_xyz();
    near_matrix(
        &m.try_invert().expect("invertible").mul_matrix(&m),
        Matrix3::identity().mat(),
        1e-12,
        "inverse",
    );
    assert!(m.is_finite());
    assert!(!Matrix3::new([[f64::NAN, 0.0, 0.0], [0.0; 3], [0.0; 3]]).is_finite());
}
