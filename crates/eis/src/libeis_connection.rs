// Ported from libei 1.6.0 (MIT):
//   src/libeis-connection.c
//   src/libeis-connection.h
// See LICENSES/libei-MIT.txt.
//
// PORT: `eis_connection_ping_callback` is `PingCallback`, whose destroy hook runs in `Drop`.

use crate::brei_shared::{BreiResult, HandlerResult, ProtoObject, is_client_id};
use crate::ei_proto::ei_connection;
use crate::libeis::queue_sync_event;
use crate::libeis_callback::Callback;
use crate::libeis_client::{Client, ClientState, Target};
use crate::libeis_pingpong::Pingpong;
use rustix::io::Errno;
use std::cell::RefCell;
use std::rc::Rc;

type PingHook = Box<dyn Fn(&Client)>;

/// `struct eis_connection_ping_callback`: what to do when the client answers a ping.
pub(crate) struct PingCallback {
    client: Client,
    done: Option<PingHook>,
    destroy: Option<PingHook>,
}

impl PingCallback {
    /// `eis_connection_ping_callback_new()`
    pub fn new(
        client: &Client,
        done: Option<PingHook>,
        destroy: Option<PingHook>,
    ) -> Rc<PingCallback> {
        Rc::new(PingCallback {
            client: client.clone(),
            done,
            destroy,
        })
    }

    fn call_done(&self) {
        if let Some(done) = &self.done {
            done(&self.client);
        }
    }
}

impl Drop for PingCallback {
    fn drop(&mut self) {
        if let Some(destroy) = &self.destroy {
            destroy(&self.client);
        }
    }
}

/// The server side of the `ei_connection` object (`struct eis_connection`).
pub(crate) struct Connection {
    pub proto: ProtoObject,
    pending_pingpongs: RefCell<Vec<Rc<Pingpong>>>,
}

impl Connection {
    /// `eis_connection_new()`
    pub fn new(client: &Client) -> Rc<Connection> {
        let connection = Rc::new(Connection {
            proto: ProtoObject {
                id: client.get_new_id(),
                version: client.interface_versions().ei_connection,
            },
            pending_pingpongs: RefCell::new(Vec::new()),
        });
        client.register_object(
            connection.proto,
            &ei_connection::INTERFACE,
            Target::Connection(connection.clone()),
        );
        connection
    }

    /// `eis_connection_remove_pending_callbacks()`
    pub fn remove_pending_callbacks(&self) {
        let pending: Vec<Rc<Pingpong>> = std::mem::take(&mut *self.pending_pingpongs.borrow_mut());
        // PORT: the client's object registry also holds a handle to each pingpong, so the
        // callbacks must be unregistered here, in list order as `list_for_each_safe` does.
        // Otherwise the destroy hooks (the fake pongs) would run in hash map order.
        for pingpong in pending {
            pingpong
                .callback
                .client
                .unregister_object(pingpong.proto.id);
        }
    }

    /// `eis_connection_ping()`
    pub fn ping(&self, client: &Client, callback: Rc<PingCallback>) -> Result<(), Errno> {
        // This is double-wrapped because we only use this for debugging purposes for
        // now. The actual callback calls pingpong_callback with our connection,
        // then we call into the callback supplied to this function.
        let pingpong = Pingpong::new(client, callback);
        self.pending_pingpongs.borrow_mut().push(pingpong.clone());
        ei_connection::event_ping(
            client,
            self.proto,
            pingpong.proto.id,
            pingpong.proto.version,
        )
    }

    /// `pingpong_callback()`: the client answered a ping.
    pub fn pingpong_callback(&self, client: &Client, pingpong: &Rc<Pingpong>) {
        pingpong.callback.call_done();
        // remove from pending callbacks
        self.pending_pingpongs
            .borrow_mut()
            .retain(|p| !Rc::ptr_eq(p, pingpong));
        client.unregister_object(pingpong.proto.id);
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // Should be a noop
        self.remove_pending_callbacks();
    }
}

/// `DISCONNECT_IF_INVALID_ID()`
fn check_new_id(client: &Client, new_id: u64) -> HandlerResult {
    if !is_client_id(new_id) || !client.update_client_object_id(new_id) {
        log_bug_client!(
            client,
            "Invalid object id {new_id:#x}. Disconnecting client"
        );
        return Err(BreiResult::new(
            ei_connection::DisconnectReason::PROTOCOL.0,
            format!("Invalid object id {new_id:#x}."),
        ));
    }
    Ok(())
}

/// `DISCONNECT_IF_INVALID_VERSION()` for the `ei_callback` interface.
pub(crate) fn check_version(
    client: &Client,
    supported: u32,
    id: u64,
    version: u32,
) -> HandlerResult {
    if supported < version {
        log_bug!(
            client,
            "Received invalid version {version} for object id {id:#x}. Disconnecting"
        );
        return Err(BreiResult::new(
            ei_connection::DisconnectReason::PROTOCOL.0,
            format!("Received invalid version {version} for object id {id:#x}."),
        ));
    }
    Ok(())
}

/// The request handler (`intf_state_*` in libeis-client.c).
pub(crate) fn handle_request(
    client: &Client,
    _connection: &Rc<Connection>,
    request: ei_connection::Request,
) -> HandlerResult {
    // eis_client_get_interface(): no handlers once the client asked to disconnect
    if matches!(
        client.state(),
        ClientState::RequestedDisconnect | ClientState::Disconnected
    ) {
        return Ok(());
    }
    match request {
        // client_msg_sync()
        ei_connection::Request::Sync { callback, version } => {
            let new_id = callback;
            check_new_id(client, new_id)?;
            check_version(
                client,
                client.interface_versions().ei_connection,
                new_id,
                version,
            )?;
            let callback = Callback::new(client, new_id, version);
            queue_sync_event(client, callback);
            Ok(())
        }
        // client_msg_disconnect()
        ei_connection::Request::Disconnect => {
            // We need to drop the seats because that unrolls the EIS device state
            // so that EIS gets the correct DEVICE_REMOVED sequence, etc.
            // Then queue the DISCONNECTED event and wait for EIS to call
            // eis_client_disconnect()
            client.drop_seats();
            crate::libeis::queue_disconnect_event(client);
            client.set_state(ClientState::RequestedDisconnect);
            Ok(())
        }
    }
}
