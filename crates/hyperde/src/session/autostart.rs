// XDG autostart (docs/ARCHITECTURE.md
// section 5), written from the freedesktop.org Desktop Application Autostart
// Specification 0.5 and the Desktop Entry Specification 1.5 (the key file
// format, `Exec` quoting and field codes, `OnlyShowIn`, `NotShowIn`,
// `TryExec`, `Hidden`). HyperDE's session script had no autostart (its shell
// did it). No code of gnome-session or of any desktop entry library is used.
//
// Owner (fleet Picture and tools): unit hyperde-session; docs/PICTURE.md.

//! XDG autostart.
//!
//! The entries are the `.desktop` files of `$XDG_CONFIG_HOME/autostart` and
//! of `autostart` in each of `$XDG_CONFIG_DIRS` (default `/etc/xdg`); a file
//! name found in a more important directory hides the same name in the
//! others. An entry starts when it is an application with an `Exec` line, is
//! not `Hidden`, is shown in the session's desktops (`OnlyShowIn`,
//! `NotShowIn` against `$XDG_CURRENT_DESKTOP`), its `TryExec` program exists,
//! and `X-GNOME-Autostart-enabled` is not false. `X-GNOME-Autostart-Delay`
//! delays it by that many seconds.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::session::service::which;

/// A desktop entry: the keys of its `[Desktop Entry]` group (localised keys
/// keep their `[locale]` suffix).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopEntry {
    pub path: PathBuf,
    pub keys: BTreeMap<String, String>,
}

impl DesktopEntry {
    /// Reads a desktop entry file.
    pub fn read(path: &Path) -> Option<DesktopEntry> {
        let text = std::fs::read_to_string(path).ok()?;
        Some(DesktopEntry {
            path: path.to_path_buf(),
            keys: parse_desktop_group(&text, "Desktop Entry"),
        })
    }

    /// A key's string value, with the escapes `\s \n \t \r \\` resolved.
    pub fn string(&self, key: &str) -> Option<String> {
        self.keys.get(key).map(|v| unescape_value(v))
    }

    /// A boolean key (`true` or `false`).
    pub fn boolean(&self, key: &str) -> Option<bool> {
        match self.keys.get(key).map(|v| v.trim()) {
            Some("true") => Some(true),
            Some("false") => Some(false),
            _ => None,
        }
    }

    /// A list key (`;`-separated, `\;` escapes a separator).
    pub fn list(&self, key: &str) -> Vec<String> {
        self.keys
            .get(key)
            .map(|v| split_list(v))
            .unwrap_or_default()
    }
}

/// The keys of one group of a desktop entry file.
pub fn parse_desktop_group(text: &str, group: &str) -> BTreeMap<String, String> {
    let mut keys = BTreeMap::new();
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|l| l.trim_end().strip_suffix(']'))
        {
            inside = name == group;
            continue;
        }
        if !inside {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            // The first occurrence of a key wins.
            keys.entry(key.trim_end().to_owned())
                .or_insert_with(|| value.trim_start().to_owned());
        }
    }
    keys
}

/// The general escapes of a value: `\s` space, `\n`, `\t`, `\r`, `\\`.
pub fn unescape_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// A list value's items.
pub fn split_list(value: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(';') => current.push(';'),
                Some(other) => {
                    current.push('\\');
                    current.push(other);
                }
                None => current.push('\\'),
            },
            ';' => items.push(unescape_value(&std::mem::take(&mut current))),
            _ => current.push(c),
        }
    }
    if !current.is_empty() {
        items.push(unescape_value(&current));
    }
    items.retain(|i| !i.is_empty());
    items
}

/// Splits an `Exec` value into arguments (Desktop Entry Specification,
/// "The Exec key": double-quoted arguments with `\"`, `` \` ``, `\$` and
/// `\\` escapes inside quotes, arguments separated by spaces) and expands
/// the field codes for a launch without files: `%f %F %u %U %d %D %n %N %v
/// %m` go away, `%i` becomes `--icon <Icon>`, `%c` the name, `%k` the
/// entry's path, `%%` a `%`. `None` for a malformed line.
pub fn exec_argv(exec: &str, icon: Option<&str>, name: &str, path: &Path) -> Option<Vec<String>> {
    let exec = unescape_value(exec);
    let mut args: Vec<(String, bool)> = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut in_quotes = false;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            match c {
                '"' => in_quotes = false,
                '\\' => match chars.next() {
                    Some(e @ ('"' | '`' | '$' | '\\')) => current.push(e),
                    _ => return None,
                },
                _ => current.push(c),
            }
            continue;
        }
        match c {
            '"' => {
                in_quotes = true;
                quoted = true;
            }
            ' ' | '\t' => {
                if !current.is_empty() || quoted {
                    args.push((std::mem::take(&mut current), quoted));
                    quoted = false;
                }
            }
            _ => current.push(c),
        }
    }
    if in_quotes {
        return None;
    }
    if !current.is_empty() || quoted {
        args.push((current, quoted));
    }
    let mut argv = Vec::new();
    for (arg, quoted) in args {
        if quoted {
            // Field codes are not expanded inside quotes.
            argv.push(arg);
            continue;
        }
        match arg.as_str() {
            "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => continue,
            "%i" => {
                if let Some(icon) = icon.filter(|i| !i.is_empty()) {
                    argv.push("--icon".into());
                    argv.push(icon.into());
                }
                continue;
            }
            _ => {}
        }
        let mut out = String::new();
        let mut chars = arg.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('%') => out.push('%'),
                Some('c') => out.push_str(name),
                Some('k') => out.push_str(&path.to_string_lossy()),
                Some('f' | 'F' | 'u' | 'U' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm' | 'i') => {}
                _ => return None,
            }
        }
        argv.push(out);
    }
    (!argv.is_empty()).then_some(argv)
}

/// The autostart directories, the most important first.
pub fn autostart_dirs(lookup: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut dirs =
        vec![crate::config::xdg_dir(lookup, "XDG_CONFIG_HOME", ".config").join("autostart")];
    let config_dirs = lookup("XDG_CONFIG_DIRS")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/etc/xdg".into());
    dirs.extend(
        config_dirs
            .split(':')
            .filter(|d| !d.is_empty())
            .map(|d| Path::new(d).join("autostart")),
    );
    dirs
}

/// The entries, by file name, the first directory's file winning.
pub fn collect_entries(dirs: &[PathBuf]) -> Vec<DesktopEntry> {
    let mut seen = BTreeMap::new();
    for dir in dirs {
        let Ok(read) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut names: Vec<String> = read
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.ends_with(".desktop"))
            .collect();
        names.sort();
        for name in names {
            if seen.contains_key(&name) {
                continue;
            }
            let path = dir.join(&name);
            seen.insert(name, DesktopEntry::read(&path));
        }
    }
    seen.into_values().flatten().collect()
}

/// An entry that starts.
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    /// The file name without `.desktop` (the desktop id).
    pub id: String,
    pub argv: Vec<String>,
    /// `Path`: the working directory.
    pub working_directory: Option<String>,
    /// `X-GNOME-Autostart-Delay` in seconds.
    pub delay: f64,
    pub path: PathBuf,
}

/// Why an entry does not start (for the log), or what it launches.
pub fn decide(
    entry: &DesktopEntry,
    desktops: &[&str],
    path_var: Option<&str>,
) -> Result<Launch, String> {
    let id = entry
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_suffix(".desktop"))
        .unwrap_or_default()
        .to_owned();
    if entry.keys.get("Type").map(String::as_str) != Some("Application") {
        return Err("not an application".into());
    }
    if entry.boolean("Hidden") == Some(true) {
        return Err("hidden".into());
    }
    if entry.boolean("X-GNOME-Autostart-enabled") == Some(false) {
        return Err("turned off (X-GNOME-Autostart-enabled)".into());
    }
    let only = entry.list("OnlyShowIn");
    if !only.is_empty() && !only.iter().any(|d| desktops.contains(&d.as_str())) {
        return Err(format!("only for {}", only.join(", ")));
    }
    let not = entry.list("NotShowIn");
    if not.iter().any(|d| desktops.contains(&d.as_str())) {
        return Err(format!("not for {}", not.join(", ")));
    }
    if let Some(try_exec) = entry.string("TryExec").filter(|t| !t.is_empty())
        && which(&try_exec, path_var).is_none()
    {
        return Err(format!("{try_exec} is not installed"));
    }
    let Some(exec) = entry.keys.get("Exec").filter(|e| !e.trim().is_empty()) else {
        return Err("no Exec line".into());
    };
    let name = entry.string("Name").unwrap_or_else(|| id.clone());
    let argv = exec_argv(exec, entry.string("Icon").as_deref(), &name, &entry.path)
        .ok_or_else(|| format!("a malformed Exec line: {exec}"))?;
    let delay = entry
        .keys
        .get("X-GNOME-Autostart-Delay")
        .and_then(|d| d.trim().parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0.0)
        .unwrap_or(0.0);
    Ok(Launch {
        id,
        argv,
        working_directory: entry.string("Path").filter(|p| !p.is_empty()),
        delay,
        path: entry.path.clone(),
    })
}

/// The desktops of `$XDG_CURRENT_DESKTOP` (a `:`-separated list).
pub fn current_desktops(value: &str) -> Vec<&str> {
    value.split(':').filter(|d| !d.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str) -> DesktopEntry {
        DesktopEntry {
            path: PathBuf::from("/x/app.desktop"),
            keys: parse_desktop_group(text, "Desktop Entry"),
        }
    }

    #[test]
    fn exec_lines_split_and_expand() {
        let p = Path::new("/x/app.desktop");
        assert_eq!(
            exec_argv("app --flag %U", None, "App", p).unwrap(),
            ["app", "--flag"]
        );
        assert_eq!(
            exec_argv(
                r#""/opt/my app/run" "a \"q\" \\\\ b" %i %c %k 100%%"#,
                Some("icon"),
                "App",
                p
            )
            .unwrap(),
            [
                "/opt/my app/run",
                "a \"q\" \\ b",
                "--icon",
                "icon",
                "App",
                "/x/app.desktop",
                "100%"
            ]
        );
        // The general escape \\ comes first, so a key file's \\\\ is one \.
        assert_eq!(
            exec_argv(r#"sh -c "echo \\$HOME""#, None, "", p).unwrap(),
            ["sh", "-c", "echo $HOME"]
        );
        assert_eq!(exec_argv("\"open", None, "", p), None);
        assert_eq!(exec_argv("app %z", None, "", p), None);
        assert_eq!(exec_argv("%U", None, "", p), None);
    }

    #[test]
    fn lists_and_values_unescape() {
        assert_eq!(split_list("A;B\\;C;;"), ["A", "B;C"]);
        assert_eq!(unescape_value("a\\sb\\\\c"), "a b\\c");
    }

    #[test]
    fn the_rules_decide() {
        let desktops = ["HyperDE"];
        let ok = entry(
            "[Desktop Entry]\nType=Application\nName=App\nExec=sh -c true\n[Desktop Action x]\nExec=no\n",
        );
        let launch = decide(&ok, &desktops, Some("/usr/bin:/bin")).unwrap();
        assert_eq!(launch.argv, ["sh", "-c", "true"]);
        assert_eq!(launch.id, "app");
        for (text, why) in [
            ("[Desktop Entry]\nType=Link\nExec=x\n", "not an application"),
            (
                "[Desktop Entry]\nType=Application\nExec=x\nHidden=true\n",
                "hidden",
            ),
            (
                "[Desktop Entry]\nType=Application\nExec=x\nX-GNOME-Autostart-enabled=false\n",
                "turned off",
            ),
            (
                "[Desktop Entry]\nType=Application\nExec=x\nOnlyShowIn=GNOME;KDE;\n",
                "only for",
            ),
            (
                "[Desktop Entry]\nType=Application\nExec=x\nNotShowIn=HyperDE;\n",
                "not for",
            ),
            (
                "[Desktop Entry]\nType=Application\nExec=x\nTryExec=hyperde-test-no-such-program\n",
                "not installed",
            ),
            ("[Desktop Entry]\nType=Application\n", "no Exec"),
        ] {
            let error = decide(&entry(text), &desktops, Some("/usr/bin:/bin")).unwrap_err();
            assert!(error.contains(why), "{text}: {error}");
        }
        let delayed = entry(
            "[Desktop Entry]\nType=Application\nExec=x\nOnlyShowIn=HyperDE;\nX-GNOME-Autostart-Delay=3\n",
        );
        assert_eq!(decide(&delayed, &desktops, None).unwrap().delay, 3.0);
    }

    #[test]
    fn the_user_directory_hides_the_system_one() {
        let root =
            crate::session::test_dir().join(format!("hyperde-autostart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let user = root.join("user/autostart");
        let system = root.join("system/autostart");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        std::fs::write(
            user.join("a.desktop"),
            "[Desktop Entry]\nType=Application\nExec=user\n",
        )
        .unwrap();
        std::fs::write(
            system.join("a.desktop"),
            "[Desktop Entry]\nType=Application\nExec=system\n",
        )
        .unwrap();
        std::fs::write(
            system.join("b.desktop"),
            "[Desktop Entry]\nType=Application\nExec=b\n",
        )
        .unwrap();
        std::fs::write(system.join("c.txt"), "x").unwrap();
        let lookup = |name: &str| match name {
            "XDG_CONFIG_HOME" => Some(root.join("user").to_string_lossy().into_owned()),
            "XDG_CONFIG_DIRS" => Some(format!("{}:", root.join("system").display())),
            _ => None,
        };
        let dirs = autostart_dirs(&lookup);
        assert_eq!(dirs, [user.clone(), system.clone()]);
        let entries = collect_entries(&dirs);
        let execs: Vec<_> = entries.iter().map(|e| e.keys["Exec"].clone()).collect();
        assert_eq!(execs, ["user", "b"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
