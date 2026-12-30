// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests (unit tests-on-lua; SPEC 1.4 "Rules for packaged defaults"):
// the packaged Lua files, HyperWM's standalone defaults/hyperwm.lua and
// HyperDE's defaults/hyperde/hyperwm.lua, evaluated through hyperwm-lua's
// RecordingHost with HyperWM's real catalogue and list specs, in both modes
// and in safe mode, on the plan the compositor builds
// (hyperwm_config::luaconf::hyperwm_plan). Each mode plans exactly its own
// packaged file (a HyperDE session never gets the standalone defaults),
// every file evaluates with zero errors, every option it sets exists and
// differs from its built-in, every exec entry and every window or layer rule
// carries a name, the launcher bind of the standalone defaults follows
// hyperwm.safe_mode and is absent from a HyperDE session, and no file names a
// host-specific path.
//
// crates/config/tests/defaults.rs checks the standalone file against a small
// recording stub inside the config crate; these tests run the loader's own
// host, which also sees HyperDE's file.

mod lua_env;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use hyperwm_compositor::config::supplementary::jeremy::jeremy;
use hyperwm_config::luaconf;
use hyperwm_lua::RecordingHost;
use hyperwm_lua::hypertk_luaconf::stage::Generation;
use hyperwm_lua::value::Value;
use lua_env::{LuaEnv, write_file};

/// HyperWM's packaged base defaults.
fn base_defaults() -> PathBuf {
    lua_env::packaged_defaults()
}

/// HyperDE's mode overlay (shipped by the hyperde crate).
fn overlay() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../hyperde/data/defaults/hyperde/hyperwm.lua")
}

/// An environment with the packaged files in place of the test's.
fn packaged_env(tag: &str, mode: Option<&str>, safe_mode: bool) -> LuaEnv {
    let env = LuaEnv::empty(tag);
    let text = std::fs::read_to_string(base_defaults()).expect("the packaged defaults");
    env.write_defaults(&text);
    let overlay_text = std::fs::read_to_string(overlay()).expect("the mode overlay");
    write_file(&env.defaults_dir.join("hyperde/hyperwm.lua"), &overlay_text);
    match mode {
        Some(m) => env.set_var("HYPERDE_MODE", m),
        None => env.remove_var("HYPERDE_MODE"),
    }
    if safe_mode {
        env.set_var("HYPERDE_SAFE_MODE", "1");
    }
    env
}

/// Evaluates the environment's files offline on the recording host.
fn evaluate(env: &LuaEnv) -> (Rc<RecordingHost>, Generation) {
    let _ = env;
    let host = Rc::new(RecordingHost::new(
        luaconf::catalogue(),
        luaconf::list_specs(),
    ));
    let locations = jeremy::locations().expect("the locations");
    let plan = luaconf::hyperwm_plan(&locations, None);
    let generation = host.evaluate(&plan, None).expect("a generation");
    (host, generation)
}

/// The modes that between them evaluate every packaged file: standalone
/// plans HyperWM's file, a HyperDE session HyperDE's.
const MODES_OF_THE_FILES: [Option<&str>; 2] = [Some("standalone"), Some("hyperde")];

fn text(v: &Value) -> String {
    match v {
        Value::Str(s) => s.clone(),
        other => format!("{other:?}"),
    }
}

#[test]
fn the_packaged_files_evaluate_without_errors_in_both_modes() {
    for (tag, mode) in [
        ("none", None),
        ("hyperde", Some("hyperde")),
        ("standalone", Some("standalone")),
    ] {
        let env = packaged_env(&format!("packaged-{tag}"), mode, false);
        let (_host, generation) = evaluate(&env);
        assert!(
            generation.errors.is_empty(),
            "mode {tag}: {:#?}",
            generation.errors
        );
        // the files of the plan: exactly one packaged file, HyperDE's in a
        // HyperDE session and HyperWM's standalone file otherwise
        let files: Vec<&Path> = generation
            .files
            .iter()
            .map(|(f, _)| f.path.as_path())
            .collect();
        let hyperde_file = env.defaults_dir.join("hyperde/hyperwm.lua");
        let standalone_file = env.defaults_dir.join("hyperwm.lua");
        let hyperde_planned = files.iter().any(|f| *f == hyperde_file);
        let standalone_planned = files.iter().any(|f| *f == standalone_file);
        assert_eq!(hyperde_planned, mode == Some("hyperde"), "{files:?}");
        assert_eq!(standalone_planned, mode != Some("hyperde"), "{files:?}");
    }
}

#[test]
fn every_option_a_packaged_file_sets_exists_and_differs_from_its_builtin() {
    let mut files = Vec::new();
    for mode in MODES_OF_THE_FILES {
        let env = packaged_env(
            &format!("packaged-options-{}", mode.unwrap_or("none")),
            mode,
            false,
        );
        let (_host, generation) = evaluate(&env);
        assert!(generation.errors.is_empty(), "{:#?}", generation.errors);
        let mut checked = 0;
        for record in &generation.records {
            for write in &record.writes {
                let name = write.key.to_string();
                let same = luaconf::is_builtin(&name, &write.value)
                    .unwrap_or_else(|e| panic!("{}: {name}: {e}", record.file.path.display()));
                assert!(
                    !same,
                    "{}: {name} = {:?} is the built-in value",
                    record.file.path.display(),
                    write.value
                );
                checked += 1;
            }
            files.push(record.file.path.display().to_string());
        }
        assert!(checked > 0, "mode {mode:?} sets no option");
    }
    // both packaged files were checked
    assert!(
        files.iter().any(|f| f.ends_with("hyperde/hyperwm.lua")),
        "{files:?}"
    );
    assert!(
        files
            .iter()
            .any(|f| f.ends_with("/hyperwm.lua") && !f.ends_with("hyperde/hyperwm.lua")),
        "{files:?}"
    );
}

#[test]
fn every_exec_entry_and_rule_of_the_packaged_files_is_named() {
    let mut checked = 0;
    for mode in MODES_OF_THE_FILES {
        let env = packaged_env(
            &format!("packaged-names-{}", mode.unwrap_or("none")),
            mode,
            false,
        );
        let (_host, generation) = evaluate(&env);
        for record in &generation.records {
            for entry in &record.entries {
                if matches!(entry.list.as_str(), "exec" | "window_rules" | "layer_rules") {
                    let name = entry.fields.iter().find(|(k, _)| k == "name");
                    assert!(
                        matches!(name, Some((_, Value::Str(n))) if !n.is_empty()),
                        "{}: a {} entry without a name: {:?}",
                        record.file.path.display(),
                        entry.list,
                        entry.fields
                    );
                    checked += 1;
                }
            }
        }
    }
    // both packaged files hold window rules
    assert!(checked > 0);
}

#[test]
fn the_launcher_bind_follows_safe_mode_in_every_mode() {
    for mode in [None, Some("hyperde"), Some("standalone")] {
        for safe in [false, true] {
            let tag = format!("packaged-launcher-{}-{safe}", mode.unwrap_or("none"));
            let env = packaged_env(&tag, mode, safe);
            let (host, generation) = evaluate(&env);
            assert!(generation.errors.is_empty(), "{:#?}", generation.errors);
            // the bind of SUPER + R (the launcher of the standalone defaults)
            // ends up with the right program; a HyperDE session, whose shell
            // owns the app launcher, does not get it at all
            let binds = host.list("binds");
            let launcher = binds
                .iter()
                .find(|a| {
                    a.entry
                        .fields
                        .iter()
                        .any(|(k, v)| k == "keys" && text(v) == "SUPER + R")
                })
                .map(|a| {
                    a.entry
                        .fields
                        .iter()
                        .find(|(k, _)| k == "arg")
                        .map(|(_, v)| text(v))
                        .unwrap_or_default()
                });
            if mode == Some("hyperde") {
                assert_eq!(launcher, None, "a HyperDE session, safe {safe}");
            } else {
                let expected = if safe {
                    "hyperwm-run"
                } else {
                    "hyperwm-launcher"
                };
                assert_eq!(
                    launcher.as_deref(),
                    Some(expected),
                    "mode {mode:?}, safe {safe}"
                );
            }
        }
    }
}

#[test]
fn the_packaged_files_name_no_host_specific_path() {
    for file in [base_defaults(), overlay()] {
        let text = std::fs::read_to_string(&file).expect("a packaged file");
        for needle in ["/home/", "/root/", "/tmp/", "/run/user/", "/mnt/"] {
            // a user's directory would be a trace of a machine
            assert!(
                !text.contains(needle),
                "{} names {needle:?}",
                file.display()
            );
        }
    }
}
