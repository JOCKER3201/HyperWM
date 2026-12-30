// Ported from libei 1.6.0 (MIT):
//   src/libeis-pingpong.c
//   src/libeis-pingpong.h
// See LICENSES/libei-MIT.txt.
//
// PORT: the pingpong callback (`eis_pingpong_func` plus its data pointer) is the owning `PingCallback`.

use crate::brei_shared::{HandlerResult, ProtoObject};
use crate::ei_proto::ei_pingpong;
use crate::libeis_client::{Client, Target};
use crate::libeis_connection::PingCallback;
use std::rc::Rc;

/// The server side of an `ei_pingpong` object created by an `ei_connection.ping` event.
pub(crate) struct Pingpong {
    pub proto: ProtoObject,
    pub callback: Rc<PingCallback>,
}

impl Pingpong {
    /// `eis_pingpong_new()`
    pub fn new(client: &Client, callback: Rc<PingCallback>) -> Rc<Pingpong> {
        let pingpong = Rc::new(Pingpong {
            proto: ProtoObject {
                id: client.get_new_id(),
                version: 1, /* FIXME (upstream) */
            },
            callback,
        });
        client.register_object(
            pingpong.proto,
            &ei_pingpong::INTERFACE,
            Target::Pingpong(pingpong.clone()),
        );
        pingpong
    }
}

/// The request handler (`struct eis_pingpong_interface`).
pub(crate) fn handle_request(
    client: &Client,
    pingpong: &Rc<Pingpong>,
    request: ei_pingpong::Request,
) -> HandlerResult {
    match request {
        // client_msg_done()
        ei_pingpong::Request::Done { callback_data: _ } => {
            if let Some(connection) = client.connection() {
                connection.pingpong_callback(client, pingpong);
            }
            Ok(())
        }
    }
}
