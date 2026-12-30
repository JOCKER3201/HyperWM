// HyperWM idiom (docs/CONVENTIONS.md section 7).
//
// Numeric parsing with the rules of `strtol`, `strtoul`, `strtof` and
// `strtod` in the "C" locale: leading whitespace is skipped, an optional sign
// is read, the longest valid prefix is parsed and trailing characters are
// ignored. No conversion at all is `StoError::InvalidArgument`; a value that
// does not fit the result type is `StoError::OutOfRange`.
//
// Deviations from the libc functions: hexadecimal floating point input
// (`0x1.8p3`) is not recognized (the parse stops after the `0`), and the
// position output parameter is not provided. A base of 0 (auto-detect) and
// 2..=36 are accepted for the `_base` variants.

use std::fmt;

use super::string::c_isspace;

/// The two errors of the numeric parsers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StoError {
    /// No conversion could be performed.
    InvalidArgument,
    /// The value does not fit the result type.
    OutOfRange,
}

impl fmt::Display for StoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoError::InvalidArgument => f.write_str("invalid argument"),
            StoError::OutOfRange => f.write_str("out of range"),
        }
    }
}

impl std::error::Error for StoError {}

/// `strtoull` with overflow detection. Returns the magnitude, the sign and
/// whether it overflowed `u64`.
fn parse_magnitude(s: &str, base: u32) -> Result<(u64, bool, bool), StoError> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && c_isspace(bytes[i]) {
        i += 1;
    }
    let mut negative = false;
    if let Some(&c) = bytes.get(i)
        && (c == b'-' || c == b'+')
    {
        negative = c == b'-';
        i += 1;
    }

    let mut base = base;
    let has_hex_prefix = |i: usize| {
        bytes.get(i) == Some(&b'0')
            && matches!(bytes.get(i + 1), Some(b'x' | b'X'))
            && bytes
                .get(i + 2)
                .is_some_and(|c| (*c as char).is_ascii_hexdigit())
    };
    if (base == 0 || base == 16) && has_hex_prefix(i) {
        i += 2;
        base = 16;
    } else if base == 0 {
        base = if bytes.get(i) == Some(&b'0') { 8 } else { 10 };
    }

    let digits_begin = i;
    let mut value: u64 = 0;
    let mut overflow = false;
    while let Some(d) = bytes.get(i).and_then(|c| (*c as char).to_digit(base)) {
        match value
            .checked_mul(u64::from(base))
            .and_then(|v| v.checked_add(u64::from(d)))
        {
            Some(v) => value = v,
            None => overflow = true,
        }
        i += 1;
    }
    if i == digits_begin {
        return Err(StoError::InvalidArgument);
    }
    Ok((value, negative, overflow))
}

fn parse_signed(s: &str, base: u32, min: i64, max: i64) -> Result<i64, StoError> {
    let (magnitude, negative, overflow) = parse_magnitude(s, base)?;
    if overflow {
        return Err(StoError::OutOfRange);
    }
    if negative {
        if magnitude > min.unsigned_abs() {
            return Err(StoError::OutOfRange);
        }
        Ok((magnitude as i64).wrapping_neg())
    } else {
        if magnitude > max as u64 {
            return Err(StoError::OutOfRange);
        }
        Ok(magnitude as i64)
    }
}

fn parse_unsigned(s: &str, base: u32) -> Result<u64, StoError> {
    let (magnitude, negative, overflow) = parse_magnitude(s, base)?;
    if overflow {
        return Err(StoError::OutOfRange);
    }
    // `strtoull` negates the value modulo 2^64.
    Ok(if negative {
        magnitude.wrapping_neg()
    } else {
        magnitude
    })
}

/// Parses an `i32` in `base`.
pub fn stoi_base(s: &str, base: u32) -> Result<i32, StoError> {
    parse_signed(s, base, i64::from(i32::MIN), i64::from(i32::MAX)).map(|v| v as i32)
}

/// Parses a decimal `i32`.
pub fn stoi(s: &str) -> Result<i32, StoError> {
    stoi_base(s, 10)
}

/// Parses an `i64` in `base`.
pub fn stol_base(s: &str, base: u32) -> Result<i64, StoError> {
    parse_signed(s, base, i64::MIN, i64::MAX)
}

/// Parses a decimal `i64`.
pub fn stol(s: &str) -> Result<i64, StoError> {
    stol_base(s, 10)
}

/// Parses an `i64` in `base` (same as `stol_base`).
pub fn stoll_base(s: &str, base: u32) -> Result<i64, StoError> {
    parse_signed(s, base, i64::MIN, i64::MAX)
}

/// Parses a decimal `i64` (same as `stol`).
pub fn stoll(s: &str) -> Result<i64, StoError> {
    stoll_base(s, 10)
}

/// Parses a `u64` in `base` (a leading minus sign negates, wrapping).
pub fn stoul_base(s: &str, base: u32) -> Result<u64, StoError> {
    parse_unsigned(s, base)
}

/// Parses a decimal `u64`.
pub fn stoul(s: &str) -> Result<u64, StoError> {
    stoul_base(s, 10)
}

/// Parses a `u64` in `base` (same as `stoul_base`).
pub fn stoull_base(s: &str, base: u32) -> Result<u64, StoError> {
    parse_unsigned(s, base)
}

/// Parses a decimal `u64` (same as `stoul`).
pub fn stoull(s: &str) -> Result<u64, StoError> {
    stoull_base(s, 10)
}

macro_rules! sto_float {
    ($(#[$doc:meta])* $name:ident, $t:ty) => {
        $(#[$doc])*
        pub fn $name(s: &str) -> Result<$t, StoError> {
            use super::numeric::{Numeric, NumericParseResult};

            let trimmed_begin = s.bytes().take_while(|c| c_isspace(*c)).count();
            let rest = &s[trimmed_begin..];
            // strtod accepts a leading '+', which from_chars does not.
            let rest = rest.strip_prefix('+').unwrap_or(rest);
            if rest.starts_with(['-', '+']) && s[trimmed_begin..].starts_with('+') {
                return Err(StoError::InvalidArgument);
            }
            match <$t as Numeric>::from_chars(rest, 10) {
                (Ok(v), _) => Ok(v),
                (Err(NumericParseResult::OutOfRange), _) => Err(StoError::OutOfRange),
                (Err(_), _) => Err(StoError::InvalidArgument),
            }
        }
    };
}

sto_float!(
    /// Parses an `f32`.
    stof,
    f32
);
sto_float!(
    /// Parses an `f64`.
    stod,
    f64
);
