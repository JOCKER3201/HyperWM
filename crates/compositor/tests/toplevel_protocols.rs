// HyperWM tests of src/protocols/foreign_toplevel.rs,
// foreign_toplevel_wlr.rs and toplevel_mapping.rs: ext-foreign-toplevel-list-v1,
// wlr-foreign-toplevel-management-unstable-v1 and
// hyperwm-toplevel-mapping-v1 with in-process clients over socketpairs and
// windows on the window unit's recording backend. Expected values come from the
// protocol implementations and the protocol XMLs.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.

mod desktop_protocols_support;
mod window_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use desktop_protocols_support::{Log, ProtocolGuard, Protocols, log, u32_array};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::view::window::window_backend::BackendMetadata;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::protocols::foreign_toplevel::PROTO_FOREIGN_TOPLEVEL;
use hyperwm_compositor::protocols::foreign_toplevel_wlr::PROTO_FOREIGN_TOPLEVEL_WLR;
use hyperwm_protocols::wlr_foreign_toplevel_management_unstable_v1::ZwlrForeignToplevelHandleV1State;
use hyperwm_test_client::Proxy;
use hyperwm_test_client::client::ext_foreign_toplevel_list_v1::{
    CcExtForeignToplevelHandleV1, CcExtForeignToplevelListV1,
    EXT_FOREIGN_TOPLEVEL_LIST_V1_INTERFACE,
};
use hyperwm_test_client::client::hyperwm_toplevel_mapping_v1::{
    CcHyperwmToplevelMappingManagerV1, CcHyperwmToplevelWindowMappingHandleV1,
    HYPERWM_TOPLEVEL_MAPPING_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::wayland::{CcWlRegistry, CcWlSeat};
use hyperwm_test_client::client::wlr_foreign_toplevel_management_unstable_v1::{
    CcZwlrForeignToplevelHandleV1, CcZwlrForeignToplevelManagerV1,
    ZWLR_FOREIGN_TOPLEVEL_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::harness::TestClient;
use hyperwm_utils::memory::Sp;
use window_support::{Desktop, backend_of, map, unmap};

/// A desktop (window_support's: one monitor, one workspace, the managers a
/// window reaches) with this unit's toplevel protocols.
struct ToplevelTest {
    // Dropped before the desktop: the protocols reset before the display.
    _protocols: ProtocolGuard,
    d: Desktop,
}

impl ToplevelTest {
    fn new() -> ToplevelTest {
        ToplevelTest::with_options(&[])
    }

    fn with_options(extra: &[(&'static str, ConfigData)]) -> ToplevelTest {
        // the clients are this test process: its environment must not hand a
        // window an initial workspace token
        let mut options = vec![("misc:initial_workspace_tracking", ConfigData::Int(0))];
        options.extend_from_slice(extra);
        let d = Desktop::new(&options);
        let protocols = Protocols {
            foreign_toplevel: true,
            foreign_toplevel_wlr: true,
            toplevel_mapping: true,
            ..Protocols::default()
        }
        .create();
        ToplevelTest {
            _protocols: protocols,
            d,
        }
    }

    fn roundtrip(&self) {
        self.d.client.roundtrip(&self.d.event_loop.display);
    }

    fn registry(&self) -> (Sp<CcWlRegistry>, Vec<(u32, String, u32)>) {
        self.d.client.globals(&self.d.event_loop.display)
    }

    /// A mapped window with `app_id` and `title` (announced by its backend
    /// before the map, as a client's set_app_id/set_title would).
    fn mapped(&self, app_id: &str, title: &str) -> WindowSp {
        let w = self.d.window(app_id, title);
        set_metadata(&w, app_id, title);
        map(&w);
        w
    }
}

/// What one ext-foreign-toplevel handle got.
#[derive(Default)]
struct ExtHandleLog {
    identifier: RefCell<Vec<String>>,
    titles: RefCell<Vec<String>>,
    app_ids: RefCell<Vec<String>>,
    dones: Cell<u32>,
    closed: Cell<u32>,
}

/// The ext-foreign-toplevel handles a list announced, with what each got.
type ExtHandles = Rc<RefCell<Vec<(Sp<CcExtForeignToplevelHandleV1>, Rc<ExtHandleLog>)>>>;

/// An ext-foreign-toplevel list and the handles it announced.
struct ExtList {
    list: Sp<CcExtForeignToplevelListV1>,
    handles: ExtHandles,
    finished: Rc<Cell<u32>>,
}

fn ext_list(t: &ToplevelTest) -> ExtList {
    let (registry, globals) = t.registry();
    let list = CcExtForeignToplevelListV1::new(TestClient::bind(
        &registry,
        &globals,
        &EXT_FOREIGN_TOPLEVEL_LIST_V1_INTERFACE,
        1,
    ));
    let handles: ExtHandles = Rc::default();
    let h = handles.clone();
    list.set_toplevel(move |_, proxy: &Proxy| {
        let handle = CcExtForeignToplevelHandleV1::new(proxy.clone());
        let l = Rc::new(ExtHandleLog::default());
        let x = l.clone();
        handle.set_identifier(move |_, id| x.identifier.borrow_mut().push(id.to_owned()));
        let x = l.clone();
        handle.set_title(move |_, title| x.titles.borrow_mut().push(title.to_owned()));
        let x = l.clone();
        handle.set_app_id(move |_, app_id| x.app_ids.borrow_mut().push(app_id.to_owned()));
        let x = l.clone();
        handle.set_done(move |_| x.dones.set(x.dones.get() + 1));
        let x = l.clone();
        handle.set_closed(move |_| x.closed.set(x.closed.get() + 1));
        h.borrow_mut().push((handle, l));
    });
    let finished = Rc::new(Cell::new(0));
    let f = finished.clone();
    list.set_finished(move |_| f.set(f.get() + 1));
    t.roundtrip();
    std::mem::forget(registry);
    ExtList {
        list,
        handles,
        finished,
    }
}

/// What one wlr-foreign-toplevel handle got.
#[derive(Default)]
struct WlrHandleLog {
    titles: RefCell<Vec<String>>,
    app_ids: RefCell<Vec<String>>,
    states: RefCell<Vec<Vec<u32>>>,
    dones: Cell<u32>,
    closed: Cell<u32>,
    /// The client ids of the wl_outputs of output_enter and output_leave.
    entered: RefCell<Vec<u32>>,
    left: RefCell<Vec<u32>>,
}

/// The wlr-foreign-toplevel handles a manager announced, with what each got.
type WlrHandles = Rc<RefCell<Vec<(Sp<CcZwlrForeignToplevelHandleV1>, Rc<WlrHandleLog>)>>>;

/// A wlr-foreign-toplevel manager and the handles it announced.
struct WlrManager {
    manager: Sp<CcZwlrForeignToplevelManagerV1>,
    handles: WlrHandles,
    finished: Rc<Cell<u32>>,
}

fn wlr_manager(t: &ToplevelTest) -> WlrManager {
    let (registry, globals) = t.registry();
    let manager = CcZwlrForeignToplevelManagerV1::new(TestClient::bind(
        &registry,
        &globals,
        &ZWLR_FOREIGN_TOPLEVEL_MANAGER_V1_INTERFACE,
        3,
    ));
    let handles: WlrHandles = Rc::default();
    let h = handles.clone();
    manager.set_toplevel(move |_, proxy: &Proxy| {
        let handle = CcZwlrForeignToplevelHandleV1::new(proxy.clone());
        let l = Rc::new(WlrHandleLog::default());
        let x = l.clone();
        handle.set_title(move |_, title| x.titles.borrow_mut().push(title.to_owned()));
        let x = l.clone();
        handle.set_app_id(move |_, app_id| x.app_ids.borrow_mut().push(app_id.to_owned()));
        let x = l.clone();
        handle.set_state(move |_, state| x.states.borrow_mut().push(u32_array(state)));
        let x = l.clone();
        handle.set_done(move |_| x.dones.set(x.dones.get() + 1));
        let x = l.clone();
        handle.set_closed(move |_| x.closed.set(x.closed.get() + 1));
        let x = l.clone();
        handle.set_output_enter(move |_, o| {
            x.entered.borrow_mut().push(o.map(|p| p.id()).unwrap_or(0))
        });
        let x = l.clone();
        handle
            .set_output_leave(move |_, o| x.left.borrow_mut().push(o.map(|p| p.id()).unwrap_or(0)));
        h.borrow_mut().push((handle, l));
    });
    let finished = Rc::new(Cell::new(0));
    let f = finished.clone();
    manager.set_finished(move |_| f.set(f.get() + 1));
    t.roundtrip();
    std::mem::forget(registry);
    WlrManager {
        manager,
        handles,
        finished,
    }
}

fn set_metadata(w: &WindowSp, app_id: &str, title: &str) {
    let metadata = BackendMetadata {
        app_id: app_id.to_owned(),
        title: title.to_owned(),
        ..BackendMetadata::default()
    };
    *backend_of(w).metadata.borrow_mut() = metadata.clone();
    backend_of(w).base.events.metadata_changed.emit(metadata);
}

// ext-foreign-toplevel-list-v1

#[test]
fn ext_list_announces_mapped_windows_at_bind() {
    let t = ToplevelTest::new();
    let w = t.mapped("org.example.a", "A");
    let unmapped = t.d.window("org.example.b", "B");
    let l = ext_list(&t);

    let handles = l.handles.borrow();
    assert_eq!(handles.len(), 1, "only the mapped window");
    let h = &handles[0].1;
    assert_eq!(
        *h.identifier.borrow(),
        vec![format!("{:x}", w.metadata().stable_id())]
    );
    assert_eq!(*h.app_ids.borrow(), vec!["org.example.a".to_owned()]);
    assert_eq!(*h.titles.borrow(), vec!["A".to_owned()]);
    assert_eq!(h.dones.get(), 1);
    drop(unmapped);
}

#[test]
fn ext_list_follows_open_title_class_and_close() {
    let t = ToplevelTest::new();
    let l = ext_list(&t);
    assert!(l.handles.borrow().is_empty());

    let w = t.mapped("org.example.a", "A");
    t.roundtrip();
    assert_eq!(l.handles.borrow().len(), 1);
    let h = l.handles.borrow()[0].1.clone();
    assert_eq!(h.dones.get(), 1);

    set_metadata(&w, "org.example.a", "A2");
    t.roundtrip();
    assert_eq!(*h.titles.borrow(), vec!["A".to_owned(), "A2".to_owned()]);
    assert_eq!(h.dones.get(), 2);

    set_metadata(&w, "org.example.renamed", "A2");
    t.roundtrip();
    assert_eq!(
        *h.app_ids.borrow(),
        vec!["org.example.a".to_owned(), "org.example.renamed".to_owned()]
    );
    assert_eq!(h.dones.get(), 3);

    unmap(&w);
    t.roundtrip();
    assert_eq!(h.closed.get(), 1);

    // a closed handle gets no more title updates
    bus().events.window.title.emit(w.clone());
    t.roundtrip();
    assert_eq!(h.dones.get(), 3);
}

#[test]
fn ext_list_remap_closes_the_old_handle_and_announces_a_new_one() {
    let t = ToplevelTest::new();
    let w = t.mapped("org.example.a", "A");
    let l = ext_list(&t);
    assert_eq!(l.handles.borrow().len(), 1);

    // open again without a close (the "already had a handle" case)
    bus().events.window.open.emit(w.clone());
    t.roundtrip();
    let handles = l.handles.borrow();
    assert_eq!(handles.len(), 2);
    assert_eq!(handles[0].1.closed.get(), 1);
    assert_eq!(handles[1].1.closed.get(), 0);
    assert_eq!(handles[1].1.dones.get(), 1);
}

#[test]
fn ext_list_stop_sends_finished_and_stops_updates() {
    let t = ToplevelTest::new();
    let l = ext_list(&t);
    l.list.send_stop();
    t.roundtrip();
    assert_eq!(l.finished.get(), 1);

    let _w = t.mapped("org.example.a", "A");
    t.roundtrip();
    assert!(l.handles.borrow().is_empty());
}

#[test]
fn ext_handle_resolves_to_its_window_until_destroyed() {
    let t = ToplevelTest::new();
    let w = t.mapped("org.example.a", "A");
    let l = ext_list(&t);
    let id = l.handles.borrow()[0].0.proxy().expect("proxy").id();
    let resource =
        t.d.client
            .server_client
            .get_object(id)
            .expect("server handle");
    assert!(
        PROTO_FOREIGN_TOPLEVEL
            .pin()
            .window_from_handle_resource(&resource)
            == w
    );

    l.handles.borrow()[0].0.send_destroy();
    t.roundtrip();
    assert!(
        PROTO_FOREIGN_TOPLEVEL
            .pin()
            .window_from_handle_resource(&resource)
            .is_null()
    );
}

// wlr-foreign-toplevel-management-unstable-v1

#[test]
fn wlr_manager_announces_windows_with_state() {
    let t = ToplevelTest::new();
    let w = t.mapped("org.example.a", "A");
    assert!(focus_state().window() == w);
    let m = wlr_manager(&t);

    let handles = m.handles.borrow();
    assert_eq!(handles.len(), 1);
    let h = &handles[0].1;
    assert_eq!(*h.app_ids.borrow(), vec!["org.example.a".to_owned()]);
    assert_eq!(*h.titles.borrow(), vec!["A".to_owned()]);
    // the focused window is activated
    assert_eq!(
        *h.states.borrow(),
        vec![vec![ZwlrForeignToplevelHandleV1State::ACTIVATED.0]]
    );
    assert_eq!(h.dones.get(), 1);
}

#[test]
fn wlr_focus_change_updates_both_handles() {
    let t = ToplevelTest::new();
    let a = t.mapped("org.example.a", "A");
    let b = t.mapped("org.example.b", "B");
    let m = wlr_manager(&t);
    assert!(focus_state().window() == b);
    let (ha, hb) = {
        let handles = m.handles.borrow();
        (handles[0].1.clone(), handles[1].1.clone())
    };
    assert_eq!(ha.states.borrow().last().cloned(), Some(vec![]));
    assert_eq!(
        hb.states.borrow().last().cloned(),
        Some(vec![ZwlrForeignToplevelHandleV1State::ACTIVATED.0])
    );

    focus_state().full_window_focus(a.clone(), 0, Sp::null(), false);
    t.roundtrip();
    assert_eq!(
        ha.states.borrow().last().cloned(),
        Some(vec![ZwlrForeignToplevelHandleV1State::ACTIVATED.0])
    );
    assert_eq!(hb.states.borrow().last().cloned(), Some(vec![]));
}

#[test]
fn wlr_follows_title_class_and_close() {
    let t = ToplevelTest::new();
    let w = t.mapped("org.example.a", "A");
    let m = wlr_manager(&t);
    let h = m.handles.borrow()[0].1.clone();

    set_metadata(&w, "org.example.a", "A2");
    t.roundtrip();
    assert_eq!(h.titles.borrow().last().cloned(), Some("A2".to_owned()));
    // the manager's constructor listens to no class event for this protocol
    // (its class handler is never called): the app id stays
    let dones = h.dones.get();
    set_metadata(&w, "org.example.b", "A2");
    t.roundtrip();
    assert_eq!(
        h.app_ids.borrow().last().cloned(),
        Some("org.example.a".to_owned())
    );
    assert_eq!(h.dones.get(), dones);

    unmap(&w);
    t.roundtrip();
    assert_eq!(h.closed.get(), 1);
    // closed is followed by done
    assert_eq!(h.dones.get(), dones + 1);
}

#[test]
fn wlr_close_request_closes_the_window() {
    let t = ToplevelTest::new();
    let w = t.mapped("org.example.a", "A");
    let m = wlr_manager(&t);
    m.handles.borrow()[0].0.send_close();
    t.roundtrip();
    assert_eq!(backend_of(&w).closes.get(), 1);
}

/// Resets `PROTO_SEAT` when dropped.
struct SeatGuard;

impl Drop for SeatGuard {
    fn drop(&mut self) {
        hyperwm_compositor::protocols::core::seat::PROTO_SEAT.reset();
    }
}

#[test]
fn wlr_activate_request_focuses_the_window() {
    use hyperwm_compositor::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol};
    use hyperwm_utils::memory::make_unique_cyclic;

    // no pointer manager here: activation would warp the cursor
    let t = ToplevelTest::with_options(&[("cursor:no_warps", ConfigData::Int(1))]);
    PROTO_SEAT.set(make_unique_cyclic(|this| {
        WlSeatProtocol::new(
            this,
            &hyperwm_protocols::wayland::WL_SEAT_INTERFACE,
            9,
            "WLSeat",
        )
    }));
    let _seat_guard = SeatGuard;
    let a = t.mapped("org.example.a", "A");
    let b = t.mapped("org.example.b", "B");
    assert!(focus_state().window() == b);
    let m = wlr_manager(&t);
    let (registry, globals) = t.registry();
    let seat = CcWlSeat::new(TestClient::bind(
        &registry,
        &globals,
        &hyperwm_test_client::client::wayland::WL_SEAT_INTERFACE,
        9,
    ));
    t.roundtrip();

    m.handles.borrow()[0].0.send_activate(&seat);
    t.roundtrip();
    assert!(focus_state().window() == a);
    t.d.event_loop.display.destroy_clients();
}

#[test]
fn wlr_minimize_requests_emit_the_minimize_event() {
    let t = ToplevelTest::new();
    let w = t.mapped("org.example.a", "A");
    let m = wlr_manager(&t);
    let seen: Log<(WindowSp, bool)> = log();
    let s = seen.clone();
    let _l = bus()
        .events
        .window
        .minimize
        .listen(move |(w, v)| s.borrow_mut().push((w.clone(), *v)));

    m.handles.borrow()[0].0.send_set_minimized();
    t.roundtrip();
    m.handles.borrow()[0].0.send_unset_minimized();
    t.roundtrip();

    let seen = seen.borrow();
    assert_eq!(seen.len(), 2);
    assert!(seen[0].0 == w && seen[0].1);
    assert!(seen[1].0 == w && !seen[1].1);
}

#[test]
fn wlr_requests_on_an_unmapped_window_are_ignored() {
    let t = ToplevelTest::new();
    let w = t.mapped("org.example.a", "A");
    let m = wlr_manager(&t);
    let seen = Rc::new(Cell::new(0));
    let s = seen.clone();
    let _l = bus()
        .events
        .window
        .minimize
        .listen(move |_| s.set(s.get() + 1));
    unmap(&w);
    t.roundtrip();

    m.handles.borrow()[0].0.send_set_minimized();
    t.roundtrip();
    assert_eq!(seen.get(), 0);
}

#[test]
fn wlr_stop_sends_finished_and_destroys_the_manager() {
    let t = ToplevelTest::new();
    let m = wlr_manager(&t);
    m.manager.send_stop();
    t.roundtrip();
    assert_eq!(m.finished.get(), 1);

    let _w = t.mapped("org.example.a", "A");
    t.roundtrip();
    assert!(m.handles.borrow().is_empty());
}

#[test]
fn wlr_handle_resolves_to_its_window_until_destroyed() {
    let t = ToplevelTest::new();
    let w = t.mapped("org.example.a", "A");
    let m = wlr_manager(&t);
    let id = m.handles.borrow()[0].0.proxy().expect("proxy").id();
    let resource =
        t.d.client
            .server_client
            .get_object(id)
            .expect("server handle");
    assert!(
        PROTO_FOREIGN_TOPLEVEL_WLR
            .pin()
            .window_from_handle_resource(&resource)
            == w
    );

    m.handles.borrow()[0].0.send_destroy();
    t.roundtrip();
    assert!(
        PROTO_FOREIGN_TOPLEVEL_WLR
            .pin()
            .window_from_handle_resource(&resource)
            .is_null()
    );
}

// hyperwm-toplevel-mapping-v1

/// The window addresses (hi << 32 | lo) and failures a mapping handle got.
fn mapping_result(handle: &CcHyperwmToplevelWindowMappingHandleV1) -> Log<Option<u64>> {
    let results = log();
    let r = results.clone();
    handle.set_window_address(move |_, hi, lo| {
        r.borrow_mut().push(Some(((hi as u64) << 32) | lo as u64))
    });
    let r = results.clone();
    handle.set_failed(move |_| r.borrow_mut().push(None));
    results
}

#[test]
fn mapping_resolves_ext_and_wlr_handles_to_the_window_address() {
    let t = ToplevelTest::new();
    let w = t.mapped("org.example.a", "A");
    let l = ext_list(&t);
    let m = wlr_manager(&t);
    let (registry, globals) = t.registry();
    let mapping = CcHyperwmToplevelMappingManagerV1::new(TestClient::bind(
        &registry,
        &globals,
        &HYPERWM_TOPLEVEL_MAPPING_MANAGER_V1_INTERFACE,
        1,
    ));

    let ext = CcHyperwmToplevelWindowMappingHandleV1::new(
        mapping
            .send_get_window_for_toplevel(&l.handles.borrow()[0].0)
            .expect("mapping handle"),
    );
    let ext_results = mapping_result(&ext);
    let wlr = CcHyperwmToplevelWindowMappingHandleV1::new(
        mapping
            .send_get_window_for_toplevel_wlr(&m.handles.borrow()[0].0)
            .expect("mapping handle"),
    );
    let wlr_results = mapping_result(&wlr);
    t.roundtrip();

    let address = w.addr() as u64;
    assert_eq!(*ext_results.borrow(), vec![Some(address)]);
    assert_eq!(*wlr_results.borrow(), vec![Some(address)]);

    // the mapping handles can be destroyed
    ext.send_destroy();
    wlr.send_destroy();
    t.roundtrip();
}

#[test]
fn mapping_a_handle_of_a_gone_window_fails() {
    let t = ToplevelTest::new();
    let w = t.mapped("org.example.a", "A");
    let l = ext_list(&t);
    let (registry, globals) = t.registry();
    let mapping = CcHyperwmToplevelMappingManagerV1::new(TestClient::bind(
        &registry,
        &globals,
        &HYPERWM_TOPLEVEL_MAPPING_MANAGER_V1_INTERFACE,
        1,
    ));
    unmap(&w);
    window_support::destroy(&w);
    drop(w);
    t.roundtrip();

    let handle = CcHyperwmToplevelWindowMappingHandleV1::new(
        mapping
            .send_get_window_for_toplevel(&l.handles.borrow()[0].0)
            .expect("mapping handle"),
    );
    let results = mapping_result(&handle);
    t.roundtrip();
    assert_eq!(*results.borrow(), vec![None]);
}

// ext-workspace-v1

use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WorkspaceSp};
use hyperwm_compositor::protocols::core::output::{WlOutputProtocol, proto_outputs};
use hyperwm_compositor::protocols::ext_workspace::PROTO_EXT_WORKSPACE;
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_compositor::workspace::special_workspace::SpecialWorkspace;
use hyperwm_protocols::ext_workspace_v1::{
    ExtWorkspaceHandleV1State, ExtWorkspaceHandleV1WorkspaceCapabilities,
};
use hyperwm_test_client::client::ext_workspace_v1::{
    CcExtWorkspaceGroupHandleV1, CcExtWorkspaceHandleV1, CcExtWorkspaceManagerV1,
    EXT_WORKSPACE_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::wayland::CcWlOutput;
use hyperwm_utils::memory::make_shared_cyclic;

/// What one workspace handle got.
#[derive(Default)]
struct WorkspaceLog {
    id: Cell<u32>,
    names: RefCell<Vec<String>>,
    coordinates: RefCell<Vec<Vec<u32>>>,
    states: RefCell<Vec<u32>>,
    capabilities: RefCell<Vec<u32>>,
    removed: Cell<u32>,
}

/// What one workspace group got.
#[derive(Default)]
struct GroupLog {
    id: Cell<u32>,
    capabilities: RefCell<Vec<u32>>,
    outputs: RefCell<Vec<u32>>,
    entered: RefCell<Vec<u32>>,
    left: RefCell<Vec<u32>>,
    removed: Cell<u32>,
}

/// The workspace groups a manager announced, with what each got.
type GroupHandles = Rc<RefCell<Vec<(Sp<CcExtWorkspaceGroupHandleV1>, Rc<GroupLog>)>>>;

/// The workspace handles a manager announced, with what each got.
type WorkspaceHandles = Rc<RefCell<Vec<(Sp<CcExtWorkspaceHandleV1>, Rc<WorkspaceLog>)>>>;

/// A workspace manager and everything it announced.
struct WorkspaceManager {
    manager: Sp<CcExtWorkspaceManagerV1>,
    groups: GroupHandles,
    workspaces: WorkspaceHandles,
    dones: Rc<Cell<u32>>,
    finished: Rc<Cell<u32>>,
}

impl WorkspaceManager {
    /// The live handle of `ws` (resolved through the server's
    /// `workspace_from_handle`).
    fn workspace(
        &self,
        t: &ToplevelTest,
        ws: &WorkspaceSp,
    ) -> (Sp<CcExtWorkspaceHandleV1>, Rc<WorkspaceLog>) {
        self.workspaces
            .borrow()
            .iter()
            .rev()
            .find(|(_, l)| {
                t.d.client
                    .server_client
                    .get_object(l.id.get())
                    .is_some_and(|r| PROTO_EXT_WORKSPACE.pin().workspace_from_handle(&r) == *ws)
            })
            .cloned()
            .unwrap_or_else(|| panic!("a handle of workspace {}", ws.addressable_name()))
    }

    fn group(&self, index: usize) -> (Sp<CcExtWorkspaceGroupHandleV1>, Rc<GroupLog>) {
        self.groups.borrow()[index].clone()
    }
}

fn workspace_manager(t: &ToplevelTest) -> WorkspaceManager {
    let (registry, globals) = t.registry();
    let manager = CcExtWorkspaceManagerV1::new(TestClient::bind(
        &registry,
        &globals,
        &EXT_WORKSPACE_MANAGER_V1_INTERFACE,
        1,
    ));
    let groups: GroupHandles = Rc::default();
    let g = groups.clone();
    manager.set_workspace_group(move |_, proxy: &Proxy| {
        let group = CcExtWorkspaceGroupHandleV1::new(proxy.clone());
        let l = Rc::new(GroupLog::default());
        l.id.set(proxy.id());
        let x = l.clone();
        group.set_capabilities(move |_, c| x.capabilities.borrow_mut().push(c.0));
        let x = l.clone();
        group.set_output_enter(move |_, o| {
            x.outputs.borrow_mut().push(o.map(|p| p.id()).unwrap_or(0))
        });
        let x = l.clone();
        group.set_workspace_enter(move |_, w| {
            x.entered.borrow_mut().push(w.map(|p| p.id()).unwrap_or(0))
        });
        let x = l.clone();
        group.set_workspace_leave(move |_, w| {
            x.left.borrow_mut().push(w.map(|p| p.id()).unwrap_or(0))
        });
        let x = l.clone();
        group.set_removed(move |_| x.removed.set(x.removed.get() + 1));
        g.borrow_mut().push((group, l));
    });
    let workspaces: WorkspaceHandles = Rc::default();
    let w = workspaces.clone();
    manager.set_workspace(move |_, proxy: &Proxy| {
        let ws = CcExtWorkspaceHandleV1::new(proxy.clone());
        let l = Rc::new(WorkspaceLog::default());
        l.id.set(proxy.id());
        let x = l.clone();
        ws.set_name(move |_, n| x.names.borrow_mut().push(n.to_owned()));
        let x = l.clone();
        ws.set_coordinates(move |_, c| x.coordinates.borrow_mut().push(u32_array(c)));
        let x = l.clone();
        ws.set_state(move |_, s| x.states.borrow_mut().push(s.0));
        let x = l.clone();
        ws.set_capabilities(move |_, c| x.capabilities.borrow_mut().push(c.0));
        let x = l.clone();
        ws.set_removed(move |_| x.removed.set(x.removed.get() + 1));
        w.borrow_mut().push((ws, l));
    });
    let dones = Rc::new(Cell::new(0));
    let d = dones.clone();
    manager.set_done(move |_| d.set(d.get() + 1));
    let finished = Rc::new(Cell::new(0));
    let f = finished.clone();
    manager.set_finished(move |_| f.set(f.get() + 1));
    t.roundtrip();
    std::mem::forget(registry);
    WorkspaceManager {
        manager,
        groups,
        workspaces,
        dones,
        finished,
    }
}

/// A wl_output global for `monitor` in the outputs protocol (removed on drop).
struct OutputGlobal {
    name: String,
    _protocol: Sp<WlOutputProtocol>,
}

impl OutputGlobal {
    fn new(monitor: &MonitorSp) -> OutputGlobal {
        let name = monitor.name.get();
        let m = monitor.clone();
        let protocol = make_shared_cyclic(|this| {
            WlOutputProtocol::new(
                this,
                &hyperwm_protocols::wayland::WL_OUTPUT_INTERFACE,
                4,
                &format!("WLOutput ({name})"),
                m,
            )
        });
        protocol.self_.set(protocol.downgrade());
        let p = protocol.clone();
        proto_outputs(|o| o.insert(name.clone(), p));
        OutputGlobal {
            name,
            _protocol: protocol,
        }
    }
}

impl Drop for OutputGlobal {
    fn drop(&mut self) {
        let old = proto_outputs(|o| o.remove(&self.name));
        drop(old);
    }
}

const ACTIVE: u32 = ExtWorkspaceHandleV1State::ACTIVE.0;
const HIDDEN: u32 = ExtWorkspaceHandleV1State::HIDDEN.0;
const CAP_ACTIVATE: u32 = ExtWorkspaceHandleV1WorkspaceCapabilities::ACTIVATE.0;
const CAP_DEACTIVATE: u32 = ExtWorkspaceHandleV1WorkspaceCapabilities::DEACTIVATE.0;
const CAP_ASSIGN: u32 = ExtWorkspaceHandleV1WorkspaceCapabilities::ASSIGN.0;

fn workspace_test() -> ToplevelTest {
    let d = Desktop::new(&[("misc:initial_workspace_tracking", ConfigData::Int(0))]);
    let protocols = Protocols {
        ext_workspace: true,
        ..Protocols::default()
    }
    .create();
    // the workspace state lists the desktop's workspace, as the placement
    // controller adds every workspace it creates
    hyperwm_compositor::state::workspace::state::state().add(d.workspace.clone());
    ToplevelTest {
        _protocols: protocols,
        d,
    }
}

#[test]
fn ext_workspace_announces_existing_workspaces_at_bind() {
    let t = workspace_test();
    let m = workspace_manager(&t);

    let (_ws, l) = m.workspace(&t, &t.d.workspace);
    assert_eq!(*l.names.borrow(), vec![t.d.workspace.display_name()]);
    assert_eq!(l.states.borrow().last().cloned(), Some(ACTIVE));
    // active and regular: only assign
    assert_eq!(l.capabilities.borrow().last().cloned(), Some(CAP_ASSIGN));
    assert_eq!(l.coordinates.borrow().last().cloned(), Some(vec![1]));
    assert!(m.dones.get() >= 1);
    assert!(
        PROTO_EXT_WORKSPACE.pin().workspace_from_handle(
            &t.d.client
                .server_client
                .get_object(l.id.get())
                .expect("handle")
        ) == t.d.workspace
    );
}

#[test]
fn ext_workspace_group_follows_a_new_monitor_with_its_outputs_and_workspaces() {
    let t = workspace_test();
    let _state = MonitorStateGuard::new();
    let _output = OutputGlobal::new(&t.d.monitor);
    let (registry, globals) = t.registry();
    let output = CcWlOutput::new(TestClient::bind(
        &registry,
        &globals,
        &hyperwm_test_client::client::wayland::WL_OUTPUT_INTERFACE,
        4,
    ));
    t.roundtrip();
    let m = workspace_manager(&t);
    assert!(m.groups.borrow().is_empty());

    bus().events.monitor.added.emit(t.d.monitor.clone());
    t.roundtrip();

    assert_eq!(m.groups.borrow().len(), 1);
    let (_group, g) = m.group(0);
    assert_eq!(*g.capabilities.borrow(), vec![0]);
    assert_eq!(*g.outputs.borrow(), vec![output.proxy().unwrap().id()]);
    let (_ws, l) = m.workspace(&t, &t.d.workspace);
    assert_eq!(*g.entered.borrow(), vec![l.id.get()]);

    // the monitor going away removes the group
    bus().events.monitor.destroy_mon.emit(t.d.monitor.clone());
    t.roundtrip();
    assert_eq!(g.removed.get(), 1);
    std::mem::forget(registry);
}

#[test]
fn ext_workspace_new_workspace_is_announced_inactive() {
    let t = workspace_test();
    let m = workspace_manager(&t);
    let ws2 = RegularWorkspace::create(
        WorkspaceNumberedId::new(2),
        t.d.monitor.clone(),
        String::new(),
        true,
    );
    t.roundtrip();

    let (_handle, l) = m.workspace(&t, &ws2);
    assert_eq!(l.states.borrow().last().cloned(), Some(0));
    assert_eq!(
        l.capabilities.borrow().last().cloned(),
        Some(CAP_ASSIGN | CAP_ACTIVATE)
    );
    assert_eq!(l.coordinates.borrow().last().cloned(), Some(vec![2]));
    drop(ws2);
}

#[test]
fn ext_workspace_rename_and_destroy_reach_the_handle() {
    let t = workspace_test();
    let m = workspace_manager(&t);
    let ws2 = RegularWorkspace::create(
        WorkspaceNumberedId::new(2),
        t.d.monitor.clone(),
        String::new(),
        true,
    );
    t.roundtrip();
    let (_handle, l) = m.workspace(&t, &ws2);

    // Workspace::rename's event (rename itself schedules a refresh of
    // every property, which reaches managers this desktop does not have)
    let names = l.names.borrow().len();
    ws2.events.renamed.emit(());
    t.roundtrip();
    assert_eq!(l.names.borrow().len(), names + 1);
    assert_eq!(l.names.borrow().last().cloned(), Some(ws2.display_name()));
    ws2.events.id_changed.emit(());
    t.roundtrip();
    assert_eq!(l.names.borrow().len(), names + 2);

    drop(ws2);
    t.roundtrip();
    assert_eq!(l.removed.get(), 1);
}

#[test]
fn ext_workspace_special_workspace_has_no_coordinates_in_its_group() {
    let t = workspace_test();
    let m = workspace_manager(&t);
    let special = SpecialWorkspace::create(t.d.monitor.clone(), "special:scratch".to_owned(), true);
    t.d.monitor.active_special_workspace.set(special.clone());
    t.roundtrip();

    let (_handle, sl) = m.workspace(&t, &special);
    // a special workspace in the group: nobody gets coordinates
    assert_eq!(sl.coordinates.borrow().last().cloned(), Some(vec![]));
    let (_h1, l1) = m.workspace(&t, &t.d.workspace);
    assert_eq!(l1.coordinates.borrow().last().cloned(), Some(vec![]));
    // the special workspace is hidden; it is active on its monitor
    special.events.active_changed.emit(());
    t.roundtrip();
    assert_eq!(sl.states.borrow().last().cloned(), Some(ACTIVE | HIDDEN));
    assert_eq!(
        sl.capabilities.borrow().last().cloned(),
        Some(CAP_ASSIGN | CAP_DEACTIVATE)
    );
}

#[test]
fn ext_workspace_activate_commit_changes_the_active_workspace() {
    let t = workspace_test();
    let m = workspace_manager(&t);
    let ws2 = RegularWorkspace::create(
        WorkspaceNumberedId::new(2),
        t.d.monitor.clone(),
        String::new(),
        true,
    );
    t.roundtrip();
    let (handle, _l) = m.workspace(&t, &ws2);

    // activate is pending until commit
    handle.send_activate();
    t.roundtrip();
    assert!(t.d.monitor.active_workspace.get() == t.d.workspace);

    m.manager.send_commit();
    t.roundtrip();
    assert!(t.d.monitor.active_workspace.get() == ws2);
}

#[test]
fn ext_workspace_deactivate_commit_hides_the_special_workspace() {
    let t = workspace_test();
    let m = workspace_manager(&t);
    let special = SpecialWorkspace::create(t.d.monitor.clone(), "special:scratch".to_owned(), true);
    t.d.monitor.active_special_workspace.set(special.clone());
    t.roundtrip();
    let (handle, _l) = m.workspace(&t, &special);

    handle.send_deactivate();
    m.manager.send_commit();
    t.roundtrip();
    assert!(t.d.monitor.active_special_workspace.get().is_null());
}

#[test]
fn ext_workspace_stop_sends_finished_and_ends_updates() {
    let t = workspace_test();
    let m = workspace_manager(&t);
    m.manager.send_stop();
    t.roundtrip();
    assert_eq!(m.finished.get(), 1);
    let count = m.workspaces.borrow().len();

    let ws2 = RegularWorkspace::create(
        WorkspaceNumberedId::new(2),
        t.d.monitor.clone(),
        String::new(),
        true,
    );
    t.roundtrip();
    assert_eq!(m.workspaces.borrow().len(), count);
    drop(ws2);
}

#[test]
fn ext_workspace_handle_destroy_unregisters_it() {
    let t = workspace_test();
    let m = workspace_manager(&t);
    let (handle, l) = m.workspace(&t, &t.d.workspace);
    let resource =
        t.d.client
            .server_client
            .get_object(l.id.get())
            .expect("handle");
    handle.send_destroy();
    t.roundtrip();
    assert!(
        PROTO_EXT_WORKSPACE
            .pin()
            .workspace_from_handle(&resource)
            .is_null()
    );
}

#[test]
fn ext_workspace_dones_are_batched_per_dispatch() {
    let t = workspace_test();
    let m = workspace_manager(&t);
    let before = m.dones.get();
    let a = RegularWorkspace::create(
        WorkspaceNumberedId::new(2),
        t.d.monitor.clone(),
        String::new(),
        true,
    );
    let b = RegularWorkspace::create(
        WorkspaceNumberedId::new(3),
        t.d.monitor.clone(),
        String::new(),
        true,
    );
    t.roundtrip();
    // both creations in one dispatch: one done
    assert_eq!(m.dones.get(), before + 1);
    let _keep: Vec<WorkspaceSp> = vec![a, b];
}

// wlr-foreign-toplevel-management: fullscreen, maximize and outputs

#[test]
fn wlr_set_fullscreen_and_maximized_reach_the_window_and_the_state() {
    let t = ToplevelTest::new();
    let w = t.mapped("org.example.a", "A");
    let m = wlr_manager(&t);
    let (handle, h) = m.handles.borrow()[0].clone();
    let activated = ZwlrForeignToplevelHandleV1State::ACTIVATED.0;

    handle.send_set_fullscreen(None);
    t.roundtrip();
    assert!(
        hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller()
            .is_fullscreen(&w)
    );
    assert_eq!(
        h.states.borrow().last().cloned(),
        Some(vec![
            activated,
            ZwlrForeignToplevelHandleV1State::FULLSCREEN.0
        ])
    );

    handle.send_unset_fullscreen();
    t.roundtrip();
    assert!(
        !hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller()
            .is_fullscreen(&w)
    );
    assert_eq!(h.states.borrow().last().cloned(), Some(vec![activated]));

    handle.send_set_maximized();
    t.roundtrip();
    assert_eq!(
        h.states.borrow().last().cloned(),
        Some(vec![
            activated,
            ZwlrForeignToplevelHandleV1State::MAXIMIZED.0
        ])
    );

    handle.send_unset_maximized();
    t.roundtrip();
    assert_eq!(h.states.borrow().last().cloned(), Some(vec![activated]));
}

/// Binds every wl_output global, in announcement order (TestClient::bind
/// takes the first global of an interface only).
fn bind_outputs(t: &ToplevelTest) -> Vec<Sp<CcWlOutput>> {
    let (registry, globals) = t.registry();
    let outputs = globals
        .iter()
        .filter(|(_, interface, _)| interface == "wl_output")
        .map(|(name, _, version)| {
            CcWlOutput::new(
                registry
                    .send_bind(
                        *name,
                        &hyperwm_test_client::client::wayland::WL_OUTPUT_INTERFACE,
                        (*version).min(4),
                    )
                    .expect("bind wl_output"),
            )
        })
        .collect();
    t.roundtrip();
    std::mem::forget(registry);
    outputs
}

#[test]
fn wlr_handle_enters_the_output_of_the_window_monitor() {
    let t = ToplevelTest::new();
    let _output_global = OutputGlobal::new(&t.d.monitor);
    let outputs = bind_outputs(&t);
    assert_eq!(outputs.len(), 1);
    let output_id = outputs[0].proxy().unwrap().id();
    let _w = t.mapped("org.example.a", "A");

    // create_toplevel sends the window's monitor (send_monitor) at once
    let m = wlr_manager(&t);
    let (_, h) = m.handles.borrow()[0].clone();
    assert_eq!(*h.entered.borrow(), vec![output_id]);
    assert!(h.left.borrow().is_empty());

    // a second manager of the same client gets its own handle and enter
    let m2 = wlr_manager(&t);
    let (_, h2) = m2.handles.borrow()[0].clone();
    assert_eq!(*h2.entered.borrow(), vec![output_id]);

    // re-sending the same monitor is a no-op (the last monitor id)
    bus()
        .events
        .window
        .move_to_workspace
        .emit((_w.clone(), t.d.workspace.clone()));
    t.roundtrip();
    assert_eq!(*h.entered.borrow(), vec![output_id]);
    assert!(h.left.borrow().is_empty());
}

#[test]
fn wlr_handle_without_a_bound_output_gets_no_enter() {
    let t = ToplevelTest::new();
    let _output_global = OutputGlobal::new(&t.d.monitor);
    let _w = t.mapped("org.example.a", "A");
    let m = wlr_manager(&t);
    let (_, h) = m.handles.borrow()[0].clone();
    assert!(h.entered.borrow().is_empty());
}

#[test]
fn wlr_move_to_a_workspace_on_another_monitor_moves_the_output() {
    let t = ToplevelTest::new();
    let _output_a = OutputGlobal::new(&t.d.monitor);
    let other = window_support::test_monitor(
        "HEADLESS-2",
        hyperwm_utils::math::Vector2D::new(1920.0, 0.0),
        hyperwm_utils::math::Vector2D::new(1920.0, 1080.0),
    );
    // the previous monitor is looked up by id among the active monitors
    // (`monitor_state().query().id()`): both join the
    // monitor state as the monitor's connect handling would announce them. add() warps
    // the cursor to the first monitor, so it needs the pointer manager.
    let state = MonitorStateGuard::new();
    state.add(&[&t.d.monitor, &other]);
    for m in [&t.d.monitor, &other] {
        bus().events.monitor.added.emit(m.clone());
    }
    assert_eq!((t.d.monitor.id.get(), other.id.get()), (0, 1));
    focus_state().raw_monitor_focus(t.d.monitor.clone());
    let _output_b = OutputGlobal::new(&other);
    let ws2 = window_support::test_workspace(2, &other);
    let outputs = bind_outputs(&t);
    assert_eq!(outputs.len(), 2);
    let a_id = outputs[0].proxy().unwrap().id();
    let b_id = outputs[1].proxy().unwrap().id();
    let w = t.mapped("org.example.a", "A");
    let m = wlr_manager(&t);
    let (_, h) = m.handles.borrow()[0].clone();
    assert_eq!(*h.entered.borrow(), vec![a_id]);

    bus()
        .events
        .window
        .move_to_workspace
        .emit((w.clone(), ws2.clone()));
    t.roundtrip();
    assert_eq!(*h.left.borrow(), vec![a_id]);
    assert_eq!(*h.entered.borrow(), vec![a_id, b_id]);
}

/// Empties the monitor state (a thread-local, which also lists every monitor
/// a monitor.added event announces) when dropped, even on a failed
/// assertion: a monitor dropped while the thread's storage is torn down
/// aborts the test.
struct MonitorStateGuard;

impl MonitorStateGuard {
    fn new() -> MonitorStateGuard {
        MonitorStateGuard
    }

    /// `monitor_state().add()` of each monitor (numbered in order); add()
    /// warps the cursor to the first monitor, so the pointer manager exists
    /// during the calls.
    fn add(&self, monitors: &[&MonitorSp]) {
        hyperwm_compositor::pointer::pointer_manager::mgr().set(
            hyperwm_utils::memory::make_unique_cyclic(
                hyperwm_compositor::pointer::pointer_manager::PointerManager::new,
            ),
        );
        for m in monitors {
            hyperwm_compositor::state::monitor_state::monitor_state().add((*m).clone());
        }
        // the pointer manager's monitor.added listener reads the outputs'
        // backends, which test monitors do not have
        hyperwm_compositor::pointer::pointer_manager::mgr().reset();
    }
}

impl Drop for MonitorStateGuard {
    fn drop(&mut self) {
        hyperwm_compositor::state::monitor_state::monitor_state().finish();
        hyperwm_compositor::pointer::pointer_manager::mgr().reset();
    }
}

#[test]
fn wlr_set_fullscreen_on_an_output_fullscreens_the_window() {
    let t = ToplevelTest::new();
    let _output_global = OutputGlobal::new(&t.d.monitor);
    let outputs = bind_outputs(&t);
    let w = t.mapped("org.example.a", "A");
    let m = wlr_manager(&t);
    let (handle, h) = m.handles.borrow()[0].clone();

    // the output names the window's own monitor (fullscreen_monitor = its id)
    handle.send_set_fullscreen(Some(&outputs[0]));
    t.roundtrip();
    assert!(
        hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller()
            .is_fullscreen(&w)
    );
    assert!(w.monitor.get() == t.d.monitor);
    assert_eq!(
        h.states.borrow().last().cloned(),
        Some(vec![
            ZwlrForeignToplevelHandleV1State::ACTIVATED.0,
            ZwlrForeignToplevelHandleV1State::FULLSCREEN.0
        ])
    );
}

#[test]
fn override_redirect_windows_are_not_foreign_toplevels() {
    let t = ToplevelTest::new();
    let w = t.d.window_with(|b| {
        b.traits.borrow_mut().override_redirect = true;
        let mut m = b.metadata.borrow_mut();
        m.app_id = "org.example.menu".to_owned();
        m.title = "Menu".to_owned();
    });
    map(&w);
    // window_valid_for_foreign: mapped, but override-redirect
    let ext = ext_list(&t);
    let wlr = wlr_manager(&t);
    assert!(ext.handles.borrow().is_empty());
    assert!(wlr.handles.borrow().is_empty());

    // nor are their open, title or close events forwarded
    bus().events.window.open.emit(w.clone());
    bus().events.window.title.emit(w.clone());
    bus().events.window.close.emit(w.clone());
    t.roundtrip();
    assert!(ext.handles.borrow().is_empty());
    assert!(wlr.handles.borrow().is_empty());
}

#[test]
fn ext_workspace_monitor_change_moves_the_handle_between_groups() {
    let t = workspace_test();
    let _state = MonitorStateGuard::new();
    let other = window_support::test_monitor(
        "HEADLESS-2",
        hyperwm_utils::math::Vector2D::new(1920.0, 0.0),
        hyperwm_utils::math::Vector2D::new(1920.0, 1080.0),
    );
    other.id.set(1);
    let m = workspace_manager(&t);
    bus().events.monitor.added.emit(t.d.monitor.clone());
    bus().events.monitor.added.emit(other.clone());
    let ws2 = RegularWorkspace::create(
        WorkspaceNumberedId::new(2),
        t.d.monitor.clone(),
        String::new(),
        true,
    );
    t.roundtrip();
    let (_handle, l) = m.workspace(&t, &ws2);
    let (_ga, ga) = m.group(0);
    let (_gb, gb) = m.group(1);
    assert!(ga.entered.borrow().contains(&l.id.get()));
    assert!(!gb.entered.borrow().contains(&l.id.get()));

    // the workspace's monitor_changed: the old group's leave, the new group's
    // enter, and the coordinates of both groups again
    let coordinates = l.coordinates.borrow().len();
    ws2.monitor.set(other.downgrade());
    ws2.events.monitor_changed.emit(());
    t.roundtrip();
    assert_eq!(*ga.left.borrow(), vec![l.id.get()]);
    assert!(gb.entered.borrow().contains(&l.id.get()));
    assert_eq!(l.coordinates.borrow().len(), coordinates + 1);
    assert_eq!(l.coordinates.borrow().last().cloned(), Some(vec![2]));
}

#[test]
fn ext_workspace_assign_commit_moves_the_workspace_to_the_group_monitor() {
    let t = workspace_test();
    let other = window_support::test_monitor(
        "HEADLESS-2",
        hyperwm_utils::math::Vector2D::new(1920.0, 0.0),
        hyperwm_utils::math::Vector2D::new(1920.0, 1080.0),
    );
    // the placement controller finds monitors through the monitor state
    let state = MonitorStateGuard::new();
    state.add(&[&t.d.monitor, &other]);
    assert_eq!((t.d.monitor.id.get(), other.id.get()), (0, 1));
    focus_state().raw_monitor_focus(t.d.monitor.clone());
    let ws2 = RegularWorkspace::create(
        WorkspaceNumberedId::new(2),
        t.d.monitor.clone(),
        String::new(),
        true,
    );
    hyperwm_compositor::state::workspace::state::state().add(ws2.clone());
    let m = workspace_manager(&t);
    bus().events.monitor.added.emit(t.d.monitor.clone());
    bus().events.monitor.added.emit(other.clone());
    t.roundtrip();
    let (handle, _l) = m.workspace(&t, &ws2);
    let (group_b, _gb) = m.group(1);

    // assign is pending until commit
    handle.send_assign(&group_b);
    t.roundtrip();
    assert!(ws2.monitor.get() == t.d.monitor);

    m.manager.send_commit();
    t.roundtrip();
    assert!(ws2.monitor.get() == other);
}

#[test]
fn ext_workspace_group_announces_outputs_bound_later() {
    let t = workspace_test();
    let _state = MonitorStateGuard::new();
    // a monitor with a backend output: wl_output announces its binds
    // (output_bound) only for a live monitor
    let (monitor, protocol) =
        desktop_protocols_support::monitor_with_output("OUT-1", 1920.0, 1080.0);
    let _output_global = OutputGlobal {
        name: "OUT-1".to_owned(),
        _protocol: protocol,
    };
    let m = workspace_manager(&t);
    bus().events.monitor.added.emit(monitor.clone());
    t.roundtrip();
    let (_group, g) = m.group(0);
    assert!(g.outputs.borrow().is_empty());
    let dones = m.dones.get();

    // output_bound of the monitor's wl_output, for this client
    let outputs = bind_outputs(&t);
    t.roundtrip();
    assert_eq!(*g.outputs.borrow(), vec![outputs[0].proxy().unwrap().id()]);
    assert!(m.dones.get() > dones);
}

#[test]
fn ext_workspace_named_workspace_takes_the_coordinates_of_its_group() {
    let t = workspace_test();
    let _state = MonitorStateGuard::new();
    let m = workspace_manager(&t);
    // the group: a removed workspace resends the coordinates of its group
    bus().events.monitor.added.emit(t.d.monitor.clone());
    t.roundtrip();
    let (_h1, l1) = m.workspace(&t, &t.d.workspace);
    assert_eq!(l1.coordinates.borrow().last().cloned(), Some(vec![1]));

    // a named workspace in the group: not every workspace is numbered, so
    // nobody in the group gets coordinates
    let named = RegularWorkspace::create_named(
        t.d.monitor.clone(),
        "name:mail".to_owned(),
        "mail".to_owned(),
        true,
    );
    t.roundtrip();
    let (_h2, l2) = m.workspace(&t, &named);
    assert_eq!(l2.coordinates.borrow().last().cloned(), Some(vec![]));
    assert_eq!(l1.coordinates.borrow().last().cloned(), Some(vec![]));
    assert_eq!(
        l2.names.borrow().last().cloned(),
        Some(named.display_name())
    );

    // it goes: the others get their coordinates back (it is excluded)
    drop(named);
    t.roundtrip();
    assert_eq!(l2.removed.get(), 1);
    assert_eq!(l1.coordinates.borrow().last().cloned(), Some(vec![1]));
}

#[test]
fn ext_workspace_state_reports_an_urgent_window() {
    let t = workspace_test();
    let m = workspace_manager(&t);
    let urgent = t.mapped("org.example.a", "A");
    let _focused = t.mapped("org.example.b", "B");
    urgent.mark_urgent();
    assert!(t.d.workspace.has_urgent_window());

    let (_h, l) = m.workspace(&t, &t.d.workspace);
    t.d.workspace.events.active_changed.emit(());
    t.roundtrip();
    assert_eq!(
        l.states.borrow().last().cloned(),
        Some(ACTIVE | ExtWorkspaceHandleV1State::URGENT.0)
    );
}

const URGENT: u32 = ExtWorkspaceHandleV1State::URGENT.0;

#[test]
fn ext_workspace_marking_a_window_urgent_pushes_the_state() {
    let t = workspace_test();
    let m = workspace_manager(&t);
    let urgent = t.mapped("org.example.a", "A");
    let _focused = t.mapped("org.example.b", "B");
    let (_h, l) = m.workspace(&t, &t.d.workspace);
    assert_eq!(l.states.borrow().last().cloned(), Some(ACTIVE));
    let sent = l.states.borrow().len();
    let dones = m.dones.get();

    // no active_changed: the urgent change alone reaches the client
    urgent.mark_urgent();
    t.roundtrip();
    assert_eq!(
        l.states.borrow().last().cloned(),
        Some(ACTIVE | URGENT),
        "the client saw {:?}",
        l.states.borrow()
    );
    assert_eq!(l.states.borrow().len(), sent + 1);
    assert!(m.dones.get() > dones);

    // a second request changes nothing, so nothing is sent
    urgent.mark_urgent();
    t.roundtrip();
    assert_eq!(l.states.borrow().len(), sent + 1);
}

#[test]
fn ext_workspace_focusing_the_urgent_window_clears_the_flag() {
    let t = workspace_test();
    let m = workspace_manager(&t);
    let urgent = t.mapped("org.example.a", "A");
    let _focused = t.mapped("org.example.b", "B");
    let (_h, l) = m.workspace(&t, &t.d.workspace);
    urgent.mark_urgent();
    t.roundtrip();
    assert_eq!(l.states.borrow().last().cloned(), Some(ACTIVE | URGENT));
    let sent = l.states.borrow().len();

    focus_state().full_window_focus(urgent.clone(), 0, Sp::null(), false);
    t.roundtrip();
    assert!(!t.d.workspace.has_urgent_window());
    assert_eq!(l.states.borrow().last().cloned(), Some(ACTIVE));
    assert_eq!(l.states.borrow().len(), sent + 1);
}

#[test]
fn ext_workspace_closing_the_urgent_window_clears_the_flag() {
    let t = workspace_test();
    let m = workspace_manager(&t);
    let urgent = t.mapped("org.example.a", "A");
    let _focused = t.mapped("org.example.b", "B");
    let (_h, l) = m.workspace(&t, &t.d.workspace);
    urgent.mark_urgent();
    t.roundtrip();
    assert_eq!(l.states.borrow().last().cloned(), Some(ACTIVE | URGENT));

    unmap(&urgent);
    t.roundtrip();
    assert!(!t.d.workspace.has_urgent_window());
    assert_eq!(l.states.borrow().last().cloned(), Some(ACTIVE));
}

#[test]
fn ext_workspace_moving_the_urgent_window_moves_the_flag() {
    let t = workspace_test();
    let m = workspace_manager(&t);
    let ws2 = RegularWorkspace::create(
        WorkspaceNumberedId::new(2),
        t.d.monitor.clone(),
        String::new(),
        true,
    );
    t.roundtrip();
    let urgent = t.mapped("org.example.a", "A");
    let _focused = t.mapped("org.example.b", "B");
    let (_h1, l1) = m.workspace(&t, &t.d.workspace);
    let (_h2, l2) = m.workspace(&t, &ws2);
    urgent.mark_urgent();
    t.roundtrip();
    assert_eq!(l1.states.borrow().last().cloned(), Some(ACTIVE | URGENT));
    assert_eq!(l2.states.borrow().last().cloned(), Some(0));

    urgent.move_to_workspace(ws2.clone());
    t.roundtrip();
    assert_eq!(l1.states.borrow().last().cloned(), Some(ACTIVE));
    assert_eq!(l2.states.borrow().last().cloned(), Some(URGENT));
}

#[test]
fn ext_workspace_group_destroy_forgets_the_group() {
    let t = workspace_test();
    let _state = MonitorStateGuard::new();
    let m = workspace_manager(&t);
    bus().events.monitor.added.emit(t.d.monitor.clone());
    t.roundtrip();
    let (group, g) = m.group(0);
    group.send_destroy();
    t.roundtrip();
    assert!(t.d.client.server_client.get_object(g.id.get()).is_none());

    // a new workspace finds no group of this manager to enter
    let ws2 = RegularWorkspace::create(
        WorkspaceNumberedId::new(2),
        t.d.monitor.clone(),
        String::new(),
        true,
    );
    t.roundtrip();
    let (_h, l) = m.workspace(&t, &ws2);
    assert!(!g.entered.borrow().contains(&l.id.get()));
}
