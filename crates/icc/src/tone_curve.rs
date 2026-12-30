// Tone curves (`curv` and `para` tag types) as used for the TRC tags of
// matrix/shaper display profiles, written from ICC.1 section 10 (curveType,
// parametricCurveType). Replaces the lcms2 `cmsToneCurve` calls.

//! ICC tone reproduction curves.

use std::fmt;

/// Tolerance used to decide whether an exponent is 1.
const GAMMA_TOLERANCE: f64 = 1e-4;

/// An error while decoding a tone curve tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CurveError {
    /// The tag data is shorter than its declared content.
    Truncated,
    /// The tag type signature is neither `curv` nor `para`.
    UnknownType(u32),
    /// The parametric function type is not defined by the specification.
    UnknownFunction(u16),
}

impl fmt::Display for CurveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CurveError::Truncated => write!(f, "tone curve data is truncated"),
            CurveError::UnknownType(sig) => write!(f, "unknown tone curve type {:#010x}", sig),
            CurveError::UnknownFunction(t) => write!(f, "unknown parametric curve function {}", t),
        }
    }
}

impl std::error::Error for CurveError {}

/// A tone reproduction curve mapping `0..=1` to `0..=1`.
#[derive(Clone, Debug, PartialEq)]
pub enum ToneCurve {
    /// An ICC parametric function (`curv` with a gamma is function 0).
    ///
    /// `params` hold `g, a, b, c, d, e, f` in specification order; unused
    /// trailing entries are zero.
    Parametric { func_type: u16, params: [f64; 7] },
    /// A sampled curve of 16-bit values, linearly interpolated.
    Table(Vec<u16>),
}

fn be_u16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn be_u32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn s15fixed16(data: &[u8], at: usize) -> Option<f64> {
    Some(f64::from(i32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?)) / 65536.0)
}

/// Number of parameters of the parametric function `func_type`.
pub fn parametric_param_count(func_type: u16) -> Option<usize> {
    match func_type {
        0 => Some(1),
        1 => Some(3),
        2 => Some(4),
        3 => Some(5),
        4 => Some(7),
        _ => None,
    }
}

/// `base^exp` with the guard lcms2 applies to negative bases: an exponent of 1
/// passes the value through, anything else yields 0.
fn pow_guarded(base: f64, exp: f64) -> f64 {
    if base < 0.0 {
        if (exp - 1.0).abs() < GAMMA_TOLERANCE {
            base
        } else {
            0.0
        }
    } else {
        base.powf(exp)
    }
}

impl ToneCurve {
    /// A pure power function `x^gamma`.
    pub fn gamma(gamma: f64) -> Self {
        ToneCurve::Parametric {
            func_type: 0,
            params: [gamma, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        }
    }

    /// The identity curve.
    pub fn identity() -> Self {
        Self::gamma(1.0)
    }

    /// Builds a parametric curve from the parameters in specification order.
    pub fn parametric(func_type: u16, params: &[f64]) -> Result<Self, CurveError> {
        let count =
            parametric_param_count(func_type).ok_or(CurveError::UnknownFunction(func_type))?;
        if params.len() < count {
            return Err(CurveError::Truncated);
        }
        let mut all = [0.0; 7];
        all[..count].copy_from_slice(&params[..count]);
        Ok(ToneCurve::Parametric {
            func_type,
            params: all,
        })
    }

    /// Decodes a `curv` or `para` tag (the complete tag data including the
    /// type signature).
    pub fn from_tag_data(data: &[u8]) -> Result<Self, CurveError> {
        let sig = be_u32(data, 0).ok_or(CurveError::Truncated)?;
        match &sig.to_be_bytes() {
            b"curv" => {
                let count = be_u32(data, 8).ok_or(CurveError::Truncated)? as usize;
                match count {
                    0 => Ok(Self::identity()),
                    1 => {
                        let raw = be_u16(data, 12).ok_or(CurveError::Truncated)?;
                        Ok(Self::gamma(f64::from(raw) / 256.0))
                    }
                    n => {
                        let end = n
                            .checked_mul(2)
                            .and_then(|b| b.checked_add(12))
                            .ok_or(CurveError::Truncated)?;
                        if data.len() < end {
                            return Err(CurveError::Truncated);
                        }
                        let table = (0..n)
                            .map(|i| be_u16(data, 12 + i * 2).unwrap_or(0))
                            .collect();
                        Ok(ToneCurve::Table(table))
                    }
                }
            }
            b"para" => {
                let func_type = be_u16(data, 8).ok_or(CurveError::Truncated)?;
                let count = parametric_param_count(func_type)
                    .ok_or(CurveError::UnknownFunction(func_type))?;
                let mut params = [0.0; 7];
                for (i, p) in params.iter_mut().take(count).enumerate() {
                    *p = s15fixed16(data, 12 + i * 4).ok_or(CurveError::Truncated)?;
                }
                Ok(ToneCurve::Parametric { func_type, params })
            }
            _ => Err(CurveError::UnknownType(sig)),
        }
    }

    /// Evaluates the curve at `x`.
    pub fn eval(&self, x: f64) -> f64 {
        match self {
            ToneCurve::Parametric { func_type, params } => eval_parametric(*func_type, params, x),
            ToneCurve::Table(table) => eval_table(table, x),
        }
    }

    /// Evaluates the inverse of the curve at `y`.
    pub fn eval_reverse(&self, y: f64) -> f64 {
        match self {
            ToneCurve::Parametric { func_type, params } => {
                eval_parametric_reverse(*func_type, params, y)
            }
            ToneCurve::Table(table) => eval_table_reverse(table, y),
        }
    }
}

fn eval_parametric(func_type: u16, p: &[f64; 7], x: f64) -> f64 {
    let [g, a, b, c, d, e, f] = *p;
    match func_type {
        0 => pow_guarded(x, g),
        1 => {
            if a.abs() < GAMMA_TOLERANCE {
                return 0.0;
            }
            if x >= -b / a {
                let t = a * x + b;
                if t > 0.0 { t.powf(g) } else { 0.0 }
            } else {
                0.0
            }
        }
        2 => {
            if a.abs() < GAMMA_TOLERANCE {
                return c;
            }
            if x >= -b / a {
                let t = a * x + b;
                if t > 0.0 { t.powf(g) + c } else { c }
            } else {
                c
            }
        }
        3 => {
            if x >= d {
                let t = a * x + b;
                if t > 0.0 { t.powf(g) } else { 0.0 }
            } else {
                c * x
            }
        }
        4 => {
            if x >= d {
                let t = a * x + b;
                if t > 0.0 { t.powf(g) + e } else { e }
            } else {
                c * x + f
            }
        }
        _ => x,
    }
}

fn eval_parametric_reverse(func_type: u16, p: &[f64; 7], y: f64) -> f64 {
    let [g, a, b, c, d, e, f] = *p;
    if g.abs() < GAMMA_TOLERANCE {
        return 0.0;
    }
    let inv_g = 1.0 / g;
    match func_type {
        0 => pow_guarded(y, inv_g),
        1 => {
            if a.abs() < GAMMA_TOLERANCE || y < 0.0 {
                return 0.0;
            }
            (y.powf(inv_g) - b) / a
        }
        2 => {
            if a.abs() < GAMMA_TOLERANCE {
                return 0.0;
            }
            if y >= c {
                ((y - c).powf(inv_g) - b) / a
            } else {
                -b / a
            }
        }
        3 => {
            if a.abs() < GAMMA_TOLERANCE || c.abs() < GAMMA_TOLERANCE {
                return 0.0;
            }
            if y >= c * d {
                (pow_guarded(y, inv_g) - b) / a
            } else {
                y / c
            }
        }
        4 => {
            if a.abs() < GAMMA_TOLERANCE || c.abs() < GAMMA_TOLERANCE {
                return 0.0;
            }
            if y >= c * d + f {
                (pow_guarded(y - e, inv_g) - b) / a
            } else {
                (y - f) / c
            }
        }
        _ => y,
    }
}

fn eval_table(table: &[u16], x: f64) -> f64 {
    match table.len() {
        0 => return x,
        1 => return f64::from(table[0]) / 65535.0,
        _ => {}
    }
    let last = table.len() - 1;
    let pos = x.clamp(0.0, 1.0) * last as f64;
    let i0 = (pos.floor() as usize).min(last);
    let i1 = (i0 + 1).min(last);
    let frac = pos - i0 as f64;
    let v0 = f64::from(table[i0]);
    let v1 = f64::from(table[i1]);
    (v0 + (v1 - v0) * frac) / 65535.0
}

fn eval_table_reverse(table: &[u16], y: f64) -> f64 {
    if table.len() < 2 {
        return y;
    }
    let last = table.len() - 1;
    let target = y.clamp(0.0, 1.0) * 65535.0;
    let ascending = table[last] >= table[0];
    // Binary search for the interval that contains the target. A 65536-entry table is evaluated
    // tens of thousands of times when the 3D LUT is built, so a linear scan is too slow. For a
    // non-monotonic table the search still ends on some crossing of the target.
    let short = |v: u16| {
        if ascending {
            f64::from(v) < target
        } else {
            f64::from(v) > target
        }
    };
    // The number of leading entries that have not reached the target yet.
    let reached = table.partition_point(|&v| short(v));
    if reached == 0 {
        // The target is at or before the first sample.
        return 0.0;
    }
    if reached == table.len() {
        // The target lies beyond the last sample.
        return 1.0;
    }
    let v0 = f64::from(table[reached - 1]);
    let v1 = f64::from(table[reached]);
    // v0 is short of the target and v1 has reached it, so they differ.
    ((reached - 1) as f64 + (target - v0) / (v1 - v0)) / last as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gamma_round_trip() {
        let c = ToneCurve::gamma(2.2);
        for i in 0..=10 {
            let x = f64::from(i) / 10.0;
            assert!((c.eval_reverse(c.eval(x)) - x).abs() < 1e-9);
        }
    }

    #[test]
    fn negative_input_guard() {
        assert_eq!(ToneCurve::gamma(2.2).eval(-0.5), 0.0);
        assert_eq!(ToneCurve::identity().eval(-0.5), -0.5);
    }

    #[test]
    fn srgb_parametric_round_trip() {
        let c = ToneCurve::parametric(3, &[2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045])
            .unwrap();
        for i in 0..=100 {
            let x = f64::from(i) / 100.0;
            assert!((c.eval_reverse(c.eval(x)) - x).abs() < 1e-9, "x = {x}");
        }
    }

    #[test]
    fn type4_round_trip() {
        let c = ToneCurve::parametric(
            4,
            &[
                2.4,
                1.0 / 1.055,
                0.055 / 1.055,
                1.0 / 12.92,
                0.04045,
                0.0,
                0.0,
            ],
        )
        .unwrap();
        for i in 0..=100 {
            let x = f64::from(i) / 100.0;
            assert!((c.eval_reverse(c.eval(x)) - x).abs() < 1e-9, "x = {x}");
        }
    }

    #[test]
    fn type1_and_2_round_trip() {
        let c1 = ToneCurve::parametric(1, &[2.0, 0.9, 0.1]).unwrap();
        let c2 = ToneCurve::parametric(2, &[2.0, 0.9, 0.1, 0.05]).unwrap();
        for i in 0..=100 {
            let x = f64::from(i) / 100.0;
            assert!((c1.eval_reverse(c1.eval(x)) - x).abs() < 1e-9, "x = {x}");
            assert!((c2.eval_reverse(c2.eval(x)) - x).abs() < 1e-9, "x = {x}");
        }
    }

    #[test]
    fn table_interpolation() {
        let c = ToneCurve::Table(vec![0, 32768, 65535]);
        assert!((c.eval(0.25) - 0.25 * 32768.0 / 65535.0 * 2.0).abs() < 1e-9);
        assert_eq!(c.eval(1.0), 1.0);
        assert!((c.eval_reverse(c.eval(0.3)) - 0.3).abs() < 1e-9);
    }

    #[test]
    fn descending_table_reverse() {
        let c = ToneCurve::Table(vec![65535, 0]);
        assert!((c.eval_reverse(0.25) - 0.75).abs() < 1e-9);
    }

    #[test]
    fn large_table_reverse_round_trip() {
        let table: Vec<u16> = (0..65536u32)
            .map(|i| ((f64::from(i) / 65535.0).powf(2.2) * 65535.0).round() as u16)
            .collect();
        let c = ToneCurve::Table(table);
        for i in 20..100 {
            let x = f64::from(i) / 100.0;
            assert!((c.eval_reverse(c.eval(x)) - x).abs() < 1e-3, "x = {x}");
        }
        assert_eq!(c.eval_reverse(0.0), 0.0);
        assert_eq!(c.eval_reverse(1.0), 1.0);
        assert_eq!(c.eval_reverse(2.0), 1.0);
        assert_eq!(c.eval_reverse(-1.0), 0.0);
    }

    #[test]
    fn flat_table_reverse_is_finite() {
        let c = ToneCurve::Table(vec![100, 100, 100]);
        for y in [0.0, 0.5, 1.0] {
            assert!(c.eval_reverse(y).is_finite());
        }
        let c = ToneCurve::Table(vec![0, 0, 65535, 65535]);
        assert!((c.eval_reverse(0.5) - 0.5).abs() < 1e-3);
    }

    #[test]
    fn unknown_function() {
        assert_eq!(
            ToneCurve::parametric(9, &[1.0]),
            Err(CurveError::UnknownFunction(9))
        );
    }
}
