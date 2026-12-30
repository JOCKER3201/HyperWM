// Ported from libwayland 1.26.0 (MIT):
//   src/wayland-server.c (display_sync, display_get_registry, registry_bind,
//                         unbind_resource, bind_display,
//                         destroy_client_display_resource)
//   wayland-protocol.c as generated from protocol/wayland.xml (the
//   wl_display, wl_registry and wl_callback tables)
// See LICENSES/wayland-MIT.txt.
//
// The tables have exactly the shape hyperwm-scanner emits for wayland.xml
// (docs/API.md, section 6): one `types` entry per wire argument, an untyped
// new_id expanded to (string, uint, new_id).

use crate::client::Client;
use crate::display::{Display, global_is_visible};
use crate::global::{Registry, global_publish, unbind_registry_resource};
use crate::resource::Resource;
use crate::wire::{Args, DisplayError, Interface, Message, RawArgument};

pub static WL_DISPLAY_INTERFACE: Interface = Interface {
    name: "wl_display",
    version: 1,
    requests: &[
        Message {
            name: "sync",
            signature: "n",
            types: &[Some(&WL_CALLBACK_INTERFACE)],
        },
        Message {
            name: "get_registry",
            signature: "n",
            types: &[Some(&WL_REGISTRY_INTERFACE)],
        },
    ],
    events: &[
        Message {
            name: "error",
            signature: "ous",
            types: &[None, None, None],
        },
        Message {
            name: "delete_id",
            signature: "u",
            types: &[None],
        },
    ],
};

pub static WL_REGISTRY_INTERFACE: Interface = Interface {
    name: "wl_registry",
    version: 1,
    requests: &[Message {
        name: "bind",
        signature: "usun",
        types: &[None, None, None, None],
    }],
    events: &[
        Message {
            name: "global",
            signature: "usu",
            types: &[None, None, None],
        },
        Message {
            name: "global_remove",
            signature: "u",
            types: &[None],
        },
    ],
};

pub static WL_CALLBACK_INTERFACE: Interface = Interface {
    name: "wl_callback",
    version: 1,
    requests: &[],
    events: &[Message {
        name: "done",
        signature: "u",
        types: &[None],
    }],
};

pub(crate) const WL_DISPLAY_SYNC: u16 = 0;
pub(crate) const WL_DISPLAY_GET_REGISTRY: u16 = 1;
pub(crate) const WL_REGISTRY_BIND: u16 = 0;
pub(crate) const WL_REGISTRY_GLOBAL: u16 = 0;
pub(crate) const WL_REGISTRY_GLOBAL_REMOVE: u16 = 1;
pub(crate) const WL_CALLBACK_DONE: u16 = 0;

/// Port of `registry_bind`.
fn registry_bind(
    client: &Client,
    resource: &Resource,
    name: u32,
    interface: &str,
    version: u32,
    id: u32,
) {
    let display = client.get_display();
    let global = display.0.globals.find(|g| g.name() == name);
    match global {
        Some(g) if global_is_visible(&display.0, client, &g) => {
            if g.get_interface().name != interface {
                resource.post_error(
                    DisplayError::INVALID_OBJECT,
                    &format!(
                        "invalid interface for global {}: expected {}, got {}",
                        name,
                        g.get_interface().name,
                        interface
                    ),
                );
            } else if version == 0 {
                resource.post_error(
                    DisplayError::INVALID_OBJECT,
                    &format!(
                        "invalid version for global {interface} ({name}): 0 is not a valid version"
                    ),
                );
            } else if g.get_version() < version {
                resource.post_error(
                    DisplayError::INVALID_OBJECT,
                    &format!(
                        "invalid version for global {} ({}): expected at most {}, got {}",
                        interface,
                        name,
                        g.get_version() as i32,
                        version as i32
                    ),
                );
            } else {
                let bind = g.0.bind.clone();
                bind(client, version, id);
            }
        }
        _ => resource.post_error(
            DisplayError::INVALID_OBJECT,
            &format!("global {interface} ({name}) is unavailable"),
        ),
    }
}

fn registry_dispatch(resource: &Resource, opcode: u16, mut args: Args) {
    let Some(client) = resource.client() else {
        return;
    };
    if opcode == WL_REGISTRY_BIND {
        let name = args.uint();
        let interface = args.string().unwrap_or_default();
        let version = args.uint();
        let id = args.new_id();
        registry_bind(&client, resource, name, &interface, version, id);
    }
}

/// Port of `display_sync`.
fn display_sync(client: &Client, id: u32) {
    let Some(callback) = Resource::create(client, &WL_CALLBACK_INTERFACE, 1, id) else {
        client.post_no_memory();
        return;
    };
    let serial = client.get_display().get_serial();
    callback.post_event(WL_CALLBACK_DONE, vec![RawArgument::Uint(serial)]);
    callback.destroy();
}

/// Port of `display_get_registry`.
fn display_get_registry(client: &Client, id: u32) {
    let Some(registry_resource) = Resource::create(client, &WL_REGISTRY_INTERFACE, 1, id) else {
        client.post_no_memory();
        return;
    };
    let display = client.get_display();
    let registry = Registry::new(display.0.downgrade());
    registry_resource.set_user_data(Some(Box::new(registry.clone())));
    registry_resource.set_dispatcher(registry_dispatch);
    registry_resource.set_destructor(move |r| unbind_registry_resource(r, &registry));
    display
        .0
        .registry_resources
        .borrow_mut()
        .insert(0, registry_resource.clone());
    for global in display.0.globals.snapshot() {
        if global_is_visible(&display.0, client, &global) && !global.is_unpublished() {
            global_publish(&global, &registry_resource);
        }
    }
}

fn display_dispatch(resource: &Resource, opcode: u16, mut args: Args) {
    let Some(client) = resource.client() else {
        return;
    };
    match opcode {
        WL_DISPLAY_SYNC => display_sync(&client, args.new_id()),
        WL_DISPLAY_GET_REGISTRY => display_get_registry(&client, args.new_id()),
        _ => {}
    }
}

/// Port of `bind_display`: creates the client's wl_display resource (id 1).
pub(crate) fn bind_display(client: &Client, _display: &Display) -> Result<(), ()> {
    let Some(resource) = Resource::create(client, &WL_DISPLAY_INTERFACE, 1, 1) else {
        // DON'T send no-memory error to client - it has no resource to which
        // it could post the event.
        return Err(());
    };
    resource.set_dispatcher(display_dispatch);
    // destroy_client_display_resource
    let weak = client.0.downgrade();
    resource.set_destructor(move |_| {
        if let Some(c) = weak.try_pin() {
            c.display_resource.set(None);
        }
    });
    client.0.display_resource.set(Some(resource));
    Ok(())
}
