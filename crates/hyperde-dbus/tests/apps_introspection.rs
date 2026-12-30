// Tests that the committed introspection XML of org.hyperde.Apps,
// org.hyperde.AppState and org.hyperde.Shell.MemoryDialog (data/) describes
// exactly what the zbus definitions serve, as tests/introspection.rs does for
// the session manager's interfaces (the parser is the same). Expected
// members, argument names and types come from the crate documentation and
// docs/BACKGROUND.md section 4.

use std::collections::{BTreeMap, HashMap};

use hyperde_dbus::app_state::{AppStateHandler, AppStateServer};
use hyperde_dbus::apps::{AppEntry, AppsHandler, AppsServer};
use hyperde_dbus::memory_dialog::{MemoryDialogHandler, MemoryDialogServer};
use hyperde_dbus::xml;
use hyperde_dbus::zbus::fdo;
use hyperde_dbus::zbus::object_server::Interface;
use hyperde_dbus::zbus::zvariant::OwnedValue;
use quick_xml::Reader;
use quick_xml::events::Event;

/// One interface, normalized: members sorted by name.
#[derive(Debug, Default, PartialEq, Eq)]
struct Iface {
    /// method -> [(arg name, type, direction)]
    methods: BTreeMap<String, Vec<(String, String, String)>>,
    /// signal -> [(arg name, type)]
    signals: BTreeMap<String, Vec<(String, String)>>,
    /// property -> (type, access)
    properties: BTreeMap<String, (String, String)>,
}

fn attr(e: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == name.as_bytes())
        .map(|a| String::from_utf8(a.value.into_owned()).unwrap())
}

/// Parses every `<interface>` of an introspection document.
fn parse(text: &str) -> BTreeMap<String, Iface> {
    let mut reader = Reader::from_str(text);
    let mut out: BTreeMap<String, Iface> = BTreeMap::new();
    let mut iface: Option<String> = None;
    let mut member: Option<(String, String)> = None; // (kind, name)
    loop {
        let event = reader.read_event().expect("well-formed XML");
        let (start, empty) = match &event {
            Event::Start(e) => (Some(e.clone()), false),
            Event::Empty(e) => (Some(e.clone()), true),
            Event::End(e) => {
                match e.name().as_ref() {
                    b"interface" => iface = None,
                    b"method" | b"signal" => member = None,
                    _ => {}
                }
                (None, false)
            }
            Event::Eof => break,
            _ => (None, false),
        };
        let Some(e) = start else { continue };
        match e.name().as_ref() {
            b"interface" => {
                let name = attr(&e, "name").unwrap();
                out.entry(name.clone()).or_default();
                if !empty {
                    iface = Some(name);
                }
            }
            b"method" | b"signal" => {
                let kind = String::from_utf8(e.name().as_ref().to_vec()).unwrap();
                let name = attr(&e, "name").unwrap();
                let i = out.get_mut(iface.as_ref().unwrap()).unwrap();
                if kind == "method" {
                    i.methods.entry(name.clone()).or_default();
                } else {
                    i.signals.entry(name.clone()).or_default();
                }
                if !empty {
                    member = Some((kind, name));
                }
            }
            b"property" => {
                let i = out.get_mut(iface.as_ref().unwrap()).unwrap();
                i.properties.insert(
                    attr(&e, "name").unwrap(),
                    (attr(&e, "type").unwrap(), attr(&e, "access").unwrap()),
                );
            }
            b"arg" => {
                let (kind, name) = member.clone().expect("arg inside a member");
                let i = out.get_mut(iface.as_ref().unwrap()).unwrap();
                let arg_name = attr(&e, "name").unwrap_or_default();
                let ty = attr(&e, "type").unwrap();
                if kind == "method" {
                    let dir = attr(&e, "direction").unwrap_or_else(|| "in".into());
                    i.methods.get_mut(&name).unwrap().push((arg_name, ty, dir));
                } else {
                    i.signals.get_mut(&name).unwrap().push((arg_name, ty));
                }
            }
            _ => {}
        }
    }
    out
}

fn served(object: &dyn Interface) -> String {
    let mut s = String::from("<node>\n");
    object.introspect_to_writer(&mut s, 0);
    s.push_str("</node>\n");
    s
}

fn check(name: &str, committed: &str, object: &dyn Interface) {
    let committed = parse(committed);
    let served = parse(&served(object));
    assert_eq!(
        committed.keys().collect::<Vec<_>>(),
        vec![name],
        "{name}: the committed file holds exactly this interface"
    );
    assert_eq!(
        committed.get(name),
        served.get(name),
        "{name}: committed XML and served interface differ"
    );
}

struct Nothing;

impl AppsHandler for Nothing {
    fn launch(
        &self,
        _: Option<String>,
        _: String,
        _: String,
        _: HashMap<String, OwnedValue>,
    ) -> fdo::Result<u32> {
        Ok(0)
    }
    fn launch_command(
        &self,
        _: Option<String>,
        _: String,
        _: String,
        _: HashMap<String, OwnedValue>,
    ) -> fdo::Result<u32> {
        Ok(0)
    }
    fn running_apps(&self) -> fdo::Result<Vec<AppEntry>> {
        Ok(Vec::new())
    }
    fn force_stop(&self, _: String) -> fdo::Result<()> {
        Ok(())
    }
    fn memory_candidates(&self) -> fdo::Result<Vec<AppEntry>> {
        Ok(Vec::new())
    }
    fn background_enabled(&self) -> bool {
        false
    }
}

impl AppStateHandler for Nothing {
    fn register(&self, _: Option<String>, _: String, _: String) -> fdo::Result<String> {
        Ok(String::new())
    }
    fn push_state(&self, _: Option<String>, _: String, _: Vec<u8>, _: bool) -> fdo::Result<()> {
        Ok(())
    }
    fn restore(&self, _: Option<String>, _: String) -> fdo::Result<Vec<u8>> {
        Ok(Vec::new())
    }
    fn disable_sudden_termination(&self, _: Option<String>, _: String) -> fdo::Result<()> {
        Ok(())
    }
    fn enable_sudden_termination(&self, _: Option<String>, _: String) -> fdo::Result<()> {
        Ok(())
    }
    fn begin_activity(&self, _: Option<String>, _: String, _: String) -> fdo::Result<u32> {
        Ok(1)
    }
    fn end_activity(&self, _: Option<String>, _: String, _: u32) -> fdo::Result<()> {
        Ok(())
    }
    fn acknowledge_freezing(&self, _: Option<String>, _: String, _: u32) -> fdo::Result<()> {
        Ok(())
    }
}

impl MemoryDialogHandler for Nothing {
    fn open(&self, _: Vec<AppEntry>, _: u32) -> fdo::Result<()> {
        Ok(())
    }
    fn close(&self) -> fdo::Result<()> {
        Ok(())
    }
}

#[test]
fn apps_xml() {
    check("org.hyperde.Apps", xml::APPS, &AppsServer::new(Nothing));
}

#[test]
fn app_state_xml() {
    check(
        "org.hyperde.AppState",
        xml::APP_STATE,
        &AppStateServer::new(Nothing),
    );
}

#[test]
fn memory_dialog_xml() {
    check(
        "org.hyperde.Shell.MemoryDialog",
        xml::MEMORY_DIALOG,
        &MemoryDialogServer::new(Nothing),
    );
}

#[test]
fn listed_in_all() {
    for name in [
        "org.hyperde.Apps",
        "org.hyperde.AppState",
        "org.hyperde.Shell.MemoryDialog",
    ] {
        let (_, text) = xml::ALL
            .iter()
            .find(|(n, _)| *n == name)
            .unwrap_or_else(|| panic!("{name} is in xml::ALL"));
        assert!(parse(text).contains_key(name));
    }
}

#[test]
fn apps_members() {
    // docs/BACKGROUND.md section 4 and the module documentation: Launch
    // takes the desktop id, the activation token and options and returns
    // the process id; the entries are (s a{sv}).
    let served = parse(&served(&AppsServer::new(Nothing)));
    let i = &served["org.hyperde.Apps"];
    assert_eq!(
        i.methods["Launch"],
        vec![
            ("desktop_id".into(), "s".into(), "in".into()),
            ("activation_token".into(), "s".into(), "in".into()),
            ("options".into(), "a{sv}".into(), "in".into()),
            ("pid".into(), "u".into(), "out".into()),
        ]
    );
    assert_eq!(
        i.methods["GetRunningApps"],
        vec![("apps".into(), "a(sa{sv})".into(), "out".into())]
    );
    assert_eq!(
        i.properties["BackgroundEnabled"],
        ("b".into(), "read".into())
    );
    assert_eq!(i.methods.len(), 5);
    assert_eq!(i.signals.len(), 1);
}

#[test]
fn app_state_members() {
    // The two counters, the state store, the freezer's handshake and the
    // shell's Thaw (docs/BACKGROUND.md sections 3.10 and 4).
    let served = parse(&served(&AppStateServer::new(Nothing)));
    let i = &served["org.hyperde.AppState"];
    assert_eq!(
        i.signals["Freezing"],
        vec![
            ("instance".into(), "s".into()),
            ("serial".into(), "u".into())
        ]
    );
    assert_eq!(
        i.methods["PushState"],
        vec![
            ("instance".into(), "s".into(), "in".into()),
            ("state".into(), "ay".into(), "in".into()),
            ("persist".into(), "b".into(), "in".into()),
        ]
    );
    assert_eq!(i.methods.len(), 9);
    assert_eq!(i.signals.len(), 3);
    assert_eq!(
        hyperde_dbus::app_state::INSTANCE_ENV,
        "HYPERDE_APP_INSTANCE"
    );
}

#[test]
fn memory_dialog_members() {
    let served = parse(&served(&MemoryDialogServer::new(Nothing)));
    let i = &served["org.hyperde.Shell.MemoryDialog"];
    assert_eq!(
        i.signals["Chosen"],
        vec![("serial".into(), "u".into()), ("app_id".into(), "s".into())]
    );
    assert_eq!(i.methods.len(), 2);
    assert_eq!(i.signals.len(), 3);
}
