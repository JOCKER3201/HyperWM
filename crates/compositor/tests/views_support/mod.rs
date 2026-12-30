// HyperWM test support (owner: the unit views of
// fleet Desktop; docs/DESKTOP.md): the in-process compositor of the views'
// tests. A display with `G_COMPOSITOR`, the event loop manager, a fresh event
// bus, the stage-2 managers the views reach as their contract stubs, every
// option at its default, the globals of wl_compositor, wl_subcompositor,
// fractional scale, layer shell and xdg shell, monitors with a fake output,
// and a client of hyperwm-test-client over a socketpair. Nothing touches the
// user's session, $XDG_RUNTIME_DIR or /tmp.

// Each test target uses part of the support.
#![allow(dead_code, unused_imports)]

pub use std::cell::{Cell, RefCell};
pub use std::collections::HashMap;
pub use std::rc::Rc;

pub use hyperwm_backend::backend::backend::IBackendImplementation;
pub use hyperwm_backend::backend::misc::DrmFormat;
pub use hyperwm_backend::output::output::{IOutput, OutputBase};
pub use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
pub use hyperwm_compositor::config::typed_values::from_generic_value;
pub use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
pub use hyperwm_compositor::desktop::desktop_types::{LayerSurfaceSp, MonitorSp, ViewSp};
pub use hyperwm_compositor::desktop::reserved::reserved_area::ReservedDynamicType;
pub use hyperwm_compositor::desktop::state::focus_state::focus_state;
pub use hyperwm_compositor::desktop::state::layer_state::layer_state;
pub use hyperwm_compositor::desktop::state::other_view_state::other_view_state;
pub use hyperwm_compositor::desktop::state::window_state::window_state;
pub use hyperwm_compositor::desktop::view::focusable::focus_block_reasons::FocusBlockReasons;
pub use hyperwm_compositor::desktop::view::focusable::focusable::IFocusable;
pub use hyperwm_compositor::desktop::view::layer_surface::{
    LayerAlpha, LayerFlags, LayerSurface, valid_mapped,
};
pub use hyperwm_compositor::desktop::view::popup::{Popup, PopupAlpha};
pub use hyperwm_compositor::desktop::view::session_lock::SessionLock;
pub use hyperwm_compositor::desktop::view::subsurface::Subsurface;
pub use hyperwm_compositor::desktop::view::surface_tree::popup_owner::IPopupOwner;
pub use hyperwm_compositor::desktop::view::surface_tree::subsurface_owner::ISubsurfaceOwner;
pub use hyperwm_compositor::desktop::view::types::alpha_modifiable::{
    AlphaModifiableProp, IAlphaModifiable,
};
pub use hyperwm_compositor::desktop::view::types::geometric::{GeometricValueType, IGeometric};
pub use hyperwm_compositor::desktop::view::types::geometric_movable_static::GeometricMovableStatic;
pub use hyperwm_compositor::desktop::view::types::geometric_static::GeometricStatic;
pub use hyperwm_compositor::desktop::view::view::{IView, ViewType};
pub use hyperwm_compositor::desktop::view::wl_surface::WlSurface;
pub use hyperwm_compositor::event::event_bus::{bus, reset_bus};
pub use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
pub use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
pub use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
pub use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
pub use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
pub use hyperwm_compositor::managers::token_manager::{G_TOKEN_MANAGER, TokenManager};
pub use hyperwm_compositor::output::monitor::Monitor;
pub use hyperwm_compositor::pointer::pointer_manager::{self, PointerManager};
pub use hyperwm_compositor::protocols::core::compositor::{
    PROTO_COMPOSITOR, WlCompositorProtocol, WlSurfaceResource,
};
pub use hyperwm_compositor::protocols::core::subcompositor::{
    PROTO_SUBCOMPOSITOR, WlSubcompositorProtocol,
};
pub use hyperwm_compositor::protocols::fractional_scale::{
    FractionalScaleProtocol, PROTO_FRACTIONAL,
};
pub use hyperwm_compositor::protocols::layer_shell::{
    LayerShellProtocol, LayerShellResource, PROTO_LAYER_SHELL,
};
pub use hyperwm_compositor::protocols::xdg_shell::{PROTO_XDG_SHELL, XdgShellProtocol};
pub use hyperwm_compositor::render::renderer::{apply_exclusive, arrange_layers_for_monitor};
pub use hyperwm_compositor::render::texture::{ITexture, TextureBase};
pub use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
pub use hyperwm_config::config_value::{ConfigSlotRef, flush_caches, set_populate_hook};
pub use hyperwm_protocols as server;
pub use hyperwm_test_client::client::wayland::{
    CcWlCompositor, CcWlSubcompositor, CcWlSubsurface, CcWlSurface,
};
pub use hyperwm_test_client::client::wlr_layer_shell_unstable_v1::{
    CcZwlrLayerShellV1, CcZwlrLayerSurfaceV1, ZwlrLayerShellV1Layer, ZwlrLayerSurfaceV1Anchor,
    ZwlrLayerSurfaceV1KeyboardInteractivity,
};
pub use hyperwm_test_client::client::xdg_shell::{
    CcXdgPopup, CcXdgPositioner, CcXdgSurface, CcXdgWmBase,
};
pub use hyperwm_test_client::client::{
    wayland as client_wayland, wlr_layer_shell_unstable_v1 as client_layer, xdg_shell as client_xdg,
};
pub use hyperwm_test_client::harness::TestClient;
pub use hyperwm_utils::animation::IBaseAnimatedVariable;
pub use hyperwm_utils::math::{CBox, Region, Vector2D};
pub use hyperwm_utils::memory::{Object, Sp, make_shared, make_unique, make_unique_cyclic};
pub use hyperwm_utils::signal::ListenerHandle;
pub use hyperwm_utils::upcast;
pub use hyperwm_wayland_server::Display;

pub const TOP: u32 = 1;
pub const BOTTOM: u32 = 2;
pub const LEFT: u32 = 4;
pub const RIGHT: u32 = 8;

// ---------------------------------------------------------------------------
// Fakes
// ---------------------------------------------------------------------------

pub struct FakeTexture {
    pub base: TextureBase,
}

impl Object for FakeTexture {}
hyperwm_utils::impl_castable!(FakeTexture: dyn ITexture);

impl ITexture for FakeTexture {
    fn texture_base(&self) -> &TextureBase {
        &self.base
    }

    fn update(&self, _drm_format: u32, _pixels: *mut u8, _stride: u32, _damage: &Region) {}
}

pub fn fake_texture() -> Sp<dyn ITexture> {
    upcast!(
        make_shared(FakeTexture {
            base: TextureBase::default()
        }),
        dyn ITexture
    )
}

/// An output that is never committed.
pub struct FakeOutput {
    pub base: OutputBase,
}

impl Object for FakeOutput {}
hyperwm_utils::impl_castable!(FakeOutput: dyn IOutput);

impl IOutput for FakeOutput {
    fn output_base(&self) -> &OutputBase {
        &self.base
    }

    fn commit(&self) -> bool {
        false
    }

    fn test(&self) -> bool {
        false
    }

    fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        Sp::null()
    }

    fn get_render_formats(&self) -> Vec<DrmFormat> {
        Vec::new()
    }

    fn pending_page_flip(&self) -> bool {
        false
    }

    fn pending_idle_frame(&self) -> bool {
        false
    }
}

/// A 1920x1080 monitor at `pos`, added to the monitor state.
pub fn add_monitor(name: &str, id: i64, pos: Vector2D) -> MonitorSp {
    let output = make_shared(FakeOutput {
        base: OutputBase::default(),
    });
    output.base.name.set(name.to_owned());
    let monitor = make_shared(Monitor::new(upcast!(output, dyn IOutput)));
    monitor.self_.set(monitor.downgrade());
    monitor.id.set(id);
    monitor.name.set(name.to_owned());
    monitor.enabled.set(true);
    monitor.position.set(pos);
    let size = Vector2D::new(1920.0, 1080.0);
    monitor.size.set(size);
    monitor.pixel_size.set(size);
    monitor.transformed_size.set(size);
    monitor.scale.set(1.0);
    monitor_state().add(monitor.clone());
    // the monitor's connect handling announces it (the monitor state then lists it as
    // active)
    bus().events.monitor.added.emit(monitor.clone());
    monitor
}

/// The monitor's logical box minus its reserved areas
/// (the reserved area applied to the logical box).
pub fn usable(monitor: &MonitorSp) -> CBox {
    monitor.reserved_area.borrow().apply(&monitor.logical_box())
}

/// The texture switch, the size and the listener of [`texture_control`].
pub type TextureControl = (
    Rc<Cell<Option<bool>>>,
    Rc<Cell<Option<Vector2D>>>,
    ListenerHandle,
);

/// Sets the surface's current texture (and, when given, its size) on every
/// commit, before the role's commit handler runs (as the renderer would for
/// a buffer).
pub fn texture_control(surface: &Sp<WlSurfaceResource>) -> TextureControl {
    let flag = Rc::new(Cell::new(None));
    let size = Rc::new(Cell::new(None));
    let f = flag.clone();
    let sz = size.clone();
    let w = surface.downgrade();
    let listener = surface.events.commit.listen(move |_| {
        let surface = w.pin();
        match f.get() {
            Some(true) => surface.current.borrow_mut().texture = fake_texture(),
            Some(false) => surface.current.borrow_mut().texture = Sp::null(),
            None => {}
        }
        if let Some(size) = sz.get() {
            let mut current = surface.current.borrow_mut();
            current.size = size;
            current.buffer_size = size;
        }
    });
    (flag, size, listener)
}

/// Every option at its default, as the configuration manager registers
/// them (`all_config_values()` through the typed value types).
pub fn install_config_defaults() {
    let defaults: HashMap<String, ConfigSlotRef> = all_config_values()
        .iter()
        .map(|v| (v.name().to_string(), from_generic_value(v).slot()))
        .collect();
    set_populate_hook(Some(Rc::new(move |name: &str| defaults.get(name).cloned())));
    flush_caches();
}

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

pub struct Views {
    pub display: Display,
    pub client: TestClient,
    pub compositor: Sp<CcWlCompositor>,
    pub subcompositor: Sp<CcWlSubcompositor>,
    pub layer_shell: Sp<CcZwlrLayerShellV1>,
    pub wm_base: Sp<CcXdgWmBase>,
}

/// A client surface with its server resource and a texture switch.
pub struct Surf {
    pub surface: Sp<CcWlSurface>,
    pub server: Sp<WlSurfaceResource>,
    pub texture: Rc<Cell<Option<bool>>>,
    pub size: Rc<Cell<Option<Vector2D>>>,
    pub _texture_listener: ListenerHandle,
}

/// A layer surface: the client objects, the protocol resource and the view.
pub struct Layer {
    pub layer_surface: Sp<CcZwlrLayerSurfaceV1>,
    pub server: Sp<LayerShellResource>,
    pub surf: Surf,
    pub configures: Rc<RefCell<Vec<(u32, u32, u32)>>>,
}

impl Layer {
    pub fn view(&self) -> LayerSurfaceSp {
        LayerSurface::from_view(self.surf.server.desktop_surface.pin().view())
    }
}

/// An xdg popup of a layer surface.
pub struct ClientPopup {
    pub popup: Sp<CcXdgPopup>,
    pub xdg: Sp<CcXdgSurface>,
    pub surf: Surf,
    pub configures: Rc<RefCell<Vec<u32>>>,
}

impl Views {
    pub fn new() -> Views {
        reset_bus();
        // the layer state listens for new views from the start (the compositor
        // creates it before any client connects)
        let _ = layer_state();
        let _ = window_state();
        let _ = other_view_state();
        install_config_defaults();
        let display = Display::create().expect("display");
        let comp = Compositor::new(true);
        comp.wl_display.set(Some(display.clone()));
        comp.wl_event_loop.set(Some(display.get_event_loop()));
        G_COMPOSITOR.set(make_unique(comp));
        let event_loop = display.get_event_loop();
        G_EVENT_LOOP_MANAGER.set(make_unique_cyclic(|this| {
            EventLoopManager::new(this, &display, &event_loop)
        }));
        G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        G_INPUT_MANAGER.set(make_unique(InputManager::new()));
        G_SESSION_LOCK_MANAGER.set(make_unique(SessionLockManager::new()));
        G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
        G_TOKEN_MANAGER.set(make_unique(TokenManager::default()));
        pointer_manager::mgr().set(make_unique_cyclic(PointerManager::new));
        PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
            WlCompositorProtocol::new(
                this,
                &server::wayland::WL_COMPOSITOR_INTERFACE,
                6,
                "WLCompositor",
            )
        }));
        PROTO_SUBCOMPOSITOR.set(make_unique_cyclic(|this| {
            WlSubcompositorProtocol::new(
                this,
                &server::wayland::WL_SUBCOMPOSITOR_INTERFACE,
                1,
                "WLSubcompositor",
            )
        }));
        PROTO_FRACTIONAL.set(make_unique_cyclic(|this| {
            FractionalScaleProtocol::new(
                this,
                &server::fractional_scale_v1::WP_FRACTIONAL_SCALE_MANAGER_V1_INTERFACE,
                1,
                "FractionalScale",
            )
        }));
        PROTO_LAYER_SHELL.set(make_unique_cyclic(|this| {
            LayerShellProtocol::new(
                this,
                &server::wlr_layer_shell_unstable_v1::ZWLR_LAYER_SHELL_V1_INTERFACE,
                5,
                "LayerShell",
            )
        }));
        PROTO_XDG_SHELL.set(make_unique_cyclic(|this| {
            XdgShellProtocol::new(
                this,
                &server::xdg_shell::XDG_WM_BASE_INTERFACE,
                7,
                "XDGShell",
            )
        }));

        let client = TestClient::connect(&display);
        let (registry, globals) = client.globals(&display);
        let compositor = CcWlCompositor::new(TestClient::bind(
            &registry,
            &globals,
            &client_wayland::WL_COMPOSITOR_INTERFACE,
            6,
        ));
        let subcompositor = CcWlSubcompositor::new(TestClient::bind(
            &registry,
            &globals,
            &client_wayland::WL_SUBCOMPOSITOR_INTERFACE,
            1,
        ));
        let layer_shell = CcZwlrLayerShellV1::new(TestClient::bind(
            &registry,
            &globals,
            &client_layer::ZWLR_LAYER_SHELL_V1_INTERFACE,
            5,
        ));
        let wm_base = CcXdgWmBase::new(TestClient::bind(
            &registry,
            &globals,
            &client_xdg::XDG_WM_BASE_INTERFACE,
            7,
        ));
        let v = Views {
            display,
            client,
            compositor,
            subcompositor,
            layer_shell,
            wm_base,
        };
        v.roundtrip();
        v
    }

    pub fn roundtrip(&self) {
        self.client.roundtrip(&self.display);
    }

    pub fn surface(&self) -> Surf {
        let surface = CcWlSurface::new(
            self.compositor
                .send_create_surface()
                .expect("create_surface"),
        );
        self.roundtrip();
        let id = surface.proxy().expect("surface proxy").id();
        let server = WlSurfaceResource::from_resource(
            &self
                .client
                .server_client
                .get_object(id)
                .expect("server wl_surface"),
        );
        assert!(server.valid());
        let (texture, size, listener) = texture_control(&server);
        Surf {
            surface,
            server,
            texture,
            size,
            _texture_listener: listener,
        }
    }

    /// A layer surface on `surf` (no output: the focused monitor).
    pub fn layer_on(&self, surf: Surf, layer: u32, namespace: &str) -> Layer {
        let layer_surface = CcZwlrLayerSurfaceV1::new(
            self.layer_shell
                .send_get_layer_surface(
                    &surf.surface,
                    None,
                    ZwlrLayerShellV1Layer(layer),
                    namespace,
                )
                .expect("get_layer_surface"),
        );
        let configures = Rc::new(RefCell::new(Vec::new()));
        let c = configures.clone();
        layer_surface.set_configure(move |_, serial, w, h| c.borrow_mut().push((serial, w, h)));
        self.roundtrip();
        let server = PROTO_LAYER_SHELL
            .pin()
            .layers()
            .last()
            .expect("server layer")
            .clone();
        Layer {
            layer_surface,
            server,
            surf,
            configures,
        }
    }

    pub fn layer(&self, layer: u32, namespace: &str) -> Layer {
        let surf = self.surface();
        self.layer_on(surf, layer, namespace)
    }

    /// Sets the layer's state, commits, acknowledges the configure the
    /// arrangement sent and commits a buffer: the layer maps.
    pub fn map_layer(&self, l: &Layer, size: (u32, u32), anchor: u32) {
        l.layer_surface.send_set_size(size.0, size.1);
        l.layer_surface
            .send_set_anchor(ZwlrLayerSurfaceV1Anchor(anchor));
        l.surf.surface.send_commit();
        self.roundtrip();
        // the initial commit of an unmapped layer arranges the monitor, which
        // configures it
        let serial = l.configures.borrow().last().expect("configure").0;
        l.layer_surface.send_ack_configure(serial);
        l.surf.texture.set(Some(true));
        l.surf.surface.send_damage(0, 0, 1, 1);
        l.surf.surface.send_commit();
        self.roundtrip();
    }

    pub fn popup_of(
        &self,
        l: &Layer,
        size: (i32, i32),
        anchor_rect: (i32, i32, i32, i32),
    ) -> ClientPopup {
        let surf = self.surface();
        let xdg = CcXdgSurface::new(
            self.wm_base
                .send_get_xdg_surface(&surf.surface)
                .expect("get_xdg_surface"),
        );
        let configures = Rc::new(RefCell::new(Vec::new()));
        let c = configures.clone();
        xdg.set_configure(move |_, serial| c.borrow_mut().push(serial));
        let positioner =
            CcXdgPositioner::new(self.wm_base.send_create_positioner().expect("positioner"));
        positioner.send_set_size(size.0, size.1);
        positioner.send_set_anchor_rect(anchor_rect.0, anchor_rect.1, anchor_rect.2, anchor_rect.3);
        let popup = CcXdgPopup::new(xdg.send_get_popup(None, &positioner).expect("get_popup"));
        l.layer_surface.send_get_popup(&popup);
        positioner.send_destroy();
        self.roundtrip();
        ClientPopup {
            popup,
            xdg,
            surf,
            configures,
        }
    }

    /// The initial commit, the configure's ack and a buffer: the popup maps.
    pub fn map_popup(&self, p: &ClientPopup) {
        p.surf.surface.send_commit();
        self.roundtrip();
        let serial = *p.configures.borrow().last().expect("xdg configure");
        p.xdg.send_ack_configure(serial);
        p.surf.texture.set(Some(true));
        p.surf.surface.send_commit();
        self.roundtrip();
    }

    pub fn subsurface_of(&self, parent: &CcWlSurface) -> (Surf, Sp<CcWlSubsurface>) {
        let surf = self.surface();
        let sub = CcWlSubsurface::new(
            self.subcompositor
                .send_get_subsurface(&surf.surface, parent)
                .expect("get_subsurface"),
        );
        self.roundtrip();
        (surf, sub)
    }
}

impl Drop for Views {
    fn drop(&mut self) {
        // Added by layout-core-tiled: groups still alive are destroyed while
        // the layout and the state they reach exist (a group target holds its
        // layout space; left alive, the group is torn down with the thread's
        // storage, after the globals it reaches)
        for g in hyperwm_compositor::desktop::view::group::groups() {
            if let Some(g) = g.try_pin() {
                g.destroy();
            }
        }
        self.display.destroy_clients();
        layer_state().clear();
        window_state().clear();
        other_view_state().clear();
        PROTO_XDG_SHELL.reset();
        PROTO_LAYER_SHELL.reset();
        PROTO_FRACTIONAL.reset();
        PROTO_SUBCOMPOSITOR.reset();
        PROTO_COMPOSITOR.reset();
        pointer_manager::mgr().reset();
        G_TOKEN_MANAGER.reset();
        G_LAYOUT_MANAGER.reset();
        G_SESSION_LOCK_MANAGER.reset();
        G_INPUT_MANAGER.reset();
        G_SEAT_MANAGER.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        reset_monitor_state();
        self.display.destroy();
        reset_bus();
        set_populate_hook(None);
        flush_caches();
    }
}

pub fn count_views(
    type_: ViewType,
) -> (Rc<Cell<u32>>, Rc<Cell<u32>>, ListenerHandle, ListenerHandle) {
    let created = Rc::new(Cell::new(0));
    let destroyed = Rc::new(Cell::new(0));
    let c = created.clone();
    let lc = bus().events.view.create.listen(move |v: &ViewSp| {
        if v.type_() == type_ {
            c.set(c.get() + 1);
        }
    });
    let d = destroyed.clone();
    let ld = bus().events.view.destroy.listen(move |e| {
        if e.type_ == type_ {
            d.set(d.get() + 1);
        }
    });
    (created, destroyed, lc, ld)
}
