// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-core; docs/PICTURE.md.
//
// Real buffer locks and Wayland release events, with eventfds standing in for
// GPU fences, on an isolated display (tests/common).
//
// Every fixture test runs on a fresh fixture. A death test runs the statement in
// a child process of this test binary (the same test, selected by name, with an
// environment variable naming the case) and expects it to die: the assertion
// aborts the whole process. A nested draw that fails is a closure that panics,
// caught with `catch_unwind`. A failure reported by the test buffer is a panic.

mod common;

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use hyperwm_backend::buffer::buffer::{BUFFER_CAPABILITY_NONE, BufferBase, BufferType, IBuffer};
use hyperwm_compositor::helpers::sync::sync_releaser::SyncReleaser;
use hyperwm_compositor::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::protocols::types::buffer::{
    CompositorBufferBase, CompositorBufferReference, ICompositorBuffer,
    compositor_buffer_lock_base, compositor_buffer_locked_base,
    compositor_buffer_send_release_base, compositor_buffer_unlock_base,
};
use hyperwm_compositor::protocols::types::wl_buffer::WlBufferResource;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::surface_buffer_use::{
    SurfaceBufferUse, add_surface_buffer_use, attach_surface_buffer_release_fences,
    merge_surface_buffer_uses, release_surface_buffers_on_readable,
};
use hyperwm_compositor::render::types::RenderMode;
use hyperwm_protocols::wayland;
use hyperwm_utils::math::Region;
use hyperwm_utils::memory::{Object, Sp, Wp, make_shared, make_shared_cyclic, make_unique};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::upcast;

use common::{Fixture, Globals, RawClient};

/// A test buffer that is used asynchronously.
struct AsyncUseTestBuffer {
    buffer_base: BufferBase,
    compositor_base: CompositorBufferBase,
    locks: Cell<i32>,
    releases: Cell<i32>,
}

impl Object for AsyncUseTestBuffer {}
hyperwm_utils::impl_castable!(AsyncUseTestBuffer: dyn IBuffer, dyn ICompositorBuffer);

impl IBuffer for AsyncUseTestBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.buffer_base
    }
    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_NONE
    }
    fn type_(&self) -> BufferType {
        BufferType::Misc
    }
    fn update(&self, _: &Region) {
        panic!("unexpected buffer update");
    }
    fn is_synchronous(&self) -> bool {
        false
    }
    fn good(&self) -> bool {
        true
    }
    fn lock(&self) {
        self.locks.set(self.locks.get() + 1);
        compositor_buffer_lock_base(self);
    }
    fn unlock(&self) {
        self.locks.set(self.locks.get() - 1);
        compositor_buffer_unlock_base(self);
    }
    fn send_release(&self) {
        self.releases.set(self.releases.get() + 1);
        compositor_buffer_send_release_base(self);
    }
    fn locked(&self) -> bool {
        compositor_buffer_locked_base(self)
    }
}

impl ICompositorBuffer for AsyncUseTestBuffer {
    fn compositor_buffer_base(&self) -> &CompositorBufferBase {
        &self.compositor_base
    }
}

/// The fixture of the surface buffer use tests.
struct SurfaceBufferUseTest {
    raw: RawClient,
    next_id: Cell<u32>,
    // Dropped last: the display outlives the raw client.
    fixture: Fixture,
}

impl SurfaceBufferUseTest {
    /// `SetUp`.
    fn set_up() -> SurfaceBufferUseTest {
        // Only the presentation protocol is installed; the surfaces here are built like tests/compositor.rs's, on its globals.
        let fixture = Fixture::new(Globals::surface());
        let raw = fixture.raw_client();
        SurfaceBufferUseTest {
            raw,
            next_id: Cell::new(2),
            fixture,
        }
    }

    fn next_id(&self) -> u32 {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        id
    }

    fn buffer(&self) -> Sp<AsyncUseTestBuffer> {
        let buffer = make_shared(AsyncUseTestBuffer {
            buffer_base: BufferBase::default(),
            compositor_base: CompositorBufferBase::default(),
            locks: Cell::new(0),
            releases: Cell::new(0),
        });
        let wire = wayland::WlBuffer::new(&self.raw.client(), 1, self.next_id());
        buffer
            .compositor_base
            .resource
            .set(WlBufferResource::create(wire.downgrade()));
        buffer
            .compositor_base
            .resource
            .pin()
            .buffer
            .set(upcast!(buffer.downgrade(), dyn ICompositorBuffer));
        buffer
    }

    fn surface(&self) -> Sp<WlSurfaceResource> {
        let id = self.next_id();
        let surface = make_shared_cyclic(|this| {
            WlSurfaceResource::new(this, wayland::WlSurface::new(&self.raw.client(), 6, id))
        });
        surface.self_.set(surface.downgrade());
        surface
    }

    fn dispatch(&self) {
        self.fixture
            .display
            .get_event_loop()
            .dispatch(0)
            .expect("dispatch");
    }

    fn signal(&self, fd: &FileDescriptor) {
        let one = 1u64.to_ne_bytes();
        // SAFETY: the eventfd stays open for the call.
        let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd.get()) };
        assert_eq!(rustix::io::write(borrowed, &one).expect("eventfd_write"), 8);
        self.dispatch();
    }
}

fn reference(buffer: &Sp<AsyncUseTestBuffer>) -> CompositorBufferReference {
    CompositorBufferReference::new(upcast!(buffer.clone(), dyn ICompositorBuffer))
}

fn eventfd(initial: u32) -> FileDescriptor {
    let fd = rustix::event::eventfd(
        initial,
        rustix::event::EventfdFlags::CLOEXEC | rustix::event::EventfdFlags::NONBLOCK,
    )
    .expect("eventfd");
    FileDescriptor::from(fd)
}

fn pipe() -> (FileDescriptor, FileDescriptor) {
    let (reader, writer) = rustix::pipe::pipe_with(
        rustix::pipe::PipeFlags::CLOEXEC | rustix::pipe::PipeFlags::NONBLOCK,
    )
    .expect("pipe2");
    (FileDescriptor::from(reader), FileDescriptor::from(writer))
}

/// `read(fd, &byte, 1)`: `Ok(n)` or the errno.
fn read_byte(fd: &FileDescriptor) -> Result<usize, rustix::io::Errno> {
    let mut byte = [0u8; 1];
    // SAFETY: the descriptor stays open for the call.
    let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd.get()) };
    rustix::io::read(borrowed, &mut byte)
}

/// `read_byte` once every write end is closed: waits (up to 10 s) for the
/// pipe to become readable or hung up first. A child process the death cases
/// of a parallel test fork holds a copy of every descriptor between its fork
/// and its exec (CLOEXEC closes them only at the exec), so the end of file
/// can come a moment after the last write end of this process closed.
fn read_eof(fd: &FileDescriptor) -> Result<usize, rustix::io::Errno> {
    // SAFETY: the descriptor stays open for the call.
    let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd.get()) };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let mut fds = [rustix::event::PollFd::new(
            &borrowed,
            rustix::event::PollFlags::IN,
        )];
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let timeout = rustix::event::Timespec::try_from(left).expect("a timeout");
        let ready = rustix::event::poll(&mut fds, Some(&timeout));
        match ready {
            Ok(_) => break,
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(e),
        }
    }
    read_byte(fd)
}

fn no_surface() -> Wp<WlSurfaceResource> {
    Wp::null()
}

/// The environment variable that selects a death case in the child process.
const DEATH_CASE: &str = "HYPERWM_SURFACE_BUFFER_USE_DEATH_CASE";

/// `EXPECT_DEATH(statement, "")`: runs this test again in a child process
/// with `case` selected and expects the child to die.
fn expect_death(test_name: &str, case: &str) {
    let exe = std::env::current_exe().expect("test binary");
    let output = std::process::Command::new(exe)
        .args([test_name, "--exact", "--nocapture", "--test-threads=1"])
        .env(DEATH_CASE, case)
        .output()
        .expect("child test process");
    assert!(
        !output.status.success(),
        "the death case {case} did not die: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn surface_buffer_use_test_deduplicates_surface_buffer_pair_and_sends_real_release() {
    let t = SurfaceBufferUseTest::set_up();
    let first = t.surface();
    let second = t.surface();
    let a = t.buffer();
    let b = t.buffer();
    let ctx = RenderContext::new();
    assert!(ctx.begin(Sp::null()));
    {
        let a_ref = reference(&a);
        let b_ref = reference(&b);
        let mut uses = ctx.used_async_buffers.take();
        add_surface_buffer_use(&mut uses, first.downgrade(), &a_ref);
        add_surface_buffer_use(&mut uses, first.downgrade(), &a_ref);
        add_surface_buffer_use(&mut uses, second.downgrade(), &a_ref);
        add_surface_buffer_use(&mut uses, first.downgrade(), &b_ref);
        ctx.used_async_buffers.set(uses);
    }
    assert_eq!(ctx.used_async_buffers.len(), 3);
    assert_eq!(a.locks.get(), 2);
    assert_eq!(b.locks.get(), 1);
    assert_eq!(a.releases.get(), 0);
    let mut uses = ctx.used_async_buffers.take();
    ctx.reset();
    uses.clear();
    assert!(!a.locked());
    assert!(!b.locked());
    assert_eq!(a.releases.get(), 1);
    assert_eq!(b.releases.get(), 1);

    let events = t.raw.read_events();
    assert!(events.len() >= 2);
    // wl_buffer.release, opcode 0, no arguments
    assert_eq!((events[0].opcode, events[0].payload.len()), (0, 0));
    assert_eq!((events[1].opcode, events[1].payload.len()), (0, 0));
}

#[test]
fn surface_buffer_use_test_child_scopes_keep_all_sampled_buffers_through_unwind() {
    let t = SurfaceBufferUseTest::set_up();
    let a = t.buffer();
    let b = t.buffer();
    let ctx = RenderContext::new();
    assert!(ctx.begin(Sp::null()));
    ctx.used_async_buffers
        .with_mut(|u| add_surface_buffer_use(u, no_surface(), &reference(&a)));
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _outer = ctx.save_draw_state();
        let _inner = ctx.save_draw_state();
        ctx.used_async_buffers
            .with_mut(|u| add_surface_buffer_use(u, no_surface(), &reference(&b)));
        panic!("aborted immediate draw");
    }));
    assert!(result.is_err());

    assert_eq!(ctx.used_async_buffers.len(), 2);
    assert_eq!(a.releases.get(), 0);
    assert_eq!(b.releases.get(), 0);
    let mut pending: Vec<SurfaceBufferUse> = Vec::new();
    let mut uses = ctx.used_async_buffers.take();
    merge_surface_buffer_uses(&mut pending, &mut uses);
    ctx.used_async_buffers.set(uses);
    ctx.reset();
    assert!(a.locked());
    assert!(b.locked());
    pending.clear(); // models the backend's eventual synchronization
    assert_eq!(a.releases.get(), 1);
    assert_eq!(b.releases.get(), 1);
}

#[test]
fn surface_buffer_use_test_reset_and_inactive_begin_require_transferred_uses() {
    let death_case = std::env::var(DEATH_CASE).ok();
    let t = SurfaceBufferUseTest::set_up();
    let a = t.buffer();
    let ctx = RenderContext::new();
    ctx.used_async_buffers
        .with_mut(|u| add_surface_buffer_use(u, no_surface(), &reference(&a)));
    match death_case.as_deref() {
        Some("reset") => {
            ctx.reset();
            return;
        }
        Some("begin") => {
            let _ = ctx.begin(Sp::null());
            return;
        }
        _ => {}
    }
    const NAME: &str = "surface_buffer_use_test_reset_and_inactive_begin_require_transferred_uses";
    expect_death(NAME, "reset");
    expect_death(NAME, "begin");
    let mut uses = ctx.used_async_buffers.take();
    assert!(ctx.begin(Sp::null()));
    assert!(ctx.used_async_buffers.is_empty());
    assert!(a.locked());
    ctx.reset();
    assert!(a.locked());
    uses.clear();
    assert_eq!(a.releases.get(), 1);
}

#[test]
fn surface_buffer_use_test_full_fake_and_aborted_uses_merge_until_next_submission() {
    let t = SurfaceBufferUseTest::set_up();
    let a = t.buffer();
    let b = t.buffer();
    let mut pending: Vec<SurfaceBufferUse> = Vec::new();
    let ctx = RenderContext::new();
    let merge = |pending: &mut Vec<SurfaceBufferUse>, ctx: &RenderContext| {
        let mut uses = ctx.used_async_buffers.take();
        merge_surface_buffer_uses(pending, &mut uses);
        ctx.used_async_buffers.set(uses);
    };
    for _ in 0..64 {
        assert!(ctx.begin(Sp::null()));
        ctx.mode.set(RenderMode::FullFake);
        ctx.used_async_buffers
            .with_mut(|u| add_surface_buffer_use(u, no_surface(), &reference(&a)));
        merge(&mut pending, &ctx);
        ctx.reset();
        assert_eq!(pending.len(), 1);
        assert_eq!(a.locks.get(), 1);
        assert_eq!(a.releases.get(), 0);
    }

    assert!(ctx.begin(Sp::null()));
    ctx.used_async_buffers
        .with_mut(|u| add_surface_buffer_use(u, no_surface(), &reference(&b)));
    merge(&mut pending, &ctx);
    ctx.reset();
    assert_eq!(pending.len(), 2);

    assert!(ctx.begin(Sp::null()));
    ctx.used_async_buffers
        .with_mut(|u| add_surface_buffer_use(u, no_surface(), &reference(&a)));
    merge(&mut pending, &ctx);
    let completed = std::mem::take(&mut pending);
    ctx.reset();
    let fence = eventfd(0);
    assert!(fence.is_valid());
    let callbacks = Rc::new(Cell::new(0));
    let c = callbacks.clone();
    release_surface_buffers_on_readable(
        fence.duplicate(libc::F_DUPFD_CLOEXEC),
        completed,
        Box::new(move || c.set(c.get() + 1)),
    );
    assert!(pending.is_empty());
    assert!(a.locked());
    assert!(b.locked());
    assert_eq!(callbacks.get(), 0);
    t.signal(&fence);
    assert_eq!(callbacks.get(), 1);
    assert_eq!(a.releases.get(), 1);
    assert_eq!(b.releases.get(), 1);
}

#[test]
fn surface_buffer_use_test_two_contexts_have_independent_out_of_order_completions() {
    let t = SurfaceBufferUseTest::set_up();
    let a = t.buffer();
    let b = t.buffer();
    let shared = t.buffer();
    let first = RenderContext::new();
    let second = RenderContext::new();
    assert!(first.begin(Sp::null()));
    assert!(second.begin(Sp::null()));
    first.used_async_buffers.with_mut(|u| {
        add_surface_buffer_use(u, no_surface(), &reference(&a));
        add_surface_buffer_use(u, no_surface(), &reference(&shared));
    });
    second.used_async_buffers.with_mut(|u| {
        add_surface_buffer_use(u, no_surface(), &reference(&b));
        add_surface_buffer_use(u, no_surface(), &reference(&shared));
    });
    let first_uses = first.used_async_buffers.take();
    let second_uses = second.used_async_buffers.take();
    first.reset();
    second.reset();
    let first_fence = eventfd(0);
    let second_fence = eventfd(0);
    assert!(first_fence.is_valid());
    assert!(second_fence.is_valid());
    release_surface_buffers_on_readable(
        first_fence.duplicate(libc::F_DUPFD_CLOEXEC),
        first_uses,
        Box::new(|| {}),
    );
    release_surface_buffers_on_readable(
        second_fence.duplicate(libc::F_DUPFD_CLOEXEC),
        second_uses,
        Box::new(|| {}),
    );
    t.signal(&second_fence);
    assert!(a.locked());
    assert!(!b.locked());
    assert!(shared.locked());
    t.signal(&first_fence);
    assert!(!a.locked());
    assert!(!shared.locked());
    assert_eq!(shared.releases.get(), 1);
}

#[test]
fn surface_buffer_use_test_destroyed_surface_retains_pending_buffer_until_completion() {
    let t = SurfaceBufferUseTest::set_up();
    let surf = t.surface();
    let a = t.buffer();
    let ctx = RenderContext::new();
    let mut pending: Vec<SurfaceBufferUse> = Vec::new();
    assert!(ctx.begin(Sp::null()));
    ctx.mode.set(RenderMode::FullFake);
    ctx.used_async_buffers
        .with_mut(|u| add_surface_buffer_use(u, surf.downgrade(), &reference(&a)));
    let mut uses = ctx.used_async_buffers.take();
    merge_surface_buffer_uses(&mut pending, &mut uses);
    ctx.used_async_buffers.set(uses);
    ctx.reset();
    drop(surf);
    assert!(pending[0].surface.expired());
    assert!(a.compositor_base.resource.pin().good());

    let fence = eventfd(0);
    assert!(fence.is_valid());
    assert!(attach_surface_buffer_release_fences(&mut pending, &fence));
    assert_eq!(pending.len(), 1);
    let callbacks = Rc::new(Cell::new(0));
    let c = callbacks.clone();
    let a_weak = a.downgrade();
    release_surface_buffers_on_readable(
        fence.duplicate(libc::F_DUPFD_CLOEXEC),
        pending,
        Box::new(move || {
            assert!(!a_weak.pin().locked());
            c.set(c.get() + 1);
        }),
    );
    t.dispatch();
    assert_eq!(callbacks.get(), 0);
    assert!(a.locked());
    assert_eq!(a.releases.get(), 0);
    t.signal(&fence);
    assert_eq!(callbacks.get(), 1);
    assert_eq!(a.releases.get(), 1);
}

#[test]
fn surface_buffer_use_test_destroyed_surface_still_attaches_release_fence() {
    let t = SurfaceBufferUseTest::set_up();
    let surf = t.surface();
    let a = t.buffer();
    let mut producer = reference(&a);
    let mut uses: Vec<SurfaceBufferUse> = Vec::new();
    add_surface_buffer_use(&mut uses, surf.downgrade(), &producer);
    drop(surf);
    assert!(uses[0].surface.expired());

    let (reader, mut writer) = pipe();
    // No DRM timeline is needed to observe the releaser's ownership of the FD.
    a.compositor_base
        .sync_releasers
        .push(make_unique(SyncReleaser::new(Sp::null(), 1)));
    assert!(attach_surface_buffer_release_fences(&mut uses, &writer));
    assert!(uses.is_empty());
    writer.reset();
    assert_eq!(read_byte(&reader), Err(rustix::io::Errno::AGAIN));
    producer = CompositorBufferReference::default();
    let _ = &producer;
    assert_eq!(read_eof(&reader), Ok(0));
    assert_eq!(a.releases.get(), 1);
}

#[test]
fn surface_buffer_use_test_failed_fence_merge_preserves_previous_fence_and_every_buffer_lock() {
    let t = SurfaceBufferUseTest::set_up();
    let a = t.buffer();
    let b = t.buffer();
    let mut uses: Vec<SurfaceBufferUse> = Vec::new();
    add_surface_buffer_use(&mut uses, no_surface(), &reference(&a));
    add_surface_buffer_use(&mut uses, no_surface(), &reference(&b));
    a.compositor_base
        .sync_releasers
        .push(make_unique(SyncReleaser::new(Sp::null(), 1)));
    b.compositor_base
        .sync_releasers
        .push(make_unique(SyncReleaser::new(Sp::null(), 2)));

    let (reader, mut writer) = pipe();
    assert!(
        b.compositor_base
            .sync_releasers
            .with(|r| r[0].add_sync_file_fd(&writer))
    );
    writer.reset();
    let fence = eventfd(0);
    assert!(fence.is_valid());
    // Attaching to a succeeds, but a pipe cannot service b's SYNC_IOC_MERGE.
    assert!(!attach_surface_buffer_release_fences(&mut uses, &fence));
    assert_eq!(uses.len(), 2);
    assert!(a.locked());
    assert!(b.locked());
    assert_eq!(a.releases.get(), 0);
    assert_eq!(b.releases.get(), 0);
    assert_eq!(read_byte(&reader), Err(rustix::io::Errno::AGAIN));

    uses.clear(); // The GL caller synchronizes before releasing these locks.
    assert_eq!(read_eof(&reader), Ok(0));
    assert_eq!(a.releases.get(), 1);
    assert_eq!(b.releases.get(), 1);
}

#[test]
fn surface_buffer_use_test_inline_and_deferred_callbacks_can_begin_another_session() {
    let t = SurfaceBufferUseTest::set_up();
    for readable in [true, false] {
        let old_buffer = t.buffer();
        let new_buffer = t.buffer();
        let ctx = Rc::new(RenderContext::new());
        assert!(ctx.begin(Sp::null()));
        ctx.used_async_buffers
            .with_mut(|u| add_surface_buffer_use(u, no_surface(), &reference(&old_buffer)));
        let uses = ctx.used_async_buffers.take();
        ctx.reset();
        let fence = eventfd(if readable { 1 } else { 0 });
        assert!(fence.is_valid());
        let callbacks = Rc::new(Cell::new(0));
        let (c, cx, old_weak, new_ref) = (
            callbacks.clone(),
            ctx.clone(),
            old_buffer.downgrade(),
            new_buffer.clone(),
        );
        release_surface_buffers_on_readable(
            fence.duplicate(libc::F_DUPFD_CLOEXEC),
            uses,
            Box::new(move || {
                c.set(c.get() + 1);
                assert!(!old_weak.pin().locked());
                assert!(cx.begin(Sp::null()));
                assert!(cx.used_async_buffers.is_empty());
                cx.used_async_buffers
                    .with_mut(|u| add_surface_buffer_use(u, no_surface(), &reference(&new_ref)));
            }),
        );
        assert_eq!(callbacks.get(), if readable { 1 } else { 0 });
        if !readable {
            t.signal(&fence);
        }
        assert_eq!(callbacks.get(), 1);
        assert!(ctx.active());
        assert_eq!(ctx.used_async_buffers.len(), 1);
        assert!(new_buffer.locked());
        let mut next_uses = ctx.used_async_buffers.take();
        ctx.reset();
        next_uses.clear();
        assert_eq!(new_buffer.releases.get(), 1);
    }
}

#[test]
fn surface_buffer_use_test_discarding_waiter_does_not_report_successful_frame() {
    let t = SurfaceBufferUseTest::set_up();
    let a = t.buffer();
    let mut uses: Vec<SurfaceBufferUse> = Vec::new();
    add_surface_buffer_use(&mut uses, no_surface(), &reference(&a));
    let fence = eventfd(0);
    assert!(fence.is_valid());
    let callbacks = Rc::new(Cell::new(0));
    let c = callbacks.clone();
    release_surface_buffers_on_readable(fence, uses, Box::new(move || c.set(c.get() + 1)));
    assert!(a.locked());
    // The GL backend finishes GPU work before event-loop shutdown discards waiters.
    G_EVENT_LOOP_MANAGER.reset();
    assert_eq!(callbacks.get(), 0);
    assert_eq!(a.releases.get(), 1);
}
