// The three interfaces the core implements itself, as libwayland's
// wayland-server.c does: wl_display, wl_registry and wl_callback (core protocol
// wayland.xml, MIT). The tables are written in exactly the shape hyperwm-scanner
// emits, so the scanner never has to run for the core crate (no cyclic
// dependency); a scanner golden test compares its output for these interfaces
// against these tables. Generated protocol code re-exports
// `WL_CALLBACK_INTERFACE` instead of emitting its own.

use std::rc::Rc;

use super::{Argument, Client, DisplayError, Global, Interface, Message, RawArgument, Resource};

pub static WL_DISPLAY_INTERFACE: Interface = Interface {
    name: "wl_display",
    version: 1,
    requests: &[
        Message { name: "sync", signature: "n", types: &[Some(&WL_CALLBACK_INTERFACE)] },
        Message { name: "get_registry", signature: "n", types: &[Some(&WL_REGISTRY_INTERFACE)] },
    ],
    events: &[
        Message { name: "error", signature: "ous", types: &[None, None, None] },
        Message { name: "delete_id", signature: "u", types: &[None] },
    ],
};

pub static WL_REGISTRY_INTERFACE: Interface = Interface {
    name: "wl_registry",
    version: 1,
    requests: &[Message { name: "bind", signature: "usun", types: &[None, None, None, None] }],
    events: &[
        Message { name: "global", signature: "usu", types: &[None, None, None] },
        Message { name: "global_remove", signature: "u", types: &[None] },
    ],
};

pub static WL_CALLBACK_INTERFACE: Interface = Interface {
    name: "wl_callback",
    version: 1,
    requests: &[],
    events: &[Message { name: "done", signature: "u", types: &[None] }],
};

pub const WL_DISPLAY_SYNC: u16 = 0;
pub const WL_DISPLAY_GET_REGISTRY: u16 = 1;
pub const WL_DISPLAY_ERROR: u16 = 0;
pub const WL_DISPLAY_DELETE_ID: u16 = 1;
pub const WL_REGISTRY_BIND: u16 = 0;
pub const WL_REGISTRY_GLOBAL: u16 = 0;
pub const WL_REGISTRY_GLOBAL_REMOVE: u16 = 1;
pub const WL_CALLBACK_DONE: u16 = 0;

pub(super) fn create_display_resource(client: &Client) {
    let resource = Resource::create(client, &WL_DISPLAY_INTERFACE, 1, 1).expect("object id 1 is free on a new client");
    resource.set_dispatcher(dispatch_display);
}

fn dispatch_display(resource: &Resource, opcode: u16, args: Vec<Argument>) {
    let Some(client) = resource.client() else { return };
    let mut args = super::Args::new(args);
    match opcode {
        WL_DISPLAY_SYNC => {
            let id = args.new_id();
            let Some(callback) = Resource::create(&client, &WL_CALLBACK_INTERFACE, 1, id) else {
                client.post_no_memory();
                return;
            };
            let serial = client.display().map_or(0, |display| display.get_serial());
            callback.post_event(WL_CALLBACK_DONE, vec![RawArgument::Uint(serial)]);
            callback.destroy();
        }
        WL_DISPLAY_GET_REGISTRY => {
            let id = args.new_id();
            let Some(registry) = Resource::create(&client, &WL_REGISTRY_INTERFACE, 1, id) else {
                client.post_no_memory();
                return;
            };
            registry.set_dispatcher(dispatch_registry);
            let Some(display) = client.display() else { return };
            for global in display.globals() {
                if !global.0.removed.get() && display.global_visible(&client, &global) {
                    send_global(&registry, &global);
                }
            }
        }
        _ => unreachable!("opcode validated by the core"),
    }
}

fn dispatch_registry(registry: &Resource, opcode: u16, args: Vec<Argument>) {
    debug_assert_eq!(opcode, WL_REGISTRY_BIND);
    let Some(client) = registry.client() else { return };
    let Some(display) = client.display() else { return };
    let mut args = super::Args::new(args);
    let name = args.uint();
    let interface = args.string().unwrap_or_default();
    let version = args.uint();
    let id = args.new_id();

    let global = display.globals().into_iter().find(|g| g.name() == name && display.global_visible(&client, g));
    let Some(global) = global else {
        registry.post_error(DisplayError::INVALID_OBJECT, &format!("invalid global {interface} ({name})"));
        return;
    };
    if global.interface().name != interface {
        registry.post_error(DisplayError::INVALID_OBJECT, &format!("invalid interface for global {name}: have {interface}, wanted {}", global.interface().name));
        return;
    }
    if version == 0 || version > global.version() {
        registry.post_error(DisplayError::INVALID_OBJECT, &format!("invalid version for global {interface} ({name}): have {}, wanted {version}", global.version()));
        return;
    }
    let bind = Rc::clone(&global.0.bind);
    bind(&client, version, id);
}

fn send_global(registry: &Resource, global: &Global) {
    registry.post_event(
        WL_REGISTRY_GLOBAL,
        vec![RawArgument::Uint(global.name()), RawArgument::Str(Some(global.interface().name.to_owned())), RawArgument::Uint(global.version())],
    );
}

fn registries(client: &Client) -> Vec<Resource> {
    client.0.objects.borrow().values().filter(|r| r.instance_of(&WL_REGISTRY_INTERFACE)).cloned().collect()
}

pub(super) fn announce_global(client: &Client, global: &Global) {
    let visible = client.display().is_some_and(|display| display.global_visible(client, global));
    if visible {
        for registry in registries(client) {
            send_global(&registry, global);
        }
    }
}

pub(super) fn announce_global_remove(client: &Client, global: &Global) {
    for registry in registries(client) {
        registry.post_event(WL_REGISTRY_GLOBAL_REMOVE, vec![RawArgument::Uint(global.name())]);
    }
}

pub(super) fn send_delete_id(client: &Client, id: u32) {
    if let Some(display) = client.get_object(1) {
        display.post_event(WL_DISPLAY_DELETE_ID, vec![RawArgument::Uint(id)]);
    }
}
