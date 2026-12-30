// Resource dispatch through generated-style code: wl_display/wl_registry handled
// by the core, wl_compositor/wl_surface by the protocol implementation on top of the
// scanner-shaped wrappers.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use hyperwm_design_proto_b::generated::wayland;
use hyperwm_design_proto_b::protocols::core::compositor::{PROTO_COMPOSITOR, WlCompositorProtocol, WlSurfaceResource};
use hyperwm_design_proto_b::server::core_protocol::{WL_DISPLAY_DELETE_ID, WL_DISPLAY_ERROR, WL_REGISTRY_GLOBAL};
use hyperwm_design_proto_b::server::{Client, Display, DisplayError, RawArgument, SentEvent};

const REGISTRY_ID: u32 = 2;
const COMPOSITOR_ID: u32 = 3;

fn uint(arg: &RawArgument) -> u32 {
    match arg {
        RawArgument::Uint(v) => *v,
        other => panic!("expected uint, got {other:?}"),
    }
}

fn setup() -> (Display, Client) {
    let display = Display::create();
    PROTO_COMPOSITOR.set(WlCompositorProtocol::new(&display, &wayland::WL_COMPOSITOR_INTERFACE, 6, "WLCompositor"));
    let client = display.create_client();
    (display, client)
}

/// get_registry + bind wl_compositor, as a client does on startup.
fn bind_compositor(client: &Client) {
    client.inject_request(1, 1, vec![RawArgument::NewId(REGISTRY_ID)]);
    let events = client.take_sent_events();
    let global = events.iter().find(|e| e.object_id == REGISTRY_ID && e.opcode == WL_REGISTRY_GLOBAL).expect("wl_compositor is announced");
    let name = uint(&global.args[0]);
    assert!(matches!(&global.args[1], RawArgument::Str(Some(s)) if s == "wl_compositor"));
    assert_eq!(uint(&global.args[2]), 6);

    client.inject_request(
        REGISTRY_ID,
        0,
        vec![RawArgument::Uint(name), RawArgument::Str(Some("wl_compositor".to_owned())), RawArgument::Uint(6), RawArgument::NewId(COMPOSITOR_ID)],
    );
    assert!(client.protocol_error().is_none());
}

fn create_surface(client: &Client, id: u32) -> Rc<WlSurfaceResource> {
    client.inject_request(COMPOSITOR_ID, 0, vec![RawArgument::NewId(id)]);
    let resource = client.get_object(id).expect("surface resource exists");
    WlSurfaceResource::from_resource(&resource).expect("from_resource finds the owner")
}

fn deleted_ids(events: &[SentEvent]) -> Vec<u32> {
    events.iter().filter(|e| e.object_id == 1 && e.opcode == WL_DISPLAY_DELETE_ID).map(|e| uint(&e.args[0])).collect()
}

#[test]
fn dispatch_create_surface_emits_new_surface() {
    let (_display, client) = setup();
    let seen = Rc::new(Cell::new(0));
    let s = seen.clone();
    let _listener = PROTO_COMPOSITOR.get().events.new_surface.listen(move |surface| {
        assert!(surface.good());
        s.set(s.get() + 1);
    });

    bind_compositor(&client);
    let surface = create_surface(&client, 4);
    assert_eq!(seen.get(), 1);
    assert_eq!(surface.id(), 4);
    assert_eq!(PROTO_COMPOSITOR.get().surface_count(), 1);
}

#[test]
fn dispatch_destroy_request_erases_owner_during_its_own_handler() {
    let (_display, client) = setup();
    bind_compositor(&client);
    let surface = create_surface(&client, 4);
    let weak: Weak<WlSurfaceResource> = Rc::downgrade(&surface);

    let destroyed = Rc::new(Cell::new(0));
    let d = destroyed.clone();
    let _listener = surface.events.destroy.listen(move |_| d.set(d.get() + 1));
    drop(surface);

    // wl_surface.destroy -> destroy() -> the compositor protocol destroys the resource:
    // the owner (and with it the wrapper running the handler) is released inside
    // the handler; the wrapper lives until dispatch returns, then destroys the
    // wl_resource.
    client.inject_request(4, 0, vec![]);

    assert!(weak.upgrade().is_none());
    // destroy() emits once, dropping the surface resource emits again.
    assert_eq!(destroyed.get(), 2);
    assert_eq!(PROTO_COMPOSITOR.get().surface_count(), 0);
    assert!(client.get_object(4).is_none());
    assert_eq!(deleted_ids(&client.take_sent_events()), vec![4]);
}

#[test]
fn dispatch_client_disconnect_runs_on_destroy() {
    let (_display, client) = setup();
    bind_compositor(&client);
    let weak = Rc::downgrade(&create_surface(&client, 4));
    let weak_second = Rc::downgrade(&create_surface(&client, 5));
    assert_eq!(PROTO_COMPOSITOR.get().surface_count(), 2);

    client.destroy();

    assert!(weak.upgrade().is_none());
    assert!(weak_second.upgrade().is_none());
    assert_eq!(PROTO_COMPOSITOR.get().surface_count(), 0);
    assert!(client.get_object(4).is_none());
}

#[test]
fn dispatch_frame_callbacks_done_and_deleted() {
    let (_display, client) = setup();
    bind_compositor(&client);
    let surface = create_surface(&client, 4);

    client.inject_request(4, 3, vec![RawArgument::NewId(7)]); // frame
    client.inject_request(4, 6, vec![]); // commit
    client.take_sent_events();

    surface.frame(1234);
    let events = client.take_sent_events();
    let done = events.iter().find(|e| e.object_id == 7).expect("wl_callback.done was sent");
    assert_eq!(done.interface, "wl_callback");
    assert_eq!(uint(&done.args[0]), 1234);
    assert_eq!(deleted_ids(&events), vec![7]);
    assert!(client.get_object(7).is_none());
}

#[test]
fn dispatch_protocol_error_from_handler() {
    let (_display, client) = setup();
    bind_compositor(&client);
    let _surface = create_surface(&client, 4);

    // attach with a non-zero offset on a version >= 5 surface.
    client.inject_request(4, 1, vec![RawArgument::Object(0), RawArgument::Int(1), RawArgument::Int(0)]);
    let error = client.protocol_error().expect("error posted");
    assert_eq!(error.object_id, 4);
    assert_eq!(error.code, u32::from(wayland::WlSurfaceError::INVALID_OFFSET));
    let events = client.take_sent_events();
    assert!(events.iter().any(|e| e.object_id == 1 && e.opcode == WL_DISPLAY_ERROR));
}

#[test]
fn dispatch_core_validates_before_generated_code() {
    let (_display, client) = setup();
    client.inject_request(42, 0, vec![]);
    let error = client.protocol_error().expect("invalid object");
    assert_eq!(error.code, DisplayError::INVALID_OBJECT.0);

    let (_display, client) = setup();
    bind_compositor(&client);
    client.inject_request(COMPOSITOR_ID, 9, vec![]);
    assert_eq!(client.protocol_error().expect("invalid method").code, DisplayError::INVALID_METHOD.0);

    let (_display, client) = setup();
    bind_compositor(&client);
    client.inject_request(COMPOSITOR_ID, 0, vec![RawArgument::Int(1)]);
    assert_eq!(client.protocol_error().expect("bad argument type").code, DisplayError::INVALID_METHOD.0);
}

#[test]
fn dispatch_display_sync_answers_with_serial() {
    let (display, client) = setup();
    let serial = display.next_serial();
    client.inject_request(1, 0, vec![RawArgument::NewId(9)]);
    let events = client.take_sent_events();
    let done = events.iter().find(|e| e.object_id == 9).expect("wl_callback.done");
    assert_eq!(uint(&done.args[0]), serial);
    assert_eq!(deleted_ids(&events), vec![9]);
}

#[test]
fn dispatch_events_respect_bound_version() {
    let (_display, client) = setup();
    bind_compositor(&client);
    let v6 = wayland::WlSurface::new(&client, 6, 20);
    let v1 = wayland::WlSurface::new(&client, 1, 21);
    client.take_sent_events();

    v6.send_preferred_buffer_scale(2);
    v1.send_preferred_buffer_scale(2); // since 6: dropped for a v1 object
    let events = client.take_sent_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].object_id, 20);
}
