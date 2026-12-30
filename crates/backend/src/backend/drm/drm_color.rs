// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The DRM backend is split by owner; see drm.rs.

//! Colour state of DRM outputs: gamma and degamma LUT sizes and the CTM
//! submission rule.

use hyperwm_utils::math::Mat3x3;
use hyperwm_utils::memory::Sp;

use crate::backend::backend::BackendLogLevel;
use crate::backend::drm::drm::{DrmConnector, DrmOutput};
use crate::backend::drm::props::get_drm_prop;
use crate::output::output::{InternalState, OUTPUT_STATE_CTM};

pub(crate) fn should_submit_ctm(
    connector: &Sp<DrmConnector>,
    state: &InternalState,
    modeset: bool,
) -> bool {
    if state.committed & OUTPUT_STATE_CTM != 0 {
        return true;
    }

    if !modeset {
        return false;
    }

    if !(state.ctm == Mat3x3::identity()) {
        return true;
    }

    let crtc = connector.crtc.get();
    crtc.props.borrow().values.ctm != 0 && !crtc.atomic.borrow().ctm_state_known
}

impl DrmOutput {
    pub fn get_gamma_size(&self) -> usize {
        let backend = self.backend.get();
        if !backend.pin().atomic.get() {
            backend.pin().log(
                BackendLogLevel::Error,
                "No support for gamma on the legacy iface",
            );
            return 0;
        }

        let crtc = self.connector.pin().crtc.get();
        if !crtc.valid() {
            backend
                .pin()
                .log(BackendLogLevel::Error, "Can't get gamma size: no crtc");
            return 0;
        }

        let fd = backend.pin().gpu.pin().fd.get();
        let Some(size) = get_drm_prop(fd, crtc.id.get(), crtc.props.borrow().values.gamma_lut_size)
        else {
            backend
                .pin()
                .log(BackendLogLevel::Error, "Couldn't get the gamma_size prop");
            return 0;
        };

        size as usize
    }

    pub fn get_de_gamma_size(&self) -> usize {
        let backend = self.backend.get();
        if !backend.pin().atomic.get() {
            backend.pin().log(
                BackendLogLevel::Error,
                "No support for gamma on the legacy iface",
            );
            return 0;
        }

        let crtc = self.connector.pin().crtc.get();
        if !crtc.valid() {
            backend
                .pin()
                .log(BackendLogLevel::Error, "Can't get degamma size: no crtc");
            return 0;
        }

        let fd = backend.pin().gpu.pin().fd.get();
        let Some(size) = get_drm_prop(
            fd,
            crtc.id.get(),
            crtc.props.borrow().values.degamma_lut_size,
        ) else {
            backend
                .pin()
                .log(BackendLogLevel::Error, "Couldn't get the degamma_size prop");
            return 0;
        };

        size as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::drm::drm::DrmCrtc;
    use hyperwm_utils::memory::make_shared;

    fn connector_with_crtc(ctm_prop: u32, ctm_state_known: bool) -> Sp<DrmConnector> {
        let crtc = make_shared(DrmCrtc::default());
        crtc.props.borrow_mut().values.ctm = ctm_prop;
        crtc.atomic.borrow_mut().ctm_state_known = ctm_state_known;
        let connector = make_shared(DrmConnector::default());
        connector.crtc.set(crtc);
        connector
    }

    // Expected values follow the four rules that decide whether a CTM is submitted, in order.

    #[test]
    fn committed_ctm_is_always_submitted() {
        let connector = connector_with_crtc(0, true);
        let state = InternalState {
            committed: OUTPUT_STATE_CTM,
            ..Default::default()
        };
        assert!(should_submit_ctm(&connector, &state, false));
        assert!(should_submit_ctm(&connector, &state, true));
    }

    #[test]
    fn uncommitted_ctm_is_not_submitted_without_a_modeset() {
        let connector = connector_with_crtc(42, false);
        let state = InternalState {
            ctm: Mat3x3::from_array([0.5, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.5]),
            ..Default::default()
        };
        assert!(!should_submit_ctm(&connector, &state, false));
    }

    #[test]
    fn modeset_submits_a_non_identity_ctm() {
        let connector = connector_with_crtc(0, true);
        let state = InternalState {
            ctm: Mat3x3::from_array([0.5, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.5]),
            ..Default::default()
        };
        assert!(should_submit_ctm(&connector, &state, true));
    }

    #[test]
    fn modeset_with_identity_submits_only_when_the_kernel_state_is_unknown() {
        let state = InternalState::default();
        // CTM property present, kernel state unknown: submit (to reset a stale CTM).
        assert!(should_submit_ctm(
            &connector_with_crtc(42, false),
            &state,
            true
        ));
        // CTM property present, kernel state known: nothing to do.
        assert!(!should_submit_ctm(
            &connector_with_crtc(42, true),
            &state,
            true
        ));
        // No CTM property on the CRTC.
        assert!(!should_submit_ctm(
            &connector_with_crtc(0, false),
            &state,
            true
        ));
    }
}
