// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Resource dispatch through generated-style wrappers, in the shape of a
// wl_compositor protocol implementation (surface resource and compositor
// protocol objects).

use hyperwm_proto_a::wl::wayland::{WL_SURFACE_INTERFACE, WlCallback, WlSurface, WlSurfaceError};
use hyperwm_proto_a::wl::{
    ArgKind, ArgSpec, Argument, Client, Display, DisplayError, Global, Interface, Message, Resource,
};
use hyperwm_proto_a::{Mut, Object, SignalT, Sp, Wp, global, make_shared_cyclic, make_unique};

// A raw interface table, to show the core API without generated code.
static WL_COMPOSITOR_INTERFACE: Interface = Interface {
    name: "wl_compositor",
    version: 6,
    requests: &[Message {
        name: "create_surface",
        since: 1,
        args: &[ArgSpec {
            name: "id",
            kind: ArgKind::NewId,
            nullable: false,
            interface: Some(&WL_SURFACE_INTERFACE),
        }],
        destructor: false,
    }],
    events: &[],
};

// --- surface resource (trimmed) ---------------------------------

#[derive(Default)]
struct SurfaceEvents {
    commit: SignalT<()>,
    destroy: SignalT<()>,
}

struct WlSurfaceResource {
    self_: Mut<Wp<WlSurfaceResource>>,
    resource: Sp<WlSurface>,
    pending_buffer: Mut<Option<Resource>>,
    frame_callbacks: Mut<Vec<Sp<WlCallback>>>,
    commits: Mut<u32>,
    events: SurfaceEvents,
}

impl Object for WlSurfaceResource {}

impl WlSurfaceResource {
    // Creates the surface resource around the generated wrapper.
    fn new(this: &Wp<WlSurfaceResource>, resource: Sp<WlSurface>) -> WlSurfaceResource {
        let s = WlSurfaceResource {
            self_: Mut::new(Wp::null()),
            resource,
            pending_buffer: Mut::new(None),
            frame_callbacks: Mut::new(Vec::new()),
            commits: Mut::new(0),
            events: SurfaceEvents::default(),
        };
        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource.set_destroy(move |_r| t.pin().destroy());
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| t.pin().destroy());

        let t = this.clone();
        s.resource.set_attach(move |r, buffer, x, y| {
            let this = t.pin();
            // version is 5 or higher, passing any non-zero x or y is a protocol violation
            if this.resource.version() >= 5 && (x != 0 || y != 0) {
                r.error(
                    u32::from(WlSurfaceError::INVALID_OFFSET),
                    "attach x and y must be 0 since version 5",
                );
                return;
            }
            this.pending_buffer.set(buffer.cloned());
        });

        let t = this.clone();
        s.resource.set_frame(move |r, id| {
            let this = t.pin();
            let Some(client) = r.client() else { return };
            this.frame_callbacks.push(WlCallback::new(&client, 1, id));
        });

        let t = this.clone();
        s.resource.set_commit(move |_r| {
            let this = t.pin();
            this.commits.set(this.commits.get() + 1);
            this.events.commit.emit(());
            // Send frame done right away (the real code waits for a frame).
            for callback in this.frame_callbacks.snapshot() {
                callback.send_done(this.commits.get());
            }
            this.frame_callbacks.clear();
        });

        s
    }

    fn good(&self) -> bool {
        self.resource.valid() && self.resource.resource().is_some()
    }

    fn destroy(&self) {
        self.events.destroy.emit(());
        proto_compositor().destroy_resource(self);
    }

    // Finds the surface resource of a protocol resource.
    fn from_resource(resource: &Resource) -> Sp<WlSurfaceResource> {
        let wrapper = WlSurface::from_resource(resource);
        if wrapper.is_null() {
            return Sp::null();
        }
        wrapper
            .data::<Wp<WlSurfaceResource>>()
            .map(|w| w.lock())
            .unwrap_or_default()
    }
}

// --- compositor protocol (trimmed) ------------------------------

struct CompositorProtocol {
    surfaces: Mut<Vec<Sp<WlSurfaceResource>>>,
    new_surface: SignalT<Sp<WlSurfaceResource>>,
}

impl Object for CompositorProtocol {}

impl CompositorProtocol {
    fn bind_manager(&self, client: &Client, version: u32, id: u32) {
        let Some(resource) = Resource::create(client, &WL_COMPOSITOR_INTERFACE, version, id) else {
            return;
        };
        resource.set_dispatcher(|r, opcode, args| {
            if opcode != 0 {
                return;
            }
            let Some(Argument::NewId(id)) = args.into_iter().next() else {
                return;
            };
            let Some(client) = r.client() else { return };
            proto_compositor().create_surface(&client, r.version(), id);
        });
    }

    fn create_surface(&self, client: &Client, version: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            WlSurfaceResource::new(this, WlSurface::new(client, version, id))
        });
        if !resource.good() {
            return;
        }
        resource.self_.set(resource.downgrade());
        self.surfaces.push(resource.clone());
        self.new_surface.emit(resource);
    }

    fn destroy_resource(&self, surface: &WlSurfaceResource) {
        self.surfaces.erase_if(|s| s.points_to(surface));
    }
}

global!(G_PROTO_COMPOSITOR, proto_compositor: CompositorProtocol);

// --- helpers ---------------------------------------------------------------

struct Setup {
    display: Display,
    client: Client,
    _global: Global,
}

fn setup() -> Setup {
    G_PROTO_COMPOSITOR.with(|g| {
        g.set(make_unique(CompositorProtocol {
            surfaces: Mut::new(Vec::new()),
            new_surface: SignalT::new(),
        }))
    });
    let display = Display::create();
    let global = Global::create(
        &display,
        &WL_COMPOSITOR_INTERFACE,
        6,
        |client, version, id| proto_compositor().bind_manager(client, version, id),
    )
    .expect("global");
    let client = display.create_client();
    // wl_display.get_registry(2), wl_registry.bind(1, "wl_compositor", 6, 3)
    client.dispatch_request(1, 1, vec![Argument::NewId(2)]);
    client.dispatch_request(
        2,
        0,
        vec![
            Argument::Uint(1),
            Argument::Str(Some("wl_compositor".into())),
            Argument::Uint(6),
            Argument::NewId(3),
        ],
    );
    Setup {
        display,
        client,
        _global: global,
    }
}

fn event_names(client: &Client) -> Vec<String> {
    client
        .take_events()
        .into_iter()
        .map(|e| {
            let args: Vec<String> = e
                .args
                .iter()
                .map(|a| match a {
                    Argument::Uint(v) => v.to_string(),
                    Argument::Int(v) => v.to_string(),
                    Argument::Str(s) => s.clone().unwrap_or_default(),
                    other => format!("{other:?}"),
                })
                .collect();
            format!(
                "{}#{}.{}({})",
                e.interface,
                e.object_id,
                e.event,
                args.join(", ")
            )
        })
        .collect()
}

#[test]
fn dispatch_registry_and_bind() {
    let s = setup();
    assert_eq!(
        event_names(&s.client),
        vec!["wl_registry#2.global(1, wl_compositor, 6)"]
    );
    assert!(
        s.client
            .get_object(3)
            .is_some_and(|r| r.class() == "wl_compositor")
    );
    assert_eq!(s.client.error(), None);
    assert_eq!(s.display.clients().len(), 1);
}

#[test]
fn dispatch_display_sync() {
    let s = setup();
    s.client.take_events();
    s.display.next_serial();
    s.client.dispatch_request(1, 0, vec![Argument::NewId(9)]);
    assert_eq!(
        event_names(&s.client),
        vec!["wl_callback#9.done(1)", "wl_display#1.delete_id(9)"]
    );
    assert!(s.client.get_object(9).is_none());
}

#[test]
fn dispatch_surface_lifecycle() {
    let s = setup();
    s.client.take_events();
    let created = Mut::new(0u32);
    let created = std::rc::Rc::new(created);
    let c = created.clone();
    let _new_surface = proto_compositor()
        .new_surface
        .listen(move |_| c.set(c.get() + 1));

    // wl_compositor.create_surface(4)
    s.client.dispatch_request(3, 0, vec![Argument::NewId(4)]);
    assert_eq!(created.get(), 1);
    let surface_resource = s.client.get_object(4).expect("wl_surface");
    let surface = WlSurfaceResource::from_resource(&surface_resource);
    assert!(surface.valid());

    // attach(null, 0, 0), frame(5), commit
    s.client.dispatch_request(
        4,
        1,
        vec![Argument::Object(None), Argument::Int(0), Argument::Int(0)],
    );
    s.client.dispatch_request(4, 3, vec![Argument::NewId(5)]);
    s.client.dispatch_request(4, 4, vec![]);
    assert_eq!(surface.commits.get(), 1);
    assert_eq!(
        event_names(&s.client),
        vec!["wl_callback#5.done(1)", "wl_display#1.delete_id(5)"]
    );

    // attach with an offset on version 6 is a protocol error.
    s.client.dispatch_request(
        4,
        1,
        vec![Argument::Object(None), Argument::Int(1), Argument::Int(0)],
    );
    let error = s.client.error().expect("protocol error");
    assert_eq!(
        (error.object_id, error.code),
        (4, u32::from(WlSurfaceError::INVALID_OFFSET))
    );
}

#[test]
fn dispatch_destroy_request_destroys_owner_during_handler() {
    let s = setup();
    s.client.dispatch_request(3, 0, vec![Argument::NewId(4)]);
    s.client.take_events();
    let surface = WlSurfaceResource::from_resource(&s.client.get_object(4).unwrap());
    let destroyed = std::rc::Rc::new(Mut::new(false));
    let d = destroyed.clone();
    let _l = surface.events.destroy.listen(move |_| d.set(true));
    let weak = surface.downgrade();
    drop(surface);
    let objects_before = s.client.object_count();

    // wl_surface.destroy: the handler erases the last owner of the
    // surface resource (and so of the generated wrapper) while both run.
    s.client.dispatch_request(4, 0, vec![]);

    assert!(destroyed.get());
    assert!(!weak.valid());
    assert!(proto_compositor().surfaces.is_empty());
    assert!(s.client.get_object(4).is_none());
    assert_eq!(s.client.object_count(), objects_before - 1);
    assert_eq!(event_names(&s.client), vec!["wl_display#1.delete_id(4)"]);
}

#[test]
fn dispatch_client_disconnect_runs_on_destroy() {
    let s = setup();
    s.client.dispatch_request(3, 0, vec![Argument::NewId(4)]);
    let surface = WlSurfaceResource::from_resource(&s.client.get_object(4).unwrap());
    let wrapper = surface.resource.clone();
    drop(surface);
    s.client.destroy();
    // onDestroy fired: the owner removed itself; the wrapper lost its resource.
    assert!(proto_compositor().surfaces.is_empty());
    assert!(wrapper.resource().is_none());
    assert_eq!(s.client.object_count(), 0);
    assert!(s.display.clients().is_empty());
    // Events on a detached wrapper are dropped, because the wrapper has no resource.
    drop(wrapper);
}

#[test]
fn dispatch_validation_errors() {
    let s = setup();
    s.client.dispatch_request(3, 7, vec![]);
    let error = s.client.error().expect("invalid method");
    assert_eq!(error.code, DisplayError::InvalidMethod as u32);

    let s = setup();
    s.client.dispatch_request(3, 0, vec![Argument::Int(4)]);
    assert_eq!(
        s.client.error().map(|e| e.code),
        Some(DisplayError::InvalidMethod as u32)
    );

    let s = setup();
    s.client.dispatch_request(3, 0, vec![Argument::NewId(4)]);
    // attach(buffer = wl_compositor object): wrong interface.
    let compositor = s.client.get_object(3);
    s.client.dispatch_request(
        4,
        1,
        vec![
            Argument::Object(compositor),
            Argument::Int(0),
            Argument::Int(0),
        ],
    );
    assert_eq!(
        s.client.error().map(|e| e.code),
        Some(DisplayError::InvalidMethod as u32)
    );

    let s = setup();
    s.client.dispatch_request(42, 0, vec![]);
    assert_eq!(
        s.client.error().map(|e| e.code),
        Some(DisplayError::InvalidObject as u32)
    );

    let s = setup();
    // bind with a version above the global's.
    s.client.dispatch_request(
        2,
        0,
        vec![
            Argument::Uint(1),
            Argument::Str(Some("wl_compositor".into())),
            Argument::Uint(7),
            Argument::NewId(8),
        ],
    );
    assert_eq!(s.client.error().map(|e| e.object_id), Some(2));
}
