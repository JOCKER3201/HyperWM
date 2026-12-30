// Which apps are spared from the processor
// cap (docs/BACKGROUND.md section 3.5, as App Nap spares an app that is
// audible or holds an activity): the rule for child processes that are not
// an app's own helpers, and the parsing of the sources the D-Bus side polls
// (MPRIS players, the Background portal's permission table).
//
// Owner (fleet Picture and tools): unit hyperde-apps; docs/PICTURE.md.

//! Sparing apps from the cap.

use std::path::Path;

/// Whether a child process is not one of the app's own helpers (section
/// 3.5: "a terminal with a running build, a transfer or an ssh session").
///
/// An app's helpers run its own program again (browsers, Electron apps) or
/// a program from the app's private directory (`/usr/lib/<app>/`,
/// `/opt/<app>/`). A child whose program differs from the app's and lives
/// in a directory of general commands (one named `bin` or `sbin`: `make`,
/// `ssh`, `rsync`) is the user's work, which the app runs for them. An
/// interactive shell alone is not (a terminal always has one); what the
/// shell runs is.
pub fn is_foreign_child(app_exe: &Path, child_exe: &Path) -> bool {
    if child_exe == app_exe {
        return false;
    }
    let in_command_dir = child_exe
        .parent()
        .and_then(|d| d.file_name())
        .is_some_and(|name| name == "bin" || name == "sbin");
    let shell = child_exe
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| SHELLS.contains(&n));
    in_command_dir && !shell
}

/// Interactive shells (a terminal's own child).
const SHELLS: &[&str] = &[
    "sh", "bash", "dash", "zsh", "fish", "ksh", "mksh", "oksh", "tcsh", "csh", "nu", "elvish",
    "xonsh", "ion", "yash", "loksh",
];

/// The MPRIS bus names among a bus's names (`org.mpris.MediaPlayer2.*`).
pub fn mpris_names(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|n| n.starts_with("org.mpris.MediaPlayer2."))
        .cloned()
        .collect()
}

/// The app ids the Background portal allows: the permission store's table
/// `background`, id `background`, maps app ids to `["yes"]` or `["no"]`
/// (xdg-desktop-portal's documented storage of the Background portal).
pub fn background_allowed(
    permissions: &std::collections::HashMap<String, Vec<String>>,
) -> Vec<String> {
    let mut allowed: Vec<String> = permissions
        .iter()
        .filter(|(_, values)| values.first().is_some_and(|v| v == "yes"))
        .map(|(app, _)| app.clone())
        .collect();
    allowed.sort();
    allowed
}
