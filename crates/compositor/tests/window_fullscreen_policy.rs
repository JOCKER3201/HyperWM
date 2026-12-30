// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.

use hyperwm_compositor::desktop::view::window::window_fullscreen_policy::{
    FullscreenRequestSuppression, FullscreenStackingContext, WindowFullscreenPolicy,
};
use hyperwm_compositor::managers::fullscreen::fullscreen_types::FullscreenMode;

#[test]
fn window_fullscreen_policy_default_and_effective_stacking() {
    let policy = WindowFullscreenPolicy::default();

    assert!(policy.allowed_over_fullscreen());
    assert!(policy.effective_allowed_over_fullscreen(&FullscreenStackingContext::default()));

    policy.set_allowed_over_fullscreen(false);
    assert!(!policy.effective_allowed_over_fullscreen(&FullscreenStackingContext::default()));
    assert!(
        policy.effective_allowed_over_fullscreen(&FullscreenStackingContext {
            is_fullscreen_window: true,
            ..FullscreenStackingContext::default()
        })
    );
    assert!(
        policy.effective_allowed_over_fullscreen(&FullscreenStackingContext {
            pinned: true,
            ..FullscreenStackingContext::default()
        })
    );
    assert!(
        policy.effective_allowed_over_fullscreen(&FullscreenStackingContext {
            grouped_with_fullscreen: true,
            ..FullscreenStackingContext::default()
        })
    );
}

#[test]
fn window_fullscreen_policy_suppression_domains_are_independent_and_replaceable() {
    let policy = WindowFullscreenPolicy::default();

    policy.set_request_suppression(&FullscreenRequestSuppression {
        fullscreen: true,
        fullscreen_output: true,
        ..FullscreenRequestSuppression::default()
    });
    assert!(policy.request_suppression().fullscreen);
    assert!(!policy.request_suppression().maximize);
    assert!(policy.request_suppression().fullscreen_output);

    policy.set_request_suppression(&FullscreenRequestSuppression {
        maximize: true,
        ..FullscreenRequestSuppression::default()
    });
    assert!(!policy.request_suppression().fullscreen);
    assert!(policy.request_suppression().maximize);
    assert!(!policy.request_suppression().fullscreen_output);
}

#[test]
fn window_fullscreen_policy_pending_requests_distinguish_modes_and_consume() {
    let policy = WindowFullscreenPolicy::default();

    policy.set_pending_client_request(FullscreenMode::Maximized, None);
    assert_eq!(
        policy.pending_client_request().mode,
        Some(FullscreenMode::Maximized)
    );
    assert_eq!(policy.pending_client_request().monitor, None);

    policy.clear_pending_client_mode(FullscreenMode::Fullscreen);
    assert_eq!(
        policy.pending_client_request().mode,
        Some(FullscreenMode::Maximized)
    );

    policy.set_pending_client_request(FullscreenMode::Fullscreen, Some(3));
    assert_eq!(
        policy.pending_client_request().mode,
        Some(FullscreenMode::Fullscreen)
    );
    assert_eq!(policy.pending_client_request().monitor, Some(3));

    let request = policy.consume_pending_client_request();
    assert_eq!(request.mode, Some(FullscreenMode::Fullscreen));
    assert_eq!(request.monitor, Some(3));
    assert_eq!(policy.pending_client_request().mode, None);
    assert_eq!(policy.pending_client_request().monitor, None);
}

#[test]
fn window_fullscreen_policy_expected_maximize_echo_clears_on_next_request() {
    let policy = WindowFullscreenPolicy::default();

    policy.expect_maximize_echo();
    assert!(!policy.consume_expected_maximize_echo(false));
    assert!(!policy.consume_expected_maximize_echo(true));

    policy.expect_maximize_echo();
    assert!(policy.consume_expected_maximize_echo(true));
    assert!(!policy.consume_expected_maximize_echo(true));

    policy.expect_maximize_echo();
    policy.clear_expected_maximize_echo();
    assert!(!policy.consume_expected_maximize_echo(true));
}

#[test]
fn window_fullscreen_policy_pin_and_maximized_restoration_are_independent() {
    let policy = WindowFullscreenPolicy::default();

    policy.set_pin_fullscreened(true);
    assert!(policy.pin_fullscreened());
    assert!(!policy.restore_client_maximized());

    policy.set_restore_client_maximized(true);
    assert!(policy.pin_fullscreened());
    assert!(policy.restore_client_maximized());

    policy.set_pin_fullscreened(false);
    policy.set_restore_client_maximized(false);
    assert!(!policy.pin_fullscreened());
    assert!(!policy.restore_client_maximized());
}
