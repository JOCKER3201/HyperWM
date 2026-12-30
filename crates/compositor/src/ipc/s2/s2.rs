// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ipc; docs/PICTURE.md section "IPC".
// Unit ipc wrote the file on the `Event`, `Socket2` and `post_event` the
// architect laid out. Every unit may add items with the same names and
// signatures; never change or remove an existing item.
//
// `sock()` is the global socket; the compositor's startup creates it in its `Priority` stage (`Socket2::create`, compositor.rs) and `post_event` of a missing socket is the callers' `try_pin` (docs/PICTURE.md section "IPC"). A `Socket2` without a transport (`Default`) posts nothing.
// `format_event` works on bytes: the 1,024 byte cut can split a UTF-8 sequence.
// HyperWM's own events are `bottomswipe` (posted by managers/input/touch.rs), `backgroundwindow` and `backgroundthaw` (posted by home/background.rs); they take the same path as the other events.

use std::rc::Rc;

use hyperwm_utils::global;
use hyperwm_utils::memory::{Global, Mut, Object, Up, make_unique};

use crate::ipc::s2::impl_::IImplementation;
use crate::ipc::s2::unix::UnixImpl;

/// The longest payload of an event line, in bytes.
pub const MAX_EVENT_DATA: usize = 1024;

/// The event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    pub event: String,
    pub data: String,
}

/// The socket2.
#[derive(Default)]
pub struct Socket2 {
    /// The transport of the socket.
    impl_: Mut<Option<Rc<dyn IImplementation>>>,
}

impl Object for Socket2 {}
hyperwm_utils::impl_castable!(Socket2);

/// Formats an event as `EVENT>>DATA
/// ` with the data cut at 1,024 bytes and
/// every newline of the data replaced by a space.
pub fn format_event(event: Event) -> Vec<u8> {
    let data = &event.data.as_bytes()[..event.data.len().min(MAX_EVENT_DATA)];
    let len = event.event.len();

    let mut event_string = Vec::with_capacity(len + 3 + data.len());
    event_string.extend_from_slice(event.event.as_bytes());
    event_string.extend_from_slice(b">>");
    event_string.extend_from_slice(data);
    event_string.push(b'\n');

    let end = event_string.len() - 1;
    for byte in &mut event_string[len + 2..end] {
        if *byte == b'\n' {
            *byte = b' ';
        }
    }

    event_string
}

impl Socket2 {
    /// Creates the socket: binds `.socket2.sock` in the instance directory.
    pub fn new() -> Socket2 {
        Socket2 {
            impl_: Mut::new(Some(Rc::new(UnixImpl::new()))),
        }
    }

    pub fn create() -> Up<Socket2> {
        make_unique(Socket2::new())
    }

    pub fn post_event(&self, event: Event) {
        let str = format_event(event);
        // the clone lets the transport drop its peers (destructors run) without the cell borrowed
        if let Some(impl_) = self.impl_.get() {
            impl_.send(str);
        }
    }
}

global!(static SOCKET2: Socket2);

/// The global event socket: set by the compositor's startup; unset before it.
pub fn sock() -> &'static Global<Socket2> {
    &SOCKET2
}
