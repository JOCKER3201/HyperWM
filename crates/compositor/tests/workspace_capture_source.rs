// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section 7.
//
// Every fixture test runs on a fresh fixture (tests/capture_support); the
// parameterised invalid-mode case runs its two values (2 and UINT32_MAX) in one
// test. A workspace's addressable name changes through the workspace's id change
// (`change_id`, which emits a signal the source listens to as it listens to
// renames), from "73" to "74" and later "75". The source's workspace is dropped
// with `reset()` on the fixture's last strong reference; the workspace state
// keeps weak references only.

mod capture_support;

use std::cell::RefCell;
use std::rc::Rc;

use capture_support::{RawClient, SessionEnv};
use hyperwm_compositor::desktop::desktop_types::{MonitorWp, WorkspaceWp};
use hyperwm_compositor::managers::screenshare::workspace_capture_source::WorkspaceCaptureSource;
use hyperwm_compositor::protocols::ext_workspace::{
    ExtWorkspaceManagerResource, ExtWorkspaceProtocol, PROTO_EXT_WORKSPACE,
};
use hyperwm_compositor::protocols::image_capture_source::{
    ImageCaptureSource, ImageCaptureSourceProtocol, PROTO_IMAGE_CAPTURE_SOURCE,
};
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_protocols::hyperwm_workspace_image_capture_source_v1::{
    HYPERWM_WORKSPACE_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE,
    HyperwmWorkspaceImageCaptureSourceManagerV1CaptureMode as CaptureMode,
    HyperwmWorkspaceImageCaptureSourceManagerV1Error,
};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Sp, Up, Wp, make_unique, make_unique_cyclic};

const WINDOWS_ONLY: u32 = CaptureMode::WINDOWS_ONLY.0;
const EVERYTHING: u32 = CaptureMode::EVERYTHING.0;

fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

/// Builds the environment: the monitor at (100, 200), logical
/// 540x960, scale 2, rotated 90 degrees (transformed 1080x1920).
fn source_env() -> SessionEnv {
    let env = SessionEnv::new(&[]);
    env.monitor.position.set(v(100.0, 200.0));
    // the id change schedules a property refresh, which reaches the keybinds
    hyperwm_compositor::keybinds::manager::mgr().set(make_unique(
        hyperwm_compositor::keybinds::manager::KeybindManager::new(),
    ));
    env
}

fn counter() -> (Rc<RefCell<i32>>, impl Fn(&()) + 'static) {
    let count = Rc::new(RefCell::new(0));
    let c = count.clone();
    (count, move |_: &()| *c.borrow_mut() += 1)
}

#[test]
fn workspace_capture_source_test_uses_transformed_pixels_and_preserves_both_modes() {
    let env = source_env();
    for mode in [WINDOWS_ONLY, EVERYTHING] {
        let source = WorkspaceCaptureSource::create(env.workspace.clone(), mode);
        assert!(source.workspace() == env.workspace, "mode {mode}");
        assert!(source.monitor() == env.monitor);
        assert_eq!(source.buffer_size(), v(1080.0, 1920.0));
        assert_eq!(source.name(), "73");
        assert_ne!(source.name(), env.workspace.display_name());
        assert!(!source.removed());
        assert_eq!(source.mode(), mode);
    }
}

#[test]
fn workspace_capture_source_test_move_replaces_mode_listener_and_ignores_invalid_sizes() {
    let env = source_env();
    let source = WorkspaceCaptureSource::create(env.workspace.clone(), 0);
    let (changes, f) = counter();
    let _listener = source.changed.listen(f);

    let next = capture_support::make_monitor("workspace-capture-test", v(2560.0, 1440.0));
    env.workspace.monitor.set(next.downgrade());
    env.workspace.events.monitor_changed.emit(());
    assert_eq!(*changes.borrow(), 1);
    assert!(source.workspace() == env.workspace);
    assert!(source.monitor() == next);
    assert_eq!(source.buffer_size(), v(2560.0, 1440.0));

    env.monitor.transformed_size.set(v(800.0, 600.0));
    env.monitor.events.mode_changed.emit(());
    assert_eq!(*changes.borrow(), 1);
    assert_eq!(source.buffer_size(), v(2560.0, 1440.0));

    next.transformed_size.set(v(3840.0, 2160.0));
    next.events.mode_changed.emit(());
    assert_eq!(*changes.borrow(), 2);
    assert_eq!(source.buffer_size(), v(3840.0, 2160.0));

    for size in [
        v(0.0, 2160.0),
        v(3840.0, 0.0),
        v(-1.0, 2160.0),
        v(3840.0, -1.0),
    ] {
        next.transformed_size.set(size);
        next.events.mode_changed.emit(());
        assert_eq!(source.buffer_size(), v(3840.0, 2160.0));
    }
    assert_eq!(*changes.borrow(), 6);

    env.workspace.monitor.set(Wp::null());
    env.workspace.events.monitor_changed.emit(());
    assert!(!source.monitor().valid());
    assert_eq!(source.buffer_size(), v(3840.0, 2160.0));
    next.events.mode_changed.emit(());
    assert_eq!(*changes.borrow(), 7);

    env.workspace.monitor.set(env.monitor.downgrade());
    env.workspace.events.monitor_changed.emit(());
    assert_eq!(source.buffer_size(), v(800.0, 600.0));
    env.monitor.transformed_size.set(v(1280.0, 720.0));
    env.monitor.events.mode_changed.emit(());
    assert_eq!(source.buffer_size(), v(1280.0, 720.0));
    assert_eq!(*changes.borrow(), 9);
}

#[test]
fn workspace_capture_source_test_rename_and_removal_freeze_state_and_detach_listeners() {
    let env = source_env();
    let source = WorkspaceCaptureSource::create(env.workspace.clone(), EVERYTHING);
    let (changes, f) = counter();
    let _listener = source.changed.listen(f);

    env.workspace.change_id(WorkspaceNumberedId::new(74));
    assert_eq!(source.name(), "74");
    assert_eq!(*changes.borrow(), 1);
    env.workspace.events.destroy.emit(());
    assert_eq!(*changes.borrow(), 2);
    assert!(source.removed());
    assert!(!source.workspace().valid());
    assert!(source.monitor() == env.monitor);

    env.monitor.transformed_size.set(v(800.0, 600.0));
    env.monitor.events.mode_changed.emit(());
    env.workspace.change_id(WorkspaceNumberedId::new(75));
    let other = capture_support::make_monitor("workspace-capture-test", v(640.0, 480.0));
    env.workspace.monitor.set(other.downgrade());
    env.workspace.events.monitor_changed.emit(());
    env.workspace.events.destroy.emit(());
    assert_eq!(*changes.borrow(), 2);
    assert!(!source.workspace().valid());
    assert!(source.monitor() == env.monitor);
    assert_eq!(source.buffer_size(), v(1080.0, 1920.0));
    assert_eq!(source.name(), "74");
    assert_eq!(source.mode(), EVERYTHING);
}

#[test]
fn workspace_capture_source_test_survives_workspace_destruction_without_owning_workspace_or_monitor()
 {
    let mut env = source_env();
    let source = WorkspaceCaptureSource::create(env.workspace.clone(), 0);
    let workspace: WorkspaceWp = env.workspace.downgrade();
    let monitor: MonitorWp = env.monitor.downgrade();
    let (changes, f) = counter();
    let _listener = source.changed.listen(f);

    assert!(source.workspace() == env.workspace);
    env.workspace.reset();
    assert!(workspace.expired());
    assert!(!source.workspace().valid());
    assert!(source.removed());
    assert_eq!(*changes.borrow(), 1);
    assert!(source.monitor() == env.monitor);
    env.monitor.reset();
    assert!(monitor.expired());
    assert!(!source.monitor().valid());
    assert_eq!(source.buffer_size(), v(1080.0, 1920.0));
    assert_eq!(source.name(), "73");
    assert_eq!(*changes.borrow(), 1);
}

#[test]
fn workspace_capture_source_test_null_workspace_and_initially_missing_monitor() {
    let env = source_env();
    let removed = WorkspaceCaptureSource::create(Sp::null(), 1);
    assert!(removed.removed());
    assert!(!removed.workspace().valid());
    assert!(!removed.monitor().valid());
    assert_eq!(removed.buffer_size(), v(0.0, 0.0));
    assert!(removed.name().is_empty());
    assert_eq!(removed.mode(), 1);

    env.workspace.monitor.set(Wp::null());
    let source = WorkspaceCaptureSource::create(env.workspace.clone(), 0);
    assert!(!source.removed());
    assert!(source.workspace() == env.workspace);
    assert!(!source.monitor().valid());
    assert_eq!(source.buffer_size(), v(0.0, 0.0));
    env.workspace.monitor.set(env.monitor.downgrade());
    env.workspace.events.monitor_changed.emit(());
    assert!(source.monitor() == env.monitor);
    assert_eq!(source.buffer_size(), v(1080.0, 1920.0));
}

#[test]
fn workspace_capture_source_test_workspace_accessor_locks_only_for_the_returned_reference() {
    let mut env = source_env();
    let source = WorkspaceCaptureSource::create(env.workspace.clone(), 0);
    let weak: WorkspaceWp = env.workspace.downgrade();
    let mut workspace = source.workspace();
    assert!(workspace == env.workspace);

    env.workspace.reset();
    assert!(!weak.expired());
    assert!(source.workspace() == workspace);
    assert!(!source.removed());

    workspace.reset();
    assert!(weak.expired());
    assert!(!source.workspace().valid());
    assert!(source.removed());
}

// ---------------------------------------------------------------------------
// Protocol tests: generated request dispatch over a private
// socketpair. Only the ext-workspace handle is seeded directly through its
// public manager API.
// ---------------------------------------------------------------------------

struct ProtocolEnv {
    workspace_manager: Up<ExtWorkspaceManagerResource>,
    raw: RawClient,
    handle: u32,
    env: SessionEnv,
}

impl ProtocolEnv {
    /// `SetUp()`.
    fn new() -> ProtocolEnv {
        let env = source_env();
        PROTO_IMAGE_CAPTURE_SOURCE.set(make_unique(ImageCaptureSourceProtocol::new()));
        PROTO_EXT_WORKSPACE.set(make_unique_cyclic(|this| {
            ExtWorkspaceProtocol::new(
                this,
                &hyperwm_protocols::ext_workspace_v1::EXT_WORKSPACE_MANAGER_V1_INTERFACE,
                1,
                "workspace-capture-test",
            )
        }));

        let raw = RawClient::new(&env.display);
        // wl_display.get_registry(new_id=2), then bind the global installed by
        // the image capture source protocol's constructor rather than a second global.
        raw.request(1, 1, &[2]);
        let interface = HYPERWM_WORKSPACE_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE.name;
        let mut global = 0;
        for event in raw.read_events() {
            if event.object_id == 2 && event.opcode == 0 && event.payload.len() >= 3 {
                let name = event.payload[0];
                let len = event.payload[1] as usize;
                let bytes: Vec<u8> = event.payload[2..]
                    .iter()
                    .flat_map(|w| w.to_ne_bytes())
                    .take(len.saturating_sub(1))
                    .collect();
                if bytes == interface.as_bytes() {
                    global = name;
                }
            }
        }
        assert_ne!(global, 0);
        let mut bind = vec![global];
        bind.extend(RawClient::string(interface));
        bind.push(1);
        bind.push(3);
        raw.request(2, 0, &bind);
        assert!(raw.client.get_object(3).is_some());

        let workspace_manager = make_unique_cyclic(|this| {
            ExtWorkspaceManagerResource::new(
                this,
                hyperwm_protocols::ext_workspace_v1::ExtWorkspaceManagerV1::new(&raw.client, 1, 4),
            )
        });
        workspace_manager.self_.set(workspace_manager.downgrade());
        workspace_manager.on_workspace_created(&env.workspace);
        let mut handle = 0;
        for event in raw.read_events() {
            if event.object_id == 4 && event.opcode == 1 && event.payload.len() == 1 {
                handle = event.payload[0];
            }
        }
        assert_ne!(handle, 0);
        let resource = raw.client.get_object(handle).expect("workspace handle");
        assert!(PROTO_EXT_WORKSPACE.pin().workspace_from_handle(&resource) == env.workspace);

        ProtocolEnv {
            workspace_manager,
            raw,
            handle,
            env,
        }
    }

    /// Creates the source `id` with `mode`.
    fn create_source(&self, id: u32, mode: u32) {
        self.raw.request(3, 0, &[id, self.handle, mode]);
    }

    /// `source(id)`.
    fn source(&self, id: u32) -> Sp<ImageCaptureSource> {
        match self.raw.client.get_object(id) {
            Some(resource) => PROTO_IMAGE_CAPTURE_SOURCE
                .pin()
                .source_from_resource(&resource),
            None => Sp::null(),
        }
    }
}

impl Drop for ProtocolEnv {
    /// `TearDown()`.
    fn drop(&mut self) {
        self.env.display.destroy_clients();
        self.workspace_manager.reset();
        PROTO_IMAGE_CAPTURE_SOURCE.reset();
        PROTO_EXT_WORKSPACE.reset();
        hyperwm_compositor::keybinds::manager::mgr().reset();
    }
}

#[test]
fn workspace_capture_protocol_test_valid_modes_create_independent_sources_and_manager_may_be_destroyed_first()
 {
    let mut p = ProtocolEnv::new();
    p.create_source(5, WINDOWS_ONLY);
    p.create_source(6, EVERYTHING);
    let mut first = p.source(5);
    let mut second = p.source(6);
    assert!(first.valid());
    assert!(second.valid());
    assert!(first != second);
    assert!(first.good());
    assert!(second.good());
    assert_eq!(first.get_type_name(), "workspace");
    assert_eq!(first.get_name(), "73");
    assert_eq!(first.logical_box(), CBox::new(100.0, 200.0, 540.0, 960.0));

    p.raw.request(3, 1, &[]); // manager.destroy
    assert!(p.raw.client.get_object(3).is_none());
    assert!(p.source(5) == first);
    assert!(p.source(6) == second);

    let mut next = capture_support::make_monitor("workspace-capture-test", v(1280.0, 720.0));
    next.position.set(v(300.0, 400.0));
    p.env.workspace.monitor.set(next.downgrade());
    p.env.workspace.events.monitor_changed.emit(());
    assert_eq!(first.logical_box(), CBox::new(300.0, 400.0, 1280.0, 720.0));
    assert_eq!(second.logical_box(), CBox::new(300.0, 400.0, 1280.0, 720.0));

    p.env.workspace.change_id(WorkspaceNumberedId::new(74));
    let workspace: WorkspaceWp = p.env.workspace.downgrade();
    p.env.workspace.reset();
    assert!(workspace.expired());
    assert_eq!(first.get_name(), "74");
    assert_eq!(second.get_type_name(), "workspace");
    assert_eq!(first.logical_box(), CBox::new(300.0, 400.0, 1280.0, 720.0));
    let monitor: MonitorWp = next.downgrade();
    next.reset();
    assert!(monitor.expired());
    assert_eq!(first.logical_box(), CBox::default());
    assert_eq!(first.get_type_name(), "workspace");

    let weak_first = first.downgrade();
    let weak_second = second.downgrade();
    first.reset();
    second.reset();
    p.raw.request(5, 0, &[]); // source.destroy
    assert!(p.raw.client.get_object(5).is_none());
    assert!(weak_first.expired());
    assert!(!weak_second.expired());
    p.raw.request(6, 0, &[]);
    assert!(weak_second.expired());
}

#[test]
fn workspace_capture_protocol_test_client_disconnect_releases_sources() {
    let mut p = ProtocolEnv::new();
    p.create_source(5, WINDOWS_ONLY);
    assert!(p.source(5).valid());
    let weak = p.source(5).downgrade();
    p.raw.disconnect();
    assert!(weak.expired());
}

#[test]
fn workspace_capture_invalid_mode_test_rejects_unknown_mode_with_protocol_error() {
    for mode in [2u32, u32::MAX] {
        let p = ProtocolEnv::new();
        p.create_source(5, mode);
        let mut received_error = false;
        for event in p.raw.read_events() {
            if event.object_id != 1 || event.opcode != 0 {
                continue;
            }
            assert!(event.payload.len() >= 3);
            received_error = true;
            assert_eq!(event.payload[0], 3, "mode {mode}");
            assert_eq!(
                event.payload[1],
                HyperwmWorkspaceImageCaptureSourceManagerV1Error::INVALID_MODE.0,
                "mode {mode}"
            );
        }
        assert!(received_error, "mode {mode}");
    }
}
