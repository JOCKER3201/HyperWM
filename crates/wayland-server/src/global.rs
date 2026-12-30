// Ported from libwayland 1.26.0 (MIT):
//   src/wayland-server.c (struct wl_global, struct wl_registry,
//                         struct wl_global_offer, wl_global_create,
//                         wl_global_publish, wl_global_offer_destroy,
//                         wl_global_offer_done, wl_registry_find_offer,
//                         unbind_registry_resource, wl_global_unpublish,
//                         wl_global_remove, wl_global_set_withdrawn_listener,
//                         wl_global_destroy, wl_global_get_*,
//                         wl_fixes_handle_ack_global_remove)
// See LICENSES/wayland-MIT.txt.
//
// PORT: `wl_global_remove` called twice aborts upstream (`wl_abort`); here it
// panics with the same message. Global user data is not ported (closures capture).
// PORT: an offer is the pair of entries in `GlobalInner::offers` and
// `Registry::offers` instead of a `struct wl_global_offer` in two lists.
// PORT: `wl_display_destroy` frees globals with their offers still linked in
// live registries; here `release_offers` unlinks them first.

use std::cell::Cell;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};

use crate::client::Client;
use crate::display::{Display, DisplayInner, global_is_visible};
use crate::protocol::{WL_REGISTRY_GLOBAL, WL_REGISTRY_GLOBAL_REMOVE};
use crate::resource::Resource;
use crate::wire::{Interface, RawArgument};

type BindFunc = Rc<dyn Fn(&Client, u32, u32)>;
/// The `wl_global_withdrawn_func_t` closure.
pub type WithdrawnFunc = Rc<dyn Fn(&Global)>;

/// `WL_FIXES_ERROR_INVALID_ACK_REMOVE`.
const WL_FIXES_ERROR_INVALID_ACK_REMOVE: u32 = 0;

/// Port of `struct wl_global`.
#[derive(Clone)]
pub struct Global(pub(crate) Sp<GlobalInner>);

pub(crate) struct GlobalInner {
    display: Wp<DisplayInner>,
    interface: &'static Interface,
    version: u32,
    name: u32,
    /// `offer_list`: the registry resources this global was announced to,
    /// newest first.
    offers: Mut<Vec<Resource>>,
    unpublished: Cell<bool>,
    withdrawn: Mut<Option<WithdrawnFunc>>,
    pub(crate) bind: BindFunc,
}

impl Object for GlobalInner {}

/// Port of `struct wl_registry`, stored as the registry resource's user data.
pub(crate) struct Registry {
    pub(crate) display: Wp<DisplayInner>,
    /// `offer_list`: the globals announced to this registry, newest first.
    offers: Mut<Vec<Global>>,
}

impl Registry {
    pub(crate) fn new(display: Wp<DisplayInner>) -> Rc<Registry> {
        Rc::new(Registry {
            display,
            offers: Mut::new(Vec::new()),
        })
    }
}

fn registry_of(resource: &Resource) -> Option<Rc<Registry>> {
    resource.user_data::<Rc<Registry>>()
}

impl PartialEq for Global {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for Global {}

impl Hash for Global {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl std::fmt::Debug for Global {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Global({} v{}, name {})",
            self.0.interface.name, self.0.version, self.0.name
        )
    }
}

/// Port of `wl_global_publish`.
pub(crate) fn global_publish(global: &Global, registry_resource: &Resource) {
    let Some(registry) = registry_of(registry_resource) else {
        return;
    };
    global
        .0
        .offers
        .borrow_mut()
        .insert(0, registry_resource.clone());
    registry.offers.borrow_mut().insert(0, global.clone());
    registry_resource.post_event(
        WL_REGISTRY_GLOBAL,
        vec![
            RawArgument::Uint(global.0.name),
            RawArgument::Str(Some(global.0.interface.name.to_string())),
            RawArgument::Uint(global.0.version),
        ],
    );
}

/// Port of `wl_global_offer_destroy`.
fn global_offer_destroy(global: &Global, registry_resource: &Resource) {
    global.0.offers.erase_if(|r| r == registry_resource);
    if let Some(registry) = registry_of(registry_resource) {
        registry.offers.erase_if(|g| g == global);
    }
}

/// Port of `wl_global_offer_done`.
fn global_offer_done(global: &Global, registry_resource: &Resource) {
    global_offer_destroy(global, registry_resource);
    let withdrawn = global.0.withdrawn.get();
    if global.0.unpublished.get()
        && let Some(f) = withdrawn
        && global.0.offers.is_empty()
    {
        f(global);
    }
}

/// Port of `wl_registry_find_offer`.
fn registry_find_offer(registry: &Registry, global_name: u32) -> Option<Global> {
    registry.offers.find(|g| g.0.name == global_name)
}

/// Port of `unbind_registry_resource` (the registry resource's destructor).
pub(crate) fn unbind_registry_resource(resource: &Resource, registry: &Registry) {
    loop {
        let first = registry.offers.borrow().first().cloned();
        let Some(global) = first else { break };
        global_offer_done(&global, resource);
    }
    if let Some(d) = registry.display.try_pin() {
        d.registry_resources.erase_if(|x| x == resource);
    }
}

impl Global {
    /// Port of `wl_global_create`.
    pub fn create(
        display: &Display,
        interface: &'static Interface,
        version: u32,
        bind: impl Fn(&Client, u32, u32) + 'static,
    ) -> Option<Global> {
        if (version as i32) < 1 {
            crate::log::wl_log(&format!(
                "wl_global_create: failing to create interface '{}' with version {} because it is less than 1\n",
                interface.name, version as i32
            ));
            return None;
        }
        if version > interface.version {
            crate::log::wl_log(&format!(
                "wl_global_create: implemented version for '{}' higher than interface version ({} > {})\n",
                interface.name, version, interface.version
            ));
            return None;
        }
        let d = &display.0;
        if d.id.get() == u32::MAX {
            crate::log::wl_log("wl_global_create: ran out of global names\n");
            return None;
        }
        let name = d.id.get();
        d.id.set(name + 1);
        let global = Global(make_shared(GlobalInner {
            display: d.downgrade(),
            interface,
            version,
            name,
            offers: Mut::new(Vec::new()),
            unpublished: Cell::new(false),
            withdrawn: Mut::new(None),
            bind: Rc::new(bind),
        }));
        d.globals.push(global.clone());
        for resource in d.registry_resources.snapshot() {
            let Some(client) = resource.client() else {
                continue;
            };
            if global_is_visible(d, &client, &global) {
                global_publish(&global, &resource);
            }
        }
        Some(global)
    }

    /// Port of `wl_global_unpublish`.
    fn unpublish(&self) {
        for registry_resource in self.0.offers.snapshot() {
            registry_resource.post_event(
                WL_REGISTRY_GLOBAL_REMOVE,
                vec![RawArgument::Uint(self.0.name)],
            );
        }
        self.0.unpublished.set(true);
    }

    /// Port of `wl_global_remove`: global_remove to every registry the global
    /// was announced to; the global stays bindable until `destroy`.
    #[track_caller]
    pub fn remove(&self) {
        if self.0.unpublished.get() {
            panic!(
                "wl_global_remove: called twice on the same global '{}#{}'",
                self.0.interface.name, self.0.name
            );
        }
        self.unpublish();
        let withdrawn = self.0.withdrawn.get();
        if let Some(f) = withdrawn
            && self.0.offers.is_empty()
        {
            f(self);
        }
    }

    /// Port of `wl_global_set_withdrawn_listener`: called once the global is
    /// removed and every registry that saw it acknowledged the removal
    /// (wl_fixes.ack_global_remove) or was destroyed.
    pub fn set_withdrawn_listener(&self, f: Option<WithdrawnFunc>) {
        self.0.withdrawn.set(f);
    }

    /// Port of `wl_global_destroy`.
    pub fn destroy(&self) {
        if !self.0.unpublished.get() {
            self.unpublish();
        }
        if let Some(d) = self.0.display.try_pin() {
            d.globals.erase_if(|g| g == self);
        }
        self.release_offers();
    }

    /// The offer loop of `wl_global_destroy`.
    pub(crate) fn release_offers(&self) {
        for registry_resource in self.0.offers.snapshot() {
            global_offer_destroy(self, &registry_resource);
        }
    }

    /// Port of `wl_global_get_interface`.
    pub fn get_interface(&self) -> &'static Interface {
        self.0.interface
    }

    /// Port of `wl_global_get_version`.
    pub fn get_version(&self) -> u32 {
        self.0.version
    }

    /// Port of `wl_global_get_name`: 0 when the global filter hides it.
    pub fn get_name(&self, client: &Client) -> u32 {
        match self.0.display.try_pin() {
            Some(d) if global_is_visible(&d, client, self) => self.0.name,
            _ => 0,
        }
    }

    pub(crate) fn name(&self) -> u32 {
        self.0.name
    }

    pub(crate) fn is_unpublished(&self) -> bool {
        self.0.unpublished.get()
    }
}

/// Port of `wl_fixes_handle_ack_global_remove`: the compositor's wl_fixes
/// implementation calls this for `ack_global_remove`.
pub fn fixes_handle_ack_global_remove(
    fixes_resource: &Resource,
    registry_resource: &Resource,
    global_name: u32,
) {
    let offer = registry_of(registry_resource).and_then(|r| registry_find_offer(&r, global_name));
    let Some(global) = offer else {
        fixes_resource.post_error(
            WL_FIXES_ERROR_INVALID_ACK_REMOVE,
            &format!("the given registry did not announce global {global_name}"),
        );
        return;
    };
    if !global.0.unpublished.get() {
        fixes_resource.post_error(
            WL_FIXES_ERROR_INVALID_ACK_REMOVE,
            &format!("global {global_name} is not removed"),
        );
        return;
    }
    global_offer_done(&global, registry_resource);
}
