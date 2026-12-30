// Ported from PipeWire 1.6.12 (MIT) where hypertk-pipewire lacks it:
//   src/pipewire/stream.c, src/pipewire/stream.h (the stream: a client node
//   with one output port, format negotiation, buffers and metadata)
//   src/modules/module-client-node/ (the client-node protocol and its
//   transport, as the stream uses them)
//   spa/include/spa/buffer/ (buffers, data types, metadata: header, video
//   damage, video transform, cursor, video crop)
// See LICENSES/pipewire-MIT.txt.
//
// Owner (fleet Picture and tools): unit pipewire-stream; docs/PICTURE.md.
//
// PORT: hypertk-pipewire's Core cannot host a client node (its object map,
// PORT: sending and the daemon's memory are private), so the stream lives
// PORT: on this crate's Remote (pw_core's part a stream needs, on
// PORT: hypertk-pipewire's public Connection); VideoStream::connect takes
// PORT: any StreamCore, and hypertk-pipewire's Core answers with an error.
// PORT: the contract's additions for the portal's needs: NegotiatedFormat tells
// PORT: when PipeWire left the modifier to the producer
// PORT: (SPA_POD_PROP_FLAG_DONT_FIXATE) and with which candidates;
// PORT: set_buffer_layout gives the plane count, stride and size the portal puts
// PORT: in its Buffers param; update_video renegotiates with a new size;
// PORT: flush is pw_stream_flush(stream, false).
// PORT: the portal writes no cursor and no video-crop metadata, so the
// PORT: stream offers neither (their SPA ids are in spa::meta).

//! A PipeWire video source stream.
//!
//! The portal creates a [`VideoStream`] on a connected [`Remote`], offers
//! formats (with DRM modifiers for dmabufs, or plain memfds), allocates the
//! buffers itself when the format is fixed ([`StreamEvents::add_buffer`]),
//! and for every captured frame takes a free buffer
//! ([`VideoStream::dequeue_buffer`]), fills it and queues it with its
//! metadata ([`VideoStream::queue_buffer`]).
//!
//! **What travels** (PipeWire 1.6.12's client node, protocol version 3):
//! the stream creates a `client-node` (interface version 6) with
//! `media.class = Video/Source`, `node.driver = true` and one output port
//! that can allocate buffers (`SPA_PORT_FLAG_CAN_ALLOC_BUFFERS`); its
//! `EnumFormat` params are the portal's (`build_format`:
//! the format, and the format without alpha when there is no modifier; a
//! `MANDATORY | DONT_FIXATE` enumeration of several modifiers; one fixed
//! modifier as `fixate_format` writes it). When the format is fixed the
//! stream sets the `Buffers` param (buffer counts, the layout's blocks,
//! size and stride, alignment 16, the data type of the format: dmabuf
//! with a modifier, memfd without) and the `Meta` params `Header`,
//! `VideoTransform` and `VideoDamage` (one to four regions). The daemon
//! asks for buffers with `SPA_NODE_BUFFERS_FLAG_ALLOC`; the owner fills
//! their planes in `add_buffer` and the stream sends them with
//! `port_buffers`.
//!
//! **Frames**: the stream is the graph's driver. [`VideoStream::queue_buffer`]
//! writes the frame's metadata into the buffer's shared memory (header
//! `pts`, `seq`, the corrupted flag, the transform, the damage regions,
//! the chunks' corrupted flags), puts the buffer in the port's IO area and
//! starts a cycle: every node of the graph gets its pending count reset and
//! the followers are woken through their eventfds. When the graph wakes
//! the stream back, the buffer returns to the free queue.
//!
//! **Threads**: everything runs on the thread whose `hypertk_core::EventLoop`
//! the [`Remote`] was created on; the owner's callbacks are called from
//! there, without any borrow held, so they may call back into the stream.

pub mod activation;
pub mod buffer;
pub mod client_node;
pub mod format;
pub mod mem;
mod node;
pub mod remote;
pub mod spa;
mod stream;

use std::os::fd::OwnedFd;
use std::rc::Rc;

pub use remote::Remote;

/// A video format the stream offers: SPA's video format of a DRM fourcc and
/// the modifiers it can be allocated with (empty: memfd only).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VideoFormat {
    /// The DRM fourcc (`DRM_FORMAT_*`).
    pub drm_format: u32,
    /// `SPA_VIDEO_FORMAT_*` of the fourcc (the portal's map).
    pub spa_format: u32,
    /// The DRM modifiers offered for dmabufs (`DRM_FORMAT_MOD_INVALID` for
    /// implicit ones); empty when only memfds are offered. One modifier is
    /// offered fixed (the portal's `fixate_format` after a probe) unless
    /// [`VideoFormat::dont_fixate`] is set, several as an enumeration
    /// PipeWire does not fixate (`DONT_FIXATE`).
    pub modifiers: Vec<u64>,
    /// Offer the modifiers as an enumeration PipeWire does not fixate even
    /// when there is only one (the portal's `build_format` with one modifier: the
    /// producer still probes an allocation before it fixes the modifier, and
    /// falls back to memfd when that fails). Without it a single modifier is
    /// offered fixed (`fixate_format`); several are always an enumeration.
    pub dont_fixate: bool,
}

/// What the stream is created with.
#[derive(Clone, Debug, Default)]
pub struct StreamParams {
    /// The node's name (`hyperwm-portal-streaming-<digits>` in the portal).
    pub name: String,
    /// The formats, in order of preference (dmabuf first, as the portal orders
    /// its params).
    pub formats: Vec<VideoFormat>,
    /// The frame size in pixels.
    pub width: u32,
    /// The frame size in pixels.
    pub height: u32,
    /// The highest frame rate (`maxFramerate`, frames per second).
    pub max_framerate: u32,
    /// Buffers: (default, minimum, maximum); the portal uses (4, 2, 32).
    pub buffers: (u32, u32, u32),
}

/// The format PipeWire fixed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NegotiatedFormat {
    /// The DRM fourcc (of the offered format whose SPA format, or whose
    /// SPA format without alpha, was chosen; 0 when none matches).
    pub drm_format: u32,
    /// The fixed modifier, `None` for memfd buffers (with
    /// [`NegotiatedFormat::dont_fixate`], the choice's default).
    pub modifier: Option<u64>,
    /// The frame size in pixels.
    pub width: u32,
    /// The frame size in pixels.
    pub height: u32,
    /// The negotiated maximum frame rate, as numerator and denominator.
    pub max_framerate: (u32, u32),
    /// PipeWire left the modifier to the producer
    /// (`SPA_POD_PROP_FLAG_DONT_FIXATE`): the owner probes an allocation
    /// with [`NegotiatedFormat::modifier_choices`] and calls
    /// [`VideoStream::update_formats`] with the one it got (a format with
    /// that single modifier first, as the portal does); no buffers are
    /// negotiated until then. With fewer than one candidate the choice is
    /// invalid (the portal falls back to memfd then).
    pub dont_fixate: bool,
    /// The candidate modifiers of a `DONT_FIXATE` choice (its values after
    /// the default, as the portal reads them).
    pub modifier_choices: Vec<u64>,
}

/// The plane layout of the buffers of the current format, for the
/// `Buffers` param (the portal's `blocks`, `size`, `stride`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BufferLayout {
    /// Planes per buffer (`gbm_device_get_format_modifier_plane_count` for
    /// dmabufs in the portal; 0 counts as 1).
    pub blocks: u32,
    /// Bytes of a plane (memfd only; 0 leaves it out).
    pub size: u32,
    /// Bytes per row (memfd only; 0 leaves it out).
    pub stride: u32,
}

/// The memory of one plane of a buffer, allocated by the portal.
#[derive(Debug)]
pub struct BufferPlane {
    /// A dmabuf or memfd.
    pub fd: OwnedFd,
    /// Offset of the plane in `fd`.
    pub offset: u32,
    /// Bytes per row.
    pub stride: u32,
    /// Bytes of the plane (memfd: `stride * height`).
    pub size: u32,
}

/// The kind of memory of a buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BufferMemory {
    /// `SPA_DATA_MemFd`, mappable.
    #[default]
    MemFd,
    /// `SPA_DATA_DmaBuf`.
    DmaBuf,
}

/// A buffer of the stream.
#[derive(Debug)]
pub struct StreamBuffer {
    /// Its id among the stream's buffers.
    pub id: u32,
    /// The memory kind.
    pub memory: BufferMemory,
    /// The planes (empty until the portal fills them in `add_buffer`).
    pub planes: Vec<BufferPlane>,
}

/// A damaged rectangle in buffer pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DamageRect {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

/// The metadata of a queued frame, as the portal writes it (header, video
/// transform, video damage).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameMeta {
    /// `spa_meta_header.pts` in nanoseconds.
    pub pts: i64,
    /// `spa_meta_header.seq`.
    pub seq: u64,
    /// The frame was not captured (`SPA_META_HEADER_FLAG_CORRUPTED` and the
    /// chunk's corrupted flag).
    pub corrupted: bool,
    /// `spa_meta_videotransform.transform` (a `wl_output_transform` value).
    pub transform: u32,
    /// Up to four damaged rectangles; more become one full-frame rectangle.
    pub damage: Vec<DamageRect>,
}

/// The state of the stream (`enum pw_stream_state`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StreamState {
    /// `PW_STREAM_STATE_ERROR`.
    Error,
    /// `PW_STREAM_STATE_UNCONNECTED`.
    #[default]
    Unconnected,
    /// `PW_STREAM_STATE_CONNECTING`.
    Connecting,
    /// `PW_STREAM_STATE_PAUSED`.
    Paused,
    /// `PW_STREAM_STATE_STREAMING`.
    Streaming,
}

/// `state_changed`: the new state and, for `StreamState::Error`, the error.
pub type StateChangedFn = Rc<dyn Fn(StreamState, Option<&str>)>;
/// `param_changed` with `SPA_PARAM_Format`.
pub type FormatChangedFn = Rc<dyn Fn(&NegotiatedFormat)>;
/// `add_buffer`: the owner fills the buffer's planes.
pub type AddBufferFn = Rc<dyn Fn(&mut StreamBuffer)>;
/// `remove_buffer`.
pub type RemoveBufferFn = Rc<dyn Fn(&StreamBuffer)>;

/// What the stream tells its owner (`struct pw_stream_events`, the parts
/// the portal uses).
#[derive(Default)]
pub struct StreamEvents {
    /// The state changed (`state_changed`); the string is the error.
    pub state_changed: Option<StateChangedFn>,
    /// The format was fixed (`param_changed` with `SPA_PARAM_Format`).
    pub format_changed: Option<FormatChangedFn>,
    /// A buffer was added and needs memory (`add_buffer`): the owner fills
    /// its planes.
    pub add_buffer: Option<AddBufferFn>,
    /// A buffer is gone (`remove_buffer`).
    pub remove_buffer: Option<RemoveBufferFn>,
}

/// An error of the stream.
#[derive(Debug)]
pub enum Error {
    /// The protocol layer failed.
    PipeWire(String),
    /// The stream is not in a state that allows the call.
    InvalidState,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::PipeWire(message) => write!(f, "PipeWire: {message}"),
            Error::InvalidState => f.write_str("the stream is not in a state that allows this"),
        }
    }
}

impl std::error::Error for Error {}

/// A connection a [`VideoStream`] can be created on.
pub trait StreamCore {
    /// The [`Remote`] the stream's client node lives on.
    fn stream_remote(&self) -> Result<Remote, Error>;
}

impl StreamCore for Remote {
    fn stream_remote(&self) -> Result<Remote, Error> {
        Ok(self.clone())
    }
}

impl StreamCore for hypertk_pipewire::remote::Core {
    /// hypertk-pipewire's `Core` keeps its object map, its sending and the
    /// daemon's memory private, so it cannot host a client node: use a
    /// [`Remote`] (connected the same way) instead.
    fn stream_remote(&self) -> Result<Remote, Error> {
        Err(Error::PipeWire(
            "hypertk_pipewire::Core cannot host a client node; connect a \
             hyperwm_pipewire_stream::Remote"
                .to_string(),
        ))
    }
}

/// A PipeWire video source stream (`pw_stream` with
/// `PW_DIRECTION_OUTPUT`, `PW_STREAM_FLAG_DRIVER | PW_STREAM_FLAG_ALLOC_BUFFERS`).
/// Dropping it disconnects it.
pub struct VideoStream {
    inner: Rc<stream::StreamInner>,
}

impl std::fmt::Debug for VideoStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoStream")
            .field("node_id", &self.node_id())
            .field("state", &self.state())
            .finish()
    }
}

impl VideoStream {
    /// Creates the stream's client node on `core` and connects it with
    /// `params` (`pw_stream_new` and `pw_stream_connect`). The state goes
    /// to `Connecting` before this returns.
    pub fn connect(
        core: &impl StreamCore,
        params: StreamParams,
        events: StreamEvents,
    ) -> Result<VideoStream, Error> {
        let remote = core.stream_remote()?;
        let inner = stream::StreamInner::connect(remote.inner.clone(), params, events)?;
        Ok(VideoStream { inner })
    }

    /// The node id, once the server assigned it (`pw_stream_get_node_id`).
    pub fn node_id(&self) -> Option<u32> {
        self.inner.node_id()
    }

    /// The node's `object.serial`, once known (0 when absent).
    pub fn serial(&self) -> u64 {
        self.inner.serial()
    }

    /// The current state.
    pub fn state(&self) -> StreamState {
        self.inner.stream_state()
    }

    /// Offers new formats (`pw_stream_update_params` with EnumFormat):
    /// renegotiation, also with one fixed modifier after a probe.
    pub fn update_formats(&self, formats: &[VideoFormat]) -> Result<(), Error> {
        self.inner.update_formats(formats)
    }

    /// Offers new formats at a new size and frame rate (the portal's
    /// `updateStreamParam` after the captured size changed).
    pub fn update_video(
        &self,
        width: u32,
        height: u32,
        max_framerate: u32,
        formats: &[VideoFormat],
    ) -> Result<(), Error> {
        self.inner
            .update_video(width, height, max_framerate, formats)
    }

    /// The plane layout of the current format's buffers. Called from
    /// [`StreamEvents::format_changed`] it shapes the `Buffers` param the
    /// stream sets when the callback returns; called later it sets the
    /// param again. Without it: one plane, and for memfds the stride of the
    /// format's bytes per pixel and `stride * height`.
    pub fn set_buffer_layout(&self, layout: BufferLayout) -> Result<(), Error> {
        self.inner.set_buffer_layout(layout)
    }

    /// A free buffer, if any (`pw_stream_dequeue_buffer`).
    pub fn dequeue_buffer(&self) -> Option<u32> {
        self.inner.dequeue_buffer()
    }

    /// Queues a filled buffer with its metadata (`pw_stream_queue_buffer`)
    /// and triggers the graph (the stream drives it).
    pub fn queue_buffer(&self, buffer: u32, meta: &FrameMeta) -> Result<(), Error> {
        self.inner.queue_buffer(buffer, meta)
    }

    /// Returns queued buffers to the free queue (`pw_stream_flush(stream,
    /// false)`, which the portal calls before disconnecting).
    pub fn flush(&self) {
        self.inner.flush();
    }

    /// Disconnects and destroys the node (`pw_stream_disconnect`); the
    /// owner sees `remove_buffer` for every buffer and the state
    /// `Unconnected`.
    pub fn disconnect(&self) {
        self.inner.disconnect();
    }
}

impl Drop for VideoStream {
    fn drop(&mut self) {
        self.inner.disconnect();
    }
}
