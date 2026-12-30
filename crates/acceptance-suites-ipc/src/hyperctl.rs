// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The `hyperctl` suite: the request socket and the `hyperctl` command line
//! program (property queries, JSON replies, the option descriptions, binds,
//! workspace and monitor JSON, scripting requests, batches and flags).

use hyperwm_acceptance::{
    Json, Need, Suite, Test, TestCase, TestResult, check, check_contains, check_eq, check_ok,
    require_eq,
};
use serde_json::json;

use crate::support::{apply, ctl, json_eq, parse_json, reset_config, set_option, spawn_window};
use hyperwm_acceptance::InstanceOptions;

/// The suite's tests.
pub fn suite() -> Suite {
    Suite {
        name: "hyperctl",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new(
                "hyperctl_devices_active_layout_index",
                devices_active_layout_index,
            )
            .needs(Need::Probe),
            TestCase::new("hyperctl_getprop", getprop),
            TestCase::new("hyperctl_submap", submap),
            TestCase::new("hyperctl_json_errors", json_errors),
            TestCase::new(
                "hyperctl_descriptions_current_values",
                descriptions_current_values,
            ),
            TestCase::new("hyperctl_binds_json", binds_json),
            TestCase::new("hyperctl_workspace_json", workspace_json),
            TestCase::new("hyperctl_repl", repl),
            TestCase::new("hyperctl_batch", batch),
            TestCase::new("hyperctl_batch_escapes", batch_escapes),
            TestCase::new("hyperctl_cli_usage_and_flags", cli_usage_and_flags),
            TestCase::new("hyperctl_cli_batch", cli_batch),
        ],
    }
}

/// Switching the keyboard layout shows in the `devices` reply of every
/// keyboard. Needs the probe's keyboards.
fn devices_active_layout_index(t: &mut Test) -> TestResult {
    set_option(t, "input:kb_layout", "us,pl,ua")?;
    apply(t)?;

    for index in 0..3 {
        t.request(&format!("switchxkblayout all {index}"));
        let devices = t.request("j/devices");
        let expected = format!("\"active_layout_index\": {index}");
        check_contains!(t, devices, expected);
    }
    Ok(())
}

/// The window the property tests query.
const WINDOW: &str = "class:kitty";

/// `hyperctl getprop` for one property, in text and JSON form.
fn prop_text(t: &Test, prop: &str) -> String {
    ctl(t, &["getprop", WINDOW, prop])
}

fn prop_json(t: &Test, prop: &str) -> String {
    ctl(t, &["getprop", WINDOW, prop, "-j"])
}

/// Sets a window property through the dispatcher.
fn set_prop(t: &mut Test, prop: &str, value: &str) {
    let reply = t.dispatch(&format!("setprop {WINDOW} {prop} {value}"));
    check_ok!(t, reply);
}

/// Checks the text and the JSON form of one property.
fn expect_prop(t: &mut Test, prop: &str, text: &str, json: &str) {
    let got = prop_text(t, prop);
    check_eq!(t, got, text);
    let got = prop_json(t, prop);
    check_eq!(t, got, json);
}

/// Checks a size property: the text form exactly, and the JSON form as two
/// numbers (`None` is `null`, an unlimited size). The server prints the
/// numbers with six decimals, so they are compared by value.
fn expect_size_prop(t: &mut Test, prop: &str, text: &str, sizes: [Option<f64>; 2]) {
    let got = prop_text(t, prop);
    check_eq!(t, got, text);

    let reply = prop_json(t, prop);
    let parsed = parse_json(&reply);
    let numbers: Option<Vec<Option<f64>>> = parsed
        .as_ref()
        .and_then(|value| value.get(prop))
        .and_then(Json::as_array)
        .map(|array| array.iter().map(Json::as_f64).collect());
    check_eq!(t, numbers, Some(sizes.to_vec()));
}

/// Reads and writes every kind of window property through `getprop` and the
/// `setprop` dispatcher, and checks the error texts.
fn getprop(t: &mut Test) -> TestResult {
    let _window = spawn_window(t, "kitty")?;

    // animation
    expect_prop(t, "animation", "(unset)", r#"{"animation": ""}"#);
    set_prop(t, "animation", "teststyle");
    expect_prop(t, "animation", "teststyle", r#"{"animation": "teststyle"}"#);

    // max_size
    expect_size_prop(t, "max_size", "inf inf", [None, None]);
    set_prop(t, "max_size", "200 150");
    expect_size_prop(t, "max_size", "200 150", [Some(200.0), Some(150.0)]);

    // min_size
    expect_size_prop(t, "min_size", "20 20", [Some(20.0), Some(20.0)]);
    set_prop(t, "min_size", "100 50");
    expect_size_prop(t, "min_size", "100 50", [Some(100.0), Some(50.0)]);

    // size expressions; the window must float for the sizes to apply
    let reply = t.dispatch(&format!("setfloating {WINDOW}"));
    check_ok!(t, reply);
    // the maximum equals the minimum above, which forces the window to 100x50
    set_prop(t, "max_size", "90+10 25*2");
    expect_size_prop(t, "max_size", "100 50", [Some(100.0), Some(50.0)]);
    set_prop(t, "min_size", "window_w*0.5 window_h-10");
    expect_size_prop(t, "min_size", "50 40", [Some(50.0), Some(40.0)]);
    // back to tiled for consistency
    let reply = t.dispatch(&format!("settiled {WINDOW}"));
    check_ok!(t, reply);

    // opacity, and its overrides
    for (prop, default, changed, changed_text) in [
        ("opacity", "1", "0.3", "0.3"),
        ("opacity_inactive", "1", "0.5", "0.5"),
        ("opacity_fullscreen", "1", "0.75", "0.75"),
    ] {
        expect_prop(t, prop, default, &format!(r#"{{"{prop}": {default}}}"#));
        set_prop(t, prop, changed);
        expect_prop(
            t,
            prop,
            changed_text,
            &format!(r#"{{"{prop}": {changed_text}}}"#),
        );
    }
    for prop in [
        "opacity_override",
        "opacity_inactive_override",
        "opacity_fullscreen_override",
        "allows_input",
    ] {
        expect_prop(t, prop, "false", &format!(r#"{{"{prop}": false}}"#));
        set_prop(t, prop, "true");
        expect_prop(t, prop, "true", &format!(r#"{{"{prop}": true}}"#));
    }

    // active_border_color
    expect_prop(
        t,
        "active_border_color",
        "ee33ccff ee00ff99 45deg",
        r#"{"active_border_color": "ee33ccff ee00ff99 45deg"}"#,
    );
    set_prop(t, "active_border_color", "rgb(abcdef)");
    expect_prop(
        t,
        "active_border_color",
        "ffabcdef 0deg",
        r#"{"active_border_color": "ffabcdef 0deg"}"#,
    );

    // an integer property
    expect_prop(t, "rounding", "10", r#"{"rounding": 10}"#);
    set_prop(t, "rounding", "4");
    expect_prop(t, "rounding", "4", r#"{"rounding": 4}"#);

    // a float property
    expect_prop(t, "rounding_power", "2", r#"{"rounding_power": 2}"#);
    set_prop(t, "rounding_power", "1.25");
    expect_prop(t, "rounding_power", "1.25", r#"{"rounding_power": 1.25}"#);

    // errors
    let got = ctl(t, &["getprop"]);
    check_eq!(t, got, "not enough args");
    let got = ctl(t, &["getprop", WINDOW]);
    check_eq!(t, got, "not enough args");
    let got = ctl(t, &["getprop", "class:nonexistantclass", "animation"]);
    check_eq!(t, got, "window not found");
    let got = ctl(t, &["getprop", WINDOW, "nonexistantprop"]);
    check_eq!(t, got, "prop not found");
    Ok(())
}

/// The submap is `default` outside of a submap, in text and JSON form.
fn submap(t: &mut Test) -> TestResult {
    let got = ctl(t, &["submap"]);
    check_eq!(t, got, "default\n");

    let reply = ctl(t, &["submap", "-j"]);
    let parsed = parse_json(&reply);
    check_eq!(t, parsed, Some(json!("default")));
    Ok(())
}

/// `descriptions` is a JSON array, also when asked through the program.
fn json_errors(t: &mut Test) -> TestResult {
    let reply = ctl(t, &["descriptions"]);
    let parsed = parse_json(&reply);
    let is_array = parsed.as_ref().is_some_and(Json::is_array);
    check!(
        t,
        is_array,
        "descriptions is not a JSON array: {}",
        reply.chars().take(200).collect::<String>()
    );
    Ok(())
}

/// What one option of the `descriptions` reply must look like.
struct Described {
    name: &'static str,
    default: Json,
    current: Json,
}

/// Whether every named option appears exactly once with the given default
/// and current value.
fn descriptions_match(t: &Test, expected: &[Described]) -> bool {
    let reply = ctl(t, &["descriptions"]);
    let Some(parsed) = parse_json(&reply) else {
        return false;
    };
    let Some(entries) = parsed.as_array() else {
        return false;
    };

    expected.iter().all(|want| {
        let found: Vec<&Json> = entries
            .iter()
            .filter(|entry| entry["name"] == want.name)
            .collect();
        found.len() == 1
            && json_eq(&found[0]["default"], &want.default)
            && json_eq(&found[0]["current"], &want.current)
    })
}

/// The options the base configuration changes from their defaults.
fn configured_values() -> Vec<Described> {
    vec![
        Described {
            name: "general:border_size",
            default: json!(1),
            current: json!(2),
        },
        Described {
            name: "general:snap:enabled",
            default: json!(false),
            current: json!(true),
        },
        Described {
            name: "decoration:rounding",
            default: json!(0),
            current: json!(10),
        },
        Described {
            name: "master:new_status",
            default: json!("slave"),
            current: json!("master"),
        },
        Described {
            name: "scrolling:follow_min_visible",
            default: json!(0.4),
            current: json!(1),
        },
    ]
}

/// `descriptions` reports the default and the current value of each option,
/// follows configuration changes and the return to the base configuration.
fn descriptions_current_values(t: &mut Test) -> TestResult {
    let matches = descriptions_match(t, &configured_values());
    check!(
        t,
        matches,
        "descriptions do not show the base configuration"
    );

    set_option(t, "general:border_size", "7")?;
    set_option(t, "general:snap:enabled", "false")?;
    set_option(t, "master:new_status", "inherit")?;
    set_option(t, "scrolling:follow_min_visible", "0.625")?;
    apply(t)?;

    let changed = [
        Described {
            name: "general:border_size",
            default: json!(1),
            current: json!(7),
        },
        Described {
            name: "general:snap:enabled",
            default: json!(false),
            current: json!(false),
        },
        Described {
            name: "master:new_status",
            default: json!("slave"),
            current: json!("inherit"),
        },
        Described {
            name: "scrolling:follow_min_visible",
            default: json!(0.4),
            current: json!(0.625),
        },
    ];
    let matches = descriptions_match(t, &changed);
    check!(t, matches, "descriptions do not show the changed values");

    // The settings live in the files, so a reload alone keeps the changes: the
    // return to the base configuration is the harness's reset, then a reload.
    reset_config(t)?;
    let reply = t.request("reload");
    check_ok!(t, reply);
    let matches = descriptions_match(t, &configured_values());
    check!(
        t,
        matches,
        "descriptions do not show the base configuration after the reset"
    );
    Ok(())
}

/// A bind with a description and flags shows in the JSON and in the text
/// form of `binds`.
fn binds_json(t: &mut Test) -> TestResult {
    const DESCRIPTION: &str = "hyperctl binds JSON regression";

    if let Err(error) = t.config().push_list(
        "binds",
        &[
            ("keys", "SUPER + F12"),
            ("dispatcher", "exec"),
            ("arg", "true"),
            ("description", DESCRIPTION),
            ("locked", "true"),
            ("repeating", "true"),
            ("allow_input_capture", "false"),
        ],
    ) {
        return Err(t.fail(format!("cannot add the bind: {error}")));
    }
    apply(t)?;

    let reply = ctl(t, &["-j", "binds"]);
    let parsed = parse_json(&reply);
    let entries = parsed.as_ref().and_then(Json::as_array);
    check!(t, entries.is_some(), "binds is not a JSON array: {reply}");
    let entries = entries.cloned().unwrap_or_default();

    let with_key = entries.iter().filter(|e| e["key"] == "F12").count();
    check_eq!(t, with_key, 1);
    let described = entries.iter().any(|e| {
        e["key"] == "F12"
            && e["has_description"] == true
            && e["description"].is_string()
            && e["description"] == DESCRIPTION
            && e["allow_input_capture"].is_boolean()
            && e["allow_input_capture"] == false
    });
    check!(t, described, "no F12 bind with the description in: {reply}");

    // the text form lists the flags above the description of the same bind
    let binds = t.request("binds");
    let marker = format!("description: {DESCRIPTION}");
    let description_at = binds.find(&marker);
    check!(
        t,
        description_at.is_some(),
        "the description is not in the binds text: {binds}"
    );
    if let Some(description_at) = description_at {
        let bind_at = binds[..description_at].rfind("bind\n");
        check!(
            t,
            bind_at.is_some(),
            "no bind block before the description: {binds}"
        );
        if let Some(bind_at) = bind_at {
            let block = &binds[bind_at..description_at];
            check_contains!(t, block, "\tflags: locked, repeat\n");
        }
    }

    let removed = t.config().unbind("SUPER + F12");
    check!(t, removed.is_ok(), "unbind failed: {removed:?}");
    apply(t)?;
    Ok(())
}

/// Brings the instance back after the workspace JSON test, also when it
/// failed halfway: closes the special workspace and returns to workspace 1.
fn leave_workspace_json(t: &mut Test, special: &str) {
    if t.request("monitors")
        .contains(&format!("(special:{special})"))
    {
        t.dispatch(&format!("togglespecialworkspace {special}"));
    }
    t.dispatch("workspace 1");
}

/// The `monitors` and `workspaces` JSON replies describe named, numbered and
/// special workspaces.
fn workspace_json(t: &mut Test) -> TestResult {
    const ID: i64 = 4201;
    const NAME: &str = "hyperctl_workspace_json";
    const SPECIAL: &str = "hyperctl_workspace_json_special";

    let result = workspace_json_body(t, ID, NAME, SPECIAL);
    leave_workspace_json(t, SPECIAL);
    result
}

fn workspace_json_body(t: &mut Test, id: i64, name: &str, special: &str) -> TestResult {
    for request in [
        "dispatch focusmonitor HEADLESS-2".to_string(),
        format!("dispatch workspace {id}"),
        format!("dispatch renameworkspace {id} {name}"),
        format!("dispatch workspace special:{special}"),
    ] {
        let reply = t.request(&request);
        check_ok!(t, reply);
    }

    let monitors = parse_json(&ctl(t, &["-j", "monitors"]));
    let monitor_ok = monitors
        .as_ref()
        .and_then(Json::as_array)
        .is_some_and(|all| {
            all.iter().any(|m| {
                let active = &m["activeWorkspace"];
                let special_ws = &m["specialWorkspace"];
                m["name"] == "HEADLESS-2"
                    && active["id"].is_number()
                    && active["id"] == id
                    && active["name"] == name
                    && active["type"] == "normal"
                    && special_ws.get("id").is_none()
                    && special_ws["name"] == format!("special:{special}")
                    && special_ws["type"] == "special"
            })
        });
    check!(
        t,
        monitor_ok,
        "monitors JSON does not describe the workspaces: {monitors:?}"
    );

    let workspaces = parse_json(&ctl(t, &["-j", "workspaces"]));
    let workspaces_ok = workspaces
        .as_ref()
        .and_then(Json::as_array)
        .is_some_and(|all| {
            let normal = all.iter().any(|w| {
                w["id"].is_number() && w["id"] == id && w["name"] == name && w["type"] == "normal"
            });
            let special_ws = all.iter().any(|w| {
                w.get("id").is_none()
                    && w["name"] == format!("special:{special}")
                    && w["type"] == "special"
            });
            normal && special_ws
        });
    check!(
        t,
        workspaces_ok,
        "workspaces JSON does not describe the workspaces: {workspaces:?}"
    );
    Ok(())
}

/// The scripting requests run Lua and answer with what the code printed,
/// through the program as well as the socket: the `hyperwm` table exists.
fn repl(t: &mut Test) -> TestResult {
    let got = ctl(t, &["repl", "print(type(hyperwm))"]);
    check_eq!(t, got, "table");
    let got = ctl(t, &["eval", "print(type(hyperwm))"]);
    check_eq!(t, got, "table");

    let got = t.request("eval print(type(hyperwm))");
    check_eq!(t, got, "table");
    let got = t.request("repl print(type(hyperwm))");
    check_eq!(t, got, "table");
    Ok(())
}

/// A batch of requests answers with the replies separated by two empty
/// lines; an escaped separator stays inside its request.
fn batch(t: &mut Test) -> TestResult {
    let command =
        r#"[[BATCH]] activewindow; repl local i = 42\; print(i, "hello\\nworld ]"); clients"#;
    let expected = "Invalid\n\n\n42\thello\nworld ]\n\n\nno open windows";
    let got = t.request(command);
    require_eq!(t, got, expected);
    Ok(())
}

/// Escapes in a batch: `\;` is a semicolon inside a request and `\\` a
/// backslash. The unknown dispatcher's error names what the request held.
fn batch_escapes(t: &mut Test) -> TestResult {
    let got = t.request(r"[[BATCH]]dispatch no\;such; dispatch back\\slash; version");
    let version = t.request("version");

    let replies: Vec<&str> = got.split("\n\n\n").collect();
    require_eq!(t, replies.len(), 3);
    check_eq!(
        t,
        replies[0],
        r#"Invalid dispatcher, requested "no;such" does not exist"#
    );
    check_eq!(
        t,
        replies[1],
        r#"Invalid dispatcher, requested "back\slash" does not exist"#
    );
    check_eq!(t, replies[2], version);
    Ok(())
}

/// The program's usage text, its flags and its handling of bad input.
fn cli_usage_and_flags(t: &mut Test) -> TestResult {
    // without arguments: the usage text and a failure status
    let output = t.hyperctl(&[]);
    let stdout = output.stdout.clone();
    check!(
        t,
        stdout.starts_with("usage: hyperctl"),
        "no usage text without arguments: {stdout}"
    );
    check!(t, output.status != 0, "no arguments must fail");

    // an unknown flag
    let output = t.hyperctl(&["--no-such-flag", "version"]);
    let stdout = output.stdout.clone();
    check!(
        t,
        stdout.starts_with("usage: hyperctl"),
        "no usage text for an unknown flag: {stdout}"
    );
    check!(t, output.status != 0, "an unknown flag must fail");

    // a command's reply is the socket's reply
    let version = t.request("version");
    let got = ctl(t, &["version"]);
    check_eq!(t, got, version);

    // -j asks for JSON
    let reply = ctl(t, &["-j", "clients"]);
    check_eq!(t, parse_json(&reply), Some(json!([])));

    // an instance that does not exist
    let output = t.hyperctl(&["-i", "99", "version"]);
    let stdout = output.stdout.clone();
    check_contains!(t, stdout, "no such instance");
    check!(t, output.status != 0, "a missing instance must fail");

    // too few arguments for a request that needs them
    let output = t.hyperctl(&["dispatch"]);
    let stdout = output.stdout.clone();
    check_contains!(t, stdout, "Not enough arguments");
    check!(t, output.status != 0, "too few arguments must fail");

    // the quiet flag silences the program's own messages
    let output = t.hyperctl(&["-q", "dispatch"]);
    let stdout = output.stdout.clone();
    check_eq!(t, stdout, "");
    Ok(())
}

/// `--batch` through the program, in plain and JSON form.
fn cli_batch(t: &mut Test) -> TestResult {
    let got = ctl(t, &["--batch", "activewindow; clients"]);
    check_eq!(t, got, "Invalid\n\n\nno open windows");

    let got = ctl(t, &["-j", "--batch", "activewindow; clients"]);
    check_eq!(t, got, "{}\n\n\n[]");
    Ok(())
}
