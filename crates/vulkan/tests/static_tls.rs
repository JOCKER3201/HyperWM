// HyperWM (vulkan-core): regression test of the
// static TLS slack for drivers with initial-exec TLS
// (hyperwm_vulkan::static_tls).
//
// The slack exists only while the program's PT_TLS segment is aligned to at
// least TLS_SEGMENT_ALIGNMENT; without the aligned thread-local (or if the
// linker dropped it) the alignment falls back to that of the largest
// ordinary thread-local, typically 8. This test parses the ELF program
// headers of its own executable (ELF-64 little endian, with std only) and
// checks the alignment of the TLS segment.

use std::fs;

use hyperwm_vulkan::static_tls::{TLS_SEGMENT_ALIGNMENT, reserve};

mod elf;
use elf::{E_PHENTSIZE, E_PHNUM, E_PHOFF, P_ALIGN, P_MEMSZ, PT_TLS, tls_segment};

#[test]
fn test_executable_tls_segment_has_the_slack_alignment() {
    reserve();
    let executable = std::env::current_exe().expect("the path of the test executable");
    let image = fs::read(&executable).expect("the test executable can be read");
    let (size, alignment) = tls_segment(&image).expect("the test executable has a PT_TLS segment");
    assert!(size > 0, "the TLS segment is empty");
    assert!(
        alignment >= TLS_SEGMENT_ALIGNMENT as u64,
        "the PT_TLS segment of {} is aligned to {alignment}; at least {TLS_SEGMENT_ALIGNMENT} keeps room for \
         drivers with initial-exec TLS",
        executable.display()
    );
}

#[test]
fn tls_segment_parser_reads_a_hand_made_header() {
    // An ELF-64 file header followed by two program headers: PT_LOAD, then
    // PT_TLS with memsz 56 and align 8.
    let mut image = vec![0u8; 64 + 2 * 56];
    image[..4].copy_from_slice(b"\x7fELF");
    image[4] = 2;
    image[5] = 1;
    image[E_PHOFF..E_PHOFF + 8].copy_from_slice(&64u64.to_le_bytes());
    image[E_PHENTSIZE..E_PHENTSIZE + 2].copy_from_slice(&56u16.to_le_bytes());
    image[E_PHNUM..E_PHNUM + 2].copy_from_slice(&2u16.to_le_bytes());
    image[64..68].copy_from_slice(&1u32.to_le_bytes());
    let tls = 64 + 56;
    image[tls..tls + 4].copy_from_slice(&PT_TLS.to_le_bytes());
    image[tls + P_MEMSZ..tls + P_MEMSZ + 8].copy_from_slice(&56u64.to_le_bytes());
    image[tls + P_ALIGN..tls + P_ALIGN + 8].copy_from_slice(&8u64.to_le_bytes());
    assert_eq!(tls_segment(&image), Some((56, 8)));
    image[tls..tls + 4].copy_from_slice(&1u32.to_le_bytes());
    assert_eq!(tls_segment(&image), None);
}

#[test]
fn slack_is_aligned_in_threads() {
    reserve();
    assert_eq!(
        hyperwm_vulkan::static_tls::slack_address() % TLS_SEGMENT_ALIGNMENT,
        0
    );
    let addresses: Vec<usize> = (0..4)
        .map(|_| {
            std::thread::spawn(|| {
                reserve();
                hyperwm_vulkan::static_tls::slack_address()
            })
        })
        .map(|thread| thread.join().unwrap())
        .collect();
    assert!(
        addresses
            .iter()
            .all(|address| address % TLS_SEGMENT_ALIGNMENT == 0)
    );
}
