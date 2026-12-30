// HyperWM tests of the release assertion macros.

use hyperwm_utils::{release_assert, release_assert_msg};

#[test]
fn misc_release_assert_passes() {
    release_assert!(1 + 1 == 2);
    release_assert_msg!(true, "never printed");
}

#[test]
#[should_panic(expected = "Assertion failed: 1 + 1 == 3")]
fn misc_release_assert_fails() {
    release_assert!(1 + 1 == 3);
}

#[test]
#[should_panic(expected = "(the message)")]
fn misc_release_assert_msg_fails() {
    release_assert_msg!(false, "the message");
}
