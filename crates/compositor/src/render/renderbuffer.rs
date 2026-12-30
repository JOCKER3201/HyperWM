// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-vulkan; docs/PICTURE.md. The
// interface is the architect's contract; the implementation is
// `render::vk::vk_renderbuffer`.
//
// The data members of `IRenderbuffer` live in `RenderbufferBase` (docs/CONVENTIONS.md section 6); the constructor is `RenderbufferBase::new`.
// The buffer's destroy listener is installed by the implementation with `RenderbufferBase::listen_destroy` right after construction, with a closure holding its own weak pointer (a base struct has no `self` to capture).

use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_utils::memory::{Castable, Mut, Sp, Wp};
use hyperwm_utils::signal::ListenerHandle;

use crate::render::framebuffer::IFramebuffer;

/// The renderbuffer listeners.
#[derive(Default)]
pub struct RenderbufferListeners {
    pub destroy_buffer: ListenerHandle,
}

/// The data members of `IRenderbuffer`.
pub struct RenderbufferBase {
    /// The backend buffer.
    pub buffer: Mut<Wp<dyn IBuffer>>,
    /// The framebuffer.
    pub framebuffer: Mut<Sp<dyn IFramebuffer>>,
    /// The good.
    pub good: Mut<bool>,
    /// The listeners.
    pub listeners: Mut<RenderbufferListeners>,
}

impl RenderbufferBase {
    /// The buffer's destroy listener tells the renderer (`on_renderbuffer_destroy`).
    pub fn new(buffer: Sp<dyn IBuffer>, format: u32) -> RenderbufferBase {
        let _ = format;
        RenderbufferBase {
            buffer: Mut::new(buffer.downgrade()),
            framebuffer: Mut::new(Sp::null()),
            good: Mut::new(false),
            listeners: Mut::new(RenderbufferListeners::default()),
        }
    }

    /// `on_destroy` runs when the buffer is destroyed (the implementation tells the renderer).
    pub fn listen_destroy(&self, buffer: &Sp<dyn IBuffer>, on_destroy: impl Fn() + 'static) {
        let listener = buffer
            .buffer_base()
            .events
            .destroy
            .listen(move |_| on_destroy());
        self.listeners.borrow_mut().destroy_buffer = listener;
    }
}

/// An output buffer the renderer draws into.
pub trait IRenderbuffer: Castable {
    /// The embedded data members.
    fn renderbuffer_base(&self) -> &RenderbufferBase;

    /// Whether the renderbuffer is usable. Not meant to be overridden.
    fn good(&self) -> bool {
        self.renderbuffer_base().good.get()
    }

    /// The renderbuffer's framebuffer. Not meant to be overridden.
    fn get_fb(&self) -> Sp<dyn IFramebuffer> {
        self.renderbuffer_base().framebuffer.get()
    }

    fn bind(&self);

    fn unbind(&self);
}
