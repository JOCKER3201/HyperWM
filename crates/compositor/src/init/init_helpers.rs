// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: compositor-init.
//
// getuid/geteuid and prctl(PR_CAP_AMBIENT) go through rustix.

/// Whether the process runs as root through sudo.
pub fn is_sudo() -> bool {
    let uid = rustix::process::getuid();
    let euid = rustix::process::geteuid();
    uid != euid || euid.is_root()
}

/// Lowers the ambient CAP_SYS_NICE capability (a NixOS-specific fix to prevent all children from
/// inheriting it due to how the security wrapper works).
pub fn lower_ambient_caps() {
    // prctl(PR_CAP_AMBIENT, PR_CAP_AMBIENT_LOWER, CAP_SYS_NICE, 0, 0); the result is ignored
    let _ = rustix::thread::configure_capability_in_ambient_set(
        rustix::thread::CapabilitySet::SYS_NICE,
        false,
    );
}
