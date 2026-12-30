// Round trips of hyperde-dbus over a private message bus: a dbus-daemon this
// test starts itself (configuration and socket under CARGO_TARGET_TMPDIR) and
// stops by its PID. The user's session bus is never contacted. Expected
// behaviour comes from the crate documentation: the end-session flow
// (Open, then a confirmation signal), the caller's unique name reaching
// Inhibit, the InhibitedActions property, and the compatibility interfaces.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hyperde_dbus::compat::screensaver::{
    self, ScreenSaverHandler, ScreenSaverProxyBlocking, ScreenSaverServer,
};
use hyperde_dbus::end_session_dialog::{
    self, DialogSignal, EndSessionDialogHandler, EndSessionDialogProxyBlocking,
    EndSessionDialogServer,
};
use hyperde_dbus::session_manager::{
    SessionManagerHandler, SessionManagerProxyBlocking, SessionManagerServer,
};
use hyperde_dbus::zbus::blocking::{Connection, connection};
use hyperde_dbus::zbus::fdo;
use hyperde_dbus::zbus::zvariant::OwnedObjectPath;
use hyperde_dbus::{
    END_SESSION_DIALOG_PATH, EndSessionAction, InhibitFlags, LogoutMode, SESSION_MANAGER_BUS_NAME,
    SESSION_MANAGER_PATH, SHELL_BUS_NAME, inhibitor,
};

/// A private dbus-daemon, stopped (by its PID) on drop.
struct Bus {
    child: Child,
    address: String,
    dir: PathBuf,
}

impl Bus {
    fn start(tag: &str) -> Option<Bus> {
        let daemon = ["/usr/bin/dbus-daemon", "/bin/dbus-daemon"]
            .into_iter()
            .map(Path::new)
            .find(|p| p.is_file())?;
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("hyperde-dbus-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("bus.conf");
        std::fs::write(
            &config,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
                dir.join("bus").display()
            ),
        )
        .unwrap();
        let mut child = Command::new(daemon)
            .arg(format!("--config-file={}", config.display()))
            .arg("--nofork")
            .arg("--print-address=1")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        Some(Bus {
            child,
            address: line.trim().to_owned(),
            dir,
        })
    }

    fn connect(&self) -> connection::Builder<'static> {
        connection::Builder::address(self.address.as_str()).unwrap()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What the dialog was opened with.
type Opened = (EndSessionAction, u32, Vec<OwnedObjectPath>);

/// Who inhibited what.
type Caller = (Option<String>, String, InhibitFlags);

#[derive(Clone, Default)]
struct Dialog {
    opened: Arc<Mutex<Vec<Opened>>>,
}

impl EndSessionDialogHandler for Dialog {
    fn open(
        &self,
        action: EndSessionAction,
        seconds: u32,
        inhibitors: Vec<OwnedObjectPath>,
    ) -> fdo::Result<()> {
        self.opened
            .lock()
            .unwrap()
            .push((action, seconds, inhibitors));
        Ok(())
    }
    fn close(&self) -> fdo::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Default)]
struct Manager {
    callers: Arc<Mutex<Vec<Caller>>>,
    logouts: Arc<Mutex<Vec<LogoutMode>>>,
}

impl SessionManagerHandler for Manager {
    fn logout(&self, mode: LogoutMode) -> fdo::Result<()> {
        self.logouts.lock().unwrap().push(mode);
        Ok(())
    }
    fn shutdown(&self) -> fdo::Result<()> {
        Ok(())
    }
    fn reboot(&self) -> fdo::Result<()> {
        Ok(())
    }
    fn suspend(&self) -> fdo::Result<()> {
        Err(fdo::Error::NotSupported("no suspend here".into()))
    }
    fn can_shutdown(&self) -> fdo::Result<bool> {
        Ok(true)
    }
    fn can_reboot(&self) -> fdo::Result<bool> {
        Ok(true)
    }
    fn can_suspend(&self) -> fdo::Result<bool> {
        Ok(false)
    }
    fn inhibit(
        &self,
        caller: Option<String>,
        app_id: String,
        _reason: String,
        flags: InhibitFlags,
    ) -> fdo::Result<u32> {
        let mut callers = self.callers.lock().unwrap();
        callers.push((caller, app_id, flags));
        Ok(callers.len() as u32)
    }
    fn uninhibit(&self, _caller: Option<String>, _cookie: u32) -> fdo::Result<()> {
        Ok(())
    }
    fn is_inhibited(&self, flags: InhibitFlags) -> fdo::Result<bool> {
        Ok(self.inhibited_actions() & flags.0 != 0)
    }
    fn inhibitors(&self) -> fdo::Result<Vec<OwnedObjectPath>> {
        Ok((1..=self.callers.lock().unwrap().len() as u32)
            .map(inhibitor::path)
            .collect())
    }
    fn inhibited_actions(&self) -> u32 {
        self.callers
            .lock()
            .unwrap()
            .iter()
            .fold(0, |acc, (_, _, f)| acc | f.0)
    }
    fn running(&self) -> bool {
        true
    }
}

#[derive(Clone, Default)]
struct Saver {
    inhibits: Arc<Mutex<Vec<String>>>,
}

impl ScreenSaverHandler for Saver {
    fn inhibit(&self, _caller: Option<String>, app: String, _reason: String) -> fdo::Result<u32> {
        self.inhibits.lock().unwrap().push(app);
        Ok(42)
    }
    fn uninhibit(&self, _caller: Option<String>, cookie: u32) -> fdo::Result<()> {
        if cookie == 42 {
            Ok(())
        } else {
            Err(fdo::Error::InvalidArgs("unknown cookie".into()))
        }
    }
    fn lock(&self) -> fdo::Result<()> {
        Ok(())
    }
    fn get_active(&self) -> fdo::Result<bool> {
        Ok(false)
    }
    fn set_active(&self, _: bool) -> fdo::Result<bool> {
        Ok(true)
    }
    fn get_active_time(&self) -> fdo::Result<u32> {
        Ok(0)
    }
    fn get_session_idle_time(&self) -> fdo::Result<u32> {
        Ok(5)
    }
    fn simulate_user_activity(&self) -> fdo::Result<()> {
        Ok(())
    }
}

#[test]
fn end_session_flow_and_inhibitors() {
    let Some(bus) = Bus::start("flow") else {
        println!("skipped: dbus-daemon not installed");
        return;
    };

    // The shell serves its dialog; HyperDE serves the session manager and
    // the ScreenSaver compatibility interface.
    let dialog = Dialog::default();
    let shell: Connection = bus
        .connect()
        .serve_at(
            END_SESSION_DIALOG_PATH,
            EndSessionDialogServer::new(dialog.clone()),
        )
        .unwrap()
        .name(SHELL_BUS_NAME)
        .unwrap()
        .build()
        .unwrap();

    let manager = Manager::default();
    let saver = Saver::default();
    let hyperde: Connection = bus
        .connect()
        .serve_at(
            SESSION_MANAGER_PATH,
            SessionManagerServer::new(manager.clone()),
        )
        .unwrap()
        .serve_at(screensaver::PATH, ScreenSaverServer::new(saver.clone()))
        .unwrap()
        .serve_at(
            screensaver::LEGACY_PATH,
            ScreenSaverServer::new(saver.clone()),
        )
        .unwrap()
        .name(SESSION_MANAGER_BUS_NAME)
        .unwrap()
        .name(screensaver::BUS_NAME)
        .unwrap()
        .build()
        .unwrap();

    // HyperDE opens the dialog and waits for the confirmation.
    let proxy = EndSessionDialogProxyBlocking::new(&hyperde).unwrap();
    let mut confirmations = proxy.receive_confirmed_shutdown().unwrap();
    let inhibitors = vec![inhibitor::path(3)];
    proxy
        .open(EndSessionAction::Shutdown as u32, 60, &inhibitors)
        .unwrap();
    assert_eq!(
        dialog.opened.lock().unwrap().clone(),
        vec![(EndSessionAction::Shutdown, 60, inhibitors)]
    );
    assert!(
        proxy.open(9, 0, &[]).is_err(),
        "unknown actions are refused"
    );

    let (tx, rx) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let got = confirmations.next().is_some();
        let _ = tx.send(got);
    });
    end_session_dialog::emit(&shell, DialogSignal::ConfirmedShutdown).unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(true));
    waiter.join().unwrap();

    // The shell inhibits idle through HyperDE; the caller's unique name
    // reaches the handler.
    let sm = SessionManagerProxyBlocking::new(&shell).unwrap();
    let cookie = sm
        .inhibit("hyper-shell", "presenting", InhibitFlags::IDLE.0)
        .unwrap();
    assert_eq!(cookie, 1);
    let shell_name = shell.unique_name().unwrap().to_string();
    assert_eq!(
        manager.callers.lock().unwrap()[0],
        (
            Some(shell_name),
            "hyper-shell".to_owned(),
            InhibitFlags::IDLE
        )
    );
    assert_eq!(sm.inhibited_actions().unwrap(), InhibitFlags::IDLE.0);
    assert!(sm.is_inhibited(InhibitFlags::IDLE.0).unwrap());
    assert!(!sm.is_inhibited(InhibitFlags::LOGOUT.0).unwrap());
    assert_eq!(sm.get_inhibitors().unwrap(), vec![inhibitor::path(1)]);
    sm.logout(LogoutMode::NoConfirmation as u32).unwrap();
    assert_eq!(
        manager.logouts.lock().unwrap().clone(),
        vec![LogoutMode::NoConfirmation]
    );
    assert!(sm.logout(7).is_err(), "unknown logout modes are refused");
    assert!(sm.suspend().is_err());
    assert!(!sm.can_suspend().unwrap());

    // An application inhibits through org.freedesktop.ScreenSaver at both
    // paths.
    let app: Connection = bus.connect().build().unwrap();
    let ss = ScreenSaverProxyBlocking::new(&app).unwrap();
    assert_eq!(ss.inhibit("mpv", "playing").unwrap(), 42);
    ss.un_inhibit(42).unwrap();
    assert!(ss.un_inhibit(1).is_err());
    let legacy = ScreenSaverProxyBlocking::builder(&app)
        .path(screensaver::LEGACY_PATH)
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(legacy.get_session_idle_time().unwrap(), 5);
    assert_eq!(
        saver.inhibits.lock().unwrap().clone(),
        vec!["mpv".to_owned()]
    );
}

/// A shell's screen shield that measures idle time.
#[derive(Clone, Default)]
struct Shield {
    activity: Arc<Mutex<u32>>,
}

impl hyperde_dbus::screen_shield::ScreenShieldHandler for Shield {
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
        // Idle for 90 s until activity is simulated.
        Ok(if *self.activity.lock().unwrap() == 0 {
            90
        } else {
            0
        })
    }
    fn simulate_user_activity(&self) -> fdo::Result<()> {
        *self.activity.lock().unwrap() += 1;
        Ok(())
    }
}

/// A shell's screen shield built against the first revision: only the four
/// methods without default bodies.
struct OldShield;

impl hyperde_dbus::screen_shield::ScreenShieldHandler for OldShield {
    fn lock(&self) -> fdo::Result<()> {
        Ok(())
    }
    fn get_active(&self) -> fdo::Result<bool> {
        Ok(true)
    }
    fn set_active(&self, _: bool) -> fdo::Result<bool> {
        Ok(true)
    }
    fn get_active_time(&self) -> fdo::Result<u32> {
        Ok(7)
    }
}

#[test]
fn screen_shield_relays_the_idle_time() {
    use hyperde_dbus::screen_shield::{ScreenShieldProxyBlocking, ScreenShieldServer};

    let Some(bus) = Bus::start("shield") else {
        println!("skipped: dbus-daemon not installed");
        return;
    };

    // org.freedesktop.ScreenSaver's GetSessionIdleTime and
    // SimulateUserActivity are HyperDE's to answer (compat::screensaver),
    // from the shell's idle policy: the screen shield carries them.
    let shield = Shield::default();
    let _shell: Connection = bus
        .connect()
        .serve_at(
            hyperde_dbus::SCREEN_SHIELD_PATH,
            ScreenShieldServer::new(shield.clone()),
        )
        .unwrap()
        .name(SHELL_BUS_NAME)
        .unwrap()
        .build()
        .unwrap();
    let hyperde: Connection = bus.connect().build().unwrap();
    let proxy = ScreenShieldProxyBlocking::new(&hyperde).unwrap();
    assert_eq!(proxy.get_session_idle_time().unwrap(), 90);
    proxy.simulate_user_activity().unwrap();
    assert_eq!(*shield.activity.lock().unwrap(), 1);
    assert_eq!(proxy.get_session_idle_time().unwrap(), 0);
    assert!(!proxy.get_active().unwrap());

    // A handler without the two methods answers NotSupported for them and
    // everything else as before.
    let old: Connection = bus
        .connect()
        .serve_at(
            hyperde_dbus::SCREEN_SHIELD_PATH,
            ScreenShieldServer::new(OldShield),
        )
        .unwrap()
        .build()
        .unwrap();
    let old_name = old.unique_name().unwrap().to_string();
    let old_proxy = ScreenShieldProxyBlocking::builder(&hyperde)
        .destination(old_name)
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(old_proxy.get_active_time().unwrap(), 7);
    match old_proxy.get_session_idle_time() {
        Err(hyperde_dbus::zbus::Error::MethodError(name, _, _)) => {
            assert_eq!(name.as_str(), "org.freedesktop.DBus.Error.NotSupported")
        }
        other => panic!("expected NotSupported, got {other:?}"),
    }
    assert!(old_proxy.simulate_user_activity().is_err());
}

#[test]
fn running_changes_reach_the_shell() {
    let Some(bus) = Bus::start("running") else {
        println!("skipped: dbus-daemon not installed");
        return;
    };

    let hyperde: Connection = bus
        .connect()
        .serve_at(
            SESSION_MANAGER_PATH,
            SessionManagerServer::new(Manager::default()),
        )
        .unwrap()
        .name(SESSION_MANAGER_BUS_NAME)
        .unwrap()
        .build()
        .unwrap();

    // The shell watches the Running property; HyperDE announces a change
    // with the blocking helper.
    let shell: Connection = bus.connect().build().unwrap();
    let sm = SessionManagerProxyBlocking::new(&shell).unwrap();
    assert!(sm.running().unwrap());
    let mut changes = sm.receive_running_changed();
    let (tx, rx) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        // The stream starts with the current value (true); the change
        // follows.
        let value = changes.find_map(|c| c.get().ok().filter(|running| !running));
        let _ = tx.send(value);
    });
    hyperde_dbus::session_manager::emit_running_changed(&hyperde, false).unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(Some(false)));
    waiter.join().unwrap();
}
