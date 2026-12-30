// HyperWM's tests of the socket2 events. The
// events are emitted by the compositor's own call sites (windows, workspaces,
// monitors, layers, the focus state, the dispatchers); these tests run those
// sites on the in-process compositor of the input manager's tests
// (tests/input_support) with a client connected to a real `.socket2.sock` in a
// private instance directory, and compare the lines the client reads with the
// formats of docs/PICTURE.md section 4.12 and the emitters. The expected
// strings come from those formats and the fixture's known values (the workspace
// "1" on the monitor TEST-1, windows at known addresses), never from running
// the code under test.
//
// Owner (fleet Picture and tools): unit ipc.

mod input_support;
mod lua_env;

use std::cell::RefCell;
use std::io::{ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use hypertk_evdev::*;
use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendOptions, BackendRequestMode, BackendType,
};
use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_NONE, BufferBase, BufferType, IBuffer, buffer_base_destructor,
};
use hyperwm_backend::output::output::IOutput;
use hyperwm_compositor::compositor::G_COMPOSITOR;
use hyperwm_compositor::config::config_manager::{IConfigManager, set_mgr};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::dispatchers::builtins::register_builtins;
use hyperwm_compositor::config::dispatchers::registry::registry;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::ipc::s2::s2::{Event, Socket2, sock};
use hyperwm_compositor::managers::input::input_manager::{ClickBehaviorMode, G_INPUT_MANAGER};
use hyperwm_compositor::protocols::foreign_toplevel_wlr::{
    ForeignToplevelWlrProtocol, PROTO_FOREIGN_TOPLEVEL_WLR,
};
use hyperwm_compositor::protocols::xdg_bell::{PROTO_XDG_BELL, XdgSystemBellProtocol};
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_protocols::wlr_foreign_toplevel_management_unstable_v1::ZWLR_FOREIGN_TOPLEVEL_MANAGER_V1_INTERFACE as SERVER_WLR_MANAGER;
use hyperwm_protocols::xdg_system_bell_v1::XDG_SYSTEM_BELL_V1_INTERFACE as SERVER_BELL;
use hyperwm_test_client::Proxy;
use hyperwm_test_client::client::wlr_foreign_toplevel_management_unstable_v1::{
    CcZwlrForeignToplevelHandleV1, CcZwlrForeignToplevelManagerV1,
    ZWLR_FOREIGN_TOPLEVEL_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::xdg_system_bell_v1::{
    CcXdgSystemBellV1, XDG_SYSTEM_BELL_V1_INTERFACE,
};
use hyperwm_test_client::harness::TestClient;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{
    Object, Sp, Up, Wp, make_shared, make_shared_cyclic, make_unique_cyclic,
};
use hyperwm_utils::upcast;
use input_support::*;

/// The compositor of the input tests with socket2 bound in a private instance
/// directory, and a client connected to it.
struct Events {
    f: Fixture,
    client: UnixStream,
    data: Vec<u8>,
    seen: usize,
    _dir: PathBuf,
}

impl Events {
    fn new(name: &str) -> Events {
        Events::with_options(name, &[])
    }

    fn with_options(name: &str, overrides: &[(&'static str, ConfigData)]) -> Events {
        let f = Fixture::new(&format!("ipc-events-{name}"), overrides);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ipc-events-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("instance directory");
        G_COMPOSITOR
            .pin()
            .instance_path
            .set(dir.to_str().expect("utf-8 path").to_string());
        sock().set(Socket2::create());

        let client = UnixStream::connect(dir.join(".socket2.sock")).expect("connect");
        client.set_nonblocking(true).expect("nonblocking");
        let mut events = Events {
            f,
            client,
            data: Vec::new(),
            seen: 0,
            _dir: dir,
        };
        events.pump();
        register_builtins(&registry());
        events
    }

    fn pump(&mut self) {
        for _ in 0..3 {
            self.f
                .display
                .get_event_loop()
                .dispatch(2)
                .expect("dispatch");
        }
        let mut buffer = [0u8; 65536];
        loop {
            match self.client.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => self.data.extend_from_slice(&buffer[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => panic!("read: {e}"),
            }
        }
    }

    /// The lines posted since the last call (without the newline).
    fn lines(&mut self) -> Vec<String> {
        self.pump();
        let text = String::from_utf8_lossy(&self.data).into_owned();
        let all: Vec<String> = text.lines().map(str::to_string).collect();
        let new = all[self.seen..].to_vec();
        self.seen = all.len();
        new
    }

    /// Runs the dispatcher `name` with `arg`.
    fn dispatch(&self, name: &str, arg: &str) -> hyperwm_compositor::shared_defs::DispatchResult {
        registry().dispatch(name, arg)
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        sock().reset();
        // the protocols some tests add after the fixture's own
        PROTO_XDG_BELL.reset();
        PROTO_FOREIGN_TOPLEVEL_WLR.reset();
    }
}

/// Asserts that `expected` are in `lines` in this order (other lines may lie between them).
#[track_caller]
fn assert_in_order(lines: &[String], expected: &[String]) {
    let mut from = 0;
    for want in expected {
        match lines[from..].iter().position(|l| l == want) {
            Some(i) => from += i + 1,
            None => panic!("{want:?} not found (in order) in {lines:#?}"),
        }
    }
}

#[track_caller]
fn assert_has_prefix(lines: &[String], prefix: &str) -> String {
    lines
        .iter()
        .find(|l| l.starts_with(prefix))
        .unwrap_or_else(|| panic!("no line starting with {prefix:?} in {lines:#?}"))
        .clone()
}

fn mapped(e: &mut Events, app_id: &str, at: f64) -> (WindowSp, Surf) {
    let (w, s) = e.f.window(app_id, CBox::new(at, 0.0, 300.0, 200.0));
    let _ = e.lines();
    (w, s)
}

// ---------------------------------------------------------------------------
// windows
// ---------------------------------------------------------------------------

#[test]
fn mapping_a_window_posts_openwindow_before_the_focus_events() {
    let mut e = Events::new("openwindow");
    let (w, _s) = e.f.window("kitty", CBox::new(0.0, 0.0, 300.0, 200.0));
    let lines = e.lines();
    let addr = format!("{:x}", w.addr());

    // `openwindow>>ADDRESS,WORKSPACE,CLASS,TITLE`, posted before the layout may focus the window
    assert_in_order(
        &lines,
        &[
            format!("openwindow>>{addr},1,kitty,kitty"),
            "activewindow>>kitty,kitty".to_string(),
            format!("activewindowv2>>{addr}"),
        ],
    );
}

#[test]
fn a_title_change_posts_windowtitle_and_the_active_window_events() {
    let mut e = Events::new("windowtitle");
    let (w, _s) = mapped(&mut e, "kitty", 0.0);
    let addr = format!("{:x}", w.addr());

    // the backend reports a new title
    let backend = desktop_state_support::backend_of(&w);
    backend.metadata.borrow_mut().title = "new title".to_string();
    let metadata = backend.metadata.borrow().clone();
    backend.base.events.metadata_changed.emit(metadata);

    let lines = e.lines();
    assert_in_order(
        &lines,
        &[
            format!("windowtitle>>{addr}"),
            format!("windowtitlev2>>{addr},new title"),
            "activewindow>>kitty,new title".to_string(),
            format!("activewindowv2>>{addr}"),
        ],
    );
}

#[test]
fn unmapping_the_focused_window_posts_closewindow_and_clears_the_focus() {
    let mut e = Events::new("closewindow");
    let (w, _s) = mapped(&mut e, "kitty", 0.0);
    let addr = format!("{:x}", w.addr());

    // the focus goes away: `activewindow>>,` and an empty `activewindowv2>>`
    desktop_state_support::backend_of(&w)
        .base
        .events
        .unmap
        .emit(());
    let lines = e.lines();
    assert_in_order(
        &lines,
        &[
            format!("closewindow>>{addr}"),
            "activewindow>>,".to_string(),
            "activewindowv2>>".to_string(),
        ],
    );
}

#[test]
fn urgent_posts_the_address_of_a_window_that_is_not_focused() {
    let mut e = Events::new("urgent");
    let (unfocused, _sa) = mapped(&mut e, "one", 0.0);
    let (_focused, _sb) = mapped(&mut e, "two", 300.0);
    // the event is posted only for a window that is not the focused one
    unfocused.mark_urgent();
    assert_in_order(&e.lines(), &[format!("urgent>>{:x}", unfocused.addr())]);

    _focused.mark_urgent();
    assert!(e.lines().is_empty(), "the focused window is never urgent");
}

// ---------------------------------------------------------------------------
// workspaces and monitors
// ---------------------------------------------------------------------------

#[test]
fn switching_to_a_new_workspace_posts_its_creation_and_the_change() {
    let mut e = Events::new("workspace");
    let _ = e.lines();
    let r = e.dispatch("workspace", "2");
    assert!(r.success, "{}", r.error);
    let lines = e.lines();
    // the workspace is created, then the monitor switches to it
    assert_in_order(
        &lines,
        &[
            "createworkspace>>2".to_string(),
            "createworkspacev2>>2,2".to_string(),
            "workspace>>2".to_string(),
            "workspacev2>>2,2".to_string(),
        ],
    );
}

#[test]
fn renaming_a_workspace_posts_its_address_and_name() {
    let mut e = Events::new("renameworkspace");
    let _ = e.dispatch("workspace", "2");
    let _ = e.lines();
    let r = e.dispatch("renameworkspace", "2 two");
    assert!(r.success, "{}", r.error);
    // no v2 form
    assert_in_order(&e.lines(), &["renameworkspace>>2,two".to_string()]);
}

#[test]
fn changing_a_workspace_id_posts_the_old_and_the_new_id() {
    let mut e = Events::new("changeworkspaceid");
    let _ = e.dispatch("workspace", "2");
    let _ = e.lines();
    let r = e.dispatch("changeworkspaceid", "2 5");
    assert!(r.success, "{}", r.error);
    // the old and the new id
    assert_in_order(&e.lines(), &["changeworkspaceid>>2,5".to_string()]);
}

#[test]
fn a_special_workspace_shown_and_hidden_posts_activespecial() {
    let mut e = Events::new("special");
    let _ = e.lines();
    let r = e.dispatch("togglespecialworkspace", "scratch");
    assert!(r.success, "{}", r.error);
    let shown = e.lines();
    // `activespecial>>WS,MONITOR` and `activespecialv2>>WS,WSNAME,MONITOR`
    assert_has_prefix(&shown, "createworkspace>>special:scratch");
    assert_in_order(
        &shown,
        &["activespecial>>special:scratch,TEST-1".to_string()],
    );
    assert_has_prefix(&shown, "activespecialv2>>special:scratch,");

    let r = e.dispatch("togglespecialworkspace", "scratch");
    assert!(r.success, "{}", r.error);
    // hiding: an empty workspace
    assert_in_order(
        &e.lines(),
        &[
            "activespecial>>,TEST-1".to_string(),
            "activespecialv2>>,,TEST-1".to_string(),
        ],
    );
}

#[test]
fn moving_a_workspace_to_another_monitor_posts_moveworkspace() {
    let mut e = Events::new("moveworkspace");
    let second = add_monitor(
        "TEST-2",
        1,
        Vector2D::new(1920.0, 0.0),
        &e.f.devices.backend,
    );
    let _ = (&second, e.lines());
    let r = e.dispatch("movecurrentworkspacetomonitor", "TEST-2");
    assert!(r.success, "{}", r.error);
    let lines = e.lines();
    // (the v2 form carries the workspace's display name)
    assert_in_order(&lines, &["moveworkspace>>1,TEST-2".to_string()]);
    assert_in_order(&lines, &["moveworkspacev2>>1,1,TEST-2".to_string()]);
}

#[test]
fn focusing_another_monitor_posts_focusedmon() {
    let mut e = Events::new("focusedmon");
    let second = add_monitor(
        "TEST-2",
        1,
        Vector2D::new(1920.0, 0.0),
        &e.f.devices.backend,
    );
    let ws = hyperwm_compositor::state::workspace::state::state().create_numbered(
        hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId::new(2),
        second.clone(),
        String::new(),
        true,
    );
    ws.set_visible(true);
    second.active_workspace.set(ws);
    let _ = e.lines();
    let r = e.dispatch("focusmonitor", "TEST-2");
    assert!(r.success, "{}", r.error);
    let lines = e.lines();
    // `MONITOR,WORKSPACE` with `?` for a monitor without one in v1 and nothing in v2
    let v1 = assert_has_prefix(&lines, "focusedmon>>TEST-2,");
    assert!(
        v1 == "focusedmon>>TEST-2,?" || v1.len() > "focusedmon>>TEST-2,".len(),
        "{v1}"
    );
    assert_has_prefix(&lines, "focusedmonv2>>TEST-2,");
}

// ---------------------------------------------------------------------------
// layers
// ---------------------------------------------------------------------------

#[test]
fn a_layer_surface_posts_openlayer_and_closelayer() {
    let mut e = Events::new("layers");
    let _ = e.lines();
    let layer = e.f.layer(2, (400, 30), 0, 0);
    // the namespace the client gave
    assert_in_order(&e.lines(), &["openlayer>>input-test".to_string()]);
    drop(layer);
    e.f.roundtrip();
    assert_in_order(&e.lines(), &["closelayer>>input-test".to_string()]);
}

// ---------------------------------------------------------------------------
// the dispatchers' events
// ---------------------------------------------------------------------------

#[test]
fn the_event_dispatcher_posts_custom() {
    let mut e = Events::new("custom");
    let _ = e.lines();
    assert!(e.dispatch("event", "hello, world").success);
    // the data verbatim
    assert_in_order(&e.lines(), &["custom>>hello, world".to_string()]);
}

#[test]
fn entering_and_leaving_a_submap_posts_submap() {
    use hyperwm_compositor::keybinds::bind::{Bind, BindMetadata, BindResult, ExtraBindArgs};
    let mut e = Events::new("submap");
    // a submap exists once a bind is registered in it
    let bind = Bind::make(
        vec!["K".to_string()],
        0,
        Some(std::rc::Rc::new(|| BindResult {
            pass_event: false,
            success: true,
            error: String::new(),
            follow_up: Default::default(),
        })),
        ExtraBindArgs {
            metadata: BindMetadata {
                submap: "resize".to_string(),
                ..BindMetadata::default()
            },
            ..ExtraBindArgs::default()
        },
    )
    .expect("a valid bind");
    hyperwm_compositor::keybinds::manager::mgr()
        .pin()
        .add_bind(bind);
    let _ = e.lines();
    let r = e.dispatch("submap", "resize");
    assert!(r.success, "{}", r.error);
    assert_in_order(&e.lines(), &["submap>>resize".to_string()]);
    assert!(e.dispatch("submap", "reset").success);
    // a reset is an empty name
    assert_in_order(&e.lines(), &["submap>>".to_string()]);
}

#[test]
fn locking_the_groups_posts_lockgroups() {
    let mut e = Events::new("lockgroups");
    let _ = e.lines();
    assert!(e.dispatch("lockgroups", "lock").success);
    assert_in_order(&e.lines(), &["lockgroups>>1".to_string()]);
    assert!(e.dispatch("lockgroups", "unlock").success);
    assert_in_order(&e.lines(), &["lockgroups>>0".to_string()]);
}

#[test]
fn toggling_a_group_posts_togglegroup_with_the_first_window() {
    let mut e = Events::new("togglegroup");
    let (w, _s) = mapped(&mut e, "kitty", 0.0);
    let addr = format!("{:x}", w.addr());
    assert!(e.dispatch("togglegroup", "").success);
    // `1,ADDRESS` for a group formed
    assert_in_order(&e.lines(), &[format!("togglegroup>>1,{addr}")]);
    assert!(e.dispatch("togglegroup", "").success);
    // `0,ADDRESS` for a group destroyed
    assert_in_order(&e.lines(), &[format!("togglegroup>>0,{addr}")]);
}

#[test]
fn toggling_floating_posts_changefloatingmode() {
    let mut e = Events::new("floating");
    let (w, _s) = mapped(&mut e, "kitty", 0.0);
    let addr = format!("{:x}", w.addr());
    assert!(e.dispatch("togglefloating", "").success);
    // `ADDRESS,1` once the window floats
    let lines = e.lines();
    assert_has_prefix(&lines, &format!("changefloatingmode>>{addr},"));
}

#[test]
fn fullscreen_posts_its_new_state() {
    let mut e = Events::new("fullscreen");
    let (_w, _s) = mapped(&mut e, "kitty", 0.0);
    assert!(e.dispatch("fullscreen", "0").success);
    // `1` when the internal mode is not none
    assert_in_order(&e.lines(), &["fullscreen>>1".to_string()]);
    assert!(e.dispatch("fullscreen", "0").success);
    assert_in_order(&e.lines(), &["fullscreen>>0".to_string()]);
}

#[test]
fn pinning_a_floating_window_posts_pin() {
    let mut e = Events::new("pin");
    let (w, _s) = mapped(&mut e, "kitty", 0.0);
    let addr = format!("{:x}", w.addr());
    assert!(e.dispatch("togglefloating", "").success);
    let _ = e.lines();
    assert!(e.dispatch("pin", "").success);
    // `ADDRESS,1` pinned
    assert_in_order(&e.lines(), &[format!("pin>>{addr},1")]);
}

#[test]
fn a_monitor_that_goes_posts_monitorremoved() {
    let mut e = Events::new("monitorremoved");
    let _ = e.lines();
    // `NAME`, and `ID,NAME,DESCRIPTION`
    e.f.monitor.on_disconnect(false);
    let lines = e.lines();
    assert_in_order(&lines, &["monitorremoved>>TEST-1".to_string()]);
    assert_has_prefix(&lines, "monitorremovedv2>>0,TEST-1,");
}

// ---------------------------------------------------------------------------
// HyperWM's own events and the events no emitter exists for yet
// ---------------------------------------------------------------------------

#[test]
fn hyperwms_events_are_formatted_as_documented() {
    use hyperwm_compositor::home::background::background_window_event_data;
    use hyperwm_compositor::managers::input::touch::{
        bottom_swipe_begin_data, bottom_swipe_end_data, bottom_swipe_move_data,
    };

    // docs/PICTURE.md section 4.10: `backgroundwindow>>ADDRESS,ENTERED,PID,FREEZABLE,APPID`
    assert_eq!(
        background_window_event_data(0x55e1a0, true, 4242, false, "org.example.App"),
        "55e1a0,1,4242,0,org.example.App"
    );
    assert_eq!(
        background_window_event_data(0x55e1a0, false, 4242, true, "org.example.App"),
        "55e1a0,0,4242,1,org.example.App"
    );
    // docs/DESKTOP.md: `bottomswipe>>begin,MONITOR,TIME,X,Y` (position with `{:.0}`), `move,TIME,DX,DY` and `end,TIME,DX,DY` or `cancel`
    assert_eq!(
        bottom_swipe_begin_data("TEST-1", 1234, Vector2D::new(100.4, 1079.6)),
        "begin,TEST-1,1234,100,1080"
    );
    assert_eq!(
        bottom_swipe_move_data(1250, Vector2D::new(1.26, -30.04)),
        "move,1250,1.3,-30.0"
    );
    assert!(
        bottom_swipe_end_data(1300, Vector2D::new(0.0, -200.0), false).starts_with("end,1300,")
    );
    assert!(bottom_swipe_end_data(1300, Vector2D::new(0.0, -200.0), true).starts_with("cancel"));
}

#[test]
fn the_background_events_travel_through_socket2() {
    let mut e = Events::new("background");
    let _ = e.lines();
    // `backgroundwindow` and `backgroundthaw` are posted by home/background.rs as other lines are
    sock().pin().post_event(Event {
        event: "backgroundwindow".to_string(),
        data: hyperwm_compositor::home::background::background_window_event_data(
            0xabc, true, 99, true, "app",
        ),
    });
    sock().pin().post_event(Event {
        event: "backgroundthaw".to_string(),
        data: "99".to_string(),
    });
    assert_eq!(
        e.lines(),
        ["backgroundwindow>>abc,1,99,1,app", "backgroundthaw>>99"]
    );
}

// ---------------------------------------------------------------------------
// monitors added
// ---------------------------------------------------------------------------

/// A buffer without storage: the headless backend never touches buffer contents.
struct NullBuffer {
    base: BufferBase,
}

impl Object for NullBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(NullBuffer: dyn IBuffer);

impl IBuffer for NullBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }
    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_NONE
    }
    fn type_(&self) -> BufferType {
        BufferType::Misc
    }
    fn update(&self, _damage: &Region) {}
    fn is_synchronous(&self) -> bool {
        true
    }
    fn good(&self) -> bool {
        true
    }
}

/// An allocator that hands out storage-less buffers.
struct NullAllocator {
    backend: Wp<Backend>,
}

impl Object for NullAllocator {}
hyperwm_utils::impl_castable!(NullAllocator: dyn IAllocator);

impl IAllocator for NullAllocator {
    fn acquire(
        &self,
        params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        let buffer = make_shared(NullBuffer {
            base: BufferBase::default(),
        });
        buffer.base.size.set(params.size);
        upcast!(buffer, dyn IBuffer)
    }
    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }
    fn drm_fd(&self) -> std::os::fd::RawFd {
        -1
    }
    fn type_(&self) -> AllocatorType {
        AllocatorType::DrmDumb
    }
}

#[test]
fn a_connecting_monitor_posts_monitoradded_and_monitoraddedv2() {
    let mut e = Events::new("monitoradded");
    let _ = e.lines();

    // a monitor with an output of the headless backend (the fixture's TEST-1 is a fake output: its connect is skipped)
    let backend = Backend::create(
        &[BackendImplementationOptions {
            backend_type: BackendType::Headless,
            backend_request_mode: BackendRequestMode::Mandatory,
        }],
        &BackendOptions::default(),
    );
    assert!(backend.valid());
    let allocator = make_shared_cyclic::<NullAllocator>(|_| NullAllocator {
        backend: backend.downgrade(),
    });
    backend
        .primary_allocator
        .set(upcast!(allocator, dyn IAllocator));
    let outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>> = Rc::default();
    let sink = outputs.clone();
    let _new_output = backend
        .events
        .new_output
        .listen(move |output| sink.borrow_mut().push(output.clone()));
    assert!(backend.get_implementations()[0].create_output("HEADLESS-1"));
    let output = outputs.borrow().last().expect("an output").clone();
    {
        let base = output.output_base();
        base.make.set("Acme".to_string());
        base.model.set("Panel".to_string());
        base.serial.set("42".to_string());
    }

    monitor_state().add_output(output);
    let lines = e.lines();
    // (Monitor::on_connect): `NAME`, and `ID,NAME,DESCRIPTION` (the short description: make, model
    // and serial without commas); the fixture's TEST-1 has the id 0, so the next free id is 1
    assert_in_order(
        &lines,
        &[
            "monitoradded>>HEADLESS-1".to_string(),
            "monitoraddedv2>>1,HEADLESS-1,Acme Panel 42".to_string(),
        ],
    );
}

// ---------------------------------------------------------------------------
// keyboard layouts
// ---------------------------------------------------------------------------

#[test]
fn applying_the_keyboard_configuration_posts_activelayout() {
    let mut e = Events::new("activelayout");
    let _kb = e.f.devices.add(&InputDeviceSpec::keyboard("ipc keyboard"));
    // the keymap event of the new keyboard announces its layout: `KEYBOARD,LAYOUT` (the keyboard's name with spaces as dashes)
    let first = e.lines();
    assert_in_order(
        &first,
        &["activelayout>>ipc-keyboard,English (US)".to_string()],
    );

    // (apply_config_to_keyboard): a changed setting sets the keymap again and posts it again
    set_device_config("ipc-keyboard", "repeat_rate", DeviceValue::Int(40));
    G_INPUT_MANAGER.pin().set_keyboard_layout();
    assert_in_order(
        &e.lines(),
        &["activelayout>>ipc-keyboard,English (US)".to_string()],
    );

    // nothing changed: "Not applying config to keyboard, it did not change."
    G_INPUT_MANAGER.pin().set_keyboard_layout();
    assert!(e.lines().is_empty());
}

// ---------------------------------------------------------------------------
// the bell and the minimize requests
// ---------------------------------------------------------------------------

#[test]
fn ringing_the_bell_posts_bell_with_the_window_or_nothing() {
    let mut e = Events::new("bell");
    PROTO_XDG_BELL.set(make_unique_cyclic(|this| {
        XdgSystemBellProtocol::new(this, &SERVER_BELL, 1, "XDGBell")
    }));
    let (registry, globals) = e.f.client.globals(&e.f.display);
    let bell = CcXdgSystemBellV1::new(TestClient::bind(
        &registry,
        &globals,
        &XDG_SYSTEM_BELL_V1_INTERFACE,
        1,
    ));
    let (w, s) = mapped(&mut e, "kitty", 0.0);
    let addr = format!("{:x}", w.addr());
    let plain = e.f.surface();
    e.f.roundtrip();
    let _ = e.lines();

    // `ADDRESS` of the window the surface belongs to
    bell.send_ring(Some(&s.surface));
    e.f.roundtrip();
    assert_eq!(e.lines(), [format!("bell>>{addr}")]);

    // a surface without a window, and no surface at all: an empty address
    bell.send_ring(Some(&plain.surface));
    bell.send_ring(None);
    e.f.roundtrip();
    assert_eq!(e.lines(), ["bell>>", "bell>>"]);
    std::mem::forget(registry);
}

#[test]
fn minimize_requests_of_a_wlr_client_post_minimized() {
    let mut e = Events::new("minimized");
    PROTO_FOREIGN_TOPLEVEL_WLR.set(make_unique_cyclic(|this| {
        ForeignToplevelWlrProtocol::new(this, &SERVER_WLR_MANAGER, 3, "ForeignToplevelWlr")
    }));
    let (w, _s) = mapped(&mut e, "kitty", 0.0);
    let addr = format!("{:x}", w.addr());

    let (registry, globals) = e.f.client.globals(&e.f.display);
    let manager = CcZwlrForeignToplevelManagerV1::new(TestClient::bind(
        &registry,
        &globals,
        &ZWLR_FOREIGN_TOPLEVEL_MANAGER_V1_INTERFACE,
        3,
    ));
    let handles: Rc<RefCell<Vec<Sp<CcZwlrForeignToplevelHandleV1>>>> = Rc::default();
    let h = handles.clone();
    manager.set_toplevel(move |_, proxy: &Proxy| {
        h.borrow_mut()
            .push(CcZwlrForeignToplevelHandleV1::new(proxy.clone()));
    });
    e.f.roundtrip();
    let handle = handles
        .borrow()
        .first()
        .cloned()
        .expect("the window's handle");
    let _ = e.lines();

    // `ADDRESS,1` and `ADDRESS,0`
    handle.send_set_minimized();
    e.f.roundtrip();
    assert_eq!(e.lines(), [format!("minimized>>{addr},1")]);
    handle.send_unset_minimized();
    e.f.roundtrip();
    assert_eq!(e.lines(), [format!("minimized>>{addr},0")]);
    std::mem::forget(registry);
}

// ---------------------------------------------------------------------------
// the kill mode
// ---------------------------------------------------------------------------

#[test]
fn clicking_in_the_kill_mode_posts_kill_with_the_window_under_the_cursor() {
    let mut e = Events::with_options("kill", &[("input:force_no_accel", ConfigData::Int(1))]);
    let mouse = e.f.devices.add(&InputDeviceSpec::mouse("kill mouse"));
    let (w, _s) = mapped(&mut e, "kitty", 0.0);
    let addr = format!("{:x}", w.addr());
    e.f.move_to(&mouse, 150.0, 100.0);
    let _ = e.lines();

    // the test window has no process (PID 0): the kill signal is skipped, the event is not
    G_INPUT_MANAGER
        .pin()
        .set_click_mode(ClickBehaviorMode::Kill);
    e.f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    // (process_mouse_down_kill): `ADDRESS`
    assert_in_order(&e.lines(), &[format!("kill>>{addr}")]);
    assert_eq!(
        G_INPUT_MANAGER.pin().get_click_mode(),
        ClickBehaviorMode::Default
    );
    e.f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);

    // outside of the kill mode a click kills nothing
    let _ = e.lines();
    e.f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    e.f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    assert!(
        !e.lines().iter().any(|l| l.starts_with("kill>>")),
        "no kill event"
    );
}

// ---------------------------------------------------------------------------
// the configuration
// ---------------------------------------------------------------------------

#[test]
fn reloading_the_configuration_posts_configreloaded() {
    let env = lua_env::LuaEnv::new("ipc-configreloaded");
    let mut e = Events::new("configreloaded");
    // the Lua manager in place of the fixture's, started as the compositor does
    set_mgr(Up::null());
    let manager = env.start();
    let _ = e.lines();

    // the end of the reload: `configreloaded>>` with no data (in order after the bus signal)
    manager.reload();
    assert_in_order(&e.lines(), &["configreloaded>>".to_string()]);
    drop(manager);
    set_mgr(Up::null());
}

// ---------------------------------------------------------------------------
// groups
// ---------------------------------------------------------------------------

#[test]
fn moving_a_window_out_of_its_group_posts_moveoutofgroup() {
    let mut e = Events::new("moveoutofgroup");
    let (w, _s) = mapped(&mut e, "kitty", 0.0);
    let addr = format!("{:x}", w.addr());
    assert!(e.dispatch("togglegroup", "").success);
    let _ = e.lines();

    let r = e.dispatch("moveoutofgroup", "");
    assert!(r.success, "{}", r.error);
    // (move_window_out_of_group_helper): `ADDRESS` of the window that left
    assert_in_order(&e.lines(), &[format!("moveoutofgroup>>{addr}")]);

    // not in a group any more: nothing is posted
    assert!(!e.dispatch("moveoutofgroup", "").success);
    assert!(e.lines().is_empty());
}

#[test]
fn moving_a_window_into_the_group_beside_it_posts_moveintogroup() {
    // a window mapped beside a group joins it by default (group:auto_group): not here
    let mut e = Events::with_options(
        "moveintogroup",
        &[("group:auto_group", ConfigData::Bool(false))],
    );
    // two floating windows side by side (a tiled layout would give both the whole work area), the left one in a group
    let place = |e: &Events, w: &WindowSp, class: &str, x: &str| {
        if !w.is_floating() {
            let r = e.dispatch("togglefloating", &format!("class:{class}"));
            assert!(r.success, "togglefloating: {}", r.error);
        }
        assert!(w.is_floating());
        for (dispatcher, arg) in [
            ("resizewindowpixel", format!("exact 300 200,class:{class}")),
            ("movewindowpixel", format!("exact {x} 0,class:{class}")),
        ] {
            let r = e.dispatch(dispatcher, &arg);
            assert!(r.success, "{dispatcher}: {}", r.error);
        }
    };
    let (a, _sa) = mapped(&mut e, "one", 0.0);
    assert!(e.dispatch("togglegroup", "").success);
    place(&e, &a, "one", "100");
    let (b, _sb) = mapped(&mut e, "two", 300.0);
    place(&e, &b, "two", "500");
    let addr = format!("{:x}", b.addr());
    let _ = e.lines();

    // the active window is the one on the right
    let r = e.dispatch("moveintogroup", "l");
    assert!(r.success, "{}", r.error);
    // (move_window_into_group_helper): `ADDRESS` of the window that joined
    assert_in_order(&e.lines(), &[format!("moveintogroup>>{addr}")]);

    // dissolve the group: a group left behind outlives the fixture's windows
    assert!(e.dispatch("togglegroup", "").success);
}
