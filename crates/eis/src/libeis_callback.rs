// Ported from libei 1.6.0 (MIT):
//   src/libeis-callback.c
//   src/libeis-callback.h
// See LICENSES/libei-MIT.txt.
//
// PORT: the C destructor unregisters the object when the last ref goes; here `send_done` does it.

use crate::brei_shared::ProtoObject;
use crate::ei_proto::{ei_callback, ei_connection};
use crate::libeis_client::{Client, Target};
use std::rc::Rc;

/// The server side of an `ei_callback` object created by `ei_connection.sync`.
pub(crate) struct Callback {
    pub proto: ProtoObject,
}

impl Callback {
    /// `eis_callback_new()`
    pub fn new(client: &Client, new_id: u64, version: u32) -> Rc<Callback> {
        let callback = Rc::new(Callback {
            proto: ProtoObject {
                id: new_id,
                version,
            },
        });
        client.register_object(
            callback.proto,
            &ei_callback::INTERFACE,
            Target::Callback(callback.clone()),
        );
        callback
    }

    /// `eis_sync_event_send_done()`: fires the callback and destroys the object.
    pub fn send_done(&self, client: &Client) {
        log_debug!(client, "object {:#x}: connection sync done", self.proto.id);
        let rc = ei_callback::event_done(client, self.proto, 0);
        client.unregister_object(self.proto.id);
        if let Err(e) = rc {
            client.disconnect_with_reason(
                ei_connection::DisconnectReason::ERROR.0,
                Some(&e.to_string()),
            );
        }
    }
}
