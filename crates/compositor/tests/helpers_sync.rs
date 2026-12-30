// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests: helpers/sync (the sync timeline and the sync releaser) and
// the main loop executor. Timelines live on
// hyperwm-drm-mock's render node, never on real hardware. Expected values
// come from the helpers' sources and the DRM syncobj uapi (drm.h).

use std::cell::Cell;
use std::os::fd::{AsRawFd, OwnedFd};
use std::rc::Rc;
use std::sync::Arc;

use hyperwm_compositor::compositor::{Compositor, DrmInfo, G_COMPOSITOR};
use hyperwm_compositor::event::event_bus::reset_bus;
use hyperwm_compositor::helpers::main_loop_executor::MainLoopExecutor;
use hyperwm_compositor::helpers::sync::sync_releaser::SyncReleaser;
use hyperwm_compositor::helpers::sync::sync_timeline::SyncTimeline;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_drm::syncobj::{
    DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE, drm_syncobj_create, drm_syncobj_handle_to_fd,
};
use hyperwm_drm_mock::{MockDrm, MockDrmConfig, MockFence};
use hyperwm_utils::memory::{make_shared, make_unique};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_wayland_server::Display;

/// The compositor globals the helpers read, on a mock render node.
struct Env {
    display: Display,
    _drm: Arc<MockDrm>,
    render: OwnedFd,
}

impl Env {
    fn new(syncobj_support: bool) -> Env {
        reset_bus();
        let drm = MockDrm::new(MockDrmConfig::single_output());
        let render = drm.open_render().expect("mock render node");
        let display = Display::create().expect("display");

        let comp = Compositor::new(true);
        comp.wl_display.set(Some(display.clone()));
        comp.wl_event_loop.set(Some(display.get_event_loop()));
        comp.drm_render_node.set(DrmInfo {
            fd: render.as_raw_fd(),
            syncobj_support,
        });
        G_COMPOSITOR.set(make_unique(comp));
        G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(
            &display,
            &display.get_event_loop(),
        ));

        Env {
            display,
            _drm: drm,
            render,
        }
    }

    fn fd(&self) -> i32 {
        self.render.as_raw_fd()
    }

    fn dispatch(&self) {
        self.display.get_event_loop().dispatch(0).expect("dispatch");
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
    }
}

#[test]
fn timeline_requires_syncobj_support() {
    let env = Env::new(false);
    assert!(SyncTimeline::create(env.fd()).is_null());
}

#[test]
fn timeline_on_invalid_drm_fd() {
    let _env = Env::new(true);
    // drm_syncobj_create fails on fd -1: no timeline.
    assert!(SyncTimeline::create(-1).is_null());
}

#[test]
fn timeline_signal_and_check() {
    let env = Env::new(true);
    let timeline = SyncTimeline::create(env.fd());
    assert!(timeline.valid());
    assert_ne!(timeline.handle.get(), 0);
    assert_eq!(timeline.drm_fd.get(), env.fd());
    assert!(timeline.self_.get().points_to(&*timeline));

    // An unsubmitted point is not available yet: ETIME, "not signalled".
    assert_eq!(
        timeline.check(1, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE),
        Some(false)
    );

    timeline.signal(3);
    assert_eq!(timeline.check(1, 0), Some(true));
    assert_eq!(timeline.check(3, 0), Some(true));
    assert_eq!(
        timeline.check(4, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE),
        Some(false)
    );
    // Without a wait flag, an unsubmitted point is an error (EINVAL): nullopt.
    assert_eq!(timeline.check(5, 0), None);
}

#[test]
fn timeline_from_syncobj_fd() {
    let env = Env::new(true);
    // SAFETY: the render node fd is open for the test.
    let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(env.fd()) };
    let handle = drm_syncobj_create(borrowed, 0).unwrap();
    let obj_fd = drm_syncobj_handle_to_fd(borrowed, handle).unwrap();

    let timeline = SyncTimeline::create_with_fd(env.fd(), FileDescriptor::from(obj_fd));
    assert!(timeline.valid());
    assert!(timeline.syncobj_fd.with(|fd| fd.is_valid()));
    timeline.signal(7);
    assert_eq!(timeline.check(7, 0), Some(true));

    // An fd that is no syncobj fails to import.
    let (r, _w) = rustix::pipe::pipe().unwrap();
    assert!(SyncTimeline::create_with_fd(env.fd(), FileDescriptor::from(r)).is_null());
}

#[test]
fn timeline_add_waiter() {
    let env = Env::new(true);
    let timeline = SyncTimeline::create(env.fd());

    // A signalled point runs the waiter at once and returns no waiter.
    timeline.signal(1);
    let ran = Rc::new(Cell::new(0));
    let r = ran.clone();
    let waiter = timeline.add_waiter(Box::new(move || r.set(r.get() + 1)), 1, 0);
    assert!(waiter.is_null());
    assert_eq!(ran.get(), 1);

    // A future point runs it once the eventfd fires.
    let r = ran.clone();
    let waiter = timeline.add_waiter(Box::new(move || r.set(r.get() + 10)), 2, 0);
    assert!(waiter.valid());
    env.dispatch();
    assert_eq!(ran.get(), 1);
    timeline.signal(2);
    for _ in 0..10 {
        env.dispatch();
        if ran.get() == 11 {
            break;
        }
    }
    assert_eq!(ran.get(), 11);
}

#[test]
fn timeline_sync_file_import_export_and_transfer() {
    let env = Env::new(true);
    let a = SyncTimeline::create(env.fd());
    let b = SyncTimeline::create(env.fd());

    // Import an unsignalled sync_file at point 5: it is available (WAIT_AVAILABLE
    // succeeds), not signalled (a plain wait times out).
    let fence = MockFence::new();
    let sync_file = FileDescriptor::from(fence.sync_file().unwrap());
    assert!(a.import_from_sync_file_fd(5, &sync_file));
    assert_eq!(
        a.check(5, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE),
        Some(true)
    );
    assert_eq!(a.check(5, 0), Some(false));

    // Export point 5 again: the same fence.
    let exported = a.export_as_sync_file_fd(5);
    assert!(exported.is_valid());
    // SAFETY: `exported` owns the open descriptor for the call.
    let again =
        MockFence::from_sync_file(unsafe { std::os::fd::BorrowedFd::borrow_raw(exported.get()) })
            .unwrap();
    assert_eq!(again, fence);

    // Transfer point 5 of `a` to point 1 of `b`.
    assert!(b.transfer(a.clone(), 5, 1));
    assert_eq!(b.check(1, 0), Some(false));
    fence.signal();
    assert_eq!(a.check(5, 0), Some(true));
    assert_eq!(b.check(1, 0), Some(true));

    // A point without a fence cannot be exported; an invalid fd cannot be imported.
    assert!(!a.export_as_sync_file_fd(99).is_valid());
    assert!(!a.import_from_sync_file_fd(6, &FileDescriptor::new()));
}

#[test]
fn timeline_transfer_between_gpus_fails() {
    let env = Env::new(true);
    let other = MockDrm::new(MockDrmConfig::single_output());
    let other_render = other.open_render().unwrap();
    let a = SyncTimeline::create(env.fd());
    let b = SyncTimeline::create(other_render.as_raw_fd());
    assert!(!a.transfer(b.clone(), 1, 1));
    drop(b);
    drop(other_render);
}

#[test]
fn releaser_signals_in_destructor() {
    let env = Env::new(true);
    let timeline = SyncTimeline::create(env.fd());
    let releaser = make_shared(SyncReleaser::new(timeline.clone(), 4));
    assert_eq!(
        timeline.check(4, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE),
        Some(false)
    );
    drop(releaser);
    assert_eq!(timeline.check(4, 0), Some(true));
}

#[test]
fn releaser_imports_its_fence_in_destructor() {
    let env = Env::new(true);
    let timeline = SyncTimeline::create(env.fd());
    let releaser = make_shared(SyncReleaser::new(timeline.clone(), 2));
    let fence = MockFence::new();
    let sync_file = FileDescriptor::from(fence.sync_file().unwrap());
    assert!(releaser.add_sync_file_fd(&sync_file));
    // A second fence needs SYNC_IOC_MERGE, which mock sync_files do not
    // serve: the call fails and keeps the previous fence.
    let other = FileDescriptor::from(MockFence::new().sync_file().unwrap());
    assert!(!releaser.add_sync_file_fd(&other));
    assert!(!releaser.add_sync_file_fd(&FileDescriptor::new()));

    drop(releaser);
    // The point carries the fence: available, signalled with the fence.
    assert_eq!(
        timeline.check(2, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE),
        Some(true)
    );
    assert_eq!(timeline.check(2, 0), Some(false));
    fence.signal();
    assert_eq!(timeline.check(2, 0), Some(true));
}

#[test]
fn releaser_drop_never_signals() {
    let env = Env::new(true);
    let timeline = SyncTimeline::create(env.fd());
    let releaser = make_shared(SyncReleaser::new(timeline.clone(), 9));
    releaser.drop_();
    drop(releaser);
    assert_eq!(
        timeline.check(9, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE),
        Some(false)
    );
}

#[test]
fn main_loop_executor_runs_once_on_signal() {
    let env = Env::new(false);
    let ran = Rc::new(Cell::new(0));
    let r = ran.clone();
    let executor = MainLoopExecutor::create(move || r.set(r.get() + 1));

    env.dispatch();
    assert_eq!(ran.get(), 0);

    // Signal from a worker thread.
    let signaller = executor.signaller();
    std::thread::spawn(move || signaller.signal())
        .join()
        .unwrap();
    for _ in 0..10 {
        env.dispatch();
        if ran.get() == 1 {
            break;
        }
    }
    assert_eq!(ran.get(), 1);

    // After firing, the pipe is gone: another signal only logs, nothing runs.
    executor.signal();
    env.dispatch();
    assert_eq!(ran.get(), 1);
    executor.on_fired();
    assert_eq!(ran.get(), 1);
}

#[test]
fn main_loop_executor_dropped_before_signal() {
    let env = Env::new(false);
    let ran = Rc::new(Cell::new(false));
    let r = ran.clone();
    let executor = MainLoopExecutor::create(move || r.set(true));
    let signaller = executor.signaller();
    drop(executor);
    signaller.signal();
    env.dispatch();
    assert!(!ran.get());
}
