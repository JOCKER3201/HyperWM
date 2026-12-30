// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The apps' setup (hyperde::apps::Apps::setup) on the cgroup tree that
// org.hyperde.Memory1's DelegateCgroup (hyperde_zram::service::MemoryService)
// leaves, on the simulated machine of crates/hyperde-zram/tests/zram_support
// (shared by path: the delegation's tests are in that crate, these three need
// the apps and so HyperDE's crate). Expected values come from
// docs/BACKGROUND.md section 7 ("Expected constraints") and section 3.6.

#[path = "../../hyperde-zram/tests/zram_support/mod.rs"]
mod zram_support;

use hyperde::apps::settings::AppSettings;
use hyperde::apps::{Apps, AppsConfig, KernelRoots};
use zram_support::Sim;
use zram_support::delegation::*;

/// The apps' configuration on the simulated machine, with `root` as the
/// delegated cgroup.
fn apps_on(sim: &Sim, root: &str) -> Apps {
    let mut config = AppsConfig::new(
        sim.path("/run/user"),
        sim.path("/state"),
        vec![sim.path("/data")],
    );
    config.roots = KernelRoots {
        cgroup_mount: sim.path(MOUNT),
        proc_root: sim.path("/proc"),
        sys_root: sim.path("/sys"),
    };
    config.cgroup_root = Some(root.into());
    Apps::new(config, AppSettings::default())
}

#[test]
fn what_the_apps_setup_needs_is_there() {
    // The apps' own setup on the tree the helper left, with the cgroup the
    // helper named as the delegated root.
    let r = rig("apps-setup");
    let d = r.delegate().unwrap();
    let apps = apps_on(&r.sim, &text(&d, "path"));
    apps.setup()
        .expect("the delegated cgroup is enough for the apps' layout");
    for leaf in ["session", "compositor", "apps"] {
        assert!(r.sim.has_cgroup(&format!("{LAYOUT}/{leaf}")), "{leaf}");
    }
    // The controllers the helper passed down are enabled again below, for
    // the app leaves.
    // (A plain directory keeps what is appended, one `+controller` per
    // line; the kernel applies each.)
    assert_eq!(
        words(&r.sim, &format!("{MOUNT}{LAYOUT}/cgroup.subtree_control")),
        ["+cpu", "+io", "+memory"]
    );
    assert_eq!(
        apps.cgroup_root().unwrap(),
        r.sim.path(&format!("{MOUNT}{LAYOUT}"))
    );
}

#[test]
fn inside_a_login_session_the_apps_setup_and_a_second_call_keep_everyone_in_it() {
    let r = session_rig("session-apps");
    let d = r.delegate().unwrap();
    let apps = apps_on(&r.sim, &text(&d, "path"));
    apps.setup()
        .expect("the delegated cgroup is enough for the apps' layout");
    for leaf in ["session", "compositor", "apps"] {
        assert!(r.sim.has_cgroup(&format!("{NESTED}/{leaf}")), "{leaf}");
    }
    // HyperDE went to the leaf `session`, inside its login session (the
    // apps' setup writes the plain files of the simulated tree directly, so
    // the leaf's list tells).
    assert_eq!(r.sim.cgroup_procs(&format!("{NESTED}/session")), [500]);

    // A second call finds the delegated cgroup and moves nothing.
    r.sim.clear_log();
    let again = r.delegate().unwrap();
    assert_eq!(text(&again, "path"), NESTED);
    assert!(!flag(&again, "created"));
    assert!(!flag(&again, "moved"));
    assert_eq!(r.sim.cgroup_procs(&format!("{NESTED}/session")), [500]);
    assert_eq!(r.sim.cgroup_procs(LOGIN), [400]);
    assert_eq!(session_of(&r.sim, 500), "7");
}

#[test]
fn inside_a_login_session_the_apps_setup_puts_the_callers_descendants_in_its_leaf() {
    // A session that did not wait for the answer has started its compositor
    // in the session cgroup (see the delegation's own test of the
    // descendants in crates/hyperde-zram).
    let r = session_rig("session-descendants-apps");
    descendants_scene(&r);
    r.delegate().unwrap();

    // The apps' setup then puts everyone in the delegated root into its leaf
    // `session`, where HyperDE can place the compositor.
    let apps = apps_on(&r.sim, NESTED);
    apps.setup().unwrap();
    let mut session = r.sim.cgroup_procs(&format!("{NESTED}/session"));
    session.sort_unstable();
    assert_eq!(session, [500, 600, 610]);
}
