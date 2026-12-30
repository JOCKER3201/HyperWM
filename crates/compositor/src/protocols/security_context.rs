// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The file descriptors are `OwnedFd`s (the generated `create_listener` handler hands them over owned); close-on-exec is set with `fcntl_setfd` through rustix.
// - The listen and close fd events capture a `Wp<SecurityContext>`; their handlers are closures. A failed `add_fd` yields no event source.
// - The sandboxed client's destroy listener is a listener on the client's `destroy_late` signal, dropped with the object.
// - `wl_client_create` takes ownership of the accepted descriptor, so the client fd is not kept; the close-on-exec flag is set on the client's descriptor after creation.
// - `destroy_resource` removes a manager; the contexts and managers are built with `make_shared_cyclic` because their handlers capture the object.

use std::os::fd::{AsFd, OwnedFd};

use hyperwm_protocols::security_context_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, EventSource, FdMask, Interface};

use crate::compositor::G_COMPOSITOR;
use crate::log;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// Sets the cloexec.
fn set_cloexec(fd: impl AsFd) {
    let fd = fd.as_fd();
    if let Ok(flags) = rustix::io::fcntl_getfd(fd) {
        let _ = rustix::io::fcntl_setfd(fd, flags | rustix::io::FdFlags::CLOEXEC);
    }
}

/// The security context.
pub struct SecurityContext {
    /// The sandbox engine.
    pub sandbox_engine: Mut<String>,
    /// The app ID.
    pub app_id: Mut<String>,
    /// The instance ID.
    pub instance_id: Mut<String>,

    /// The listen fd.
    pub listen_fd: OwnedFd,
    /// The close fd.
    pub close_fd: OwnedFd,

    resource: Mut<Sp<security_context_v1::WpSecurityContextV1>>,

    listen_source: Mut<Option<EventSource>>,
    close_source: Mut<Option<EventSource>>,

    committed: Mut<bool>,
}

impl Object for SecurityContext {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        if let Some(source) = self.listen_source.take() {
            source.remove();
        }
        if let Some(source) = self.close_source.take() {
            source.remove();
        }
    }
}
hyperwm_utils::impl_castable!(SecurityContext);

impl SecurityContext {
    /// Creates the security context from its listen and close fds; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<SecurityContext>,
        resource: Sp<security_context_v1::WpSecurityContextV1>,
        listen_fd: OwnedFd,
        close_fd: OwnedFd,
    ) -> SecurityContext {
        let s = SecurityContext {
            sandbox_engine: Mut::new(String::new()),
            app_id: Mut::new(String::new()),
            instance_id: Mut::new(String::new()),
            listen_fd,
            close_fd,
            resource: Mut::new(resource),
            listen_source: Mut::new(None),
            close_source: Mut::new(None),
            committed: Mut::new(false),
        };

        if !s.good() {
            return s;
        }

        set_cloexec(&s.listen_fd);
        set_cloexec(&s.close_fd);

        let addr = this.addr();
        let resource = s.resource.get();

        let t = this.clone();
        resource.set_destroy(move |_r| {
            log!(
                Debug,
                "security_context at 0x{:x}: resource destroyed, keeping context until fd hangup",
                addr
            );
            if let Some(this) = t.try_pin() {
                this.resource.reset();
            }
        });
        let t = this.clone();
        resource.set_on_destroy(move |_r| {
            log!(
                Debug,
                "security_context at 0x{:x}: resource destroyed, keeping context until fd hangup",
                addr
            );
            if let Some(this) = t.try_pin() {
                this.resource.reset();
            }
        });

        log!(Debug, "New security_context at 0x{:x}", addr);

        let t = this.clone();
        resource.set_set_sandbox_engine(move |r, engine| {
            let this = t.pin();
            if !this.sandbox_engine.borrow().is_empty() {
                r.error(
                    security_context_v1::WpSecurityContextV1Error::ALREADY_SET,
                    "Sandbox engine already set",
                );
                return;
            }

            if this.committed.get() {
                r.error(
                    security_context_v1::WpSecurityContextV1Error::ALREADY_USED,
                    "Context already committed",
                );
                return;
            }

            this.sandbox_engine.set(engine.to_owned());
            log!(
                Debug,
                "security_context at 0x{:x} sets engine to {}",
                addr,
                this.sandbox_engine.get()
            );
        });

        let t = this.clone();
        resource.set_set_app_id(move |r, appid| {
            let this = t.pin();
            if !this.app_id.borrow().is_empty() {
                r.error(
                    security_context_v1::WpSecurityContextV1Error::ALREADY_SET,
                    "Sandbox appid already set",
                );
                return;
            }

            if this.committed.get() {
                r.error(
                    security_context_v1::WpSecurityContextV1Error::ALREADY_USED,
                    "Context already committed",
                );
                return;
            }

            this.app_id.set(appid.to_owned());
            log!(
                Debug,
                "security_context at 0x{:x} sets appid to {}",
                addr,
                this.app_id.get()
            );
        });

        let t = this.clone();
        resource.set_set_instance_id(move |r, instance| {
            let this = t.pin();
            if !this.instance_id.borrow().is_empty() {
                r.error(
                    security_context_v1::WpSecurityContextV1Error::ALREADY_SET,
                    "Sandbox instance already set",
                );
                return;
            }

            if this.committed.get() {
                r.error(
                    security_context_v1::WpSecurityContextV1Error::ALREADY_USED,
                    "Context already committed",
                );
                return;
            }

            this.instance_id.set(instance.to_owned());
            log!(
                Debug,
                "security_context at 0x{:x} sets instance to {}",
                addr,
                this.instance_id.get()
            );
        });

        let t = this.clone();
        resource.set_commit(move |r| {
            let this = t.pin();
            this.committed.set(true);

            log!(Debug, "security_context at 0x{:x} commits", addr);

            let event_loop = G_COMPOSITOR.pin().event_loop();
            let listen_this = t.clone();
            this.listen_source.set(
                event_loop
                    .add_fd(
                        this.listen_fd.as_fd(),
                        FdMask::READABLE,
                        move |_fd, mask| {
                            // onListenFdEvent
                            if let Some(sec_ctx) = listen_this.try_pin() {
                                sec_ctx.on_listen(mask);
                            }
                            0
                        },
                    )
                    .ok(),
            );
            let close_this = t.clone();
            this.close_source.set(
                event_loop
                    .add_fd(this.close_fd.as_fd(), FdMask(0), move |_fd, mask| {
                        // onCloseFdEvent
                        if let Some(sec_ctx) = close_this.try_pin() {
                            sec_ctx.on_close(mask);
                        }
                        0
                    })
                    .ok(),
            );

            if this.listen_source.borrow().is_none() || this.close_source.borrow().is_none() {
                r.no_memory();
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.pin().resource().is_some()
    }

    /// Handles listen.
    pub fn on_listen(&self, mask: FdMask) {
        let addr = (self as *const SecurityContext) as usize;
        if (mask.0 & (FdMask::HANGUP.0 | FdMask::ERROR.0)) != 0 {
            log!(
                Err,
                "security_context at 0x{:x} got an error in listen",
                addr
            );
            PROTO_SECURITY_CONTEXT.pin().destroy_context(self);
            return;
        }

        if (mask.0 & FdMask::READABLE.0) == 0 {
            return;
        }

        let client_fd = match rustix::net::accept(&self.listen_fd) {
            Ok(fd) => fd,
            Err(_) => {
                log!(Err, "security_context at 0x{:x} couldn't accept", addr);
                return;
            }
        };

        let new_client = SecurityContextSandboxedClient::create(client_fd);
        if new_client.is_null() {
            log!(
                Err,
                "security_context at 0x{:x} couldn't create a client",
                addr
            );
            return;
        }

        PROTO_SECURITY_CONTEXT
            .pin()
            .sandboxed_clients
            .push(new_client.clone());

        log!(
            Debug,
            "security_context at 0x{:x} got a new wl_client 0x{:x}",
            addr,
            new_client.client.addr()
        );
    }

    /// Handles close.
    pub fn on_close(&self, mask: FdMask) {
        if (mask.0 & (FdMask::ERROR.0 | FdMask::HANGUP.0)) == 0 {
            return;
        }

        PROTO_SECURITY_CONTEXT.pin().destroy_context(self);
    }
}

/// The security context manager resource.
pub struct SecurityContextManagerResource {
    resource: Sp<security_context_v1::WpSecurityContextManagerV1>,
}

impl Object for SecurityContextManagerResource {}
hyperwm_utils::impl_castable!(SecurityContextManagerResource);

impl SecurityContextManagerResource {
    /// Creates the manager resource; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<SecurityContextManagerResource>,
        resource: Sp<security_context_v1::WpSecurityContextManagerV1>,
    ) -> SecurityContextManagerResource {
        let s = SecurityContextManagerResource { resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_SECURITY_CONTEXT.pin().destroy_resource(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_SECURITY_CONTEXT.pin().destroy_resource(&this);
            }
        });

        s.resource.set_create_listener(|r, id, lfd, cfd| {
            let resource = make_shared_cyclic(|this| {
                SecurityContext::new(
                    this,
                    security_context_v1::WpSecurityContextV1::new(&r.client(), r.version(), id),
                    lfd,
                    cfd,
                )
            });
            PROTO_SECURITY_CONTEXT.pin().contexts.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                PROTO_SECURITY_CONTEXT.pin().contexts.pop();
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The security context sandboxed client.
pub struct SecurityContextSandboxedClient {
    /// Listener for the destroy listener signal.
    destroy_listener: Mut<ListenerHandle>,
    /// The client.
    client: Client,
}

impl Object for SecurityContextSandboxedClient {}
hyperwm_utils::impl_castable!(SecurityContextSandboxedClient);

impl SecurityContextSandboxedClient {
    /// Creates the sandboxed client for `client_fd`; null when the client cannot be created.
    pub fn create(client_fd: OwnedFd) -> Sp<SecurityContextSandboxedClient> {
        // Creates the sandboxed client from the accepted descriptor.
        let Ok(client) = G_COMPOSITOR.pin().display().create_client(client_fd) else {
            return Sp::null();
        };

        set_cloexec(client.get_fd());

        let p = make_shared(SecurityContextSandboxedClient {
            destroy_listener: Mut::new(ListenerHandle::default()),
            client,
        });

        let t = p.downgrade();
        p.destroy_listener
            .set(p.client.events().destroy_late.listen(move |_| {
                // onSecurityContextClientDestroy
                if let Some(client) = t.try_pin() {
                    client.on_destroy();
                }
            }));

        p
    }

    /// Handles destroy.
    pub fn on_destroy(&self) {
        PROTO_SECURITY_CONTEXT
            .pin()
            .sandboxed_clients
            .erase_if(|e| e.points_to(self));
    }
}

/// The security context protocol: its global and bound objects.
pub struct SecurityContextProtocol {
    pub(crate) base: WaylandProtocolBase,
    managers: Mut<Vec<Sp<SecurityContextManagerResource>>>,
    contexts: Mut<Vec<Sp<SecurityContext>>>,
    sandboxed_clients: Mut<Vec<Sp<SecurityContextSandboxedClient>>>,
}

impl Object for SecurityContextProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(SecurityContextProtocol: dyn IWaylandProtocol);

impl SecurityContextProtocol {
    /// Creates the security context protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<SecurityContextProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> SecurityContextProtocol {
        SecurityContextProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            contexts: Mut::new(Vec::new()),
            sandboxed_clients: Mut::new(Vec::new()),
        }
    }

    /// Returns whether it is client sandboxed.
    pub fn is_client_sandboxed(&self, client: &Client) -> bool {
        self.sandboxed_clients.any(|e| e.client == *client)
    }

    /// Destroys the resource.
    fn destroy_resource(&self, res: &SecurityContextManagerResource) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the context.
    fn destroy_context(&self, context: &SecurityContext) {
        self.contexts.erase_if(|other| other.points_to(context));
    }
}

impl IWaylandProtocol for SecurityContextProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            SecurityContextManagerResource::new(
                this,
                security_context_v1::WpSecurityContextManagerV1::new(client, ver, id),
            )
        });
        self.managers.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            self.managers.pop();
        }
    }
}

global!(
    /// The process-wide `SecurityContextProtocol` instance.
    pub static PROTO_SECURITY_CONTEXT: SecurityContextProtocol
);
