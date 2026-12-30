// HyperWM tests of hyperwm-x11's connection against its fake X server
// (feature `fake-server`): the setup, the window manager's atoms in one round, properties with the core protocol's GetProperty semantics
// (offset, length, delete, type mismatch), the extensions the window manager
// queries and the events the server generates. Expected values come from the
// X Window System Protocol specification (GetProperty, predefined atoms) and
// the fake server's documented setup.

#![cfg(feature = "fake-server")]

use hyperwm_x11::XcbConnection;
use hyperwm_x11::atoms::{ATOM_NAMES, intern_all};
use hyperwm_x11::fake_server::{self, FakeXServer, Property};
use hyperwm_x11::x11rb::protocol::xproto::{self, AtomEnum, EventMask};
use hyperwm_x11::x11rb::protocol::{Event, Request, render, res, xfixes};

fn connect() -> (FakeXServer, XcbConnection) {
    let (server, fd) = FakeXServer::start();
    let conn = XcbConnection::connect_to_fd(fd);
    assert!(!conn.has_error(), "setup");
    (server, conn)
}

#[test]
fn setup_offers_one_screen_with_a_32_bit_visual() {
    let (_server, conn) = connect();
    let screen = conn.first_screen().expect("screen");
    assert_eq!(screen.root, fake_server::ROOT);
    assert_eq!(screen.root_visual, fake_server::ROOT_VISUAL);
    let depth32 = screen
        .allowed_depths
        .iter()
        .find(|d| d.depth == 32)
        .expect("depth 32");
    assert_eq!(depth32.visuals[0].visual_id, fake_server::ARGB_VISUAL);
    let id = conn.generate_id();
    assert_eq!(
        id & !fake_server::RESOURCE_ID_MASK,
        fake_server::RESOURCE_ID_BASE
    );
}

#[test]
fn atoms_are_interned_in_one_round_and_predefined_ones_keep_their_values() {
    let (server, conn) = connect();
    let mut failures = 0;
    let table = intern_all(&conn, |_| failures += 1);
    assert_eq!(failures, 0);
    assert_eq!(table.len(), 94);
    // X protocol appendix B: WM_HINTS 35, WM_SIZE_HINTS 41, WINDOW 33, PRIMARY 1
    assert_eq!(table["WM_HINTS"], 35);
    assert_eq!(table["WM_SIZE_HINTS"], 41);
    assert_eq!(table["WINDOW"], 33);
    assert_eq!(table["PRIMARY"], 1);
    for name in ATOM_NAMES {
        assert_ne!(table[name], 0, "{name}");
    }
    assert_eq!(
        conn.get_atom_name(table["CLIPBOARD"]).as_deref(),
        Some("CLIPBOARD")
    );
    let state = server.state();
    let interns = state.count(|r| matches!(r, Request::InternAtom(_)));
    assert_eq!(interns, 94);
}

#[test]
fn get_property_follows_the_protocol() {
    let (server, conn) = connect();
    let window = server.create_client_window(0, 0, 100, 100, false);
    let prop = server.atom("TEST_PROP");
    server.client_set_property(
        window,
        prop,
        Property::new8(u32::from(AtomEnum::STRING), b"abcdefgh"),
    );

    // offset 1 (4 bytes), length 1 (4 bytes): "efgh", nothing after
    let reply = conn
        .get_property(false, window, prop, u32::from(AtomEnum::ANY), 1, 1)
        .expect("reply");
    assert_eq!(reply.value, b"efgh");
    assert_eq!(reply.bytes_after, 0);
    assert_eq!(reply.format, 8);

    // a type mismatch returns the actual type and the size, no value
    let reply = conn
        .get_property(false, window, prop, u32::from(AtomEnum::ATOM), 0, 10)
        .expect("reply");
    assert_eq!(reply.type_, u32::from(AtomEnum::STRING));
    assert!(reply.value.is_empty());
    assert_eq!(reply.bytes_after, 8);

    // delete with nothing after removes the property
    let reply = conn
        .get_property(true, window, prop, u32::from(AtomEnum::ANY), 0, 100)
        .expect("reply");
    assert_eq!(reply.value, b"abcdefgh");
    let reply = conn
        .get_property(false, window, prop, u32::from(AtomEnum::ANY), 0, 100)
        .expect("reply");
    assert_eq!(reply.type_, 0);
    assert_eq!(reply.format, 0);
}

#[test]
fn extensions_are_present_in_the_versions_the_window_manager_needs() {
    let (_server, conn) = connect();
    assert!(
        conn.extension_information(xfixes::X11_EXTENSION_NAME)
            .is_some()
    );
    assert!(
        conn.extension_information(render::X11_EXTENSION_NAME)
            .is_some()
    );
    assert!(
        conn.extension_information(res::X11_EXTENSION_NAME)
            .is_some()
    );
    assert_eq!(
        conn.xfixes_query_version(6, 0),
        Some(fake_server::XFIXES_VERSION)
    );
    assert_eq!(conn.res_query_version(1, 2), Some(fake_server::RES_VERSION));
    let formats = conn.render_query_pict_formats().expect("formats");
    assert!(
        formats
            .formats
            .iter()
            .any(|f| f.depth == 32 && f.id == fake_server::ARGB32_PICT_FORMAT)
    );
}

#[test]
fn the_server_sends_the_events_of_the_root_substructure() {
    let (server, conn) = connect();
    let values = xproto::ChangeWindowAttributesAux::new()
        .event_mask(EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT);
    conn.change_window_attributes(fake_server::ROOT, &values);
    conn.flush();
    server.wait_idle();

    let window = server.create_client_window(5, 6, 7, 8, false);
    server.client_map(window);

    let mut events = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while events.len() < 2 && std::time::Instant::now() < deadline {
        if let Some((event, _)) = conn.poll_for_event() {
            events.push(event);
        }
    }
    assert!(
        matches!(&events[0], Event::CreateNotify(e) if e.window == window && e.x == 5 && e.height == 8)
    );
    assert!(matches!(&events[1], Event::MapRequest(e) if e.window == window));
}

#[test]
fn selection_owners_notify_xfixes_selectors() {
    let (server, conn) = connect();
    let clipboard = conn.intern_atom(false, b"CLIPBOARD").expect("atom");
    let window = conn.generate_id();
    conn.create_window(
        window,
        fake_server::ROOT,
        0,
        0,
        10,
        10,
        0,
        xproto::WindowClass::INPUT_OUTPUT,
        fake_server::ROOT_VISUAL,
        &xproto::CreateWindowAux::new(),
    );
    conn.xfixes_select_selection_input(
        window,
        clipboard,
        xfixes::SelectionEventMask::SET_SELECTION_OWNER,
    );
    conn.flush();
    server.wait_idle();

    let owner = server.create_client_window(0, 0, 1, 1, false);
    server.client_set_selection_owner(owner, clipboard);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        assert!(std::time::Instant::now() < deadline, "no XFIXES notify");
        if let Some((Event::XfixesSelectionNotify(e), _)) = conn.poll_for_event() {
            assert_eq!(e.owner, owner);
            assert_eq!(e.selection, clipboard);
            assert_eq!(e.window, window);
            break;
        }
    }
}
