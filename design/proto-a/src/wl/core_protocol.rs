// Core handling of wl_display, wl_registry and wl_callback, after
// wayland-server.c of libwayland (MIT): display_sync, display_get_registry,
// registry_bind, bind_display.
//
// The core uses the scanner-generated wrappers of its own wayland.xml
// module, exactly like any compositor protocol: the scanner is a build
// dependency that emits text, so there is no dependency cycle.

use super::wayland::{WlCallback, WlDisplay, WlRegistry};
use super::{Client, Display, DisplayError};
use crate::memory::Sp;

/// `bind_display`: creates the client's wl_display object (id 1).
pub(crate) fn bind_display(display: &Display, client: &Client) {
    let object = WlDisplay::new(client, 1, 1);

    let weak_display = display.inner().this.clone();
    object.set_sync(move |object, id| {
        let (Some(client), Some(display)) = (object.client(), weak_display.try_pin()) else {
            return;
        };
        // display_sync: done(serial), then destroy (which sends delete_id).
        let callback = WlCallback::new(&client, 1, id);
        let serial = display.serial.get();
        callback.send_done(serial);
        drop(callback);
    });

    let weak_display = display.inner().this.clone();
    object.set_get_registry(move |object, id| {
        let Some(client) = object.client() else {
            return;
        };
        let Some(display) = weak_display.try_pin() else {
            return;
        };
        let registry = WlRegistry::new(&client, 1, id);
        let globals_display = weak_display.clone();
        registry.set_bind(move |registry, name, interface, version, id| {
            let Some(display) = globals_display.try_pin() else {
                return;
            };
            registry_bind(
                &display.globals.snapshot(),
                registry,
                name,
                interface,
                version,
                id,
            );
        });
        let list_display = weak_display.clone();
        registry.set_on_destroy(move |registry| {
            if let Some(display) = list_display.try_pin() {
                display.registries.erase_if(|r| r.points_to(registry));
            }
        });
        for global in display.globals.snapshot() {
            if !global.removed() {
                registry.send_global(
                    global.inner().name,
                    global.inner().interface.name,
                    global.inner().version,
                );
            }
        }
        display.registries.push(registry);
    });

    let list_display = display.inner().this.clone();
    object.set_on_destroy(move |object| {
        if let Some(display) = list_display.try_pin() {
            display.display_objects.erase_if(|d| d.points_to(object));
        }
    });
    display.inner().display_objects.push(object);
}

fn registry_bind(
    globals: &[super::Global],
    registry: &WlRegistry,
    name: u32,
    interface: &str,
    version: u32,
    id: u32,
) {
    let Some(client) = registry.client() else {
        return;
    };
    let invalid = DisplayError::InvalidObject as u32;
    let Some(global) = globals
        .iter()
        .find(|g| g.inner().name == name && !g.removed())
    else {
        registry.error(invalid, &format!("invalid global {interface} ({name})"));
        return;
    };
    let inner = global.inner();
    if inner.interface.name != interface {
        registry.error(
            invalid,
            &format!(
                "invalid interface for global {name}: have {interface}, wanted {}",
                inner.interface.name
            ),
        );
    } else if version == 0 {
        registry.error(
            invalid,
            &format!("invalid version for global {interface} ({name}): 0 is not a valid version"),
        );
    } else if inner.version < version {
        registry.error(
            invalid,
            &format!(
                "invalid version for global {interface} ({name}): have {}, wanted {version}",
                inner.version
            ),
        );
    } else {
        global.bind(&client, version, id);
    }
}

/// The registries of a display, for global announcements.
pub(crate) fn registries(display: &Display) -> Vec<Sp<WlRegistry>> {
    display.inner().registries.snapshot()
}

/// `wl_display.delete_id`, sent after a client-allocated object is destroyed.
pub(crate) fn send_delete_id(client: &Client, id: u32) {
    if let Some(resource) = client.get_object(1) {
        WlDisplay::from_resource(&resource)
            .try_pin()
            .inspect(|display| display.send_delete_id(id));
    }
}
