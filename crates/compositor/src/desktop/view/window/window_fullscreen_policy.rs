// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.

use hyperwm_utils::memory::Mut;

use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::shared_defs::MonitorId;

/// The fullscreen stacking context.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FullscreenStackingContext {
    pub is_fullscreen_window: bool,
    pub pinned: bool,
    pub grouped_with_fullscreen: bool,
}

/// The fullscreen request suppression.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FullscreenRequestSuppression {
    pub fullscreen: bool,
    pub maximize: bool,
    pub fullscreen_output: bool,
}

/// The pending client fullscreen request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PendingClientFullscreenRequest {
    pub mode: Option<FullscreenMode>,
    pub monitor: Option<MonitorId>,
}

/// The window fullscreen policy.
pub struct WindowFullscreenPolicy {
    allowed_over_fullscreen: Mut<bool>,
    request_suppression: Mut<FullscreenRequestSuppression>,
    pending_client_request: Mut<PendingClientFullscreenRequest>,
    expects_maximize_echo: Mut<bool>,
    pin_fullscreened: Mut<bool>,
    restore_client_maximized: Mut<bool>,
}

impl Default for WindowFullscreenPolicy {
    fn default() -> Self {
        WindowFullscreenPolicy {
            allowed_over_fullscreen: Mut::new(true),
            request_suppression: Mut::new(FullscreenRequestSuppression::default()),
            pending_client_request: Mut::new(PendingClientFullscreenRequest::default()),
            expects_maximize_echo: Mut::new(false),
            pin_fullscreened: Mut::new(false),
            restore_client_maximized: Mut::new(false),
        }
    }
}

impl hyperwm_utils::memory::Object for WindowFullscreenPolicy {}

impl WindowFullscreenPolicy {
    /// The allowed over fullscreen.
    pub fn allowed_over_fullscreen(&self) -> bool {
        self.allowed_over_fullscreen.get()
    }

    /// Sets the allowed over fullscreen.
    pub fn set_allowed_over_fullscreen(&self, allowed: bool) {
        self.allowed_over_fullscreen.set(allowed);
    }

    /// The effective allowed over fullscreen.
    pub fn effective_allowed_over_fullscreen(&self, context: &FullscreenStackingContext) -> bool {
        context.is_fullscreen_window
            || context.pinned
            || self.allowed_over_fullscreen.get()
            || context.grouped_with_fullscreen
    }

    /// The request suppression.
    pub fn request_suppression(&self) -> FullscreenRequestSuppression {
        self.request_suppression.get()
    }

    /// Sets the request suppression.
    pub fn set_request_suppression(&self, suppression: &FullscreenRequestSuppression) {
        self.request_suppression.set(*suppression);
    }

    /// The pending client request.
    pub fn pending_client_request(&self) -> PendingClientFullscreenRequest {
        self.pending_client_request.get()
    }

    /// Sets the pending client request.
    pub fn set_pending_client_request(&self, mode: FullscreenMode, monitor: Option<MonitorId>) {
        self.pending_client_request.borrow_mut().mode = Some(mode);
        if mode == FullscreenMode::Fullscreen {
            self.pending_client_request.borrow_mut().monitor = monitor;
        } else {
            self.pending_client_request.borrow_mut().monitor = None;
        }
    }

    /// Clears the pending client mode.
    pub fn clear_pending_client_mode(&self, mode: FullscreenMode) {
        if self.pending_client_request.borrow().mode != Some(mode) {
            return;
        }

        self.pending_client_request
            .set(PendingClientFullscreenRequest::default());
    }

    /// The consume pending client request.
    pub fn consume_pending_client_request(&self) -> PendingClientFullscreenRequest {
        let request = self.pending_client_request.get();
        self.pending_client_request
            .set(PendingClientFullscreenRequest::default());
        request
    }

    /// The expect maximize echo.
    pub fn expect_maximize_echo(&self) {
        self.expects_maximize_echo.set(true);
    }

    /// Clears the expected maximize echo.
    pub fn clear_expected_maximize_echo(&self) {
        self.expects_maximize_echo.set(false);
    }

    /// The consume expected maximize echo.
    pub fn consume_expected_maximize_echo(&self, maximized: bool) -> bool {
        if !self.expects_maximize_echo.get() {
            return false;
        }

        self.expects_maximize_echo.set(false);
        maximized
    }

    /// The pin fullscreened.
    pub fn pin_fullscreened(&self) -> bool {
        self.pin_fullscreened.get()
    }

    /// Sets the pin fullscreened.
    pub fn set_pin_fullscreened(&self, pin_fullscreened: bool) {
        self.pin_fullscreened.set(pin_fullscreened);
    }

    /// The restore client maximized.
    pub fn restore_client_maximized(&self) -> bool {
        self.restore_client_maximized.get()
    }

    /// Sets the restore client maximized.
    pub fn set_restore_client_maximized(&self, restore: bool) {
        self.restore_client_maximized.set(restore);
    }
}
