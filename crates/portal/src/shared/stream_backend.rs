// The PipeWire side of the screencast as the portal sees it.
//
// `IStreamFactory` is the portal's connection to PipeWire (context and core:
// hyperwm-pipewire-stream's Remote) and `IStream` one stream. The portal's
// own logic (formats, fixation, buffers, metadata, the frame loop) stays in
// portals/screencopy.rs; these traits are the calls it makes.
// `PipewireStreamFactory` implements them on hyperwm-pipewire-stream (unit
// pipewire-stream) over hypertk-pipewire's core; the tests implement them
// with a fake stream.

use std::rc::Rc;

use hyperwm_pipewire_stream::{
    BufferLayout, FrameMeta, Remote, StreamEvents, StreamParams, StreamState, VideoFormat,
    VideoStream,
};

use crate::helpers::environment;
use crate::log;

/// One `EnumFormat` param the portal offers (from `build_format` /
/// `fixate_format`): a format, its size and frame rate, and its
/// modifiers (empty for memfd).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FormatParam {
    /// The DRM fourcc.
    pub drm_format: u32,
    /// `SPA_VIDEO_FORMAT_*` of the fourcc.
    pub spa_format: u32,
    /// The modifiers: several (don't-fixate enumeration), one (a fixated
    /// format), none (memfd).
    pub modifiers: Vec<u64>,
    /// Whether this param fixates its one modifier (`fixate_format`).
    pub fixated: bool,
    pub width: u32,
    pub height: u32,
    /// The highest frame rate (the upper bound of the stream's maximum frame rate).
    pub framerate: u32,
}

impl FormatParam {
    /// The stream contract's form of this param: `build_format`'s modifiers
    /// are an enumeration PipeWire leaves to the portal even when there is
    /// only one, `fixate_format`'s one modifier is fixed.
    pub fn video_format(&self) -> VideoFormat {
        VideoFormat {
            drm_format: self.drm_format,
            spa_format: self.spa_format,
            modifiers: self.modifiers.clone(),
            dont_fixate: !self.fixated && !self.modifiers.is_empty(),
        }
    }
}

/// `pw_stream` as the portal uses it.
pub trait IStream {
    /// `pw_stream_get_node_id` (`None`: `SPA_ID_INVALID`).
    fn node_id(&self) -> Option<u32>;
    /// The node's `object.serial` (0 when unknown).
    fn serial(&self) -> u64;
    /// The stream's state.
    fn state(&self) -> StreamState;
    /// `pw_stream_update_params` with new `EnumFormat`s (at their size and
    /// frame rate).
    fn update_params(&self, params: &[FormatParam]) -> bool;
    /// The `Buffers` param's plane count, size and stride (from `build_buffer`
    /// after a format change).
    fn set_buffer_layout(&self, blocks: u32, size: u32, stride: u32);
    /// `pw_stream_dequeue_buffer`: a free buffer's id.
    fn dequeue_buffer(&self) -> Option<u32>;
    /// `pw_stream_queue_buffer` with the frame's metadata.
    fn queue_buffer(&self, buffer: u32, meta: &FrameMeta) -> bool;
    /// `pw_stream_flush`, `pw_stream_disconnect` and `pw_stream_destroy`.
    fn disconnect(&self);
}

/// `pw_context` + `pw_core`: makes streams.
pub trait IStreamFactory {
    /// Whether the connection to PipeWire is usable.
    fn good(&self) -> bool;
    /// `pw_stream_new` with `media.class = Video/Source` and
    /// `pw_stream_connect(PW_DIRECTION_OUTPUT, PW_ID_ANY, DRIVER |
    /// ALLOC_BUFFERS, params)`; `buffers` is (default, minimum, maximum).
    fn create_stream(
        &self,
        name: &str,
        params: &[FormatParam],
        buffers: (u32, u32, u32),
        events: StreamEvents,
    ) -> Option<Rc<dyn IStream>>;
}

/// The factory on PipeWire itself: hyperwm-pipewire-stream's remote and
/// streams.
pub struct PipewireStreamFactory {
    core: Option<Remote>,
}

impl PipewireStreamFactory {
    /// `pw_context_new` + `pw_context_connect` (`$PIPEWIRE_REMOTE`,
    /// `$PIPEWIRE_RUNTIME_DIR`, `$XDG_RUNTIME_DIR`) on the thread's loop.
    pub fn connect() -> PipewireStreamFactory {
        let options =
            hypertk_pipewire::connection::ConnectOptions::from_lookup(environment::lookup_os);
        match Remote::connect(&options) {
            Ok(core) => {
                log!(Log, "[pipewire] connected");
                PipewireStreamFactory { core: Some(core) }
            }
            Err(e) => {
                log!(
                    Err,
                    "[pipewire] pw didn't allow for a context connection ({})",
                    e
                );
                PipewireStreamFactory { core: None }
            }
        }
    }
}

impl Drop for PipewireStreamFactory {
    fn drop(&mut self) {
        if let Some(core) = self.core.take() {
            core.disconnect();
        }
    }
}

impl IStreamFactory for PipewireStreamFactory {
    fn good(&self) -> bool {
        self.core.as_ref().is_some_and(Remote::is_connected)
    }

    fn create_stream(
        &self,
        name: &str,
        params: &[FormatParam],
        buffers: (u32, u32, u32),
        events: StreamEvents,
    ) -> Option<Rc<dyn IStream>> {
        let core = self.core.as_ref()?;
        let first = params.first()?;
        let stream_params = StreamParams {
            name: name.to_owned(),
            formats: params.iter().map(FormatParam::video_format).collect(),
            width: first.width,
            height: first.height,
            max_framerate: first.framerate,
            buffers,
        };
        match VideoStream::connect(core, stream_params, events) {
            Ok(stream) => Some(Rc::new(PipewireStream { stream })),
            Err(e) => {
                log!(Err, "[pipewire] refused to create stream ({})", e);
                None
            }
        }
    }
}

/// A hyperwm-pipewire-stream stream.
struct PipewireStream {
    stream: VideoStream,
}

impl IStream for PipewireStream {
    fn node_id(&self) -> Option<u32> {
        self.stream.node_id()
    }

    fn serial(&self) -> u64 {
        self.stream.serial()
    }

    fn state(&self) -> StreamState {
        self.stream.state()
    }

    fn update_params(&self, params: &[FormatParam]) -> bool {
        let formats: Vec<VideoFormat> = params.iter().map(FormatParam::video_format).collect();
        let result = match params.first() {
            Some(first) => {
                self.stream
                    .update_video(first.width, first.height, first.framerate, &formats)
            }
            None => self.stream.update_formats(&formats),
        };
        match result {
            Ok(()) => true,
            Err(e) => {
                log!(Err, "[pipewire] update params failed ({})", e);
                false
            }
        }
    }

    fn set_buffer_layout(&self, blocks: u32, size: u32, stride: u32) {
        if let Err(e) = self.stream.set_buffer_layout(BufferLayout {
            blocks,
            size,
            stride,
        }) {
            log!(Err, "[pipewire] buffer layout failed ({})", e);
        }
    }

    fn dequeue_buffer(&self) -> Option<u32> {
        self.stream.dequeue_buffer()
    }

    fn queue_buffer(&self, buffer: u32, meta: &FrameMeta) -> bool {
        match self.stream.queue_buffer(buffer, meta) {
            Ok(()) => true,
            Err(e) => {
                log!(Err, "[pipewire] queue buffer failed ({})", e);
                false
            }
        }
    }

    fn disconnect(&self) {
        self.stream.flush();
        self.stream.disconnect();
    }
}

#[cfg(test)]
mod tests {
    use crate::shared::screencopy_shared::{build_format, fixate_format};

    // DRM_FORMAT_XRGB8888.
    const XRGB8888: u32 = 0x3432_5258;

    #[test]
    fn build_format_leaves_even_one_modifier_to_the_portal() {
        // `build_format` writes a DONT_FIXATE enumeration for any modifier
        // count above zero.
        let one = build_format(XRGB8888, 64, 32, 60, &[0]).video_format();
        assert_eq!(one.modifiers, [0]);
        assert!(one.dont_fixate);
        let two = build_format(XRGB8888, 64, 32, 60, &[1, 0]).video_format();
        assert!(two.dont_fixate);
    }

    #[test]
    fn fixate_format_and_shm_are_not_enumerations() {
        let fixed = fixate_format(XRGB8888, 64, 32, 60, 1).video_format();
        assert_eq!(fixed.modifiers, [1]);
        assert!(!fixed.dont_fixate);
        let shm = build_format(XRGB8888, 64, 32, 60, &[]).video_format();
        assert!(shm.modifiers.is_empty());
        assert!(!shm.dont_fixate);
    }
}
