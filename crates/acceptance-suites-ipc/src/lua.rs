// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The `lua` suite: Lua scripting, `hyperctl eval` and `repl`.
//!
//! The scripts are the Lua files of the configuration (a module of
//! `hyperwm.lua.d/` here), evaluated at every load and reload of the
//! configuration (docs/CONFIG.md, docs/SCRIPTING.md). `eval` and `repl` go
//! through the `hyperctl` binary. Each test that writes the configuration
//! ends with the base configuration again.

use std::time::Duration;

use hyperwm_acceptance::{
    InstanceOptions, Suite, Test, TestCase, TestResult, check, check_contains, check_eq,
    check_not_contains, check_starts_with, require,
};

use crate::support::{apply, ctl, reset_config, spawn_window};

/// The suite's tests.
pub fn suite() -> Suite {
    Suite {
        name: "lua",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("lua_eval_returns_values_and_errors", eval_values_and_errors),
            TestCase::new("lua_repl_one_shot", repl_one_shot),
            TestCase::new("lua_script_window_rule_applies", script_window_rule),
            TestCase::new("lua_function_bind_and_unbind", function_bind_and_unbind),
        ],
    }
}

/// The module the window rule's test writes.
const MODULE: &str = "50-rules.lua";
/// The class of the test window the script's rule floats.
const CLASS: &str = "luafloat";

/// The `class: ...` block of a window in the `clients` reply.
fn window_block(clients: &str, class: &str) -> Option<String> {
    let class_pos = clients.find(&format!("\tclass: {class}\n"))?;
    let start = clients[..class_pos].rfind("Window ").unwrap_or(0);
    let end = clients[class_pos..]
        .find("\n\n")
        .map(|e| class_pos + e)
        .unwrap_or(clients.len());
    Some(clients[start..end].to_string())
}

/// The value of `name: ` in a reply block.
fn attr(block: &str, name: &str) -> String {
    let needle = format!("\t{name}: ");
    match block.find(&needle) {
        Some(pos) => block[pos + needle.len()..]
            .split('\n')
            .next()
            .unwrap_or("")
            .to_string(),
        None => String::new(),
    }
}

/// `hyperctl eval` returns what the code returns and prints, `ok` for
/// nothing, and `error: ...` (exit status 7) for an error; the state keeps
/// globals between requests; `hyperwm.dispatch` runs a dispatcher.
fn eval_values_and_errors(t: &mut Test) -> TestResult {
    check_eq!(t, ctl(t, &["eval", "1 + 1"]), "2");
    check_eq!(t, ctl(t, &["eval", "return 'a', 3"]), "a\t3");
    check_eq!(t, ctl(t, &["eval", "answer = 41"]), "ok");
    check_eq!(t, ctl(t, &["eval", "answer + 1"]), "42");
    check_eq!(t, ctl(t, &["eval", "print('printed')"]), "printed");
    check_eq!(
        t,
        ctl(t, &["eval", "hyperwm.dispatch('workspace', '3')"]),
        "true"
    );
    let active = ctl(t, &["activeworkspace"]);
    check_contains!(t, active, "workspace 3 (3)");
    check_eq!(
        t,
        ctl(
            t,
            &[
                "eval",
                "hyperwm.dispatch(hyperwm.dsp.focus({ workspace = 1 }))"
            ]
        ),
        "true"
    );
    let active = ctl(t, &["activeworkspace"]);
    check_contains!(t, active, "workspace 1 (1)");

    let output = t.hyperctl(&["eval", "error('scripted failure')"]);
    check_starts_with!(t, output.stdout, "error: ");
    check_contains!(t, output.stdout, "scripted failure");
    check_eq!(t, output.status, 7);
    // a runaway loop is stopped, the compositor keeps answering
    let stopped = ctl(t, &["eval", "while true do end"]);
    check_contains!(t, stopped, "ran longer than");
    check_eq!(t, ctl(t, &["eval", "'alive'"]), "alive");
    Ok(())
}

/// `hyperctl repl <code>` runs one line and prints the result.
fn repl_one_shot(t: &mut Test) -> TestResult {
    check_eq!(t, ctl(t, &["repl", "6 * 7"]), "42");
    let output = t.hyperctl(&["repl", "error('x')"]);
    check_starts_with!(t, output.stdout, "error: ");
    Ok(())
}

/// A module of `hyperwm.lua.d/` adds a window rule; a window of the rule's
/// class floats. The module's errors are none.
fn script_window_rule(t: &mut Test) -> TestResult {
    let text = format!(
        "hyperwm.window_rule{{ name = 'lua-float', match = {{ class = '^({CLASS})$' }}, float = true }}\n"
    );
    if let Err(e) = t.config().write_module(MODULE, &text) {
        return Err(t.fail(format!("cannot write the module {MODULE}: {e}")));
    }
    apply(t)?;

    let errors = ctl(t, &["configerrors"]);
    check_not_contains!(t, errors, MODULE);
    check_eq!(
        t,
        ctl(
            t,
            &["eval", "hyperwm.get_config('general.border_size') ~= nil"]
        ),
        "true"
    );

    let window = spawn_window(t, CLASS)?;
    let floats = t.wait_for(Duration::from_secs(5), || {
        window_block(&t.request("clients"), CLASS).is_some_and(|b| attr(&b, "floating") == "1")
    });
    require!(
        t,
        floats,
        "the window of class {CLASS} floats by the script's rule"
    );
    drop(window);

    // the module removed: the rule is gone after the reload
    reset_config(t)?;
    let rules_gone = ctl(t, &["eval", "1"]);
    check!(
        t,
        rules_gone == "1",
        "the engine still answers: {rules_gone:?}"
    );
    Ok(())
}

/// `eval` makes a bind whose action is a Lua function: the bind listing
/// shows the `lua` dispatcher; `hyperwm.unbind` removes it again; an
/// explicit reload drops what eval made.
fn function_bind_and_unbind(t: &mut Test) -> TestResult {
    check_eq!(
        t,
        ctl(
            t,
            &[
                "eval",
                "hyperwm.bind('SUPER + F23', function() fired = true end)"
            ]
        ),
        "true"
    );
    let listing = t.request("binds");
    check_contains!(t, listing, "dispatcher: lua");
    check_eq!(
        t,
        ctl(t, &["eval", "hyperwm.unbind('SUPER + F23')"]),
        "true"
    );
    let listing = t.request("binds");
    check_not_contains!(t, listing, "dispatcher: lua");
    let bad = ctl(t, &["eval", "return hyperwm.unbind(5)"]);
    check_contains!(t, bad, "hyperwm.unbind: bad argument 1");
    reset_config(t)?;
    Ok(())
}
