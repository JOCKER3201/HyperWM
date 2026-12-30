// The programs the portal runs, played by this test binary: the share
// picker (selected by FAKE_PORTAL_ROLE=picker in the environment the
// portal gives its children) and grim, slurp, hyperwm-picker and hyperctl
// (selected by argv[0]: symlinks with those names in the test's private
// PATH point at this binary). Every call is recorded in $FAKE_PORTAL_DIR so
// the tests can check the arguments and the environment the portal passed.

use std::io::Write;
use std::path::{Path, PathBuf};

use hyperwm_portal::picker_data::{parse_window_list, parse_workspace_list_v3};

/// The variables the picker records.
pub const PICKER_VARS: &[&str] = &[
    "WAYLAND_DISPLAY",
    "XCURSOR_SIZE",
    "HYPERWM_INSTANCE_SIGNATURE",
    "QT_QPA_PLATFORM",
    "HYPERWM_WINDOW_SHARING_LIST",
    "HYPERWM_OUTPUT_SHARING_LIST",
    "HYPERWM_WORKSPACE_SHARING_LIST_V3",
    "HYPERWM_WORKSPACE_SHARING_LIST_V2",
    "HYPERWM_WORKSPACE_SHARING_LIST",
];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Decodes a recorded value.
pub fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap())
        .collect()
}

fn dir() -> PathBuf {
    PathBuf::from(std::env::var_os("FAKE_PORTAL_DIR").expect("FAKE_PORTAL_DIR"))
}

fn append(file: &str, text: &str) {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir().join(file))
        .unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

/// Runs a role when this process is one; returns its exit code.
pub fn dispatch() -> Option<i32> {
    let argv0 = std::env::args_os().next()?;
    let name = Path::new(&argv0)
        .file_name()?
        .to_string_lossy()
        .into_owned();
    match name.as_str() {
        "grim" | "slurp" | "hyperwm-picker" | "hyperctl" => return Some(tool(&name)),
        "hyperwm-share-picker" => return Some(picker()),
        _ => {}
    }
    if std::env::var("FAKE_PORTAL_ROLE").as_deref() == Ok("picker") {
        return Some(picker());
    }
    None
}

fn picker() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut record = format!("CALL\nARGS={}\n", hex(args.join(" ").as_bytes()));
    for var in PICKER_VARS {
        if let Some(value) = std::env::var_os(var) {
            use std::os::unix::ffi::OsStrExt;
            record += &format!("{var}={}\n", hex(value.as_bytes()));
        }
    }
    append("picker-calls.txt", &record);

    let flags = std::env::var("FAKE_PICKER_FLAGS").unwrap_or_default();
    let select = std::env::var("FAKE_PICKER_SELECT").unwrap_or_default();
    let spec = match select.as_str() {
        "none" => return 0,
        "error" => {
            eprintln!("[HYPERWM_PICKER_ERROR] the fake picker failed");
            return 1;
        }
        "window:first" => {
            let list = std::env::var("HYPERWM_WINDOW_SHARING_LIST").unwrap_or_default();
            match parse_window_list(&list).first() {
                Some(w) => format!("window:{}", w.id),
                None => return 0,
            }
        }
        "workspace:dev" => {
            let list = std::env::var_os("HYPERWM_WORKSPACE_SHARING_LIST_V3").unwrap_or_default();
            use std::os::unix::ffi::OsStrExt;
            match parse_workspace_list_v3(list.as_bytes())
                .iter()
                .find(|w| w.name == "dev")
            {
                Some(w) => format!("workspace-id:{}", w.id),
                None => return 0,
            }
        }
        other => other.to_owned(),
    };
    // Noise before the marker, as a real picker's toolkit may print.
    println!("picker: starting");
    println!("[SELECTION]{flags}/{spec}");
    0
}

fn tool(name: &str) -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    append(
        "tool-calls.txt",
        &format!("{name} {}\n", args.join("\u{1f}")),
    );
    match name {
        "grim" => {
            if args.last().map(String::as_str) == Some("-") {
                let mut out = std::io::stdout().lock();
                out.write_all(b"P6\n1 1\n255\n").unwrap();
                out.write_all(&[40, 50, 60]).unwrap();
            } else if let Some(path) = args.last() {
                std::fs::write(path, b"\x89PNG fake").unwrap();
            }
            0
        }
        "slurp" => {
            if args.first().map(String::as_str) == Some("-p") {
                println!("5,5 1x1");
            } else {
                println!("1,2 30x20");
            }
            0
        }
        "hyperwm-picker" => {
            println!("12 34 56");
            0
        }
        _ => 0,
    }
}
