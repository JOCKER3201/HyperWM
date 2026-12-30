// Ported from libei 1.6.0 (MIT):
//   src/libeis-ping.c
// See LICENSES/libei-MIT.txt.

use crate::libeis::queue_pong_event;
use crate::libeis_client::Client;
use crate::libeis_connection::PingCallback;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

struct PingInner {
    id: u64,
    user_data: RefCell<Option<Rc<dyn Any>>>,
    client: Client,
    is_done: Cell<bool>,
}

/// A ping to a client (`struct eis_ping`). The reply arrives as an `EventType::Pong` event
/// carrying the same handle.
#[derive(Clone)]
pub struct Ping(Rc<PingInner>);

impl PartialEq for Ping {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

static PING_ID: AtomicU64 = AtomicU64::new(0);

impl Client {
    /// `eis_client_new_ping()`
    pub fn new_ping(&self) -> Ping {
        Ping(Rc::new(PingInner {
            id: PING_ID.fetch_add(1, Ordering::Relaxed) + 1,
            user_data: RefCell::new(None),
            client: self.clone(),
            is_done: Cell::new(false),
        }))
    }
}

impl Ping {
    /// `eis_ping_get_id()`
    pub fn id(&self) -> u64 {
        self.0.id
    }

    /// `eis_ping_set_user_data()`
    pub fn set_user_data(&self, data: Option<Rc<dyn Any>>) {
        *self.0.user_data.borrow_mut() = data;
    }

    /// `eis_ping_get_user_data()`
    pub fn user_data(&self) -> Option<Rc<dyn Any>> {
        self.0.user_data.borrow().clone()
    }

    /// `eis_ping()`: sends the ping; the pong is queued as an event once the client answers
    /// (or, if the client goes away first, as a fake pong).
    pub fn ping(&self) {
        let client = self.0.client.clone();
        let Some(connection) = client.connection() else {
            // PORT: libeis asserts a connection exists; answer with a pong instead of crashing.
            self.0.is_done.set(true);
            queue_pong_event(&client, self);
            return;
        };
        let on_pong_ping = self.clone();
        let on_destroy_ping = self.clone();
        let cb = PingCallback::new(
            &client,
            Some(Box::new(move |client| {
                on_pong_ping.0.is_done.set(true);
                queue_pong_event(client, &on_pong_ping);
            })),
            Some(Box::new(move |client| {
                // This is only called if we never received a pong, we got disconnected:
                // queue a fake pong event
                if !on_destroy_ping.0.is_done.get() {
                    queue_pong_event(client, &on_destroy_ping);
                }
            })),
        );
        let rc = connection.ping(&client, cb);
        if rc.is_err() {
            self.0.is_done.set(true);
            queue_pong_event(&client, self);
            client.disconnect();
        }
    }
}
