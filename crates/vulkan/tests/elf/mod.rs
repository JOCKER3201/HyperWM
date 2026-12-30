// HyperWM (vulkan-core): the ELF-64 program header
// reader shared by the static TLS regression tests (tests/static_tls.rs,
// tests/static_tls_loader.rs), with std only.

/// `PT_TLS` (System V ABI, program header types).
pub const PT_TLS: u32 = 7;

/// Offsets in the ELF-64 file header.
pub const E_PHOFF: usize = 0x20;
pub const E_PHENTSIZE: usize = 0x36;
pub const E_PHNUM: usize = 0x38;
/// Offsets in an ELF-64 program header.
pub const P_MEMSZ: usize = 0x28;
pub const P_ALIGN: usize = 0x30;

fn read_u16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().expect("two bytes"))
}

fn read_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn read_u64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("eight bytes"))
}

/// The memory size and alignment of the `PT_TLS` segment of an ELF-64
/// little-endian image, if it has one.
pub fn tls_segment(image: &[u8]) -> Option<(u64, u64)> {
    assert_eq!(&image[..4], b"\x7fELF", "not an ELF image");
    assert_eq!(image[4], 2, "not ELF-64");
    assert_eq!(image[5], 1, "not little endian");
    let table = read_u64(image, E_PHOFF) as usize;
    let entry_size = read_u16(image, E_PHENTSIZE) as usize;
    let count = read_u16(image, E_PHNUM) as usize;
    (0..count)
        .map(|index| table + index * entry_size)
        .find(|&header| read_u32(image, header) == PT_TLS)
        .map(|header| {
            (
                read_u64(image, header + P_MEMSZ),
                read_u64(image, header + P_ALIGN),
            )
        })
}
