// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `kb`/`mb`/`gb`/`tb` convert integers and `kb_f64`/`mb_f64`/`gb_f64`/`tb_f64` floating-point values to bytes.
// The conversions are generic over the trait `AcceptableByteOperationType`, implemented for the integer and floating-point types; integers wrap on overflow.

pub const fn kb(bytes: u64) -> u64 {
    bytes.wrapping_mul(1024)
}

/// `operator""_MB(unsigned long long)`.
pub const fn mb(bytes: u64) -> u64 {
    bytes.wrapping_mul(1024).wrapping_mul(1024)
}

/// `operator""_GB(unsigned long long)`.
pub const fn gb(bytes: u64) -> u64 {
    bytes
        .wrapping_mul(1024)
        .wrapping_mul(1024)
        .wrapping_mul(1024)
}

/// `operator""_TB(unsigned long long)`.
pub const fn tb(bytes: u64) -> u64 {
    bytes
        .wrapping_mul(1024)
        .wrapping_mul(1024)
        .wrapping_mul(1024)
        .wrapping_mul(1024)
}

pub const fn kb_f64(bytes: f64) -> f64 {
    bytes * 1024.0
}

/// `operator""_MB(long double)`.
pub const fn mb_f64(bytes: f64) -> f64 {
    bytes * 1024.0 * 1024.0
}

/// `operator""_GB(long double)`.
pub const fn gb_f64(bytes: f64) -> f64 {
    bytes * 1024.0 * 1024.0 * 1024.0
}

/// `operator""_TB(long double)`.
pub const fn tb_f64(bytes: f64) -> f64 {
    bytes * 1024.0 * 1024.0 * 1024.0 * 1024.0
}

/// The arithmetic types the conversion functions accept.
pub trait AcceptableByteOperationType: Copy {
    /// `x * 1024` with the wrapping arithmetic of the type.
    fn times_1024(self) -> Self;
}

macro_rules! byte_operation_int {
    ($($t:ty),*) => {
        $(impl AcceptableByteOperationType for $t {
            fn times_1024(self) -> Self {
                self.wrapping_mul(1024)
            }
        })*
    };
}

macro_rules! byte_operation_float {
    ($($t:ty),*) => {
        $(impl AcceptableByteOperationType for $t {
            fn times_1024(self) -> Self {
                self * 1024.0
            }
        })*
    };
}

byte_operation_int!(u16, u32, u64, u128, usize, i16, i32, i64, i128, isize);
byte_operation_float!(f32, f64);

pub fn kb_to_bytes<X: AcceptableByteOperationType>(kb: X) -> X {
    kb.times_1024()
}

pub fn mb_to_bytes<X: AcceptableByteOperationType>(mb: X) -> X {
    mb.times_1024().times_1024()
}

pub fn gb_to_bytes<X: AcceptableByteOperationType>(gb: X) -> X {
    gb.times_1024().times_1024().times_1024()
}

pub fn tb_to_bytes<X: AcceptableByteOperationType>(tb: X) -> X {
    tb.times_1024().times_1024().times_1024().times_1024()
}
