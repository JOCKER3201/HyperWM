// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The Xwayland server itself: it starts with the instance, runs in private
//! namespaces without a GPU, listens only on path sockets inside the
//! instance's runtime directory, and is gone once the instance ends.

use std::os::unix::fs::MetadataExt;
use std::time::Duration;

use hyperwm_acceptance::{Suite, Test, TestCase, TestResult, check, check_eq};

use crate::support::{
    FIRST_MAP, STEP, fd_targets, find_xwayland, is_x_socket_name, listeners, namespace, options,
    poll_until, socket_inodes, spawn_x11, wait_xwayland, x11_display,
};

pub fn suite() -> Suite {
    Suite {
        name: "server",
        options,
        tests: vec![
            TestCase::new("server_runs_isolated", server_runs_isolated),
            TestCase::new(
                "server_ends_with_the_instance",
                server_ends_with_the_instance,
            ),
        ],
    }
}

/// Xwayland runs under the compositor in its own user, mount and network
/// namespaces, without glamor and without any /dev/dri node, and neither it
/// nor the compositor listens on an X socket outside the runtime directory.
fn server_runs_isolated(t: &mut Test) -> TestResult {
    let display = x11_display(t)?;
    let runtime = t.runtime_dir().to_path_buf();
    check!(
        t,
        display.starts_with(&runtime),
        "the X socket {} is inside the instance's runtime directory {}",
        display.display(),
        runtime.display()
    );

    // a client makes sure the server finished its start
    let mut client = spawn_x11(t, "x11-isolation", &[])?;
    let xwayland = wait_xwayland(t, FIRST_MAP)?;
    let compositor = t.pid();
    check_eq!(
        t,
        hyperwm_acceptance::procs::ppid_of(xwayland),
        Some(compositor)
    );
    let cmdline = hyperwm_acceptance::procs::cmdline_of(xwayland);
    t.log(format!("Xwayland pid {xwayland}: {cmdline}"));
    check!(
        t,
        cmdline.contains(" -rootless") && cmdline.contains(" -listenfd "),
        "Xwayland runs rootless on the descriptors the compositor passed: {cmdline}"
    );

    for kind in ["user", "mnt", "net"] {
        let own = namespace("self", kind);
        let server = namespace(&xwayland.to_string(), kind);
        t.log(format!(
            "{kind} namespace: harness {own:?}, Xwayland {server:?}"
        ));
        check!(
            t,
            server.is_some() && server != own,
            "Xwayland has a {kind} namespace of its own"
        );
    }

    let environ = hyperwm_acceptance::procs::environ_of(xwayland);
    check!(
        t,
        environ.iter().any(|e| e == "XWAYLAND_NO_GLAMOR=1"),
        "glamor is off in Xwayland's environment"
    );
    // Xwayland gets no DISPLAY (the stand-in removes the compositor's) and
    // only this instance's Wayland display
    let wayland_display = t.wayland_display().to_string();
    let inherited_display: Vec<&String> = environ
        .iter()
        .filter(|e| e.starts_with("DISPLAY="))
        .collect();
    check!(
        t,
        inherited_display.is_empty(),
        "Xwayland runs without DISPLAY (got {inherited_display:?})"
    );
    for entry in &environ {
        if let Some(value) = entry.strip_prefix("WAYLAND_DISPLAY=") {
            check_eq!(t, value, wayland_display);
        }
    }

    let targets = fd_targets(xwayland);
    t.log(format!("Xwayland descriptors: {targets:?}"));
    let gpu: Vec<&String> = targets
        .iter()
        .filter(|p| p.starts_with("/dev/dri"))
        .collect();
    check!(
        t,
        gpu.is_empty(),
        "Xwayland has no /dev/dri node open (got {gpu:?})"
    );
    let dri = std::fs::read_dir(format!("/proc/{xwayland}/root/dev/dri"))
        .map(|d| d.flatten().map(|e| e.file_name()).collect::<Vec<_>>());
    t.log(format!("/dev/dri as Xwayland sees it: {dri:?}"));
    check!(
        t,
        dri.as_ref().map_or(true, |entries| entries.is_empty()),
        "/dev/dri is empty in Xwayland's mount namespace"
    );

    // Xwayland's /tmp is the private directory next to the socket directory
    let private_tmp = display
        .parent()
        .and_then(|x11| x11.parent())
        .map(|d| d.join("tmp"));
    let server_tmp = std::fs::metadata(format!("/proc/{xwayland}/root/tmp")).ok();
    let expected_tmp = private_tmp.as_ref().and_then(|p| std::fs::metadata(p).ok());
    check!(
        t,
        matches!((&server_tmp, &expected_tmp), (Some(a), Some(b)) if a.ino() == b.ino() && a.dev() == b.dev()),
        "Xwayland's /tmp is the private directory {:?}",
        private_tmp
    );

    // listening sockets of the compositor and Xwayland in the harness's
    // (the host's) network namespace: only paths in the runtime directory
    let host = std::fs::read_to_string("/proc/self/net/unix").unwrap_or_default();
    let mut ours = socket_inodes(compositor);
    ours.extend(socket_inodes(xwayland));
    let listening: Vec<_> = listeners(&host)
        .into_iter()
        .filter(|l| ours.contains(&l.inode))
        .collect();
    t.log(format!(
        "listening sockets of the compositor and Xwayland: {listening:?}"
    ));
    for l in &listening {
        check!(
            t,
            !l.name.starts_with('@'),
            "no abstract socket in the host's network namespace ({})",
            l.name
        );
        check!(
            t,
            l.name.is_empty() || l.name.starts_with(&runtime.display().to_string()),
            "socket {} is inside the runtime directory",
            l.name
        );
    }
    let x_listeners: Vec<_> = listening
        .iter()
        .filter(|l| is_x_socket_name(&l.name))
        .collect();
    check!(
        t,
        !x_listeners.is_empty(),
        "the X display sockets are among the listening sockets"
    );
    // Xwayland itself listens on nothing in its own namespace
    let server_net =
        std::fs::read_to_string(format!("/proc/{xwayland}/net/unix")).unwrap_or_default();
    let own_listeners = listeners(&server_net);
    t.log(format!(
        "listening sockets in Xwayland's network namespace: {own_listeners:?}"
    ));
    check!(
        t,
        own_listeners.iter().all(|l| !is_x_socket_name(&l.name)),
        "Xwayland created no X socket of its own"
    );

    client.kill();
    Ok(())
}

/// Xwayland starts with the instance (no X11 client needed) and exits with
/// it; the next instance starts a server of its own.
fn server_ends_with_the_instance(t: &mut Test) -> TestResult {
    let first = wait_xwayland(t, FIRST_MAP)?;
    let first_display = x11_display(t)?;
    t.log(format!(
        "Xwayland pid {first} on {}",
        first_display.display()
    ));
    let restarted = t.restart();
    if let Err(e) = restarted {
        return Err(t.fail(format!("the instance does not restart: {e}")));
    }
    let gone = poll_until(STEP, || !hyperwm_acceptance::procs::alive(first));
    check!(t, gone, "the old instance's Xwayland (pid {first}) is gone");
    let second = wait_xwayland(t, FIRST_MAP)?;
    check!(
        t,
        second != first,
        "the new instance runs a new Xwayland (pid {second})"
    );
    check!(
        t,
        poll_until(Duration::from_millis(500), || !first_display.exists()),
        "the old instance removed its X socket {}",
        first_display.display()
    );
    check!(
        t,
        find_xwayland(t) == Some(second),
        "exactly the new server runs under the new compositor"
    );
    Ok(())
}
