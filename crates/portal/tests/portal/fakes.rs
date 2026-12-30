// The PipeWire side and the dmabuf allocator of the tests, behind the
// portal's traits. The fake stream answers like a PipeWire consumer that
// takes every frame at once: it connects (a node id, PAUSED), fixes the
// first format it is offered (a dmabuf format's modifiers are left to the
// portal, the fixated one is taken once the portal fixated it), asks for
// four buffers, goes
// STREAMING, and records every queued frame with the first pixel of its
// buffer. Every reply runs as an idle callback of the portal's loop, as
// PipeWire's events arrive from its socket.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::os::fd::{AsFd, OwnedFd};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use hyperwm_drm::DRM_FORMAT_MOD_LINEAR;
use hyperwm_pipewire_stream::{
    BufferMemory, FrameMeta, NegotiatedFormat, StreamBuffer, StreamEvents, StreamState,
};
use hyperwm_portal::shared::dmabuf_allocator::{BoPlane, BufferObject, IDmabufAllocator};
use hyperwm_portal::shared::stream_backend::{FormatParam, IStream, IStreamFactory};

/// The node id the fake gives every stream.
pub const NODE_ID: u32 = 42;
/// The serial the fake gives every stream.
pub const SERIAL: u64 = 7;

/// A frame the portal queued.
#[derive(Clone, Debug)]
pub struct QueuedFrame {
    pub buffer: u32,
    pub meta: FrameMeta,
    pub memory: BufferMemory,
    /// The first 32-bit pixel of plane 0.
    pub first_pixel: u32,
}

/// A created stream: its name, params and buffer counts.
pub type CreatedStream = (String, Vec<FormatParam>, (u32, u32, u32));

/// What the fake streams saw.
#[derive(Default, Debug)]
pub struct StreamLog {
    pub created: Vec<CreatedStream>,
    pub updates: Vec<Vec<FormatParam>>,
    pub buffers: Vec<(u32, BufferMemory, usize)>,
    pub layouts: Vec<(u32, u32, u32)>,
    pub queued: Vec<QueuedFrame>,
    pub disconnected: u32,
}

pub type SharedLog = Arc<Mutex<StreamLog>>;

pub struct FakeStreamFactory {
    pub log: SharedLog,
}

impl IStreamFactory for FakeStreamFactory {
    fn good(&self) -> bool {
        true
    }

    fn create_stream(
        &self,
        name: &str,
        params: &[FormatParam],
        buffers: (u32, u32, u32),
        events: StreamEvents,
    ) -> Option<Rc<dyn IStream>> {
        self.log
            .lock()
            .unwrap()
            .created
            .push((name.to_owned(), params.to_vec(), buffers));
        let inner = Rc::new(FakeInner {
            log: self.log.clone(),
            events,
            node: Cell::new(None),
            state: Cell::new(StreamState::Connecting),
            buffers: RefCell::new(Vec::new()),
            free: RefCell::new(VecDeque::new()),
            next_buffer: Cell::new(0),
            alive: Cell::new(true),
        });
        let params = params.to_vec();
        let i = inner.clone();
        idle(move || {
            i.node.set(Some(NODE_ID));
            i.set_state(StreamState::Paused);
            i.negotiate(&params);
        });
        Some(Rc::new(FakeStream { inner }))
    }
}

fn idle(f: impl FnOnce() + 'static) {
    hypertk_core::EventLoop::current()
        .expect("the portal's loop")
        .add_idle(f)
        .detach();
}

struct FakeInner {
    log: SharedLog,
    events: StreamEvents,
    node: Cell<Option<u32>>,
    state: Cell<StreamState>,
    buffers: RefCell<Vec<StreamBuffer>>,
    free: RefCell<VecDeque<u32>>,
    next_buffer: Cell<u32>,
    alive: Cell<bool>,
}

impl FakeInner {
    fn set_state(&self, state: StreamState) {
        self.state.set(state);
        if let Some(f) = self.events.state_changed.clone() {
            f(state, None);
        }
    }

    fn negotiate(self: &Rc<Self>, params: &[FormatParam]) {
        if !self.alive.get() {
            return;
        }
        let Some(first) = params.first() else { return };
        let modifier = first.modifiers.first().copied();
        // build_format's modifiers (any count): PipeWire leaves the choice
        // to the producer, as hyperwm-pipewire-stream offers them.
        let dont_fixate = !first.fixated && !first.modifiers.is_empty();
        let format = NegotiatedFormat {
            drm_format: first.drm_format,
            modifier,
            width: first.width,
            height: first.height,
            max_framerate: (first.framerate, 1),
            dont_fixate,
            modifier_choices: if dont_fixate {
                first.modifiers.clone()
            } else {
                Vec::new()
            },
        };
        if let Some(f) = self.events.format_changed.clone() {
            f(&format);
        }
        // A dmabuf format waits until the portal fixated its modifier.
        if dont_fixate {
            return;
        }
        self.remove_buffers();
        let memory = if modifier.is_some() {
            BufferMemory::DmaBuf
        } else {
            BufferMemory::MemFd
        };
        for _ in 0..4 {
            let id = self.next_buffer.get();
            self.next_buffer.set(id + 1);
            let mut buffer = StreamBuffer {
                id,
                memory,
                planes: Vec::new(),
            };
            if let Some(f) = self.events.add_buffer.clone() {
                f(&mut buffer);
            }
            self.log
                .lock()
                .unwrap()
                .buffers
                .push((id, memory, buffer.planes.len()));
            self.free.borrow_mut().push_back(id);
            self.buffers.borrow_mut().push(buffer);
        }
        self.set_state(StreamState::Streaming);
    }

    fn remove_buffers(&self) {
        let old: Vec<StreamBuffer> = std::mem::take(&mut *self.buffers.borrow_mut());
        self.free.borrow_mut().clear();
        for buffer in &old {
            if let Some(f) = self.events.remove_buffer.clone() {
                f(buffer);
            }
        }
    }
}

struct FakeStream {
    inner: Rc<FakeInner>,
}

fn first_pixel(fd: &OwnedFd, offset: u32) -> u32 {
    let mut bytes = [0u8; 4];
    match rustix::io::pread(fd.as_fd(), &mut bytes, offset as u64) {
        Ok(4) => u32::from_ne_bytes(bytes),
        _ => 0,
    }
}

impl IStream for FakeStream {
    fn node_id(&self) -> Option<u32> {
        self.inner.node.get()
    }

    fn serial(&self) -> u64 {
        if self.inner.node.get().is_some() {
            SERIAL
        } else {
            0
        }
    }

    fn state(&self) -> StreamState {
        self.inner.state.get()
    }

    fn update_params(&self, params: &[FormatParam]) -> bool {
        self.inner.log.lock().unwrap().updates.push(params.to_vec());
        let i = self.inner.clone();
        let params = params.to_vec();
        idle(move || i.negotiate(&params));
        true
    }

    fn set_buffer_layout(&self, blocks: u32, size: u32, stride: u32) {
        self.inner
            .log
            .lock()
            .unwrap()
            .layouts
            .push((blocks, size, stride));
    }

    fn dequeue_buffer(&self) -> Option<u32> {
        self.inner.free.borrow_mut().pop_front()
    }

    fn queue_buffer(&self, buffer: u32, meta: &FrameMeta) -> bool {
        let (memory, pixel) = {
            let buffers = self.inner.buffers.borrow();
            match buffers.iter().find(|b| b.id == buffer) {
                Some(b) => (
                    b.memory,
                    b.planes.first().map_or(0, |p| first_pixel(&p.fd, p.offset)),
                ),
                None => (BufferMemory::MemFd, 0),
            }
        };
        self.inner.log.lock().unwrap().queued.push(QueuedFrame {
            buffer,
            meta: meta.clone(),
            memory,
            first_pixel: pixel,
        });
        // The consumer is done with it at once.
        self.inner.free.borrow_mut().push_back(buffer);
        true
    }

    fn disconnect(&self) {
        self.inner.log.lock().unwrap().disconnected += 1;
        self.inner.alive.set(false);
        // pw_stream_disconnect re-enters with UNCONNECTED.
        self.inner.set_state(StreamState::Unconnected);
    }
}

/// An allocator whose "dmabufs" are memfds, for one DRM device.
pub struct FakeAllocator {
    pub dev: u64,
    /// Every allocation fails (a device that cannot make the buffers).
    pub fail: bool,
}

impl IDmabufAllocator for FakeAllocator {
    fn device_matches(&self, dev: u64) -> bool {
        dev == self.dev
    }

    fn plane_count(&self, _format: u32, _modifier: u64) -> i32 {
        1
    }

    fn create(
        &self,
        width: u32,
        height: u32,
        format: u32,
        modifiers: Option<&[u64]>,
    ) -> Option<BufferObject> {
        if self.fail {
            return None;
        }
        let modifier = match modifiers {
            Some(list) => *list.first()?,
            None => DRM_FORMAT_MOD_LINEAR,
        };
        let fd = rustix::fs::memfd_create("fake-dmabuf", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
        rustix::fs::ftruncate(&fd, width as u64 * height as u64 * 4).ok()?;
        Some(BufferObject {
            width,
            height,
            format,
            modifier,
            planes: vec![BoPlane {
                fd,
                offset: 0,
                stride: width * 4,
            }],
            keep: None,
        })
    }
}
