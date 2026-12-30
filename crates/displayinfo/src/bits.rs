// Ported from libdisplay-info 0.3.0 (MIT):
//   include/bits.h
// See LICENSES/libdisplay-info-MIT.txt.
//
// Utility functions to operate on bits.

/// Check whether a byte has a bit set.
#[inline]
pub fn has_bit(val: u8, index: usize) -> bool {
    val & (1 << index) != 0
}

/// Extract a bit range from a byte.
///
/// Both offsets are inclusive, start from zero, and high must be greater than
/// or equal to low.
#[inline]
pub fn get_bit_range(val: u8, high: usize, low: usize) -> u8 {
    assert!(high <= 7 && high >= low);
    let n = high - low + 1;
    let bitmask = ((1u16 << n) - 1) as u8;
    (val >> low) & bitmask
}

/// `get_bit_range()` widened to `int`, for the arithmetic upstream does after
/// the call (`get_bit_range(..) << 8 | data[2]` is computed as `int` in C).
#[inline]
pub(crate) fn range_i32(val: u8, high: usize, low: usize) -> i32 {
    i32::from(get_bit_range(val, high, low))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_helpers() {
        assert!(has_bit(0x80, 7));
        assert!(!has_bit(0x80, 6));
        assert_eq!(get_bit_range(0xF0, 7, 4), 0x0F);
        assert_eq!(get_bit_range(0xFF, 7, 0), 0xFF);
        assert_eq!(get_bit_range(0b0101_1010, 3, 1), 0b101);
    }
}
