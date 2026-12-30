// HyperWM (vulkan-core). Written from
// the description in docs/FOUNDATION.md ("NVIDIA TLS workaround"); the same
// workaround exists in the HyperTK project (same owner), which served as a
// reference for the pattern only.

//! Slack in the static TLS block for Vulkan drivers that are `dlopen`ed with
//! initial-exec thread-local storage.
//!
//! # The defect
//!
//! The Vulkan loader opens the installable client drivers at run time. A
//! shared object built with the initial-exec TLS model (flag
//! `DF_STATIC_TLS`; the proprietary NVIDIA driver is one) cannot get its
//! thread-local block allocated lazily: it addresses that block at a fixed
//! offset from the thread pointer, so the block has to fit into the static
//! TLS area that each thread received when it started. C libraries keep a
//! small surplus in that area for such late arrivals.
//!
//! Chimera Linux ships a musl variant for the NVIDIA driver
//! (`musl-nvidia`, patch `091-nvidia-ldso-tls-prealloc`) that adds such a
//! surplus of 128 bytes. When the program has TLS of its own (every Rust
//! program has), the thread start-up layout leaves the surplus out of the
//! allocation, and the driver's block is placed 24 bytes below the start of
//! the program's TLS allocation. The driver then writes its thread-local
//! variables into whatever memory precedes that allocation (a neighbouring
//! heap block, or libc globals) during `vkCreateInstance` and later.
//!
//! # The workaround
//!
//! One thread-local with an alignment of [`TLS_SEGMENT_ALIGNMENT`] bytes
//! raises the alignment of the program's `PT_TLS` segment to 128. To honour
//! that alignment, the C library pads each thread's TLS allocation (musl and
//! glibc reserve up to twice the alignment and round the program's block up
//! to it), which opens a gap of unused bytes in front of the program's TLS
//! block. The misplaced driver block lands in that gap, which nothing else
//! uses. The cost is a few hundred bytes per thread and nothing at run time;
//! the layout is harmless on every other libc.
//!
//! The thread-local only has an effect while the linker keeps it, so
//! [`reserve`] touches it; [`crate::loader::load_entry`] calls it before the
//! loader (and with it any driver) is opened. A program that opens a
//! Vulkan driver by other means calls it itself first.
//!
//! The regression test `tests/static_tls.rs` reads the `PT_TLS` program
//! header of its own executable and checks the alignment.

use std::cell::Cell;

/// The alignment the program's TLS segment is raised to.
pub const TLS_SEGMENT_ALIGNMENT: usize = 128;

/// A byte with the segment alignment: the alignment, not the size, opens
/// the gap.
#[repr(align(128))]
#[derive(Clone, Copy)]
struct AlignedSlack(u8);

// The attribute and the constant must agree.
const _: () = assert!(std::mem::align_of::<AlignedSlack>() == TLS_SEGMENT_ALIGNMENT);

thread_local! {
    static SLACK: Cell<AlignedSlack> = const { Cell::new(AlignedSlack(0)) };
}

/// Keeps the aligned thread-local alive in the link. [`crate::loader`] calls
/// it before the Vulkan loader, and with it the drivers, is opened.
pub fn reserve() {
    SLACK.with(|slack| {
        // `black_box` keeps the optimiser from removing the access, and with
        // it the thread-local.
        let value = std::hint::black_box(slack.get().0);
        slack.set(AlignedSlack(value));
    });
}

/// The address of the calling thread's aligned thread-local (for tests).
pub fn slack_address() -> usize {
    SLACK.with(|slack| slack as *const Cell<AlignedSlack> as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slack_is_aligned_on_every_thread() {
        reserve();
        assert_eq!(slack_address() % TLS_SEGMENT_ALIGNMENT, 0);
        let other = std::thread::spawn(|| {
            reserve();
            slack_address()
        })
        .join()
        .unwrap();
        assert_eq!(other % TLS_SEGMENT_ALIGNMENT, 0);
        assert_ne!(other, slack_address(), "each thread has its own block");
    }
}
