// Tests that the committed introspection XML of hyperde-dbus (data/) describes
// exactly what the zbus definitions serve: the same methods with the same
// argument names, types and directions, the same signals and the same
// properties. zbus's introspection of each served object is produced without
// a bus (`Interface::introspect_to_writer`). The expected interface contents
// are the ones the crate documents; both sides are parsed with quick-xml.

use std::collections::BTreeMap;

use hyperde_dbus::compat::gnome_session::{GnomeSessionInhibitHandler, GnomeSessionInhibitServer};
use hyperde_dbus::compat::power_management::{
    PowerManagementInhibitHandler, PowerManagementInhibitServer,
};
use hyperde_dbus::compat::screensaver::{ScreenSaverHandler, ScreenSaverServer};
use hyperde_dbus::end_session_dialog::{EndSessionDialogHandler, EndSessionDialogServer};
use hyperde_dbus::inhibitor::InhibitorObject;
use hyperde_dbus::memory::{MemoryHandler, MemoryServer};
use hyperde_dbus::screen_shield::{ScreenShieldHandler, ScreenShieldServer};
use hyperde_dbus::session_manager::{SessionManagerHandler, SessionManagerServer};
use hyperde_dbus::zbus::fdo;
use hyperde_dbus::zbus::object_server::Interface;
use hyperde_dbus::zbus::zvariant::{OwnedObjectPath, OwnedValue};
use hyperde_dbus::{EndSessionAction, InhibitFlags, LogoutMode, xml};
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

impl SessionManagerHandler for Nothing {
    fn logout(&self, _: LogoutMode) -> fdo::Result<()> {
        Ok(())
    }
    fn shutdown(&self) -> fdo::Result<()> {
        Ok(())
    }
    fn reboot(&self) -> fdo::Result<()> {
        Ok(())
    }
    fn suspend(&self) -> fdo::Result<()> {
        Ok(())
    }
    fn can_shutdown(&self) -> fdo::Result<bool> {
        Ok(true)
    }
    fn can_reboot(&self) -> fdo::Result<bool> {
        Ok(true)
    }
    fn can_suspend(&self) -> fdo::Result<bool> {
        Ok(true)
    }
    fn inhibit(
        &self,
        _: Option<String>,
        _: String,
        _: String,
        _: InhibitFlags,
    ) -> fdo::Result<u32> {
        Ok(1)
    }
    fn uninhibit(&self, _: Option<String>, _: u32) -> fdo::Result<()> {
        Ok(())
    }
    fn is_inhibited(&self, _: InhibitFlags) -> fdo::Result<bool> {
        Ok(false)
    }
    fn inhibitors(&self) -> fdo::Result<Vec<OwnedObjectPath>> {
        Ok(Vec::new())
    }
    fn inhibited_actions(&self) -> u32 {
        0
    }
    fn running(&self) -> bool {
        true
    }
}

impl EndSessionDialogHandler for Nothing {
    fn open(&self, _: EndSessionAction, _: u32, _: Vec<OwnedObjectPath>) -> fdo::Result<()> {
        Ok(())
    }
    fn close(&self) -> fdo::Result<()> {
        Ok(())
    }
}

impl ScreenShieldHandler for Nothing {
    fn lock(&self) -> fdo::Result<()> {
        Ok(())
    }
    fn get_active(&self) -> fdo::Result<bool> {
        Ok(false)
    }
    fn set_active(&self, _: bool) -> fdo::Result<bool> {
        Ok(false)
    }
    fn get_active_time(&self) -> fdo::Result<u32> {
        Ok(0)
    }
}

impl ScreenSaverHandler for Nothing {
    fn inhibit(&self, _: Option<String>, _: String, _: String) -> fdo::Result<u32> {
        Ok(1)
    }
    fn uninhibit(&self, _: Option<String>, _: u32) -> fdo::Result<()> {
        Ok(())
    }
    fn lock(&self) -> fdo::Result<()> {
        Ok(())
    }
    fn get_active(&self) -> fdo::Result<bool> {
        Ok(false)
    }
    fn set_active(&self, _: bool) -> fdo::Result<bool> {
        Ok(false)
    }
    fn get_active_time(&self) -> fdo::Result<u32> {
        Ok(0)
    }
    fn get_session_idle_time(&self) -> fdo::Result<u32> {
        Ok(0)
    }
    fn simulate_user_activity(&self) -> fdo::Result<()> {
        Ok(())
    }
}

impl PowerManagementInhibitHandler for Nothing {
    fn inhibit(&self, _: Option<String>, _: String, _: String) -> fdo::Result<u32> {
        Ok(1)
    }
    fn uninhibit(&self, _: Option<String>, _: u32) -> fdo::Result<()> {
        Ok(())
    }
    fn has_inhibit(&self) -> fdo::Result<bool> {
        Ok(false)
    }
}

impl GnomeSessionInhibitHandler for Nothing {
    fn inhibit(
        &self,
        _: Option<String>,
        _: String,
        _: u32,
        _: String,
        _: InhibitFlags,
    ) -> fdo::Result<u32> {
        Ok(1)
    }
    fn uninhibit(&self, _: Option<String>, _: u32) -> fdo::Result<()> {
        Ok(())
    }
    fn is_inhibited(&self, _: InhibitFlags) -> fdo::Result<bool> {
        Ok(false)
    }
}

impl MemoryHandler for Nothing {
    fn config(&self) -> fdo::Result<std::collections::HashMap<String, OwnedValue>> {
        Ok(Default::default())
    }
    fn set_config(
        &self,
        _: Option<String>,
        _: std::collections::HashMap<String, OwnedValue>,
    ) -> fdo::Result<std::collections::HashMap<String, OwnedValue>> {
        Ok(Default::default())
    }
    fn stats(&self) -> fdo::Result<std::collections::HashMap<String, OwnedValue>> {
        Ok(Default::default())
    }
    fn protect_processes(&self, _: Option<String>, _: Vec<u32>) -> fdo::Result<()> {
        Ok(())
    }
    fn active(&self) -> bool {
        false
    }
}

#[test]
fn session_manager_xml() {
    check(
        "org.hyperde.SessionManager",
        xml::SESSION_MANAGER,
        &SessionManagerServer::new(Nothing),
    );
}

#[test]
fn inhibitor_xml() {
    check(
        "org.hyperde.SessionManager.Inhibitor",
        xml::INHIBITOR,
        &InhibitorObject::default(),
    );
}

#[test]
fn end_session_dialog_xml() {
    check(
        "org.hyperde.Shell.EndSessionDialog",
        xml::END_SESSION_DIALOG,
        &EndSessionDialogServer::new(Nothing),
    );
}

#[test]
fn screen_shield_xml() {
    check(
        "org.hyperde.Shell.ScreenShield",
        xml::SCREEN_SHIELD,
        &ScreenShieldServer::new(Nothing),
    );
}

#[test]
fn compat_screensaver_xml() {
    check(
        "org.freedesktop.ScreenSaver",
        xml::COMPAT_SCREENSAVER,
        &ScreenSaverServer::new(Nothing),
    );
}

#[test]
fn compat_power_management_xml() {
    check(
        "org.freedesktop.PowerManagement.Inhibit",
        xml::COMPAT_POWER_MANAGEMENT,
        &PowerManagementInhibitServer::new(Nothing),
    );
}

#[test]
fn compat_gnome_session_xml() {
    check(
        "org.gnome.SessionManager",
        xml::COMPAT_GNOME_SESSION,
        &GnomeSessionInhibitServer::new(Nothing),
    );
}

#[test]
fn memory_xml() {
    check(
        "org.hyperde.Memory1",
        xml::MEMORY,
        &MemoryServer::new(Nothing),
    );
}

// DelegateCgroup is an additive method of contract 1.5: the XML names it, with
// one out argument, and a handler that does not override it answers
// NotSupported (MemoryHandler's default body).
#[test]
fn memory_delegate_cgroup_is_declared_and_defaults_to_not_supported() {
    let interfaces = parse(xml::MEMORY);
    let method = &interfaces["org.hyperde.Memory1"].methods["DelegateCgroup"];
    assert_eq!(
        method,
        &[("result".to_owned(), "a{sv}".to_owned(), "out".to_owned())]
    );
    assert!(matches!(
        MemoryHandler::delegate_cgroup(&Nothing, Some(":1.7".into())),
        Err(fdo::Error::NotSupported(_))
    ));
}

#[test]
fn every_file_is_listed() {
    let names: Vec<&str> = xml::ALL.iter().map(|(n, _)| *n).collect();
    // 8 plus org.hyperde.Apps, org.hyperde.AppState and
    // org.hyperde.Shell.MemoryDialog (their checks: tests/apps_introspection.rs).
    assert_eq!(names.len(), 11);
    for (name, text) in xml::ALL {
        assert!(parse(text).contains_key(*name), "{name}");
    }
}

#[test]
fn values() {
    assert_eq!(InhibitFlags::ALL.0, 15);
    assert!(InhibitFlags(9).contains(InhibitFlags::IDLE));
    assert!(InhibitFlags(9).intersects(InhibitFlags::LOGOUT));
    assert!(!InhibitFlags(9).intersects(InhibitFlags::SUSPEND));
    assert_eq!(LogoutMode::from_u32(2), Some(LogoutMode::Force));
    assert_eq!(LogoutMode::from_u32(3), None);
    assert_eq!(
        EndSessionAction::from_u32(3),
        Some(EndSessionAction::Suspend)
    );
    assert_eq!(
        hyperde_dbus::inhibitor_path(7),
        "/org/hyperde/SessionManager/Inhibitor7"
    );
}

#[test]
fn parser_sees_arguments() {
    let served = parse(&served(&SessionManagerServer::new(Nothing)));
    let i = &served["org.hyperde.SessionManager"];
    assert_eq!(
        i.methods["Inhibit"],
        vec![
            ("app_id".into(), "s".into(), "in".into()),
            ("reason".into(), "s".into(), "in".into()),
            ("flags".into(), "u".into(), "in".into()),
            ("cookie".into(), "u".into(), "out".into()),
        ]
    );
    assert_eq!(
        i.signals["InhibitorAdded"],
        vec![("inhibitor".into(), "o".into())]
    );
    assert_eq!(
        i.properties["InhibitedActions"],
        ("u".into(), "read".into())
    );
    assert_eq!(i.methods.len(), 11);
}
