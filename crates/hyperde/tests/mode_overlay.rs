// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperDE's packaged defaults for hyperwm.lua,
// data/defaults/hyperde/hyperwm.lua (SPEC 1.4): it evaluates without errors through
// HyperWM's recording host on the plan the compositor builds
// (hyperwm_config::luaconf::hyperwm_plan), every option it sets exists and
// differs from its built-in, its window rules are named, it names no host
// path, and a HyperDE session gets the built-ins and this file only (none of
// HyperWM's standalone packaged defaults),
// while standalone HyperWM keeps its own defaults. Everything lives under
// CARGO_TARGET_TMPDIR.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use hypertk_luaconf::paths::Locations;
use hypertk_luaconf::stage::{Assembled, Generation};
use hypertk_luaconf::value::Value;
use hyperwm_config::luaconf;
use hyperwm_config::schema::{classic, option_key_of};
use hyperwm_lua::RecordingHost;

const OVERLAY: &str = include_str!("../data/defaults/hyperde/hyperwm.lua");

fn crates() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
}

/// A directory with the packaged defaults laid out as installed
/// (`<defaults>/hyperwm.lua`, `<defaults>/hyperde/hyperwm.lua`).
fn defaults(tag: &str, with_base: bool) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("hyperde-overlay")
        .join(format!("{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("defaults/hyperde")).unwrap();
    std::fs::create_dir_all(root.join("cfg")).unwrap();
    std::fs::create_dir_all(root.join("state")).unwrap();
    if with_base {
        std::fs::copy(
            crates().join("config/data/defaults/hyperwm.lua"),
            root.join("defaults/hyperwm.lua"),
        )
        .unwrap();
    }
    std::fs::write(root.join("defaults/hyperde/hyperwm.lua"), OVERLAY).unwrap();
    root
}

fn locations(root: &Path, mode: &str) -> Locations {
    let vars = [
        ("HYPERDE_CONFIG_DIR", root.join("cfg").into_os_string()),
        (
            "HYPERDE_DEFAULTS_DIR",
            root.join("defaults").into_os_string(),
        ),
        ("HYPERDE_STATE_DIR", root.join("state").into_os_string()),
        ("HYPERDE_MODE", OsString::from(mode)),
    ];
    Locations::from_vars(&|name| {
        vars.iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.clone())
    })
    .unwrap()
}

/// HyperWM's classic text of an option value, as the compositor parses it.
fn option_text(name: &str, value: &Value) -> Result<String, String> {
    let path = luaconf::option_path(name);
    let classic = luaconf::classic_name(&path).ok_or_else(|| format!("unknown option {name}"))?;
    let key = option_key_of(classic).ok_or_else(|| format!("unknown option {name}"))?;
    classic::option_value_text(key, &luaconf::classic_text(value)?)
}

fn evaluate(root: &Path, mode: &str) -> (Rc<RecordingHost>, Generation) {
    let host = Rc::new(
        RecordingHost::new(luaconf::catalogue(), luaconf::list_specs()).with_option_checker(
            Box::new(|name: &str, value: &Value| option_text(name, value).map(|_| ())),
        ),
    );
    let plan = luaconf::hyperwm_plan(&locations(root, mode), None);
    let generation = host.evaluate(&plan, None).expect("the generation loads");
    (host, generation)
}

fn field<'a>(entry: &'a Assembled, name: &str) -> Option<&'a Value> {
    entry
        .entry
        .fields
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v)
}

fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::Str(s)) => s.clone(),
        Some(Value::Int(i)) => i.to_string(),
        other => format!("{other:?}"),
    }
}

/// The binds of a host as (keys identity, dispatcher, arg).
fn binds(host: &RecordingHost) -> Vec<(String, String, String)> {
    host.list("binds")
        .iter()
        .map(|b| {
            let identity = b
                .entry
                .identity
                .as_ref()
                .map(|i| format!("{:?}", i.0))
                .unwrap_or_default();
            (
                identity,
                text(field(b, "dispatcher")),
                text(field(b, "arg")),
            )
        })
        .collect()
}

#[test]
fn the_overlay_follows_the_rules_of_packaged_defaults() {
    let root = defaults("rules", false);
    let (_, generation) = evaluate(&root, "hyperde");
    let errors: Vec<String> = generation.errors.iter().map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:#?}");
    let record = generation
        .record(&root.join("defaults/hyperde/hyperwm.lua"))
        .expect("the overlay is evaluated in HyperDE mode");
    let catalogue = luaconf::catalogue();
    assert!(!record.writes.is_empty());
    for write in &record.writes {
        let desc = catalogue
            .get(&write.key)
            .unwrap_or_else(|| panic!("{} is no option", write.key));
        let name = write.key.to_string();
        let set = option_text(&name, &write.value).unwrap();
        let builtin = option_text(&name, &desc.default).unwrap();
        assert_ne!(set, builtin, "{name} equals its built-in value");
    }
    for entry in &record.entries {
        assert!(entry.identity.is_some(), "{entry:?} has an identity");
        if ["window_rules", "layer_rules", "exec"].contains(&entry.list.as_str()) {
            assert!(
                entry.fields.iter().any(|(k, _)| k == "name"),
                "{entry:?} is named"
            );
        }
    }
    assert!(!OVERLAY.contains("/home/") && !OVERLAY.contains("/usr/"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_hyperde_session_gets_only_hyperde_defaults() {
    let root = defaults("modes", true);
    let (hyperde, generation) = evaluate(&root, "hyperde");
    let errors: Vec<String> = generation.errors.iter().map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:#?}");
    assert!(
        generation
            .record(&root.join("defaults/hyperwm.lua"))
            .is_none(),
        "no standalone defaults in a HyperDE session"
    );
    assert!(
        generation
            .record(&root.join("defaults/hyperde/hyperwm.lua"))
            .is_some(),
        "HyperDE's defaults in a HyperDE session"
    );
    let (standalone, generation) = evaluate(&root, "standalone");
    assert!(generation.errors.is_empty());
    assert!(
        generation
            .record(&root.join("defaults/hyperde/hyperwm.lua"))
            .is_none(),
        "no HyperDE defaults outside HyperDE mode"
    );
    assert!(
        generation
            .record(&root.join("defaults/hyperwm.lua"))
            .is_some(),
        "the standalone defaults outside HyperDE mode"
    );

    let option = |host: &RecordingHost, name: &str| host.option(name);
    assert_eq!(
        option(&hyperde, "desktop:workspaces_per_monitor"),
        Some(Value::Int(10))
    );
    assert_eq!(
        option(&hyperde, "desktop:auto_rotate"),
        Some(Value::Str("tablet".into()))
    );
    assert_ne!(
        option(&standalone, "desktop:workspaces_per_monitor"),
        Some(Value::Int(10))
    );
    // The standalone decoration does not reach a HyperDE session: what
    // HyperDE's file does not set keeps its built-in value.
    assert_eq!(
        option(&standalone, "decoration:rounding"),
        Some(Value::Int(10))
    );
    let builtin = |host: &RecordingHost, name: &str| {
        let value = host.option(name).expect("a catalogue option");
        luaconf::is_builtin(name, &value).expect("a known option")
    };
    for name in [
        "decoration:rounding",
        "general:border_size",
        "decoration:blur:size",
    ] {
        assert!(
            builtin(&hyperde, name),
            "{name} keeps its built-in value in a HyperDE session"
        );
        assert!(
            !builtin(&standalone, name),
            "{name} comes from the standalone defaults"
        );
    }

    let hyperde_binds = binds(&hyperde);
    let standalone_binds = binds(&standalone);
    // Identities carry the key normalised (lower case).
    let find = |binds: &[(String, String, String)], key: &str, dispatcher: &str| {
        binds
            .iter()
            .find(|(identity, d, _)| identity.contains(&format!("\"{key}\"")) && d == dispatcher)
            .map(|(_, _, arg)| arg.clone())
    };
    assert_eq!(
        find(&hyperde_binds, "tab", "overview").as_deref(),
        Some("toggle")
    );
    assert_eq!(
        find(&hyperde_binds, "n", "hyper-shell").as_deref(),
        Some("shell shade notifications")
    );
    assert_eq!(
        find(&hyperde_binds, "1", "workspace").as_deref(),
        Some("r~1")
    );
    assert_eq!(
        find(&standalone_binds, "1", "workspace").as_deref(),
        Some("1")
    );
    assert_eq!(find(&standalone_binds, "tab", "overview"), None);
    // The standalone binds (a terminal, closing a window, leaving the
    // compositor, a file manager, the launcher) stay out of a HyperDE session.
    assert_eq!(
        find(&standalone_binds, "q", "exec").as_deref(),
        Some("kitty")
    );
    for (key, dispatcher) in [
        ("q", "exec"),
        ("c", "killactive"),
        ("m", "exec"),
        ("e", "exec"),
        ("r", "exec"),
    ] {
        assert_eq!(
            find(&hyperde_binds, key, dispatcher),
            None,
            "SUPER + {key} in a HyperDE session"
        );
    }
    // The workspace bind of HyperDE's file is there once.
    assert_eq!(
        hyperde_binds
            .iter()
            .filter(|(identity, d, _)| identity.contains("\"1\"") && d == "workspace")
            .count(),
        1
    );

    let gestures = |host: &RecordingHost| -> Vec<String> {
        host.list("gestures")
            .iter()
            .map(|g| {
                format!(
                    "{} {}",
                    text(field(g, "fingers")),
                    text(field(g, "direction"))
                )
            })
            .collect()
    };
    assert_eq!(gestures(&hyperde), ["3 vertical"]);
    assert_eq!(gestures(&standalone), ["3 horizontal"]);
    let _ = std::fs::remove_dir_all(&root);
}

// The HyperDE session's defaults switch desks with a vertical slide: only
// the `workspaces` animation is set, and its children `workspacesIn` and
// `workspacesOut` follow it. HyperWM's standalone
// defaults set both children (a fade), which the compositor uses for the
// switch itself; a HyperDE session does not get them, so the slide applies.
#[test]
fn a_hyperde_session_switches_desks_with_a_vertical_slide() {
    let root = defaults("slide", true);
    let (hyperde, generation) = evaluate(&root, "hyperde");
    let errors: Vec<String> = generation.errors.iter().map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:#?}");
    let (standalone, _) = evaluate(&root, "standalone");
    let animations = |host: &RecordingHost| -> Vec<(String, String)> {
        host.list("animations")
            .iter()
            .map(|a| (text(field(a, "leaf")), text(field(a, "style"))))
            .filter(|(leaf, _)| leaf.starts_with("workspaces"))
            .collect()
    };
    assert_eq!(
        animations(&hyperde),
        [("workspaces".to_owned(), "slidevert".to_owned())]
    );
    // Standalone HyperWM keeps its packaged fade.
    assert!(
        animations(&standalone)
            .iter()
            .any(|(leaf, style)| leaf == "workspacesIn" && style == "fade")
    );
    let _ = std::fs::remove_dir_all(&root);
}
