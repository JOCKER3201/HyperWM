// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// A `dev_t` arrives as its bytes; Linux's dev_t is 64 bits with both libcs, so the size check is against 8.

use std::rc::Rc;

use hypertk_protocols::ext_image_capture_source_v1 as ext_ics;
use hypertk_protocols::ext_image_copy_capture_v1 as ext_icc;
use hypertk_protocols::wayland;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp};

/// `sizeof(dev_t)` on Linux.
const DEV_T_SIZE: usize = 8;

/// A dmabuf format and its modifiers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DmabufFormat {
    pub format: u32,
    pub modifiers: Vec<u64>,
}

/// The buffer constraints the compositor announces for a capture.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Constraints {
    pub width: u32,
    pub height: u32,
    pub shm_formats: Vec<u32>,
    pub dmabuf_formats: Vec<DmabufFormat>,
    pub device: Option<u64>,
}

/// A damaged region of a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Damage {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// A frame the compositor delivered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub transform: u32,
    pub timestamp_ns: u64,
    pub damage: [Damage; 4],
    pub damage_count: usize,
}

/// Why a frame failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Unknown,
    BufferConstraints,
    Stopped,
}

type VoidCallback = Rc<dyn Fn()>;
type ReadyCallback = Rc<dyn Fn(&Frame)>;
type FailedCallback = Rc<dyn Fn(Failure)>;

/// A capture session of the image copy capture protocol.
pub struct ImageCopyCapture {
    pub on_constraints: Mut<Option<VoidCallback>>,
    pub on_stopped: Mut<Option<VoidCallback>>,
    pub on_ready: Mut<Option<ReadyCallback>>,
    pub on_failed: Mut<Option<FailedCallback>>,

    source: Mut<Sp<ext_ics::CcExtImageCaptureSourceV1>>,
    session: Mut<Sp<ext_icc::CcExtImageCopyCaptureSessionV1>>,
    frame: Mut<Sp<ext_icc::CcExtImageCopyCaptureFrameV1>>,
    buffer: Mut<Sp<wayland::CcWlBuffer>>,
    constraints: Mut<Constraints>,
    pending_constraints: Mut<Constraints>,
    frame_data: Mut<Frame>,
    ready: Mut<bool>,
    stopped: Mut<bool>,
    invalid_constraints: Mut<bool>,
    damage_overflow: Mut<bool>,
    self_: Wp<ImageCopyCapture>,
}

impl Object for ImageCopyCapture {
    fn destructor(&self) {
        self.stop();
    }
}

impl ImageCopyCapture {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ImageCopyCapture>,
        manager: Sp<ext_icc::CcExtImageCopyCaptureManagerV1>,
        source: Sp<ext_ics::CcExtImageCaptureSourceV1>,
        paint_cursors: bool,
    ) -> Self {
        let s = ImageCopyCapture {
            on_constraints: Mut::new(None),
            on_stopped: Mut::new(None),
            on_ready: Mut::new(None),
            on_failed: Mut::new(None),
            source: Mut::new(source),
            session: Mut::new(Sp::null()),
            frame: Mut::new(Sp::null()),
            buffer: Mut::new(Sp::null()),
            constraints: Mut::new(Constraints::default()),
            pending_constraints: Mut::new(Constraints::default()),
            frame_data: Mut::new(Frame::default()),
            ready: Mut::new(false),
            stopped: Mut::new(false),
            invalid_constraints: Mut::new(false),
            damage_overflow: Mut::new(false),
            self_: this.clone(),
        };

        let source = s.source.get();
        if !manager.valid()
            || manager.resource().is_none()
            || !source.valid()
            || source.resource().is_none()
        {
            s.stop();
            return s;
        }

        let options = if paint_cursors {
            ext_icc::ExtImageCopyCaptureManagerV1Options::PAINT_CURSORS
        } else {
            ext_icc::ExtImageCopyCaptureManagerV1Options(0)
        };
        let Some(proxy) = manager.send_create_session(&source, options) else {
            s.stop();
            return s;
        };
        let session = ext_icc::CcExtImageCopyCaptureSessionV1::new(proxy);
        s.session.set(session.clone());

        let t = this.clone();
        session.set_buffer_size(move |_, width, height| {
            let Some(this) = t.try_pin() else { return };
            {
                let mut pending = this.pending_constraints.borrow_mut();
                pending.width = width;
                pending.height = height;
            }
            if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
                this.invalid_constraints.set(true);
            }
        });
        let t = this.clone();
        session.set_shm_format(move |_, format| {
            if let Some(this) = t.try_pin() {
                this.pending_constraints
                    .borrow_mut()
                    .shm_formats
                    .push(format.0);
            }
        });
        let t = this.clone();
        session.set_dmabuf_device(move |_, device| {
            let Some(this) = t.try_pin() else { return };
            if device.len() != DEV_T_SIZE {
                this.invalid_constraints.set(true);
                return;
            }

            let mut value = [0u8; DEV_T_SIZE];
            value.copy_from_slice(device);
            this.pending_constraints.borrow_mut().device = Some(u64::from_ne_bytes(value));
        });
        let t = this.clone();
        session.set_dmabuf_format(move |_, format, modifiers| {
            let Some(this) = t.try_pin() else { return };
            if modifiers.len() % 8 != 0 {
                this.invalid_constraints.set(true);
                return;
            }

            let entry = DmabufFormat {
                format,
                modifiers: modifiers
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|c| u64::from_ne_bytes(*c))
                    .collect(),
            };
            this.pending_constraints
                .borrow_mut()
                .dmabuf_formats
                .push(entry);
        });
        let t = this.clone();
        session.set_done(move |_| {
            let Some(this) = t.try_pin() else { return };
            // The consumer may destroy this helper, including the executing callback's owner.
            let _session = this.session.get();
            let pending_invalid = {
                let pending = this.pending_constraints.borrow();
                pending.width == 0 || pending.height == 0
            };
            if this.invalid_constraints.get() || pending_invalid {
                let callback = this.on_stopped.get();
                this.stop();
                if let Some(callback) = callback {
                    callback();
                }
                return;
            }

            this.constraints.set(this.pending_constraints.take());
            this.invalid_constraints.set(false);
            this.ready.set(true);
            let callback = this.on_constraints.get();
            if let Some(callback) = callback {
                callback();
            }
        });
        let t = this.clone();
        session.set_stopped(move |_| {
            let Some(this) = t.try_pin() else { return };
            let _session = this.session.get();
            let callback = this.on_stopped.get();
            this.stop();
            if let Some(callback) = callback {
                callback();
            }
        });

        s
    }

    /// The buffer constraints the compositor announces for a capture.
    pub fn constraints(&self) -> Constraints {
        self.constraints.get()
    }

    /// Whether the capture's constraints are complete.
    pub fn ready(&self) -> bool {
        self.ready.get() && !self.stopped.get()
    }

    /// Whether a frame is waiting for the compositor.
    pub fn pending(&self) -> bool {
        self.frame.get().valid()
    }

    /// Whether the capture has stopped.
    pub fn stopped(&self) -> bool {
        self.stopped.get()
    }

    /// Asks for a frame into `buffer`.
    pub fn capture(&self, buffer: Sp<wayland::CcWlBuffer>) -> bool {
        if !self.ready() || self.pending() || !buffer.valid() || buffer.resource().is_none() {
            return false;
        }

        let session = self.session.get();
        let Some(proxy) = session.send_create_frame() else {
            self.cancel_frame();
            return false;
        };
        let frame = ext_icc::CcExtImageCopyCaptureFrameV1::new(proxy);
        self.frame.set(frame.clone());

        self.buffer.set(buffer);
        self.frame_data.set(Frame::default());
        self.damage_overflow.set(false);
        let (width, height) = {
            let c = self.constraints.borrow();
            (c.width as i32, c.height as i32)
        };

        let t = self.self_.clone();
        frame.set_transform(move |_, transform| {
            if let Some(this) = t.try_pin() {
                this.frame_data.borrow_mut().transform = transform.0;
            }
        });
        let t = self.self_.clone();
        frame.set_damage(move |_, x, y, w, h| {
            let Some(this) = t.try_pin() else { return };
            if this.damage_overflow.get() {
                return;
            }

            let mut data = this.frame_data.borrow_mut();
            if data.damage_count == data.damage.len() {
                data.damage = [Damage::default(); 4];
                data.damage[0] = Damage {
                    width,
                    height,
                    ..Default::default()
                };
                data.damage_count = 1;
                drop(data);
                this.damage_overflow.set(true);
                return;
            }

            let index = data.damage_count;
            data.damage[index] = Damage {
                x,
                y,
                width: w,
                height: h,
            };
            data.damage_count += 1;
        });
        let t = self.self_.clone();
        frame.set_presentation_time(move |_, sec_hi, sec_lo, nsec| {
            if let Some(this) = t.try_pin() {
                this.frame_data.borrow_mut().timestamp_ns =
                    ((((sec_hi as u64) << 32) | sec_lo as u64).wrapping_mul(1_000_000_000))
                        .wrapping_add(nsec as u64);
            }
        });
        let t = self.self_.clone();
        frame.set_ready(move |_| {
            let Some(this) = t.try_pin() else { return };
            let frame = this.frame.take();
            let data = this.frame_data.get();
            let callback = this.on_ready.get();
            // Destroy the protocol object before allowing the consumer to request another frame.
            frame.send_destroy();
            this.cancel_frame();
            if let Some(callback) = callback {
                callback(&data);
            }
        });
        let t = self.self_.clone();
        frame.set_failed(move |_, reason| {
            let Some(this) = t.try_pin() else { return };
            let frame = this.frame.take();
            let callback = this.on_failed.get();
            frame.send_destroy();
            this.cancel_frame();

            let mut failure = Failure::Unknown;
            match reason {
                ext_icc::ExtImageCopyCaptureFrameV1FailureReason::BUFFER_CONSTRAINTS => {
                    failure = Failure::BufferConstraints
                }
                ext_icc::ExtImageCopyCaptureFrameV1FailureReason::STOPPED => {
                    failure = Failure::Stopped;
                    this.stop();
                }
                _ => {}
            }

            if let Some(callback) = callback {
                callback(failure);
            }
        });

        let buffer = self.buffer.get();
        frame.send_attach_buffer(&buffer);
        frame.send_damage_buffer(0, 0, width, height);
        frame.send_capture();
        true
    }

    /// Cancels the pending frame.
    pub fn cancel_frame(&self) {
        self.frame.reset();
        self.buffer.reset();
        self.frame_data.set(Frame::default());
        self.damage_overflow.set(false);
    }

    /// Stops the capture.
    pub fn stop(&self) {
        self.stopped.set(true);
        self.cancel_frame();
        let session = self.session.take();
        if session.valid() {
            session.send_destroy();
        }
        drop(session);
        let source = self.source.take();
        if source.valid() {
            source.send_destroy();
        }
        drop(source);
        self.constraints.set(Constraints::default());
        self.pending_constraints.set(Constraints::default());
        self.ready.set(false);
        self.invalid_constraints.set(false);
    }
}
