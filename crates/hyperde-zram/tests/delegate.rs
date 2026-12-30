// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// DelegateCgroup of org.hyperde.Memory1 (hyperde_zram::delegate, served by
// hyperde_zram::service::MemoryService) on the simulated machine of
// tests/zram_support, whose cgroup v2 tree plays the kernel's delegation rules
// (Documentation/admin-guide/cgroup-v2.rst): a controller is enabled below a
// cgroup only when the cgroup has it, and outside the root only while it holds
// no process; rmdir fails with children or processes. Expected values come
// from docs/BACKGROUND.md section 7 ("Expected constraints": the delegatee owns
// cgroup.procs, cgroup.subtree_control, cgroup.freeze and cgroup.kill, with
// memory, cpu and io enabled in the parent's subtree_control) and section 3.6
// (memory.low on the delegated root and above it), and from the module's
// documentation in crates/hyperde-dbus/src/memory.rs.

mod zram_support;

use std::sync::Arc;

use hyperde_dbus::memory::MemoryHandler;
use hyperde_zram::authority::Credentials;
use zbus::fdo;
use zram_support::Sim;
use zram_support::delegation::*;

#[test]
fn a_session_gets_a_cgroup_of_its_own_with_the_controllers_and_the_caller_in_it() {
    let r = rig("layout");
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), LAYOUT);
    assert!(flag(&d, "created"));
    assert!(flag(&d, "moved"));
    assert_eq!(list(&d, "controllers"), ["cpu", "io", "memory"]);
    assert!(
        list(&d, "warnings").is_empty(),
        "{:?}",
        list(&d, "warnings")
    );

    // The caller lives there now, and nowhere else.
    assert_eq!(r.sim.cgroup_procs(LAYOUT), [500]);
    assert!(r.sim.cgroup_procs("").is_empty());
    assert_eq!(r.sim.cgroup_of(500), format!("0::{LAYOUT}"));

    // The controllers are enabled in every ancestor, so that the delegated
    // cgroup has them; its own subtree_control is the delegatee's.
    for ancestor in ["", "/hyperde", "/hyperde/user-1000"] {
        let enabled = words(&r.sim, &format!("{MOUNT}{ancestor}/cgroup.subtree_control"));
        for controller in ["cpu", "io", "memory"] {
            assert!(
                enabled.iter().any(|c| c == controller),
                "{ancestor}: {enabled:?}"
            );
        }
    }
    assert!(words(&r.sim, &format!("{MOUNT}{LAYOUT}/cgroup.subtree_control")).is_empty());
    assert_eq!(
        words(&r.sim, &format!("{MOUNT}{LAYOUT}/cgroup.controllers")),
        ["cpu", "io", "memory"]
    );

    // memory.low is max on the ancestors below the root (the root has none)
    // and on the delegated root, so that finite values below count in full.
    for cgroup in ["/hyperde", "/hyperde/user-1000", LAYOUT] {
        assert_eq!(
            r.sim.get(&format!("{MOUNT}{cgroup}/memory.low")).trim(),
            "max",
            "{cgroup}"
        );
    }
    assert!(!r.sim.has_cgroup("/hyperde/user-1000/session-7/anything"));
}

#[test]
fn the_delegatee_owns_the_directory_and_the_four_files_and_nothing_above() {
    let r = rig("owner");
    r.delegate().unwrap();
    assert_eq!(r.sim.owner_of(&format!("{MOUNT}{LAYOUT}")), 1000);
    for file in FILES {
        assert_eq!(
            r.sim.owner_of(&format!("{MOUNT}{LAYOUT}/{file}")),
            1000,
            "{file}"
        );
    }
    // The ancestors stay root's: the user cannot enable or protect anything
    // there, only below the delegated cgroup.
    for ancestor in ["", "/hyperde", "/hyperde/user-1000"] {
        assert_eq!(
            r.sim.owner_of(&format!("{MOUNT}{ancestor}")),
            0,
            "{ancestor}"
        );
    }
    assert_eq!(r.sim.owner_of(&format!("{MOUNT}{LAYOUT}/memory.low")), 0);
}

#[test]
fn the_order_is_ancestors_first_the_move_before_the_files() {
    let r = rig("order");
    r.delegate().unwrap();
    let at = |line: &str| {
        r.sim
            .position(line)
            .unwrap_or_else(|| panic!("{line} not in {:?}", r.sim.log()))
    };
    // Each cgroup gets the controllers from its parent before it passes them
    // on: the root's write comes before the child's.
    assert!(
        at(&format!("write {MOUNT}/cgroup.subtree_control +memory"))
            < at(&format!(
                "write {MOUNT}/hyperde/cgroup.subtree_control +memory"
            ))
    );
    assert!(
        at(&format!(
            "write {MOUNT}/hyperde/cgroup.subtree_control +memory"
        )) < at(&format!(
            "write {MOUNT}/hyperde/user-1000/cgroup.subtree_control +memory"
        ))
    );
    // The caller is in the cgroup (and checked) before the user gets the
    // cgroup: a reused process id never puts another process into a cgroup
    // whose cgroup.kill and cgroup.freeze the user holds (the review of the
    // session's security).
    let moved = at(&format!("write {MOUNT}{LAYOUT}/cgroup.procs 500"));
    for file in FILES {
        assert!(
            at(&format!("chown {MOUNT}{LAYOUT}/{file} 1000")) > moved,
            "{file}"
        );
    }
    assert!(at(&format!("chown {MOUNT}{LAYOUT} 1000")) > moved);
}

#[test]
fn a_second_call_changes_nothing() {
    let r = rig("again");
    r.delegate().unwrap();
    r.sim.clear_log();
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), LAYOUT);
    assert!(!flag(&d, "created"));
    assert!(!flag(&d, "moved"));
    assert_eq!(r.sim.cgroup_procs(LAYOUT), [500]);
    let log = r.sim.log();
    assert!(
        log.iter()
            .all(|l| !l.starts_with("mkdir ") && !l.contains("cgroup.procs")),
        "{log:?}"
    );
}

#[test]
fn a_caller_that_made_leaves_below_is_not_moved_back() {
    // The apps' setup moved HyperDE into the leaf `session` (the delegated
    // root holds no processes once controllers are enabled below it): a
    // second call keeps it there, because moving it back into a cgroup whose
    // subtree_control is set would be refused (no internal processes).
    let r = rig("leaf");
    r.delegate().unwrap();
    r.sim.add_cgroup(&format!("{LAYOUT}/session"));
    r.sim.put(
        &format!("{MOUNT}{LAYOUT}/cgroup.subtree_control"),
        "cpu io memory\n",
    );
    r.sim.set_cgroup_of(500, &format!("{LAYOUT}/session"));
    r.sim.clear_log();
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), LAYOUT);
    assert!(!flag(&d, "moved"));
    assert_eq!(r.sim.cgroup_of(500), format!("0::{LAYOUT}/session"));
    assert!(
        r.sim
            .log_with(&format!("write {MOUNT}{LAYOUT}/cgroup.procs"))
            .is_empty()
    );
}

#[test]
fn a_cgroup_already_delegated_to_the_user_is_the_one_used() {
    // A session under a systemd user manager: its cgroup is the user's.
    let r = rig("found");
    let own = "/user.slice/user-1000.slice/user@1000.service";
    r.sim.set_cgroup_of(500, own);
    r.sim.chown_for_test(&format!("{MOUNT}{own}"), 1000);
    for file in FILES {
        r.sim.chown_for_test(&format!("{MOUNT}{own}/{file}"), 1000);
    }
    r.sim.clear_log();
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), own);
    assert!(!flag(&d, "created"));
    assert!(!flag(&d, "moved"));
    assert!(!r.sim.has_cgroup("/hyperde"));
    assert_eq!(r.sim.cgroup_of(500), format!("0::{own}"));
    assert!(r.sim.log_with("mkdir ").is_empty());
}

#[test]
fn a_cgroup_of_another_owner_is_not_taken_for_delegated() {
    let r = rig("foreign");
    let theirs = "/system.slice/login.scope";
    r.sim.set_cgroup_of(500, theirs);
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), LAYOUT);
    assert!(flag(&d, "moved"));
    // The cgroup it left is not touched, apart from the process leaving.
    assert_eq!(r.sim.owner_of(&format!("{MOUNT}{theirs}")), 0);
    assert!(r.sim.cgroup_procs(theirs).is_empty());
}

#[test]
fn a_missing_controller_is_a_warning_and_the_rest_is_delegated() {
    let r = rig("no-io");
    r.sim.add_cgroup_root(&["cpu", "memory", "pids"]);
    let d = r.delegate().unwrap();
    assert_eq!(list(&d, "controllers"), ["cpu", "memory"]);
    let warnings = list(&d, "warnings");
    assert!(
        warnings.iter().any(|w| w.contains("io is not available")),
        "{warnings:?}"
    );
    assert_eq!(text(&d, "path"), LAYOUT);
    assert!(flag(&d, "moved"));
}

#[test]
fn a_kernel_without_cgroup_kill_is_a_warning() {
    let r = rig("no-kill");
    r.sim.add_cgroup(LAYOUT);
    std::fs::remove_file(r.sim.path(&format!("{MOUNT}{LAYOUT}/cgroup.kill"))).unwrap();
    let d = r.delegate().unwrap();
    assert!(
        list(&d, "warnings")
            .iter()
            .any(|w| w.contains("no cgroup.kill")),
        "{:?}",
        list(&d, "warnings")
    );
    assert!(!flag(&d, "created"));
    assert!(flag(&d, "moved"));
}

#[test]
fn an_ancestor_that_refuses_memory_low_is_a_warning() {
    let r = rig("low-refused");
    r.sim
        .reject_write(&format!("{MOUNT}/hyperde/memory.low"), "max");
    let d = r.delegate().unwrap();
    assert!(
        list(&d, "warnings")
            .iter()
            .any(|w| w.contains("cannot set memory.low of /hyperde")),
        "{:?}",
        list(&d, "warnings")
    );
    assert!(flag(&d, "moved"));
    assert_eq!(
        r.sim.get(&format!("{MOUNT}{LAYOUT}/memory.low")).trim(),
        "max"
    );
}

#[test]
fn memory_low_that_somebody_raised_is_not_written_again() {
    let r = rig("low-max");
    r.sim.add_cgroup("/hyperde");
    r.sim.put(
        &format!("{MOUNT}/cgroup.subtree_control"),
        "cpu io memory\n",
    );
    r.sim.put(&format!("{MOUNT}/hyperde/memory.low"), "max\n");
    r.sim.clear_log();
    r.delegate().unwrap();
    assert!(
        r.sim
            .log_with(&format!("write {MOUNT}/hyperde/memory.low"))
            .is_empty()
    );
    // And the controllers that are enabled already are not written again.
    assert!(
        r.sim
            .log_with(&format!("write {MOUNT}/cgroup.subtree_control"))
            .is_empty()
    );
}

#[test]
fn an_ancestor_with_processes_cannot_pass_controllers_on_and_says_so() {
    // The no-internal-process rule: a found cgroup's parent that holds a
    // process (systemd's, not ours) refuses +memory; the delegation still
    // goes on and the warning names the cgroup.
    let r = rig("busy");
    let own = "/svc/own";
    r.sim.set_cgroup_of(500, own);
    r.sim.add_process(501, 1, 0, 50, 0, 1);
    r.sim.set_cgroup_of(501, "/svc");
    r.sim.chown_for_test(&format!("{MOUNT}{own}"), 1000);
    for file in FILES {
        r.sim.chown_for_test(&format!("{MOUNT}{own}/{file}"), 1000);
    }
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), own);
    assert!(
        list(&d, "warnings")
            .iter()
            .any(|w| w.contains("below /svc")),
        "{:?}",
        list(&d, "warnings")
    );
}

#[test]
fn a_process_that_changed_while_it_was_moved_goes_back() {
    // The process id was reused: after the write the process is another one
    // (a different start time). It must not stay in the user's cgroup.
    let r = rig("reused");
    r.sim.after_write.lock().unwrap().insert(
        "cgroup.procs".into(),
        Box::new(|sim: &Sim| {
            if sim.cgroup_of(500).ends_with("session-7") {
                sim.add_process(500, 1, 1000, 999, 0, 7);
                sim.put("/proc/500/cgroup", "0::/hyperde/user-1000/session-7\n");
            }
        }),
    );
    let e = r.delegate().unwrap_err();
    assert!(matches!(e, fdo::Error::Failed(_)), "{e:?}");
    assert_eq!(r.sim.cgroup_of(500), "0::/");
    assert!(r.sim.cgroup_procs(LAYOUT).is_empty());
    // The root's own list got the process back.
    assert_eq!(r.sim.cgroup_procs(""), [500]);
    // While the other process was in it, the cgroup was never the user's.
    assert!(
        r.sim.log_with("chown").is_empty(),
        "{:?}",
        r.sim.log_with("chown")
    );
    assert_eq!(r.sim.owner_of(&format!("{MOUNT}{LAYOUT}/cgroup.kill")), 0);
}

// A cgroup that cannot be given to the user does not keep the caller: it goes
// back where it was.
#[test]
fn a_cgroup_that_cannot_be_given_away_does_not_keep_the_caller() {
    let r = rig("no-chown");
    r.sim
        .fail_chown(&format!("{MOUNT}{LAYOUT}/cgroup.subtree_control"));
    let e = r.delegate().unwrap_err();
    assert!(matches!(e, fdo::Error::Failed(_)), "{e:?}");
    assert_eq!(r.sim.cgroup_of(500), "0::/");
    assert!(r.sim.cgroup_procs(LAYOUT).is_empty());
}

#[test]
fn a_process_that_ended_before_the_move_is_refused() {
    let r = rig("gone");
    *r.authority.credentials.lock().unwrap() = Credentials {
        uid: 1000,
        pid: 777,
    };
    let e = r.delegate().unwrap_err();
    assert!(matches!(e, fdo::Error::InvalidArgs(_)), "{e:?}");
    r.untouched();
}

#[test]
fn every_caller_it_may_not_serve_is_refused_and_nothing_is_written() {
    // root, a setuid process (the ids differ), pid 1 and a request without a
    // sender.
    let r = rig("refused");
    r.sim.add_process(600, 1, 1000, 130, 0, 7);
    r.sim
        .put("/proc/600/status", "Name:\tx\nUid:\t1000\t0\t0\t0\n");
    r.sim.add_process(1, 0, 0, 1, 0, 1);
    r.sim.add_process(700, 1, 0, 140, 0, 8);
    for (uid, pid) in [(1000, 600), (0, 700), (1000, 1), (1000, 4_194_305)] {
        *r.authority.credentials.lock().unwrap() = Credentials { uid, pid };
        let e = r.delegate().unwrap_err();
        assert!(
            matches!(e, fdo::Error::AccessDenied(_) | fdo::Error::InvalidArgs(_)),
            "{uid} {pid}: {e:?}"
        );
        r.untouched();
    }
    // Another user's id with this process: the bus says 1001, /proc says 1000.
    *r.authority.credentials.lock().unwrap() = Credentials {
        uid: 1001,
        pid: 500,
    };
    assert!(matches!(
        r.delegate().unwrap_err(),
        fdo::Error::AccessDenied(_)
    ));
    assert!(matches!(
        r.service.delegate_cgroup(None).unwrap_err(),
        fdo::Error::AccessDenied(_)
    ));
    r.untouched();
    // None of this asked polkit.
    assert!(r.authority.checked().is_empty());
}

#[test]
fn a_caller_without_cgroup_v2_membership_is_an_error() {
    let r = rig("no-v2");
    r.sim.put("/proc/500/cgroup", "1:name=systemd:/foo\n");
    let e = r.delegate().unwrap_err();
    assert!(
        matches!(e, fdo::Error::Failed(ref m) if m.contains("cgroup v2")),
        "{e:?}"
    );
    r.untouched();
}

#[test]
fn a_cgroup_path_that_leaves_the_tree_is_refused() {
    let r = rig("dotdot");
    r.sim.put("/proc/500/cgroup", "0::/../../etc\n");
    assert!(r.delegate().is_err());
    r.untouched();
}

#[test]
fn without_a_login_session_the_process_names_the_cgroup() {
    let r = rig("no-session");
    r.sim.put("/proc/500/sessionid", "4294967295\n");
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), "/hyperde/user-1000/pid-500");
}

#[test]
fn the_cgroups_of_ended_sessions_are_removed_and_live_ones_are_not() {
    let r = rig("prune");
    // Session 3 of this user ended: its leaves are empty. Session 4 is live
    // (a process in a leaf). Another user's session 3 is not ours to touch.
    for dir in [
        "/hyperde/user-1000/session-3/apps/firefox-1",
        "/hyperde/user-1000/session-3/session",
        "/hyperde/user-1000/session-4/compositor",
        "/hyperde/user-1001/session-3/apps",
    ] {
        r.sim.add_cgroup(dir);
    }
    r.sim.add_process(501, 1, 1000, 60, 0, 4);
    r.sim
        .set_cgroup_of(501, "/hyperde/user-1000/session-4/compositor");
    r.delegate().unwrap();
    assert!(!r.sim.has_cgroup("/hyperde/user-1000/session-3"));
    assert!(r.sim.has_cgroup("/hyperde/user-1000/session-4/compositor"));
    assert_eq!(
        r.sim
            .cgroup_procs("/hyperde/user-1000/session-4/compositor"),
        [501]
    );
    assert!(r.sim.has_cgroup("/hyperde/user-1001/session-3/apps"));
    assert!(r.sim.has_cgroup(LAYOUT));
}

#[test]
fn two_users_get_two_cgroups_and_the_second_is_not_the_firsts() {
    let r = rig("two-users");
    r.delegate().unwrap();
    r.sim.add_process(800, 1, 1001, 70, 0, 9);
    r.sim.set_cgroup_of(800, "/");
    *r.authority.credentials.lock().unwrap() = Credentials {
        uid: 1001,
        pid: 800,
    };
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), "/hyperde/user-1001/session-9");
    assert_eq!(
        r.sim
            .owner_of(&format!("{MOUNT}/hyperde/user-1001/session-9")),
        1001
    );
    assert_eq!(r.sim.cgroup_procs(LAYOUT), [500]);
}

#[test]
fn without_a_cgroup_hierarchy_the_request_fails_clearly() {
    let r = rig("no-mount");
    std::fs::remove_dir_all(r.sim.path(MOUNT)).unwrap();
    r.sim.put("/proc/500/cgroup", "0::/\n");
    let e = r.delegate().unwrap_err();
    assert!(matches!(e, fdo::Error::Failed(_)), "{e:?}");
}

// elogind's flat layout: each login session is a top-level cgroup named by
// its id, and elogind (and polkit through it) tells a process's session by the
// first component of its cgroup path. The delegated cgroup is made below the
// session's own cgroup, so that HyperDE, the compositor (and the shell in its
// process) and the apps stay in their session; the session cgroup's other
// processes (the display manager's session process, root's) move to a leaf
// that stays root's, because the session cgroup passes the controllers on
// only while it holds no process itself.

#[test]
fn inside_a_login_session_the_cgroup_is_a_child_of_the_sessions_own() {
    let r = session_rig("session-layout");
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), NESTED);
    assert!(flag(&d, "created"));
    assert!(flag(&d, "moved"));
    assert_eq!(list(&d, "controllers"), ["cpu", "io", "memory"]);
    assert!(
        list(&d, "warnings").is_empty(),
        "{:?}",
        list(&d, "warnings")
    );

    // Nobody left the session: the caller is in the delegated cgroup, the
    // display manager's process in the login leaf, the session cgroup holds
    // no process of its own.
    assert_eq!(r.sim.cgroup_procs(NESTED), [500]);
    assert_eq!(r.sim.cgroup_procs(LOGIN), [400]);
    assert!(r.sim.cgroup_procs(SESSION).is_empty());
    assert_eq!(session_of(&r.sim, 500), "7");
    assert_eq!(session_of(&r.sim, 400), "7");
    assert!(!r.sim.has_cgroup("/hyperde"));

    // The session cgroup passes the controllers on; the delegated cgroup has
    // them for its children, and memory.low counts in full below it.
    let enabled = words(&r.sim, &format!("{MOUNT}{SESSION}/cgroup.subtree_control"));
    for controller in ["cpu", "io", "memory"] {
        assert!(enabled.iter().any(|c| c == controller), "{enabled:?}");
    }
    assert_eq!(
        words(&r.sim, &format!("{MOUNT}{NESTED}/cgroup.controllers")),
        ["cpu", "io", "memory"]
    );
    for cgroup in [SESSION, NESTED] {
        assert_eq!(
            r.sim.get(&format!("{MOUNT}{cgroup}/memory.low")).trim(),
            "max",
            "{cgroup}"
        );
    }

    // Only the delegated cgroup is the user's: the session cgroup and the
    // login leaf stay root's, so the user cannot move root's process into
    // the delegated cgroup (that needs the common ancestor's cgroup.procs).
    assert_eq!(r.sim.owner_of(&format!("{MOUNT}{NESTED}")), 1000);
    for file in FILES {
        assert_eq!(
            r.sim.owner_of(&format!("{MOUNT}{NESTED}/{file}")),
            1000,
            "{file}"
        );
    }
    for cgroup in [SESSION, LOGIN] {
        assert_eq!(r.sim.owner_of(&format!("{MOUNT}{cgroup}")), 0, "{cgroup}");
        assert_eq!(
            r.sim.owner_of(&format!("{MOUNT}{cgroup}/cgroup.procs")),
            0,
            "{cgroup}"
        );
    }
}

#[test]
fn inside_a_login_session_the_caller_moves_before_the_session_passes_controllers_on() {
    // The kernel's order: the session cgroup can enable a controller for its
    // children only once it holds no process, and a cgroup takes a process
    // only while its own subtree_control is empty.
    let r = session_rig("session-order");
    r.delegate().unwrap();
    let caller = r
        .sim
        .position(&format!("write {MOUNT}{NESTED}/cgroup.procs 500"))
        .expect("the caller is moved");
    let leader = r
        .sim
        .position(&format!("write {MOUNT}{LOGIN}/cgroup.procs 400"))
        .expect("the session's other process is moved");
    let controllers = r
        .sim
        .position(&format!(
            "write {MOUNT}{SESSION}/cgroup.subtree_control +memory"
        ))
        .expect("the session cgroup passes memory on");
    let files = r
        .sim
        .position(&format!("chown {MOUNT}{NESTED}/cgroup.procs 1000"))
        .expect("the user gets the delegated cgroup");
    assert!(
        caller < controllers && leader < controllers,
        "{:?}",
        r.sim.log()
    );
    assert!(controllers < files, "{:?}", r.sim.log());
}

#[test]
fn a_session_without_an_audit_id_is_found_by_the_login_managers_record() {
    // elogind names a session without an audit id `c<N>`; its record in
    // /run/systemd/sessions names the user.
    let r = session_rig("session-record");
    r.sim.put("/proc/500/sessionid", "4294967295\n");
    r.sim.set_cgroup_of(400, "/c3");
    r.sim.set_cgroup_of(500, "/c3");
    r.sim.put(
        "/run/systemd/sessions/c3",
        "# This is private data. Do not parse.\nUID=1000\nUSER=someone\nACTIVE=1\n",
    );
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), "/c3/hyperde");
    assert_eq!(r.sim.cgroup_procs("/c3/login"), [400]);
    assert_eq!(session_of(&r.sim, 500), "c3");
}

#[test]
fn a_top_level_cgroup_of_another_users_session_is_not_taken_for_the_callers() {
    // Neither the audit id nor the record makes `/c3` the caller's session:
    // the cgroup is made outside, as without a login session.
    let r = session_rig("session-foreign");
    r.sim.put("/proc/500/sessionid", "4294967295\n");
    r.sim.set_cgroup_of(400, "/c3");
    r.sim.set_cgroup_of(500, "/c3");
    r.sim
        .put("/run/systemd/sessions/c3", "UID=1001\nUSER=other\n");
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), "/hyperde/user-1000/pid-500");
    assert!(!r.sim.has_cgroup("/c3/login"));
    assert_eq!(r.sim.cgroup_procs("/c3"), [400]);
}

#[test]
fn inside_a_login_session_a_cgroup_that_cannot_be_given_away_leaves_the_caller_in_the_session() {
    // The session cgroup passes controllers on by then and takes no process
    // back: the caller goes to the login leaf, still in its session.
    let r = session_rig("session-chown");
    r.sim.fail_chown(&format!("{MOUNT}{NESTED}"));
    let e = r.delegate().unwrap_err();
    assert!(matches!(e, fdo::Error::Failed(_)), "{e:?}");
    assert_eq!(r.sim.cgroup_of(500), format!("0::{LOGIN}"));
    assert!(r.sim.cgroup_procs(NESTED).is_empty());
}

// A session that did not wait for the answer has started its compositor (and
// the compositor its own children) in the session cgroup by the time the
// helper answers. The user could not move them into the delegated cgroup
// later (a move needs the common ancestor's cgroup.procs, which is root's),
// so the caller's own descendants of its user follow it; the display
// manager's process, a process of the user that is not the caller's, and a
// descendant running as another user go to the login leaf.
#[test]
fn inside_a_login_session_the_callers_descendants_follow_it() {
    let r = session_rig("session-descendants");
    descendants_scene(&r);
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), NESTED);
    let mut nested = r.sim.cgroup_procs(NESTED);
    nested.sort_unstable();
    assert_eq!(nested, [500, 600, 610]);
    let mut login = r.sim.cgroup_procs(LOGIN);
    login.sort_unstable();
    assert_eq!(login, [400, 620, 700]);
    assert!(r.sim.cgroup_procs(SESSION).is_empty());
    for pid in [400, 500, 600, 610, 620, 700] {
        assert_eq!(session_of(&r.sim, pid), "7", "{pid}");
    }
    // The caller moves first, its descendants before the rest goes to the
    // login leaf.
    let caller = r
        .sim
        .position(&format!("write {MOUNT}{NESTED}/cgroup.procs 500"))
        .unwrap();
    let child = r
        .sim
        .position(&format!("write {MOUNT}{NESTED}/cgroup.procs 600"))
        .unwrap();
    assert!(caller < child, "{:?}", r.sim.log());
}

#[test]
fn outside_a_login_session_the_callers_descendants_follow_it() {
    let r = rig("descendants");
    r.sim.add_process(600, 500, 1000, 110, 0, 7);
    r.sim.add_process(601, 1, 1000, 105, 0, 7);
    r.sim.set_cgroup_of(600, "/");
    r.sim.set_cgroup_of(601, "/");
    r.sim.clear_log();
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), LAYOUT);
    let mut moved = r.sim.cgroup_procs(LAYOUT);
    moved.sort_unstable();
    assert_eq!(moved, [500, 600]);
    assert_eq!(r.sim.cgroup_of(601), "0::/");
}

#[test]
fn a_descendant_whose_id_was_reused_during_the_move_goes_to_the_login_leaf() {
    let r = session_rig("session-descendant-reused");
    r.sim.add_process(600, 500, 1000, 110, 0, 7);
    r.sim.set_cgroup_of(600, SESSION);
    r.sim.clear_log();
    r.sim.after_write.lock().unwrap().insert(
        "cgroup.procs".into(),
        Box::new(|sim: &Sim| {
            if sim.cgroup_of(600) == format!("0::{NESTED}") {
                // Another process (root's) got the id.
                sim.add_process(600, 1, 0, 999, 0, 7);
                sim.put("/proc/600/cgroup", &format!("0::{NESTED}\n"));
            }
        }),
    );
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), NESTED);
    assert_eq!(r.sim.cgroup_procs(NESTED), [500]);
    assert_eq!(r.sim.cgroup_of(600), format!("0::{LOGIN}"));
}

#[test]
fn inside_a_login_session_a_failed_delegation_leaves_the_descendants_in_the_session() {
    let r = session_rig("session-descendants-chown");
    r.sim.add_process(600, 500, 1000, 110, 0, 7);
    r.sim.set_cgroup_of(600, SESSION);
    r.sim.fail_chown(&format!("{MOUNT}{NESTED}"));
    r.sim.clear_log();
    r.delegate().unwrap_err();
    assert!(r.sim.cgroup_procs(NESTED).is_empty());
    assert_eq!(r.sim.cgroup_of(500), format!("0::{LOGIN}"));
    assert_eq!(r.sim.cgroup_of(600), format!("0::{LOGIN}"));
}

// A delegation the kernel does not finish must not hold every later call
// behind it until the callers' method timeouts: a call that finds one under
// way for longer than DELEGATION_LOCK_WAIT fails, naming the process it waits
// for.
#[test]
fn a_delegation_that_hangs_does_not_hold_the_next_one_behind_it() {
    let r = rig("hang");
    let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let gate = released.clone();
    r.sim.after_write.lock().unwrap().insert(
        format!("{LAYOUT}/cgroup.procs"),
        Box::new(move |_: &Sim| {
            while !gate.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }),
    );
    let service = r.service.clone();
    let first = std::thread::spawn(move || service.delegate_cgroup(Some(CALLER.into())));
    let entered = std::time::Instant::now();
    while r
        .sim
        .position(&format!("write {MOUNT}{LAYOUT}/cgroup.procs 500"))
        .is_none()
    {
        assert!(entered.elapsed() < std::time::Duration::from_secs(10));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    // Another user's login meanwhile.
    r.sim.add_process(501, 1, 1001, 101, 0, 8);
    r.sim.set_cgroup_of(501, "/");
    *r.authority.credentials.lock().unwrap() = Credentials {
        uid: 1001,
        pid: 501,
    };
    let asked = std::time::Instant::now();
    let e = r.delegate().unwrap_err();
    let took = asked.elapsed();
    assert!(
        took >= hyperde_zram::service::DELEGATION_LOCK_WAIT
            && took
                < hyperde_zram::service::DELEGATION_LOCK_WAIT + std::time::Duration::from_secs(2),
        "{took:?}"
    );
    match &e {
        fdo::Error::Failed(message) => assert!(message.contains("process 500"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert!(!r.sim.has_cgroup("/hyperde/user-1001"));

    // Once the first one finishes, the next call is served.
    released.store(true, std::sync::atomic::Ordering::SeqCst);
    first.join().unwrap().unwrap();
    let d = r.delegate().unwrap();
    assert_eq!(text(&d, "path"), "/hyperde/user-1001/session-8");
}
