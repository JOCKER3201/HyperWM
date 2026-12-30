// HyperWM (vulkan-core): regression test that the
// Vulkan loader entry point keeps the static TLS slack linked
// (hyperwm_vulkan::static_tls).
//
// The aligned thread-local only reaches a program while code that the
// program uses refers to it: the linker drops unreferenced sections, the
// TLS block included. A compositor never calls static_tls::reserve itself;
// it opens Vulkan through loader::load_entry, which must refer to it. This
// executable therefore uses load_entry and nothing else of static_tls (the
// sibling test tests/static_tls.rs calls reserve directly, so it cannot
// notice a load_entry that stopped calling it), and checks the alignment of
// its own PT_TLS segment.

use hyperwm_vulkan::static_tls::TLS_SEGMENT_ALIGNMENT;
use hyperwm_vulkan::testing::{DriverPolicy, set_driver_policy};

mod elf;
use elf::tls_segment;

#[test]
fn load_entry_keeps_the_tls_slack_in_the_program() {
    // An ordinary test: no driver may be loaded, so load_entry returns at
    // once. What matters is that this program refers to it.
    set_driver_policy(DriverPolicy::Forbidden);
    assert!(
        hyperwm_vulkan::loader::load_entry().is_err(),
        "the driver policy forbids opening the loader"
    );
    let executable = std::env::current_exe().expect("the path of the test executable");
    let image = std::fs::read(&executable).expect("the test executable can be read");
    let (_, alignment) = tls_segment(&image).expect("the test executable has a PT_TLS segment");
    assert!(
        alignment >= TLS_SEGMENT_ALIGNMENT as u64,
        "the PT_TLS segment of {} is aligned to {alignment}: loader::load_entry no longer keeps the aligned \
         thread-local of static_tls linked",
        executable.display()
    );
}
