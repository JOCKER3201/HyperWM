// Ported from libei 1.6.0 (MIT):
//   src/libeis-handshake.c
//   src/libeis-handshake.h
// See LICENSES/libei-MIT.txt.

use crate::brei_shared::{BreiResult, HandlerResult, ProtoObject};
use crate::ei_proto::{self, ei_connection, ei_handshake};
use crate::libeis::queue_connect_event;
use crate::libeis_client::{Client, InterfaceVersions, Target};
use crate::libeis_connection::{Connection, PingCallback};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The server side of the `ei_handshake` object, which has the fixed id 0 and lives until the
/// connection was set up (`struct eis_handshake`).
pub(crate) struct Handshake {
    pub proto: ProtoObject,
    server_versions: InterfaceVersions,
    client_versions: Cell<InterfaceVersions>,
    name: RefCell<Option<String>>,
    is_sender: Cell<bool>,
}

impl Handshake {
    /// `eis_handshake_new()`: registers the object and sends the `handshake_version` event.
    pub fn new(client: &Client, versions: &InterfaceVersions) -> Rc<Handshake> {
        let setup = Rc::new(Handshake {
            // This object is always v1 until the client tells us otherwise
            proto: ProtoObject { id: 0, version: 1 },
            server_versions: *versions,
            client_versions: Cell::new(InterfaceVersions::default()),
            name: RefCell::new(None),
            is_sender: Cell::new(false),
        });
        client.register_object(
            setup.proto,
            &ei_handshake::INTERFACE,
            Target::Handshake(setup.clone()),
        );
        let _ = ei_handshake::event_handshake_version(client, setup.proto, versions.ei_handshake);
        setup
    }
}

/// The request handler (`struct eis_handshake_interface`).
pub(crate) fn handle_request(
    client: &Client,
    setup: &Rc<Handshake>,
    request: ei_handshake::Request,
) -> HandlerResult {
    let protocol = ei_connection::DisconnectReason::PROTOCOL.0;
    let value = ei_connection::DisconnectReason::VALUE.0;
    match request {
        // client_msg_handshake_version()
        ei_handshake::Request::HandshakeVersion { version } => {
            log_debug!(
                client,
                "client {:#x} supports handshake version {}",
                client.id(),
                version
            );

            if version == 0 {
                return Err(BreiResult::new(
                    value,
                    format!("Invalid handshake version {version}"),
                ));
            }
            let mut cv = setup.client_versions.get();
            if cv.ei_handshake != 0 {
                return Err(BreiResult::new(protocol, "Duplicate handshake version"));
            }
            if version > setup.server_versions.ei_handshake {
                return Err(BreiResult::new(
                    protocol,
                    format!("Invalid handshake version {version}d"),
                ));
            }
            cv.ei_handshake = setup.server_versions.ei_handshake.min(version);
            setup.client_versions.set(cv);
            Ok(())
        }
        // client_msg_finish()
        ei_handshake::Request::Finish => finish(client, setup),
        // client_msg_name()
        ei_handshake::Request::Name { name } => {
            if setup.client_versions.get().ei_handshake == 0 {
                return Err(BreiResult::new(protocol, "Missing handshake versions"));
            }
            if setup.name.borrow().is_some() {
                return Err(BreiResult::new(protocol, "Duplicate client name"));
            }
            *setup.name.borrow_mut() = name;
            Ok(())
        }
        // client_msg_context_type()
        ei_handshake::Request::ContextType { context_type } => {
            if setup.client_versions.get().ei_handshake == 0 {
                return Err(BreiResult::new(protocol, "Missing handshake versions"));
            }
            match context_type {
                v if v == ei_handshake::ContextType::SENDER.0 => {
                    setup.is_sender.set(true);
                    Ok(())
                }
                v if v == ei_handshake::ContextType::RECEIVER.0 => {
                    setup.is_sender.set(false);
                    Ok(())
                }
                v => Err(BreiResult::new(value, format!("Invalid context type {v}"))),
            }
        }
        // client_msg_interface_version()
        ei_handshake::Request::InterfaceVersion { name, version } => {
            if setup.client_versions.get().ei_handshake == 0 {
                return Err(BreiResult::new(protocol, "Missing handshake versions"));
            }
            let name = name.unwrap_or_default();
            if name == ei_handshake::NAME {
                return Err(BreiResult::new(
                    protocol,
                    format!("{name} may not be used in interface_version"),
                ));
            }
            log_debug!(
                client,
                "client {:#x} supports {} version {}",
                client.id(),
                name,
                version
            );

            if version == 0 {
                return Err(BreiResult::new(
                    value,
                    format!("Invalid {name} version {version}"),
                ));
            }
            let mut cv = setup.client_versions.get();
            let mut sv = setup.server_versions;
            // ei_handshake is not handled here; unknown interfaces are ignored
            if let (Some(c), Some(s)) = (cv.get_mut(&name), sv.get_mut(&name)) {
                // Versions must not be set twice
                if *c != 0 {
                    return Err(BreiResult::new(
                        protocol,
                        format!("Duplicate {name} version"),
                    ));
                }
                *c = (*s).min(version);
                setup.client_versions.set(cv);
            }
            Ok(())
        }
    }
}

fn finish(client: &Client, setup: &Rc<Handshake>) -> HandlerResult {
    let cv = setup.client_versions.get();
    // Required interfaces - immediate disconnection if missing
    if cv.ei_handshake == 0 || cv.ei_connection == 0 || cv.ei_callback == 0 || cv.ei_pingpong == 0 {
        return Err(BreiResult::new(
            ei_connection::DisconnectReason::PROTOCOL.0,
            "Missing versions for required interfaces",
        ));
    }

    // ei_callback needs a client-created object, so we must tell the client
    // about our version. But for convenience and to make sure this all works
    // send all our versions down the wire
    for (name, version) in cv.in_announce_order() {
        if version != 0 {
            let _ = ei_handshake::event_interface_version(client, setup.proto, name, version);
        }
    }

    client.setup_done(setup.name.borrow().clone(), setup.is_sender.get(), cv);

    let connection = Connection::new(client);
    client.set_connection(Some(connection.clone()));
    let _ = ei_handshake::event_connection(
        client,
        setup.proto,
        client.get_next_serial(),
        connection.proto.id,
        connection.proto.version,
    );

    // These aren't required but libei is pointless without them, so let's enforce them
    // by establishing the connection and immediately sending the disconnect
    if cv.ei_seat == 0 || cv.ei_device == 0 {
        client.disconnect();
    } else {
        let cb = PingCallback::new(client, Some(Box::new(queue_connect_event)), None);
        // Force a ping/pong. This isn't necessary but it doesn't hurt much here
        // and it ensures that any client implementation doesn't have that part missing
        let _ = connection.ping(client, cb);
    }

    // The handshake object is destroyed by the EIS implementation after the connection event.
    client.unregister_object(setup.proto.id);
    client.clear_setup();
    let _ = ei_proto::INTERFACE_COUNT;
    Ok(())
}
