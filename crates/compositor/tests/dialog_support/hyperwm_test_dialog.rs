// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test support: a stand-in for
// `hyperwm-dialog`, which the async dialog box (src/helpers/async_dialog_box.rs)
// starts as
// `hyperwm-dialog --title <title> --text <text> --buttons <b1;b2;...>` and
// whose stdout it collects as the answer.
//
// The AsyncDialogBox tests in helpers_misc.rs copy this program into a
// private PATH directory under the name `hyperwm-dialog`. What it prints
// depends on the title:
//   "hang": prints "waiting\n" and sleeps until it is killed (it exits on its
//           own after a minute, so a failed test leaves no process behind);
//   "big":  prints 5000 'x' bytes (more than one 1023-byte read);
//   other:  echoes its arguments and the exec-rule variable, one per line.
// With HYPERWM_TEST_DIALOG_BUTTON=<n> in its environment (added for the
// session-managers tests: the ANR and permission prompts), it answers as if
// the user pressed button n (from 0) of --buttons, whatever the title: it
// prints that button's label and a newline, as hyperwm-dialog does.
// Also for those tests: with HYPERWM_TEST_DIALOG_RECORD=<file> it first
// appends its title, text, buttons and exec-rule variable to that file (one
// "key=value" line each, newlines in a value written as "\n", then an empty
// line); with HYPERWM_TEST_DIALOG_HANG=1
// (and no button to press) it hangs as "hang" does, whatever the title.

use std::io::Write;
use std::time::Duration;

/// `Desktop::Rule::EXEC_RULE_ENV_NAME`.
const EXEC_RULE_ENV_NAME: &str = "HYPERWM_EXEC_RULE_TOKEN";

/// The button to press (from 0), if any.
const BUTTON_ENV_NAME: &str = "HYPERWM_TEST_DIALOG_BUTTON";

/// The file the dialog records what it was asked in, if any.
const RECORD_ENV_NAME: &str = "HYPERWM_TEST_DIALOG_RECORD";

/// Whether the dialog hangs whatever its title.
const HANG_ENV_NAME: &str = "HYPERWM_TEST_DIALOG_HANG";

/// Prints "waiting" and sleeps until killed (a minute at most).
fn hang(out: &mut impl Write) {
    let _ = out.write_all(b"waiting\n");
    let _ = out.flush();
    for _ in 0..60 {
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    let value_of = |flag: &str| -> Option<String> {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };

    let title = value_of("--title").unwrap_or_default();
    let mut out = std::io::stdout().lock();

    if let Some(record) = std::env::var_os(RECORD_ENV_NAME) {
        let exec_rule = std::env::var(EXEC_RULE_ENV_NAME).unwrap_or_else(|_| "unset".to_string());
        let escape = |v: &str| v.replace('\n', "\\n");
        let entry = format!(
            "title={}\ntext={}\nbuttons={}\nexec_rule={}\n\n",
            escape(&title),
            escape(&value_of("--text").unwrap_or_default()),
            escape(&value_of("--buttons").unwrap_or_default()),
            escape(&exec_rule)
        );
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(record)
        {
            let _ = file.write_all(entry.as_bytes());
        }
    }

    if let Some(button) = std::env::var(BUTTON_ENV_NAME)
        .ok()
        .and_then(|b| b.parse::<usize>().ok())
    {
        let buttons = value_of("--buttons").unwrap_or_default();
        let label = buttons.split(';').nth(button).unwrap_or_default();
        let _ = writeln!(out, "{label}");
        let _ = out.flush();
        return;
    }

    if std::env::var(HANG_ENV_NAME).is_ok_and(|v| v == "1") {
        hang(&mut out);
        return;
    }

    match title.as_str() {
        "hang" => {
            let _ = out.write_all(b"waiting\n");
            let _ = out.flush();
            for _ in 0..60 {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        "big" => {
            let _ = out.write_all(&[b'x'; 5000]);
        }
        _ => {
            let exec_rule =
                std::env::var(EXEC_RULE_ENV_NAME).unwrap_or_else(|_| "unset".to_string());
            let _ = write!(
                out,
                "args={}\ntitle={}\ntext={}\nbuttons={}\nexec_rule={}\n",
                args.len(),
                title,
                value_of("--text").unwrap_or_default(),
                value_of("--buttons").unwrap_or_default(),
                exec_rule
            );
        }
    }

    let _ = out.flush();
}
