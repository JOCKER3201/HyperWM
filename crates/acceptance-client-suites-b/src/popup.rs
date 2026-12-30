// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Rendering of `xdg_popup` surfaces: a popup inherits its parent window's
//! fade, and it respects render pass redirection. The checks run inside the
//! probe compositor, which renders the window with its popups offscreen and
//! compares the drawn alpha with the product of the fades, so these tests
//! need rendered frames ([`Need::Render`]).

use std::time::Duration;

use hyperwm_acceptance::{
    Client, InstanceOptions, Need, Suite, Test, TestCase, TestResult, check, check_eq, check_ok,
    require, require_ok,
};

use crate::support::{dispatch_ok, poll_until, start_client, window_address};

const CLIENT: &str = "hyperwm-test-popup";
const CLASS: &str = "popup-render";

/// How the workspace is presented while a window fades.
const PRESENTATIONS: [&str; 7] = [
    "normal",
    "none",
    "custom",
    "isolated-windows-window-offset",
    "isolated-windows-workspace-offset",
    "isolated-shell-window-offset",
    "isolated-shell-workspace-offset",
];

pub fn suite() -> Suite {
    Suite {
        name: "popup",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("popup_scenario_maps", popup_scenario_maps),
            TestCase::new(
                "popup_opacity_inherits_parent_fade",
                popup_opacity_inherits_parent_fade,
            )
            .needs(Need::Probe)
            .needs(Need::Render)
            .timeout(Duration::from_secs(120)),
            TestCase::new(
                "popup_respects_pass_redirection",
                popup_respects_pass_redirection,
            )
            .needs(Need::Probe)
            .needs(Need::Render)
            .timeout(Duration::from_secs(120)),
        ],
    }
}

/// Whether a probe reply says that the armed check has no verdict yet: the
/// probe words this as pending, waiting or not yet rendered.
fn is_pending(reply: &str) -> bool {
    let reply = reply.to_lowercase();
    ["pending", "waiting", "not yet"]
        .iter()
        .any(|word| reply.contains(word))
}

/// Waits for the probe's verdict on the armed check; it answers that the
/// check is pending until a frame was rendered. Any other reply, `ok` or a
/// failure text, is the verdict.
fn wait_for_probe(t: &mut Test) -> String {
    let mut result = String::new();
    for _ in 0..100 {
        result = t.probe("check_popup_opacity");
        if !is_pending(&result) {
            return result;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    result
}

/// The toplevel of the scenario maps with its class, title and size, keeps
/// running while its two sibling popups are created, and goes away when the
/// compositor kills its window. Needs no rendering.
fn popup_scenario_maps(t: &mut Test) -> TestResult {
    let mut client = start_client(t, CLIENT, &[], true)?;
    let pid = client.pid();
    let clients = t.request_json("clients");
    let window = clients
        .as_array()
        .and_then(|windows| {
            windows
                .iter()
                .find(|window| window["pid"].as_i64() == Some(i64::from(pid)))
        })
        .cloned();
    require!(t, window.is_some(), "the scenario's window is listed");
    let window = window.unwrap_or_default();
    check_eq!(t, window["class"].as_str().unwrap_or(""), CLASS);
    check_eq!(
        t,
        window["title"].as_str().unwrap_or(""),
        "Popup render test client"
    );
    check!(
        t,
        window["mapped"].as_bool().unwrap_or(false),
        "the window is mapped"
    );
    // The popups must not become windows of their own.
    check_eq!(t, t.window_count(), 1);
    check!(
        t,
        client.alive(),
        "the client keeps running with its popups"
    );

    let address = window_address(t, pid);
    require!(t, address.is_some(), "the window has an address");
    dispatch_ok(
        t,
        &format!("killwindow address:{}", address.unwrap_or_default()),
    )?;
    let gone = poll_until(Duration::from_secs(5), || !client.alive());
    check!(t, gone, "the client ends when its window is killed");
    Ok(())
}

/// Whether a probe reply says that the combination is not implemented by the
/// probe (the reason follows the prefix).
fn is_unsupported(reply: &str) -> bool {
    reply.starts_with("not supported")
}

/// Arms the check `arguments` (after the window class) and waits for its
/// verdict. A combination the probe does not implement is logged with the
/// probe's reason and left out; every other reply must be `ok`.
fn arm_and_check(t: &mut Test, arguments: &str) -> TestResult {
    let reply = t.probe(&format!("arm_popup_opacity {CLASS} {arguments}"));
    if is_unsupported(&reply) {
        t.log(format!("left out ({arguments}): {reply}"));
        return Ok(());
    }
    require_ok!(t, reply);
    let verdict = wait_for_probe(t);
    check_ok!(t, verdict);
    Ok(())
}

fn popup_render(t: &mut Test, redirected: bool) -> TestResult {
    // The client keeps its toplevel and both popups until it is killed.
    let mut client = start_client(t, CLIENT, &[], true)?;
    let result = checks(t, &mut client, redirected);
    t.probe("reset_popup_opacity");
    result
}

fn checks(t: &mut Test, client: &mut Client, redirected: bool) -> TestResult {
    // Arm the first check until the probe sees the toplevel and the popups.
    let mut ready = String::new();
    for _ in 0..100 {
        require!(t, client.alive(), "the popup client keeps running");
        ready = t.probe(&format!("arm_popup_opacity {CLASS} 0.5 false {redirected}"));
        if ready == "ok" {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    require_ok!(t, ready);
    // Parent fade 0.5, all surfaces: the sibling fades must be 0.2 and 0.4.
    let verdict = wait_for_probe(t);
    check_ok!(t, verdict);

    for presentation in PRESENTATIONS {
        for popup_only in [false, true] {
            for fade in [0.5f32, 0.0] {
                // A fade of zero selects zero workspace alpha with a unit
                // window fade, which only the isolated presentations use.
                if fade == 0.0 && !presentation.starts_with("isolated-") {
                    continue;
                }
                t.log(format!(
                    "workspace presentation {presentation}, mode {}, redirected {redirected}, zero workspace alpha {}",
                    if popup_only { "POPUP" } else { "ALL" },
                    fade == 0.0
                ));
                arm_and_check(
                    t,
                    &format!("{fade} {popup_only} {redirected} {presentation}"),
                )?;
            }
        }
    }

    if redirected {
        // POPUP: both siblings, no toplevel or root leakage.
        return arm_and_check(t, "0.5 true true");
    }

    for popup_only in [false, true] {
        for fade in [0.5f32, 0.1, 1.0, 0.0] {
            if !popup_only && fade == 0.5 {
                continue;
            }
            t.log(format!(
                "popup opacity: mode {}, parent fade {fade}",
                if popup_only { "POPUP" } else { "ALL" }
            ));
            arm_and_check(t, &format!("{fade} {popup_only}"))?;
        }
    }
    check_eq!(t, client.alive(), true);
    Ok(())
}

fn popup_opacity_inherits_parent_fade(t: &mut Test) -> TestResult {
    popup_render(t, false)
}

fn popup_respects_pass_redirection(t: &mut Test) -> TestResult {
    popup_render(t, true)
}
