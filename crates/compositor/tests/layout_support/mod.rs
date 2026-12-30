// HyperWM test support for the unit layout-core-tiled's tests: the window
// unit's desktop (one monitor, one visible workspace, windows on a recording
// backend with surfaces of an in-process client), with the monitor registered
// in the monitor state, and helpers to map tiled windows and read the boxes a
// layout gave them.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.

#![allow(dead_code)]

#[path = "../window_support/mod.rs"]
pub mod window_support;

pub use window_support::*;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WindowSp, WorkspaceSp};
use hyperwm_compositor::desktop::state::focus_state::{FOCUS_REASON_KEYBIND, focus_state};
use hyperwm_compositor::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::layout::algorithm::algorithm::Algorithm;
use hyperwm_compositor::layout::space::space::Space;
use hyperwm_compositor::layout::target::target::ITarget;
use hyperwm_compositor::pointer::pointer_manager::{self, PointerManager};
use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
use hyperwm_compositor::state::workspace::state::state as workspace_state;
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Pinned, Sp, dynamic_pointer_cast, make_unique_cyclic};

/// The work area of the 1920x1080 test monitor with the default
/// `general:gaps_out` of 20 (Space::recheckWorkArea).
pub const WORK_AREA: CBox = CBox::new(20.0, 20.0, 1880.0, 1040.0);

/// A [`Desktop`] whose monitor is in the monitor state, with `general:layout`
/// set to `layout` before the workspace (and so its algorithm) exists.
pub struct LayoutDesktop {
    pub d: Option<Desktop>,
    /// windows created by a test live as long as the fixture
    pub windows: std::cell::RefCell<Vec<WindowSp>>,
}

impl std::ops::Deref for LayoutDesktop {
    type Target = Desktop;
    fn deref(&self) -> &Desktop {
        self.d.as_ref().expect("the desktop")
    }
}

impl Drop for LayoutDesktop {
    fn drop(&mut self) {
        self.windows.borrow_mut().clear();
        hyperwm_compositor::desktop::state::window_state::window_state().clear();
        workspace_state().clear();
        let d = self.d.take();
        drop(d);
        pointer_manager::mgr().reset();
        // the monitor state outlives the desktop's teardown, which may reach it
        monitor_state().finish();
        reset_monitor_state();
    }
}

impl LayoutDesktop {
    /// A desktop on `layout` ("dwindle", "master", "monocle") with
    /// `overrides` on top of the defaults.
    pub fn new(layout: &str, overrides: &[(&'static str, ConfigData)]) -> LayoutDesktop {
        let mut all: Vec<(&'static str, ConfigData)> =
            vec![("general:layout", ConfigData::String(layout.to_string()))];
        all.extend_from_slice(overrides);
        let ld = LayoutDesktop {
            d: Some(Desktop::new(&all)),
            windows: std::cell::RefCell::new(Vec::new()),
        };
        // the pointer manager the monitor state's cursor warp and the layouts' cursor reads reach
        pointer_manager::mgr().set(make_unique_cyclic(PointerManager::new));
        monitor_state().add(ld.monitor.clone());
        bus().events.monitor.added.emit(ld.monitor.clone());
        workspace_state().add(ld.workspace.clone());
        ld.workspace.space().recheck_work_area();
        // the cursor starts at the origin, on the focused monitor
        ld.mouse(Vector2D::new(0.0, 0.0));
        focus_state().raw_monitor_focus(ld.monitor.clone());
        ld
    }

    /// Moves the cursor to `pos` (`Pointer::mgr()->warp_to`).
    pub fn mouse(&self, pos: Vector2D) {
        pointer_manager::mgr().pin().warp_to(pos);
    }

    /// The desktop workspace's space.
    pub fn space(&self) -> Sp<Space> {
        self.workspace.space()
    }

    /// The desktop workspace's algorithm.
    pub fn algorithm(&self) -> Sp<Algorithm> {
        self.space().algorithm()
    }

    /// The workspace's tiled algorithm as its concrete type.
    pub fn tiled<T: 'static>(&self) -> Pinned<T> {
        let tiled = self.algorithm().tiled_algo();
        dynamic_pointer_cast::<T, _>(&tiled).pin()
    }

    /// A new window, mapped (it becomes the focused one).
    pub fn open(&self, title: &str) -> WindowSp {
        let w = self.window("org.example.Layout", title);
        map(&w);
        self.windows.borrow_mut().push(w.clone());
        w
    }

    /// A new window whose backend is set up by `setup`, mapped.
    pub fn open_with(&self, setup: impl FnOnce(&RecordingBackend)) -> WindowSp {
        let w = self.window_with(setup);
        map(&w);
        self.windows.borrow_mut().push(w.clone());
        w
    }

    /// Focuses `w` as a keybind would.
    pub fn focus(&self, w: &WindowSp) {
        focus_state().full_window_focus(w.clone(), FOCUS_REASON_KEYBIND, Sp::null(), false);
    }

    /// Gives the desktop's monitor an output that is never committed and
    /// tells the pointer manager the monitor layout changed, so the cursor
    /// can be moved over the monitor ([`Self::mouse`]; without an output
    /// the pointer manager clamps it to 0,0).
    pub fn pointer_on_monitor(&self) {
        let backend = hyperwm_utils::memory::make_shared(FakeBackend);
        let output = hyperwm_utils::memory::make_shared(FakeOutput {
            base: hyperwm_backend::output::output::OutputBase::default(),
            backend: hyperwm_utils::upcast!(
                backend,
                dyn hyperwm_backend::backend::backend::IBackendImplementation
            ),
        });
        output.base.name.set(self.monitor.name.get());
        self.monitor.output.set(hyperwm_utils::upcast!(
            output,
            dyn hyperwm_backend::output::output::IOutput
        ));
        bus().events.monitor.layout_changed.emit(());
    }

    /// A second monitor without an output, with a visible workspace of its
    /// own, in the monitor state.
    pub fn second_monitor(
        &self,
        id: i64,
        name: &str,
        pos: Vector2D,
        size: Vector2D,
        ws: u32,
    ) -> (MonitorSp, WorkspaceSp) {
        let m = test_monitor(name, pos, size);
        m.id.set(id);
        monitor_state().add(m.clone());
        // no `monitor.added` for a monitor without an output (the pointer manager's cursor
        // planes need one): the monitor state lists it through sync_active_monitors instead
        monitor_state().sync_active_monitors();
        let w =
            RegularWorkspace::create(WorkspaceNumberedId::new(ws), m.clone(), String::new(), true);
        workspace_state().add(w.clone());
        w.set_visible(true);
        m.active_workspace.set(w.clone());
        w.space().recheck_work_area();
        (m, w)
    }
}

/// A backend that does nothing (no cursor plane, no formats).
pub struct FakeBackend;

impl hyperwm_utils::memory::Object for FakeBackend {}
hyperwm_utils::impl_castable!(FakeBackend: dyn hyperwm_backend::backend::backend::IBackendImplementation);

impl hyperwm_backend::backend::backend::IBackendImplementation for FakeBackend {
    fn type_(&self) -> hyperwm_backend::backend::backend::BackendType {
        hyperwm_backend::backend::backend::BackendType::Null
    }
    fn start(&self) -> bool {
        true
    }
    fn poll_fds(&self) -> Vec<Sp<hyperwm_backend::backend::backend::PollFd>> {
        Vec::new()
    }
    fn drm_fd(&self) -> std::os::fd::RawFd {
        -1
    }
    fn dispatch_events(&self) -> bool {
        true
    }
    fn capabilities(&self) -> u32 {
        0
    }
    fn on_ready(&self) {}
    fn get_render_formats(&self) -> Vec<hyperwm_backend::backend::misc::DrmFormat> {
        Vec::new()
    }
    fn get_cursor_formats(&self) -> Vec<hyperwm_backend::backend::misc::DrmFormat> {
        Vec::new()
    }
    fn create_output(&self, _name: &str) -> bool {
        false
    }
    fn preferred_allocator(&self) -> Sp<dyn hyperwm_backend::allocator::allocator::IAllocator> {
        Sp::null()
    }
    fn get_allocators(&self) -> Vec<Sp<dyn hyperwm_backend::allocator::allocator::IAllocator>> {
        Vec::new()
    }
    fn get_primary(
        &self,
    ) -> hyperwm_utils::memory::Wp<dyn hyperwm_backend::backend::backend::IBackendImplementation>
    {
        hyperwm_utils::memory::Wp::default()
    }
    fn drm_render_node_fd(&self) -> std::os::fd::RawFd {
        -1
    }
}

/// An output that is never committed, on a [`FakeBackend`] (the pointer
/// manager only lays the cursor out over monitors with an output).
pub struct FakeOutput {
    pub base: hyperwm_backend::output::output::OutputBase,
    pub backend: Sp<dyn hyperwm_backend::backend::backend::IBackendImplementation>,
}

impl hyperwm_utils::memory::Object for FakeOutput {}
hyperwm_utils::impl_castable!(FakeOutput: dyn hyperwm_backend::output::output::IOutput);

impl hyperwm_backend::output::output::IOutput for FakeOutput {
    fn output_base(&self) -> &hyperwm_backend::output::output::OutputBase {
        &self.base
    }

    fn commit(&self) -> bool {
        false
    }

    fn test(&self) -> bool {
        false
    }

    fn get_backend(&self) -> Sp<dyn hyperwm_backend::backend::backend::IBackendImplementation> {
        self.backend.clone()
    }

    fn get_render_formats(&self) -> Vec<hyperwm_backend::backend::misc::DrmFormat> {
        Vec::new()
    }

    fn pending_page_flip(&self) -> bool {
        false
    }

    fn pending_idle_frame(&self) -> bool {
        false
    }
}

/// The box the layout gave a target (the target's `position()`).
pub fn target_box(w: &WindowSp) -> CBox {
    w.layout_target().position()
}

/// The window's goal box (what the window target's position update set).
pub fn window_box(w: &WindowSp) -> CBox {
    CBox::from_pos_size(
        w.position(GeometricValueType::Goal),
        w.size(GeometricValueType::Goal),
    )
}

/// `CBox{x, y, w, h}`.
pub fn bx(x: f64, y: f64, w: f64, h: f64) -> CBox {
    CBox::new(x, y, w, h)
}

/// Asserts that two boxes are equal within a hundredth of a pixel.
#[track_caller]
pub fn assert_box(actual: CBox, expected: CBox) {
    let close = |a: f64, b: f64| (a - b).abs() < 0.01;
    assert!(
        close(actual.x, expected.x)
            && close(actual.y, expected.y)
            && close(actual.w, expected.w)
            && close(actual.h, expected.h),
        "box {:?} != expected {:?}",
        (actual.x, actual.y, actual.w, actual.h),
        (expected.x, expected.y, expected.w, expected.h)
    );
}

/// `Vector2D{x, y}`.
pub fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

/// The window's layout target.
pub fn target(w: &WindowSp) -> Sp<dyn ITarget> {
    w.layout_target()
}
