// Desktop entries as `Launch` reads them (unit hyperde-apps). Expected values
// come from the Desktop Entry Specification 1.5 (the string escapes, the Exec
// quoting rules with their examples, the field codes, the desktop id's
// subdirectory rule, D-Bus activation's name and path) and from
// docs/BACKGROUND.md sections 3.2 and 3.4 (HyperDE's keys).

mod apps_support;

use std::fs;
use std::path::PathBuf;

use apps_support::Tree;
use hyperde::apps::desktop::{self, DesktopEntry};

const EDITOR: &str = "\
[Desktop Entry]
Type=Application
Name=Example Editor
Name[de]=Beispiel
Icon=org.example.Editor
Exec=example-editor --new %U
Path=/srv/work
StartupWMClass=example-editor
Actions=new-window;private;

[Desktop Action new-window]
Name=New Window
Exec=example-editor --window

[Desktop Action private]
Exec=example-editor --private %u
";

#[test]
fn parse_entry() {
    let entry = desktop::parse(EDITOR).unwrap();
    assert_eq!(entry.name, "Example Editor");
    assert_eq!(entry.icon.as_deref(), Some("org.example.Editor"));
    assert_eq!(entry.exec.as_deref(), Some("example-editor --new %U"));
    assert_eq!(entry.working_directory, Some(PathBuf::from("/srv/work")));
    assert_eq!(entry.startup_wm_class.as_deref(), Some("example-editor"));
    assert_eq!(entry.actions["new-window"], "example-editor --window");
    assert!(!entry.terminal && !entry.dbus_activatable && !entry.start_again_new);
    assert!(entry.automatic_termination, "on unless the entry opts out");

    let own = desktop::parse(
        "[Desktop Entry]\nType=Application\nName=T\nExec=t\nTerminal=true\nX-HyperDE-StartAgain=new\nX-HyperDE-AutomaticTermination=false\nDBusActivatable=true\n",
    )
    .unwrap();
    assert!(own.terminal && own.start_again_new && own.dbus_activatable);
    assert!(!own.automatic_termination);

    assert!(
        desktop::parse("[Desktop Entry]\nType=Link\nURL=x\n").is_none(),
        "not an application"
    );
    assert!(
        desktop::parse("[Other]\nExec=x\n").is_none(),
        "no main group"
    );
}

#[test]
fn string_escapes() {
    // Specification, "Possible value types": \s \n \t \r \\.
    assert_eq!(desktop::unescape_string(r"a\sb\tc\\d\ne"), "a b\tc\\d\ne");
    // Other backslashes stay for the Exec quoting.
    assert_eq!(desktop::unescape_string(r#"x \"y\""#), r#"x \"y\""#);
}

#[test]
fn exec_quoting() {
    assert_eq!(
        desktop::split_exec(r#"app --name "two words" plain"#).unwrap(),
        vec!["app", "--name", "two words", "plain"]
    );
    // Inside quotes a backslash escapes ", `, $ and \.
    assert_eq!(
        desktop::split_exec(r#"sh -c "echo \"\$HOME\" \\ \`x\`""#).unwrap(),
        vec!["sh", "-c", r#"echo "$HOME" \ `x`"#]
    );
    assert_eq!(desktop::split_exec(r#""""#).unwrap(), vec![""]);
    assert!(
        desktop::split_exec(r#"app "open"#).is_none(),
        "unterminated quote"
    );
}

fn entry_with(exec: &str) -> DesktopEntry {
    let mut entry = desktop::parse(&format!(
        "[Desktop Entry]\nType=Application\nName=Viewer\nIcon=viewer\nExec={exec}\n"
    ))
    .unwrap();
    entry.path = PathBuf::from("/usr/share/applications/viewer.desktop");
    entry
}

#[test]
fn field_codes() {
    let items = vec![
        "/data/a b.png".to_owned(),
        "file:///srv/c%20d.png".to_owned(),
        "https://example.org/x".to_owned(),
    ];
    // %F: local files only, paths.
    let e = entry_with("viewer %F");
    assert_eq!(
        desktop::expand_exec(&e, e.exec.as_deref().unwrap(), &items).unwrap(),
        vec![vec!["viewer", "/data/a b.png", "/srv/c d.png"]]
    );
    // %U: everything as URIs.
    let e = entry_with("viewer %U");
    assert_eq!(
        desktop::expand_exec(&e, e.exec.as_deref().unwrap(), &items).unwrap(),
        vec![vec![
            "viewer",
            "file:///data/a%20b.png",
            "file:///srv/c%20d.png",
            "https://example.org/x"
        ]]
    );
    // %u with several items starts the app once per item.
    let e = entry_with("viewer %u");
    assert_eq!(
        desktop::expand_exec(&e, "viewer %u", &items).unwrap().len(),
        3
    );
    // %f without items disappears; %i, %c, %k and %% expand.
    let e = entry_with("viewer %f %i --title=%c --file %k 100%%");
    assert_eq!(
        desktop::expand_exec(&e, e.exec.as_deref().unwrap(), &[]).unwrap(),
        vec![vec![
            "viewer",
            "--icon",
            "viewer",
            "--title=Viewer",
            "--file",
            "/usr/share/applications/viewer.desktop",
            "100%"
        ]]
    );
    // Deprecated codes are removed.
    let e = entry_with("viewer %d %n %m");
    assert_eq!(
        desktop::expand_exec(&e, "viewer %d %n %m", &[]).unwrap(),
        vec![vec!["viewer"]]
    );
    // An unknown code makes the line invalid.
    assert!(desktop::expand_exec(&e, "viewer %z", &[]).is_none());
}

#[test]
fn local_paths_and_uris() {
    assert_eq!(
        desktop::local_path("file:///a%2Fb").as_deref(),
        Some("/a/b")
    );
    assert_eq!(
        desktop::local_path("file://localhost/x").as_deref(),
        Some("/x")
    );
    assert_eq!(desktop::local_path("file://otherhost/x"), None);
    assert_eq!(desktop::local_path("https://example.org"), None);
    assert_eq!(desktop::as_uri("/a b"), "file:///a%20b");
}

#[test]
fn lookup_by_desktop_id() {
    let tree = Tree::new("desktop-lookup");
    // The specification's rule: `foo-bar.desktop` may be `foo/bar.desktop`.
    let nested = tree.data().join("applications/org/example-Viewer.desktop");
    fs::create_dir_all(nested.parent().unwrap()).unwrap();
    fs::write(
        &nested,
        "[Desktop Entry]\nType=Application\nName=V\nExec=v\n",
    )
    .unwrap();
    tree.desktop_entry("org.example.Editor.desktop", EDITOR);
    let dirs = vec![tree.root.join("missing"), tree.data()];
    assert_eq!(
        desktop::find(&dirs, "org-example-Viewer.desktop"),
        Some(nested)
    );
    assert!(
        desktop::find(&dirs, "org.example.Editor").is_some(),
        "the suffix is optional"
    );
    assert!(desktop::find(&dirs, "../etc/passwd").is_none());
    let entry = desktop::load(&dirs, "org.example.Editor").unwrap();
    assert_eq!(entry.id, "org.example.Editor.desktop");
    assert_eq!(entry.app_id(), "org.example.Editor");

    // D-Bus activation: the app id as the name, its path with / and _.
    let mut e = entry.clone();
    e.id = "org.example.My-App.desktop".into();
    assert_eq!(
        desktop::dbus_name_and_path(&e),
        (
            "org.example.My-App".to_owned(),
            "/org/example/My_App".to_owned()
        )
    );
}
