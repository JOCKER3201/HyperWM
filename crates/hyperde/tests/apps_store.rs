// The state store and the background settings of HyperDE's background apps
// (unit hyperde-apps). Expected behaviour comes from docs/BACKGROUND.md
// sections 3.7, 3.8, 3.10 and 4: states keyed by app id and instance token,
// the session's copy cleared when the session ends, a persistent copy only for
// apps that ask; the never-stop list and "Freeze background apps" with its
// delay in the `background` section of hyperde.lua (docs/CONFIG.md).

mod apps_support;

use std::time::Duration;

use apps_support::Tree;
use hyperde::apps::settings::{AppSettings, SettingsSource};
use hyperde::apps::store::{self, StateStore};
use hyperde::config::{Mode, SharedSnapshot, Source};

#[test]
fn states_by_app_and_instance() {
    let tree = Tree::new("store");
    let store = StateStore::new(&tree.runtime(), &tree.state_home());
    assert!(store.runtime_dir().ends_with("hyperde/app-state"));
    store
        .put("org.example.Notes", "t1", b"scroll=1", false)
        .unwrap();
    store
        .put("org.example.Notes", "t1", b"scroll=2", false)
        .unwrap();
    assert_eq!(store.get("org.example.Notes", "t1").unwrap(), b"scroll=2");
    assert!(store.get("org.example.Notes", "t2").is_none());
    assert!(
        store.get("org.example.Other", "t1").is_none(),
        "keyed by app id too"
    );
    assert!(store.has("org.example.Notes", "t1"));

    // Unsafe names are refused.
    assert!(store.put("../x", "t1", b"", false).is_err());
    assert!(
        store
            .put("org.example.Notes", ".hidden", b"", false)
            .is_err()
    );
    assert!(store.put("org.example.Notes", "a/b", b"", false).is_err());
    assert!(
        store
            .put(
                "org.example.Notes",
                "t3",
                &vec![0u8; store::MAX_STATE + 1],
                false
            )
            .is_err()
    );

    // Persistent states survive the end of the session.
    store
        .put("org.example.Notes", "t9", b"doc=a", true)
        .unwrap();
    assert_eq!(
        store.latest_persistent("org.example.Notes").as_deref(),
        Some("t9")
    );
    store.clear_session();
    assert!(store.get("org.example.Notes", "t1").is_none());
    assert_eq!(store.get("org.example.Notes", "t9").unwrap(), b"doc=a");

    // Pushing without persist drops the persistent copy.
    store
        .put("org.example.Notes", "t9", b"doc=b", false)
        .unwrap();
    assert!(store.latest_persistent("org.example.Notes").is_none());
    store.remove("org.example.Notes", "t9");
    assert!(!store.has("org.example.Notes", "t9"));
}

// A state holds what an app showed; only the user may read it (the review of
// the session's security): directories 0700, files 0600, also where an older
// run left a directory wider or a temporary file behind, and the temporary
// file is never named like an instance.
#[test]
fn states_are_private_to_the_user() {
    use std::os::unix::fs::PermissionsExt;
    let mode =
        |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let tree = Tree::new("store-private");
    let store = StateStore::new(&tree.runtime(), &tree.state_home());
    // An older run left the persistent store world-readable, with a
    // world-readable temporary file in it.
    let app_dir = store.persistent_dir().join("org.example.Notes");
    std::fs::create_dir_all(&app_dir).unwrap();
    for dir in [store.persistent_dir(), app_dir.as_path()] {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let stale = app_dir.join(".t1.tmp");
    std::fs::write(&stale, b"old").unwrap();
    std::fs::set_permissions(&stale, std::fs::Permissions::from_mode(0o644)).unwrap();

    store
        .put("org.example.Notes", "t1", b"text=secret", true)
        .unwrap();
    for dir in [store.runtime_dir(), store.persistent_dir()] {
        assert_eq!(mode(dir), 0o700, "{}", dir.display());
        let app = dir.join("org.example.Notes");
        assert_eq!(mode(&app), 0o700, "{}", app.display());
        let file = app.join("t1");
        assert_eq!(mode(&file), 0o600, "{}", file.display());
        let names: Vec<String> = std::fs::read_dir(&app)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            ["t1"],
            "no temporary file is left in {}",
            app.display()
        );
    }
    assert_eq!(
        store.get("org.example.Notes", "t1").unwrap(),
        b"text=secret"
    );
    // An instance named like the old temporary files does not collide.
    store
        .put("org.example.Notes", "t1.tmp", b"other", false)
        .unwrap();
    assert_eq!(
        store.get("org.example.Notes", "t1").unwrap(),
        b"text=secret"
    );
    assert_eq!(store.get("org.example.Notes", "t1.tmp").unwrap(), b"other");
}

#[test]
fn tokens_are_distinct_and_safe() {
    let a = store::new_token();
    let b = store::new_token();
    assert_ne!(a, b);
    assert_eq!(a.len(), 32);
    assert!(store::valid_component(&a));
}

/// The settings of a test's own directories: hyperde.lua in `<root>/cfg`,
/// no packaged defaults.
fn source(tree: &Tree) -> Source {
    let cfg = tree.root.join("cfg");
    let defaults = tree.root.join("defaults");
    let state = tree.root.join("lua-state");
    for dir in [&cfg, &defaults, &state] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let vars = [
        ("HYPERDE_CONFIG_DIR", cfg),
        ("HYPERDE_DEFAULTS_DIR", defaults),
        ("HYPERDE_STATE_DIR", state),
    ];
    Source::new(
        &|name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.clone().into_os_string())
        },
        Mode::HyperDe,
        None,
    )
    .unwrap()
}

#[test]
fn settings_from_hyperde_lua() {
    let tree = Tree::new("settings");
    let source = source(&tree);
    // Nothing set: the defaults (off, 10 s, empty list).
    let shared = SharedSnapshot::new(source.evaluate(None));
    assert_eq!(shared.settings(), AppSettings::default());
    assert_eq!(AppSettings::default().freeze_delay, Duration::from_secs(10));

    std::fs::write(
        source.main_file(),
        "hyperde.config{ background = { never_stop = { \"org.example.Music\", \"foot.desktop\" }, freeze = true, freeze_delay = 30 } }\n",
    )
    .unwrap();
    // A reload published on the session's thread is what another thread
    // reads next.
    let reader = shared.clone();
    shared.set(std::sync::Arc::new(source.evaluate(Some(&shared.get()))));
    let s = std::thread::spawn(move || reader.settings())
        .join()
        .unwrap();
    assert!(s.freeze);
    assert_eq!(s.freeze_delay, Duration::from_secs(30));
    assert!(s.is_never_stop("org.example.Music"));
    assert!(s.is_never_stop("org.example.Music.desktop"));
    assert!(s.is_never_stop("foot"));
    assert!(!s.is_never_stop("org.example.Other"));

    // A delay out of range is an error of the file; the default stays.
    std::fs::write(
        source.main_file(),
        "hyperde.config{ background = { freeze = true, freeze_delay = 0 } }\n",
    )
    .unwrap();
    let snapshot = source.evaluate(None);
    assert!(
        hyperde::config::problems(&snapshot)
            .iter()
            .any(|p| p.contains("background.freeze_delay")),
        "{:?}",
        hyperde::config::problems(&snapshot)
    );
    let s = AppSettings::from_snapshot(&snapshot);
    assert!(s.freeze);
    assert_eq!(s.freeze_delay, Duration::from_secs(10));
}
