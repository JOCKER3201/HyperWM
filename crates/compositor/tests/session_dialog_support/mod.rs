// HyperWM test support for the unit session-managers' tests of the ANR and
// permission prompts. The AsyncDialogBox
// looks `hyperwm-dialog` up in PATH, which is process-wide, so each scenario
// runs in a child process of its test binary (`--exact <child test>`) with a
// private PATH under CARGO_TARGET_TMPDIR, as helpers_misc.rs does for the
// AsyncDialogBox tests. The child copies the hyperwm-test-dialog helper
// (tests/dialog_support/hyperwm_test_dialog.rs) there as `hyperwm-dialog`
// before it starts any process; the parent passes the helper's behaviour
// (the button it presses, the file it records into, whether it hangs) in the
// environment, which the dialogs inherit.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// The variable that tells a child test which scenario to run.
pub const SCENARIO_ENV: &str = "HYPERWM_TEST_SESSION_DIALOG_SCENARIO";
/// hyperwm-test-dialog's variables.
pub const BUTTON_ENV: &str = "HYPERWM_TEST_DIALOG_BUTTON";
pub const RECORD_ENV: &str = "HYPERWM_TEST_DIALOG_RECORD";
pub const HANG_ENV: &str = "HYPERWM_TEST_DIALOG_HANG";

/// The private directory of `scenario` of the test binary `suite`.
pub fn scenario_dir(suite: &str, scenario: &str) -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("session-dialogs")
        .join(suite)
        .join(scenario)
}

/// The file the dialogs of `scenario` record into.
pub fn record_file(suite: &str, scenario: &str) -> PathBuf {
    scenario_dir(suite, scenario).join("record.txt")
}

/// What the dialog does in a scenario.
#[derive(Clone, Copy, Default)]
pub struct DialogBehaviour {
    /// Whether `hyperwm-dialog` is in the private PATH at all.
    pub present: bool,
    /// The button it presses (from 0).
    pub button: Option<usize>,
    /// Whether it hangs until killed.
    pub hang: bool,
}

/// Runs the child test `test` of this binary for `scenario` with the private
/// PATH and the dialog's behaviour, and asserts that it passed.
pub fn run_child(suite: &str, test: &str, scenario: &str, behaviour: DialogBehaviour) {
    let dir = scenario_dir(suite, scenario);
    // a fresh directory: no dialog left from an earlier run, an empty record
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("private PATH directory");
    let mut command = std::process::Command::new(std::env::current_exe().expect("own test binary"));
    command
        .args([test, "--exact", "--test-threads=1", "--nocapture"])
        .env("PATH", &dir)
        .env(SCENARIO_ENV, format!("{suite}/{scenario}"))
        .env(RECORD_ENV, record_file(suite, scenario))
        .env_remove(BUTTON_ENV)
        .env_remove(HANG_ENV)
        .stdin(std::process::Stdio::null());
    if behaviour.present {
        command.env("HYPERWM_TEST_SESSION_DIALOG_PRESENT", "1");
    }
    if let Some(button) = behaviour.button {
        command.env(BUTTON_ENV, button.to_string());
    }
    if behaviour.hang {
        command.env(HANG_ENV, "1");
    }
    let output = command.output().expect("run the child test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "child test {test} failed:\n{stdout}\n{stderr}"
    );
    // the child really ran its test (it is not filtered out)
    assert!(
        stdout.contains("1 passed"),
        "child test {test} did not run:\n{stdout}\n{stderr}"
    );
}

/// In a child test: whether this process runs `scenario` of `suite`. When it
/// does and the scenario has a dialog, the dialog is put in the private PATH.
pub fn child_runs(suite: &str, scenario: &str) -> bool {
    let runs = std::env::var(SCENARIO_ENV).is_ok_and(|s| s == format!("{suite}/{scenario}"));
    if runs && std::env::var("HYPERWM_TEST_SESSION_DIALOG_PRESENT").is_ok() {
        std::fs::copy(
            env!("CARGO_BIN_EXE_hyperwm-test-dialog"),
            scenario_dir(suite, scenario).join("hyperwm-dialog"),
        )
        .expect("copy the test dialog");
    }
    runs
}

/// One prompt the dialog recorded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecordedPrompt {
    pub title: String,
    pub text: String,
    pub buttons: String,
    pub exec_rule: String,
}

/// The prompts the dialogs of `scenario` recorded, in order (newlines in the
/// values come back as `\n`).
pub fn recorded_prompts(suite: &str, scenario: &str) -> Vec<RecordedPrompt> {
    let text = std::fs::read_to_string(record_file(suite, scenario)).unwrap_or_default();
    text.split("\n\n")
        .filter(|entry| !entry.trim().is_empty())
        .map(|entry| {
            let mut prompt = RecordedPrompt::default();
            for line in entry.lines() {
                let (key, value) = line.split_once('=').unwrap_or((line, ""));
                let value = value.replace("\\n", "\n");
                match key {
                    "title" => prompt.title = value,
                    "text" => prompt.text = value,
                    "buttons" => prompt.buttons = value,
                    "exec_rule" => prompt.exec_rule = value,
                    _ => {}
                }
            }
            prompt
        })
        .collect()
}
