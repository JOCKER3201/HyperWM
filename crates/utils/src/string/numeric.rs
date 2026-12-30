// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `Numeric::from_chars` implements prefix-parse semantics (no leading whitespace,
// no '+', '-' only for signed types, "inf"/"nan" for floats, no hex floats).
// A floating point value that underflows to zero while its digits are not all
// zero is reported as out of range (the libc `ERANGE` behavior); a subnormal
// result is accepted.
// `long double` and `bool` are not supported.

/// The outcome of a numeric parse.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[repr(u8)]
pub enum NumericParseResult {
    Ok = 0,
    Garbage,
    Bad,
    OutOfRange,
}

/// Outcome of a `std::from_chars` call: the value (or error) and the number
/// of bytes consumed.
pub type FromChars<T> = (Result<T, NumericParseResult>, usize);

/// A type `str_to_number` can parse (`std::integral` or `std::floating_point`).
pub trait Numeric: Sized {
    /// `std::from_chars(sv, value[, radix])`: parse the longest valid prefix.
    /// `radix` is ignored for floating point types.
    #[doc(hidden)]
    fn from_chars(sv: &str, radix: u32) -> FromChars<Self>;

    /// `std::integral<T>`: hex prefixes are handled by `str_to_number`.
    #[doc(hidden)]
    const IS_INTEGRAL: bool;
}

macro_rules! impl_numeric_int {
    ($($t:ty => $signed:expr),+ $(,)?) => {$(
        impl Numeric for $t {
            const IS_INTEGRAL: bool = true;

            fn from_chars(sv: &str, radix: u32) -> FromChars<Self> {
                let bytes = sv.as_bytes();
                let mut end = 0;
                if $signed && bytes.first() == Some(&b'-') {
                    end = 1;
                }
                let digits_begin = end;
                while end < bytes.len() && (bytes[end] as char).is_digit(radix) {
                    end += 1;
                }
                if end == digits_begin {
                    return (Err(NumericParseResult::Bad), 0);
                }
                match <$t>::from_str_radix(&sv[..end], radix) {
                    Ok(v) => (Ok(v), end),
                    Err(_) => (Err(NumericParseResult::OutOfRange), end),
                }
            }
        }
    )+};
}

impl_numeric_int!(
    i8 => true, i16 => true, i32 => true, i64 => true, i128 => true, isize => true,
    u8 => false, u16 => false, u32 => false, u64 => false, u128 => false, usize => false,
);

/// Length of the longest prefix of `b` matching the `std::from_chars`
/// floating point grammar (general format), or 0.
fn float_prefix_len(b: &[u8]) -> usize {
    let mut i = 0;
    if b.first() == Some(&b'-') {
        i = 1;
    }

    let rest = &b[i..];
    let lower = |n: usize| -> Vec<u8> {
        rest.iter()
            .take(n)
            .map(|c| c.to_ascii_lowercase())
            .collect()
    };
    if lower(8) == b"infinity" {
        return i + 8;
    }
    if lower(3) == b"inf" {
        return i + 3;
    }
    if lower(3) == b"nan" {
        let mut j = i + 3;
        if b.get(j) == Some(&b'(') {
            let mut k = j + 1;
            while k < b.len() && (b[k].is_ascii_alphanumeric() || b[k] == b'_') {
                k += 1;
            }
            if b.get(k) == Some(&b')') {
                j = k + 1;
            }
        }
        return j;
    }

    let int_begin = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - int_begin;
    let mut frac_digits = 0;
    if b.get(i) == Some(&b'.') {
        let mut j = i + 1;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        frac_digits = j - i - 1;
        if int_digits > 0 || frac_digits > 0 {
            i = j;
        }
    }
    if int_digits == 0 && frac_digits == 0 {
        return 0;
    }

    // optional exponent, only taken when it has digits
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(b.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        let digits_begin = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > digits_begin {
            i = j;
        }
    }
    i
}

macro_rules! impl_numeric_float {
    ($($t:ty),+) => {$(
        impl Numeric for $t {
            const IS_INTEGRAL: bool = false;

            fn from_chars(sv: &str, _radix: u32) -> FromChars<Self> {
                let len = float_prefix_len(sv.as_bytes());
                if len == 0 {
                    return (Err(NumericParseResult::Bad), 0);
                }
                // The matched prefix is pure ASCII.
                let prefix = &sv[..len];
                let neg = prefix.starts_with('-');
                let body = prefix.strip_prefix('-').unwrap_or(prefix);
                let head = body.get(..3).unwrap_or("");
                if head.eq_ignore_ascii_case("nan") {
                    return (Ok(if neg { -<$t>::NAN } else { <$t>::NAN }), len);
                }
                if head.eq_ignore_ascii_case("inf") {
                    let inf = if neg { <$t>::NEG_INFINITY } else { <$t>::INFINITY };
                    return (Ok(inf), len);
                }
                let Ok(value) = prefix.parse::<$t>() else {
                    return (Err(NumericParseResult::Bad), 0);
                };
                if value.is_infinite() {
                    return (Err(NumericParseResult::OutOfRange), len);
                }
                if value == 0.0 {
                    let mantissa = body.split(['e', 'E']).next().unwrap_or("");
                    if mantissa.bytes().any(|c| (b'1'..=b'9').contains(&c)) {
                        return (Err(NumericParseResult::OutOfRange), len);
                    }
                }
                (Ok(value), len)
            }
        }
    )+};
}

impl_numeric_float!(f32, f64);

pub fn str_to_number<T: Numeric>(sv: &str) -> Result<T, NumericParseResult> {
    if sv.is_empty() {
        return Err(NumericParseResult::Bad);
    }

    if T::IS_INTEGRAL {
        let bytes = sv.as_bytes();
        if bytes.len() >= 2 && bytes[0] == b'0' && (bytes[1] == b'x' || bytes[1] == b'X') {
            if bytes.len() == 2 {
                return Err(NumericParseResult::Bad);
            }
            let hex = &sv[2..];
            let (result, used) = T::from_chars(hex, 16);
            let value = result?;
            if used != hex.len() {
                return Err(NumericParseResult::Garbage);
            }

            return Ok(value);
        }
    }

    let (result, used) = T::from_chars(sv, 10);
    let value = result?;
    if used != sv.len() {
        return Err(NumericParseResult::Garbage);
    }

    Ok(value)
}
