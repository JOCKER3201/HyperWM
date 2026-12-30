// Desktop entries as HyperDE's `Launch`
// reads them (docs/BACKGROUND.md section 4): the desktop id and its lookup in
// the XDG data directories, the `[Desktop Entry]` and `[Desktop Action]`
// groups, the string escapes, the Exec line's quoting and field codes, as
// the Desktop Entry Specification 1.5 (freedesktop.org) defines them, plus
// HyperDE's own keys `X-HyperDE-StartAgain` (section 3.2) and
// `X-HyperDE-AutomaticTermination` (section 3.4's opt-out).
//
// Owner (fleet Picture and tools): unit hyperde-apps; docs/PICTURE.md.

//! Desktop entries: lookup, parsing and the Exec line.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// A parsed desktop entry (the keys `Launch` needs).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopEntry {
    /// The desktop id (`org.example.App.desktop`).
    pub id: String,
    /// The file it came from.
    pub path: PathBuf,
    /// `Name`.
    pub name: String,
    /// `Icon`.
    pub icon: Option<String>,
    /// `Exec`, unescaped at the string level.
    pub exec: Option<String>,
    /// `Path`: the working directory.
    pub working_directory: Option<PathBuf>,
    /// `Terminal`.
    pub terminal: bool,
    /// `DBusActivatable`.
    pub dbus_activatable: bool,
    /// `StartupWMClass`.
    pub startup_wm_class: Option<String>,
    /// `X-HyperDE-StartAgain=new`: starting the app again opens a new
    /// window instead of bringing background windows back.
    pub start_again_new: bool,
    /// `X-HyperDE-AutomaticTermination=false`: a HyperTK app that opts out
    /// of being stopped by the system.
    pub automatic_termination: bool,
    /// The `[Desktop Action <id>]` groups: id → Exec.
    pub actions: HashMap<String, String>,
}

impl DesktopEntry {
    /// The app id: the desktop id without `.desktop`.
    pub fn app_id(&self) -> &str {
        self.id.strip_suffix(".desktop").unwrap_or(&self.id)
    }
}

/// The desktop id with the `.desktop` suffix.
pub fn normalize_id(desktop_id: &str) -> String {
    if desktop_id.ends_with(".desktop") {
        desktop_id.to_owned()
    } else {
        format!("{desktop_id}.desktop")
    }
}

/// Finds a desktop entry by id in the data directories' `applications/`
/// (the first directory wins; `a-b-c.desktop` may also be
/// `applications/a/b-c.desktop` or `applications/a/b/c.desktop`).
pub fn find(data_dirs: &[PathBuf], desktop_id: &str) -> Option<PathBuf> {
    let id = normalize_id(desktop_id);
    if id.contains('/') || id.starts_with('.') {
        return None;
    }
    for dir in data_dirs {
        let apps = dir.join("applications");
        if let Some(path) = find_in(&apps, &id) {
            return Some(path);
        }
    }
    None
}

/// The id's file below one `applications/` directory: the whole id, or a
/// prefix up to a `-` as a subdirectory and the rest looked up below it.
fn find_in(dir: &Path, id: &str) -> Option<PathBuf> {
    let direct = dir.join(id);
    if direct.is_file() {
        return Some(direct);
    }
    for (i, _) in id.match_indices('-') {
        let sub = dir.join(&id[..i]);
        if sub.is_dir()
            && let Some(found) = find_in(&sub, &id[i + 1..])
        {
            return Some(found);
        }
    }
    None
}

/// Reads and parses a desktop entry.
pub fn load(data_dirs: &[PathBuf], desktop_id: &str) -> Option<DesktopEntry> {
    let path = find(data_dirs, desktop_id)?;
    let text = fs::read_to_string(&path).ok()?;
    let mut entry = parse(&text)?;
    entry.id = normalize_id(desktop_id);
    entry.path = path;
    Some(entry)
}

/// Undoes the specification's string escapes (`\s`, `\n`, `\t`, `\r`,
/// `\\`); other backslashes stay for the Exec quoting.
pub fn unescape_string(value: &str) -> String {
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

/// Parses the text of a desktop entry (no id or path yet). `None` when it
/// has no `[Desktop Entry]` group or is not an application.
pub fn parse(text: &str) -> Option<DesktopEntry> {
    let mut entry = DesktopEntry {
        automatic_termination: true,
        ..DesktopEntry::default()
    };
    let mut group: Option<String> = None;
    let mut seen_main = false;
    let mut kind: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            let name = line
                .trim_end()
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_owned();
            if name == "Desktop Entry" {
                seen_main = true;
            }
            group = Some(name);
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim_end();
        // Localised keys (`Name[de]`) are not needed for launching.
        if key.contains('[') {
            continue;
        }
        let value = unescape_string(value.trim_start());
        match group.as_deref() {
            Some("Desktop Entry") => match key {
                "Type" => kind = Some(value),
                "Name" => entry.name = value,
                "Icon" => entry.icon = Some(value),
                "Exec" => entry.exec = Some(value),
                "Path" if !value.is_empty() => entry.working_directory = Some(PathBuf::from(value)),
                "Terminal" => entry.terminal = value == "true",
                "DBusActivatable" => entry.dbus_activatable = value == "true",
                "StartupWMClass" => entry.startup_wm_class = Some(value),
                "X-HyperDE-StartAgain" => entry.start_again_new = value == "new",
                "X-HyperDE-AutomaticTermination" => entry.automatic_termination = value != "false",
                _ => {}
            },
            Some(other) => {
                if let Some(action) = other.strip_prefix("Desktop Action ")
                    && key == "Exec"
                {
                    entry.actions.insert(action.to_owned(), value);
                }
            }
            None => {}
        }
    }
    if !seen_main || kind.as_deref().is_some_and(|k| k != "Application") {
        return None;
    }
    Some(entry)
}

/// Splits an Exec value into arguments: whitespace separates them, double
/// quotes group them, and inside quotes a backslash escapes `"`, `` ` ``,
/// `$` and `\`. `None` for an unterminated quote.
pub fn split_exec(exec: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_arg = false;
    let mut quoted = false;
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' => quoted = false,
                '\\' => match chars.next() {
                    Some(e @ ('"' | '`' | '$' | '\\')) => current.push(e),
                    Some(other) => {
                        current.push('\\');
                        current.push(other);
                    }
                    None => return None,
                },
                _ => current.push(c),
            }
            continue;
        }
        match c {
            '"' => {
                quoted = true;
                in_arg = true;
            }
            ' ' | '\t' | '\n' => {
                if in_arg {
                    args.push(std::mem::take(&mut current));
                    in_arg = false;
                }
            }
            _ => {
                current.push(c);
                in_arg = true;
            }
        }
    }
    if quoted {
        return None;
    }
    if in_arg {
        args.push(current);
    }
    Some(args)
}

/// A file given to an app: its local path, if it is one (`/path`, or a
/// `file://` URI with an empty or `localhost` host, percent-decoded).
pub fn local_path(uri: &str) -> Option<String> {
    if uri.starts_with('/') {
        return Some(uri.to_owned());
    }
    let rest = uri.strip_prefix("file://")?;
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None;
    }
    percent_decode(path)
}

/// A URI for a file or URL given to an app (paths become `file://` URIs).
pub fn as_uri(value: &str) -> String {
    if value.starts_with('/') {
        format!("file://{}", percent_encode_path(value))
    } else {
        value.to_owned()
    }
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn percent_encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~!$&'()*+,;=:@".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Expands an Exec line's field codes for the given files or URLs. Returns
/// one command line per process to start: `%f` and `%u` take one item, so
/// several items start the app once per item (as the specification says);
/// `%F` and `%U` take them all. `%i` becomes `--icon <Icon>`, `%c` the name,
/// `%k` the entry's file, `%%` a percent sign; deprecated codes (`%d %D %n
/// %N %v %m`) are removed. `None` when the line is malformed or empty.
pub fn expand_exec(entry: &DesktopEntry, exec: &str, items: &[String]) -> Option<Vec<Vec<String>>> {
    let args = split_exec(exec)?;
    if args.is_empty() {
        return None;
    }
    let single = args.iter().any(|a| a.contains("%f") || a.contains("%u"));
    let runs: Vec<Option<&String>> = if single && items.len() > 1 {
        items.iter().map(Some).collect()
    } else {
        vec![items.first()]
    };
    let mut commands = Vec::new();
    for run_item in runs {
        let mut out: Vec<String> = Vec::new();
        for arg in &args {
            match arg.as_str() {
                "%F" => out.extend(items.iter().filter_map(|i| local_path(i))),
                "%U" => out.extend(items.iter().map(|i| as_uri(i))),
                "%i" => {
                    if let Some(icon) = entry.icon.as_ref().filter(|i| !i.is_empty()) {
                        out.push("--icon".to_owned());
                        out.push(icon.clone());
                    }
                }
                "%f" | "%u" => {
                    let value = run_item.and_then(|item| {
                        if arg == "%f" {
                            local_path(item)
                        } else {
                            Some(as_uri(item))
                        }
                    });
                    out.extend(value);
                }
                _ => {
                    let mut expanded = String::new();
                    let mut had_code = false;
                    let mut chars = arg.chars();
                    while let Some(c) = chars.next() {
                        if c != '%' {
                            expanded.push(c);
                            continue;
                        }
                        let code = chars.next();
                        if code != Some('%') {
                            had_code = true;
                        }
                        match code {
                            Some('%') => expanded.push('%'),
                            Some('c') => expanded.push_str(&entry.name),
                            Some('k') => expanded.push_str(&entry.path.to_string_lossy()),
                            Some('f') => {
                                if let Some(p) = run_item.and_then(|i| local_path(i)) {
                                    expanded.push_str(&p);
                                }
                            }
                            Some('u') => {
                                if let Some(i) = run_item {
                                    expanded.push_str(&as_uri(i));
                                }
                            }
                            Some('d' | 'D' | 'n' | 'N' | 'v' | 'm' | 'F' | 'U' | 'i') => {}
                            Some(_) | None => return None,
                        }
                    }
                    // An argument of field codes that expand to nothing
                    // goes; a literal empty argument stays.
                    let keep = !expanded.is_empty() || !had_code;
                    if keep {
                        out.push(expanded);
                    }
                }
            }
        }
        if out.is_empty() {
            return None;
        }
        commands.push(out);
    }
    Some(commands)
}

/// The D-Bus name and object path of a `DBusActivatable` entry
/// (org.freedesktop.Application: the app id as the name, `/` plus the id
/// with `.` as `/` and `-` as `_` as the path).
pub fn dbus_name_and_path(entry: &DesktopEntry) -> (String, String) {
    let name = entry.app_id().to_owned();
    let path = format!("/{}", name.replace('.', "/").replace('-', "_"));
    (name, path)
}
